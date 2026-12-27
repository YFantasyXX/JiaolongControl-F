//! 固件 EC 方法（root\WMI MICommonInterface → MiInterface），对齐现版 `MethodServices`。
//!
//! 协议：32 字节缓冲区，`[1]=方法类型`（250 读 / 251 写），`[3]=方法名`，写入值从 `[4]` 起。
//! 方法名（与 C# `MethodName` 同值）：8 SystemPerMode / 9 GpuMode / 10 RgbKeyboardStatus /
//! 11 FnLock / 12 TPLock / 13 CPUGPUFanSpeed / 15 Ambientlight / 16 RGBKeyboardMode /
//! 17 RGBKeyboardColor / 18 RGBKeyboardBrightness / 19 SystemAcType / 20 MaxFanSpeedSwitch /
//! 21 MaxFanSpeed / 22 CPUThermometer / 23 CPUPower。
//!
//! 读类方法只读 `OutData`；写类只需调用成功。会话经 `wmi::with_session` 线程内复用。

use crate::wmi::{self, Wmi};

pub const MI_GET: u8 = 250;
pub const MI_SET: u8 = 251;

pub const METHOD_SYSTEM_PER_MODE: u8 = 8;
pub const METHOD_GPU_MODE: u8 = 9;
pub const METHOD_KEYBOARD_STATUS: u8 = 10;
pub const METHOD_FN_LOCK: u8 = 11;
pub const METHOD_TP_LOCK: u8 = 12;
pub const METHOD_FAN_SPEED: u8 = 13;
pub const METHOD_AMBIENT_LIGHT: u8 = 15;
pub const METHOD_RGB_MODE: u8 = 16;
pub const METHOD_RGB_COLOR: u8 = 17;
pub const METHOD_RGB_BRIGHTNESS: u8 = 18;
pub const METHOD_SYSTEM_AC_TYPE: u8 = 19;
pub const METHOD_MAX_FAN_SWITCH: u8 = 20;
pub const METHOD_MAX_FAN_SPEED: u8 = 21;
pub const METHOD_CPU_THERMOMETER: u8 = 22;
pub const METHOD_CPU_POWER: u8 = 23;

/// CPUPower 枚举（与现版 CPUPower 一致）
pub const CPU_POWER_LONG: u8 = 2;
pub const CPU_POWER_SHORT: u8 = 3;
pub const CPU_POWER_TEMP_WALL: u8 = 4;

fn mi_call(buf: &[u8; 32]) -> Result<Vec<u8>, String> {
    wmi::with_session("root\\WMI", |w: &Wmi| w.call_mi(buf)).map_err(|e| {
        if e.contains("0x80041003") || e.contains("0x80070005") {
            format!("需要管理员权限（固件 EC 方法 MICommonInterface）: {e}")
        } else {
            e
        }
    })
}

/// 读方法：`payload` 从 [4] 起填（多数方法为空）。
pub fn get_bytes(method: u8, payload: &[u8]) -> Result<Vec<u8>, String> {
    let mut buf = [0u8; 32];
    buf[1] = MI_GET;
    buf[3] = method;
    for (i, &b) in payload.iter().enumerate() {
        if 4 + i < 32 {
            buf[4 + i] = b;
        }
    }
    mi_call(&buf)
}

/// 写方法：`values` 从 [4] 起填。
pub fn set_bytes(method: u8, values: &[u8]) -> Result<(), String> {
    let mut buf = [0u8; 32];
    buf[1] = MI_SET;
    buf[3] = method;
    for (i, &b) in values.iter().enumerate() {
        if 4 + i < 32 {
            buf[4 + i] = b;
        }
    }
    mi_call(&buf)?;
    Ok(())
}

/// 读单字节（对齐 MethodServices.GetValue<byte>：`OutData[4]`；失败返回 255）。
pub fn get_byte(method: u8) -> Result<u8, String> {
    let out = get_bytes(method, &[])?;
    Ok(out.get(4).copied().unwrap_or(255))
}

pub fn set_byte(method: u8, value: u8) -> Result<(), String> {
    set_bytes(method, &[value])
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FanSpeeds {
    pub cpu_rpm: i32,
    pub gpu_rpm: i32,
}

/// 读 CPU / GPU 风扇转速（EC 方法 CPUGPUFanSpeed）。结果缓存 1s（含失败，避免非管理员时每次快照都打 WMI）。
pub fn get_fan_speeds() -> Result<FanSpeeds, String> {
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    static CACHE: OnceLock<Mutex<Option<(Instant, Result<FanSpeeds, String>)>>> = OnceLock::new();
    let lock = CACHE.get_or_init(|| Mutex::new(None));
    {
        let g = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, v)) = g.as_ref() {
            if at.elapsed() < Duration::from_secs(1) {
                return v.clone();
            }
        }
    }
    let res = (|| -> Result<FanSpeeds, String> {
        // 优先：ACPI EC 内存窗口直读 EC RAM 0x849B..0x849E（F1HI/F1LO/F2HI/F2LO），零 WMI 调用
        if let Ok(ec) = crate::ec::global() {
            if ec.memory_window().is_some() {
                if let Some((cpu_rpm, gpu_rpm)) = ec.fan_rpms() {
                    return Ok(FanSpeeds { cpu_rpm, gpu_rpm });
                }
            }
        }
        // 兜底：EC 方法 CPUGPUFanSpeed（WMI）
        let out = get_bytes(METHOD_FAN_SPEED, &[])?;
        if out.len() < 8 {
            return Err(format!("CPUGPUFanSpeed 返回长度不足 ({} 字节)", out.len()));
        }
        let gpu = (out[5] as i32) << 8 | out[4] as i32;
        let cpu = (out[7] as i32) << 8 | out[6] as i32;
        Ok(FanSpeeds {
            cpu_rpm: cpu,
            gpu_rpm: gpu,
        })
    })();
    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
    *g = Some((Instant::now(), res.clone()));
    res
}

/// EC 原生 CPU 温度（MethodName.CPUThermometer=22，OutData[4] 单字节 °C）。
/// 旧版在 LHM 失败时用它兜底；现在作为 EC TSR6 不可用时的 EC 温度后备。缓存 1s（含失败，避免每次快照都打 WMI）。
pub fn get_cpu_thermometer() -> Result<u8, String> {
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    static CACHE: OnceLock<Mutex<Option<(Instant, Result<u8, String>)>>> = OnceLock::new();
    let lock = CACHE.get_or_init(|| Mutex::new(None));
    {
        let g = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, v)) = g.as_ref() {
            if at.elapsed() < Duration::from_secs(1) {
                return v.clone();
            }
        }
    }
    let res = get_byte(METHOD_CPU_THERMOMETER);
    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
    *g = Some((Instant::now(), res.clone()));
    res
}

/// EC 最大风扇转速（MethodName.MaxFanSpeed=21）：固件未文档化返回布局，返回 OutData 负载（`[4..]`；
/// 前 4 字节是 MI 协议头）。本机实测负载全 0（未返回数据），仅作诊断。
pub fn get_max_fan_speed_raw() -> Result<Vec<u8>, String> {
    let out = get_bytes(METHOD_MAX_FAN_SPEED, &[])?;
    if out.len() <= 4 {
        return Err(format!("MaxFanSpeed 返回长度不足 ({} 字节)", out.len()));
    }
    Ok(out[4..].to_vec())
}

/// 键盘背光/灯效状态（MethodName.RgbKeyboardStatus=10）。
pub fn get_keyboard_status() -> Result<u8, String> {
    get_byte(METHOD_KEYBOARD_STATUS)
}

/// 写 CPU 功耗墙 / 温度墙等（CPUPower，种类见 `CPU_POWER_*`）。
pub fn set_cpu_power(kind: u8, value: u8) -> Result<(), String> {
    set_bytes(METHOD_CPU_POWER, &[kind, value])
}

pub fn set_cpu_long_power(watts: u8) -> Result<(), String> {
    set_cpu_power(CPU_POWER_LONG, watts)
}

pub fn set_cpu_short_power(watts: u8) -> Result<(), String> {
    set_cpu_power(CPU_POWER_SHORT, watts)
}

pub fn set_cpu_temp_wall(celsius: u8) -> Result<(), String> {
    set_cpu_power(CPU_POWER_TEMP_WALL, celsius)
}

/// 是否开启了「极速散热 / 最大风扇」开关（写手动风扇前需要先关掉，避免与官方控制冲突）。
pub fn get_max_fan_switch() -> Result<bool, String> {
    Ok(get_byte(METHOD_MAX_FAN_SWITCH)? == 1)
}

pub fn set_max_fan_switch(on: bool) -> Result<(), String> {
    set_byte(METHOD_MAX_FAN_SWITCH, u8::from(on))
}

// ===== 小控制器（对齐 C# PerformanceMode / GpuController / KeyboardController / LogoLightController） =====

static PER_MODE_CACHE: std::sync::OnceLock<std::sync::Mutex<Option<(std::time::Instant, u8)>>> =
    std::sync::OnceLock::new();
static GPU_MODE_CACHE: std::sync::OnceLock<std::sync::Mutex<Option<(std::time::Instant, u8)>>> =
    std::sync::OnceLock::new();

/// 带 3 秒 TTL 的只读 WMI 字节缓存（UI 每 2 秒轮询，避免重复 ExecMethod）；写入后立即失效。
fn cached_wmi_byte(
    cache: &std::sync::OnceLock<std::sync::Mutex<Option<(std::time::Instant, u8)>>>,
    method: u8,
) -> Result<u8, String> {
    let lock = cache.get_or_init(|| std::sync::Mutex::new(None));
    if let Some((at, v)) = *lock.lock().unwrap_or_else(|e| e.into_inner()) {
        if at.elapsed() < std::time::Duration::from_secs(3) {
            return Ok(v);
        }
    }
    let v = get_byte(method)?;
    *lock.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), v));
    Ok(v)
}

pub fn get_system_per_mode() -> Result<u8, String> {
    cached_wmi_byte(&PER_MODE_CACHE, METHOD_SYSTEM_PER_MODE)
}

pub fn set_system_per_mode(mode: u8) -> Result<(), String> {
    set_byte(METHOD_SYSTEM_PER_MODE, mode)?;
    *PER_MODE_CACHE.get_or_init(|| std::sync::Mutex::new(None)).lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok(())
}

pub fn get_gpu_mode() -> Result<u8, String> {
    cached_wmi_byte(&GPU_MODE_CACHE, METHOD_GPU_MODE)
}

pub fn set_gpu_mode(mode: u8) -> Result<(), String> {
    set_byte(METHOD_GPU_MODE, mode)?;
    *GPU_MODE_CACHE.get_or_init(|| std::sync::Mutex::new(None)).lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok(())
}

/// RGB 键盘颜色（MethodName.RGBKeyboardColor，读 OutData[4..7]）。
pub fn get_rgb_color() -> Result<(u8, u8, u8), String> {
    let out = get_bytes(METHOD_RGB_COLOR, &[])?;
    if out.len() < 7 {
        return Err("RGBKeyboardColor 返回长度不足".to_string());
    }
    Ok((out[4], out[5], out[6]))
}

pub fn set_rgb_color(r: u8, g: u8, b: u8) -> Result<(), String> {
    set_bytes(METHOD_RGB_COLOR, &[r, g, b])
}

pub fn get_rgb_mode() -> Result<u8, String> {
    get_byte(METHOD_RGB_MODE)
}

pub fn set_rgb_mode(mode: u8) -> Result<(), String> {
    set_byte(METHOD_RGB_MODE, mode)
}

pub fn get_rgb_brightness() -> Result<u8, String> {
    get_byte(METHOD_RGB_BRIGHTNESS)
}

pub fn set_rgb_brightness(level: u8) -> Result<(), String> {
    set_byte(METHOD_RGB_BRIGHTNESS, level)
}

/// Logo 灯 / 氛围灯（MethodName.Ambientlight，0=OFF 1=ON）。
pub fn get_ambient_light() -> Result<u8, String> {
    get_byte(METHOD_AMBIENT_LIGHT)
}

pub fn set_ambient_light(state: u8) -> Result<(), String> {
    set_byte(METHOD_AMBIENT_LIGHT, state)
}
