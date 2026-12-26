//! 与现版 config.yaml 兼容的配置子集：读取 + 写回时原样保留其余配置节（App / Battery / Smu /
//! Osd / ThrmLink / Keyboard / Version 等），避免 Rust 写 config.yaml 时丢失未建模的字段。
//!
//! 字段名按 PascalCase 与 C# 序列化一致；YAML 中缺失的项用 Default。

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Config {
    pub cpu: CpuSection,
    pub gpu: GpuSection,
    pub fan: FanSection,
    pub scenes: SceneSection,
    pub power_link: PowerLinkSection,
    pub telemetry: TelemetrySection,
    pub temp_alert: TempAlertSection,
    /// Rust 未建模的全部配置节（App/Battery/Smu/Osd/ThrmLink/Keyboard/Version 等）：
    /// flatten 捕获并原样写回，不会因 Rust 侧保存场景/档位而丢失其它设置。
    #[serde(flatten)]
    pub extra: serde_yaml::Value,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            cpu: CpuSection::default(),
            gpu: GpuSection::default(),
            fan: FanSection::default(),
            scenes: SceneSection::default(),
            power_link: PowerLinkSection::default(),
            telemetry: TelemetrySection::default(),
            temp_alert: TempAlertSection::default(),
            extra: serde_yaml::Value::Mapping(serde_yaml::Mapping::new()),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct CpuSection {
    pub cpu_profile: String,
    pub profiles: Vec<CpuProfileEntry>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct CpuProfileEntry {
    pub id: String,
    pub name: String,
    pub cpu_long_power: i32,
    pub cpu_short_power: i32,
    pub cpu_temp_wall: i32,
    pub cpu_max_frequency: u32,
    pub cpu_turbo: bool,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct GpuSection {
    pub gpu_clock: i32,
    pub memory_clock: i32,
    pub gpu_clock_max: i32,
    pub memory_clock_max: i32,
    pub core_clock_offset_mhz: i32,
    pub memory_clock_offset_mhz: i32,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct FanSection {
    pub fan_curve_merge: bool,
    pub manual_fan_speed: i32,
    pub active_profile: String,
    pub profiles: Vec<FanProfile>,
    pub adaptive: AdaptiveFanSection,
    /// 旧版兼容字段（C# 保存时始终写出；保留原值避免 Rust 落盘后丢失）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_fan_curve: Option<Vec<FanPoint>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_fan_curve: Option<Vec<FanPoint>>,
    /// THRM 双向联动配置：任意字段结构原样往返
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thrm_link: Option<serde_yaml::Value>,
    /// 已废弃旧字段（C# 迁移逻辑可能读取），原样往返
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_switch: Option<serde_yaml::Value>,
}

/// 自适应学习风扇曲线配置（对齐现版 AdaptiveFanSection。
/// 注：现版 AutoFanControl.SyncAdaptiveConfig 实际使用 TargetTemp / LearnMode / MaxOffsetRpm /
/// HardLimitTemp / Enabled 等字段，CpuTarget*/GpuTarget* 仅保留兼容旧配置）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AdaptiveFanSection {
    pub enabled: bool,
    pub cpu_target_low: i32,
    pub cpu_target_high: i32,
    pub gpu_target_low: i32,
    pub gpu_target_high: i32,
    pub max_offset_rpm: i32,
    pub hard_limit_temp: i32,
    pub persist_learning: bool,
    pub learn_mode: String,
    pub target_temp: i32,
    pub spike_filter: bool,
    pub smooth_level: String,
}

impl Default for AdaptiveFanSection {
    fn default() -> Self {
        Self {
            enabled: false,
            cpu_target_low: 72,
            cpu_target_high: 82,
            gpu_target_low: 68,
            gpu_target_high: 78,
            max_offset_rpm: 1200,
            hard_limit_temp: 93,
            persist_learning: true,
            learn_mode: "balanced".to_string(),
            target_temp: 80,
            spike_filter: true,
            smooth_level: "medium".to_string(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct FanProfile {
    pub name: String,
    pub cpu_fan_curve: Vec<FanPoint>,
    pub gpu_fan_curve: Vec<FanPoint>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct FanPoint {
    pub temp: i32,
    pub speed: i32,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct SceneSection {
    pub active_scene: String,
    pub scenes: Vec<SceneProfile>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct SceneProfile {
    pub name: String,
    pub cpu_profile_id: String,
    pub gpu_clock_max: i32,
    pub memory_clock_max: i32,
    pub fan_profile: String,
    /// 场景激活后执行的外部命令（经 cmd /C 无窗口后台执行；空 = 不执行）
    pub on_activate_command: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct PowerLinkSection {
    pub enabled: bool,
    pub ac_cpu_profile_id: String,
    pub battery_cpu_profile_id: String,
    pub ac_gpu_clock_max: i32,
    pub battery_gpu_clock_max: i32,
    pub ac_memory_clock_max: i32,
    pub battery_memory_clock_max: i32,
    pub ac_fan_profile: String,
    pub battery_fan_profile: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct TelemetrySection {
    pub enabled: bool,
    pub interval_ms: i32,
    pub capacity: i32,
}

impl Default for TelemetrySection {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_ms: 2000,
            capacity: 3600,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct TempAlertSection {
    pub enabled: bool,
    pub cpu_limit: i32,
    pub gpu_limit: i32,
    pub vrm_limit: i32,
    pub ssd_limit: i32,
    pub hysteresis: i32,
    pub osd_enabled: bool,
}

impl Default for TempAlertSection {
    fn default() -> Self {
        Self {
            enabled: true,
            cpu_limit: 95,
            gpu_limit: 87,
            vrm_limit: 95,
            ssd_limit: 80,
            hysteresis: 5,
            osd_enabled: true,
        }
    }
}

impl Config {
    /// 当前生效风扇方案（找不到时回退到第一个；对齐现版 FanSection.Active）。
    pub fn active_fan_profile(&self) -> FanProfile {
        self.active_fan_profile_ref()
            .cloned()
            .unwrap_or_else(|| FanProfile {
                name: "默认".to_string(),
                cpu_fan_curve: Vec::new(),
                gpu_fan_curve: Vec::new(),
            })
    }

    /// 借用当前生效方案（零克隆，AutoFan 每秒控制循环用）。
    pub fn active_fan_profile_ref(&self) -> Option<&FanProfile> {
        self.fan
            .profiles
            .iter()
            .find(|p| p.name == self.fan.active_profile)
            .or_else(|| self.fan.profiles.first())
    }

    /// 规范化（对齐现版 ConfigSerializer.NormalizeCpuProfiles / NormalizeScenes）：
    /// CPU 档位为空时回退默认档位、场景指向不存在的档位时归零到 default、清掉空名场景。
    pub fn normalize(&mut self) {
        if self.cpu.profiles.is_empty() {
            self.cpu.profiles.push(CpuProfileEntry {
                id: "default".to_string(),
                name: "默认配置".to_string(),
                cpu_long_power: 45,
                cpu_short_power: 65,
                cpu_temp_wall: 90,
                cpu_max_frequency: 4400,
                cpu_turbo: true,
            });
        }
        let ids: Vec<String> = self.cpu.profiles.iter().map(|p| p.id.clone()).collect();
        if !ids.iter().any(|id| id == &self.cpu.cpu_profile) {
            self.cpu.cpu_profile = ids[0].clone();
        }
        self.scenes.scenes.retain(|s| !s.name.trim().is_empty());
        for s in self.scenes.scenes.iter_mut() {
            if !ids.iter().any(|id| id == &s.cpu_profile_id) {
                s.cpu_profile_id = self.cpu.cpu_profile.clone();
            }
        }
        if !self.scenes.scenes.is_empty()
            && !self
                .scenes
                .scenes
                .iter()
                .any(|s| s.name == self.scenes.active_scene)
        {
            self.scenes.active_scene.clear();
        }
        if !self.fan.profiles.is_empty()
            && !self
                .fan
                .profiles
                .iter()
                .any(|p| p.name == self.fan.active_profile)
        {
            self.fan.active_profile = self.fan.profiles[0].name.clone();
        }
        if !ids.is_empty() {
            for p in self.fan.profiles.iter_mut() {
                p.cpu_fan_curve.sort_by_key(|pt| pt.temp);
                p.gpu_fan_curve.sort_by_key(|pt| pt.temp);
            }
        }
    }

    pub fn find_cpu_profile(&self, key: &str) -> Option<&CpuProfileEntry> {
        if key.trim().is_empty() {
            return None;
        }
        self.cpu
            .profiles
            .iter()
            .find(|p| p.id == key)
            .or_else(|| {
                self.cpu
                    .profiles
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case(key))
            })
    }
}

/// 配置文件路径：JLC_CONFIG 环境变量 -> 已安装目录 -> 可执行文件同目录/config -> 当前目录。
///
/// 与 WPF 版 `AppContext.BaseDirectory/config/config.yaml` 保持一致：
/// 便携运行与安装运行都在程序目录下的 config 子目录里找配置。
pub fn config_path() -> PathBuf {
    // 环境变量优先（便携模式 / 测试用）；空值视为未设置
    if let Ok(p) = std::env::var("JLC_CONFIG") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    // exe 同目录 config/config.yaml（与 WPF 版 AppContext.BaseDirectory/config 对齐）
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
    {
        if !exe_dir.as_os_str().is_empty() {
            return exe_dir.join("config").join("config.yaml");
        }
    }
    // 已安装位置的兜底（正常安装时 exe 目录就是它，两者等价）
    let installed = PathBuf::from(r"C:\Program Files\JiaoLongControl\config\config.yaml");
    if installed.exists() {
        return installed;
    }
    PathBuf::from("config.yaml")
}

pub fn load() -> Result<Config, String> {
    load_from(&config_path())
}

pub fn load_from(path: &std::path::Path) -> Result<Config, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("读取配置失败 ({}): {e}", path.display()))?;
    serde_yaml::from_str::<Config>(&text).map_err(|e| format!("解析配置失败: {e}"))
}

pub fn save_to(path: &std::path::Path, cfg: &Config) -> Result<(), String> {
    let text = serde_yaml::to_string(cfg).map_err(|e| format!("序列化配置失败: {e}"))?;
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(dir);
        }
    }
    // 原子写入：先写临时文件并回写旧配置为 .bak，再覆盖；写入中途崩溃不会留下半截配置
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    std::fs::write(&tmp, text.as_bytes())
        .map_err(|e| format!("写入配置失败 ({}): {e}", tmp.display()))?;
    if path.exists() {
        let mut bak = path.as_os_str().to_os_string();
        bak.push(".bak");
        let _ = std::fs::copy(path, std::path::PathBuf::from(bak));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(path, text.as_bytes())
            .map_err(|e2| format!("写入配置失败 ({}): {e2} (rename: {e})", path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
Version: 10.21.16.74
App:
  WindowWidth: 1280
Battery:
  AllowWrite: false
  Low: 60
Smu:
  StapmLimit: 35
Osd:
  Enabled: true
Cpu:
  CpuProfile: default
  Profiles:
  - Id: default
    Name: 默认配置
Fan:
  ActiveProfile: 默认
  Profiles:
  - Name: 默认
    CpuFanCurve: []
    GpuFanCurve: []
"#;

    #[test]
    fn preserves_unknown_sections_on_roundtrip() {
        let cfg: Config = serde_yaml::from_str(SAMPLE).unwrap();
        assert_eq!(cfg.cpu.profiles.len(), 1);
        let out = serde_yaml::to_string(&cfg).unwrap();
        for expect in [
            "Version: 10.21.16.74",
            "WindowWidth: 1280",
            "AllowWrite: false",
            "StapmLimit: 35",
            "Enabled: true",
        ] {
            assert!(out.contains(expect), "missing `{expect}` in:/n{out}");
        }
        let round: Config = serde_yaml::from_str(&out).unwrap();
        assert_eq!(round.cpu.profiles.len(), 1);
        assert_eq!(round.fan.profiles.len(), 1);
    }

    #[test]
    fn default_config_serializes_cleanly() {
        let cfg = Config::default();
        let out = serde_yaml::to_string(&cfg).unwrap();
        assert!(!out.contains("null"), "default config should not emit null:/n{out}");
        let round: Config = serde_yaml::from_str(&out).unwrap();
        assert!(round.cpu.profiles.is_empty());
    }

    #[test]
    fn normalize_fixes_dangling_refs() {
        let mut cfg = Config::default();
        cfg.cpu.cpu_profile = "missing".into();
        cfg.scenes.scenes.push(SceneProfile {
            name: "均衡".into(),
            cpu_profile_id: "missing".into(),
            ..Default::default()
        });
        cfg.scenes.active_scene = "ghost".into();
        cfg.normalize();
        assert_eq!(cfg.cpu.cpu_profile, "default");
        assert_eq!(cfg.scenes.scenes[0].cpu_profile_id, "default");
        assert!(cfg.scenes.active_scene.is_empty());
    }

    #[test]
    fn preserves_fan_unmodeled_fields() {
        let cfg: Config = serde_yaml::from_str(r#"
Fan:
  ActiveProfile: 默认
  Profiles:
  - Name: 默认
    CpuFanCurve: []
    GpuFanCurve: []
  ThrmLink:
    Enabled: true
    AutoEnable: false
    PollIntervalMs: 2500
    PreferredSource: thrm
  AutoSwitch:
    Enabled: true
    AcProfile: game
  CpuFanCurve:
  - {temp: 30, speed: 1500}
"#).unwrap();
        assert!(cfg.fan.thrm_link.is_some());
        assert!(cfg.fan.auto_switch.is_some());
        let out = serde_yaml::to_string(&cfg).unwrap();
        for key in ["ThrmLink:", "AutoEnable: false", "PollIntervalMs: 2500", "PreferredSource: thrm", "AutoSwitch:", "CpuFanCurve:"] {
            assert!(out.contains(key), "missing {key} in://n{out}");
        }
        let round: Config = serde_yaml::from_str(&out).unwrap();
        assert!(round.fan.thrm_link.is_some());
    }

    #[test]
    fn installed_config_roundtrip_keeps_all_sections() {
        let path = std::path::Path::new(r"C:/Program Files/JiaoLongControl/config/config.yaml");
        if !path.exists() {
            return;
        }
        let cfg = load_from(path).unwrap();
        let out = serde_yaml::to_string(&cfg).unwrap();
        for key in ["Version:", "App:", "Battery:", "Smu:", "Osd:", "Scenes:", "PowerLink:", "TempAlert:"] {
            assert!(out.contains(key), "installed config lost section {key}");
        }
        let round: Config = serde_yaml::from_str(&out).unwrap();
        assert_eq!(round.cpu.profiles.len(), cfg.cpu.profiles.len());
        assert_eq!(round.fan.profiles.len(), cfg.fan.profiles.len());
        assert_eq!(round.fan.adaptive.hard_limit_temp, cfg.fan.adaptive.hard_limit_temp);
    }
}
