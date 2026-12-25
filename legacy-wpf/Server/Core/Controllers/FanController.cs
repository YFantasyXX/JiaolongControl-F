using System.Runtime.InteropServices;
using JiaoLongControl.Server.Core.Drivers;
using JiaoLongControl.Server.Core.Models;
using JiaoLongControl.Server.Core.Services;
using JiaoLongControl.Server.Core.Utils;

namespace JiaoLongControl.Server.Core.Controllers;

[ComVisible(true)]
[ClassInterface(ClassInterfaceType.AutoDual)]
public class FanController : Blding64
{
    /// <summary>用户通过「应用设定 / 固定转速」锁定了手动转速 (未交还原厂 EC)</summary>
    public bool IsManualLocked { get; private set; }

    /// <summary>最近一次操作失败原因 (成功时清空)</summary>
    public string LastError { get; private set; } = "";

    /// <summary>由自动控制接管时调用, 清掉手动锁定标记</summary>
    public void ClearManualLock() => IsManualLocked = false;

    /// <summary>当前是否处于手动锁定转速状态 (交还 EC / 自动接管后为 false)</summary>
    public CommandResult GetLockState()
    {
        return new CommandResult(true, "获取成功", new { Locked = IsManualLocked });
    }

    public CommandResult GetFanSpeed()
    {
        Tuple<int, int> CPUGPUFanSpeed = MethodServices.GetValue<Tuple<int, int>>(MethodName.CPUGPUFanSpeed);
        var fanSpeedInfo = new FanSpeedInfo
        {
            CPUFanSpeed = CPUGPUFanSpeed.Item2,
            GPUFanSpeed = CPUGPUFanSpeed.Item1
        };
        return new CommandResult(true, "获取成功", fanSpeedInfo);
    }

    public CommandResult SetFanSpeed(byte fanSpeed)
    {
        if ((bool)GetMaxFanSpeedSwitch().Data)
        {
            // 此处为兼容性设置，为避免官方控制台冲突设计
            SetMaxFanSpeedSwitch(false);
        }

        if (IsInitialized)
        {
            try
            {
                GpuFanSetSpeed(fanSpeed);
                CpuFanSetSpeed(fanSpeed);
                IsManualLocked = true;
                LastError = "";
                return new CommandResult(true, "设置成功");
            }
            catch (Exception ex)
            {
                LastError = $"写入风扇转速失败: {ex.Message}";
                return new CommandResult(false, LastError);
            }
        }

        LastError = "EC 驱动未初始化，无法写入风扇转速";
        return new CommandResult(false, "设置失败");
    }


    public new CommandResult RemoveFanSpeed()
    {
        if (IsInitialized)
        {
            try
            {
                base.RemoveFanSpeed();
                IsManualLocked = false;
                LastError = "";
                return new CommandResult(true, "设置成功");
            }
            catch (Exception ex)
            {
                LastError = $"交还 EC 控制失败: {ex.Message}";
                return new CommandResult(false, LastError);
            }
        }
        LastError = "EC 驱动未初始化，无法交还控制权";
        return new CommandResult(false, "设置失败");
    }

    public bool SetMaxFanSpeedSwitch(bool maxFanSpeedSwitch)
    {
        return MethodServices.SetValue(MethodName.MaxFanSpeedSwitch, (byte)(maxFanSpeedSwitch ? 1 : 0));
    }

    public CommandResult GetMaxFanSpeedSwitch()
    {
        var res = MethodServices.GetValue<byte>(MethodName.MaxFanSpeedSwitch) == 1;
        return new CommandResult(res, "获取成功",res);
    }
}