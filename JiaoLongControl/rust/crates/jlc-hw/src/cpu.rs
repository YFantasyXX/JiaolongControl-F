//! CPU 身份与使用率采样（不依赖 LibreHardwareMonitor）。
//!
//! - 使用率：NtQuerySystemInformation(SystemProcessorPerformanceInformation) 逐逻辑处理器差分，
//!   再按 SMT 两两合并成物理核（与现版 HardwareMonitorService 的合并口径一致：24 线程 -> 12 核）。
//! - 频率：CallNtPowerInformation(ProcessorInformation) 的 CurrentMhz 取平均。
//! - 型号/基频：HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0。

use crate::win;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PerfInfo {
    idle: i64,
    kernel: i64,
    user: i64,
    dpc: i64,
    interrupt: i64,
    interrupt_count: u32,
    _pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Ppi {
    number: u32,
    max_mhz: u32,
    current_mhz: u32,
    mhz_limit: u32,
    max_idle: u32,
    current_idle: u32,
}

#[link(name = "ntdll")]
extern "system" {
    fn NtQuerySystemInformation(
        system_information_class: u32,
        system_information: *mut c_void,
        system_information_length: u32,
        return_length: *mut u32,
    ) -> i32;
}

type CallNtPowerInformationFn = unsafe extern "system" fn(
    u32,
    *mut c_void,
    u32,
    *mut c_void,
    u32,
) -> i32;

/// powrprof 未随 rust-mingw 自带导入库，这里运行时 LoadLibrary 取地址（只取一次）。
fn call_nt_power_information(
    level: u32,
    input: *mut c_void,
    input_len: u32,
    output: *mut c_void,
    output_len: u32,
) -> i32 {
    static F: OnceLock<Option<CallNtPowerInformationFn>> = OnceLock::new();
    let f = F.get_or_init(|| {
        let lib = crate::win::DynamicLibrary::load("powrprof.dll")?;
        let sym: Option<CallNtPowerInformationFn> = unsafe { lib.symbol("CallNtPowerInformation") };
        match sym {
            Some(f) => {
                std::mem::forget(lib);
                Some(f)
            }
            None => None,
        }
    });
    match f {
        Some(f) => unsafe { f(level, input, input_len, output, output_len) },
        None => -1,
    }
}

#[derive(Debug, Clone, Default)]
pub struct CpuIdentity {
    pub name: String,
    pub cores: u32,
    pub threads: u32,
    pub base_mhz: u32,
}

pub fn identity() -> CpuIdentity {
    // 注册表 + 核心数读取很便宜，但每 2 秒快照都会调用：缓存一次即可（进程生命周期内恒定）
    static ID: OnceLock<CpuIdentity> = OnceLock::new();
    ID.get_or_init(|| {
        let name = win::reg_string(
            r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
            "ProcessorNameString",
        )
        .unwrap_or_default();
        let base_mhz = win::reg_dword(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "~MHz")
            .unwrap_or(0);
        let threads = std::thread::available_parallelism()
            .map(|v| v.get() as u32)
            .unwrap_or(1);
        // 台式/移动 Ryzen 与大多数 x86 为 SMT2：逻辑处理器数 / 2 即物理核数。
        let cores = if threads >= 2 && threads % 2 == 0 {
            threads / 2
        } else {
            threads
        };
        CpuIdentity {
            name,
            cores,
            threads,
            base_mhz,
        }
    })
    .clone()
}

#[derive(Debug, Clone, Default)]
pub struct CpuUsage {
    pub usage: u32,
    pub per_core: Vec<u32>,
    pub per_core_mhz: Vec<u32>,
    pub frequency_mhz: u32,
}

fn query_perf() -> Vec<PerfInfo> {
    let n = std::thread::available_parallelism()
        .map(|v| v.get())
        .unwrap_or(1);
    let mut buf = vec![PerfInfo::default(); n];
    let mut ret = 0u32;
    let rc = unsafe {
        NtQuerySystemInformation(
            8, // SystemProcessorPerformanceInformation
            buf.as_mut_ptr() as *mut c_void,
            (n * std::mem::size_of::<PerfInfo>()) as u32,
            &mut ret,
        )
    };
    if rc != 0 || ret == 0 {
        return Vec::new();
    }
    let cnt = (ret as usize) / std::mem::size_of::<PerfInfo>();
    buf.truncate(cnt.min(n));
    buf
}

fn read_ppi() -> Vec<Ppi> {
    let n = std::thread::available_parallelism()
        .map(|v| v.get() as u32)
        .unwrap_or(1);
    let mut buf = vec![Ppi::default(); n as usize];
    let rc = call_nt_power_information(
        11, // ProcessorInformation
        std::ptr::null_mut(),
        0,
        buf.as_mut_ptr() as *mut c_void,
        n * std::mem::size_of::<Ppi>() as u32,
    );
    if rc != 0 {
        return Vec::new();
    }
    buf
}

fn read_current_mhz() -> u32 {
    let buf = read_ppi();
    if buf.is_empty() {
        return 0;
    }
    let sum: u64 = buf.iter().map(|p| p.current_mhz as u64).sum();
    (sum as f64 / buf.len() as f64).round() as u32
}

/// 逐物理核当前频率（逻辑处理器按 SMT 两两合并，与 per_core 使用率口径一致）
fn read_per_core_mhz() -> Vec<u32> {
    let buf = read_ppi();
    let n = buf.len();
    if n == 0 {
        return Vec::new();
    }
    if n >= 2 && n % 2 == 0 {
        let c = n / 2;
        (0..c)
            .map(|i| ((buf[i].current_mhz as u64 + buf[i + c].current_mhz as u64) / 2) as u32)
            .collect()
    } else {
        buf.iter().map(|p| p.current_mhz).collect()
    }
}

fn usage_pct(prev: &PerfInfo, cur: &PerfInfo) -> u32 {
    let total = (cur.kernel - prev.kernel) + (cur.user - prev.user);
    let idle = cur.idle - prev.idle;
    if total <= 0 {
        return 0;
    }
    let busy = total - idle;
    ((busy as f64) * 100.0 / (total as f64)).clamp(0.0, 100.0) as u32
}

static LAST: OnceLock<Mutex<Option<Vec<PerfInfo>>>> = OnceLock::new();

/// 采样一次；首次调用无历史差分，返回 0 使用率。
/// 建议外部保持 >=300ms 调用间隔（与现版 LHM 缓存一致）。
pub fn sample_usage() -> CpuUsage {
    let cur = query_perf();
    let lock = LAST.get_or_init(|| Mutex::new(None));
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());

    let per_logical: Vec<u32> = match guard.as_ref() {
        Some(prev) if prev.len() == cur.len() && !cur.is_empty() => prev
            .iter()
            .zip(cur.iter())
            .map(|(p, c)| usage_pct(p, c))
            .collect(),
        _ => vec![0; cur.len()],
    };
    *guard = Some(cur);

    let usage = if per_logical.is_empty() {
        0
    } else {
        (per_logical.iter().map(|&v| v as u32).sum::<u32>() as f64 / per_logical.len() as f64)
            .round() as u32
    };

    // 24 逻辑核 -> 12 物理核：索引 i 与 i+cores 视为同一物理核的兄弟线程（与 C# 的 span 处理一致）
    let n = per_logical.len();
    let per_core = if n >= 2 && n % 2 == 0 {
        let c = n / 2;
        (0..c)
            .map(|i| {
                ((per_logical[i] as f64 + per_logical[i + c] as f64) / 2.0).round() as u32
            })
            .collect()
    } else {
        per_logical.clone()
    };

    CpuUsage {
        usage,
        per_core,
        per_core_mhz: read_per_core_mhz(),
        frequency_mhz: read_current_mhz(),
    }
}
