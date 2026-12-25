//! WMI 只读硬件信息：内存条、物理硬盘、电池健康（对齐现版 SensorController / BatteryController 的口径）。
//!
//! 静态信息（内存条/硬盘）进程内缓存 5 分钟；电池健康 5 秒缓存，且记录本次运行内满充容量最高值
//! （满充容量由电量计动态学习，单次读数会偏低，现版同样做 running max）。

use crate::wmi::{self, Wmi, WmiValue};
use serde::Serialize;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct MemoryModuleInfo {
    pub slot: String,
    pub capacity_gb: f64,
    pub speed_mhz: i32,
    pub configured_mhz: i32,
    pub manufacturer: String,
    pub part_number: String,
    pub memory_type: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct PhysicalDiskInfo {
    pub model: String,
    pub size_gb: f64,
    pub interface_type: String,
    pub media_type: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct BatteryHealth {
    pub supported: bool,
    pub designed_capacity_mwh: u64,
    pub full_charged_capacity_mwh: u64,
    pub raw_full_charged_capacity_mwh: u64,
    pub health_percent: i32,
    pub cycle_count: i32,
    pub voltage_mv: i64,
    pub charge_rate_mw: i64,
    pub discharge_rate_mw: i64,
    pub power_online: bool,
    pub error: String,
}

fn memory_type_name(code: i32) -> String {
    match code {
        20 => "DDR".to_string(),
        21 => "DDR2".to_string(),
        24 => "DDR3".to_string(),
        26 | 27 => "DDR4".to_string(),
        30 => "LPDDR4".to_string(),
        34 => "DDR5".to_string(),
        35 => "LPDDR5".to_string(),
        c if c > 0 => format!("类型 {c}"),
        _ => String::new(),
    }
}

/// 读内存条规格（Win32_PhysicalMemory）。失败返回空数组（现版同样仅记录警告）。
pub fn memory_modules() -> Vec<MemoryModuleInfo> {
    static CACHE: OnceLock<Mutex<Option<(Instant, Vec<MemoryModuleInfo>)>>> = OnceLock::new();
    let lock = CACHE.get_or_init(|| Mutex::new(None));
    {
        let g = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, list)) = g.as_ref() {
            if !list.is_empty() || at.elapsed() < Duration::from_secs(60) {
                return list.clone();
            }
        }
    }

    let mut list = Vec::new();
    let _ = wmi::with_session("root\\cimv2", |wmi| -> Result<(), String> {
        let rows = wmi.query(
            "SELECT DeviceLocator, Capacity, Speed, ConfiguredClockSpeed, Manufacturer, PartNumber, SMBIOSMemoryType FROM Win32_PhysicalMemory",
            &[
                "DeviceLocator",
                "Capacity",
                "Speed",
                "ConfiguredClockSpeed",
                "Manufacturer",
                "PartNumber",
                "SMBIOSMemoryType",
            ],
        )?;
        for row in rows {
            let cap_bytes = row.u64("Capacity").unwrap_or(0) as f64;
            let cap_gb = (cap_bytes / (1024.0 * 1024.0 * 1024.0) * 10.0).round() / 10.0;
            let speed = row.i64("Speed").unwrap_or(0) as i32;
            let configured = row.i64("ConfiguredClockSpeed").unwrap_or(0) as i32;
            let type_code = row.i64("SMBIOSMemoryType").unwrap_or(0) as i32;
            list.push(MemoryModuleInfo {
                slot: row.text("DeviceLocator"),
                capacity_gb: cap_gb,
                speed_mhz: if speed > 0 { speed } else { configured },
                configured_mhz: configured,
                manufacturer: row.text("Manufacturer"),
                part_number: row.text("PartNumber"),
                memory_type: memory_type_name(type_code),
            });
        }
        Ok(())
    });
    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
    *g = Some((Instant::now(), list.clone()));
    list
}

/// 读物理硬盘型号/容量（Win32_DiskDrive）。
pub fn physical_disks() -> Vec<PhysicalDiskInfo> {
    static CACHE: OnceLock<Mutex<Option<(Instant, Vec<PhysicalDiskInfo>)>>> = OnceLock::new();
    let lock = CACHE.get_or_init(|| Mutex::new(None));
    {
        let g = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, list)) = g.as_ref() {
            if !list.is_empty() || at.elapsed() < Duration::from_secs(60) {
                return list.clone();
            }
        }
    }

    let mut list = Vec::new();
    let _ = wmi::with_session("root\\cimv2", |wmi| -> Result<(), String> {
        let rows = wmi.query(
            "SELECT Model, Size, InterfaceType, MediaType FROM Win32_DiskDrive",
            &["Model", "Size", "InterfaceType", "MediaType"],
        )?;
        for row in rows {
            let size = row.u64("Size").unwrap_or(0);
            if size == 0 {
                continue;
            }
            let size_gb = ((size as f64) / (1024.0 * 1024.0 * 1024.0) * 10.0).round() / 10.0;
            list.push(PhysicalDiskInfo {
                model: row.text("Model"),
                size_gb,
                interface_type: row.text("InterfaceType"),
                media_type: row.text("MediaType"),
            });
        }
        Ok(())
    });
    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
    *g = Some((Instant::now(), list.clone()));
    list
}

fn query_single_u64(wmi: &Wmi, class: &str, prop: &str) -> u64 {
    let wql = format!("SELECT {prop} FROM {class}");
    match wmi.query(&wql, &[prop]) {
        Ok(rows) => rows
            .first()
            .and_then(|r| r.get(prop))
            .and_then(|v| match v {
                WmiValue::Int(i) => Some((*i).max(0) as u64),
                WmiValue::Float(f) => Some((*f).max(0.0) as u64),
                WmiValue::Text(s) => s.trim().parse::<u64>().ok(),
                _ => None,
            })
            .unwrap_or(0),
        Err(_) => 0,
    }
}

/// 电池健康（root\WMI 电池类，不访问 EC，只读）。5 秒缓存。
pub fn battery_health() -> BatteryHealth {
    static CACHE: OnceLock<Mutex<Option<(Instant, BatteryHealth)>>> = OnceLock::new();
    static MAX_FULL_MWH: OnceLock<Mutex<u64>> = OnceLock::new();
    let lock = CACHE.get_or_init(|| Mutex::new(None));
    {
        let g = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, h)) = g.as_ref() {
            if at.elapsed() < Duration::from_secs(5) {
                return h.clone();
            }
        }
    }

    let health = read_battery_health(MAX_FULL_MWH.get_or_init(|| Mutex::new(0)));
    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
    *g = Some((Instant::now(), health.clone()));
    health
}

fn read_battery_health(max_full_lock: &Mutex<u64>) -> BatteryHealth {
    let mut h = BatteryHealth {
        cycle_count: -1,
        voltage_mv: -1,
        charge_rate_mw: -1,
        discharge_rate_mw: -1,
        ..Default::default()
    };
    let queried = wmi::with_session("root\\WMI", |wmi| -> Result<(u64, u64, i32, i64, i64, i64, bool), String> {
        let designed = query_single_u64(wmi, "BatteryStaticData", "DesignedCapacity");
        let full_raw = query_single_u64(wmi, "BatteryFullChargedCapacity", "FullChargedCapacity");
        let mut cycle = -1i32;
        if let Ok(rows) = wmi.query("SELECT CycleCount FROM BatteryCycleCount", &["CycleCount"]) {
            if let Some(c) = rows.first().and_then(|r| r.i64("CycleCount")) {
                cycle = c as i32;
            }
        }
        let (mut volt, mut chg, mut dis, mut online) = (-1i64, -1i64, -1i64, false);
        if let Ok(rows) = wmi.query(
            "SELECT Voltage, ChargeRate, DischargeRate, PowerOnline FROM BatteryStatus",
            &["Voltage", "ChargeRate", "DischargeRate", "PowerOnline"],
        ) {
            if let Some(r) = rows.first() {
                volt = r.i64("Voltage").unwrap_or(-1);
                chg = r.i64("ChargeRate").unwrap_or(-1);
                dis = r.i64("DischargeRate").unwrap_or(-1);
                online = r.bool("PowerOnline").unwrap_or(false);
            }
        }
        Ok((designed, full_raw, cycle, volt, chg, dis, online))
    });
    let (designed, full_raw, cycle, volt, chg, dis, online) = match queried {
        Ok(v) => v,
        Err(e) => {
            h.error = format!("WMI 不可用: {e}");
            return h;
        }
    };
    h.cycle_count = cycle;
    h.voltage_mv = volt;
    h.charge_rate_mw = chg;
    h.discharge_rate_mw = dis;
    h.power_online = online;

    let supported = designed > 0 && full_raw > 0;
    h.supported = supported;
    h.designed_capacity_mwh = designed;
    h.raw_full_charged_capacity_mwh = full_raw;

    if supported {
        let mut max_full = max_full_lock.lock().unwrap_or_else(|e| e.into_inner());
        if full_raw > *max_full {
            *max_full = full_raw;
        }
        let full = *max_full;
        drop(max_full);
        h.full_charged_capacity_mwh = full;
        h.health_percent = ((100.0 * full as f64 / designed as f64).round() as i32).min(100);
        h.error = String::new();
    } else {
        h.full_charged_capacity_mwh = 0;
        h.health_percent = -1;
        h.error = "系统未提供设计容量/满充容量（可能未安装电池驱动或为虚拟机）".to_string();
    }
    h
}
