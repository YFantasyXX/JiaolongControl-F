//! Part 2 控制核心：GPU 锁频/锁显存（NVML）、CPU 功耗墙/温度墙（固件 WMI MiInterface）+
//! 最大频率/睿频（powercfg）、风扇固定转速（EC RAM）、场景与电源联动的应用流程（对齐现版 ProfileApplier）。
//!
//! 尚未移植：
//! - 风扇曲线自动接管（AutoFan / AdaptiveFanCurve）
//! - 键盘灯 / 性能模式 / 充电阈值写入

use crate::config::{self, Config};
use crate::{ec, firmware, nvml};

pub fn lock_gpu_core(min_mhz: u32, max_mhz: u32) -> Result<(), String> {
    let n = nvml::global()?;
    n.set_gpu_locked_clocks(0, min_mhz, max_mhz)
}

pub fn reset_gpu_core() -> Result<(), String> {
    let n = nvml::global()?;
    n.reset_gpu_locked_clocks(0)
}

pub fn lock_gpu_memory(min_mhz: u32, max_mhz: u32) -> Result<(), String> {
    let n = nvml::global()?;
    n.set_memory_locked_clocks(0, min_mhz, max_mhz)
}

pub fn reset_gpu_memory() -> Result<(), String> {
    let n = nvml::global()?;
    n.reset_memory_locked_clocks(0)
}

/// 应用 GPU 频率封顶（0=不封顶），等价现版 ProfileApplier.ApplyGpu。
/// NVML 下没有 NVAPI 的 BaseClock 读数：核心下限按 300 兜底、上限取驱动最大 SM 频率；
/// 显存下限 500、上限取驱动最大显存频率。
pub fn apply_gpu_caps(cfg: &Config, core_max: i32, mem_max: i32) -> Result<String, String> {
    let n = nvml::global()?;
    let core_range_min = 300i32;
    let core_range_max = n
        .max_sm_clock(0)
        .ok()
        .filter(|v| *v > 0)
        .map(|v| v as i32)
        .unwrap_or(3100);
    let mem_range_min = 500i32;
    let mem_range_max = n
        .max_mem_clock(0)
        .ok()
        .filter(|v| *v > 0)
        .map(|v| v as i32)
        .unwrap_or(10000);

    let mut core_cap = if core_max <= 0 {
        core_range_max
    } else {
        core_max.min(core_range_max)
    };
    core_cap = core_cap.max(core_range_min);
    let mut mem_cap = if mem_max <= 0 {
        mem_range_max
    } else {
        mem_max.min(mem_range_max)
    };
    mem_cap = mem_cap.max(mem_range_min);

    let core_floor = cfg.gpu.gpu_clock.max(core_range_min).min(core_cap);
    let mem_floor = cfg.gpu.memory_clock.max(mem_range_min).min(mem_cap);

    n.set_gpu_locked_clocks(0, core_floor as u32, core_cap as u32)?;
    n.set_memory_locked_clocks(0, mem_floor as u32, mem_cap as u32)?;
    Ok(format!("GPU≤{}MHz / 显存≤{}MHz", core_cap, mem_cap))
}

/// 以隐藏窗口后台执行外部命令（经系统命令行解释器 /C，不等待结束）。
pub fn run_hidden_command(cmd: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut b = std::process::Command::new("cmd");
    // /S：整条命令按「剥离首尾引号」规则解析一次，命令含带空格路径的引号也不会被拆散
    b.raw_arg(format!("/S /C \"{cmd}\""));
    b.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    b.creation_flags(CREATE_NO_WINDOW);
    let mut child = b.spawn().map_err(|e| format!("启动命令失败: {e}"))?;
    // 后台回收子进程句柄，避免长时间运行导致句柄/进程表项滞留
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn run_powercfg(args: &[&str]) -> Result<(), String> {
    // 隐藏控制台窗口：不带 CREATE_NO_WINDOW 时每次调用 powercfg 都会闪一下黑框
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new("powercfg")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("启动 powercfg 失败: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let detail = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(format!("powercfg {} 失败: {}", args.join(" "), detail))
    }
}

pub fn set_cpu_max_frequency(mhz: u32) -> Result<(), String> {
    run_powercfg(&["/overlaysetactive", "overlay_scheme_none"])?;
    run_powercfg(&[
        "/attributes",
        "SUB_PROCESSOR",
        "75b0ae3f-bce0-45a7-8c89-c9611c25e100",
        "-ATTRIB_HIDE",
    ])?;
    let mhz_text = mhz.to_string();
    run_powercfg(&[
        "/setacvalueindex",
        "SCHEME_CURRENT",
        "SUB_PROCESSOR",
        "PROCFREQMAX",
        &mhz_text,
    ])?;
    run_powercfg(&[
        "/setdcvalueindex",
        "SCHEME_CURRENT",
        "SUB_PROCESSOR",
        "PROCFREQMAX",
        &mhz_text,
    ])?;
    run_powercfg(&["/setactive", "SCHEME_CURRENT"])?;
    Ok(())
}

pub fn set_cpu_turbo(enabled: bool) -> Result<(), String> {
    if enabled {
        run_powercfg(&[
            "/setacvalueindex",
            "SCHEME_CURRENT",
            "SUB_PROCESSOR",
            "PERFBOOSTMODE",
            "2",
        ])?;
        run_powercfg(&[
            "/setdcvalueindex",
            "SCHEME_CURRENT",
            "SUB_PROCESSOR",
            "PERFBOOSTMODE",
            "2",
        ])?;
    } else {
        run_powercfg(&[
            "/attributes",
            "SUB_PROCESSOR",
            "be337238-0d82-4146-a960-4f3749d470c7",
            "-ATTRIB_HIDE",
        ])?;
        run_powercfg(&[
            "/setacvalueindex",
            "SCHEME_CURRENT",
            "SUB_PROCESSOR",
            "PERFBOOSTMODE",
            "0",
        ])?;
        run_powercfg(&[
            "/setdcvalueindex",
            "SCHEME_CURRENT",
            "SUB_PROCESSOR",
            "PERFBOOSTMODE",
            "0",
        ])?;
    }
    run_powercfg(&["/setactive", "SCHEME_CURRENT"])?;
    Ok(())
}

/// 应用 CPU 档位：功耗墙（PL1/PL2/温度墙，固件 EC 方法）+ 最大频率 + 睿频。
/// 与现版 ProfileApplier.ApplyCpu 一致：逐项写入，单项失败（例如无管理员权限写固件方法）不中断后续项，
/// 但 powercfg 类失败会直接返回 Err。
pub fn apply_cpu_profile(cfg: &mut Config, key: &str) -> Result<String, String> {
    let profile = cfg
        .find_cpu_profile(key)
        .cloned()
        .ok_or_else(|| format!("找不到 CPU 档位「{key}」"))?;

    // 固件 EC 方法写功耗墙/温度墙。与现版一致逐个字节写入 (i32 -> u8)。
    if profile.cpu_long_power > 0 {
        if let Err(e) = firmware::set_cpu_long_power(profile.cpu_long_power.min(255) as u8) {
            eprintln!("[control] 写入 CPU 长期功率 {}W 失败: {e}", profile.cpu_long_power);
        }
    }
    if profile.cpu_short_power > 0 {
        if let Err(e) = firmware::set_cpu_short_power(profile.cpu_short_power.min(255) as u8) {
            eprintln!("[control] 写入 CPU 短期功率 {}W 失败: {e}", profile.cpu_short_power);
        }
    }
    if profile.cpu_temp_wall > 0 {
        if let Err(e) = firmware::set_cpu_temp_wall(profile.cpu_temp_wall.min(255) as u8) {
            eprintln!("[control] 写入 CPU 温度墙 {}℃ 失败: {e}", profile.cpu_temp_wall);
        }
    }

    if profile.cpu_max_frequency > 0 {
        set_cpu_max_frequency(profile.cpu_max_frequency)?;
    }
    set_cpu_turbo(profile.cpu_turbo)?;
    cfg.cpu.cpu_profile = profile.id.clone();
    Ok(profile.name)
}

/// 手动锁定风扇转速。`speed_byte` 与现版 FanController.SetFanSpeed(byte) 一致：
/// 前端把 RPM 除以 100 取整后传入（例如 4800 RPM → 48）。写之前若「极速散热」开着会先关掉。
pub fn set_fan_speed_byte(speed_byte: u8) -> Result<String, String> {
    if firmware::get_max_fan_switch().unwrap_or(false) {
        let _ = firmware::set_max_fan_switch(false);
    }
    let ec = ec::global()?;
    ec.set_gpu_fan_byte(speed_byte)?;
    ec.set_cpu_fan_byte(speed_byte)?;
    Ok(format!("已锁定风扇转速 {} RPM", speed_byte as u32 * 100))
}

/// 手动锁定风扇转速（按 RPM 换算，向下取整 / 100，夹到 0..=255）。
pub fn set_fan_speed_rpm(rpm: u32) -> Result<String, String> {
    let byte = (rpm / 100).min(255) as u8;
    set_fan_speed_byte(byte)
}

/// 交还 EC 控制（清除手动锁定转速）。与现版 FanController.RemoveFanSpeed 一致。
pub fn remove_fan_speed() -> Result<String, String> {
    let ec = ec::global()?;
    ec.reset_fan_speed()?;
    Ok("已解除风扇锁定，交还 EC 控制".to_string())
}

fn save(cfg: &Config) -> Result<(), String> {
    config::save_to(&config::config_path(), cfg)
}

pub fn apply_scene(cfg: &mut Config, scene_name: &str) -> Result<String, String> {
    let scene = cfg
        .scenes
        .scenes
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(scene_name))
        .cloned()
        .ok_or_else(|| format!("找不到场景「{scene_name}」"))?;

    let mut parts: Vec<String> = Vec::new();
    if let Ok(name) = apply_cpu_profile(cfg, &scene.cpu_profile_id) {
        parts.push(format!("CPU: {name}"));
    }
    match apply_gpu_caps(cfg, scene.gpu_clock_max, scene.memory_clock_max) {
        Ok(msg) => parts.push(msg),
        Err(e) => parts.push(format!("GPU 上限失败({e})")),
    }
    if !scene.fan_profile.trim().is_empty()
        && cfg.fan.profiles.iter().any(|p| p.name == scene.fan_profile)
    {
        cfg.fan.active_profile = scene.fan_profile.clone();
        parts.push(format!("风扇: {}", scene.fan_profile));
    }
    cfg.scenes.active_scene = scene.name.clone();
    save(cfg)?;
    // 场景激活钩子：用户配置的外部命令，隐藏窗口后台执行，不等待结束
    if !scene.on_activate_command.trim().is_empty() {
        match run_hidden_command(scene.on_activate_command.trim()) {
            Ok(()) => parts.push("钩子命令已启动".to_string()),
            Err(e) => parts.push(format!("钩子命令失败({e})")),
        }
    }
    Ok(format!(
        "已切换到场景「{}」：{}",
        scene.name,
        parts.join(" / ")
    ))
}

pub fn apply_power_link(cfg: &mut Config, on_ac: bool) -> Result<String, String> {
    let link = cfg.power_link.clone();
    if !link.enabled {
        return Err("电源状态联动未启用".to_string());
    }
    let cpu_key = if on_ac {
        &link.ac_cpu_profile_id
    } else {
        &link.battery_cpu_profile_id
    };
    let (core_cap, mem_cap) = if on_ac {
        (link.ac_gpu_clock_max, link.ac_memory_clock_max)
    } else {
        (
            link.battery_gpu_clock_max,
            link.battery_memory_clock_max,
        )
    };
    let fan = if on_ac {
        &link.ac_fan_profile
    } else {
        &link.battery_fan_profile
    };

    let mut parts: Vec<String> = Vec::new();
    if !cpu_key.trim().is_empty() {
        if let Ok(name) = apply_cpu_profile(cfg, cpu_key) {
            parts.push(format!("CPU: {name}"));
        }
    }
    match apply_gpu_caps(cfg, core_cap, mem_cap) {
        Ok(msg) => parts.push(msg),
        Err(e) => parts.push(format!("GPU 上限失败({e})")),
    }
    if !fan.trim().is_empty() && cfg.fan.profiles.iter().any(|p| p.name == *fan) {
        cfg.fan.active_profile = fan.clone();
        parts.push(format!("风扇: {fan}"));
    }
    cfg.scenes.active_scene = String::new();
    save(cfg)?;
    let mode = if on_ac { "接通电源" } else { "使用电池" };
    Ok(format!("{mode}：已应用联动（{}）", parts.join(" / ")))
}
