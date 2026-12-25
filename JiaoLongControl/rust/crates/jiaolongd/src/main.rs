//! jiaolongd 独立二进制入口（逻辑位于 lib.rs，可被 Tauri 宿主进程内复用）。

fn main() {
    jiaolongd::run_daemon();
}
