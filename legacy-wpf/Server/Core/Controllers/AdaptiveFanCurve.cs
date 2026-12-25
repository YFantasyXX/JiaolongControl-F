using System;
using System.Collections.Generic;

namespace JiaoLongControl.Server.Core.Controllers;

/// <summary>学习结果分箱 (温度 / 该温度下压住目标带所需转速 / 样本数), 用于落盘与前端展示</summary>
public sealed class LearnedBin
{
    public int Temp { get; set; }
    public int Rpm { get; set; }
    public int Samples { get; set; }
}

/// <summary>前端展示用的学习状态快照</summary>
public sealed class AdaptiveFanState
{
    public bool Enabled { get; set; }
    public int TargetLow { get; set; }
    public int TargetHigh { get; set; }
    public int MaxOffsetRpm { get; set; }
    public int HardLimitTemp { get; set; }
    public List<LearnedBin> Bins { get; set; } = new();
    public int LearnedBinCount { get; set; }
    public int TotalSamples { get; set; }
    public string LastUpdateUtc { get; set; } = "";
    /// <summary>0~100: 学习成熟度 (按已学分箱的样本量估算)</summary>
    public int Maturity { get; set; }
    /// <summary>当前生效的修正量 (RPM), 正=加转, 负=降噪; 仅在控制循环运行时刷新</summary>
    public int CurrentOffsetRpm { get; set; }
}

/// <summary>AutoFanControl.GetAdaptiveState 的返回体</summary>
public sealed class AdaptiveFanStatus
{
    public bool Enabled { get; set; }
    public int MaxOffsetRpm { get; set; }
    public AdaptiveFanState Cpu { get; set; } = new();
    public AdaptiveFanState Gpu { get; set; } = new();
}

/// <summary>
/// 自适应学习风扇曲线 (单风扇实例)。
///
/// 设计要点:
/// 1. 不改写用户曲线: 只在原曲线结果上叠加一个"学到的修正量", 关掉开关即完全恢复原行为。
/// 2. 闭环依据: 稳态下温度仍高于目标带上限 = 该温度点转速不足; 低于下限 = 转速过剩可降噪;
///    在带内 = 当前转速刚好够用, 于是低频试探性微降, 逐步逼近"守住目标带的最低转速"。
/// 3. 安全边界: 只有稳态样本参与学习; 过温 / 已满速 / 已最低速时不学习; 修正量双向限幅。
/// </summary>
public sealed class AdaptiveFanCurve
{
    public const double BinStartTemp = 40.0;
    public const double BinWidth = 2.0;
    public const int BinCount = 38;            // 40~116℃, 每 2℃ 一个分箱 (覆盖硬保护调高后的极端区间)

    private const double SteadyWindowSeconds = 15.0;   // 判稳窗口长度
    private const double SteadyTempRangeC = 1.5;       // 窗口内温度极差在此内视为稳态
    private const double SteadyDriftC = 0.75;          // 窗口首尾温差上限: 滤掉升温途中的"假稳态"
    private const double SteadyMinHoldSeconds = 30.0;  // 稳态持续多久后才允许学习
    private const double LearnIntervalSeconds = 4.0;   // 两次学习的最小间隔
    private const double ProbeBlockSeconds = 180.0;    // 过温回补后暂停试探的时长
    private const int ProbeMaxPenalty = 3;             // 该温度点被过温回补 N 次后停止试探 (视为已收敛)

    private const double MaxStepUpRpm = 200.0;         // 单次上调上限 (过热回补要快)
    private const double MaxStepDownRpm = 70.0;        // 单次下调上限 (降噪要慢)
    private const double BandHysteresisC = 1.0;        // 目标带边界迟滞, 防止边界抖动反复学习

    // 热惯性比控制周期大一个数量级: 加转后温度要 15~30s 才响应完。
    // 若每 4s 就再加一拍, 温度还没动就已经连加 5 次, 必然冲过目标带再慢慢回落 ——
    // 这是自适应曲线最容易出现的"过冲+振荡", 靠静默期而不是靠调小步长来治。
    private const double UpSettleSeconds = 20.0;       // 轻微过热: 等 20s 看热响应
    private const double UpSettleUrgentSeconds = 8.0;  // 明显过热 (err≥5℃): 8s 就可再补
    private const double UrgentErrC = 5.0;
    private const double DownSettleSeconds = 12.0;     // 降温同理, 但要更快收敛所以静默期短一些

    private const int MinSamplesForOutput = 1;         // 学过 1 次即参与输出 (派生箱 Samples=0 仍不输出)
    private const double DerivedBinStepRpm = 30.0;     // 邻箱派生值: 每 2℃ 约 30 RPM 的斜率
    private const double MaxBinSlopeRpm = 500.0;       // 相邻已学箱的最大转速差, 防止曲线长锯齿
    private const double MaxUsefulDistanceC = 10.0;    // 单侧外推的最大可信距离
    private const int ConfidenceFullSamples = 20;

    private const double MinOutputRpm = 1200.0;
    private const double MaxOutputRpm = 6800.0;

    private double _gainUp = GainUpRpmPerCDefault;
    private double _gainDown = GainDownRpmPerCDefault;
    private double _probeStep = ProbeStepRpmDefault;
    private double _probeInterval = ProbeIntervalSecondsDefault;

    private const double GainUpRpmPerCDefault = 130.0;
    private const double GainDownRpmPerCDefault = 45.0;
    private const double ProbeStepRpmDefault = 30.0;
    private const double ProbeIntervalSecondsDefault = 75.0;

    private readonly object _gate = new();
    private readonly double[] _requiredRpm = new double[BinCount];
    private readonly int[] _samples = new int[BinCount];
    private readonly double[] _probeBlockUntil = new double[BinCount];
    private readonly int[] _probePenalty = new int[BinCount];
    /// <summary>每个分箱各自的上次试探时刻: 用单一时间戳会让温度在几箱之间游走时探测速率被摊薄</summary>
    private readonly double[] _lastProbeAt = new double[BinCount];
    private readonly Queue<(double T, double Temp)> _window = new();

    private string _configKey = "";

    private double _now;
    private double _steadySince = -1;
    private double _lastLearnAt = double.NegativeInfinity;
    private double _lastUpAt = double.NegativeInfinity;
    private double _lastDownAt = double.NegativeInfinity;

    public AdaptiveFanCurve()
    {
        Array.Fill(_requiredRpm, double.NaN);
        Array.Fill(_lastProbeAt, double.NegativeInfinity);
    }

    public bool Enabled { get; private set; }
    public double TargetLow { get; private set; } = 72;
    public double TargetHigh { get; private set; } = 82;
    public double MaxOffsetRpm { get; private set; } = 1200;
    public double HardLimitTemp { get; private set; } = 93;
    public DateTime LastUpdateUtc { get; private set; } = DateTime.MinValue;
    public int CurrentOffsetRpm { get; private set; }

    public void Configure(bool enabled, double targetLow, double targetHigh, double maxOffsetRpm,
        double hardLimitTemp, double gainUp = GainUpRpmPerCDefault,
        double gainDown = GainDownRpmPerCDefault, double probeStep = ProbeStepRpmDefault,
        double probeInterval = ProbeIntervalSecondsDefault)
    {
        if (targetHigh < targetLow + 2) targetHigh = targetLow + 2;
        lock (_gate)
        {
            Enabled = enabled;
            TargetLow = targetLow;
            TargetHigh = targetHigh;
            MaxOffsetRpm = Math.Max(0, maxOffsetRpm);
            HardLimitTemp = hardLimitTemp;
            _gainUp = Math.Max(1, gainUp);
            _gainDown = Math.Max(1, gainDown);
            _probeStep = Math.Max(5, probeStep);
            _probeInterval = Math.Max(10, probeInterval);

            // 目标带/倾向/增益变了, 就重新给试探机会: 否则 _probePenalty 一路累积到上限后,
            // 用户把"偏静音"改成"偏散热"也不会再有新的试探降噪, 曲线看起来像死掉了。
            string key = $"{enabled}|{TargetLow:F1}|{TargetHigh:F1}|{MaxOffsetRpm:F0}|" +
                         $"{HardLimitTemp:F1}|{_gainUp:F0}|{_gainDown:F0}|{_probeStep:F0}|{_probeInterval:F0}";
            if (key != _configKey)
            {
                _configKey = key;
                Array.Clear(_probePenalty, 0, _probePenalty.Length);
                Array.Fill(_lastProbeAt, double.NegativeInfinity);
            }
        }
    }

    /// <summary>
    /// 每控制周期调用一次: 采样 + 稳态判定 + 学习。
    /// <paramref name="appliedRpm"/> 是实际写入风扇的转速 (含学习偏移), 仅用于"已满速/已最低速"判断;
    /// <paramref name="curveRpm"/> 是该温度下的原始曲线值, 作为学习值的起点 ——
    /// 用实际转速当起点会让学习值包含自己产生的偏移, 形成"越加越高"的正反馈, 必须用曲线值。
    /// </summary>
    public void Feed(double dtSeconds, double temp, double appliedRpm, double curveRpm = 0)
    {
        if (double.IsNaN(temp) || temp <= 0 || temp >= 150) return;
        if (double.IsNaN(appliedRpm) || appliedRpm <= 0) appliedRpm = MinOutputRpm;
        if (double.IsNaN(curveRpm) || curveRpm <= 0) curveRpm = appliedRpm;

        lock (_gate)
        {
            _now += Math.Clamp(dtSeconds, 0.05, 5.0);

            _window.Enqueue((_now, temp));
            while (_window.Count > 1 && _now - _window.Peek().T > SteadyWindowSeconds)
                _window.Dequeue();

            if (!Enabled)
            {
                _window.Clear();   // 关闭期间的温度不参与判稳, 否则重开瞬间会拿旧样本"秒判稳态"
                _steadySince = -1;
                return;
            }

            if (_window.Count < 8) return;

            double min = double.MaxValue, max = double.MinValue;
            foreach (var sample in _window)
            {
                if (sample.Temp < min) min = sample.Temp;
                if (sample.Temp > max) max = sample.Temp;
            }

            if (max - min > SteadyTempRangeC)
            {
                _steadySince = -1;
                return;
            }

            // 首尾温差检查: 升温途中短暂停留 (温度仍在缓慢爬升) 不算稳态, 否则会学到偏低的需求转速
            if (Math.Abs(temp - _window.Peek().Temp) > SteadyDriftC)
            {
                _steadySince = -1;
                return;
            }

            if (_steadySince < 0) _steadySince = _window.Peek().T;
            if (_now - _steadySince < SteadyMinHoldSeconds) return;

            // 过温样本不参与学习: 此时应该由硬保护直接满速, 学不到有效信息
            if (temp >= HardLimitTemp) return;

            int idx = ToIndex(temp);
            if (idx < 0) return;
            if (_now - _lastLearnAt < LearnIntervalSeconds) return;

            double delta;
            if (temp > TargetHigh + BandHysteresisC)
            {
                if (appliedRpm >= MaxOutputRpm - 1) return;   // 已满速, 再学无意义
                double err = Math.Min(temp - TargetHigh, 10.0);
                // 上一次加转的热响应还没走完就别再加 —— 否则一路加到过冲
                double settle = err >= UrgentErrC ? UpSettleUrgentSeconds : UpSettleSeconds;
                if (_now - _lastUpAt < settle) return;
                delta = Math.Min(MaxStepUpRpm, _gainUp * err);
                _probeBlockUntil[idx] = _now + ProbeBlockSeconds;
                _lastUpAt = _now;
            }
            else if (temp < TargetLow - BandHysteresisC)
            {
                if (appliedRpm <= MinOutputRpm + 1) return;   // 已最低速
                if (_now - _lastDownAt < DownSettleSeconds) return;
                double err = Math.Min(TargetLow - temp, 8.0);
                delta = -Math.Min(MaxStepDownRpm, _gainDown * err);
                _lastDownAt = _now;
            }
            else
            {
                // 带内: 低频试探性微降, 逼近守住目标带的最低转速 (降噪)
                if (_now - _lastProbeAt[idx] < _probeInterval) return;
                if (_now < _probeBlockUntil[idx]) return;
                if (appliedRpm <= MinOutputRpm + 1) return;
                if (_probePenalty[idx] >= ProbeMaxPenalty) return;   // 该点已反复顶到上限, 停止试探
                delta = -_probeStep / (1 + _probePenalty[idx]);
                _lastProbeAt[idx] = _now;
            }

            _lastLearnAt = _now;
            ApplyDelta(idx, curveRpm, delta);
            LastUpdateUtc = DateTime.UtcNow;
        }
    }

    /// <summary>返回应叠加到原曲线结果上的转速修正 (RPM)</summary>
    public double GetOffsetRpm(double temp, double curveRpm)
    {
        double offset = ComputeOffset(temp, curveRpm);
        CurrentOffsetRpm = (int)Math.Round(offset);
        return offset;
    }

    private double ComputeOffset(double temp, double curveRpm)
    {
        if (!Enabled || MaxOffsetRpm <= 0) return 0;
        if (double.IsNaN(temp) || double.IsNaN(curveRpm) || curveRpm <= 0) return 0;

        double offset;
        lock (_gate)
        {
            if (!TryInterpolate(temp, out double required, out int samples)) return 0;
            if (samples < MinSamplesForOutput) return 0;
            offset = required - curveRpm;
        }

        offset = Math.Clamp(offset, -MaxOffsetRpm, MaxOffsetRpm);
        double finalRpm = Math.Clamp(curveRpm + offset, MinOutputRpm, MaxOutputRpm);
        return finalRpm - curveRpm;
    }

    /// <summary>控制循环应用后回写, 供前端展示当前修正量</summary>
    public void ReportOffset(double offsetRpm)
    {
        CurrentOffsetRpm = (int)Math.Round(offsetRpm);
    }

    public void Reset()
    {
        lock (_gate)
        {
            Array.Fill(_requiredRpm, double.NaN);
            Array.Clear(_samples, 0, _samples.Length);
            Array.Clear(_probeBlockUntil, 0, _probeBlockUntil.Length);
            Array.Clear(_probePenalty, 0, _probePenalty.Length);
            Array.Fill(_lastProbeAt, double.NegativeInfinity);
            _window.Clear();
            _now = 0;
            _steadySince = -1;
            _lastLearnAt = double.NegativeInfinity;
            _lastUpAt = double.NegativeInfinity;
            _lastDownAt = double.NegativeInfinity;
            LastUpdateUtc = DateTime.MinValue;
            CurrentOffsetRpm = 0;
        }
    }

    public List<LearnedBin> ExportBins()
    {
        var bins = new List<LearnedBin>();
        lock (_gate)
        {
            for (int i = 0; i < BinCount; i++)
            {
                if (double.IsNaN(_requiredRpm[i])) continue;
                bins.Add(new LearnedBin
                {
                    Temp = (int)Math.Round(BinCenter(i)),
                    Rpm = (int)Math.Round(_requiredRpm[i]),
                    Samples = _samples[i],
                });
            }
        }
        return bins;
    }

    public void ImportBins(IEnumerable<LearnedBin>? bins)
    {
        if (bins == null) return;
        lock (_gate)
        {
            foreach (var bin in bins)
            {
                int idx = ToIndex(bin.Temp);
                if (idx < 0) continue;
                if (bin.Rpm <= 0) continue;

                // Samples=0 的是"派生箱" (只为插值连续, 由邻箱推算出来的)。
                // 旧实现把它 clamp 到 1, 重启后派生值被当成真实学过的样本:
                // 已学箱数虚高、邻箱不再随学习更新、曲线被固化成推算值。必须保持 0。
                if (bin.Samples <= 0)
                {
                    if (_samples[idx] == 0)
                        _requiredRpm[idx] = Math.Clamp(bin.Rpm, MinOutputRpm, MaxOutputRpm);
                    continue;
                }

                _requiredRpm[idx] = Math.Clamp(bin.Rpm, MinOutputRpm, MaxOutputRpm);
                _samples[idx] = Math.Clamp(bin.Samples, 1, 9999);
            }
        }
    }

    public AdaptiveFanState Snapshot()
    {
        // 先取局部值: 对象初始化器里写 Enabled = Enabled 这类同名赋值容易产生歧义
        bool enabled = Enabled;
        int targetLow = (int)Math.Round(TargetLow);
        int targetHigh = (int)Math.Round(TargetHigh);
        int maxOffset = (int)Math.Round(MaxOffsetRpm);
        int hardLimit = (int)Math.Round(HardLimitTemp);
        int currentOffset = CurrentOffsetRpm;
        var updated = LastUpdateUtc;

        var state = new AdaptiveFanState
        {
            Enabled = enabled,
            TargetLow = targetLow,
            TargetHigh = targetHigh,
            MaxOffsetRpm = maxOffset,
            HardLimitTemp = hardLimit,
            CurrentOffsetRpm = currentOffset,
            // 内部存 UTC, 展示给用户必须转本地时区, 否则会显示成 UTC 时间(比北京时间慢 8 小时)
            LastUpdateUtc = updated == DateTime.MinValue
                ? ""
                : updated.ToLocalTime().ToString("yyyy-MM-dd HH:mm:ss"),
        };

        int learned = 0, total = 0, mature = 0;
        lock (_gate)
        {
            for (int i = 0; i < BinCount; i++)
            {
                if (double.IsNaN(_requiredRpm[i])) continue;
                // Bins 里同时包含"派生箱"(Samples=0, 只为插值连续), 供前端画曲线用;
                // 但已学箱数/成熟度只统计真正采样过的箱, 否则会虚高
                if (_samples[i] > 0)
                {
                    learned++;
                    total += _samples[i];
                    mature += Math.Min(_samples[i], ConfidenceFullSamples);
                }
                state.Bins.Add(new LearnedBin
                {
                    Temp = (int)Math.Round(BinCenter(i)),
                    Rpm = (int)Math.Round(_requiredRpm[i]),
                    Samples = _samples[i],
                });
            }
        }

        state.LearnedBinCount = learned;
        state.TotalSamples = total;
        state.Maturity = learned == 0
            ? 0
            : (int)Math.Round(100.0 * mature / (learned * (double)ConfidenceFullSamples));
        return state;
    }

    private void ApplyDelta(int idx, double curveRpm, double delta)
    {
        if (delta > 0) _probePenalty[idx] = Math.Min(_probePenalty[idx] + 1, 99);

        // 首次学习该箱时以曲线值为起点 (而不是已经带上自身偏移的实际转速)
        double baseRpm = double.IsNaN(_requiredRpm[idx]) ? curveRpm : _requiredRpm[idx];
        _requiredRpm[idx] = Math.Clamp(baseRpm + delta, MinOutputRpm, MaxOutputRpm);
        _samples[idx] = Math.Min(_samples[idx] + 1, 9999);

        // 斜率约束: 相隔 2℃ 的两个已学箱不该差出几百上千转, 否则插值会画出锯齿,
        // 也会让控制环在相邻温度间来回蹦。约束上下界取两侧已学邻箱的交集。
        double lower = MinOutputRpm, upper = MaxOutputRpm;
        if (idx > 0 && _samples[idx - 1] > 0)
        {
            lower = Math.Max(lower, _requiredRpm[idx - 1] - MaxBinSlopeRpm);
            upper = Math.Min(upper, _requiredRpm[idx - 1] + MaxBinSlopeRpm);
        }
        if (idx < BinCount - 1 && _samples[idx + 1] > 0)
        {
            lower = Math.Max(lower, _requiredRpm[idx + 1] - MaxBinSlopeRpm);
            upper = Math.Min(upper, _requiredRpm[idx + 1] + MaxBinSlopeRpm);
        }
        // 两侧邻箱本身矛盾时 (lower > upper) 不做夹逼, 否则 Math.Clamp 会抛异常
        if (lower <= upper)
            _requiredRpm[idx] = Math.Clamp(_requiredRpm[idx], lower, upper);

        // 邻箱仅在"未学"时按曲线斜率补一个派生值, 目的只是让插值在温度轴上连续:
        // 不写样本数 (不参与独立输出), 也绝不推动已经学过的邻箱 ——
        // 否则每次学习都往邻箱加减一半, 邻箱会被反复带跑偏, 曲线越学越歪。
        if (idx > 0 && double.IsNaN(_requiredRpm[idx - 1]))
        {
            _requiredRpm[idx - 1] = Math.Clamp(_requiredRpm[idx] - DerivedBinStepRpm,
                MinOutputRpm, MaxOutputRpm);
            _samples[idx - 1] = 0;
        }
        if (idx < BinCount - 1 && double.IsNaN(_requiredRpm[idx + 1]))
        {
            _requiredRpm[idx + 1] = Math.Clamp(_requiredRpm[idx] + DerivedBinStepRpm,
                MinOutputRpm, MaxOutputRpm);
            _samples[idx + 1] = 0;
        }

        // 局部单调化: 只修正派生值, 学到的值不动 (温度更高的箱不应比更低的更省转速)
        if (idx > 0 && _samples[idx - 1] == 0 && !double.IsNaN(_requiredRpm[idx - 1]))
            _requiredRpm[idx - 1] = Math.Min(_requiredRpm[idx - 1], _requiredRpm[idx]);
        if (idx < BinCount - 1 && _samples[idx + 1] == 0 && !double.IsNaN(_requiredRpm[idx + 1]))
            _requiredRpm[idx + 1] = Math.Max(_requiredRpm[idx + 1], _requiredRpm[idx]);
    }

    private bool TryInterpolate(double temp, out double rpm, out int samples)
    {
        rpm = 0;
        samples = 0;

        double pos = (temp - BinStartTemp) / BinWidth;
        int lo = (int)Math.Floor(pos);
        int hi = lo + 1;
        bool hasLo = lo >= 0 && lo < BinCount && !double.IsNaN(_requiredRpm[lo]);
        bool hasHi = hi >= 0 && hi < BinCount && !double.IsNaN(_requiredRpm[hi]);
        double ratio = Math.Clamp(pos - lo, 0, 1);

        if (hasLo && hasHi)
        {
            rpm = _requiredRpm[lo] + (_requiredRpm[hi] - _requiredRpm[lo]) * ratio;
            // 传播写入的相邻分箱样本数为 0, 直接插值会把可信度稀释到阈值以下;
            // 因此每侧缺失样本时用另一侧补齐, 再按位置插值
            int sampleLo = _samples[lo] > 0 ? _samples[lo] : _samples[hi];
            int sampleHi = _samples[hi] > 0 ? _samples[hi] : _samples[lo];
            samples = (int)Math.Round(sampleLo + (sampleHi - sampleLo) * ratio);
            return true;
        }

        if (hasLo && Math.Abs(temp - BinCenter(lo)) <= MaxUsefulDistanceC)
        {
            rpm = _requiredRpm[lo];
            samples = _samples[lo];
            return true;
        }

        if (hasHi && Math.Abs(temp - BinCenter(hi)) <= MaxUsefulDistanceC)
        {
            rpm = _requiredRpm[hi];
            samples = _samples[hi];
            return true;
        }

        return false;
    }

    private static double BinCenter(int idx) => BinStartTemp + (idx + 0.5) * BinWidth;

    private static int ToIndex(double temp)
    {
        if (double.IsNaN(temp)) return -1;
        int idx = (int)Math.Floor((temp - BinStartTemp) / BinWidth);
        return idx < 0 || idx >= BinCount ? -1 : idx;
    }
}
