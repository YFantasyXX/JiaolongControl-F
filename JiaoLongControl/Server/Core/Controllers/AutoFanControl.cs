using System.Diagnostics;
using System.Runtime.InteropServices;
using JiaoLongControl.Server.Core.Models;
using JiaoLongControl.Server.Core.Utils;
using JiaoLongControl.Server.Interop;

namespace JiaoLongControl.Server.Core.Controllers;

public enum FanType
{
    CPU,
    GPU
}

[ComVisible(true)]
[ClassInterface(ClassInterfaceType.AutoDual)]
public class AutoFanControl : IDisposable
{
    private const int IntervalMs = 1000;

    private const int RPM_UNIT_DIVISOR = 100; // 1 unit = 100 RPM
    private const int MAX_FAN_BYTE = 68;      // 68 * 100 = 6800 RPM
    private const int MIN_FAN_BYTE = 0;       // 0 RPM

    // 温度 EMA 系数, 由配置的平滑等级覆盖 (见 AlphasForLevel)。这里是 medium 档的默认值。
    private const float AlphaUpDefault = 0.35f;
    private const float AlphaDownDefault = 0.05f;

    /// <summary>单次采样跳变超过这个幅度视为异常跳点 (传感器抖动/瞬时假读), 限幅后才进平滑器</summary>
    private const float SpikeJumpC = 12.0f;

    private const double MaxRampUpRpmPerSec = 800.0;
    private const double MaxRampDownRpmPerSec = 150.0;
    private const double MaxRampUpBytePerSec = MaxRampUpRpmPerSec / RPM_UNIT_DIVISOR;
    private const double MaxRampDownBytePerSec = MaxRampDownRpmPerSec / RPM_UNIT_DIVISOR;
    private const double SharedHeatPipeSyncRatio = 0.85;
    private const double AdaptivePersistIntervalSeconds = 120.0;
    private readonly Log Logger = Log.For<AutoFanControl>();

    // 自适应学习层: CPU/GPU 各一个实例, 只叠加修正量, 不改写用户曲线
    private readonly AdaptiveFanCurve _adaptiveCpu = new();
    private readonly AdaptiveFanCurve _adaptiveGpu = new();
    private readonly Stopwatch _clock = Stopwatch.StartNew();
    private double _lastTickSeconds;
    private double _lastPersistSeconds;

    private readonly Dictionary<FanType, FanState> _states = new()
    {
        { FanType.CPU, new FanState() },
        { FanType.GPU, new FanState() }
    };

    private Task? _controlTask;
    private CancellationTokenSource? _cts;
    private volatile bool _isRunning;
    /// <summary>Start() 已同步置位, 比 _isRunning(循环线程置位, 有调度延迟) 可靠</summary>
    private volatile bool _started;

    // ===== 运行态与异常保护 =====
    private string _lastError = "";
    private string _lastErrorUtc = "";
    private long _lastTickUnix;
    private int _sensorFailStreak;
    private int _writeFailCount;
    private int _appliedCpuByte = -1;
    private int _appliedGpuByte = -1;

    public bool RuntimeRunning => _started || _isRunning;
    public string LastError => _lastError;
    public string LastErrorUtc => _lastErrorUtc;
    public int SensorFailStreak => _sensorFailStreak;
    public int WriteFailCount => _writeFailCount;
    public long LastTickUnix => Interlocked.Read(ref _lastTickUnix);
    public int AppliedCpuByte => _appliedCpuByte;
    public int AppliedGpuByte => _appliedGpuByte;

    private void SetError(string msg)
    {
        _lastError = msg;
        _lastErrorUtc = DateTime.UtcNow.ToLocalTime().ToString("yyyy-MM-dd HH:mm:ss");
        Logger.Warn("AutoFan 异常: " + msg);
    }

    private void ClearError()
    {
        if (_lastError.Length > 0)
        {
            _lastError = "";
            _lastErrorUtc = "";
        }
    }

    public void Dispose()
    {
        Stop();
        _cts?.Dispose();
    }

    public CommandResult IsRunning()
    {
        bool running = _started || _isRunning;
        return new CommandResult(running, running ? "自动风扇控制正在运行" : "自动风扇控制没有在运行中", running);
    }

    /// <summary>学习状态快照 (曲线编辑器叠加显示用)</summary>
    public CommandResult GetAdaptiveState()
    {
        // 控制循环没跑时也要把界面配置同步进引擎, 否则 Cpu.Enabled / 目标带仍是默认值,
        // 前端会以为"学习没开"从而不画目标带与学习曲线
        SyncAdaptiveConfig();

        var cfg = Bridge.Instance.Config.Fan.Adaptive;
        var payload = new AdaptiveFanStatus
        {
            Enabled = cfg.Enabled,
            MaxOffsetRpm = cfg.MaxOffsetRpm,
            Cpu = _adaptiveCpu.Snapshot(),
            Gpu = _adaptiveGpu.Snapshot(),
        };
        return new CommandResult(true, "获取成功", payload);
    }

    public CommandResult ResetAdaptive()
    {
        _adaptiveCpu.Reset();
        _adaptiveGpu.Reset();
        AdaptiveFanStore.Clear();
        Logger.Info("自适应学习数据已重置");
        return new CommandResult(true, "学习数据已重置, 已回到原始曲线");
    }

    public CommandResult Start()
    {
        // 用同步置位的 _started 判重: 连续两次 Start 否则会起两个循环互相打架
        if (_started)
            return new CommandResult(true, "自动风扇控制已经运行中");

        _started = true;
        try
        {
            AdaptiveFanStore.Load(_adaptiveCpu, _adaptiveGpu);
            _lastTickSeconds = 0;
            _sensorFailStreak = 0;
            ClearError();

            // 切到接管模式: 清掉手动锁定标记, 并释放一次 EC 手动写入
            Bridge.Instance.Fan.ClearManualLock();

            _cts?.Dispose();
            _cts = new CancellationTokenSource();
            var token = _cts.Token;
            _controlTask = Task.Factory.StartNew(
                () => ControlLoop(token),
                token,
                TaskCreationOptions.LongRunning,
                TaskScheduler.Default
            );
            Thread.Sleep(50);
            return new CommandResult(true, "自动风扇控制启动");
        }
        catch (Exception ex)
        {
            _started = false;
            SetError($"启动自动风扇控制失败: {ex.Message}");
            return new CommandResult(false, "自动风扇控制启动失败");
        }
    }

    public CommandResult Stop()
    {
        if (!_started && !_isRunning)
            return new CommandResult(true, "自动风扇控制没有在运行中");
        Logger.Info("Auto Fan Control stopping...");
        _started = false;
        _cts?.Cancel();
        try
        {
            _controlTask?.Wait(2000);
        }
        catch (AggregateException) { }
        catch (Exception ex)
        {
            Logger.Error(ex.Message);
        }
        finally
        {
            _isRunning = false;
            if (Bridge.Instance.Config.Fan.Adaptive.PersistLearning)
                AdaptiveFanStore.Save(_adaptiveCpu, _adaptiveGpu);
        }
        return new CommandResult(true, "自动风扇控制已停止");
    }

    private void ControlLoop(CancellationToken token)
    {
        _isRunning = true;
        Logger.Info("Auto Fan Control started with Cross-Cooling Algorithm.");
        
        lock (_states)
        {
            _states[FanType.CPU] = new FanState();
            _states[FanType.GPU] = new FanState();
        }

        try
        {
            while (!token.IsCancellationRequested)
            {
                try
                {
                    var cpuTempResult = Bridge.Instance.CPU.GetCPUThermometer();
                    if (!cpuTempResult.Success || cpuTempResult.Data == null)
                    {
                        HandleSensorFail("CPU 温度读取失败");
                        Task.Delay(IntervalMs, token).Wait(token);
                        continue;
                    }

                    float rawCpuTemp = Convert.ToSingle(cpuTempResult.Data);
                    if (rawCpuTemp <= 0 || rawCpuTemp >= 150)
                    {
                        HandleSensorFail($"CPU 温度读数异常 ({rawCpuTemp:F1}℃)");
                        Task.Delay(IntervalMs, token).Wait(token);
                        continue;
                    }
                    _sensorFailStreak = 0;

                    var adaptiveCfg = Bridge.Instance.Config.Fan.Adaptive;
                    float alphaUp = AlphaUpFor(adaptiveCfg.SmoothLevel);
                    float alphaDown = AlphaDownFor(adaptiveCfg.SmoothLevel);

                    float smoothedCpuTemp = UpdateSmoothedTemp(FanType.CPU, rawCpuTemp,
                        adaptiveCfg.SpikeFilter, alphaUp, alphaDown);

                    float? smoothedGpuTemp = null;
                    var gpuTempResult = Bridge.Instance.NvidiaGpu.GetGpuTemperature();
                    if (gpuTempResult.Success && gpuTempResult.Data != null)
                    {
                        float rawGpuTemp = Convert.ToSingle(gpuTempResult.Data);
                        if (rawGpuTemp > 0 && rawGpuTemp < 150)
                            smoothedGpuTemp = UpdateSmoothedTemp(FanType.GPU, rawGpuTemp,
                                adaptiveCfg.SpikeFilter, alphaUp, alphaDown);
                    }

                    double dt = TickDelta();
                    SyncAdaptiveConfig();

                    // 硬保护要立刻满速, 不能走爬坡 (800 RPM/s 从 3000 到 6800 要将近 5 秒,
                    // 过温时这 5 秒就是风险窗口)
                    bool cpuHardLimit = adaptiveCfg.Enabled && smoothedCpuTemp >= adaptiveCfg.HardLimitTemp;
                    bool gpuHardLimit = adaptiveCfg.Enabled && smoothedGpuTemp.HasValue &&
                                        smoothedGpuTemp.Value >= adaptiveCfg.HardLimitTemp;

                    int curveCpuByte = CalculateFanSpeed(smoothedCpuTemp, FanType.CPU);
                    int appliedCpuTarget;
                    int appliedGpuTarget = -1;
                    // 叠加学习偏移之前的"曲线目标", 供 Feed 当学习基准用。
                    // 不能直接用单风扇曲线值: 合并/联动模式下实际施加的是两者取大,
                    // 基准偏低会让学习值系统性偏高。
                    int curveCpuTarget = curveCpuByte;
                    int curveGpuTarget = -1;

                    if (Bridge.Instance.Config.Fan.FanCurveMerge)
                    {
                        int targetByte = smoothedGpuTemp.HasValue
                            ? Math.Max(curveCpuByte, CalculateFanSpeed(smoothedGpuTemp.Value, FanType.GPU))
                            : curveCpuByte;
                        curveCpuTarget = targetByte;
                        curveGpuTarget = targetByte;
                        appliedCpuTarget = ApplyAdaptive(smoothedCpuTemp, FanType.CPU, targetByte);
                        // 合并的意义就是"两个风扇一起转": 目标值必须完全相同。
                        // 若 GPU 再按自己温度单独叠加学习偏移, 两个风扇会各转各的,
                        // 用户看到的仍是两个不同转速, 等于没合并。
                        appliedGpuTarget = smoothedGpuTemp.HasValue ? appliedCpuTarget : targetByte;
                    }
                    else
                    {
                        appliedCpuTarget = ApplyAdaptive(smoothedCpuTemp, FanType.CPU, curveCpuByte);
                        if (smoothedGpuTemp.HasValue)
                        {
                            int curveGpuByte = CalculateFanSpeed(smoothedGpuTemp.Value, FanType.GPU);
                            curveCpuTarget = Math.Max(curveCpuByte, (int)(curveGpuByte * SharedHeatPipeSyncRatio));
                            curveGpuTarget = Math.Max(curveGpuByte, (int)(curveCpuByte * SharedHeatPipeSyncRatio));
                            appliedCpuTarget = ApplyAdaptive(smoothedCpuTemp, FanType.CPU, curveCpuTarget);
                            appliedGpuTarget = ApplyAdaptive(smoothedGpuTemp.Value, FanType.GPU, curveGpuTarget);
                        }
                    }

                    int appliedCpuByte = ProcessAndApplyFanSpeed(FanType.CPU, appliedCpuTarget, dt, cpuHardLimit);
                    int appliedGpuByte = appliedGpuTarget >= 0
                        ? ProcessAndApplyFanSpeed(FanType.GPU, appliedGpuTarget, dt, gpuHardLimit)
                        : -1;

                    _appliedCpuByte = appliedCpuByte;
                    _appliedGpuByte = appliedGpuByte;
                    Interlocked.Exchange(ref _lastTickUnix, DateTimeOffset.UtcNow.ToUnixTimeSeconds());
                    if (_lastError.Length > 0 && _writeFailCount == 0 && _sensorFailStreak == 0)
                        ClearError();

                    FeedAdaptive(dt, smoothedCpuTemp, appliedCpuByte, curveCpuTarget,
                        smoothedGpuTemp, appliedGpuByte, curveGpuTarget);
                    PersistAdaptiveIfDue();

                    Task.Delay(IntervalMs, token).Wait(token);
                }
                catch (OperationCanceledException)
                {
                    break;
                }
                catch (Exception ex)
                {
                    Logger.Error($"ControlLoop Error: {ex.Message}");
                    Thread.Sleep(2000);
                }
            }
        }
        finally
        {
            _isRunning = false;
            _started = false;
            Logger.Info("Auto Fan Control stopped.");
        }
    }

    /// <summary>连续传感器失败计数; 前两次静默重试, 第 3 次起暴露错误并保留基础曲线控制</summary>
    private void HandleSensorFail(string reason)
    {
        _sensorFailStreak++;
        if (_sensorFailStreak == 1) return;
        if (_sensorFailStreak >= 3)
            SetError($"{reason}（连续 {_sensorFailStreak} 次）；风扇保持上一有效控制目标");
    }

    /// <summary>
    /// 曲线过渡平滑等级 -> EMA 系数。
    /// 值越大越"灵敏"(跟得快、转速变化更跳), 越小越"平滑"(转速过渡柔和但滞后)。
    /// </summary>
    private static float AlphaUpFor(string? level) => level switch
    {
        "low" => 0.60f,    // 灵敏
        "high" => 0.15f,   // 平滑
        _ => AlphaUpDefault, // medium
    };

    private static float AlphaDownFor(string? level) => level switch
    {
        "low" => 0.12f,
        "high" => 0.03f,
        _ => AlphaDownDefault,
    };

    /// <summary>
    /// 温度平滑 + 尖峰过滤。
    ///
    /// 尖峰过滤用限幅而不是丢弃: 单次跳变超过 ±12℃ 的读数按 ±12℃ 夹住再进 EMA。
    /// 好处是孤立跳点被吸收掉, 而真实的快速升温 (连续多拍同向) 每拍都能推进 12℃,
    /// 不会因为"丢弃"策略把真实趋势一起卡死。
    /// </summary>
    private float UpdateSmoothedTemp(FanType type, float rawTemp, bool spikeFilter,
        float alphaUp, float alphaDown)
    {
        FanState state;
        lock (_states) { state = _states[type]; }

        if (state.SmoothedTemp < 0)
        {
            state.SmoothedTemp = rawTemp;
        }
        else
        {
            if (spikeFilter)
            {
                float lo = state.SmoothedTemp - SpikeJumpC;
                float hi = state.SmoothedTemp + SpikeJumpC;
                if (rawTemp < lo || rawTemp > hi)
                {
                    float clamped = Math.Clamp(rawTemp, lo, hi);
                    Logger.Debug($"温度尖峰限幅 {type}: {rawTemp:F1}℃ -> {clamped:F1}℃");
                    rawTemp = clamped;
                }
            }

            float alpha = rawTemp > state.SmoothedTemp ? alphaUp : alphaDown;
            state.SmoothedTemp = (alpha * rawTemp) + ((1f - alpha) * state.SmoothedTemp);
        }
        return state.SmoothedTemp;
    }

    private int ProcessAndApplyFanSpeed(FanType type, int targetSpeedByte, double dt, bool urgent = false)
    {
        FanState state;
        lock (_states) { state = _states[type]; }
        if (urgent)
        {
            // 硬保护: 直接给到位, 跳过爬坡
            state.CurrentSpeedByte = Math.Max(state.CurrentSpeedByte, targetSpeedByte);
        }
        else if (state.CurrentSpeedByte < 0)
        {
            state.CurrentSpeedByte = targetSpeedByte;
        }
        else
        {
            // 爬坡速率是"每秒"的: 乘以本拍实际时长, 否则循环变慢时爬坡会跟着变慢
            double diff = targetSpeedByte - state.CurrentSpeedByte;
            if (diff > 0)
            {
                state.CurrentSpeedByte += Math.Min(diff, MaxRampUpBytePerSec * dt);
            }
            else if (diff < 0)
            {
                state.CurrentSpeedByte -= Math.Min(-diff, MaxRampDownBytePerSec * dt);
            }
        }

        int finalSpeedByte = (int)Math.Clamp(Math.Round(state.CurrentSpeedByte), MIN_FAN_BYTE, MAX_FAN_BYTE);
        if (finalSpeedByte == state.LastAppliedByte) return finalSpeedByte;

        int rpm = finalSpeedByte * RPM_UNIT_DIVISOR;
        try
        {
            if (type == FanType.CPU)
            {
                Bridge.Instance.Fan.CpuFanSetSpeed((byte)finalSpeedByte);
                Logger.Info($"CPU Temp: {state.SmoothedTemp:F1}°C | CPU Fan Applied: {rpm} RPM");
            }
            else if (type == FanType.GPU)
            {
                Bridge.Instance.Fan.GpuFanSetSpeed((byte)finalSpeedByte);
                Logger.Info($"GPU Temp: {state.SmoothedTemp:F1}°C | GPU Fan Applied: {rpm} RPM");
            }
            _writeFailCount = 0;
        }
        catch (Exception ex)
        {
            // 写入失败: 下一拍重试同一目标 (不记已应用), 并暴露错误
            Interlocked.Increment(ref _writeFailCount);
            state.LastAppliedByte = -1;
            SetError($"写入 {(type == FanType.CPU ? "CPU" : "GPU")} 风扇转速失败: {ex.Message}");
            return finalSpeedByte;
        }

        state.LastAppliedByte = finalSpeedByte;
        return finalSpeedByte;
    }

    private double TickDelta()
    {
        double now = _clock.Elapsed.TotalSeconds;
        double dt = _lastTickSeconds <= 0 ? IntervalMs / 1000.0 : now - _lastTickSeconds;
        _lastTickSeconds = now;
        return Math.Clamp(dt, 0.05, 5.0);
    }

    private void SyncAdaptiveConfig()
    {
        var cfg = Bridge.Instance.Config.Fan.Adaptive;
        int target = cfg.TargetTemp <= 0 ? 80 : cfg.TargetTemp;

        // 目标温度即稳态上限; 倾向只改变学习速度与试探幅度, 不改变上限
        int low = target - 10;
        int high = target;
        double gainUp = 130, gainDown = 45, probeStep = 30, probeInterval = 75;
        switch (cfg.LearnMode)
        {
            case "cool":   // 偏散热: 加转更果断, 少试探降噪
                gainUp = 200; gainDown = 25; probeStep = 15; low = target - 8;
                break;
            case "quiet":  // 偏静音: 降速更积极, 加转更保守
                gainUp = 90; gainDown = 80; probeStep = 50; low = target - 14;
                break;
        }

        _adaptiveCpu.Configure(cfg.Enabled, low, high, cfg.MaxOffsetRpm, cfg.HardLimitTemp,
            gainUp, gainDown, probeStep, probeInterval);
        _adaptiveGpu.Configure(cfg.Enabled, low - 4, high - 4, cfg.MaxOffsetRpm, cfg.HardLimitTemp,
            gainUp, gainDown, probeStep, probeInterval);
    }

    /// <summary>在原曲线目标上叠加学习修正; 开关关闭时原样返回</summary>
    private int ApplyAdaptive(float temp, FanType type, int curveTargetByte)
    {
        var cfg = Bridge.Instance.Config.Fan.Adaptive;
        if (!cfg.Enabled) return curveTargetByte;

        var engine = type == FanType.CPU ? _adaptiveCpu : _adaptiveGpu;

        // 硬保护: 触顶直接满速 (该样本不参与学习, 见 AdaptiveFanCurve.Feed)
        if (temp >= cfg.HardLimitTemp)
        {
            engine.ReportOffset(0);
            return MAX_FAN_BYTE;
        }

        double curveRpm = curveTargetByte * (double)RPM_UNIT_DIVISOR;
        double offset = engine.GetOffsetRpm(temp, curveRpm);
        engine.ReportOffset(offset);

        int targetByte = (int)Math.Round((curveRpm + offset) / RPM_UNIT_DIVISOR);
        return Math.Clamp(targetByte, MIN_FAN_BYTE, MAX_FAN_BYTE);
    }

    private void FeedAdaptive(double dt, float cpuTemp, int cpuByte, int cpuCurveByte,
        float? gpuTemp, int gpuByte, int gpuCurveByte)
    {
        if (!Bridge.Instance.Config.Fan.Adaptive.Enabled) return;

        if (cpuByte >= 0)
            _adaptiveCpu.Feed(dt, cpuTemp, cpuByte * (double)RPM_UNIT_DIVISOR,
                cpuCurveByte * (double)RPM_UNIT_DIVISOR);
        if (gpuTemp.HasValue && gpuByte >= 0)
            _adaptiveGpu.Feed(dt, gpuTemp.Value, gpuByte * (double)RPM_UNIT_DIVISOR,
                gpuCurveByte * (double)RPM_UNIT_DIVISOR);
    }

    private void PersistAdaptiveIfDue()
    {
        if (!Bridge.Instance.Config.Fan.Adaptive.PersistLearning) return;
        double now = _clock.Elapsed.TotalSeconds;
        if (now - _lastPersistSeconds < AdaptivePersistIntervalSeconds) return;
        _lastPersistSeconds = now;
        AdaptiveFanStore.Save(_adaptiveCpu, _adaptiveGpu);
    }

    private int CalculateFanSpeed(float currentTemp, FanType type)
    {
        var profile = Bridge.Instance.Config.Fan.Active;
        List<FanPoint> configPoints = type == FanType.CPU ? profile.CpuFanCurve : profile.GpuFanCurve;
        if (configPoints == null || configPoints.Count == 0)
        {
            return 25;
        }
        var sortedPoints = configPoints.OrderBy(p => p.temp).ToList();
        double targetRpm;
        if (currentTemp <= sortedPoints.First().temp)
        {
            targetRpm = sortedPoints.First().speed;
        }
        else if (currentTemp >= sortedPoints.Last().temp)
        {
            targetRpm = sortedPoints.Last().speed;
        }
        else
        {
            targetRpm = sortedPoints.First().speed;
            for (int i = 0; i < sortedPoints.Count - 1; i++)
            {
                var p1 = sortedPoints[i];
                var p2 = sortedPoints[i + 1];

                if (currentTemp >= p1.temp && currentTemp <= p2.temp)
                {
                    double ratio = (currentTemp - p1.temp) / (double)(p2.temp - p1.temp);
                    targetRpm = p1.speed + (p2.speed - p1.speed) * ratio;
                    break;
                }
            }
        }
        int targetByte = (int)Math.Round(targetRpm / RPM_UNIT_DIVISOR);
        return Math.Clamp(targetByte, MIN_FAN_BYTE, MAX_FAN_BYTE);
    }

    private class FanState
    {
        public float SmoothedTemp { get; set; } = -1f;
        public double CurrentSpeedByte { get; set; } = -1.0;
        public int LastAppliedByte { get; set; } = -1;
    }
}