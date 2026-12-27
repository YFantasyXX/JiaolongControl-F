//! JiaoLong Control iced 原生宿主：进程内 daemon + iced 0.14（wgpu 硬件渲染）界面，无 WebView。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(dead_code)]

mod anim;
mod app;
mod chart;
mod curve;
mod host;
mod icons;
mod osdwin;
mod jcfg;
mod rpc;
mod ui;
mod view;
mod views;

use std::time::Duration;

use iced::{Font, Size, Subscription, Theme, window};

const DEFAULT_CONFIG: &str = include_str!("../default-config.yaml");
const APP_VERSION: &str = env!("JLC_VERSION");
const APP_TITLE: &str = "JiaoLong Control";
const DAEMON_PORT: u16 = 48610;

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
    eprintln!("[ice] 已生成默认配置: {}", path.display());
}

fn main() -> iced::Result {
    // 单实例：已在运行时仅唤起现有窗口并退出（CLI 投递不弹窗，与原版一致）
    // 注意：第二实例绝不能 reset_trace()，否则会清掉首个实例的启动诊断日志。
    ensure_config_file();
    // 命令行切换（--scene/--cpu/--fan/--power）写 cli-command.txt，由 daemon 后台消费
    let cli_only = host::handle_cli_args();
    if !host::acquire_single_instance() {
        if !cli_only {
            host::request_existing_show();
            // 给首个实例一点调度时间（PostMessage/异步显示均不阻塞）
            std::thread::sleep(Duration::from_millis(60));
        }
        return Ok(());
    }
    host::reset_trace();
    host::trace("main start");
    // 把 panic 写入启动诊断日志，便于定位被 winit catch_unwind 吞掉的 UI 线程异常
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        host::trace(&format!("PANIC: {info}"));
        default_hook(info);
    }));
    // daemon 的 WMI/COM 初始化会占用主线程为 MTA，而 winit 需要主线程为 STA（OleInitialize）。
    // 因此在工作线程里启动 daemon，只把句柄交回主线程。
    let port = std::env::var("JLC_PORT").ok().and_then(|s| s.parse::<u16>().ok()).unwrap_or(DAEMON_PORT);
    let state = std::thread::spawn(move || rpc::boot(APP_VERSION, port))
        .join()
        .expect("daemon boot thread panicked");
    let cfg0 = rpc::call_no_params(&state, "ConfigCtrl.GetConfig").unwrap_or(serde_json::Value::Null);
    host::trace("daemon booted + config loaded");
    let boot_minimized = std::env::args().any(|a| a.eq_ignore_ascii_case("--boot"))
        && cfg0
            .get("App")
            .and_then(|a| a.get("BootMinimized"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
    // 启动显示请求：任务计划的 STARTUPINFO 会劫持首次 ShowWindow（窗口变成隐藏/最小化），
    // 必须由主线程在窗口创建后强制显示并校验真实状态。
    if !boot_minimized {
        host::arm_boot_show();
    }
    let app_cfg = cfg0.get("App");
    let init_w = app_cfg
        .and_then(|a| a.get("WindowWidth"))
        .and_then(|v| v.as_f64())
        .filter(|v| *v >= 1000.0)
        .unwrap_or(1320.0) as f32;
    let init_h = app_cfg
        .and_then(|a| a.get("WindowHeight"))
        .and_then(|v| v.as_f64())
        .filter(|v| *v >= 650.0)
        .unwrap_or(860.0) as f32;
    host::init(state.clone());
    let mut boot_app = app::App::new(state, APP_VERSION.to_string());
    if boot_minimized {
        boot_app.hidden = true;
    }

    iced::application(
        move || {
            host::trace("iced boot closure");
            let app = boot_app.clone();
            let task = app::initial_task(&app);
            (
                app,
                iced::Task::batch([window::oldest().map(app::Msg::WindowId), task]),
            )
        },
        update_timed,
        view_timed,
    )
    .title(|_: &app::App| APP_TITLE.to_string())
    .theme(|a: &app::App| if a.dark { Theme::Dark } else { Theme::Light })
    // 界面缩放：倍率随 App.UiScale 实时变化，iced 按比例缩放全部文字/控件尺寸
    .scale_factor(|a: &app::App| a.ui_scale)
    .subscription(subscription)
    .window(window::Settings {
        size: Size::new(init_w, init_h),
        min_size: Some(Size::new(1120.0, 720.0)),
        decorations: false,
        resizable: true,
        transparent: false,
        visible: !boot_minimized,
        exit_on_close_request: false,
        icon: iced::window::icon::from_rgba(include_bytes!("../assets/app_icon.rgba").to_vec(), 256, 256).ok(),
        ..Default::default()
    })
    .antialiasing(true)
    .default_font(Font {
        family: iced::font::Family::Name("Microsoft YaHei UI"),
        ..Font::DEFAULT
    })
    .run()
}

fn subscription(app: &app::App) -> Subscription<app::Msg> {
    // 隐藏到托盘时完全不订阅 1s 定时器：UI 零唤醒；窗口重新获得焦点后自动恢复
    let mut subs = vec![iced::window::events().map(|(_id, ev)| app::Msg::WindowEvent(ev))];
    if !app.hidden {
        subs.push(iced::time::every(Duration::from_secs(1)).map(|_| app::Msg::Tick));
    } else {
        // 低频兜底：隐藏期间几乎零唤醒；若窗口已被托盘显示但未触发 Focused，也能恢复（同时处理挂起的显示请求）
        subs.push(iced::time::every(Duration::from_millis(700)).map(|_| app::Msg::HiddenProbe));
    }
    // 全局快捷键：Ctrl+1..9 切换页面、Ctrl+0/, 系统设置、Esc 关闭弹窗
    subs.push(iced::keyboard::listen().map(app::Msg::Key));
    // 仅在存在进行中的 UI 动画（侧边栏、页面切换、弹窗、Toast、加载页）时订阅 16ms 帧；
    // 动画收尾后 app.animating() 自动转 false，订阅随即撤销（空闲零唤醒）
    if app.animating() {
        subs.push(iced::time::every(Duration::from_millis(16)).map(|_| app::Msg::AnimTick));
    }
    Subscription::batch(subs)
}

fn update_timed(app: &mut app::App, msg: app::Msg) -> iced::Task<app::Msg> {
    let t = std::time::Instant::now();
    let task = app::update(app, msg);
    let ms = t.elapsed().as_millis();
    static SLOW_UPDATE_N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if ms >= 250
        && SLOW_UPDATE_N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 30
    {
        host::trace(&format!("slow update {ms}ms page={}", app.page.num()));
    }
    task
}

fn view_timed(app: &app::App) -> iced::Element<'_, app::Msg> {
    let t = std::time::Instant::now();
    let el = view::view(app);
    let ms = t.elapsed().as_millis();
    static FIRST_VIEW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
    static SLOW_VIEW_N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if FIRST_VIEW.swap(false, std::sync::atomic::Ordering::Relaxed) {
        host::trace(&format!("first view {ms}ms page={} hidden={}", app.page.num(), app.hidden));
    } else if ms >= 250 && SLOW_VIEW_N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 30 {
        host::trace(&format!("slow view {ms}ms page={}", app.page.num()));
    }
    el
}
