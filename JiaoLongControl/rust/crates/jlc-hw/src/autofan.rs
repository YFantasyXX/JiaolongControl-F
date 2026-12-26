//! AutoFan 曲线接管（对齐现版 AutoFanControl + AdaptiveFanCurve + AdaptiveFanStore）。
//!
//! - 控制循环 1s/拍：EC TSR6 读 CPU 温度 + NVML 读 GPU 温度 → 尖峰限幅 + EMA 平滑 →
//!   当前风扇曲线插值（合并 / 共享热管 0.85 联动）→ 自适应学习偏移 → 爬坡限速 → 写 EC 风扇寄存器。
//! - 自适应学习：只在稳态样本上按温度分箱学习"压住目标带所需的转速"，只叠加修正量、不改写用户曲线；
//!   学习结果落盘 `<config 目录>/adaptive-fan.json`（与 C# 版同格式，带 Version/Cpu/Gpu）。
//! - 与 C# 版差异：无（常量、分支、回差、落盘格式均按 AutoFanControl.cs / AdaptiveFanCurve.cs 逐行移植）。

#![allow(non_snake_case)]

use crate::config::{self, AdaptiveFanSection, Config, FanPoint};
use crate::{ec, firmware, nvml, win};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const INTERVAL_MS: u64 = 1000;
const RPM_UNIT_DIVISOR: f64 = 100.0; // 1 unit = 100 RPM
const MAX_FAN_BYTE: i32 = 68; // 68 * 100 = 6800 RPM
const MIN_FAN_BYTE: i32 = 0;

// 温度 EMA 系数默认值（medium 档），由 SmoothLevel 覆盖
const ALPHA_UP_DEFAULT: f32 = 0.35;
const ALPHA_DOWN_DEFAULT: f32 = 0.05;
const SPIKE_JUMP_C: f32 = 12.0;

const MAX_RAMP_UP_BYTE_PER_SEC: f64 = 800.0 / RPM_UNIT_DIVISOR;
const MAX_RAMP_DOWN_BYTE_PER_SEC: f64 = 150.0 / RPM_UNIT_DIVISOR;
const SHARED_HEAT_PIPE_SYNC_RATIO: f64 = 0.85;
const ADAPTIVE_PERSIST_INTERVAL_SECONDS: f64 = 120.0;

// ===== AdaptiveFanCurve 常量（与 C# 完全一致） =====
const BIN_START_TEMP: f64 = 40.0;
const BIN_WIDTH: f64 = 2.0;
const BIN_COUNT: usize = 38; // 40~116℃, 每 2℃ 一箱

const STEADY_WINDOW_SECONDS: f64 = 15.0;
const STEADY_TEMP_RANGE_C: f64 = 1.5;
const STEADY_DRIFT_C: f64 = 0.75;
const STEADY_MIN_HOLD_SECONDS: f64 = 30.0;
const LEARN_INTERVAL_SECONDS: f64 = 4.0;
const PROBE_BLOCK_SECONDS: f64 = 180.0;
const PROBE_MAX_PENALTY: i32 = 3;

const MAX_STEP_UP_RPM: f64 = 200.0;
const MAX_STEP_DOWN_RPM: f64 = 70.0;
const BAND_HYSTERESIS_C: f64 = 1.0;

const UP_SETTLE_SECONDS: f64 = 20.0;
const UP_SETTLE_URGENT_SECONDS: f64 = 8.0;
const URGENT_ERR_C: f64 = 5.0;
const DOWN_SETTLE_SECONDS: f64 = 12.0;

const MIN_SAMPLES_FOR_OUTPUT: i32 = 1;
const DERIVED_BIN_STEP_RPM: f64 = 30.0;
const MAX_BIN_SLOPE_RPM: f64 = 500.0;
const MAX_USEFUL_DISTANCE_C: f64 = 10.0;
const CONFIDENCE_FULL_SAMPLES: i32 = 20;

const MIN_OUTPUT_RPM: f64 = 1200.0;
const MAX_OUTPUT_RPM: f64 = 6800.0;

const GAIN_UP_DEFAULT: f64 = 130.0;
const GAIN_DOWN_DEFAULT: f64 = 45.0;
const PROBE_STEP_DEFAULT: f64 = 30.0;
const PROBE_INTERVAL_DEFAULT: f64 = 75.0;

/// 学习结果分箱 (温度 / 该温度下压住目标带所需转速 / 样本数)
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct LearnedBin {
    pub temp: i32,
    pub rpm: i32,
    pub samples: i32,
}

/// 前端展示用的学习状态快照（对齐 C# AdaptiveFanState 字段名）
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct AdaptiveFanState {
    pub enabled: bool,
    pub target_low: i32,
    pub target_high: i32,
    pub max_offset_rpm: i32,
    pub hard_limit_temp: i32,
    pub bins: Vec<LearnedBin>,
    pub learned_bin_count: i32,
    pub total_samples: i32,
    pub last_update_utc: String,
    pub maturity: i32,
    pub current_offset_rpm: i32,
}

/// AutoFan.GetAdaptiveState 返回体（对齐 C# AdaptiveFanStatus）
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct AdaptiveFanStatus {
    pub enabled: bool,
    pub max_offset_rpm: i32,
    pub cpu: AdaptiveFanState,
    pub gpu: AdaptiveFanState,
}

/// 自适应学习风扇曲线(单风扇实例)，逐行移植自 AdaptiveFanCurve.cs。
#[derive(Debug, Clone)]
pub struct AdaptiveFanCurve {
    gain_up: f64,
    gain_down: f64,
    probe_step: f64,
    probe_interval: f64,

    required_rpm: [f64; BIN_COUNT],
    samples: [i32; BIN_COUNT],
    probe_block_until: [f64; BIN_COUNT],
    probe_penalty: [i32; BIN_COUNT],
    last_probe_at: [f64; BIN_COUNT],
    window: VecDeque<(f64, f64)>,

    config_key: String,
    now: f64,
    steady_since: f64,
    last_learn_at: f64,
    last_up_at: f64,
    last_down_at: f64,

    enabled: bool,
    target_low: f64,
    target_high: f64,
    max_offset_rpm: f64,
    hard_limit_temp: f64,
    last_update_ms: i64,
    current_offset_rpm: i32,
}

impl Default for AdaptiveFanCurve {
    fn default() -> Self {
        Self::new()
    }
}

impl AdaptiveFanCurve {
    pub fn new() -> Self {
        Self {
            gain_up: GAIN_UP_DEFAULT,
            gain_down: GAIN_DOWN_DEFAULT,
            probe_step: PROBE_STEP_DEFAULT,
            probe_interval: PROBE_INTERVAL_DEFAULT,
            required_rpm: [f64::NAN; BIN_COUNT],
            samples: [0; BIN_COUNT],
            probe_block_until: [0.0; BIN_COUNT],
            probe_penalty: [0; BIN_COUNT],
            last_probe_at: [f64::NEG_INFINITY; BIN_COUNT],
            window: VecDeque::new(),
            config_key: String::new(),
            now: 0.0,
            steady_since: -1.0,
            last_learn_at: f64::NEG_INFINITY,
            last_up_at: f64::NEG_INFINITY,
            last_down_at: f64::NEG_INFINITY,
            enabled: false,
            target_low: 72.0,
            target_high: 82.0,
            max_offset_rpm: 1200.0,
            hard_limit_temp: 93.0,
            last_update_ms: 0,
            current_offset_rpm: 0,
        }
    }

    pub fn configure(
        &mut self,
        enabled: bool,
        target_low: f64,
        target_high: f64,
        max_offset_rpm: f64,
        hard_limit_temp: f64,
        gain_up: f64,
        gain_down: f64,
        probe_step: f64,
        probe_interval: f64,
    ) {
        let mut target_high = target_high;
        if target_high < target_low + 2.0 {
            target_high = target_low + 2.0;
        }
        self.enabled = enabled;
        self.target_low = target_low;
        self.target_high = target_high;
        self.max_offset_rpm = max_offset_rpm.max(0.0);
        self.hard_limit_temp = hard_limit_temp;
        self.gain_up = gain_up.max(1.0);
        self.gain_down = gain_down.max(1.0);
        self.probe_step = probe_step.max(5.0);
        self.probe_interval = probe_interval.max(10.0);

        // 目标带/倾向/增益变了就重置试探机会，否则 _probePenalty 累积到上限后不再试探降噪
        let key = format!(
            "{}|{:.1}|{:.1}|{:.0}|{:.1}|{:.0}|{:.0}|{:.0}|{:.0}",
            self.enabled,
            self.target_low,
            self.target_high,
            self.max_offset_rpm,
            self.hard_limit_temp,
            self.gain_up,
            self.gain_down,
            self.probe_step,
            self.probe_interval
        );
        if key != self.config_key {
            self.config_key = key;
            self.probe_penalty = [0; BIN_COUNT];
            self.last_probe_at = [f64::NEG_INFINITY; BIN_COUNT];
        }
    }

    /// 每控制周期调用一次: 采样 + 稳态判定 + 学习。
    pub fn feed(&mut self, dt_seconds: f64, temp: f64, applied_rpm: f64, curve_rpm: f64) {
        if temp.is_nan() || temp <= 0.0 || temp >= 150.0 {
            return;
        }
        let applied_rpm = if applied_rpm.is_nan() || applied_rpm <= 0.0 {
            MIN_OUTPUT_RPM
        } else {
            applied_rpm
        };
        let curve_rpm = if curve_rpm.is_nan() || curve_rpm <= 0.0 {
            applied_rpm
        } else {
            curve_rpm
        };

        self.now += dt_seconds.clamp(0.05, 5.0);

        self.window.push_back((self.now, temp));
        while self.window.len() > 1
            && self.now - self.window.front().map(|x| x.0).unwrap_or(self.now) > STEADY_WINDOW_SECONDS
        {
            self.window.pop_front();
        }

        if !self.enabled {
            self.window.clear(); // 关闭期间的温度不参与判稳
            self.steady_since = -1.0;
            return;
        }

        if self.window.len() < 8 {
            return;
        }

        let mut min = f64::MAX;
        let mut max = f64::MIN;
        for &(_, t) in &self.window {
            if t < min {
                min = t;
            }
            if t > max {
                max = t;
            }
        }

        if max - min > STEADY_TEMP_RANGE_C {
            self.steady_since = -1.0;
            return;
        }

        let front = *self.window.front().unwrap();
        if (temp - front.1).abs() > STEADY_DRIFT_C {
            self.steady_since = -1.0;
            return;
        }

        if self.steady_since < 0.0 {
            self.steady_since = front.0;
        }
        if self.now - self.steady_since < STEADY_MIN_HOLD_SECONDS {
            return;
        }

        // 过温样本不参与学习
        if temp >= self.hard_limit_temp {
            return;
        }

        let idx = Self::to_index(temp);
        if idx < 0 {
            return;
        }
        let idx = idx as usize;
        if self.now - self.last_learn_at < LEARN_INTERVAL_SECONDS {
            return;
        }

        let delta;
        if temp > self.target_high + BAND_HYSTERESIS_C {
            if applied_rpm >= MAX_OUTPUT_RPM - 1.0 {
                return; // 已满速, 再学无意义
            }
            let err = (temp - self.target_high).min(10.0);
            let settle = if err >= URGENT_ERR_C {
                UP_SETTLE_URGENT_SECONDS
            } else {
                UP_SETTLE_SECONDS
            };
            if self.now - self.last_up_at < settle {
                return;
            }
            delta = (self.gain_up * err).min(MAX_STEP_UP_RPM);
            self.probe_block_until[idx] = self.now + PROBE_BLOCK_SECONDS;
            self.last_up_at = self.now;
        } else if temp < self.target_low - BAND_HYSTERESIS_C {
            if applied_rpm <= MIN_OUTPUT_RPM + 1.0 {
                return; // 已最低速
            }
            if self.now - self.last_down_at < DOWN_SETTLE_SECONDS {
                return;
            }
            let err = (self.target_low - temp).min(8.0);
            delta = -(self.gain_down * err).min(MAX_STEP_DOWN_RPM);
            self.last_down_at = self.now;
        } else {
            // 带内: 低频试探性微降
            if self.now - self.last_probe_at[idx] < self.probe_interval {
                return;
            }
            if self.now < self.probe_block_until[idx] {
                return;
            }
            if applied_rpm <= MIN_OUTPUT_RPM + 1.0 {
                return;
            }
            if self.probe_penalty[idx] >= PROBE_MAX_PENALTY {
                return;
            }
            delta = -self.probe_step / (1.0 + self.probe_penalty[idx] as f64);
            self.last_probe_at[idx] = self.now;
        }

        self.last_learn_at = self.now;
        self.apply_delta(idx, curve_rpm, delta);
        self.last_update_ms = win::now_unix_ms();
    }

    /// 返回应叠加到原曲线结果上的转速修正 (RPM)；同时更新 CurrentOffsetRpm。
    pub fn get_offset_rpm(&mut self, temp: f64, curve_rpm: f64) -> f64 {
        let offset = self.compute_offset(temp, curve_rpm);
        self.current_offset_rpm = offset.round() as i32;
        offset
    }

    fn compute_offset(&self, temp: f64, curve_rpm: f64) -> f64 {
        if !self.enabled || self.max_offset_rpm <= 0.0 {
            return 0.0;
        }
        if temp.is_nan() || curve_rpm.is_nan() || curve_rpm <= 0.0 {
            return 0.0;
        }
        let Some((required, samples)) = self.try_interpolate(temp) else {
            return 0.0;
        };
        if samples < MIN_SAMPLES_FOR_OUTPUT {
            return 0.0;
        }
        let offset = (required - curve_rpm).clamp(-self.max_offset_rpm, self.max_offset_rpm);
        let final_rpm = (curve_rpm + offset).clamp(MIN_OUTPUT_RPM, MAX_OUTPUT_RPM);
        final_rpm - curve_rpm
    }

    /// 控制循环应用后回写, 供前端展示当前修正量
    pub fn report_offset(&mut self, offset_rpm: f64) {
        self.current_offset_rpm = offset_rpm.round() as i32;
    }

    pub fn reset(&mut self) {
        self.required_rpm = [f64::NAN; BIN_COUNT];
        self.samples = [0; BIN_COUNT];
        self.probe_block_until = [0.0; BIN_COUNT];
        self.probe_penalty = [0; BIN_COUNT];
        self.last_probe_at = [f64::NEG_INFINITY; BIN_COUNT];
        self.window.clear();
        self.now = 0.0;
        self.steady_since = -1.0;
        self.last_learn_at = f64::NEG_INFINITY;
        self.last_up_at = f64::NEG_INFINITY;
        self.last_down_at = f64::NEG_INFINITY;
        self.last_update_ms = 0;
        self.current_offset_rpm = 0;
    }

    pub fn export_bins(&self) -> Vec<LearnedBin> {
        let mut bins = Vec::new();
        for i in 0..BIN_COUNT {
            if self.required_rpm[i].is_nan() {
                continue;
            }
            bins.push(LearnedBin {
                temp: Self::bin_center(i).round() as i32,
                rpm: self.required_rpm[i].round() as i32,
                samples: self.samples[i],
            });
        }
        bins
    }

    pub fn import_bins(&mut self, bins: &[LearnedBin]) {
        for bin in bins {
            let idx = Self::to_index(bin.temp as f64);
            if idx < 0 || bin.rpm <= 0 {
                continue;
            }
            let i = idx as usize;
            // Samples=0 的是派生箱 (只为插值连续); 保持 0 不能当成真实样本
            if bin.samples <= 0 {
                if self.samples[i] == 0 {
                    self.required_rpm[i] = (bin.rpm as f64).clamp(MIN_OUTPUT_RPM, MAX_OUTPUT_RPM);
                }
                continue;
            }
            self.required_rpm[i] = (bin.rpm as f64).clamp(MIN_OUTPUT_RPM, MAX_OUTPUT_RPM);
            self.samples[i] = bin.samples.clamp(1, 9999);
        }
    }

    pub fn snapshot(&self) -> AdaptiveFanState {
        let mut state = AdaptiveFanState {
            enabled: self.enabled,
            target_low: self.target_low.round() as i32,
            target_high: self.target_high.round() as i32,
            max_offset_rpm: self.max_offset_rpm.round() as i32,
            hard_limit_temp: self.hard_limit_temp.round() as i32,
            current_offset_rpm: self.current_offset_rpm,
            last_update_utc: if self.last_update_ms == 0 {
                String::new()
            } else {
                win::format_local_datetime(self.last_update_ms)
            },
            ..AdaptiveFanState::default()
        };

        let mut learned = 0;
        let mut total = 0;
        let mut mature = 0;
        for i in 0..BIN_COUNT {
            if self.required_rpm[i].is_nan() {
                continue;
            }
            if self.samples[i] > 0 {
                learned += 1;
                total += self.samples[i];
                mature += self.samples[i].min(CONFIDENCE_FULL_SAMPLES);
            }
            state.bins.push(LearnedBin {
                temp: Self::bin_center(i).round() as i32,
                rpm: self.required_rpm[i].round() as i32,
                samples: self.samples[i],
            });
        }
        state.learned_bin_count = learned;
        state.total_samples = total;
        state.maturity = if learned == 0 {
            0
        } else {
            (100.0 * mature as f64 / (learned as f64 * CONFIDENCE_FULL_SAMPLES as f64)).round()
                as i32
        };
        state
    }

    fn apply_delta(&mut self, idx: usize, curve_rpm: f64, delta: f64) {
        if delta > 0.0 {
            self.probe_penalty[idx] = (self.probe_penalty[idx] + 1).min(99);
        }

        let base_rpm = if self.required_rpm[idx].is_nan() {
            curve_rpm
        } else {
            self.required_rpm[idx]
        };
        self.required_rpm[idx] = (base_rpm + delta).clamp(MIN_OUTPUT_RPM, MAX_OUTPUT_RPM);
        self.samples[idx] = (self.samples[idx] + 1).min(9999);

        // 斜率约束: 相邻已学箱不差超过 MAX_BIN_SLOPE_RPM
        let mut lower = MIN_OUTPUT_RPM;
        let mut upper = MAX_OUTPUT_RPM;
        if idx > 0 && self.samples[idx - 1] > 0 {
            lower = lower.max(self.required_rpm[idx - 1] - MAX_BIN_SLOPE_RPM);
            upper = upper.min(self.required_rpm[idx - 1] + MAX_BIN_SLOPE_RPM);
        }
        if idx < BIN_COUNT - 1 && self.samples[idx + 1] > 0 {
            lower = lower.max(self.required_rpm[idx + 1] - MAX_BIN_SLOPE_RPM);
            upper = upper.min(self.required_rpm[idx + 1] + MAX_BIN_SLOPE_RPM);
        }
        if lower <= upper {
            self.required_rpm[idx] = self.required_rpm[idx].clamp(lower, upper);
        }

        // 邻箱仅在未学时补一个派生值 (样本数=0, 不参与独立输出)
        if idx > 0 && self.required_rpm[idx - 1].is_nan() {
            self.required_rpm[idx - 1] = (self.required_rpm[idx] - DERIVED_BIN_STEP_RPM)
                .clamp(MIN_OUTPUT_RPM, MAX_OUTPUT_RPM);
            self.samples[idx - 1] = 0;
        }
        if idx < BIN_COUNT - 1 && self.required_rpm[idx + 1].is_nan() {
            self.required_rpm[idx + 1] = (self.required_rpm[idx] + DERIVED_BIN_STEP_RPM)
                .clamp(MIN_OUTPUT_RPM, MAX_OUTPUT_RPM);
            self.samples[idx + 1] = 0;
        }

        // 局部单调化: 只修正派生值
        if idx > 0 && self.samples[idx - 1] == 0 && !self.required_rpm[idx - 1].is_nan() {
            self.required_rpm[idx - 1] = self.required_rpm[idx - 1].min(self.required_rpm[idx]);
        }
        if idx < BIN_COUNT - 1 && self.samples[idx + 1] == 0 && !self.required_rpm[idx + 1].is_nan()
        {
            self.required_rpm[idx + 1] = self.required_rpm[idx + 1].max(self.required_rpm[idx]);
        }
    }

    fn try_interpolate(&self, temp: f64) -> Option<(f64, i32)> {
        let pos = (temp - BIN_START_TEMP) / BIN_WIDTH;
        let lo = pos.floor() as i32;
        let hi = lo + 1;
        let has_lo =
            lo >= 0 && (lo as usize) < BIN_COUNT && !self.required_rpm[lo as usize].is_nan();
        let has_hi =
            hi >= 0 && (hi as usize) < BIN_COUNT && !self.required_rpm[hi as usize].is_nan();
        let ratio = (pos - lo as f64).clamp(0.0, 1.0);

        if has_lo && has_hi {
            let (lo, hi) = (lo as usize, hi as usize);
            let rpm = self.required_rpm[lo]
                + (self.required_rpm[hi] - self.required_rpm[lo]) * ratio;
            let sample_lo = if self.samples[lo] > 0 {
                self.samples[lo]
            } else {
                self.samples[hi]
            };
            let sample_hi = if self.samples[hi] > 0 {
                self.samples[hi]
            } else {
                self.samples[lo]
            };
            let samples =
                (sample_lo as f64 + (sample_hi as f64 - sample_lo as f64) * ratio).round() as i32;
            return Some((rpm, samples));
        }

        if has_lo {
            let i = lo as usize;
            if (temp - Self::bin_center(i)).abs() <= MAX_USEFUL_DISTANCE_C {
                return Some((self.required_rpm[i], self.samples[i]));
            }
        }
        if has_hi {
            let i = hi as usize;
            if (temp - Self::bin_center(i)).abs() <= MAX_USEFUL_DISTANCE_C {
                return Some((self.required_rpm[i], self.samples[i]));
            }
        }
        None
    }

    fn bin_center(idx: usize) -> f64 {
        BIN_START_TEMP + (idx as f64 + 0.5) * BIN_WIDTH
    }

    fn to_index(temp: f64) -> i32 {
        if temp.is_nan() {
            return -1;
        }
        let idx = ((temp - BIN_START_TEMP) / BIN_WIDTH).floor() as i32;
        if idx < 0 || idx >= BIN_COUNT as i32 {
            -1
        } else {
            idx
        }
    }
}

// ===== 学习数据落盘: <config 目录>/adaptive-fan.json =====

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct StorePayload {
    version: i32,
    cpu: Vec<LearnedBin>,
    gpu: Vec<LearnedBin>,
}

impl Default for StorePayload {
    fn default() -> Self {
        Self {
            version: 1,
            cpu: Vec::new(),
            gpu: Vec::new(),
        }
    }
}

pub fn store_path() -> std::path::PathBuf {
    let mut p = config::config_path();
    p.pop();
    p.push("adaptive-fan.json");
    p
}

fn load_store_into(cpu: &mut AdaptiveFanCurve, gpu: &mut AdaptiveFanCurve) {
    let path = store_path();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    match serde_json::from_str::<StorePayload>(&text) {
        Ok(p) => {
            cpu.import_bins(&p.cpu);
            gpu.import_bins(&p.gpu);
        }
        Err(e) => eprintln!("[autofan] 学习数据解析失败: {e}"),
    }
}

fn save_store_from(cpu: &AdaptiveFanCurve, gpu: &AdaptiveFanCurve) {
    let payload = StorePayload {
        version: 1,
        cpu: cpu.export_bins(),
        gpu: gpu.export_bins(),
    };
    let Ok(text) = serde_json::to_string_pretty(&payload) else {
        return;
    };
    let path = store_path();
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(dir);
        }
    }
    let mut tmp = path.clone().into_os_string();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    match std::fs::write(&tmp, text) {
        Ok(()) => {
            if let Err(e) = std::fs::rename(&tmp, &path) {
                eprintln!("[autofan] 学习数据落盘失败: {e}");
            }
        }
        Err(e) => eprintln!("[autofan] 学习数据落盘失败: {e}"),
    }
}

fn clear_store() {
    let _ = std::fs::remove_file(store_path());
}

// ===== AutoFan 控制循环 =====

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FanKind {
    Cpu = 0,
    Gpu = 1,
}

impl FanKind {
    fn idx(self) -> usize {
        self as usize
    }
    fn label(self) -> &'static str {
        match self {
            FanKind::Cpu => "CPU",
            FanKind::Gpu => "GPU",
        }
    }
}

#[derive(Debug, Clone)]
struct FanState {
    smoothed_temp: f32,      // 初始 -1
    current_speed_byte: f64, // 初始 -1
    last_applied_byte: i32,  // 初始 -1
}

impl Default for FanState {
    fn default() -> Self {
        Self {
            smoothed_temp: -1.0,
            current_speed_byte: -1.0,
            last_applied_byte: -1,
        }
    }
}

struct Engine {
    adaptive_cpu: AdaptiveFanCurve,
    adaptive_gpu: AdaptiveFanCurve,
    states: [FanState; 2],
    clock: Instant,
    last_tick_seconds: f64,
    last_persist_seconds: f64,
    last_error: String,
    last_error_utc: String,
    sensor_fail_streak: i32,
    write_fail_count: i32,
    applied_cpu_byte: i32,
    applied_gpu_byte: i32,
    last_tick_unix: i64,
    persist_learning: bool,
}

impl Engine {
    fn new() -> Self {
        Self {
            adaptive_cpu: AdaptiveFanCurve::new(),
            adaptive_gpu: AdaptiveFanCurve::new(),
            states: [FanState::default(), FanState::default()],
            clock: Instant::now(),
            last_tick_seconds: 0.0,
            last_persist_seconds: 0.0,
            last_error: String::new(),
            last_error_utc: String::new(),
            sensor_fail_streak: 0,
            write_fail_count: 0,
            applied_cpu_byte: -1,
            applied_gpu_byte: -1,
            last_tick_unix: 0,
            persist_learning: true,
        }
    }

    fn tick_delta(&mut self) -> f64 {
        let now = self.clock.elapsed().as_secs_f64();
        let dt = if self.last_tick_seconds <= 0.0 {
            INTERVAL_MS as f64 / 1000.0
        } else {
            now - self.last_tick_seconds
        };
        self.last_tick_seconds = now;
        dt.clamp(0.05, 5.0)
    }

    fn last_error(&self) -> &str {
        &self.last_error
    }

    fn set_error(&mut self, msg: &str) {
        self.last_error = msg.to_string();
        self.last_error_utc = win::format_local_datetime(win::now_unix_ms());
        eprintln!("[autofan] 异常: {msg}");
    }
}

type ConfigGetter = dyn Fn() -> Arc<Config> + Send + Sync;

/// 自动风扇控制：与现版 AutoFanControl 同生命周期（Start/Stop/IsRunning/GetAdaptiveState/ResetAdaptive）。
pub struct AutoFan {
    engine: Arc<Mutex<Engine>>,
    started: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
    /// 串行化 Start/Stop：防止 Stop 刚置 stop=true 被并发 Start 清掉导致旧循环永不退出/双循环
    op: Mutex<()>,
}

impl Default for AutoFan {
    fn default() -> Self {
        Self::new()
    }
}

impl AutoFan {
    pub fn new() -> Self {
        Self {
            engine: Arc::new(Mutex::new(Engine::new())),
            started: Arc::new(AtomicBool::new(false)),
            running: Arc::new(AtomicBool::new(false)),
            stop: Arc::new(AtomicBool::new(false)),
            thread: Mutex::new(None),
            op: Mutex::new(()),
        }
    }

    /// 对齐现版 AutoFanControl.RuntimeRunning / IsRunning()
    pub fn is_running(&self) -> bool {
        self.started.load(Ordering::SeqCst) || self.running.load(Ordering::SeqCst)
    }

    pub fn start<F>(&self, get_cfg: F) -> Result<String, String>
    where
        F: Fn() -> Arc<Config> + Send + Sync + 'static,
    {
        let _op = self.op.lock().unwrap_or_else(|x| x.into_inner());
        // 同步置位判重，避免连续两次 Start 起两个循环
        if self.started.swap(true, Ordering::SeqCst) {
            return Ok("自动风扇控制已经运行中".to_string());
        }
        {
            let mut e = self.engine.lock().unwrap_or_else(|x| x.into_inner());
            let Engine { adaptive_cpu, adaptive_gpu, .. } = &mut *e;
            load_store_into(adaptive_cpu, adaptive_gpu);
            e.last_tick_seconds = 0.0;
            e.sensor_fail_streak = 0;
            e.write_fail_count = 0;
            e.last_error.clear();
            e.last_error_utc.clear();
            // 循环线程启动时重置平滑状态 (对齐 C# ControlLoop 开头 new FanState())
            e.states = [FanState::default(), FanState::default()];
        }
        self.stop.store(false, Ordering::SeqCst);

        let engine = self.engine.clone();
        let running = self.running.clone();
        let stop = self.stop.clone();
        let getter: Arc<ConfigGetter> = Arc::new(get_cfg);
        let spawn = std::thread::Builder::new()
            .name("jlc-autofan".to_string())
            .spawn(move || control_loop(engine, running, stop, getter));
        match spawn {
            Ok(handle) => {
                *self.thread.lock().unwrap_or_else(|x| x.into_inner()) = Some(handle);
                Ok("自动风扇控制启动".to_string())
            }
            Err(e) => {
                self.started.store(false, Ordering::SeqCst);
                let mut eng = self.engine.lock().unwrap_or_else(|x| x.into_inner());
                eng.set_error(&format!("启动自动风扇控制失败: {e}"));
                Err("自动风扇控制启动失败".to_string())
            }
        }
    }

    pub fn stop(&self) -> Result<String, String> {
        let _op = self.op.lock().unwrap_or_else(|x| x.into_inner());
        if !self.started.load(Ordering::SeqCst) && !self.running.load(Ordering::SeqCst) {
            return Ok("自动风扇控制没有在运行中".to_string());
        }
        self.started.store(false, Ordering::SeqCst);
        self.stop.store(true, Ordering::SeqCst);
        let handle = self.thread.lock().unwrap_or_else(|x| x.into_inner()).take();
        if let Some(h) = handle {
            let _ = h.join();
        }
        self.running.store(false, Ordering::SeqCst);

        let e = self.engine.lock().unwrap_or_else(|x| x.into_inner());
        if e.persist_learning {
            save_store_from(&e.adaptive_cpu, &e.adaptive_gpu);
        }
        Ok("自动风扇控制已停止".to_string())
    }

    /// 学习状态快照（未运行时也把界面配置同步进引擎，对齐 C# GetAdaptiveState）。
    pub fn adaptive_state(&self, cfg: &Config) -> AdaptiveFanStatus {
        let mut e = self.engine.lock().unwrap_or_else(|x| x.into_inner());
        sync_adaptive_config(cfg, &mut e);
        let a = &cfg.fan.adaptive;
        AdaptiveFanStatus {
            enabled: a.enabled,
            max_offset_rpm: a.max_offset_rpm,
            cpu: e.adaptive_cpu.snapshot(),
            gpu: e.adaptive_gpu.snapshot(),
        }
    }

    pub fn reset_adaptive(&self) {
        let mut e = self.engine.lock().unwrap_or_else(|x| x.into_inner());
        e.adaptive_cpu.reset();
        e.adaptive_gpu.reset();
        drop(e);
        clear_store();
    }

    /// 最近一拍实际施加的风扇字节（调试/CLI 用）。
    pub fn last_applied_bytes(&self) -> (i32, i32) {
        let e = self.engine.lock().unwrap_or_else(|x| x.into_inner());
        (e.applied_cpu_byte, e.applied_gpu_byte)
    }

    pub fn last_error_text(&self) -> String {
        let e = self.engine.lock().unwrap_or_else(|x| x.into_inner());
        e.last_error().to_string()
    }

    pub fn last_error_utc(&self) -> String {
        let e = self.engine.lock().unwrap_or_else(|x| x.into_inner());
        e.last_error_utc.clone()
    }

    /// (连续传感器失败次数, 写入失败次数)
    pub fn fail_stats(&self) -> (i32, i32) {
        let e = self.engine.lock().unwrap_or_else(|x| x.into_inner());
        (e.sensor_fail_streak, e.write_fail_count)
    }

    pub fn last_tick_unix(&self) -> i64 {
        let e = self.engine.lock().unwrap_or_else(|x| x.into_inner());
        e.last_tick_unix
    }
}

fn alpha_up_for(level: &str) -> f32 {
    match level {
        "low" => 0.60,
        "high" => 0.15,
        _ => ALPHA_UP_DEFAULT,
    }
}

fn alpha_down_for(level: &str) -> f32 {
    match level {
        "low" => 0.12,
        "high" => 0.03,
        _ => ALPHA_DOWN_DEFAULT,
    }
}

fn update_smoothed_temp(
    state: &mut FanState,
    raw_temp: f32,
    spike_filter: bool,
    alpha_up: f32,
    alpha_down: f32,
) -> f32 {
    if state.smoothed_temp < 0.0 {
        state.smoothed_temp = raw_temp;
    } else {
        let mut raw = raw_temp;
        if spike_filter {
            let lo = state.smoothed_temp - SPIKE_JUMP_C;
            let hi = state.smoothed_temp + SPIKE_JUMP_C;
            if raw < lo || raw > hi {
                raw = raw.clamp(lo, hi);
            }
        }
        let alpha = if raw > state.smoothed_temp {
            alpha_up
        } else {
            alpha_down
        };
        state.smoothed_temp = alpha * raw + (1.0 - alpha) * state.smoothed_temp;
    }
    state.smoothed_temp
}

fn sync_adaptive_config(cfg: &Config, e: &mut Engine) {
    let a = &cfg.fan.adaptive;
    e.persist_learning = a.persist_learning;
    let target = if a.target_temp <= 0 { 80 } else { a.target_temp };

    // 目标温度即稳态上限; 倾向只改变学习速度与试探幅度, 不改变上限
    let mut low = target - 10;
    let high = target;
    let (mut gain_up, mut gain_down, mut probe_step) = (130.0, 45.0, 30.0);
    let probe_interval = 75.0;
    match a.learn_mode.as_str() {
        "cool" => {
            gain_up = 200.0;
            gain_down = 25.0;
            probe_step = 15.0;
            low = target - 8;
        }
        "quiet" => {
            gain_up = 90.0;
            gain_down = 80.0;
            probe_step = 50.0;
            low = target - 14;
        }
        _ => {}
    }

    e.adaptive_cpu.configure(
        a.enabled,
        low as f64,
        high as f64,
        a.max_offset_rpm as f64,
        a.hard_limit_temp as f64,
        gain_up,
        gain_down,
        probe_step,
        probe_interval,
    );
    e.adaptive_gpu.configure(
        a.enabled,
        (low - 4) as f64,
        (high - 4) as f64,
        a.max_offset_rpm as f64,
        a.hard_limit_temp as f64,
        gain_up,
        gain_down,
        probe_step,
        probe_interval,
    );
}

/// 在原曲线目标上叠加学习修正; 开关关闭时原样返回
fn apply_adaptive(
    e: &mut Engine,
    a: &AdaptiveFanSection,
    temp: f64,
    kind: FanKind,
    curve_target_byte: i32,
) -> i32 {
    if !a.enabled {
        return curve_target_byte;
    }
    if temp >= a.hard_limit_temp as f64 {
        // 硬保护: 触顶直接满速 (该样本不参与学习)
        match kind {
            FanKind::Cpu => e.adaptive_cpu.report_offset(0.0),
            FanKind::Gpu => e.adaptive_gpu.report_offset(0.0),
        }
        return MAX_FAN_BYTE;
    }
    let curve_rpm = curve_target_byte as f64 * RPM_UNIT_DIVISOR;
    let offset = match kind {
        FanKind::Cpu => e.adaptive_cpu.get_offset_rpm(temp, curve_rpm),
        FanKind::Gpu => e.adaptive_gpu.get_offset_rpm(temp, curve_rpm),
    };
    match kind {
        FanKind::Cpu => e.adaptive_cpu.report_offset(offset),
        FanKind::Gpu => e.adaptive_gpu.report_offset(offset),
    }
    let target_byte = ((curve_rpm + offset) / RPM_UNIT_DIVISOR).round() as i32;
    target_byte.clamp(MIN_FAN_BYTE, MAX_FAN_BYTE)
}

fn feed_adaptive(
    e: &mut Engine,
    a: &AdaptiveFanSection,
    dt: f64,
    cpu_temp: f64,
    cpu_byte: i32,
    cpu_curve_byte: i32,
    gpu_temp: Option<f64>,
    gpu_byte: i32,
    gpu_curve_byte: i32,
) {
    if !a.enabled {
        return;
    }
    if cpu_byte >= 0 {
        e.adaptive_cpu.feed(
            dt,
            cpu_temp,
            cpu_byte as f64 * RPM_UNIT_DIVISOR,
            cpu_curve_byte as f64 * RPM_UNIT_DIVISOR,
        );
    }
    if let Some(gt) = gpu_temp {
        if gpu_byte >= 0 {
            e.adaptive_gpu.feed(
                dt,
                gt,
                gpu_byte as f64 * RPM_UNIT_DIVISOR,
                gpu_curve_byte as f64 * RPM_UNIT_DIVISOR,
            );
        }
    }
}

/// 当前风扇曲线插值（对齐 AutoFanControl.CalculateFanSpeed）
fn calculate_fan_speed(current_temp: f64, points: &[FanPoint]) -> i32 {
    if points.is_empty() {
        return 25;
    }
    let mut sorted: Vec<(i32, i32)> = points.iter().map(|p| (p.temp, p.speed)).collect();
    sorted.sort_by_key(|p| p.0);

    let first = sorted[0];
    let last = sorted[sorted.len() - 1];
    let target_rpm = if current_temp <= first.0 as f64 {
        first.1 as f64
    } else if current_temp >= last.0 as f64 {
        last.1 as f64
    } else {
        let mut val = first.1 as f64;
        for i in 0..sorted.len() - 1 {
            let (t1, s1) = sorted[i];
            let (t2, s2) = sorted[i + 1];
            if current_temp >= t1 as f64 && current_temp <= t2 as f64 {
                let span = (t2 - t1) as f64;
                let ratio = if span == 0.0 {
                    0.0
                } else {
                    (current_temp - t1 as f64) / span
                };
                val = s1 as f64 + (s2 as f64 - s1 as f64) * ratio;
                break;
            }
        }
        val
    };
    let target_byte = (target_rpm / RPM_UNIT_DIVISOR).round() as i32;
    target_byte.clamp(MIN_FAN_BYTE, MAX_FAN_BYTE)
}

/// 爬坡限速 + 写 EC。返回本拍最终字节（写失败时返回目标字节，与 C# 一致）。
fn process_and_apply_fan_speed(
    e: &mut Engine,
    kind: FanKind,
    target_speed_byte: i32,
    dt: f64,
    urgent: bool,
) -> i32 {
    {
        let st = &mut e.states[kind.idx()];
        if urgent {
            // 硬保护: 直接给到位, 跳过爬坡
            st.current_speed_byte = st.current_speed_byte.max(target_speed_byte as f64);
        } else if st.current_speed_byte < 0.0 {
            st.current_speed_byte = target_speed_byte as f64;
        } else {
            let diff = target_speed_byte as f64 - st.current_speed_byte;
            if diff > 0.0 {
                st.current_speed_byte += diff.min(MAX_RAMP_UP_BYTE_PER_SEC * dt);
            } else if diff < 0.0 {
                st.current_speed_byte -= (-diff).min(MAX_RAMP_DOWN_BYTE_PER_SEC * dt);
            }
        }
    }

    let final_speed_byte = (e.states[kind.idx()].current_speed_byte.round() as i32)
        .clamp(MIN_FAN_BYTE, MAX_FAN_BYTE);
    if final_speed_byte == e.states[kind.idx()].last_applied_byte {
        return final_speed_byte;
    }

    let write_result = match ec::global() {
        Ok(ec) => match kind {
            FanKind::Cpu => ec.set_cpu_fan_byte(final_speed_byte as u8),
            FanKind::Gpu => ec.set_gpu_fan_byte(final_speed_byte as u8),
        },
        Err(err) => Err(err),
    };
    match write_result {
        Ok(()) => {
            e.write_fail_count = 0;
            eprintln!(
                "[autofan] {} Temp: {:.1}°C | Fan Applied: {} RPM",
                kind.label(),
                e.states[kind.idx()].smoothed_temp,
                final_speed_byte * 100
            );
        }
        Err(err) => {
            e.write_fail_count += 1;
            e.states[kind.idx()].last_applied_byte = -1;
            let msg = format!("写入 {} 风扇转速失败: {err}", kind.label());
            e.set_error(&msg);
            return final_speed_byte;
        }
    }

    e.states[kind.idx()].last_applied_byte = final_speed_byte;
    final_speed_byte
}

fn persist_adaptive_if_due(e: &mut Engine, a: &AdaptiveFanSection) {
    if !a.persist_learning {
        return;
    }
    let now = e.clock.elapsed().as_secs_f64();
    if now - e.last_persist_seconds < ADAPTIVE_PERSIST_INTERVAL_SECONDS {
        return;
    }
    e.last_persist_seconds = now;
    save_store_from(&e.adaptive_cpu, &e.adaptive_gpu);
}

fn handle_sensor_fail(e: &mut Engine, reason: &str) {
    e.sensor_fail_streak += 1;
    if e.sensor_fail_streak == 1 {
        return;
    }
    if e.sensor_fail_streak >= 3 {
        let msg = format!(
            "{reason}（连续 {} 次）；风扇保持上一有效控制目标",
            e.sensor_fail_streak
        );
        e.set_error(&msg);
    }
}

/// 单拍控制（对齐 AutoFanControl.ControlLoop 循环体）。
fn control_tick(engine: &Mutex<Engine>, get_cfg: &ConfigGetter) -> Result<(), String> {
    let cfg = get_cfg();
    let adaptive_cfg = &cfg.fan.adaptive;

    // 1) CPU 温度（EC 优先）：TSR6（EC 热电偶）不可用时退回 EC CPUThermometer（方法 22）
    let raw_cpu_temp: f64 = match ec::global() {
        Ok(ec) => {
            let t = ec.tsr_temps().0;
            if t > 0 {
                t as f64
            } else {
                match firmware::get_cpu_thermometer() {
                    Ok(v) if v > 0 && v < 150 => v as f64,
                    _ => {
                        let mut e = engine.lock().unwrap_or_else(|x| x.into_inner());
                        handle_sensor_fail(&mut e, "CPU 温度读取失败");
                        return Ok(());
                    }
                }
            }
        }
        Err(_) => {
            let mut e = engine.lock().unwrap_or_else(|x| x.into_inner());
            handle_sensor_fail(&mut e, "CPU 温度读取失败");
            return Ok(());
        }
    };
    if raw_cpu_temp <= 0.0 || raw_cpu_temp >= 150.0 {
        let mut e = engine.lock().unwrap_or_else(|x| x.into_inner());
        handle_sensor_fail(&mut e, &format!("CPU 温度读数异常 ({raw_cpu_temp:.1}℃)"));
        return Ok(());
    }

    // 2) GPU 温度：NVML
    let raw_gpu_temp: Option<f64> = nvml::global()
        .ok()
        .and_then(|n| n.temperature(0).ok())
        .map(|v| v as f64)
        .filter(|v| *v > 0.0 && *v < 150.0);

    let alpha_up = alpha_up_for(&adaptive_cfg.smooth_level);
    let alpha_down = alpha_down_for(&adaptive_cfg.smooth_level);

    let mut e = engine.lock().unwrap_or_else(|x| x.into_inner());
    e.sensor_fail_streak = 0;

    let smoothed_cpu = update_smoothed_temp(
        &mut e.states[FanKind::Cpu.idx()],
        raw_cpu_temp as f32,
        adaptive_cfg.spike_filter,
        alpha_up,
        alpha_down,
    );
    let smoothed_gpu: Option<f32> = raw_gpu_temp.map(|t| {
        update_smoothed_temp(
            &mut e.states[FanKind::Gpu.idx()],
            t as f32,
            adaptive_cfg.spike_filter,
            alpha_up,
            alpha_down,
        )
    });

    let dt = e.tick_delta();
    sync_adaptive_config(&cfg, &mut e);

    // 硬保护要立刻满速
    let cpu_hard_limit = adaptive_cfg.enabled && smoothed_cpu >= adaptive_cfg.hard_limit_temp as f32;
    let gpu_hard_limit = adaptive_cfg.enabled
        && smoothed_gpu.map_or(false, |t| t >= adaptive_cfg.hard_limit_temp as f32);

    let (cpu_points, gpu_points): (&[FanPoint], &[FanPoint]) = match cfg.active_fan_profile_ref() {
        Some(p) => (&p.cpu_fan_curve, &p.gpu_fan_curve),
        None => (&[], &[]),
    };
    let curve_cpu_byte = calculate_fan_speed(smoothed_cpu as f64, cpu_points);
    let mut applied_cpu_target: i32;
    let mut applied_gpu_target: i32 = -1;
    let mut curve_cpu_target = curve_cpu_byte;
    let mut curve_gpu_target = -1;

    if cfg.fan.fan_curve_merge {
        let target_byte = match smoothed_gpu {
            Some(gt) => curve_cpu_byte.max(calculate_fan_speed(gt as f64, gpu_points)),
            None => curve_cpu_byte,
        };
        curve_cpu_target = target_byte;
        curve_gpu_target = target_byte;
        applied_cpu_target =
            apply_adaptive(&mut e, adaptive_cfg, smoothed_cpu as f64, FanKind::Cpu, target_byte);
        // 合并模式：两个风扇目标值必须完全相同
        applied_gpu_target = if smoothed_gpu.is_some() {
            applied_cpu_target
        } else {
            target_byte
        };
    } else {
        applied_cpu_target = apply_adaptive(
            &mut e,
            adaptive_cfg,
            smoothed_cpu as f64,
            FanKind::Cpu,
            curve_cpu_byte,
        );
        if let Some(gt) = smoothed_gpu {
            let curve_gpu_byte = calculate_fan_speed(gt as f64, gpu_points);
            curve_cpu_target = curve_cpu_byte.max(
                (curve_gpu_byte as f64 * SHARED_HEAT_PIPE_SYNC_RATIO) as i32,
            );
            curve_gpu_target = curve_gpu_byte.max(
                (curve_cpu_byte as f64 * SHARED_HEAT_PIPE_SYNC_RATIO) as i32,
            );
            applied_cpu_target = apply_adaptive(
                &mut e,
                adaptive_cfg,
                smoothed_cpu as f64,
                FanKind::Cpu,
                curve_cpu_target,
            );
            applied_gpu_target = apply_adaptive(
                &mut e,
                adaptive_cfg,
                gt as f64,
                FanKind::Gpu,
                curve_gpu_target,
            );
        }
    }

    let applied_cpu_byte = process_and_apply_fan_speed(
        &mut e,
        FanKind::Cpu,
        applied_cpu_target,
        dt,
        cpu_hard_limit,
    );
    let applied_gpu_byte = if applied_gpu_target >= 0 {
        process_and_apply_fan_speed(&mut e, FanKind::Gpu, applied_gpu_target, dt, gpu_hard_limit)
    } else {
        -1
    };

    e.applied_cpu_byte = applied_cpu_byte;
    e.applied_gpu_byte = applied_gpu_byte;
    e.last_tick_unix = win::now_unix_ms() / 1000;
    if !e.last_error.is_empty() && e.write_fail_count == 0 && e.sensor_fail_streak == 0 {
        e.last_error.clear();
        e.last_error_utc.clear();
    }

    feed_adaptive(
        &mut e,
        adaptive_cfg,
        dt,
        smoothed_cpu as f64,
        applied_cpu_byte,
        curve_cpu_target,
        smoothed_gpu.map(|v| v as f64),
        applied_gpu_byte,
        curve_gpu_target,
    );
    persist_adaptive_if_due(&mut e, adaptive_cfg);
    Ok(())
}

fn control_loop(
    engine: Arc<Mutex<Engine>>,
    running: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    get_cfg: Arc<ConfigGetter>,
) {
    running.store(true, Ordering::SeqCst);
    eprintln!("[autofan] Auto Fan Control started with Cross-Cooling Algorithm.");
    while !stop.load(Ordering::SeqCst) {
        if let Err(e) = control_tick(&engine, get_cfg.as_ref()) {
            eprintln!("[autofan] ControlLoop Error: {e}");
            std::thread::sleep(Duration::from_millis(2000));
            continue;
        }
        // 1s 间隔（可被 stop 打断）
        let deadline = Instant::now() + Duration::from_millis(INTERVAL_MS);
        while Instant::now() < deadline {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    running.store(false, Ordering::SeqCst);
    eprintln!("[autofan] Auto Fan Control stopped.");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curve_interpolation() {
        let pts = vec![
            FanPoint { temp: 30, speed: 1500 },
            FanPoint { temp: 80, speed: 3300 },
        ];
        assert_eq!(calculate_fan_speed(20.0, &pts), 15);
        assert_eq!(calculate_fan_speed(55.0, &pts), 24);
        assert_eq!(calculate_fan_speed(90.0, &pts), 33);
        assert_eq!(calculate_fan_speed(50.0, &[]), 25);
    }

    #[test]
    fn learns_up_when_hot() {
        let mut c = AdaptiveFanCurve::new();
        c.configure(true, 72.0, 82.0, 1200.0, 93.0, 130.0, 45.0, 30.0, 75.0);

        // 稳态 88℃（> targetHigh+1），施加 3000 RPM 曲线 3000 RPM，持续 60s
        let mut applied = 3000.0;
        for _ in 0..70 {
            c.feed(1.0, 88.0, applied, 3000.0);
            let off = c.get_offset_rpm(88.0, 3000.0);
            if off > 0.0 {
                applied = 3000.0 + off;
            }
        }
        let off = c.get_offset_rpm(88.0, 3000.0);
        assert!(off > 0.0, "expected positive offset after steady overheat, got {off}");
        let snap = c.snapshot();
        assert!(snap.learned_bin_count >= 1);
        assert!(snap.total_samples >= 1);
        assert!(!snap.last_update_utc.is_empty());
        assert!(snap.bins.iter().any(|b| b.samples > 0 && b.rpm > 3000));
        // 派生箱 Samples=0 不计入已学箱数
        let learned = snap.bins.iter().filter(|b| b.samples > 0).count() as i32;
        assert_eq!(snap.learned_bin_count, learned);
    }

    #[test]
    fn import_export_and_offset() {
        let mut c = AdaptiveFanCurve::new();
        c.configure(true, 72.0, 82.0, 1200.0, 93.0, 130.0, 45.0, 30.0, 75.0);
        c.import_bins(&[
            LearnedBin { temp: 47, rpm: 2000, samples: 5 }, // idx 3 (center 47)
            LearnedBin { temp: 53, rpm: 3000, samples: 0 }, // idx 6 派生箱
        ]);
        let off = c.get_offset_rpm(47.0, 1800.0);
        assert!((off - 200.0).abs() < 1e-6, "offset={off}");
        // 派生箱样本数按邻箱补齐（不会因 Samples=0 被过滤）
        let off_derived = c.get_offset_rpm(53.0, 3000.0);
        assert!((off_derived - 0.0).abs() < 1e-6, "derived offset={off_derived}");
        // 距离超过 10℃ 不外推
        assert_eq!(c.get_offset_rpm(80.0, 3000.0), 0.0);

        let bins = c.export_bins();
        assert_eq!(bins.len(), 2);
        assert_eq!(bins[0].samples, 5);
        assert_eq!(bins[1].samples, 0);

        c.reset();
        assert_eq!(c.export_bins().len(), 0);
        assert_eq!(c.get_offset_rpm(47.0, 1800.0), 0.0);
    }
}
