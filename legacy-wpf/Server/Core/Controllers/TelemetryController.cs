using JiaoLongControl.Server.Core.Utils;
using JiaoLongControl.Server.Core.Services;
using JiaoLongControl.Server.Interop;

namespace JiaoLongControl.Server.Core.Controllers;

/// <summary>遥测记录查询 / 清空 / CSV 导出。</summary>
[System.Runtime.InteropServices.ComVisible(true)]
[System.Runtime.InteropServices.ClassInterface(System.Runtime.InteropServices.ClassInterfaceType.AutoDual)]
public class TelemetryController
{
    /// <summary>前端图表只需要最近采样 (前端图表上限 150 点); 全量环形缓冲不随轮询反复传输</summary>
    private const int MaxSamplesReturned = 150;

    public CommandResult GetHistory()
    {
        var b = Bridge.Instance;
        var svc = b.TelemetryService;
        if (svc == null)
            return new CommandResult(false, "遥测服务未启动");
        var cfg = b.Config.Telemetry;
        var all = svc.GetSamples();
        var samples = all.Count > MaxSamplesReturned
            ? all.GetRange(all.Count - MaxSamplesReturned, MaxSamplesReturned)
            : all;
        return new CommandResult(true, "获取成功", new
        {
            Enabled = cfg.Enabled,
            IntervalMs = cfg.IntervalMs,
            Capacity = cfg.Capacity,
            Total = all.Count,
            Samples = samples,
        });
    }

    public CommandResult Clear()
    {
        Bridge.Instance.TelemetryService?.Clear();
        return new CommandResult(true, "已清空遥测记录");
    }

    public CommandResult ExportCsv()
    {
        var svc = Bridge.Instance.TelemetryService;
        if (svc == null)
            return new CommandResult(false, "遥测服务未启动");
        if (svc.GetSamples().Count == 0)
            return new CommandResult(false, "还没有可导出的遥测数据");
        return Bridge.Instance.Maintenance.ExportCsv("telemetry-history", svc.ExportCsv());
    }
}
