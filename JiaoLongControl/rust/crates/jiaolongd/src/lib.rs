//! jiaolongd: Rust 常驻服务（本地 TCP JSON-RPC + 后台遥测/温度预警/电源联动/CLI 文件）。
//!
//! 协议（换行分隔 JSON）:
//!   请求:  {"id": 1, "method": "Sensor.GetSnapshot", "params": {}, "token": "<rpc token>"}
//!   响应:  {"id": 1, "Success": true, "Message": "...", "Data": {...}}
//!
//! 本地 TCP 鉴权:
//! - daemon 启动时生成一次性随机 token（32 位 hex），写入 `%LOCALAPPDATA%\JiaoLongControl\rpc-<port>.token`
//!   （无 LOCALAPPDATA 时回退到 `<配置目录>/rpc-<port>.token`）；启动日志只打印 token 文件路径，不打印 token。
//! - 每个请求 JSON 顶层必须带 `"token": "<token>"`；缺失/错误返回
//!   `{"id":...,"Success":false,"Message":"未授权：缺少或错误的 RPC token","Data":null}`，
//!   同一连接累计 3 次鉴权失败即断开。
//! - 进程内 GUI/宿主走 `rpc_json` 直调，不经 TCP，无需 token。
//! - 经 TCP 的外部调用不允许用 `ConfigCtrl.SetConfig` / `ConfigCtrl.ImportConfig` 把
//!   `Battery.AllowWrite` 由 false 改为 true（需在界面内操作）；
//!
//! 性能设计:
//! - 配置 `Arc<Config>` copy-on-write：读路径零深拷贝（AutoFan/快照/状态共享同一份）。
//! - 状态 `RwLock`：RPC 读多写少；锁只覆盖内存读写，不跨 I/O。
//! - 快照 1s 由后台线程刷新并缓存（含预序列化 JSON）；`Sensor.GetSnapshot` 直接复用缓存 JSON，
//!   免重复构建与重复序列化；`cached_snapshot` 用单飞锁避免 RPC 并发同时打 NVML/EC/WMI。
//! - WMI 连接按线程复用；EC TSR 250ms、固件风扇 1s、电池健康 5s、VRM 1.5s 缓存。

use jlc_hw::{
    autofan, battery, config, control, cpupower, cpu, ec, extras, firmware, hwinfo, nvcurve, nvml,
    osd, smu,
    snapshot::{self, Snapshot},
    sys, thrm, update, win,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

const DEFAULT_PORT: u16 = 48610;
const MAX_HISTORY_RETURN: usize = 200;
/// 缓存快照有效期（后台每秒刷新一次，RPC 基本总是命中缓存）
const SNAPSHOT_TTL_MS: u64 = 1500;
/// `--no-alerts`: 由主程序 C# TempAlertService 负责预警历史与 OSD 弹窗时，关掉 daemon 侧写同一文件
static ALERTS_ENABLED: AtomicBool = AtomicBool::new(true);
/// `--on-demand`: 主程序在前端隐藏/无轮询时不后台刷新快照；有 RPC 读取后 4s 内保持 1s 预热
static ON_DEMAND: AtomicBool = AtomicBool::new(false);
static LAST_SNAPSHOT_REQ_MS: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
struct TelemetrySample {
    t: i64,
    cpu_temp: i32,
    cpu_power: f64,
    cpu_usage: i32,
    cpu_freq: i32,
    cpu_volt: f64,
    gpu_temp: i32,
    gpu_power: f64,
    gpu_usage: i32,
    gpu_core_clock: i32,
    gpu_mem_clock: i32,
    gpu_fan: i32,
    cpu_fan: i32,
    soc: i32,
    on_ac: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
struct AlertReading {
    key: String,
    label: String,
    value: f64,
    limit: f64,
    status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Incident {
    id: String,
    component: String,
    label: String,
    limit: f64,
    peak: f64,
    started_at: i64,
    ended_at: i64,
}

struct CachedSnapshot {
    at: Instant,
    snap: Arc<Snapshot>,
    /// 预序列化的快照 JSON（GET 快照直接拼进响应，避免再次 Serialize）
    json: Arc<String>,
}

pub struct Inner {
    cfg: Arc<config::Config>,
    autofan: Arc<autofan::AutoFan>,
    battery: Arc<battery::BatteryModule>,
    /// THRM 状态独立加锁：管道 I/O 可能因 THRM Core 无响应而阻塞数秒，绝不能持有主状态锁执行
    thrm: Arc<Mutex<thrm::ThrmState>>,
    /// 最近一次 THRM 状态 JSON 快照：供 UI 轮询无阻塞读取（不等待后台管道 I/O）
    thrm_view: Arc<RwLock<Value>>,
    kb_gradient: Arc<extras::KeyboardGradient>,
    telemetry: VecDeque<TelemetrySample>,
    readings: Vec<AlertReading>,
    incidents: Vec<Incident>,
    active: [Option<Incident>; 4],
    /// 手动锁定风扇转速 (对齐 FanController.IsManualLocked)
    fan_locked: bool,
    snapshot: Option<CachedSnapshot>,
}

pub type State = Arc<RwLock<Inner>>;

fn rstate(state: &State) -> std::sync::RwLockReadGuard<'_, Inner> {
    state.read().unwrap_or_else(|e| e.into_inner())
}

fn wstate(state: &State) -> std::sync::RwLockWriteGuard<'_, Inner> {
    state.write().unwrap_or_else(|e| e.into_inner())
}

fn thrm_arc(state: &State) -> Arc<Mutex<thrm::ThrmState>> {
    rstate(state).thrm.clone()
}

/// 用 THRM 模块最新状态刷新无阻塞视图快照（先取 cfg 再锁 THRM，绝不反向持锁）
fn refresh_thrm_view(state: &State) {
    let cfg = rstate(state).cfg.clone();
    let th = thrm_arc(state);
    let v = {
        let mut t = th.lock().unwrap_or_else(|e| e.into_inner());
        t.get_state(&cfg)
    };
    let view_lock = rstate(state).thrm_view.clone();
    let mut view = view_lock.write().unwrap_or_else(|e| e.into_inner());
    *view = v;
}

/// 读取无阻塞 THRM 视图快照（克隆一次小 JSON）
fn thrm_view_json(state: &State) -> Value {
    rstate(state).thrm_view.read().unwrap_or_else(|e| e.into_inner()).clone()
}

fn alert_history_path() -> std::path::PathBuf {
    let mut p = config::config_path();
    p.pop();
    p.push("temp-alert-history.json");
    p
}

fn load_alert_history() -> Vec<Incident> {
    match std::fs::read_to_string(alert_history_path()) {
        Ok(text) => serde_json::from_str::<Vec<Incident>>(&text).unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

/// 保存历史（含进行中的事件，重启后按开始时间收尾，与现版 TempAlertService 一致）。
fn save_alert_history(inner: &Inner) {
    let mut all: Vec<Incident> = inner.incidents.clone();
    all.extend(inner.active.iter().filter_map(|x| x.clone()));
    let path = alert_history_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    match serde_json::to_string_pretty(&all) {
        Ok(text) => {
            let _ = std::fs::write(&path, text);
        }
        Err(e) => eprintln!("[alert] 序列化预警历史失败: {e}"),
    }
}

impl Inner {
    fn new(cfg: config::Config) -> Self {
        let mut incidents = load_alert_history();
        for it in incidents.iter_mut() {
            if it.ended_at == 0 {
                it.ended_at = it.started_at;
            }
        }
        if incidents.len() > MAX_HISTORY_RETURN {
            let drop_n = incidents.len() - MAX_HISTORY_RETURN;
            incidents.drain(0..drop_n);
        }
        let mut cfg = cfg;
        let mut thrm_state = thrm::ThrmState::default();
        thrm_state.apply_startup_state(&mut cfg);
        // 启动自动开启：检测到 THRM Core 且配置 AutoEnable 时直接打开并落盘
        let tc = thrm::thrm_cfg(&cfg);
        if tc.auto_enable && !tc.enabled && thrm::is_pipe_available(120) {
            let _ = thrm_state.set_enabled(true, &mut cfg);
            let _ = config::save_to(&config::config_path(), &cfg);
        }
        let thrm_view0 = thrm_state.get_state(&cfg);
        Self {
            cfg: Arc::new(cfg),
            autofan: Arc::new(autofan::AutoFan::new()),
            battery: Arc::new(battery::BatteryModule::new()),
            thrm: Arc::new(Mutex::new(thrm_state)),
            thrm_view: Arc::new(RwLock::new(thrm_view0)),
            kb_gradient: Arc::new(extras::KeyboardGradient::new()),
            telemetry: VecDeque::new(),
            readings: Vec::new(),
            incidents,
            active: [None, None, None, None],
            fan_locked: false,
            snapshot: None,
        }
    }

    fn alert_history(&self) -> Vec<Incident> {
        let mut all: Vec<Incident> = self
            .incidents
            .iter()
            .cloned()
            .chain(self.active.iter().filter_map(|x| x.clone()))
            .collect();
        all.sort_by(|a, b| b.started_at.cmp(&a.started_at));
        all.truncate(MAX_HISTORY_RETURN);
        all
    }
}

fn ts_secs() -> i64 {
    win::now_unix_ms() / 1000
}

fn sample_from(snap: &Snapshot) -> TelemetrySample {
    TelemetrySample {
        t: ts_secs(),
        cpu_temp: snap.cpu.temperature,
        cpu_power: snap.cpu.package_power,
        cpu_usage: snap.cpu.usage,
        cpu_freq: snap.cpu.frequency_mhz,
        cpu_volt: snap.cpu.voltage,
        gpu_temp: snap.gpu.temperature as i32,
        gpu_power: snap.gpu.power_w,
        gpu_usage: snap.gpu.utilization as i32,
        gpu_core_clock: snap.gpu.core_clock as i32,
        gpu_mem_clock: snap.gpu.memory_clock as i32,
        gpu_fan: if snap.gpu.fan_rpm > 0.0 {
            snap.gpu.fan_rpm as i32
        } else {
            snap.gpu.fan_percent
        },
        cpu_fan: snap.fans.cpu_rpm,
        soc: snap.power.battery_percent as i32,
        on_ac: snap.power.on_ac,
    }
}

/// 更新温度预警状态，返回历史列表是否发生变化（新增/结束事件）。
fn update_alerts(inner: &mut Inner, snap: &Snapshot) -> (bool, Vec<String>) {
    let mut changed = false;
    let mut triggered: Vec<String> = Vec::new();
    let cfg = inner.cfg.temp_alert.clone();
    let now_ms = win::now_unix_ms();
    let hy = cfg.hysteresis.max(0) as f64;
    let vrm = if snap.cpu.vrm_vdd_temp > 0.0 {
        snap.cpu.vrm_vdd_temp
    } else {
        -1.0
    };
    let comps: [(&str, &str, f64, f64); 4] = [
        ("cpu", "CPU", snap.cpu.temperature as f64, cfg.cpu_limit as f64),
        ("gpu", "GPU", snap.gpu.temperature, cfg.gpu_limit as f64),
        ("vrm", "VRM", vrm, cfg.vrm_limit as f64),
        ("ssd", "SSD", -1.0, cfg.ssd_limit as f64),
    ];

    let mut readings: Vec<AlertReading> = Vec::with_capacity(4);
    for i in 0..4 {
        let (key, label, value, limit) = comps[i];
        let status = if !cfg.enabled || value < 0.0 {
            "na"
        } else if value >= limit {
            "alert"
        } else if value >= limit - 5.0 {
            "warn"
        } else {
            "normal"
        };
        readings.push(AlertReading {
            key: key.to_string(),
            label: label.to_string(),
            value,
            limit,
            status: status.to_string(),
        });
        if !cfg.enabled || value < 0.0 {
            continue;
        }
        let mut ended = false;
        if let Some(act) = inner.active[i].as_mut() {
            if value > act.peak {
                act.peak = value;
            }
            if value < limit - hy {
                act.ended_at = now_ms;
                ended = true;
            }
        }
        if ended {
            if let Some(done) = inner.active[i].take() {
                inner.incidents.push(done);
                changed = true;
                if inner.incidents.len() > MAX_HISTORY_RETURN {
                    let drop = inner.incidents.len() - MAX_HISTORY_RETURN;
                    inner.incidents.drain(0..drop);
                }
            }
        } else if inner.active[i].is_none() && value >= limit {
            inner.active[i] = Some(Incident {
                id: format!("{}-{}", key, now_ms),
                component: key.to_string(),
                label: label.to_string(),
                limit,
                peak: value,
                started_at: now_ms,
                ended_at: 0,
            });
            triggered.push(format!("{key}|{value}|{limit}"));
            changed = true;
        }
    }
    inner.readings = readings;
    (changed, triggered)
}

// ===== 快照缓存（单飞构建） =====

static SNAP_BUILD: Mutex<()> = Mutex::new(());

fn cached_fresh(state: &State) -> Option<(Arc<Snapshot>, Arc<String>)> {
    let g = rstate(state);
    let c = g.snapshot.as_ref()?;
    if c.at.elapsed() < Duration::from_millis(SNAPSHOT_TTL_MS) {
        Some((c.snap.clone(), c.json.clone()))
    } else {
        None
    }
}

fn build_and_store(state: &State) -> Result<(Arc<Snapshot>, Arc<String>), String> {
    let cfg = { rstate(state).cfg.clone() };
    let snap = Arc::new(snapshot::build(&cfg));
    let json = Arc::new(serde_json::to_string(&*snap).map_err(|e| e.to_string())?);
    wstate(state).snapshot = Some(CachedSnapshot {
        at: Instant::now(),
        snap: snap.clone(),
        json: json.clone(),
    });
    Ok((snap, json))
}

fn cached_snapshot(state: &State) -> Result<(Arc<Snapshot>, Arc<String>), String> {
    LAST_SNAPSHOT_REQ_MS.store(win::now_unix_ms().max(0) as u64, Ordering::Relaxed);
    if let Some(v) = cached_fresh(state) {
        return Ok(v);
    }
    let _g = SNAP_BUILD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(v) = cached_fresh(state) {
        return Ok(v);
    }
    build_and_store(state)
}

fn build_snapshot_now(state: &State) -> Result<(Arc<Snapshot>, Arc<String>), String> {
    let _g = SNAP_BUILD.lock().unwrap_or_else(|e| e.into_inner());
    build_and_store(state)
}

// ===== JSON-RPC 方法分发 =====

fn param_i64(params: &Value, names: &[&str]) -> Option<i64> {
    if let Some(arr) = params.as_array() {
        for v in arr {
            if let Some(i) = v.as_i64() {
                return Some(i);
            }
            if let Some(s) = v.as_str() {
                if let Ok(i) = s.parse::<i64>() {
                    return Some(i);
                }
            }
        }
        return None;
    }
    for n in names {
        if let Some(v) = params.get(*n) {
            if let Some(i) = v.as_i64() {
                return Some(i);
            }
            if let Some(f) = v.as_f64() {
                return Some(f.round() as i64);
            }
            if let Some(s) = v.as_str() {
                if let Ok(i) = s.parse::<i64>() {
                    return Some(i);
                }
            }
        }
    }
    None
}

fn param_f64(params: &Value, names: &[&str]) -> Option<f64> {
    if let Some(arr) = params.as_array() {
        for v in arr {
            if let Some(f) = v.as_f64() {
                return Some(f);
            }
            if let Some(s) = v.as_str() {
                if let Ok(f) = s.parse::<f64>() {
                    return Some(f);
                }
            }
        }
        return None;
    }
    for n in names {
        if let Some(v) = params.get(*n) {
            if let Some(f) = v.as_f64() {
                return Some(f);
            }
            if let Some(s) = v.as_str() {
                if let Ok(f) = s.parse::<f64>() {
                    return Some(f);
                }
            }
        }
    }
    None
}

fn param_str(params: &Value, names: &[&str]) -> Option<String> {
    if let Some(arr) = params.as_array() {
        for v in arr {
            if let Some(s) = v.as_str() {
                return Some(s.to_string());
            }
        }
        return None;
    }
    for n in names {
        if let Some(v) = params.get(*n) {
            if let Some(s) = v.as_str() {
                return Some(s.to_string());
            }
        }
    }
    None
}

fn param_bool(params: &Value, names: &[&str]) -> Option<bool> {
    for n in names {
        if let Some(v) = params.get(*n) {
            if let Some(b) = v.as_bool() {
                return Some(b);
            }
        }
    }
    None
}

fn checked_i64(v: i64, lo: i64, hi: i64, name: &str) -> Result<i64, String> {
    if (lo..=hi).contains(&v) {
        Ok(v)
    } else {
        Err(format!("{name} 超出允许范围 ({lo} ~ {hi}): {v}"))
    }
}

fn checked_f64(v: f64, lo: f64, hi: f64, name: &str) -> Result<f64, String> {
    if v.is_finite() && v >= lo && v <= hi {
        Ok(v)
    } else {
        Err(format!("{name} 超出允许范围 ({lo} ~ {hi}): {v}"))
    }
}

/// RPC 显式传入的导入/导出路径：只允许纯文件名（落到程序 exports 目录）或 exports 目录内的文件
fn rpc_exports_path(raw: &str, what: &str) -> Result<std::path::PathBuf, String> {
    use std::path::{Component, Path};
    let p = Path::new(raw.trim());
    if p.as_os_str().is_empty() {
        return Err(format!("{what}路径为空"));
    }
    let dir = extras::exports_dir();
    let _ = std::fs::create_dir_all(&dir);
    let mut comps = p.components();
    if let (Some(Component::Normal(name)), None) = (comps.next(), comps.next()) {
        return Ok(dir.join(name));
    }
    if let (Some(parent), Some(name)) = (p.parent(), p.file_name()) {
        if let (Ok(cp), Ok(cd)) = (parent.canonicalize(), dir.canonicalize()) {
            if cp == cd {
                return Ok(dir.join(name));
            }
        }
    }
    Err(format!("{what}路径仅允许 exports 目录内的文件名: {raw}"))
}

fn ok(msg: &str, data: Value) -> Result<(String, Value), String> {
    Ok((msg.to_string(), data))
}

fn gpu_index(params: &Value) -> u32 {
    param_i64(params, &["gpuIndex", "GpuIndex", "index", "Index"])
        .unwrap_or(0)
        .max(0) as u32
}

/// 宿主回调：配置写盘后触发（Tauri 宿主发 config-changed 给前端；零轮询）。
static CONFIG_HOOK: OnceLock<Arc<dyn Fn() + Send + Sync>> = OnceLock::new();
/// 宿主回调：温度预警 OSD（标题, 副标题）；未注册时退回写 temp-alert-osd.json（兼容 WPF 宿主）。
static ALERT_OSD_HOOK: OnceLock<Arc<dyn Fn(&str, &str) + Send + Sync>> = OnceLock::new();

pub fn set_config_changed_hook<F: Fn() + Send + Sync + 'static>(f: F) {
    let _ = CONFIG_HOOK.set(Arc::new(f));
}

pub fn set_alert_osd_hook<F: Fn(&str, &str) + Send + Sync + 'static>(f: F) {
    let _ = ALERT_OSD_HOOK.set(Arc::new(f));
}

pub fn shutdown_cleanup(state: &State) {
    let _ = dispatch(state, "AutoFan.Stop", &json!({}));
    let _ = dispatch(state, "Fan.RemoveFanSpeed", &json!({}));
    // 释放内核驱动服务（停止并删除），避免 .sys 被内核占用导致升级覆盖失败
    jlc_hw::driver::unload();
}

/// 当前配置快照（供宿主读取累计配置或版本号时使用）。
pub fn runtime_version(state: &State) -> String {
    config_version(&rstate(state).cfg)
}

fn save_cfg(cfg: &config::Config) -> Result<(), String> {
    config::save_to(&config::config_path(), cfg)?;
    if let Some(h) = CONFIG_HOOK.get() {
        h();
    }
    Ok(())
}

fn apply_new_config(state: &State, mut cfg: config::Config, persist: bool) -> Result<(), String> {
    cfg.normalize();
    let to_save = if persist { Some(cfg.clone()) } else { None };
    {
        let mut g = wstate(state);
        g.cfg = Arc::new(cfg);
        g.snapshot = None; // 使缓存失效（TempAlert 阈值等立即生效）
    }
    // 先切换内存态再落盘：写盘回调（config-changed）触发时前端读取到的已是新配置
    if let Some(c) = to_save {
        save_cfg(&c)?;
    }
    Ok(())
}

/// 主窗口尺寸记忆（DIP）：只改 App.WindowWidth/WindowHeight 并落盘，保留其余配置。
pub fn set_window_geometry(state: &State, width: f64, height: f64) {
    let mut cfg = (*{ rstate(state).cfg.clone() }).clone();
    if !cfg.extra.is_mapping() {
        cfg.extra = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
    }
    let app_key = serde_yaml::Value::String("App".to_string());
    let map = cfg.extra.as_mapping_mut().expect("mapping");
    if !map.contains_key(&app_key) {
        map.insert(
            app_key.clone(),
            serde_yaml::Value::Mapping(serde_yaml::Mapping::new()),
        );
    }
    let Some(serde_yaml::Value::Mapping(app)) = map.get_mut(&app_key) else {
        return;
    };
    if width > 0.0 {
        app.insert(
            serde_yaml::Value::String("WindowWidth".to_string()),
            serde_yaml::Value::Number(serde_yaml::Number::from(width.round() as i64)),
        );
    }
    if height > 0.0 {
        app.insert(
            serde_yaml::Value::String("WindowHeight".to_string()),
            serde_yaml::Value::Number(serde_yaml::Number::from(height.round() as i64)),
        );
    }
    let _ = save_cfg(&cfg);
    let _ = apply_new_config(state, cfg, false);
}

fn get_gpu_driver_date() -> Result<String, String> {
    let rows = jlc_hw::wmi::with_session("root\\cimv2", |w| {
        w.query(
            "SELECT Name, DriverDate FROM Win32_VideoController",
            &["Name", "DriverDate"],
        )
    })?;
    let mut fallback = String::new();
    for r in rows {
        let name = r.text("Name");
        let raw = r.text("DriverDate");
        let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).take(8).collect();
        if digits.len() < 8 {
            continue;
        }
        let date = format!("{}-{}-{}", &digits[0..4], &digits[4..6], &digits[6..8]);
        if name.to_ascii_lowercase().contains("nvidia") {
            return Ok(date);
        }
        if fallback.is_empty() {
            fallback = date;
        }
    }
    if fallback.is_empty() {
        Err("未获取到 NVIDIA 驱动日期".to_string())
    } else {
        Ok(fallback)
    }
}

fn cpu_voltage() -> Option<f64> {
    let v = cpupower::cpu_voltage_v();
    if v > 0.0 {
        return Some(v);
    }
    None
}


// ===== 配置扁平 extra 读取（App/Smu 等 Rust 未显式建模的节）=====

fn extra_get<'a>(cfg: &'a config::Config, section: &str, key: &str) -> Option<&'a serde_yaml::Value> {
    let section_key = serde_yaml::Value::String(section.to_string());
    let key_val = serde_yaml::Value::String(key.to_string());
    let sec = cfg.extra.as_mapping()?.get(&section_key)?;
    sec.as_mapping()?.get(&key_val)
}

/// 主程序写入配置的 AppVersion（config.extra 的 Version 字段），回退 crate 版本
fn config_version(cfg: &config::Config) -> String {
    let key = serde_yaml::Value::String("Version".to_string());
    cfg.extra
        .as_mapping()
        .and_then(|m| m.get(&key))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

fn extra_bool(cfg: &config::Config, section: &str, key: &str) -> bool {
    extra_get(cfg, section, key)
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn extra_i64(cfg: &config::Config, section: &str, key: &str) -> Option<i64> {
    extra_get(cfg, section, key).and_then(|v| v.as_i64())
}

fn extra_str_list(cfg: &config::Config, section: &str, key: &str) -> Vec<String> {
    extra_get(cfg, section, key)
        .and_then(|v| v.as_sequence())
        .map(|seq| {
            seq.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

fn extra_i64_list(cfg: &config::Config, section: &str, key: &str) -> Vec<i64> {
    extra_get(cfg, section, key)
        .and_then(|v| v.as_sequence())
        .map(|seq| seq.iter().filter_map(|v| v.as_i64()).collect())
        .unwrap_or_default()
}

/// 开机策略（对应现版 SelfStart）：CPU/GPU/风扇/SMU 曲线与 BootApplyItems/键盘渐变。
/// 由 C# 在启动与休眠恢复时通过 System.SelfStart 触发；NVAPI GPU 高级偏移仍由主程序应用。
fn run_self_start(state: &State) -> String {
    let cfg = { rstate(state).cfg.clone() };
    let mut parts: Vec<String> = Vec::new();

    // 风扇自动控制
    if extra_bool(&cfg, "App", "BootAdvancedFanControlSystem") {
        let af = { rstate(state).autofan.clone() };
        let s = state.clone();
        match af.start(move || {
            let g = s.read().unwrap_or_else(|e| e.into_inner());
            g.cfg.clone()
        }) {
            Ok(msg) => parts.push(format!("风扇: {msg}")),
            Err(e) => parts.push(format!("风扇启动失败: {e}")),
        }
    }

    // CPU 档位
    if extra_bool(&cfg, "App", "BootAdvancedCPUSystem") {
        let key = cfg.cpu.cpu_profile.clone();
        let mut work = (*cfg).clone();
        match control::apply_cpu_profile(&mut work, &key) {
            Ok(name) => parts.push(format!("CPU: {name}")),
            Err(e) => parts.push(format!("CPU 失败: {e}")),
        }
    }

    // GPU 频率上限
    if extra_bool(&cfg, "App", "BootAdvancedGPUSystem") {
        if extra_bool(&cfg, "App", "BootGpuUseAdvancedOffsets") {
            // 高级偏移：原由 C# 主程序在 Rust 开机策略之后补一次，改为 daemon 内部直接应用
            let g = &cfg.gpu;
            if g.core_clock_offset_mhz != 0 || g.memory_clock_offset_mhz != 0 {
                match nvcurve::set_gpu_offsets(
                    g.core_clock_offset_mhz,
                    g.memory_clock_offset_mhz,
                    None,
                ) {
                    Ok((msg, _)) => parts.push(format!("GPU 偏移: {msg}")),
                    Err(e) => parts.push(format!("GPU 偏移失败: {e}")),
                }
            } else {
                parts.push("GPU: 高级偏移(数值为 0, 跳过)".to_string());
            }
        } else {
            let g = &cfg.gpu;
            match (|| -> Result<String, String> {
                let n = nvml::global()?;
                let mut notes: Vec<String> = Vec::new();
                if g.gpu_clock_max > 0 {
                    let floor = g.gpu_clock.max(300) as u32;
                    let cap = g.gpu_clock_max.max(floor as i32) as u32;
                    n.set_gpu_locked_clocks(0, floor, cap)?;
                    notes.push(format!("核心 {floor}~{cap}MHz"));
                } else if g.gpu_clock > 0 {
                    let floor = g.gpu_clock as u32;
                    let max = n.max_sm_clock(0).unwrap_or(floor).max(floor);
                    n.set_gpu_locked_clocks(0, floor, max)?;
                    notes.push(format!("核心 ≥{floor}MHz"));
                }
                if g.memory_clock_max > 0 {
                    let floor = g.memory_clock.max(500) as u32;
                    let cap = g.memory_clock_max.max(floor as i32) as u32;
                    n.set_memory_locked_clocks(0, floor, cap)?;
                    notes.push(format!("显存 {floor}~{cap}MHz"));
                } else if g.memory_clock > 0 {
                    let floor = g.memory_clock as u32;
                    let max = n.max_mem_clock(0).unwrap_or(floor).max(floor);
                    n.set_memory_locked_clocks(0, floor, max)?;
                    notes.push(format!("显存 ≥{floor}MHz"));
                }
                Ok(notes.join(" / "))
            })() {
                Ok(s) if !s.is_empty() => parts.push(format!("GPU: {s}")),
                Ok(_) => {}
                Err(e) => parts.push(format!("GPU 失败: {e}")),
            }
        }
    }

    // SMU 开机应用项
    let mut smu_ok = 0usize;
    let mut smu_fail = 0usize;
    for key in extra_str_list(&cfg, "Smu", "BootApplyItems") {
        let value = extra_i64(&cfg, "Smu", &key).unwrap_or(0);
        if value <= 0 {
            continue;
        }
        let res = match key.as_str() {
            "StapmLimit" => smu::set_stapm_limit(value as f64),
            "StapmTime" => smu::set_stapm_time(value as u32),
            "FastLimit" => smu::set_fast_limit(value as f64),
            "SlowLimit" => smu::set_slow_limit(value as f64),
            "SlowTime" => smu::set_slow_time(value as u32),
            "PptLimitRsmu" => smu::set_ppt_limit_rsmu(value as f64),
            "VrmCurrentMp1" => smu::set_vrm_current_mp1(value as u32),
            "VrmCurrentRsmu" => smu::set_vrm_current_rsmu(value as u32),
            "EdcLimitMp1" => smu::set_edc_limit_mp1(value as u32),
            "EdcLimitRsmu" => smu::set_edc_limit_rsmu(value as u32),
            "TempLimitMp1" => smu::set_temp_limit_mp1(value as u32),
            "TempLimitRsmu" => smu::set_temp_limit_rsmu(value as u32),
            "PboScalar" => smu::set_pbo_scalar(value as u32),
            "OcClk" => smu::set_oc_clk(value as i32),
            "OcVolt" => smu::set_oc_volt(value as u32),
            _ => continue,
        };
        match res {
            Ok(()) => smu_ok += 1,
            Err(e) => {
                smu_fail += 1;
                eprintln!("[selfstart] SMU {key}={value} 失败: {e}");
            }
        }
    }
    if smu_ok > 0 || smu_fail > 0 {
        parts.push(format!("SMU: 成功 {smu_ok} / 失败 {smu_fail}"));
    }

    // Curve Optimizer 开机写入
    if extra_bool(&cfg, "App", "BootSetRyzenSmuCurveOptimizerAll") {
        if extra_bool(&cfg, "App", "BootSetRyzenSmuCurveOptimizerPerCore") {
            let list = extra_i64_list(&cfg, "Smu", "CurveOptimizerPerCore");
            for (i, v) in list.iter().enumerate() {
                if let Err(e) = smu::set_curve_optimizer_per_core(i as u32, *v as i32) {
                    eprintln!("[selfstart] Curve Optimizer 核心 {i} 失败: {e}");
                }
            }
            if !list.is_empty() {
                parts.push(format!("Curve Optimizer: {} 核", list.len()));
            }
        } else {
            let v = extra_i64(&cfg, "Smu", "CurveOptimizerAll").unwrap_or(0) as i32;
            if let Err(e) = smu::set_curve_optimizer_all(v) {
                eprintln!("[selfstart] Curve Optimizer {v} 失败: {e}");
            } else {
                parts.push(format!("Curve Optimizer: {v}"));
            }
        }
    }

    // 键盘渐变灯
    if extra_bool(&cfg, "App", "BootKeyboardGradient") {
        let g = { rstate(state).kb_gradient.clone() };
        match g.start() {
            Ok(()) => parts.push("键盘渐变灯: 已启动".to_string()),
            Err(e) => parts.push(format!("键盘渐变灯失败: {e}")),
        }
    }

    if parts.is_empty() {
        "没有需要应用的开机策略".to_string()
    } else {
        format!("开机策略已应用（{}）", parts.join(" / "))
    }
}

fn finish_result(ok_: bool, msg: String, data: Value) -> Result<(String, Value), String> {
    if ok_ {
        Ok((msg, data))
    } else {
        Err(msg)
    }
}

/// 高危字段护栏：`Battery.AllowWrite` 由 false→true 仅允许进程内受信调用（GUI 用户点击开关后的保存）；
/// 来自 TCP 的 SetConfig / ImportConfig 直接拒绝，避免绕过界面确认流程获得电池 EC 写入能力。
fn guard_battery_allow_write(old: &config::Config, new: &config::Config) -> Result<(), String> {
    let was = extra_get(old, "Battery", "AllowWrite")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let now = extra_get(new, "Battery", "AllowWrite")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if now && !was {
        return Err("允许写入电池需通过 Battery.Enable 确认流程".to_string());
    }
    Ok(())
}

/// 进程内直调分发（宿主/GUI 经 `rpc_json`，视为可信来源）。
fn dispatch(state: &State, method: &str, params: &Value) -> Result<(String, Value), String> {
    dispatch_with_origin(state, method, params, true)
}

/// `trusted=false` 表示请求来自本地 TCP（需鉴权，且不能通过 SetConfig/ImportConfig 把
/// `Battery.AllowWrite` 由 false 提权为 true，必须由界面内用户操作）。
fn dispatch_with_origin(
    state: &State,
    method: &str,
    params: &Value,
    trusted: bool,
) -> Result<(String, Value), String> {
    match method {
        "System.Ping" => ok(
            "pong",
            json!({
                "Version": config_version(&rstate(state).cfg),
                "Admin": win::is_admin(),
                "ConfigPath": config::config_path().to_string_lossy(),
                "UptimeMs": unsafe { win::GetTickCount64() },
                "SmuFamily": smu::family_label(),
            }),
        ),
        "System.SelfStart" => {
            let msg = run_self_start(state);
            ok(&msg, Value::Null)
        }
        "System.Shutdown" => {
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(150));
                std::process::exit(0);
            });
            ok("正在退出", Value::Null)
        }
        // ===== 传感器 =====
        "Sensor.GetSnapshot" => {
            let (_, json_text) = cached_snapshot(state)?;
            let v: Value = serde_json::from_str(&json_text).map_err(|e| e.to_string())?;
            ok("获取成功", v)
        }
        // ===== CPU =====
        "CPU.SetCpuLongPower" | "CPU.SetCpuShortPower" | "CPU.SetCPUTempWall" => {
            let raw = param_i64(
                params,
                &["Value", "value", "lp", "sp", "tw", "watts", "Watts", "celsius"],
            )
            .ok_or("缺少参数 Value")?;
            let v = if method == "CPU.SetCPUTempWall" {
                checked_i64(raw, 50, 110, "温度墙")? as u8
            } else {
                checked_i64(raw, 1, 255, "CPU 功耗")? as u8
            };
            if method == "CPU.SetCpuLongPower" {
                firmware::set_cpu_long_power(v)?;
                ok(&format!("CPU 长期功率已设置为 {v} W"), Value::Null)
            } else if method == "CPU.SetCpuShortPower" {
                firmware::set_cpu_short_power(v)?;
                ok(&format!("CPU 短期功率已设置为 {v} W"), Value::Null)
            } else {
                firmware::set_cpu_temp_wall(v)?;
                ok(&format!("CPU 温度墙已设置为 {v} ℃"), Value::Null)
            }
        }
        "CPU.GetCPUThermometer" => {
            let snap = cached_snapshot(state)?.0;
            let temp = snap.cpu.temperature;
            if temp > 0 {
                ok("读取成功", json!(temp))
            } else {
                err_or_ok("读取成功", json!(temp))
            }
        }
        "CPU.GetCpuUsage" => {
            let snap = cached_snapshot(state)?.0;
            ok("获取成功", json!(snap.cpu.usage))
        }
        "CPU.GetCpuFrequency" => {
            let snap = cached_snapshot(state)?.0;
            ok("获取成功", json!(snap.cpu.frequency_mhz))
        }
        "CPU.GetCpuInfo" => {
            let id = cpu::identity();
            ok(
                "获取成功",
                json!({
                    "Name": if id.name.is_empty() { "Unknown".to_string() } else { id.name },
                    "Cores": id.cores,
                    "Threads": id.threads,
                    "BaseFreqMhz": id.base_mhz,
                }),
            )
        }
        "CPU.GetPhysicalCoreCount" => ok("获取成功", json!(cpu::identity().cores)),
        "CPU.GetCoreTopology" => ok("获取成功", extras::core_topology()),
        "CPU.GetCpuVoltage" => {
            let snap = cached_snapshot(state)?.0;
            let v = if snap.cpu.voltage > 0.0 {
                snap.cpu.voltage
            } else {
                cpupower::cpu_voltage_v()
            };
            if v > 0.0 {
                ok("获取成功", json!(v))
            } else {
                Err("CPU 电压不可用".to_string())
            }
        }
        "CPU.GetCpuPower" => {
            let snap = cached_snapshot(state)?.0;
            let p = if snap.cpu.package_power > 0.0 {
                snap.cpu.package_power
            } else {
                cpupower::package_power_w()
            };
            if p > 0.0 {
                ok("获取成功", json!(p))
            } else {
                Err("CPU 功耗传感器不可用".to_string())
            }
        }
        // ===== NvidiaGpu =====
        "NvidiaGpu.LockGpuClockRange" => {
            let min = param_i64(params, &["MinFreq", "minFreq", "min", "Min"])
                .ok_or("缺少参数 MinFreq")?;
            let max = param_i64(params, &["MaxFreq", "maxFreq", "max", "Max"])
                .ok_or("缺少参数 MaxFreq")?;
            control::lock_gpu_core(min.max(0) as u32, max.max(0) as u32)?;
            ok(&format!("已锁定 GPU 核心频率 {min}~{max} MHz"), Value::Null)
        }
        "NvidiaGpu.ResetGpuClock" => {
            control::reset_gpu_core()?;
            ok("已解除 GPU 核心频率锁定", Value::Null)
        }
        "NvidiaGpu.LockMemoryClockRange" => {
            let min = param_i64(params, &["MinFreq", "minFreq", "min", "Min"])
                .ok_or("缺少参数 MinFreq")?;
            let max = param_i64(params, &["MaxFreq", "maxFreq", "max", "Max"])
                .ok_or("缺少参数 MaxFreq")?;
            control::lock_gpu_memory(min.max(0) as u32, max.max(0) as u32)?;
            ok(&format!("已锁定显存频率 {min}~{max} MHz"), Value::Null)
        }
        "NvidiaGpu.ResetMemoryClock" => {
            control::reset_gpu_memory()?;
            ok("已解除显存频率锁定", Value::Null)
        }
        "NvidiaGpu.GetGpuName" => ok("获取成功", json!(nvml::global()?.device_name(gpu_index(params))?)),
        "NvidiaGpu.GetGpuDriverVersion" => ok("获取成功", json!(nvml::global()?.driver_version()?)),
        "NvidiaGpu.GetGpuDriverDate" => ok("获取成功", json!(get_gpu_driver_date()?)),
        "NvidiaGpu.GetGpuMemoryTotal" => {
            let (total_mb, _, _, _) = nvml::global()?.memory_info(gpu_index(params))?;
            ok("获取成功", json!(format!("{} MiB", total_mb.round() as u64)))
        }
        "NvidiaGpu.GetGpuBusWidth" => {
            let (_, width) = nvml::global()?.pcie_link(gpu_index(params))?;
            ok("获取成功", json!(format!("x{}", width)))
        }
        "NvidiaGpu.GetGpuUtilization" => {
            let (u, _) = nvml::global()?.utilization(gpu_index(params))?;
            ok("获取成功", json!(u))
        }
        "NvidiaGpu.GetGpuMemoryUtilization" => {
            let (_, m) = nvml::global()?.utilization(gpu_index(params))?;
            ok("获取成功", json!(m))
        }
        "NvidiaGpu.GetGpuCoreClock" => ok(
            "获取成功",
            json!(nvml::global()?.core_clock(gpu_index(params))?),
        ),
        "NvidiaGpu.GetGpuMemoryClock" => ok(
            "获取成功",
            json!(nvml::global()?.memory_clock(gpu_index(params))?),
        ),
        "NvidiaGpu.GetGpuTemperature" => ok(
            "获取成功",
            json!(nvml::global()?.temperature(gpu_index(params))?),
        ),
        "NvidiaGpu.GetGpuFanSpeed" => {
            let idx = gpu_index(params);
            if let Ok(f) = firmware::get_fan_speeds() {
                if f.gpu_rpm > 0 && f.gpu_rpm < 6800 {
                    return ok("获取成功", json!(f.gpu_rpm));
                }
            }
            match nvml::global().and_then(|n| n.fan_percent(idx)) {
                Ok(pct) => {
                    let rpm = (pct as f64 / 100.0 * 6800.0).round() as i64;
                    ok("获取成功", json!(rpm))
                }
                Err(e) => Err(format!(
                    "GPU 风扇转速不可用（固件读取需管理员权限；NVML: {e}）"
                )),
            }
        }
        "NvidiaGpu.GetGpuPower" => {
            let p = nvml::global()?.power_usage_w(gpu_index(params))?;
            ok("获取成功", json!((p * 10.0).round() / 10.0))
        }
        "NvidiaGpu.GetGpuCoreClockRange" => {
            let max = nvml::global()?
                .max_sm_clock(gpu_index(params))
                .unwrap_or(3105)
                .max(300);
            ok(
                "获取成功",
                json!({ "Min": 300, "Max": max, "NominalBoost": max, "DriverMax": max }),
            )
        }
        "NvidiaGpu.GetGpuMemoryClockRange" => {
            let max = nvml::global()?
                .max_mem_clock(gpu_index(params))
                .unwrap_or(10000)
                .max(500);
            let min = max.saturating_sub(2000).max(0);
            ok("获取成功", json!({ "Min": min, "Max": max }))
        }
        "NvidiaGpu.LockGpuClock" => {
            let freq = param_i64(params, &["freq", "Freq", "frequency", "Frequency"])
                .ok_or("缺少参数 freq")?
                .max(0) as u32;
            let idx = gpu_index(params);
            let max = nvml::global()?
                .max_sm_clock(idx)
                .unwrap_or(freq.max(300))
                .max(freq);
            nvml::global()?.set_gpu_locked_clocks(idx, freq, max)?;
            ok(
                &format!("GPU 最低频率已限制为 {freq} MHz (睿频不受限)"),
                Value::Null,
            )
        }
        "NvidiaGpu.LockMemoryClock" => {
            let freq = param_i64(params, &["freq", "Freq", "frequency", "Frequency"])
                .ok_or("缺少参数 freq")?
                .max(0) as u32;
            let idx = gpu_index(params);
            let max = nvml::global()?
                .max_mem_clock(idx)
                .unwrap_or(freq.max(500))
                .max(freq);
            nvml::global()?.set_memory_locked_clocks(idx, freq, max)?;
            ok(
                &format!("显存最低频率已限制为 {freq} MHz (睿频不受限)"),
                Value::Null,
            )
        }
        "NvidiaGpu.GetGpuCurveCapabilities" => {
            let idx = param_i64(params, &["gpuIndex", "GpuIndex", "index", "Index"]).map(|v| v as i32);
            let (m, d) = nvcurve::get_gpu_curve_capabilities(idx)?;
            ok(&m, d)
        }
        "NvidiaGpu.GetGpuCurveStatus" => {
            let idx = param_i64(params, &["gpuIndex", "GpuIndex", "index", "Index"]).map(|v| v as i32);
            let (m, d) = nvcurve::get_gpu_curve_status(idx)?;
            ok(&m, d)
        }
        "NvidiaGpu.SetGpuOffsets" => {
            let core = param_i64(params, &["coreOffsetMhz", "CoreOffsetMhz", "coreOffset", "core"])
                .ok_or("缺少参数 coreOffsetMhz")? as i32;
            let mem = param_i64(params, &["memoryOffsetMhz", "MemoryOffsetMhz", "memoryOffset", "memory"])
                .ok_or("缺少参数 memoryOffsetMhz")? as i32;
            let idx = param_i64(params, &["gpuIndex", "GpuIndex", "index", "Index"]).map(|v| v as i32);
            let (m, d) = nvcurve::set_gpu_offsets(core, mem, idx)?;
            ok(&m, d)
        }
        "NvidiaGpu.ResetGpuCurve" => {
            let idx = param_i64(params, &["gpuIndex", "GpuIndex", "index", "Index"]).map(|v| v as i32);
            let (m, d) = nvcurve::reset_gpu_curve(idx)?;
            ok(&m, d)
        }
        // ===== 旧 GPU 模式 / 性能模式 / 灯控 / 键盘 =====
        "GPU.Get" => ok("获取成功", json!(firmware::get_gpu_mode()?)),
        "GPU.Set" => {
            let mode = param_i64(params, &["mode", "Mode", "value", "Value"])
                .ok_or("缺少参数 Mode")?
                .clamp(0, 255) as u8;
            firmware::set_gpu_mode(mode)?;
            ok("设置成功", Value::Null)
        }
        "PerformanceMode.Get" => ok("获取成功", json!(firmware::get_system_per_mode()?)),
        "PerformanceMode.Set" => {
            let mode = param_i64(params, &["mode", "Mode", "value", "Value"])
                .ok_or("缺少参数 Mode")?
                .clamp(0, 255) as u8;
            firmware::set_system_per_mode(mode)?;
            ok("设置成功", Value::Null)
        }
        "LogoLight.Get" => {
            let v = firmware::get_ambient_light()?;
            if v == 1 {
                ok("LOGO灯打开状态", Value::Null)
            } else {
                Err("LOGO灯关闭状态".to_string())
            }
        }
        "LogoLight.Set" => {
            let v = param_i64(params, &["state", "State", "value", "Value"])
                .ok_or("缺少参数 State")?
                .clamp(0, 255) as u8;
            firmware::set_ambient_light(v)?;
            ok("设置成功", Value::Null)
        }
        "Keyboard.GetColor" => {
            let (r, g, b) = firmware::get_rgb_color()?;
            ok("获取成功", json!({ "red": r, "green": g, "blue": b }))
        }
        "Keyboard.SetColor" => {
            let r = param_i64(params, &["r", "R", "red", "Red"]).ok_or("缺少参数 r")?;
            let g = param_i64(params, &["g", "G", "green", "Green"]).ok_or("缺少参数 g")?;
            let b = param_i64(params, &["b", "B", "blue", "Blue"]).ok_or("缺少参数 b")?;
            firmware::set_rgb_color(
                r.clamp(0, 255) as u8,
                g.clamp(0, 255) as u8,
                b.clamp(0, 255) as u8,
            )?;
            ok("设置成功", Value::Null)
        }
        "Keyboard.GetLightBrightness" => ok("获取成功", json!(firmware::get_rgb_brightness()?)),
        "Keyboard.SetLightBrightness" => {
            let br = param_i64(
                params,
                &["br", "Br", "brightness", "Brightness", "value", "Value"],
            )
            .ok_or("缺少参数 br")?
            .clamp(0, 255) as u8;
            firmware::set_rgb_brightness(br)?;
            ok("设置成功", Value::Null)
        }
        "KeyboardGradient.Start" => {
            let g = { rstate(state).kb_gradient.clone() };
            g.start()?;
            ok("键盘渐变灯已启动", Value::Null)
        }
        "KeyboardGradient.Stop" => {
            let g = { rstate(state).kb_gradient.clone() };
            g.stop()?;
            ok("键盘渐变灯已停止", Value::Null)
        }
        "KeyboardGradient.IsRunning" => {
            let g = { rstate(state).kb_gradient.clone() };
            let running = g.is_running();
            ok(
                if running {
                    "键盘渐变灯正在运行"
                } else {
                    "键盘渐变灯没有在运行中"
                },
                json!(running),
            )
        }
        // ===== Power =====
        "Power.SetCPUMaxFrequency" => {
            let mhz = checked_i64(
                param_i64(params, &["Mhz", "mhz", "Frequency"]).ok_or("缺少参数 Mhz")?,
                0,
                6000,
                "最大频率",
            )? as u32;
            control::set_cpu_max_frequency(mhz)?;
            ok(&format!("CPU 最大频率已限制为 {mhz} MHz"), Value::Null)
        }
        "Power.EnableTurbo" => {
            control::set_cpu_turbo(true)?;
            ok("睿频已开启", Value::Null)
        }
        "Power.DisableTurbo" => {
            control::set_cpu_turbo(false)?;
            ok("睿频已禁用", Value::Null)
        }
        // ===== Scene / PowerLink =====
        "Scene.Apply" => {
            let name = param_str(params, &["Name", "name", "Scene", "scene"]).ok_or("缺少参数 Name")?;
            let mut cfg = (*{ rstate(state).cfg.clone() }).clone();
            let msg = control::apply_scene(&mut cfg, &name)?;
            let _ = apply_new_config(state, cfg, false);
            ok(&msg, Value::Null)
        }
        "PowerLink.Apply" => {
            let on_ac = param_bool(params, &["OnAc", "onAc"]).ok_or("缺少参数 OnAc")?;
            let mut cfg = (*{ rstate(state).cfg.clone() }).clone();
            let msg = control::apply_power_link(&mut cfg, on_ac)?;
            let _ = apply_new_config(state, cfg, false);
            ok(&msg, Value::Null)
        }
        // ===== Config =====
        "Config.Reload" => {
            let cfg = config::load()?;
            apply_new_config(state, cfg, false)?;
            ok("配置已从磁盘重新加载", Value::Null)
        }
        "Config.Get" | "ConfigCtrl.GetConfig" => {
            let cfg = { rstate(state).cfg.clone() };
            Ok((
                "获取成功".to_string(),
                serde_json::to_value(&*cfg).map_err(|e| e.to_string())?,
            ))
        }
        "ConfigCtrl.SetConfig" => {
            let val = params
                .get("configJson")
                .or_else(|| params.get("config"))
                .or_else(|| params.get("Config"))
                .or_else(|| params.get("json"))
                .or_else(|| params.as_array().and_then(|a| a.first()))
                .ok_or("缺少参数 configJson")?;
            let mut cfg: config::Config = if let Some(s) = val.as_str() {
                serde_json::from_str(s).map_err(|e| format!("配置数据无效: {e}"))?
            } else {
                serde_json::from_value(val.clone()).map_err(|e| format!("配置数据无效: {e}"))?
            };
            cfg.normalize();
            if !trusted {
                let old = { rstate(state).cfg.clone() };
                guard_battery_allow_write(&old, &cfg)?;
            }
            apply_new_config(state, cfg, true)?;
            ok("保存成功", Value::Null)
        }
        "ConfigCtrl.ExportConfig" => {
            let cfg = { rstate(state).cfg.clone() };
            let text = serde_json::to_string_pretty(&*cfg).map_err(|e| e.to_string())?;
            let path = if let Some(p) = param_str(params, &["path", "Path", "file", "filePath"]) {
                rpc_exports_path(&p, "导出")?.to_string_lossy().into_owned()
            } else {
                let dt = win::format_local_datetime(win::now_unix_ms());
                let digits: String = dt.chars().filter(|c| c.is_ascii_digit()).collect();
                let stamp = if digits.len() >= 14 {
                    format!("{}-{}", &digits[0..8], &digits[8..12])
                } else {
                    digits
                };
                let default_name = format!("JiaoLongControl-config-{stamp}.json");
                match extras::save_file_dialog("导出 JiaoLongControl 配置", &default_name, "json") {
                    Some(p) => p,
                    None => return Err("已取消导出".to_string()),
                }
            };
            std::fs::write(&path, text.as_bytes()).map_err(|e| format!("导出配置失败: {e}"))?;
            Ok((format!("已导出配置: {path}"), json!(path)))
        }
        "ConfigCtrl.ImportConfig" => {
            let path = if let Some(p) = param_str(params, &["path", "Path", "file", "filePath"]) {
                rpc_exports_path(&p, "导入")?.to_string_lossy().into_owned()
            } else {
                match extras::open_file_dialog("导入 JiaoLongControl 配置") {
                    Some(p) => p,
                    None => return Err("已取消导入".to_string()),
                }
            };
            if let Ok(meta) = std::fs::metadata(&path) {
                if meta.len() > 2 * 1024 * 1024 {
                    return Err("配置文件过大 (>2MB)，已拒绝导入".to_string());
                }
            }
            let text = std::fs::read_to_string(&path)
                .map_err(|e| format!("读取导入文件失败: {e}"))?;
            if text.len() > 2 * 1024 * 1024 {
                return Err("配置文件过大 (>2MB)，已拒绝导入".to_string());
            }
            let mut cfg: config::Config =
                serde_json::from_str(&text).map_err(|e| format!("读取导入配置失败: {e}"))?;
            cfg.normalize();
            if !trusted {
                let old = { rstate(state).cfg.clone() };
                guard_battery_allow_write(&old, &cfg)?;
            }
            save_cfg(&cfg)?;
            apply_new_config(state, cfg.clone(), false)?;
            ok(
                &format!(
                    "已导入配置：CPU 档位 {} 个 / 场景 {} 个 / 风扇方案 {} 个",
                    cfg.cpu.profiles.len(),
                    cfg.scenes.scenes.len(),
                    cfg.fan.profiles.len()
                ),
                Value::Null,
            )
        }
        // ===== Telemetry / TempAlert =====
        "Telemetry.GetHistory" => {
            let g = rstate(state);
            let cfg = g.cfg.telemetry.clone();
            let total = g.telemetry.len();
            let start = total.saturating_sub(150);
            let samples: Vec<&TelemetrySample> = g.telemetry.iter().skip(start).collect();
            ok(
                "获取成功",
                json!({
                    "Enabled": cfg.enabled,
                    "IntervalMs": cfg.interval_ms,
                    "Capacity": cfg.capacity,
                    "Total": total,
                    "Samples": samples,
                }),
            )
        }
        "Telemetry.Clear" => {
            wstate(state).telemetry.clear();
            ok("已清空遥测记录", Value::Null)
        }
        "Telemetry.ExportCsv" => {
            let samples: Vec<TelemetrySample> = {
                let g = rstate(state);
                g.telemetry.iter().cloned().collect()
            };
            if samples.is_empty() {
                return Err("还没有可导出的遥测数据".to_string());
            }
            let mut csv = String::with_capacity(samples.len() * 96 + 128);
            csv.push_str("时间,CPU温度(℃),CPU功耗(W),CPU使用率(%),CPU频率(MHz),CPU电压(V),GPU温度(℃),GPU功耗(W),GPU使用率(%),GPU核心频率(MHz),显存频率(MHz),GPU风扇(RPM),CPU风扇(RPM),电量(%),电源\n");
            for s in &samples {
                let time = win::format_local_datetime(s.t * 1000);
                csv.push_str(&format!(
                    "{},{},{:.1},{},{},{:.3},{},{:.1},{},{},{},{},{},{},{}\n",
                    time,
                    s.cpu_temp,
                    s.cpu_power,
                    s.cpu_usage,
                    s.cpu_freq,
                    s.cpu_volt,
                    s.gpu_temp,
                    s.gpu_power,
                    s.gpu_usage,
                    s.gpu_core_clock,
                    s.gpu_mem_clock,
                    s.gpu_fan,
                    s.cpu_fan,
                    s.soc,
                    if s.on_ac { "AC" } else { "电池" }
                ));
            }
            let path = extras::export_csv("telemetry-history", &csv)?;
            Ok(("导出成功".to_string(), json!(path)))
        }
        "TempAlert.GetState" => {
            let g = rstate(state);
            let c = &g.cfg.temp_alert;
            ok(
                "获取成功",
                json!({
                    "Enabled": c.enabled,
                    "OsdEnabled": c.osd_enabled,
                    "Hysteresis": c.hysteresis,
                    "Limits": {
                        "CpuLimit": c.cpu_limit,
                        "GpuLimit": c.gpu_limit,
                        "VrmLimit": c.vrm_limit,
                        "SsdLimit": c.ssd_limit,
                    },
                    "Readings": g.readings,
                    "History": g.alert_history(),
                }),
            )
        }
        "TempAlert.ClearHistory" => {
            let mut g = wstate(state);
            g.incidents.clear();
            g.active = [None, None, None, None];
            save_alert_history(&g);
            ok("已清空温度预警历史", Value::Null)
        }
        "TempAlert.ExportCsv" => {
            let history = { rstate(state).alert_history() };
            let now_ms = win::now_unix_ms();
            let mut csv = String::new();
            csv.push_str("开始时间,结束时间,持续时间(秒),部件,峰值温度(℃),预警阈值(℃),状态\r\n");
            for h in &history {
                let ongoing = h.ended_at == 0;
                let end = if ongoing { now_ms } else { h.ended_at };
                let secs = ((end - h.started_at) / 1000).max(0);
                let start_text = win::format_local_datetime(h.started_at);
                let end_text = if ongoing { String::new() } else { win::format_local_datetime(h.ended_at) };
                csv.push_str(&format!(
                    "{},{},{},{},{:.1},{:.0},{}\r\n",
                    start_text,
                    end_text,
                    secs,
                    h.label,
                    h.peak,
                    h.limit,
                    if ongoing { "进行中" } else { "已恢复" }
                ));
            }
            let path = extras::export_csv("temp-alert-history", &csv)?;
            ok("导出成功", json!(path))
        }
        // ===== Fan =====
        "Fan.GetLockState" => {
            let locked = rstate(state).fan_locked;
            ok("获取成功", json!({ "Locked": locked }))
        }
        "Fan.GetFanSpeed" => {
            let f = firmware::get_fan_speeds()?;
            ok(
                "获取成功",
                json!({ "CPUFanSpeed": f.cpu_rpm, "GPUFanSpeed": f.gpu_rpm }),
            )
        }
        "Fan.SetFanSpeed" => {
            let speed = checked_i64(
                param_i64(
                    params,
                    &["FanSpeed", "fanSpeed", "Value", "value", "speed", "Speed"],
                )
                .ok_or("缺少参数 FanSpeed")?,
                0,
                68,
                "风扇档位",
            )? as u8;
            control::set_fan_speed_byte(speed)?;
            wstate(state).fan_locked = true;
            ok("设置成功", Value::Null)
        }
        "Fan.RemoveFanSpeed" => {
            control::remove_fan_speed()?;
            wstate(state).fan_locked = false;
            ok("设置成功", Value::Null)
        }
        // ===== AutoFan =====
        "AutoFan.Start" => {
            let af = { rstate(state).autofan.clone() };
            let was_running = af.is_running();
            let s = state.clone();
            let msg = af.start(move || {
                let g = s.read().unwrap_or_else(|e| e.into_inner());
                g.cfg.clone()
            })?;
            if !was_running {
                wstate(state).fan_locked = false;
            }
            ok(&msg, Value::Null)
        }
        "AutoFan.Stop" => {
            let af = { rstate(state).autofan.clone() };
            let msg = af.stop()?;
            ok(&msg, Value::Null)
        }
        "AutoFan.IsRunning" => {
            let af = { rstate(state).autofan.clone() };
            let running = af.is_running();
            ok(
                if running {
                    "自动风扇控制正在运行"
                } else {
                    "自动风扇控制没有在运行中"
                },
                json!(running),
            )
        }
        "AutoFan.GetAdaptiveState" => {
            let (af, cfg) = {
                let g = rstate(state);
                (g.autofan.clone(), g.cfg.clone())
            };
            let status = af.adaptive_state(&cfg);
            Ok((
                "获取成功".to_string(),
                serde_json::to_value(&status).map_err(|e| e.to_string())?,
            ))
        }
        "AutoFan.ResetAdaptive" => {
            let af = { rstate(state).autofan.clone() };
            af.reset_adaptive();
            ok("学习数据已重置, 已回到原始曲线", Value::Null)
        }
        // ===== Battery =====
        "Battery.GetHealth" => {
            let h = hwinfo::battery_health();
            Ok((
                "获取成功".to_string(),
                serde_json::to_value(&h).map_err(|e| e.to_string())?,
            ))
        }
        "Battery.GetStatus" => {
            let cfg = battery::batt_cfg(&rstate(state).cfg);
            let b = { rstate(state).battery.clone() };
            let (ok_, msg, data) = b.get_status(&cfg);
            finish_result(ok_, msg, data)
        }
        "Battery.Enable" => {
            let low = param_i64(params, &["low", "Low"]).ok_or("缺少参数 low")? as i32;
            let high = param_i64(params, &["high", "High"]).ok_or("缺少参数 high")? as i32;
            let allow = param_bool(params, &["allowInitialDischarge", "AllowInitialDischarge"]).unwrap_or(false);
            let cfg = battery::batt_cfg(&rstate(state).cfg);
            let b = { rstate(state).battery.clone() };
            let (ok_, msg, data) = b.enable(low, high, allow, &cfg);
            finish_result(ok_, msg, data)
        }
        "Battery.Disable" => {
            let cfg = battery::batt_cfg(&rstate(state).cfg);
            let b = { rstate(state).battery.clone() };
            let (ok_, msg, data) = b.disable(&cfg);
            finish_result(ok_, msg, data)
        }
        "Battery.Pause" => {
            let cfg = battery::batt_cfg(&rstate(state).cfg);
            let b = { rstate(state).battery.clone() };
            let (ok_, msg, data) = b.pause(&cfg);
            finish_result(ok_, msg, data)
        }
        "Battery.Resume" => {
            let cfg = battery::batt_cfg(&rstate(state).cfg);
            let b = { rstate(state).battery.clone() };
            let (ok_, msg, data) = b.resume(&cfg);
            finish_result(ok_, msg, data)
        }
        "Battery.ChargeToFullOnce" => {
            let cfg = battery::batt_cfg(&rstate(state).cfg);
            let b = { rstate(state).battery.clone() };
            let (ok_, msg, data) = b.charge_to_full_once(&cfg);
            finish_result(ok_, msg, data)
        }
        "Battery.CancelFullChargeOnce" => {
            let allow = param_bool(params, &["allowHighSoc", "AllowHighSoc"]).unwrap_or(false);
            let cfg = battery::batt_cfg(&rstate(state).cfg);
            let b = { rstate(state).battery.clone() };
            let (ok_, msg, data) = b.cancel_full_charge_once(allow, &cfg);
            finish_result(ok_, msg, data)
        }
        "Battery.ResetChannel" => {
            let cfg = battery::batt_cfg(&rstate(state).cfg);
            let b = { rstate(state).battery.clone() };
            let (ok_, msg, data) = b.reset_channel(&cfg);
            finish_result(ok_, msg, data)
        }
        "Battery.GetDiagnostics" => {
            let cfg = battery::batt_cfg(&rstate(state).cfg);
            let b = { rstate(state).battery.clone() };
            let (ok_, msg, data) = b.get_diagnostics(&cfg);
            finish_result(ok_, msg, data)
        }
        "Battery.GetPowerHistory" => {
            let b = { rstate(state).battery.clone() };
            let (ok_, msg, data) = b.get_power_history();
            finish_result(ok_, msg, data)
        }
        "Battery.GetBatteryHistory" => {
            let b = { rstate(state).battery.clone() };
            let (ok_, msg, data) = b.get_battery_history();
            finish_result(ok_, msg, data)
        }
        "Battery.ClearBatteryHistory" => {
            let b = { rstate(state).battery.clone() };
            let (ok_, msg, data) = b.clear_battery_history();
            finish_result(ok_, msg, data)
        }
        // ===== SystemInfo =====
        "SystemInfo.GetSystemOverview" => ok("获取成功", extras::system_overview()),
        "SystemInfo.OpenUrl" => {
            let url = param_str(params, &["url", "Url"]).ok_or("缺少参数 url")?;
            extras::open_url(&url)?;
            ok("已打开浏览器", Value::Null)
        }
        "SystemInfo.GetStorageInfo" => {
            let snap = cached_snapshot(state)?.0;
            let mem = &snap.storage.memory;
            let disks: Vec<Value> = snap
                .storage
                .disks
                .iter()
                .map(|d| {
                    json!({
                        "Name": d.name,
                        "Label": d.label,
                        "TotalBytes": d.total_bytes,
                        "UsedBytes": d.used_bytes,
                        "Percent": d.percent,
                    })
                })
                .collect();
            ok(
                "获取成功",
                json!({
                    "Memory": {
                        "TotalBytes": mem.total_bytes,
                        "UsedBytes": mem.used_bytes,
                        "AvailableBytes": mem.available_bytes,
                        "Percent": mem.percent,
                        "PageFileTotalBytes": mem.page_file_total_bytes,
                        "PageFileUsedBytes": mem.page_file_used_bytes,
                        "PageFilePercent": mem.page_file_percent,
                    },
                    "Disks": disks,
                }),
            )
        }
        "SystemInfo.GetPowerStatus" => {
            let p = sys::power_status();
            ok(
                "获取成功",
                json!({
                    "Known": p.known,
                    "OnAc": p.on_ac,
                    "HasBattery": p.has_battery,
                    "BatteryPercent": if p.has_battery { p.battery_percent as i32 } else { -1 },
                }),
            )
        }
        // ===== AutoStart =====
        "AutoStart.Enable" => {
            extras::autostart_enable()?;
            ok("已启用开机自启", json!(true))
        }
        "AutoStart.Disable" => {
            extras::autostart_disable()?;
            ok("已禁用开机自启", json!(false))
        }
        "AutoStart.IsEnabled" => {
            let en = extras::autostart_is_enabled();
            ok(if en { "开机自启已启用" } else { "开机自启未启用" }, json!(en))
        }
        // ===== Status =====
        "Status.GetStatus" => {
            let snap = cached_snapshot(state)?.0;
            let (cfg, af) = {
                let g = rstate(state);
                (g.cfg.clone(), g.autofan.clone())
            };
            let thrm_data = {
                let th = rstate(state).thrm.clone();
                let mut t = th.lock().unwrap_or_else(|e| e.into_inner());
                t.get_state(&cfg)
            };
            let full_once = {
                let b = rstate(state).battery.clone();
                b.full_charge_once_active()
            };
            let auto_running = af.is_running();
            let manual_locked = rstate(state).fan_locked;
            let owner = if auto_running {
                "auto"
            } else if manual_locked {
                "manual"
            } else {
                "ec"
            };
            let ec_ready = ec::global().is_ok();
            let (fail_streak, write_fail) = af.fail_stats();
            let last_err = af.last_error_text();
            let last_err = if last_err.is_empty() && !ec_ready {
                "EC 驱动未初始化，风扇控制不可用".to_string()
            } else {
                last_err
            };
            let last_tick = af.last_tick_unix();
            let uptime_ms = unsafe { win::GetTickCount64() } as i64;
            let boot = win::format_local_datetime(win::now_unix_ms() - uptime_ms);
            let c = &snap.charge_threshold;
            ok(
                "获取成功",
                json!({
                    "Version": config_version(&cfg),
                    "ControlOwner": owner,
                    "AutoRunning": auto_running,
                    "AdaptiveEnabled": cfg.fan.adaptive.enabled,
                    "ActiveProfile": cfg.fan.active_profile,
                    "FanCurveMerge": cfg.fan.fan_curve_merge,
                    "EcDriverReady": ec_ready,
                    "CpuTemp": snap.cpu.temperature,
                    "GpuTemp": snap.gpu.temperature as i32,
                    "CpuFanRpm": snap.fans.cpu_rpm,
                    "GpuFanRpm": snap.fans.gpu_rpm,
                    "ThrmPresent": thrm_data.get("DevicePresent").and_then(|v| v.as_bool()).unwrap_or(false),
                    "ThrmConnected": thrm_data.get("Connected").and_then(|v| v.as_bool()).unwrap_or(false),
                    "ThrmRunning": thrm_data.get("Running").and_then(|v| v.as_bool()).unwrap_or(false),
                    "ThrmName": thrm_data.get("DeviceName").and_then(|v| v.as_str()).unwrap_or(""),
                    "ChargeThresholdEnabled": c.enabled,
                    "ChargeLow": c.low,
                    "ChargeHigh": c.high,
                    "ChargePaused": c.paused,
                    "ChargeFullOnce": full_once,
                    "CpuTempSource": snap.cpu.temperature_source,
                    "LastError": last_err,
                    "LastErrorUtc": af.last_error_utc(),
                    "LastUpdateUtc": if last_tick > 0 { win::format_local_datetime(last_tick * 1000) } else { String::new() },
                    "SensorFailStreak": fail_streak,
                    "WriteFailCount": write_fail,
                    "FanLastError": "",
                    "BootTime": boot,
                    "UptimeSeconds": uptime_ms / 1000,
                }),
            )
        }
        // ===== Maintenance =====
        "Maintenance.ExportCsv" => {
            let file = param_str(params, &["fileName", "FileName", "name", "Name"]).unwrap_or_default();
            let content = param_str(params, &["content", "Content"]).ok_or("没有可导出的数据")?;
            let path = extras::export_csv(&file, &content)?;
            ok("导出成功", json!(path))
        }
        "Maintenance.CreateBackup" => {
            let data = extras::create_backup()?;
            ok("备份成功", data)
        }
        "Maintenance.ListBackups" => ok("获取成功", Value::Array(extras::list_backups())),
        "Maintenance.RestoreBackup" => {
            let name = param_str(params, &["name", "Name"]).unwrap_or_default();
            let (file_name, files) = extras::restore_backup(&name)?;
            if let Ok(cfg) = config::load() {
                apply_new_config(state, cfg, false)?;
            }
            ok(
                "已恢复配置，界面已刷新",
                json!({ "Name": file_name, "Files": files }),
            )
        }
        "Maintenance.RunDiagnostics" => {
            let snap = cached_snapshot(state)?.0;
            let admin = win::is_admin();
            let ec_ready = ec::global().is_ok();
            let cpu_ok = snap.cpu.temperature > 0;
            let gpu_ok = snap.gpu.temperature > 0.0;
            let fan_ok = snap.fans.cpu_rpm > 0 || snap.fans.gpu_rpm > 0;
            let pawnio = std::path::Path::new(r"C:/Program Files/PawnIO/PawnIOLib.dll").exists();
            let cfg_writable = {
                let dir = config::config_path();
                let dir = dir.parent().map(|p| p.to_path_buf()).unwrap_or_default();
                let probe = dir.join(".write-test");
                std::fs::create_dir_all(&dir).is_ok()
                    && std::fs::write(&probe, "ok").is_ok()
                    && std::fs::remove_file(&probe).is_ok()
            };
            let af = rstate(state).autofan.clone();
            let auto_err = af.last_error_text();
            let auto_running = af.is_running();
            let cfg = rstate(state).cfg.clone();
            let limits = ec::global().ok().and_then(|e| e.power_limits());
            let limits_desc = match limits {
                Some((c, f, t)) => format!(
                    "CSPL 持续功耗上限 {c} W / FPPT 短时功耗上限 {f} W / CTCL 临界温度 {t} ℃（EC 0x84F6–0x84F8）"
                ),
                None => "读取失败（EC 未就绪）".to_string(),
            };
            let checks = vec![
                json!({ "Name": "程序版本", "Ok": true, "Detail": format!("v{} (Rust 核心)", config_version(&cfg)) }),
                json!({ "Name": "管理员权限", "Ok": admin, "Detail": if admin { "已以管理员身份运行" } else { "未提权，风扇写入可能不可用" } }),
                json!({ "Name": "EC 风扇驱动", "Ok": ec_ready, "Detail": if ec_ready { "JiaoLongDriver64 已加载并初始化" } else { "未初始化" } }),
                json!({ "Name": "CPU 温度传感器", "Ok": cpu_ok, "Detail": if cpu_ok { format!("CPU 温度读数: {}℃", snap.cpu.temperature) } else { "CPU 温度读取失败或为 0".into() } }),
                json!({ "Name": "GPU 温度传感器", "Ok": gpu_ok, "Detail": if gpu_ok { format!("GPU 温度读数: {:.0}℃", snap.gpu.temperature) } else { "GPU 温度读取失败（无 NVIDIA 显卡或驱动未就绪）".into() } }),
                json!({ "Name": "风扇转速读取", "Ok": fan_ok, "Detail": if fan_ok { format!("CPU {} RPM / GPU {} RPM", snap.fans.cpu_rpm, snap.fans.gpu_rpm) } else { "风扇转速读取失败".into() } }),
                json!({ "Name": "EC 功耗/温度上限", "Ok": limits.is_some(), "Detail": limits_desc }),
                json!({ "Name": "PawnIO 运行时", "Ok": pawnio, "Detail": if pawnio { "已安装（Ryzen SMU 功能可用）" } else { "未安装（仅 Ryzen SMU 降压页面受影响）" } }),
                json!({ "Name": "配置目录可写", "Ok": cfg_writable, "Detail": config::config_path().to_string_lossy() }),
                json!({ "Name": "最近控制异常", "Ok": auto_err.is_empty(), "Detail": if auto_err.is_empty() { "无".to_string() } else { format!("{auto_err} ({})", af.last_error_utc()) } }),
                json!({ "Name": "自动风扇控制", "Ok": true, "Detail": if auto_running { "运行中（曲线接管）" } else { "未运行（原厂 EC 或手动锁定）" } }),
                json!({ "Name": "当前方案 / 学习", "Ok": true, "Detail": format!("方案「{}」，自适应学习: {}", cfg.fan.active_profile, if cfg.fan.adaptive.enabled { "开" } else { "关" }) }),
            ];
            let mut lines = vec![
                "JiaoLongControl 诊断报告 (Rust)".to_string(),
                format!("生成时间: {}", win::format_local_datetime(win::now_unix_ms())),
                "----------------------------------------".to_string(),
            ];
            for c in &checks {
                let name = c.get("Name").and_then(|v| v.as_str()).unwrap_or("");
                let is_ok = c.get("Ok").and_then(|v| v.as_bool()).unwrap_or(false);
                let detail = c.get("Detail").and_then(|v| v.as_str()).unwrap_or("");
                lines.push(format!("[{}] {}: {}", if is_ok { "OK" } else { "!!" }, name, detail));
            }
            lines.push("----------------------------------------".to_string());
            let summary = format!("{} 项检查", checks.len());
            let report_path = extras::export_diagnostics(&lines.join("\r\n")).unwrap_or_default();
            let report_text = lines.join("\r\n");
            ok(
                "诊断完成",
                json!({
                    "ReportPath": report_path,
                    "ReportText": report_text,
                    "Checks": checks,
                    "Summary": summary,
                }),
            )
        }
        "Maintenance.EcScan" => {
            // 纯只读：EC RAM 0x8410..0x841F 整块扫描 + 之前未接的 EC 方法探测（不写任何寄存器）
            let mut ec_error = String::new();
            let mut block: Vec<Value> = Vec::new();
            let mut wide: Vec<Value> = Vec::new();
            match ec::global() {
                Ok(e) => {
                    for (addr, val) in e.scan_temps_block() {
                        let (role, candidate) = match addr {
                            0x8410..=0x8413 => (format!("固件版本字节 {}", addr - 0x8410 + 1), false),
                            0x8414..=0x8416 => ("未文档化（保留）".to_string(), false),
                            0x8417 => ("TSR1（本机 0 = 未接）".to_string(), false),
                            0x8418..=0x841B => (
                                format!(
                                    "TSR{}（0x8418..0x841B 实测有效温度）",
                                    addr - 0x8417 + 1
                                ),
                                false,
                            ),
                            0x841C..=0x841F => (format!("TSR{}", addr - 0x841C + 6), false),
                            _ => (String::new(), false),
                        };
                        block.push(json!({
                            "Addr": addr,
                            "AddrHex": format!("0x{addr:04X}"),
                            "Value": val,
                            "ValueHex": val.map(|v| format!("0x{v:02X}")),
                            "Role": role,
                            "Candidate": candidate,
                        }));
                    }
                    // 宽范围只读扫描（0x8000..=0x85FF + 0xC800..=0xC8FF），仅非零项
                    for (a, v) in e.scan_wide() {
                        wide.push(json!({ "AddrHex": format!("0x{a:04X}"), "Value": v }));
                    }
                }
                Err(e) => ec_error = e,
            }
            let hex_bytes = |b: &[u8]| b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ");
            let thermometer = firmware::get_cpu_thermometer();
            let max_fan = firmware::get_max_fan_speed_raw();
            let kb_status = firmware::get_keyboard_status();
            let per_mode = firmware::get_system_per_mode();
            let fan_speeds = firmware::get_fan_speeds();
            let limits = ec::global().ok().and_then(|e| e.power_limits());
            let (tsr6, tsr7, tsr8, tsr9) = ec::global().map(|e| e.tsr_temps()).unwrap_or((-1, -1, -1, -1));
            let (tsr2, tsr3, tsr4, tsr5) = ec::global().map(|e| e.tsr_aux_temps()).unwrap_or((-1, -1, -1, -1));
            ok(
                "EC 只读扫描完成",
                json!({
                    "EcReady": ec_error.is_empty(),
                    "EcError": ec_error,
                    "Block": block,
                    "Wide": wide,
                    "CpuThermometer": thermometer.as_ref().ok().copied(),
                    "CpuThermometerError": thermometer.as_ref().err().cloned().unwrap_or_default(),
                    "MaxFanSpeedRaw": max_fan.as_ref().ok().map(|b| hex_bytes(b)).unwrap_or_default(),
                    "MaxFanSpeedError": max_fan.as_ref().err().cloned().unwrap_or_default(),
                    "KeyboardStatus": kb_status.as_ref().ok().copied(),
                    "KeyboardStatusError": kb_status.as_ref().err().cloned().unwrap_or_default(),
                    "SystemPerMode": per_mode.as_ref().ok().copied(),
                    "Tsr2": tsr2,
                    "Tsr3": tsr3,
                    "Tsr4": tsr4,
                    "Tsr5": tsr5,
                    "Tsr6": tsr6,
                    "Tsr7": tsr7,
                    "Tsr8": tsr8,
                    "Tsr9": tsr9,
                    "FanCpuRpm": fan_speeds.as_ref().map(|f| f.cpu_rpm).unwrap_or(0),
                    "FanGpuRpm": fan_speeds.as_ref().map(|f| f.gpu_rpm).unwrap_or(0),
                    "PowerLimitCspl": limits.map(|l| l.0),
                    "PowerLimitFppt": limits.map(|l| l.1),
                    "PowerLimitCtcl": limits.map(|l| l.2),
                    "FanError": fan_speeds.as_ref().err().cloned().unwrap_or_default(),
                }),
            )
        }
        // ===== RyzenSmu =====
        "RyzenSmu.SetStapmLimit" => {
            let v = checked_f64(
                param_f64(params, &["watts", "Watts", "value", "Value"]).ok_or("缺少参数 watts")?,
                0.0,
                200.0,
                "STAPM 功耗",
            )?;
            smu::set_stapm_limit(v)?;
            ok(&format!("STAPM Limit 已设置为 {v} W"), Value::Null)
        }
        "RyzenSmu.SetStapmTime" => {
            let v = checked_i64(param_i64(params, &["seconds", "Seconds", "value", "Value"]).ok_or("缺少参数 seconds")?, 0, 3600, "STAPM 时间")? as u32;
            smu::set_stapm_time(v)?;
            ok(&format!("STAPM Time 已设置为 {v} s"), Value::Null)
        }
        "RyzenSmu.SetFastLimit" => {
            let v = checked_f64(
                param_f64(params, &["watts", "Watts", "value", "Value"]).ok_or("缺少参数 watts")?,
                0.0,
                200.0,
                "Fast Limit 功耗",
            )?;
            smu::set_fast_limit(v)?;
            ok(&format!("Fast Limit 已设置为 {v} W"), Value::Null)
        }
        "RyzenSmu.SetSlowLimit" => {
            let v = checked_f64(
                param_f64(params, &["watts", "Watts", "value", "Value"]).ok_or("缺少参数 watts")?,
                0.0,
                200.0,
                "Slow Limit 功耗",
            )?;
            smu::set_slow_limit(v)?;
            ok(&format!("Slow Limit 已设置为 {v} W"), Value::Null)
        }
        "RyzenSmu.SetSlowTime" => {
            let v = checked_i64(param_i64(params, &["seconds", "Seconds", "value", "Value"]).ok_or("缺少参数 seconds")?, 0, 3600, "Slow 时间")? as u32;
            smu::set_slow_time(v)?;
            ok(&format!("Slow Time 已设置为 {v} s"), Value::Null)
        }
        "RyzenSmu.SetPptLimitRsmu" => {
            let v = checked_f64(
                param_f64(params, &["watts", "Watts", "value", "Value"]).ok_or("缺少参数 watts")?,
                0.0,
                200.0,
                "PPT 功耗",
            )?;
            smu::set_ppt_limit_rsmu(v)?;
            ok(&format!("PPT Limit (RSMU) 已设置为 {v} W"), Value::Null)
        }
        "RyzenSmu.SetVrmCurrentMp1" => {
            let v = checked_i64(param_i64(params, &["milliamps", "Milliamps", "value", "Value"]).ok_or("缺少参数 milliamps")?, 0, 300_000, "VRM 电流")? as u32;
            smu::set_vrm_current_mp1(v)?;
            ok(&format!("VRM Current (MP1) 已设置为 {v} mA"), Value::Null)
        }
        "RyzenSmu.SetVrmCurrentRsmu" => {
            let v = checked_i64(param_i64(params, &["milliamps", "Milliamps", "value", "Value"]).ok_or("缺少参数 milliamps")?, 0, 300_000, "VRM 电流")? as u32;
            smu::set_vrm_current_rsmu(v)?;
            ok(&format!("VRM Current (RSMU) 已设置为 {v} mA"), Value::Null)
        }
        "RyzenSmu.SetEdcLimitMp1" => {
            let v = checked_i64(param_i64(params, &["milliamps", "Milliamps", "value", "Value"]).ok_or("缺少参数 milliamps")?, 0, 300_000, "EDC 电流")? as u32;
            smu::set_edc_limit_mp1(v)?;
            ok(&format!("EDC Limit (MP1) 已设置为 {v} mA"), Value::Null)
        }
        "RyzenSmu.SetEdcLimitRsmu" => {
            let v = checked_i64(param_i64(params, &["milliamps", "Milliamps", "value", "Value"]).ok_or("缺少参数 milliamps")?, 0, 300_000, "EDC 电流")? as u32;
            smu::set_edc_limit_rsmu(v)?;
            ok(&format!("EDC Limit (RSMU) 已设置为 {v} mA"), Value::Null)
        }
        "RyzenSmu.SetTempLimitMp1" => {
            let v = checked_i64(param_i64(params, &["celsius", "Celsius", "value", "Value"]).ok_or("缺少参数 celsius")?, 40, 115, "温度墙")? as u32;
            smu::set_temp_limit_mp1(v)?;
            ok(&format!("Temp Limit (MP1) 已设置为 {v} ℃"), Value::Null)
        }
        "RyzenSmu.SetTempLimitRsmu" => {
            let v = checked_i64(param_i64(params, &["celsius", "Celsius", "value", "Value"]).ok_or("缺少参数 celsius")?, 40, 115, "温度墙")? as u32;
            smu::set_temp_limit_rsmu(v)?;
            ok(&format!("Temp Limit (RSMU) 已设置为 {v} ℃"), Value::Null)
        }
        "RyzenSmu.SetPboScalar" => {
            let v = checked_i64(param_i64(params, &["value", "Value"]).ok_or("缺少参数 value")?, 1, 10, "PBO Scalar")? as u32;
            smu::set_pbo_scalar(v)?;
            ok(&format!("PBO Scalar 已设置为 {v}"), Value::Null)
        }
        "RyzenSmu.SetOcClk" => {
            let v = checked_i64(param_i64(params, &["mhz", "Mhz", "value", "Value"]).ok_or("缺少参数 mhz")?, -500, 500, "OC Clock")? as i32;
            smu::set_oc_clk(v)?;
            ok(&format!("OC Clock 已设置为 {v} MHz"), Value::Null)
        }
        "RyzenSmu.SetPerCoreOcClk" => {
            let core = checked_i64(param_i64(params, &["coreIdx", "CoreIdx", "core", "Core"]).ok_or("缺少参数 coreIdx")?, 0, 31, "核心编号")? as u32;
            let mhz = checked_i64(param_i64(params, &["mhz", "Mhz", "value", "Value"]).ok_or("缺少参数 mhz")?, 0, 1000, "单核 OC 频率")? as u32;
            smu::set_per_core_oc_clk(core, mhz)?;
            ok(&format!("核心 {core} OC Clock 已设置为 {mhz} MHz"), Value::Null)
        }
        "RyzenSmu.SetOcVolt" => {
            let v = checked_i64(param_i64(params, &["millivolts", "Millivolts", "value", "Value"]).ok_or("缺少参数 millivolts")?, 0, 1550, "OC Voltage")? as u32;
            smu::set_oc_volt(v)?;
            ok(&format!("OC Voltage 已设置为 {v} mV"), Value::Null)
        }
        "RyzenSmu.EnableOc" => {
            smu::enable_oc()?;
            ok("已启用 OC Mode", Value::Null)
        }
        "RyzenSmu.DisableOc" => {
            smu::disable_oc()?;
            ok("已禁用 OC Mode", Value::Null)
        }
        "RyzenSmu.SetCurveOptimizerAll" => {
            let v = checked_i64(param_i64(params, &["value", "Value"]).ok_or("缺少参数 value")?, -50, 50, "Curve Optimizer")? as i32;
            smu::set_curve_optimizer_all(v)?;
            ok(&format!("Curve Optimizer All 已设置为 {v}"), Value::Null)
        }
        "RyzenSmu.SetCurveOptimizerPerCore" => {
            let core = checked_i64(param_i64(params, &["coreIdx", "CoreIdx", "core", "Core"]).ok_or("缺少参数 coreIdx")?, 0, 31, "核心编号")? as u32;
            let value = checked_i64(param_i64(params, &["value", "Value"]).ok_or("缺少参数 value")?, -50, 50, "Curve Optimizer")? as i32;
            smu::set_curve_optimizer_per_core(core, value)?;
            ok(&format!("Curve Optimizer 核心 {core} 已设置为 {value}"), Value::Null)
        }
        "RyzenSmu.GetSmuTelemetry" => {
            let snap = cached_snapshot(state)?.0;
            ok(
                "获取成功",
                json!({
                    "Ppt": snap.cpu.package_power,
                    "Temp": snap.cpu.temperature,
                    "FreqMhz": snap.cpu.frequency_mhz,
                    "Usage": snap.cpu.usage,
                }),
            )
        }
        "RyzenSmu.GetVrmTelemetry" => {
            let v = smu::read_vrm();
            ok(
                if v.supported() { "获取成功" } else { &v.error },
                json!({
                    "TableVersion": v.table_version,
                    "Supported": v.supported(),
                    "VddTemp": v.vdd_temp,
                    "SocTemp": v.soc_temp,
                    "MiscTemp": v.misc_temp,
                    "Error": v.error,
                }),
            )
        }
        "RyzenSmu.SendRaw" => {
            let cmd = param_i64(params, &["cmd", "Cmd", "command"]).ok_or("缺少参数 cmd")?.max(0) as u32;
            let arg = param_i64(params, &["arg", "Arg", "value", "Value"]).unwrap_or(0).max(0) as u32;
            let is_mp1 = param_bool(params, &["isMp1", "IsMp1"]).unwrap_or(false);
            let name = param_str(params, &["name", "Name"]).unwrap_or_else(|| "SendRaw".to_string());
            smu::smu_send(cmd, arg, is_mp1)?;
            ok(&format!("{name} 设置成功"), Value::Null)
        }
        // ===== THRM 外设联动 =====
        // 注意：所有 THRM 管道 I/O 都在独立的 THRM 锁内执行，绝不持有主状态读写锁，
        // 否则 THRM Core 无响应时（连接/读取超时数秒）会卡死 GetConfig/Sensor 等所有 UI 轮询，
        // 导致启动阶段界面停在加载页甚至被 Windows 判定未响应。
        "ThrmLink.Start" => {
            let th = thrm_arc(state);
            let msg = {
                let mut t = th.lock().unwrap_or_else(|e| e.into_inner());
                t.start()
            };
            refresh_thrm_view(state);
            ok(msg, Value::Null)
        }
        "ThrmLink.Stop" => {
            let th = thrm_arc(state);
            let msg = {
                let mut t = th.lock().unwrap_or_else(|e| e.into_inner());
                t.stop()
            };
            refresh_thrm_view(state);
            ok(msg, Value::Null)
        }
        "ThrmLink.IsRunning" => {
            let running = thrm_view_json(state).get("Running").and_then(Value::as_bool).unwrap_or(false);
            ok(
                if running { "运行中" } else { "已停止" },
                json!(running),
            )
        }
        "ThrmLink.GetState" => {
            let data = thrm_view_json(state);
            ok("获取成功", data)
        }
        "ThrmLink.TestConnection" => {
            let th = thrm_arc(state);
            let (msg, data) = {
                let t = th.lock().unwrap_or_else(|e| e.into_inner());
                t.test_connection()?
            };
            ok(&msg, data)
        }
        "ThrmLink.DetectDevice" => {
            let th = thrm_arc(state);
            let data = match th.try_lock() {
                Ok(mut t) => {
                    let d = t.detect_device();
                    drop(t);
                    refresh_thrm_view(state);
                    d
                }
                Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner().detect_device(),
                Err(std::sync::TryLockError::WouldBlock) => {
                    // 后台正在做 THRM 管道轮询（可能耗时数秒）：直接返回最近一次状态，绝不阻塞 UI 轮询
                    let v = thrm_view_json(state);
                    json!({
                        "Present": v.get("DevicePresent").and_then(Value::as_bool).unwrap_or(false),
                        "DeviceName": v.get("DeviceName").and_then(Value::as_str).unwrap_or(""),
                    })
                }
            };
            let present = data.get("Present").and_then(|v| v.as_bool()).unwrap_or(false);
            ok(if present { "已检测到 THRM Core" } else { "未检测到 THRM Core" }, data)
        }
        "ThrmLink.GetFanRpm" => {
            let th = thrm_arc(state);
            let (present, msg, data) = match th.try_lock() {
                Ok(mut t) => {
                    let r = t.get_fan_rpm();
                    drop(t);
                    refresh_thrm_view(state);
                    r
                }
                Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner().get_fan_rpm(),
                Err(std::sync::TryLockError::WouldBlock) => {
                    let v = thrm_view_json(state);
                    let present = v.get("DevicePresent").and_then(Value::as_bool).unwrap_or(false);
                    (
                        present,
                        if present { "成功".to_string() } else { "未检测到 THRM Core".to_string() },
                        json!({
                            "Rpm": v.get("FanRpm").and_then(Value::as_i64).unwrap_or(0),
                            "DeviceName": v.get("DeviceName").and_then(Value::as_str).unwrap_or(""),
                        }),
                    )
                }
            };
            if present { ok(&msg, data) } else { ok("未检测到 THRM Core", data) }
        }
        "ThrmLink.SetEnabled" => {
            let enabled = param_bool(params, &["enabled", "Enabled"]).ok_or("缺少参数 enabled")?;
            let mut cfg = (*{ rstate(state).cfg.clone() }).clone();
            let th = thrm_arc(state);
            let res = {
                let mut t = th.lock().unwrap_or_else(|e| e.into_inner());
                t.set_enabled(enabled, &mut cfg)
            };
            match res {
                Ok(msg) => {
                    let _ = save_cfg(&cfg);
                    let _ = apply_new_config(state, cfg, false);
                    refresh_thrm_view(state);
                    ok(&msg, Value::Null)
                }
                Err(e) => Err(e),
            }
        }
        "ThrmLink.PushToThrm" => {
            let mut cfg = (*{ rstate(state).cfg.clone() }).clone();
            let th = thrm_arc(state);
            let res = {
                let mut t = th.lock().unwrap_or_else(|e| e.into_inner());
                t.push_to_thrm(&mut cfg)
            };
            match res {
                Ok(msg) => {
                    let _ = save_cfg(&cfg);
                    let _ = apply_new_config(state, cfg, false);
                    refresh_thrm_view(state);
                    ok(&msg, Value::Null)
                }
                Err(e) => Err(e),
            }
        }
        "ThrmLink.PullFromThrm" => {
            let mut cfg = (*{ rstate(state).cfg.clone() }).clone();
            let th = thrm_arc(state);
            let res = {
                let mut t = th.lock().unwrap_or_else(|e| e.into_inner());
                t.pull_from_thrm(&mut cfg)
            };
            match res {
                Ok((msg, changed)) => {
                    if changed {
                        let _ = save_cfg(&cfg);
                        let _ = apply_new_config(state, cfg, false);
                    }
                    refresh_thrm_view(state);
                    ok(&msg, Value::Null)
                }
                Err(e) => Err(e),
            }
        }
        // ===== 更新 =====
        "Update.Version" => {
            let ver = config_version(&rstate(state).cfg);
            let (m, d) = update::version(&ver);
            ok(&m, d)
        }
        "Update.Check" => {
            let ver = config_version(&rstate(state).cfg);
            let (m, d) = update::check(&ver)?;
            ok(&m, d)
        }
        "Update.GetInstallProgress" => {
            let (m, d) = update::get_install_progress();
            ok(&m, d)
        }
        "Update.Install" => {
            let mirror = param_bool(params, &["useMirror", "UseMirror"]).unwrap_or(false);
            let (m, d) = update::install(mirror)?;
            ok(&m, d)
        }
        // ===== OSD 后端状态（浮层绘制/键盘钩子由宿主 WPF UI 层承担，经 osd-command.json 联动）=====
        "Osd.ShowTest" => {
            let kind = param_str(params, &["kind", "Kind"]).unwrap_or_default();
            let value = param_i64(params, &["value", "Value"]).unwrap_or(0) as i32;
            let (m, d) = osd::show_test(&kind, value);
            ok(&m, d)
        }
        "Osd.GetVolume" => match osd::get_volume() {
            Ok(v) => ok("获取成功", v),
            Err(e) => Err(format!("获取音量失败: {e}")),
        },
        "Osd.SetVolume" => {
            let percent = param_i64(params, &["percent", "Percent", "value", "Value"])
                .ok_or("缺少参数 percent")? as i32;
            osd::set_volume(percent).map_err(|e| format!("设置音量失败: {e}"))?;
            ok("设置成功", Value::Null)
        }
        "Osd.SetMute" => {
            let muted = param_bool(params, &["muted", "Muted"]).ok_or("缺少参数 muted")?;
            osd::set_mute(muted).map_err(|e| format!("设置静音失败: {e}"))?;
            ok("设置成功", Value::Null)
        }
        "Osd.GetLockStates" => ok("获取成功", osd::get_lock_states()),
        "Osd.SetCapsLock" => {
            let enabled = param_bool(params, &["enabled", "Enabled"]).ok_or("缺少参数 enabled")?;
            ok(&osd::set_caps_lock(enabled), Value::Null)
        }
        "Osd.SetNumLock" => {
            let enabled = param_bool(params, &["enabled", "Enabled"]).ok_or("缺少参数 enabled")?;
            ok(&osd::set_num_lock(enabled), Value::Null)
        }
        "Osd.SetFnLock" => {
            let enabled = param_bool(params, &["enabled", "Enabled"]).ok_or("缺少参数 enabled")?;
            let m = osd::set_fn_lock(enabled)?;
            ok(&m, Value::Null)
        }
        "Osd.SetTouchpadLock" => {
            let enabled = param_bool(params, &["enabled", "Enabled"]).ok_or("缺少参数 enabled")?;
            let m = osd::set_touchpad_lock(enabled)?;
            ok(&m, Value::Null)
        }
        "Osd.GetRecentEvents" => ok("获取成功", osd::get_recent_events()),
        other => Err(format!("未知方法: {other}")),
    }
}

fn err_or_ok(msg: &str, data: Value) -> Result<(String, Value), String> {
    // 保留 C# 口径：读取成功但值异常时仍返回 Success=true
    ok(msg, data)
}

/// 限长按行读取（单行上限 1MB）：防止本地连接发送无换行大数据流导致无限内存增长
fn read_rpc_line(reader: &mut BufReader<TcpStream>, max: usize) -> std::io::Result<Option<String>> {
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let (take, has_nl, eof) = {
            let avail = reader.fill_buf()?;
            if avail.is_empty() {
                (0usize, false, true)
            } else {
                let nl = avail.iter().position(|&b| b == b'\n');
                (nl.unwrap_or(avail.len()), nl.is_some(), false)
            }
        };
        if eof {
            if buf.is_empty() {
                return Ok(None);
            }
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
        if buf.len() + take > max {
            reader.consume(take + usize::from(has_nl));
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "请求行过长"));
        }
        if take > 0 {
            let avail = reader.fill_buf()?;
            buf.extend_from_slice(&avail[..take]);
        }
        reader.consume(take + usize::from(has_nl));
        if has_nl {
            while buf.last() == Some(&b'\r') {
                buf.pop();
            }
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
    }
}

// ===== 本地 TCP RPC 鉴权 =====

#[link(name = "bcrypt")]
extern "system" {
    fn BCryptGenRandom(
        h_algorithm: *mut std::ffi::c_void,
        pb_buffer: *mut u8,
        cb_buffer: u32,
        dw_flags: u32,
    ) -> i32;
}

/// 生成一次性 RPC token（32 位 hex = 16 字节随机数）。优先调用系统 CSPRNG（BCryptGenRandom），
/// 失败时退回 时间 + PID + 原子计数 + 栈地址 的 std 熵混合（不引入 rand crate）。
fn random_rpc_token() -> String {
    let mut bytes = [0u8; 16];
    // BCRYPT_USE_SYSTEM_PREFERRED_RNG = 0x00000002，STATUS_SUCCESS = 0
    let ok = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            0x0000_0002,
        )
    } == 0;
    if ok {
        let mut s = String::with_capacity(32);
        for b in bytes {
            use std::fmt::Write as _;
            let _ = write!(&mut s, "{b:02x}");
        }
        return s;
    }
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    static CTR: AtomicU64 = AtomicU64::new(0);
    let ctr = CTR.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let addr = &ctr as *const u64 as usize;
    let mut out = String::with_capacity(32);
    for round in 0u64..2 {
        let mut h = DefaultHasher::new();
        nanos.hash(&mut h);
        std::process::id().hash(&mut h);
        ctr.hash(&mut h);
        addr.hash(&mut h);
        round.hash(&mut h);
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

/// token 文件路径：`%LOCALAPPDATA%\JiaoLongControl\rpc-<port>.token`；
/// 无 LOCALAPPDATA 时回退到配置目录（`config_path().parent()`）下的 `rpc-<port>.token`。
fn rpc_token_path(port: u16) -> std::path::PathBuf {
    let name = format!("rpc-{port}.token");
    if let Some(base) = std::env::var_os("LOCALAPPDATA") {
        if !base.is_empty() {
            return std::path::PathBuf::from(base)
                .join("JiaoLongControl")
                .join(name);
        }
    }
    let mut p = config::config_path();
    p.pop();
    p.join(name)
}

/// 生成并落盘本次进程的 TCP RPC token。落盘失败时仍用内存 token（外部无从得知 -> 拒绝所有 TCP 请求）。
fn issue_rpc_token(port: u16) -> String {
    let token = random_rpc_token();
    let path = rpc_token_path(port);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    match std::fs::write(&path, token.as_bytes()) {
        Ok(()) => eprintln!(
            "[jiaolongd] RPC token 已写入 {}（TCP 请求需带顶层 \"token\" 字段）",
            path.display()
        ),
        Err(e) => eprintln!(
            "[jiaolongd] 写入 RPC token 文件失败（{}）: {e}；本次 TCP RPC 将全部拒绝",
            path.display()
        ),
    }
    token
}

/// 常量时间比较（不因已匹配前缀提前返回；长度不等也一定返回 false）。
fn token_eq(provided: &str, expected: &str) -> bool {
    let a = provided.as_bytes();
    let b = expected.as_bytes();
    if b.is_empty() {
        return false;
    }
    let mut diff: u8 = if a.len() == b.len() { 0 } else { 1 };
    let n = a.len().max(b.len());
    for i in 0..n {
        let x = if i < a.len() { a[i] } else { 0 };
        let y = if i < b.len() { b[i] } else { 0 };
        diff |= x ^ y;
    }
    diff == 0
}

fn handle_client(stream: TcpStream, state: State, token: Arc<String>) {
    let _ = stream.set_nodelay(true);
    let mut writer = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    let _ = writer.set_write_timeout(Some(Duration::from_secs(8)));
    let mut reader = BufReader::with_capacity(8192, stream);
    let mut auth_failures = 0u32;
    loop {
        let line = match read_rpc_line(&mut reader, 1024 * 1024) {
            Ok(Some(l)) => l,
            _ => break,
        };
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(text) {
            Ok(v) => v,
            Err(e) => {
                let resp = json!({"id": Value::Null, "Success": false, "Message": format!("JSON 解析失败: {e}"), "Data": Value::Null});
                let _ = writeln!(writer, "{}", resp);
                let _ = writer.flush();
                continue;
            }
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);

        // 本地 TCP 鉴权：每个请求必须带顶层 "token" 字段且与本次启动签发值一致；累计 3 次失败断开
        let provided = req.get("token").and_then(|v| v.as_str()).unwrap_or("");
        if !token_eq(provided, token.as_str()) {
            auth_failures += 1;
            let resp = json!({
                "id": id,
                "Success": false,
                "Message": "未授权：缺少或错误的 RPC token",
                "Data": Value::Null,
            });
            let mut out = resp.to_string();
            out.push('\n');
            if writer.write_all(out.as_bytes()).is_err() {
                break;
            }
            let _ = writer.flush();
            if auth_failures >= 3 {
                break;
            }
            continue;
        }

        let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or(Value::Null);

        // 快照热路径：直接拼预序列化 JSON，避免 Value 中转 + 再次序列化
        let response_line = if method == "Sensor.GetSnapshot" && id.is_number() {
            let id_s = id.to_string();
            match cached_snapshot(&state) {
                Ok((_, json_text)) => format!(
                    "{{\"id\":{},\"Success\":true,\"Message\":\"获取成功\",\"Data\":{}}}",
                    id_s, json_text
                ),
                Err(e) => format!(
                    "{{\"id\":{},\"Success\":false,\"Message\":{},\"Data\":null}}",
                    id_s,
                    serde_json::to_string(&e).unwrap_or_else(|_| "\"error\"".to_string())
                ),
            }
        } else {
            let resp = match dispatch_with_origin(&state, method, &params, false) {
                Ok((message, data)) => json!({"id": id, "Success": true, "Message": message, "Data": data}),
                Err(e) => json!({"id": id, "Success": false, "Message": e, "Data": Value::Null}),
            };
            resp.to_string()
        };
        let mut out = String::with_capacity(response_line.len() + 1);
        out.push_str(&response_line);
        out.push('\n');
        if writer.write_all(out.as_bytes()).is_err() {
            break;
        }
    }
}

fn cli_command_path() -> std::path::PathBuf {
    let mut p = config::config_path();
    p.pop();
    p.join("cli-command.txt")
}

fn process_cli_file(state: &State) {
    let path = cli_command_path();
    if !path.exists() {
        return;
    }
    let raw = std::fs::read_to_string(&path).unwrap_or_default();
    let _ = std::fs::remove_file(&path);
    let raw = raw.trim();
    if raw.is_empty() {
        return;
    }
    let Some((verb, arg)) = raw.split_once(':') else {
        eprintln!("[cli] 命令格式应为 动作:参数: {raw}");
        return;
    };
    let verb = verb.trim().to_lowercase();
    let arg = arg.trim();
    let mut cfg = (*{ rstate(state).cfg.clone() }).clone();
    let result: Result<String, String> = match verb.as_str() {
        "scene" => control::apply_scene(&mut cfg, arg),
        "cpu" => control::apply_cpu_profile(&mut cfg, arg).map(|name| {
            // 与 C# CLI 一致：切换档位后立即落盘并让主程序重载配置
            let _ = save_cfg(&cfg);
            format!("已切换 CPU 档位「{name}」")
        }),
        "power" => {
            let on_ac = matches!(arg.to_lowercase().as_str(), "ac" | "on" | "1");
            control::apply_power_link(&mut cfg, on_ac)
        }
        "fan" => {
            if cfg.fan.profiles.iter().any(|p| p.name == arg) {
                cfg.fan.active_profile = arg.to_string();
                cfg.scenes.active_scene.clear();
                let _ = save_cfg(&cfg);
                Ok(format!("已切换风扇方案「{arg}」"))
            } else {
                Err(format!("找不到风扇方案「{arg}」"))
            }
        }
        _ => Err(format!("未知 CLI 命令: {verb}")),
    };
    match result {
        Ok(msg) => {
            eprintln!("[cli] {msg}");
            let _ = apply_new_config(state, cfg, false);
        }
        Err(e) => eprintln!("[cli] {verb}:{arg} 失败: {e}"),
    }
}

fn background_loop(state: State) {
    let mut last_power_ac: Option<bool> = None;
    let mut last_sample = Instant::now() - Duration::from_secs(10);

    loop {
        std::thread::sleep(Duration::from_millis(1000));

        // 每秒刷新一次快照（缓存给 RPC / 遥测 / 温度预警共用）
        // --on-demand 模式下仅在前端近期请求过快照（或首次预热）时刷新，窗口隐藏/托盘时零轮询开销
        // 温度预警启用时必须每秒采样（即使窗口隐藏到托盘）；
        // 预警关闭且处于 on-demand 时，仅在前端近期请求快照后 4s 内预热，闲置零轮询。
        let alerts_active = ALERTS_ENABLED.load(Ordering::Relaxed)
            && rstate(&state).cfg.temp_alert.enabled;
        let snapshot_due = if ON_DEMAND.load(Ordering::Relaxed) {
            let last_req = LAST_SNAPSHOT_REQ_MS.load(Ordering::Relaxed);
            let now_ms = win::now_unix_ms().max(0) as u64;
            alerts_active
                || last_req == 0
                || (last_req > 0 && now_ms.saturating_sub(last_req) < 4000)
                || rstate(&state).snapshot.is_none()
        } else {
            true
        };
        if snapshot_due {
        if let Ok((snap, _json)) = build_snapshot_now(&state) {
            let interval_ms = {
                let g = rstate(&state);
                g.cfg.telemetry.interval_ms.max(1000) as u64
            };
            let telemetry_due = last_sample.elapsed() >= Duration::from_millis(interval_ms);
            let mut g = wstate(&state);
            if ALERTS_ENABLED.load(Ordering::Relaxed) {
                let (changed, triggered) = update_alerts(&mut g, &snap);
                if changed {
                    save_alert_history(&g);
                }
                if !triggered.is_empty() && g.cfg.temp_alert.osd_enabled {
                    // 温度预警 OSD：写信号文件，由宿主 UI 层（WPF OSD 浮层）在 1s 巡检中弹窗
                    let short = |key: &str| match key {
                        "cpu" => "CPU".to_string(),
                        "gpu" => "GPU".to_string(),
                        "vrm" => "VRM 供电".to_string(),
                        "ssd" => "硬盘".to_string(),
                        other => other.to_string(),
                    };
                    let (title, subtitle) = if triggered.len() == 1 {
                        let parts: Vec<&str> = triggered[0].split('|').collect();
                        let key = parts.first().copied().unwrap_or("");
                        let peak: f64 = parts.get(1).and_then(|v| v.parse().ok()).unwrap_or(0.0);
                        let limit: f64 = parts.get(2).and_then(|v| v.parse().ok()).unwrap_or(0.0);
                        (
                            format!("{} 温度过高", short(key)),
                            format!("{peak:.1} °C（预警阈值 {limit:.0} °C）"),
                        )
                    } else {
                        let detail: Vec<String> = triggered
                            .iter()
                            .map(|t| {
                                let p: Vec<&str> = t.split('|').collect();
                                let key = p.first().copied().unwrap_or("");
                                let peak: f64 = p.get(1).and_then(|v| v.parse().ok()).unwrap_or(0.0);
                                format!("{} {peak:.1}°C", short(key))
                            })
                            .collect();
                        (
                            format!("{} 个部件温度过高", triggered.len()),
                            detail.join(" · "),
                        )
                    };
                    if let Some(hook) = ALERT_OSD_HOOK.get() {
                        // 回调投递到线程，避免在持锁期间反向获取 daemon 状态
                        let hook = hook.clone();
                        let (t, sub) = (title.clone(), subtitle.clone());
                        std::thread::spawn(move || hook(&t, &sub));
                    } else {
                        let mut p = config::config_path();
                        p.pop();
                        p.push("temp-alert-osd.json");
                        if let Ok(text) = serde_json::to_string(&json!({ "title": title, "subtitle": subtitle })) {
                            let _ = std::fs::write(p, text);
                        }
                    }
                }
            }
            if g.cfg.telemetry.enabled && telemetry_due {
                last_sample = Instant::now();
                let sample = sample_from(&snap);
                g.telemetry.push_back(sample);
                let cap = g.cfg.telemetry.capacity.clamp(100, 7200) as usize;
                while g.telemetry.len() > cap {
                    g.telemetry.pop_front();
                }
            }
        }
        }

        // 电源状态联动：仅在 AC/电池状态变化时应用，且配置启用
        let ac = sys::power_status().on_ac;
        match last_power_ac {
            None => last_power_ac = Some(ac),
            Some(prev) if prev != ac => {
                last_power_ac = Some(ac);
                let enabled = rstate(&state).cfg.power_link.enabled;
                if enabled {
                    let mut cfg = (*{ rstate(&state).cfg.clone() }).clone();
                    match control::apply_power_link(&mut cfg, ac) {
                        Ok(msg) => {
                            eprintln!("[powerlink] {msg}");
                            let _ = apply_new_config(&state, cfg, false);
                        }
                        Err(e) => eprintln!("[powerlink] 应用失败: {e}"),
                    }
                }
            }
            _ => {}
        }

        // 电池后台节拍：充电功率采样(3s) / 阈值守护(20s) / 电池历史(60s)
        {
            let cfg_now = rstate(&state).cfg.clone();
            let bcfg = battery::batt_cfg(&cfg_now);
            let battery_mod = rstate(&state).battery.clone();
            battery_mod.tick(&bcfg);
        }

        // THRM 双向联动轮询（按配置 PollIntervalMs 节流）
        // 只持有独立的 THRM 锁做管道 I/O（最坏数秒），不阻塞配置/快照/UI 任何主状态读写。
        // 未运行时 tick 必为空转：先判运行态，省掉每秒整份配置深拷贝与视图重算。
        {
            let running = {
                let th = thrm_arc(&state);
                let t = th.lock().unwrap_or_else(|e| e.into_inner());
                t.is_running()
            };
            if running {
                let auto_running = {
                    let af = rstate(&state).autofan.clone();
                    af.is_running()
                };
                let mut work = (*rstate(&state).cfg).clone();
                let th = thrm_arc(&state);
                let changed = {
                    let mut t = th.lock().unwrap_or_else(|e| e.into_inner());
                    t.tick(&mut work, auto_running)
                };
                if changed {
                    let _ = save_cfg(&work);
                    let _ = apply_new_config(&state, work, false);
                }
                refresh_thrm_view(&state);
            }
        }

        process_cli_file(&state);
    }
}

/// 进程内嵌入启动（Tauri 宿主调用）：不接管命令行、不依赖 TCP；
/// 同样启动后台遥测/预警/电源联动/THRM/CLI 文件消费，可选监听本地 TCP 供 jlcctl 使用。
pub fn start_in_process(version: Option<&str>, tcp_port: Option<u16>) -> State {
    let mut cfg = match config::load() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[jiaolongd] 配置读取失败，使用默认值: {e}");
            config::Config::default()
        }
    };
    if let Some(v) = version {
        if !v.is_empty() {
            if !cfg.extra.is_mapping() {
                cfg.extra = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
            }
            if let Some(m) = cfg.extra.as_mapping_mut() {
                m.insert(
                    serde_yaml::Value::String("Version".to_string()),
                    serde_yaml::Value::String(v.to_string()),
                );
            }
        }
    }
    ON_DEMAND.store(true, Ordering::Relaxed);
    let state: State = Arc::new(RwLock::new(Inner::new(cfg)));
    osd::start_event_watcher();

    let bg = state.clone();
    std::thread::spawn(move || background_loop(bg));

    if let Some(port) = tcp_port {
        let token = Arc::new(issue_rpc_token(port));
        let st = state.clone();
        std::thread::spawn(move || {
            let addr = format!("127.0.0.1:{port}");
            match TcpListener::bind(&addr) {
                Ok(listener) => {
                    eprintln!("[jiaolongd] embedded listening on {addr}");
                    for stream in listener.incoming() {
                        if let Ok(s) = stream {
                            let st2 = st.clone();
                            let tok = token.clone();
                            std::thread::spawn(move || handle_client(s, st2, tok));
                        }
                    }
                }
                Err(e) => eprintln!("[jiaolongd] embedded TCP bind {addr} 跳过: {e}"),
            }
        });
    }
    state
}

/// 同步 JSON-RPC（同 daemon handle_client 响应格式）：热路径 Sensor.GetSnapshot 直接复用预序列化 JSON。
pub fn rpc_json(state: &State, method: &str, params: &Value) -> String {
    if method == "Sensor.GetSnapshot" {
        return match cached_snapshot(state) {
            Ok((_, json_text)) => format!(
                "{{\"id\":1,\"Success\":true,\"Message\":\"获取成功\",\"Data\":{}}}",
                json_text
            ),
            Err(e) => format!(
                "{{\"id\":1,\"Success\":false,\"Message\":{},\"Data\":null}}",
                serde_json::to_string(&e).unwrap_or_else(|_| "\"error\"".to_string())
            ),
        };
    }
    match dispatch(state, method, params) {
        Ok((message, data)) => {
            json!({"id": 1, "Success": true, "Message": message, "Data": data}).to_string()
        }
        Err(e) => json!({"id": 1, "Success": false, "Message": e, "Data": Value::Null}).to_string(),
    }
}

/// 独立守护进程入口（jiaolongd.exe）。
pub fn run_daemon() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut port: u16 = DEFAULT_PORT;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--port" => {
                if let Some(p) = args.get(i + 1) {
                    port = p.parse().unwrap_or(DEFAULT_PORT);
                    i += 1;
                }
            }
            "--no-alerts" => ALERTS_ENABLED.store(false, Ordering::Relaxed),
            "--on-demand" => ON_DEMAND.store(true, Ordering::Relaxed),
            "--help" | "-h" => {
                eprintln!("jiaolongd [--port 48610] [--no-alerts] [--on-demand]");
                return;
            }
            _ => {}
        }
        i += 1;
    }

    let cfg = match config::load() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[jiaolongd] 配置读取失败，使用默认值: {e}");
            config::Config::default()
        }
    };
    let state: State = Arc::new(RwLock::new(Inner::new(cfg)));
    osd::start_event_watcher();

    let bg = state.clone();
    std::thread::spawn(move || background_loop(bg));

    let addr = format!("127.0.0.1:{port}");
    let listener = match TcpListener::bind(&addr) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[jiaolongd] 监听 {addr} 失败: {e}");
            std::process::exit(1);
        }
    };
    eprintln!(
        "[jiaolongd] listening on {addr} (admin={}, config={}, family={})",
        win::is_admin(),
        config::config_path().display(),
        smu::family_label()
    );
    let token = Arc::new(issue_rpc_token(port));
    for stream in listener.incoming() {
        match stream {
            Ok(s) => {
                let st = state.clone();
                let tok = token.clone();
                std::thread::spawn(move || handle_client(s, st, tok));
            }
            Err(e) => eprintln!("[jiaolongd] accept 失败: {e}"),
        }
    }
}

#[cfg(test)]
mod security_tests {
    use super::*;

    #[test]
    fn token_compare_is_exact() {
        assert!(token_eq("abcd", "abcd"));
        assert!(!token_eq("", "abcd"));
        assert!(!token_eq("abcde", "abcd"));
        assert!(!token_eq("abce", "abcd"));
        assert!(!token_eq("ABCD", "abcd"));
        let t = random_rpc_token();
        assert_eq!(t.len(), 32);
        assert!(t.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(token_eq(&t, &t));
        // 多出的 NUL 字节不能因长度异或回绕而误判通过
        let mut long = t.clone();
        for _ in 0..256 {
            long.push('\0');
        }
        assert!(!token_eq(&long, &t));
        let mut short = t.clone();
        short.pop();
        assert!(!token_eq(&short, &t));
    }

    #[test]
    fn token_path_uses_localappdata_or_config_dir() {
        let p = rpc_token_path(48610);
        assert_eq!(
            p.file_name().and_then(|s| s.to_str()),
            Some("rpc-48610.token")
        );
        if let Some(base) = std::env::var_os("LOCALAPPDATA") {
            if !base.is_empty() {
                assert_eq!(
                    p,
                    std::path::PathBuf::from(base)
                        .join("JiaoLongControl")
                        .join("rpc-48610.token")
                );
            }
        }
    }

    #[test]
    fn allow_write_guard_blocks_false_to_true_only() {
        let mk = |v: &str| -> config::Config {
            let yaml = format!("Battery:\n  AllowWrite: {v}\n");
            serde_yaml::from_str(&yaml).unwrap()
        };
        let f = mk("false");
        let t = mk("true");
        assert_eq!(
            guard_battery_allow_write(&f, &t),
            Err("允许写入电池需通过 Battery.Enable 确认流程".to_string())
        );
        assert!(guard_battery_allow_write(&f, &f).is_ok());
        assert!(guard_battery_allow_write(&t, &t).is_ok());
        assert!(guard_battery_allow_write(&t, &f).is_ok());
        // SetConfig 实际走 JSON 反序列化（flatten extra），护栏必须同样生效
        let jf: config::Config =
            serde_json::from_str(r#"{"Battery":{"AllowWrite":false},"App":{"Theme":"dark"}}"#).unwrap();
        let jt: config::Config =
            serde_json::from_str(r#"{"Battery":{"AllowWrite":true},"App":{"Theme":"dark"}}"#).unwrap();
        assert_eq!(
            guard_battery_allow_write(&jf, &jt),
            Err("允许写入电池需通过 Battery.Enable 确认流程".to_string())
        );
    }
}
