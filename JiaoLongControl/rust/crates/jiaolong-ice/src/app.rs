//! 应用状态、消息与后台任务（纯 Rust 原生，无 WebView）。
//!
//! 线程模型：iced 主线程是 STA（winit/OleInitialize）；daemon 的 WMI/COM 需要 MTA 线程。
//! 因此所有 daemon RPC 都通过 `Task::perform` 扔到 iced 的 tokio 工作线程执行，
//! 主线程只做数据拷贝与绘制，绝不直接触碰 COM。

use std::future::Future;
use std::sync::Arc;
use std::time::Instant;

use iced::window;
use iced::Task;
use serde_json::{json, Value};

use crate::anim;
use crate::jcfg as J;
use crate::rpc;

pub const HIST_CAP: usize = 120;

// ─────────────────────────────────────────── 页面

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Home,
    Sensors,
    Cpu,
    Gpu,
    Smu,
    Battery,
    Fan,
    FanCurve,
    Keyboard,
    Osd,
    General,
    Settings,
}

impl Page {
    /// 侧边栏固定顺序：主页 / 传感器 / 中央处理器 / 图形处理器 / Ryzen SMU / 电池 /
    /// 风扇 / 风扇曲线 / 键盘 / OSD / 常规设置 / 系统设置
    pub const ALL: [Page; 12] = [
        Page::Home,
        Page::Sensors,
        Page::Cpu,
        Page::Gpu,
        Page::Smu,
        Page::Battery,
        Page::Fan,
        Page::FanCurve,
        Page::Keyboard,
        Page::Osd,
        Page::General,
        Page::Settings,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Page::Home => "主页",
            Page::Sensors => "传感器",
            Page::Cpu => "中央处理器",
            Page::Gpu => "图形处理器",
            Page::Smu => "Ryzen SMU",
            Page::Battery => "电池",
            Page::Fan => "风扇",
            Page::FanCurve => "风扇曲线",
            Page::Keyboard => "键盘",
            Page::Osd => "OSD",
            Page::General => "常规设置",
            Page::Settings => "系统设置",
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Page::Home => "⌂",
            Page::Sensors => "◉",
            Page::Cpu => "▣",
            Page::Gpu => "◈",
            Page::Smu => "⚡",
            Page::Battery => "▮",
            Page::Fan => "✳",
            Page::FanCurve => "∿",
            Page::Keyboard => "⌨",
            Page::Osd => "▭",
            Page::General => "⚙",
            Page::Settings => "⚙",
        }
    }

    pub fn num(self) -> u32 {
        match self {
            Page::Home => 1,
            Page::Sensors => 2,
            Page::Cpu => 3,
            Page::Gpu => 4,
            Page::Smu => 5,
            Page::Battery => 6,
            Page::Fan => 7,
            Page::FanCurve => 8,
            Page::Keyboard => 9,
            Page::Osd => 10,
            Page::General => 11,
            Page::Settings => 12,
        }
    }

    pub fn from_num(n: u32) -> Page {
        Page::ALL[(n as usize).clamp(1, 12) - 1]
    }

    /// 主页 / 常规设置 / 系统设置 为固定入口，不可隐藏
    pub fn fixed(self) -> bool {
        matches!(self, Page::Home | Page::General | Page::Settings)
    }
}

// ─────────────────────────────────────────── 快照

#[derive(Debug, Clone, Default)]
pub struct CoreSnap {
    pub index: i32,
    pub clock: i32,
    pub load: i32,
    pub temp: i32,
}

#[derive(Debug, Clone, Default)]
pub struct DiskSnap {
    pub name: String,
    pub label: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub pct: f64,
}

#[derive(Debug, Clone, Default)]
pub struct ModuleSnap {
    pub slot: String,
    pub capacity_gb: f64,
    pub speed_mhz: i32,
    pub configured_mhz: i32,
    pub manufacturer: String,
    pub part_number: String,
    pub kind: String,
}

#[derive(Debug, Clone, Default)]
pub struct PhysDiskSnap {
    pub model: String,
    pub size_gb: f64,
    pub interface: String,
    pub media: String,
}

#[derive(Debug, Clone, Default)]
pub struct HwSensor {
    pub kind: String,
    pub name: String,
    pub value: f64,
}

#[derive(Debug, Clone, Default)]
pub struct HwGroup {
    pub category: String,
    pub name: String,
    pub sensors: Vec<HwSensor>,
}

#[derive(Debug, Clone, Default)]
pub struct BatHealth {
    pub supported: bool,
    pub designed_mwh: u64,
    pub full_mwh: u64,
    pub raw_full_mwh: u64,
    pub health_pct: i32,
    pub cycles: i32,
    pub voltage_mv: i64,
    pub charge_rate_mw: i64,
    pub discharge_rate_mw: i64,
    pub power_online: bool,
    pub error: String,
}

#[derive(Debug, Clone, Default)]
pub struct Snap {
    pub timestamp: String,
    pub uptime: String,
    // CPU
    pub cpu_name: String,
    pub cpu_cores: i32,
    pub cpu_threads: i32,
    pub cpu_base_freq: f64,
    pub cpu_usage: f64,
    pub cpu_freq: f64,
    pub cpu_volt: f64,
    pub cpu_temp: f64,
    pub cpu_power: f64,
    pub cpu_temp_source: String,
    pub tctl: f64,
    pub ccd1: f64,
    pub ccd2: f64,
    pub cpu_max_core_temp: f64,
    pub max_core_clock: f64,
    pub vcore: f64,
    pub max_vid: f64,
    pub soc_voltage: f64,
    pub cpu_profile: String,
    pub cpu_pl1: i32,
    pub cpu_pl2: i32,
    pub cpu_temp_wall: i32,
    pub max_freq_mhz: i32,
    pub cpu_turbo: bool,
    pub ec_tsr: [f64; 4],
    /// EC 低段 TSR2..TSR5（0x8418..0x841B，布局推断；无效为 0）
    pub ec_tsr_aux: [f64; 4],
    pub ec_cpu_thermometer: f64,
    pub vrm_vdd: f64,
    pub vrm_soc: f64,
    pub vrm_misc: f64,
    pub vrm_table_version: String,
    pub vrm_error: String,
    pub cores: Vec<CoreSnap>,
    // GPU
    pub gpu_name: String,
    pub gpu_driver: String,
    pub gpu_mem_total_txt: String,
    pub gpu_bus_width: String,
    pub gpu_util: f64,
    pub gpu_mem_util: f64,
    pub gpu_core_clk: f64,
    pub gpu_mem_clk: f64,
    pub gpu_temp: f64,
    pub gpu_power: f64,
    pub gpu_fan_rpm: f64,
    pub gpu_mem_total_mb: f64,
    pub gpu_mem_used: f64,
    pub gpu_mem_free: f64,
    pub gpu_power_limit: f64,
    pub gpu_fan_pct: i32,
    pub gpu_pstate: i32,
    pub gpu_throttle: String,
    pub pcie_gen: i32,
    pub pcie_width: i32,
    pub max_sm_mhz: i32,
    pub max_mem_mhz: i32,
    // Storage
    pub mem_total_bytes: u64,
    pub mem_used_bytes: u64,
    pub mem_pct: f64,
    pub mem_avail_bytes: u64,
    pub pagefile_total: u64,
    pub pagefile_used: u64,
    pub pagefile_pct: f64,
    pub disks: Vec<DiskSnap>,
    pub modules: Vec<ModuleSnap>,
    pub phys_disks: Vec<PhysDiskSnap>,
    pub hw_groups: Vec<HwGroup>,
    // Power / battery
    pub power_known: bool,
    pub on_ac: bool,
    pub has_battery: bool,
    pub battery_pct: i32,
    pub battery_health: BatHealth,
    pub charge_enabled: bool,
    pub charge_low: i32,
    pub charge_high: i32,
    pub charge_paused: bool,
    // Fans
    pub cpu_fan: i32,
    pub gpu_fan: i32,
    pub cpu_fan_pct: i32,
}

fn pu(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}
fn pi(v: &Value, key: &str) -> i32 {
    v.get(key)
        .and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f.round() as i64)))
        .unwrap_or(0) as i32
}
fn pf(v: &Value, key: &str) -> f64 {
    v.get(key)
        .and_then(|x| x.as_f64().or_else(|| x.as_i64().map(|i| i as f64)))
        .unwrap_or(0.0)
}
fn ps(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}
fn pb(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

impl Snap {
    pub fn from_json(root: &Value) -> Self {
        let cpu = root.get("Cpu").cloned().unwrap_or(Value::Null);
        let gpu = root.get("Gpu").cloned().unwrap_or(Value::Null);
        let storage = root.get("Storage").cloned().unwrap_or(Value::Null);
        let mem = storage.get("Memory").cloned().unwrap_or(Value::Null);
        let power = root.get("Power").cloned().unwrap_or(Value::Null);
        let ct = root.get("ChargeThreshold").cloned().unwrap_or(Value::Null);
        let fans = root.get("Fans").cloned().unwrap_or(Value::Null);

        let mut cores = Vec::new();
        if let Some(arr) = cpu.get("CoreSensors").and_then(Value::as_array) {
            for (i, c) in arr.iter().enumerate() {
                cores.push(CoreSnap {
                    index: c.get("Index").and_then(Value::as_i64).map(|x| x as i32).unwrap_or(i as i32),
                    clock: pi(c, "ClockMhz"),
                    load: pi(c, "LoadPercent"),
                    temp: pi(c, "Temperature"),
                });
            }
        }

        let mut disks = Vec::new();
        let mut modules = Vec::new();
        let mut phys_disks = Vec::new();
        let mut hw_groups = Vec::new();
        if let Some(arr) = storage.get("Disks").and_then(Value::as_array) {
            for d in arr {
                disks.push(DiskSnap {
                    name: ps(d, "Name"),
                    label: ps(d, "Label"),
                    total_bytes: pu(d, "TotalBytes"),
                    used_bytes: pu(d, "UsedBytes"),
                    pct: pf(d, "Percent"),
                });
            }
        }
        if let Some(arr) = root.get("MemoryModules").and_then(Value::as_array) {
            for m in arr {
                modules.push(ModuleSnap {
                    slot: ps(m, "Slot"),
                    capacity_gb: pf(m, "CapacityGb"),
                    speed_mhz: pi(m, "SpeedMhz"),
                    configured_mhz: pi(m, "ConfiguredMhz"),
                    manufacturer: ps(m, "Manufacturer"),
                    part_number: ps(m, "PartNumber"),
                    kind: ps(m, "MemoryType"),
                });
            }
        }
        if let Some(arr) = root.get("PhysicalDisks").and_then(Value::as_array) {
            for d in arr {
                phys_disks.push(PhysDiskSnap {
                    model: ps(d, "Model"),
                    size_gb: pf(d, "SizeGb"),
                    interface: ps(d, "InterfaceType"),
                    media: ps(d, "MediaType"),
                });
            }
        }
        if let Some(arr) = root.get("HardwareSensors").and_then(Value::as_array) {
            for g in arr {
                let mut sensors = Vec::new();
                if let Some(sa) = g.get("Sensors").and_then(Value::as_array) {
                    for s in sa {
                        sensors.push(HwSensor {
                            kind: ps(s, "Type"),
                            name: ps(s, "Name"),
                            value: s.get("Value").and_then(Value::as_f64).unwrap_or(0.0),
                        });
                    }
                }
                hw_groups.push(HwGroup {
                    category: ps(g, "Category"),
                    name: ps(g, "Name"),
                    sensors,
                });
            }
        }

        let mut battery_health = BatHealth::default();
        if let Some(h) = root.get("BatteryHealth").filter(|v| v.is_object()) {
            battery_health = BatHealth {
                supported: pb(h, "Supported"),
                designed_mwh: pu(h, "DesignedCapacityMwh"),
                full_mwh: pu(h, "FullChargedCapacityMwh"),
                raw_full_mwh: pu(h, "RawFullChargedCapacityMwh"),
                health_pct: pi(h, "HealthPercent"),
                cycles: pi(h, "CycleCount"),
                voltage_mv: h.get("VoltageMv").and_then(Value::as_i64).unwrap_or(0),
                charge_rate_mw: h.get("ChargeRateMw").and_then(Value::as_i64).unwrap_or(0),
                discharge_rate_mw: h.get("DischargeRateMw").and_then(Value::as_i64).unwrap_or(0),
                power_online: pb(h, "PowerOnline"),
                error: ps(h, "Error"),
            };
        }

        Self {
            timestamp: ps(root, "Timestamp"),
            uptime: ps(root, "Uptime"),
            cpu_name: ps(&cpu, "Name"),
            cpu_cores: pi(&cpu, "Cores"),
            cpu_threads: pi(&cpu, "Threads"),
            cpu_base_freq: pf(&cpu, "BaseFreqMhz"),
            cpu_usage: pf(&cpu, "Usage"),
            cpu_freq: pf(&cpu, "FrequencyMhz"),
            cpu_volt: pf(&cpu, "Voltage"),
            cpu_temp: pf(&cpu, "Temperature"),
            cpu_power: pf(&cpu, "PackagePower"),
            cpu_temp_source: ps(&cpu, "TemperatureSource"),
            tctl: pf(&cpu, "TctlTdie"),
            ccd1: pf(&cpu, "Ccd1Temp"),
            ccd2: pf(&cpu, "Ccd2Temp"),
            cpu_max_core_temp: pf(&cpu, "MaxCoreTemp"),
            max_core_clock: pf(&cpu, "MaxCoreClockMhz"),
            vcore: pf(&cpu, "Vcore"),
            max_vid: pf(&cpu, "MaxVid"),
            soc_voltage: pf(&cpu, "SocVoltage"),
            cpu_profile: ps(&cpu, "ProfileName"),
            cpu_pl1: pi(&cpu, "Pl1"),
            cpu_pl2: pi(&cpu, "Pl2"),
            cpu_temp_wall: pi(&cpu, "TempWall"),
            max_freq_mhz: pi(&cpu, "MaxFrequencyMhz"),
            cpu_turbo: pb(&cpu, "Turbo"),
            ec_tsr: [
                pf(&cpu, "EcTsr6"),
                pf(&cpu, "EcTsr7"),
                pf(&cpu, "EcTsr8"),
                pf(&cpu, "EcTsr9"),
            ],
            ec_tsr_aux: [
                pf(&cpu, "EcTsr2"),
                pf(&cpu, "EcTsr3"),
                pf(&cpu, "EcTsr4"),
                pf(&cpu, "EcTsr5"),
            ],
            ec_cpu_thermometer: pf(&cpu, "EcCpuThermometer"),
            vrm_vdd: pf(&cpu, "VrmVddTemp"),
            vrm_soc: pf(&cpu, "VrmSocTemp"),
            vrm_misc: pf(&cpu, "VrmMiscTemp"),
            vrm_table_version: ps(&cpu, "VrmTableVersion"),
            vrm_error: ps(&cpu, "VrmError"),
            cores,
            gpu_name: ps(&gpu, "Name"),
            gpu_driver: ps(&gpu, "DriverVersion"),
            gpu_mem_total_txt: ps(&gpu, "MemoryTotal"),
            gpu_bus_width: ps(&gpu, "BusWidth"),
            gpu_util: pf(&gpu, "Utilization"),
            gpu_mem_util: pf(&gpu, "MemoryUtilization"),
            gpu_core_clk: pf(&gpu, "CoreClock"),
            gpu_mem_clk: pf(&gpu, "MemoryClock"),
            gpu_temp: pf(&gpu, "Temperature"),
            gpu_power: pf(&gpu, "PowerW"),
            gpu_fan_rpm: pf(&gpu, "FanRpm"),
            gpu_mem_total_mb: pf(&gpu, "MemoryTotalMb"),
            gpu_mem_used: pf(&gpu, "MemoryUsedMb"),
            gpu_mem_free: pf(&gpu, "MemoryFreeMb"),
            gpu_power_limit: pf(&gpu, "PowerLimitW"),
            gpu_fan_pct: pi(&gpu, "FanPercent"),
            gpu_pstate: pi(&gpu, "Pstate"),
            gpu_throttle: ps(&gpu, "Throttle"),
            pcie_gen: pi(&gpu, "PcieGen"),
            pcie_width: pi(&gpu, "PcieWidth"),
            max_sm_mhz: pi(&gpu, "MaxSmMhz"),
            max_mem_mhz: pi(&gpu, "MaxMemMhz"),
            mem_total_bytes: pu(&mem, "TotalBytes"),
            mem_used_bytes: pu(&mem, "UsedBytes"),
            mem_pct: pf(&mem, "Percent"),
            mem_avail_bytes: pu(&mem, "AvailableBytes"),
            pagefile_total: pu(&mem, "PageFileTotalBytes"),
            pagefile_used: pu(&mem, "PageFileUsedBytes"),
            pagefile_pct: pf(&mem, "PageFilePercent"),
            disks,
            modules,
            phys_disks,
            hw_groups,
            power_known: pb(&power, "Known"),
            on_ac: pb(&power, "OnAc"),
            has_battery: pb(&power, "HasBattery"),
            battery_pct: pi(&power, "BatteryPercent").clamp(0, 100),
            battery_health,
            charge_enabled: pb(&ct, "Enabled"),
            charge_low: pi(&ct, "Low"),
            charge_high: pi(&ct, "High"),
            charge_paused: pb(&ct, "Paused"),
            cpu_fan: pi(&fans, "CpuRpm"),
            gpu_fan: pi(&fans, "GpuRpm"),
            cpu_fan_pct: pi(&fans, "CpuPercent"),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Ring {
    data: Vec<f32>,
}

impl Ring {
    pub fn push(&mut self, v: f32) {
        if self.data.len() == HIST_CAP {
            self.data.remove(0);
        }
        self.data.push(v);
    }
    pub fn slice(&self) -> &[f32] {
        &self.data
    }
    pub fn last(&self) -> f32 {
        self.data.last().copied().unwrap_or(0.0)
    }
}

/// 实时运行趋势（最多 30 分钟，每秒 1 点）
///
/// 各序列用 `Arc<Vec<f32>>` 共享给视图层：`trend_card` 每帧只需 `Arc::clone`（O(1)），
/// 不再每帧把 6 条窗口切片复制一遍。`push` 时若没有在途的视图引用则原地增长；
/// 若上一帧的 Element 仍持有引用，`Arc::make_mut` 会做一次拷贝（≤1800 个 f32，每秒一次可忽略）。
#[derive(Debug, Clone, Default)]
pub struct Trend {
    pub cpu_temp: Arc<Vec<f32>>,
    pub gpu_temp: Arc<Vec<f32>>,
    pub cpu_fan: Arc<Vec<f32>>,
    pub gpu_fan: Arc<Vec<f32>>,
    pub cpu_power: Arc<Vec<f32>>,
    pub gpu_power: Arc<Vec<f32>>,
    pub stamps: Vec<String>,
}

impl Trend {
    pub const CAP: usize = 1800;
    fn trim(v: &mut Vec<f32>) {
        if v.len() > Self::CAP {
            let cut = v.len() - Self::CAP;
            v.drain(0..cut);
        }
    }
    fn push_one(buf: &mut Arc<Vec<f32>>, v: f32) {
        let b = Arc::make_mut(buf);
        b.push(v);
        Self::trim(b);
    }
    pub fn push(&mut self, s: &Snap, stamp: String) {
        Self::push_one(&mut self.cpu_temp, s.cpu_temp as f32);
        Self::push_one(&mut self.gpu_temp, s.gpu_temp as f32);
        Self::push_one(&mut self.cpu_fan, s.cpu_fan as f32);
        Self::push_one(&mut self.gpu_fan, s.gpu_fan as f32);
        Self::push_one(&mut self.cpu_power, s.cpu_power as f32);
        Self::push_one(&mut self.gpu_power, s.gpu_power as f32);
        self.stamps.push(stamp);
        if self.stamps.len() > Self::CAP {
            let cut = self.stamps.len() - Self::CAP;
            self.stamps.drain(0..cut);
        }
    }
    pub fn len(&self) -> usize {
        self.cpu_temp.len()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Hist {
    pub cpu_temp: Ring,
    pub gpu_temp: Ring,
    pub cpu_power: Ring,
    pub gpu_power: Ring,
    pub cpu_usage: Ring,
    pub gpu_usage: Ring,
    pub cpu_fan: Ring,
    pub gpu_fan: Ring,
    pub smu_ppt: Ring,
    pub smu_temp: Ring,
}

// ─────────────────────────────────────────── 草稿

#[derive(Debug, Clone, Default)]
pub struct CpuDraft {
    pub id: String,
    pub pl1: i32,
    pub pl2: i32,
    pub tw: i32,
    pub maxfreq: i32,
    pub turbo: bool,
}

#[derive(Debug, Clone, Default)]
pub struct GpuNormalDraft {
    pub core_min: i32,
    pub core_max: i32,
    pub mem_min: i32,
    pub mem_max: i32,
}

#[derive(Debug, Clone, Default)]
pub struct GpuAdvDraft {
    pub core_off: i32,
    pub mem_off: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurveWhich {
    Cpu,
    Gpu,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CurvePt {
    pub temp: i32,
    pub speed: i32,
}

// ─────────────────────────────────────────── 弹窗

#[derive(Debug, Clone)]
pub enum TextPurpose {
    CpuNew,
    CpuRename(usize),
    FcNew,
    FcRename(String),
    SceneNew,
    SceneRename(usize),
}

#[derive(Debug, Clone)]
pub enum ConfirmKind {
    RestoreBackup,
    ClearAlertHistory,
    ResetAdaptive,
    Uninstall,
}

#[derive(Debug, Clone)]
pub enum Modal {
    Text(TextPurpose),
    Confirm(ConfirmKind),
}

// ─────────────────────────────────────────── 额外数据（按需抓取）

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtraKind {
    CpuInfo,
    Topology,
    PhysCores,
    VrmTel,
    KbColor,
    KbBright,
    KbGradient,
    BatStatus,
    BatHealth,
    BatPower,
    BatDiag,
    AlertState,
    Telemetry,
    BatHist,
    Adaptive,
    ThrmState,
    ThrmDevice,
    Volume,
    Events,
    Locks,
    GpuRangeCore,
    GpuRangeMem,
    CurveCaps,
    CurveStatus,
    Backups,
    UpdateInfo,
    UpdateProgress,
    Diag,
    SysOverview,
    AutoStart,
    LogoLight,
}

#[derive(Debug, Clone, Default)]
pub struct TickData {
    pub snap: Snap,
    // 次要状态每 2 秒才采样一次，用 Option 区分“本轮未采样”与真实值，避免隔帧被默认值覆盖
    pub perf_mode: Option<i32>,
    pub gpu_mode: Option<i32>,
    pub fan_locked: Option<bool>,
    pub auto_fan: Option<bool>,
    pub extras: Vec<(ExtraKind, Value)>,
    /// 本轮提交的配置保存失败时的错误文本（非空即失败）
    pub save_err: Option<String>,
    /// 本轮提交的配置保存成功（用于清除上一次失败记录）
    pub saved: bool,
}

#[derive(Debug, Clone, Default)]
pub struct BootData {
    pub cfg: Value,
    pub extras: Vec<(ExtraKind, Value)>,
    pub tick: TickData,
    pub cfg_err: Option<String>,
}

// ─────────────────────────────────────────── 动作（在工作线程执行）

#[derive(Debug, Clone)]
pub enum Act {
    SaveCfg(Value),
    ApplyCpu {
        cfg: Value,
        pl1: i32,
        pl2: i32,
        tw: i32,
        maxfreq: i32,
        turbo: bool,
        per_core: bool,
        co_all: i32,
        co_per: Vec<i32>,
        reset: bool,
    },
    FanLock {
        byte: i32,
        rpm: i32,
        cfg: Value,
    },
    FanRemove,
    FanAuto(bool),
    BatEnable {
        cfg: Value,
        low: i32,
        high: i32,
        allow_initial: bool,
    },
    BatCall(&'static str, Value),
    BatCancelOnce(bool),
    GpuApplyNormal {
        cfg: Value,
        core_min: i32,
        core_max: i32,
        mem_min: i32,
        mem_max: i32,
    },
    GpuResetNormal {
        cfg: Value,
        core_min: i32,
        mem_min: i32,
    },
    GpuApplyAdv {
        cfg: Value,
        core_off: i32,
        mem_off: i32,
    },
    GpuResetAdv {
        cfg: Value,
    },
    KbApply {
        r: u8,
        g: u8,
        b: u8,
        bright: i32,
    },
    KbGradient(bool),
    ExportCfg,
    ImportCfg,
    RestoreBackup(String),
    CreateBackup,
    ListBackups,
    RunDiag,
    EcScan,
    UpdateCheck,
    UpdateInstall(bool),
    UpdateProgress,
    ThrmSetEnabled {
        cfg: Value,
        enabled: bool,
    },
    ThrmAction(&'static str),
    AutoStart(bool),
    SceneApply {
        cfg: Value,
        name: String,
    },
    Call {
        method: &'static str,
        params: Value,
    },
}

fn save_cfg(state: &jiaolongd::State, cfg: &Value) -> Result<(), String> {
    rpc::call(state, "ConfigCtrl.SetConfig", json!({ "configJson": cfg }))?;
    Ok(())
}

fn run_act(state: &jiaolongd::State, act: &Act) -> (bool, String) {
    match act {
        Act::SaveCfg(cfg) => match save_cfg(state, cfg) {
            Ok(()) => (true, String::new()),
            Err(e) => (false, format!("保存配置失败: {e}")),
        },
        Act::ApplyCpu { cfg, pl1, pl2, tw, maxfreq, turbo, per_core, co_all, co_per, reset } => {
            let mut fails: Vec<String> = Vec::new();
            if !*reset {
                if let Err(e) = rpc::call(state, "CPU.SetCpuLongPower", json!({ "value": pl1 })) {
                    fails.push(format!("PL1: {e}"));
                }
                if let Err(e) = rpc::call(state, "CPU.SetCpuShortPower", json!({ "value": pl2 })) {
                    fails.push(format!("PL2: {e}"));
                }
                if let Err(e) = rpc::call(state, "CPU.SetCPUTempWall", json!({ "value": tw })) {
                    fails.push(format!("温度墙: {e}"));
                }
                if let Err(e) = rpc::call(state, "Power.SetCPUMaxFrequency", json!({ "mhz": maxfreq })) {
                    fails.push(format!("最大频率: {e}"));
                }
                let tm = if *turbo { "Power.EnableTurbo" } else { "Power.DisableTurbo" };
                if let Err(e) = rpc::call_no_params(state, tm) {
                    fails.push(format!("睿频: {e}"));
                }
                if *per_core {
                    let mut bad = 0;
                    let mut first = String::new();
                    for (i, v) in co_per.iter().enumerate() {
                        if let Err(e) = rpc::call(
                            state,
                            "RyzenSmu.SetCurveOptimizerPerCore",
                            json!({ "coreIdx": i, "value": v }),
                        ) {
                            bad += 1;
                            if first.is_empty() {
                                first = e;
                            }
                        }
                    }
                    if bad > 0 {
                        fails.push(format!("{bad} 个核心电压偏移失败 ({first})"));
                    }
                } else if let Err(e) = rpc::call(state, "RyzenSmu.SetCurveOptimizerAll", json!({ "value": co_all })) {
                    fails.push(format!("全核电压偏移: {e}"));
                }
            }
            if let Err(e) = save_cfg(state, cfg) {
                return (false, format!("配置保存失败: {e}"));
            }
            if fails.is_empty() {
                (true, if *reset { "已恢复出厂默认参数并保存".into() } else { "设置应用成功".into() })
            } else {
                (false, format!("配置已保存，{} 项应用失败：{}", fails.len(), fails.join("；")))
            }
        }
        Act::FanLock { byte, rpm, cfg } => {
            // 锁定前停掉自动曲线接管（保留 auto 时不停止，与 Vue stopAutoFanIfRunning 一致）
            let _ = rpc::call_no_params(state, "AutoFan.Stop");
            match rpc::call(state, "Fan.SetFanSpeed", json!({ "FanSpeed": byte })) {
                Ok(_) => {
                    if let Err(e) = save_cfg(state, cfg) {
                        return (false, format!("转速已锁定，但保存配置失败: {e}"));
                    }
                    (true, format!("已锁定风扇转速 {rpm} RPM"))
                }
                Err(e) => (false, e),
            }
        }
        Act::FanRemove => match rpc::call_no_params(state, "Fan.RemoveFanSpeed") {
            Ok(_) => (true, "已解除风扇锁定，交还 EC 控制".into()),
            Err(e) => (false, e),
        },
        Act::FanAuto(on) => {
            let m = if *on { "AutoFan.Start" } else { "AutoFan.Stop" };
            match rpc::call_no_params(state, m) {
                Ok(_) => (true, if *on { "自动风扇控制已启动".into() } else { "自动风扇控制已停止".into() }),
                Err(e) => (false, e),
            }
        }
        Act::BatEnable { cfg, low, high, allow_initial } => {
            match rpc::call(
                state,
                "Battery.Enable",
                json!({ "low": low, "high": high, "allowInitialDischarge": allow_initial }),
            ) {
                Ok(_) => {
                    if let Err(e) = save_cfg(state, cfg) {
                        return (false, format!("阈值已启用，但保存配置失败: {e}"));
                    }
                    (true, format!("充电阈值已启用：{low}% ~ {high}%"))
                }
                Err(e) => (false, e),
            }
        }
        Act::BatCall(method, params) => match rpc::call(state, method, params.clone()) {
            Ok(_) => (true, format!("{method} 完成")),
            Err(e) => (false, e),
        },
        Act::BatCancelOnce(allow) => match rpc::call(
            state,
            "Battery.CancelFullChargeOnce",
            json!({ "allowHighSoc": allow }),
        ) {
            Ok(_) => (true, "已取消「充满一次」".into()),
            Err(e) => (false, e),
        },
        Act::GpuApplyNormal { cfg, core_min, core_max, mem_min, mem_max } => {
            match rpc::call(
                state,
                "NvidiaGpu.LockGpuClockRange",
                json!({ "MinFreq": core_min, "MaxFreq": core_max }),
            ) {
                Ok(_) => {}
                Err(e) => return (false, format!("GPU 频率范围锁定失败: {e}")),
            }
            if let Err(e) = rpc::call(
                state,
                "NvidiaGpu.LockMemoryClockRange",
                json!({ "MinFreq": mem_min, "MaxFreq": mem_max }),
            ) {
                return (false, format!("显存频率范围锁定失败: {e}"));
            }
            if let Err(e) = save_cfg(state, cfg) {
                return (false, format!("设置保存失败: {e}"));
            }
            (true, format!("常规设置已应用并保存（GPU {core_min}-{core_max} MHz / 显存 {mem_min}-{mem_max} MHz）"))
        }
        Act::GpuResetNormal { cfg, core_min, mem_min } => {
            if let Err(e) = rpc::call_no_params(state, "NvidiaGpu.ResetGpuClock") {
                return (false, format!("GPU 频率重置失败: {e}"));
            }
            if let Err(e) = rpc::call_no_params(state, "NvidiaGpu.ResetMemoryClock") {
                return (false, format!("显存频率重置失败: {e}"));
            }
            let _ = (core_min, mem_min);
            if let Err(e) = save_cfg(state, cfg) {
                return (false, format!("重置值保存失败: {e}"));
            }
            (true, "常规设置已恢复默认".into())
        }
        Act::GpuApplyAdv { cfg, core_off, mem_off } => {
            match rpc::call(
                state,
                "NvidiaGpu.SetGpuOffsets",
                json!({ "coreOffsetMhz": core_off, "memoryOffsetMhz": mem_off }),
            ) {
                Ok(_) => {
                    if let Err(e) = save_cfg(state, cfg) {
                        return (false, format!("偏移已应用，但保存配置失败: {e}"));
                    }
                    (true, format!("高级超频已应用（核心 {core_off:+} MHz / 显存 {mem_off:+} MHz）"))
                }
                Err(e) => (false, e),
            }
        }
        Act::GpuResetAdv { cfg } => match rpc::call_no_params(state, "NvidiaGpu.ResetGpuCurve") {
            Ok(_) => {
                if let Err(e) = save_cfg(state, cfg) {
                    return (false, format!("重置值保存失败: {e}"));
                }
                (true, "高级超频已重置为默认".into())
            }
            Err(e) => (false, e),
        },
        Act::KbApply { r, g, b, bright } => {
            let c = rpc::call(state, "Keyboard.SetColor", json!({ "r": r, "g": g, "b": b }));
            let br = rpc::call(state, "Keyboard.SetLightBrightness", json!({ "br": bright }));
            match (c, br) {
                (Ok(_), Ok(_)) => {
                    crate::osdwin::notify_keyboard(*bright as i32);
                    (true, "键盘灯效设置已应用".into())
                }
                (Err(e), _) => (false, format!("设置颜色失败: {e}")),
                (_, Err(e)) => (false, format!("设置亮度失败: {e}")),
            }
        }
        Act::KbGradient(on) => {
            let m = if *on { "KeyboardGradient.Start" } else { "KeyboardGradient.Stop" };
            match rpc::call_no_params(state, m) {
                Ok(_) => (true, if *on { "键盘渐变已开启".into() } else { "键盘渐变已停止".into() }),
                Err(e) => (false, e),
            }
        }
        Act::ExportCfg => match rpc::call_msg(state, "ConfigCtrl.ExportConfig", json!({})) {
            Ok((m, _)) => (true, m),
            Err(e) => (false, e),
        },
        Act::ImportCfg => match rpc::call_msg(state, "ConfigCtrl.ImportConfig", json!({})) {
            Ok((m, _)) => (true, m),
            Err(e) if e.contains("取消") => (true, String::new()),
            Err(e) => (false, e),
        },
        Act::RestoreBackup(name) => match rpc::call(state, "Maintenance.RestoreBackup", json!({ "name": name })) {
            Ok(_) => (true, format!("已恢复备份「{name}」")),
            Err(e) => (false, e),
        },
        Act::CreateBackup => match rpc::call_msg(state, "Maintenance.CreateBackup", json!({})) {
            Ok((_, d)) => {
                let p = d.get("Path").and_then(Value::as_str).unwrap_or("");
                (true, format!("已备份：{p}"))
            }
            Err(e) => (false, e),
        },
        Act::ListBackups => match rpc::call_no_params(state, "Maintenance.ListBackups") {
            Ok(d) => (true, format!("\u{1}backups\u{1}{}", d)),
            Err(e) => (false, e),
        },
        Act::RunDiag => match rpc::call_no_params(state, "Maintenance.RunDiagnostics") {
            Ok(d) => {
                let bad = d.get("Checks").and_then(Value::as_array).map(|a| {
                    a.iter().filter(|c| !c.get("Ok").and_then(Value::as_bool).unwrap_or(true)).count()
                }).unwrap_or(0);
                let msg = if bad == 0 { "诊断完成：全部正常".to_string() } else { format!("诊断完成：{bad} 项异常，详见下方") };
                (true, format!("\u{1}diag\u{1}{}\u{1}{}", msg, d))
            }
            Err(e) => (false, e),
        },
        Act::EcScan => match rpc::call_no_params(state, "Maintenance.EcScan") {
            Ok(d) => {
                let ready = d.get("EcReady").and_then(Value::as_bool).unwrap_or(false);
                let msg = if ready { "EC 只读扫描完成".to_string() } else { "EC 扫描部分失败（见下方）".to_string() };
                (true, format!("\u{1}ecscan\u{1}{}\u{1}{}", msg, d))
            }
            Err(e) => (false, e),
        },
        Act::UpdateCheck => match rpc::call_no_params(state, "Update.Check") {
            Ok(d) => {
                let has = d.get("HasUpdate").and_then(Value::as_bool).unwrap_or(false);
                let reach = d.get("Reachable").and_then(Value::as_bool).unwrap_or(false);
                let msg = if !reach {
                    "GitHub API 与 Release Atom 两种方式均无法访问，请检查网络或代理".to_string()
                } else if has {
                    format!("发现新版本 {}", d.get("Latest").and_then(Value::as_str).unwrap_or(""))
                } else {
                    "已是最新版本".to_string()
                };
                (true, format!("\u{1}update\u{1}{msg}\u{1}{d}"))
            }
            Err(e) => (false, e),
        },
        Act::UpdateInstall(mirror) => match rpc::call_msg(state, "Update.Install", json!({ "useMirror": mirror })) {
            Ok((m, _)) => (true, m),
            Err(e) => (false, e),
        },
        Act::UpdateProgress => match rpc::call_no_params(state, "Update.GetInstallProgress") {
            Ok(d) => (true, format!("\u{1}progress\u{1}{d}")),
            Err(_) => (true, String::new()),
        },
        Act::ThrmSetEnabled { cfg, enabled } => {
            let res = rpc::call(state, "ThrmLink.SetEnabled", json!({ "enabled": enabled }));
            match res {
                Ok(_) => {
                    if let Err(e) = save_cfg(state, cfg) {
                        // 服务已切换但配置落盘失败：保留新值并置 dirty 让 Tick 重试保存，不回滚开关状态
                        return (false, format!("\u{1}thrmsavefail\u{1}{e}"));
                    }
                    (true, format!("\u{1}thrmok\u{1}{}", if *enabled { "已开启 THRM 联动" } else { "已关闭 THRM 联动" }))
                }
                Err(e) => (false, format!("\u{1}thrmfail\u{1}联动服务切换失败: {e}")),
            }
        }
        Act::ThrmAction(m) => match rpc::call_msg(state, m, json!({})) {
            Ok((msg, _)) => (true, msg),
            Err(e) => (false, e),
        },
        Act::AutoStart(on) => {
            let m = if *on { "AutoStart.Enable" } else { "AutoStart.Disable" };
            match rpc::call_no_params(state, m) {
                Ok(_) => (true, if *on { "已启用开机自启".into() } else { "已关闭开机自启".into() }),
                Err(e) => (false, e),
            }
        }
        Act::SceneApply { cfg, name } => {
            // 先把前端刚编辑的配置（含场景钩子命令等）落盘，再让 daemon 按最新配置应用场景
            if let Err(e) = save_cfg(state, cfg) {
                return (false, format!("保存场景配置失败: {e}"));
            }
            match rpc::call(state, "Scene.Apply", json!({ "Name": name })) {
                Ok(_) => (true, format!("已切换到场景「{name}」")),
                Err(e) => (false, e),
            }
        }
        Act::Call { method, params } => match rpc::call_msg(state, method, params.clone()) {
            Ok((m, _)) => (true, m),
            Err(e) => (false, e),
        },
    }
}

/// 把 worker 返回的结果消息拆成 (ok, 展示文本, 附加数据)
#[derive(Debug, Clone)]
pub enum DonePayload {
    Toast(bool, String),
    Extra(ExtraKind, Value),
}

// ─────────────────────────────────────────── 消息

#[derive(Debug, Clone)]
pub enum Msg {
    Tick,
    AnimTick,
    TrendWin(usize),
    TrendToggle(usize),
    TrendHover(Option<usize>),
    /// 点击「保存场景」时才克隆配置，避免 Home 每帧 view 深克隆整份 cfg
    SaveCfgNow,
    /// 点击「启用/更新阈值」时才克隆配置，避免电池页每帧 view 深克隆整份 cfg
    BatEnableNow { low: i32, high: i32, allow_initial: bool },
    TrendExport,
    /// 导出电池/供电历史（与 TrendExport 一样点击时才拼 CSV，避免每帧构建大字符串）
    BatHistExport,
    Noop,
    /// 隐藏态低频探针：托盘成功显示窗口但未获得焦点时也能恢复轮询
    HiddenProbe,
    Boot(Box<BootData>),
    Fetched(Box<TickData>),
    Data(ExtraKind, Value),
    DataList(Vec<(ExtraKind, Value)>),
    Done { ok: bool, msg: String },

    WindowId(Option<window::Id>),
    Key(iced::keyboard::Event),
    WindowEvent(window::Event),
    Select(Page),
    CollapseSidebar,
    ToggleNav(u32, bool),
    DragWindow,
    Minimize,
    ToggleMaximize,
    Close,
    RefreshAll,
    SceneApply(String),

    Cfg(String, Value),
    SmuBoot(&'static str, bool),
    SmuCoDraft(usize, i32),
    SmuOcDraft(usize, i32),
    SmuCoApply(usize),
    SmuCoreAdjust(i32),
    ThrmToggle(bool),
    AutoStart(bool),
    UpdateInstall(bool),
    CpuSelect(String),
    CpuProfileDel(usize),
    SceneDel(usize),
    FcProfileDel(String),
    FcProfileNew,
    FcProfileRename,
    FanCurveSaveProfile,
    CpuField(u8, i32),
    CpuTurbo(bool),
    ApplyCpu(bool),
    CpuReload,

    GpuNormal(u8, i32),
    GpuAdv(u8, i32),
    GpuTab(bool),
    ApplyGpuNormal,
    ResetGpuNormal,
    ApplyGpuAdv,
    ResetGpuAdv,

    FanRpm(i32),
    FanApply,
    FanApplyPreset(i32),
    FanRemove,

    FcWhich(CurveWhich),
    FcSelect(String),
    /// `which` 由曲线编辑器在按下拖拽时捕获，避免拖拽过程中切换曲线/合并开关导致 index 打到另一条曲线
    FcMove { which: CurveWhich, idx: usize, temp: i32, speed: i32 },
    FcInsert { which: CurveWhich, temp: i32, speed: i32 },
    FcAdd,
    FcDel(usize),
    FcSave,
    FcReset,
    /// 曲线画布点击选中/取消选中节点（None = 取消）
    FcNodeSel(Option<usize>),
    /// 选中节点参数输入框草稿（true=温度，false=转速）
    FcParamDraft(bool, String),
    /// 应用参数栏输入的精确温度/转速
    FcParamApply,
    /// 选中节点微调（温度步进, 转速步进）
    FcParamStep(i32, i32),
    /// 曲线编辑撤销 / 重做 / 复制 / 粘贴节点
    FcUndo,
    FcRedo,
    FcCopy,
    FcPaste,
    /// GPU 超频预设（核心偏移, 显存偏移；按驱动允许范围钳制）
    GpuPreset(i32, i32),
    /// GPU 超频验证回包：res 为驱动当前生效偏移；want 为当时实际下发的偏移
    GpuVerifyResult(Option<(i32, i32)>, (i32, i32)),
    /// 把最近一次诊断报告复制到系统剪贴板
    DiagCopy,

    BatDraft(bool, i32),
    BatPreset(i32, i32),
    BatPowerWin(i32),

    KbChannel(usize, i32),
    KbPreset(i32, i32, i32),
    KbBright(i32),
    KbApply,
    KbReset,
    KbGradient(bool),

    Vol(i32),
    VolRefresh,
    OsdPreview(&'static str, i32),

    ModalOpen(Modal),
    ModalClose,
    Input(String),
    ModalConfirm,
    CancelFullOnceConfirm,

    Act(Act),
    ConfigFromList(Value),
}

fn spawn<F>(fut: F) -> Task<Msg>
where
    F: Future<Output = Msg> + Send + 'static,
{
    Task::perform(fut, |m| m)
}

fn act_task(state: jiaolongd::State, act: Act) -> Task<Msg> {
    spawn(async move {
        let (ok, msg) = run_act(&state, &act);
        Msg::Done { ok, msg }
    })
}

// ─────────────────────────────────────────── 应用状态

#[derive(Clone)]
pub struct App {
    pub rpc: jiaolongd::State,
    pub page: Page,
    pub trans_t: f32,
    /// 侧边栏当前展开程度：0=完全收起，1=完全展开（AnimTick 指数缓出推进，视图直接用）
    pub sidebar_t: f32,
    /// 侧边栏动画目标：0=收起，1=展开（与 app.collapsed 最终状态一致）
    pub sidebar_goal: f32,
    pub dark: bool,
    pub theme_mode: String,
    pub win_id: Option<window::Id>,
    pub win_size: (f32, f32),
    /// 窗口隐藏到托盘/隐藏启动时为 true：暂停 1s 轮询，重新获得焦点后再恢复
    pub hidden: bool,
    pub version: String,
    pub config_path: String,

    pub collapsed: bool,
    pub hidden_nav: Vec<u32>,
    pub toast: Option<(String, bool)>,
    pub toast_ttl: u8,
    /// Toast 入场进度 0→1（约 180ms，视图做上滑 + 淡入）
    pub toast_t: f32,
    /// Toast 到期后先播退场动画，播完由 AnimTick 移除
    pub toast_out: bool,
    pub toast_out_t: f32,

    pub cfg: Value,
    pub cfg_loaded: bool,
    pub cfg_dirty: bool,
    /// 首次读取配置失败（cfg_loaded 仍为 false）：保持加载页并自动重试
    pub boot_failed: bool,
    /// 是否已有一次 boot 重试在途，避免 Tick 重复派发
    pub boot_retrying: bool,
    /// 上一次配置保存失败的文本（同一错误不重复弹 toast）
    pub last_save_err: Option<String>,
    /// THRM 开关乐观更新前的 (Enabled, AutoEnable)，RPC 失败时用于回滚
    pub thrm_rollback: Option<(bool, bool)>,
    /// 本轮更新安装期间是否已观察到非 idle 进度（避免安装 RPC 尚未生效时被 idle 误判为结束）
    pub install_seen_active: bool,
    pub tick_n: u64,
    /// 加载页旋转/脉冲相位（秒，仅 !cfg_loaded 时由 AnimTick 推进）
    pub spin_t: f32,
    /// 上一次 AnimTick 的时刻（用于计算真实帧间隔 dt）
    pub anim_prev: Instant,

    pub snap: Snap,
    pub hist: Hist,
    pub perf_mode: i32,
    pub gpu_mode: i32,
    pub fan_locked: bool,
    pub auto_fan: bool,

    pub cpu_draft: CpuDraft,
    pub gpu_normal: GpuNormalDraft,
    pub gpu_adv: GpuAdvDraft,
    pub gpu_tab_adv: bool,
    pub fan_rpm: i32,
    pub fc_which: CurveWhich,
    pub fc_cpu: Vec<CurvePt>,
    pub fc_gpu: Vec<CurvePt>,
    pub fc_profile: String,
    pub fc_dirty: bool,
    /// 曲线编辑：当前选中的节点下标（按温度升序，None 表示未选中）
    pub fc_sel: Option<usize>,
    /// 选中节点的数值草稿（温度 / 转速），供参数栏输入框编辑
    pub fc_t_draft: String,
    pub fc_s_draft: String,
    /// 曲线编辑撤销/重做栈（快照 = (CPU 曲线, GPU 曲线)），上限 40 步；切换/重载方案时清空
    pub fc_undo: Vec<(Vec<CurvePt>, Vec<CurvePt>)>,
    pub fc_redo: Vec<(Vec<CurvePt>, Vec<CurvePt>)>,
    /// 连续拖拽归并：同一节点 800ms 内的连续移动只压一次撤销点（含目标曲线，避免跨曲线同下标误归并）
    fc_move_mark: Option<(Instant, CurveWhich, usize)>,
    /// 节点复制缓冲（Ctrl+C / Ctrl+V 或参数栏按钮）
    pub fc_clip: Option<CurvePt>,
    /// 界面缩放倍率（读 App.UiScale，main 的 .scale_factor 使用）
    pub ui_scale: f32,
    /// GPU 超频应用成功后的验证：(验证时刻, 实际下发的 (核心偏移, 显存偏移))；45 秒后核对驱动是否仍保持
    gpu_verify: Option<(Instant, (i32, i32))>,
    /// GPU 超频最近一次验证结论：Some(true)=通过 Some(false)=失败 None=未验证
    pub gpu_verified: Option<bool>,
    /// 本帧是否在等待「应用偏移」Act 的结果：Some((核心, 显存)) = 等待中的实际下发值
    gpu_apply_pending: Option<(i32, i32)>,
    /// 验证失败自动回滚时，由 Done 显示的失败原因（替代「已重置」提示）
    gpu_rollback_reason: Option<String>,

    pub modal: Option<Modal>,
    /// 弹窗入场进度 0→1（约 160ms，视图做整体淡入 + 轻微上滑）
    pub modal_t: f32,
    pub input: String,
    pub restore_armed: bool,

    // 远程数据
    pub cpu_info: Value,
    pub topology: Value,
    pub phys_cores: i32,
    pub smu_co: Vec<i32>,
    pub smu_oc: Vec<i32>,
    pub vrm_tel: Value,
    pub gpu_range_core: (i32, i32),
    pub gpu_range_mem: (i32, i32),
    pub gpu_range_loaded: bool,
    pub curve_caps: Value,
    pub curve_status: Value,
    pub kb_color: (i32, i32, i32),
    pub kb_bright: i32,
    pub kb_gradient: bool,
    pub kb_loaded: bool,
    pub bat_status: Value,
    pub bat_health: Value,
    pub bat_power: Value,
    pub bat_diag: Value,
    pub bat_low: i32,
    pub bat_high: i32,
    pub bat_power_win: i32,
    pub alert_state: Value,
    pub telemetry: Value,
    pub bat_hist: Value,
    pub adaptive: Value,
    pub thrm_state: Value,
    pub thrm_present: bool,
    pub thrm_name: String,
    pub locks: Value,
    pub logo_light: bool,
    pub volume: i32,
    pub muted: bool,
    pub events: Value,
    pub autostart: bool,
    pub autostart_known: bool,
    pub backups: Vec<Value>,
    pub update_info: Value,
    pub update_progress: Value,
    pub installing: bool,
    pub diag: Value,
    pub ec_scan: Value,
    pub sys_overview: Value,
    pub loaded_pages: Vec<Page>,

    // 实时运行趋势
    pub trend: Trend,
    pub trend_win: usize,
    pub trend_show: [bool; 3],
    pub trend_hover: Option<usize>,
}

const DEFAULT_CPU_CURVE: &[(i32, i32)] = &[
    (30, 1500),
    (45, 1500),
    (55, 1500),
    (60, 1500),
    (65, 2104),
    (70, 2778),
    (75, 3158),
    (80, 3365),
    (86, 3607),
    (91, 3849),
    (94, 4828),
    (97, 5415),
    (100, 5800),
    (105, 5800),
    (110, 5800),
];
const DEFAULT_GPU_CURVE: &[(i32, i32)] = &[
    (30, 1500),
    (45, 2500),
    (55, 2800),
    (60, 3000),
    (65, 4000),
    (70, 4800),
    (75, 5000),
    (80, 5400),
    (87, 5800),
    (95, 5800),
    (110, 5800),
];

fn parse_curve(v: &Value) -> Vec<CurvePt> {
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|p| CurvePt {
                    temp: p.get("temp").and_then(|x| x.as_i64()).unwrap_or(0) as i32,
                    speed: p.get("speed").and_then(|x| x.as_i64()).unwrap_or(1500) as i32,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn curve_to_json(pts: &[CurvePt]) -> Value {
    Value::Array(
        pts.iter()
            .map(|p| json!({ "temp": p.temp, "speed": p.speed }))
            .collect(),
    )
}

impl App {
    pub fn new(rpc_state: jiaolongd::State, version: String) -> Self {
        let ui = load_ui_state();
        // 初始即处于持久化的最终折叠态：不播放入场展开/收起动画
        let sidebar_t = if ui.collapsed { 0.0 } else { 1.0 };
        App {
            rpc: rpc_state,
            page: ui.page,
            trans_t: 0.0,
            sidebar_t,
            sidebar_goal: sidebar_t,
            dark: true,
            theme_mode: "system".to_string(),
            win_id: None,
            win_size: (1320.0, 860.0),
            hidden: false,
            version,
            config_path: jlc_hw::config::config_path().display().to_string(),
            collapsed: ui.collapsed,
            hidden_nav: ui.hidden,
            toast: None,
            toast_ttl: 0,
            toast_t: 0.0,
            toast_out: false,
            toast_out_t: 0.0,
            cfg: Value::Null,
            cfg_loaded: false,
            cfg_dirty: false,
            boot_failed: false,
            boot_retrying: false,
            last_save_err: None,
            thrm_rollback: None,
            install_seen_active: false,
            tick_n: 0,
            spin_t: 0.0,
            anim_prev: Instant::now(),
            snap: Snap::default(),
            hist: Hist::default(),
            perf_mode: 1,
            gpu_mode: 0,
            fan_locked: false,
            auto_fan: false,
            cpu_draft: CpuDraft::default(),
            gpu_normal: GpuNormalDraft::default(),
            gpu_adv: GpuAdvDraft::default(),
            gpu_tab_adv: false,
            fan_rpm: 1500,
            fc_which: CurveWhich::Cpu,
            fc_cpu: Vec::new(),
            fc_gpu: Vec::new(),
            fc_profile: String::new(),
            fc_dirty: false,
            fc_sel: None,
            fc_t_draft: String::new(),
            fc_s_draft: String::new(),
            fc_undo: Vec::new(),
            fc_redo: Vec::new(),
            fc_move_mark: None,
            fc_clip: None,
            ui_scale: 1.0,
            gpu_verify: None,
            gpu_verified: None,
            gpu_apply_pending: None,
            gpu_rollback_reason: None,
            modal: None,
            modal_t: 0.0,
            input: String::new(),
            restore_armed: false,
            cpu_info: Value::Null,
            topology: Value::Null,
            phys_cores: 0,
            smu_co: Vec::new(),
            smu_oc: Vec::new(),
            vrm_tel: Value::Null,
            gpu_range_core: (0, 500),
            gpu_range_mem: (0, 1500),
            gpu_range_loaded: false,
            curve_caps: Value::Null,
            curve_status: Value::Null,
            kb_color: (138, 43, 226),
            kb_bright: 2,
            kb_gradient: false,
            kb_loaded: false,
            bat_status: Value::Null,
            bat_health: Value::Null,
            bat_power: Value::Null,
            bat_diag: Value::Null,
            bat_low: 60,
            bat_high: 80,
            bat_power_win: 5,
            alert_state: Value::Null,
            telemetry: Value::Null,
            bat_hist: Value::Null,
            adaptive: Value::Null,
            thrm_state: Value::Null,
            thrm_present: false,
            thrm_name: String::new(),
            locks: Value::Null,
            logo_light: false,
            volume: 0,
            muted: false,
            events: Value::Null,
            autostart: false,
            autostart_known: false,
            backups: Vec::new(),
            update_info: Value::Null,
            update_progress: Value::Null,
            installing: false,
            diag: Value::Null,
            ec_scan: Value::Null,
            sys_overview: Value::Null,
            loaded_pages: Vec::new(),
            trend: Trend::default(),
            trend_win: 5,
            trend_show: [true, true, true],
            trend_hover: None,
        }
    }

    fn pal_dark(&self) -> bool {
        match self.theme_mode.as_str() {
            "light" => false,
            "dark" => true,
            _ => system_prefers_dark(),
        }
    }

    /// 是否存在进行中的 UI 动画：main.rs 仅在为 true 时订阅 16ms 帧；
    /// 所有动画收尾后自动转 false，订阅随即取消（隐藏到托盘期间也不订阅，零唤醒）。
    pub fn animating(&self) -> bool {
        !self.hidden
            && (!self.cfg_loaded
                || self.trans_t < 1.0
                || self.sidebar_t != self.sidebar_goal
                || (self.modal.is_some() && self.modal_t < 1.0)
                || (self.toast.is_some() && (self.toast_t < 1.0 || self.toast_out)))
    }

    /// 推进所有动画（dt 为真实帧间隔秒数）；凡到达目标一律精确吸附，避免浮点残差导致订阅永不停止
    fn step_anim(&mut self, dt: f32) {
        let dt = dt.clamp(0.0, 0.05);
        // 页面切换：淡入 + 上移 12px
        if self.trans_t < 1.0 {
            self.trans_t = (self.trans_t + dt / anim::PAGE_SECS).min(1.0);
        }
        // 侧边栏：指数缓出（与帧率无关，折返时从当前位置连续转向，无跳变）
        if self.sidebar_t != self.sidebar_goal {
            let k = 1.0 - (-dt / anim::SIDEBAR_TAU_SECS).exp();
            self.sidebar_t += (self.sidebar_goal - self.sidebar_t) * k;
            if (self.sidebar_goal - self.sidebar_t).abs() <= anim::SIDEBAR_SNAP {
                self.sidebar_t = self.sidebar_goal;
            }
        }
        // 弹窗入场
        if self.modal.is_some() {
            if self.modal_t < 1.0 {
                self.modal_t = (self.modal_t + dt / anim::MODAL_SECS).min(1.0);
            }
        } else {
            self.modal_t = 0.0;
        }
        // Toast 入场 / 退场
        if self.toast.is_some() {
            if self.toast_t < 1.0 {
                self.toast_t = (self.toast_t + dt / anim::TOAST_IN_SECS).min(1.0);
            }
            if self.toast_out {
                self.toast_out_t = (self.toast_out_t + dt / anim::TOAST_OUT_SECS).min(1.0);
                if self.toast_out_t >= 1.0 {
                    // 退场播完：真正移除提示
                    self.toast = None;
                    self.toast_ttl = 0;
                    self.toast_t = 0.0;
                    self.toast_out = false;
                    self.toast_out_t = 0.0;
                }
            }
        } else {
            self.toast_t = 0.0;
            self.toast_out = false;
            self.toast_out_t = 0.0;
        }
        // 加载页旋转/脉冲相位（加载完成后不再推进，AnimTick 随 animating() 停止）
        if !self.cfg_loaded {
            self.spin_t = (self.spin_t + dt) % 3600.0;
        }
    }

    fn toast(&mut self, msg: impl Into<String>, err: bool) {
        let m = msg.into();
        if !m.is_empty() {
            self.toast = Some((m, err));
            self.toast_ttl = 4;
            // 新提示重新播入场动画（退场中途被新提示替换时也从头滑入）
            self.toast_t = 0.0;
            self.toast_out = false;
            self.toast_out_t = 0.0;
            // 重置动画帧起点：入场首帧按真实间隔推进，不吞掉空闲时间
            self.anim_prev = Instant::now();
        }
    }

    fn active_profile_idx(&self) -> usize {
        let id = J::s(&self.cfg, "Cpu.CpuProfile");
        let arr = J::arr(&self.cfg, "Cpu.Profiles");
        arr.iter()
            .position(|p| p.get("Id").and_then(Value::as_str) == Some(id.as_str()))
            .unwrap_or(0)
    }

    fn load_cpu_draft(&mut self) {
        let idx = self.active_profile_idx();
        let p = J::get(&self.cfg, &format!("Cpu.Profiles.{idx}"));
        self.cpu_draft = CpuDraft {
            id: J::s(p, "Id"),
            pl1: J::iv(p, "CpuLongPower").max(30),
            pl2: J::iv(p, "CpuShortPower").max(30),
            tw: J::iv(p, "CpuTempWall").clamp(60, 105),
            maxfreq: J::iv(p, "CpuMaxFrequency").clamp(1000, 5400),
            turbo: J::b(p, "CpuTurbo"),
        };
    }

    fn load_fc_draft(&mut self) {
        // 重新装载曲线（切换方案 / 配置重载 / 回灌）时清空撤销栈，避免跨方案撤销
        self.fc_undo.clear();
        self.fc_redo.clear();
        self.fc_move_mark = None;
        let profiles = J::arr(&self.cfg, "Fan.Profiles");
        if profiles.is_empty() {
            self.fc_profile = String::new();
            self.fc_cpu = DEFAULT_CPU_CURVE.iter().map(|&(t, s)| CurvePt { temp: t, speed: s }).collect();
            self.fc_gpu = DEFAULT_GPU_CURVE.iter().map(|&(t, s)| CurvePt { temp: t, speed: s }).collect();
            return;
        }
        let active = J::s(&self.cfg, "Fan.ActiveProfile");
        let entry = profiles
            .iter()
            .find(|p| p.get("Name").and_then(Value::as_str) == Some(active.as_str()))
            .or_else(|| profiles.first());
        let Some(profile) = entry else { return };
        let name = profile.get("Name").and_then(Value::as_str).unwrap_or("").to_string();
        self.fc_profile = name;
        let mut cpu = parse_curve(profile.get("CpuFanCurve").unwrap_or(&Value::Null));
        let mut gpu = parse_curve(profile.get("GpuFanCurve").unwrap_or(&Value::Null));
        if cpu.is_empty() {
            cpu = DEFAULT_CPU_CURVE.iter().map(|&(t, s)| CurvePt { temp: t, speed: s }).collect();
        }
        if gpu.is_empty() {
            gpu = DEFAULT_GPU_CURVE.iter().map(|&(t, s)| CurvePt { temp: t, speed: s }).collect();
        }
        cpu.sort_by_key(|p| p.temp);
        gpu.sort_by_key(|p| p.temp);
        if J::b(&self.cfg, "Fan.FanCurveMerge") {
            // 曲线合并：GPU 曲线跟随 CPU
            gpu = cpu.clone();
        }
        self.fc_cpu = cpu;
        self.fc_gpu = gpu;
        self.fc_sel = None;
        self.fc_t_draft.clear();
        self.fc_s_draft.clear();
    }

    /// 当前曲线编辑的目标列表是否 CPU 曲线（合并模式或选中 CPU）
    fn fc_edit_cpu(&self) -> bool {
        J::b(&self.cfg, "Fan.FanCurveMerge") || self.fc_which == CurveWhich::Cpu
    }

    fn fc_sel_point(&self) -> Option<(usize, CurvePt)> {
        let list = if self.fc_edit_cpu() { &self.fc_cpu } else { &self.fc_gpu };
        self.fc_sel.and_then(|i| list.get(i).copied().map(|p| (i, p)))
    }

    /// 按当前选中点重填参数草稿；选中失效则清除选中
    fn fc_refresh_drafts(&mut self) {
        match self.fc_sel_point() {
            Some((_, p)) => {
                self.fc_t_draft = p.temp.to_string();
                self.fc_s_draft = p.speed.to_string();
            }
            None => {
                self.fc_sel = None;
                self.fc_t_draft.clear();
                self.fc_s_draft.clear();
            }
        }
    }

    fn fc_clear_sel(&mut self) {
        self.fc_sel = None;
        self.fc_t_draft.clear();
        self.fc_s_draft.clear();
    }

    /// 读取 App.UiScale 并夹到 0.85..=1.5，缺失/非法回退 1.0
    fn sync_ui_scale(&mut self) {
        let s = J::f(&self.cfg, "App.UiScale");
        self.ui_scale = if (0.85..=1.5).contains(&s) {
            ((s * 100.0).round() / 100.0) as f32
        } else {
            1.0
        };
    }

    fn fc_snap(&self) -> (Vec<CurvePt>, Vec<CurvePt>) {
        (self.fc_cpu.clone(), self.fc_gpu.clone())
    }

    /// 把操作前的快照压入撤销栈（清空重做栈）；上限 40 步
    fn fc_push_snap(&mut self, before: (Vec<CurvePt>, Vec<CurvePt>)) {
        self.fc_undo.push(before);
        if self.fc_undo.len() > 40 {
            self.fc_undo.remove(0);
        }
        self.fc_redo.clear();
        self.fc_move_mark = None;
    }

    fn fc_push_undo(&mut self) {
        let s = self.fc_snap();
        self.fc_push_snap(s);
    }

    /// 撤销 / 重做弹栈并还原；当前状态压入另一侧栈
    fn fc_restore(&mut self, snap: (Vec<CurvePt>, Vec<CurvePt>), to_redo: bool) {
        let cur = self.fc_snap();
        if to_redo {
            self.fc_redo.push(cur);
            if self.fc_redo.len() > 40 {
                self.fc_redo.remove(0);
            }
        } else {
            self.fc_undo.push(cur);
            if self.fc_undo.len() > 40 {
                self.fc_undo.remove(0);
            }
        }
        self.fc_cpu = snap.0;
        self.fc_gpu = snap.1;
        self.fc_dirty = true;
        self.fc_clear_sel();
        self.fc_move_mark = None;
    }

    /// 当前编辑目标曲线（合并模式下恒为 CPU）
    fn fc_editing_cpu(&self) -> bool {
        J::b(&self.cfg, "Fan.FanCurveMerge") || self.fc_which == CurveWhich::Cpu
    }

    /// 写入选中节点参数：钳制到 30..110°C、0..6800 RPM，并与相邻节点保持至少 1°C 间隔
    fn fc_set_point(&mut self, idx: usize, temp: i32, speed: i32) -> Option<CurvePt> {
        let cpu = self.fc_edit_cpu();
        let list = if cpu { &mut self.fc_cpu } else { &mut self.fc_gpu };
        let n = list.len();
        if idx >= n {
            return None;
        }
        let lo = if idx == 0 { 30 } else { (list[idx - 1].temp + 1).min(110) };
        let hi_raw = if idx + 1 >= n { 110 } else { list[idx + 1].temp - 1 };
        let hi = hi_raw.max(lo);
        let t = temp.clamp(lo, hi);
        let s = speed.clamp(0, 6800);
        if list[idx].temp != t || list[idx].speed != s {
            list[idx].temp = t;
            list[idx].speed = s;
            self.fc_dirty = true;
        }
        Some(list[idx])
    }

    fn init_gpu_drafts(&mut self) {
        let cmin = self.gpu_range_core.0;
        let cmax = self.gpu_range_core.1;
        let mmin = self.gpu_range_mem.0;
        let mmax = self.gpu_range_mem.1;
        let cfloor = J::iv(&self.cfg, "Gpu.GpuClock").clamp(cmin, cmax);
        let mfloor = J::iv(&self.cfg, "Gpu.MemoryClock").clamp(mmin, mmax);
        let scmax = J::iv(&self.cfg, "Gpu.GpuClockMax");
        let smmax = J::iv(&self.cfg, "Gpu.MemoryClockMax");
        let ctop = if scmax > 0 { scmax.clamp(cmin, cmax) } else { cmax };
        let mtop = if smmax > 0 { smmax.clamp(mmin, mmax) } else { mmax };
        self.gpu_normal = GpuNormalDraft {
            core_min: cfloor,
            core_max: ctop.max(cfloor),
            mem_min: mfloor,
            mem_max: mtop.max(mfloor),
        };
        self.gpu_adv = GpuAdvDraft {
            core_off: J::iv(&self.cfg, "Gpu.CoreClockOffsetMhz"),
            mem_off: J::iv(&self.cfg, "Gpu.MemoryClockOffsetMhz"),
        };
    }

    fn apply_fetch(&mut self, f: TickData) {
        self.trend.push(&f.snap, jlc_hw::win::local_hms());
        self.hist.cpu_temp.push(f.snap.cpu_temp as f32);
        self.hist.gpu_temp.push(f.snap.gpu_temp as f32);
        self.hist.cpu_power.push(f.snap.cpu_power as f32);
        self.hist.gpu_power.push(f.snap.gpu_power as f32);
        self.hist.cpu_usage.push(f.snap.cpu_usage as f32);
        self.hist.gpu_usage.push(f.snap.gpu_util as f32);
        self.hist.cpu_fan.push(f.snap.cpu_fan as f32);
        self.hist.gpu_fan.push(f.snap.gpu_fan as f32);
        self.hist.smu_ppt.push(f.snap.cpu_power as f32);
        self.hist.smu_temp.push(f.snap.cpu_temp as f32);
        if let Some(e) = f.save_err {
            // 保存失败：恢复 dirty，下个 Tick 自动重试保存（避免用户改动丢失）；
            // 同一错误只提示一次，成功后清除记录，防止每秒刷 toast
            if self.cfg_loaded {
                self.cfg_dirty = true;
            }
            if self.last_save_err.as_deref() != Some(e.as_str()) {
                self.toast(format!("保存配置失败: {e}（将自动重试）"), true);
                self.last_save_err = Some(e);
            }
        } else if f.saved {
            self.last_save_err = None;
        }
        self.snap = f.snap;
        if let Some(v) = f.perf_mode {
            self.perf_mode = v;
        }
        if let Some(v) = f.gpu_mode {
            self.gpu_mode = v;
        }
        if let Some(v) = f.fan_locked {
            self.fan_locked = v;
        }
        if let Some(v) = f.auto_fan {
            self.auto_fan = v;
        }
        for (k, v) in f.extras {
            self.store_extra(k, v);
        }
    }

    fn store_extra(&mut self, kind: ExtraKind, v: Value) {
        match kind {
            ExtraKind::CpuInfo => self.cpu_info = v,
            ExtraKind::Topology => self.topology = v,
            ExtraKind::PhysCores => {
                let n = v.as_i64().unwrap_or(0).max(1) as usize;
                self.phys_cores = n as i32;
                self.smu_co.resize(n, 0);
                self.smu_oc.resize(n, 0);
                if let Some(arr) = J::get(&self.cfg, "Smu.CurveOptimizerPerCore").as_array() {
                    for (i, x) in arr.iter().enumerate().take(n) {
                        if self.smu_co[i] == 0 {
                            self.smu_co[i] = x.as_i64().unwrap_or(0) as i32;
                        }
                    }
                }
            }
            ExtraKind::VrmTel => self.vrm_tel = v,
            ExtraKind::KbColor => {
                self.kb_color = (
                    v.get("red").and_then(Value::as_i64).unwrap_or(0) as i32,
                    v.get("green").and_then(Value::as_i64).unwrap_or(0) as i32,
                    v.get("blue").and_then(Value::as_i64).unwrap_or(0) as i32,
                );
                self.kb_loaded = true;
            }
            ExtraKind::KbBright => {
                self.kb_bright = v.as_i64().unwrap_or(2) as i32;
                self.kb_loaded = true;
            }
            ExtraKind::KbGradient => self.kb_gradient = v.as_bool().unwrap_or(false),
            ExtraKind::BatStatus => {
                if let Some(obj) = v.as_object() {
                    if obj.contains_key("Available") {
                        self.bat_status = v;
                    }
                }
            }
            ExtraKind::BatHealth => self.bat_health = v,
            ExtraKind::BatPower => self.bat_power = v,
            ExtraKind::BatDiag => self.bat_diag = v,
            ExtraKind::AlertState => self.alert_state = v,
            ExtraKind::Telemetry => self.telemetry = v,
            ExtraKind::BatHist => self.bat_hist = v,
            ExtraKind::Adaptive => self.adaptive = v,
            ExtraKind::ThrmState => {
                if v.is_object() {
                    // 设备存在性与名称由 daemon 轮询（或 DetectDevice）维护在 ThrmState 里，
                    // 用它同步本地状态，避免只在风扇曲线页初始化才更新、设置页长期显示「未检测到设备」
                    if let Some(p) = v.get("DevicePresent").and_then(Value::as_bool) {
                        self.thrm_present = p;
                    }
                    if let Some(n) = v.get("DeviceName").and_then(Value::as_str) {
                        if !n.is_empty() {
                            self.thrm_name = n.to_string();
                        }
                    }
                    self.thrm_state = v;
                }
            }
            ExtraKind::ThrmDevice => {
                self.thrm_present = v.get("Present").and_then(Value::as_bool).unwrap_or(false);
                self.thrm_name = v
                    .get("DeviceName")
                    .and_then(Value::as_str)
                    .or_else(|| v.get("Name").and_then(Value::as_str))
                    .unwrap_or("")
                    .to_string();
            }
            ExtraKind::Volume => {
                self.volume = v.get("Volume").and_then(Value::as_i64).unwrap_or(0) as i32;
                self.muted = v.get("Muted").and_then(Value::as_bool).unwrap_or(false);
            }
            ExtraKind::Events => self.events = v,
            ExtraKind::Locks => self.locks = v,
            ExtraKind::GpuRangeCore => {
                if v.is_object() {
                    self.gpu_range_core = (
                        v.get("Min").and_then(Value::as_i64).unwrap_or(0) as i32,
                        v.get("Max").and_then(Value::as_i64).unwrap_or(500) as i32,
                    );
                    self.gpu_range_loaded = true;
                    self.init_gpu_drafts();
                }
            }
            ExtraKind::GpuRangeMem => {
                if v.is_object() {
                    self.gpu_range_mem = (
                        v.get("Min").and_then(Value::as_i64).unwrap_or(0) as i32,
                        v.get("Max").and_then(Value::as_i64).unwrap_or(1500) as i32,
                    );
                    self.gpu_range_loaded = true;
                    self.init_gpu_drafts();
                }
            }
            ExtraKind::CurveCaps => {
                if v.is_object() {
                    self.curve_caps = v;
                }
            }
            ExtraKind::CurveStatus => {
                if v.is_object() {
                    self.curve_status = v;
                }
            }
            ExtraKind::Backups => {
                self.backups = v.as_array().cloned().unwrap_or_default();
            }
            ExtraKind::UpdateInfo => self.update_info = v,
            ExtraKind::UpdateProgress => {
                if v.is_object() {
                    self.update_progress = v;
                }
            }
            ExtraKind::Diag => self.diag = v,
            ExtraKind::SysOverview => self.sys_overview = v,
            ExtraKind::AutoStart => {
                self.autostart = v.as_bool().unwrap_or(false);
                self.autostart_known = true;
            }
            ExtraKind::LogoLight => self.logo_light = v.as_bool().unwrap_or(false),
        }
    }
}

fn system_prefers_dark() -> bool {
    #[cfg(windows)]
    {
        #[link(name = "advapi32")]
        extern "system" {
            fn RegOpenKeyExW(
                hkey: isize,
                subkey: *const u16,
                options: u32,
                sam: u32,
                result: *mut isize,
            ) -> i32;
            fn RegQueryValueExW(
                hkey: isize,
                name: *const u16,
                reserved: *mut u32,
                ty: *mut u32,
                data: *mut u8,
                size: *mut u32,
            ) -> i32;
            fn RegCloseKey(hkey: isize) -> i32;
        }
        const HKCU: isize = 0x8000_0001u32 as i32 as isize;
        const KEY_READ: u32 = 0x20019;
        let sub: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let name: Vec<u16> = "AppsUseLightTheme".encode_utf16().chain(Some(0)).collect();
        unsafe {
            let mut key: isize = 0;
            if RegOpenKeyExW(HKCU, sub.as_ptr(), 0, KEY_READ, &mut key) != 0 {
                return true;
            }
            let mut val: u32 = 0;
            let mut size: u32 = 4;
            let mut ty: u32 = 0;
            let rc = RegQueryValueExW(
                key,
                name.as_ptr(),
                std::ptr::null_mut(),
                &mut ty,
                &mut val as *mut u32 as *mut u8,
                &mut size,
            );
            RegCloseKey(key);
            if rc != 0 {
                return true;
            }
            val == 0
        }
    }
    #[cfg(not(windows))]
    {
        true
    }
}

// ─────────────────────────────────────────── UI 状态持久化

#[derive(Default)]
struct UiState {
    page: Page,
    collapsed: bool,
    hidden: Vec<u32>,
}

impl Default for Page {
    fn default() -> Self {
        Page::Home
    }
}

fn ui_state_path() -> std::path::PathBuf {
    let mut p = jlc_hw::config::config_path();
    p.pop();
    p.push("ui-state.json");
    p
}

fn load_ui_state() -> UiState {
    let mut st = UiState::default();
    if let Ok(text) = std::fs::read_to_string(ui_state_path()) {
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            st.collapsed = v.get("collapsed").and_then(Value::as_bool).unwrap_or(false);
            st.page = Page::from_num(v.get("page").and_then(Value::as_u64).unwrap_or(1) as u32);
            if let Some(a) = v.get("hidden").and_then(Value::as_array) {
                st.hidden = a.iter().filter_map(|x| x.as_u64()).map(|x| x as u32).collect();
            }
        }
    }
    if let Ok(p) = std::env::var("JLC_PAGE") {
        if let Ok(n) = p.trim().parse::<u32>() {
            st.page = Page::from_num(n.clamp(1, 12));
        }
    }
    if st.hidden.contains(&st.page.num()) {
        st.page = Page::Home;
    }
    st
}

fn save_ui_state(page: Page, collapsed: bool, hidden: &[u32]) {
    let v = json!({ "page": page.num(), "collapsed": collapsed, "hidden": hidden });
    let _ = std::fs::write(ui_state_path(), v.to_string());
}

// ─────────────────────────────────────────── 数据抓取（工作线程）

fn fetch_extra(state: &jiaolongd::State, extras: &mut Vec<(ExtraKind, Value)>, kind: ExtraKind, method: &str) {
    if let Ok(v) = rpc::call_no_params(state, method) {
        extras.push((kind, v));
    }
}

fn fetch_tick(state: &jiaolongd::State, page: Page, tick: u64, save: Option<Value>, installing: bool) -> TickData {
    let mut t = TickData::default();
    if let Some(cfg) = save {
        match save_cfg(state, &cfg) {
            Ok(()) => t.saved = true,
            Err(e) => t.save_err = Some(e),
        }
    }
    if let Ok(data) = rpc::call_no_params(state, "Sensor.GetSnapshot") {
        t.snap = Snap::from_json(&data);
    }
    // 次要状态（性能模式/显卡模式/风扇锁定/自动曲线）2 秒查一次即可，减少空闲时的 WMI/EC 调用
    if tick % 2 == 0 {
        if let Ok(v) = rpc::call_no_params(state, "PerformanceMode.Get") {
            t.perf_mode = Some(v.as_i64().unwrap_or(1) as i32);
        }
        if let Ok(v) = rpc::call_no_params(state, "GPU.Get") {
            t.gpu_mode = Some(v.as_i64().unwrap_or(0) as i32);
        }
        if let Ok(v) = rpc::call_no_params(state, "Fan.GetLockState") {
            t.fan_locked = Some(v.get("Locked").and_then(Value::as_bool).unwrap_or(false));
        }
        if let Ok(v) = rpc::call_no_params(state, "AutoFan.IsRunning") {
            t.auto_fan = Some(v.as_bool().unwrap_or(false));
        }
    }

    match page {
        Page::Sensors => {
            fetch_extra(state, &mut t.extras, ExtraKind::AlertState, "TempAlert.GetState");
            if tick % 2 == 0 {
                fetch_extra(state, &mut t.extras, ExtraKind::Telemetry, "Telemetry.GetHistory");
            }
            if tick % 5 == 0 {
                fetch_extra(state, &mut t.extras, ExtraKind::BatHist, "Battery.GetBatteryHistory");
            }
        }
        Page::Smu => {
            if tick % 4 == 0 {
                fetch_extra(state, &mut t.extras, ExtraKind::VrmTel, "RyzenSmu.GetVrmTelemetry");
            }
        }
        Page::Battery => {
            fetch_extra(state, &mut t.extras, ExtraKind::BatStatus, "Battery.GetStatus");
            if tick % 2 == 0 {
                fetch_extra(state, &mut t.extras, ExtraKind::BatPower, "Battery.GetPowerHistory");
            }
            if tick % 10 == 0 {
                fetch_extra(state, &mut t.extras, ExtraKind::BatHealth, "Battery.GetHealth");
            }
        }
        Page::FanCurve => {
            if tick % 3 == 0 {
                fetch_extra(state, &mut t.extras, ExtraKind::Adaptive, "AutoFan.GetAdaptiveState");
                fetch_extra(state, &mut t.extras, ExtraKind::ThrmState, "ThrmLink.GetState");
            }
            // 设备热插拔：未启用联动时 daemon 不做管道轮询，这里低频补一次真实检测（每 6 秒）
            if tick % 6 == 0 {
                fetch_extra(state, &mut t.extras, ExtraKind::ThrmDevice, "ThrmLink.DetectDevice");
            }
        }
        Page::Settings => {
            // 设置页 THRM 卡片：运行状态每 2 秒、设备检测每 6 秒刷新（之前从未抓取，一直显示未检测到设备）
            if tick % 2 == 0 {
                fetch_extra(state, &mut t.extras, ExtraKind::ThrmState, "ThrmLink.GetState");
            }
            if tick % 6 == 0 {
                fetch_extra(state, &mut t.extras, ExtraKind::ThrmDevice, "ThrmLink.DetectDevice");
            }
        }
        Page::Osd => {
            if tick % 2 == 0 {
                fetch_extra(state, &mut t.extras, ExtraKind::Events, "Osd.GetRecentEvents");
            }
            if tick % 4 == 0 {
                fetch_extra(state, &mut t.extras, ExtraKind::Volume, "Osd.GetVolume");
            }
        }
        Page::General => {
            if tick % 2 == 0 {
                fetch_extra(state, &mut t.extras, ExtraKind::Locks, "Osd.GetLockStates");
                let logo = rpc::call_no_params(state, "LogoLight.Get").is_ok();
                t.extras.push((ExtraKind::LogoLight, json!(logo)));
            }
        }
        Page::Keyboard => {
            if tick % 3 == 0 {
                if let Ok(v) = rpc::call_no_params(state, "KeyboardGradient.IsRunning") {
                    t.extras.push((ExtraKind::KbGradient, json!(v.as_bool().unwrap_or(false))));
                }
            }
        }
        Page::Gpu => {
            if tick % 5 == 0 {
                fetch_extra(state, &mut t.extras, ExtraKind::CurveStatus, "NvidiaGpu.GetGpuCurveStatus");
            }
        }
        _ => {}
    }
    // 更新安装进度：系统设置页常驻拉取；其它页面只要正在安装也拉取，
    // 否则切到别的页面后进度会停滞、installing 无法在 launching/done/error 时复位
    if page == Page::Settings || installing {
        if let Ok(v) = rpc::call_no_params(state, "Update.GetInstallProgress") {
            t.extras.push((ExtraKind::UpdateProgress, v));
        }
    }
    t
}

fn fetch_page_initial(state: &jiaolongd::State, page: Page) -> Vec<(ExtraKind, Value)> {
    let mut e: Vec<(ExtraKind, Value)> = Vec::new();
    match page {
        Page::Home => {
            fetch_extra(state, &mut e, ExtraKind::SysOverview, "SystemInfo.GetSystemOverview");
        }
        Page::Cpu => {
            fetch_extra(state, &mut e, ExtraKind::CpuInfo, "CPU.GetCpuInfo");
            fetch_extra(state, &mut e, ExtraKind::Topology, "CPU.GetCoreTopology");
        }
        Page::Smu => {
            fetch_extra(state, &mut e, ExtraKind::CpuInfo, "CPU.GetCpuInfo");
            fetch_extra(state, &mut e, ExtraKind::PhysCores, "CPU.GetPhysicalCoreCount");
            fetch_extra(state, &mut e, ExtraKind::VrmTel, "RyzenSmu.GetVrmTelemetry");
        }
        Page::Gpu => {
            fetch_extra(state, &mut e, ExtraKind::GpuRangeCore, "NvidiaGpu.GetGpuCoreClockRange");
            fetch_extra(state, &mut e, ExtraKind::GpuRangeMem, "NvidiaGpu.GetGpuMemoryClockRange");
            fetch_extra(state, &mut e, ExtraKind::CurveCaps, "NvidiaGpu.GetGpuCurveCapabilities");
            fetch_extra(state, &mut e, ExtraKind::CurveStatus, "NvidiaGpu.GetGpuCurveStatus");
        }
        Page::Keyboard => {
            fetch_extra(state, &mut e, ExtraKind::KbColor, "Keyboard.GetColor");
            fetch_extra(state, &mut e, ExtraKind::KbBright, "Keyboard.GetLightBrightness");
            if let Ok(v) = rpc::call_no_params(state, "KeyboardGradient.IsRunning") {
                e.push((ExtraKind::KbGradient, json!(v.as_bool().unwrap_or(false))));
            }
        }
        Page::Battery => {
            fetch_extra(state, &mut e, ExtraKind::BatStatus, "Battery.GetStatus");
            fetch_extra(state, &mut e, ExtraKind::BatHealth, "Battery.GetHealth");
            fetch_extra(state, &mut e, ExtraKind::BatPower, "Battery.GetPowerHistory");
            fetch_extra(state, &mut e, ExtraKind::BatDiag, "Battery.GetDiagnostics");
        }
        Page::General => {
            fetch_extra(state, &mut e, ExtraKind::Locks, "Osd.GetLockStates");
            let logo = rpc::call_no_params(state, "LogoLight.Get").is_ok();
            e.push((ExtraKind::LogoLight, json!(logo)));
        }
        Page::Osd => {
            fetch_extra(state, &mut e, ExtraKind::Volume, "Osd.GetVolume");
            fetch_extra(state, &mut e, ExtraKind::Events, "Osd.GetRecentEvents");
        }
        Page::Settings => {
            if let Ok(v) = rpc::call_no_params(state, "AutoStart.IsEnabled") {
                e.push((ExtraKind::AutoStart, json!(v.as_bool().unwrap_or(false))));
            }
            // 首次进入设置页即刷新 THRM 真实状态 + 设备检测，避免沿用默认值 false
            fetch_extra(state, &mut e, ExtraKind::ThrmState, "ThrmLink.GetState");
            fetch_extra(state, &mut e, ExtraKind::ThrmDevice, "ThrmLink.DetectDevice");
            fetch_extra(state, &mut e, ExtraKind::Backups, "Maintenance.ListBackups");
        }
        Page::Sensors => {
            fetch_extra(state, &mut e, ExtraKind::AlertState, "TempAlert.GetState");
            fetch_extra(state, &mut e, ExtraKind::Telemetry, "Telemetry.GetHistory");
            fetch_extra(state, &mut e, ExtraKind::BatHist, "Battery.GetBatteryHistory");
        }
        Page::FanCurve => {
            fetch_extra(state, &mut e, ExtraKind::Adaptive, "AutoFan.GetAdaptiveState");
            fetch_extra(state, &mut e, ExtraKind::ThrmState, "ThrmLink.GetState");
            fetch_extra(state, &mut e, ExtraKind::ThrmDevice, "ThrmLink.DetectDevice");
        }
        Page::Fan => {}
    }
    e
}

pub fn initial_task(app: &App) -> Task<Msg> {
    let state = app.rpc.clone();
    let page = app.page;
    let installing = app.installing;
    spawn(async move {
        let mut b = BootData::default();
        match rpc::call_no_params(&state, "ConfigCtrl.GetConfig") {
            Ok(cfg) if cfg.is_object() => b.cfg = cfg,
            Ok(_) => b.cfg_err = Some("配置数据为空或格式无效".to_string()),
            Err(e) => b.cfg_err = Some(e),
        }
        let mut extras = fetch_page_initial(&state, page);
        extras.push((
            ExtraKind::SysOverview,
            rpc::call_no_params(&state, "SystemInfo.GetSystemOverview").unwrap_or(Value::Null),
        ));
        b.extras = extras;
        b.tick = fetch_tick(&state, page, 2, None, installing);
        Msg::Boot(Box::new(b))
    })
}

// ─────────────────────────────────────────── 更新逻辑

fn cfg_i(v: &Value) -> i32 {
    v.as_i64().unwrap_or(0) as i32
}

/// 关闭到托盘：窗口尺寸写配置放到后台任务，避免阻塞 UI 主线程
fn hide_and_save(app: &mut App) -> Task<Msg> {
    app.hidden = true;
    let save = if app.cfg_loaded {
        let mut cfg = app.cfg.clone();
        J::set(&mut cfg, "App.WindowWidth", json!(app.win_size.0.round() as i64));
        J::set(&mut cfg, "App.WindowHeight", json!(app.win_size.1.round() as i64));
        app.cfg = cfg.clone();
        app.cfg_dirty = false;
        Some(cfg)
    } else {
        None
    };
    crate::host::hide_main_window();
    if let Some(cfg) = save {
        let state = app.rpc.clone();
        return spawn(async move {
            let _ = rpc::call(&state, "ConfigCtrl.SetConfig", json!({ "configJson": cfg }));
            Msg::Noop
        });
    }
    Task::none()
}

pub fn update(app: &mut App, msg: Msg) -> Task<Msg> {
    match msg {
        Msg::AnimTick => {
            // 以真实帧间隔推进所有动画；空闲后首帧（或定时器严重迟到）按 16ms 处理，避免跳帧
            let now = Instant::now();
            let raw = now.saturating_duration_since(app.anim_prev).as_secs_f32();
            app.anim_prev = now;
            let dt = if !raw.is_finite() || raw <= 0.0 || raw > 0.05 { 0.016 } else { raw.min(0.032) };
            app.step_anim(dt);
        }
        Msg::Boot(b) => {
            let b = *b;
            app.boot_retrying = false;
            let err = match b.cfg_err {
                Some(e) => Some(e),
                None if !b.cfg.is_object() => Some("配置数据为空或格式无效".to_string()),
                None => None,
            };
            match err {
                Some(e) => {
                    // 读取配置失败：绝不能用空/无效配置覆盖 app.cfg，也不置 cfg_loaded，
                    // 否则后续任意设置改动（Msg::Cfg）都会把残缺配置写回磁盘。
                    // 保留原有 cfg（若此前已加载）；首次加载失败时保持加载页并在 Tick 中每 2 秒自动重试。
                    if app.cfg_loaded {
                        app.toast(format!("读取配置失败，已保留当前配置: {e}"), true);
                    } else {
                        app.boot_failed = true;
                        app.toast(format!("读取配置失败，正在自动重试: {e}"), true);
                    }
                }
                None => {
                    let was_failed = app.boot_failed;
                    let first_load = !app.cfg_loaded;
                    app.cfg = b.cfg;
                    app.cfg_loaded = true;
                    app.boot_failed = false;
                    if first_load {
                        // 从加载页进入主界面：复用页面切换过渡（淡入 + 上移），衔接更自然
                        app.trans_t = 0.0;
                        app.anim_prev = Instant::now();
                    }
                    app.theme_mode = J::s(&app.cfg, "App.Theme");
                    app.dark = app.pal_dark();
                    app.sync_ui_scale();
                    app.load_cpu_draft();
                    app.load_fc_draft();
                    app.fan_rpm = J::iv(&app.cfg, "Fan.ManualFanSpeed");
                    app.bat_low = J::iv(&app.cfg, "Battery.Low");
                    app.bat_high = J::iv(&app.cfg, "Battery.High");
                    app.init_gpu_drafts();
                    if was_failed {
                        app.toast("配置已重新载入", false);
                    }
                }
            }
            for (k, v) in b.extras {
                app.store_extra(k, v);
            }
            app.apply_fetch(b.tick);
            crate::host::trace(&format!("Boot applied cfg_loaded={} hidden={}", app.cfg_loaded, app.hidden));
        }
        Msg::TrendWin(m) => {
            app.trend_win = m.clamp(1, 30);
            app.trend_hover = None;
        }
        Msg::TrendToggle(i) => {
            if i < 3 {
                app.trend_show[i] = !app.trend_show[i];
            }
        }
        Msg::TrendHover(i) => {
            app.trend_hover = i;
        }
        Msg::TrendExport => {
            let t = &app.trend;
            let mut csv = String::from("时间,CPU温度(℃),GPU温度(℃),CPU风扇(RPM),GPU风扇(RPM),CPU功耗(W),GPU功耗(W)\n");
            for i in 0..t.cpu_temp.len() {
                csv.push_str(&format!(
                    "{},{:.0},{:.0},{:.0},{:.0},{:.1},{:.1}\n",
                    t.stamps.get(i).map(String::as_str).unwrap_or(""),
                    t.cpu_temp.get(i).copied().unwrap_or(0.0),
                    t.gpu_temp.get(i).copied().unwrap_or(0.0),
                    t.cpu_fan.get(i).copied().unwrap_or(0.0),
                    t.gpu_fan.get(i).copied().unwrap_or(0.0),
                    t.cpu_power.get(i).copied().unwrap_or(0.0),
                    t.gpu_power.get(i).copied().unwrap_or(0.0),
                ));
            }
            let state = app.rpc.clone();
            return spawn(async move {
                match rpc::call_msg(&state, "Maintenance.ExportCsv", json!({ "fileName": "runtime-trend", "content": csv })) {
                    Ok((m, _)) => Msg::Done { ok: true, msg: m },
                    Err(e) => Msg::Done { ok: false, msg: e },
                }
            });
        }
        Msg::BatHistExport => {
            // 懒生成：只在点击导出时拼 CSV（原先在传感器页每帧 view 都拼一次）
            let items = app
                .bat_hist
                .get("Items")
                .and_then(Value::as_array)
                .map(|a| a.to_vec())
                .unwrap_or_default();
            if items.is_empty() {
                app.toast("暂无可导出的电池历史", true);
                return Task::none();
            }
            let mut csv = String::from("Time,Soc,OnAc,PowerW,CurrentA,VoltageV,HealthPercent,FullMWh,DesignedMWh,CycleCount\n");
            for x in &items {
                csv.push_str(&format!(
                    "{},{},{},{:.2},{:.2},{:.2},{},{},{},{}\n",
                    J::s(x, "Time"),
                    J::iv(x, "Soc"),
                    if J::b(x, "OnAc") { 1 } else { 0 },
                    J::f(x, "PowerW"),
                    J::f(x, "CurrentA"),
                    J::f(x, "VoltageV"),
                    x.get("HealthPercent").and_then(Value::as_i64).unwrap_or(-1),
                    x.get("FullMWh").and_then(Value::as_i64).unwrap_or(0),
                    x.get("DesignedMWh").and_then(Value::as_i64).unwrap_or(0),
                    x.get("CycleCount").and_then(Value::as_i64).unwrap_or(-1),
                ));
            }
            let state = app.rpc.clone();
            return spawn(async move {
                match rpc::call_msg(
                    &state,
                    "Maintenance.ExportCsv",
                    json!({ "fileName": "battery-history", "content": csv }),
                ) {
                    Ok((m, _)) => Msg::Done { ok: true, msg: m },
                    Err(e) => Msg::Done { ok: false, msg: e },
                }
            });
        }
        Msg::Noop => {}
        Msg::HiddenProbe => {
            // 托盘/第二实例的显示请求优先处理：主线程此时已空闲，可在本线程安全 ShowWindow
            if crate::host::apply_pending_show() {
                app.hidden = false;
            } else if app.hidden && crate::host::main_window_visible() {
                app.hidden = false;
            }
        }
        Msg::Tick => {
            if app.hidden {
                return Task::none();
            }
            // 窗口真实状态校准（主线程）：挂起的显示请求在此强制恢复并校验；
            // 若窗口实际已被外部隐藏/最小化，立即转为托盘态，由 HiddenProbe 接管显示请求，避免状态与窗口脱节。
            if crate::host::apply_pending_show() {
                app.hidden = false;
            }
            if !crate::host::main_window_visible() {
                crate::host::trace("tick: window not shown -> hidden mode");
                app.hidden = true;
                return Task::none();
            }
            app.tick_n = app.tick_n.wrapping_add(1);
            if app.toast.is_some() && !app.toast_out {
                if app.toast_ttl <= 1 {
                    // 到期：先播退场动画（上移淡出），播完由 AnimTick 移除，避免生硬消失
                    app.toast_out = true;
                    app.toast_out_t = 0.0;
                    app.toast_ttl = 0;
                    app.anim_prev = Instant::now();
                } else {
                    app.toast_ttl -= 1;
                }
            }
            // 配置尚未成功加载（首启读取失败）：每 2 秒自动重试一次，成功后进入正常界面
            if !app.cfg_loaded {
                if !app.boot_retrying && app.tick_n % 2 == 0 {
                    app.boot_retrying = true;
                    return initial_task(app);
                }
                return Task::none();
            }
            // GPU 超频验证：到达验证时刻后回读驱动生效偏移，由 GpuVerifyResult 决定通过或自动回滚
            if let Some((due, applied)) = app.gpu_verify {
                if Instant::now() >= due {
                    app.gpu_verify = None;
                    let state = app.rpc.clone();
                    return spawn(async move {
                        let res = rpc::call_no_params(&state, "NvidiaGpu.GetGpuCurveStatus")
                            .ok()
                            .map(|d| (J::iv(&d, "CoreOffsetMhz"), J::iv(&d, "MemoryOffsetMhz")));
                        Msg::GpuVerifyResult(res, applied)
                    });
                }
            }
            let save = if app.cfg_dirty && app.cfg_loaded {
                app.cfg_dirty = false;
                Some(app.cfg.clone())
            } else {
                None
            };
            let state = app.rpc.clone();
            let page = app.page;
            let tick = app.tick_n;
            let installing = app.installing;
            return spawn(async move {
                let t = fetch_tick(&state, page, tick, save, installing);
                Msg::Fetched(Box::new(t))
            });
        }
        Msg::Fetched(t) => {
            app.apply_fetch(*t);
            if app.installing {
                let st = J::s(&app.update_progress, "State");
                if st != "idle" && !st.is_empty() {
                    app.install_seen_active = true;
                }
                let finished = matches!(st.as_str(), "launching" | "done" | "error")
                    || (st == "idle" && app.install_seen_active);
                if finished {
                    app.installing = false;
                    app.install_seen_active = false;
                    if st == "error" {
                        let m = J::s(&app.update_progress, "Message");
                        app.toast(
                            if m.is_empty() { "更新安装失败".to_string() } else { format!("更新安装失败: {m}") },
                            true,
                        );
                    }
                }
            }
        }
        Msg::Data(k, v) => app.store_extra(k, v),
        Msg::DataList(list) => {
            for (k, v) in list {
                app.store_extra(k, v);
            }
        }
        Msg::Done { ok, msg } => {
            // 带 \u{1} 前缀的是结构化反馈
            if let Some(rest) = msg.strip_prefix('\u{1}') {
                let mut parts = rest.splitn(2, '\u{1}');
                let tag = parts.next().unwrap_or("");
                let payload = parts.next().unwrap_or("");
                match tag {
                    "backups" => {
                        if let Ok(v) = serde_json::from_str::<Value>(payload) {
                            app.backups = v.as_array().cloned().unwrap_or_default();
                        }
                    }
                    "diag" => {
                        let mut it = payload.splitn(2, '\u{1}');
                        let toast_msg = it.next().unwrap_or("").to_string();
                        let data = it.next().unwrap_or("");
                        if let Ok(v) = serde_json::from_str::<Value>(data) {
                            app.store_extra(ExtraKind::Diag, v);
                        }
                        app.toast(toast_msg, false);
                    }
                    "ecscan" => {
                        let mut it = payload.splitn(2, '\u{1}');
                        let toast_msg = it.next().unwrap_or("").to_string();
                        let data = it.next().unwrap_or("");
                        if let Ok(v) = serde_json::from_str::<Value>(data) {
                            app.ec_scan = v;
                        }
                        app.toast(toast_msg, false);
                    }
                    "update" => {
                        let mut it = payload.splitn(2, '\u{1}');
                        let toast_msg = it.next().unwrap_or("").to_string();
                        let data = it.next().unwrap_or("");
                        if let Ok(v) = serde_json::from_str::<Value>(data) {
                            app.store_extra(ExtraKind::UpdateInfo, v);
                        }
                        app.toast(toast_msg, false);
                    }
                    "progress" => {
                        if let Ok(v) = serde_json::from_str::<Value>(payload) {
                            app.store_extra(ExtraKind::UpdateProgress, v);
                        }
                    }
                    // THRM 开关：RPC 失败回滚乐观更新（只回滚该开关涉及的两个键，保留用户其它改动）
                    "thrmfail" => {
                        if let Some((en, auto)) = app.thrm_rollback.take() {
                            J::set(&mut app.cfg, "Fan.ThrmLink.Enabled", json!(en));
                            J::set(&mut app.cfg, "Fan.ThrmLink.AutoEnable", json!(auto));
                        }
                        app.toast(format!("THRM 联动切换失败，已恢复原设置: {payload}"), true);
                    }
                    // 服务已切换但配置落盘失败：保留新值并标脏，交给 Tick 自动重试保存
                    "thrmsavefail" => {
                        app.thrm_rollback = None;
                        if app.cfg_loaded {
                            app.cfg_dirty = true;
                        }
                        app.toast(format!("THRM 联动已切换，但保存配置失败: {payload}（将自动重试）"), true);
                    }
                    "thrmok" => {
                        app.thrm_rollback = None;
                        app.toast(payload.to_string(), false);
                    }
                    _ => {}
                }
                return Task::none();
            }
            if !ok {
                if app.installing {
                    app.installing = false;
                    app.install_seen_active = false;
                    app.update_progress = Value::Null;
                }
                // 部分带前缀的错误信息也做展示
                if msg.contains("取消") {
                    return Task::none();
                }
                // 配置落盘失败（场景应用、CPU/GPU/风扇等保存失败）：app.cfg 里已是新值，
                // 恢复 dirty 让下个 Tick 自动重试保存，避免改动静默丢失
                if app.cfg_loaded && msg.contains("保存") && msg.contains("失败") {
                    app.cfg_dirty = true;
                }
            }
            let need_backups = ok
                && (msg.contains("已备份") || msg.contains("已恢复备份") || msg.contains("已导入配置") || msg.contains("已删除"));
            // 高级超频应用成功 → 启动 45 秒后校验（以实际下发值为准）；失败则取消
            if let Some(applied) = app.gpu_apply_pending.take() {
                if ok && msg.contains("高级超频已应用") {
                    app.gpu_verify = Some((Instant::now() + std::time::Duration::from_secs(45), applied));
                }
            }
            let mut err_flag = !ok;
            let rollback_reason = app.gpu_rollback_reason.take();
            let msg = match (msg, rollback_reason) {
                (m, Some(r)) if m == "高级超频已重置为默认" => {
                    err_flag = true;
                    r
                }
                (m, _) => m,
            };
            app.toast(msg, err_flag);
            if need_backups {
                let state = app.rpc.clone();
                let page = app.page;
                let installing = app.installing;
                return spawn(async move {
                    let mut list = Vec::new();
                    if let Ok(v) = rpc::call_no_params(&state, "Maintenance.ListBackups") {
                        list.push((ExtraKind::Backups, v));
                    }
                    // 读取失败时不把空配置当作有效配置回灌（交由 Msg::Boot 保留旧配置并提示）
                    let (cfg, cfg_err) = match rpc::call_no_params(&state, "ConfigCtrl.GetConfig") {
                        Ok(v) if v.is_object() => (v, None),
                        Ok(_) => (Value::Null, Some("配置数据为空或格式无效".to_string())),
                        Err(e) => (Value::Null, Some(e)),
                    };
                    let mut tick = fetch_tick(&state, page, 1, None, installing);
                    tick.extras.extend(list);
                    Msg::Boot(Box::new(BootData { cfg, extras: Vec::new(), tick, cfg_err }))
                });
            }
        }
        Msg::WindowId(id) => {
            app.win_id = id;
            crate::host::trace("window id received");
            if crate::host::apply_pending_show() {
                app.hidden = false;
            }
        }
        Msg::Key(ev) => {
            if let iced::keyboard::Event::KeyPressed { key, modifiers, .. } = ev {
                if modifiers.control() {
                    // 风扇曲线页：Ctrl+Z 撤销 / Ctrl+Y 或 Ctrl+Shift+Z 重做 / Ctrl+C 复制节点 / Ctrl+V 粘贴
                    if app.modal.is_none() && app.page == Page::FanCurve {
                        if let iced::keyboard::Key::Character(c) = &key {
                            match c.to_ascii_lowercase().as_str() {
                                "z" => {
                                    return update(app, if modifiers.shift() { Msg::FcRedo } else { Msg::FcUndo });
                                }
                                "y" => return update(app, Msg::FcRedo),
                                "c" => return update(app, Msg::FcCopy),
                                "v" => return update(app, Msg::FcPaste),
                                _ => {}
                            }
                        }
                    }
                    if app.modal.is_none() {
                        let target = match key {
                            iced::keyboard::Key::Character(c) => match c.as_str() {
                                "1" => Some(Page::ALL[0]),
                                "2" => Some(Page::ALL[1]),
                                "3" => Some(Page::ALL[2]),
                                "4" => Some(Page::ALL[3]),
                                "5" => Some(Page::ALL[4]),
                                "6" => Some(Page::ALL[5]),
                                "7" => Some(Page::ALL[6]),
                                "8" => Some(Page::ALL[7]),
                                "9" => Some(Page::ALL[8]),
                                "0" | "," => Some(Page::Settings),
                                _ => None,
                            },
                            _ => None,
                        };
                        if let Some(p) = target {
                            if p != app.page {
                                return update(app, Msg::Select(p));
                            }
                        }
                    }
                } else if matches!(key, iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape)) {
                    if app.modal.is_some() {
                        return update(app, Msg::ModalClose);
                    }
                }
            }
        }
        Msg::WindowEvent(ev) => match ev {
            window::Event::Resized(size) => {
                app.win_size = (size.width, size.height);
            }
            window::Event::Focused => {
                app.hidden = false;
            }
            window::Event::CloseRequested => {
                return hide_and_save(app);
            }
            _ => {}
        },
        Msg::Select(p) => {
            if p != app.page {
                app.trans_t = 0.0;
                app.anim_prev = Instant::now();
            }
            app.page = p;
            save_ui_state(app.page, app.collapsed, &app.hidden_nav);
            let state = app.rpc.clone();
            let initial = !app.loaded_pages.contains(&p);
            if initial && !matches!(p, Page::Home) {
                app.loaded_pages.push(p);
            }
            if initial {
                return spawn(async move {
                    let extras = fetch_page_initial(&state, p);
                    Msg::DataList(extras)
                });
            }
            return Task::none();
        }
        Msg::CollapseSidebar => {
            app.collapsed = !app.collapsed;
            // 只改目标，sidebar_t 由 AnimTick 平滑推进（展开 0→1 / 收起 1→0）
            app.sidebar_goal = if app.collapsed { 0.0 } else { 1.0 };
            app.anim_prev = Instant::now();
            save_ui_state(app.page, app.collapsed, &app.hidden_nav);
        }
        Msg::ToggleNav(num, visible) => {
            let set: std::collections::BTreeSet<u32> = app.hidden_nav.iter().copied().collect();
            let mut set = set;
            if visible {
                set.remove(&num);
            } else {
                set.insert(num);
            }
            app.hidden_nav = set.into_iter().collect();
            if !visible && app.page.num() == num {
                app.page = Page::Home;
            }
            save_ui_state(app.page, app.collapsed, &app.hidden_nav);
        }
        Msg::DragWindow => {
            if let Some(id) = app.win_id {
                return window::drag(id);
            }
        }
        Msg::Minimize => {
            // 用户主动最小化：丢弃尚未消费的显示请求，避免下次 Tick 把它立刻拉回来
            crate::host::clear_pending_show();
            if let Some(id) = app.win_id {
                return window::minimize(id, true);
            }
        }
        Msg::ToggleMaximize => {
            if let Some(id) = app.win_id {
                return window::toggle_maximize(id);
            }
        }
        Msg::Close => {
            // 与原版一致：关闭按钮隐藏到托盘，后台 OSD/风扇/预警等继续运行；退出走托盘菜单
            return hide_and_save(app);
        }
        Msg::RefreshAll => {
            app.toast("已刷新", false);
            return app_reload_task(app);
        }
        Msg::SceneApply(name) => {
            let mut cfg = app.cfg.clone();
            let scenes = J::arr(&cfg, "Scenes.Scenes").to_vec();
            if let Some(sc) = scenes.iter().find(|x| x.get("Name").and_then(Value::as_str) == Some(name.as_str())) {
                J::set(&mut cfg, "Scenes.ActiveScene", json!(name));
                let cpu_id = J::s(sc, "CpuProfileId");
                if J::arr(&cfg, "Cpu.Profiles").iter().any(|x| x.get("Id").and_then(Value::as_str) == Some(cpu_id.as_str())) {
                    J::set(&mut cfg, "Cpu.CpuProfile", json!(cpu_id));
                }
                let fan_name = J::s(sc, "FanProfile");
                if !fan_name.is_empty()
                    && J::arr(&cfg, "Fan.Profiles").iter().any(|x| x.get("Name").and_then(Value::as_str) == Some(fan_name.as_str()))
                {
                    J::set(&mut cfg, "Fan.ActiveProfile", json!(fan_name));
                }
                J::set(&mut cfg, "Gpu.GpuClockMax", json!(J::iv(sc, "GpuClockMax").max(0)));
                J::set(&mut cfg, "Gpu.MemoryClockMax", json!(J::iv(sc, "MemoryClockMax").max(0)));
                app.cfg = cfg.clone();
                app.cfg_dirty = false;
                app.load_cpu_draft();
                app.load_fc_draft();
                app.init_gpu_drafts();
                let state = app.rpc.clone();
                return act_task(state, Act::SceneApply { cfg, name });
            }
            app.toast("找不到该场景", true);
        }
        Msg::Cfg(path, val) => {
            // 配置未成功加载（或内容无效）时拒绝写入：否则会在空 Value 上长出残缺配置并被后续保存写回磁盘
            if !app.cfg_loaded || !app.cfg.is_object() {
                app.toast("配置尚未加载完成，暂时无法修改设置", true);
                return Task::none();
            }
            // 场景钩子命令：单行、限长 500 字符，防止超长/换行破坏 cmd 与配置
            let val = if path.ends_with("OnActivateCommand") {
                match val {
                    Value::String(s) => Value::String(
                        s.chars()
                            .map(|c| if c == '\r' || c == '\n' || c == '\t' { ' ' } else { c })
                            .take(500)
                            .collect(),
                    ),
                    other => other,
                }
            } else {
                val
            };
            let mut cfg = app.cfg.clone();
            J::set(&mut cfg, &path, val);
            app.cfg = cfg;
            app.cfg_dirty = true;
            if path == "App.Theme" {
                app.theme_mode = J::s(&app.cfg, "App.Theme");
                app.dark = app.pal_dark();
            }
            if path == "App.UiScale" {
                app.sync_ui_scale();
            }
        }
        Msg::SmuBoot(key, on) => {
            let mut list: Vec<String> = J::arr(&app.cfg, "Smu.BootApplyItems")
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect();
            if on {
                if !list.iter().any(|x| x == key) {
                    list.push(key.to_string());
                }
            } else {
                list.retain(|x| x != key);
            }
            let arr = Value::Array(list.into_iter().map(Value::String).collect());
            J::set(&mut app.cfg, "Smu.BootApplyItems", arr);
            app.cfg_dirty = true;
        }
        Msg::AutoStart(on) => {
            app.autostart = on;
            let state = app.rpc.clone();
            return act_task(state, Act::AutoStart(on));
        }
        Msg::UpdateInstall(mirror) => {
            app.installing = true;
            app.install_seen_active = false;
            app.update_progress = json!({ "State": "downloading", "Downloaded": 0, "Total": 0, "Percent": 0.0 });
            let state = app.rpc.clone();
            return act_task(state, Act::UpdateInstall(mirror));
        }
        Msg::ThrmToggle(on) => {
            if !app.cfg_loaded || !app.cfg.is_object() {
                app.toast("配置尚未加载完成，无法切换 THRM 联动", true);
                return Task::none();
            }
            // 记录乐观更新前的开关值，RPC 失败时由 Msg::Done("thrmfail") 回滚
            app.thrm_rollback = Some((
                J::b(&app.cfg, "Fan.ThrmLink.Enabled"),
                J::b(&app.cfg, "Fan.ThrmLink.AutoEnable"),
            ));
            let mut cfg = app.cfg.clone();
            J::set(&mut cfg, "Fan.ThrmLink.Enabled", json!(on));
            if !on {
                J::set(&mut cfg, "Fan.ThrmLink.AutoEnable", json!(false));
            }
            app.cfg = cfg.clone();
            app.cfg_dirty = false;
            let state = app.rpc.clone();
            return act_task(state, Act::ThrmSetEnabled { cfg, enabled: on });
        }
        Msg::SmuCoDraft(i, v) => {
            if i < app.smu_co.len() {
                app.smu_co[i] = v.clamp(-100, 100);
            }
        }
        Msg::SmuOcDraft(i, v) => {
            if i < app.smu_oc.len() {
                app.smu_oc[i] = v.clamp(0, 1000);
            }
        }
        Msg::SmuCoApply(i) => {
            let v = app.smu_co.get(i).copied().unwrap_or(0);
            let mut arr = J::arr(&app.cfg, "Smu.CurveOptimizerPerCore")
                .iter()
                .map(|x| x.as_i64().unwrap_or(0) as i32)
                .collect::<Vec<_>>();
            arr.resize(16.max(i + 1), 0);
            if i < arr.len() {
                arr[i] = v;
            }
            let arr_v = Value::Array(arr.into_iter().map(|x| json!(x)).collect());
            J::set(&mut app.cfg, "Smu.CurveOptimizerPerCore", arr_v);
            app.cfg_dirty = true;
            let state = app.rpc.clone();
            return act_task(
                state,
                Act::Call {
                    method: "RyzenSmu.SetCurveOptimizerPerCore",
                    params: json!({ "coreIdx": i, "value": v }),
                },
            );
        }
        Msg::SmuCoreAdjust(d) => {
            let n = (app.phys_cores + d).clamp(1, 64);
            app.phys_cores = n;
            let n = n as usize;
            app.smu_co.resize(n, 0);
            app.smu_oc.resize(n, 0);
        }
        Msg::CpuSelect(id) => {
            J::set(&mut app.cfg, "Cpu.CpuProfile", json!(id));
            app.cfg_dirty = true;
            app.load_cpu_draft();
        }
        Msg::CpuProfileDel(i) => {
            let arr = J::arr(&app.cfg, "Cpu.Profiles");
            let Some(p) = arr.get(i) else { return Task::none() };
            let id = p.get("Id").and_then(Value::as_str).unwrap_or("").to_string();
            if matches!(id.as_str(), "default" | "performance" | "saving") {
                app.toast("内置配置不可删除", true);
                return Task::none();
            }
            if arr.len() <= 1 {
                app.toast("至少保留一个配置", true);
                return Task::none();
            }
            if let Some(list) = app.cfg.get_mut("Cpu").and_then(|c| c.get_mut("Profiles")).and_then(|p| p.as_array_mut()) {
                if i < list.len() {
                    list.remove(i);
                }
            }
            let cur = J::s(&app.cfg, "Cpu.CpuProfile");
            if cur == id {
                let first = J::s(&app.cfg, "Cpu.Profiles.0.Id");
                J::set(&mut app.cfg, "Cpu.CpuProfile", json!(first));
            }
            app.load_cpu_draft();
            app.cfg_dirty = true;
            app.toast("已删除配置", false);
        }
        Msg::SceneDel(i) => {
            let arr = J::arr(&app.cfg, "Scenes.Scenes");
            if arr.len() <= 1 {
                app.toast("至少保留一个场景", true);
                return Task::none();
            }
            let name = arr.get(i).and_then(|x| x.get("Name")).and_then(Value::as_str).unwrap_or("").to_string();
            if let Some(list) = app.cfg.get_mut("Scenes").and_then(|c| c.get_mut("Scenes")).and_then(|p| p.as_array_mut()) {
                if i < list.len() {
                    list.remove(i);
                }
            }
            if J::s(&app.cfg, "Scenes.ActiveScene") == name {
                J::set(&mut app.cfg, "Scenes.ActiveScene", json!(""));
            }
            app.cfg_dirty = true;
            app.toast("已删除场景", false);
        }
        Msg::FcProfileDel(name) => {
            let arr = J::arr(&app.cfg, "Fan.Profiles");
            if arr.len() <= 1 {
                app.toast("至少保留一个风扇方案", true);
                return Task::none();
            }
            if let Some(list) = app.cfg.get_mut("Fan").and_then(|c| c.get_mut("Profiles")).and_then(|p| p.as_array_mut()) {
                if let Some(pos) = list.iter().position(|p| p.get("Name").and_then(Value::as_str) == Some(name.as_str())) {
                    list.remove(pos);
                }
            }
            if J::s(&app.cfg, "Fan.ActiveProfile") == name {
                let first = J::s(&app.cfg, "Fan.Profiles.0.Name");
                J::set(&mut app.cfg, "Fan.ActiveProfile", json!(&first));
            }
            app.load_fc_draft();
            app.fc_dirty = false;
            app.cfg_dirty = true;
            let state = app.rpc.clone();
            let cfg = app.cfg.clone();
            app.cfg_dirty = false;
            return act_task(state, Act::SaveCfg(cfg));
        }
        Msg::FcProfileNew => {
            app.modal = Some(Modal::Text(TextPurpose::FcNew));
            app.modal_t = 0.0;
            app.anim_prev = Instant::now();
            app.input = next_fc_name(&app.cfg);
        }
        Msg::FcProfileRename => {
            app.modal = Some(Modal::Text(TextPurpose::FcRename(app.fc_profile.clone())));
            app.modal_t = 0.0;
            app.anim_prev = Instant::now();
            app.input = app.fc_profile.clone();
        }
        Msg::FanCurveSaveProfile => {
            app.modal = None;
            app.modal_t = 0.0;
        }
        Msg::CpuField(which, v) => {
            match which {
                0 => app.cpu_draft.pl1 = v.clamp(30, 255),
                1 => app.cpu_draft.pl2 = v.clamp(30, 255),
                2 => app.cpu_draft.tw = v.clamp(60, 105),
                _ => app.cpu_draft.maxfreq = v.clamp(1000, 5400),
            }
        }
        Msg::CpuTurbo(b) => app.cpu_draft.turbo = b,
        Msg::ApplyCpu(reset) => {
            let d = app.cpu_draft.clone();
            if !reset {
                if d.pl1 < 30 || d.pl1 > 255 || d.pl2 < 30 || d.pl2 > 255 {
                    app.toast("功耗限制需在 30~255 W 之间", true);
                    return Task::none();
                }
                if d.pl1 > d.pl2 {
                    app.toast("长时功耗 PL1 不能大于短时功耗 PL2", true);
                    return Task::none();
                }
            }
            let idx = app.active_profile_idx();
            let mut cfg = app.cfg.clone();
            let mut d2 = d.clone();
            if reset {
                // 出厂默认参数
                let base = match d.id.as_str() {
                    "default" => (45, 65, 90, 4400, true),
                    "performance" => (65, 90, 95, 4700, true),
                    "saving" => (30, 45, 85, 3800, true),
                    _ => (45, 55, 95, 4800, true),
                };
                d2.pl1 = base.0;
                d2.pl2 = base.1;
                d2.tw = base.2;
                d2.maxfreq = base.3;
                d2.turbo = base.4;
                app.cpu_draft = d2.clone();
            }
            J::set(&mut cfg, &format!("Cpu.Profiles.{idx}.CpuLongPower"), json!(d2.pl1));
            J::set(&mut cfg, &format!("Cpu.Profiles.{idx}.CpuShortPower"), json!(d2.pl2));
            J::set(&mut cfg, &format!("Cpu.Profiles.{idx}.CpuTempWall"), json!(d2.tw));
            J::set(&mut cfg, &format!("Cpu.Profiles.{idx}.CpuMaxFrequency"), json!(d2.maxfreq));
            J::set(&mut cfg, &format!("Cpu.Profiles.{idx}.CpuTurbo"), json!(d2.turbo));
            app.cfg = cfg.clone();
            app.cfg_dirty = false;
            let per_core = J::b(&cfg, "App.CpuCurveOptimizerPerCore");
            let co_all = J::iv(&cfg, "Smu.CurveOptimizerAll");
            let co_per: Vec<i32> = J::arr(&cfg, "Smu.CurveOptimizerPerCore")
                .iter()
                .map(|v| v.as_i64().unwrap_or(0) as i32)
                .collect();
            let state = app.rpc.clone();
            let act = Act::ApplyCpu {
                cfg,
                pl1: d2.pl1,
                pl2: d2.pl2,
                tw: d2.tw,
                maxfreq: d2.maxfreq,
                turbo: d2.turbo,
                per_core,
                co_all,
                co_per,
                reset,
            };
            return act_task(state, act);
        }
        Msg::CpuReload => return app_reload_task(app),
        Msg::GpuNormal(which, v) => {
            let rc = app.gpu_range_core;
            let rm = app.gpu_range_mem;
            let mut g = app.gpu_normal.clone();
            match which {
                0 => {
                    g.core_min = v.clamp(rc.0, rc.1);
                    if g.core_max < g.core_min {
                        g.core_max = g.core_min;
                    }
                }
                1 => {
                    g.core_max = v.clamp(rc.0, rc.1);
                    if g.core_min > g.core_max {
                        g.core_min = g.core_max;
                    }
                }
                2 => {
                    g.mem_min = v.clamp(rm.0, rm.1);
                    if g.mem_max < g.mem_min {
                        g.mem_max = g.mem_min;
                    }
                }
                _ => {
                    g.mem_max = v.clamp(rm.0, rm.1);
                    if g.mem_min > g.mem_max {
                        g.mem_min = g.mem_max;
                    }
                }
            }
            app.gpu_normal = g;
        }
        Msg::GpuAdv(which, v) => {
            let cmin = J::iv(&app.curve_status, "CoreOffsetMinMhz");
            let cmax = J::iv(&app.curve_status, "CoreOffsetMaxMhz");
            let (cmin, cmax) = if cmax > cmin { (cmin, cmax) } else { (-250, 250) };
            let mmin = J::iv(&app.curve_status, "MemoryOffsetMinMhz");
            let mmax = J::iv(&app.curve_status, "MemoryOffsetMaxMhz");
            let (mmin, mmax) = if mmax > mmin { (mmin, mmax) } else { (0, 1500) };
            if which == 0 {
                app.gpu_adv.core_off = v.clamp(cmin, cmax);
            } else {
                app.gpu_adv.mem_off = v.clamp(mmin, mmax);
            }
        }
        Msg::GpuPreset(core, mem) => {
            let cmin = J::iv(&app.curve_status, "CoreOffsetMinMhz");
            let cmax = J::iv(&app.curve_status, "CoreOffsetMaxMhz");
            let (cmin, cmax) = if cmax > cmin { (cmin, cmax) } else { (-250, 250) };
            let mmin = J::iv(&app.curve_status, "MemoryOffsetMinMhz");
            let mmax = J::iv(&app.curve_status, "MemoryOffsetMaxMhz");
            let (mmin, mmax) = if mmax > mmin { (mmin, mmax) } else { (0, 1500) };
            app.gpu_adv.core_off = core.clamp(cmin, cmax);
            app.gpu_adv.mem_off = mem.clamp(mmin, mmax);
        }
        Msg::GpuVerifyResult(res, want) => {
            if res == Some(want) {
                app.gpu_verified = Some(true);
            } else {
                // 验证失败：自动回滚到默认偏移，并保留失败原因覆盖 Done 的提示
                // （对比的是当时实际下发的 want，而不是可能已被用户继续拖动/点预设改过的草稿）
                app.gpu_verified = Some(false);
                app.gpu_rollback_reason = Some(match res {
                    Some((c, m)) => format!(
                        "GPU 超频验证失败：驱动实际偏移 {c}/{m} MHz，与应用的 {}/{} MHz 不一致，已自动回滚",
                        want.0, want.1
                    ),
                    None => format!(
                        "GPU 超频验证失败：无法读取驱动偏移状态，已自动回滚默认（原应用 {}/{} MHz）",
                        want.0, want.1
                    ),
                });
                return update(app, Msg::ResetGpuAdv);
            }
        }
        Msg::DiagCopy => {
            let mut txt = String::new();
            if let Some(rt) = app.diag.get("ReportText").and_then(Value::as_str) {
                if !rt.trim().is_empty() {
                    txt = rt.to_string();
                }
            }
            if txt.is_empty() {
                // 回退：用检查项拼一份精简报告
                if let Some(checks) = app.diag.get("Checks").and_then(Value::as_array) {
                    let mut out = format!("JiaoLong Control v{} 诊断报告\n", app.version);
                    for c in checks {
                        let ok = c.get("Ok").and_then(Value::as_bool).unwrap_or(true);
                        out.push_str(&format!(
                            "[{}] {}: {}\n",
                            if ok { "OK" } else { "!!" },
                            J::s(c, "Name"),
                            J::s(c, "Detail")
                        ));
                    }
                    let rp = J::s(&app.diag, "ReportPath");
                    if !rp.is_empty() {
                        out.push_str(&format!("报告文件: {rp}\n"));
                    }
                    txt = out;
                }
            }
            if txt.trim().is_empty() {
                app.toast("请先点「运行诊断」生成报告，再复制", true);
                return Task::none();
            }
            match crate::host::set_clipboard_text(&txt) {
                Ok(()) => app.toast(format!("诊断报告已复制到剪贴板（{} 字）", txt.chars().count()), false),
                Err(e) => app.toast(format!("复制到剪贴板失败: {e}"), true),
            }
        }
        Msg::GpuTab(b) => {
            app.gpu_tab_adv = b;
            if b {
                let state = app.rpc.clone();
                return fetch_curves_task(state);
            }
        }
        Msg::ApplyGpuNormal => {
            let g = app.gpu_normal.clone();
            let rc = app.gpu_range_core;
            let rm = app.gpu_range_mem;
            if g.core_min > g.core_max {
                app.toast("GPU 最高频率不能低于最低频率", true);
                return Task::none();
            }
            if g.mem_min > g.mem_max {
                app.toast("显存最高频率不能低于最低频率", true);
                return Task::none();
            }
            let core_max_cfg = if g.core_max >= rc.1 { 0 } else { g.core_max };
            let mem_max_cfg = if g.mem_max >= rm.1 { 0 } else { g.mem_max };
            let mut cfg = app.cfg.clone();
            J::set(&mut cfg, "Gpu.GpuClock", json!(g.core_min));
            J::set(&mut cfg, "Gpu.MemoryClock", json!(g.mem_min));
            J::set(&mut cfg, "Gpu.GpuClockMax", json!(core_max_cfg));
            J::set(&mut cfg, "Gpu.MemoryClockMax", json!(mem_max_cfg));
            app.cfg = cfg.clone();
            app.cfg_dirty = false;
            let state = app.rpc.clone();
            return act_task(
                state,
                Act::GpuApplyNormal {
                    cfg,
                    core_min: g.core_min,
                    core_max: g.core_max,
                    mem_min: g.mem_min,
                    mem_max: g.mem_max,
                },
            )
        }
        Msg::ResetGpuNormal => {
            let rc = app.gpu_range_core;
            let rm = app.gpu_range_mem;
            app.gpu_normal = GpuNormalDraft { core_min: rc.0, core_max: rc.1, mem_min: rm.0, mem_max: rm.1 };
            let mut cfg = app.cfg.clone();
            J::set(&mut cfg, "Gpu.GpuClock", json!(rc.0));
            J::set(&mut cfg, "Gpu.MemoryClock", json!(rm.0));
            J::set(&mut cfg, "Gpu.GpuClockMax", json!(0));
            J::set(&mut cfg, "Gpu.MemoryClockMax", json!(0));
            app.cfg = cfg.clone();
            app.cfg_dirty = false;
            let state = app.rpc.clone();
            return act_task(state, Act::GpuResetNormal { cfg, core_min: rc.0, mem_min: rm.0 });
        }
        Msg::ApplyGpuAdv => {
            let a = app.gpu_adv.clone();
            let mut cfg = app.cfg.clone();
            J::set(&mut cfg, "Gpu.CoreClockOffsetMhz", json!(a.core_off));
            J::set(&mut cfg, "Gpu.MemoryClockOffsetMhz", json!(a.mem_off));
            app.cfg = cfg.clone();
            app.cfg_dirty = false;
            // 应用结果回来后启动 45 秒验证（核对驱动是否仍保持该偏移）
            app.gpu_apply_pending = Some((a.core_off, a.mem_off));
            app.gpu_verify = None;
            app.gpu_verified = None;
            app.gpu_rollback_reason = None;
            let state = app.rpc.clone();
            let t = act_task(state.clone(), Act::GpuApplyAdv { cfg, core_off: a.core_off, mem_off: a.mem_off });
            return Task::batch([t, fetch_curves_task(state)]);
        }
        Msg::ResetGpuAdv => {
            app.gpu_adv = GpuAdvDraft::default();
            app.gpu_apply_pending = None;
            app.gpu_verify = None;
            // 用户手动重置时清掉旧验证徽标；验证失败触发的回滚保留「验证失败」徽标
            if app.gpu_rollback_reason.is_none() {
                app.gpu_verified = None;
            }
            let mut cfg = app.cfg.clone();
            J::set(&mut cfg, "Gpu.CoreClockOffsetMhz", json!(0));
            J::set(&mut cfg, "Gpu.MemoryClockOffsetMhz", json!(0));
            app.cfg = cfg.clone();
            app.cfg_dirty = false;
            let state = app.rpc.clone();
            let t = act_task(state.clone(), Act::GpuResetAdv { cfg });
            return Task::batch([t, fetch_curves_task(state)]);
        }
        Msg::FanRpm(v) => app.fan_rpm = v,
        Msg::FanApply => {
            let rpm = app.fan_rpm;
            if !(0..=25500).contains(&rpm) {
                app.toast("转速范围 0~25500 RPM", true);
                return Task::none();
            }
            let byte = (rpm / 100).clamp(0, 255);
            let mut cfg = app.cfg.clone();
            J::set(&mut cfg, "Fan.ManualFanSpeed", json!(rpm));
            app.cfg = cfg.clone();
            app.cfg_dirty = false;
            let state = app.rpc.clone();
            return act_task(state, Act::FanLock { byte, rpm, cfg });
        }
        Msg::FanApplyPreset(rpm) => {
            app.fan_rpm = rpm;
            let byte = (rpm / 100).clamp(0, 255);
            let mut cfg = app.cfg.clone();
            J::set(&mut cfg, "Fan.ManualFanSpeed", json!(rpm));
            app.cfg = cfg.clone();
            app.cfg_dirty = false;
            let state = app.rpc.clone();
            return act_task(state, Act::FanLock { byte, rpm, cfg });
        }
        Msg::FanRemove => {
            let state = app.rpc.clone();
            return act_task(state, Act::FanRemove);
        }
        Msg::FcWhich(w) => {
            app.fc_which = w;
            app.fc_clear_sel();
        }
        Msg::FcSelect(name) => {
            J::set(&mut app.cfg, "Fan.ActiveProfile", json!(name));
            app.cfg_dirty = true;
            app.load_fc_draft();
            app.fc_dirty = false;
        }
        Msg::FcMove { which, idx, temp, speed } => {
            // 以曲线编辑器构建时捕获的目标曲线为准，拖拽中切换 CPU/GPU 或合并开关也不会写错到另一条曲线
            let list = if which == CurveWhich::Cpu { &app.fc_cpu } else { &app.fc_gpu };
            let n = list.len();
            if idx < n {
                let lo = if idx == 0 { 30 } else { list[idx - 1].temp + 1 };
                let hi = if idx + 1 >= n { 110 } else { list[idx + 1].temp - 1 };
                let hi = hi.max(lo);
                let t = temp.clamp(lo.min(hi), hi);
                let s = speed.clamp(0, 6800);
                if list[idx].temp != t || list[idx].speed != s {
                    // 同一次连续拖动只压一次撤销点（800ms 内同一节点视为同一次拖动）
                    let now = Instant::now();
                    let fresh_drag = match app.fc_move_mark {
                        Some((at, w, i)) => {
                            w != which || i != idx || now.saturating_duration_since(at).as_millis() > 800
                        }
                        None => true,
                    };
                    if fresh_drag {
                        app.fc_push_undo();
                    }
                    app.fc_move_mark = Some((now, which, idx));
                    let list = if which == CurveWhich::Cpu { &mut app.fc_cpu } else { &mut app.fc_gpu };
                    list[idx].temp = t;
                    list[idx].speed = s;
                    app.fc_dirty = true;
                }
            }
            // 拖拽的是当前选中节点时，同步刷新参数栏数值
            if app.fc_sel == Some(idx)
                && (which == CurveWhich::Cpu) == app.fc_edit_cpu()
            {
                app.fc_refresh_drafts();
            }
        }
        Msg::FcInsert { which, temp, speed } => {
            let t = temp.clamp(30, 110);
            let s = speed.clamp(0, 6800);
            let len = if which == CurveWhich::Cpu { app.fc_cpu.len() } else { app.fc_gpu.len() };
            let dup = {
                let list = if which == CurveWhich::Cpu { &app.fc_cpu } else { &app.fc_gpu };
                list.iter().any(|p| p.temp == t)
            };
            if len >= 40 {
                app.toast("曲线点已达上限（40 个）", true);
            } else if dup {
                app.toast(format!("{t}°C 处已存在节点"), true);
            } else {
                let before = app.fc_snap();
                {
                    let list = if which == CurveWhich::Cpu { &mut app.fc_cpu } else { &mut app.fc_gpu };
                    list.push(CurvePt { temp: t, speed: s });
                    list.sort_by_key(|p| p.temp);
                }
                app.fc_push_snap(before);
                app.fc_dirty = true;
                app.fc_clear_sel();
            }
        }
        Msg::FcAdd => {
            let cpu_active = app.fc_editing_cpu();
            let len = if cpu_active { app.fc_cpu.len() } else { app.fc_gpu.len() };
            if len >= 40 {
                app.toast("曲线点已达上限（40 个）", true);
            } else {
                // 在最大温度间隙中插入中点（含两端边界 30 / 110）
                let best: Option<(i32, i32)> = {
                    let list = if cpu_active { &app.fc_cpu } else { &app.fc_gpu };
                    let mut best: Option<(i32, i32, i32)> = None; // (gap, temp, speed)
                    let mut prev_t = 30_i32;
                    let mut prev_s = list.first().map(|p| p.speed).unwrap_or(1500);
                    for p in list.iter() {
                        let t = p.temp.clamp(30, 110);
                        let gap = t - prev_t;
                        if gap >= 2 {
                            let nt = prev_t + gap / 2;
                            let ns = (prev_s + p.speed) / 2;
                            if best.map(|b| gap > b.0).unwrap_or(true) {
                                best = Some((gap, nt, ns));
                            }
                        }
                        prev_t = t;
                        prev_s = p.speed;
                    }
                    if 110 - prev_t >= 2 {
                        let gap = 110 - prev_t;
                        if best.map(|b| gap > b.0).unwrap_or(true) {
                            best = Some((gap, prev_t + gap / 2, prev_s));
                        }
                    }
                    best.map(|(_, nt, ns)| (nt, ns.clamp(0, 6800)))
                };
                if let Some((nt, ns)) = best {
                    let before = app.fc_snap();
                    {
                        let list = if cpu_active { &mut app.fc_cpu } else { &mut app.fc_gpu };
                        list.push(CurvePt { temp: nt, speed: ns });
                        list.sort_by_key(|p| p.temp);
                    }
                    app.fc_push_snap(before);
                    app.fc_dirty = true;
                    app.fc_clear_sel();
                } else {
                    app.toast("没有可插入的位置", true);
                }
            }
        }
        Msg::FcDel(idx) => {
            let cpu_active = app.fc_editing_cpu();
            let len = if cpu_active { app.fc_cpu.len() } else { app.fc_gpu.len() };
            if len > 2 && idx < len {
                let before = app.fc_snap();
                {
                    let list = if cpu_active { &mut app.fc_cpu } else { &mut app.fc_gpu };
                    list.remove(idx);
                }
                app.fc_push_snap(before);
                app.fc_dirty = true;
                app.fc_clear_sel();
            } else {
                app.toast("至少保留 2 个曲线点", true);
            }
        }
        Msg::FcSave => {
            let mut cpu = app.fc_cpu.clone();
            let mut gpu = app.fc_gpu.clone();
            cpu.sort_by_key(|p| p.temp);
            if J::b(&app.cfg, "Fan.FanCurveMerge") {
                // 曲线合并：保存时 CPU 曲线同步写入 GPU 曲线
                gpu = cpu.clone();
            }
            gpu.sort_by_key(|p| p.temp);
            let mut cfg = app.cfg.clone();
            let name = app.fc_profile.clone();
            if let Some(idx) = J::arr(&cfg, "Fan.Profiles")
                .iter()
                .position(|p| p.get("Name").and_then(Value::as_str) == Some(name.as_str()))
            {
                J::set(&mut cfg, &format!("Fan.Profiles.{idx}.CpuFanCurve"), curve_to_json(&cpu));
                J::set(&mut cfg, &format!("Fan.Profiles.{idx}.GpuFanCurve"), curve_to_json(&gpu));
            }
            J::set(&mut cfg, "Fan.CpuFanCurve", curve_to_json(&cpu));
            J::set(&mut cfg, "Fan.GpuFanCurve", curve_to_json(&gpu));
            app.cfg = cfg.clone();
            app.cfg_dirty = false;
            app.fc_dirty = false;
            app.fc_cpu = cpu;
            app.fc_gpu = gpu;
            let state = app.rpc.clone();
            return act_task(state, Act::SaveCfg(cfg));
        }
        Msg::FcReset => {
            let before = app.fc_snap();
            app.fc_cpu = DEFAULT_CPU_CURVE.iter().map(|&(t, s)| CurvePt { temp: t, speed: s }).collect();
            app.fc_gpu = DEFAULT_GPU_CURVE.iter().map(|&(t, s)| CurvePt { temp: t, speed: s }).collect();
            app.fc_push_snap(before);
            app.fc_dirty = true;
            app.fc_clear_sel();
        }
        Msg::FcNodeSel(idx) => {
            let n = if app.fc_edit_cpu() { app.fc_cpu.len() } else { app.fc_gpu.len() };
            app.fc_sel = idx.filter(|&i| i < n);
            app.fc_refresh_drafts();
        }
        Msg::FcParamDraft(is_temp, s) => {
            // 只保留数字，长度受限，避免输入超大数值
            let digits: String = s.chars().filter(|c| c.is_ascii_digit()).take(if is_temp { 3 } else { 4 }).collect();
            if is_temp {
                app.fc_t_draft = digits;
            } else {
                app.fc_s_draft = digits;
            }
        }
        Msg::FcParamApply => {
            let Some((idx, cur)) = app.fc_sel_point() else {
                app.toast("请先点击曲线上的节点选中", true);
                return Task::none();
            };
            let t = app.fc_t_draft.trim().parse::<i32>().unwrap_or(cur.temp);
            let s = app.fc_s_draft.trim().parse::<i32>().unwrap_or(cur.speed);
            let before = app.fc_snap();
            if let Some(p) = app.fc_set_point(idx, t, s) {
                if p.temp != cur.temp || p.speed != cur.speed {
                    app.fc_push_snap(before);
                }
                app.fc_refresh_drafts();
                if p.temp != t || p.speed != s {
                    app.toast(format!("已按范围/相邻节点限制调整为 {}°C · {} RPM", p.temp, p.speed), false);
                }
            } else {
                app.fc_clear_sel();
            }
        }
        Msg::FcParamStep(dt, ds) => {
            let Some((idx, cur)) = app.fc_sel_point() else {
                app.toast("请先点击曲线上的节点选中", true);
                return Task::none();
            };
            let before = app.fc_snap();
            if let Some(p) = app.fc_set_point(idx, cur.temp + dt, cur.speed + ds) {
                if p.temp != cur.temp || p.speed != cur.speed {
                    app.fc_push_snap(before);
                }
                app.fc_refresh_drafts();
            }
        }
        Msg::FcUndo => {
            if let Some(s) = app.fc_undo.pop() {
                app.fc_restore(s, true);
            }
        }
        Msg::FcRedo => {
            if let Some(s) = app.fc_redo.pop() {
                app.fc_restore(s, false);
            }
        }
        Msg::FcCopy => {
            if let Some((_, p)) = app.fc_sel_point() {
                app.fc_clip = Some(p);
                app.toast(format!("已复制节点 {}°C · {} RPM", p.temp, p.speed), false);
            } else {
                app.toast("先点击曲线上的节点选中，再复制", true);
            }
        }
        Msg::FcPaste => {
            let Some(p) = app.fc_clip else {
                app.toast("还没有复制过节点（选中节点后 Ctrl+C 或点「复制」）", true);
                return Task::none();
            };
            let cpu_active = app.fc_editing_cpu();
            let list_ref = if cpu_active { &app.fc_cpu } else { &app.fc_gpu };
            if list_ref.len() >= 40 {
                app.toast("曲线点已达上限（40 个）", true);
                return Task::none();
            }
            // 原温度被占用时向两侧找最近空位（30..=110）
            let mut target: Option<i32> = None;
            'find: for d in 0..=40 {
                for cand in [p.temp.saturating_add(d), p.temp.saturating_sub(d)] {
                    if (30..=110).contains(&cand) && !list_ref.iter().any(|x| x.temp == cand) {
                        target = Some(cand);
                        break 'find;
                    }
                }
            }
            let Some(t) = target else {
                app.toast("附近没有可粘贴的位置", true);
                return Task::none();
            };
            let s = p.speed.clamp(0, 6800);
            let before = app.fc_snap();
            {
                let list = if cpu_active { &mut app.fc_cpu } else { &mut app.fc_gpu };
                list.push(CurvePt { temp: t, speed: s });
                list.sort_by_key(|x| x.temp);
            }
            app.fc_push_snap(before);
            app.fc_dirty = true;
            let list = if cpu_active { &app.fc_cpu } else { &app.fc_gpu };
            app.fc_sel = list.iter().position(|x| x.temp == t && x.speed == s);
            app.fc_refresh_drafts();
            app.toast(format!("已粘贴节点 {}°C · {} RPM", t, s), false);
        }
        Msg::SaveCfgNow => {
            if !app.cfg_loaded {
                return Task::none();
            }
            app.cfg_dirty = false;
            let state = app.rpc.clone();
            let cfg = app.cfg.clone();
            return act_task(state, Act::SaveCfg(cfg));
        }
        Msg::BatEnableNow { low, high, allow_initial } => {
            if !app.cfg_loaded {
                return Task::none();
            }
            let mut cfg = app.cfg.clone();
            J::set(&mut cfg, "Battery.Low", json!(low));
            J::set(&mut cfg, "Battery.High", json!(high));
            app.cfg_dirty = false;
            let state = app.rpc.clone();
            return act_task(state, Act::BatEnable { cfg, low, high, allow_initial });
        }
        Msg::BatDraft(high, v) => {
            if high {
                app.bat_high = v.clamp(2, 100);
                if app.bat_low >= app.bat_high {
                    app.bat_low = (app.bat_high - 1).max(1);
                }
            } else {
                app.bat_low = v.clamp(1, 99);
                if app.bat_low >= app.bat_high {
                    app.bat_high = (app.bat_low + 1).min(100);
                }
            }
        }
        Msg::BatPreset(l, h) => {
            app.bat_low = l.clamp(1, 99);
            app.bat_high = h.clamp(2, 100).max(app.bat_low + 1);
        }
        Msg::BatPowerWin(v) => app.bat_power_win = v,
        Msg::KbChannel(ch, v) => {
            let v = v.clamp(0, 255);
            match ch {
                0 => app.kb_color.0 = v,
                1 => app.kb_color.1 = v,
                _ => app.kb_color.2 = v,
            }
        }
        Msg::KbPreset(r, g, b) => app.kb_color = (r.clamp(0, 255), g.clamp(0, 255), b.clamp(0, 255)),
        Msg::KbBright(v) => app.kb_bright = v.clamp(0, 3),
        Msg::KbApply => {
            let (r, g, b) = app.kb_color;
            let state = app.rpc.clone();
            return act_task(state, Act::KbApply { r: r as u8, g: g as u8, b: b as u8, bright: app.kb_bright });
        }
        Msg::KbReset => {
            app.kb_color = (138, 43, 226);
            app.kb_bright = 2;
            app.toast("已恢复默认背光设置", false);
        }
        Msg::KbGradient(on) => {
            app.kb_gradient = on;
            let state = app.rpc.clone();
            return act_task(state, Act::KbGradient(on));
        }
        Msg::Vol(v) => {
            app.volume = v;
            let state = app.rpc.clone();
            return act_task(state, Act::Call { method: "Osd.SetVolume", params: json!({ "percent": v }) });
        }
        Msg::VolRefresh => {
            let state = app.rpc.clone();
            return spawn(async move {
                let v = rpc::call_no_params(&state, "Osd.GetVolume").unwrap_or(Value::Null);
                Msg::Data(ExtraKind::Volume, v)
            });
        }
        Msg::OsdPreview(kind, value) => {
            let state = app.rpc.clone();
            return act_task(state, Act::Call { method: "Osd.ShowTest", params: json!({ "kind": kind, "value": value }) });
        }
        Msg::ModalOpen(m) => {
            if let Modal::Text(ref p) = m {
                app.input = match p {
                    TextPurpose::CpuNew => next_cpu_name(&app.cfg),
                    TextPurpose::CpuRename(i) => J::s(&app.cfg, &format!("Cpu.Profiles.{i}.Name")),
                    TextPurpose::FcNew => next_fc_name(&app.cfg),
                    TextPurpose::FcRename(n) => n.clone(),
                    TextPurpose::SceneNew => next_scene_name(&app.cfg),
                    TextPurpose::SceneRename(i) => J::s(&app.cfg, &format!("Scenes.Scenes.{i}.Name")),
                };
            }
            app.modal = Some(m);
            app.modal_t = 0.0;
            app.anim_prev = Instant::now();
            if matches!(app.modal, Some(Modal::Text(_))) {
                return iced::widget::operation::focus(iced::widget::Id::new(crate::ui::MODAL_INPUT_ID));
            }
        }
        Msg::ModalClose => {
            app.modal = None;
            app.modal_t = 0.0;
            app.input.clear();
        }
        Msg::Input(s) => app.input = s,
        Msg::ModalConfirm => {
            let Some(m) = app.modal.clone() else { return Task::none() };
            app.modal = None;
            app.modal_t = 0.0;
            match m {
                Modal::Text(p) => {
                    let name = app.input.trim().to_string();
                    app.input.clear();
                    if name.is_empty() {
                        app.toast("名称不能为空", true);
                        return Task::none();
                    }
                    if name.chars().count() > 20 {
                        app.toast("名称最多 20 个字符", true);
                        return Task::none();
                    }
                    match p {
                        TextPurpose::CpuNew => {
                            let dup = J::arr(&app.cfg, "Cpu.Profiles")
                                .iter()
                                .any(|x| x.get("Name").and_then(Value::as_str) == Some(name.as_str()));
                            if dup {
                                app.toast("配置名称已存在", true);
                                return Task::none();
                            }
                            let d = app.cpu_draft.clone();
                            let id = format!("custom-{}", app.tick_n * 1000 + J::arr(&app.cfg, "Cpu.Profiles").len() as u64);
                            let arr = app.cfg.get_mut("Cpu").and_then(|c| c.get_mut("Profiles")).and_then(|p| p.as_array_mut());
                            if let Some(arr) = arr {
                                arr.push(json!({
                                    "Id": id, "Name": name,
                                    "CpuLongPower": d.pl1, "CpuShortPower": d.pl2,
                                    "CpuTempWall": d.tw, "CpuMaxFrequency": d.maxfreq, "CpuTurbo": d.turbo,
                                }));
                                J::set(&mut app.cfg, "Cpu.CpuProfile", json!(id));
                                app.cfg_dirty = true;
                                app.load_cpu_draft();
                                let state = app.rpc.clone();
                                let cfg = app.cfg.clone();
                                app.cfg_dirty = false;
                                return act_task(state, Act::SaveCfg(cfg));
                            }
                        }
                        TextPurpose::CpuRename(i) => {
                            let dup = J::arr(&app.cfg, "Cpu.Profiles").iter().enumerate().any(|(j, x)| {
                                j != i && x.get("Name").and_then(Value::as_str) == Some(name.as_str())
                            });
                            if dup {
                                app.toast("配置名称已存在", true);
                                return Task::none();
                            }
                            J::set(&mut app.cfg, &format!("Cpu.Profiles.{i}.Name"), json!(name));
                            app.cfg_dirty = true;
                        }
                        TextPurpose::FcNew => {
                            let dup = J::arr(&app.cfg, "Fan.Profiles")
                                .iter()
                                .any(|x| x.get("Name").and_then(Value::as_str) == Some(name.as_str()));
                            if dup {
                                app.toast("方案名称已存在", true);
                                return Task::none();
                            }
                            let cpu = DEFAULT_CPU_CURVE.iter().map(|&(t, s)| json!({"temp": t, "speed": s})).collect::<Vec<_>>();
                            let gpu = DEFAULT_GPU_CURVE.iter().map(|&(t, s)| json!({"temp": t, "speed": s})).collect::<Vec<_>>();
                            if let Some(arr) = app.cfg.get_mut("Fan").and_then(|f| f.get_mut("Profiles")).and_then(|p| p.as_array_mut()) {
                                arr.push(json!({ "Name": name, "CpuFanCurve": cpu, "GpuFanCurve": gpu }));
                                J::set(&mut app.cfg, "Fan.ActiveProfile", json!(name));
                                app.cfg_dirty = true;
                                app.load_fc_draft();
                                let state = app.rpc.clone();
                                let cfg = app.cfg.clone();
                                app.cfg_dirty = false;
                                return act_task(state, Act::SaveCfg(cfg));
                            }
                        }
                        TextPurpose::FcRename(old) => {
                            let dup = J::arr(&app.cfg, "Fan.Profiles").iter().any(|x| {
                                let n = x.get("Name").and_then(Value::as_str).unwrap_or("");
                                n == name && n != old
                            });
                            if dup {
                                app.toast("方案名称已存在", true);
                                return Task::none();
                            }
                            let idx = J::arr(&app.cfg, "Fan.Profiles").iter().position(|p| {
                                p.get("Name").and_then(Value::as_str) == Some(old.as_str())
                            });
                            if let Some(i) = idx {
                                J::set(&mut app.cfg, &format!("Fan.Profiles.{i}.Name"), json!(name));
                                if J::s(&app.cfg, "Fan.ActiveProfile") == old {
                                    J::set(&mut app.cfg, "Fan.ActiveProfile", json!(name));
                                }
                                app.fc_profile = name;
                                app.cfg_dirty = true;
                                let state = app.rpc.clone();
                                let cfg = app.cfg.clone();
                                app.cfg_dirty = false;
                                return act_task(state, Act::SaveCfg(cfg));
                            }
                        }
                        TextPurpose::SceneNew => {
                            let dup = J::arr(&app.cfg, "Scenes.Scenes")
                                .iter()
                                .any(|x| x.get("Name").and_then(Value::as_str) == Some(name.as_str()));
                            if dup {
                                app.toast("场景名称已存在", true);
                                return Task::none();
                            }
                            let first_cpu = J::s(&app.cfg, "Cpu.Profiles.0.Id");
                            let first_cpu = if first_cpu.is_empty() { "default".to_string() } else { first_cpu };
                            if let Some(arr) = app.cfg.get_mut("Scenes").and_then(|s| s.get_mut("Scenes")).and_then(|p| p.as_array_mut()) {
                                arr.push(json!({
                                    "Name": name, "CpuProfileId": first_cpu,
                                    "GpuClockMax": 0, "MemoryClockMax": 0, "FanProfile": ""
                                }));
                                app.cfg_dirty = true;
                            }
                        }
                        TextPurpose::SceneRename(i) => {
                            let dup = J::arr(&app.cfg, "Scenes.Scenes").iter().enumerate().any(|(j, x)| {
                                j != i && x.get("Name").and_then(Value::as_str) == Some(name.as_str())
                            });
                            if dup {
                                app.toast("场景名称已存在", true);
                                return Task::none();
                            }
                            J::set(&mut app.cfg, &format!("Scenes.Scenes.{i}.Name"), json!(name));
                            app.cfg_dirty = true;
                        }
                    }
                }
                Modal::Confirm(kind) => match kind {
                    ConfirmKind::RestoreBackup => {
                        let name = app.backups.first().and_then(|b| b.get("Name")).and_then(Value::as_str).unwrap_or("").to_string();
                        if name.is_empty() {
                            app.toast("还没有可恢复的备份", true);
                            return Task::none();
                        }
                        let state = app.rpc.clone();
                        return act_task(state, Act::RestoreBackup(name));
                    }
                    ConfirmKind::ClearAlertHistory => {
                        let state = app.rpc.clone();
                        return act_task(state, Act::Call { method: "TempAlert.ClearHistory", params: json!({}) });
                    }
                    ConfirmKind::ResetAdaptive => {
                        let state = app.rpc.clone();
                        return act_task(state, Act::Call { method: "AutoFan.ResetAdaptive", params: json!({}) });
                    }
                    ConfirmKind::Uninstall => {
                        match crate::host::launch_uninstaller() {
                            Ok(()) => {
                                // 卸载器已独立启动：退出流程（含 AutoFan join/硬件写）放后台线程，避免 UI 线程阻塞被判未响应
                                std::thread::spawn(|| crate::host::exit_app());
                            }
                            Err(e) => app.toast(e, true),
                        }
                        return Task::none();
                    }
                },
            }
        }
        Msg::CancelFullOnceConfirm => {
            let allow = J::b(&app.cfg, "Battery.AllowInitialDischarge");
            let state = app.rpc.clone();
            return act_task(state, Act::BatCancelOnce(allow));
        }
        Msg::Act(act) => {
            // 性能模式切换：先乐观更新选中态，避免等待下一次轮询才生效
            if let Act::Call { method, params } = &act {
                if *method == "PerformanceMode.Set" {
                    if let Some(m) = params.get("mode").and_then(Value::as_i64) {
                        app.perf_mode = m as i32;
                        crate::osdwin::notify_perf(m as i32);
                    }
                }
            }
            let state = app.rpc.clone();
            return act_task(state, act);
        }
        Msg::ConfigFromList(v) => {
            if !v.is_object() {
                app.toast("配置数据无效，已忽略本次刷新", true);
                return Task::none();
            }
            app.cfg = v;
            app.cfg_loaded = true;
            app.cfg_dirty = false;
            app.sync_ui_scale();
            app.load_cpu_draft();
            app.load_fc_draft();
            app.init_gpu_drafts();
            app.toast("配置已重新加载", false);
        }
    }
    Task::none()
}

fn next_cpu_name(cfg: &Value) -> String {
    let names: Vec<String> = J::arr(cfg, "Cpu.Profiles")
        .iter()
        .filter_map(|p| p.get("Name").and_then(Value::as_str).map(|s| s.to_string()))
        .collect();
    let mut i = 1;
    loop {
        let n = format!("自定义 {i}");
        if !names.iter().any(|x| x == &n) {
            return n;
        }
        i += 1;
    }
}

fn next_fc_name(cfg: &Value) -> String {
    let names: Vec<String> = J::arr(cfg, "Fan.Profiles")
        .iter()
        .filter_map(|p| p.get("Name").and_then(Value::as_str).map(|s| s.to_string()))
        .collect();
    let mut i = 1;
    loop {
        let n = format!("新方案 {i}");
        if !names.iter().any(|x| x == &n) {
            return n;
        }
        i += 1;
    }
}

fn next_scene_name(cfg: &Value) -> String {
    let names: Vec<String> = J::arr(cfg, "Scenes.Scenes")
        .iter()
        .filter_map(|p| p.get("Name").and_then(Value::as_str).map(|s| s.to_string()))
        .collect();
    let mut i = 1;
    loop {
        let n = format!("新场景 {i}");
        if !names.iter().any(|x| x == &n) {
            return n;
        }
        i += 1;
    }
}

fn app_reload_task(app: &mut App) -> Task<Msg> {
    let state = app.rpc.clone();
    let page = app.page;
    let installing = app.installing;
    spawn(async move {
        let mut extras = fetch_page_initial(&state, page);
        extras.push((
            ExtraKind::SysOverview,
            rpc::call_no_params(&state, "SystemInfo.GetSystemOverview").unwrap_or(Value::Null),
        ));
        // 读取失败/非对象时带上 cfg_err，由 Msg::Boot 保留旧配置并提示，而不是用 Null 覆盖整份配置
        let (cfg, cfg_err) = match rpc::call_no_params(&state, "ConfigCtrl.GetConfig") {
            Ok(v) if v.is_object() => (v, None),
            Ok(_) => (Value::Null, Some("配置数据为空或格式无效".to_string())),
            Err(e) => (Value::Null, Some(e)),
        };
        let tick = fetch_tick(&state, page, 1, None, installing);
        Msg::Boot(Box::new(BootData { cfg, extras, tick, cfg_err }))
    })
}

fn fetch_curves_task(state: jiaolongd::State) -> Task<Msg> {
    spawn(async move {
        let mut out: Vec<(ExtraKind, Value)> = Vec::new();
        if let Ok(v) = rpc::call_no_params(&state, "NvidiaGpu.GetGpuCurveCapabilities") {
            out.push((ExtraKind::CurveCaps, v));
        }
        if let Ok(v) = rpc::call_no_params(&state, "NvidiaGpu.GetGpuCurveStatus") {
            out.push((ExtraKind::CurveStatus, v));
        }
        Msg::DataList(out)
    })
}
