using System.Text.Json;
using System.Text.Json.Nodes;
using JiaoLongControl.Server.Core.Controllers;
using JiaoLongControl.Server.Core.Models;
using JiaoLongControl.Server.Core.Utils;
using JiaoLongControl.Server.Interop;

namespace JiaoLongControl.Server.Core.Services;

/// <summary>
/// Rust 快照补充器：Rust 侧不依赖 LHM，因此 CPU 电压/封装功耗/CCD/逐核温度以及
/// LHM 扩展传感器分组（主板/硬盘/控制器）由本类在后台线程采样，并把缓存结果合并进
/// Sensor.GetSnapshot 的响应 JSON。只有前端近期请求过快照（3s 内）时才采样，
/// 避免窗口隐藏/托盘待机时白烧 CPU；合并本身只做一次 JSON 树改写（~0.05ms）。
/// </summary>
public sealed class RustSnapshotEnricher : IDisposable
{
    private readonly object _gate = new();
    private readonly Thread _thread;
    private long _lastRequestTick;
    private long _lastSampleTick;
    private CpuSensors? _cpu;
    private List<HardwareSensorGroup>? _extended;
    private volatile bool _disposed;

    public RustSnapshotEnricher()
    {
        _thread = new Thread(Loop)
        {
            IsBackground = true,
            Name = "RustSnapshotEnricher",
        };
        _thread.Start();
    }

    private void Touch() => Interlocked.Exchange(ref _lastRequestTick, Environment.TickCount64);

    private void Loop()
    {
        while (!_disposed)
        {
            try
            {
                long now = Environment.TickCount64;
                long last = Interlocked.Read(ref _lastRequestTick);
                if (last > 0 && now - last < 3000 && now - _lastSampleTick >= 1000)
                {
                    _lastSampleTick = now;
                    var cpu = HardwareMonitorService.ReadCpu();
                    var ext = HardwareMonitorService.ReadExtendedSensors();
                    lock (_gate)
                    {
                        _cpu = cpu;
                        _extended = ext;
                    }
                }
            }
            catch (Exception ex)
            {
                Log.For<RustSnapshotEnricher>().Warn($"LHM 补充采样失败: {ex.Message}");
            }
            Thread.Sleep(250);
        }
    }

    /// <summary>把缓存的 LHM 字段合并进 Rust 快照响应行；解析失败原样返回。</summary>
    public string Merge(string responseLine)
    {
        Touch();
        CpuSensors? cpu;
        List<HardwareSensorGroup>? ext;
        lock (_gate)
        {
            cpu = _cpu;
            ext = _extended;
        }
        if (cpu == null && ext == null) return responseLine;

        try
        {
            if (JsonNode.Parse(responseLine) is not JsonObject root ||
                root["Data"] is not JsonObject data)
                return responseLine;

            if (cpu != null && data["Cpu"] is JsonObject c)
            {
                if (cpu.Temperature > 0)
                {
                    c["Temperature"] = cpu.Temperature;
                    if (!string.IsNullOrEmpty(cpu.TemperatureSource))
                        c["TemperatureSource"] = cpu.TemperatureSource;
                }
                // LHM 未读到 (0) 时保留 Rust 自己的 MSR 功耗 / PMTable SVI3 电压读数
                if (cpu.Voltage > 0) c["Voltage"] = Math.Round(cpu.Voltage, 3);
                if (cpu.PackagePower > 0) c["PackagePower"] = Math.Round(cpu.PackagePower, 1);
                if (cpu.TctlTdie > 0) c["TctlTdie"] = cpu.TctlTdie;
                if (cpu.Ccd1Temp > 0) c["Ccd1Temp"] = cpu.Ccd1Temp;
                if (cpu.Ccd2Temp > 0) c["Ccd2Temp"] = cpu.Ccd2Temp;
                if (cpu.MaxCoreTemp > 0) c["MaxCoreTemp"] = cpu.MaxCoreTemp;
                if (cpu.MaxCoreClockMhz > 0) c["MaxCoreClockMhz"] = cpu.MaxCoreClockMhz;
                if (cpu.Vcore > 0) c["Vcore"] = cpu.Vcore;
                if (cpu.MaxVid > 0) c["MaxVid"] = cpu.MaxVid;
                if (cpu.SocVoltage > 0) c["SocVoltage"] = cpu.SocVoltage;

                var lhmByIndex = new Dictionary<int, CoreSensorInfo>();
                foreach (var core in cpu.Cores) lhmByIndex[core.Index] = core;

                if (c["CoreSensors"] is JsonArray arr && arr.Count > 0)
                {
                    foreach (var node in arr)
                    {
                        if (node is not JsonObject coreObj) continue;
                        int idx = coreObj["Index"]?.GetValue<int>() ?? -1;
                        if (!lhmByIndex.TryGetValue(idx, out var lhm)) continue;
                        if (lhm.ClockMhz > 0) coreObj["ClockMhz"] = lhm.ClockMhz;
                        if (lhm.Temperature > 0) coreObj["Temperature"] = lhm.Temperature;
                        if ((coreObj["LoadPercent"]?.GetValue<int>() ?? 0) <= 0 && lhm.LoadPercent > 0)
                            coreObj["LoadPercent"] = lhm.LoadPercent;
                    }
                }
                else if (cpu.Cores.Count > 0)
                {
                    var newArr = new JsonArray();
                    foreach (var core in cpu.Cores)
                    {
                        newArr.Add(new JsonObject
                        {
                            ["Index"] = core.Index,
                            ["ClockMhz"] = core.ClockMhz,
                            ["LoadPercent"] = core.LoadPercent,
                            ["Temperature"] = core.Temperature,
                        });
                    }
                    c["CoreSensors"] = newArr;
                }
            }

            if (ext != null)
                data["HardwareSensors"] = JsonSerializer.SerializeToNode(ext);

            // ChargeThreshold 由 Rust 快照（BatteryModule/EC）权威提供，不再用 C# 读取覆盖

            return root.ToJsonString();
        }
        catch
        {
            return responseLine;
        }
    }

    /// <summary>
    /// 合并 Status.GetStatus：版本号、电池阈值状态（C# 状态机）与 THRM 联动状态（C# 控制器）
    /// 来自主进程；接管权/温度/风扇等运行时读数来自 Rust。
    /// </summary>
    public string MergeStatus(string responseLine)
    {
        try
        {
            if (JsonNode.Parse(responseLine) is not JsonObject root ||
                root["Data"] is not JsonObject data)
                return responseLine;

            var b = Bridge.Instance;
            string version = b.Config.Version;
            if (!string.IsNullOrEmpty(version)) data["Version"] = version;
            // 电池/THRM 状态已由 Rust 权威提供（BatteryModule / ThrmState），不再用 C# 旧状态覆盖
            return root.ToJsonString();
        }
        catch
        {
            return responseLine;
        }
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        try { _thread.Join(500); } catch { }
    }
}
