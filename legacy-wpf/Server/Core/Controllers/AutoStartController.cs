using System.Runtime.InteropServices;
using JiaoLongControl.Server.Core.Utils;
using Microsoft.Win32.TaskScheduler;

namespace JiaoLongControl.Server.Core.Controllers;

[ComVisible(true)]
[ClassInterface(ClassInterfaceType.AutoDual)]
public class AutoStartController
{
    private const string AppName = "JiaoLongControl";

    /// <summary>
    /// 注册计划任务实现开机自启。
    /// 必须吞掉异常转成 CommandResult: 方法里抛出的异常会跨 COM 边界回到 WebView2,
    /// 前端只看到 Promise 挂住、开关一直转圈, 拿不到失败原因。
    /// </summary>
    public CommandResult Enable()
    {
        try
        {
            string? exePath = Environment.ProcessPath;
            if (string.IsNullOrEmpty(exePath) || !exePath.EndsWith(".exe", StringComparison.OrdinalIgnoreCase))
                return new CommandResult(false, "无法定位程序路径, 开机自启未启用", false);

            using var ts = new TaskService();
            var td = ts.NewTask();
            td.RegistrationInfo.Description = "JiaoLongControl AutoStart";
            td.Triggers.Add(new LogonTrigger
            {
                Delay = TimeSpan.FromSeconds(10)
            });

            td.Actions.Add(new ExecAction(exePath, "--boot", null));
            td.Principal.RunLevel = TaskRunLevel.Highest;
            td.Settings.MultipleInstances = TaskInstancesPolicy.IgnoreNew;
            // TaskScheduler 库默认电池模式下禁止启动/切电池时停止, 显式关闭以支持笔记本电池场景
            td.Settings.DisallowStartIfOnBatteries = false;
            td.Settings.StopIfGoingOnBatteries = false;

            ts.RootFolder.RegisterTaskDefinition(
                AppName,
                td,
                TaskCreation.CreateOrUpdate,
                null,
                null,
                TaskLogonType.InteractiveToken
            );
            return new CommandResult(true, "已启用开机自启", true);
        }
        catch (UnauthorizedAccessException)
        {
            return new CommandResult(false, "启用开机自启失败：需要管理员权限", false);
        }
        catch (Exception ex)
        {
            return new CommandResult(false, $"启用开机自启失败：{ex.Message}", false);
        }
    }

    public CommandResult Disable()
    {
        try
        {
            using var ts = new TaskService();
            if (ts.GetTask(AppName) != null) ts.RootFolder.DeleteTask(AppName, false);
            return new CommandResult(true, "已禁用开机自启", false);
        }
        catch (Exception ex)
        {
            return new CommandResult(false, $"关闭开机自启失败：{ex.Message}", true);
        }
    }

    /// <summary>
    /// 只认「任务存在 + 动作指向当前 exe」。换目录安装/换盘符后旧任务会残留,
    /// 只看任务是否存在会误报为已启用。
    /// </summary>
    public CommandResult IsEnabled()
    {
        try
        {
            using var ts = new TaskService();
            var task = ts.GetTask(AppName);
            if (task == null) return new CommandResult(true, "开机自启未启用", false);

            string? exePath = Environment.ProcessPath;
            foreach (var action in task.Definition.Actions)
            {
                if (action is ExecAction exec && exec.Path != null &&
                    string.Equals(exec.Path, exePath, StringComparison.OrdinalIgnoreCase))
                    return new CommandResult(true, "开机自启已启用", true);
            }
            return new CommandResult(true, "开机自启未启用（计划任务指向其它路径）", false);
        }
        catch (Exception ex)
        {
            return new CommandResult(false, $"读取开机自启状态失败：{ex.Message}", false);
        }
    }
}
