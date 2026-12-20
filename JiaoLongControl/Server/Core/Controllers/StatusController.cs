using System.Reflection;
using System.Runtime.InteropServices;
using JiaoLongControl.Server.Core.Models;
using JiaoLongControl.Server.Core.Utils;
using JiaoLongControl.Server.Interop;

namespace JiaoLongControl.Server.Core.Controllers;

/// <summary>
/// 控制状态总览: 一次调用汇总"谁在接管 + 实际读数 + 最近异常"。
/// 前端只需轮询这一个接口, 避免为了看状态再打 7 个 bridge 往返。
/// </summary>
[ComVisible(true)]
[ClassInterface(ClassInterfaceType.AutoDual)]
public class StatusController
{
    private static readonly Log Logger = Log.For<StatusController>();

    public CommandResult GetStatus()
    {
        try
        {
            var b = Bridge.Instance;
            var auto = b.AutoFan;
            var cfg = b.Config.Fan;

            bool autoRunning = auto.RuntimeRunning;
            bool manualLocked = b.Fan.IsManualLocked;
            string owner = autoRunning ? "auto" : manualLocked ? "manual" : "ec";

            int cpuTemp = 0, gpuTemp = 0, cpuFan = 0, gpuFan = 0;
            try
            {
                var t = b.CPU.GetCPUThermometer();
                if (t.Success && t.Data != null) cpuTemp = Convert.ToInt32(t.Data);
            }
            catch (Exception ex) { Logger.Warn($"状态读取 CPU 温度失败: {ex.Message}"); }

            try
            {
                var t = b.NvidiaGpu.GetGpuTemperature();
                if (t.Success && t.Data != null) gpuTemp = Convert.ToInt32(t.Data);
            }
            catch (Exception ex) { Logger.Warn($"状态读取 GPU 温度失败: {ex.Message}"); }

            try
            {
                var f = b.Fan.GetFanSpeed();
                if (f.Success && f.Data is FanSpeedInfo speed)
                {
                    cpuFan = speed.CPUFanSpeed;
                    gpuFan = speed.GPUFanSpeed;
                }
            }
            catch (Exception ex) { Logger.Warn($"状态读取风扇失败: {ex.Message}"); }

            bool thrmPresent = false, thrmConnected = false, thrmRunning = false;
            string thrmName = "";
            try
            {
                var state = b.ThrmLink.GetState();
                if (state.Success && state.Data is ThrmLinkState link)
                {
                    thrmPresent = link.DevicePresent;
                    thrmConnected = link.Connected;
                    thrmRunning = link.Running;
                    thrmName = link.DeviceName ?? "";
                }
            }
            catch (Exception ex) { Logger.Warn($"状态读取 THRM 失败: {ex.Message}"); }

            // 电池充电阈值: 轻量缓存读取, 不干扰电池页轮询
            bool chargeEnabled = false, chargePaused = false, chargeFullOnce = false;
            int chargeLow = 0, chargeHigh = 0;
            try
            {
                var charge = b.Battery.GetChargeSummaryCached();
                chargeEnabled = charge.Enabled;
                chargeLow = charge.Low;
                chargeHigh = charge.High;
                chargePaused = charge.Paused;
                chargeFullOnce = b.Battery.FullChargeOnceActive;
            }
            catch (Exception ex) { Logger.Warn($"状态读取充电阈值失败: {ex.Message}"); }

            var adaptive = cfg.Adaptive;
            string lastError = auto.LastError;
            if (string.IsNullOrEmpty(lastError) && !b.Fan.IsInitialized)
                lastError = "EC 驱动未初始化，风扇控制不可用";
            var version = "";
            try
            {
                version = Assembly.GetExecutingAssembly()
                    .GetCustomAttributes<AssemblyMetadataAttribute>()
                    .FirstOrDefault(a => a.Key == "AppVersion")?.Value ?? "";
            }
            catch { /* ignore */ }

            // 系统开机时间: TickCount64 是自开机以来的毫秒数 (不受系统时间跳变影响)
            long uptimeMs = Environment.TickCount64;
            var bootTime = DateTime.Now.AddMilliseconds(-uptimeMs);

            return new CommandResult(true, "获取成功", new
            {
                Version = version,
                ControlOwner = owner, // auto=蛟龙曲线接管 / manual=手动锁定 / ec=原厂EC温控
                AutoRunning = autoRunning,
                AdaptiveEnabled = adaptive.Enabled,
                ActiveProfile = cfg.ActiveProfile,
                FanCurveMerge = cfg.FanCurveMerge,
                EcDriverReady = b.Fan.IsInitialized,
                CpuTemp = cpuTemp,
                GpuTemp = gpuTemp,
                CpuFanRpm = cpuFan,
                GpuFanRpm = gpuFan,
                ThrmPresent = thrmPresent,
                ThrmConnected = thrmConnected,
                ThrmRunning = thrmRunning,
                ThrmName = thrmName,
                ChargeThresholdEnabled = chargeEnabled,
                ChargeLow = chargeLow,
                ChargeHigh = chargeHigh,
                ChargePaused = chargePaused,
                ChargeFullOnce = chargeFullOnce,
                // CPU 温度来源: EC = EC 原生热电偶, LHM = EC 不可用时的降级来源
                CpuTempSource = CpuController.LastTempSource,
                LastError = lastError,
                LastErrorUtc = auto.LastErrorUtc,
                LastUpdateUtc = auto.LastTickUnix > 0
                    ? DateTimeOffset.FromUnixTimeSeconds(auto.LastTickUnix).ToLocalTime().ToString("yyyy-MM-dd HH:mm:ss")
                    : "",
                SensorFailStreak = auto.SensorFailStreak,
                WriteFailCount = auto.WriteFailCount,
                FanLastError = b.Fan.LastError,
                BootTime = bootTime.ToString("yyyy-MM-dd HH:mm:ss"),
                UptimeSeconds = uptimeMs / 1000,
            });
        }
        catch (Exception ex)
        {
            return new CommandResult(false, $"读取状态失败: {ex.Message}");
        }
    }
}
