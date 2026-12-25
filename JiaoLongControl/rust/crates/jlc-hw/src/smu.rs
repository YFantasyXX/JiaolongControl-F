//! Ryzen SMU 访问（PawnIO + RyzenSMU.bin）：
//! - 读 PMTable 中 SVI3 TFN 供电温度（VDDCR_VDD / VDDCR_SOC / VDD_MISC），1.5s 缓存
//! - 写接口完整移植 C# `RyzenSmuController`：按平台家族（AM5 / FP7+FP8 / FP7+FP8 Strix / FP6）
//!   选择邮箱地址与指令集（STAPM/FAST/SLOW/PPT、电流/EDC/温度墙、PBO/OC、Curve Optimizer）。
//!
//! 平台家族优先解析注册表 Identifier（"AMD64 Family 25 Model 97 Stepping 2"），品牌串兜底；默认 AM5。

use crate::{cpu, pawnio, win};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const SMU_POLL_LIMIT: usize = 8096;
const PM_TABLE_READ_BYTES: usize = 0x100;
const PM_CACHE_MS: u64 = 1500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmuFamily {
    Am5V1,       // Dragon Range / Raphael (家族 25, 型号 0x61)
    Fp7Fp8,      // Rembrandt / Phoenix / HawkPoint
    Fp7Fp8Strix, // Strix Point / Krackan Point / Strix Halo
    Fp6,         // Cezanne / Lucienne / Renoir
}

impl SmuFamily {
    fn is_fp(self) -> bool {
        !matches!(self, SmuFamily::Am5V1)
    }
    fn label(self) -> &'static str {
        match self {
            SmuFamily::Am5V1 => "AM5_V1",
            SmuFamily::Fp7Fp8 => "FP7_FP8",
            SmuFamily::Fp7Fp8Strix => "FP7_FP8_Strix",
            SmuFamily::Fp6 => "FP6",
        }
    }
}

/// 平台家族判定：注册表 Identifier（"AMD64 Family 25 Model 97 Stepping 2"）→ CPU 品牌串兜底。
pub fn detect_family() -> SmuFamily {
    if let Some(id) = win::reg_string(
        r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
        "Identifier",
    ) {
        // Identifier 形如 "AMD64 Family 25 Model 97 Stepping 2"（前缀数字 64 不是家族号），
        // 必须按 Family / Model 标签后的数字解析。
        let toks: Vec<&str> = id.split_whitespace().collect();
        let after = |key: &str| -> Option<u32> {
            let i = toks.iter().position(|t| t.eq_ignore_ascii_case(key))?;
            toks.get(i + 1)?.parse::<u32>().ok()
        };
        if let (Some(family), Some(model)) = (after("Family"), after("Model")) {
            match family {
                25 => match model {
                    0x61 => return SmuFamily::Am5V1, // Dragon Range / Raphael
                    0x74 | 0x44 | 0x11 => return SmuFamily::Fp7Fp8, // Phoenix / Rembrandt
                    0x50 | 0x90 => return SmuFamily::Fp6, // Cezanne / Lucienne / Renoir
                    _ => {}
                },
                26 => return SmuFamily::Fp7Fp8Strix, // Strix / Krackan
                _ => {}
            }
        }
    }
    let name = cpu::identity().name.to_ascii_lowercase();
    if name.contains("strix") || name.contains("ryzen ai") {
        SmuFamily::Fp7Fp8Strix
    } else if [
        "7040", "7035", "7015", "7735", "7745h", "7445h", "7640", "7840", "8840", "8845", "8945",
    ]
    .iter()
    .any(|s| name.contains(s))
    {
        SmuFamily::Fp7Fp8
    } else if [
        "5000", "4000", "5500", "5600", "5800", "5900", "7535", "7530",
    ]
    .iter()
    .any(|s| name.contains(s))
    {
        SmuFamily::Fp6
    } else {
        SmuFamily::Am5V1
    }
}

pub fn family_cached() -> SmuFamily {
    static F: OnceLock<SmuFamily> = OnceLock::new();
    *F.get_or_init(detect_family)
}

pub fn family_label() -> &'static str {
    family_cached().label()
}

fn global() -> Result<&'static Mutex<pawnio::PawnIo>, String> {
    static PAWNIO: OnceLock<Result<Mutex<pawnio::PawnIo>, String>> = OnceLock::new();
    match PAWNIO.get_or_init(|| {
        let path = pawnio::locate_module("RyzenSMU.bin")
            .ok_or_else(|| "缺少 Drivers/PawnIO/RyzenSMU.bin".to_string())?;
        let blob = std::fs::read(&path)
            .map_err(|e| format!("读取 RyzenSMU.bin 失败: {e}"))?;
        pawnio::PawnIo::open(&blob).map(Mutex::new)
    }) {
        Ok(m) => Ok(m),
        Err(e) => Err(e.clone()),
    }
}

#[derive(Debug, Clone)]
pub struct VrmTelemetry {
    pub table_version: u32,
    pub vdd_temp: f64,
    pub soc_temp: f64,
    pub misc_temp: f64,
    pub vdd_voltage: f64,
    pub soc_voltage: f64,
    pub error: String,
}

impl Default for VrmTelemetry {
    fn default() -> Self {
        Self {
            table_version: 0,
            vdd_temp: -1.0,
            soc_temp: -1.0,
            misc_temp: -1.0,
            vdd_voltage: 0.0,
            soc_voltage: 0.0,
            error: String::new(),
        }
    }
}

impl VrmTelemetry {
    pub fn supported(&self) -> bool {
        self.vdd_temp > 0.0 || self.soc_temp > 0.0 || self.misc_temp > 0.0
    }
}

fn clean_temp(v: f32) -> f64 {
    if v.is_nan() || v.is_infinite() || v <= 0.0 || v > 150.0 {
        -1.0
    } else {
        ((v as f64) * 10.0).round() / 10.0
    }
}

fn float_at(raw: &[u8], offset: usize) -> f32 {
    if offset + 4 <= raw.len() {
        f32::from_le_bytes([raw[offset], raw[offset + 1], raw[offset + 2], raw[offset + 3]])
    } else {
        f32::NAN
    }
}

fn u32_at(raw: &[u8], offset: usize) -> u32 {
    if offset + 4 <= raw.len() {
        u32::from_le_bytes([raw[offset], raw[offset + 1], raw[offset + 2], raw[offset + 3]])
    } else {
        0
    }
}

/// SVI3 轨道实测电压：优先按 float 解析（0.2~2.5V），否则按毫伏整数解析。
fn rail_voltage(raw: &[u8], offset: usize) -> f64 {
    let f = float_at(raw, offset) as f64;
    if f.is_finite() && (0.2..=2.5).contains(&f) {
        return ((f * 1000.0).round()) / 1000.0;
    }
    let u = u32_at(raw, offset);
    if (200..=2500).contains(&u) {
        return (u as f64) / 1000.0;
    }
    0.0
}

fn read_vrm_core() -> Result<VrmTelemetry, String> {
    // 与现版 ZenStates 共用全局 PCI 锁；拿不到锁仍继续（仅本进程串行，与 C# 一致）
    let _pci_guard = win::NamedMutex::acquire(r"Global\Access_PCI", 2000);

    let m = global()?;
    let p = m.lock().unwrap_or_else(|e| e.into_inner());

    let resolved = p.execute("ioctl_resolve_pm_table", &[], 2)?;
    let version = (resolved[0] & 0xFFFF_FFFF) as u32;
    let mut info = VrmTelemetry {
        table_version: version,
        ..Default::default()
    };
    if version == 0 {
        info.error = "PMTable 版本解析失败".to_string();
        return Ok(info);
    }
    let block: usize = if version == 0x540208 {
        0xBC
    } else if (0x540000..=0x5401FF).contains(&version) {
        0xB8
    } else {
        info.error = format!("未适配的 PMTable 版本 0x{version:08X}");
        return Ok(info);
    };

    p.execute("ioctl_update_pm_table", &[], 0)?;
    let qwords = p.execute("ioctl_read_pm_table", &[], PM_TABLE_READ_BYTES / 8)?;
    let mut raw = Vec::with_capacity(qwords.len() * 8);
    for w in &qwords {
        raw.extend_from_slice(&w.to_le_bytes());
    }

    const STRIDE: usize = 0x14;
    const TEMP_OFFSET: usize = 0x10;
    info.vdd_temp = clean_temp(float_at(&raw, block + TEMP_OFFSET));
    info.soc_temp = clean_temp(float_at(&raw, block + STRIDE + TEMP_OFFSET));
    info.misc_temp = clean_temp(float_at(&raw, block + STRIDE * 2 + TEMP_OFFSET));
    info.vdd_voltage = rail_voltage(&raw, block + 0x04);
    info.soc_voltage = rail_voltage(&raw, block + STRIDE + 0x04);
    if !info.supported() {
        info.error = "PMTable 中未读到有效 VRM 温度".to_string();
    }
    Ok(info)
}

/// 读取 VRM 温度（1.5s 缓存）。
pub fn read_vrm() -> VrmTelemetry {
    static CACHE: Mutex<Option<(Instant, VrmTelemetry)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, v)) = cache.as_ref() {
        if t.elapsed() < Duration::from_millis(PM_CACHE_MS) {
            return v.clone();
        }
    }
    let res = read_vrm_core().unwrap_or_else(|e| VrmTelemetry {
        error: e,
        ..Default::default()
    });
    *cache = Some((Instant::now(), res.clone()));
    res
}

// ===== SMU 写指令（按家族选择邮箱地址；与 C# RyzenSmuController.Send 对应） =====

fn mailbox(family: SmuFamily, is_mp1: bool) -> (u32, u32, u32) {
    match family {
        SmuFamily::Fp6 => {
            if is_mp1 {
                (0x3B10_528, 0x3B10_564, 0x3B10_998)
            } else {
                (0x3B10_A20, 0x3B10_A80, 0x3B10_A88)
            }
        }
        SmuFamily::Fp7Fp8 => {
            if is_mp1 {
                (0x3B10_528, 0x3B10_578, 0x3B10_998)
            } else {
                (0x3B10_A20, 0x3B10_A80, 0x3B10_A88)
            }
        }
        SmuFamily::Fp7Fp8Strix => {
            if is_mp1 {
                (0x3B10_928, 0x3B10_978, 0x3B10_998)
            } else {
                (0x3B10_A20, 0x3B10_A80, 0x3B10_A88)
            }
        }
        SmuFamily::Am5V1 => {
            if is_mp1 {
                (0x3B10_530, 0x3B10_57C, 0x3B10_9C4)
            } else {
                (0x3B10_524, 0x3B10_570, 0x3B10_A40)
            }
        }
    }
}

fn send_with_family(cmd: u32, arg: u32, is_mp1: bool, family: SmuFamily) -> Result<(), String> {
    let (addr_msg, addr_rsp, addr_arg) = mailbox(family, is_mp1);
    let m = global()?;
    let p = m.lock().unwrap_or_else(|e| e.into_inner());

    let mut rsp = 0u64;
    for _ in 0..SMU_POLL_LIMIT {
        rsp = p.execute("ioctl_read_smu_register", &[addr_rsp as u64], 1)?[0];
        if rsp != 0 {
            break;
        }
    }
    if rsp == 0 {
        return Err("SMU 忙碌超时".to_string());
    }
    p.execute("ioctl_write_smu_register", &[addr_rsp as u64, 0], 0)?;
    p.execute(
        "ioctl_write_smu_register",
        &[addr_arg as u64, arg as u64],
        0,
    )?;
    for i in 1..6u64 {
        p.execute(
            "ioctl_write_smu_register",
            &[addr_arg as u64 + i * 4, 0],
            0,
        )?;
    }
    p.execute(
        "ioctl_write_smu_register",
        &[addr_msg as u64, cmd as u64],
        0,
    )?;

    rsp = 0;
    for _ in 0..SMU_POLL_LIMIT {
        rsp = p.execute("ioctl_read_smu_register", &[addr_rsp as u64], 1)?[0];
        if rsp != 0 {
            break;
        }
    }
    match rsp {
        0 => Err("SMU 响应超时".to_string()),
        1 => Ok(()),
        0xFD => Err("SMU 条件不满足 (0xFD)".to_string()),
        0xFC => Err("SMU 指令被拒绝/繁忙 (0xFC)".to_string()),
        0xFE => Err("SMU 未知指令 (0xFE)".to_string()),
        x => Err(format!("SMU 错误码 0x{x:X}")),
    }
}

/// 向后兼容：默认家族下向 SMU 发一条命令并等待响应（CLI 调试）。
pub fn smu_send(cmd: u32, arg: u32, is_mp1: bool) -> Result<(), String> {
    send_with_family(cmd, arg, is_mp1, family_cached())
}

fn try_send(arg: u32, name: &str, cmds: &[(u32, bool)], family: SmuFamily) -> Result<(), String> {
    let mut last = "无可用指令".to_string();
    for &(cmd, is_mp1) in cmds {
        match send_with_family(cmd, arg, is_mp1, family) {
            Ok(()) => return Ok(()),
            Err(e) => last = e,
        }
    }
    Err(format!("{name} 设置失败: {last}"))
}

fn send_for_family(
    fp_cmd: u32,
    am5_cmd: u32,
    arg: u32,
    is_mp1: bool,
    family: SmuFamily,
) -> Result<(), String> {
    let cmd = if family.is_fp() { fp_cmd } else { am5_cmd };
    send_with_family(cmd, arg, is_mp1, family)
}

fn send_per_family(
    fp6: u32,
    fp7: u32,
    am5: u32,
    arg: u32,
    is_mp1: bool,
    family: SmuFamily,
) -> Result<(), String> {
    let cmd = match family {
        SmuFamily::Fp6 => fp6,
        SmuFamily::Fp7Fp8 | SmuFamily::Fp7Fp8Strix => fp7,
        SmuFamily::Am5V1 => am5,
    };
    send_with_family(cmd, arg, is_mp1, family)
}

fn u32_watts(watts: f64) -> u32 {
    (watts * 1000.0) as u32
}

// ===== Power Limits (PPT) =====

pub fn set_stapm_limit(watts: f64) -> Result<(), String> {
    let f = family_cached();
    let cmds: &[(u32, bool)] = if f.is_fp() {
        &[(0x14, true), (0x31, false)]
    } else {
        &[(0x4F, true)]
    };
    try_send(u32_watts(watts), "STAPM Limit", cmds, f)
}

pub fn set_stapm_time(seconds: u32) -> Result<(), String> {
    let f = family_cached();
    let cmds: &[(u32, bool)] = if f.is_fp() {
        &[(0x18, true), (0x36, false)]
    } else {
        &[(0x53, true)]
    };
    try_send(seconds, "STAPM Time", cmds, f)
}

pub fn set_fast_limit(watts: f64) -> Result<(), String> {
    let f = family_cached();
    let cmds: &[(u32, bool)] = if f.is_fp() {
        &[(0x15, true), (0x32, false)]
    } else {
        &[(0x3E, true)]
    };
    try_send(u32_watts(watts), "Fast Limit", cmds, f)
}

pub fn set_slow_limit(watts: f64) -> Result<(), String> {
    let f = family_cached();
    let cmds: &[(u32, bool)] = if f.is_fp() {
        &[(0x16, true), (0x33, false)]
    } else {
        &[(0x5F, true), (0xCB, false)]
    };
    try_send(u32_watts(watts), "Slow Limit", cmds, f)
}

pub fn set_slow_time(seconds: u32) -> Result<(), String> {
    let f = family_cached();
    let cmds: &[(u32, bool)] = if f.is_fp() {
        &[(0x17, true), (0x35, false)]
    } else {
        &[(0x60, true)]
    };
    try_send(seconds, "Slow Time", cmds, f)
}

pub fn set_ppt_limit_rsmu(watts: f64) -> Result<(), String> {
    let f = family_cached();
    send_per_family(0x33, 0x31, 0x56, u32_watts(watts), false, f)
}

// ===== Current & Temp Limits =====

pub fn set_vrm_current_mp1(milliamps: u32) -> Result<(), String> {
    let f = family_cached();
    send_for_family(0x1A, 0x3C, milliamps, true, f)
}

pub fn set_vrm_current_rsmu(milliamps: u32) -> Result<(), String> {
    let f = family_cached();
    send_for_family(0x38, 0x57, milliamps, false, f)
}

pub fn set_edc_limit_mp1(milliamps: u32) -> Result<(), String> {
    let f = family_cached();
    send_for_family(0x1C, 0x3D, milliamps, true, f)
}

pub fn set_edc_limit_rsmu(milliamps: u32) -> Result<(), String> {
    let f = family_cached();
    send_for_family(0x3A, 0x58, milliamps, false, f)
}

pub fn set_temp_limit_mp1(celsius: u32) -> Result<(), String> {
    let f = family_cached();
    send_for_family(0x19, 0x3F, celsius, true, f)
}

pub fn set_temp_limit_rsmu(celsius: u32) -> Result<(), String> {
    let f = family_cached();
    send_for_family(0x37, 0x59, celsius, false, f)
}

// ===== PBO & Overclocking =====

pub fn set_pbo_scalar(value: u32) -> Result<(), String> {
    let f = family_cached();
    send_per_family(0x3F, 0x3E, 0x5B, value, false, f)
}

pub fn set_oc_clk(mhz: i32) -> Result<(), String> {
    let f = family_cached();
    send_for_family(0x19, 0x5F, mhz as u32, false, f)
}

pub fn set_per_core_oc_clk(core_idx: u32, mhz: u32) -> Result<(), String> {
    let f = family_cached();
    send_for_family(0x1A, 0x60, (core_idx << 8) | (mhz & 0xFF), false, f)
}

pub fn set_oc_volt(millivolts: u32) -> Result<(), String> {
    let f = family_cached();
    send_for_family(0x1B, 0x61, millivolts, false, f)
}

pub fn enable_oc() -> Result<(), String> {
    let f = family_cached();
    send_for_family(0x17, 0x5D, 0, false, f)
}

pub fn disable_oc() -> Result<(), String> {
    let f = family_cached();
    send_for_family(0x18, 0x5E, 0, false, f)
}

// ===== Curve Optimizer =====

pub fn set_curve_optimizer_all(value: i32) -> Result<(), String> {
    let f = family_cached();
    let arg = value as u32 & 0x000F_FFFF;
    let cmds: &[(u32, bool)] = match f {
        SmuFamily::Fp6 => &[(0x55, true), (0xB1, false)],
        SmuFamily::Fp7Fp8 | SmuFamily::Fp7Fp8Strix => &[(0x4C, true), (0x5D, false)],
        SmuFamily::Am5V1 => &[(0x36, true), (0x07, false)],
    };
    try_send(arg, "Curve Optimizer All", cmds, f)
}

pub fn set_curve_optimizer_per_core(core_idx: u32, value: i32) -> Result<(), String> {
    let f = family_cached();
    let margin_arg = ((if value < 0 { 0x0010_0000 } else { 0 }) + value) as u32 & 0xFFFF;
    let arg = match f {
        SmuFamily::Fp6 | SmuFamily::Fp7Fp8 | SmuFamily::Fp7Fp8Strix => {
            (core_idx << 20) | (value as u32 & 0x000F_FFFF)
        }
        SmuFamily::Am5V1 => (((core_idx / 8) << 28) | ((core_idx % 8) << 20)) | margin_arg,
    };
    let cmds: &[(u32, bool)] = match f {
        SmuFamily::Fp6 => &[(0x54, true), (0x52, false)],
        SmuFamily::Fp7Fp8 | SmuFamily::Fp7Fp8Strix => &[(0x4B, true), (0x53, false)],
        SmuFamily::Am5V1 => &[(0x35, true), (0x06, false)],
    };
    try_send(arg, "Curve Optimizer Per Core", cmds, f)
}
