//! jlcctl: Part 2/3 命令行客户端（直接调用 jlc-hw 库，与 jiaolongd 的 IPC 并存）。

use jlc_hw::{config, control, ec, firmware, hwinfo, smu, snapshot, sys};
use std::sync::Arc;

fn usage() {
    eprintln!(
        "jlcctl - 蛟龙控制 Rust 命令行\n\
         用法:\n\
         \x20 jlcctl snapshot                      输出完整传感器快照 (JSON)\n\
         \x20 jlcctl vrm                           读取 VRM 供电温度 (SMU PMTable)\n\
         \x20 jlcctl ec                            读取 EC TSR6..TSR9 温度\n\
         \x20 jlcctl gpu-fan                         诊断 NVML/NVAPI 风扇占空比接口可用性\n\
         \x20 jlcctl ec-scan                        只读扫描 EC 0x8410..0x841F（含宽范围非零扫描）与未接 EC 方法 (诊断)\n\
         \x20 jlcctl lock-gpu <min> <max>          锁 GPU 核心频率范围 (NVML)\n\
         \x20 jlcctl reset-gpu                     解除 GPU 核心频率锁定\n\
         \x20 jlcctl lock-mem <min> <max>          锁显存频率范围 (NVML)\n\
         \x20 jlcctl reset-mem                     解除显存频率锁定\n\
         \x20 jlcctl cpu-max <mhz>                 设置 CPU 最大频率 (powercfg)\n\
         \x20 jlcctl turbo <on|off>                开/关睿频 (powercfg)\n\
         \x20 jlcctl cpu-profile <id|name>         应用 CPU 档位 (功耗墙+温度墙+最大频率+睿频)\n\
         \x20 jlcctl fans                          读取 EC 风扇转速 (CPU/GPU RPM)\n\
         \x20 jlcctl fan-speed <rpm>               手动锁定风扇转速 (EC, 对齐前端 /100)\n\
         \x20 jlcctl fan-reset                     解除风扇锁定, 交还 EC 控制\n\
         \x20 jlcctl adaptive-state                输出自适应学习状态 (auto fan 学习快照)\n\
         \x20 jlcctl autofan [seconds]             运行自动风扇曲线接管 N 秒并打印每拍转速 (测试)\n\
         \x20 jlcctl power-long <w>                写入 CPU 长期功耗墙 (PL1, 固件 EC 方法)\n\
         \x20 jlcctl power-short <w>               写入 CPU 短期功耗墙 (PL2)\n\
         \x20 jlcctl temp-wall <c>                 写入 CPU 温度墙 (℃)\n\
         \x20 jlcctl battery                       读取电池健康 (WMI)\n\
         \x20 jlcctl storage                       读取内存条/物理硬盘/磁盘分区 (WMI+Win32)\n\
         \x20 jlcctl scene <name>                  切换场景\n\
         \x20 jlcctl power <ac|battery>            按电源状态应用联动\n\
         \x20 jlcctl temps                           读取额外只读温度 (CCD/MaxVid/SSD/DDR5)\n\
         \x20 jlcctl smu <stapm|fast|slow|ppt|tempwall|tempwall-rsmu> <值>\n\
         \x20 jlcctl bench [n]                     性能基准: 快照构建/序列化/EC/NVML 耗时"
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        usage();
        std::process::exit(2);
    }
    if let Err(e) = run(&args) {
        eprintln!("错误: {e}");
        std::process::exit(1);
    }
}

fn parse_u32(s: &str) -> Result<u32, String> {
    s.parse::<u32>().map_err(|_| format!("无效数字: {s}"))
}

fn parse_f64(s: &str) -> Result<f64, String> {
    s.parse::<f64>().map_err(|_| format!("无效数字: {s}"))
}

fn run(args: &[String]) -> Result<(), String> {
    match args[0].as_str() {
        "snapshot" | "snap" => {
            // 进程内首次 GetSystemTimes/NtQuery 差分没有历史，先预热一次再等 300ms 采样
            let _ = jlc_hw::cpu::sample_usage();
            std::thread::sleep(std::time::Duration::from_millis(300));
            let cfg = config::load().unwrap_or_default();
            let snap = snapshot::build(&cfg);
            println!(
                "{}",
                serde_json::to_string_pretty(&snap).map_err(|e| e.to_string())?
            );
        }
        "vrm" => {
            let v = smu::read_vrm();
            println!(
                "VRM table_version=0x{:08X} VDD={:.1} SOC={:.1} MISC={:.1} err={}",
                v.table_version,
                v.vdd_temp,
                v.soc_temp,
                v.misc_temp,
                if v.error.is_empty() {
                    "-"
                } else {
                    &v.error
                }
            );
        }
        "ec" => match ec::global() {
            Ok(e) => {
                let (a, b, c, d) = e.tsr_temps();
                println!("TSR6={a} TSR7={b} TSR8={c} TSR9={d}");
            }
            Err(err) => return Err(err),
        },
        "gpu-fan" => {
            print!("{}", jlc_hw::nvcurve::gpu_fan_diag());
        }
        "ec-scan" => {
            println!("== EC RAM 0x8410..0x841F（只读扫描）==");
            let mut ec_err = String::new();
            match ec::global() {
                Ok(e) => {
                    match e.memory_window() {
                        Some((base, len, ec_base)) => println!(
                            "读取通道: ACPI EC 内存直读 0x{base:08X}（映射 EC 0x{ec_base:04X} 起 {len} 字节，其余地址走 KBC 端口）"
                        ),
                        None => println!("读取通道: KBC 端口（未发现/未映射 ACPI EC 内存窗口）"),
                    }
                    for (addr, val) in e.scan_temps_block() {
                        let role = match addr {
                            0x8410..=0x8413 => format!("固件版本字节 {}", addr - 0x8410 + 1),
                            0x8414..=0x841B => "未文档化（TSR 候选）".to_string(),
                            0x841C..=0x841F => format!("TSR{}", addr - 0x841C + 6),
                            _ => String::new(),
                        };
                        match val {
                            Some(v) => println!("  0x{addr:04X}  {v:>3}  (0x{v:02X})  {role}"),
                            None => println!("  0x{addr:04X}  读取失败  {role}"),
                        }
                    }
                }
                Err(err) => {
                    ec_err = err.clone();
                    println!("  EC 不可用: {err}");
                }
            }
            if ec_err.is_empty() {
                println!("== EC 方法探测 ==");
            } else {
                println!("== EC 方法探测（EC RAM 不可用，仍尝试方法通道）==");
            }
            match firmware::get_cpu_thermometer() {
                Ok(v) => println!("  CPUThermometer(22)   = {v}"),
                Err(e) => println!("  CPUThermometer(22)   = 失败: {e}"),
            }
            match firmware::get_max_fan_speed_raw() {
                Ok(b) => println!(
                    "  MaxFanSpeed(21)      = {}",
                    b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ")
                ),
                Err(e) => println!("  MaxFanSpeed(21)      = 失败: {e}"),
            }
            match firmware::get_keyboard_status() {
                Ok(v) => println!("  RgbKeyboardStatus(10)= {v}"),
                Err(e) => println!("  RgbKeyboardStatus(10)= 失败: {e}"),
            }
            match firmware::get_system_per_mode() {
                Ok(v) => println!("  SystemPerMode(8)     = {v}"),
                Err(e) => println!("  SystemPerMode(8)     = 失败: {e}"),
            }
            if let Ok(e) = ec::global() {
                match e.power_limits() {
                    Some((c, f, t)) => println!(
                        "  CSPL/FPPT/CTCL      = {c}W / {f}W / {t}℃（持续/短时功耗上限与临界温度）"
                    ),
                    None => println!("  CSPL/FPPT/CTCL      = 读取失败"),
                }
                match e.fan_rpms() {
                    Some((c, g)) => println!("  F1/F2 RPM (0x849B)  = {c} / {g} RPM"),
                    None => println!("  F1/F2 RPM (0x849B)  = 读取失败"),
                }
            }
            if ec_err.is_empty() {
                if let Ok(e) = ec::global() {
                    println!("== 宽范围只读扫描 0x8000..0x85FF / 0xC800..0xC8FF 非零寄存器 ==");
                    let wide = e.scan_wide();
                    if wide.is_empty() {
                        println!("  无非零项");
                    } else {
                        for chunk in wide.chunks(6) {
                            let line = chunk
                                .iter()
                                .map(|(a, v)| format!("0x{a:04X}=0x{v:02X}"))
                                .collect::<Vec<_>>()
                                .join("  ");
                            println!("  {line}");
                        }
                        println!("  共 {} 项", wide.len());
                    }
                }
            }
        }
        "lock-gpu" => {
            if args.len() < 3 {
                return Err("用法: jlcctl lock-gpu <min> <max>".into());
            }
            control::lock_gpu_core(parse_u32(&args[1])?, parse_u32(&args[2])?)?;
            println!("已锁定 GPU 核心频率范围 {}~{} MHz", args[1], args[2]);
        }
        "reset-gpu" => {
            control::reset_gpu_core()?;
            println!("已解除 GPU 核心频率锁定");
        }
        "lock-mem" => {
            if args.len() < 3 {
                return Err("用法: jlcctl lock-mem <min> <max>".into());
            }
            control::lock_gpu_memory(parse_u32(&args[1])?, parse_u32(&args[2])?)?;
            println!("已锁定显存频率范围 {}~{} MHz", args[1], args[2]);
        }
        "reset-mem" => {
            control::reset_gpu_memory()?;
            println!("已解除显存频率锁定");
        }
        "cpu-max" => {
            let mhz = parse_u32(args.get(1).ok_or("用法: jlcctl cpu-max <mhz>")?)?;
            control::set_cpu_max_frequency(mhz)?;
            println!("CPU 最大频率已限制为 {mhz} MHz");
        }
        "turbo" => match args.get(1).map(|s| s.as_str()) {
            Some("on") | Some("1") => {
                control::set_cpu_turbo(true)?;
                println!("睿频已开启");
            }
            Some("off") | Some("0") => {
                control::set_cpu_turbo(false)?;
                println!("睿频已禁用");
            }
            _ => return Err("用法: jlcctl turbo <on|off>".into()),
        },
        "cpu-profile" | "cpu" => {
            let key = args.get(1).ok_or("用法: jlcctl cpu-profile <id|name>")?;
            let mut cfg = config::load()
                .map_err(|e| format!("{e}（可用 JLC_CONFIG 指定配置路径）"))?;
            let name = control::apply_cpu_profile(&mut cfg, key)?;
            config::save_to(&config::config_path(), &cfg)?;
            println!("已切换 CPU 档位「{name}」");
        }
        "scene" => {
            let name = args.get(1).ok_or("用法: jlcctl scene <name>")?;
            let mut cfg = config::load()
                .map_err(|e| format!("{e}（可用 JLC_CONFIG 指定配置路径）"))?;
            println!("{}", control::apply_scene(&mut cfg, name)?);
        }
        "power" => {
            let on_ac = match args.get(1).map(|s| s.as_str()) {
                Some("ac") | Some("on") => true,
                Some("battery") | Some("bat") | Some("off") => false,
                _ => return Err("用法: jlcctl power <ac|battery>".into()),
            };
            let mut cfg = config::load()
                .map_err(|e| format!("{e}（可用 JLC_CONFIG 指定配置路径）"))?;
            println!("{}", control::apply_power_link(&mut cfg, on_ac)?);
        }
        "fans" => {
            let f = firmware::get_fan_speeds()?;
            println!("CPU={} RPM GPU={} RPM", f.cpu_rpm, f.gpu_rpm);
        }
        "fan-speed" => {
            let rpm = parse_u32(args.get(1).ok_or("用法: jlcctl fan-speed <rpm>")?)?;
            println!("{}", control::set_fan_speed_rpm(rpm)?);
        }
        "fan-reset" => {
            println!("{}", control::remove_fan_speed()?);
        }
        "adaptive-state" => {
            let cfg = Arc::new(config::load()?);
            let af = jlc_hw::autofan::AutoFan::new();
            let st = af.adaptive_state(&cfg);
            println!(
                "{}",
                serde_json::to_string_pretty(&st).map_err(|e| e.to_string())?
            );
        }
        "autofan" => {
            let secs: u64 = args
                .get(1)
                .map(|s| s.parse::<u64>().unwrap_or(6))
                .unwrap_or(6)
                .clamp(1, 120);
            let cfg = config::load()?;
            let af = jlc_hw::autofan::AutoFan::new();
            let snapshot_cfg = Arc::new(cfg.clone());
            af.start(move || snapshot_cfg.clone())?;
            for i in 1..=secs {
                std::thread::sleep(std::time::Duration::from_secs(1));
                let (cpu, gpu) = af.last_applied_bytes();
                let err = af.last_error_text();
                println!(
                    "[{i}s] 施加字节 CPU={} GPU={} ({} / {} RPM){}",
                    cpu,
                    gpu,
                    cpu.max(0) * 100,
                    gpu.max(0) * 100,
                    if err.is_empty() {
                        String::new()
                    } else {
                        format!(" err={err}")
                    }
                );
            }
            println!("{}", af.stop()?);
            // 测试命令结束后交还 EC, 避免风扇停在曲线转速
            println!("{}", control::remove_fan_speed()?);
            let st = af.adaptive_state(&Arc::new(cfg));
            println!(
                "{}",
                serde_json::to_string_pretty(&st).map_err(|e| e.to_string())?
            );
        }
        "bench" => {
            use std::time::Instant;
            let iters: usize = args
                .get(1)
                .map(|s| s.parse::<usize>().unwrap_or(30))
                .unwrap_or(30)
                .clamp(1, 2000);
            let cfg = config::load().unwrap_or_default();
            // 预热各硬件缓存（EC/NVML/WMI/SMU/CPU identity）
            let _ = snapshot::build(&cfg);
            let _ = snapshot::build(&cfg);
            let t = Instant::now();
            for _ in 0..iters {
                std::hint::black_box(snapshot::build(&cfg));
            }
            let build_avg = t.elapsed().as_secs_f64() * 1000.0 / iters as f64;
            let snap = snapshot::build(&cfg);
            let t = Instant::now();
            let json = serde_json::to_string(&snap).unwrap();
            let ser_avg = t.elapsed().as_secs_f64() * 1000.0;
            let raw_kbc = {
                let t = Instant::now();
                let v = ec::global().map(|e| e.tsr6_raw()).unwrap_or(-1);
                (t.elapsed().as_secs_f64() * 1000.0, v)
            };
            let nvml_read = {
                let t = Instant::now();
                let r = jlc_hw::nvml::read_gpu(0);
                (t.elapsed().as_secs_f64() * 1000.0, r.is_ok())
            };
            let wmi_mem = {
                let t = Instant::now();
                let _ = hwinfo::battery_health();
                t.elapsed().as_secs_f64() * 1000.0
            };
            println!("bench iters={iters}");
            println!("  snapshot.build (缓存热): {build_avg:.3} ms/次");
            println!("  snapshot.serialize:     {ser_avg:.3} ms  ({} bytes)", json.len());
            println!("  EC 单次 KBC 读 (TSR6):  {:.3} ms (值 {})", raw_kbc.0, raw_kbc.1);
            println!("  NVML read_gpu:          {:.3} ms (ok={})", nvml_read.0, nvml_read.1);
            println!("  WMI 电池健康 (缓存):     {wmi_mem:.3} ms");
        }
        "power-long" => {
            let w = args
                .get(1)
                .ok_or("用法: jlcctl power-long <w>")?
                .parse::<u8>()
                .map_err(|_| "无效瓦数 (0-255)".to_string())?;
            firmware::set_cpu_long_power(w)?;
            println!("CPU 长期功率已设置为 {w} W");
        }
        "power-short" => {
            let w = args
                .get(1)
                .ok_or("用法: jlcctl power-short <w>")?
                .parse::<u8>()
                .map_err(|_| "无效瓦数 (0-255)".to_string())?;
            firmware::set_cpu_short_power(w)?;
            println!("CPU 短期功率已设置为 {w} W");
        }
        "temp-wall" => {
            let c = args
                .get(1)
                .ok_or("用法: jlcctl temp-wall <c>")?
                .parse::<u8>()
                .map_err(|_| "无效温度 (0-255)".to_string())?;
            firmware::set_cpu_temp_wall(c)?;
            println!("CPU 温度墙已设置为 {c} ℃");
        }
        "battery" => {
            let h = hwinfo::battery_health();
            println!(
                "{}",
                serde_json::to_string_pretty(&h).map_err(|e| e.to_string())?
            );
        }
        "storage" => {
            let modules = hwinfo::memory_modules();
            let disks = hwinfo::physical_disks();
            let volumes: Vec<serde_json::Value> = sys::logical_disks()
                .into_iter()
                .map(|d| {
                    serde_json::json!({
                        "Name": d.name, "Label": d.label,
                        "TotalBytes": d.total_bytes, "UsedBytes": d.used_bytes, "Percent": d.percent
                    })
                })
                .collect();
            let out = serde_json::json!({
                "MemoryModules": modules,
                "PhysicalDisks": disks,
                "Disks": volumes
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?
            );
        }
        "temps" | "therm" => {
            let cpu_t = jlc_hw::therm::cpu_thermal();
            println!(
                "CCD1={}°C  CCD2={}°C  MaxVid={:.3}V",
                cpu_t.ccd[0], cpu_t.ccd[1], cpu_t.max_vid
            );
            let st = jlc_hw::therm::storage_temps();
            for d in &st.disks {
                println!(
                    "SSD[{}] {} = {:.1}°C (warn {:.0} / crit {:.0})",
                    d.index, d.model, d.temp_c, d.warn_c, d.crit_c
                );
            }
            for m in &st.dimms {
                println!(
                    "DIMM port{} 0x{:02X} = {:.1}°C",
                    m.port, m.addr, m.temp_c
                );
            }
        }
        "smu" => {
            let what = args.get(1).ok_or("用法: jlcctl smu <类型> <值>")?.as_str();
            let val = args.get(2).ok_or("缺少数值")?;
            match what {
                "stapm" => {
                    smu::set_stapm_limit(parse_f64(val)?)?;
                    println!("STAPM Limit = {} W", val);
                }
                "fast" => {
                    smu::set_fast_limit(parse_f64(val)?)?;
                    println!("Fast Limit = {} W", val);
                }
                "slow" => {
                    smu::set_slow_limit(parse_f64(val)?)?;
                    println!("Slow Limit = {} W", val);
                }
                "ppt" => {
                    smu::set_ppt_limit_rsmu(parse_f64(val)?)?;
                    println!("PPT Limit (RSMU) = {} W", val);
                }
                "tempwall" => {
                    smu::set_temp_limit_mp1(parse_u32(val)?)?;
                    println!("Temp Limit (MP1) = {} ℃", val);
                }
                "tempwall-rsmu" => {
                    smu::set_temp_limit_rsmu(parse_u32(val)?)?;
                    println!("Temp Limit (RSMU) = {} ℃", val);
                }
                _ => return Err(format!("未知 SMU 项: {what}")),
            }
        }
        "help" | "-h" | "--help" => usage(),
        other => return Err(format!("未知命令: {other}（jlcctl help 查看用法）")),
    }
    Ok(())
}
