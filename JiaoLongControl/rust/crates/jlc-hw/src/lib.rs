//! jlc-hw: 蛟龙控制 Rust 后端核心（Part 1 采样 / Part 2 控制 / Part 3 服务共用）。
//!
//! 只做硬件访问与快照/控制逻辑，不依赖 C# 运行时；Windows 专用。
//! 与现版 C# 实现保持数值口径一致（见各模块注释与 FORK-NOTES）。

pub mod acpi;
pub mod autofan;
pub mod battery;
pub mod control;
pub mod cpupower;
pub mod config;
pub mod cpu;
pub mod driver;
pub mod ec;
pub mod extras;
pub mod firmware;
pub mod hwinfo;
pub mod nvcurve;
pub mod nvml;
pub mod osd;
pub mod pawnio;
pub mod snapshot;
pub mod smu;
pub mod sys;
pub mod therm;
pub mod thrm;
pub mod update;
pub mod win;
pub mod wmi;
