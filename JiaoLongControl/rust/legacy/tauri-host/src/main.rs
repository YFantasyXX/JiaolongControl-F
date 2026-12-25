#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod host;
mod osd_host;
mod tray;
mod win32;

fn main() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            host::on_second_instance(app, args);
        }))
        .invoke_handler(tauri::generate_handler![
            host::rpc,
            host::window_action,
            host::set_theme,
            host::frontend_log,
            osd_host::osd_ready,
        ])
        .setup(|app| {
            host::setup(app)?;
            Ok(())
        })
        .on_window_event(host::on_window_event);

    let app = builder
        .build(tauri::generate_context!())
        .expect("JiaoLongControl 初始化失败");
    app.run(|app_handle, event| {
        if let tauri::RunEvent::Exit = event {
            host::cleanup(app_handle);
        }
    });
}
