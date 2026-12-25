//! 电池充电阈值（宝龙达 BM5235 / MRID6 EC mailbox 协议）+ 守护 + 充满一次 + 充放电采样/历史
//! （Rust 移植自 Server/Core/Controllers/BatteryController.cs 与 EcKbcChannel.cs）。
//!
//! 安全约束保持一致：写操作需配置 AllowWrite；白名单寄存器；失败/校验不一致锁定通道（poison），
//! 必须 ResetChannel 后才能继续；同一时间只允许一个 EC 操作（模块内 Mutex 串行）。

use crate::{config, ec, firmware, hwinfo, sys, win};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MODE_NORMAL: u8 = 0x00;
const MODE_NORMAL_POLICY: u8 = 0x02;
const MODE_NATIVE: u8 = 0x48;
const STATE_NATIVE: u8 = 0x32;
const STATE_STOPPED: u8 = 0x31;
const MAILBOX_DONE: u8 = 0x55;
const SUB_SET_THRESHOLD: u8 = 0x0D;
const SUB_STOP: u8 = 0x0E;
const SUB_RESTORE: u8 = 0x0F;
const TRIGGER: u8 = 0x10;
const NORMAL_STATES: [u8; 8] = [0x01, 0x02, 0x04, 0x05, 0x10, 0x11, 0x12, 0x20];

const POWER_SAMPLE_INTERVAL_MS: i64 = 3000;
const POWER_HISTORY_CAPACITY: usize = 200;
const BATTERY_HISTORY_CAPACITY: usize = 2000;

static POISONED: AtomicBool = AtomicBool::new(false);
static POISON_REASON: Mutex<String> = Mutex::new(String::new());

fn is_poisoned() -> bool {
    POISONED.load(Ordering::Relaxed)
}

fn poison_reason() -> String {
    POISON_REASON.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn mark_poisoned(reason: &str) {
    POISON_REASON
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone_from(&reason.to_string());
    POISONED.store(true, Ordering::Relaxed);
}

fn reset_poison() {
    POISON_REASON.lock().unwrap_or_else(|e| e.into_inner()).clear();
    POISONED.store(false, Ordering::Relaxed);
}

fn is_normal_state(s: u8) -> bool {
    NORMAL_STATES.contains(&s)
}

// ===== 配置 =====

#[derive(Debug, Clone)]
pub struct BattCfg {
    pub allow_write: bool,
    pub low: i32,
    pub high: i32,
    pub allow_initial_discharge: bool,
    pub guard_enabled: bool,
}

impl Default for BattCfg {
    fn default() -> Self {
        Self {
            allow_write: false,
            low: 60,
            high: 80,
            allow_initial_discharge: false,
            guard_enabled: false,
        }
    }
}

pub fn batt_cfg(cfg: &config::Config) -> BattCfg {
    let Some(sec) = cfg.extra.as_mapping().and_then(|m| {
        m.get(serde_yaml::Value::String("Battery".into()))
    }) else {
        return BattCfg::default();
    };
    let Some(map) = sec.as_mapping() else {
        return BattCfg::default();
    };
    let getb = |k: &str, d: bool| {
        map.get(serde_yaml::Value::String(k.into()))
            .and_then(|v| v.as_bool())
            .unwrap_or(d)
    };
    let geti = |k: &str, d: i32| {
        map.get(serde_yaml::Value::String(k.into()))
            .and_then(|v| v.as_i64())
            .map(|v| v as i32)
            .unwrap_or(d)
    };
    BattCfg {
        allow_write: getb("AllowWrite", false),
        low: geti("Low", 60),
        high: geti("High", 80),
        allow_initial_discharge: getb("AllowInitialDischarge", false),
        guard_enabled: getb("GuardEnabled", false),
    }
}

// ===== EC KBC 事务（白名单 + poison）=====

fn ec_read(addr: u16, poison_on_fail: bool) -> Result<u8, String> {
    if is_poisoned() {
        return Err(format!("EC 通道已锁定：{}（确认状态后点击「重置通道」）", poison_reason()));
    }
    let e = ec::global()?;
    match e.kbc_read(addr) {
        Ok(v) => Ok(v),
        Err(err) => {
            if poison_on_fail {
                mark_poisoned(&err);
            }
            Err(err)
        }
    }
}

fn ec_write(addr: u16, value: u8) -> Result<(), String> {
    if is_poisoned() {
        return Err(format!("EC 通道已锁定：{}（确认状态后点击「重置通道」）", poison_reason()));
    }
    let e = ec::global()?;
    match e.kbc_write(addr, value) {
        Ok(()) => Ok(()),
        Err(err) => {
            mark_poisoned(&err);
            Err(err)
        }
    }
}

// ===== EC 快照 =====

#[derive(Debug, Clone, Default)]
struct Snap {
    soc: u8,
    flags: u8,
    mode: u8,
    state: u8,
    sub_state: u8,
    native_high: u8,
    native_low: u8,
    mailbox_command: u8,
    mailbox_result: u8,
    mailbox_high: u8,
    mailbox_low: u8,
    r8394: u8,
    r8395: u8,
    r837c: u8,
    r837d: u8,
    r83c1: u8,
    version: [u8; 4],
}

impl Snap {
    fn ac(&self) -> bool {
        self.flags & 0x01 != 0
    }
    fn battery_present(&self) -> bool {
        self.flags & 0x02 != 0
    }
    fn charging(&self) -> bool {
        self.flags & 0x04 != 0
    }
    fn discharging(&self) -> bool {
        self.flags & 0x08 != 0
    }
    fn shutdown_flag(&self) -> bool {
        self.r83c1 & 0x10 != 0
    }
    fn requested_current_zero(&self) -> bool {
        self.r837c == 0 && self.r837d == 0
    }
    fn firmware_version(&self) -> String {
        format!(
            "{:02X}.{:02X}.{:02X}.{:02X}",
            self.version[0], self.version[1], self.version[2], self.version[3]
        )
    }
    fn state_detail(&self) -> String {
        format!(
            "mode=0x{:02X}, state=0x{:02X}, 83A0=0x{:02X}, 8394=0x{:02X}, 8395=0x{:02X}",
            self.mode, self.state, self.sub_state, self.r8394, self.r8395
        )
    }
    fn is_paused(&self) -> bool {
        self.mode == MODE_NORMAL_POLICY && self.state == STATE_STOPPED
    }
    fn normal_policy_active(&self) -> bool {
        self.mode == MODE_NORMAL && is_normal_state(self.state) && self.r8394 == 0
    }
    fn native_state_clean(&self) -> bool {
        self.sub_state == 0 && (self.r8395 & 0x07) == 0
    }
    fn is_native_threshold_active(&self, low: i32, high: i32) -> bool {
        self.mode == MODE_NATIVE
            && self.state == STATE_NATIVE
            && self.native_low as i32 == low
            && self.native_high as i32 == high
    }
}

fn read_snapshot() -> Result<Snap, String> {
    let mut s = Snap::default();
    s.soc = ec_read(0x847C, false)?;
    s.flags = ec_read(0x8460, false)?;
    s.mode = ec_read(0x83C0, false)?;
    s.state = ec_read(0x8370, false)?;
    s.sub_state = ec_read(0x83A0, false)?;
    s.native_high = ec_read(0x83A1, false)?;
    s.native_low = ec_read(0x83A2, false)?;
    s.mailbox_command = ec_read(0x8150, false)?;
    s.mailbox_result = ec_read(0x8152, false)?;
    s.mailbox_high = ec_read(0x8153, false)?;
    s.mailbox_low = ec_read(0x8154, false)?;
    s.r8394 = ec_read(0x8394, false)?;
    s.r8395 = ec_read(0x8395, false)?;
    s.r837c = ec_read(0x837C, false)?;
    s.r837d = ec_read(0x837D, false)?;
    s.r83c1 = ec_read(0x83C1, false)?;
    for i in 0..4 {
        s.version[i] = ec_read(0x8410 + i as u16, false)?;
    }
    Ok(s)
}

fn validate(s: &Snap, require_ac: bool) -> Result<(), String> {
    if s.soc > 100 {
        return Err(format!("EC 电量读数异常 ({}%)", s.soc));
    }
    if s.mode != MODE_NORMAL && s.mode != MODE_NORMAL_POLICY && s.mode != MODE_NATIVE {
        return Err(format!("EC 模式异常 (0x{:02X})，未执行任何操作", s.mode));
    }
    if require_ac && !s.ac() {
        return Err("请连接电源适配器后再操作".to_string());
    }
    if !s.battery_present() {
        return Err("未检测到电池".to_string());
    }
    Ok(())
}

fn windows_soc_percent() -> i32 {
    let p = sys::power_status();
    if p.known && p.has_battery {
        p.battery_percent as i32
    } else {
        -1
    }
}

fn windows_ac_online() -> bool {
    let p = sys::power_status();
    p.known && p.on_ac
}

fn guard_start(s: &Snap, high: i32, allow_initial_discharge: bool) -> Result<(), String> {
    validate(s, true)?;
    let win_soc = windows_soc_percent();
    let soc = (s.soc as i32).max(win_soc);
    if !allow_initial_discharge && soc >= high {
        let detail = if win_soc >= 0 && win_soc != s.soc as i32 {
            format!("系统 {win_soc}% / EC {}%", s.soc)
        } else {
            format!("{soc}%")
        };
        return Err(format!(
            "当前电量 {detail} ≥ 上限 {high}%。固件只会停止充电、不会主动放电；请先拔电用到低于上限，或勾选「允许高电量时写入阈值」后再试"
        ));
    }
    Ok(())
}

fn check_mailbox(expected_mode: u8) -> Result<(), String> {
    let cmd = ec_read(0x8150, false)?;
    if cmd != 0 {
        return Err(format!(
            "EC mailbox 忙 (0x8150=0x{cmd:02X})，未提交命令"
        ));
    }
    let mode = ec_read(0x83C0, false)?;
    if mode != expected_mode {
        return Err(format!(
            "EC 模式已变化 (期望 0x{expected_mode:02X}，实际 0x{mode:02X})，未提交命令"
        ));
    }
    Ok(())
}

fn finish_command(expected_mode: u8) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let cmd = ec_read(0x8150, true)?;
        if cmd == 0 {
            break;
        }
        if Instant::now() >= deadline {
            let err = "mailbox 等待超时（0x8150 未归零），事务状态不确定";
            mark_poisoned(err);
            return Err(err.to_string());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let result = ec_read(0x8152, true)?;
    let mode = ec_read(0x83C0, true)?;
    if result != MAILBOX_DONE || mode != expected_mode {
        let err = format!(
            "mailbox 结果校验失败 (0x8152=0x{result:02X}, 模式=0x{mode:02X}；期望 0x{MAILBOX_DONE:02X} / 0x{expected_mode:02X})"
        );
        mark_poisoned(&err);
        return Err(err);
    }
    Ok(())
}

fn wait_normal(require_clean: bool) -> Result<Snap, String> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let snap = read_snapshot()?;
        validate(&snap, false)?;
        if snap.normal_policy_active() && (!require_clean || snap.native_state_clean()) {
            return Ok(snap);
        }
        if Instant::now() >= deadline {
            let prefix = if require_clean {
                "固件初始化状态未清理"
            } else {
                "未回到正常充电模式"
            };
            return Err(format!("{prefix}超时（{}）", snap.state_detail()));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn prepare_native_state(snap: Snap) -> Result<Snap, String> {
    if snap.native_state_clean() {
        return Ok(snap);
    }
    if !snap.normal_policy_active() || snap.sub_state > 3 {
        return Err(format!(
            "无法识别的残留 EC 状态（{}），未提交任何写入",
            snap.state_detail()
        ));
    }
    check_mailbox(MODE_NORMAL)?;
    ec_write(0x8151, SUB_STOP)?;
    check_mailbox(MODE_NORMAL)?;
    ec_write(0x8150, TRIGGER)?;
    finish_command(MODE_NORMAL_POLICY)?;

    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let s = read_snapshot()?;
        if s.mode == MODE_NORMAL_POLICY
            && s.state == STATE_STOPPED
            && s.r8394 == 0x22
            && s.requested_current_zero()
        {
            break;
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "EC 清理停止状态未确认（{}），未继续执行",
                s.state_detail()
            ));
        }
        std::thread::sleep(Duration::from_millis(250));
    }

    check_mailbox(MODE_NORMAL_POLICY)?;
    ec_write(0x8151, SUB_RESTORE)?;
    check_mailbox(MODE_NORMAL_POLICY)?;
    ec_write(0x8150, TRIGGER)?;
    finish_command(MODE_NORMAL)?;
    wait_normal(true)
}

pub fn disable_core() -> Result<Snap, String> {
    let before = read_snapshot()?;
    validate(&before, false)?;
    if before.mode == MODE_NORMAL {
        return Ok(before);
    }
    check_mailbox(before.mode)?;
    ec_write(0x8151, SUB_RESTORE)?;
    ec_write(0x8150, TRIGGER)?;
    finish_command(MODE_NORMAL)?;
    wait_normal(false)
}

pub fn enable_core(low: i32, high: i32, allow_initial_discharge: bool) -> Result<Snap, String> {
    let before = read_snapshot()?;
    validate(&before, false)?;
    if before.is_native_threshold_active(low, high) {
        return Ok(before);
    }
    guard_start(&before, high, allow_initial_discharge)?;

    let prepared = if before.mode != MODE_NORMAL {
        disable_core()?
    } else {
        wait_normal(false)?
    };
    guard_start(&prepared, high, allow_initial_discharge)?;

    let clean = prepare_native_state(prepared)?;
    guard_start(&clean, high, allow_initial_discharge)?;

    check_mailbox(MODE_NORMAL)?;
    ec_write(0x8153, high as u8)?;
    check_mailbox(MODE_NORMAL)?;
    ec_write(0x8154, low as u8)?;
    check_mailbox(MODE_NORMAL)?;
    let rb_high = ec_read(0x8153, false)?;
    let rb_low = ec_read(0x8154, false)?;
    if rb_high != high as u8 || rb_low != low as u8 {
        let err = format!(
            "阈值参数回读不一致 (0x8153=0x{rb_high:02X}, 0x8154=0x{rb_low:02X})，未触发启用"
        );
        mark_poisoned(&err);
        return Err(err);
    }
    ec_write(0x8151, SUB_SET_THRESHOLD)?;

    let mid = read_snapshot()?;
    guard_start(&mid, high, allow_initial_discharge)?;
    check_mailbox(MODE_NORMAL)?;
    ec_write(0x8150, TRIGGER)?;
    finish_command(MODE_NATIVE)?;

    let after = read_snapshot()?;
    if after.native_high != high as u8 || after.native_low != low as u8 {
        let err = format!(
            "启用后阈值回读不一致 (nativeHigh=0x{:02X}, nativeLow=0x{:02X})",
            after.native_high, after.native_low
        );
        mark_poisoned(&err);
        return Err(err);
    }
    Ok(after)
}

// ===== 历史/采样数据结构 =====

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PowerSample {
    #[serde(rename = "T")]
    t: i64,
    power_w: f64,
    current_a: f64,
    voltage_v: f64,
    soc: i32,
    ac_online: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct BatteryHistoryPoint {
    #[serde(rename = "T")]
    t: i64,
    time: String,
    soc: i32,
    on_ac: bool,
    power_w: f64,
    current_a: f64,
    voltage_v: f64,
    health_percent: i32,
    full_mwh: i32,
    designed_mwh: i32,
    cycle_count: i32,
}

fn history_path() -> std::path::PathBuf {
    let mut p = config::config_path();
    p.pop();
    p.push("battery-history.json");
    p
}

fn read_ac_type() -> i32 {
    match firmware::get_byte(firmware::METHOD_SYSTEM_AC_TYPE) {
        Ok(v) if v != 255 => v as i32,
        _ => -1,
    }
}

// ===== 模块状态 =====

struct BState {
    guard_msg: String,
    guard_utc: String,
    full_charge_once_active: bool,
    fcl_low: i32,
    fcl_high: i32,
    over_high_streak: i32,
    auto_paused_for_over_high: bool,
    power_samples: VecDeque<PowerSample>,
    battery_history: Vec<BatteryHistoryPoint>,
    started: Instant,
    last_power_ms: i64,
    last_guard_ms: i64,
    last_history_ms: i64,
    power_warned: bool,
}

pub struct BatteryModule {
    inner: Mutex<BState>,
}

impl BatteryModule {
    pub fn new() -> Self {
        let mut history: Vec<BatteryHistoryPoint> = std::fs::read_to_string(history_path())
            .ok()
            .and_then(|t| serde_json::from_str::<Vec<BatteryHistoryPoint>>(&t).ok())
            .unwrap_or_default();
        history.sort_by_key(|p| p.t);
        if history.len() > BATTERY_HISTORY_CAPACITY {
            let drop_n = history.len() - BATTERY_HISTORY_CAPACITY;
            history.drain(0..drop_n);
        }
        let now = win::now_unix_ms();
        Self {
            inner: Mutex::new(BState {
                guard_msg: String::new(),
                guard_utc: String::new(),
                full_charge_once_active: false,
                fcl_low: 0,
                fcl_high: 0,
                over_high_streak: 0,
                auto_paused_for_over_high: false,
                power_samples: VecDeque::with_capacity(POWER_HISTORY_CAPACITY),
                battery_history: history,
                started: Instant::now(),
                last_power_ms: now - 1000,
                last_guard_ms: 0,
                last_history_ms: now - 40_000,
                power_warned: false,
            }),
        }
    }

    fn set_guard(st: &mut BState, msg: &str) {
        st.guard_msg = msg.to_string();
        st.guard_utc = win::format_local_datetime(win::now_unix_ms());
    }

    fn guard_msg(&self) -> String {
        let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.guard_msg.clone()
    }

    fn guard_utc(&self) -> String {
        let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.guard_utc.clone()
    }

    pub fn full_charge_once_active(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .full_charge_once_active
    }

    fn lock_op(&self) -> Result<std::sync::MutexGuard<'_, BState>, String> {
        match self.inner.try_lock() {
            Ok(g) => Ok(g),
            Err(std::sync::TryLockError::WouldBlock) => {
                Err("上一次 EC 操作仍在执行，请稍候".to_string())
            }
            Err(std::sync::TryLockError::Poisoned(p)) => Ok(p.into_inner()),
        }
    }

    fn build_status_locked(&self, st: &BState, s: Option<&Snap>, error: &str, cfg: &BattCfg) -> Value {
        self.build_status_opt(Some(st), s, error, cfg)
    }

    fn build_status_opt(&self, st: Option<&BState>, s: Option<&Snap>, error: &str, cfg: &BattCfg) -> Value {
        let s_opt = s;
        json!({
            "Available": s_opt.is_some(),
            "Poisoned": is_poisoned(),
            "PoisonReason": poison_reason(),
            "Error": error,
            "Soc": s_opt.map(|x| x.soc).unwrap_or(0),
            "WindowsSoc": windows_soc_percent(),
            "AcOnline": s_opt.map(|x| x.ac()).unwrap_or(false),
            "BatteryPresent": s_opt.map(|x| x.battery_present()).unwrap_or(false),
            "Charging": s_opt.map(|x| x.charging()).unwrap_or(false),
            "Discharging": s_opt.map(|x| x.discharging()).unwrap_or(false),
            "Mode": s_opt.map(|x| x.mode).unwrap_or(0),
            "State": s_opt.map(|x| x.state).unwrap_or(0),
            "NativeSubstate": s_opt.map(|x| x.sub_state).unwrap_or(0),
            "NativeHigh": s_opt.map(|x| x.native_high).unwrap_or(0),
            "NativeLow": s_opt.map(|x| x.native_low).unwrap_or(0),
            "MailboxCommand": s_opt.map(|x| x.mailbox_command).unwrap_or(0),
            "MailboxResult": s_opt.map(|x| x.mailbox_result).unwrap_or(0),
            "MailboxHigh": s_opt.map(|x| x.mailbox_high).unwrap_or(0),
            "MailboxLow": s_opt.map(|x| x.mailbox_low).unwrap_or(0),
            "FirmwareVersion": s_opt.map(|x| x.firmware_version()).unwrap_or_default(),
            "ShutdownFlag": s_opt.map(|x| x.shutdown_flag()).unwrap_or(false),
            "RequestedCurrentZero": s_opt.map(|x| x.requested_current_zero()).unwrap_or(false),
            "Raw8394": s_opt.map(|x| x.r8394).unwrap_or(0),
            "Raw8395": s_opt.map(|x| x.r8395).unwrap_or(0),
            "AllowWrite": cfg.allow_write,
            "ConfigLow": cfg.low,
            "ConfigHigh": cfg.high,
            "AllowInitialDischarge": cfg.allow_initial_discharge,
            "DriverReady": ec::global().is_ok(),
            "Paused": s_opt.map(|x| x.is_paused()).unwrap_or(false),
            "FullChargeOnceActive": st.map(|x| x.full_charge_once_active).unwrap_or(false),
            "FullChargeOnceLow": st.map(|x| x.fcl_low).unwrap_or(0),
            "FullChargeOnceHigh": st.map(|x| x.fcl_high).unwrap_or(0),
            "GuardEnabled": cfg.guard_enabled,
            "GuardLastMessage": if cfg.guard_enabled { st.map(|x| x.guard_msg.clone()).unwrap_or_default() } else { String::new() },
            "GuardLastUtc": if cfg.guard_enabled { st.map(|x| x.guard_utc.clone()).unwrap_or_default() } else { String::new() },
            "AcType": if s_opt.is_some() { read_ac_type() } else { -1 },
        })
    }

    fn build_status(&self, st: &BState, s: Option<&Snap>, error: &str, cfg: &BattCfg) -> Value {
        self.build_status_locked(st, s, error, cfg)
    }

    // ===== RPC: 只读状态 =====

    pub fn get_status(&self, cfg: &BattCfg) -> (bool, String, Value) {
        let mut st = match self.lock_op() {
            Ok(g) => g,
            Err(e) => return (false, e.clone(), self.status_err_locked(cfg, &e)),
        };
        if ec::global().is_err() {
            let m = "EC 驱动未初始化（需以管理员身份运行）";
            return (false, m.to_string(), self.build_status(&st, None, m, cfg));
        }
        if is_poisoned() {
            let m = format!("EC 通道已锁定：{}", poison_reason());
            return (false, m.clone(), self.build_status(&st, None, &m, cfg));
        }
        match read_snapshot() {
            Ok(s) => {
                let _ = &mut st;
                (true, "获取成功".to_string(), self.build_status(&st, Some(&s), "", cfg))
            }
            Err(e) => (false, e.clone(), self.build_status(&st, None, &e, cfg)),
        }
    }

    fn status_err_locked(&self, cfg: &BattCfg, err: &str) -> Value {
        // 不阻塞等待正在进行的 EC 事务：try_lock 失败时按无状态快照返回错误
        match self.inner.try_lock() {
            Ok(g) => self.build_status_opt(Some(&g), None, err, cfg),
            Err(std::sync::TryLockError::WouldBlock) => self.build_status_opt(None, None, err, cfg),
            Err(std::sync::TryLockError::Poisoned(p)) => {
                let g = p.into_inner();
                self.build_status_opt(Some(&g), None, err, cfg)
            }
        }
    }

    pub fn reset_channel(&self, cfg: &BattCfg) -> (bool, String, Value) {
        let _st = match self.lock_op() {
            Ok(g) => g,
            Err(e) => return (false, e.clone(), self.status_err_locked(cfg, &e)),
        };
        reset_poison();
        (true, "EC 通道已重置，可重新读取状态".to_string(), json!(null))
    }

    // ===== RPC: 写入 =====

    pub fn enable(&self, low: i32, high: i32, allow_initial_discharge: bool, cfg: &BattCfg) -> (bool, String, Value) {
        if low < 1 || high > 100 || low >= high {
            let e = "参数无效：需满足 0 < 下限 < 上限 ≤ 100";
            return (false, e.to_string(), self.status_err_locked(cfg, e));
        }
        if !cfg.allow_write {
            let e = "未允许写入 EC：请先打开「允许写入 EC」开关并确认风险后再启用";
            return (false, e.to_string(), self.status_err_locked(cfg, e));
        }
        let mut st = match self.lock_op() {
            Ok(g) => g,
            Err(e) => return (false, e.clone(), self.status_err_locked(cfg, &e)),
        };
        if ec::global().is_err() {
            let e = "EC 驱动未初始化（需以管理员身份运行）";
            return (false, e.to_string(), self.build_status(&st, None, e, cfg));
        }
        if is_poisoned() {
            let e = format!("EC 通道已锁定：{}（确认状态后点击「重置通道」）", poison_reason());
            return (false, e.clone(), self.build_status(&st, None, &e, cfg));
        }
        match enable_core(low, high, allow_initial_discharge) {
            Ok(after) => {
                st.full_charge_once_active = false;
                st.auto_paused_for_over_high = false;
                Self::set_guard(&mut st, &format!("阈值 {low}%~{high}% 已生效（固件停充，不主动放电）"));
                let msg = format!("已启用充电阈值：{low}% ~ {high}%（当前电量高于上限时固件会停充，不会主动放电）");
                (
                    true,
                    msg,
                    self.build_status(&st, Some(&after), "", cfg),
                )
            }
            Err(e) => {
                let status = self.build_status(&st, None, &e, cfg);
                (false, e, status)
            }
        }
    }

    pub fn disable(&self, cfg: &BattCfg) -> (bool, String, Value) {
        let mut st = match self.lock_op() {
            Ok(g) => g,
            Err(e) => return (false, e.clone(), self.status_err_locked(cfg, &e)),
        };
        if ec::global().is_err() {
            let e = "EC 驱动未初始化（需以管理员身份运行）";
            return (false, e.to_string(), self.build_status(&st, None, e, cfg));
        }
        if is_poisoned() {
            let e = format!("EC 通道已锁定：{}（确认状态后点击「重置通道」）", poison_reason());
            return (false, e.clone(), self.build_status(&st, None, &e, cfg));
        }
        match disable_core() {
            Ok(after) => {
                st.full_charge_once_active = false;
                st.auto_paused_for_over_high = false;
                (true, "已恢复默认充电".to_string(), self.build_status(&st, Some(&after), "", cfg))
            }
            Err(e) => {
                let status = self.build_status(&st, None, &e, cfg);
                (false, e, status)
            }
        }
    }

    pub fn pause(&self, cfg: &BattCfg) -> (bool, String, Value) {
        if !cfg.allow_write {
            let e = "未允许写入 EC：请先打开「允许写入 EC」开关";
            return (false, e.to_string(), self.status_err_locked(cfg, e));
        }
        let mut st = match self.lock_op() {
            Ok(g) => g,
            Err(e) => return (false, e.clone(), self.status_err_locked(cfg, &e)),
        };
        if ec::global().is_err() {
            let e = "EC 驱动未初始化（需以管理员身份运行）";
            return (false, e.to_string(), self.build_status(&st, None, e, cfg));
        }
        if is_poisoned() {
            let e = format!("EC 通道已锁定：{}（确认状态后点击「重置通道」）", poison_reason());
            return (false, e.clone(), self.build_status(&st, None, &e, cfg));
        }
        let result = (|| -> Result<Snap, String> {
            let mut before = read_snapshot()?;
            validate(&before, false)?;
            if before.is_paused() {
                return Ok(before);
            }
            if before.mode != MODE_NORMAL {
                before = disable_core()?;
            }
            if !before.normal_policy_active() || !before.native_state_clean() {
                return Err(format!(
                    "EC 当前状态无法直接暂停（{}），请先恢复默认充电后再试",
                    before.state_detail()
                ));
            }
            check_mailbox(MODE_NORMAL)?;
            ec_write(0x8151, SUB_STOP)?;
            check_mailbox(MODE_NORMAL)?;
            ec_write(0x8150, TRIGGER)?;
            finish_command(MODE_NORMAL_POLICY)?;

            let deadline = Instant::now() + Duration::from_secs(8);
            loop {
                match read_snapshot() {
                    Ok(s) if s.is_paused() && s.requested_current_zero() => {
                        st.full_charge_once_active = false;
                        st.auto_paused_for_over_high = false;
                        Self::set_guard(&mut st, "充电已暂停，恢复充电后守护才继续生效");
                        return Ok(s);
                    }
                    Ok(s) => {
                        if Instant::now() >= deadline {
                            return Err(format!("暂停充电状态未确认（{}）", s.state_detail()));
                        }
                    }
                    Err(e) => {
                        if Instant::now() >= deadline {
                            return Err(format!("暂停充电状态未确认（{e}）"));
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        })();
        match result {
            Ok(s) => (
                true,
                "已暂停充电（固件停止向电池充电）".to_string(),
                self.build_status(&st, Some(&s), "", cfg),
            ),
            Err(e) => {
                let status = self.build_status(&st, None, &e, cfg);
                (false, e, status)
            }
        }
    }

    pub fn resume(&self, cfg: &BattCfg) -> (bool, String, Value) {
        let mut st = match self.lock_op() {
            Ok(g) => g,
            Err(e) => return (false, e.clone(), self.status_err_locked(cfg, &e)),
        };
        if ec::global().is_err() {
            let e = "EC 驱动未初始化（需以管理员身份运行）";
            return (false, e.to_string(), self.build_status(&st, None, e, cfg));
        }
        if is_poisoned() {
            let e = format!("EC 通道已锁定：{}（确认状态后点击「重置通道」）", poison_reason());
            return (false, e.clone(), self.build_status(&st, None, &e, cfg));
        }
        let result = (|| -> Result<(Snap, String), String> {
            let before = read_snapshot()?;
            validate(&before, false)?;
            if before.mode == MODE_NORMAL {
                return Ok((before.clone(), "当前未暂停充电（已是默认策略）".to_string()));
            }
            if cfg.guard_enabled && cfg.allow_write {
                let low = cfg.low.clamp(1, 99);
                let high = cfg.high.clamp(2, 100);
                if low < high {
                    match enable_core(low, high, false) {
                        Ok(after) => {
                            st.over_high_streak = 0;
                            st.auto_paused_for_over_high = false;
                            Self::set_guard(&mut st, &format!("已恢复充电并重新启用阈值 {low}%~{high}%"));
                            return Ok((
                                after,
                                format!("已恢复充电并重新启用阈值 {low}%~{high}%"),
                            ));
                        }
                        Err(thr_err) => {
                            Self::set_guard(&mut st, &format!("恢复充电被拦截：{thr_err}"));
                            return Err(format!("恢复充电被拦截：{thr_err}"));
                        }
                    }
                }
            }
            let after = disable_core()?;
            Ok((after, "已恢复充电（按默认策略）".to_string()))
        })();
        match result {
            Ok((s, msg)) => (true, msg, self.build_status(&st, Some(&s), "", cfg)),
            Err(e) => {
                let status = self.build_status(&st, None, &e, cfg);
                (false, e, status)
            }
        }
    }

    pub fn charge_to_full_once(&self, cfg: &BattCfg) -> (bool, String, Value) {
        if !cfg.allow_write {
            let e = "未允许写入 EC：请先打开「允许写入 EC」开关";
            return (false, e.to_string(), self.status_err_locked(cfg, e));
        }
        let mut st = match self.lock_op() {
            Ok(g) => g,
            Err(e) => return (false, e.clone(), self.status_err_locked(cfg, &e)),
        };
        if ec::global().is_err() {
            let e = "EC 驱动未初始化（需以管理员身份运行）";
            return (false, e.to_string(), self.build_status(&st, None, e, cfg));
        }
        if is_poisoned() {
            let e = format!("EC 通道已锁定：{}（确认状态后点击「重置通道」）", poison_reason());
            return (false, e.clone(), self.build_status(&st, None, &e, cfg));
        }
        let result = (|| -> Result<(Snap, String), String> {
            let before = read_snapshot()?;
            validate(&before, false)?;
            if st.full_charge_once_active {
                return Ok((before, "已在充满一次过程中".to_string()));
            }
            if before.mode != MODE_NATIVE || before.state != STATE_NATIVE {
                return Err("当前未启用充电阈值，无需「充满一次」".to_string());
            }
            let mut low = before.native_low as i32;
            let mut high = before.native_high as i32;
            if low < 1 || high > 100 || low >= high {
                low = cfg.low;
                high = cfg.high;
            }
            let after = match disable_core() {
                Ok(v) => v,
                Err(e) => {
                    Self::set_guard(&mut st, &format!("充满一次启动失败：{e}"));
                    return Err(e);
                }
            };
            st.fcl_low = low;
            st.fcl_high = high;
            st.full_charge_once_active = true;
            Self::set_guard(&mut st, &format!("充满一次中：临时取消阈值，充满 100% 后恢复 {low}%~{high}%"));
            Ok((
                after,
                format!("已临时取消阈值，正在充至 100%；拔电使电量低于上限后再插电、或点「立即恢复阈值」可恢复 {low}%~{high}%"),
            ))
        })();
        match result {
            Ok((s, msg)) => (true, msg, self.build_status(&st, Some(&s), "", cfg)),
            Err(e) => {
                let status = self.build_status(&st, None, &e, cfg);
                (false, e, status)
            }
        }
    }

    pub fn cancel_full_charge_once(&self, allow_high_soc: bool, cfg: &BattCfg) -> (bool, String, Value) {
        let mut st = match self.lock_op() {
            Ok(g) => g,
            Err(e) => return (false, e.clone(), self.status_err_locked(cfg, &e)),
        };
        if ec::global().is_err() {
            let e = "EC 驱动未初始化（需以管理员身份运行）";
            return (false, e.to_string(), self.build_status(&st, None, e, cfg));
        }
        if is_poisoned() {
            let e = format!("EC 通道已锁定：{}（确认状态后点击「重置通道」）", poison_reason());
            return (false, e.clone(), self.build_status(&st, None, &e, cfg));
        }
        let result = (|| -> Result<(Snap, String), String> {
            let before = read_snapshot()?;
            validate(&before, false)?;
            if !st.full_charge_once_active {
                return Ok((before, "当前没有进行中的「充满一次」".to_string()));
            }
            let low = st.fcl_low;
            let high = st.fcl_high;
            if low < 1 || high > 100 || low >= high {
                st.full_charge_once_active = false;
                return Err("原阈值参数无效，已取消「充满一次」，请重新设置阈值".to_string());
            }
            match enable_core(low, high, allow_high_soc) {
                Ok(after) => {
                    st.full_charge_once_active = false;
                    st.auto_paused_for_over_high = false;
                    Self::set_guard(&mut st, &format!("充满一次已结束：已恢复阈值 {low}%~{high}%"));
                    Ok((after, format!("已恢复阈值 {low}% ~ {high}%")))
                }
                Err(e) => {
                    Self::set_guard(&mut st, &format!("充满一次恢复阈值失败：{e}"));
                    Err(e)
                }
            }
        })();
        match result {
            Ok((s, msg)) => (true, msg, self.build_status(&st, Some(&s), "", cfg)),
            Err(e) => {
                let status = self.build_status(&st, None, &e, cfg);
                (false, e, status)
            }
        }
    }

    // ===== RPC: 诊断 / 历史 =====

    pub fn get_diagnostics(&self, cfg: &BattCfg) -> (bool, String, Value) {
        let _st = match self.lock_op() {
            Ok(g) => g,
            Err(e) => return (false, e.clone(), Value::Null),
        };
        let driver_ready = ec::global().is_ok();
        let poisoned = is_poisoned();
        let regs: [(&str, u16, &str); 21] = [
            ("电量 SOC", 0x847C, "0x847C: EC 电量百分比"),
            ("电源/电池标志", 0x8460, "bit0 接电 / bit1 电池存在 / bit2 充电 / bit3 放电"),
            ("EC 模式", 0x83C0, "0x00 默认 / 0x02 策略态 / 0x48 原生阈值"),
            ("EC 状态", 0x8370, "正常状态码集合见协议"),
            ("原生阈值子状态", 0x83A0, "0 空闲 / >0 过渡态"),
            ("原生上限阈值", 0x83A1, "电量达到该值时停充 (%)"),
            ("原生下限阈值", 0x83A2, "电量降到该值时开始充电 (%)"),
            ("Mailbox 命令", 0x8150, "0 空闲; 0x10 触发命令"),
            ("Mailbox 子命令", 0x8151, "0x0D 设阈值 / 0x0E 停充 / 0x0F 恢复默认"),
            ("Mailbox 结果", 0x8152, "0x55 成功"),
            ("Mailbox 上限参数", 0x8153, "最近写入的上限 (%)"),
            ("Mailbox 下限参数", 0x8154, "最近写入的下限 (%)"),
            ("状态寄存器 8394", 0x8394, "过渡/异常辅助判断"),
            ("状态寄存器 8395", 0x8395, "bit0~2 过渡标志"),
            ("请求电流高字节", 0x837C, "与 0x837D 同为 0 表示请求电流 0"),
            ("请求电流低字节", 0x837D, "语义未完全确认"),
            ("关机标志寄存器", 0x83C1, "bit4 关机标志 (只读)"),
            ("固件版本字节 1", 0x8410, "版本显示 XX.XX.XX.XX"),
            ("固件版本字节 2", 0x8411, ""),
            ("固件版本字节 3", 0x8412, ""),
            ("固件版本字节 4", 0x8413, ""),
        ];
        let mut items = Vec::with_capacity(regs.len());
        let mut first_error = String::new();
        for (name, addr, note) in regs {
            let mut val: Option<u8> = None;
            if driver_ready && !poisoned {
                val = ec::global().ok().and_then(|e| e.kbc_read(addr).ok());
            }
            if val.is_none() && first_error.is_empty() {
                first_error = if !driver_ready {
                    "EC 驱动未初始化".to_string()
                } else if poisoned {
                    poison_reason()
                } else {
                    "读取失败".to_string()
                };
            }
            items.push(json!({
                "Name": name,
                "Address": format!("0x{addr:04X}"),
                "Value": val.map(|v| v as i32).unwrap_or(-1),
                "Hex": val.map(|v| format!("0x{v:02X}")).unwrap_or_else(|| "--".to_string()),
                "Note": note,
            }));
        }
        let _ = cfg;
        (
            true,
            "获取成功".to_string(),
            json!({
                "DriverReady": driver_ready,
                "Poisoned": poisoned,
                "PoisonReason": poison_reason(),
                "Error": first_error,
                "Items": items,
            }),
        )
    }

    pub fn get_health(&self) -> (bool, String, Value) {
        let h = hwinfo::battery_health();
        match serde_json::to_value(&h) {
            Ok(v) => (true, "获取成功".to_string(), v),
            Err(e) => (false, format!("读取电池健康信息失败：{e}"), Value::Null),
        }
    }

    pub fn get_power_history(&self) -> (bool, String, Value) {
        let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let items: Vec<&PowerSample> = st.power_samples.iter().collect();
        (
            true,
            "获取成功".to_string(),
            json!({
                "Supported": !items.is_empty(),
                "IntervalMs": POWER_SAMPLE_INTERVAL_MS,
                "Capacity": POWER_HISTORY_CAPACITY,
                "Items": items,
            }),
        )
    }

    pub fn get_battery_history(&self) -> (bool, String, Value) {
        let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        (
            true,
            "获取成功".to_string(),
            json!({
                "Capacity": BATTERY_HISTORY_CAPACITY,
                "File": history_path().to_string_lossy(),
                "Items": st.battery_history,
            }),
        )
    }

    pub fn clear_battery_history(&self) -> (bool, String, Value) {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.battery_history.clear();
        let _ = std::fs::remove_file(history_path());
        (true, "已清空电池历史记录".to_string(), Value::Null)
    }

    // ===== 后台节拍（由 daemon 1s 循环调用）=====

    pub fn tick(&self, cfg: &BattCfg) {
        let mut st = match self.inner.try_lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        let now = Instant::now();
        let now_ms = win::now_unix_ms();
        // 充电功率采样 3s
        if now.duration_since(st.started).as_millis() >= 2000
            && now_ms - st.last_power_ms >= POWER_SAMPLE_INTERVAL_MS
        {
            st.last_power_ms = now_ms;
            sample_power(&mut st);
        }
        // 充满一次 / 阈值守护：每 20s，首次 15s
        if now.duration_since(st.started).as_secs() >= 15
            && (st.last_guard_ms == 0 || now_ms - st.last_guard_ms >= 20_000)
        {
            st.last_guard_ms = now_ms;
            if st.full_charge_once_active {
                process_full_charge_once(&mut st, cfg);
            } else {
                guard_tick(&mut st, cfg);
            }
        }
        // 电池历史 60s（首次 20s）
        if now.duration_since(st.started).as_secs() >= 20
            && (st.last_history_ms == 0 || now_ms - st.last_history_ms >= 60_000)
        {
            st.last_history_ms = now_ms;
            record_battery_history(&mut st);
        }
    }
}

fn sample_power(st: &mut BState) {
    let mut power_w = 0.0f64;
    let mut voltage_v = 0.0f64;
    let mut got = false;
    let res = crate::wmi::with_session("root\\WMI", |w| -> Result<(), String> {
        let rows = w.query(
            "SELECT ChargeRate,DischargeRate,Voltage,PowerOnline FROM BatteryStatus",
            &["ChargeRate", "DischargeRate", "Voltage", "PowerOnline"],
        )?;
        if let Some(r) = rows.first() {
            let charge = r.i64("ChargeRate").unwrap_or(0);
            let discharge = r.i64("DischargeRate").unwrap_or(0);
            let mv = r.i64("Voltage").unwrap_or(0);
            if mv > 0 {
                voltage_v = mv as f64 / 1000.0;
            }
            if charge > 0 {
                power_w = charge as f64 / 1000.0;
            } else if discharge > 0 {
                power_w = -(discharge as f64) / 1000.0;
            }
            got = true;
        }
        Ok(())
    });
    if res.is_err() || !got {
        if !st.power_warned {
            st.power_warned = true;
        }
        return;
    }
    let current_a = if voltage_v > 0.05 { power_w / voltage_v } else { 0.0 };
    let item = PowerSample {
        t: win::now_unix_ms(),
        power_w: (power_w * 100.0).round() / 100.0,
        current_a: (current_a * 100.0).round() / 100.0,
        voltage_v: (voltage_v * 1000.0).round() / 1000.0,
        soc: windows_soc_percent(),
        ac_online: windows_ac_online(),
    };
    st.power_samples.push_back(item);
    while st.power_samples.len() > POWER_HISTORY_CAPACITY {
        st.power_samples.pop_front();
    }
}

fn record_battery_history(st: &mut BState) {
    let Some(last) = st.power_samples.back().cloned() else {
        return;
    };
    let h = hwinfo::battery_health();
    let now_ms = win::now_unix_ms();
    let point = BatteryHistoryPoint {
        t: now_ms / 1000,
        time: win::format_local_datetime(now_ms),
        soc: windows_soc_percent(),
        on_ac: last.ac_online,
        power_w: last.power_w,
        current_a: last.current_a,
        voltage_v: last.voltage_v,
        health_percent: if h.supported { h.health_percent } else { -1 },
        full_mwh: h.full_charged_capacity_mwh.min(i32::MAX as u64) as i32,
        designed_mwh: h.designed_capacity_mwh.min(i32::MAX as u64) as i32,
        cycle_count: h.cycle_count,
    };
    st.battery_history.push(point);
    while st.battery_history.len() > BATTERY_HISTORY_CAPACITY {
        st.battery_history.remove(0);
    }
    let path = history_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string(&st.battery_history) {
        let _ = std::fs::write(path, text);
    }
}

fn process_full_charge_once(st: &mut BState, cfg: &BattCfg) {
    if !st.full_charge_once_active {
        return;
    }
    if !cfg.allow_write || is_poisoned() || ec::global().is_err() {
        return;
    }
    let low = st.fcl_low;
    let high = st.fcl_high;
    if low < 1 || high > 100 || low >= high {
        st.full_charge_once_active = false;
        return;
    }
    let ac = windows_ac_online();
    let soc = windows_soc_percent();
    let can_try = ac && soc >= 0 && (soc < high || (soc >= 100 && cfg.allow_initial_discharge));
    if !can_try {
        if soc >= 100 {
            BatteryModule::set_guard(
                st,
                &format!(
                    "已充满 100%：请拔电用到低于 {high}% 后再插电（固件不会主动放电），或点「立即恢复阈值」恢复 {low}%~{high}%"
                ),
            );
        } else if soc >= high {
            BatteryModule::set_guard(
                st,
                &format!(
                    "当前电量 {soc}% 仍高于上限 {high}%：固件不会主动放电，请拔电用到 {high}% 以下再插电，或点「立即恢复阈值」恢复 {low}%~{high}%"
                ),
            );
        }
        return;
    }
    let snap = match read_snapshot() {
        Ok(s) => s,
        Err(e) => {
            BatteryModule::set_guard(st, &format!("充满一次：回读 EC 失败 {e}"));
            return;
        }
    };
    if let Err(e) = validate(&snap, true) {
        BatteryModule::set_guard(st, &format!("充满一次：等待恢复条件 {e}"));
        return;
    }
    let ec_soc = (snap.soc as i32).max(soc);
    if ec_soc >= high && !(ec_soc >= 100 && cfg.allow_initial_discharge) {
        BatteryModule::set_guard(
            st,
            &format!("充满一次：电量 {ec_soc}% 仍高于上限 {high}%，等待放电"),
        );
        return;
    }
    match enable_core(low, high, cfg.allow_initial_discharge) {
        Ok(_) => {
            st.full_charge_once_active = false;
            st.auto_paused_for_over_high = false;
            BatteryModule::set_guard(st, &format!("充满一次完成：已恢复阈值 {low}%~{high}%"));
        }
        Err(e) => {
            BatteryModule::set_guard(st, &format!("充满一次：恢复阈值 {low}%~{high}% 失败：{e}"));
        }
    }
}

fn guard_tick(st: &mut BState, cfg: &BattCfg) {
    if st.full_charge_once_active {
        return;
    }
    if !cfg.guard_enabled || !cfg.allow_write {
        return;
    }
    if is_poisoned() || ec::global().is_err() {
        return;
    }
    let low = cfg.low.clamp(1, 99);
    let high = cfg.high.clamp(2, 100);
    if low >= high {
        return;
    }
    let snap = match read_snapshot() {
        Ok(s) => s,
        Err(e) => {
            BatteryModule::set_guard(st, &format!("读取失败: {e}"));
            return;
        }
    };
    if snap.is_paused() {
        st.over_high_streak = 0;
        BatteryModule::set_guard(
            st,
            if st.auto_paused_for_over_high {
                "阈值未停充：已自动暂停充电；降到上限以下后点「恢复充电」会按阈值重新启用"
            } else {
                "充电已暂停中，恢复充电后守护继续生效"
            },
        );
        return;
    }
    if snap.is_native_threshold_active(low, high) {
        let soc_now = (snap.soc as i32).max(windows_soc_percent());
        if snap.ac() && snap.charging() && soc_now > high {
            st.over_high_streak += 1;
            if st.over_high_streak < 2 {
                BatteryModule::set_guard(
                    st,
                    &format!("阈值未停充：电量 {soc_now}% 超过上限 {high}% 仍在充电，正在确认…"),
                );
                return;
            }
            st.over_high_streak = 0;
            match auto_pause_for_over_high(st) {
                Ok(()) => {
                    BatteryModule::set_guard(
                        st,
                        &format!(
                            "阈值未停充：电量 {soc_now}% 超过上限 {high}% 仍在充电，已自动暂停充电；降到 {high}% 以下后点「恢复充电」会按 {low}%~{high}% 重新启用"
                        ),
                    );
                }
                Err(e) => {
                    BatteryModule::set_guard(
                        st,
                        &format!("阈值未停充：电量 {soc_now}% 超过上限 {high}% 仍在充电，自动暂停失败：{e}"),
                    );
                }
            }
            return;
        }
        st.over_high_streak = 0;
        BatteryModule::set_guard(st, &format!("守护中：阈值 {low}%~{high}% 已生效"));
        return;
    }
    match enable_core(low, high, false) {
        Ok(_) => BatteryModule::set_guard(st, &format!("已自动恢复阈值 {low}%~{high}%")),
        Err(e) => BatteryModule::set_guard(st, &format!("待恢复 {low}%~{high}%：{e}")),
    }
}

/// 过充兜底：原生阈值模式 (0x48) 下高于上限仍充电时用 0x0E 暂停序列物理停充。
fn auto_pause_for_over_high(st: &mut BState) -> Result<(), String> {
    let cfg_allow = true; // 调用方 guard_tick 已确认 AllowWrite
    let _ = cfg_allow;
    let mut snap = read_snapshot()?;
    if snap.mode != MODE_NORMAL {
        snap = disable_core()?;
    }
    if !snap.normal_policy_active() || !snap.native_state_clean() {
        return Err(format!("EC 当前状态无法暂停（{}）", snap.state_detail()));
    }
    check_mailbox(MODE_NORMAL)?;
    ec_write(0x8151, SUB_STOP)?;
    check_mailbox(MODE_NORMAL)?;
    ec_write(0x8150, TRIGGER)?;
    finish_command(MODE_NORMAL_POLICY)?;
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        match read_snapshot() {
            Ok(s) if s.is_paused() && s.requested_current_zero() => {
                st.full_charge_once_active = false;
                st.auto_paused_for_over_high = true;
                return Ok(());
            }
            Ok(s) => {
                if Instant::now() >= deadline {
                    return Err(format!("暂停状态未确认（{}）", s.state_detail()));
                }
            }
            Err(e) => {
                if Instant::now() >= deadline {
                    return Err(format!("暂停状态未确认（{e}）"));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}
