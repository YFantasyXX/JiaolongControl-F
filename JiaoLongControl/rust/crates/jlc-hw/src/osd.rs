//! OSD 后端状态（Rust 移植自 OsdController 的 CoreAudio/锁键/热键事件逻辑）：
//! - 系统音量/静音：CoreAudio IMMDeviceEnumerator → IAudioEndpointVolume（COM 原始虚表）
//! - 大小写/数字锁：GetKeyState + keybd_event；Fn/触摸板锁：固件 EC 方法
//! - 热键事件：WMI root\WMI HID_EVENT20 事件订阅（最近 30 条）
//! - 预览/音量变化通过 `osd-command.json` 通知宿主 WPF OSD 浮层展示（浮层绘制仍属 UI 层）

use crate::firmware;
use crate::win;
use crate::wmi::{self, WmiValue};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const CLSID_MM_DEVICE_ENUMERATOR: Guid = Guid {
    data1: 0xBCDE_0395,
    data2: 0xE52F,
    data3: 0x467C,
    data4: [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E],
};
const IID_IMM_DEVICE_ENUMERATOR: Guid = Guid {
    data1: 0xA956_64D2,
    data2: 0x9614,
    data3: 0x4F35,
    data4: [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6],
};
const IID_IAUDIO_ENDPOINT_VOLUME: Guid = Guid {
    data1: 0x5CDF_2C82,
    data2: 0x841E,
    data3: 0x4546,
    data4: [0x97, 0x22, 0x0C, 0xF7, 0x40, 0x78, 0x22, 0x9A],
};

const E_RENDER: u32 = 0;
const E_MULTIMEDIA: u32 = 1;
const CLSCTX_INPROC_SERVER: u32 = 1;
const COINIT_MULTITHREADED: u32 = 0;

#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(pv: *mut c_void, coinit: u32) -> i32;
    fn CoUninitialize();
    fn CoCreateInstance(
        clsid: *const Guid,
        outer: *mut c_void,
        clsctx: u32,
        iid: *const Guid,
        ppv: *mut *mut c_void,
    ) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn GetKeyState(vk: i32) -> i16;
    fn keybd_event(bvk: u8, bscan: u8, flags: u32, extra: usize);
}

unsafe fn vfn<F: Copy>(obj: *mut c_void, idx: usize) -> F {
    let vtable = *(obj as *const *const *const c_void);
    let p = *vtable.add(idx);
    std::mem::transmute_copy(&p)
}

unsafe fn release(obj: *mut c_void) {
    if !obj.is_null() {
        let f: unsafe extern "system" fn(*mut c_void) -> u32 = vfn(obj, 2);
        f(obj);
    }
}

struct ComGuard {
    should_uninit: bool,
}
impl ComGuard {
    fn new() -> Self {
        let hr = unsafe { CoInitializeEx(std::ptr::null_mut(), COINIT_MULTITHREADED) };
        // S_OK(0) 或 S_FALSE(1) 需要配对 CoUninitialize；RPC_E_CHANGED_MODE 不复位
        Self {
            should_uninit: hr >= 0,
        }
    }
}
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

struct Endpoint {
    ep: *mut c_void,
    device: *mut c_void,
    enumerator: *mut c_void,
}
impl Drop for Endpoint {
    fn drop(&mut self) {
        unsafe {
            release(self.ep);
            release(self.device);
            release(self.enumerator);
        }
    }
}

fn open_endpoint() -> Result<Endpoint, String> {
    unsafe {
        let mut enumerator: *mut c_void = std::ptr::null_mut();
        let hr = CoCreateInstance(
            &CLSID_MM_DEVICE_ENUMERATOR,
            std::ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_IMM_DEVICE_ENUMERATOR,
            &mut enumerator,
        );
        if hr < 0 || enumerator.is_null() {
            return Err(format!("创建音频设备枚举器失败 hr=0x{:08X}", hr as u32));
        }
        let get_default: unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> i32 =
            vfn(enumerator, 4);
        let mut device: *mut c_void = std::ptr::null_mut();
        let hr = get_default(enumerator, E_RENDER, E_MULTIMEDIA, &mut device);
        if hr < 0 || device.is_null() {
            release(enumerator);
            return Err(format!("获取默认播放设备失败 hr=0x{:08X}", hr as u32));
        }
        let activate: unsafe extern "system" fn(
            *mut c_void,
            *const Guid,
            u32,
            *mut c_void,
            *mut *mut c_void,
        ) -> i32 = vfn(device, 3);
        let mut ep: *mut c_void = std::ptr::null_mut();
        let hr = activate(
            device,
            &IID_IAUDIO_ENDPOINT_VOLUME,
            CLSCTX_INPROC_SERVER,
            std::ptr::null_mut(),
            &mut ep,
        );
        if hr < 0 || ep.is_null() {
            release(device);
            release(enumerator);
            return Err(format!("激活音量接口失败 hr=0x{:08X}", hr as u32));
        }
        Ok(Endpoint {
            ep,
            device,
            enumerator,
        })
    }
}

fn read_volume_raw() -> Result<(f32, bool), String> {
    let _com = ComGuard::new();
    let ep = open_endpoint()?;
    unsafe {
        let get_scalar: unsafe extern "system" fn(*mut c_void, *mut f32) -> i32 = vfn(ep.ep, 9);
        let mut vol = 0f32;
        let hr = get_scalar(ep.ep, &mut vol);
        if hr < 0 {
            return Err(format!("读取音量失败 hr=0x{:08X}", hr as u32));
        }
        let get_mute: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 = vfn(ep.ep, 15);
        let mut muted = 0i32;
        let hr = get_mute(ep.ep, &mut muted);
        if hr < 0 {
            return Err(format!("读取静音状态失败 hr=0x{:08X}", hr as u32));
        }
        Ok((vol.clamp(0.0, 1.0), muted != 0))
    }
}

fn set_volume_scalar(vol: f32) -> Result<(), String> {
    let _com = ComGuard::new();
    let ep = open_endpoint()?;
    unsafe {
        let set_scalar: unsafe extern "system" fn(*mut c_void, f32, *const Guid) -> i32 = vfn(ep.ep, 7);
        let hr = set_scalar(ep.ep, vol.clamp(0.0, 1.0), std::ptr::null());
        if hr < 0 {
            return Err(format!("设置音量失败 hr=0x{:08X}", hr as u32));
        }
        Ok(())
    }
}

fn set_mute_raw(muted: bool) -> Result<(), String> {
    let _com = ComGuard::new();
    let ep = open_endpoint()?;
    unsafe {
        let set_mute: unsafe extern "system" fn(*mut c_void, i32, *const Guid) -> i32 = vfn(ep.ep, 14);
        let hr = set_mute(ep.ep, if muted { 1 } else { 0 }, std::ptr::null());
        if hr < 0 {
            return Err(format!("设置静音失败 hr=0x{:08X}", hr as u32));
        }
        Ok(())
    }
}

// ===== OSD 宿主信号（UI 浮层由 WPF 层展示）=====

/// 宿主回调：命令型 OSD（音量变化 / 预览）；未注册时退回写 osd-command.json（兼容 WPF 宿主）。
static CMD_HOOK: OnceLock<Arc<dyn Fn(&str, i32) + Send + Sync>> = OnceLock::new();
/// 宿主回调：HID_EVENT20 热键事件（code, 名称）；未注册时只记录最近事件列表。
static HOTKEY_HOOK: OnceLock<Arc<dyn Fn(u8, &str) + Send + Sync>> = OnceLock::new();

pub fn set_command_hook<F: Fn(&str, i32) + Send + Sync + 'static>(f: F) {
    let _ = CMD_HOOK.set(Arc::new(f));
}

pub fn set_hotkey_hook<F: Fn(u8, &str) + Send + Sync + 'static>(f: F) {
    let _ = HOTKEY_HOOK.set(Arc::new(f));
}

fn signal_osd(kind: &str, value: i32) {
    if let Some(h) = CMD_HOOK.get() {
        h(kind, value);
        return;
    }
    let mut p = crate::config::config_path();
    p.pop();
    p.push("osd-command.json");
    if let Ok(text) = serde_json::to_string(&json!({ "kind": kind, "value": value })) {
        let _ = std::fs::write(p, text);
    }
}

// ===== 对外操作 =====

/// 当前系统音量 (0..100) 与静音状态。
pub fn volume_state() -> Result<(i32, bool), String> {
    let (vol, muted) = read_volume_raw()?;
    let pct = ((vol * 100.0).round() as i32).clamp(0, 100);
    Ok((pct, muted))
}

pub fn get_volume() -> Result<Value, String> {
    let (v, muted) = volume_state()?;
    Ok(json!({
        "Volume": v,
        "Muted": muted,
    }))
}

pub fn set_volume(percent: i32) -> Result<(), String> {
    let v = percent.clamp(0, 100) as f32 / 100.0;
    set_volume_scalar(v)?;
    signal_osd("volume", 0);
    Ok(())
}

pub fn set_mute(muted: bool) -> Result<(), String> {
    set_mute_raw(muted)?;
    signal_osd("volume", 0);
    Ok(())
}

fn get_key_toggle(vk: i32) -> bool {
    unsafe { (GetKeyState(vk) & 0x0001) != 0 }
}

/// 读取系统切换键状态（CapsLock 0x14 / NumLock 0x90 / ScrollLock 0x91）。
pub fn is_toggle_on(vk: i32) -> bool {
    get_key_toggle(vk)
}

fn tap_toggle_key(vk: i32) {
    let key = vk as u8;
    let ext: u32 = if vk == 0x90 || vk == 0x91 { 0x0001 } else { 0 };
    unsafe {
        keybd_event(key, 0, ext, 0);
        keybd_event(key, 0, ext | 0x0002, 0);
    }
}

fn read_result_lock(method: u8) -> Option<bool> {
    match firmware::get_byte(method) {
        Ok(0) => Some(false),
        Ok(1) => Some(true),
        _ => None,
    }
}

pub fn get_lock_states() -> Value {
    json!({
        "CapsLock": get_key_toggle(0x14),
        "NumLock": get_key_toggle(0x90),
        "FnLock": read_result_lock(firmware::METHOD_FN_LOCK),
        "TouchpadLock": read_result_lock(firmware::METHOD_TP_LOCK),
    })
}

fn set_toggle(vk: i32, enabled: bool) -> String {
    if get_key_toggle(vk) == enabled {
        return "状态未变化".to_string();
    }
    tap_toggle_key(vk);
    "设置成功".to_string()
}

pub fn set_caps_lock(enabled: bool) -> String {
    set_toggle(0x14, enabled)
}

pub fn set_num_lock(enabled: bool) -> String {
    set_toggle(0x90, enabled)
}

pub fn set_fn_lock(enabled: bool) -> Result<String, String> {
    firmware::set_byte(firmware::METHOD_FN_LOCK, if enabled { 1 } else { 0 })?;
    Ok("设置成功".to_string())
}

pub fn set_touchpad_lock(enabled: bool) -> Result<String, String> {
    firmware::set_byte(firmware::METHOD_TP_LOCK, if enabled { 1 } else { 0 })?;
    Ok("设置成功".to_string())
}

pub fn show_test(kind: &str, value: i32) -> (String, Value) {
    // 预览与运行时信号区分：宿主据此决定是否无视 Show* 开关强制显示
    signal_osd(&format!("preview:{kind}"), value);
    ("已触发 OSD 预览".to_string(), Value::Null)
}

// ===== HID_EVENT20 热键事件 =====

#[derive(Debug, Clone)]
struct OsdEvent {
    time: String,
    code: u8,
    name: String,
}

fn events() -> &'static Mutex<VecDeque<OsdEvent>> {
    static E: OnceLock<Mutex<VecDeque<OsdEvent>>> = OnceLock::new();
    E.get_or_init(|| Mutex::new(VecDeque::with_capacity(30)))
}

static CHANNEL_ACTIVE: AtomicBool = AtomicBool::new(false);

fn hotkey_label(code: u8) -> String {
    match code {
        4 => "飞行模式",
        5 => "键盘背光亮度",
        6 => "触摸板锁定",
        7 => "Fn 功能键锁定",
        8 => "键盘灯效模式",
        9 => "大写锁定",
        10 => "环境光传感器",
        11 => "计算器快捷键",
        12 => "默认浏览器快捷键",
        13 => "数字锁定",
        14 => "滚动锁定",
        15 => "性能模式",
        16 => "Fn+J",
        17 => "Fn+F",
        18 => "Fn+0",
        19 => "Fn+1",
        20 => "Fn+2",
        21 => "Fn+3",
        22 => "Fn+4",
        24 => "Fn+5",
        25 => "屏幕刷新率切换",
        26 => "CPU 风扇事件",
        32 => "GPU 风扇事件",
        33 => "Win 键锁定",
        other => return format!("未知事件 0x{other:02X}"),
    }
    .to_string()
}

pub fn start_event_watcher() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    std::thread::spawn(|| loop {
        let res = wmi::watch_events(
            "root\\WMI",
            "SELECT * FROM HID_EVENT20",
            &["EventDetail"],
            || CHANNEL_ACTIVE.store(true, Ordering::Relaxed),
            |row| {
                if let Some(WmiValue::Bytes(detail)) = row.get("EventDetail") {
                    if detail.len() >= 3 {
                        let code = detail[1];
                        let now = win::local_hms();
                        let name = hotkey_label(code);
                        let e = OsdEvent {
                            time: now,
                            code,
                            name: name.clone(),
                        };
                        {
                            let mut q = events().lock().unwrap_or_else(|e| e.into_inner());
                            q.push_front(e);
                            while q.len() > 30 {
                                q.pop_back();
                            }
                        }
                        if let Some(h) = HOTKEY_HOOK.get() {
                            h(code, &name);
                        }
                    }
                }
            },
        );
        if res.is_err() {
            CHANNEL_ACTIVE.store(false, Ordering::Relaxed);
            // 机型无该事件类：不自旋重试（与现版回退轮询一致）
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    });
}

pub fn get_recent_events() -> Value {
    let q = events().lock().unwrap_or_else(|e| e.into_inner());
    let items: Vec<Value> = q
        .iter()
        .map(|e| {
            json!({
                "Time": e.time,
                "Code": e.code,
                "Hex": format!("0x{:02X}", e.code),
                "Name": e.name,
            })
        })
        .collect();
    json!({
        "ChannelActive": CHANNEL_ACTIVE.load(Ordering::Relaxed),
        "Items": items,
    })
}
