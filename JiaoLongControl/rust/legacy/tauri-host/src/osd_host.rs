//! OSD 浮层宿主：懒创建透明置顶 OSD 窗口（osd.html）、按配置定位、接收 daemon/热键/键鼠事件并展示。

use crate::host;
use crate::win32;
use serde_json::{json, Value};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::window::Color;
use tauri::{AppHandle, Manager, WebviewWindow, WebviewWindowBuilder};

const OSD_LABEL: &str = "osd";
const BASE_W: f64 = 480.0;
const BASE_H: f64 = 160.0;

static OSD_READY: AtomicBool = AtomicBool::new(false);
static PENDING: Mutex<Option<Value>> = Mutex::new(None);
static GENERATION: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
struct OsdCfg {
    enabled: bool,
    show_volume: bool,
    show_lock_keys: bool,
    show_keyboard_backlight: bool,
    show_performance_mode: bool,
    show_perf_telemetry: bool,
    show_fn_lock: bool,
    show_touchpad: bool,
    position: String,
    custom_x: i32,
    custom_y: i32,
    opacity: i32,
    scale: i32,
    animation_ms: i32,
    duration_ms: i32,
}

impl Default for OsdCfg {
    fn default() -> Self {
        Self {
            enabled: true,
            show_volume: true,
            show_lock_keys: true,
            show_keyboard_backlight: true,
            show_performance_mode: true,
            show_perf_telemetry: true,
            show_fn_lock: true,
            show_touchpad: true,
            position: "TopCenter".to_string(),
            custom_x: 50,
            custom_y: 8,
            opacity: 90,
            scale: 150,
            animation_ms: 480,
            duration_ms: 2000,
        }
    }
}

fn cfg_bool(v: &Value, key: &str, def: bool) -> bool {
    v.get(key).and_then(|x| x.as_bool()).unwrap_or(def)
}

fn cfg_i32(v: &Value, key: &str, def: i32) -> i32 {
    v.get(key)
        .and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f as i64)))
        .map(|n| n as i32)
        .unwrap_or(def)
}

fn osd_cfg(app: &AppHandle) -> OsdCfg {
    let d = OsdCfg::default();
    let osd = host::config_data(app)
        .and_then(|c| c.get("Osd").cloned())
        .unwrap_or(Value::Null);
    OsdCfg {
        enabled: cfg_bool(&osd, "Enabled", d.enabled),
        show_volume: cfg_bool(&osd, "ShowVolume", d.show_volume),
        show_lock_keys: cfg_bool(&osd, "ShowLockKeys", d.show_lock_keys),
        show_keyboard_backlight: cfg_bool(&osd, "ShowKeyboardBacklight", d.show_keyboard_backlight),
        show_performance_mode: cfg_bool(&osd, "ShowPerformanceMode", d.show_performance_mode),
        show_perf_telemetry: cfg_bool(&osd, "ShowPerfTelemetry", d.show_perf_telemetry),
        show_fn_lock: cfg_bool(&osd, "ShowFnLock", d.show_fn_lock),
        show_touchpad: cfg_bool(&osd, "ShowTouchpad", d.show_touchpad),
        position: osd
            .get("Position")
            .and_then(|x| x.as_str())
            .unwrap_or(&d.position)
            .to_string(),
        custom_x: cfg_i32(&osd, "CustomX", d.custom_x).clamp(0, 100),
        custom_y: cfg_i32(&osd, "CustomY", d.custom_y).clamp(0, 100),
        opacity: cfg_i32(&osd, "Opacity", d.opacity).clamp(30, 100),
        scale: cfg_i32(&osd, "Scale", d.scale).clamp(100, 200),
        animation_ms: cfg_i32(&osd, "AnimationMs", d.animation_ms).clamp(200, 3000),
        duration_ms: cfg_i32(&osd, "DurationMs", d.duration_ms).clamp(500, 5000),
    }
}

fn make_payload(
    cfg: &OsdCfg,
    kind: &str,
    accent: &str,
    glyph: &str,
    title: &str,
    subtitle: &str,
    bar: Option<f64>,
    level: Option<i32>,
    muted: bool,
) -> Value {
    json!({
        "kind": kind,
        "accent": accent,
        "glyph": glyph,
        "title": title,
        "subtitle": subtitle,
        "bar": bar,
        "level": level,
        "muted": muted,
        "opacity": cfg.opacity as f64 / 100.0,
        "zoom": cfg.scale as f64 / 100.0,
        "animMs": cfg.animation_ms,
        "durMs": cfg.duration_ms,
        "position": cfg.position,
        "customX": cfg.custom_x,
        "customY": cfg.custom_y,
    })
}

fn volume_payload(cfg: &OsdCfg, volume: i32, muted: bool) -> Value {
    let glyph = if muted { "\u{E74F}" } else { "\u{E767}" };
    make_payload(
        cfg,
        "volume",
        "#3B82F6",
        glyph,
        "音量",
        &if muted { "已静音".to_string() } else { format!("{volume}%") },
        Some((volume as f64 / 100.0).clamp(0.0, 1.0)),
        None,
        muted,
    )
}

fn lock_payload(cfg: &OsdCfg, title: &str, on: bool) -> Value {
    make_payload(
        cfg,
        "lock",
        "#FF7D00",
        "\u{E72E}",
        title,
        if on { "已开启" } else { "已关闭" },
        None,
        None,
        false,
    )
}

fn keyboard_payload(cfg: &OsdCfg, level: i32) -> Value {
    let lv = level.clamp(0, 3);
    make_payload(
        cfg,
        "keyboard",
        "#8A2BE2",
        "\u{E765}",
        "键盘背光",
        &format!("档位 {lv} / 3"),
        Some(lv as f64 / 3.0),
        Some(lv),
        false,
    )
}

fn perf_payload(cfg: &OsdCfg, mode: u8) -> Value {
    let (name, glyph, accent) = match mode {
        0 => ("均衡模式", "\u{E9D9}", "#3B82F6"),
        1 => ("性能模式", "\u{E945}", "#F43F5E"),
        2 => ("安静模式", "\u{E706}", "#34D399"),
        _ => ("性能模式", "\u{E945}", "#34D399"),
    };
    let subtitle = if cfg.show_perf_telemetry {
        let mut parts: Vec<String> = Vec::new();
        if let Some(v) = host::daemon_data(app_handle(), "CPU.GetCPUThermometer", json!({})) {
            if let Some(t) = v.as_i64() {
                if (0..150).contains(&t) {
                    parts.push(format!("CPU {t}°C"));
                }
            }
        }
        if let Some(v) = host::daemon_data(app_handle(), "NvidiaGpu.GetGpuTemperature", json!({})) {
            if let Some(t) = v.as_i64() {
                if (0..150).contains(&t) {
                    parts.push(format!("GPU {t}°C"));
                }
            }
        }
        if let Some(v) = host::daemon_data(app_handle(), "Fan.GetFanSpeed", json!({})) {
            let c = v.get("CPUFanSpeed").and_then(|x| x.as_i64()).unwrap_or(0);
            let g = v.get("GPUFanSpeed").and_then(|x| x.as_i64()).unwrap_or(0);
            let valid = |x: i64| x > 0 && x < 12000;
            if valid(c) && valid(g) {
                parts.push(format!("风扇 {c}/{g}RPM"));
            } else if valid(c) || valid(g) {
                parts.push(format!("风扇 {}RPM", c.max(g)));
            }
        }
        if parts.is_empty() {
            name.to_string()
        } else {
            format!("{} · {}", name, parts.join(" · "))
        }
    } else {
        name.to_string()
    };
    make_payload(
        cfg,
        "perf",
        accent,
        glyph,
        "性能模式",
        &subtitle,
        None,
        None,
        false,
    )
}

fn media_payload(cfg: &OsdCfg) -> Value {
    make_payload(
        cfg,
        "media",
        "#22D3EE",
        "\u{E768}",
        "媒体播放",
        "正在播放",
        None,
        None,
        false,
    )
}

// 为了在纯函数里读遥测，把 app handle 存在线程局部调用上下文过于复杂：通过参数传入。
fn app_handle() -> &'static AppHandle {
    host::app_handle().expect("host app handle")
}

fn perf_payload_with(app: &AppHandle, cfg: &OsdCfg, mode: u8) -> Value {
    let _ = app;
    perf_payload(cfg, mode)
}

fn ensure_window(app: &AppHandle) -> tauri::Result<()> {
    if app.get_webview_window(OSD_LABEL).is_some() {
        return Ok(());
    }
    let data_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("WebView2UserData")))
        .unwrap_or_else(|| std::env::temp_dir().join("JiaoLongControl-WebView2"));
    let win = WebviewWindowBuilder::new(app, OSD_LABEL, tauri::WebviewUrl::App("osd.html".into()))
        .title("OSD")
        .inner_size(BASE_W, BASE_H)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .shadow(false)
        .resizable(false)
        .focused(false)
        .visible(false)
        .background_color(Color(0, 0, 0, 0))
        .data_directory(data_dir)
        .build()?;
    let _ = win.set_ignore_cursor_events(true);
    Ok(())
}

fn present(app: &AppHandle, win: &WebviewWindow, payload: Value, gen: u64) {
    let zoom = payload.get("zoom").and_then(|v| v.as_f64()).unwrap_or(1.5).clamp(1.0, 2.0);
    let anim = payload.get("animMs").and_then(|v| v.as_i64()).unwrap_or(480);
    let dur = payload.get("durMs").and_then(|v| v.as_i64()).unwrap_or(2000);
    let position = payload
        .get("position")
        .and_then(|v| v.as_str())
        .unwrap_or("TopCenter")
        .to_string();
    let cx = payload.get("customX").and_then(|v| v.as_i64()).unwrap_or(50) as f64;
    let cy = payload.get("customY").and_then(|v| v.as_i64()).unwrap_or(8) as f64;

    let mon = app.primary_monitor().ok().flatten();
    let (mx, my, mw, mh, sf) = mon
        .as_ref()
        .map(|m| {
            (
                m.position().x,
                m.position().y,
                m.size().width as i32,
                m.size().height as i32,
                m.scale_factor().max(0.5),
            )
        })
        .unwrap_or((0, 0, 1920, 1080, 1.0));

    let w_phys = (BASE_W * zoom * sf).round() as i32;
    let h_phys = (BASE_H * zoom * sf).round() as i32;
    let (x, y) = match position.as_str() {
        "BottomCenter" => (
            mx + (mw - w_phys) / 2,
            my + mh - h_phys - (mh as f64 * 0.06).round() as i32,
        ),
        "Custom" => (
            mx + ((mw - w_phys) as f64 * cx / 100.0).round() as i32,
            my + ((mh - h_phys) as f64 * cy / 100.0).round() as i32,
        ),
        _ => (
            mx + (mw - w_phys) / 2,
            my + (mh as f64 * 0.05).round() as i32,
        ),
    };

    let js = format!(
        "window.__osdShow && window.__osdShow({});void 0",
        payload
    );
    let _ = win.eval(js);
    if let Ok(h) = win.hwnd() {
        win32::show_no_activate(h.0 as *mut c_void, x, y, w_phys, h_phys);
    }

    let total = (dur + anim * 2 + 120).max(300) as u64;
    let app2 = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(total));
        if GENERATION.load(Ordering::SeqCst) == gen {
            if let Some(win) = app2.get_webview_window(OSD_LABEL) {
                if let Ok(h) = win.hwnd() {
                    win32::hide_window(h.0 as *mut c_void);
                }
            }
        }
    });
}

pub fn show(app: &AppHandle, payload: Value) {
    let gen = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    if let Some(win) = app.get_webview_window(OSD_LABEL) {
        if OSD_READY.load(Ordering::Acquire) {
            present(app, &win, payload, gen);
            return;
        }
    }
    *PENDING.lock().unwrap() = Some(payload);
    if app.get_webview_window(OSD_LABEL).is_none() {
        let app2 = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Err(e) = ensure_window(&app2) {
                eprintln!("[osd] 创建 OSD 窗口失败: {e}");
            }
        });
    }
}

/// osd.html 加载完成后调用：消费挂起的第一条 OSD。
#[tauri::command]
pub fn osd_ready(app: AppHandle) {
    OSD_READY.store(true, Ordering::Release);
    let pending = PENDING.lock().unwrap().take();
    if let Some(payload) = pending {
        let gen = GENERATION.load(Ordering::SeqCst);
        if let Some(win) = app.get_webview_window(OSD_LABEL) {
            present(&app, &win, payload, gen);
        }
    }
}

fn show_volume(app: &AppHandle, cfg: &OsdCfg) {
    if let Ok((v, muted)) = jlc_hw::osd::volume_state() {
        show(app, volume_payload(cfg, v, muted));
    }
}

fn read_lock_bool(states: &Value, key: &str) -> bool {
    states.get(key).and_then(|v| v.as_bool()).unwrap_or(false)
}

fn emit_lock_states(app: &AppHandle, states: &Value) {
    let msg = json!({
        "type": "lock-states-changed",
        "CapsLock": states.get("CapsLock").cloned().unwrap_or(Value::Null),
        "NumLock": states.get("NumLock").cloned().unwrap_or(Value::Null),
        "FnLock": states.get("FnLock").cloned().unwrap_or(Value::Null),
        "TouchpadLock": states.get("TouchpadLock").cloned().unwrap_or(Value::Null),
    });
    host::emit_host_message(app, &msg.to_string());
}

fn show_perf(app: &AppHandle, cfg: &OsdCfg) {
    let mode = jlc_hw::firmware::get_system_per_mode().unwrap_or(1);
    show(app, perf_payload_with(app, cfg, mode));
}

pub fn show_temp_alert(app: &AppHandle, title: &str, subtitle: &str) {
    let cfg = osd_cfg(app);
    if !cfg.enabled {
        return;
    }
    let payload = make_payload(
        &cfg,
        "temp",
        "#EF4444",
        "\u{E7BA}",
        title,
        subtitle,
        None,
        None,
        false,
    );
    show(app, payload);
}

/// daemon OSD 命令回调（Osd.ShowTest / SetVolume / SetMute）。
pub fn on_command(app: &AppHandle, kind: &str, value: i32) {
    let cfg = osd_cfg(app);
    match kind {
        "volume" => show_volume(app, &cfg),
        "lock" => {
            let states = jlc_hw::osd::get_lock_states();
            emit_lock_states(app, &states);
            show(
                app,
                lock_payload(&cfg, "大写锁定", read_lock_bool(&states, "CapsLock")),
            );
        }
        "keyboard" => show(app, keyboard_payload(&cfg, value)),
        "perf" => show_perf(app, &cfg),
        "media" => show(app, media_payload(&cfg)),
        _ => {}
    }
}

/// 全局键盘钩子回调（已去抖）：音量键 / 锁定键。
pub fn on_key_event(app: &AppHandle, vk: u32) {
    let cfg = osd_cfg(app);
    if !cfg.enabled {
        return;
    }
    match vk {
        win32::VK_VOLUME_MUTE | win32::VK_VOLUME_DOWN | win32::VK_VOLUME_UP => {
            if cfg.show_volume {
                show_volume(app, &cfg);
            }
        }
        win32::VK_CAPITAL | win32::VK_NUMLOCK | win32::VK_SCROLL => {
            let states = jlc_hw::osd::get_lock_states();
            emit_lock_states(app, &states);
            if !cfg.show_lock_keys {
                return;
            }
            match vk {
                win32::VK_CAPITAL => show(
                    app,
                    lock_payload(&cfg, "大写锁定", read_lock_bool(&states, "CapsLock")),
                ),
                win32::VK_NUMLOCK => show(
                    app,
                    lock_payload(&cfg, "数字锁定", read_lock_bool(&states, "NumLock")),
                ),
                _ => {
                    let on = jlc_hw::osd::is_toggle_on(win32::VK_SCROLL as i32);
                    show(app, lock_payload(&cfg, "滚动锁定", on));
                }
            }
        }
        _ => {}
    }
}

fn lock_result(states: &Value, key: &str) -> bool {
    states.get(key).and_then(|v| v.as_bool()).unwrap_or(false)
}

/// HID_EVENT20 原生热键事件（Fn 性能模式/背光/Fn 锁/触摸板锁/锁定键）。
pub fn on_hotkey_event(app: &AppHandle, code: u8) {
    let cfg = osd_cfg(app);
    match code {
        5 => {
            // 键盘背光亮度
            if !cfg.enabled || !cfg.show_keyboard_backlight {
                return;
            }
            let level = jlc_hw::firmware::get_rgb_brightness().unwrap_or(0);
            show(app, keyboard_payload(&cfg, level as i32));
        }
        6 => {
            // 触摸板锁定
            let states = jlc_hw::osd::get_lock_states();
            emit_lock_states(app, &states);
            if !cfg.enabled || !cfg.show_touchpad {
                return;
            }
            let on = lock_result(&states, "TouchpadLock");
            let payload = make_payload(
                &cfg,
                "touchpad",
                "#F472B6",
                "\u{E7E2}",
                "触摸板",
                if on { "已锁定" } else { "已解锁" },
                None,
                None,
                false,
            );
            show(app, payload);
        }
        7 => {
            // Fn 功能键锁定
            let states = jlc_hw::osd::get_lock_states();
            emit_lock_states(app, &states);
            if !cfg.enabled || !cfg.show_fn_lock {
                return;
            }
            let on = lock_result(&states, "FnLock");
            let payload = make_payload(
                &cfg,
                "fnlock",
                "#6366F1",
                "\u{E72E}",
                "功能键锁定",
                if on { "已开启" } else { "已关闭" },
                None,
                None,
                false,
            );
            show(app, payload);
        }
        9 => {
            // 大写锁定
            let states = jlc_hw::osd::get_lock_states();
            emit_lock_states(app, &states);
            if cfg.enabled && cfg.show_lock_keys {
                show(
                    app,
                    lock_payload(&cfg, "大写锁定", lock_result(&states, "CapsLock")),
                );
            }
        }
        13 => {
            // 数字锁定
            let states = jlc_hw::osd::get_lock_states();
            emit_lock_states(app, &states);
            if cfg.enabled && cfg.show_lock_keys {
                show(
                    app,
                    lock_payload(&cfg, "数字锁定", lock_result(&states, "NumLock")),
                );
            }
        }
        14 => {
            // 滚动锁定
            if cfg.enabled && cfg.show_lock_keys {
                let on = jlc_hw::osd::is_toggle_on(win32::VK_SCROLL as i32);
                show(app, lock_payload(&cfg, "滚动锁定", on));
            }
        }
        15 => {
            // 性能模式切换
            if cfg.enabled && cfg.show_performance_mode {
                show_perf(app, &cfg);
            }
        }
        _ => {}
    }
}
