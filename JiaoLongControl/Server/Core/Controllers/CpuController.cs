using System.Runtime.InteropServices;
using JiaoLongControl.Server.Core.Models;
using JiaoLongControl.Server.Core.Services;
using JiaoLongControl.Server.Core.Utils;

namespace JiaoLongControl.Server.Core.Controllers
{
    [ComVisible(true)]
    [ClassInterface(ClassInterfaceType.AutoDual)]
    public class CpuController
    {
        /// <summary>最近一次 CPU 温度读数来源: EC = EC 原生热电偶, LHM = LibreHardwareMonitor 降级, None = 均不可用</summary>
        public static string LastTempSource { get; private set; } = "EC";

        private CommandResult SetCpuPowerItem(CPUPower kind, byte value)
        {
            var res = MethodServices.SetValue(MethodName.CPUPower, new byte[2] { (byte)kind, value });
            return new CommandResult(res, res ? "设置成功" : "设置失败");
        }

        public CommandResult SetCpuShortPower(byte sp) => SetCpuPowerItem(CPUPower.ShortPower, sp);

        public CommandResult SetCpuLongPower(byte lp) => SetCpuPowerItem(CPUPower.LongPower, lp);

        public CommandResult SetCPUTempWall(byte tw) => SetCpuPowerItem(CPUPower.CpuTempWallState, tw);

        public CommandResult GetCpuUsage()
        {
            var cpu = HardwareMonitorService.ReadCpu();
            return new CommandResult(true, "获取成功", cpu.Usage);
        }

        public CommandResult GetCpuInfo()
        {
            var cpu = HardwareMonitorService.ReadCpuInfo();
            return new CommandResult(true, "获取成功", new
            {
                Name = string.IsNullOrEmpty(cpu.Name) ? "Unknown" : cpu.Name,
                Cores = cpu.Cores,
                Threads = cpu.Threads,
                BaseFreqMhz = cpu.BaseFrequencyMhz
            });
        }

        public CommandResult GetCpuFrequency()
        {
            var cpu = HardwareMonitorService.ReadCpu();
            return new CommandResult(true, "获取成功", cpu.FrequencyMhz);
        }

        public CommandResult GetCpuVoltage()
        {
            var cpu = HardwareMonitorService.ReadCpu();
            if (cpu.Voltage <= 0)
                return new CommandResult(false, "CPU 电压不可用");
            return new CommandResult(true, "获取成功", Math.Round(cpu.Voltage, 3));
        }

        public CommandResult GetCPUThermometer()
        {
            var res = MethodServices.GetValue<byte>(MethodName.CPUThermometer);
            if (res is > 0 and < 150)
            {
                LastTempSource = "EC";
                return new CommandResult(true, "读取成功", res);
            }

            // EC 原生温度传感器不可用 (0/255/异常) 时降级到 LHM, 避免趋势图/曲线掉成 0
            try
            {
                var cpu = HardwareMonitorService.ReadCpu();
                if (cpu.Temperature is > 0 and < 150)
                {
                    LastTempSource = "LHM";
                    return new CommandResult(true, "EC 温度不可用，已降级为 LHM 温度", cpu.Temperature);
                }
            }
            catch
            {
                // 降级失败, 返回原始结果
            }

            LastTempSource = "None";
            return new CommandResult(true, "读取成功", res);
        }

        public CommandResult GetPhysicalCoreCount()
        {
            var cpu = HardwareMonitorService.ReadCpuInfo();
            return new CommandResult(true, "获取成功", cpu.Cores);
        }

        /// <summary>
        /// 物理核心按 CCD 分组的拓扑 (如 7845HX: CCD0=C00-C05, CCD1=C06-C11)。
        /// 分组依据: Windows Die 拓扑优先, L3 缓存域兜底。
        /// </summary>
        public CommandResult GetCoreTopology()
        {
            try
            {
                var topo = CpuTopologyService.Read();
                return new CommandResult(true, "获取成功", new
                {
                    Cores = topo.Cores,
                    Threads = topo.Threads,
                    Source = topo.Source,
                    Groups = topo.Groups.Select(g => new
                    {
                        g.Index,
                        g.Name,
                        Cores = g.Cores,
                    }).ToList(),
                });
            }
            catch (Exception ex)
            {
                return new CommandResult(false, $"读取核心拓扑失败：{ex.Message}");
            }
        }

        /// <summary>CPU 封装功耗 (W), 来自 LibreHardwareMonitor 的 Package Power 传感器。</summary>
        public CommandResult GetCpuPower()
        {
            try
            {
                var cpu = HardwareMonitorService.ReadCpu();
                if (cpu.PackagePower <= 0)
                    return new CommandResult(false, "CPU 功耗传感器不可用", 0.0);
                return new CommandResult(true, "获取成功", Math.Round(cpu.PackagePower, 1));
            }
            catch (Exception ex)
            {
                return new CommandResult(false, $"读取 CPU 功耗失败：{ex.Message}", 0.0);
            }
        }
    }
}
