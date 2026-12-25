//! 托盘图标与右键菜单：显示界面、风扇方案切换、实时读数（CPU/GPU 温度功耗 + 风扇转速）、开源地址、退出。

use crate::host::{self, HostState};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::menu::{CheckMenuItemBuilder, IsMenuItem, MenuBuilder, MenuItem, MenuItemBuilder, SubmenuBuilder};
use tauri::tray::{MouseButton, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

const TRAY_ID: &str = "jiao-tray";
static LAST_REFRESH_MS: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn fan_profiles(app: &AppHandle) -> (Vec<String>, String) {
    let Some(cfg) = host::config_data(app) else {
        return (Vec::new(), String::new());
    };
    let active = cfg
        .pointer("/Fan/ActiveProfile")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let names = cfg
        .pointer("/Fan/Profiles")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|p| p.get("Name").and_then(|n| n.as_str()).map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    (names, active)
}

/// 读取 5 项托盘实时读数（单项失败保留 "--"）。
pub fn read_readouts(app: &AppHandle) -> [String; 5] {
    let mut cpu_temp = "--".to_string();
    let mut gpu_temp = "--".to_string();
    let mut cpu_power = "--".to_string();
    let mut gpu_power = "--".to_string();
    let mut fan_rpm = "--".to_string();

    if let Some(v) = host::daemon_data(app, "CPU.GetCPUThermometer", json!({})) {
        if let Some(n) = v.as_f64() {
            cpu_temp = format!("{}°C", n.round() as i64);
        }
    }
    if let Some(v) = host::daemon_data(app, "NvidiaGpu.GetGpuTemperature", json!({})) {
        if let Some(n) = v.as_f64() {
            gpu_temp = format!("{}°C", n.round() as i64);
        }
    }
    if let Some(v) = host::daemon_data(app, "CPU.GetCpuPower", json!({})) {
        if let Some(n) = v.as_f64() {
            cpu_power = format!("{:.1} W", n);
        }
    }
    if let Some(v) = host::daemon_data(app, "NvidiaGpu.GetGpuPower", json!({})) {
        if let Some(n) = v.as_f64() {
            gpu_power = format!("{:.1} W", n);
        }
    }
    if let Some(v) = host::daemon_data(app, "Fan.GetFanSpeed", json!({})) {
        let rpm = v
            .get("CPUFanSpeed")
            .or_else(|| v.get("CPUSpeed"))
            .and_then(|x| x.as_f64())
            .unwrap_or(-1.0);
        if (0.0..=12000.0).contains(&rpm) {
            fan_rpm = format!("{} RPM", rpm.round() as i64);
        }
    }

    [
        format!("CPU 温度：{cpu_temp}"),
        format!("GPU 温度：{gpu_temp}"),
        format!("CPU 功耗：{cpu_power}"),
        format!("GPU 功耗：{gpu_power}"),
        format!("风扇转速：{fan_rpm}"),
    ]
}

fn build_menu(
    app: &AppHandle,
    profiles: &[String],
    active: &str,
    readouts: &[String; 5],
) -> tauri::Result<(tauri::menu::Menu<Wry>, Vec<MenuItem<Wry>>)> {
    let mut readout_items = Vec::with_capacity(5);
    for i in 0..5 {
        let item = MenuItemBuilder::with_id(format!("ro{i}"), &readouts[i])
            .enabled(false)
            .build(app)?;
        readout_items.push(item);
    }
    let show_item = MenuItemBuilder::with_id("show", "显示界面").build(app)?;
    let source_item = MenuItemBuilder::with_id("source", "开源地址").build(app)?;
    let exit_item = MenuItemBuilder::with_id("exit", "退出").build(app)?;

    let mut sub = SubmenuBuilder::new(app, "风扇方案");
    if profiles.is_empty() {
        let empty = MenuItemBuilder::with_id("fan-none", "（暂无方案）")
            .enabled(false)
            .build(app)?;
        sub = sub.item(&empty);
    } else {
        for name in profiles {
            let item = CheckMenuItemBuilder::with_id(format!("fan:{name}"), name)
                .checked(name == active)
                .build(app)?;
            sub = sub.item(&item);
        }
    }
    let sub = sub.build()?;

    let items: Vec<&dyn IsMenuItem<Wry>> = vec![
        &readout_items[0],
        &readout_items[1],
        &readout_items[2],
        &readout_items[3],
        &readout_items[4],
    ];
    let menu = MenuBuilder::new(app)
        .items(&items)
        .separator()
        .item(&show_item)
        .item(&sub)
        .separator()
        .item(&source_item)
        .item(&exit_item)
        .build()?;
    Ok((menu, readout_items))
}

fn read_cached(app: &AppHandle) -> [String; 5] {
    app.try_state::<HostState>()
        .map(|st| st.readout_texts.lock().unwrap().clone())
        .unwrap_or_else(|| {
            [
                "CPU 温度：--".to_string(),
                "GPU 温度：--".to_string(),
                "CPU 功耗：--".to_string(),
                "GPU 功耗：--".to_string(),
                "风扇转速：--".to_string(),
            ]
        })
}

pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    let (profiles, active) = fan_profiles(app);
    let readouts = read_cached(app);
    let (menu, readout_items) = build_menu(app, &profiles, &active, &readouts)?;
    {
        let st = app.state::<HostState>();
        *st.readouts.lock().unwrap() = readout_items;
    }

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("JiaoLong Control")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let id = event.id.as_ref().to_string();
            match id.as_str() {
                "show" => host::show_main(app),
                "source" => {
                    let app = app.clone();
                    std::thread::spawn(move || {
                        let _ = host::daemon_call_raw(
                            &app,
                            "SystemInfo.OpenUrl",
                            json!({"url": "https://github.com/YFantasyXX/JiaolongControl-F"}),
                        );
                    });
                }
                "exit" => host::request_exit(app),
                other if other.starts_with("fan:") => {
                    let name = other[4..].to_string();
                    host::set_active_fan(app, &name);
                }
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, event| {
            let app = tray.app_handle().clone();
            match event {
                TrayIconEvent::DoubleClick { .. } => host::show_main(&app),
                TrayIconEvent::Click { button, .. } if button == MouseButton::Left => {
                    host::show_main(&app)
                }
                TrayIconEvent::Enter { .. } => {
                    // 鼠标移入托盘图标（右键菜单展开前）：刷新实时读数与方案勾选
                    refresh_async(&app, false);
                }
                _ => {}
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    let _tray = builder.build(app)?;
    Ok(())
}

/// 异步刷新托盘菜单（节流 250ms）。`force=true` 用于启动后/切换方案后刷新，忽略节流。
pub fn refresh_async(app: &AppHandle, force: bool) {
    let now = now_ms();
    if !force {
        let prev = LAST_REFRESH_MS.swap(now, Ordering::Relaxed);
        if now.saturating_sub(prev) < 250 {
            return;
        }
    } else {
        LAST_REFRESH_MS.store(now, Ordering::Relaxed);
    }
    let app = app.clone();
    std::thread::spawn(move || {
        // 预热一次快照后再读读数，触发缓存刷新
        let _ = host::daemon_data(&app, "Sensor.GetSnapshot", json!({}));
        let (profiles, active) = fan_profiles(&app);
        let readouts = read_readouts(&app);
        let app2 = app.clone();
        let _ = app.run_on_main_thread(move || {
            let Ok((menu, items)) = build_menu(&app2, &profiles, &active, &readouts) else {
                return;
            };
            if let Some(tray) = app2.tray_by_id(TRAY_ID) {
                let _ = tray.set_menu(Some(menu));
            }
            if let Some(st) = app2.try_state::<HostState>() {
                *st.readouts.lock().unwrap() = items;
                *st.readout_texts.lock().unwrap() = readouts;
            }
        });
    });
}

pub fn refresh_values_only(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let readouts = read_readouts(&app);
        let app2 = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(st) = app2.try_state::<HostState>() {
                *st.readout_texts.lock().unwrap() = readouts.clone();
                let items = st.readouts.lock().unwrap().clone();
                for (i, item) in items.iter().enumerate() {
                    let _ = item.set_text(&readouts[i]);
                }
            }
        });
    });
}

/// 托盘菜单触发的风扇方案切换（等价 WPF Bridge.SetActiveFanProfile：改 ActiveProfile 并落盘）。
pub fn apply_fan_switch(app: &AppHandle, name: &str) {
    let Some(mut cfg) = host::config_data(app) else {
        return;
    };
    let exists = cfg
        .pointer("/Fan/Profiles")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .any(|p| p.get("Name").and_then(|n| n.as_str()) == Some(name))
        })
        .unwrap_or(false);
    if !exists {
        return;
    }
    if let Some(fan) = cfg.get_mut("Fan").and_then(|f| f.as_object_mut()) {
        fan.insert("ActiveProfile".to_string(), Value::String(name.to_string()));
    }
    let _ = host::daemon_call_raw(
        app,
        "ConfigCtrl.SetConfig",
        json!({ "configJson": cfg.to_string() }),
    );
    refresh_async(app, true);
}
