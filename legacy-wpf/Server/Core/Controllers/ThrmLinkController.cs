using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using JiaoLongControl.Server.Core.Models;
using JiaoLongControl.Server.Core.Services;
using JiaoLongControl.Server.Core.Utils;
using JiaoLongControl.Server.Interop;

namespace JiaoLongControl.Server.Core.Controllers;

/// <summary>THRM 联动状态 (前端展示)</summary>
public sealed class ThrmLinkState
{
    public bool Enabled { get; set; }
    public bool Connected { get; set; }
    public string DeviceName { get; set; } = "";
    public double CpuTemp { get; set; }
    public double GpuTemp { get; set; }
    public int FanRpm { get; set; }
    public bool AutoControl { get; set; }
    public int TargetTemp { get; set; }
    public string LearningBias { get; set; } = "";
    public string ActiveProfileName { get; set; } = "";
    public int CurvePointCount { get; set; }
    public string LastSyncUtc { get; set; } = "";
    public string LastError { get; set; } = "";
    public int SuccessCount { get; set; }
    public int FailCount { get; set; }

    /// <summary>本机是否检测到 THRM Core (管道存在)。用于「检测到就自动开, 检测不到就让用户去系统设置里自己开」</summary>
    public bool DevicePresent { get; set; }

    /// <summary>联动服务是否正在运行</summary>
    public bool Running { get; set; }
}

/// <summary>
/// JiaoLongControl <-> THRM 双向同步。
///
/// 映射:
///   本机 Adaptive.TargetTemp   <-> THRM smartControl.targetTemp
///   本机 Adaptive.LearnMode    <-> THRM smartControl.learningBias (cool=cooling, quiet=quiet)
///   本机 激活方案 CPU 曲线      <-> THRM 激活方案 fanCurve (temperature/rpm)
///   本机 AutoFan 运行状态       <-> THRM autoControl (可选)
///
/// 防回环: 计算"可同步字段"的指纹。指纹一致则不写; 冲突时按 PreferredSource 决定方向。
/// </summary>
[ComVisible(true)]
[ClassInterface(ClassInterfaceType.AutoDual)]
public class ThrmLinkController : IDisposable
{
    private static readonly Log Logger = Log.For<ThrmLinkController>();
    private readonly ThrmIpcClient _client = new();
    private CancellationTokenSource? _cts;
    private Task? _loop;
    /// <summary>联动循环已被请求启动 (同步置位)。用它而不是配置值判断, 避免配置快照与运行态脱节。</summary>
    private volatile bool _started;
    /// <summary>
    /// 联动期望状态 (服务端权威)。
    /// 不直接读 config.Fan.ThrmLink.Enabled: 前端保存配置会把整个 Config 对象换掉,
    /// 若前端持有的是旧快照 (Enabled=false), 写回后会误关掉刚自动开启的联动。
    /// </summary>
    private volatile bool _desiredEnabled;
    private bool _desiredInit;

    /// <summary>联动期望状态。首次读取时从配置初始化, 之后由 SetEnabled / 自动开启维护。</summary>
    private bool DesiredEnabled
    {
        get
        {
            if (!_desiredInit)
            {
                _desiredInit = true;
                try { _desiredEnabled = Bridge.Instance.Config.Fan.ThrmLink.Enabled; }
                catch (Exception ex) { Logger.Warn($"读取 THRM 联动配置失败: {ex.Message}"); }
            }
            return _desiredEnabled;
        }
        set
        {
            _desiredInit = true;
            _desiredEnabled = value;
        }
    }
    private readonly object _syncGate = new();

    private string _lastLocalFingerprint = "";
    private string _lastRemoteFingerprint = "";
    private bool _lastLocalAuto;
    private bool _lastRemoteAuto;

    private bool _connected;
    private bool _devicePresent;
    private string _lastError = "";
    private string _lastSyncUtc = "";
    private int _successCount;
    private int _failCount;
    private ThrmLinkState _cachedState = new();
    // 趋势图读取散热器转速时的短探测缓存 (循环未运行时用)
    private readonly object _fanProbeGate = new();
    private DateTime _fanProbeAt = DateTime.MinValue;
    private bool _fanProbeOk;
    private int _fanProbeRpm;
    private string _fanProbeName = "";

    public void Dispose()
    {
        Stop();
        _cts?.Dispose();
    }

    public CommandResult Start()
    {
        // 用 _started 判断: 它在 Start() 里同步置位, 连续两次 Start() 不会起两个循环互相抢管道。
        if (_started) return new CommandResult(true, "THRM 联动已经运行中");
        _started = true;
        DesiredEnabled = true;
        _cts = new CancellationTokenSource();
        var token = _cts.Token;
        _loop = Task.Factory.StartNew(() => Loop(token), token,
            TaskCreationOptions.LongRunning, TaskScheduler.Default);
        return new CommandResult(true, "THRM 联动已启动");
    }

    public CommandResult Stop()
    {
        // 注意: 不动 _desiredEnabled —— Dispose() 也会调 Stop(),
        // 若在这里把期望状态清掉, 退出程序就会把用户的「已开启」配置刷成关闭。
        if (!_started) return new CommandResult(true, "THRM 联动没有在运行中");
        _started = false;
        _cts?.Cancel();
        try { _loop?.Wait(2000); }
        catch (AggregateException) { }
        catch (Exception ex) { Logger.Warn(ex.Message); }
        _connected = false;
        return new CommandResult(true, "THRM 联动已停止");
    }

    public CommandResult IsRunning()
    {
        return new CommandResult(true, _started ? "运行中" : "已停止", _started);
    }

    public CommandResult GetState()
    {
        lock (_syncGate)
        {
            var state = new ThrmLinkState
            {
                Enabled = DesiredEnabled,
                Connected = _connected,
                LastError = _lastError,
                LastSyncUtc = _lastSyncUtc,
                SuccessCount = _successCount,
                FailCount = _failCount,
                Running = _started,
                DevicePresent = _devicePresent,
            };
            // 用最近一次轮询缓存的遥测补全
            state.DeviceName = _cachedState.DeviceName;
            state.CpuTemp = _cachedState.CpuTemp;
            state.GpuTemp = _cachedState.GpuTemp;
            state.FanRpm = _cachedState.FanRpm;
            state.AutoControl = _cachedState.AutoControl;
            state.TargetTemp = _cachedState.TargetTemp;
            state.LearningBias = _cachedState.LearningBias;
            state.ActiveProfileName = _cachedState.ActiveProfileName;
            state.CurvePointCount = _cachedState.CurvePointCount;
            return new CommandResult(true, "获取成功", state);
        }
    }

    /// <summary>
    /// 探测本机是否存在 THRM Core (命名管道可用)。
    /// 前端据此决定: 检测到 -> 自动开启联动; 检测不到 -> 引导用户去【系统设置】自行开启。
    /// </summary>
    public CommandResult DetectDevice()
    {
        try
        {
            bool present = ThrmIpcClient.IsPipeAvailable();
            _devicePresent = present;
            string name = _cachedState.DeviceName;
            if (present)
            {
                var device = _client.TryRequest("GetDeviceStatus");
                if (device != null)
                {
                    string detected = ReadString(device, "model", "name", "deviceName", "deviceModel");
                    if (!string.IsNullOrEmpty(detected))
                    {
                        name = detected;
                        lock (_syncGate) { _cachedState.DeviceName = detected; }
                    }
                }
            }
            return new CommandResult(true, present ? "已检测到 THRM Core" : "未检测到 THRM Core", new
            {
                Present = present,
                DeviceName = name,
            });
        }
        catch (Exception ex)
        {
            return new CommandResult(false, ex.Message, new { Present = false, DeviceName = "" });
        }
    }

    /// <summary>
    /// 读取 THRM 散热器 (如 BS3PRO) 当前风扇转速 (RPM) 与设备名。趋势图 2s 轮询一次。
    /// 联动循环在跑时直接复用其遥测 (零管道开销); 未跑 (用户关闭联动) 时做一次短超时探测,
    /// 结果缓存 5 秒, 避免每 2s 都去连不存在的管道阻塞调用线程。
    /// </summary>
    public CommandResult GetFanRpm()
    {
        try
        {
            if (_started)
            {
                lock (_syncGate)
                {
                    return new CommandResult(true, "成功", new
                    {
                        Rpm = _cachedState.FanRpm,
                        DeviceName = _cachedState.DeviceName,
                    });
                }
            }

            var now = DateTime.UtcNow;
            lock (_fanProbeGate)
            {
                if ((now - _fanProbeAt).TotalMilliseconds < 5000)
                {
                    return new CommandResult(_fanProbeOk, _fanProbeOk ? "成功" : "未检测到 THRM Core",
                        new { Rpm = _fanProbeRpm, DeviceName = _fanProbeName });
                }
                _fanProbeAt = now;
                bool present = ThrmIpcClient.IsPipeAvailable(300);
                int rpm = 0;
                string name = "";
                if (present)
                {
                    var fan = _client.TryRequest("GetCurrentFanData");
                    if (fan != null) rpm = (int)Math.Round(ReadDouble(fan, "currentRpm", "targetRpm"));
                    var status = _client.TryRequest("GetDeviceStatus");
                    if (status != null) name = ReadString(status, "model", "name", "deviceName", "deviceModel");
                    if (!string.IsNullOrEmpty(name))
                        lock (_syncGate) { _cachedState.DeviceName = name; }
                }
                _fanProbeOk = present;
                _fanProbeRpm = rpm;
                _fanProbeName = name;
                return new CommandResult(present, present ? "成功" : "未检测到 THRM Core",
                    new { Rpm = rpm, DeviceName = name });
            }
        }
        catch (Exception ex)
        {
            return new CommandResult(false, ex.Message, new { Rpm = 0, DeviceName = "" });
        }
    }

    /// <summary>
    /// 统一开关入口: 改配置 + 启停联动循环。
    /// 配置改动由 Bridge 的落盘定时器持久化, 前端只需调用本方法再刷新自己的 config store。
    /// </summary>
    public CommandResult SetEnabled(bool enabled)
    {
        try
        {
            var cfg = Bridge.Instance.Config.Fan.ThrmLink;
            // 不能用 cfg.Enabled 判断是否需要动作: 前端保存配置时已经把 Enabled 写进来了,
            // 这里再比较必然相等, 会直接 return 导致联动循环从未启动。
            // 改以「循环是否真的在跑」为判据。
            cfg.Enabled = enabled;
            DesiredEnabled = enabled;
            if (enabled)
            {
                if (!_started) Start();
            }
            else
            {
                Stop();
            }
            return new CommandResult(true, enabled ? "已开启 THRM 联动" : "已关闭 THRM 联动");
        }
        catch (Exception ex)
        {
            return new CommandResult(false, ex.Message);
        }
    }

    /// <summary>
    /// 启动时把配置里的期望状态同步到运行时。
    /// 必须在 Bridge 加载完配置之后调用 (App 启动流程里)。
    /// </summary>
    public CommandResult ApplyStartupState()
    {
        try
        {
            var cfg = Bridge.Instance.Config.Fan.ThrmLink;
            DesiredEnabled = cfg.Enabled;
            if (DesiredEnabled && !_started)
            {
                Start();
            }
            return new CommandResult(true, "已同步启动状态",
                new { Present = _devicePresent, Enabled = DesiredEnabled });
        }
        catch (Exception ex)
        {
            Logger.Warn($"THRM 启动状态同步失败: {ex.Message}");
            return new CommandResult(false, ex.Message);
        }
    }

    /// <summary>
    /// 前端整体写回配置后调用: 把运行时的期望状态重新写回配置节。
    /// 前端持有的是配置快照, 可能在后端自动开启之前就取过, 直接写回会把刚开好的联动关掉。
    /// </summary>
    public void OnConfigApplied()
    {
        try
        {
            var cfg = Bridge.Instance.Config.Fan.ThrmLink;
            cfg.Enabled = DesiredEnabled;
        }
        catch (Exception ex)
        {
            Logger.Warn($"THRM 配置同步失败: {ex.Message}");
        }
    }
    /// <summary>
    /// 自动开启: 检测到本机有 THRM Core 时直接把联动打开并跑起来。
    /// 用于程序启动时 —— 插着散热器的人不该还要手动点一次开关。
    /// </summary>
    public CommandResult AutoEnableIfPresent()
    {
        try
        {
            bool present = ThrmIpcClient.IsPipeAvailable();
            _devicePresent = present;
            if (!present)
                return new CommandResult(false, "未检测到 THRM Core", new { Present = false, Enabled = false });

            var cfg = Bridge.Instance.Config.Fan.ThrmLink;
            if (!cfg.AutoEnable)
                return new CommandResult(false, "已关闭自动开启", new { Present = true, Enabled = cfg.Enabled });

            if (!DesiredEnabled)
            {
                cfg.Enabled = true;
                DesiredEnabled = true;
                Logger.Info("检测到 THRM Core, 已自动开启双向联动");
            }
            if (!_started)
            {
                Start();
            }
            // 通知前端刷新配置快照, 否则前端手里的旧快照 (Enabled=false) 会把联动写回关闭
            Bridge.Instance.PostWebMessage("{\"type\":\"config-changed\"}");
            return new CommandResult(true, "已检测到 THRM Core, 联动已开启", new { Present = true, Enabled = true });
        }
        catch (Exception ex)
        {
            Logger.Warn($"THRM 自动开启失败: {ex.Message}");
            return new CommandResult(false, ex.Message, new { Present = false, Enabled = false });
        }
    }

    /// <summary>手动触发: 把本机设置推到 THRM</summary>
    public CommandResult PushToThrm()
    {
        try
        {
            var cfg = Bridge.Instance.Config.Fan;
            var remote = ReadRemoteConfig();
            if (remote == null) return new CommandResult(false, "无法读取 THRM 配置");

            ApplyLocalToRemote(cfg, remote);
            bool ok = WriteRemoteConfig(remote);
            if (!ok) return new CommandResult(false, "写入 THRM 配置失败");

            _lastLocalFingerprint = LocalFingerprint();
            _lastRemoteFingerprint = _lastLocalFingerprint;
            _lastSyncUtc = DateTime.UtcNow.ToLocalTime().ToString("yyyy-MM-dd HH:mm:ss");
            _successCount++;
            return new CommandResult(true, "已推送到 THRM");
        }
        catch (Exception ex)
        {
            _failCount++;
            _lastError = ex.Message;
            return new CommandResult(false, ex.Message);
        }
    }

    /// <summary>手动触发: 从 THRM 拉取到本机</summary>
    public CommandResult PullFromThrm()
    {
        try
        {
            var remote = ReadRemoteConfig();
            if (remote == null) return new CommandResult(false, "无法读取 THRM 配置");

            ApplyRemoteToLocal(remote);
            _lastLocalFingerprint = LocalFingerprint();
            _lastRemoteFingerprint = _lastLocalFingerprint;
            _lastSyncUtc = DateTime.UtcNow.ToLocalTime().ToString("yyyy-MM-dd HH:mm:ss");
            _successCount++;
            return new CommandResult(true, "已从 THRM 拉取");
        }
        catch (Exception ex)
        {
            _failCount++;
            _lastError = ex.Message;
            return new CommandResult(false, ex.Message);
        }
    }

    public CommandResult TestConnection()
    {
        try
        {
            bool ok = ThrmIpcClient.IsPipeAvailable();
            if (!ok) return new CommandResult(false, "未检测到 THRM Core 管道, 请确认 THRM 正在运行");
            var temp = _client.TryRequest("GetTemperature");
            return new CommandResult(true, "THRM Core 可连接", temp?.ToJsonString() ?? "");
        }
        catch (Exception ex)
        {
            return new CommandResult(false, ex.Message);
        }
    }

    private void Loop(CancellationToken token)
    {
        Logger.Info("THRM 联动已启动");
        try
        {
            while (!token.IsCancellationRequested)
            {
                try
                {
                    var cfg = Bridge.Instance.Config.Fan.ThrmLink;
                    // 连接状态由实际管道探测决定, 与同步开关无关
                    _connected = ThrmIpcClient.IsPipeAvailable();
                    _devicePresent = _connected;
                    // 用运行时的期望状态, 而不是配置里的 Enabled:
                    // 前端写回配置可能带着旧快照, 读配置会把刚开的联动又判成关闭
                    if (DesiredEnabled)
                        SyncOnce(cfg);
                    PollTelemetry();
                }
                catch (OperationCanceledException) { break; }
                catch (Exception ex)
                {
                    _failCount++;
                    _lastError = ex.Message;
                    Logger.Warn($"THRM 联动异常: {ex.Message}");
                }

                int interval = Math.Clamp(Bridge.Instance.Config.Fan.ThrmLink.PollIntervalMs, 1000, 10000);
                Task.Delay(interval, token).Wait(token);
            }
        }
        catch (OperationCanceledException) { }
        finally
        {
            Logger.Info("THRM 联动已停止");
        }
    }

    private void SyncOnce(ThrmLinkSection cfg)
    {
        var remote = ReadRemoteConfig();
        if (remote == null) return;

        string remoteFp = RemoteFingerprint(remote);
        string localFp = LocalFingerprint();
        bool preferLocal = !string.Equals(cfg.PreferredSource, "thrm", StringComparison.OrdinalIgnoreCase);

        bool localAuto = false;
        var runningResult = Bridge.Instance.AutoFan.IsRunning();
        if (runningResult.Success && runningResult.Data is bool autoValue)
            localAuto = autoValue;
        bool remoteAuto = GetBool(remote, "autoControl", false);
        bool autoChanged = cfg.SyncAutoControl && localAuto != remoteAuto && localAuto != _lastLocalAuto && remoteAuto != _lastRemoteAuto;

        if (remoteFp == _lastRemoteFingerprint && localFp == _lastLocalFingerprint && !autoChanged)
            return; // 没有变化, 不写

        if (localFp == remoteFp)
        {
            // 已经一致, 只更新基准
            _lastLocalFingerprint = localFp;
            _lastRemoteFingerprint = remoteFp;
            _lastLocalAuto = localAuto;
            _lastRemoteAuto = remoteAuto;
            return;
        }

        if (preferLocal)
        {
            // 本机覆盖 THRM (除非远端刚发生过变化而本机没变)
            if (remoteFp != _lastRemoteFingerprint && localFp == _lastLocalFingerprint)
                ApplyRemoteToLocal(remote);
            else
            {
                ApplyLocalToRemote(Bridge.Instance.Config.Fan, remote);
                WriteRemoteConfig(remote);
            }
        }
        else
        {
            if (localFp != _lastLocalFingerprint && remoteFp == _lastRemoteFingerprint)
                ApplyLocalToRemote(Bridge.Instance.Config.Fan, remote);
            else
                ApplyRemoteToLocal(remote);
        }

        if (autoChanged && cfg.SyncAutoControl)
        {
            _client.TryRequest("SetAutoControl", new Dictionary<string, object> { ["enabled"] = localAuto });
        }

        _lastLocalFingerprint = LocalFingerprint();
        _lastRemoteFingerprint = RemoteFingerprint(ReadRemoteConfig() ?? remote);
        _lastLocalAuto = localAuto;
        _lastRemoteAuto = remoteAuto;
        _lastSyncUtc = DateTime.UtcNow.ToLocalTime().ToString("yyyy-MM-dd HH:mm:ss");
        _successCount++;
    }

    private void PollTelemetry()
    {
        var temp = _client.TryRequest("GetTemperature");
        var fan = _client.TryRequest("GetCurrentFanData");
        var device = _client.TryRequest("GetDeviceStatus");
        var remote = ReadRemoteConfig();

        lock (_syncGate)
        {
            // THRM GetTemperature -> types.TemperatureData: cpuTemp / gpuTemp / cpuFanRpm / gpuFanRpm
            if (temp != null)
            {
                _cachedState.CpuTemp = ReadDouble(temp, "cpuTemp");
                _cachedState.GpuTemp = ReadDouble(temp, "gpuTemp");
            }
            // THRM GetCurrentFanData -> types.FanData: currentRpm / targetRpm / workMode
            if (fan != null)
            {
                double currentRpm = ReadDouble(fan, "currentRpm", "targetRpm");
                _cachedState.FanRpm = (int)currentRpm;
            }
            // THRM GetDeviceStatus -> device status (model / name / deviceName 兼容)
            if (device != null)
                _cachedState.DeviceName = ReadString(device, "model", "name", "deviceName", "deviceModel");
            if (remote != null)
            {
                var smart = remote["smartControl"] as JsonObject;
                _cachedState.TargetTemp = (int)ReadDouble(smart ?? remote, "targetTemp");
                _cachedState.LearningBias = ReadString(smart ?? remote, "learningBias");
                _cachedState.AutoControl = GetBool(remote, "autoControl", false);
                _cachedState.CurvePointCount = (remote["fanCurve"] as JsonArray)?.Count ?? 0;
                _cachedState.ActiveProfileName = FindActiveProfileName(remote);
            }
        }
    }

    private JsonObject? ReadRemoteConfig()
    {
        var node = _client.TryRequest("GetConfig");
        return node as JsonObject;
    }

    private bool WriteRemoteConfig(JsonObject config)
    {
        var result = _client.TryRequest("UpdateConfig", config);
        return result != null;
    }

    private void ApplyLocalToRemote(FanSection fan, JsonObject remote)
    {
        var adaptive = fan.Adaptive;
        var smart = remote["smartControl"] as JsonObject ?? new JsonObject();

        if (fan.ThrmLink.SyncTargetTemp)
            smart["targetTemp"] = adaptive.TargetTemp;
        if (fan.ThrmLink.SyncLearnMode)
            smart["learningBias"] = ToThrmBias(adaptive.LearnMode);
        remote["smartControl"] = smart;

        if (fan.ThrmLink.SyncCurve)
        {
            var points = fan.Active.CpuFanCurve;
            var arr = new JsonArray();
            foreach (var p in points.OrderBy(p => p.temp))
            {
                arr.Add(new JsonObject
                {
                    ["temperature"] = p.temp,
                    ["rpm"] = ThrmClampRpm(p.speed),
                });
            }
            if (arr.Count >= 2) remote["fanCurve"] = arr;
        }
    }

    private void ApplyRemoteToLocal(JsonObject remote)
    {
        var cfg = Bridge.Instance.Config;
        var fan = cfg.Fan;
        var smart = remote["smartControl"] as JsonObject;

        if (fan.ThrmLink.SyncTargetTemp && smart != null)
        {
            int t = (int)ReadDouble(smart, "targetTemp");
            if (t >= 50 && t <= 100) fan.Adaptive.TargetTemp = t;
        }
        if (fan.ThrmLink.SyncLearnMode && smart != null)
        {
            string bias = ReadString(smart, "learningBias");
            if (!string.IsNullOrEmpty(bias)) fan.Adaptive.LearnMode = FromThrmBias(bias);
        }
        if (fan.ThrmLink.SyncCurve && remote["fanCurve"] is JsonArray curveArr && curveArr.Count >= 2)
        {
            var profile = fan.Active;
            var points = new List<FanPoint>();
            foreach (var item in curveArr)
            {
                if (item is not JsonObject o) continue;
                int temp = (int)ReadDouble(o, "temperature", "temp");
                int rpm = (int)ReadDouble(o, "rpm", "speed");
                if (temp >= 0 && temp <= 110 && rpm >= 0 && rpm <= 6800)
                    points.Add(new FanPoint { temp = temp, speed = rpm });
            }
            if (points.Count >= 2)
                profile.CpuFanCurve = points.OrderBy(p => p.temp).ToList();
        }
    }

    private string LocalFingerprint()
    {
        var fan = Bridge.Instance.Config.Fan;
        var sb = new System.Text.StringBuilder();
        if (fan.ThrmLink.SyncTargetTemp) sb.Append(fan.Adaptive.TargetTemp).Append('|');
        if (fan.ThrmLink.SyncLearnMode) sb.Append(fan.Adaptive.LearnMode).Append('|');
        if (fan.ThrmLink.SyncCurve)
        {
            foreach (var p in fan.Active.CpuFanCurve.OrderBy(p => p.temp))
                sb.Append(p.temp).Append(':').Append(ThrmClampRpm(p.speed)).Append(',');
        }
        return Hash(sb.ToString());
    }

    private string RemoteFingerprint(JsonObject remote)
    {
        var sb = new System.Text.StringBuilder();
        var cfg = Bridge.Instance.Config.Fan.ThrmLink;
        var smart = remote["smartControl"] as JsonObject;
        if (cfg.SyncTargetTemp) sb.Append(smart?["targetTemp"]?.GetValue<int>() ?? 0).Append('|');
        if (cfg.SyncLearnMode) sb.Append(ReadString(smart, "learningBias")).Append('|');
        if (cfg.SyncCurve && remote["fanCurve"] is JsonArray fpArr)
        {
            foreach (var item in fpArr)
            {
                if (item is not JsonObject o) continue;
                sb.Append((int)ReadDouble(o, "temperature")).Append(':')
                  .Append(ThrmClampRpm((int)ReadDouble(o, "rpm"))).Append(',');
            }
        }
        return Hash(sb.ToString());
    }

    private static string Hash(string text)
    {
        using var sha = System.Security.Cryptography.SHA256.Create();
        return Convert.ToBase64String(sha.ComputeHash(Encoding.UTF8.GetBytes(text)))[..16];
    }

    private static int ThrmClampRpm(int rpm) => Math.Clamp(rpm, 0, 5000); // THRM 曲线上限 5000 RPM

    private static string ToThrmBias(string mode) => mode switch
    {
        "cool" => "cooling",
        "quiet" => "quiet",
        _ => "balanced",
    };

    private static string FromThrmBias(string bias) => bias switch
    {
        "cooling" => "cool",
        "quiet" => "quiet",
        _ => "balanced",
    };

    private static string FindActiveProfileName(JsonObject remote)
    {
        string id = ReadString(remote, "activeFanCurveProfileId");
        if (remote["fanCurveProfiles"] is not JsonArray arr) return "";
        foreach (var item in arr)
        {
            if (item is JsonObject o && ReadString(o, "id") == id)
                return ReadString(o, "name");
        }
        return "";
    }

    private static bool GetBool(JsonObject obj, string key, bool fallback)
    {
        try { return obj[key]?.GetValue<bool>() ?? fallback; }
        catch { return fallback; }
    }

    private static double ReadDouble(JsonNode? node, params string[] keys)
    {
        if (node is not JsonObject obj) return 0;
        foreach (var key in keys)
        {
            if (obj[key] == null) continue;
            try { return obj[key]!.GetValue<double>(); }
            catch
            {
                try { return double.Parse(obj[key]!.ToString()); }
                catch { }
            }
        }
        return 0;
    }

    private static string ReadString(JsonNode? node, params string[] keys)
    {
        if (node is not JsonObject obj) return "";
        foreach (var key in keys)
        {
            if (obj[key] == null) continue;
            try { return obj[key]!.GetValue<string>(); }
            catch { }
        }
        return "";
    }
}
