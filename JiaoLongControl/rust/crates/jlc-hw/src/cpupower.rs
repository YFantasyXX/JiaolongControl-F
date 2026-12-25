//! CPU 封装功耗（AMD RAPL MSR 能量计数差分）与电压（PMTable SVI3 遥测）。
//!
//! 功耗: PawnIO AMDFamily17.bin 模块读 MSR 0xC0010299 (RAPL 单位) 与 0xC001029B
//! (Package Energy Status)，按上次读数差分换算瓦特。读取不到时返回 0。
//! 电压: 由 smu::read_vrm() 解析 PMTable SVI3 块（+0x04 实测电压）。

use crate::pawnio::{self, PawnIo};
use crate::smu;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

const MSR_AMD_RAPL_PWR_UNIT: u64 = 0xC001_0299;
const MSR_AMD_PKG_ENERGY_STATUS: u64 = 0xC001_029B;

fn module() -> Result<&'static Mutex<PawnIo>, String> {
    struct ModState {
        good: Option<&'static Mutex<PawnIo>>,
        last_err: String,
        last_try: Instant,
    }
    static MOD: Mutex<Option<ModState>> = Mutex::new(None);
    let mut g = MOD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(st) = g.as_ref() {
        if let Some(m) = st.good {
            return Ok(m);
        }
        if st.last_try.elapsed() < std::time::Duration::from_secs(30) {
            return Err(st.last_err.clone());
        }
    }
    let res = (|| -> Result<Mutex<PawnIo>, String> {
        let path = pawnio::locate_module("AMDFamily17.bin")
            .ok_or_else(|| "未找到 AMDFamily17.bin 模块".to_string())?;
        let blob = std::fs::read(&path).map_err(|e| format!("读取 AMDFamily17.bin 失败: {e}"))?;
        PawnIo::open(&blob).map(Mutex::new)
    })();
    match res {
        Ok(m) => {
            let leaked: &'static Mutex<PawnIo> = Box::leak(Box::new(m));
            *g = Some(ModState { good: Some(leaked), last_err: String::new(), last_try: Instant::now() });
            Ok(leaked)
        }
        Err(e) => {
            *g = Some(ModState { good: None, last_err: e.clone(), last_try: Instant::now() });
            Err(e)
        }
    }
}

fn read_msr(msr: u64) -> Result<u64, String> {
    let m = module()?;
    let p = m.lock().unwrap_or_else(|e| e.into_inner());
    // 不同 PawnIO 模块版本 ABI 略有差异：按候选签名依次尝试
    let attempts: [(&str, &[u64], usize); 5] = [
        ("ioctl_read_msr", &[msr], 1),
        ("ioctl_read_msr", &[msr, 0], 1),
        ("msr_read", &[msr], 1),
        ("msr_read", &[msr], 2),
        ("ioctl_read_msr", &[msr], 2),
    ];
    let mut last = String::new();
    for (name, inputs, out_count) in attempts {
        match p.execute(name, inputs, out_count) {
            Ok(out) => {
                if let Some(&v) = out.first() {
                    return Ok(v);
                }
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

struct EnergyState {
    last_raw: u32,
    last_at: Instant,
    last_w: f64,
}

fn energy_state() -> &'static Mutex<Option<EnergyState>> {
    static ST: Mutex<Option<EnergyState>> = Mutex::new(None);
    &ST
}

fn energy_unit() -> f64 {
    static UNIT: OnceLock<f64> = OnceLock::new();
    *UNIT.get_or_init(|| match read_msr(MSR_AMD_RAPL_PWR_UNIT) {
        Ok(raw) => {
            let esu = ((raw >> 8) & 0x1F) as u32;
            if esu <= 30 {
                1.0 / ((1u64 << esu) as f64)
            } else {
                1.0 / 65536.0
            }
        }
        Err(_) => 1.0 / 65536.0,
    })
}

/// CPU 封装功耗（W）；首次采样间隔 120ms 建立基线，之后用差分。失败返回 0。
pub fn package_power_w() -> f64 {
    let Ok(raw64) = read_msr(MSR_AMD_PKG_ENERGY_STATUS) else {
        return 0.0;
    };
    let raw = (raw64 & 0xFFFF_FFFF) as u32;
    let now = Instant::now();
    let mut guard = energy_state().lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_mut() {
        None => {
            // 建立基线：短暂等待再读一次，直接得到首个有效功率
            drop(guard);
            std::thread::sleep(std::time::Duration::from_millis(120));
            let raw2 = match read_msr(MSR_AMD_PKG_ENERGY_STATUS) {
                Ok(v) => (v & 0xFFFF_FFFF) as u32,
                Err(_) => return 0.0,
            };
            let dt = 0.12;
            let delta = raw2.wrapping_sub(raw) as f64;
            let w = delta * energy_unit() / dt;
            let mut guard = energy_state().lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some(EnergyState {
                last_raw: raw2,
                last_at: Instant::now(),
                last_w: sanitize_power(w),
            });
            sanitize_power(w)
        }
        Some(st) => {
            let dt = now.duration_since(st.last_at).as_secs_f64();
            if dt < 0.15 {
                return st.last_w;
            }
            let delta = raw.wrapping_sub(st.last_raw) as f64;
            let w = sanitize_power(delta * energy_unit() / dt);
            st.last_raw = raw;
            st.last_at = now;
            st.last_w = w;
            w
        }
    }
}

fn sanitize_power(w: f64) -> f64 {
    if !w.is_finite() || w < 0.0 || w > 400.0 {
        // 计数器环绕或异常读
        if w.is_finite() && w < 0.0 {
            0.0
        } else {
            (w * 10.0).round() / 10.0
        }
    } else {
        (w * 10.0).round() / 10.0
    }
}

/// 只读读取任意 AMD MSR（供 therm.rs 读取逐核 CurCpuVid 等；与 RAPL 共用同一 PawnIO 模块句柄与锁）。
pub(crate) fn read_msr_raw(msr: u64) -> Result<u64, String> {
    read_msr(msr)
}

/// 只读读取 AMD SMN 寄存器（`AMDFamily17.bin` 的 `ioctl_read_smn`，固定地址由调用方常量提供）。
pub(crate) fn read_smn_raw(offset: u32) -> Result<u32, String> {
    let m = module()?;
    let p = m.lock().unwrap_or_else(|e| e.into_inner());
    let out = p.execute("ioctl_read_smn", &[offset as u64], 1)?;
    Ok((out.first().copied().unwrap_or(0) & 0xFFFF_FFFF) as u32)
}

/// 当前 CPU 电压（V）：PMTable SVI3 VDDCR_VDD 实测电压；不可用返回 0。
pub fn cpu_voltage_v() -> f64 {
    let v = smu::read_vrm();
    if v.vdd_voltage > 0.2 && v.vdd_voltage < 2.5 {
        (v.vdd_voltage * 1000.0).round() / 1000.0
    } else {
        0.0
    }
}
