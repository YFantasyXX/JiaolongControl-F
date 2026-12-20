using System.Diagnostics;
using JiaoLongControl.Server.Core.Models;
using JiaoLongControl.Server.Core.Utils;
using LibreHardwareMonitor.Hardware;
using Microsoft.Win32;

namespace JiaoLongControl.Server.Core.Services
{
    public sealed class CpuHardwareInfo
    {
        public string Name { get; set; } = "";
        public int Cores { get; set; }
        public int Threads { get; set; }
        public int BaseFrequencyMhz { get; set; }
    }

    public sealed class CoreSensorInfo
    {
        public int Index { get; set; }
        public int ClockMhz { get; set; }
        public int LoadPercent { get; set; }
        public int Temperature { get; set; }
    }

    public sealed class CpuSensors
    {
        public int Usage { get; set; }
        public int FrequencyMhz { get; set; }
        public double Voltage { get; set; }
        public int Temperature { get; set; }
        public double PackagePower { get; set; }
        /// <summary>温度数据来源: LHM (LibreHardwareMonitor) / EC (原生传感器降级) / 空=不可用</summary>
        public string TemperatureSource { get; set; } = "";
        /// <summary>逐物理核心读数 (0 起始索引; 取不到某项时为 0)</summary>
        public List<CoreSensorInfo> Cores { get; set; } = new();
        // --- 扩展传感器 (Zen4: Tctl/Tdie、每 CCD 温度、最高 VID、SoC 电压等) ---
        public double TctlTdie { get; set; }
        public int Ccd1Temp { get; set; }
        public int Ccd2Temp { get; set; }
        public int MaxCoreTemp { get; set; }
        public int MaxCoreClockMhz { get; set; }
        public double Vcore { get; set; }
        public double MaxVid { get; set; }
        public double SocVoltage { get; set; }
    }

    /// <summary>单个 LHM 传感器读数 (主板/硬盘/GPU/控制器等扩展传感器用)</summary>
    public sealed class SensorReading
    {
        public string Type { get; set; } = "";
        public string Name { get; set; } = "";
        public double Value { get; set; }
    }

    /// <summary>一组同类硬件 (一块硬盘 / 显卡 / 主板 SuperIO 等) 的传感器读数</summary>
    public sealed class HardwareSensorGroup
    {
        public string Category { get; set; } = "";
        public string Name { get; set; } = "";
        public List<SensorReading> Sensors { get; set; } = new();
    }

    public static class HardwareMonitorService
    {
        private const int CacheMilliseconds = 300;

        private static readonly Log Logger = Log.For(nameof(HardwareMonitorService));
        private static readonly object Gate = new();
        private static readonly int BaseFrequencyMhz = ReadBaseFrequency();
        private static PerformanceCounter? _perfCounter;
        private static bool _perfCounterUnavailable;
        private static Computer? _computer;
        private static CpuSensors? _cached;
        private static long _cachedAt;
        private static CpuHardwareInfo? _info;

        public static CpuHardwareInfo ReadCpuInfo()
        {
            if (!Monitor.TryEnter(Gate))
                return _info ?? new CpuHardwareInfo
                {
                    Threads = Environment.ProcessorCount,
                    BaseFrequencyMhz = BaseFrequencyMhz,
                };

            try
            {
                if (_info != null)
                    return _info;

                var info = ReadCpuInfoCore();
                if (!string.IsNullOrEmpty(info.Name))
                    _info = info;
                return info;
            }
            finally
            {
                Monitor.Exit(Gate);
            }
        }

        private static CpuHardwareInfo ReadCpuInfoCore()
        {
            var info = new CpuHardwareInfo
            {
                Threads = Environment.ProcessorCount,
                BaseFrequencyMhz = ReadBaseFrequency(),
            };

            try
            {
                _computer ??= Open();
                foreach (var hardware in _computer.Hardware)
                {
                    if (hardware.HardwareType != HardwareType.Cpu)
                        continue;

                    info.Name = hardware.Name;
                    info.Cores = hardware.Sensors.Count(s =>
                        s.SensorType == SensorType.Clock &&
                        !s.Name.Contains("Effective") &&
                        (s.Name.StartsWith("Core #") || s.Name.StartsWith("CPU Core #")));
                    break;
                }
            }
            catch
            {
            }

            return info;
        }

        private static int ReadBaseFrequency()
        {
            try
            {
                using var key = Registry.LocalMachine.OpenSubKey(
                    @"HARDWARE\DESCRIPTION\System\CentralProcessor\0");
                return Convert.ToInt32(key?.GetValue("~MHz") ?? 0);
            }
            catch
            {
                return 0;
            }
        }

        public static CpuSensors ReadCpu()
        {
            if (!Monitor.TryEnter(Gate))
                return _cached ?? new CpuSensors();

            try
            {
                long now = Environment.TickCount64;
                if (_cached != null && now - _cachedAt < CacheMilliseconds)
                    return _cached;

                var totalSw = Stopwatch.StartNew();
                long openMs = 0, updateMs = 0, collectMs = 0;
                var sensors = new CpuSensors();
                try
                {
                    var openSw = Stopwatch.StartNew();
                    _computer ??= Open();
                    openMs = openSw.ElapsedMilliseconds;

                    foreach (var hardware in _computer.Hardware)
                    {
                        if (hardware.HardwareType != HardwareType.Cpu)
                            continue;

                        var updateSw = Stopwatch.StartNew();
                        hardware.Update();
                        updateMs = updateSw.ElapsedMilliseconds;

                        var collectSw = Stopwatch.StartNew();
                        Collect(hardware, sensors);
                        collectMs = collectSw.ElapsedMilliseconds;
                        break;
                    }
                }
                catch
                {
                }

                // EC 原生温度降级: LHM 读写失败或未提供温度时, 用 EC 热电偶 (MethodName.CPUThermometer) 兜底
                if (sensors.Temperature is <= 0 or >= 150)
                {
                    try
                    {
                        byte ecTemp = MethodServices.GetValue<byte>(MethodName.CPUThermometer);
                        if (ecTemp is > 0 and < 150)
                        {
                            sensors.Temperature = ecTemp;
                            sensors.TemperatureSource = "EC";
                        }
                    }
                    catch
                    {
                        // 忽略降级失败
                    }
                }
                else if (string.IsNullOrEmpty(sensors.TemperatureSource))
                {
                    sensors.TemperatureSource = "LHM";
                }

                if (totalSw.ElapsedMilliseconds > 500)
                    Logger.Info($"LHM ReadCpu: open={openMs} update={updateMs} collect={collectMs} total={totalSw.ElapsedMilliseconds}ms");

                _cached = sensors;
                _cachedAt = now;
                return sensors;
            }
            finally
            {
                Monitor.Exit(Gate);
            }
        }

        private static Computer Open()
        {
            var computer = new Computer { IsCpuEnabled = true };
            var sw = Stopwatch.StartNew();
            computer.Open();
            Logger.Info($"LHM Open: {sw.ElapsedMilliseconds}ms");
            return computer;
        }

        private static void Collect(IHardware hardware, CpuSensors sensors)
        {
            double averageClock = 0;
            double coreClockSum = 0;
            int coreClockCount = 0;
            var coreVid = new List<double>();
            double? vcore = null;
            double? socVoltage = null;
            double? tctlDie = null;
            double? tdie = null;
            double maxTemperature = 0;
            double ccd1 = 0, ccd2 = 0, maxVid = 0;
            var loads = new Dictionary<int, double>();
            var coreMap = new SortedDictionary<int, CoreSensorInfo>();
            CoreSensorInfo CoreAt(int idx)
            {
                if (!coreMap.TryGetValue(idx, out var info))
                {
                    info = new CoreSensorInfo { Index = idx };
                    coreMap[idx] = info;
                }
                return info;
            }

            foreach (var sensor in hardware.Sensors)
            {
                if (sensor.Value is not { } value)
                    continue;

                switch (sensor.SensorType)
                {
                    case SensorType.Load:
                        if (sensor.Name == "CPU Total")
                            sensors.Usage = (int)Math.Round(value);
                        if (sensor.Name.Contains("Core", StringComparison.OrdinalIgnoreCase) &&
                            !sensor.Name.Contains("Total", StringComparison.OrdinalIgnoreCase) &&
                            TryParseCoreIndex(sensor.Name, out int loadIdx))
                        {
                            // 逐核负载先收集, 循环结束后按物理核合并 (LHM 在 SMT 上给出的负载条数是线程数)
                            loads[loadIdx] = Math.Clamp(value, 0, 100);
                        }
                        break;

                    case SensorType.Clock:
                        if (sensor.Name == "Cores (Average)")
                            averageClock = value;
                        else if (!sensor.Name.Contains("Effective") && sensor.Name.StartsWith("Core #"))
                        {
                            coreClockSum += value;
                            coreClockCount++;
                        }
                        if (!sensor.Name.Contains("Effective", StringComparison.OrdinalIgnoreCase) &&
                            TryParseCoreIndex(sensor.Name, out int clockIdx))
                        {
                            CoreAt(clockIdx).ClockMhz = (int)Math.Round(value);
                        }
                        break;

                    case SensorType.Voltage:
                        if (sensor.Name.Contains("Vcore"))
                            vcore ??= value;
                        else if (sensor.Name.Contains("SoC", StringComparison.OrdinalIgnoreCase))
                            socVoltage ??= value;
                        else if (sensor.Name.Contains("VID"))
                        {
                            coreVid.Add(value);
                            if (value > maxVid) maxVid = value;
                        }
                        break;

                    case SensorType.Temperature:
                        if (value <= 0)
                            break;
                        if (sensor.Name.Contains("Tctl/Tdie"))
                            tctlDie ??= value;
                        else if (sensor.Name.Contains("Tdie"))
                            tdie ??= value;
                        if (sensor.Name.Contains("CCD1"))
                            ccd1 = value;
                        else if (sensor.Name.Contains("CCD2"))
                            ccd2 = value;
                        if (value > maxTemperature)
                            maxTemperature = value;
                        if (sensor.Name.Contains("Core", StringComparison.OrdinalIgnoreCase) &&
                            !sensor.Name.Contains("Tctl", StringComparison.OrdinalIgnoreCase) &&
                            !sensor.Name.Contains("Tdie", StringComparison.OrdinalIgnoreCase) &&
                            !sensor.Name.Contains("Average", StringComparison.OrdinalIgnoreCase) &&
                            TryParseCoreIndex(sensor.Name, out int tempIdx))
                        {
                            CoreAt(tempIdx).Temperature = (int)Math.Round(value);
                        }
                        break;

                    case SensorType.Power:
                        if (sensor.Name == "Package")
                            sensors.PackagePower = value;
                        break;
                }
            }

            // 逐核负载合并按物理核:
            // Ryzen 7845HX 等 SMT CPU 是 12 物理核 / 24 线程, LHM 的每核心负载传感器按线程给出
            // ("CPU Core #1..#24"), 而频率/温度只按物理核给出 (#1..#12)。之前把 #13..#24 也当独立核心,
            // 导致多出 12 张没有频率/温度的卡片。这里把线程索引超出的负载折算回对应物理核取平均。
            var physIndices = coreMap.Keys.OrderBy(k => k).ToList();
            if (loads.Count > 0)
            {
                if (physIndices.Count == 0)
                {
                    // 本机只给了负载没有频率/温度: 原样保留
                    foreach (var (idx, val) in loads)
                        CoreAt(idx).LoadPercent = (int)Math.Round(val);
                }
                else
                {
                    int minIdx = physIndices[0];
                    int maxIdx = physIndices[^1];
                    int span = maxIdx - minIdx + 1;
                    var loadSum = new Dictionary<int, double>();
                    var loadCnt = new Dictionary<int, int>();
                    foreach (var (idx, val) in loads)
                    {
                        int target = idx;
                        if (!coreMap.ContainsKey(idx) && idx > maxIdx && idx - span >= minIdx &&
                            coreMap.ContainsKey(idx - span))
                        {
                            target = idx - span;
                        }
                        if (!coreMap.ContainsKey(target)) continue;
                        loadSum[target] = loadSum.TryGetValue(target, out var s) ? s + val : val;
                        loadCnt[target] = loadCnt.TryGetValue(target, out var c) ? c + 1 : 1;
                    }
                    foreach (var kv in loadSum)
                        CoreAt(kv.Key).LoadPercent =
                            (int)Math.Round(Math.Clamp(kv.Value / loadCnt[kv.Key], 0, 100));
                }
            }

            sensors.Cores = coreMap.Values.ToList();
            sensors.TctlTdie = Math.Round(tctlDie ?? tdie ?? 0, 1);
            sensors.Ccd1Temp = (int)Math.Round(ccd1);
            sensors.Ccd2Temp = (int)Math.Round(ccd2);
            sensors.Vcore = Math.Round(vcore ?? 0, 3);
            sensors.MaxVid = Math.Round(maxVid, 3);
            sensors.SocVoltage = Math.Round(socVoltage ?? 0, 3);
            if (coreMap.Count > 0)
            {
                sensors.MaxCoreTemp = coreMap.Values.Max(c => c.Temperature);
                sensors.MaxCoreClockMhz = coreMap.Values.Max(c => c.ClockMhz);
            }

            double lhmClock = averageClock > 0
                ? averageClock
                : coreClockCount > 0 ? coreClockSum / coreClockCount : 0;
            int perfClock = ReadFrequencyMhz();
            sensors.FrequencyMhz = perfClock > 0 ? perfClock : (int)Math.Round(lhmClock);
            sensors.Voltage = vcore ?? (coreVid.Count > 0 ? coreVid.Average() : 0);
            sensors.Temperature = (int)Math.Round(tctlDie ?? tdie ?? maxTemperature);
        }

        // ===================== 扩展传感器: GPU / 主板 / 硬盘 / 控制器 / 内存 (LHM) =====================

        private static readonly object ExtGate = new();
        private static Computer? _extComputer;
        private static List<HardwareSensorGroup>? _extCached;
        private static long _extCachedAt;
        private const int ExtCacheMilliseconds = 2500;

        /// <summary>
        /// 读取 CPU 之外的硬件传感器 (GPU 热点/显存结温、主板 SuperIO、NVMe 温度/寿命、EC 控制器等)。
        /// 独立 LHM 实例 + 2.5s 缓存, 避免拖慢原有 CPU 读数路径; 任一硬件读取失败只跳过该硬件。
        /// </summary>
        public static List<HardwareSensorGroup> ReadExtendedSensors()
        {
            if (!Monitor.TryEnter(ExtGate))
                return _extCached ?? new List<HardwareSensorGroup>();

            try
            {
                long now = Environment.TickCount64;
                if (_extCached != null && now - _extCachedAt < ExtCacheMilliseconds)
                    return _extCached;

                var sw = Stopwatch.StartNew();
                var groups = new List<HardwareSensorGroup>();
                try
                {
                    if (_extComputer == null)
                    {
                        // 内存条规格已由 WMI 提供 (Win32_PhysicalMemory), 不再用 LHM 读内存
                        // (会输出几十项时序参数, 噪声太大)
                        _extComputer = new Computer
                        {
                            IsGpuEnabled = true,
                            IsMotherboardEnabled = true,
                            IsStorageEnabled = true,
                            IsControllerEnabled = true,
                        };
                        _extComputer.Open();
                    }

                    foreach (var hardware in _extComputer.Hardware)
                    {
                        try { hardware.Update(); }
                        catch (Exception ex)
                        {
                            Logger.Warn($"LHM 扩展硬件更新失败 [{hardware.Name}]: {ex.Message}");
                            continue;
                        }

                        string category = CategoryOf(hardware.HardwareType);
                        var group = new HardwareSensorGroup { Category = category, Name = hardware.Name };
                        CollectReadings(hardware, group);
                        if (group.Sensors.Count > 0)
                            groups.Add(group);

                        foreach (var sub in hardware.SubHardware)
                        {
                            try
                            {
                                sub.Update();
                                var subGroup = new HardwareSensorGroup
                                {
                                    Category = CategoryOf(sub.HardwareType),
                                    Name = $"{hardware.Name} / {sub.Name}",
                                };
                                CollectReadings(sub, subGroup);
                                if (subGroup.Sensors.Count > 0)
                                    groups.Add(subGroup);
                            }
                            catch
                            {
                                // 单个子硬件失败忽略
                            }
                        }
                    }
                }
                catch (Exception ex)
                {
                    Logger.Warn($"LHM 扩展传感器读取失败: {ex.Message}");
                }

                if (sw.ElapsedMilliseconds > 400)
                    Logger.Info($"LHM ReadExtendedSensors: {sw.ElapsedMilliseconds}ms, {groups.Count} 组");
                _extCached = groups;
                _extCachedAt = now;
                return groups;
            }
            finally
            {
                Monitor.Exit(ExtGate);
            }
        }

        private static string CategoryOf(HardwareType type) => type switch
        {
            HardwareType.GpuNvidia or HardwareType.GpuAmd or HardwareType.GpuIntel => "Gpu",
            HardwareType.Storage => "Storage",
            HardwareType.Motherboard or HardwareType.SuperIO => "Motherboard",
            HardwareType.Memory => "Memory",
            HardwareType.Battery => "Battery",
            _ => type.ToString(),
        };

        /// <summary>
        /// 过滤 LHM 的传感器输出: 只保留对散热/性能有参考意义的读数。
        /// 丢弃 D3D 引擎计数器、PCIe Rx/Tx、显存时序 (tRFC/tRCD/...)、NVMe 通电次数/累计读写量、
        /// 温度上下限阈值等小众或常量项, 避免页面被几十个无意义标签淹没。
        /// </summary>
        private static bool IsMeaningfulSensor(string category, ISensor sensor)
        {
            string name = sensor.Name;
            var type = sensor.SensorType;
            switch (category)
            {
                case "Gpu":
                    return type switch
                    {
                        SensorType.Temperature =>
                            name is "GPU Core" or "GPU Hot Spot" or "GPU Memory Junction" ||
                            name.Contains("Hot Spot", StringComparison.OrdinalIgnoreCase) ||
                            name.Contains("Memory Junction", StringComparison.OrdinalIgnoreCase),
                        SensorType.Load => name == "GPU Core",
                        SensorType.Clock => name is "GPU Core" or "GPU Memory",
                        SensorType.Power =>
                            name.StartsWith("GPU Package", StringComparison.OrdinalIgnoreCase) ||
                            name.StartsWith("GPU Power", StringComparison.OrdinalIgnoreCase),
                        SensorType.Fan => name.Contains("Fan", StringComparison.OrdinalIgnoreCase),
                        _ => false,
                    };

                case "Storage":
                    return type switch
                    {
                        SensorType.Temperature =>
                            name.StartsWith("Composite Temperature", StringComparison.OrdinalIgnoreCase) ||
                            (name.StartsWith("Temperature", StringComparison.OrdinalIgnoreCase) &&
                             !name.Contains('#')),
                        SensorType.Level => name is "Life" or "Remaining Life" or "Used Space",
                        SensorType.Throughput =>
                            name.StartsWith("Read Rate", StringComparison.OrdinalIgnoreCase) ||
                            name.StartsWith("Write Rate", StringComparison.OrdinalIgnoreCase),
                        SensorType.Load => name is "Read Activity" or "Write Activity",
                        _ => false,
                    };

                case "Motherboard":
                case "EmbeddedController":
                case "Controller":
                    return type is SensorType.Temperature or SensorType.Fan or SensorType.Voltage
                        or SensorType.Power;

                default:
                    return false;
            }
        }

        private static void CollectReadings(IHardware hardware, HardwareSensorGroup group)
        {
            foreach (var sensor in hardware.Sensors)
            {
                if (sensor.Value is not { } value)
                    continue;
                if (double.IsNaN(value) || double.IsInfinity(value))
                    continue;
                if (sensor.SensorType == SensorType.TimeSpan)
                    continue;
                if (!IsMeaningfulSensor(group.Category, sensor))
                    continue;
                var reading = new SensorReading
                {
                    Type = sensor.SensorType.ToString(),
                    Name = sensor.Name,
                    Value = Math.Round(value, 2),
                };
                group.Sensors.Add(reading);
            }
        }

        private static bool TryParseCoreIndex(string name, out int index)
        {
            index = -1;
            int hash = name.IndexOf("#", StringComparison.Ordinal);
            if (hash < 0) return false;
            int i = hash + 1;
            while (i < name.Length && name[i] == ' ') i++;
            int start = i;
            while (i < name.Length && char.IsDigit(name[i])) i++;
            if (i == start) return false;
            return int.TryParse(name.AsSpan(start, i - start), out index) && index >= 0;
        }

        private static int ReadFrequencyMhz()
        {
            if (_perfCounter == null && !_perfCounterUnavailable)
            {
                try
                {
                    var counter = new PerformanceCounter(
                        "Processor Information", "% Processor Performance", "_Total");
                    counter.NextValue();
                    _perfCounter = counter;
                }
                catch
                {
                    _perfCounterUnavailable = true;
                }
            }

            if (_perfCounter == null || BaseFrequencyMhz <= 0)
                return 0;

            try
            {
                return (int)Math.Round(_perfCounter.NextValue() / 100.0 * BaseFrequencyMhz);
            }
            catch
            {
                return 0;
            }
        }
    }
}
