//! 宿主侧功能：托盘图标与菜单、单实例/命令行转发、启动策略、窗口显示隐藏。
//! OSD 浮层与键盘/媒体/热键钩子在 `osdwin`。

use std::ffi::c_void;
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

static STATE: OnceLock<jiaolongd::State> = OnceLock::new();
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
static INSTANCE_MUTEX: AtomicIsize = AtomicIsize::new(0);
/// 托盘右键菜单是否处于弹出状态：期间禁止调用 Shell_NotifyIcon（explorer 处于菜单模态，可能阻塞）
static MENU_OPEN: AtomicBool = AtomicBool::new(false);
/// 托盘/第二实例/启动请求显示主窗口（主线程 apply_pending_show 强制恢复并校验）。
/// pending/boot/deadline 作为一个整体受锁保护，避免并发置位与清除交错出现「永不过期的挂起」或误清除。
#[derive(Clone, Copy)]
struct ShowReq {
    pending: bool,
    /// 启动显示请求：在首次成功显示之前不因 deadline 过期而放弃（冷启动慢时不能丢首屏）
    boot: bool,
    deadline_ms: u64,
}
static SHOW_REQ: Mutex<ShowReq> = Mutex::new(ShowReq { pending: false, boot: false, deadline_ms: 0 });
const BOOT_SHOW_TTL_MS: u64 = 30_000;
const USER_SHOW_TTL_MS: u64 = 5_000;

/// 轻量启动/托盘诊断日志（追加到 LOCALAPPDATA\JiaoLongControl\startup.log）；每次进程启动时截断首次写入。
/// 只记录关键里程碑与慢帧，用于定位开机卡顿/未响应。
pub fn trace(msg: &str) {
    static LOG_PATH: OnceLock<std::path::PathBuf> = OnceLock::new();
    let path = LOG_PATH.get_or_init(|| {
        let mut dir = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        dir.push("JiaoLongControl");
        let _ = std::fs::create_dir_all(&dir);
        dir.push("startup.log");
        dir
    });
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    // 整行一次写入：多进程（首实例 + 第二实例）并发追加时不交错成半行
    let line = format!("{}.{:03} {}\n", now / 1000, now % 1000, msg);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(line.as_bytes());
    }
}

const APP_TITLE: &str = "JiaoLong Control";
const WM_APP_TRAY: u32 = 0x8002;
const WM_APP_TRAY_CACHE: u32 = 0x8004;
/// 第二实例 → 首个实例托盘宿主窗口：请求显示主窗口（PostMessage 跨进程异步，不阻塞）
const WM_APP_SHOW: u32 = 0x8005;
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
    fn ShowWindowAsync(hwnd: isize, cmd: i32) -> i32;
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
    fn IsIconic(hwnd: isize) -> i32;
    fn IsWindow(hwnd: isize) -> i32;
    fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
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
    fn GetCurrentThreadId() -> u32;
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
    let wtid = unsafe { GetWindowThreadProcessId(hwnd, &mut wpid) };
    if wpid != pid {
        return 1;
    }
    // 关键：同进程其他线程的窗口绝不能调用 GetWindowTextW —— 它对本进程窗口会同步
    // SendMessage(WM_GETTEXT)，若目标线程没在泵消息（wgpu/NVIDIA 驱动创建的窗口等）会永久死锁。
    // 主窗口由本进程 UI 线程创建，因此只接受当前线程拥有的窗口；跨进程（第二实例唤起）不受影响。
    if wpid == unsafe { GetCurrentProcessId() } && wtid != unsafe { GetCurrentThreadId() } {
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
static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);

/// 仅返回已缓存且仍有效的主窗口句柄（不发任何跨线程消息，可在托盘线程安全调用）
fn cached_main_hwnd() -> isize {
    let cached = MAIN_HWND.load(Ordering::Relaxed);
    if cached != 0 && unsafe { IsWindow(cached) } != 0 {
        cached
    } else {
        0
    }
}

/// 按当前进程定位主窗口，避免多实例/测试时误操作其他进程的窗口。
/// 注意：未命中缓存时会 EnumWindows + GetWindowTextW（可能向 UI 线程同步发消息），
/// 只应在主线程或确实需要定位窗口时调用；托盘定时器等热路径请用 cached_main_hwnd。
fn main_window() -> isize {
    let cached = cached_main_hwnd();
    if cached != 0 {
        return cached;
    }
    MAIN_FOUND.store(0, Ordering::Relaxed);
    unsafe {
        EnumWindows(find_main_cb, GetCurrentProcessId() as isize);
    }
    let h = MAIN_FOUND.load(Ordering::Relaxed);
    if h != 0 {
        MAIN_HWND.store(h, Ordering::Relaxed);
        return h;
    }
    let title = wide(APP_TITLE);
    let h2 = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
    if h2 != 0 {
        // 兜底查找必须确认是本进程窗口，绝不缓存/操作其他进程的同名窗口
        let mut wpid = 0u32;
        unsafe {
            GetWindowThreadProcessId(h2, &mut wpid);
        }
        if wpid == unsafe { GetCurrentProcessId() } {
            MAIN_HWND.store(h2, Ordering::Relaxed);
            return h2;
        }
    }
    0
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 窗口「真正可见」的唯一口径：可见且未被最小化（最小化窗口 IsWindowVisible 仍为真）。
fn window_shown(hwnd: isize) -> bool {
    hwnd != 0 && unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 }
}

/// 主线程调用：强制显示并校验结果。
/// 任务计划的 STARTUPINFO(wShowWindow) 会劫持进程的第一次 ShowWindow，把「显示」变成隐藏/最小化；
/// 因此每次调用后都检查真实状态，未生效立即按当前状态重试（最多 3 次）。
fn force_show_verified(hwnd: isize) -> bool {
    for _ in 0..3 {
        if window_shown(hwnd) {
            return true;
        }
        unsafe {
            if IsWindowVisible(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            } else {
                ShowWindow(hwnd, SW_SHOW);
            }
        }
    }
    if window_shown(hwnd) {
        unsafe {
            SetForegroundWindow(hwnd);
        }
        true
    } else {
        false
    }
}

/// 异步快速路径（任意线程/跨进程可用）：只投递显示请求，绝不阻塞调用线程。
fn fast_show(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    unsafe {
        if IsWindowVisible(hwnd) != 0 {
            ShowWindowAsync(hwnd, SW_RESTORE);
        } else {
            ShowWindowAsync(hwnd, SW_SHOW);
        }
    }
    std::thread::Builder::new()
        .name("jlc-show-fg".into())
        .spawn(move || unsafe {
            SetForegroundWindow(hwnd);
        })
        .ok();
}

fn mark_show_pending(ttl_ms: u64, boot: bool) {
    let mut r = SHOW_REQ.lock().unwrap_or_else(|e| e.into_inner());
    r.pending = true;
    r.boot |= boot;
    r.deadline_ms = now_ms() + ttl_ms;
}

/// 清除挂起显示请求（隐藏到托盘 / 用户主动最小化时调用，避免从前的显示请求把窗口再拉回来）。
pub fn clear_pending_show() {
    let mut r = SHOW_REQ.lock().unwrap_or_else(|e| e.into_inner());
    *r = ShowReq { pending: false, boot: false, deadline_ms: 0 };
}

/// 主线程调用（Tick / HiddenProbe / WindowId）：消费挂起的显示请求并校验窗口确实显示。
/// 返回 true 仅表示本次已把窗口恢复到可见且非最小化。
pub fn apply_pending_show() -> bool {
    let (want, boot, deadline) = {
        let r = SHOW_REQ.lock().unwrap_or_else(|e| e.into_inner());
        (r.pending, r.boot, r.deadline_ms)
    };
    if !want {
        return false;
    }
    // 启动请求在成功显示前永不过期；托盘/第二实例请求超过 TTL 仍未生效则放弃（避免与用户操作打架）
    if !boot && now_ms() > deadline {
        let mut r = SHOW_REQ.lock().unwrap_or_else(|e| e.into_inner());
        if r.pending && !r.boot && r.deadline_ms == deadline {
            *r = ShowReq { pending: false, boot: false, deadline_ms: 0 };
            trace("apply_pending_show expired");
        }
        return false;
    }
    let hwnd = main_window();
    if hwnd == 0 {
        // 窗口还没创建：保留挂起标记，窗口就绪后再处理
        return false;
    }
    // 非启动请求：窗口当前处于最小化，说明请求的「显示」目标已达成（或已被满足过），
    // 此刻的最小化是用户之后的操作 —— 丢弃残留请求，绝不把用户刚最小化的窗口拉回来。
    // （启动请求不受此限：STARTUPINFO 劫持可能让首帧直接处于最小化，仍需强制恢复。）
    if !boot && unsafe { IsIconic(hwnd) != 0 } {
        let mut r = SHOW_REQ.lock().unwrap_or_else(|e| e.into_inner());
        if r.pending && !r.boot {
            *r = ShowReq { pending: false, boot: false, deadline_ms: 0 };
            trace(&format!("apply_pending_show dropped (window minimized by user) hwnd={hwnd:#x}"));
        }
        return false;
    }
    if !force_show_verified(hwnd) {
        // 被劫持/主线程暂忙：保留请求，下一次 Tick/HiddenProbe 重试
        return false;
    }
    {
        let mut r = SHOW_REQ.lock().unwrap_or_else(|e| e.into_inner());
        r.pending = false;
        r.boot = false;
        r.deadline_ms = 0;
    }
    trace(&format!("apply_pending_show shown hwnd={hwnd:#x}"));
    true
}

/// 启动时（非最小化启动）调用：即使首个 ShowWindow 被 STARTUPINFO 劫持，主线程也会在窗口创建后强制显示。
pub fn arm_boot_show() {
    mark_show_pending(BOOT_SHOW_TTL_MS, true);
}

/// 同进程任意线程（托盘）调用：挂起显示请求（主线程 Tick/HiddenProbe 会强制恢复并校验），并走异步快速路径。
pub fn show_main_window() {
    mark_show_pending(USER_SHOW_TTL_MS, false);
    let cached = cached_main_hwnd();
    trace(&format!("show_main_window requested (cached_hwnd={cached:#x})"));
    fast_show(cached);
}

/// 实例标识：与单实例互斥体同一规则（JLC_PORT 为空=正式实例 "default"），
/// 用于给托盘宿主窗口命名，保证同机多实例（不同端口）之间唤起请求不会投错窗口。
fn instance_key() -> String {
    match std::env::var("JLC_PORT") {
        Ok(p) if !p.is_empty() => p,
        _ => "default".to_string(),
    }
}

fn tray_host_title() -> String {
    format!("JLC Tray Host {}", instance_key())
}

/// 第二实例调用：请求已运行的首个实例显示主窗口（不碰对方线程的同步消息，全部异步）。
pub fn request_existing_show() {
    // 只向「同实例标识」的托盘宿主窗口投递显示请求：对方托盘线程置挂起标志 + 异步快速显示，
    // 主线程 Tick/HiddenProbe 再强制校验（绝不按窗口标题全局兜底，避免多实例时显示错窗口）。
    // 首实例可能刚启动、托盘宿主窗口尚未注册（实测可达数百 ms）：最多等待约 1.2s
    for attempt in 0..30 {
        if let Some(tray) = find_tray_host_other_process() {
            if unsafe { PostMessageW(tray, WM_APP_SHOW, 0, 0) } != 0 {
                trace(&format!("second instance -> WM_APP_SHOW tray={tray:#x} attempt={attempt}"));
                return;
            }
        }
        // 首实例可能刚启动、托盘窗口尚未创建：短暂重试
        std::thread::sleep(Duration::from_millis(40));
    }
    trace("second instance: tray host window not found (instance-scoped)");
}

fn find_tray_host_other_process() -> Option<isize> {
    let cls = wide("JLC_TrayHost");
    let title = wide(&tray_host_title());
    let hwnd = unsafe { FindWindowW(cls.as_ptr(), title.as_ptr()) };
    if hwnd == 0 {
        return None;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    if pid == 0 || pid == std::process::id() {
        None
    } else {
        Some(hwnd)
    }
}

/// 仅在进程启动时调用：清空上次的启动诊断日志
pub fn reset_trace() {
    if let Some(mut dir) = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from) {
        dir.push("JiaoLongControl");
        let _ = std::fs::create_dir_all(&dir);
        dir.push("startup.log");
        let _ = std::fs::remove_file(&dir);
    }
}

pub fn hide_main_window() {
    clear_pending_show();
    let hwnd = main_window();
    if hwnd != 0 {
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
        }
    }
}

/// 窗口当前是否真正可见（可见且未最小化）。最小化视同「未显示」，由隐藏态探针接管显示请求。
/// 仅在主线程调用（会按需定位主窗口）。
pub fn main_window_visible() -> bool {
    let hwnd = main_window();
    window_shown(hwnd)
}

/// 托盘线程安全版：只用缓存句柄判断可见性，不做 EnumWindows/GetWindowTextW（避免跨线程同步等待卡住托盘）。
fn main_window_visible_cached() -> bool {
    let hwnd = cached_main_hwnd();
    window_shown(hwnd)
}

pub fn exit_app() {
    if let Some(st) = STATE.get() {
        crate::rpc::shutdown(st);
    }
    std::process::exit(0);
}

/// 启动 Inno Setup 卸载程序（安装目录下的 unins*.exe）。成功返回后调用方应立即退出本进程。
pub fn launch_uninstaller() -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let exe = std::env::current_exe().map_err(|e| format!("无法定位当前程序路径: {e}"))?;
    let dir = exe.parent().ok_or_else(|| "无法定位安装目录".to_string())?;
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    let primary = dir.join("unins000.exe");
    if primary.exists() {
        candidates.push(primary);
    }
    if let Ok(rd) = std::fs::read_dir(dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if name.to_ascii_lowercase().starts_with("unins")
                && name.to_ascii_lowercase().ends_with(".exe")
                && !candidates.contains(&p)
            {
                candidates.push(p);
            }
        }
    }
    let unins = candidates
        .into_iter()
        .next()
        .ok_or_else(|| "未找到 unins000.exe（请从 Windows 设置 → 应用 中卸载）".to_string())?;
    let spawn = |flags: u32| {
        let mut cmd = std::process::Command::new(&unins);
        cmd.args(["/SILENT", "/NORESTART", "/SUPPRESSMSGBOXES"])
            .current_dir(dir)
            .creation_flags(flags);
        cmd.spawn()
    };
    // 优先脱离父进程 Job（父进程随后立即退出）；若当前 Job 不允许 breakaway 则退回普通启动
    match spawn(0x0000_0200 | 0x0100_0000) {
        Ok(_child) => Ok(()),
        Err(_) => spawn(0x0000_0200)
            .map(|_| ())
            .map_err(|e| format!("启动卸载程序失败: {e}")),
    }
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

/// 托盘数据缓存：托盘窗口线程只读内存（try_lock），所有 RPC/硬件访问都在后台工作线程执行，
/// 杜绝 TrackPopupMenu 模态循环内同步采集导致的「JiaoLongControl.exe 未响应」。
struct TrayCache {
    snap: Option<Value>,
    perf: i64,
    cfg: Option<Value>,
    fetching: bool,
    last_fetch: Option<Instant>,
}

static TRAY_CACHE: OnceLock<Mutex<TrayCache>> = OnceLock::new();

fn tray_cache() -> &'static Mutex<TrayCache> {
    TRAY_CACHE.get_or_init(|| {
        Mutex::new(TrayCache {
            snap: None,
            perf: -1,
            cfg: None,
            fetching: false,
            last_fetch: None,
        })
    })
}

/// 后台线程执行：拉取快照 / 性能模式 / 配置并写入缓存，完成后通知托盘线程刷新 sz_tip。
/// 绝不持有缓存锁做 I/O。
fn fetch_tray_cache_now() {
    let snap = call_data("Sensor.GetSnapshot", json!({})).filter(|v| v.is_object());
    let perf = call_data("PerformanceMode.Get", json!({})).and_then(|v| v.as_i64()).unwrap_or(-1);
    let cfg_val = config_json();
    let cfg = if cfg_val.is_object() { Some(cfg_val) } else { None };
    {
        let mut c = tray_cache().lock().unwrap_or_else(|e| e.into_inner());
        if snap.is_some() {
            c.snap = snap;
        }
        if perf >= 0 {
            c.perf = perf;
        }
        if cfg.is_some() {
            c.cfg = cfg;
        }
        c.fetching = false;
        c.last_fetch = Some(Instant::now());
    }
    let hwnd = TRAY_HWND.load(Ordering::Relaxed);
    if hwnd != 0 {
        unsafe {
            PostMessageW(hwnd, WM_APP_TRAY_CACHE, 0, 0);
        }
    }
}

/// 在托盘线程调用：只置标记并派生工作线程，本身不做任何 RPC（try_lock 失败直接放弃本次）。
fn request_tray_refresh(force: bool) {
    {
        let mut c = match tray_cache().try_lock() {
            Ok(g) => g,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return,
        };
        if c.fetching {
            return;
        }
        if !force {
            if let Some(t) = c.last_fetch {
                if t.elapsed() < Duration::from_millis(1500) {
                    return;
                }
            }
        }
        c.fetching = true;
    }
    std::thread::spawn(fetch_tray_cache_now);
}

fn show_tray_menu(hwnd: isize) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu == 0 {
            return;
        }
        // 仅取缓存快照（try_lock 零阻塞），绝不在右键事件里同步请求硬件
        let (snap, perf, cfg) = {
            let c = match tray_cache().try_lock() {
                Ok(g) => (g.snap.clone(), g.perf, g.cfg.clone()),
                Err(std::sync::TryLockError::Poisoned(e)) => {
                    let g = e.into_inner();
                    (g.snap.clone(), g.perf, g.cfg.clone())
                }
                Err(std::sync::TryLockError::WouldBlock) => (None, -1, None),
            };
            c
        };
        let empty = Value::Null;
        let sref = snap.as_ref().unwrap_or(&empty);
        let cpu_t = find_cfg(sref, "Cpu.Temperature").and_then(Value::as_i64).unwrap_or(-1);
        let cpu_p = find_cfg(sref, "Cpu.PackagePower").and_then(Value::as_f64).unwrap_or(0.0);
        let gpu_t = find_cfg(sref, "Gpu.Temperature").and_then(Value::as_f64).unwrap_or(0.0);
        let gpu_p = find_cfg(sref, "Gpu.PowerW").and_then(Value::as_f64).unwrap_or(0.0);
        let cf = find_cfg(sref, "Fans.CpuRpm").and_then(Value::as_i64).unwrap_or(0);
        let gf = find_cfg(sref, "Fans.GpuRpm").and_then(Value::as_i64).unwrap_or(0);
        let soc = find_cfg(sref, "Power.BatteryPercent").and_then(Value::as_i64).unwrap_or(-1);
        let temp_s = |v: f64| if v > 0.0 && v < 150.0 { format!("{v:.0}°C") } else { "--".into() };
        let watt_s = |v: f64| if v > 0.0 { format!("{v:.0}W") } else { "--".into() };
        let rpm_s = |v: i64| if v > 0 { format!("{v}") } else { "--".into() };
        let perf_name = match perf {
            1 => "高性能",
            0 => "平衡",
            2 => "静音",
            _ => "--",
        };
        let lines = [
            format!("CPU {} · {} · GPU {} · {}", temp_s(cpu_t as f64), watt_s(cpu_p), temp_s(gpu_t), watt_s(gpu_p)),
            format!("风扇 CPU {} / GPU {} RPM", rpm_s(cf), rpm_s(gf)),
            format!("性能模式: {}", perf_name),
            format!("电池: {}", if soc >= 0 { format!("{soc}%") } else { "--".into() }),
        ];
        for l in &lines {
            let t = wide(l);
            AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, t.as_ptr());
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        let show = wide("显示界面");
        AppendMenuW(menu, MF_STRING, 1, show.as_ptr());

        // 风扇方案子菜单（使用缓存配置，保持 1000+原始下标 的 ID 映射）
        let empty_cfg = Value::Null;
        let cref = cfg.as_ref().unwrap_or(&empty_cfg);
        let profiles = find_cfg(cref, "Fan.Profiles").and_then(Value::as_array);
        let active = find_cfg(cref, "Fan.ActiveProfile").and_then(Value::as_str).unwrap_or("");
        let mut choices: Vec<(usize, String)> = Vec::new();
        if let Some(arr) = profiles {
            for (i, p) in arr.iter().enumerate() {
                let name = p.get("Name").and_then(Value::as_str).unwrap_or("");
                if name.is_empty() {
                    continue;
                }
                choices.push((i, name.to_string()));
            }
        }
        let sub = CreatePopupMenu();
        if sub != 0 {
            if choices.is_empty() {
                let label = if cfg.is_some() { "（暂无方案）" } else { "（方案加载中…）" };
                let t = wide(label);
                AppendMenuW(sub, MF_STRING | MF_GRAYED, 0, t.as_ptr());
            } else {
                for (i, name) in &choices {
                    let t = wide(name);
                    let flags = MF_STRING | if name == active { MF_CHECKED } else { 0 };
                    AppendMenuW(sub, flags, 1000 + *i, t.as_ptr());
                }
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
        let t_menu = Instant::now();
        MENU_OPEN.store(true, Ordering::SeqCst);
        trace("tray menu open");
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, 0, hwnd, std::ptr::null());
        MENU_OPEN.store(false, Ordering::SeqCst);
        DestroyMenu(menu);
        // MSDN 建议 TrackPopupMenu 后投递 WM_NULL 以彻底结束菜单模态状态
        PostMessageW(hwnd, 0, 0, 0);
        trace(&format!("tray menu closed in {}ms cmd={cmd}", t_menu.elapsed().as_millis()));
        // 菜单期间暂缓了 Shell_NotifyIcon 更新，关闭后补一次最新提示（交给独立工作线程执行）
        update_tray_tip(hwnd);
        match cmd {
            1 => show_main_window(),
            2 => {
                std::thread::spawn(|| {
                    let op = wide("open");
                    let url = wide("https://github.com/YFantasyXX/JiaoLongControl-F");
                    ShellExecuteW(0, op.as_ptr(), url.as_ptr(), std::ptr::null(), std::ptr::null(), 1);
                });
            }
            3 => {
                // 关机清理可能耗时，放后台线程执行，避免退出阶段弹未响应
                std::thread::spawn(|| exit_app());
            }
            c if c >= 1000 => {
                let target_id = c as usize;
                if let Some((_, name)) = choices.iter().find(|(i, _)| 1000 + *i == target_id) {
                    let name = name.clone();
                    std::thread::spawn(move || {
                        let mut cfg2 = config_json();
                        if cfg2.is_object() {
                            set_path(&mut cfg2, "Fan.ActiveProfile", json!(name));
                            let _ = rpc_raw("ConfigCtrl.SetConfig", &json!({ "configJson": cfg2 }));
                        }
                        fetch_tray_cache_now();
                    });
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

/// 定时/缓存更新后刷新托盘悬停提示（纯内存读取 + NIM_MODIFY，绝不在托盘线程做 RPC）。
/// 数据采集由后台 fetch_tray_cache_now 完成。
fn update_tray_tip(hwnd: isize) {
    let snap = {
        let c = match tray_cache().try_lock() {
            Ok(g) => g,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return,
        };
        match c.snap.clone() {
            Some(s) if s.is_object() => s,
            _ => return,
        }
    };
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
    enqueue_tip(hwnd, tip);
}

type TipJob = (isize, [u16; 128]);
static TIP_TX: OnceLock<Sender<TipJob>> = OnceLock::new();

/// 把提示更新投递给独立工作线程（非阻塞）；托盘线程永远不直接调用 Shell_NotifyIcon。
fn enqueue_tip(hwnd: isize, tip: [u16; 128]) {
    let tx = TIP_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<TipJob>();
        let _ = std::thread::Builder::new()
            .name("jlc-tray-tip".into())
            .spawn(move || tip_worker(rx));
        tx
    });
    let _ = tx.send((hwnd, tip));
}

/// 托盘提示更新工作线程：
/// 1. 合并积压只保留最新一条；
/// 2. 菜单弹出期间（MENU_OPEN）不调用 Shell_NotifyIcon——explorer 此时处于菜单模态状态，
///    NIM_MODIFY 可能长时间阻塞，若发生在托盘线程上会直接表现为右键菜单「未响应」。
fn tip_worker(rx: Receiver<TipJob>) {
    while let Ok(mut job) = rx.recv() {
        while let Ok(next) = rx.try_recv() {
            job = next;
        }
        while MENU_OPEN.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(100));
            while let Ok(next) = rx.try_recv() {
                job = next;
            }
        }
        let (hwnd, tip) = job;
        if hwnd == 0 {
            continue;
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
}

unsafe extern "system" fn tray_wnd_proc(hwnd: isize, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_TIMER => {
            // 隐藏到托盘且光标不在托盘区域时不刷新：保持「隐藏到托盘零唤醒」。
            // 这里只允许非阻塞操作：缓存查找/光标坐标均为内存或只读查询，Shell_NotifyIcon 交给工作线程。
            if wp == TRAY_TIMER_ID
                && !MENU_OPEN.load(Ordering::SeqCst)
                && (main_window_visible_cached() || cursor_over_tray())
            {
                request_tray_refresh(false);
                update_tray_tip(hwnd);
            }
            0
        }
        WM_APP_TRAY_CACHE => {
            update_tray_tip(hwnd);
            0
        }
        WM_APP_SHOW => {
            // 第二实例投递的显示请求：托盘线程只置挂起标志 + 异步快速路径，强制显示由主线程校验完成
            show_main_window();
            0
        }
        WM_APP_TRAY => {
            let ev = lp as usize;
            if ev == WM_LBUTTONDBLCLK {
                show_main_window();
            } else if ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU {
                // 后台异步刷新缓存，菜单立即用现有缓存弹出（<1ms，无同步硬件 I/O）
                request_tray_refresh(false);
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
        let wname = wide(&tray_host_title());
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
        trace(&format!("tray created hwnd={hwnd:#x}"));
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
    trace("host init done");
    // 启动后后台预热托盘缓存，确保首次右键菜单即有读数与风扇方案（不阻塞托盘线程）
    std::thread::Builder::new()
        .name("jlc-tray-warm".into())
        .spawn(|| {
            std::thread::sleep(Duration::from_millis(800));
            request_tray_refresh(true);
        })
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
