using JiaoLongControl.Server.Core.Models;
using JiaoLongControl.Server.Core.Services;
using JiaoLongControl.Server.Interop;
using JiaoLongControl.Server.Core.Utils;

namespace JiaoLongControl.Server.Core.Controllers;

/// <summary>温度预警状态 / 历史查询与清理。</summary>
[System.Runtime.InteropServices.ComVisible(true)]
[System.Runtime.InteropServices.ClassInterface(System.Runtime.InteropServices.ClassInterfaceType.AutoDual)]
public class TempAlertController
{
    public CommandResult GetState()
    {
        var b = Bridge.Instance;
        var svc = b.TempAlertService;
        if (svc == null)
            return new CommandResult(false, "温度预警服务未启动");
        var cfg = b.Config.TempAlert ?? new TempAlertSection();
        return new CommandResult(true, "获取成功", new
        {
            Enabled = cfg.Enabled,
            OsdEnabled = cfg.OsdEnabled,
            Hysteresis = Math.Clamp(cfg.Hysteresis, 0, 20),
            Limits = new
            {
                CpuLimit = Math.Clamp(cfg.CpuLimit, 40, 130),
                GpuLimit = Math.Clamp(cfg.GpuLimit, 40, 130),
                VrmLimit = Math.Clamp(cfg.VrmLimit, 40, 130),
                SsdLimit = Math.Clamp(cfg.SsdLimit, 40, 130),
            },
            Readings = svc.GetReadings(),
            History = svc.GetHistory(),
        });
    }

    public CommandResult ClearHistory()
    {
        Bridge.Instance.TempAlertService?.ClearHistory();
        return new CommandResult(true, "温度预警历史已清空");
    }

    public CommandResult ExportCsv()
    {
        var svc = Bridge.Instance.TempAlertService;
        if (svc == null)
            return new CommandResult(false, "温度预警服务未启动");
        var csv = svc.ExportCsv();
        if (string.IsNullOrWhiteSpace(csv) || !csv.Contains('\n'))
            return new CommandResult(false, "还没有可导出的温度预警历史");
        return Bridge.Instance.Maintenance.ExportCsv("temp-alert-history", csv);
    }
}
