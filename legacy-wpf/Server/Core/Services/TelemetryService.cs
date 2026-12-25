using System.Globalization;
using System.Text;
using JiaoLongControl.Server.Core.Models;
using JiaoLongControl.Server.Core.Utils;
using JiaoLongControl.Server.Interop;

namespace JiaoLongControl.Server.Core.Services;

public sealed class TelemetrySample
{
    public long T { get; set; }
    public int CpuTemp { get; set; }
    public double CpuPower { get; set; }
    public int CpuUsage { get; set; }
    public int CpuFreq { get; set; }
    public double CpuVolt { get; set; }
    public int GpuTemp { get; set; }
    public double GpuPower { get; set; }
    public int GpuUsage { get; set; }
    public int GpuCoreClock { get; set; }
    public int GpuMemClock { get; set; }
    public int GpuFan { get; set; }
    public int CpuFan { get; set; }
    public int Soc { get; set; }
    public bool OnAc { get; set; }
}

/// <summary>后台遥测记录: 按配置间隔采样 CPU/GPU/风扇/电池到内存环形缓冲, 支持 CSV 导出。</summary>
public sealed class TelemetryService : IDisposable
{
    private static readonly Log Logger = Log.For<TelemetryService>();
    private readonly object _gate = new();
    private readonly LinkedList<TelemetrySample> _samples = new();
    private readonly Timer _timer;
    private long _lastSampleTick;
    private int _busy;
    private bool _disposed;
    /// <summary>Rust 后端接管遥测时停用 C# 采样循环</summary>
    private volatile bool _enabled = true;

    public void SetEnabled(bool enabled)
    {
        _enabled = enabled;
        if (enabled) _lastSampleTick = 0;
    }

    public TelemetryService()
    {
        _timer = new Timer(_ => Tick(), null, 4000, 1000);
    }

    private static double ReadNumber(Func<CommandResult> call, double fallback = 0)
    {
        try
        {
            var res = call();
            if (res?.Success != true || res.Data == null) return fallback;
            return Convert.ToDouble(res.Data, CultureInfo.InvariantCulture);
        }
        catch
        {
            return fallback;
        }
    }

    private void Tick()
    {
        if (_disposed || !_enabled) return;
        if (Interlocked.Exchange(ref _busy, 1) != 0) return;
        try
        {
            var cfg = Bridge.Instance.Config.Telemetry;
            if (!cfg.Enabled) return;
            long now = Environment.TickCount64;
            int interval = Math.Clamp(cfg.IntervalMs, 1000, 10000);
            if (_lastSampleTick > 0 && now - _lastSampleTick < interval) return;
            _lastSampleTick = now;
            var sample = Capture();
            int capacity = Math.Clamp(cfg.Capacity, 100, 7200);
            lock (_gate)
            {
                _samples.AddLast(sample);
                while (_samples.Count > capacity) _samples.RemoveFirst();
            }
        }
        catch (Exception ex)
        {
            Logger.Warn($"遥测采样失败: {ex.Message}");
        }
        finally
        {
            Interlocked.Exchange(ref _busy, 0);
        }
    }

    public TelemetrySample Capture()
    {
        var b = Bridge.Instance;
        var cpu = HardwareMonitorService.ReadCpu();
        var sample = new TelemetrySample
        {
            T = DateTimeOffset.Now.ToUnixTimeSeconds(),
            CpuTemp = cpu.Temperature,
            CpuPower = Math.Round(cpu.PackagePower, 1),
            CpuUsage = cpu.Usage,
            CpuFreq = cpu.FrequencyMhz,
            CpuVolt = Math.Round(cpu.Voltage, 3),
            GpuTemp = (int)Math.Round(ReadNumber(() => b.NvidiaGpu.GetGpuTemperature())),
            GpuPower = Math.Round(ReadNumber(() => b.NvidiaGpu.GetGpuPower()), 1),
            GpuUsage = (int)Math.Round(ReadNumber(() => b.NvidiaGpu.GetGpuUtilization())),
            GpuCoreClock = (int)Math.Round(ReadNumber(() => b.NvidiaGpu.GetGpuCoreClock())),
            GpuMemClock = (int)Math.Round(ReadNumber(() => b.NvidiaGpu.GetGpuMemoryClock())),
            GpuFan = (int)Math.Round(ReadNumber(() => b.NvidiaGpu.GetGpuFanSpeed())),
            Soc = PowerState.BatteryPercent(),
            OnAc = PowerState.IsOnAc() == true,
        };
        try
        {
            var fan = b.Fan.GetFanSpeed();
            if (fan.Success && fan.Data is FanSpeedInfo info)
            {
                sample.CpuFan = info.CPUFanSpeed;
                if (sample.GpuFan <= 0) sample.GpuFan = info.GPUFanSpeed;
            }
        }
        catch { /* 忽略 */ }
        return sample;
    }

    public List<TelemetrySample> GetSamples()
    {
        lock (_gate)
        {
            return _samples.ToList();
        }
    }

    public void Clear()
    {
        lock (_gate)
        {
            _samples.Clear();
        }
    }

    public string ExportCsv()
    {
        var samples = GetSamples();
        var sb = new StringBuilder();
        sb.AppendLine("时间,CPU温度(℃),CPU功耗(W),CPU使用率(%),CPU频率(MHz),CPU电压(V),GPU温度(℃),GPU功耗(W),GPU使用率(%),GPU核心频率(MHz),显存频率(MHz),GPU风扇(RPM),CPU风扇(RPM),电量(%),电源");
        foreach (var s in samples)
        {
            string time = DateTimeOffset.FromUnixTimeSeconds(s.T).ToLocalTime().ToString("yyyy-MM-dd HH:mm:ss");
            sb.AppendLine(string.Join(",",
                time, s.CpuTemp, s.CpuPower, s.CpuUsage, s.CpuFreq, s.CpuVolt,
                s.GpuTemp, s.GpuPower, s.GpuUsage, s.GpuCoreClock, s.GpuMemClock,
                s.GpuFan, s.CpuFan, s.Soc, s.OnAc ? "AC" : "电池"));
        }
        return sb.ToString();
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _timer.Dispose();
    }
}
