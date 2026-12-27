//! 传感器快照：字段与现版 SensorController.GetSnapshot 的 JSON 结构对齐（供传感器页直接使用）。
//!
//! 数据来源：
//! - CPU 温度取 EC TSR6（`TemperatureSource = "EC"`，与原版 LHM 不可用时的 EC 降级口径一致）；
//!   Tctl/Tdie 无只读 SMU 来源，以 EC TSR6 封装温度代理（见 `CpuSnapshot::TctlTdie` 注释）。
//! - VRM 温度/电压取 SMU PMTable SVI3（`smu::read_vrm`）；封装功耗取 RAPL MSR（`cpupower`）；
//!   逐核负载/频率走 NtQuery/GetSystemTimes。
//! - GPU 名称/驱动/显存/频率/温度/功耗/风扇%/PState/节流/PCIe/上限/风扇 RPM 来自 NVML。
//! - 内存条/物理硬盘/电池健康来自 WMI；内存/磁盘分区来自 Win32 API；风扇转速/充电阈值来自 WMI MiInterface 与 EC。
//! - 扩展传感器 `hardware_sensors` 仅用本轮已读到的真实值（EC TSR6..9 / PMTable SVI3 / NVML / RAPL /
//!   therm 只读 SSD·DDR5 温度）组装，结构对齐原版 `HardwareSensorGroup`
//!   （`Category`/`Name`/`Sensors[{Type,Name,Value}]`）。
//! - CPU 扩展温度走 `therm` 的安全只读接口：CCD1/CCD2（SMN 只读寄存器）、MaxVid（只读 MSR 逐核 VID
//!   取最大）、逐核温度=所属 CCD 的 Tdie 代理（AMD 不暴露真实逐核温度）；SSD 温度走存储只读 IOCTL，
//!   DDR5 内存条温度走 SMBus 只读扫描 SPD5118。全部只读，不写任何硬件寄存器。

use crate::{config, cpu, ec, firmware, hwinfo, nvml, smu, sys, win};
use serde::Serialize;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct CoreSensor {
    pub index: i32,
    pub clock_mhz: i32,
    pub load_percent: i32,
    pub temperature: i32,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct CpuSnapshot {
    pub name: String,
    pub cores: i32,
    pub threads: i32,
    pub base_freq_mhz: i32,
    pub usage: i32,
    pub frequency_mhz: i32,
    pub voltage: f64,
    pub temperature: i32,
    pub package_power: f64,
    pub temperature_source: String,
    pub tctl_tdie: f64,
    pub ccd1_temp: i32,
    pub ccd2_temp: i32,
    pub max_core_temp: i32,
    pub max_core_clock_mhz: i32,
    pub vcore: f64,
    pub max_vid: f64,
    pub soc_voltage: f64,
    pub profile_name: String,
    pub pl1: i32,
    pub pl2: i32,
    pub temp_wall: i32,
    pub max_frequency_mhz: u32,
    pub turbo: bool,
    pub ec_tsr6: i32,
    pub ec_tsr7: i32,
    pub ec_tsr8: i32,
    pub ec_tsr9: i32,
    /// EC 低段温度 0x8418..0x841B（布局在 TSR6..9 之前，按 TSR1..9 连续推断为 TSR2..TSR5）；无效为 -1
    pub ec_tsr2: i32,
    pub ec_tsr3: i32,
    pub ec_tsr4: i32,
    pub ec_tsr5: i32,
    /// EC 原生 CPU 温度计（MethodName.CPUThermometer=22）：TSR6 不可用时的 EC 后备温度源；无效为 -1
    pub ec_cpu_thermometer: i32,
    pub vrm_vdd_temp: f64,
    pub vrm_soc_temp: f64,
    pub vrm_misc_temp: f64,
    pub vrm_table_version: String,
    pub vrm_error: String,
    pub core_sensors: Vec<CoreSensor>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct GpuSnapshot {
    pub name: String,
    pub driver_version: String,
    pub memory_total: String,
    pub bus_width: String,
    pub utilization: f64,
    pub memory_utilization: f64,
    pub core_clock: f64,
    pub memory_clock: f64,
    pub temperature: f64,
    pub power_w: f64,
    pub fan_rpm: f64,
    pub memory_total_mb: f64,
    pub memory_used_mb: f64,
    pub memory_free_mb: f64,
    pub power_limit_w: f64,
    pub fan_percent: i32,
    pub pstate: i32,
    pub throttle: String,
    pub pcie_gen: i32,
    pub pcie_width: i32,
    pub max_sm_mhz: i32,
    pub max_mem_mhz: i32,
}

impl Default for GpuSnapshot {
    fn default() -> Self {
        Self {
            name: "N/A".to_string(),
            driver_version: "N/A".to_string(),
            memory_total: "N/A".to_string(),
            bus_width: "N/A".to_string(),
            utilization: 0.0,
            memory_utilization: 0.0,
            core_clock: 0.0,
            memory_clock: 0.0,
            temperature: 0.0,
            power_w: 0.0,
            fan_rpm: 0.0,
            memory_total_mb: 0.0,
            memory_used_mb: 0.0,
            memory_free_mb: 0.0,
            power_limit_w: 0.0,
            fan_percent: -1,
            pstate: -1,
            throttle: String::new(),
            pcie_gen: 0,
            pcie_width: 0,
            max_sm_mhz: 0,
            max_mem_mhz: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct MemoryStorage {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub percent: u32,
    pub available_bytes: u64,
    pub page_file_total_bytes: u64,
    pub page_file_used_bytes: u64,
    pub page_file_percent: u32,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct DiskVolume {
    pub name: String,
    pub label: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub percent: i32,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct StorageSnapshot {
    pub memory: MemoryStorage,
    pub disks: Vec<DiskVolume>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct PowerSnapshot {
    pub known: bool,
    pub on_ac: bool,
    pub has_battery: bool,
    pub battery_percent: u8,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct ChargeThreshold {
    pub enabled: bool,
    pub low: i32,
    pub high: i32,
    pub paused: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct FansSnapshot {
    pub cpu_rpm: i32,
    pub gpu_rpm: i32,
    pub cpu_percent: i32,
}

impl Default for FansSnapshot {
    fn default() -> Self {
        Self {
            cpu_rpm: 0,
            gpu_rpm: 0,
            cpu_percent: -1,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct Snapshot {
    pub timestamp: String,
    pub uptime: String,
    pub cpu: CpuSnapshot,
    pub gpu: GpuSnapshot,
    pub storage: StorageSnapshot,
    pub memory_modules: Vec<hwinfo::MemoryModuleInfo>,
    pub physical_disks: Vec<hwinfo::PhysicalDiskInfo>,
    pub hardware_sensors: Vec<serde_json::Value>,
    pub power: PowerSnapshot,
    pub battery_health: Option<hwinfo::BatteryHealth>,
    pub charge_threshold: ChargeThreshold,
    pub fans: FansSnapshot,
}

fn gpu_from_nvml(g: nvml::GpuRead) -> GpuSnapshot {
    let mem_total_mib = g.memory_total_bytes / (1024 * 1024);
    GpuSnapshot {
        name: if g.name.is_empty() { "N/A".into() } else { g.name.clone() },
        driver_version: if g.driver_version.is_empty() {
            "N/A".into()
        } else {
            g.driver_version.clone()
        },
        memory_total: if mem_total_mib > 0 {
            format!("{} MiB", mem_total_mib)
        } else {
            "N/A".into()
        },
        bus_width: if g.pcie_width > 0 {
            format!("x{}", g.pcie_width)
        } else {
            "N/A".into()
        },
        utilization: g.utilization as f64,
        memory_utilization: g.memory_utilization as f64,
        core_clock: g.core_clock_mhz as f64,
        memory_clock: g.memory_clock_mhz as f64,
        temperature: g.temperature as f64,
        power_w: (g.power_w * 10.0).round() / 10.0,
        fan_rpm: g.fan_rpm as f64,
        memory_total_mb: g.mem_total_mb,
        memory_used_mb: g.mem_used_mb,
        memory_free_mb: g.mem_free_mb,
        power_limit_w: (g.power_limit_w * 10.0).round() / 10.0,
        fan_percent: g.fan_percent,
        pstate: g.pstate,
        throttle: g.throttle,
        pcie_gen: g.pcie_gen as i32,
        pcie_width: g.pcie_width as i32,
        max_sm_mhz: g.max_sm_mhz as i32,
        max_mem_mhz: g.max_mem_mhz as i32,
    }
}

/// 有效温度范围（与原版/前端一致：<=0 或 >=150 视为不可用）。
fn temp_valid(v: f64) -> bool {
    v > 0.0 && v < 150.0
}

/// 原厂控制台风扇百分比口径（40 系满转 6000 RPM）：percent = round(rpm / 60)，范围 0..=100。
pub fn gpu_fan_percent_from_rpm(rpm: i32) -> i32 {
    if rpm <= 0 {
        return 0;
    }
    ((rpm as f64) / 60.0).round().clamp(0.0, 100.0) as i32
}

#[cfg(test)]
mod fan_pct_tests {
    use super::gpu_fan_percent_from_rpm;

    #[test]
    fn oem_fan_percent_matches_reference() {
        assert_eq!(gpu_fan_percent_from_rpm(1965), 33); // 原厂真机对照样本
        assert_eq!(gpu_fan_percent_from_rpm(2829), 47);
        assert_eq!(gpu_fan_percent_from_rpm(6000), 100);
        assert_eq!(gpu_fan_percent_from_rpm(0), 0);
        assert_eq!(gpu_fan_percent_from_rpm(-1), 0);
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// 组装一个扩展传感器组（对齐原版 `HardwareSensorGroup`：Category/Name/Sensors[{Type,Name,Value}]）。
/// 空组返回 None，避免前端出现无读数的空卡片。
fn hw_group(
    category: &str,
    group_name: &str,
    readings: Vec<(&str, &str, f64)>,
) -> Option<serde_json::Value> {
    let sensors: Vec<serde_json::Value> = readings
        .into_iter()
        .map(|(kind, name, value)| {
            serde_json::json!({
                "Type": kind,
                "Name": name,
                "Value": round2(value),
            })
        })
        .collect();
    if sensors.is_empty() {
        return None;
    }
    Some(serde_json::json!({
        "Category": category,
        "Name": group_name,
        "Sensors": sensors,
    }))
}

/// 扩展硬件传感器（原版由 LibreHardwareMonitor 提供的 `HardwareSensors`）。
///
/// 纯 Rust 只读路径没有 LHM，这里只复用本轮已经读到的真实值：
/// - Cpu：EC TSR6 封装温度、RAPL 封装功耗；
/// - Gpu：NVML 核心温度/负载/频率/功耗、EC 或 NVML 实测风扇 RPM；
/// - EmbeddedController：EC TSR6..TSR9 各热敏电阻温度（TSR6 即 CPU 温度来源）；
/// - Motherboard：PMTable SVI3 的 VRM VDD/SoC/MISC 温度与实测电压；
/// - Storage：`therm::storage_temps()` 的 SSD 复合温度（存储只读 IOCTL）；
/// - Memory：DDR5 SPD5118 温度（SMBus 只读扫描）。
///
/// 无有效读数的组直接省略，不填 0 占位或猜测值。
fn build_hardware_sensors(
    cpu_name: &str,
    ec_temps: (i32, i32, i32, i32),
    ec_aux_temps: (i32, i32, i32, i32),
    ec_thermometer: i32,
    vrm: &smu::VrmTelemetry,
    package_power: f64,
    gpu: &GpuSnapshot,
    gpu_ok: bool,
    storage: &crate::therm::StorageThermal,
) -> Vec<serde_json::Value> {
    let (ec6, ec7, ec8, ec9) = ec_temps;
    let mut groups: Vec<serde_json::Value> = Vec::new();

    // CPU：封装温度（EC TSR6）+ 封装功耗（PawnIO RAPL 差分）
    let mut cpu_readings: Vec<(&str, &str, f64)> = Vec::new();
    if temp_valid(ec6 as f64) {
        cpu_readings.push(("Temperature", "CPU Package", ec6 as f64));
    }
    if package_power > 0.0 && package_power < 400.0 {
        cpu_readings.push(("Power", "CPU Package", package_power));
    }
    if let Some(g) = hw_group("Cpu", cpu_name, cpu_readings) {
        groups.push(g);
    }

    // GPU：名称/字段与原版 LHM 的 GPU Core / GPU Memory / GPU Fan 对齐
    let mut gpu_readings: Vec<(&str, &str, f64)> = Vec::new();
    if temp_valid(gpu.temperature) {
        gpu_readings.push(("Temperature", "GPU Core", gpu.temperature));
    }
    if gpu_ok {
        // utilization 调用失败时 read_gpu 会保留默认 0，无法与空闲 0% 区分，只在 >0 时列出
        if gpu.utilization > 0.0 {
            gpu_readings.push(("Load", "GPU Core", gpu.utilization));
        }
        if gpu.core_clock > 0.0 {
            gpu_readings.push(("Clock", "GPU Core", gpu.core_clock));
        }
        if gpu.memory_clock > 0.0 {
            gpu_readings.push(("Clock", "GPU Memory", gpu.memory_clock));
        }
        if gpu.power_w > 0.0 && gpu.power_w < 1000.0 {
            gpu_readings.push(("Power", "GPU Power", gpu.power_w));
        }
    }
    // fan_rpm 可能已被 EC 实测值覆盖，两者都是真实转速
    if gpu.fan_rpm > 0.0 {
        gpu_readings.push(("Fan", "GPU Fan", gpu.fan_rpm));
    }
    let gpu_group_name = if gpu.name.is_empty() || gpu.name == "N/A" {
        "GPU"
    } else {
        gpu.name.as_str()
    };
    if let Some(g) = hw_group("Gpu", gpu_group_name, gpu_readings) {
        groups.push(g);
    }

    // EC 热敏电阻（原版 LHM 对应 EmbeddedController 分类）
    let mut ec_readings: Vec<(&str, &str, f64)> = Vec::new();
    for (label, t) in [
        ("EC TSR2", ec_aux_temps.0),
        ("EC TSR3", ec_aux_temps.1),
        ("EC TSR4", ec_aux_temps.2),
        ("EC TSR5", ec_aux_temps.3),
        ("EC TSR6", ec6),
        ("EC TSR7", ec7),
        ("EC TSR8", ec8),
        ("EC TSR9", ec9),
    ] {
        if temp_valid(t as f64) {
            ec_readings.push(("Temperature", label, t as f64));
        }
    }
    if temp_valid(ec_thermometer as f64) {
        ec_readings.push(("Temperature", "EC CPUThermometer", ec_thermometer as f64));
    }
    if let Some(g) = hw_group("EmbeddedController", "EC (Embedded Controller)", ec_readings) {
        groups.push(g);
    }

    // VRM：PMTable SVI3 供电实测（原版对应 Motherboard 扩展传感器）
    let mut vrm_readings: Vec<(&str, &str, f64)> = Vec::new();
    for (label, t) in [
        ("VRM VDD", vrm.vdd_temp),
        ("VRM SoC", vrm.soc_temp),
        ("VRM MISC", vrm.misc_temp),
    ] {
        if temp_valid(t) {
            vrm_readings.push(("Temperature", label, t));
        }
    }
    for (label, v) in [
        ("VDDCR_VDD", vrm.vdd_voltage),
        ("VDDCR_SOC", vrm.soc_voltage),
    ] {
        if (0.2..=2.5).contains(&v) {
            vrm_readings.push(("Voltage", label, v));
        }
    }
    if let Some(g) = hw_group("Motherboard", "VRM (PMTable SVI3)", vrm_readings) {
        groups.push(g);
    }

    // SSD：NVMe/SATA 复合温度（IOCTL_STORAGE_QUERY_PROPERTY 只读，多盘各成一组）
    for d in &storage.disks {
        if temp_valid(d.temp_c) {
            let name = if d.model.is_empty() {
                format!("PhysicalDrive{}", d.index)
            } else {
                d.model.clone()
            };
            let mut readings: Vec<(&str, &str, f64)> =
                vec![("Temperature", "Composite Temperature", d.temp_c)];
            if temp_valid(d.warn_c) {
                readings.push(("Temperature", "Warning Temperature", d.warn_c));
            }
            if temp_valid(d.crit_c) {
                readings.push(("Temperature", "Critical Temperature", d.crit_c));
            }
            if let Some(g) = hw_group("Storage", &name, readings) {
                groups.push(g);
            }
        }
    }

    // 内存条：DDR5 SPD5118 温度（SMBus 只读，每根 DIMM 一组）
    for m in &storage.dimms {
        if temp_valid(m.temp_c) {
            let name = format!("DIMM @0x{:02X}", m.addr);
            if let Some(g) = hw_group(
                "Memory",
                &name,
                vec![("Temperature", "DIMM Temperature", m.temp_c)],
            ) {
                groups.push(g);
            }
        }
    }

    groups
}

pub fn build(cfg: &config::Config) -> Snapshot {
    let id = cpu::identity();
    let cpu_name: String = if id.name.is_empty() {
        "Unknown CPU".into()
    } else {
        id.name
    };
    let usage = cpu::sample_usage();
    // 只读扩展温度：CCD1/2（SMN 寄存器）+ MaxVid（逐核只读 MSR），1.5s 缓存
    let cpu_thermal = crate::therm::cpu_thermal();

    let (ec6, ec7, ec8, ec9) = match ec::global() {
        Ok(e) => e.tsr_temps(),
        Err(_) => (-1, -1, -1, -1),
    };
    // EC 低段 TSR（0x8418..0x841B，推断 TSR2..TSR5）：v86 扫描实测有效（45/32/31/31），纯只读
    let (ec2, ec3, ec4, ec5) = match ec::global() {
        Ok(e) => e.tsr_aux_temps(),
        Err(_) => (-1, -1, -1, -1),
    };
    // EC 优先：CPU 封装温度先用 TSR6（EC 热电偶）；仅当 TSR6 无效时才探测 CPUThermometer(22)
    // （每次探测是一次 WMI 调用，TSR6 正常时不必要地每秒打一次）
    let ec_thermometer = if (1..150).contains(&ec6) {
        -1
    } else {
        firmware::get_cpu_thermometer()
            .ok()
            .map(|v| v as i32)
            .filter(|&v| (1..150).contains(&v))
            .unwrap_or(-1)
    };
    let (temperature, temperature_source) = if (1..150).contains(&ec6) {
        (ec6, "EC".to_string())
    } else if ec_thermometer > 0 {
        (ec_thermometer, "EC (CPUThermometer)".to_string())
    } else {
        (-1, String::new())
    };

    let vrm = smu::read_vrm();
    let package_power = crate::cpupower::package_power_w();
    let (gpu, gpu_ok) = match nvml::read_gpu(0) {
        Ok(g) => (gpu_from_nvml(g), true),
        Err(_) => (GpuSnapshot::default(), false),
    };

    let active = cfg
        .find_cpu_profile(&cfg.cpu.cpu_profile)
        .or_else(|| cfg.cpu.profiles.first());
    let (profile_name, pl1, pl2, temp_wall, max_freq, turbo) = match active {
        Some(p) => (
            p.name.clone(),
            p.cpu_long_power,
            p.cpu_short_power,
            p.cpu_temp_wall,
            p.cpu_max_frequency,
            p.cpu_turbo,
        ),
        None => (String::new(), 0, 0, 0, 0, true),
    };

    let core_total = usage.per_core.len();
    let core_sensors: Vec<CoreSensor> = usage
        .per_core
        .iter()
        .enumerate()
        .map(|(i, &load)| CoreSensor {
            index: i as i32,
            clock_mhz: usage.per_core_mhz.get(i).copied().unwrap_or(0) as i32,
            load_percent: load as i32,
            // AMD 不暴露真实逐核温度传感器：用核心所属 CCD 的 Tdie 代理（见 therm.rs 说明）
            temperature: crate::therm::core_temperature(i, core_total, cpu_thermal.ccd),
        })
        .collect();
    let max_core_temp = core_sensors
        .iter()
        .map(|c| c.temperature)
        .filter(|&t| t > 0)
        .max()
        .unwrap_or(0);
    let max_core_clock = usage.per_core_mhz.iter().copied().max().unwrap_or(0) as i32;

    let mem = sys::memory();
    let power = sys::power_status();

    // 风扇转速 (EC 方法 CPUGPUFanSpeed)；无权限/不支持时 0
    let fans_res = firmware::get_fan_speeds();
    let fans_ec_ok = fans_res.is_ok();
    let fans = match fans_res {
        Ok(f) => FansSnapshot {
            cpu_rpm: f.cpu_rpm,
            gpu_rpm: f.gpu_rpm,
            // 与 GPU 同口径：原厂 RPM/60 折算百分比（0 RPM 停转为 0%，读数异常越界为 -1）
            cpu_percent: if (0..6800).contains(&f.cpu_rpm) {
                gpu_fan_percent_from_rpm(f.cpu_rpm)
            } else {
                -1
            },
        },
        Err(_) => FansSnapshot::default(),
    };
    // GPU 风扇转速优先取 EC 实测 RPM，其次 NVML fan RPM
    let mut gpu = gpu;
    if fans.gpu_rpm > 0 {
        gpu.fan_rpm = fans.gpu_rpm as f64;
    }
    // GPU 风扇百分比：NVML 百分比接口有效优先；EC 控风笔记本（NVML GetNumFans=0）按原厂控制台口径 RPM/60 折算
    // （宝龙达 EC 无独立 PWM 占空比寄存器，实测 0x75B/0x75C 恒 0；0 RPM 停转时应显示 0% 而非 --）；
    // EC 转速不可用时再试 NVAPI CoolerSettings（部分台式卡兜底）。
    if !(0..=100).contains(&gpu.fan_percent) {
        if fans_ec_ok && (0..6800).contains(&fans.gpu_rpm) {
            gpu.fan_percent = gpu_fan_percent_from_rpm(fans.gpu_rpm);
        } else if let Some(duty) = crate::nvcurve::gpu_fan_duty_percent(None) {
            gpu.fan_percent = duty;
        }
    }

    let disks: Vec<DiskVolume> = sys::logical_disks()
        .into_iter()
        .map(|d| DiskVolume {
            name: d.name,
            label: d.label,
            total_bytes: d.total_bytes,
            used_bytes: d.used_bytes,
            percent: d.percent,
        })
        .collect();

    // 存储只读温度：SSD（Storage IOCTL）+ DDR5 内存条（SMBus SPD5118），2s 缓存
    let storage_thermal = crate::therm::storage_temps();
    // 扩展传感器：复用本轮已读到的真实值（CPU/GPU/EC/VRM/SSD/DDR5）
    let hardware_sensors = build_hardware_sensors(
        &cpu_name,
        (ec6, ec7, ec8, ec9),
        (ec2, ec3, ec4, ec5),
        ec_thermometer,
        &vrm,
        package_power,
        &gpu,
        gpu_ok,
        &storage_thermal,
    );

    Snapshot {
        timestamp: win::local_hms(),
        uptime: sys::uptime_text(),
        cpu: CpuSnapshot {
            name: cpu_name,
            cores: id.cores as i32,
            threads: id.threads as i32,
            base_freq_mhz: id.base_mhz as i32,
            usage: usage.usage as i32,
            frequency_mhz: usage.frequency_mhz as i32,
            voltage: vrm.vdd_voltage,
            temperature,
            package_power,
            temperature_source,
            // 只读路径无法从 SMU 邮箱读真实 Tctl/Tdie（不写 SMU/MSR），以唯一的封装级温度代理
            // （EC TSR6，TSR6 无效时 EC CPUThermometer）；与 TemperatureSource 语义一致，无效时为 0（界面显示 —）。
            tctl_tdie: if (1..150).contains(&temperature) { temperature as f64 } else { 0.0 },
            // CCD1/CCD2 温度：SMN 只读寄存器（只读接口拿不到时为 0 → 前端显示 —）
            ccd1_temp: cpu_thermal.ccd[0],
            ccd2_temp: cpu_thermal.ccd[1],
            // 最高核心温度 = 各核（所属 CCD Tdie 代理）最大值
            max_core_temp,
            max_core_clock_mhz: max_core_clock,
            vcore: vrm.vdd_voltage,
            // MaxVid：逐逻辑处理器只读 MSR 0xC0010293 CurCpuVid 换算后取最大（替代旧版 LHM 的 Core #N VID 聚合）
            max_vid: cpu_thermal.max_vid,
            soc_voltage: vrm.soc_voltage,
            profile_name,
            pl1,
            pl2,
            temp_wall,
            max_frequency_mhz: max_freq,
            turbo,
            ec_tsr6: ec6,
            ec_tsr7: ec7,
            ec_tsr8: ec8,
            ec_tsr9: ec9,
            ec_tsr2: ec2,
            ec_tsr3: ec3,
            ec_tsr4: ec4,
            ec_tsr5: ec5,
            ec_cpu_thermometer: ec_thermometer,
            vrm_vdd_temp: vrm.vdd_temp,
            vrm_soc_temp: vrm.soc_temp,
            vrm_misc_temp: vrm.misc_temp,
            vrm_table_version: if vrm.table_version > 0 {
                format!("0x{:08X}", vrm.table_version)
            } else {
                String::new()
            },
            vrm_error: vrm.error,
            core_sensors,
        },
        gpu,
        storage: StorageSnapshot {
            memory: MemoryStorage {
                total_bytes: mem.total_bytes,
                used_bytes: mem.used_bytes,
                percent: mem.load_percent,
                available_bytes: mem.available_bytes,
                page_file_total_bytes: mem.page_total_bytes,
                page_file_used_bytes: mem.page_used_bytes,
                page_file_percent: mem.page_percent,
            },
            disks,
        },
        memory_modules: hwinfo::memory_modules(),
        physical_disks: hwinfo::physical_disks(),
        hardware_sensors,
        power: PowerSnapshot {
            known: power.known,
            on_ac: power.on_ac,
            has_battery: power.has_battery,
            battery_percent: power.battery_percent,
        },
        battery_health: Some(hwinfo::battery_health()),
        charge_threshold: charge_threshold_cached(),
        fans,
    }
}

/// 充电阈值摘要（5s 缓存，对齐现版 BatteryController.GetChargeSummaryCached）。
fn charge_threshold_cached() -> ChargeThreshold {
    static CACHE: OnceLock<Mutex<Option<(Instant, ChargeThreshold)>>> = OnceLock::new();
    let lock = CACHE.get_or_init(|| Mutex::new(None));
    {
        let g = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, v)) = g.as_ref() {
            if at.elapsed() < Duration::from_secs(5) {
                return v.clone();
            }
        }
    }
    let (enabled, low, high, paused) = match ec::global() {
        Ok(e) => e.charge_summary(),
        Err(_) => (false, 0, 0, false),
    };
    let value = ChargeThreshold {
        enabled,
        low,
        high,
        paused,
    };
    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
    *g = Some((Instant::now(), value.clone()));
    value
}
