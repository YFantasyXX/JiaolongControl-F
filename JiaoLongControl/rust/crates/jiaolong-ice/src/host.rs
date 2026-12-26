//! 宿主侧功能：托盘图标与菜单、单实例/命令行转发、启动策略、窗口显示隐藏。
//! OSD 浮层与键盘/媒体/热键钩子在 `osdwin`。

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::OnceLock;

use serde_json::{json, Value};

static STATE: OnceLock<jiaolongd::State> = OnceLock::new();
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
static INSTANCE_MUTEX: AtomicIsize = AtomicIsize::new(0);

const APP_TITLE: &str = "JiaoLong Control";
const WM_APP_TRAY: u32 = 0x8002;
const NIM_ADD: u32 = 0;
const NIM_DELETE: u32 = 2;
const NIM_MODIFY: u32 = 1;
const NIF_MESSAGE: u32 = 1;
const NIF_ICON: u32 = 2;
const NIF_TIP: u32 = 4;
const WM_LBUTTONDBLCLK: usize = 0x0203;
const WM_RBUTTONUP: usize = 0x0205;
const WM_CONTEXTMENU: usize = 0x007B;
const WM_POWERBROADCAST: u32 = 0x0218;
const WM_TIMER: u32 = 0x0113;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;
const PBT_APMRESUMESUSPEND: usize = 0x0007;
const TRAY_TIMER_ID: usize = 1;
const TRAY_TIMER_MS: u32 = 2000;
const CF_UNICODETEXT: u32 = 13;
const GMEM_MOVEABLE: u32 = 0x0002;
const MF_STRING: u32 = 0x0000;
const MF_GRAYED: u32 = 0x0001;
const MF_CHECKED: u32 = 0x0008;
const MF_POPUP: u32 = 0x0010;
const MF_SEPARATOR: u32 = 0x0800;
const TPM_RETURNCMD: u32 = 0x0100;
const TPM_RIGHTBUTTON: u32 = 0x0002;
const TPM_NONOTIFY: u32 = 0x0080;
const SW_HIDE: i32 = 0;
const SW_SHOW: i32 = 5;
const SW_RESTORE: i32 = 9;

#[repr(C)]
#[derive(Clone, Copy)]
struct POINT {
    x: i32,
    y: i32,
}

#[repr(C)]
struct WNDCLASSEXW {
    cb_size: u32,
    style: u32,
    lpfn_wnd_proc: Option<unsafe extern "system" fn(isize, u32, usize, isize) -> isize>,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: isize,
    h_icon: isize,
    h_cursor: isize,
    hbr_background: isize,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
    h_icon_sm: isize,
}

#[repr(C)]
struct NotifyIconDataW {
    cb_size: u32,
    hwnd: isize,
    uid: u32,
    uflags: u32,
    ucallback_message: u32,
    hicon: isize,
    sz_tip: [u16; 128],
    dw_state: u32,
    dw_state_mask: u32,
    sz_info: [u16; 256],
    u_version: u32,
    sz_info_title: [u16; 64],
    dw_info_flags: u32,
    guid_item: [u8; 16],
    h_balloon_icon: isize,
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassExW(wc: *const WNDCLASSEXW) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class_name: *const u16,
        window_name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: isize,
        menu: isize,
        instance: isize,
        param: *mut c_void,
    ) -> isize;
    fn DefWindowProcW(hwnd: isize, msg: u32, wp: usize, lp: isize) -> isize;
    fn GetMessageW(msg: *mut c_void, hwnd: isize, min: u32, max: u32) -> i32;
    fn TranslateMessage(msg: *const c_void) -> i32;
    fn DispatchMessageW(msg: *const c_void) -> isize;
    fn PostQuitMessage(code: i32);
    fn GetModuleHandleW(name: *const u16) -> isize;
    fn LoadIconW(instance: isize, name: *const u16) -> isize;
    fn FindWindowW(class_name: *const u16, window_name: *const u16) -> isize;
    fn ShowWindow(hwnd: isize, cmd: i32) -> i32;
    fn SetForegroundWindow(hwnd: isize) -> i32;
    fn CreatePopupMenu() -> isize;
    fn AppendMenuW(menu: isize, flags: u32, id: usize, text: *const u16) -> i32;
    fn TrackPopupMenu(menu: isize, flags: u32, x: i32, y: i32, reserved: i32, hwnd: isize, rect: *const c_void) -> i32;
    fn DestroyMenu(menu: isize) -> i32;
    fn GetCursorPos(pt: *mut POINT) -> i32;
    fn WindowFromPoint(pt: POINT) -> isize;
    fn GetClassNameW(hwnd: isize, buf: *mut u16, max: i32) -> i32;
    fn EnumWindows(cb: unsafe extern "system" fn(isize, isize) -> i32, lp: isize) -> i32;
    fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
    fn GetWindowTextW(hwnd: isize, buf: *mut u16, max: i32) -> i32;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn OpenClipboard(hwnd: isize) -> i32;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(format: u32, mem: isize) -> isize;
    fn CloseClipboard() -> i32;
    fn SetTimer(hwnd: isize, id: usize, elapse: u32, timer_proc: Option<unsafe extern "system" fn(isize, u32, usize, u32)>) -> usize;
}

#[link(name = "shell32")]
extern "system" {
    fn Shell_NotifyIconW(message: u32, data: *const NotifyIconDataW) -> i32;
    fn ShellExecuteW(
        hwnd: isize,
        op: *const u16,
        file: *const u16,
        params: *const u16,
        dir: *const u16,
        show: i32,
    ) -> isize;
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(attrs: *const c_void, owner: i32, name: *const u16) -> isize;
    fn GetLastError() -> u32;
    fn SetLastError(err: u32);
    fn GetCurrentProcessId() -> u32;
    fn GlobalAlloc(flags: u32, bytes: usize) -> isize;
    fn GlobalLock(hmem: isize) -> *mut c_void;
    fn GlobalUnlock(hmem: isize) -> i32;
    fn GlobalFree(hmem: isize) -> isize;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn config_json() -> Value {
    let Some(st) = STATE.get() else {
        return Value::Null;
    };
    crate::rpc::call_no_params(st, "ConfigCtrl.GetConfig").unwrap_or(Value::Null)
}

pub fn call_data(method: &str, params: Value) -> Option<Value> {
    let st = STATE.get()?;
    crate::rpc::call(st, method, params).ok()
}

pub fn rpc_raw(method: &str, params: &Value) -> Option<Value> {
    let st = STATE.get()?;
    let raw = jiaolongd::rpc_json(st, method, params);
    serde_json::from_str(&raw).ok()
}

pub fn request_self_start() {
    let Some(st) = STATE.get() else { return };
    let st = st.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(250));
        let _ = jiaolongd::rpc_json(&st, "System.SelfStart", &json!({}));
    });
}

unsafe extern "system" fn find_main_cb(hwnd: isize, lp: isize) -> i32 {
    let pid = lp as u32;
    let mut wpid: u32 = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut wpid) };
    if wpid != pid {
        return 1;
    }
    let mut buf = [0u16; 128];
    let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), 128) } as usize;
    let title = String::from_utf16_lossy(&buf[..n.min(128)]);
    // 主窗口标题以 APP_TITLE 开头（iced 可能追加后缀）
    if title == APP_TITLE || title.starts_with(&format!("{APP_TITLE} ")) {
        MAIN_FOUND.store(hwnd, Ordering::Relaxed);
        return 0;
    }
    1
}

static MAIN_FOUND: AtomicIsize = AtomicIsize::new(0);

/// 按当前进程定位主窗口，避免多实例/测试时误操作其他进程的窗口
fn main_window() -> isize {
    MAIN_FOUND.store(0, Ordering::Relaxed);
    unsafe {
        EnumWindows(find_main_cb, GetCurrentProcessId() as isize);
    }
    let h = MAIN_FOUND.load(Ordering::Relaxed);
    if h != 0 {
        return h;
    }
    let title = wide(APP_TITLE);
    unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) }
}

pub fn show_main_window() {
    let hwnd = main_window();
    if hwnd != 0 {
        unsafe {
            ShowWindow(hwnd, SW_SHOW);
            ShowWindow(hwnd, SW_RESTORE);
            SetForegroundWindow(hwnd);
        }
    }
}

pub fn hide_main_window() {
    let hwnd = main_window();
    if hwnd != 0 {
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
        }
    }
}

/// 窗口当前是否可见（隐藏态用低频探针兜底：托盘强制显示但 SetForegroundWindow 失败时也能恢复轮询）
pub fn main_window_visible() -> bool {
    let hwnd = main_window();
    hwnd != 0 && unsafe { IsWindowVisible(hwnd) != 0 }
}

pub fn exit_app() {
    if let Some(st) = STATE.get() {
        crate::rpc::shutdown(st);
    }
    std::process::exit(0);
}

/// 写入剪贴板（CF_UNICODETEXT）；调用方需在 OpenClipboard 成功后调用，自身不关闭剪贴板
unsafe fn clipboard_write(s: &str) -> Result<(), String> {
    if EmptyClipboard() == 0 {
        return Err(format!("EmptyClipboard 失败 (错误码 {})", GetLastError()));
    }
    if s.is_empty() {
        return Ok(());
    }
    let units: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = units.len() * 2;
    let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
    if hmem == 0 {
        return Err(format!("GlobalAlloc 失败 (错误码 {})", GetLastError()));
    }
    let dst = GlobalLock(hmem) as *mut u16;
    if dst.is_null() {
        let err = GetLastError();
        GlobalFree(hmem);
        return Err(format!("GlobalLock 失败 (错误码 {})", err));
    }
    std::ptr::copy_nonoverlapping(units.as_ptr(), dst, units.len());
    GlobalUnlock(hmem);
    // 成功后内存块归系统所有，失败时需自行释放
    if SetClipboardData(CF_UNICODETEXT, hmem) == 0 {
        let err = GetLastError();
        GlobalFree(hmem);
        return Err(format!("SetClipboardData 失败 (错误码 {})", err));
    }
    Ok(())
}

/// 将文本写入系统剪贴板（供“复制诊断报告”等使用）
pub fn set_clipboard_text(s: &str) -> Result<(), String> {
    unsafe {
        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(0) != 0 {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if !opened {
            return Err(format!("OpenClipboard 失败 (错误码 {})", GetLastError()));
        }
        let res = clipboard_write(s);
        CloseClipboard();
        res
    }
}

fn find_cfg<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = v;
    for part in path.split('.') {
        cur = cur.get(part)?;
    }
    Some(cur)
}

fn set_path(v: &mut Value, path: &str, val: Value) {
    let parts: Vec<&str> = path.split('.').collect();
    let mut cur = v;
    for p in &parts[..parts.len() - 1] {
        if !cur.is_object() {
            *cur = json!({});
        }
        if cur.get(*p).is_none() {
            cur[*p] = json!({});
        }
        cur = cur.get_mut(*p).unwrap();
    }
    if !cur.is_object() {
        *cur = json!({});
    }
    cur[parts[parts.len() - 1]] = val;
}

fn show_tray_menu(hwnd: isize) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu == 0 {
            return;
        }
        // 实时读数（只读禁用项）
        let snap = call_data("Sensor.GetSnapshot", json!({})).unwrap_or(Value::Null);
        let cpu_t = find_cfg(&snap, "Cpu.Temperature").and_then(Value::as_i64).unwrap_or(-1);
        let cpu_p = find_cfg(&snap, "Cpu.PackagePower").and_then(Value::as_f64).unwrap_or(0.0);
        let gpu_t = find_cfg(&snap, "Gpu.Temperature").and_then(Value::as_f64).unwrap_or(0.0);
        let gpu_p = find_cfg(&snap, "Gpu.PowerW").and_then(Value::as_f64).unwrap_or(0.0);
        let cf = find_cfg(&snap, "Fans.CpuRpm").and_then(Value::as_i64).unwrap_or(0);
        let gf = find_cfg(&snap, "Fans.GpuRpm").and_then(Value::as_i64).unwrap_or(0);
        let soc = find_cfg(&snap, "Power.BatteryPercent").and_then(Value::as_i64).unwrap_or(-1);
        let perf = call_data("PerformanceMode.Get", json!({})).and_then(|v| v.as_i64()).unwrap_or(-1);
        let perf_name = match perf {
            1 => "高性能",
            0 => "平衡",
            2 => "静音",
            _ => "--",
        };
        let lines = [
            format!("CPU {cpu_t}°C · {:.0}W · GPU {gpu_t:.0}°C · {:.0}W", cpu_p, gpu_p),
            format!("风扇 CPU {} / GPU {} RPM", cf, gf),
            format!("性能模式: {}", perf_name),
            format!("电池: {}%", if soc >= 0 { soc.to_string() } else { "--".into() }),
        ];
        for l in &lines {
            let t = wide(l);
            AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, t.as_ptr());
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        let show = wide("显示界面");
        AppendMenuW(menu, MF_STRING, 1, show.as_ptr());

        // 风扇方案子菜单
        let cfg = config_json();
        let profiles = find_cfg(&cfg, "Fan.Profiles")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let active = find_cfg(&cfg, "Fan.ActiveProfile").and_then(Value::as_str).unwrap_or("").to_string();
        let sub = CreatePopupMenu();
        if profiles.is_empty() {
            let t = wide("（暂无方案）");
            AppendMenuW(sub, MF_STRING | MF_GRAYED, 0, t.as_ptr());
        } else {
            for (i, p) in profiles.iter().enumerate() {
                let name = p.get("Name").and_then(Value::as_str).unwrap_or("");
                if name.is_empty() {
                    continue;
                }
                let t = wide(name);
                let flags = MF_STRING | if name == active { MF_CHECKED } else { 0 };
                AppendMenuW(sub, flags, 1000 + i, t.as_ptr());
            }
        }
        let fan_t = wide("风扇方案");
        AppendMenuW(menu, MF_POPUP, sub as usize, fan_t.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        let src = wide("开源地址");
        AppendMenuW(menu, MF_STRING, 2, src.as_ptr());
        let exit = wide("退出");
        AppendMenuW(menu, MF_STRING, 3, exit.as_ptr());

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, 0, hwnd, std::ptr::null());
        DestroyMenu(menu);
        match cmd {
            1 => show_main_window(),
            2 => {
                let op = wide("open");
                let url = wide("https://github.com/YFantasyXX/JiaoLongControl-F");
                ShellExecuteW(0, op.as_ptr(), url.as_ptr(), std::ptr::null(), std::ptr::null(), 1);
            }
            3 => exit_app(),
            c if c >= 1000 => {
                let idx = (c - 1000) as usize;
                if let Some(p) = profiles.get(idx) {
                    let name = p.get("Name").and_then(Value::as_str).unwrap_or("").to_string();
                    if !name.is_empty() {
                        let mut cfg2 = config_json();
                        if cfg2.is_object() {
                            set_path(&mut cfg2, "Fan.ActiveProfile", json!(name));
                            let _ = rpc_raw("ConfigCtrl.SetConfig", &json!({ "configJson": cfg2 }));
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// 光标是否位于任务栏 / 托盘溢出区 / 托盘提示气泡上。
/// 隐藏到托盘时只有悬停托盘图标才刷新提示，其余时间保持零唤醒（不请求传感器快照）。
fn cursor_over_tray() -> bool {
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        if GetCursorPos(&mut pt) == 0 {
            return false;
        }
        let h = WindowFromPoint(pt);
        if h == 0 {
            return false;
        }
        let mut buf = [0u16; 128];
        let n = GetClassNameW(h, buf.as_mut_ptr(), buf.len() as i32);
        if n <= 0 {
            return false;
        }
        let cls = String::from_utf16_lossy(&buf[..n as usize]);
        matches!(
            cls.as_str(),
            "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "NotifyIconOverflowWindow"
                | "TopLevelWindowForOverflowXamlIsland"
                | "tooltips_class32"
        )
    }
}

/// 定时刷新托盘悬停提示：CPU/GPU 温度与功耗、双风扇转速、EC 四路温度
fn update_tray_tip(hwnd: isize) {
    // 窗口隐藏且光标不在托盘区域时跳过采集：保持「隐藏到托盘零唤醒」
    if !main_window_visible() && !cursor_over_tray() {
        return;
    }
    let snap = call_data("Sensor.GetSnapshot", json!({})).unwrap_or(Value::Null);
    if !snap.is_object() {
        return;
    }
    let cpu_t = find_cfg(&snap, "Cpu.Temperature").and_then(Value::as_i64).unwrap_or(-1);
    let cpu_p = find_cfg(&snap, "Cpu.PackagePower").and_then(Value::as_f64).unwrap_or(0.0);
    let gpu_t = find_cfg(&snap, "Gpu.Temperature").and_then(Value::as_f64).unwrap_or(0.0);
    let gpu_p = find_cfg(&snap, "Gpu.PowerW").and_then(Value::as_f64).unwrap_or(0.0);
    let cf = find_cfg(&snap, "Fans.CpuRpm").and_then(Value::as_i64).unwrap_or(0);
    let gf = find_cfg(&snap, "Fans.GpuRpm").and_then(Value::as_i64).unwrap_or(0);

    let cpu_t_s = if cpu_t > 0 && cpu_t < 150 {
        format!("{}°C", cpu_t)
    } else {
        "--".to_string()
    };
    let gpu_t_s = if gpu_t > 0.0 && gpu_t < 150.0 {
        format!("{:.0}°C", gpu_t)
    } else {
        "--".to_string()
    };
    let mut text = String::new();
    text.push_str(APP_TITLE);
    text.push_str("\r\n");
    text.push_str(&format!("CPU {} {:.0}W · GPU {} {:.0}W", cpu_t_s, cpu_p, gpu_t_s, gpu_p));
    text.push_str("\r\n");
    text.push_str(&format!("风扇 {} / {} RPM", cf, gf));

    let ec_val = |path: &str| -> Option<i64> {
        find_cfg(&snap, path)
            .and_then(Value::as_i64)
            .filter(|v| *v > 0 && *v < 150)
    };
    let ec = [
        ec_val("Cpu.EcTsr2"),
        ec_val("Cpu.EcTsr3"),
        ec_val("Cpu.EcTsr4"),
        ec_val("Cpu.EcTsr5"),
    ];
    if ec.iter().any(|v| v.is_some()) {
        let s: Vec<String> = ec
            .iter()
            .map(|v| match v {
                Some(x) => x.to_string(),
                None => "-".to_string(),
            })
            .collect();
        text.push_str("\r\n");
        text.push_str(&format!("EC {}°C", s.join("/")));
    }

    // 编码为 UTF-16 并截断到最多 127 个单元（留 1 个结尾 0），避免截断在高位代理项之后
    let mut units: Vec<u16> = text.encode_utf16().collect();
    if units.len() > 127 {
        units.truncate(127);
        if let Some(&last) = units.last() {
            if (0xD800..=0xDBFF).contains(&last) {
                units.pop();
            }
        }
    }
    let mut tip = [0u16; 128];
    for (i, c) in units.iter().enumerate() {
        tip[i] = *c;
    }
    let d = NotifyIconDataW {
        cb_size: std::mem::size_of::<NotifyIconDataW>() as u32,
        hwnd,
        uid: 1,
        uflags: NIF_TIP,
        ucallback_message: WM_APP_TRAY,
        hicon: 0,
        sz_tip: tip,
        dw_state: 0,
        dw_state_mask: 0,
        sz_info: [0; 256],
        u_version: 0,
        sz_info_title: [0; 64],
        dw_info_flags: 0,
        guid_item: [0; 16],
        h_balloon_icon: 0,
    };
    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, &d);
    }
}

unsafe extern "system" fn tray_wnd_proc(hwnd: isize, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_TIMER => {
            if wp == TRAY_TIMER_ID {
                update_tray_tip(hwnd);
            }
            0
        }
        WM_APP_TRAY => {
            let ev = lp as usize;
            if ev == WM_LBUTTONDBLCLK {
                show_main_window();
            } else if ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU {
                show_tray_menu(hwnd);
            }
            0
        }
        WM_POWERBROADCAST => {
            if wp == PBT_APMRESUMEAUTOMATIC || wp == PBT_APMRESUMESUSPEND {
                request_self_start();
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn run_tray_thread() {
    unsafe {
        let cls_name = wide("JLC_TrayHost");
        let hinst = GetModuleHandleW(std::ptr::null());
        let wc = WNDCLASSEXW {
            cb_size: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfn_wnd_proc: Some(tray_wnd_proc),
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: hinst,
            h_icon: 0,
            h_cursor: 0,
            hbr_background: 0,
            lpsz_menu_name: std::ptr::null(),
            lpsz_class_name: cls_name.as_ptr(),
            h_icon_sm: 0,
        };
        RegisterClassExW(&wc);
        let wname = wide("JLC Tray Host");
        let hwnd = CreateWindowExW(0, cls_name.as_ptr(), wname.as_ptr(), 0, 0, 0, 0, 0, 0, 0, hinst, std::ptr::null_mut());
        if hwnd == 0 {
            return;
        }
        TRAY_HWND.store(hwnd, Ordering::Relaxed);
        // EXE 内嵌资源图标 ID=1；失败回退系统默认图标
        let mut hicon = LoadIconW(hinst, 1usize as *const u16);
        if hicon == 0 {
            hicon = LoadIconW(0, 32512usize as *const u16);
        }
        let mut data = NotifyIconDataW {
            cb_size: std::mem::size_of::<NotifyIconDataW>() as u32,
            hwnd,
            uid: 1,
            uflags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            ucallback_message: WM_APP_TRAY,
            hicon,
            sz_tip: [0; 128],
            dw_state: 0,
            dw_state_mask: 0,
            sz_info: [0; 256],
            u_version: 0,
            sz_info_title: [0; 64],
            dw_info_flags: 0,
            guid_item: [0; 16],
            h_balloon_icon: 0,
        };
        for (i, c) in "JiaoLong Control".encode_utf16().enumerate() {
            if i < 127 {
                data.sz_tip[i] = c;
            }
        }
        Shell_NotifyIconW(NIM_ADD, &data);
        // 定时刷新悬停提示（温度/功耗/风扇/EC）
        SetTimer(hwnd, TRAY_TIMER_ID, TRAY_TIMER_MS, None);
        #[repr(align(8))]
        struct MsgBuf([u8; 96]);
        let mut msg = MsgBuf([0u8; 96]);
        while GetMessageW(msg.0.as_mut_ptr() as *mut c_void, 0, 0, 0) > 0 {
            TranslateMessage(msg.0.as_ptr() as *const c_void);
            DispatchMessageW(msg.0.as_ptr() as *const c_void);
        }
    }
}

pub fn init(state: jiaolongd::State) {
    let _ = STATE.set(state.clone());
    crate::osdwin::init(state);
    std::thread::Builder::new()
        .name("jlc-tray".into())
        .spawn(run_tray_thread)
        .ok();
    request_self_start();
}

/// 单实例互斥：返回 true 表示当前进程是首个实例
pub fn acquire_single_instance() -> bool {
    // 测试实例（指定 JLC_PORT）使用独立互斥名，避免与正在运行的正式实例冲突
    let mname = match std::env::var("JLC_PORT") {
        Ok(p) if !p.is_empty() => format!("Local\\JiaoLongControl_SingleInstance_{p}"),
        _ => "Local\\JiaoLongControl_SingleInstance".to_string(),
    };
    let name = wide(&mname);
    unsafe {
        // 清空 LastError，避免受之前 Win32 调用残留影响
        SetLastError(0);
        let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        INSTANCE_MUTEX.store(h, Ordering::Relaxed);
        if h == 0 {
            // 创建互斥体失败时不阻止启动（避免因权限/会话异常完全无法打开界面）
            return true;
        }
        GetLastError() != 183 // ERROR_ALREADY_EXISTS
    }
}

pub fn is_boot_start() -> bool {
    std::env::args().any(|a| a.eq_ignore_ascii_case("--boot"))
}

/// 解析 --scene/--cpu/--fan/--power，写入 cli-command.txt 供（当前或已运行的）daemon 消费
pub fn handle_cli_args() -> bool {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut verb: Option<String> = None;
    let mut value: Option<String> = None;
    let mut i = 0;
    while i + 1 < args.len() {
        let a = args[i].to_ascii_lowercase();
        if matches!(a.as_str(), "--scene" | "--cpu" | "--fan" | "--power") {
            verb = Some(a[2..].to_string());
            value = Some(args[i + 1].clone());
            break;
        }
        i += 1;
    }
    let (Some(v), Some(val)) = (verb, value) else {
        return false;
    };
    if val.trim().is_empty() {
        return false;
    }
    let mut path = jlc_hw::config::config_path();
    path.pop();
    let _ = std::fs::create_dir_all(&path);
    path.push("cli-command.txt");
    let _ = std::fs::write(path, format!("{v}:{val}"));
    true
}
