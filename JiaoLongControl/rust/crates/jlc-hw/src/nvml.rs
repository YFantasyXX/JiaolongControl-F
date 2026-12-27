//! NVML 动态加载层：GPU 读数与锁频/锁显存。
//!
//! 不依赖 nvml.dll 导入库，运行时 LoadLibrary("nvml.dll") 并按名字取导出函数，
//! 与现版 NvmlInterop + NvidiaGpuController 的数值语义一致。

#![allow(non_snake_case)]

use crate::win::DynamicLibrary;
use std::ffi::{c_char, c_void, CStr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const CLOCK_SM: u32 = 1;
const CLOCK_MEM: u32 = 2;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct NvmlMemory {
    total: u64,
    free: u64,
    used: u64,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct NvmlUtilization {
    gpu: u32,
    memory: u32,
}

pub struct Nvml {
    lib: DynamicLibrary,
}

impl Nvml {
    fn new() -> Result<Self, String> {
        let lib = DynamicLibrary::load("nvml.dll")
            .or_else(|| {
                let pf = std::env::var("ProgramFiles")
                    .unwrap_or_else(|_| r"C:\Program Files".to_string());
                let p = format!(r"{}\NVIDIA Corporation\NVSMI\nvml.dll", pf);
                DynamicLibrary::load(&p)
            })
            .ok_or_else(|| "未找到 nvml.dll（请确认已安装 NVIDIA 显卡驱动）".to_string())?;
        let n = Self { lib };
        let f: unsafe extern "system" fn() -> i32 = unsafe { n.sym("nvmlInit_v2")? };
        let rc = unsafe { f() };
        n.check(rc, "nvmlInit_v2")?;
        Ok(n)
    }

    unsafe fn sym<T: Copy>(&self, name: &str) -> Result<T, String> {
        self.lib
            .symbol::<T>(name)
            .ok_or_else(|| format!("NVML 缺少导出 {name}"))
    }

    fn error_string(&self, code: i32) -> String {
        unsafe {
            let f: Option<unsafe extern "system" fn(i32) -> *const c_char> =
                self.lib.symbol("nvmlErrorString");
            if let Some(f) = f {
                let p = f(code);
                if !p.is_null() {
                    return CStr::from_ptr(p).to_string_lossy().to_string();
                }
            }
        }
        String::new()
    }

    fn check(&self, rc: i32, api: &str) -> Result<(), String> {
        if rc == 0 {
            Ok(())
        } else {
            Err(format!(
                "NVML {api} 失败 (代码 {rc}): {}",
                self.error_string(rc)
            ))
        }
    }

    fn device(&self, index: u32) -> Result<*mut c_void, String> {
        let f: unsafe extern "system" fn(u32, *mut *mut c_void) -> i32 =
            unsafe { self.sym("nvmlDeviceGetHandleByIndex_v2")? };
        let mut dev: *mut c_void = std::ptr::null_mut();
        let rc = unsafe { f(index, &mut dev) };
        self.check(rc, "nvmlDeviceGetHandleByIndex_v2")?;
        Ok(dev)
    }

    pub fn device_name(&self, index: u32) -> Result<String, String> {
        let dev = self.device(index)?;
        let f: unsafe extern "system" fn(*mut c_void, *mut c_char, u32) -> i32 =
            unsafe { self.sym("nvmlDeviceGetName")? };
        let mut buf = [0i8; 128];
        let rc = unsafe { f(dev, buf.as_mut_ptr(), buf.len() as u32) };
        self.check(rc, "nvmlDeviceGetName")?;
        Ok(unsafe { CStr::from_ptr(buf.as_ptr()) }
            .to_string_lossy()
            .to_string())
    }

    pub fn driver_version(&self) -> Result<String, String> {
        let f: unsafe extern "system" fn(*mut c_char, u32) -> i32 =
            unsafe { self.sym("nvmlSystemGetDriverVersion")? };
        let mut buf = [0i8; 80];
        let rc = unsafe { f(buf.as_mut_ptr(), buf.len() as u32) };
        self.check(rc, "nvmlSystemGetDriverVersion")?;
        Ok(unsafe { CStr::from_ptr(buf.as_ptr()) }
            .to_string_lossy()
            .to_string())
    }

    pub fn memory_info(&self, index: u32) -> Result<(f64, f64, f64, u64), String> {
        let dev = self.device(index)?;
        let f: unsafe extern "system" fn(*mut c_void, *mut NvmlMemory) -> i32 =
            unsafe { self.sym("nvmlDeviceGetMemoryInfo")? };
        let mut m = NvmlMemory::default();
        let rc = unsafe { f(dev, &mut m) };
        self.check(rc, "nvmlDeviceGetMemoryInfo")?;
        const MB: f64 = 1024.0 * 1024.0;
        Ok((
            m.total as f64 / MB,
            m.used as f64 / MB,
            m.free as f64 / MB,
            m.total,
        ))
    }

    pub fn utilization(&self, index: u32) -> Result<(u32, u32), String> {
        let dev = self.device(index)?;
        let f: unsafe extern "system" fn(*mut c_void, *mut NvmlUtilization) -> i32 =
            unsafe { self.sym("nvmlDeviceGetUtilizationRates")? };
        let mut u = NvmlUtilization::default();
        let rc = unsafe { f(dev, &mut u) };
        self.check(rc, "nvmlDeviceGetUtilizationRates")?;
        Ok((u.gpu, u.memory))
    }

    pub fn clock_info(&self, index: u32, clock_type: u32) -> Result<u32, String> {
        let dev = self.device(index)?;
        let f: unsafe extern "system" fn(*mut c_void, u32, *mut u32) -> i32 =
            unsafe { self.sym("nvmlDeviceGetClockInfo")? };
        let mut v = 0u32;
        let rc = unsafe { f(dev, clock_type, &mut v) };
        self.check(rc, "nvmlDeviceGetClockInfo")?;
        Ok(v)
    }

    pub fn core_clock(&self, index: u32) -> Result<u32, String> {
        self.clock_info(index, CLOCK_SM)
    }

    pub fn memory_clock(&self, index: u32) -> Result<u32, String> {
        self.clock_info(index, CLOCK_MEM)
    }

    pub fn temperature(&self, index: u32) -> Result<u32, String> {
        let dev = self.device(index)?;
        let f: unsafe extern "system" fn(*mut c_void, u32, *mut u32) -> i32 =
            unsafe { self.sym("nvmlDeviceGetTemperature")? };
        let mut v = 0u32;
        // sensor 0 = NVML_TEMPERATURE_GPU
        let rc = unsafe { f(dev, 0, &mut v) };
        self.check(rc, "nvmlDeviceGetTemperature")?;
        Ok(v)
    }

    pub fn power_usage_w(&self, index: u32) -> Result<f64, String> {
        let dev = self.device(index)?;
        let f: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32 =
            unsafe { self.sym("nvmlDeviceGetPowerUsage")? };
        let mut mw = 0u32;
        let rc = unsafe { f(dev, &mut mw) };
        self.check(rc, "nvmlDeviceGetPowerUsage")?;
        Ok(mw as f64 / 1000.0)
    }

    pub fn power_limit_w(&self, index: u32) -> Result<f64, String> {
        let dev = self.device(index)?;
        let f: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32 =
            unsafe { self.sym("nvmlDeviceGetPowerManagementLimit")? };
        let mut mw = 0u32;
        let rc = unsafe { f(dev, &mut mw) };
        if rc == 0 && mw > 0 {
            return Ok(mw as f64 / 1000.0);
        }
        // 部分移动端驱动 GetPowerManagementLimit 返回不支持，退回 EnforcedPowerLimit
        if let Some(f2) = unsafe {
            self.lib.symbol::<unsafe extern "system" fn(*mut c_void, *mut u32) -> i32>(
                "nvmlDeviceGetEnforcedPowerLimit",
            )
        } {
            let mut mw2 = 0u32;
            let rc2 = unsafe { f2(dev, &mut mw2) };
            if rc2 == 0 && mw2 > 0 {
                return Ok(mw2 as f64 / 1000.0);
            }
        }
        self.check(rc, "nvmlDeviceGetPowerManagementLimit")?;
        Ok(mw as f64 / 1000.0)
    }

    pub fn fan_percent(&self, index: u32) -> Result<u32, String> {
        let dev = self.device(index)?;
        let f: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32 =
            unsafe { self.sym("nvmlDeviceGetFanSpeed")? };
        let mut v = 0u32;
        let rc = unsafe { f(dev, &mut v) };
        self.check(rc, "nvmlDeviceGetFanSpeed")?;
        Ok(v)
    }

    /// 显卡风扇目标转速 (RPM)。R565+ `nvmlDeviceGetFanSpeedRPM` 入参为 `nvmlFanSpeedInfo_t`
    /// （`version | fan | speed` 三个 u32，版本号 = size | (1<<24)），旧驱动可能不支持。
    pub fn fan_rpm(&self, index: u32) -> Result<u32, String> {
        #[repr(C)]
        struct NvmlFanSpeedInfo {
            version: u32,
            fan: u32,
            speed: u32,
        }
        const _: [(); 12] = [(); std::mem::size_of::<NvmlFanSpeedInfo>()];
        let dev = self.device(index)?;
        let f: unsafe extern "system" fn(*mut c_void, *mut NvmlFanSpeedInfo) -> i32 =
            unsafe { self.sym("nvmlDeviceGetFanSpeedRPM")? };
        let mut info = NvmlFanSpeedInfo { version: 12 | (1u32 << 24), fan: 0, speed: 0 };
        let rc = unsafe { f(dev, &mut info) };
        self.check(rc, "nvmlDeviceGetFanSpeedRPM")?;
        Ok(info.speed)
    }

    /// `nvmlDeviceGetFanSpeed_v2`：指定风扇的转速百分比（%）。
    pub fn fan_speed_v2(&self, index: u32, fan: u32) -> Result<u32, String> {
        let dev = self.device(index)?;
        let f: unsafe extern "system" fn(*mut c_void, u32, *mut u32) -> i32 =
            unsafe { self.sym("nvmlDeviceGetFanSpeed_v2")? };
        let mut v = 0u32;
        let rc = unsafe { f(dev, fan, &mut v) };
        self.check(rc, "nvmlDeviceGetFanSpeed_v2")?;
        Ok(v)
    }

    /// `nvmlDeviceGetTargetFanSpeed`：指定风扇的目标转速百分比（%）。
    pub fn target_fan_speed(&self, index: u32, fan: u32) -> Result<u32, String> {
        let dev = self.device(index)?;
        let f: unsafe extern "system" fn(*mut c_void, u32, *mut u32) -> i32 =
            unsafe { self.sym("nvmlDeviceGetTargetFanSpeed")? };
        let mut v = 0u32;
        let rc = unsafe { f(dev, fan, &mut v) };
        self.check(rc, "nvmlDeviceGetTargetFanSpeed")?;
        Ok(v)
    }

    /// `nvmlDeviceGetNumFans`：设备风扇数量。
    pub fn num_fans(&self, index: u32) -> Result<u32, String> {
        let dev = self.device(index)?;
        let f: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32 =
            unsafe { self.sym("nvmlDeviceGetNumFans")? };
        let mut v = 0u32;
        let rc = unsafe { f(dev, &mut v) };
        self.check(rc, "nvmlDeviceGetNumFans")?;
        Ok(v)
    }

    pub fn performance_state(&self, index: u32) -> Result<i32, String> {
        let dev = self.device(index)?;
        let f: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 =
            unsafe { self.sym("nvmlDeviceGetPerformanceState")? };
        let mut v = 0i32;
        let rc = unsafe { f(dev, &mut v) };
        self.check(rc, "nvmlDeviceGetPerformanceState")?;
        Ok(v)
    }

    pub fn throttle_reasons(&self, index: u32) -> Result<String, String> {
        let dev = self.device(index)?;
        let f: unsafe extern "system" fn(*mut c_void, *mut u64) -> i32 =
            unsafe { self.sym("nvmlDeviceGetCurrentClocksThrottleReasons")? };
        let mut bits = 0u64;
        let rc = unsafe { f(dev, &mut bits) };
        self.check(rc, "nvmlDeviceGetCurrentClocksThrottleReasons")?;
        if bits == 0 {
            return Ok("无".to_string());
        }
        let mut reasons: Vec<&str> = Vec::new();
        if bits & 0x1 != 0 {
            reasons.push("空闲");
        }
        if bits & 0x2 != 0 {
            reasons.push("应用时钟设置");
        }
        if bits & 0x4 != 0 {
            reasons.push("功耗墙");
        }
        if bits & 0x8 != 0 {
            reasons.push("硬件降频");
        }
        if bits & 0x10 != 0 {
            reasons.push("同步加速");
        }
        if bits & 0x20 != 0 {
            reasons.push("温度墙");
        }
        if bits & 0x40 != 0 {
            reasons.push("硬件温度墙");
        }
        if bits & 0x80 != 0 {
            reasons.push("功耗制动");
        }
        if bits & 0x100 != 0 {
            reasons.push("显示时钟限制");
        }
        if reasons.is_empty() {
            Ok(format!("0x{bits:X}"))
        } else {
            Ok(reasons.join(" / "))
        }
    }

    pub fn pcie_link(&self, index: u32) -> Result<(u32, u32), String> {
        let dev = self.device(index)?;
        let fg: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32 =
            unsafe { self.sym("nvmlDeviceGetCurrPcieLinkGeneration")? };
        let fw: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32 =
            unsafe { self.sym("nvmlDeviceGetCurrPcieLinkWidth")? };
        let mut gen = 0u32;
        let mut width = 0u32;
        let rc = unsafe { fg(dev, &mut gen) };
        self.check(rc, "nvmlDeviceGetCurrPcieLinkGeneration")?;
        let rc = unsafe { fw(dev, &mut width) };
        self.check(rc, "nvmlDeviceGetCurrPcieLinkWidth")?;
        Ok((gen, width))
    }

    fn max_clock(&self, index: u32, clock_type: u32) -> Result<u32, String> {
        let dev = self.device(index)?;
        let f: unsafe extern "system" fn(*mut c_void, u32, *mut u32) -> i32 =
            unsafe { self.sym("nvmlDeviceGetMaxClockInfo")? };
        let mut v = 0u32;
        let rc = unsafe { f(dev, clock_type, &mut v) };
        self.check(rc, "nvmlDeviceGetMaxClockInfo")?;
        Ok(v)
    }

    pub fn max_sm_clock(&self, index: u32) -> Result<u32, String> {
        self.max_clock(index, CLOCK_SM)
    }

    pub fn max_mem_clock(&self, index: u32) -> Result<u32, String> {
        self.max_clock(index, CLOCK_MEM)
    }

    fn set_locked_range(
        &self,
        index: u32,
        min_mhz: u32,
        max_mhz: u32,
        api: &str,
    ) -> Result<(), String> {
        let (lo, hi) = if min_mhz > max_mhz {
            (max_mhz, min_mhz)
        } else {
            (min_mhz, max_mhz)
        };
        let dev = self.device(index)?;
        let f: unsafe extern "system" fn(*mut c_void, u32, u32) -> i32 = unsafe { self.sym(api)? };
        let rc = unsafe { f(dev, lo, hi) };
        self.check(rc, api)
    }

    fn reset_locked(&self, index: u32, api: &str) -> Result<(), String> {
        let dev = self.device(index)?;
        let f: unsafe extern "system" fn(*mut c_void) -> i32 = unsafe { self.sym(api)? };
        let rc = unsafe { f(dev) };
        self.check(rc, api)
    }

    pub fn set_gpu_locked_clocks(&self, index: u32, min_mhz: u32, max_mhz: u32) -> Result<(), String> {
        self.set_locked_range(index, min_mhz, max_mhz, "nvmlDeviceSetGpuLockedClocks")
    }

    pub fn reset_gpu_locked_clocks(&self, index: u32) -> Result<(), String> {
        self.reset_locked(index, "nvmlDeviceResetGpuLockedClocks")
    }

    pub fn set_memory_locked_clocks(
        &self,
        index: u32,
        min_mhz: u32,
        max_mhz: u32,
    ) -> Result<(), String> {
        self.set_locked_range(index, min_mhz, max_mhz, "nvmlDeviceSetMemoryLockedClocks")
    }

    pub fn reset_memory_locked_clocks(&self, index: u32) -> Result<(), String> {
        self.reset_locked(index, "nvmlDeviceResetMemoryLockedClocks")
    }
}

struct NvmlState {
    good: Option<&'static Nvml>,
    last_err: String,
    last_try: Instant,
}

static NVML: Mutex<Option<NvmlState>> = Mutex::new(None);

/// 进程级 NVML 单例：成功后永久复用；首次失败不永久缓存，30s 退避后重试
/// （驱动刚加载/休眠恢复的短暂失败不会导致整个进程生命周期读不到 GPU）。
pub fn global() -> Result<&'static Nvml, String> {
    let mut g = NVML.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(st) = g.as_ref() {
        if let Some(n) = st.good {
            return Ok(n);
        }
        if st.last_try.elapsed() < Duration::from_secs(30) {
            return Err(st.last_err.clone());
        }
    }
    match Nvml::new() {
        Ok(n) => {
            let leaked: &'static Nvml = Box::leak(Box::new(n));
            *g = Some(NvmlState { good: Some(leaked), last_err: String::new(), last_try: Instant::now() });
            Ok(leaked)
        }
        Err(e) => {
            *g = Some(NvmlState { good: None, last_err: e.clone(), last_try: Instant::now() });
            Err(e)
        }
    }
}

/// 单卡聚合读数（所有子项容错，失败用默认值；顶层失败表示无 NVML/显卡）。
#[derive(Debug, Clone, Default)]
pub struct GpuRead {
    pub name: String,
    pub driver_version: String,
    pub utilization: u32,
    pub memory_utilization: u32,
    pub core_clock_mhz: u32,
    pub memory_clock_mhz: u32,
    pub temperature: i32,
    pub power_w: f64,
    pub power_limit_w: f64,
    pub fan_percent: i32,
    pub fan_rpm: u32,
    pub pstate: i32,
    pub throttle: String,
    pub pcie_gen: u32,
    pub pcie_width: u32,
    pub max_sm_mhz: u32,
    pub max_mem_mhz: u32,
    pub mem_total_mb: f64,
    pub mem_used_mb: f64,
    pub mem_free_mb: f64,
    pub memory_total_bytes: u64,
}

pub fn read_gpu(index: u32) -> Result<GpuRead, String> {
    let n = global()?;
    let mut g = GpuRead {
        temperature: -1,
        fan_percent: -1,
        pstate: -1,
        throttle: String::new(),
        ..Default::default()
    };
    g.name = n.device_name(index).unwrap_or_else(|_| "N/A".to_string());
    g.driver_version = n.driver_version().unwrap_or_else(|_| "N/A".to_string());
    if let Ok((u, m)) = n.utilization(index) {
        g.utilization = u;
        g.memory_utilization = m;
    }
    g.core_clock_mhz = n.core_clock(index).unwrap_or(0);
    g.memory_clock_mhz = n.memory_clock(index).unwrap_or(0);
    g.temperature = n.temperature(index).map(|v| v as i32).unwrap_or(-1);
    g.power_w = n.power_usage_w(index).unwrap_or(0.0);
    g.power_limit_w = n.power_limit_w(index).unwrap_or(0.0);
    let has_nvml_fan = n.num_fans(index).unwrap_or(0) > 0;
    g.fan_percent = if has_nvml_fan {
        n.fan_percent(index)
            .or_else(|_| n.fan_speed_v2(index, 0))
            .map(|v| v as i32)
            .unwrap_or(-1)
    } else {
        -1
    };
    g.fan_rpm = if has_nvml_fan { n.fan_rpm(index).unwrap_or(0) } else { 0 };
    g.pstate = n.performance_state(index).unwrap_or(-1);
    g.throttle = n.throttle_reasons(index).unwrap_or_default();
    if let Ok((gen, width)) = n.pcie_link(index) {
        g.pcie_gen = gen;
        g.pcie_width = width;
    }
    g.max_sm_mhz = n.max_sm_clock(index).unwrap_or(0);
    g.max_mem_mhz = n.max_mem_clock(index).unwrap_or(0);
    if let Ok((total, used, free, total_bytes)) = n.memory_info(index) {
        g.mem_total_mb = total.round();
        g.mem_used_mb = used.round();
        g.mem_free_mb = free.round();
        g.memory_total_bytes = total_bytes;
    }
    Ok(g)
}
