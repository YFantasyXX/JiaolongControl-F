//! 原生 OSD 浮层宿主（等价原 WPF OsdWindow + OsdController）：
//! - Win32 分层窗口 + GDI+ 绘制胶囊（位置/缩放/不透明度/入场退场动画读取 `Osd.*` 配置）
//! - 全局低级键盘钩子：音量键接管/锁键提示/媒体键；HID_EVENT20 热键事件与状态轮询
//! - 温度预警、性能模式（含遥测）、键盘背光、功能键/触摸板、SMTC 媒体曲目提示
//! - 支持 OSD 页的预览按钮（经 daemon `Osd.ShowTest` → 命令回调）

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::host;

// ─────────────────────────────────────────── Win32 / GDI+ FFI

type HWND = isize;
type HDC = isize;
type HINSTANCE = isize;
type HICON = isize;
type HBITMAP = isize;
type HGDIOBJ = isize;
type LRESULT = isize;
type WPARAM = usize;
type LPARAM = isize;
type HHOOK = isize;

#[repr(C)]
#[derive(Clone, Copy)]
struct POINT {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SIZE {
    cx: i32,
    cy: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RECT {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct WNDCLASSEXW {
    cb_size: u32,
    style: u32,
    lpfn_wnd_proc: Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: HINSTANCE,
    h_icon: HICON,
    h_cursor: HICON,
    hbr_background: isize,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
    h_icon_sm: HICON,
}

#[repr(C)]
struct BITMAPINFOHEADER {
    bi_size: u32,
    bi_width: i32,
    bi_height: i32,
    bi_planes: u16,
    bi_bit_count: u16,
    bi_compression: u32,
    bi_size_image: u32,
    bi_x_pels_per_meter: i32,
    bi_y_pels_per_meter: i32,
    bi_clr_used: u32,
    bi_clr_important: u32,
}

#[repr(C)]
struct BITMAPINFO {
    bmi_header: BITMAPINFOHEADER,
    bmi_colors: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BLENDFUNCTION {
    blend_op: u8,
    blend_flags: u8,
    source_constant_alpha: u8,
    alpha_format: u8,
}

#[repr(C)]
struct GdiplusStartupInput {
    gdiplus_version: u32,
    debug_event_callback: *mut c_void,
    suppress_background_thread: i32,
    suppress_external_codecs: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct GpRectF {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct KbdLlHookStruct {
    vk_code: u32,
    scan_code: u32,
    flags: u32,
    time: u32,
    dw_extra_info: usize,
}

#[repr(C, align(8))]
struct MsgBuf([u8; 96]);

#[repr(C)]
struct TimerData {
    _unused: u64,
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
        parent: HWND,
        menu: isize,
        instance: HINSTANCE,
        param: *mut c_void,
    ) -> HWND;
    fn DefWindowProcW(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT;
    fn ShowWindow(hwnd: HWND, cmd: i32) -> i32;
    fn SetWindowPos(hwnd: HWND, after: isize, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    fn UpdateLayeredWindow(
        hwnd: HWND,
        hdc_dst: HDC,
        ppt_dst: *const POINT,
        psize: *const SIZE,
        hdc_src: HDC,
        ppt_src: *const POINT,
        cr_key: u32,
        pblend: *const BLENDFUNCTION,
        dw_flags: u32,
    ) -> i32;
    fn GetDC(hwnd: HWND) -> HDC;
    fn ReleaseDC(hwnd: HWND, hdc: HDC) -> i32;
    fn SystemParametersInfoW(action: u32, param: u32, pv: *mut c_void, win_ini: u32) -> i32;
    fn SetWindowsHookExW(id_hook: i32, lpfn: Option<unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT>, hmod: HINSTANCE, thread_id: u32) -> HHOOK;
    fn CallNextHookEx(hhook: HHOOK, code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT;
    fn GetMessageW(msg: *mut c_void, hwnd: HWND, min: u32, max: u32) -> i32;
    fn TranslateMessage(msg: *const c_void) -> i32;
    fn DispatchMessageW(msg: *const c_void) -> LRESULT;
    fn PostMessageW(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> i32;
    fn PostQuitMessage(code: i32);
    fn SetTimer(hwnd: HWND, id: usize, elapse: u32, proc_: Option<unsafe extern "system" fn(HWND, u32, usize, u32)>) -> usize;
    fn KillTimer(hwnd: HWND, id: usize) -> i32;
    fn GetModuleHandleW(name: *const u16) -> HINSTANCE;
    fn GetKeyState(vk: i32) -> i16;
    fn GetAsyncKeyState(vk: i32) -> i16;
    fn keybd_event(bvk: u8, bscan: u8, flags: u32, extra: usize);
    fn GetWindowLongPtrW(hwnd: HWND, index: i32) -> isize;
    fn SetWindowLongPtrW(hwnd: HWND, index: i32, value: isize) -> isize;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateCompatibleDC(hdc: HDC) -> HDC;
    fn DeleteDC(hdc: HDC) -> i32;
    fn SelectObject(hdc: HDC, obj: HGDIOBJ) -> HGDIOBJ;
    fn CreateDIBSection(hdc: HDC, bmi: *const BITMAPINFO, usage: u32, bits: *mut *mut c_void, section: isize, offset: u32) -> HBITMAP;
    fn DeleteObject(obj: HGDIOBJ) -> i32;
}

#[link(name = "gdiplus")]
extern "system" {
    fn GdiplusStartup(token: *mut usize, input: *const GdiplusStartupInput, output: *mut c_void) -> i32;
    fn GdipCreateBitmapFromScan0(width: i32, height: i32, stride: i32, format: i32, scan0: *mut u8, bitmap: *mut *mut c_void) -> i32;
    fn GdipGetImageGraphicsContext(image: *mut c_void, graphics: *mut *mut c_void) -> i32;
    fn GdipDeleteGraphics(graphics: *mut c_void) -> i32;
    fn GdipGraphicsClear(g: *mut c_void, color: u32) -> i32;
    fn GdipSetSmoothingMode(g: *mut c_void, mode: i32) -> i32;
    fn GdipSetTextRenderingHint(g: *mut c_void, hint: i32) -> i32;
    fn GdipSetPixelOffsetMode(g: *mut c_void, mode: i32) -> i32;
    fn GdipCreatePath(fill_mode: i32, path: *mut *mut c_void) -> i32;
    fn GdipAddPathArc(path: *mut c_void, x: f32, y: f32, w: f32, h: f32, start: f32, sweep: f32) -> i32;
    fn GdipClosePathFigure(path: *mut c_void) -> i32;
    fn GdipDeletePath(path: *mut c_void) -> i32;
    fn GdipFillPath(g: *mut c_void, brush: *mut c_void, path: *mut c_void) -> i32;
    fn GdipDrawPath(g: *mut c_void, pen: *mut c_void, path: *mut c_void) -> i32;
    fn GdipCreateSolidFill(color: u32, brush: *mut *mut c_void) -> i32;
    fn GdipSetSolidFillColor(brush: *mut c_void, color: u32) -> i32;
    fn GdipDeleteBrush(brush: *mut c_void) -> i32;
    fn GdipCreatePen1(color: u32, width: f32, unit: i32, pen: *mut *mut c_void) -> i32;
    fn GdipDeletePen(pen: *mut c_void) -> i32;
    fn GdipFillRectangle(g: *mut c_void, brush: *mut c_void, x: f32, y: f32, w: f32, h: f32) -> i32;
    fn GdipFillEllipse(g: *mut c_void, brush: *mut c_void, x: f32, y: f32, w: f32, h: f32) -> i32;
    fn GdipCreateFontFamilyFromName(name: *const u16, collection: *mut c_void, family: *mut *mut c_void) -> i32;
    fn GdipDeleteFontFamily(family: *mut c_void) -> i32;
    fn GdipCreateFont(family: *mut c_void, em_size: f32, style: i32, unit: i32, font: *mut *mut c_void) -> i32;
    fn GdipDeleteFont(font: *mut c_void) -> i32;
    fn GdipCreateStringFormat(flags: i32, lang: u16, format: *mut *mut c_void) -> i32;
    fn GdipDeleteStringFormat(format: *mut c_void) -> i32;
    fn GdipSetStringFormatAlign(format: *mut c_void, align: i32) -> i32;
    fn GdipSetStringFormatLineAlign(format: *mut c_void, align: i32) -> i32;
    fn GdipSetStringFormatTrimming(format: *mut c_void, trim: i32) -> i32;
    fn GdipMeasureString(
        g: *mut c_void,
        text: *const u16,
        len: i32,
        font: *mut c_void,
        layout: *const GpRectF,
        format: *mut c_void,
        bounding: *mut GpRectF,
        codepoints: *mut i32,
        lines: *mut i32,
    ) -> i32;
    fn GdipDrawString(
        g: *mut c_void,
        text: *const u16,
        len: i32,
        font: *mut c_void,
        layout: *const GpRectF,
        format: *mut c_void,
        brush: *mut c_void,
    ) -> i32;
    fn GdipDisposeImage(image: *mut c_void) -> i32;
    fn GdipDrawImageRectI(g: *mut c_void, image: *mut c_void, x: i32, y: i32, w: i32, h: i32) -> i32;
}

// ─────────────────────────────────────────── 配置读取

#[derive(Clone, Debug)]
struct OsdCfg {
    enabled: bool,
    show_volume: bool,
    show_lock: bool,
    show_kbd: bool,
    show_perf: bool,
    show_perf_tel: bool,
    show_ec_temps: bool,
    show_fn: bool,
    show_touchpad: bool,
    show_media: bool,
    suppress_native_volume: bool,
    poll_ms: u64,
    anim_ms: u64,
    duration_ms: u64,
    position: String,
    custom_x: i32,
    custom_y: i32,
    opacity: f32,
    scale: f32,
    light: bool,
}

impl Default for OsdCfg {
    fn default() -> Self {
        Self {
            enabled: true,
            show_volume: true,
            show_lock: true,
            show_kbd: true,
            show_perf: true,
            show_perf_tel: true,
            show_ec_temps: false,
            show_fn: true,
            show_touchpad: true,
            show_media: true,
            suppress_native_volume: false,
            poll_ms: 1000,
            anim_ms: 480,
            duration_ms: 2000,
            position: "TopCenter".into(),
            custom_x: 50,
            custom_y: 8,
            opacity: 0.9,
            scale: 1.5,
            light: false,
        }
    }
}

fn get_path<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = v;
    for part in path.split('.') {
        cur = cur.get(part)?;
    }
    Some(cur)
}

fn cfg_bool(v: &Value, path: &str, def: bool) -> bool {
    get_path(v, path).and_then(Value::as_bool).unwrap_or(def)
}

fn cfg_i32(v: &Value, path: &str, def: i32) -> i32 {
    get_path(v, path).and_then(Value::as_i64).map(|x| x as i32).unwrap_or(def)
}

fn system_prefers_light() -> bool {
    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(
            hkey: isize,
            subkey: *const u16,
            value: *const u16,
            flags: u32,
            kind: *mut u32,
            data: *mut c_void,
            size: *mut u32,
        ) -> i32;
    }
    let sub: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize".encode_utf16().chain(Some(0)).collect();
    let val: Vec<u16> = "AppsUseLightTheme".encode_utf16().chain(Some(0)).collect();
    let mut data: u32 = 1;
    let mut size = 4u32;
    let rc = unsafe {
        RegGetValueW(
            0x8000_0001usize as isize,
            sub.as_ptr(),
            val.as_ptr(),
            0x10,
            std::ptr::null_mut(),
            &mut data as *mut u32 as *mut c_void,
            &mut size,
        )
    };
    rc == 0 && data != 0
}

fn load_cfg() -> (OsdCfg, Value) {
    // 70ms 轮询与键盘钩子都会读配置：400ms TTL 缓存，避免高频全量配置序列化
    let cfg_json = {
        static CACHE: Mutex<Option<(std::time::Instant, Value)>> = Mutex::new(None);
        let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let fresh = g
            .as_ref()
            .filter(|(t, _)| t.elapsed() < std::time::Duration::from_millis(400))
            .map(|(_, v)| v.clone());
        if let Some(v) = fresh {
            v
        } else {
            let v = host::config_json();
            *g = Some((std::time::Instant::now(), v.clone()));
            v
        }
    };
    let d = OsdCfg::default();
    let mut c = OsdCfg {
        enabled: cfg_bool(&cfg_json, "Osd.Enabled", d.enabled),
        show_volume: cfg_bool(&cfg_json, "Osd.ShowVolume", d.show_volume),
        show_lock: cfg_bool(&cfg_json, "Osd.ShowLockKeys", d.show_lock),
        show_kbd: cfg_bool(&cfg_json, "Osd.ShowKeyboardBacklight", d.show_kbd),
        show_perf: cfg_bool(&cfg_json, "Osd.ShowPerformanceMode", d.show_perf),
        show_perf_tel: cfg_bool(&cfg_json, "Osd.ShowPerfTelemetry", d.show_perf_tel),
        show_ec_temps: cfg_bool(&cfg_json, "Osd.ShowEcTemps", false),
        show_fn: cfg_bool(&cfg_json, "Osd.ShowFnLock", d.show_fn),
        show_touchpad: cfg_bool(&cfg_json, "Osd.ShowTouchpad", d.show_touchpad),
        show_media: cfg_bool(&cfg_json, "Osd.ShowMedia", d.show_media),
        suppress_native_volume: cfg_bool(&cfg_json, "Osd.SuppressNativeVolumeOsd", d.suppress_native_volume),
        poll_ms: cfg_i32(&cfg_json, "Osd.PollIntervalMs", 1000).clamp(500, 5000) as u64,
        anim_ms: cfg_i32(&cfg_json, "Osd.AnimationMs", 480).clamp(200, 5000) as u64,
        duration_ms: cfg_i32(&cfg_json, "Osd.DurationMs", 2000).clamp(500, 5000) as u64,
        position: get_path(&cfg_json, "Osd.Position").and_then(Value::as_str).unwrap_or("TopCenter").to_string(),
        custom_x: cfg_i32(&cfg_json, "Osd.CustomX", 50).clamp(0, 100),
        custom_y: cfg_i32(&cfg_json, "Osd.CustomY", 8).clamp(0, 100),
        opacity: (cfg_i32(&cfg_json, "Osd.Opacity", 90).clamp(30, 100) as f32) / 100.0,
        scale: (cfg_i32(&cfg_json, "Osd.Scale", 150).clamp(100, 200) as f32) / 100.0,
        light: match get_path(&cfg_json, "App.Theme").and_then(Value::as_str) {
            Some("light") => true,
            Some("dark") => false,
            _ => system_prefers_light(),
        },
    };
    if !c.scale.is_finite() || c.scale < 1.0 {
        c.scale = 1.5;
    }
    (c, cfg_json)
}

// ─────────────────────────────────────────── OSD 任务与状态

#[derive(Clone)]
struct Job {
    kind: &'static str,
    glyph: &'static str,
    image: Option<&'static str>,
    accent: u32,
    title: String,
    subtitle: String,
    bar: Option<f32>,
    level: Option<i32>,
    playing: bool,
}

static STATE: OnceLock<jiaolongd::State> = OnceLock::new();
static OSD_HWND: AtomicIsize = AtomicIsize::new(0);
static DETECT_NOW: AtomicBool = AtomicBool::new(false);
/// 键盘钩子是否接管音量键（enabled && suppress_native_volume）：由 OSD 轮询线程刷新，
/// 钩子回调只读原子量，绝不在系统级 LL 钩子内做配置 RPC / Value 克隆。
static HOOK_TAKEOVER: AtomicBool = AtomicBool::new(false);
static JOBS: Mutex<VecDeque<Job>> = Mutex::new(VecDeque::new());

static OSD_ACTIVE: Mutex<Option<Active>> = Mutex::new(None);
static BASE: Mutex<Baselines> = Mutex::new(Baselines::const_new());
static DRAG_VOLUME: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    Enter,
    Hold,
    Exit,
}

struct Active {
    job: Job,
    cfg: OsdCfg,
    start: Instant,
    phase: Phase,
    phase_start: Instant,
    win_w: i32,
    win_h: i32,
    pill_w: f32,
    pill_h: f32,
}

const WM_APP_SHOW: u32 = 0x8001;
const WM_APP_REFRESH: u32 = 0x8003;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDBLCLK: u32 = 0x0203;
const GWL_EXSTYLE: i32 = -20;
const TIMER_ANIM: usize = 1;
const TIMER_HIDE: usize = 2;
const TIMER_ANIM_MS: u32 = 16;

const SW_HIDE: i32 = 0;
const SW_SHOWNOACTIVATE: i32 = 4;
const HWND_TOPMOST: isize = -1;
const SWP_NOACTIVATE: u32 = 0x0010;
const SWP_SHOWWINDOW: u32 = 0x0040;
const ULW_ALPHA: u32 = 2;
const SPI_GETWORKAREA: u32 = 0x0030;
const WS_POPUP: u32 = 0x8000_0000;
const WS_EX_LAYERED: u32 = 0x0008_0000;
const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
const WS_EX_TOPMOST: u32 = 0x0000_0008;
const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
const WH_KEYBOARD_LL: i32 = 13;
const WM_KEYDOWN: usize = 0x0100;
const WM_SYSKEYDOWN: usize = 0x0104;
const WM_TIMER: u32 = 0x0113;
const WM_POWERBROADCAST: u32 = 0x0218;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;
const PBT_APMRESUMESUSPEND: usize = 0x0007;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn post_job(job: Job) {
    {
        let mut q = JOBS.lock().unwrap_or_else(|e| e.into_inner());
        q.clear();
        q.push_back(job);
    }
    let h = OSD_HWND.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            PostMessageW(h, WM_APP_SHOW, 0, 0);
        }
    }
}

fn run_osd_thread() {
    let mut token: usize = 0;
    let input = GdiplusStartupInput {
        gdiplus_version: 1,
        debug_event_callback: std::ptr::null_mut(),
        suppress_background_thread: 0,
        suppress_external_codecs: 0,
    };
    unsafe {
        GdiplusStartup(&mut token, &input, std::ptr::null_mut());
    }
    let cls = wide("JLC_OSD_OVERLAY");
    let title = wide("JiaoLong OSD");
    let hinst = unsafe { GetModuleHandleW(std::ptr::null()) };
    let wc = WNDCLASSEXW {
        cb_size: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfn_wnd_proc: Some(osd_wnd_proc),
        cb_cls_extra: 0,
        cb_wnd_extra: 0,
        h_instance: hinst,
        h_icon: 0,
        h_cursor: 0,
        hbr_background: 0,
        lpsz_menu_name: std::ptr::null(),
        lpsz_class_name: cls.as_ptr(),
        h_icon_sm: 0,
    };
    unsafe {
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            cls.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            10,
            10,
            0,
            0,
            hinst,
            std::ptr::null_mut(),
        );
        if hwnd == 0 {
            return;
        }
        OSD_HWND.store(hwnd, Ordering::Relaxed);
        // 安装低级键盘钩子（消息循环在本线程）
        SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), hinst, 0);
        if !JOBS.lock().unwrap().is_empty() {
            PostMessageW(hwnd, WM_APP_SHOW, 0, 0);
        }
        let mut msg = MsgBuf([0u8; 96]);
        while GetMessageW(&mut msg as *mut MsgBuf as *mut c_void, 0, 0, 0) > 0 {
            TranslateMessage(&msg as *const MsgBuf as *const c_void);
            DispatchMessageW(&msg as *const MsgBuf as *const c_void);
        }
    }
}

// ─────────────────────────────────────────── 展示入口（由钩子/轮询/预览调用）

fn accent_volume() -> u32 {
    0x3B82F6
}
fn accent_lock() -> u32 {
    0xFF7D00
}
fn accent_kbd() -> u32 {
    0x8A2BE2
}
fn accent_fn() -> u32 {
    0x6366F1
}
fn accent_touchpad() -> u32 {
    0xF472B6
}
fn accent_media() -> u32 {
    0x22D3EE
}
fn accent_perf() -> u32 {
    0xF43F5E
}
fn accent_balance() -> u32 {
    0x3B82F6
}
fn accent_quiet() -> u32 {
    0x34D399
}
fn accent_alert() -> u32 {
    0xEF4444
}

fn volume_job() -> Job {
    let (vol, muted) = jlc_hw::osd::volume_state().unwrap_or((0, false));
    let v = vol.clamp(0, 100) as f32 / 100.0;
    Job {
        kind: "volume",
        glyph: if muted { "\u{E74F}" } else { "\u{E767}" },
        image: None,
        accent: accent_volume(),
        title: "音量".into(),
        subtitle: if muted { "已静音".into() } else { format!("{}%", vol.clamp(0, 100)) },
        bar: Some(v),
        level: None,
        playing: false,
    }
}

fn show_volume(force: bool) {
    let (cfg, _) = load_cfg();
    if !force && (!cfg.enabled || !cfg.show_volume) {
        return;
    }
    post_job(volume_job());
}

/// 音量变化时若 OSD 正驻留则原地快刷，不重播入场动画（连续按键/拖动更自然）
fn update_volume_live() {
    let (cfg, _) = load_cfg();
    if !cfg.enabled || !cfg.show_volume {
        return;
    }
    let job = volume_job();
    let mut g = OSD_ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(a) = g.as_mut() {
        if a.job.kind == "volume" && a.phase != Phase::Exit {
            a.job = job;
            drop(g);
            if let Some(h) = hwnd_value() {
                unsafe {
                    PostMessageW(h, WM_APP_REFRESH, 0, 0);
                }
            }
            return;
        }
    }
    drop(g);
    post_job(job);
}

fn hwnd_value() -> Option<isize> {
    let h = OSD_HWND.load(Ordering::Relaxed);
    if h != 0 { Some(h) } else { None }
}

pub fn notify_perf(mode: i32) {
    {
        let mut b = BASE.lock().unwrap_or_else(|e| e.into_inner());
        b.perf = Some(mode);
    }
    // OSD 性能遥测可能触发同步硬件快照（缓存过期时数百 ms~秒级）：放后台线程，绝不在 UI 线程等待
    std::thread::spawn(move || show_perf_mode(mode, false));
}

pub fn notify_keyboard(level: i32) {
    {
        let mut b = BASE.lock().unwrap_or_else(|e| e.into_inner());
        b.brightness = Some(level);
    }
    let (cfg, _) = load_cfg();
    if !cfg.enabled || !cfg.show_kbd {
        return;
    }
    let lv = level.clamp(0, 3);
    let job = Job {
        kind: "keyboard",
        glyph: "\u{E765}",
        image: None,
        accent: accent_kbd(),
        title: "键盘背光".into(),
        subtitle: format!("档位 {} / 3", lv),
        bar: None,
        level: Some(lv),
        playing: false,
    };
    let mut g = OSD_ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(a) = g.as_mut() {
        if a.job.kind == "keyboard" && a.phase != Phase::Exit {
            a.job = job;
            drop(g);
            if let Some(h) = hwnd_value() {
                unsafe {
                    PostMessageW(h, WM_APP_REFRESH, 0, 0);
                }
            }
            return;
        }
    }
    drop(g);
    post_job(job);
}

fn show_lock_caps(on: bool, force: bool) {
    let (cfg, _) = load_cfg();
    if !force && (!cfg.enabled || !cfg.show_lock) {
        return;
    }
    post_job(Job {
        kind: "lock",
        glyph: "",
        image: Some(if on { "osd_caps_on" } else { "osd_caps_off" }),
        accent: accent_lock(),
        title: "大写锁定".into(),
        subtitle: if on { "已开启".into() } else { "已关闭".into() },
        bar: None,
        level: None,
        playing: false,
    });
}

fn show_lock_simple(title: &str, on: bool, accent: u32, img_on: &'static str, img_off: &'static str, sub_on: &str, sub_off: &str) {
    post_job(Job {
        kind: "lock",
        glyph: "",
        image: Some(if on { img_on } else { img_off }),
        accent,
        title: title.to_string(),
        subtitle: if on { sub_on.into() } else { sub_off.into() },
        bar: None,
        level: None,
        playing: false,
    });
}

fn show_keyboard(level: i32, force: bool) {
    let (cfg, _) = load_cfg();
    if !force && (!cfg.enabled || !cfg.show_kbd) {
        return;
    }
    let lv = level.clamp(0, 3);
    post_job(Job {
        kind: "keyboard",
        glyph: "\u{E765}",
        image: None,
        accent: accent_kbd(),
        title: "键盘背光".into(),
        subtitle: format!("档位 {} / 3", lv),
        bar: None,
        level: Some(lv),
        playing: false,
    });
}

fn perf_name(mode: i32) -> &'static str {
    match mode {
        1 => "性能模式",
        0 => "均衡模式",
        2 => "安静模式",
        _ => "未知模式",
    }
}

fn perf_visual(mode: i32) -> (&'static str, u32) {
    match mode {
        1 => ("\u{E945}", accent_perf()),
        0 => ("\u{E9D9}", accent_balance()),
        2 => ("\u{E706}", accent_quiet()),
        _ => ("\u{E945}", accent_quiet()),
    }
}

fn perf_telemetry(show_ec: bool) -> Option<String> {
    let snap = host::call_data("Sensor.GetSnapshot", serde_json::json!({}))?;
    let mut parts: Vec<String> = Vec::new();
    let ct = get_path(&snap, "Cpu.Temperature").and_then(Value::as_i64).unwrap_or(-1);
    if ct > 0 && ct < 150 {
        parts.push(format!("CPU {}°C", ct));
    }
    let gt = get_path(&snap, "Gpu.Temperature").and_then(Value::as_f64).unwrap_or(0.0);
    if gt > 0.0 && gt < 150.0 {
        parts.push(format!("GPU {:.0}°C", gt));
    }
    let cf = get_path(&snap, "Fans.CpuRpm").and_then(Value::as_i64).unwrap_or(0);
    let gf = get_path(&snap, "Fans.GpuRpm").and_then(Value::as_i64).unwrap_or(0);
    match (cf > 0, gf > 0) {
        (true, true) => parts.push(format!("风扇 {}/{}RPM", cf, gf)),
        (true, false) => parts.push(format!("风扇 {}RPM", cf)),
        (false, true) => parts.push(format!("风扇 {}RPM", gf)),
        _ => {}
    }
    if show_ec {
        let ec = |path: &str| {
            get_path(&snap, path)
                .and_then(Value::as_i64)
                .filter(|v| *v > 0 && *v < 150)
        };
        let e2 = ec("Cpu.EcTsr2");
        let e3 = ec("Cpu.EcTsr3");
        let e4 = ec("Cpu.EcTsr4");
        let e5 = ec("Cpu.EcTsr5");
        if e2.is_some() || e3.is_some() || e4.is_some() || e5.is_some() {
            let fmt = |v: Option<i64>| match v {
                Some(x) => x.to_string(),
                None => "—".to_string(),
            };
            parts.push(format!("EC {}/{}/{}/{}°C", fmt(e2), fmt(e3), fmt(e4), fmt(e5)));
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" · "))
    }
}

fn show_perf_mode(mode: i32, force: bool) {
    let (cfg, _) = load_cfg();
    if mode > 2 {
        return;
    }
    if !force && (!cfg.enabled || !cfg.show_perf) {
        return;
    }
    let (glyph, accent) = perf_visual(mode);
    let name = perf_name(mode);
    let mut subtitle = name.to_string();
    let title = "性能模式".to_string();
    if cfg.show_perf_tel {
        if let Some(t) = perf_telemetry(cfg.show_ec_temps) {
            subtitle = format!("{} · {}", name, t);
        }
    }
    post_job(Job {
        kind: "perf",
        glyph,
        image: None,
        accent,
        title,
        subtitle,
        bar: None,
        level: None,
        playing: false,
    });
}

fn show_media_job(title: &str, subtitle: &str, playing: bool) {
    post_job(Job {
        kind: "media",
        glyph: "\u{E8D6}",
        image: None,
        accent: accent_media(),
        title: title.to_string(),
        subtitle: subtitle.to_string(),
        bar: None,
        level: None,
        playing,
    });
}

fn show_temp(title: &str, subtitle: &str) {
    let (cfg, _) = load_cfg();
    if !cfg.enabled {
        return;
    }
    post_job(Job {
        kind: "temp",
        glyph: "\u{E7BA}",
        image: None,
        accent: accent_alert(),
        title: title.to_string(),
        subtitle: subtitle.to_string(),
        bar: None,
        level: None,
        playing: false,
    });
}

fn media_state() -> Option<(String, String, bool)> {
    use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager;
    use windows::Media::Control::GlobalSystemMediaTransportControlsSessionPlaybackStatus as St;
    let mgr = GlobalSystemMediaTransportControlsSessionManager::RequestAsync().ok()?.join().ok()?;
    let sess = mgr.GetCurrentSession().ok()?;
    let info = sess.GetPlaybackInfo().ok()?;
    let status = info.PlaybackStatus().ok()?;
    let playing = status == St::Playing;
    let props = sess.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
    let title = props.Title().map(|h| h.to_string_lossy()).unwrap_or_default();
    let artist = props.Artist().map(|h| h.to_string_lossy()).unwrap_or_default();
    if title.trim().is_empty() {
        return None;
    }
    Some((title.trim().to_string(), if artist.trim().is_empty() { "正在播放".into() } else { artist.trim().to_string() }, playing))
}

static LAST_MEDIA_KEY: Mutex<String> = Mutex::new(String::new());
static MEDIA_POLL_LAST: Mutex<Option<Instant>> = Mutex::new(None);

/// 检查 SMTC 媒体会话并在曲目变化/开始播放时弹 OSD（force 用于预览）
fn check_media(force: bool) {
    let (cfg, _) = load_cfg();
    if !force && (!cfg.enabled || !cfg.show_media) {
        return;
    }
    match media_state() {
        Some((title, artist, playing)) => {
            let key = format!("{}|{}", title, artist);
            let mut last = LAST_MEDIA_KEY.lock().unwrap_or_else(|e| e.into_inner());
            if force || (playing && *last != key) {
                *last = key;
                drop(last);
                show_media_job(&title, &artist, playing);
            }
        }
        None => {
            if force {
                show_media_job("示例曲目", "媒体播放提示 (当前无播放会话)", false);
            }
        }
    }
}

// ─────────────────────────────────────────── 轮询检测（锁键 / 键盘背光 / 性能模式）

struct Baselines {
    caps: Option<bool>,
    num: Option<bool>,
    scroll: Option<bool>,
    fn_lock: Option<bool>,
    touchpad: Option<bool>,
    brightness: Option<i32>,
    perf: Option<i32>,
}

impl Baselines {
    const fn const_new() -> Self {
        Self {
            caps: None,
            num: None,
            scroll: None,
            fn_lock: None,
            touchpad: None,
            brightness: None,
            perf: None,
        }
    }
    fn new() -> Self {
        Self {
            caps: None,
            num: None,
            scroll: None,
            fn_lock: None,
            touchpad: None,
            brightness: None,
            perf: None,
        }
    }
}

fn detect_states(b: &mut Baselines, cfg: &OsdCfg) {
    // 三个键盘锁定键走 GetKeyState（与系统一致）
    let caps = unsafe { (GetKeyState(0x14) & 1) != 0 };
    let num = unsafe { (GetKeyState(0x90) & 1) != 0 };
    let scroll = unsafe { (GetKeyState(0x91) & 1) != 0 };
    let show = cfg.enabled;
    let check = |cur: bool, slot: &mut Option<bool>, show_flag: bool, run: &dyn Fn()| {
        match *slot {
            None => *slot = Some(cur),
            Some(prev) if prev != cur => {
                *slot = Some(cur);
                if show && show_flag {
                    run();
                }
            }
            _ => {}
        }
    };
    check(caps, &mut b.caps, cfg.show_lock, &|| show_lock_caps(caps, false));
    check(num, &mut b.num, cfg.show_lock, &|| {
        show_lock_simple("数字锁定", num, accent_lock(), "osd_lock_orange", "osd_unlock_orange", "已开启", "已关闭");
    });
    check(scroll, &mut b.scroll, cfg.show_lock, &|| {
        show_lock_simple("滚动锁定", scroll, accent_lock(), "osd_lock_orange", "osd_unlock_orange", "已开启", "已关闭");
    });

    // EC 侧状态（Fn 锁 / 触摸板锁）
    if let Ok(v) = serde_json::from_str::<Value>(&jiaolongd::rpc_json(STATE.get().unwrap(), "Osd.GetLockStates", &serde_json::json!({}))) {
        let data = v.get("Data").cloned().unwrap_or(Value::Null);
        let fn_on = data.get("FnLock").and_then(Value::as_bool);
        if let Some(cur) = fn_on {
            match b.fn_lock {
                None => b.fn_lock = Some(cur),
                Some(prev) if prev != cur => {
                    b.fn_lock = Some(cur);
                    if show && cfg.show_fn {
                        show_lock_simple("功能键锁定", cur, accent_fn(), "osd_lock_indigo", "osd_unlock_indigo", "已开启", "已关闭");
                    }
                }
                _ => {}
            }
        }
        let tp = data.get("TouchpadLock").and_then(Value::as_bool);
        if let Some(cur) = tp {
            match b.touchpad {
                None => b.touchpad = Some(cur),
                Some(prev) if prev != cur => {
                    b.touchpad = Some(cur);
                    if show && cfg.show_touchpad {
                        show_lock_simple("触摸板", cur, accent_touchpad(), "osd_touchpad", "osd_touchpad", "已锁定", "已解锁");
                    }
                }
                _ => {}
            }
        }
    }

    // 键盘背光档位 0..3
    if let Ok(level) = jlc_hw::firmware::get_rgb_brightness() {
        if level <= 3 {
            let cur = level as i32;
            match b.brightness {
                None => b.brightness = Some(cur),
                Some(prev) if prev != cur => {
                    b.brightness = Some(cur);
                    if show && cfg.show_kbd {
                        show_keyboard(cur, false);
                    }
                }
                _ => {}
            }
        }
    }

    // 性能模式 0=均衡 1=性能 2=安静
    if let Ok(mode) = jlc_hw::firmware::get_system_per_mode() {
        if mode <= 2 {
            let cur = mode as i32;
            match b.perf {
                None => b.perf = Some(cur),
                Some(prev) if prev != cur => {
                    b.perf = Some(cur);
                    if show && cfg.show_perf {
                        show_perf_mode(cur, false);
                    }
                }
                _ => {}
            }
        }
    }
}

fn request_detect_soon() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(120));
        DETECT_NOW.store(true, Ordering::Relaxed);
    });
}

fn poll_loop() {
    let mut last_poll = Instant::now() - Duration::from_secs(10);
    let mut last_media = Instant::now() - Duration::from_secs(10);
    // 初始化基线：静默，不弹启动 OSD
    {
        let (cfg, _) = load_cfg();
        HOOK_TAKEOVER.store(cfg.enabled && cfg.suppress_native_volume, Ordering::Relaxed);
        let mut b = BASE.lock().unwrap_or_else(|e| e.into_inner());
        detect_states(&mut b, &cfg);
    }
    loop {
        std::thread::sleep(Duration::from_millis(70));
        let (cfg, _) = load_cfg();
        HOOK_TAKEOVER.store(cfg.enabled && cfg.suppress_native_volume, Ordering::Relaxed);
        let now = Instant::now();
        let force = DETECT_NOW.swap(false, Ordering::Relaxed);
        if force || now.duration_since(last_poll) >= Duration::from_millis(cfg.poll_ms.max(200)) {
            last_poll = now;
            let mut b = BASE.lock().unwrap_or_else(|e| e.into_inner());
            detect_states(&mut b, &cfg);
        }
        if now.duration_since(last_media) >= Duration::from_millis(1600) {
            last_media = now;
            check_media(false);
        }
    }
}

// ─────────────────────────────────────────── 键盘钩子

unsafe extern "system" fn keyboard_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 {
        let kb = &*(lp as *const KbdLlHookStruct);
        let vk = kb.vk_code;
        let down = wp == WM_KEYDOWN || wp == WM_SYSKEYDOWN;
        let takeover = HOOK_TAKEOVER.load(Ordering::Relaxed);
        let is_vol = vk == 0xAF || vk == 0xAE || vk == 0xAD;
        if is_vol && takeover {
            if down {
                match vk {
                    0xAD => {
                        let (_, muted) = jlc_hw::osd::volume_state().unwrap_or((50, false));
                        let _ = jlc_hw::osd::set_mute(!muted);
                    }
                    _ => {
                        let (vol, _) = jlc_hw::osd::volume_state().unwrap_or((50, false));
                        let step = 2;
                        let target = if vk == 0xAF { vol + step } else { vol - step };
                        let _ = jlc_hw::osd::set_volume(target.clamp(0, 100));
                    }
                }
            }
            return 1;
        }
        if down {
            match vk {
                0xAF | 0xAE | 0xAD => {
                    // 未接管：等待系统调整音量后读取真实值再弹 OSD
                    std::thread::spawn(|| {
                        std::thread::sleep(Duration::from_millis(90));
                        show_volume(false);
                    });
                }
                0x14 | 0x90 | 0x91 => {
                    // CapsLock / NumLock / ScrollLock：按键处理后统一由检测线程读取并弹窗
                    request_detect_soon();
                }
                0xB0 | 0xB1 | 0xB2 | 0xB3 => {
                    // 媒体键：调用 SMTC 查询后提示当前曲目
                    std::thread::spawn(|| {
                        std::thread::sleep(Duration::from_millis(180));
                        check_media(false);
                    });
                }
                _ => {}
            }
        }
    }
    CallNextHookEx(0, code, wp, lp)
}

// ─────────────────────────────────────────── 钩子注册入口

fn command_hook(kind: &str, value: i32) {
    match kind {
        "volume" => update_volume_live(),
        "preview:volume" => show_volume(true),
        "preview:lock" => {
            let caps = unsafe { (GetKeyState(0x14) & 1) != 0 };
            show_lock_caps(caps, true);
        }
        "preview:keyboard" | "keyboard" => show_keyboard(value, true),
        "preview:perf" | "perf" => {
            let mode = jlc_hw::firmware::get_system_per_mode().unwrap_or(1) as i32;
            show_perf_mode(mode, true);
        }
        "preview:media" | "media" => check_media(true),
        _ => {}
    }
}

fn hotkey_hook(code: u8, _name: &str) {
    // 5=键盘背光 6=触摸板 7=Fn 锁 9=大写 13=数字 14=滚动 15=性能模式
    if matches!(code, 5 | 6 | 7 | 9 | 13 | 14 | 15) {
        DETECT_NOW.store(true, Ordering::Relaxed);
    }
}

pub fn init(state: jiaolongd::State) {
    let _ = STATE.set(state);
    jlc_hw::osd::set_command_hook(command_hook);
    jlc_hw::osd::set_hotkey_hook(hotkey_hook);
    jiaolongd::set_alert_osd_hook(|title, subtitle| {
        show_temp(title, subtitle);
    });
    std::thread::Builder::new()
        .name("jlc-osd".into())
        .spawn(run_osd_thread)
        .ok();
    std::thread::Builder::new()
        .name("jlc-osd-poll".into())
        .spawn(poll_loop)
        .ok();
}

// ─────────────────────────────────────────── 窗口过程与动画

unsafe extern "system" fn osd_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_APP_SHOW => {
            let job = JOBS.lock().unwrap_or_else(|e| e.into_inner()).pop_back();
            if let Some(job) = job {
                start_job(hwnd, job);
            }
            0
        }
        WM_APP_REFRESH => {
            refresh_now(hwnd);
            0
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let x = (lp & 0xffff) as i16 as f32;
            let y = ((lp >> 16) & 0xffff) as i16 as f32;
            pointer_down(hwnd, x, y, msg == WM_LBUTTONDBLCLK);
            0
        }
        WM_MOUSEMOVE => {
            if DRAG_VOLUME.load(Ordering::Relaxed) {
                let x = (lp & 0xffff) as i16 as f32;
                pointer_drag_volume(x);
            }
            0
        }
        WM_LBUTTONUP => {
            DRAG_VOLUME.store(false, Ordering::Relaxed);
            0
        }
        WM_TIMER => {
            if wp == TIMER_ANIM {
                tick_anim(hwnd);
            } else if wp == TIMER_HIDE {
                KillTimer(hwnd, TIMER_HIDE);
                let mut guard = OSD_ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(a) = guard.as_mut() {
                    if a.phase == Phase::Hold {
                        a.phase = Phase::Exit;
                        a.phase_start = Instant::now();
                        SetTimer(hwnd, TIMER_ANIM, TIMER_ANIM_MS, None);
                    }
                }
            }
            0
        }
        WM_POWERBROADCAST => {
            if wp == PBT_APMRESUMEAUTOMATIC || wp == PBT_APMRESUMESUSPEND {
                host::request_self_start();
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn work_area() -> RECT {
    let mut r = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
    SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut RECT as *mut c_void, 0);
    r
}

unsafe fn start_job(hwnd: HWND, job: Job) {
    let (cfg, _) = load_cfg();
    if !cfg.enabled {
        return;
    }
    let s = cfg.scale;
    let pill_w = 336.0 * s;
    let pill_h = 40.0 * s;
    let margin = 20.0 * s;
    let win_w = (pill_w + margin * 2.0).ceil() as i32;
    let win_h = (pill_h + margin * 2.0).ceil() as i32;
    let work = work_area();
    let ww = (work.right - work.left) as f32;
    let wh = (work.bottom - work.top) as f32;
    let (pill_left, pill_top) = match cfg.position.as_str() {
        "BottomCenter" => (
            work.left as f32 + (ww - pill_w) / 2.0,
            work.bottom as f32 - 28.0 - pill_h,
        ),
        "Custom" => {
            let travel_w = (ww - pill_w).max(0.0);
            let travel_h = (wh - pill_h).max(0.0);
            (
                work.left as f32 + travel_w * cfg.custom_x as f32 / 100.0,
                work.top as f32 + travel_h * cfg.custom_y as f32 / 100.0,
            )
        }
        _ => (
            work.left as f32 + (ww - pill_w) / 2.0,
            work.top as f32 + 28.0,
        ),
    };
    let x = (pill_left - margin).round() as i32;
    let y = (pill_top - margin).round() as i32;
    SetWindowPos(hwnd, HWND_TOPMOST, x, y, win_w, win_h, SWP_NOACTIVATE);
    let interactive = matches!(job.kind, "volume" | "keyboard" | "media");
    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
    let new_ex = if interactive { ex & !WS_EX_TRANSPARENT } else { ex | WS_EX_TRANSPARENT };
    if new_ex != ex {
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex as isize);
    }
    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    {
        let mut guard = OSD_ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(Active {
            job,
            cfg,
            start: Instant::now(),
            phase: Phase::Enter,
            phase_start: Instant::now(),
            win_w,
            win_h,
            pill_w,
            pill_h,
        });
    }
    KillTimer(hwnd, TIMER_HIDE);
    SetTimer(hwnd, TIMER_ANIM, TIMER_ANIM_MS, None);
    tick_anim(hwnd);
}

fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}
fn ease_in_cubic(t: f32) -> f32 {
    t * t * t
}

unsafe fn tick_anim(hwnd: HWND) {
    let mut guard = OSD_ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(a) = guard.as_mut() else {
        KillTimer(hwnd, TIMER_ANIM);
        return;
    };
    let elapsed = a.phase_start.elapsed().as_millis() as f32;
    let anim = a.cfg.anim_ms.max(1) as f32;
    let p = (elapsed / anim).clamp(0.0, 1.0);
    let (anim_scale, alpha, yoff):
        (f32, f32, f32) = match a.phase {
        Phase::Enter => {
            let e = ease_out_cubic(p);
            (0.88 + 0.12 * e, e, (1.0 - e) * 8.0 * a.cfg.scale)
        }
        Phase::Hold => (1.0, 1.0, 0.0),
        Phase::Exit => {
            let e = ease_in_cubic(p);
            (1.0 - 0.05 * e, 1.0 - e, e * 4.0 * a.cfg.scale)
        }
    };
    render_frame(hwnd, a, anim_scale, alpha, yoff);
    if p >= 1.0 {
        match a.phase {
            Phase::Enter => {
                a.phase = Phase::Hold;
                a.phase_start = Instant::now();
                KillTimer(hwnd, TIMER_ANIM);
                SetTimer(hwnd, TIMER_HIDE, a.cfg.duration_ms as u32, None);
            }
            Phase::Exit => {
                KillTimer(hwnd, TIMER_ANIM);
                ShowWindow(hwnd, SW_HIDE);
                *guard = None;
            }
            Phase::Hold => {}
        }
    }
}

// ─────────────────────────────────────────── GDI+ 绘制

fn argb(a: f32, rgb: u32) -> u32 {
    let al = (a.clamp(0.0, 1.0) * 255.0).round() as u32;
    (al << 24) | (rgb & 0x00FF_FFFF)
}

struct Gfx {
    g: *mut c_void,
    bmp: *mut c_void,
    w: i32,
    h: i32,
}

impl Drop for Gfx {
    fn drop(&mut self) {
        unsafe {
            if !self.g.is_null() {
                GdipDeleteGraphics(self.g);
            }
            if !self.bmp.is_null() {
                GdipDisposeImage(self.bmp);
            }
        }
    }
}

impl Gfx {
    unsafe fn new(w: i32, h: i32, bits: *mut u8) -> Option<Self> {
        let mut bmp: *mut c_void = std::ptr::null_mut();
        if GdipCreateBitmapFromScan0(w, h, w * 4, 0x000E200B, bits, &mut bmp) != 0 || bmp.is_null() {
            return None;
        }
        let mut g: *mut c_void = std::ptr::null_mut();
        if GdipGetImageGraphicsContext(bmp, &mut g) != 0 || g.is_null() {
            GdipDisposeImage(bmp);
            return None;
        }
        GdipGraphicsClear(g, 0);
        GdipSetSmoothingMode(g, 4);
        GdipSetTextRenderingHint(g, 3);
        GdipSetPixelOffsetMode(g, 4);
        Some(Self { g, bmp, w, h })
    }

    unsafe fn fill_round(&self, x: f32, y: f32, w: f32, h: f32, r: f32, color: u32) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
        let mut path: *mut c_void = std::ptr::null_mut();
        if GdipCreatePath(0, &mut path) != 0 || path.is_null() {
            return;
        }
        if r <= 0.01 {
            let mut brush: *mut c_void = std::ptr::null_mut();
            if GdipCreateSolidFill(color, &mut brush) == 0 {
                GdipFillRectangle(self.g, brush, x, y, w, h);
                GdipDeleteBrush(brush);
            }
        } else {
            let d = r * 2.0;
            GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
            GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
            GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
            GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
            GdipClosePathFigure(path);
            let mut brush: *mut c_void = std::ptr::null_mut();
            if GdipCreateSolidFill(color, &mut brush) == 0 {
                GdipFillPath(self.g, brush, path);
                GdipDeleteBrush(brush);
            }
        }
        GdipDeletePath(path);
    }

    unsafe fn stroke_round(&self, x: f32, y: f32, w: f32, h: f32, r: f32, color: u32, width: f32) {
        let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
        let mut path: *mut c_void = std::ptr::null_mut();
        if GdipCreatePath(0, &mut path) != 0 || path.is_null() {
            return;
        }
        if r <= 0.01 {
            let mut pen: *mut c_void = std::ptr::null_mut();
            if GdipCreatePen1(color, width, 2, &mut pen) == 0 {
                GdipDrawPath(self.g, pen, path);
                GdipDeletePen(pen);
            }
        } else {
            let d = r * 2.0;
            GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
            GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
            GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
            GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
            GdipClosePathFigure(path);
            let mut pen: *mut c_void = std::ptr::null_mut();
            if GdipCreatePen1(color, width, 2, &mut pen) == 0 {
                GdipDrawPath(self.g, pen, path);
                GdipDeletePen(pen);
            }
        }
        GdipDeletePath(path);
    }

    unsafe fn fill_circle(&self, cx: f32, cy: f32, r: f32, color: u32) {
        let mut brush: *mut c_void = std::ptr::null_mut();
        if GdipCreateSolidFill(color, &mut brush) == 0 {
            GdipFillEllipse(self.g, brush, cx - r, cy - r, r * 2.0, r * 2.0);
            GdipDeleteBrush(brush);
        }
    }

    unsafe fn make_font(&self, family: &str, size: f32, bold: bool) -> Option<(*mut c_void, *mut c_void)> {
        let fam_w = wide(family);
        let mut fam: *mut c_void = std::ptr::null_mut();
        if GdipCreateFontFamilyFromName(fam_w.as_ptr(), std::ptr::null_mut(), &mut fam) != 0 || fam.is_null() {
            return None;
        }
        let mut font: *mut c_void = std::ptr::null_mut();
        if GdipCreateFont(fam, size, if bold { 1 } else { 0 }, 2, &mut font) != 0 || font.is_null() {
            GdipDeleteFontFamily(fam);
            return None;
        }
        Some((fam, font))
    }

    unsafe fn measure(&self, text: &str, font: *mut c_void) -> f32 {
        let mut fmt: *mut c_void = std::ptr::null_mut();
        if GdipCreateStringFormat(0x1000, 0, &mut fmt) != 0 || fmt.is_null() {
            return 0.0;
        }
        GdipSetStringFormatTrimming(fmt, 1);
        let w: Vec<u16> = text.encode_utf16().collect();
        let layout = GpRectF { x: 0.0, y: 0.0, width: 10000.0, height: 1000.0 };
        let mut bound = GpRectF { x: 0.0, y: 0.0, width: 0.0, height: 0.0 };
        GdipMeasureString(self.g, w.as_ptr(), w.len() as i32, font, &layout, fmt, &mut bound, std::ptr::null_mut(), std::ptr::null_mut());
        GdipDeleteStringFormat(fmt);
        bound.width
    }

    /// 单行文本（纵向居中、可选水平对齐 0=左 1=中 2=右），自动省略裁剪
    unsafe fn text(&self, text: &str, family: &str, size: f32, bold: bool, color: u32, x: f32, y: f32, w: f32, h: f32, align: i32) {
        if text.is_empty() || w <= 0.0 {
            return;
        }
        let Some((fam, font)) = self.make_font(family, size, bold) else {
            return;
        };
        let mut shown = text.to_string();
        let max_w = w;
        if self.measure(&shown, font) > max_w {
            let chars: Vec<char> = shown.chars().collect();
            for n in (1..chars.len()).rev() {
                let mut cand: String = chars[..n].iter().collect();
                cand.push('…');
                if self.measure(&cand, font) <= max_w {
                    shown = cand;
                    break;
                }
            }
        }
        let mut fmt: *mut c_void = std::ptr::null_mut();
        if GdipCreateStringFormat(0x1000, 0, &mut fmt) != 0 || fmt.is_null() {
            GdipDeleteFont(font);
            GdipDeleteFontFamily(fam);
            return;
        }
        GdipSetStringFormatAlign(fmt, align);
        GdipSetStringFormatLineAlign(fmt, 1);
        GdipSetStringFormatTrimming(fmt, 1);
        let mut brush: *mut c_void = std::ptr::null_mut();
        if GdipCreateSolidFill(color, &mut brush) == 0 {
            let wu: Vec<u16> = shown.encode_utf16().collect();
            let rect = GpRectF { x, y, width: w, height: h };
            GdipDrawString(self.g, wu.as_ptr(), wu.len() as i32, font, &rect, fmt, brush);
            GdipDeleteBrush(brush);
        }
        GdipDeleteStringFormat(fmt);
        GdipDeleteFont(font);
        GdipDeleteFontFamily(fam);
    }

    unsafe fn image(&self, key: &str, cx: f32, cy: f32, size: f32) {
        let Some(bytes) = osd_asset(key) else {
            return;
        };
        let mut bmp: *mut c_void = std::ptr::null_mut();
        const SZ: i32 = 48;
        if GdipCreateBitmapFromScan0(SZ, SZ, SZ * 4, 0x0026200A, bytes.as_ptr() as *mut u8, &mut bmp) != 0 || bmp.is_null() {
            return;
        }
        let x = (cx - size / 2.0).round() as i32;
        let y = (cy - size / 2.0).round() as i32;
        GdipDrawImageRectI(self.g, bmp, x, y, size.round() as i32, size.round() as i32);
        GdipDisposeImage(bmp);
    }
}

fn osd_asset(key: &str) -> Option<&'static [u8]> {
    static TABLE: &[(&str, &[u8])] = &[
        ("osd_caps_on", include_bytes!("../assets/osd_caps_on.rgba")),
        ("osd_caps_off", include_bytes!("../assets/osd_caps_off.rgba")),
        ("osd_lock_orange", include_bytes!("../assets/osd_lock_orange.rgba")),
        ("osd_unlock_orange", include_bytes!("../assets/osd_unlock_orange.rgba")),
        ("osd_lock_indigo", include_bytes!("../assets/osd_lock_indigo.rgba")),
        ("osd_unlock_indigo", include_bytes!("../assets/osd_unlock_indigo.rgba")),
        ("osd_touchpad", include_bytes!("../assets/osd_touchpad.rgba")),
    ];
    TABLE.iter().find(|(k, _)| *k == key).map(|(_, b)| *b)
}


// ─────────────────────────────────────────── 交互（拖动音量 / 静音 / 键盘档位 / 媒体按钮）

fn refresh_now(hwnd: HWND) {
    unsafe {
        let guard = OSD_ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(a) = guard.as_ref() else { return };
        if a.phase == Phase::Exit {
            return;
        }
        render_frame(hwnd, a, 1.0, 1.0, 0.0);
        KillTimer(hwnd, TIMER_HIDE);
        SetTimer(hwnd, TIMER_HIDE, a.cfg.duration_ms as u32, None);
    }
}

fn volume_layout(a: &Active) -> (f32, f32, f32, f32, f32) {
    // 返回 (pill_x, pill_y, pill_w, pill_h, panel_x)（Hold 状态 scale=1）
    let s = a.cfg.scale;
    let pill_w = a.pill_w;
    let pill_h = a.pill_h;
    let ox = (a.win_w as f32 - pill_w) / 2.0;
    let oy = (a.win_h as f32 - pill_h) / 2.0;
    let pad = 14.0 * s;
    let right_w = (84.0 + 6.0 + 22.0) * s;
    let panel_x = ox + pill_w - pad - right_w;
    (ox, oy, pill_w, pill_h, panel_x)
}

fn pointer_down(hwnd: HWND, x: f32, y: f32, _dbl: bool) {
    enum Act {
        None,
        DragVol(f32),
        Mute,
        Bright(i32),
        MediaKey(u8),
    }
    let action = {
        let guard = OSD_ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(a) = guard.as_ref() else { return };
        if a.phase == Phase::Exit {
            return;
        }
        let s = a.cfg.scale;
        let (_ox, oy, _pw, ph, panel_x) = volume_layout(a);
        let cy = oy + ph / 2.0;
        if (y - cy).abs() > 14.0 * s {
            Act::None
        } else {
            match a.job.kind {
                "volume" => {
                    let bar_x = panel_x;
                    let bar_w = 84.0 * s;
                    let mute_x = bar_x + bar_w + 6.0 * s;
                    if x >= bar_x - 4.0 * s && x <= bar_x + bar_w + 4.0 * s {
                        let pct = ((x - bar_x) / bar_w).clamp(0.0, 1.0);
                        Act::DragVol(pct * 100.0)
                    } else if x >= mute_x && x <= mute_x + 24.0 * s {
                        Act::Mute
                    } else {
                        Act::None
                    }
                }
                "keyboard" => {
                    let seg_w = 18.0 * s;
                    let step = 21.0 * s;
                    let mut act = Act::None;
                    for i in 0..4 {
                        let sx = panel_x + i as f32 * step;
                        if x >= sx && x <= sx + seg_w {
                            act = Act::Bright(i);
                        }
                    }
                    act
                }
                "media" => {
                    let btn = 22.0 * s;
                    let step = 25.0 * s;
                    let mut act = Act::None;
                    for i in 0..3 {
                        let bx = panel_x + i as f32 * step;
                        if x >= bx && x <= bx + btn {
                            act = Act::MediaKey(match i {
                                0 => 0xB1, // 上一曲
                                1 => 0xB3, // 播放/暂停
                                _ => 0xB0, // 下一曲
                            });
                        }
                    }
                    act
                }
                _ => Act::None,
            }
        }
    };
    match action {
        Act::None => {}
        Act::DragVol(pct) => {
            DRAG_VOLUME.store(true, Ordering::Relaxed);
            let _ = jlc_hw::osd::set_volume(pct.round() as i32);
            // set_volume 触发命令回调原地刷新；兜底刷新
            unsafe {
                PostMessageW(hwnd, WM_APP_REFRESH, 0, 0);
            }
        }
        Act::Mute => {
            let (_, muted) = jlc_hw::osd::volume_state().unwrap_or((50, false));
            let _ = jlc_hw::osd::set_mute(!muted);
            unsafe {
                PostMessageW(hwnd, WM_APP_REFRESH, 0, 0);
            }
        }
        Act::Bright(lv) => {
            let _ = jlc_hw::firmware::set_rgb_brightness(lv as u8);
            {
                let mut b = BASE.lock().unwrap_or_else(|e| e.into_inner());
                b.brightness = Some(lv);
            }
            let job = Job {
                kind: "keyboard",
                glyph: "\u{E765}",
                image: None,
                accent: accent_kbd(),
                title: "键盘背光".into(),
                subtitle: format!("档位 {} / 3", lv),
                bar: None,
                level: Some(lv),
                playing: false,
            };
            {
                let mut g = OSD_ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(a) = g.as_mut() {
                    a.job = job;
                }
            }
            unsafe {
                PostMessageW(hwnd, WM_APP_REFRESH, 0, 0);
            }
        }
        Act::MediaKey(vk) => {
            unsafe {
                keybd_event(vk, 0, 0, 0);
                keybd_event(vk, 0, 2, 0);
            }
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(220));
                if let Some((title, artist, playing)) = media_state() {
                    let mut g = OSD_ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(a) = g.as_mut() {
                        if a.job.kind == "media" {
                            a.job.title = title;
                            a.job.subtitle = artist;
                            a.job.playing = playing;
                        }
                    }
                    if let Some(h) = hwnd_value() {
                        unsafe {
                            PostMessageW(h, WM_APP_REFRESH, 0, 0);
                        }
                    }
                }
            });
        }
    }
}

fn pointer_drag_volume(x: f32) {
    let pct = {
        let guard = OSD_ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(a) = guard.as_ref() else { return };
        if a.job.kind != "volume" || a.phase == Phase::Exit {
            return;
        }
        let s = a.cfg.scale;
        let (_, _, _, _, panel_x) = volume_layout(a);
        let bar_w = 84.0 * s;
        ((x - panel_x) / bar_w).clamp(0.0, 1.0)
    };
    let _ = jlc_hw::osd::set_volume((pct * 100.0).round() as i32);
}

unsafe fn render_frame(hwnd: HWND, a: &Active, anim_scale: f32, anim_alpha: f32, yoff: f32) {
    let screen_dc = GetDC(0);
    let mem_dc = CreateCompatibleDC(screen_dc);
    let bmi = BITMAPINFO {
        bmi_header: BITMAPINFOHEADER {
            bi_size: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            bi_width: a.win_w,
            bi_height: -a.win_h,
            bi_planes: 1,
            bi_bit_count: 32,
            bi_compression: 0,
            bi_size_image: 0,
            bi_x_pels_per_meter: 0,
            bi_y_pels_per_meter: 0,
            bi_clr_used: 0,
            bi_clr_important: 0,
        },
        bmi_colors: [0; 3],
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    let hbmp = CreateDIBSection(screen_dc, &bmi, 0, &mut bits, 0, 0);
    if hbmp == 0 || bits.is_null() {
        DeleteDC(mem_dc);
        ReleaseDC(0, screen_dc);
        return;
    }
    let old_bmp = SelectObject(mem_dc, hbmp);
    let cfg = &a.cfg;
    let job = &a.job;
    let s = cfg.scale * anim_scale;
    let alpha = cfg.opacity * anim_alpha;
    let light = cfg.light;
    let pill_w = a.pill_w * anim_scale;
    let pill_h = a.pill_h * anim_scale;
    let ox = (a.win_w as f32 - pill_w) / 2.0;
    let oy = (a.win_h as f32 - pill_h) / 2.0 + yoff;

    if let Some(gfx) = Gfx::new(a.win_w, a.win_h, bits as *mut u8) {
        // 外层柔和光晕
        let glow = argb(if light { 0.10 * alpha } else { 0.16 * alpha }, job.accent);
        gfx.fill_round(ox - 3.0 * s, oy - 3.0 * s, pill_w + 6.0 * s, pill_h + 6.0 * s, pill_h / 2.0 + 3.0 * s, glow);
        let panel_color = if light {
            argb(alpha * 0.97, 0xF9FAFC)
        } else {
            argb(alpha * 0.95, 0x17171C)
        };
        gfx.fill_round(ox, oy, pill_w, pill_h, pill_h / 2.0, panel_color);
        let border_color = if light { argb(alpha * 0.85, 0x14000000) } else { argb(alpha * 0.85, 0x24FFFFFF) };
        gfx.stroke_round(ox + 0.5 * s, oy + 0.5 * s, pill_w - s, pill_h - s, pill_h / 2.0, border_color, (1.0 * s).max(1.0));

        let pad = 14.0 * s;
        let icon_box = 26.0 * s;
        let gap = 10.0 * s;
        let right_w: f32 = match job.kind {
            "volume" => (84.0 + 6.0 + 22.0) * s,
            "keyboard" => (4.0 * 18.0 + 3.0 * 3.0) * s,
            "media" => (3.0 * 22.0 + 2.0 * 3.0) * s,
            _ => 0.0,
        };
        let has_right = right_w > 0.0;
        let text_x = ox + pad + icon_box + gap;
        let text_w = (pill_w - pad * 2.0 - icon_box - gap - if has_right { 10.0 * s + right_w } else { 0.0 }).max(10.0);

        // 图标区
        let icx = ox + pad + icon_box / 2.0;
        let icy = oy + pill_h / 2.0;
        let glow_c = argb(alpha * 0.38, job.accent);
        gfx.fill_circle(icx, icy, icon_box * 0.56, glow_c);
        if let Some(img) = job.image {
            gfx.image(img, icx, icy, 20.0 * s);
        } else if !job.glyph.is_empty() {
            gfx.text(
                job.glyph,
                "Segoe MDL2 Assets",
                15.0 * s,
                false,
                argb(alpha, job.accent),
                icx - icon_box / 2.0,
                icy - icon_box / 2.0,
                icon_box,
                icon_box,
                1,
            );
        }

        // 标题 / 副标题
        let title_color = if light { argb(alpha * 0.92, 0x17181C) } else { argb(alpha * 0.95, 0xFFFFFF) };
        let sub_color = if light { argb(alpha * 0.55, 0x17181C) } else { argb(alpha * 0.62, 0xFFFFFF) };
        let total_h = 30.0 * s;
        let ty = oy + (pill_h - total_h) / 2.0;
        gfx.text(&job.title, "Microsoft YaHei UI", 12.5 * s, true, title_color, text_x, ty, text_w, 17.0 * s, 0);
        gfx.text(&job.subtitle, "Microsoft YaHei UI", 10.0 * s, false, sub_color, text_x, ty + 16.5 * s, text_w, 14.0 * s, 0);

        // 右侧控件
        if has_right {
            let px = ox + pill_w - pad - right_w;
            match job.kind {
                "volume" => {
                    let bar_w = 84.0 * s;
                    let bar_h = 4.0 * s;
                    let bar_x = px;
                    let bar_y = oy + (pill_h - bar_h) / 2.0;
                    let track = if light { argb(alpha * 0.10, 0x000000) } else { argb(alpha * 0.14, 0xFFFFFF) };
                    gfx.fill_round(bar_x, bar_y, bar_w, bar_h, bar_h / 2.0, track);
                    let pct = job.bar.unwrap_or(0.0).clamp(0.0, 1.0);
                    if pct > 0.0 {
                        gfx.fill_round(bar_x, bar_y, (bar_w * pct).max(bar_h), bar_h, bar_h / 2.0, argb(alpha, job.accent));
                    }
                    let mx = px + bar_w + 6.0 * s + 11.0 * s;
                    let my = oy + pill_h / 2.0;
                    let fg = if light { argb(alpha * 0.85, 0x17181C) } else { argb(alpha * 0.88, 0xFFFFFF) };
                    let mglyph = if job.subtitle == "已静音" { "\u{E74F}" } else { "\u{E767}" };
                    gfx.text(mglyph, "Segoe MDL2 Assets", 12.0 * s, false, fg, mx - 11.0 * s, my - 11.0 * s, 22.0 * s, 22.0 * s, 1);
                }
                "keyboard" => {
                    let lv = job.level.unwrap_or(0);
                    for i in 0..4 {
                        let seg_x = px + i as f32 * 21.0 * s;
                        let seg_w = 18.0 * s;
                        let seg_h = 16.0 * s;
                        let seg_y = oy + (pill_h - seg_h) / 2.0;
                        let track = if light { argb(alpha * 0.10, 0x000000) } else { argb(alpha * 0.14, 0xFFFFFF) };
                        gfx.fill_round(seg_x, seg_y, seg_w, seg_h, 4.0 * s, track);
                        if i <= lv {
                            let bar_h = 8.0 * s;
                            gfx.fill_round(seg_x, seg_y + (seg_h - bar_h) / 2.0, seg_w, bar_h, 2.0 * s, argb(alpha, job.accent));
                        }
                    }
                }
                "media" => {
                    let fg = if light { argb(alpha * 0.88, 0x17181C) } else { argb(alpha * 0.92, 0xFFFFFF) };
                    let glyphs = ["\u{E892}", if job.playing { "\u{E769}" } else { "\u{E768}" }, "\u{E893}"];
                    for (i, gl) in glyphs.iter().enumerate() {
                        let bx = px + i as f32 * 25.0 * s;
                        let by = oy + (pill_h - 22.0 * s) / 2.0;
                        let track = if light { argb(alpha * 0.06, 0x000000) } else { argb(alpha * 0.08, 0xFFFFFF) };
                        gfx.fill_round(bx, by, 22.0 * s, 22.0 * s, 11.0 * s, track);
                        gfx.text(gl, "Segoe MDL2 Assets", 12.0 * s, false, fg, bx, by, 22.0 * s, 22.0 * s, 1);
                    }
                }
                _ => {}
            }
        }
    }

    let pt_dst = POINT {
        x: 0,
        y: 0,
    };
    let _ = pt_dst;
    let dst = POINT { x: 0, y: 0 };
    let _ = dst;
    // 将像素更新到分层窗口（目标坐标由窗口位置决定，UpdateLayeredWindow 传 NULL 保留当前位置）
    let size = SIZE { cx: a.win_w, cy: a.win_h };
    let src = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        blend_op: 0,
        blend_flags: 0,
        source_constant_alpha: 255,
        alpha_format: 1,
    };
    UpdateLayeredWindow(hwnd, screen_dc, std::ptr::null(), &size, mem_dc, &src, 0, &blend, ULW_ALPHA);
    SelectObject(mem_dc, old_bmp);
    DeleteObject(hbmp);
    DeleteDC(mem_dc);
    ReleaseDC(0, screen_dc);
}
