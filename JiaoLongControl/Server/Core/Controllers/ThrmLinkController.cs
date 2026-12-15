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
    private volatile bool _running;
    private readonly object _syncGate = new();

    private string _lastLocalFingerprint = "";
    private string _lastRemoteFingerprint = "";
    private bool _lastLocalAuto;
    private bool _lastRemoteAuto;

    private bool _connected;
    private string _lastError = "";
    private string _lastSyncUtc = "";
    private int _successCount;
    private int _failCount;
    private ThrmLinkState _cachedState = new();

    public void Dispose()
    {
        Stop();
        _cts?.Dispose();
    }

    public CommandResult Start()
    {
        if (_running) return new CommandResult(true, "THRM 联动已经运行中");
        _cts = new CancellationTokenSource();
        var token = _cts.Token;
        _loop = Task.Factory.StartNew(() => Loop(token), token,
            TaskCreationOptions.LongRunning, TaskScheduler.Default);
        return new CommandResult(true, "THRM 联动已启动");
    }

    public CommandResult Stop()
    {
        if (!_running) return new CommandResult(true, "THRM 联动没有在运行中");
        _cts?.Cancel();
        try { _loop?.Wait(2000); }
        catch (AggregateException) { }
        catch (Exception ex) { Logger.Warn(ex.Message); }
        finally { _running = false; }
        _connected = false;
        return new CommandResult(true, "THRM 联动已停止");
    }

    public CommandResult IsRunning()
    {
        return new CommandResult(true, _running ? "运行中" : "已停止", _running);
    }

    public CommandResult GetState()
    {
        lock (_syncGate)
        {
            var state = new ThrmLinkState
            {
                Enabled = Bridge.Instance.Config.Fan.ThrmLink.Enabled,
                Connected = _connected,
                LastError = _lastError,
                LastSyncUtc = _lastSyncUtc,
                SuccessCount = _successCount,
                FailCount = _failCount,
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
        _running = true;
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
                    if (cfg.Enabled)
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
            _running = false;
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
