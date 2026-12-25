using System.Globalization;
using System.Management;
using JiaoLongControl.Server.Core.Models;
using JiaoLongControl.Server.Core.Native;
using JiaoLongControl.Server.Core.Services;
using JiaoLongControl.Server.Core.Utils;
using JiaoLongControl.Server.Interop;

namespace JiaoLongControl.Server.Core.Controllers;

/// <summary>传感器总览: 汇总 CPU/GPU/内存/硬盘/主板/供电/风扇/EC 传感器, 供「传感器」页轮询。</summary>
[System.Runtime.InteropServices.ComVisible(true)]
[System.Runtime.InteropServices.ClassInterface(System.Runtime.InteropServices.ClassInterfaceType.AutoDual)]
public class SensorController
{
    private static readonly object HealthGate = new();
    private static object? _cachedHealth;
    private static long _healthAt;
    private static readonly Log Logger = Log.For<SensorController>();

    // 静态硬件信息 (内存条规格 / 物理硬盘型号), WMI 查询较慢, 缓存起来
    private static readonly object ModuleGate = new();
    private static List<MemoryModuleInfo>? _memModules;
    private static long _modulesAt;
    private static readonly object DiskGate = new();
    private static List<PhysicalDiskInfo>? _physicalDisks;
    private static long _disksAt;
    private const int StaticInfoRetryMs = 30000;

    public sealed class MemoryModuleInfo
    {
        public string Slot { get; set; } = "";
        public double CapacityGb { get; set; }
        public int SpeedMhz { get; set; }
        public int ConfiguredMhz { get; set; }
        public string Manufacturer { get; set; } = "";
        public string PartNumber { get; set; } = "";
        public string MemoryType { get; set; } = "";
    }

    public sealed class PhysicalDiskInfo
    {
        public string Model { get; set; } = "";
        public double SizeGb { get; set; }
        public string InterfaceType { get; set; } = "";
        public string MediaType { get; set; } = "";
    }

    private static double Number(Func<CommandResult> call, double fallback = 0)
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

    private static string Text(Func<CommandResult> call, string fallback = "")
    {
        try
        {
            var res = call();
            return res?.Success == true ? res.Data?.ToString() ?? fallback : fallback;
        }
        catch
        {
            return fallback;
        }
    }

    private static int ToInt(object? value)
    {
        try
        {
            return value == null ? 0 : Convert.ToInt32(value, CultureInfo.InvariantCulture);
        }
        catch
        {
            return 0;
        }
    }

    private static List<MemoryModuleInfo> ReadMemoryModules()
    {
        lock (ModuleGate)
        {
            long now = Environment.TickCount64;
            if (_memModules != null && (now - _modulesAt < StaticInfoRetryMs || _memModules.Count > 0))
                return _memModules;

            var list = new List<MemoryModuleInfo>();
            try
            {
                using var searcher = new ManagementObjectSearcher(
                    "SELECT DeviceLocator, Capacity, Speed, ConfiguredClockSpeed, Manufacturer, PartNumber, SMBIOSMemoryType FROM Win32_PhysicalMemory");
                foreach (ManagementObject mo in searcher.Get())
                {
                    using (mo)
                    {
                        try
                        {
                            double capGb = Convert.ToDouble(mo["Capacity"] ?? 0, CultureInfo.InvariantCulture) /
                                           (1024.0 * 1024 * 1024);
                            int speed = ToInt(mo["Speed"]);
                            int configured = ToInt(mo["ConfiguredClockSpeed"]);
                            int typeCode = ToInt(mo["SMBIOSMemoryType"]);
                            list.Add(new MemoryModuleInfo
                            {
                                Slot = (mo["DeviceLocator"]?.ToString() ?? "").Trim(),
                                CapacityGb = Math.Round(capGb, 1),
                                SpeedMhz = speed > 0 ? speed : configured,
                                ConfiguredMhz = configured,
                                Manufacturer = (mo["Manufacturer"]?.ToString() ?? "").Trim(),
                                PartNumber = (mo["PartNumber"]?.ToString() ?? "").Trim(),
                                MemoryType = MemoryTypeName(typeCode),
                            });
                        }
                        catch
                        {
                            // 单条内存解析失败不影响其它
                        }
                    }
                }
            }
            catch (Exception ex)
            {
                Logger.Warn($"读取内存条信息失败: {ex.Message}");
            }

            _memModules = list;
            _modulesAt = now;
            return list;
        }
    }

    private static string MemoryTypeName(int code) => code switch
    {
        20 => "DDR",
        21 => "DDR2",
        24 => "DDR3",
        26 or 27 => "DDR4",
        30 => "LPDDR4",
        34 => "DDR5",
        35 => "LPDDR5",
        _ => code > 0 ? $"类型 {code}" : "",
    };

    private static List<PhysicalDiskInfo> ReadPhysicalDisks()
    {
        lock (DiskGate)
        {
            long now = Environment.TickCount64;
            if (_physicalDisks != null && (now - _disksAt < StaticInfoRetryMs || _physicalDisks.Count > 0))
                return _physicalDisks;

            var list = new List<PhysicalDiskInfo>();
            try
            {
                using var searcher = new ManagementObjectSearcher(
                    "SELECT Model, Size, InterfaceType, MediaType FROM Win32_DiskDrive");
                foreach (ManagementObject mo in searcher.Get())
                {
                    using (mo)
                    {
                        try
                        {
                            long size = 0;
                            long.TryParse(mo["Size"]?.ToString(), out size);
                            if (size <= 0) continue;
                            list.Add(new PhysicalDiskInfo
                            {
                                Model = (mo["Model"]?.ToString() ?? "").Trim(),
                                SizeGb = Math.Round(size / (1024.0 * 1024 * 1024), 1),
                                InterfaceType = (mo["InterfaceType"]?.ToString() ?? "").Trim(),
                                MediaType = (mo["MediaType"]?.ToString() ?? "").Trim(),
                            });
                        }
                        catch
                        {
                            // 单块硬盘解析失败跳过
                        }
                    }
                }
            }
            catch (Exception ex)
            {
                Logger.Warn($"读取物理硬盘信息失败: {ex.Message}");
            }

            _physicalDisks = list;
            _disksAt = now;
            return list;
        }
    }

    private static string FormatUptime(long ms)
    {
        var t = TimeSpan.FromMilliseconds(ms);
        return t.TotalDays >= 1
            ? $"{(int)t.TotalDays}天 {t.Hours:D2}:{t.Minutes:D2}"
            : $"{t.Hours:D2}:{t.Minutes:D2}";
    }

    /// <summary>读取 EC 内部温度寄存器 TSR6..TSR9 (只读, 失败返回 -1)。</summary>
    private static (int Tsr6, int Tsr7, int Tsr8, int Tsr9) ReadEcTemperatures()
    {
        int Read(ushort address)
        {
            return EcKbcChannel.Read(address, out byte value, out _, poisonOnFail: false) ? value : -1;
        }
        return (Read(0x841C), Read(0x841D), Read(0x841E), Read(0x841F));
    }

    public CommandResult GetSnapshot()
    {
        try
        {
            var b = Bridge.Instance;
            var cpu = HardwareMonitorService.ReadCpu();
            var cpuInfo = HardwareMonitorService.ReadCpuInfo();
            var ecTemps = ReadEcTemperatures();

            RyzenSmuController.VrmTelemetry vrm;
            try { vrm = b.RyzenSmu.ReadVrmTelemetry(); }
            catch (Exception ex)
            {
                Logger.Warn($"读取 VRM 供电温度失败: {ex.Message}");
                vrm = new RyzenSmuController.VrmTelemetry { Error = ex.Message };
            }

            List<HardwareSensorGroup> extended;
            try { extended = HardwareMonitorService.ReadExtendedSensors(); }
            catch (Exception ex)
            {
                Logger.Warn($"读取扩展传感器失败: {ex.Message}");
                extended = new List<HardwareSensorGroup>();
            }

            object? storage = null;
            try { storage = b.SystemInfo.GetStorageInfo().Data; }
            catch (Exception ex) { Logger.Warn($"传感器读取存储失败: {ex.Message}"); }

            object? power = null;
            try { power = b.SystemInfo.GetPowerStatus().Data; }
            catch (Exception ex) { Logger.Warn($"传感器读取电源失败: {ex.Message}"); }

            object? health = null;
            lock (HealthGate)
            {
                long now = Environment.TickCount64;
                if (_cachedHealth == null || now - _healthAt >= 5000)
                {
                    try
                    {
                        var h = b.Battery.GetHealth();
                        if (h.Success) _cachedHealth = h.Data;
                        _healthAt = now;
                    }
                    catch (Exception ex)
                    {
                        Logger.Warn($"传感器读取电池健康失败: {ex.Message}");
                    }
                }
                health = _cachedHealth;
            }

            bool chargeEnabled = false, chargePaused = false;
            int chargeLow = 0, chargeHigh = 0;
            try
            {
                var cs = b.Battery.GetChargeSummaryCached();
                chargeEnabled = cs.Enabled;
                chargeLow = cs.Low;
                chargeHigh = cs.High;
                chargePaused = cs.Paused;
            }
            catch { /* 忽略 */ }

            int cpuFan = 0, gpuFan = 0;
            try
            {
                var f = b.Fan.GetFanSpeed();
                if (f.Success && f.Data is FanSpeedInfo info)
                {
                    cpuFan = info.CPUFanSpeed;
                    gpuFan = info.GPUFanSpeed;
                }
            }
            catch { /* 忽略 */ }

            // 当前 CPU 档位参数 (只读配置, 便于对照实测功耗/温度)
            string profileName = "";
            int pl1 = 0, pl2 = 0, tempWall = 0;
            uint maxFreqMhz = 0;
            bool turbo = true;
            try
            {
                var active = b.Config.Cpu.Active;
                profileName = active.Name;
                pl1 = active.CpuLongPower;
                pl2 = active.CpuShortPower;
                tempWall = active.CpuTempWall;
                maxFreqMhz = active.CpuMaxFrequency;
                turbo = active.CpuTurbo;
            }
            catch { /* 配置未就绪时忽略 */ }

            // GPU 扩展读数 (NVML), 每项单独容错, 某一项不支持不影响其它
            double memUsedMb = 0, memTotalMb = 0, memFreeMb = 0;
            double powerLimitW = 0;
            int fanPercent = -1, pState = -1, pcieGen = 0, pcieWidth = 0;
            int maxSmMhz = 0, maxMemMhz = 0;
            string throttle = "";
            try
            {
                var mi = NvmlInterop.GetGpuMemoryInfo(0);
                memTotalMb = Math.Round(mi.TotalMb, 0);
                memUsedMb = Math.Round(mi.UsedMb, 0);
                memFreeMb = Math.Round(mi.FreeMb, 0);
            }
            catch { /* NVML 不可用 */ }
            try { powerLimitW = Math.Round(NvmlInterop.GetGpuPowerLimitWatts(0), 1); } catch { }
            try { fanPercent = NvmlInterop.GetGpuFanPercent(0); } catch { }
            try { pState = NvmlInterop.GetGpuPerformanceState(0); } catch { }
            try { throttle = NvmlInterop.GetGpuThrottleReasons(0); } catch { }
            try
            {
                var pcie = NvmlInterop.GetGpuPcieLink(0);
                pcieGen = pcie.Gen;
                pcieWidth = pcie.Width;
            }
            catch { }
            try { maxSmMhz = NvmlInterop.GetMaxSmClockMhz(0); } catch { }
            try { maxMemMhz = NvmlInterop.GetMaxMemClockMhz(0); } catch { }

            return new CommandResult(true, "获取成功", new
            {
                Timestamp = DateTime.Now.ToString("HH:mm:ss"),
                Uptime = FormatUptime(Environment.TickCount64),
                Cpu = new
                {
                    Name = string.IsNullOrEmpty(cpuInfo.Name) ? "Unknown CPU" : cpuInfo.Name,
                    Cores = cpuInfo.Cores,
                    Threads = cpuInfo.Threads,
                    BaseFreqMhz = cpuInfo.BaseFrequencyMhz,
                    cpu.Usage,
                    cpu.FrequencyMhz,
                    Voltage = Math.Round(cpu.Voltage, 3),
                    cpu.Temperature,
                    PackagePower = Math.Round(cpu.PackagePower, 1),
                    cpu.TemperatureSource,
                    cpu.TctlTdie,
                    cpu.Ccd1Temp,
                    cpu.Ccd2Temp,
                    cpu.MaxCoreTemp,
                    cpu.MaxCoreClockMhz,
                    cpu.Vcore,
                    cpu.MaxVid,
                    cpu.SocVoltage,
                    ProfileName = profileName,
                    Pl1 = pl1,
                    Pl2 = pl2,
                    TempWall = tempWall,
                    MaxFrequencyMhz = maxFreqMhz,
                    Turbo = turbo,
                    EcTsr6 = ecTemps.Tsr6,
                    EcTsr7 = ecTemps.Tsr7,
                    EcTsr8 = ecTemps.Tsr8,
                    EcTsr9 = ecTemps.Tsr9,
                    VrmVddTemp = vrm.VddTemp,
                    VrmSocTemp = vrm.SocTemp,
                    VrmMiscTemp = vrm.MiscTemp,
                    VrmTableVersion = vrm.TableVersion > 0 ? $"0x{vrm.TableVersion:X8}" : "",
                    VrmError = vrm.Error ?? "",
                    CoreSensors = cpu.Cores,
                },
                Gpu = new
                {
                    Name = Text(() => b.NvidiaGpu.GetGpuName(), "N/A"),
                    DriverVersion = Text(() => b.NvidiaGpu.GetGpuDriverVersion(), "N/A"),
                    MemoryTotal = Text(() => b.NvidiaGpu.GetGpuMemoryTotal(), "N/A"),
                    BusWidth = Text(() => b.NvidiaGpu.GetGpuBusWidth(), "N/A"),
                    Utilization = Number(() => b.NvidiaGpu.GetGpuUtilization()),
                    MemoryUtilization = Number(() => b.NvidiaGpu.GetGpuMemoryUtilization()),
                    CoreClock = Number(() => b.NvidiaGpu.GetGpuCoreClock()),
                    MemoryClock = Number(() => b.NvidiaGpu.GetGpuMemoryClock()),
                    Temperature = Number(() => b.NvidiaGpu.GetGpuTemperature()),
                    PowerW = Math.Round(Number(() => b.NvidiaGpu.GetGpuPower()), 1),
                    FanRpm = Number(() => b.NvidiaGpu.GetGpuFanSpeed()),
                    MemoryTotalMb = memTotalMb,
                    MemoryUsedMb = memUsedMb,
                    MemoryFreeMb = memFreeMb,
                    PowerLimitW = powerLimitW,
                    FanPercent = fanPercent,
                    PState = pState,
                    Throttle = throttle,
                    PcieGen = pcieGen,
                    PcieWidth = pcieWidth,
                    MaxSmMhz = maxSmMhz,
                    MaxMemMhz = maxMemMhz,
                },
                Storage = storage,
                MemoryModules = ReadMemoryModules(),
                PhysicalDisks = ReadPhysicalDisks(),
                HardwareSensors = extended,
                Power = power,
                BatteryHealth = health,
                ChargeThreshold = new { Enabled = chargeEnabled, Low = chargeLow, High = chargeHigh, Paused = chargePaused },
                Fans = new { CpuRpm = cpuFan, GpuRpm = gpuFan },
            });
        }
        catch (Exception ex)
        {
            return new CommandResult(false, $"读取传感器失败: {ex.Message}");
        }
    }
}
