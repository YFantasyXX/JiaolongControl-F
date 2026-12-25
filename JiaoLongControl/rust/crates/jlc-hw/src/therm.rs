//! 额外温度模块的安全只读接口（补齐逐核温度 / CCD / MaxVid / SSD·内存温度）：
//!
//! - **CCD1 · CCD2 温度**：AMD SMN 只读寄存器（PawnIO `AMDFamily17.bin` → `ioctl_read_smn`）。
//!   Model `0x61`（Raphael / Dragon Range）与 `0x44`（Granite Ridge）基址 `0x0005_9B08`，其余 Zen 基址
//!   `0x0005_9954`，每个 CCD 步进 `0x4`；解码 `(raw & 0xFFF) * 0.125 - 305`（要求 bit11 有效位，
//!   结果 1..125°C），与 LibreHardwareMonitor `Amd17Cpu` / k10temp 一致。
//! - **MaxVid**：逐逻辑处理器只读 MSR `0xC001_0293`（Hardware P-State Status）的 `CurCpuVid[21:14]`，
//!   换算 `V = 1.550 - 0.00625 * VID`，取全核最大值（与旧版 LHM `Core #N VID` 取 max 的口径一致）。
//!   仅 `ReadMsr`，不写 MSR；切换线程亲和性读取后恢复原掩码。
//! - **逐核温度**：Zen4 不对外暴露真实逐核温度传感器（AMD 仅有封装 / 每 CCD Tdie）；这里按核心所属
//!   CCD 用对应 CCD 温度代理（12 核 = 前 6 核 CCD0、后 6 核 CCD1；仅读到单个 CCD 时统一取 CCD0），
//!   与 `extras::core_topology` 的分组口径一致，不伪造独立数值。
//! - **SSD 温度**：`IOCTL_STORAGE_QUERY_PROPERTY(StorageDeviceTemperatureProperty)`；只读句柄
//!   （`dwDesiredAccess = 0`），普通权限可用，读取各 `\\.\PhysicalDriveN` 的复合温度。
//! - **DDR5 内存条温度**：PawnIO `SmbusPIIX4.bin` 的 `ioctl_smbus_xfer` 只读扫描 SMBus
//!   （0x50..0x57）上的 SPD5118 Hub：校验设备类型 `0x00/0x01 = 0x51/0x18`、`0x05` bit1 支持测温、
//!   `0x1A == 0` 测温使能、`0x0B & 0x07 == 0`（当前页为 0，**不写 MR11 切页**），再读字寄存器
//!   `0x31`；解码为 0.0625°C 步进、bit12 符号位（负温 = `(raw & 0xFFF) * 0.0625 - 256`）。
//!
//! 所有路径只做读取：地址/命令/寄存器全部为编译期常量，不接受外部输入；不做任何硬件写入。
//! 结果短时缓存（CPU 1.5s / 存储 2s），PawnIO 打开失败按 30s 退避（与 `cpupower.rs` 一致）。

use crate::cpupower;
use crate::pawnio::{self, PawnIo};
use crate::win;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const CPU_THERM_TTL: Duration = Duration::from_millis(1500);
const STORAGE_TTL: Duration = Duration::from_millis(2000);
const PAWNIO_RETRY: Duration = Duration::from_secs(30);

const MSR_HARDWARE_PSTATE_STATUS: u64 = 0xC001_0293;

// SMN 温度寄存器（只读）
const CCD1_TEMP_RAPHAEL: u32 = 0x0005_9B08; // model 0x61 / 0x44
const CCD1_TEMP_LEGACY: u32 = 0x0005_9954; // 其它 Zen

// 存储 IOCTL（只读）
const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x0002_D1400;
const STORAGE_DEVICE_PROPERTY: u32 = 0;
const STORAGE_DEVICE_TEMPERATURE_PROPERTY: u32 = 52;
const FILE_SHARE_READ: u32 = 0x1;
const FILE_SHARE_WRITE: u32 = 0x2;
const FILE_SHARE_DELETE: u32 = 0x4;
const OPEN_EXISTING: u32 = 3;

// SMBus（I2C smbus 协议常量，与 Linux i2c.h / RAMSPDToolkit 一致）
const SMBUS_READ: u64 = 1;
const SMBUS_BYTE_DATA: u64 = 2;
const SMBUS_WORD_DATA: u64 = 3;

// DDR5 SPD5118 Hub 只读寄存器
const SPD_DEVICE_TYPE_MOST: u8 = 0x00;
const SPD_DEVICE_TYPE_LEAST: u8 = 0x01;
const SPD_DEVICE_CAPABILITY: u8 = 0x05;
const SPD_VIRTUAL_PAGE: u8 = 0x0B;
const SPD_THERMAL_SENSOR_ENABLED: u8 = 0x1A;
const SPD_TEMPERATURE: u8 = 0x31;
const SPD_TYPE_MOST_EXPECTED: u8 = 0x51;
const SPD_TYPE_LEAST_EXPECTED: u8 = 0x18;

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThread() -> win::Handle;
    fn SetThreadAffinityMask(h_thread: win::Handle, dw_thread_affinity_mask: usize) -> usize;
    fn CreateFileW(
        lp_file_name: *const u16,
        dw_desired_access: u32,
        dw_share_mode: u32,
        lp_security_attributes: *mut c_void,
        dw_creation_disposition: u32,
        dw_flags_and_attributes: u32,
        h_template_file: win::Handle,
    ) -> win::Handle;
    fn DeviceIoControl(
        h_device: win::Handle,
        dw_io_control_code: u32,
        lp_in_buffer: *mut c_void,
        n_in_buffer_size: u32,
        lp_out_buffer: *mut c_void,
        n_out_buffer_size: u32,
        lp_bytes_returned: *mut u32,
        lp_overlapped: *mut c_void,
    ) -> i32;
}

// ─────────────────────────────────────────── CPU: CCD / MaxVid / 逐核

#[derive(Debug, Clone, Default)]
pub struct CpuThermal {
    /// `[CCD1, CCD2]`（°C，无效 0）
    pub ccd: [i32; 2],
    /// 全核 VID 最大值（V，无效 0.0）
    pub max_vid: f64,
}

#[derive(Debug, Clone, Default)]
pub struct DiskTemp {
    pub index: u32,
    pub model: String,
    pub temp_c: f64,
    pub warn_c: f64,
    pub crit_c: f64,
}

#[derive(Debug, Clone, Default)]
pub struct DimmTemp {
    pub port: u8,
    pub addr: u8,
    pub temp_c: f64,
}

#[derive(Debug, Clone, Default)]
pub struct StorageThermal {
    pub disks: Vec<DiskTemp>,
    pub dimms: Vec<DimmTemp>,
}

fn parse_identifier(id: &str) -> Option<(u32, u32)> {
    let toks: Vec<&str> = id.split_whitespace().collect();
    let after = |key: &str| -> Option<u32> {
        let i = toks.iter().position(|t| t.eq_ignore_ascii_case(key))?;
        toks.get(i + 1)?.parse::<u32>().ok()
    };
    Some((after("Family")?, after("Model")?))
}

fn cpu_model() -> Option<(u32, u32)> {
    static MODEL: OnceLock<Option<(u32, u32)>> = OnceLock::new();
    *MODEL.get_or_init(|| {
        let id = win::reg_string(
            r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
            "Identifier",
        )?;
        parse_identifier(&id)
    })
}

/// CCD 原始寄存器 → 摄氏度。要求有效位 bit11 置位（k10temp `ZEN_CCD_TEMP_VALID`）。
fn decode_ccd_temp(raw: u32) -> Option<i32> {
    if raw & 0x800 == 0 {
        return None;
    }
    let t = ((raw & 0xFFF) as f64) * 0.125 - 305.0;
    if (1.0..125.0).contains(&t) {
        Some(t.round() as i32)
    } else {
        None
    }
}

fn read_ccd_temps() -> [i32; 2] {
    let model = cpu_model().map(|(_, m)| m).unwrap_or(0);
    let base = if model == 0x61 || model == 0x44 {
        CCD1_TEMP_RAPHAEL
    } else {
        CCD1_TEMP_LEGACY
    };
    let mut out = [0i32; 2];
    for i in 0..2u32 {
        if let Ok(raw) = cpupower::read_smn_raw(base + i * 4) {
            if let Some(t) = decode_ccd_temp(raw) {
                out[i as usize] = t;
            }
        }
    }
    out
}

/// Per-CPU VID 编码 → 请求电压（V），对齐 LHM `Core.UpdateSensors`。
fn vid_to_volts(vid: u8) -> f64 {
    1.550 - 0.00625 * vid as f64
}

/// 逐逻辑处理器只读 MSR 0xC0010293 取 CurCpuVid，返回全核最大 VID 电压。
fn read_max_vid() -> f64 {
    let threads = std::thread::available_parallelism()
        .map(|v| v.get())
        .unwrap_or(1)
        .min(64);
    if threads == 0 {
        return 0.0;
    }
    let mut best = 0.0f64;
    let mut consider = |v: f64| -> f64 {
        if (0.30..1.56).contains(&v) && v > best {
            best = v;
        }
        best
    };
    unsafe {
        let thread = GetCurrentThread();
        let prev = SetThreadAffinityMask(thread, 1);
        if prev == 0 {
            // 无法切换线程亲和性：只在当前 CPU 读一次（不改变亲和性）
            if let Ok(raw) = cpupower::read_msr_raw(MSR_HARDWARE_PSTATE_STATUS) {
                let eax = (raw & 0xFFFF_FFFF) as u32;
                consider(vid_to_volts(((eax >> 14) & 0xFF) as u8));
            }
        } else {
            for cpu_idx in 0..threads {
                if SetThreadAffinityMask(thread, 1usize << cpu_idx) == 0 {
                    continue;
                }
                if let Ok(raw) = cpupower::read_msr_raw(MSR_HARDWARE_PSTATE_STATUS) {
                    let eax = (raw & 0xFFFF_FFFF) as u32;
                    consider(vid_to_volts(((eax >> 14) & 0xFF) as u8));
                }
            }
            SetThreadAffinityMask(thread, prev);
        }
    }
    if best > 0.0 {
        (best * 1000.0).round() / 1000.0
    } else {
        0.0
    }
}

/// 逐核温度代理：按核心所属 CCD 取对应 Tdie；仅一个 CCD 有效时全核取 CCD0。
pub fn core_temperature(index: usize, total_cores: usize, ccd: [i32; 2]) -> i32 {
    if ccd[0] <= 0 && ccd[1] <= 0 {
        return 0;
    }
    if ccd[1] > 0 && total_cores >= 8 && total_cores % 2 == 0 {
        let half = total_cores / 2;
        if index < half {
            ccd[0]
        } else {
            ccd[1]
        }
    } else if ccd[0] > 0 {
        ccd[0]
    } else {
        ccd[1]
    }
}

/// CPU 额外只读温度（CCD1/2 + MaxVid），1.5 秒缓存。
pub fn cpu_thermal() -> CpuThermal {
    static CACHE: Mutex<Option<(Instant, CpuThermal)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, v)) = cache.as_ref() {
        if at.elapsed() < CPU_THERM_TTL {
            return v.clone();
        }
    }
    let value = CpuThermal {
        ccd: read_ccd_temps(),
        max_vid: read_max_vid(),
    };
    *cache = Some((Instant::now(), value.clone()));
    value
}

// ─────────────────────────────────────────── 存储: SSD (Storage IOCTL)

fn cstr_at(buf: &[u8], off: usize) -> String {
    if off == 0 || off >= buf.len() {
        return String::new();
    }
    let end = buf[off..]
        .iter()
        .position(|&b| b == 0)
        .map(|p| off + p)
        .unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[off..end]).trim().to_string()
}

fn query_storage_property(handle: win::Handle, prop_id: u32, out: &mut [u8]) -> Option<usize> {
    let mut input = [0u8; 12];
    input[0..4].copy_from_slice(&prop_id.to_le_bytes());
    // QueryType = PropertyStandardQuery(0)；其余 AdditionalParameters 置 0
    let mut ret = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            input.as_mut_ptr() as *mut c_void,
            input.len() as u32,
            out.as_mut_ptr() as *mut c_void,
            out.len() as u32,
            &mut ret,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        None
    } else {
        Some((ret as usize).min(out.len()))
    }
}

fn parse_disk_model(desc: &[u8]) -> String {
    if desc.len() < 36 {
        return String::new();
    }
    let u32_at = |off: usize| -> usize {
        u32::from_le_bytes([desc[off], desc[off + 1], desc[off + 2], desc[off + 3]]) as usize
    };
    let vendor = cstr_at(desc, u32_at(12));
    let product = cstr_at(desc, u32_at(16));
    let rev = cstr_at(desc, u32_at(20));
    let mut name = match (vendor.is_empty(), product.is_empty()) {
        (true, true) => String::new(),
        (true, false) => product,
        (false, true) => vendor,
        (false, false) => format!("{vendor} {product}"),
    };
    if !rev.is_empty() && !name.is_empty() {
        name.push_str(&format!(" ({rev})"));
    }
    name
}

/// 解析 `STORAGE_TEMPERATURE_DATA_DESCRIPTOR` → (当前温度, 警告上限, 临界上限)。
fn parse_temp_descriptor(out: &[u8]) -> Option<(f64, f64, f64)> {
    if out.len() < 24 {
        return None;
    }
    let crit = i16::from_le_bytes([out[8], out[9]]) as f64;
    let warn = i16::from_le_bytes([out[10], out[11]]) as f64;
    let count = u16::from_le_bytes([out[12], out[13]]) as usize;
    if count == 0 {
        return None;
    }
    let mut temp: Option<f64> = None;
    for i in 0..count.min(8) {
        let off = 24 + i * 16;
        if off + 16 > out.len() {
            break;
        }
        let idx = u16::from_le_bytes([out[off], out[off + 1]]);
        let t = i16::from_le_bytes([out[off + 2], out[off + 3]]) as f64;
        if !(1.0..=125.0).contains(&t) {
            continue;
        }
        if idx == 0 {
            temp = Some(t);
            break;
        }
        if temp.is_none() {
            temp = Some(t);
        }
    }
    let t = temp?;
    Some((
        t,
        if (1.0..=150.0).contains(&warn) { warn } else { 0.0 },
        if (1.0..=150.0).contains(&crit) { crit } else { 0.0 },
    ))
}

fn read_disks() -> Vec<DiskTemp> {
    let mut list = Vec::new();
    for idx in 0..16u32 {
        let path = format!(r"\\.\PhysicalDrive{idx}");
        let wide = win::to_wide(&path);
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                0, // 只读查询：不申请读写权限
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null_mut(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        let invalid = handle.is_null() || handle as isize == -1;
        if invalid {
            // 磁盘编号连续，遇到不存在的编号即结束
            if idx > 0 {
                break;
            }
            continue;
        }
        let mut desc_buf = vec![0u8; 2048];
        let model = match query_storage_property(handle, STORAGE_DEVICE_PROPERTY, &mut desc_buf) {
            Some(n) => {
                let cstr = parse_disk_model(&desc_buf[..n]);
                if cstr.is_empty() {
                    format!("PhysicalDrive{idx}")
                } else {
                    cstr
                }
            }
            None => format!("PhysicalDrive{idx}"),
        };
        let mut temp_buf = [0u8; 512];
        let parsed = query_storage_property(
            handle,
            STORAGE_DEVICE_TEMPERATURE_PROPERTY,
            &mut temp_buf,
        )
        .and_then(|n| parse_temp_descriptor(&temp_buf[..n]));
        unsafe {
            win::CloseHandle(handle);
        }
        if let Some((temp_c, warn_c, crit_c)) = parsed {
            list.push(DiskTemp {
                index: idx,
                model,
                temp_c,
                warn_c,
                crit_c,
            });
        }
    }
    list
}

// ─────────────────────────────────────────── DDR5 SPD5118（SMBus 只读）

fn decode_ddr5_temp(raw: u16) -> Option<f64> {
    let raw = raw & 0x1FFF;
    let negative = raw & 0x1000 != 0;
    let t = if negative {
        ((raw & 0x0FFF) as f64) * 0.0625 - 256.0
    } else {
        (raw as f64) * 0.0625
    };
    // 正温 (0,125)°C；符号位置位时允许 (-20,0]°C（常温不出现；展示层 temp_valid 过滤 <=0）
    let ok = if negative {
        (-20.0..=0.0).contains(&t)
    } else {
        (0.0..125.0).contains(&t) && t > 0.0
    };
    if ok {
        Some((t * 10.0).round() / 10.0)
    } else {
        None
    }
}

fn smbus_read_byte(dev: &PawnIo, addr: u8, cmd: u8) -> Result<u8, String> {
    let out = dev.execute(
        "ioctl_smbus_xfer",
        &[addr as u64, SMBUS_READ, cmd as u64, SMBUS_BYTE_DATA, 0],
        1,
    )?;
    Ok((out.first().copied().unwrap_or(0) & 0xFF) as u8)
}

fn smbus_read_word(dev: &PawnIo, addr: u8, cmd: u8) -> Result<u16, String> {
    let out = dev.execute(
        "ioctl_smbus_xfer",
        &[addr as u64, SMBUS_READ, cmd as u64, SMBUS_WORD_DATA, 0],
        2,
    )?;
    Ok((out.first().copied().unwrap_or(0) & 0xFFFF) as u16)
}

struct PortState {
    ports: Option<Vec<(u8, PawnIo)>>,
    last_try: Option<Instant>,
}

fn open_smbus_ports() -> Result<Vec<(u8, PawnIo)>, String> {
    let path = pawnio::locate_module("SmbusPIIX4.bin")
        .ok_or_else(|| "未找到 SmbusPIIX4.bin 模块".to_string())?;
    let blob = std::fs::read(&path).map_err(|e| format!("读取 SmbusPIIX4.bin 失败: {e}"))?;
    let mut ports = Vec::new();
    let mut last_err = String::new();
    for port in 0u8..2 {
        match PawnIo::open(&blob) {
            Ok(dev) => match dev.execute("ioctl_piix4_port_sel", &[port as u64], 1) {
                Ok(_) => ports.push((port, dev)),
                Err(e) => last_err = format!("选择 SMBus 端口 {port} 失败: {e}"),
            },
            Err(e) => last_err = e,
        }
    }
    if ports.is_empty() {
        Err(if last_err.is_empty() {
            "SMBus 模块不可用".to_string()
        } else {
            last_err
        })
    } else {
        Ok(ports)
    }
}

fn discover_dimms(dev: &PawnIo, port: u8, out: &mut Vec<(u8, u8)>) {
    for addr in 0x50u8..=0x57 {
        if smbus_read_byte(dev, addr, SPD_DEVICE_TYPE_MOST).ok() != Some(SPD_TYPE_MOST_EXPECTED) {
            continue;
        }
        if smbus_read_byte(dev, addr, SPD_DEVICE_TYPE_LEAST).ok() != Some(SPD_TYPE_LEAST_EXPECTED)
        {
            continue;
        }
        let cap = match smbus_read_byte(dev, addr, SPD_DEVICE_CAPABILITY) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if cap & 0x02 == 0 {
            continue;
        }
        // 0x1A == 0 表示测温使能（只读检查，不修改）
        if smbus_read_byte(dev, addr, SPD_THERMAL_SENSOR_ENABLED).ok() != Some(0) {
            continue;
        }
        // 只读：当前页非 0 时跳过，不写 MR11 切页
        if let Ok(page) = smbus_read_byte(dev, addr, SPD_VIRTUAL_PAGE) {
            if page & 0x07 == 0 {
                out.push((port, addr));
            }
        }
    }
}

fn read_dimm_temp(dev: &PawnIo, port: u8, addr: u8) -> Option<DimmTemp> {
    // 只读：仅当页寄存器为 0 时温度寄存器 0x31 才有效
    let page = smbus_read_byte(dev, addr, SPD_VIRTUAL_PAGE).ok()?;
    if page & 0x07 != 0 {
        return None;
    }
    let raw = smbus_read_word(dev, addr, SPD_TEMPERATURE).ok()?;
    let temp_c = decode_ddr5_temp(raw)?;
    Some(DimmTemp {
        port,
        addr,
        temp_c,
    })
}

fn read_dimms() -> Vec<DimmTemp> {
    static PORTS: Mutex<PortState> = Mutex::new(PortState {
        ports: None,
        last_try: None,
    });
    static FOUND: Mutex<Vec<(u8, u8)>> = Mutex::new(Vec::new());

    let mut ps = PORTS.lock().unwrap_or_else(|e| e.into_inner());
    if ps.ports.is_none() {
        if let Some(t) = ps.last_try {
            if t.elapsed() < PAWNIO_RETRY {
                return Vec::new();
            }
        }
        ps.last_try = Some(Instant::now());
        match open_smbus_ports() {
            Ok(p) => ps.ports = Some(p),
            Err(_) => return Vec::new(),
        }
    }
    let ports = match ps.ports.as_ref() {
        Some(p) => p,
        None => return Vec::new(),
    };

    let mut found = FOUND.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if found.is_empty() {
        for (port, dev) in ports {
            discover_dimms(dev, *port, &mut found);
        }
        *FOUND.lock().unwrap_or_else(|e| e.into_inner()) = found.clone();
    }
    if found.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut alive = Vec::new();
    for &(port, addr) in &found {
        if let Some((_, dev)) = ports.iter().find(|(p, _)| *p == port) {
            if let Some(t) = read_dimm_temp(dev, port, addr) {
                out.push(t);
                alive.push((port, addr));
            }
        }
    }
    if alive.len() != found.len() {
        // 有内存条读数失败：下次重新扫描（设备变更/页被切走）
        *FOUND.lock().unwrap_or_else(|e| e.into_inner()) = alive;
    }
    out
}

/// SSD + 内存条温度，2 秒缓存。
pub fn storage_temps() -> StorageThermal {
    static CACHE: Mutex<Option<(Instant, StorageThermal)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, v)) = cache.as_ref() {
        if at.elapsed() < STORAGE_TTL {
            return v.clone();
        }
    }
    let value = StorageThermal {
        disks: read_disks(),
        dimms: read_dimms(),
    };
    *cache = Some((Instant::now(), value.clone()));
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ccd_temp_decoding_matches_lhm_formula() {
        // 60°C / 90°C：raw = (temp + 305) / 0.125
        assert_eq!(decode_ccd_temp(0x0B68), Some(60));
        assert_eq!(decode_ccd_temp(0x0C58), Some(90));
        // 缺 bit11 有效位 → 不可用
        assert_eq!(decode_ccd_temp(0x0358), None);
        assert_eq!(decode_ccd_temp(0), None);
        // 超出合理范围（130°C）→ 拒绝
        assert_eq!(decode_ccd_temp(0x0D98), None);
    }

    #[test]
    fn ddr5_temperature_decoding() {
        assert_eq!(decode_ddr5_temp(0x01E0), Some(30.0));
        assert_eq!(decode_ddr5_temp(0x1F60), Some(-10.0));
        assert_eq!(decode_ddr5_temp(0), None);
        assert_eq!(decode_ddr5_temp(0x07D0), None); // 125°C 越界
    }

    #[test]
    fn cpu_identifier_ignores_amd64_prefix() {
        assert_eq!(
            parse_identifier("AMD64 Family 25 Model 97 Stepping 2"),
            Some((25, 97))
        );
        assert_eq!(
            parse_identifier("Intel64 Family 6 Model 183 Stepping 1"),
            Some((6, 183))
        );
        assert_eq!(parse_identifier("AuthenticAMD"), None);
    }

    #[test]
    fn vid_to_volts_matches_lhm() {
        assert!((vid_to_volts(0) - 1.55).abs() < 1e-9);
        assert!((vid_to_volts(100) - 0.925).abs() < 1e-9);
        assert!((vid_to_volts(200) - 0.30).abs() < 1e-9);
    }

    #[test]
    fn per_core_temp_proxy_follows_ccd_topology() {
        assert_eq!(core_temperature(0, 12, [65, 72]), 65);
        assert_eq!(core_temperature(5, 12, [65, 72]), 65);
        assert_eq!(core_temperature(6, 12, [65, 72]), 72);
        assert_eq!(core_temperature(11, 12, [65, 72]), 72);
        // 单 CCD：全核取 CCD0
        assert_eq!(core_temperature(7, 8, [60, 0]), 60);
        // 无有效读数
        assert_eq!(core_temperature(0, 12, [0, 0]), 0);
    }
}
