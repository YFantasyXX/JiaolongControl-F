//! NVIDIA NVAPI 曲线/偏移调校（Rust 移植自 Server/Core/Native/NvGpuCurveInterop.cs +
//! GpuCurveTuning.cs + NvidiaGpuController 曲线端点）。
//!
//! 通过 nvapi64.dll 导出的 nvapi_QueryInterface 动态获取各函数入口，所有结构按驱动 ABI
//! 原始字节读写；保留 stock 读回/回滚与逐点读回校验，保证写入不落地时自动恢复。

use crate::nvml;
use crate::win::DynamicLibrary;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

// ---- nvapi_QueryInterface 函数 ID ----
const ID_INITIALIZE: u32 = 0x0150_E828;
const ID_GET_ERROR_MESSAGE: u32 = 0x6C2D_048C;
const ID_ENUM_PHYSICAL_GPUS: u32 = 0xE5AC_921F;
const ID_GPU_GET_FULL_NAME: u32 = 0xCEEE8E9F;
const ID_GPU_GET_PSTATES20: u32 = 0x6FF8_1213;
const ID_GPU_SET_PSTATES20: u32 = 0x0F4D_AE6B;
const ID_GPU_GET_CLK_DOMAINS_INFO: u32 = 0x64B4_3A6A;
const ID_GPU_GET_CLOCK_BOOST_MASK: u32 = 0x507B_4B59;
const ID_GPU_GET_CLOCK_BOOST_TABLE: u32 = 0x23F1_B133;
const ID_GPU_SET_CLOCK_BOOST_TABLE: u32 = 0x0733_E009;
const ID_GPU_GET_CORE_VOLTAGE_BOOST_PERCENT: u32 = 0x9DF2_3CA1;
const ID_GPU_SET_CORE_VOLTAGE_BOOST_PERCENT: u32 = 0xB930_6D9B;
const ID_GPU_GET_VF_CURVE_STATUS: u32 = 0x2153_7AD4;
const ID_GPU_GET_ALL_CLOCK_FREQUENCIES: u32 = 0xDCB6_16C3;
const ID_GPU_GET_ARCH_INFO: u32 = 0xD826_5D24;

const CLOCK_FREQ_TYPE_BASE: u32 = 1;
const CLOCK_DOMAIN_GRAPHICS: u32 = 0;
const CLOCK_DOMAIN_MEMORY: u32 = 4;
const VOLTAGE_DOMAIN_CORE: u32 = 0;

const NVAPI_MAX_PHYSICAL_GPUS: usize = 64;
const NVAPI_SHORT_STRING_MAX: usize = 64;

// 控制表 (ClkVfPointsControl, 版本 1, 9248B) / 状态表 (版本 1, 7208B)
const CONTROL_TABLE_SIZE: usize = 9248;
const CTRL_ENTRY_BASE: usize = 0x64;
const CTRL_ENTRY_STRIDE: usize = 36;
const CTRL_DELTA_OFFSET: usize = 0x18;
const STATUS_CURVE_SIZE: usize = 7208;
const STATUS_ENTRY_BASE: usize = 0x40;
const STATUS_ENTRY_STRIDE: usize = 28;
const STATUS_TYPE_OFFSET: usize = 0x04;
const STATUS_FREQ_OFFSET: usize = 0x08;
const STATUS_VOLT_OFFSET: usize = 0x0C;
const CLOCK_MASKS_SIZE: usize = 6188;
const VF_POINTS_MASK_BYTES: usize = 32;

const MIN_CORE_VOLT_UV: i32 = 300_000;
const MAX_CORE_VOLT_UV: i32 = 1_300_000;
const MIN_BOOST_CLOCK_KHZ: i32 = 1_200_000;
const MAX_PLAUSIBLE_CORE_CLOCK_MHZ: i32 = 4000;
const MAX_BENIGN_DIP_MHZ: i32 = 25;
const BOOST_STEP_MV: i32 = 5;

const ARCH_PASCAL: u32 = 0x130;
const ARCH_VOLTA: u32 = 0x140;

const CLK_DOMAINS_SIZE: usize = 2344;
const DOMAINS_ENTRY_BASE: usize = 0x28;
const DOMAINS_ENTRY_STRIDE: usize = 72;
const DOMAINS_TYPE_OFFSET: usize = 0x04;
const DOMAINS_RANGE_MAX_OFFSET: usize = 0x28;
const DOMAINS_RANGE_MIN_OFFSET: usize = 0x2C;

const DEFAULT_OFFSET_RANGE_KHZ: i32 = 1_000_000;
const MAX_CURVE_ANCHORS: usize = (CONTROL_TABLE_SIZE - CTRL_ENTRY_BASE - CTRL_DELTA_OFFSET - 4)
    / CTRL_ENTRY_STRIDE
    + 2;
const MAX_CLAIMED_SIZE: usize = 0xFFFF;

const PSTATE20_MAX_CLOCKS: usize = 8;
const PSTATE20_MAX_BASE_VOLTAGES: usize = 4;
const PSTATE20_CLOCK_ENTRY_SIZE: usize = 44;
const PSTATE20_BASE_VOLTAGE_ENTRY_SIZE: usize = 24;
const PSTATE20_SIZE: usize = 8 + PSTATE20_MAX_CLOCKS * PSTATE20_CLOCK_ENTRY_SIZE
    + PSTATE20_MAX_BASE_VOLTAGES * PSTATE20_BASE_VOLTAGE_ENTRY_SIZE;
const PSTATE20_MAX_PSTATES: usize = 16;
const PSTATE20S_INFO_SIZE: usize = 20 + PSTATE20_MAX_PSTATES * PSTATE20_SIZE; // 7316
const VOLTAGE_BOOST_SIZE: usize = 40;
const CLOCK_FREQ_DOMAINS: usize = 32;
const CLOCK_FREQS_V2_SIZE: usize = 8 + CLOCK_FREQ_DOMAINS * 8; // 264

type QueryInterface = unsafe extern "C" fn(u32) -> *mut c_void;
type NoArgFn = unsafe extern "C" fn() -> i32;
type ErrMsgFn = unsafe extern "C" fn(i32, *mut u8) -> i32;
type EnumGpusFn = unsafe extern "system" fn(*mut *mut c_void, *mut i32) -> i32;
type FullNameFn = unsafe extern "C" fn(*mut c_void, *mut u8) -> i32;
type GpuStructFn = unsafe extern "system" fn(*mut c_void, *mut u8) -> i32;

struct NvApi {
    _lib: DynamicLibrary,
    query: QueryInterface,
}

unsafe impl Send for NvApi {}
unsafe impl Sync for NvApi {}

fn api() -> Result<&'static NvApi, String> {
    static API: OnceLock<Option<NvApi>> = OnceLock::new();
    API.get_or_init(|| {
        let lib = DynamicLibrary::load("nvapi64.dll")?;
        let query: QueryInterface = unsafe { lib.symbol("nvapi_QueryInterface") }?;
        Some(NvApi { _lib: lib, query })
    })
    .as_ref()
    .ok_or_else(|| "已经过时的 NVIDIA 驱动或未安装 nvapi64.dll".to_string())
}

fn iface(api: &NvApi, id: u32) -> Result<usize, String> {
    let p = unsafe { (api.query)(id) };
    if p.is_null() {
        return Err(format!("NVAPI 函数 0x{id:08X} 在本机驱动中不可用"));
    }
    Ok(p as usize)
}

fn ensure_initialized() -> Result<(), String> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| {
        let a = api()?;
        let p = iface(a, ID_INITIALIZE)?;
        let f: NoArgFn = unsafe { std::mem::transmute_copy(&p) };
        let st = unsafe { f() };
        if st != 0 {
            return Err(format!("NvAPI_Initialize 失败: {}", describe_status(st)));
        }
        Ok(())
    })
    .clone()
}

fn describe_status(status: i32) -> String {
    if let Ok(a) = api() {
        if let Ok(p) = iface(a, ID_GET_ERROR_MESSAGE) {
            let f: ErrMsgFn = unsafe { std::mem::transmute_copy(&p) };
            let mut buf = [0u8; NVAPI_SHORT_STRING_MAX];
            let st = unsafe { f(status, buf.as_mut_ptr()) };
            if st == 0 {
                let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                let msg = String::from_utf8_lossy(&buf[..end]).trim().to_string();
                if !msg.is_empty() {
                    return format!("{msg} ({status})");
                }
            }
        }
    }
    format!("NVAPI 状态码 {status}")
}

fn check(status: i32, action: &str) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        Err(format!("{action} 失败: {}", describe_status(status)))
    }
}

fn make_version(size: usize, version_number: u32) -> u32 {
    (size as u32) | (version_number << 16)
}

fn enumerate_gpus() -> Result<Vec<*mut c_void>, String> {
    ensure_initialized()?;
    let a = api()?;
    let p = iface(a, ID_ENUM_PHYSICAL_GPUS)?;
    let f: EnumGpusFn = unsafe { std::mem::transmute_copy(&p) };
    let mut handles = [std::ptr::null_mut::<c_void>(); NVAPI_MAX_PHYSICAL_GPUS];
    let mut count: i32 = 0;
    let st = unsafe { f(handles.as_mut_ptr(), &mut count) };
    check(st, "NvAPI_EnumPhysicalGPUs")?;
    let n = count.clamp(0, NVAPI_MAX_PHYSICAL_GPUS as i32) as usize;
    Ok(handles[..n].to_vec())
}

fn gpu_handle(gpu_index: i32) -> Result<*mut c_void, String> {
    let gpus = enumerate_gpus()?;
    if gpus.is_empty() {
        return Err("没有找到 NVIDIA GPU".to_string());
    }
    let idx = if gpu_index >= 0 { gpu_index as usize } else { 0 };
    Ok(gpus.get(idx).copied().unwrap_or(gpus[0]))
}

fn resolve_index(gpu_index: i32) -> u32 {
    if gpu_index >= 0 {
        gpu_index as u32
    } else {
        0
    }
}

fn safe_full_name(gpu: *mut c_void) -> String {
    let run = || -> Result<String, String> {
        ensure_initialized()?;
        let a = api()?;
        let p = iface(a, ID_GPU_GET_FULL_NAME)?;
        let f: FullNameFn = unsafe { std::mem::transmute_copy(&p) };
        let mut buf = [0u8; NVAPI_SHORT_STRING_MAX];
        let st = unsafe { f(gpu, buf.as_mut_ptr()) };
        check(st, "NvAPI_GPU_GetFullName")?;
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        Ok(String::from_utf8_lossy(&buf[..end]).to_string())
    };
    run().unwrap_or_else(|_| "<unknown>".to_string())
}

fn call_raw(
    gpu: *mut c_void,
    func_id: u32,
    version: u32,
    claimed_size: usize,
    alloc_size: usize,
    request_mask: &[u8],
) -> Result<Vec<u8>, String> {
    if claimed_size < 4
        || claimed_size > alloc_size
        || 4 + request_mask.len() > alloc_size
        || claimed_size > MAX_CLAIMED_SIZE
    {
        return Err(format!(
            "原始读 0x{func_id:08X}: 尺寸/掩码装不进 {alloc_size} 字节缓冲"
        ));
    }
    ensure_initialized()?;
    let a = api()?;
    let p = iface(a, func_id)?;
    let f: GpuStructFn = unsafe { std::mem::transmute_copy(&p) };
    let mut buf = vec![0u8; alloc_size];
    buf[0..4].copy_from_slice(&make_version(claimed_size, version).to_le_bytes());
    if !request_mask.is_empty() {
        buf[4..4 + request_mask.len()].copy_from_slice(request_mask);
    }
    let st = unsafe { f(gpu, buf.as_mut_ptr()) };
    check(st, &format!("原始读 0x{func_id:08X}"))?;
    Ok(buf)
}

fn get_vf_points_mask(gpu: *mut c_void) -> Result<Vec<u8>, String> {
    match call_raw(gpu, ID_GPU_GET_CLOCK_BOOST_MASK, 1, CLOCK_MASKS_SIZE, CLOCK_MASKS_SIZE, &[]) {
        Ok(bytes) => Ok(bytes[4..4 + VF_POINTS_MASK_BYTES].to_vec()),
        Err(e) => {
            let diag = architecture_id(gpu).and_then(curve_unavailable_diagnosis);
            Err(match diag {
                Some(d) => format!("{d} ({e})"),
                None => e,
            })
        }
    }
}

fn architecture_id(gpu: *mut c_void) -> Option<u32> {
    let bytes = call_raw(gpu, ID_GPU_GET_ARCH_INFO, 2, 16, 16, &[]).ok()?;
    Some(u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]))
}

fn curve_unavailable_diagnosis(id: u32) -> Option<String> {
    if id < ARCH_PASCAL {
        let family = match id {
            x if x >= 0x110 => "Maxwell".to_string(),
            x if x >= 0xE0 => "Kepler".to_string(),
            x if x >= 0xC0 => "Fermi".to_string(),
            x => format!("架构 0x{x:X}"),
        };
        return Some(format!(
            "这是 {family} 世代的 GPU: 本功能调校的逐点 V/F 曲线自 Pascal (GTX 10xx, GPU Boost 3.0) 才引入, 更早的显卡无法用此方式调校"
        ));
    }
    Some("本机驱动未暴露此 GPU 的 V/F 曲线接口 (部分笔记本型号可见)".to_string())
}

fn i32_at(b: &[u8], o: usize) -> i32 {
    i32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn put_i32(b: &mut [u8], o: usize, v: i32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

fn put_u32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

// ===== Pstates20 =====

fn get_pstates20(gpu: *mut c_void) -> Result<Vec<u8>, String> {
    let mut buf = call_raw(
        gpu,
        ID_GPU_GET_PSTATES20,
        1,
        PSTATE20S_INFO_SIZE,
        PSTATE20S_INFO_SIZE,
        &[],
    )?;
    // GetStruct 只写版本字再调用；call_raw 已写版本字并零初始化保留区
    let st = {
        // call_raw 返回后再调用一次？不：call_raw 已实际调用 GetPstates20。
        let _ = &mut buf;
        0
    };
    let _ = st;
    Ok(buf)
}

fn p0_offsets(info: &[u8]) -> (usize, usize) {
    // 返回 P0 的 clocks 数组起始偏移与 base voltages 起始偏移；无 P0 时 (0,0)
    let num_pstates = (i32_at(info, 8).max(0) as usize).min(PSTATE20_MAX_PSTATES);
    for p in 0..num_pstates {
        let base = 20 + p * PSTATE20_SIZE;
        if u32::from_le_bytes([info[base], info[base + 1], info[base + 2], info[base + 3]]) == 0 {
            return (
                base + 8,
                base + 8 + PSTATE20_MAX_CLOCKS * PSTATE20_CLOCK_ENTRY_SIZE,
            );
        }
    }
    (0, 0)
}

fn find_p0_clock(info: &[u8], domain_id: u32) -> Option<usize> {
    let (clocks, _) = p0_offsets(info);
    if clocks == 0 {
        return None;
    }
    let num_clocks = (i32_at(info, 12).max(0) as usize).min(PSTATE20_MAX_CLOCKS);
    for i in 0..num_clocks {
        let e = clocks + i * PSTATE20_CLOCK_ENTRY_SIZE;
        if u32::from_le_bytes([info[e], info[e + 1], info[e + 2], info[e + 3]]) == domain_id {
            return Some(e);
        }
    }
    None
}

fn set_pstate0_offsets(
    gpu: *mut c_void,
    graphics_delta_khz: i32,
    memory_delta_khz: i32,
    core_voltage_delta_uv: i32,
) -> Result<(), String> {
    ensure_initialized()?;
    let mut buf = vec![0u8; PSTATE20S_INFO_SIZE];
    put_u32(&mut buf, 0, make_version(PSTATE20S_INFO_SIZE, 1));
    put_u32(&mut buf, 8, 1); // NumPstates
    put_u32(&mut buf, 12, 2); // NumClocks
    put_u32(&mut buf, 16, 1); // NumBaseVoltages
    let p0 = 20usize;
    put_u32(&mut buf, p0, 0); // PstateId = 0
    let clocks = p0 + 8;
    put_u32(&mut buf, clocks, CLOCK_DOMAIN_GRAPHICS);
    put_i32(&mut buf, clocks + 12, graphics_delta_khz); // ParameterDelta.Value at +12
    let mem = clocks + PSTATE20_CLOCK_ENTRY_SIZE;
    put_u32(&mut buf, mem, CLOCK_DOMAIN_MEMORY);
    put_i32(&mut buf, mem + 12, memory_delta_khz);
    let base_v = p0 + 8 + PSTATE20_MAX_CLOCKS * PSTATE20_CLOCK_ENTRY_SIZE;
    put_u32(&mut buf, base_v, VOLTAGE_DOMAIN_CORE);
    put_i32(&mut buf, base_v + 12, core_voltage_delta_uv); // ValueDeltaUv.Value
    let a = api()?;
    let p = iface(a, ID_GPU_SET_PSTATES20)?;
    let f: GpuStructFn = unsafe { std::mem::transmute_copy(&p) };
    let st = unsafe { f(gpu, buf.as_mut_ptr()) };
    check(st, "NvAPI_GPU_SetPstates20")
}

fn get_clock_frequency_khz(gpu: *mut c_void, clock_type: u32, domain: u32) -> Result<u32, String> {
    ensure_initialized()?;
    let mut buf = vec![0u8; CLOCK_FREQS_V2_SIZE];
    put_u32(&mut buf, 0, make_version(CLOCK_FREQS_V2_SIZE, 2));
    put_u32(&mut buf, 4, clock_type);
    let a = api()?;
    let p = iface(a, ID_GPU_GET_ALL_CLOCK_FREQUENCIES)?;
    let f: GpuStructFn = unsafe { std::mem::transmute_copy(&p) };
    let st = unsafe { f(gpu, buf.as_mut_ptr()) };
    check(st, "NvAPI_GPU_GetAllClockFrequencies")?;
    let e = 8 + domain as usize * 8;
    if e + 8 > buf.len() {
        return Ok(0);
    }
    let present = u32::from_le_bytes([buf[e], buf[e + 1], buf[e + 2], buf[e + 3]]);
    let freq = u32::from_le_bytes([buf[e + 4], buf[e + 5], buf[e + 6], buf[e + 7]]);
    Ok(if present & 1 != 0 { freq } else { 0 })
}

// ===== ClkDomains / 曲线 =====

fn graphics_delta_range(gpu: *mut c_void) -> Option<(i32, i32)> {
    let bytes = call_raw(gpu, ID_GPU_GET_CLK_DOMAINS_INFO, 1, CLK_DOMAINS_SIZE, CLK_DOMAINS_SIZE, &[]).ok()?;
    graphics_delta_range_from(&bytes)
}

fn graphics_delta_range_from(bytes: &[u8]) -> Option<(i32, i32)> {
    let mut e = DOMAINS_ENTRY_BASE;
    while e + DOMAINS_ENTRY_STRIDE <= bytes.len() {
        let raw_max = i32_at(bytes, e + DOMAINS_RANGE_MAX_OFFSET);
        if i32_at(bytes, e + DOMAINS_TYPE_OFFSET) == 0 && raw_max != 0 {
            return Some((raw_max, i32_at(bytes, e + DOMAINS_RANGE_MIN_OFFSET)));
        }
        e += DOMAINS_ENTRY_STRIDE;
    }
    None
}

fn curve_delta_unit_scale(range: Option<(i32, i32)>, arch: Option<u32>) -> i32 {
    if range == Some((2_000_000, -2_000_000)) {
        if let Some(a) = arch {
            if (ARCH_PASCAL..ARCH_VOLTA).contains(&a) {
                return 2;
            }
        }
    }
    1
}

fn curve_delta_unit_scale_for(gpu: *mut c_void) -> i32 {
    curve_delta_unit_scale(graphics_delta_range(gpu), architecture_id(gpu))
}

fn core_offset_range_khz(gpu: *mut c_void) -> (i32, i32) {
    if let Some((raw_max, raw_min)) = graphics_delta_range(gpu) {
        let scale = curve_delta_unit_scale(Some((raw_max, raw_min)), architecture_id(gpu));
        if scale > 0 && raw_max > raw_min && raw_max > 0 && raw_min >= 0 {
            return (raw_min / scale, raw_max / scale);
        }
    }
    (-DEFAULT_OFFSET_RANGE_KHZ, DEFAULT_OFFSET_RANGE_KHZ)
}

fn ctrl_delta_pos(anchor: usize) -> usize {
    CTRL_ENTRY_BASE + (anchor - 1) * CTRL_ENTRY_STRIDE + CTRL_DELTA_OFFSET
}

fn get_vf_curve(gpu: *mut c_void) -> Result<Vec<(i32, i32)>, String> {
    ensure_initialized()?;
    let mask = get_vf_points_mask(gpu)?;
    let bytes = call_raw(
        gpu,
        ID_GPU_GET_VF_CURVE_STATUS,
        1,
        STATUS_CURVE_SIZE,
        STATUS_CURVE_SIZE,
        &mask,
    )?;
    let mut points: Vec<(i32, i32)> = Vec::new();
    let mut last_volt_uv = 0i32;
    let mut e = STATUS_ENTRY_BASE;
    while e + STATUS_ENTRY_STRIDE <= bytes.len() {
        if i32_at(&bytes, e + STATUS_TYPE_OFFSET) != 0 {
            break;
        }
        let freq = i32_at(&bytes, e + STATUS_FREQ_OFFSET);
        let volt = i32_at(&bytes, e + STATUS_VOLT_OFFSET);
        if volt < MIN_CORE_VOLT_UV || volt > MAX_CORE_VOLT_UV {
            break;
        }
        if !points.is_empty() && volt <= last_volt_uv {
            break;
        }
        last_volt_uv = volt;
        points.push((volt / 1000, freq.max(0) / 1000));
        e += STATUS_ENTRY_STRIDE;
    }
    Ok(points)
}

fn get_curve_freq_deltas_khz(gpu: *mut c_void, count: usize) -> Result<Vec<i32>, String> {
    ensure_initialized()?;
    let scale = curve_delta_unit_scale_for(gpu);
    let mask = get_vf_points_mask(gpu)?;
    let bytes = call_raw(
        gpu,
        ID_GPU_GET_CLOCK_BOOST_TABLE,
        1,
        CONTROL_TABLE_SIZE,
        CONTROL_TABLE_SIZE,
        &mask,
    )?;
    let mut deltas = vec![0i32; count];
    for i in 1..count.min(MAX_CURVE_ANCHORS) {
        let pos = ctrl_delta_pos(i);
        if pos + 4 <= bytes.len() {
            deltas[i] = i32_at(&bytes, pos) / scale;
        }
    }
    Ok(deltas)
}

fn set_curve_freq_deltas_khz(gpu: *mut c_void, deltas: &[i32]) -> Result<(), String> {
    ensure_initialized()?;
    if deltas.len() > 1 && ctrl_delta_pos(deltas.len() - 1) + 4 > CONTROL_TABLE_SIZE {
        return Err(format!(
            "{} 个曲线 delta 装不进 {CONTROL_TABLE_SIZE} 字节的控制表",
            deltas.len()
        ));
    }
    let scale = curve_delta_unit_scale_for(gpu);
    let mask = get_vf_points_mask(gpu)?;
    let a = api()?;
    let get_p = iface(a, ID_GPU_GET_CLOCK_BOOST_TABLE)?;
    let set_p = iface(a, ID_GPU_SET_CLOCK_BOOST_TABLE)?;
    let get_f: GpuStructFn = unsafe { std::mem::transmute_copy(&get_p) };
    let set_f: GpuStructFn = unsafe { std::mem::transmute_copy(&set_p) };
    let mut buf = vec![0u8; CONTROL_TABLE_SIZE];
    put_u32(&mut buf, 0, make_version(CONTROL_TABLE_SIZE, 1));
    buf[4..4 + mask.len()].copy_from_slice(&mask);
    let st = unsafe { get_f(gpu, buf.as_mut_ptr()) };
    check(st, "NvAPI_GPU_GetClockBoostTable")?;
    for i in 1..deltas.len() {
        put_i32(&mut buf, ctrl_delta_pos(i), deltas[i] * scale);
    }
    put_u32(&mut buf, 0, make_version(CONTROL_TABLE_SIZE, 1));
    buf[4..4 + mask.len()].copy_from_slice(&mask);
    let st = unsafe { set_f(gpu, buf.as_mut_ptr()) };
    check(st, "NvAPI_GPU_SetClockBoostTable")
}

fn set_core_voltage_boost_percent(gpu: *mut c_void, percent: u32) -> Result<(), String> {
    ensure_initialized()?;
    let a = api()?;
    let get_f: GpuStructFn =
        unsafe { std::mem::transmute_copy(&iface(a, ID_GPU_GET_CORE_VOLTAGE_BOOST_PERCENT)?) };
    let set_f: GpuStructFn =
        unsafe { std::mem::transmute_copy(&iface(a, ID_GPU_SET_CORE_VOLTAGE_BOOST_PERCENT)?) };
    let mut buf = vec![0u8; VOLTAGE_BOOST_SIZE];
    put_u32(&mut buf, 0, make_version(VOLTAGE_BOOST_SIZE, 1));
    let st = unsafe { get_f(gpu, buf.as_mut_ptr()) };
    check(st, "NvAPI_GPU_GetCoreVoltageBoostPercent")?;
    put_u32(&mut buf, 4, percent);
    let st = unsafe { set_f(gpu, buf.as_mut_ptr()) };
    check(st, "NvAPI_GPU_SetCoreVoltageBoostPercent")
}

// ===== 调校算法 (GpuCurveTuning) =====

pub fn curve_volts_plausible(curve: &[(i32, i32)]) -> bool {
    if curve.len() < 16 {
        return false;
    }
    for i in 1..curve.len() {
        if curve[i].0 < curve[i - 1].0 {
            return false;
        }
    }
    let span = curve[curve.len() - 1].0 - curve[0].0;
    span >= 200 && curve[curve.len() - 1].0 >= 850
}

pub fn curve_freqs_readable(curve: &[(i32, i32)]) -> bool {
    if curve.len() < 16 {
        return false;
    }
    let mut max = 0;
    for i in 0..curve.len() {
        let mhz = curve[i].1;
        if mhz < 100 || mhz > MAX_PLAUSIBLE_CORE_CLOCK_MHZ {
            return false;
        }
        if i > 0 && mhz < curve[i - 1].1 - MAX_BENIGN_DIP_MHZ {
            return false;
        }
        max = max.max(mhz);
    }
    max >= MIN_BOOST_CLOCK_KHZ / 1000
}

fn segment_clock_at(a: (i32, i32), b: (i32, i32), mv: i32) -> i32 {
    if mv <= a.0 {
        return a.1;
    }
    if mv >= b.0 {
        return b.1;
    }
    a.1 + ((b.1 - a.1) as f64 * (mv - a.0) as f64 / (b.0 - a.0) as f64).round() as i32
}

fn effective_operating_point(effective: &[(i32, i32)]) -> Option<(i32, i32)> {
    if !curve_freqs_readable(effective) {
        return None;
    }
    let mut flat_start = effective.len() - 1;
    let last = effective[effective.len() - 1].1;
    while flat_start > 0 && effective[flat_start - 1].1 == last {
        flat_start -= 1;
    }
    if flat_start == effective.len() - 1 {
        return None;
    }
    if flat_start == 0 {
        return Some(effective[0]);
    }
    let below = effective[flat_start - 1];
    let flat = effective[flat_start];
    let mv = below.0.max(flat.0 - BOOST_STEP_MV);
    Some((mv, segment_clock_at(below, flat, mv)))
}

fn get_core_offset_khz(gpu: *mut c_void) -> i32 {
    let Ok(curve) = get_vf_curve(gpu) else {
        return 0;
    };
    let Ok(deltas) = get_curve_freq_deltas_khz(gpu, curve.len()) else {
        return 0;
    };
    if deltas.len() <= 1 {
        return 0;
    }
    let first = deltas[1];
    for d in deltas.iter().skip(2) {
        if *d != first {
            return 0;
        }
    }
    first
}

fn get_memory_offset_khz(gpu: *mut c_void) -> i32 {
    let Ok(info) = get_pstates20(gpu) else {
        return 0;
    };
    find_p0_clock(&info, CLOCK_DOMAIN_MEMORY)
        .map(|e| i32_at(&info, e + 12))
        .unwrap_or(0)
}

fn get_memory_offset_range_khz(gpu: *mut c_void) -> (i32, i32) {
    if let Ok(info) = get_pstates20(gpu) {
        if let Some(e) = find_p0_clock(&info, CLOCK_DOMAIN_MEMORY) {
            let min = i32_at(&info, e + 16);
            let max = i32_at(&info, e + 20);
            if max > min {
                return (min, max);
            }
        }
    }
    (-DEFAULT_OFFSET_RANGE_KHZ, DEFAULT_OFFSET_RANGE_KHZ)
}

fn base_memory_clock_mhz(gpu: *mut c_void) -> i32 {
    match get_clock_frequency_khz(gpu, CLOCK_FREQ_TYPE_BASE, CLOCK_DOMAIN_MEMORY) {
        Ok(khz) => (khz / 1000) as i32,
        Err(_) => 0,
    }
}

fn unrecognized_curve_message(action: &str) -> String {
    format!(
        "拒绝{action}: 本 GPU 的 V/F 曲线读出来不像已识别的 NVIDIA 表, 调校缓冲的字节偏移可能与本卡不匹配, 写入会落在未知字段"
    )
}

fn clear_curve(gpu: *mut c_void) -> Result<Vec<String>, String> {
    let curve = get_vf_curve(gpu)?;
    if !curve_volts_plausible(&curve) {
        return Err(unrecognized_curve_message("重置调校"));
    }
    let deltas = get_curve_freq_deltas_khz(gpu, MAX_CURVE_ANCHORS)?;
    set_curve_freq_deltas_khz(gpu, &vec![0i32; MAX_CURVE_ANCHORS])?;
    let cleared = deltas.iter().filter(|d| **d != 0).count();
    set_pstate0_offsets(gpu, 0, 0, 0)?;
    set_core_voltage_boost_percent(gpu, 0)?;
    Ok(vec![
        if cleared > 0 {
            format!("核心 V/F 曲线: 已清除 {cleared} 个偏移点")
        } else {
            "核心 V/F 曲线: 本就是 stock".to_string()
        },
        "显存/核心时钟偏移: 已归零".to_string(),
        "核心电压提升: 已归零".to_string(),
    ])
}

fn try_clear(gpu: *mut c_void) -> Option<String> {
    clear_curve(gpu).err()
}

fn memory_offset_text(delta_khz: i32) -> String {
    if delta_khz == 0 {
        "0 MHz".to_string()
    } else {
        format!("{:+.0} MHz", delta_khz as f64 / 1000.0)
    }
}

fn apply_offsets(gpu: *mut c_void, core_offset_khz: i32, memory_delta_khz: i32) -> Result<Vec<String>, String> {
    if core_offset_khz == 0 {
        // 核心偏移归零前清除既有 V/F delta，避免残留旧偏移
        let _ = clear_curve(gpu);
        set_pstate0_offsets(gpu, 0, memory_delta_khz, 0)?;
        return Ok(vec![if memory_delta_khz != 0 {
            format!("显存频率偏移 {} 已应用", memory_offset_text(memory_delta_khz))
        } else {
            "偏移均为 0, 显存已恢复 stock".to_string()
        }]);
    }
    clear_curve(gpu)?;
    let curve = get_vf_curve(gpu)?;
    if !curve_volts_plausible(&curve) {
        return Err(unrecognized_curve_message("应用频率偏移"));
    }
    set_pstate0_offsets(gpu, 0, memory_delta_khz, 0)?;
    let n = curve.len();
    let mut deltas = vec![0i32; n];
    for i in 1..n {
        deltas[i] = core_offset_khz;
    }
    set_curve_freq_deltas_khz(gpu, &deltas)?;
    let read_back = get_curve_freq_deltas_khz(gpu, n)?;
    if read_back.len() > 1 && read_back.iter().skip(1).any(|d| *d != core_offset_khz) {
        let reverted = match try_clear(gpu) {
            Some(clear_failure) => format!("回滚到 stock 也失败了 ({clear_failure})"),
            None => "已回滚到 stock".to_string(),
        };
        return Err(format!(
            "写入后频率偏移读回不一致, 控制表偏移与本 GPU 不匹配 — {reverted}"
        ));
    }
    let mut lines = vec![format!(
        "核心频率偏移 {:+.0} MHz 已应用 (整条 V/F 曲线)",
        core_offset_khz as f64 / 1000.0
    )];
    if memory_delta_khz != 0 {
        lines.push(format!("显存频率偏移 {} 已应用", memory_offset_text(memory_delta_khz)));
    }
    Ok(lines)
}

// ===== RPC 端点（返回 (message, data) 或 Err）=====

fn cached_caps() -> &'static Mutex<HashMap<i32, (String, Value)>> {
    static CACHE: OnceLock<Mutex<HashMap<i32, (String, Value)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn get_gpu_curve_capabilities(gpu_index: Option<i32>) -> Result<(String, Value), String> {
    let idx = gpu_index.unwrap_or(-1);
    let key = if idx >= 0 { idx } else { 0 };
    if let Some((m, d)) = cached_caps().lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned() {
        return Ok((m, d));
    }
    let data = (|| -> Result<Value, String> {
        let gpu = gpu_handle(idx)?;
        let mut supported = true;
        let mut reason = String::new();
        let mut core_min = -DEFAULT_OFFSET_RANGE_KHZ / 1000;
        let mut core_max = DEFAULT_OFFSET_RANGE_KHZ / 1000;
        match get_vf_curve(gpu) {
            Ok(curve) => {
                if !curve_volts_plausible(&curve) {
                    supported = false;
                    reason = "V/F 曲线无法识别, 调校接口可能已被 OEM 驱动桩化".to_string();
                } else {
                    let (a, b) = core_offset_range_khz(gpu);
                    core_min = a / 1000;
                    core_max = b / 1000;
                }
            }
            Err(e) => {
                supported = false;
                reason = e;
            }
        }
        Ok(json!({
            "Supported": supported,
            "Reason": reason,
            "GpuName": safe_full_name(gpu),
            "CoreOffsetMinMhz": core_min,
            "CoreOffsetMaxMhz": core_max,
        }))
    })();
    match data {
        Ok(d) => {
            let msg = "获取成功".to_string();
            let mut cache = cached_caps().lock().unwrap_or_else(|e| e.into_inner());
            cache.insert(key, (msg.clone(), d.clone()));
            Ok((msg, d))
        }
        Err(e) => Err(format!("曲线调校能力探测失败: {e}")),
    }
}

pub fn get_gpu_curve_status(gpu_index: Option<i32>) -> Result<(String, Value), String> {
    let idx = gpu_index.unwrap_or(-1);
    let gpu = gpu_handle(idx).map_err(|e| format!("获取曲线状态失败: {e}"))?;
    let curve = get_vf_curve(gpu).map_err(|e| format!("获取曲线状态失败: {e}"))?;
    let (core_min_khz, core_max_khz) = core_offset_range_khz(gpu);
    let (mem_min_khz, mem_max_khz) = get_memory_offset_range_khz(gpu);
    let op = effective_operating_point(&curve);
    let nvml_max_sm = nvml::global().ok().and_then(|n| n.max_sm_clock(resolve_index(idx)).ok());
    let operating = match op {
        Some((mv, mhz)) => json!({ "Mv": mv, "Mhz": mhz }),
        None => Value::Null,
    };
    Ok((
        "获取成功".to_string(),
        json!({
            "CoreOffsetMhz": get_core_offset_khz(gpu) / 1000,
            "CoreOffsetMinMhz": core_min_khz / 1000,
            "CoreOffsetMaxMhz": core_max_khz / 1000,
            "MemoryOffsetMhz": get_memory_offset_khz(gpu) / 1000,
            "MemoryOffsetMinMhz": mem_min_khz / 1000,
            "MemoryOffsetMaxMhz": mem_max_khz / 1000,
            "BaseMemoryClockMhz": base_memory_clock_mhz(gpu),
            "OperatingPoint": operating,
            "NvmlMaxSmClockMhz": nvml_max_sm,
        }),
    ))
}

pub fn set_gpu_offsets(core_offset_mhz: i32, memory_offset_mhz: i32, gpu_index: Option<i32>) -> Result<(String, Value), String> {
    let idx = gpu_index.unwrap_or(-1);
    let gpu = gpu_handle(idx).map_err(|e| format!("应用频率偏移失败: {e}"))?;
    let (core_min, core_max) = core_offset_range_khz(gpu);
    let (mem_min, mem_max) = get_memory_offset_range_khz(gpu);
    let core_khz = (core_offset_mhz.saturating_mul(1000)).clamp(core_min, core_max);
    let mem_khz = (memory_offset_mhz.saturating_mul(1000)).clamp(mem_min, mem_max);
    let log = apply_offsets(gpu, core_khz, mem_khz)?;
    Ok((log.join("; "), Value::Null))
}

pub fn reset_gpu_curve(gpu_index: Option<i32>) -> Result<(String, Value), String> {
    let idx = gpu_index.unwrap_or(-1);
    let gpu = gpu_handle(idx).map_err(|e| format!("重置曲线调校失败: {e}"))?;
    let log = clear_curve(gpu)?;
    Ok((log.join("; "), Value::Null))
}

// ---- GPU 风扇占空比（NVAPI NvAPI_GPU_GetCoolerSettings）----
const ID_GPU_GET_COOLER_SETTINGS: u32 = 0xDA14_1340;
const NVAPI_COOLER_TARGET_ALL: i32 = 7;
const MAX_COOLERS_PER_GPU: usize = 20;

#[repr(C)]
#[derive(Clone, Copy)]
struct NvCoolerEntry {
    // type, controller, defaultMin, defaultMax, currentMin, currentMax,
    // currentLevel, defaultPolicy, currentPolicy, target, controlType, active
    fields: [i32; 12],
}

#[repr(C)]
struct NvCoolerSettings {
    version: u32,
    count: u32,
    coolers: [NvCoolerEntry; MAX_COOLERS_PER_GPU],
}

// ABI 尺寸与 NVAPI 头一致（与 LibreHardwareMonitor NvCoolerSettings 对齐）
const _: [(); 968] = [(); std::mem::size_of::<NvCoolerSettings>()];

type GetCoolerSettingsFn = unsafe extern "system" fn(*mut c_void, i32, *mut NvCoolerSettings) -> i32;

fn read_cooler_duty_raw(gpu_index: i32) -> Result<i32, String> {
    ensure_initialized()?;
    let gpu = gpu_handle(gpu_index)?;
    let a = api()?;
    let p = iface(a, ID_GPU_GET_COOLER_SETTINGS)?;
    let f: GetCoolerSettingsFn = unsafe { std::mem::transmute_copy(&p) };
    let mut st = NvCoolerSettings {
        version: make_version(std::mem::size_of::<NvCoolerSettings>(), 2),
        count: 0,
        coolers: [NvCoolerEntry { fields: [0; 12] }; MAX_COOLERS_PER_GPU],
    };
    let rc = unsafe { f(gpu, NVAPI_COOLER_TARGET_ALL, &mut st) };
    check(rc, "NvAPI_GPU_GetCoolerSettings")?;
    let n = (st.count as usize).min(MAX_COOLERS_PER_GPU);
    let mut fallback = None;
    for c in st.coolers.iter().take(n) {
        let lvl = c.fields[6]; // currentLevel（0..=100 %）
        if (0..=100).contains(&lvl) {
            if c.fields[11] != 0 {
                return Ok(lvl); // 优先当前激活的风扇
            }
            if fallback.is_none() {
                fallback = Some(lvl);
            }
        }
    }
    fallback.ok_or_else(|| "NVAPI 未返回有效风扇占空比".to_string())
}

/// 诊断：一次性打印 NVML/NVAPI 风扇占空比各接口的真实返回，供 jlcctl gpu-fan 使用。
pub fn gpu_fan_diag() -> String {
    let mut out = String::new();
    match crate::nvml::global() {
        Ok(n) => {
            out.push_str(&format!("NVML nvmlDeviceGetFanSpeed: {:?}\n", n.fan_percent(0)));
            out.push_str(&format!("NVML nvmlDeviceGetFanSpeed_v2: {:?}\n", n.fan_speed_v2(0, 0)));
            out.push_str(&format!("NVML nvmlDeviceGetTargetFanSpeed: {:?}\n", n.target_fan_speed(0, 0)));
            out.push_str(&format!("NVML nvmlDeviceGetNumFans: {:?}\n", n.num_fans(0)));
            out.push_str(&format!("NVML nvmlDeviceGetFanSpeedRPM(fixed): {:?}\n", n.fan_rpm(0)));
        }
        Err(e) => out.push_str(&format!("NVML init failed: {e}\n")),
    }
    if let Err(e) = ensure_initialized() {
        out.push_str(&format!("NVAPI init failed: {e}\n"));
        return out;
    }
    let gpu = match gpu_handle(0) {
        Ok(g) => g,
        Err(e) => {
            out.push_str(&format!("NVAPI gpu_handle failed: {e}\n"));
            return out;
        }
    };
    if let Ok(a) = api() {
        if let Ok(p) = iface(a, ID_GPU_GET_COOLER_SETTINGS) {
            let f: GetCoolerSettingsFn = unsafe { std::mem::transmute_copy(&p) };
            for target in [NVAPI_COOLER_TARGET_ALL] {
                let mut st = NvCoolerSettings {
                    version: make_version(std::mem::size_of::<NvCoolerSettings>(), 2),
                    count: 0,
                    coolers: [NvCoolerEntry { fields: [0; 12] }; MAX_COOLERS_PER_GPU],
                };
                let rc = unsafe { f(gpu, target, &mut st) };
                out.push_str(&format!(
                    "NVAPI GetCoolerSettings(target={target}): rc={rc} ({}) version=0x{:X} count={}\n",
                    describe_status(rc), st.version, st.count
                ));
                for (i, c) in st.coolers.iter().take((st.count as usize).min(4)).enumerate() {
                    out.push_str(&format!(
                        "  cooler[{}] type={} ctrl={} curLevel={} defLevel={} active={} min={} max={}\n",
                        i, c.fields[0], c.fields[1], c.fields[6], c.fields[7], c.fields[11], c.fields[4], c.fields[5]
                    ));
                }
            }
        }
    }
    out
}

/// GPU 风扇真实 PWM 占空比（0..=100 %），NVAPI CoolerSettings.CurrentLevel，1.5s 缓存。
/// 笔记本 EC 控风时 NVML `nvmlDeviceGetFanSpeed` 常返回不支持（-1），用本接口兜底。
pub fn gpu_fan_duty_percent(gpu_index: Option<i32>) -> Option<i32> {
    use std::time::{Duration, Instant};
    static CACHE: OnceLock<Mutex<Option<(Instant, Option<i32>)>>> = OnceLock::new();
    let lock = CACHE.get_or_init(|| Mutex::new(None));
    {
        let g = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, v)) = g.as_ref() {
            if at.elapsed() < Duration::from_millis(1500) {
                return *v;
            }
        }
    }
    let val = read_cooler_duty_raw(gpu_index.unwrap_or(-1))
        .ok()
        .filter(|v| (0..=100).contains(v));
    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
    *g = Some((Instant::now(), val));
    val
}
