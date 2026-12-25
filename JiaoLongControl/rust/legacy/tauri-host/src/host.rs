//! Tauri 宿主核心：进程内启动 Rust daemon、创建/唤起主窗口、托盘联动、命令行/单实例、更新退出。

use crate::osd_host;
use crate::tray;
use crate::win32;
use serde_json::{json, Value};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::menu::MenuItem;
use tauri::window::Color;
use tauri::{App, AppHandle, Manager, WebviewWindow, WebviewWindowBuilder, WindowEvent, Wry};

/// 程序版本号。唯一来源是 JiaoLongControl.csproj 的 <AppVersion>,
/// 由 build.rs 读入并编译进来 (cargo:rustc-env=JLC_VERSION), 避免多处维护。
pub const APP_VERSION: &str = env!("JLC_VERSION");
/// 安装/首次运行时写入的完整默认配置（由 C# 默认配置模型生成，含全部配置节与注释）。
const DEFAULT_CONFIG: &str = include_str!("../default-config.yaml");

pub struct HostState {
    pub daemon: jiaolongd::State,
    pub main: Mutex<Option<WebviewWindow>>,
    pub readouts: Mutex<Vec<MenuItem<Wry>>>,
    pub readout_texts: Mutex<[String; 5]>,
}

static EXITING: AtomicBool = AtomicBool::new(false);
static CLEANED: AtomicBool = AtomicBool::new(false);
static HOST_APP: OnceLock<AppHandle> = OnceLock::new();
static LAST_KEY_MS: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 首次运行写完整默认配置（含注释）；已存在则保持用户配置不动。
fn ensure_config_file() {
    let path = jlc_hw::config::config_path();
    if path.exists() {
        return;
    }
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(dir);
        }
    }
    let _ = std::fs::write(&path, DEFAULT_CONFIG);
}

pub fn is_exiting() -> bool {
    EXITING.load(Ordering::SeqCst)
}

pub fn app_handle() -> Option<&'static AppHandle> {
    HOST_APP.get()
}

/// 直接调用进程内 daemon 并解析响应 JSON。
pub fn daemon_call_raw(app: &AppHandle, method: &str, params: Value) -> Option<Value> {
    let st = app.try_state::<HostState>()?;
    let text = jiaolongd::rpc_json(&st.daemon, method, &params);
    serde_json::from_str(&text).ok()
}

/// 只取成功响应的 Data（失败/不可用返回 None）。
pub fn daemon_data(app: &AppHandle, method: &str, params: Value) -> Option<Value> {
    let v = daemon_call_raw(app, method, params)?;
    if v.get("Success").and_then(|x| x.as_bool()) == Some(true) {
        Some(v.get("Data").cloned().unwrap_or(Value::Null))
    } else {
        None
    }
}

pub fn config_data(app: &AppHandle) -> Option<Value> {
    daemon_data(app, "ConfigCtrl.GetConfig", json!({}))
}

/// 通过 JS eval 向主窗口推送消息（仅主窗口存在时才发送）。
pub fn emit_host_message(app: &AppHandle, payload_json: &str) {
    let Some(st) = app.try_state::<HostState>() else {
        return;
    };
    let win = st.main.lock().unwrap().clone();
    if let Some(win) = win {
        let lit = serde_json::to_string(payload_json).unwrap_or_else(|_| "\"\"".to_string());
        let _ = win.eval(format!(
            "window.__jlcHostEmit && window.__jlcHostEmit({});void 0",
            lit
        ));
    }
}

pub fn setup(app: &mut App) -> Result<(), Box<dyn std::error::Error>> {
    ensure_config_file();
    let daemon = jiaolongd::start_in_process(Some(APP_VERSION), Some(48610));
    app.manage(HostState {
        daemon: daemon.clone(),
        main: Mutex::new(None),
        readouts: Mutex::new(Vec::new()),
        readout_texts: Mutex::new([
            "CPU 温度：--".to_string(),
            "GPU 温度：--".to_string(),
            "CPU 功耗：--".to_string(),
            "GPU 功耗：--".to_string(),
            "风扇转速：--".to_string(),
        ]),
    });
    let handle = app.handle().clone();
    let _ = HOST_APP.set(handle.clone());

    // 首实例命令行快捷切换（--scene/--cpu/--fan/--power）写入命令文件，由 daemon 后台消费
    let args: Vec<String> = std::env::args().collect();
    write_cli_from_args(&args);

    // 注册 daemon 回调（必须在任何 OSD/配置写盘前）
    let h = handle.clone();
    jiaolongd::set_config_changed_hook(move || {
        emit_host_message(&h, "{\"type\":\"config-changed\"}");
    });
    let h = handle.clone();
    jiaolongd::set_alert_osd_hook(move |title, subtitle| osd_host::show_temp_alert(&h, title, subtitle));
    let h = handle.clone();
    jlc_hw::osd::set_command_hook(move |kind, value| osd_host::on_command(&h, kind, value));
    let h = handle.clone();
    jlc_hw::osd::set_hotkey_hook(move |code, _name| osd_host::on_hotkey_event(&h, code));

    // 全局键盘钩子：音量/锁定键 OSD 触发
    win32::start_keyboard_hook(on_keyboard_hook);

    tray::setup(&handle)?;

    // --boot 且配置 BootMinimized：不创建主窗口（WebView2 零开销常驻托盘），首次点击托盘再懒创建
    let boot_arg = args.iter().any(|a| a.eq_ignore_ascii_case("--boot"));
    let boot_minimized = config_data(&handle)
        .and_then(|c| c.pointer("/App/BootMinimized").and_then(|v| v.as_bool()))
        .unwrap_or(false);
    if !(boot_arg && boot_minimized) {
        let win = create_main_window(&handle, true)?;
        let st = handle.state::<HostState>();
        *st.main.lock().unwrap() = Some(win);
    }

    // 开机策略（AutoFan/CPU/GPU/SMU/键盘渐变）在后台应用，不阻塞窗口显示
    let h = handle.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(80));
        let _ = daemon_call_raw(&h, "System.SelfStart", json!({}));
    });

    // 更新器落盘 update-pending 后宿主退出，让安装包接管文件替换
    let h = handle.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(500));
        if is_exiting() {
            break;
        }
        let pending = jlc_hw::update::update_pending_path();
        if pending.exists() {
            let _ = std::fs::remove_file(&pending);
            request_exit(&h);
            break;
        }
    });

    Ok(())
}

fn is_light_theme_from_config(cfg: &Option<Value>) -> bool {
    cfg.as_ref()
        .and_then(|c| c.pointer("/App/Theme"))
        .and_then(|v| v.as_str())
        .map(|s| s.eq_ignore_ascii_case("light"))
        .unwrap_or(false)
}

pub fn create_main_window(app: &AppHandle, show: bool) -> tauri::Result<WebviewWindow> {
    let cfg = config_data(app);
    let app_cfg = cfg.as_ref().and_then(|c| c.get("App"));
    let is_light = is_light_theme_from_config(&cfg);
    let bg = if is_light {
        Color(0xE9, 0xED, 0xF5, 255)
    } else {
        Color(0x07, 0x0B, 0x1C, 255)
    };

    let mut width = app_cfg
        .and_then(|a| a.get("WindowWidth"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let mut height = app_cfg
        .and_then(|a| a.get("WindowHeight"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    if width <= 0.0 {
        width = 1300.0;
    }
    if height <= 0.0 {
        height = 820.0;
    }
    let monitor = app.primary_monitor().ok().flatten();
    let (mut max_w, mut max_h) = (1920.0_f64, 1080.0_f64);
    if let Some(m) = &monitor {
        let sf = m.scale_factor().max(0.5);
        max_w = m.size().width as f64 / sf * 0.95;
        max_h = m.size().height as f64 / sf * 0.95;
    }
    width = width.min(max_w.max(1100.0));
    height = height.min(max_h.max(700.0));
    let min_w = 1300.0_f64.min(max_w.max(1100.0));
    let min_h = 820.0_f64.min(max_h.max(700.0));

    let data_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("WebView2UserData")))
        .unwrap_or_else(|| std::env::temp_dir().join("JiaoLongControl-WebView2"));
    let _ = std::fs::create_dir_all(&data_dir);

    let mut builder = WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::App("index.html".into()))
        .title("JiaoLong Control-F")
        .inner_size(width, height)
        .min_inner_size(min_w, min_h)
        .decorations(false)
        .resizable(true)
        .shadow(true)
        .center()
        .visible(true)
        .background_color(bg)
        .data_directory(data_dir)
        .initialization_script(
            r#"
window.addEventListener('error', function (e) {
  try { console.error('[jl-err] ' + e.message + ' @ ' + e.filename + ':' + e.lineno); } catch (_) {}
});
window.addEventListener('unhandledrejection', function (e) {
  try { console.error('[jl-rej] ' + (e.reason && e.reason.message ? e.reason.message : e.reason)); } catch (_) {}
});
"#,
        )
        .on_web_resource_request(|req, resp| {
            eprintln!(
                "[host] res {} -> {}",
                req.uri(),
                resp.status().as_u16()
            );
        })
        .on_page_load(|_win, payload| {
            eprintln!("[host] page load: {}", payload.url());
        });
    let win = builder.build()?;
    // 去掉系统菜单栏（无边框窗口也避免 WebView2 默认右键菜单外的原生菜单）
    let _ = win.hide_menu();
    if show {
        // 创建时即可见：WebView2 在隐藏窗口中初始化后子窗口不会随父窗口显示而呈现
        let _ = win.set_focus();
    }
    Ok(win)
}

pub fn set_active_fan(app: &AppHandle, name: &str) {
    tray::apply_fan_switch(app, name);
}

pub fn show_main(app: &AppHandle) {
    let app = app.clone();
    let _ = app.clone().run_on_main_thread(move || {
        if let Some(st) = app.try_state::<HostState>() {
            let existing = st.main.lock().unwrap().clone();
            if let Some(win) = existing {
                let _ = win.unminimize();
                let _ = win.show();
                let _ = win.set_focus();
            } else if let Ok(win) = create_main_window(&app, true) {
                *st.main.lock().unwrap() = Some(win);
            }
        }
    });
}

pub fn persist_geometry(app: &AppHandle) {
    let Some(st) = app.try_state::<HostState>() else {
        return;
    };
    let win = st.main.lock().unwrap().clone();
    let Some(win) = win else {
        return;
    };
    if win.is_maximized().unwrap_or(false) || win.is_minimized().unwrap_or(false) {
        return;
    }
    let Ok(scale) = win.scale_factor() else {
        return;
    };
    let Ok(size) = win.inner_size() else {
        return;
    };
    if scale <= 0.0 || size.width == 0 || size.height == 0 {
        return;
    }
    let w = size.width as f64 / scale;
    let h = size.height as f64 / scale;
    if w >= 800.0 && h >= 500.0 {
        jiaolongd::set_window_geometry(&st.daemon, w, h);
    }
}

pub fn cleanup(app: &AppHandle) {
    if CLEANED.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Some(st) = app.try_state::<HostState>() {
        jiaolongd::shutdown_cleanup(&st.daemon);
    }
}

pub fn request_exit(app: &AppHandle) {
    if EXITING.swap(true, Ordering::SeqCst) {
        return;
    }
    persist_geometry(app);
    cleanup(app);
    app.exit(0);
}

pub fn on_window_event(window: &tauri::Window<Wry>, event: &WindowEvent) {
    if window.label() != "main" {
        return;
    }
    if let WindowEvent::CloseRequested { api, .. } = event {
        if !is_exiting() {
            api.prevent_close();
            let app = window.app_handle().clone();
            persist_geometry(&app);
            let _ = window.hide();
        }
    }
}

/// 解析 --scene/--cpu/--fan/--power 并写入 cli-command.txt；返回是否写入了命令。
pub fn write_cli_from_args(args: &[String]) -> bool {
    let mut cmd: Option<String> = None;
    let mut i = 0;
    while i + 1 < args.len() {
        let a = args[i].to_ascii_lowercase();
        if matches!(a.as_str(), "--scene" | "--cpu" | "--fan" | "--power") {
            let value = args[i + 1].trim();
            if !value.is_empty() {
                cmd = Some(format!("{}:{}", &a[2..], value));
            }
            break;
        }
        i += 1;
    }
    let Some(cmd) = cmd else {
        return false;
    };
    let mut path = jlc_hw::config::config_path();
    path.pop();
    let _ = std::fs::create_dir_all(&path);
    let _ = std::fs::write(path.join("cli-command.txt"), cmd);
    true
}

pub fn on_second_instance(app: &AppHandle, args: Vec<String>) {
    if args.iter().any(|a| a.eq_ignore_ascii_case("--boot")) {
        return;
    }
    if write_cli_from_args(&args) {
        return;
    }
    show_main(app);
}

fn on_keyboard_hook(vk: u32) {
    if !matches!(
        vk,
        win32::VK_CAPITAL
            | win32::VK_NUMLOCK
            | win32::VK_SCROLL
            | win32::VK_VOLUME_MUTE
            | win32::VK_VOLUME_DOWN
            | win32::VK_VOLUME_UP
    ) {
        return;
    }
    let Some(app) = HOST_APP.get().cloned() else {
        return;
    };
    let now = now_ms();
    let prev = LAST_KEY_MS.swap(now, Ordering::Relaxed);
    if now.saturating_sub(prev) < 35 {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(75));
        osd_host::on_key_event(&app, vk);
    });
}

// ===== Tauri commands =====

/// 前端所有 RPC 的统一入口：直接调用进程内 daemon（零 TCP / 零额外进程）。
#[tauri::command]
pub async fn rpc(
    state: tauri::State<'_, HostState>,
    method: String,
    params: Option<Value>,
) -> Result<String, String> {
    let daemon = state.daemon.clone();
    let params = params.unwrap_or_else(|| json!({}));
    Ok(jiaolongd::rpc_json(&daemon, &method, &params))
}

#[tauri::command]
pub fn window_action(window: WebviewWindow, action: String, direction: Option<String>) {
    // 全部走 Tauri 原生窗口操作（跨线程安全）；自定义 Win32 句柄在部分环境会拿到子窗口导致无效。
    match action.as_str() {
        "minimize" => {
            let _ = window.minimize();
        }
        "maximize" => {
            if window.is_maximized().unwrap_or(false) {
                let _ = window.unmaximize();
            } else {
                let _ = window.maximize();
            }
        }
        "drag" | "resize" => {
            // 拖拽/边框缩放需要向顶层窗口发送 WM_NCLBUTTONDOWN：先取根窗口句柄，避免拿到 WebView 子窗口
            if let Ok(h) = window.hwnd() {
                let root = win32::root_window(h.0 as *mut c_void);
                win32::window_action(root, &action, direction.as_deref().unwrap_or(""));
            }
        }
        "close" => {
            let _ = window.close();
        }
        "show" => {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
        }
        _ => {}
    }
}

#[tauri::command]
pub fn set_theme(window: WebviewWindow, is_light: bool) {
    let color = if is_light {
        Color(0xE9, 0xED, 0xF5, 255)
    } else {
        Color(0x07, 0x0B, 0x1C, 255)
    };
    let _ = window.set_background_color(Some(color));
}

#[tauri::command]
pub fn frontend_log(message: String) {
    eprintln!("[frontend] {message}");
}
