//! THRM Core 双向联动（Rust 移植自 Server/Core/Services/ThrmIpcClient.cs +
//! Controllers/ThrmLinkController.cs）。
//!
//! 命名管道 `\\.\pipe\THRM-IPC`（兼容 `BS2PRO-Controller-IPC`），每行一条 JSON 帧，
//! 短连接请求-响应。状态机由 daemon 1s 后台循环驱动（按 PollIntervalMs 节流）。

use crate::config::Config;
use crate::win;
use serde_json::{json, Map, Value};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const PRIMARY_PIPE: &str = r"\\.\pipe\THRM-IPC";
const LEGACY_PIPE: &str = r"\\.\pipe\BS2PRO-Controller-IPC";
const PROTOCOL_VERSION: &str = "3.0";
const CONNECT_TIMEOUT_MS: u64 = 1200;
const READ_TIMEOUT_MS: u64 = 4000;
const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
const THRM_CURVE_RPM_MAX: i32 = 5000;

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const OPEN_EXISTING: u32 = 3;
const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
const ERROR_IO_PENDING: u32 = 997;
const ERROR_PIPE_BUSY: u32 = 231;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_TIMEOUT: u32 = 258;
const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;

#[repr(C)]
struct Overlapped {
    internal: usize,
    internal_high: usize,
    offset: u32,
    offset_high: u32,
    h_event: *mut c_void,
}

impl Default for Overlapped {
    fn default() -> Self {
        Self {
            internal: 0,
            internal_high: 0,
            offset: 0,
            offset_high: 0,
            h_event: std::ptr::null_mut(),
        }
    }
}

extern "system" {
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        security: *mut c_void,
        disposition: u32,
        flags: u32,
        template: *mut c_void,
    ) -> *mut c_void;
    fn WaitNamedPipeW(name: *const u16, timeout_ms: u32) -> i32;
    fn CreateEventW(attr: *mut c_void, manual: i32, initial: i32, name: *const u16) -> *mut c_void;
    fn WaitForSingleObject(h: *mut c_void, ms: u32) -> u32;
    fn GetOverlappedResult(h: *mut c_void, ov: *mut Overlapped, transferred: *mut u32, wait: i32) -> i32;
    fn ReadFile(h: *mut c_void, buf: *mut u8, len: u32, read: *mut u32, ov: *mut Overlapped) -> i32;
    fn WriteFile(h: *mut c_void, buf: *const u8, len: u32, written: *mut u32, ov: *mut Overlapped) -> i32;
    fn CancelIoEx(h: *mut c_void, ov: *mut Overlapped) -> i32;
    fn CloseHandle(h: *mut c_void) -> i32;
    fn ResetEvent(h: *mut c_void) -> i32;
    fn GetLastError() -> u32;
}

struct PipeConn {
    handle: *mut c_void,
    event: *mut c_void,
    buf: Vec<u8>,
}

unsafe impl Send for PipeConn {}

impl Drop for PipeConn {
    fn drop(&mut self) {
        unsafe {
            if !self.handle.is_null() && self.handle != INVALID_HANDLE_VALUE {
                CloseHandle(self.handle);
            }
            if !self.event.is_null() {
                CloseHandle(self.event);
            }
        }
    }
}

impl PipeConn {
    fn open(name: &str, timeout_ms: u64) -> Result<Self, String> {
        let wide = win::to_wide(name);
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Err(format!("连接 {name} 超时"));
            }
            let remain = (deadline - now).as_millis().min(u32::MAX as u128).max(1) as u32;
            unsafe { WaitNamedPipeW(wide.as_ptr(), remain) };
            let h = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    std::ptr::null_mut(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    std::ptr::null_mut(),
                )
            };
            if h != INVALID_HANDLE_VALUE && !h.is_null() {
                let ev = unsafe { CreateEventW(std::ptr::null_mut(), 1, 0, std::ptr::null()) };
                if ev.is_null() {
                    unsafe { CloseHandle(h) };
                    return Err("创建管道事件失败".to_string());
                }
                return Ok(Self {
                    handle: h,
                    event: ev,
                    buf: Vec::with_capacity(4096),
                });
            }
            let err = unsafe { GetLastError() };
            if err != ERROR_PIPE_BUSY && err != 2 {
                return Err(format!("打开管道 {name} 失败 (错误 {err})"));
            }
            if Instant::now() >= deadline {
                return Err(format!("连接 {name} 超时"));
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    fn write_all(&mut self, bytes: &[u8], timeout_ms: u64) -> Result<(), String> {
        let mut offset = 0usize;
        while offset < bytes.len() {
            let mut ov = Overlapped {
                h_event: self.event,
                ..Default::default()
            };
            unsafe { ResetEvent(self.event) };
            let mut written = 0u32;
            let chunk = &bytes[offset..];
            let ok = unsafe {
                WriteFile(
                    self.handle,
                    chunk.as_ptr(),
                    chunk.len() as u32,
                    &mut written,
                    &mut ov,
                )
            };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err != ERROR_IO_PENDING {
                    return Err(format!("写入 THRM 管道失败 (错误 {err})"));
                }
                let w = unsafe { WaitForSingleObject(self.event, timeout_ms as u32) };
                if w == WAIT_TIMEOUT {
                    unsafe {
                        CancelIoEx(self.handle, &mut ov);
                        let mut dn = 0u32;
                        GetOverlappedResult(self.handle, &mut ov, &mut dn, 1);
                    }
                    return Err("写入 THRM 管道超时".to_string());
                }
                let mut n = 0u32;
                let gr = unsafe { GetOverlappedResult(self.handle, &mut ov, &mut n, 0) };
                if gr == 0 {
                    return Err(format!("写入 THRM 管道失败 (错误 {})", unsafe { GetLastError() }));
                }
                written = n;
            }
            if written == 0 {
                return Err("写入 THRM 管道返回 0 字节".to_string());
            }
            offset += written as usize;
        }
        Ok(())
    }

    fn read_some(&mut self, deadline: Instant) -> Result<usize, String> {
        let now = Instant::now();
        if now >= deadline {
            return Err("THRM 管道读取超时".to_string());
        }
        let remain = (deadline - now).as_millis().min(u32::MAX as u128).max(1) as u64;
        let mut buf = [0u8; 4096];
        let mut ov = Overlapped {
            h_event: self.event,
            ..Default::default()
        };
        unsafe { ResetEvent(self.event) };
        let mut read = 0u32;
        let ok = unsafe {
            ReadFile(
                self.handle,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut read,
                &mut ov,
            )
        };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err != ERROR_IO_PENDING {
                return Err(format!("读取 THRM 管道失败 (错误 {err})"));
            }
            let w = unsafe { WaitForSingleObject(self.event, remain.min(u32::MAX as u64) as u32) };
            if w == WAIT_TIMEOUT {
                unsafe {
                    CancelIoEx(self.handle, &mut ov);
                    let mut dn = 0u32;
                    GetOverlappedResult(self.handle, &mut ov, &mut dn, 1);
                }
                return Err("THRM 管道读取超时".to_string());
            }
            let mut n = 0u32;
            let gr = unsafe { GetOverlappedResult(self.handle, &mut ov, &mut n, 0) };
            if gr == 0 {
                return Err(format!("读取 THRM 管道失败 (错误 {})", unsafe { GetLastError() }));
            }
            read = n;
        }
        if read == 0 {
            return Err("THRM 管道已关闭".to_string());
        }
        self.buf.extend_from_slice(&buf[..read as usize]);
        Ok(read as usize)
    }

    fn read_line(&mut self, deadline: Instant) -> Result<String, String> {
        loop {
            if let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=pos).collect();
                let s = String::from_utf8_lossy(&line[..pos]).trim_end_matches('\r').to_string();
                if s.len() > MAX_FRAME_BYTES {
                    return Err("THRM 响应帧过大".to_string());
                }
                return Ok(s);
            }
            if self.buf.len() > MAX_FRAME_BYTES {
                return Err("THRM 响应帧过大".to_string());
            }
            self.read_some(deadline)?;
        }
    }
}

static REQ_SEQ: AtomicU64 = AtomicU64::new(0);

/// 探测 THRM Core 管道是否可用。
pub fn is_pipe_available(connect_timeout_ms: u64) -> bool {
    for name in [PRIMARY_PIPE, LEGACY_PIPE] {
        let wide = win::to_wide(name);
        let budget = connect_timeout_ms.min(50) as u32;
        unsafe {
            WaitNamedPipeW(wide.as_ptr(), budget);
        }
        let h = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                std::ptr::null_mut(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                std::ptr::null_mut(),
            )
        };
        if h != INVALID_HANDLE_VALUE && !h.is_null() {
            unsafe { CloseHandle(h) };
            return true;
        }
        let err = unsafe { GetLastError() };
        if err == ERROR_PIPE_BUSY {
            // 管道存在但忙: 视为可用（C# NamedPipeClientStream.Connect 会等待超时后抛 TimeoutException）
            return true;
        }
    }
    false
}

/// 发送一条请求, 返回 data 字段（无 data / null 返回 None；失败返回 Err）。
pub fn request(kind: &str, data: Option<&Value>) -> Result<Option<Value>, String> {
    let seq = REQ_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    let request_id = format!("jl-rust-{}-{seq}", win::now_unix_ms());
    let mut frame = Map::new();
    frame.insert("protocolVersion".into(), json!(PROTOCOL_VERSION));
    frame.insert("requestId".into(), json!(request_id));
    frame.insert("timestamp".into(), json!(win::now_unix_ms()));
    frame.insert("type".into(), json!(kind));
    if let Some(d) = data {
        frame.insert("data".into(), d.clone());
    }
    let mut line = Value::Object(frame).to_string();
    line.push('\n');
    let bytes = line.as_bytes();

    let mut last_err = String::new();
    for name in [PRIMARY_PIPE, LEGACY_PIPE] {
        let attempt = (|| -> Result<Option<Value>, String> {
            let mut conn = PipeConn::open(name, CONNECT_TIMEOUT_MS)?;
            conn.write_all(bytes, 2000)?;
            let deadline = Instant::now() + Duration::from_millis(READ_TIMEOUT_MS);
            loop {
                let resp_line = conn.read_line(deadline)?;
                if resp_line.is_empty() {
                    continue;
                }
                let Ok(obj) = serde_json::from_str::<Value>(&resp_line) else {
                    continue;
                };
                let Some(map) = obj.as_object() else { continue };
                if map.get("isEvent").and_then(|v| v.as_bool()) == Some(true) {
                    continue;
                }
                if map.get("isResponse").and_then(|v| v.as_bool()) != Some(true) {
                    continue;
                }
                if let Some(rid) = map.get("requestId").and_then(|v| v.as_str()) {
                    if !rid.is_empty() && rid != request_id {
                        continue;
                    }
                }
                if map.get("success").and_then(|v| v.as_bool()) != Some(true) {
                    let err = map
                        .get("error")
                        .and_then(|v| v.as_str())
                        .unwrap_or("未知错误")
                        .to_string();
                    return Err(format!("THRM 拒绝请求 {kind}: {err}"));
                }
                return Ok(match map.get("data") {
                    None => None,
                    Some(Value::Null) => None,
                    Some(v) => Some(v.clone()),
                });
            }
        })();
        match attempt {
            Ok(v) => return Ok(v),
            Err(e) => {
                last_err = e;
            }
        }
    }
    Err(format!(
        "无法连接 THRM Core ({last_err})，确认 THRM 正在运行且本程序以管理员身份启动"
    ))
}

pub fn try_request(kind: &str, data: Option<&Value>) -> Option<Value> {
    request(kind, data).ok().flatten()
}

// ===== THRM 联动配置与状态 =====

#[derive(Debug, Clone)]
pub struct ThrmCfg {
    pub enabled: bool,
    pub auto_enable: bool,
    pub sync_target_temp: bool,
    pub sync_learn_mode: bool,
    pub sync_curve: bool,
    pub sync_auto_control: bool,
    pub poll_interval_ms: i64,
    pub preferred_source: String,
}

impl Default for ThrmCfg {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_enable: true,
            sync_target_temp: true,
            sync_learn_mode: true,
            sync_curve: true,
            sync_auto_control: false,
            poll_interval_ms: 2000,
            preferred_source: "jiaolong".to_string(),
        }
    }
}

impl ThrmCfg {
    fn from_value(v: Option<&Value>) -> Self {
        let mut c = Self::default();
        let Some(m) = v.and_then(|x| x.as_object()) else {
            return c;
        };
        let getb = |k: &str, d: bool| m.get(k).and_then(|x| x.as_bool()).unwrap_or(d);
        c.enabled = getb("Enabled", c.enabled);
        c.auto_enable = getb("AutoEnable", c.auto_enable);
        c.sync_target_temp = getb("SyncTargetTemp", c.sync_target_temp);
        c.sync_learn_mode = getb("SyncLearnMode", c.sync_learn_mode);
        c.sync_curve = getb("SyncCurve", c.sync_curve);
        c.sync_auto_control = getb("SyncAutoControl", c.sync_auto_control);
        if let Some(v) = m.get("PollIntervalMs").and_then(|x| x.as_i64()) {
            c.poll_interval_ms = v.clamp(1000, 10000);
        }
        if let Some(s) = m.get("PreferredSource").and_then(|x| x.as_str()) {
            c.preferred_source = s.to_string();
        }
        c
    }
}

pub fn thrm_cfg(cfg: &Config) -> ThrmCfg {
    let converted = cfg
        .fan
        .thrm_link
        .as_ref()
        .and_then(|v| serde_json::to_value(v).ok());
    ThrmCfg::from_value(converted.as_ref())
}

fn set_thrm_field(cfg: &mut Config, key: &str, val: serde_yaml::Value) {
    let mapping = cfg
        .fan
        .thrm_link
        .get_or_insert_with(|| serde_yaml::Value::Mapping(serde_yaml::Mapping::new()));
    if let Some(m) = mapping.as_mapping_mut() {
        m.insert(serde_yaml::Value::String(key.to_string()), val);
    } else {
        *mapping = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
        if let Some(m) = mapping.as_mapping_mut() {
            m.insert(serde_yaml::Value::String(key.to_string()), val);
        }
    }
}

#[derive(Debug, Clone, Default)]
struct CachedTelemetry {
    device_name: String,
    cpu_temp: f64,
    gpu_temp: f64,
    fan_rpm: i32,
    auto_control: bool,
    target_temp: i32,
    learning_bias: String,
    active_profile_name: String,
    curve_point_count: i32,
}

#[derive(Debug)]
pub struct ThrmState {
    started: bool,
    desired_enabled: bool,
    desired_init: bool,
    connected: bool,
    device_present: bool,
    last_error: String,
    last_sync_utc: String,
    success_count: i64,
    fail_count: i64,
    cached: CachedTelemetry,
    last_local_fp: String,
    last_remote_fp: String,
    last_local_auto: bool,
    last_remote_auto: bool,
    fan_probe_at_ms: i64,
    fan_probe_ok: bool,
    fan_probe_rpm: i32,
    fan_probe_name: String,
    last_poll_ms: i64,
}

impl Default for ThrmState {
    fn default() -> Self {
        Self {
            started: false,
            desired_enabled: false,
            desired_init: false,
            connected: false,
            device_present: false,
            last_error: String::new(),
            last_sync_utc: String::new(),
            success_count: 0,
            fail_count: 0,
            cached: CachedTelemetry::default(),
            last_local_fp: String::new(),
            last_remote_fp: String::new(),
            last_local_auto: false,
            last_remote_auto: false,
            fan_probe_at_ms: 0,
            fan_probe_ok: false,
            fan_probe_rpm: 0,
            fan_probe_name: String::new(),
            last_poll_ms: 0,
        }
    }
}

fn now_utc_text() -> String {
    win::format_local_datetime(win::now_unix_ms())
}

fn read_double(node: Option<&Value>, keys: &[&str]) -> f64 {
    let Some(obj) = node.and_then(|v| v.as_object()) else {
        return 0.0;
    };
    for k in keys {
        if let Some(v) = obj.get(*k) {
            if let Some(f) = v.as_f64() {
                return f;
            }
            if let Some(s) = v.as_str() {
                if let Ok(f) = s.parse::<f64>() {
                    return f;
                }
            }
        }
    }
    0.0
}

fn read_string(node: Option<&Value>, keys: &[&str]) -> String {
    let Some(obj) = node.and_then(|v| v.as_object()) else {
        return String::new();
    };
    for k in keys {
        if let Some(v) = obj.get(*k) {
            if let Some(s) = v.as_str() {
                return s.to_string();
            }
        }
    }
    String::new()
}

fn get_bool(obj: &Map<String, Value>, key: &str, fallback: bool) -> bool {
    obj.get(key).and_then(|v| v.as_bool()).unwrap_or(fallback)
}

fn fnv_hash(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

fn thrm_bias_to(mode: &str) -> &'static str {
    match mode {
        "cool" => "cooling",
        "quiet" => "quiet",
        _ => "balanced",
    }
}

fn thrm_bias_from(bias: &str) -> &'static str {
    match bias {
        "cooling" => "cool",
        "quiet" => "quiet",
        _ => "balanced",
    }
}

impl ThrmState {
    fn desired(&mut self, cfg: &Config) -> bool {
        if !self.desired_init {
            self.desired_init = true;
            self.desired_enabled = thrm_cfg(cfg).enabled;
        }
        self.desired_enabled
    }

    fn set_desired(&mut self, enabled: bool) {
        self.desired_init = true;
        self.desired_enabled = enabled;
    }

    pub fn get_state(&mut self, cfg: &Config) -> Value {
        let desired = self.desired(cfg);
        json!({
            "Enabled": desired,
            "Connected": self.connected,
            "DeviceName": self.cached.device_name,
            "CpuTemp": self.cached.cpu_temp,
            "GpuTemp": self.cached.gpu_temp,
            "FanRpm": self.cached.fan_rpm,
            "AutoControl": self.cached.auto_control,
            "TargetTemp": self.cached.target_temp,
            "LearningBias": self.cached.learning_bias,
            "ActiveProfileName": self.cached.active_profile_name,
            "CurvePointCount": self.cached.curve_point_count,
            "LastSyncUtc": self.last_sync_utc,
            "LastError": self.last_error,
            "SuccessCount": self.success_count,
            "FailCount": self.fail_count,
            "DevicePresent": self.device_present,
            "Running": self.started,
        })
    }

    pub fn is_running(&self) -> bool {
        self.started
    }

    pub fn start(&mut self) -> &'static str {
        if self.started {
            return "THRM 联动已经运行中";
        }
        self.started = true;
        self.set_desired(true);
        self.last_poll_ms = 0;
        "THRM 联动已启动"
    }

    pub fn stop(&mut self) -> &'static str {
        if !self.started {
            return "THRM 联动没有在运行中";
        }
        self.started = false;
        self.connected = false;
        "THRM 联动已停止"
    }

    pub fn set_enabled(&mut self, enabled: bool, cfg: &mut Config) -> Result<String, String> {
        set_thrm_field(cfg, "Enabled", serde_yaml::Value::Bool(enabled));
        self.set_desired(enabled);
        if enabled {
            if !self.started {
                self.start();
            }
            Ok("已开启 THRM 联动".to_string())
        } else {
            self.stop();
            Ok("已关闭 THRM 联动".to_string())
        }
    }

    /// 程序启动时把配置里的期望状态同步到运行时；返回是否变更配置。
    pub fn apply_startup_state(&mut self, cfg: &mut Config) -> bool {
        let c = thrm_cfg(cfg);
        self.desired_init = true;
        self.desired_enabled = c.enabled;
        if self.desired_enabled && !self.started {
            self.start();
        }
        false
    }

    /// 前端整体写回配置后调用：运行时期望状态覆盖配置节，避免旧快照关掉刚开好的联动。
    pub fn on_config_applied(&mut self, cfg: &mut Config) -> bool {
        let d = self.desired(cfg);
        let c = thrm_cfg(cfg);
        if c.enabled != d {
            set_thrm_field(cfg, "Enabled", serde_yaml::Value::Bool(d));
            true
        } else {
            false
        }
    }

    pub fn detect_device(&mut self) -> Value {
        let present = is_pipe_available(CONNECT_TIMEOUT_MS);
        self.device_present = present;
        let mut name = self.cached.device_name.clone();
        if present {
            if let Some(device) = try_request("GetDeviceStatus", None) {
                let detected = read_string(Some(&device), &["model", "name", "deviceName", "deviceModel"]);
                if !detected.is_empty() {
                    name = detected.clone();
                    self.cached.device_name = detected;
                }
            }
        }
        json!({ "Present": present, "DeviceName": name })
    }

    pub fn get_fan_rpm(&mut self) -> (bool, String, Value) {
        if self.started {
            return (
                true,
                "成功".to_string(),
                json!({ "Rpm": self.cached.fan_rpm, "DeviceName": self.cached.device_name }),
            );
        }
        let now = win::now_unix_ms();
        if self.fan_probe_at_ms > 0 && now - self.fan_probe_at_ms < 5000 {
            return (
                self.fan_probe_ok,
                if self.fan_probe_ok { "成功".into() } else { "未检测到 THRM Core".into() },
                json!({ "Rpm": self.fan_probe_rpm, "DeviceName": self.fan_probe_name }),
            );
        }
        self.fan_probe_at_ms = now;
        let present = is_pipe_available(300);
        let mut rpm = 0i32;
        let mut name = String::new();
        if present {
            if let Some(fan) = try_request("GetCurrentFanData", None) {
                rpm = read_double(Some(&fan), &["currentRpm", "targetRpm"]).round() as i32;
            }
            if let Some(status) = try_request("GetDeviceStatus", None) {
                name = read_string(Some(&status), &["model", "name", "deviceName", "deviceModel"]);
                if !name.is_empty() {
                    self.cached.device_name = name.clone();
                }
            }
        }
        self.fan_probe_ok = present;
        self.fan_probe_rpm = rpm;
        self.fan_probe_name = name.clone();
        (
            present,
            if present { "成功".into() } else { "未检测到 THRM Core".into() },
            json!({ "Rpm": rpm, "DeviceName": name }),
        )
    }

    pub fn test_connection(&self) -> Result<(String, Value), String> {
        if !is_pipe_available(CONNECT_TIMEOUT_MS) {
            return Ok(("未检测到 THRM Core 管道, 请确认 THRM 正在运行".to_string(), json!("")));
        }
        match try_request("GetTemperature", None) {
            Some(temp) => Ok(("THRM Core 可连接".to_string(), json!(temp.to_string()))),
            None => Ok(("THRM Core 可连接".to_string(), json!(""))),
        }
    }

    fn local_fingerprint(cfg: &Config) -> String {
        let tc = thrm_cfg(cfg);
        let fan = &cfg.fan;
        let mut sb = String::new();
        if tc.sync_target_temp {
            sb.push_str(&fan.adaptive.target_temp.to_string());
            sb.push('|');
        }
        if tc.sync_learn_mode {
            sb.push_str(&fan.adaptive.learn_mode);
            sb.push('|');
        }
        if tc.sync_curve {
            let mut pts: Vec<(i32, i32)> = cfg
                .active_fan_profile_ref()
                .map(|p| p.cpu_fan_curve.iter().map(|x| (x.temp, x.speed.clamp(0, THRM_CURVE_RPM_MAX))).collect())
                .unwrap_or_default();
            pts.sort_by_key(|p| p.0);
            for (t, r) in pts {
                sb.push_str(&format!("{t}:{r},"));
            }
        }
        fnv_hash(&sb)
    }

    fn remote_fingerprint(remote: &Value, tc: &ThrmCfg) -> String {
        let Some(obj) = remote.as_object() else {
            return fnv_hash("");
        };
        let mut sb = String::new();
        let smart_val = obj.get("smartControl").cloned();
        let smart = smart_val.as_ref();
        if tc.sync_target_temp {
            let t = read_double(smart, &["targetTemp"]) as i32;
            sb.push_str(&t.to_string());
            sb.push('|');
        }
        if tc.sync_learn_mode {
            sb.push_str(&read_string(smart, &["learningBias"]));
            sb.push('|');
        }
        if tc.sync_curve {
            if let Some(arr) = obj.get("fanCurve").and_then(|v| v.as_array()) {
                for item in arr {
                    let t = read_double(Some(item), &["temperature"]) as i32;
                    let r = read_double(Some(item), &["rpm"]) as i32;
                    sb.push_str(&format!("{t}:{},", r.clamp(0, THRM_CURVE_RPM_MAX)));
                }
            }
        }
        fnv_hash(&sb)
    }

    fn apply_local_to_remote(fan: &crate::config::FanSection, tc: &ThrmCfg, remote: &mut Map<String, Value>) {
        let smart = remote
            .entry("smartControl".to_string())
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .cloned()
            .unwrap_or_default();
        let mut smart_map = smart;
        if tc.sync_target_temp {
            smart_map.insert("targetTemp".into(), json!(fan.adaptive.target_temp));
        }
        if tc.sync_learn_mode {
            smart_map.insert("learningBias".into(), json!(thrm_bias_to(&fan.adaptive.learn_mode)));
        }
        remote.insert("smartControl".into(), Value::Object(smart_map));

        if tc.sync_curve {
            let mut pts: Vec<(i32, i32)> = fan
                .profiles
                .iter()
                .find(|p| p.name == fan.active_profile)
                .or_else(|| fan.profiles.first())
                .map(|p| p.cpu_fan_curve.iter().map(|x| (x.temp, x.speed.clamp(0, THRM_CURVE_RPM_MAX))).collect())
                .unwrap_or_default();
            pts.sort_by_key(|p| p.0);
            if pts.len() >= 2 {
                let arr: Vec<Value> = pts
                    .into_iter()
                    .map(|(t, r)| json!({ "temperature": t, "rpm": r }))
                    .collect();
                remote.insert("fanCurve".into(), Value::Array(arr));
            }
        }
    }

    fn apply_remote_to_local(remote: &Value, tc: &ThrmCfg, cfg: &mut Config) -> bool {
        let Some(obj) = remote.as_object() else {
            return false;
        };
        let mut changed = false;
        let smart = obj.get("smartControl");
        if tc.sync_target_temp {
            if let Some(smart) = smart {
                let t = read_double(Some(smart), &["targetTemp"]) as i32;
                if (50..=100).contains(&t) && cfg.fan.adaptive.target_temp != t {
                    cfg.fan.adaptive.target_temp = t;
                    changed = true;
                }
            }
        }
        if tc.sync_learn_mode {
            if let Some(smart) = smart {
                let bias = read_string(Some(smart), &["learningBias"]);
                if !bias.is_empty() {
                    let mode = thrm_bias_from(&bias).to_string();
                    if cfg.fan.adaptive.learn_mode != mode {
                        cfg.fan.adaptive.learn_mode = mode;
                        changed = true;
                    }
                }
            }
        }
        if tc.sync_curve {
            if let Some(arr) = obj.get("fanCurve").and_then(|v| v.as_array()) {
                if arr.len() >= 2 {
                    let mut pts: Vec<crate::config::FanPoint> = Vec::new();
                    for item in arr {
                        let t = read_double(Some(item), &["temperature", "temp"]) as i32;
                        let r = read_double(Some(item), &["rpm", "speed"]) as i32;
                        if (0..=110).contains(&t) && (0..=6800).contains(&r) {
                            pts.push(crate::config::FanPoint { temp: t, speed: r });
                        }
                    }
                    if pts.len() >= 2 {
                        pts.sort_by_key(|p| p.temp);
                        let active = cfg.fan.active_profile.clone();
                        let pidx = cfg
                            .fan
                            .profiles
                            .iter()
                            .position(|p| p.name == active)
                            .unwrap_or(0);
                        if let Some(p) = cfg.fan.profiles.get_mut(pidx) {
                            if p.cpu_fan_curve.len() != pts.len()
                                || p.cpu_fan_curve.iter().zip(pts.iter()).any(|(a, b)| a.temp != b.temp || a.speed != b.speed)
                            {
                                p.cpu_fan_curve = pts;
                                changed = true;
                            }
                        }
                    }
                }
            }
        }
        changed
    }

    fn find_active_profile_name(remote: &Value) -> String {
        let Some(obj) = remote.as_object() else {
            return String::new();
        };
        let id = read_string(Some(remote), &["activeFanCurveProfileId"]);
        if let Some(arr) = obj.get("fanCurveProfiles").and_then(|v| v.as_array()) {
            for item in arr {
                if read_string(Some(item), &["id"]) == id {
                    return read_string(Some(item), &["name"]);
                }
            }
        }
        String::new()
    }

    pub fn push_to_thrm(&mut self, cfg: &mut Config) -> Result<String, String> {
        let tc = thrm_cfg(cfg);
        let remote = try_request("GetConfig", None).ok_or_else(|| "无法读取 THRM 配置".to_string())?;
        let Some(mut map) = remote.as_object().cloned() else {
            return Err("无法读取 THRM 配置".to_string());
        };
        Self::apply_local_to_remote(&cfg.fan, &tc, &mut map);
        if request("UpdateConfig", Some(&Value::Object(map.clone()))).is_err() {
            self.fail_count += 1;
            self.last_error = "写入 THRM 配置失败".to_string();
            return Err("写入 THRM 配置失败".to_string());
        }
        self.last_local_fp = Self::local_fingerprint(cfg);
        self.last_remote_fp = self.last_local_fp.clone();
        self.last_sync_utc = now_utc_text();
        self.success_count += 1;
        Ok("已推送到 THRM".to_string())
    }

    pub fn pull_from_thrm(&mut self, cfg: &mut Config) -> Result<(String, bool), String> {
        let tc = thrm_cfg(cfg);
        let remote = try_request("GetConfig", None).ok_or_else(|| "无法读取 THRM 配置".to_string())?;
        let changed = Self::apply_remote_to_local(&remote, &tc, cfg);
        // 指纹基于应用后的本地状态
        self.last_local_fp = Self::local_fingerprint(cfg);
        self.last_remote_fp = Self::remote_fingerprint(&remote, &tc);
        self.last_sync_utc = now_utc_text();
        self.success_count += 1;
        Ok(("已从 THRM 拉取".to_string(), changed))
    }

    fn poll_telemetry(&mut self) {
        let temp = try_request("GetTemperature", None);
        let fan = try_request("GetCurrentFanData", None);
        let device = try_request("GetDeviceStatus", None);
        let remote = try_request("GetConfig", None);
        if let Some(t) = &temp {
            self.cached.cpu_temp = read_double(Some(t), &["cpuTemp"]);
            self.cached.gpu_temp = read_double(Some(t), &["gpuTemp"]);
        }
        if let Some(f) = &fan {
            self.cached.fan_rpm = read_double(Some(f), &["currentRpm", "targetRpm"]).round() as i32;
        }
        if let Some(d) = &device {
            self.cached.device_name = read_string(Some(d), &["model", "name", "deviceName", "deviceModel"]);
        }
        if let Some(r) = &remote {
            let smart = r.get("smartControl").cloned();
            let smart_ref = smart.as_ref().unwrap_or(r);
            self.cached.target_temp = read_double(Some(smart_ref), &["targetTemp"]) as i32;
            self.cached.learning_bias = read_string(Some(smart_ref), &["learningBias"]);
            self.cached.auto_control = r
                .as_object()
                .map(|m| get_bool(m, "autoControl", false))
                .unwrap_or(false);
            self.cached.curve_point_count = r
                .get("fanCurve")
                .and_then(|v| v.as_array())
                .map(|a| a.len() as i32)
                .unwrap_or(0);
            self.cached.active_profile_name = Self::find_active_profile_name(r);
        }
    }

    /// 后台 1s 节拍：按 PollIntervalMs 轮询 THRM 状态/同步；返回配置是否变更（需落盘）。
    pub fn tick(&mut self, cfg: &mut Config, auto_running: bool) -> bool {
        if !self.started {
            return false;
        }
        let tc = thrm_cfg(cfg);
        let now = win::now_unix_ms();
        let interval = tc.poll_interval_ms.clamp(1000, 10000);
        if self.last_poll_ms > 0 && now - self.last_poll_ms < interval {
            return false;
        }
        self.last_poll_ms = now;

        self.connected = is_pipe_available(CONNECT_TIMEOUT_MS);
        self.device_present = self.connected;
        let mut changed = false;
        let desired = self.desired(cfg);
        if desired {
            changed = self.sync_once(cfg, auto_running, &tc);
        }
        self.poll_telemetry();
        changed
    }

    fn sync_once(&mut self, cfg: &mut Config, local_auto: bool, tc: &ThrmCfg) -> bool {
        let Some(remote) = try_request("GetConfig", None) else {
            return false;
        };
        let Some(remote_obj) = remote.as_object() else {
            return false;
        };
        let remote_fp = Self::remote_fingerprint(&remote, tc);
        let local_fp = Self::local_fingerprint(cfg);
        let prefer_local = !tc.preferred_source.eq_ignore_ascii_case("thrm");
        let remote_auto = get_bool(remote_obj, "autoControl", false);
        let auto_changed = tc.sync_auto_control
            && local_auto != remote_auto
            && local_auto != self.last_local_auto
            && remote_auto != self.last_remote_auto;

        if remote_fp == self.last_remote_fp && local_fp == self.last_local_fp && !auto_changed {
            return false;
        }
        let mut changed = false;
        if local_fp == remote_fp {
            self.last_local_fp = local_fp;
            self.last_remote_fp = remote_fp;
            self.last_local_auto = local_auto;
            self.last_remote_auto = remote_auto;
            return false;
        }
        if prefer_local {
            if remote_fp != self.last_remote_fp && local_fp == self.last_local_fp {
                changed = Self::apply_remote_to_local(&remote, tc, cfg);
            } else {
                let mut map = remote_obj.clone();
                Self::apply_local_to_remote(&cfg.fan, tc, &mut map);
                let _ = request("UpdateConfig", Some(&Value::Object(map)));
            }
        } else if local_fp != self.last_local_fp && remote_fp == self.last_remote_fp {
            let mut map = remote_obj.clone();
            Self::apply_local_to_remote(&cfg.fan, tc, &mut map);
            let _ = request("UpdateConfig", Some(&Value::Object(map)));
        } else {
            changed = Self::apply_remote_to_local(&remote, tc, cfg);
        }

        if tc.sync_auto_control && auto_changed {
            let _ = request("SetAutoControl", Some(&json!({ "enabled": local_auto })));
        }
        self.last_local_fp = Self::local_fingerprint(cfg);
        if let Some(new_remote) = try_request("GetConfig", None) {
            self.last_remote_fp = Self::remote_fingerprint(&new_remote, tc);
        } else {
            self.last_remote_fp = remote_fp;
        }
        self.last_local_auto = local_auto;
        self.last_remote_auto = remote_auto;
        self.last_sync_utc = now_utc_text();
        self.success_count += 1;
        changed
    }
}
