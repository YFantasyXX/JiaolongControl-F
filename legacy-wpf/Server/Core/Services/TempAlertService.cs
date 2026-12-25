using System.IO;
using System.Text;
using System.Text.Json;
using JiaoLongControl.Server.Core.Models;
using JiaoLongControl.Server.Core.Native;
using JiaoLongControl.Server.Core.Utils;
using JiaoLongControl.Server.Interop;

namespace JiaoLongControl.Server.Core.Services;

/// <summary>
/// 温度预警后台服务: 每 2 秒读取 CPU / GPU / VRM(VDDCR_VDD) / 硬盘温度,
/// 超过阈值时记录一次预警(含峰值与起止时间), 回落到 阈值-回差 以下自动结束, 触发时可选弹 OSD。
/// 历史保存到 config/temp-alert-history.json。
/// </summary>
public sealed class TempAlertService : IDisposable
{
    private const int TickMs = 2000;
    private const int MaxHistory = 200;
    private const int WarnMargin = 5;
    private static readonly Log Logger = Log.For<TempAlertService>();
    private static readonly JsonSerializerOptions JsonOpts = new() { WriteIndented = true };

    private readonly object _gate = new();
    private readonly Timer _timer;
    private readonly Dictionary<string, AlertIncident> _active = new();
    private List<AlertIncident> _history = new();
    private List<TempAlertReading> _readings = new();
    private int _busy;
    private bool _disposed;

    public sealed class AlertIncident
    {
        public string Id { get; set; } = "";
        public string Component { get; set; } = "";
        public string Label { get; set; } = "";
        public double Limit { get; set; }
        public double Peak { get; set; }
        /// <summary>开始时间 (Unix ms)</summary>
        public long StartedAt { get; set; }
        /// <summary>结束时间 (Unix ms), 0 = 进行中</summary>
        public long EndedAt { get; set; }
    }

    public sealed class TempAlertReading
    {
        public string Key { get; set; } = "";
        public string Label { get; set; } = "";
        public double Value { get; set; }
        public double Limit { get; set; }
        /// <summary>normal / warn / alert / na</summary>
        public string Status { get; set; } = "na";
    }

    public TempAlertService()
    {
        LoadHistory();
        _timer = new Timer(_ => Tick(), null, 2500, TickMs);
    }

    private static string HistoryPath => Path.Combine(ConfigSerializer.ConfigDir, "temp-alert-history.json");

    private void LoadHistory()
    {
        try
        {
            if (!File.Exists(HistoryPath)) return;
            var list = JsonSerializer.Deserialize<List<AlertIncident>>(File.ReadAllText(HistoryPath));
            if (list != null) _history = list;
            // 上次退出时未恢复的记录按开始时间收尾, 避免永远显示「进行中」
            foreach (var h in _history)
            {
                if (h.EndedAt == 0) h.EndedAt = h.StartedAt;
            }
        }
        catch (Exception ex)
        {
            Logger.Warn($"读取温度预警历史失败: {ex.Message}");
        }
    }

    private void SaveHistoryLocked()
    {
        try
        {
            Directory.CreateDirectory(ConfigSerializer.ConfigDir);
            File.WriteAllText(HistoryPath, JsonSerializer.Serialize(_history, JsonOpts));
        }
        catch (Exception ex)
        {
            Logger.Warn($"保存温度预警历史失败: {ex.Message}");
        }
    }

    private static long NowMs() => DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();

    private static double ReadCpuTemp()
    {
        try
        {
            var c = HardwareMonitorService.ReadCpu();
            return c.Temperature > 0 && c.Temperature < 150 ? c.Temperature : 0;
        }
        catch { return 0; }
    }

    private static double ReadGpuTemp()
    {
        try
        {
            int t = NvmlInterop.GetGpuTemperatureC(0);
            return t > 0 && t < 150 ? t : 0;
        }
        catch { return 0; }
    }

    private static double ReadVrmTemp()
    {
        try
        {
            var t = Bridge.Instance.RyzenSmu.ReadVrmTelemetry();
            return t.VddTemp > 0 && t.VddTemp < 150 ? t.VddTemp : 0;
        }
        catch { return 0; }
    }

    private static double ReadSsdTemp()
    {
        try
        {
            var groups = HardwareMonitorService.ReadExtendedSensors();
            double max = 0;
            foreach (var g in groups)
            {
                if (g.Category != "Storage") continue;
                foreach (var s in g.Sensors)
                {
                    if (s.Type == "Temperature" && s.Value > max && s.Value < 120)
                        max = s.Value;
                }
            }
            return max;
        }
        catch { return 0; }
    }

    private void Tick()
    {
        if (_disposed) return;
        if (Interlocked.Exchange(ref _busy, 1) != 0) return;
        try
        {
            var cfg = Bridge.Instance.Config.TempAlert ?? new TempAlertSection();
            if (!cfg.Enabled)
            {
                lock (_gate)
                {
                    var now = NowMs();
                    bool changed = CloseAllActiveLocked(now);
                    _readings = BuildReadings(0, 0, 0, 0, cfg);
                    if (changed) SaveHistoryLocked();
                }
                return;
            }

            double cpu = ReadCpuTemp();
            double gpu = ReadGpuTemp();
            double vrm = ReadVrmTemp();
            double ssd = ReadSsdTemp();
            long nowMs = NowMs();
            var triggered = new List<AlertIncident>();

            lock (_gate)
            {
                var readings = new List<TempAlertReading>();
                bool changed = false;
                int hysteresis = Math.Clamp(cfg.Hysteresis, 0, 20);

                Evaluate("cpu", "CPU 核心", cpu, Math.Clamp(cfg.CpuLimit, 40, 130), hysteresis, nowMs, readings, triggered, ref changed);
                Evaluate("gpu", "GPU 核心", gpu, Math.Clamp(cfg.GpuLimit, 40, 130), hysteresis, nowMs, readings, triggered, ref changed);
                Evaluate("vrm", "VRM 供电 (VDDCR_VDD)", vrm, Math.Clamp(cfg.VrmLimit, 40, 130), hysteresis, nowMs, readings, triggered, ref changed);
                Evaluate("ssd", "硬盘 (SSD)", ssd, Math.Clamp(cfg.SsdLimit, 40, 130), hysteresis, nowMs, readings, triggered, ref changed);

                _readings = readings;
                if (changed)
                {
                    while (_history.Count > MaxHistory) _history.RemoveAt(0);
                    SaveHistoryLocked();
                }
            }

            if (triggered.Count > 0 && cfg.OsdEnabled)
                NotifyOsd(triggered);
        }
        catch (Exception ex)
        {
            Logger.Warn($"温度预警检查失败: {ex.Message}");
        }
        finally
        {
            Interlocked.Exchange(ref _busy, 0);
        }
    }

    private void Evaluate(string key, string label, double value, double limit, int hysteresis,
        long nowMs, List<TempAlertReading> readings, List<AlertIncident> triggered, ref bool changed)
    {
        string status = "na";
        if (value > 0)
        {
            if (_active.TryGetValue(key, out var active))
            {
                bool stillOver = hysteresis <= 0 ? value >= limit : value > limit - hysteresis;
                if (stillOver)
                {
                    if (value > active.Peak)
                    {
                        active.Peak = Math.Round(value, 1);
                        changed = true;
                    }
                    status = "alert";
                }
                else
                {
                    active.EndedAt = nowMs;
                    _active.Remove(key);
                    changed = true;
                    status = "normal";
                }
            }
            else if (value >= limit)
            {
                var inc = new AlertIncident
                {
                    Id = $"{key}-{nowMs}",
                    Component = key,
                    Label = label,
                    Limit = limit,
                    Peak = Math.Round(value, 1),
                    StartedAt = nowMs,
                    EndedAt = 0,
                };
                _history.Add(inc);
                _active[key] = inc;
                triggered.Add(inc);
                changed = true;
                status = "alert";
            }
            else
            {
                status = value >= limit - WarnMargin ? "warn" : "normal";
            }
        }
        else if (_active.ContainsKey(key))
        {
            // 传感器本轮读取失败: 保持原有告警状态, 不误关也不重开
            status = "alert";
        }

        readings.Add(new TempAlertReading
        {
            Key = key,
            Label = label,
            Value = Math.Round(value, 1),
            Limit = limit,
            Status = status,
        });
    }

    private bool CloseAllActiveLocked(long nowMs)
    {
        bool changed = false;
        foreach (var act in _active.Values)
        {
            act.EndedAt = nowMs;
            changed = true;
        }
        _active.Clear();
        return changed;
    }

    private static List<TempAlertReading> BuildReadings(double cpu, double gpu, double vrm, double ssd, TempAlertSection cfg)
    {
        return new List<TempAlertReading>
        {
            new() { Key = "cpu", Label = "CPU 核心", Value = cpu, Limit = Math.Clamp(cfg.CpuLimit, 40, 130), Status = "na" },
            new() { Key = "gpu", Label = "GPU 核心", Value = gpu, Limit = Math.Clamp(cfg.GpuLimit, 40, 130), Status = "na" },
            new() { Key = "vrm", Label = "VRM 供电 (VDDCR_VDD)", Value = vrm, Limit = Math.Clamp(cfg.VrmLimit, 40, 130), Status = "na" },
            new() { Key = "ssd", Label = "硬盘 (SSD)", Value = ssd, Limit = Math.Clamp(cfg.SsdLimit, 40, 130), Status = "na" },
        };
    }

    private static void NotifyOsd(List<AlertIncident> triggered)
    {
        try
        {
            if (triggered.Count == 1)
            {
                var a = triggered[0];
                string shortLabel = a.Component switch
                {
                    "cpu" => "CPU",
                    "gpu" => "GPU",
                    "vrm" => "VRM 供电",
                    "ssd" => "硬盘",
                    _ => a.Label,
                };
                Bridge.Instance.Osd.ShowTempAlert($"{shortLabel} 温度过高", $"{a.Peak:0.#} °C（预警阈值 {a.Limit:0} °C）");
            }
            else
            {
                string detail = string.Join(" · ", triggered.Select(a =>
                    $"{(a.Component == "vrm" ? "VRM" : a.Component == "ssd" ? "硬盘" : a.Label.Replace(" 核心", ""))} {a.Peak:0.#}°C"));
                Bridge.Instance.Osd.ShowTempAlert($"{triggered.Count} 个部件温度过高", detail);
            }
        }
        catch (Exception ex)
        {
            Logger.Warn($"温度预警 OSD 显示失败: {ex.Message}");
        }
    }

    public List<TempAlertReading> GetReadings()
    {
        lock (_gate)
        {
            return _readings.Select(r => new TempAlertReading
            {
                Key = r.Key, Label = r.Label, Value = r.Value, Limit = r.Limit, Status = r.Status,
            }).ToList();
        }
    }

    public List<AlertIncident> GetHistory()
    {
        lock (_gate)
        {
            return _history.Select(CloneIncident).ToList();
        }
    }

    public void ClearHistory()
    {
        lock (_gate)
        {
            _history.Clear();
            CloseAllActiveLocked(NowMs());
            SaveHistoryLocked();
        }
    }

    public string ExportCsv()
    {
        var history = GetHistory();
        var sb = new StringBuilder();
        sb.AppendLine("开始时间,结束时间,持续时间(秒),部件,峰值温度(℃),预警阈值(℃),状态");
        long now = NowMs();
        foreach (var h in history)
        {
            bool ongoing = h.EndedAt == 0;
            long end = ongoing ? now : h.EndedAt;
            string startText = FormatTime(h.StartedAt);
            string endText = ongoing ? "" : FormatTime(h.EndedAt);
            sb.AppendLine(string.Join(",",
                startText, endText, Math.Max(0, (end - h.StartedAt) / 1000), h.Label,
                h.Peak.ToString("0.#"), h.Limit.ToString("0"), ongoing ? "进行中" : "已恢复"));
        }
        return sb.ToString();
    }

    private static string FormatTime(long ms)
        => DateTimeOffset.FromUnixTimeMilliseconds(ms).ToLocalTime().ToString("yyyy-MM-dd HH:mm:ss");

    private static AlertIncident CloneIncident(AlertIncident x) => new()
    {
        Id = x.Id, Component = x.Component, Label = x.Label,
        Limit = x.Limit, Peak = x.Peak, StartedAt = x.StartedAt, EndedAt = x.EndedAt,
    };

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _timer.Dispose();
    }
}
