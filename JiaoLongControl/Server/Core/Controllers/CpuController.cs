using System.Runtime.InteropServices;
using JiaoLongControl.Server.Core.Models;
using JiaoLongControl.Server.Core.Services;
using JiaoLongControl.Server.Core.Utils;
using JiaoLongControl.Server.Interop;

namespace JiaoLongControl.Server.Core.Controllers
{
    [ComVisible(true)]
    [ClassInterface(ClassInterfaceType.AutoDual)]
    public class CpuController
    {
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
            return new CommandResult(true, $"读取成功", res);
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

        /// <summary>
        /// 原厂 EC 功耗墙 (只读): EC RAM 0x783..0x786 依次为 PL1 / PL2 / PL4 (W) 与 TCC (℃)。
        /// 对应官方控制台的 SPL / SPPT / FPPT / Tj Max, 与 SMU 设定是两条互相独立的路径。
        /// </summary>
        public CommandResult GetEcPowerLimits()
        {
            try
            {
                var fan = Bridge.Instance.Fan;
                if (fan == null || !fan.IsInitialized)
                    return new CommandResult(false, "EC 驱动未初始化，无法读取原厂功耗墙");
                var raw = fan.ReadEcRamBlock(0x783, 4);
                if (raw == null)
                    return new CommandResult(false, "读取 EC 功耗墙失败");
                int pl1 = raw[0], pl2 = raw[1], pl4 = raw[2], tcc = raw[3];
                if (pl1 < 5 || pl1 > 400 || pl2 < 5 || pl2 > 400 || pl4 < 5 || pl4 > 400 || tcc < 40 || tcc > 115)
                    return new CommandResult(false, $"EC 功耗墙寄存器值异常 ({pl1}/{pl2}/{pl4}/{tcc})，本机可能不支持");
                return new CommandResult(true, "获取成功", new
                {
                    Pl1 = pl1,
                    Pl2 = pl2,
                    Pl4 = pl4,
                    Tcc = tcc,
                });
            }
            catch (Exception ex)
            {
                return new CommandResult(false, $"读取 EC 功耗墙失败：{ex.Message}");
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
