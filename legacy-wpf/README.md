# legacy-wpf（归档，不参与构建）

原 WPF（C# Server）+ Vue（Client）前端源码，自 v10.21.16.80 起仅作历史对照与上游功能参考。
当前发布产物完全由纯 Rust 工程生成：

- `JiaoLongControl/rust/crates/jiaolong-ice`：iced 0.14 原生界面
- `JiaoLongControl/rust/crates/jiaolongd`：进程内 daemon
- `JiaoLongControl/rust/crates/jlc-hw`：硬件访问（EC / SMU / NVML / WMI / PawnIO）
- `JiaoLongControl/rust/crates/jlcctl`：命令行工具
- `JiaoLongControl/VERSION`：唯一版本号来源

上游（GaoXanSheng/JiaolongControl）仍是 C#/Vue 工程，同步上游时只把其 Server/Client 的改动当需求参考，
移植到 Rust 侧；`tools/sync-upstream.ps1` 仍会读取上游 csproj 的 AppVersion 来对齐本 fork 的 VERSION 前三段。
