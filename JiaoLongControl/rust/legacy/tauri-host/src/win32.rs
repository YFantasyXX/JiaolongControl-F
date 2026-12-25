//! 宿主用到的少量 Win32 API：无边框窗口拖动/最小化/缩放、置顶 OSD 展示、全局键盘钩子。

use std::ffi::c_void;
use std::sync::OnceLock;

pub const SW_HIDE: i32 = 0;
pub const SW_SHOWNOACTIVATE: i32 = 4;
pub const SW_MINIMIZE: i32 = 6;
pub const SW_MAXIMIZE: i32 = 3;
pub const SW_RESTORE: i32 = 9;

pub const WM_CLOSE: u32 = 0x0010;
pub const WM_NCLBUTTONDOWN: u32 = 0x00A1;
pub const WM_KEYDOWN: usize = 0x0100;
pub const WM_SYSKEYDOWN: usize = 0x0104;
pub const WH_KEYBOARD_LL: i32 = 13;

pub const HT_CAPTION: isize = 2;
pub const HT_LEFT: isize = 10;
pub const HT_RIGHT: isize = 11;
pub const HT_TOP: isize = 12;
pub const HT_TOPLEFT: isize = 13;
pub const HT_TOPRIGHT: isize = 14;
pub const HT_BOTTOM: isize = 15;
pub const HT_BOTTOMLEFT: isize = 16;
pub const HT_BOTTOMRIGHT: isize = 17;

const SWP_NOACTIVATE: u32 = 0x0010;
const SWP_SHOWWINDOW: u32 = 0x0040;
const HWND_TOPMOST: *mut c_void = -1isize as *mut c_void;

pub const VK_CAPITAL: u32 = 0x14;
pub const VK_NUMLOCK: u32 = 0x90;
pub const VK_SCROLL: u32 = 0x91;
pub const VK_VOLUME_MUTE: u32 = 0xAD;
pub const VK_VOLUME_DOWN: u32 = 0xAE;
pub const VK_VOLUME_UP: u32 = 0xAF;

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct MonitorInfo {
    pub cb_size: u32,
    pub rc_monitor: Rect,
    pub rc_work: Rect,
    pub dw_flags: u32,
}

#[repr(C)]
struct KeyboardHookData {
    vk_code: u32,
    scan_code: u32,
    flags: u32,
    time: u32,
    dw_extra_info: usize,
}

#[repr(C)]
struct Msg {
    hwnd: *mut c_void,
    message: u32,
    w_param: usize,
    l_param: isize,
    time: u32,
    pt: Point,
    l_private: u32,
}

#[link(name = "user32")]
extern "system" {
    fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
    fn IsZoomed(hwnd: *mut c_void) -> i32;
    fn IsIconic(hwnd: *mut c_void) -> i32;
    fn SetForegroundWindow(hwnd: *mut c_void) -> i32;
    fn ReleaseCapture() -> i32;
    fn SendMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn PostMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> i32;
    fn SetWindowPos(
        hwnd: *mut c_void,
        insert_after: *mut c_void,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> i32;
    fn SetWindowsHookExW(
        id_hook: i32,
        lpfn: Option<unsafe extern "system" fn(i32, usize, *const KeyboardHookData) -> isize>,
        hmod: *mut c_void,
        thread_id: u32,
    ) -> *mut c_void;
    fn UnhookWindowsHookEx(hook: *mut c_void) -> i32;
    fn CallNextHookEx(hook: *mut c_void, code: i32, wparam: usize, lparam: isize) -> isize;
    fn GetMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32) -> i32;
    fn GetAncestor(hwnd: *mut c_void, flags: u32) -> *mut c_void;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> isize;
}

/// 取顶层(根)窗口句柄；传入 WebView 子窗口时也能定位到主窗口。
pub fn root_window(hwnd: *mut c_void) -> *mut c_void {
    unsafe {
        let root = GetAncestor(hwnd, 2); // GA_ROOT
        if root.is_null() { hwnd } else { root }
    }
}

/// 以不抢焦点的方式在屏幕坐标 (物理像素) 显示置顶窗口。
pub fn show_no_activate(hwnd: *mut c_void, x: i32, y: i32, w: i32, h: i32) {
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            w,
            h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

pub fn hide_window(hwnd: *mut c_void) {
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
    }
}

/// 标题栏拖动 / 缩放拖动 / 最小化 / 最大化切换 / 关闭。
pub fn window_action(hwnd: *mut c_void, action: &str, direction: &str) {
    unsafe {
        match action {
        "minimize" => {
            ShowWindow(hwnd, SW_MINIMIZE);
        }
        "maximize" => {
            if IsZoomed(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            } else {
                ShowWindow(hwnd, SW_MAXIMIZE);
            }
        }
        "drag" => {
            ReleaseCapture();
            SendMessageW(hwnd, WM_NCLBUTTONDOWN, HT_CAPTION as usize, 0);
        }
        "resize" => {
            let ht = match direction {
                "East" => HT_RIGHT,
                "West" => HT_LEFT,
                "North" => HT_TOP,
                "South" => HT_BOTTOM,
                "NorthEast" => HT_TOPRIGHT,
                "NorthWest" => HT_TOPLEFT,
                "SouthEast" => HT_BOTTOMRIGHT,
                "SouthWest" => HT_BOTTOMLEFT,
                _ => return,
            };
            ReleaseCapture();
            SendMessageW(hwnd, WM_NCLBUTTONDOWN, ht as usize, 0);
        }
        "close" => {
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
        _ => {}
        }
    }
}

pub fn is_minimized(hwnd: *mut c_void) -> bool {
    unsafe { IsIconic(hwnd) != 0 }
}

pub fn activate_window(hwnd: *mut c_void) {
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        } else {
            ShowWindow(hwnd, 5); // SW_SHOW
        }
        SetForegroundWindow(hwnd);
    }
}

static KEY_CALLBACK: OnceLock<fn(u32)> = OnceLock::new();

unsafe extern "system" fn keyboard_proc(
    code: i32,
    wparam: usize,
    lparam: *const KeyboardHookData,
) -> isize {
    if code >= 0 && !lparam.is_null() {
        let down = wparam == WM_KEYDOWN || wparam == WM_SYSKEYDOWN;
        if down {
            let vk = (*lparam).vk_code;
            if let Some(cb) = KEY_CALLBACK.get() {
                cb(vk);
            }
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam as isize)
}

/// 全局低级键盘钩子（音量键 / 锁定键 OSD 触发）。线程内自建消息循环。
pub fn start_keyboard_hook(cb: fn(u32)) {
    if KEY_CALLBACK.set(cb).is_err() {
        return;
    }
    std::thread::spawn(|| unsafe {
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), std::ptr::null_mut(), 0);
        if hook.is_null() {
            eprintln!("[osd] 键盘钩子安装失败");
            return;
        }
        let mut msg: Msg = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        UnhookWindowsHookEx(hook);
    });
}
