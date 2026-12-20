using JiaoLongControl.Server.Core.Models;
using JiaoLongControl.Server.Core.Utils;
using JiaoLongControl.Server.Interop;

namespace JiaoLongControl.Server.Core.Services;

/// <summary>
/// 场景 / 电源联动 / 命令行共用的档位应用器:
/// 负责把配置里的 CPU 档位、GPU 频率上限、风扇方案写入硬件并落盘。
/// </summary>
public static class ProfileApplier
{
    private static readonly Log Logger = Log.For(nameof(ProfileApplier));

    public static CpuProfileEntry? FindCpuProfile(JiaoLongConfig cfg, string key)
    {
        if (string.IsNullOrWhiteSpace(key)) return null;
        return cfg.Cpu.Profiles.FirstOrDefault(p => p.Id == key)
               ?? cfg.Cpu.Profiles.FirstOrDefault(p =>
                   string.Equals(p.Name, key, StringComparison.OrdinalIgnoreCase));
    }

    /// <summary>应用 CPU 档位并更新配置选中项; 找不到返回 null。</summary>
    public static string? ApplyCpu(JiaoLongConfig cfg, string idOrName)
    {
        var profile = FindCpuProfile(cfg, idOrName);
        if (profile == null) return null;
        var b = Bridge.Instance;
        try
        {
            cfg.Cpu.CpuProfile = profile.Id;
            b.CPU.SetCpuLongPower(profile.CpuLongPower);
            b.CPU.SetCpuShortPower(profile.CpuShortPower);
            b.CPU.SetCPUTempWall(profile.CpuTempWall);
            b.Power.SetCPUMaxFrequency(profile.CpuMaxFrequency);
            if (profile.CpuTurbo) b.Power.EnableTurbo();
            else b.Power.DisableTurbo();
            return profile.Name;
        }
        catch (Exception ex)
        {
            Logger.Warn($"应用 CPU 档位失败: {ex.Message}");
            return null;
        }
    }

    private static int ReadIntProperty(object? data, string name, int fallback)
    {
        if (data == null) return fallback;
        try
        {
            var prop = data.GetType().GetProperty(name);
            if (prop == null) return fallback;
            var v = prop.GetValue(data);
            return v == null ? fallback : Convert.ToInt32(v);
        }
        catch
        {
            return fallback;
        }
    }

    /// <summary>应用 GPU 正常模式频率范围 (0 = 不封顶)。失败时返回 false 并给出原因。</summary>
    public static bool ApplyGpu(JiaoLongConfig cfg, int coreMax, int memMax, out string error)
    {
        error = "";
        var b = Bridge.Instance;
        try
        {
            var coreRange = b.NvidiaGpu.GetGpuCoreClockRange();
            var memRange = b.NvidiaGpu.GetGpuMemoryClockRange();
            int coreRangeMin = ReadIntProperty(coreRange.Data, "Min", 0);
            int coreRangeMax = ReadIntProperty(coreRange.Data, "Max", 3100);
            int memRangeMin = ReadIntProperty(memRange.Data, "Min", 0);
            int memRangeMax = ReadIntProperty(memRange.Data, "Max", 10000);

            int coreCap = coreMax <= 0 ? coreRangeMax : Math.Min(coreMax, coreRangeMax);
            int memCap = memMax <= 0 ? memRangeMax : Math.Min(memMax, memRangeMax);
            // 上限不能低于驱动允许的下限
            coreCap = Math.Max(coreCap, coreRangeMin);
            memCap = Math.Max(memCap, memRangeMin);
            int coreFloor = Math.Min(Math.Max(cfg.Gpu.GpuClock, coreRangeMin), coreCap);
            int memFloor = Math.Min(Math.Max(cfg.Gpu.MemoryClock, memRangeMin), memCap);

            var res1 = b.NvidiaGpu.LockGpuClockRange(coreFloor, coreCap);
            if (!res1.Success)
            {
                error = res1.Message;
                return false;
            }
            var res2 = b.NvidiaGpu.LockMemoryClockRange(memFloor, memCap);
            if (!res2.Success)
            {
                error = res2.Message;
                return false;
            }
            // 注意: 场景 / 电源联动 / CLI 只是临时覆盖硬件频率范围,
            // 不能把 cfg.Gpu.GpuClock / GpuClockMax 写回配置 —— 否则切一次场景就会永久改掉
            // 用户在 GPU 页设置的下限/上限 (例如省电场景 cap 1800 会把不封顶的 GpuClockMax 改成 1800)。
            return true;
        }
        catch (Exception ex)
        {
            error = ex.Message;
            return false;
        }
    }

    /// <summary>切换风扇方案 (方案名不存在时不改)。</summary>
    public static string? ApplyFan(JiaoLongConfig cfg, string? fanName)
    {
        if (string.IsNullOrWhiteSpace(fanName)) return null;
        if (!cfg.Fan.Profiles.Any(p => p.Name == fanName)) return null;
        cfg.Fan.ActiveProfile = fanName!;
        return fanName;
    }

    public static CommandResult ApplyScene(SceneProfile scene)
    {
        var b = Bridge.Instance;
        var cfg = b.Config;
        var parts = new List<string>();
        var cpuName = ApplyCpu(cfg, scene.CpuProfileId);
        if (cpuName != null) parts.Add($"CPU: {cpuName}");

        var gpuOk = ApplyGpu(cfg, scene.GpuClockMax, scene.MemoryClockMax, out var gpuErr);
        if (gpuOk)
            parts.Add(scene.GpuClockMax > 0 ? $"GPU≤{scene.GpuClockMax}MHz" : "GPU 不封顶");
        else
            parts.Add($"GPU 上限失败({gpuErr})");

        var fan = ApplyFan(cfg, scene.FanProfile);
        if (fan != null)
            parts.Add(b.AutoFan.RuntimeRunning ? $"风扇: {fan}" : $"风扇方案: {fan}（自动风扇未运行，暂未生效）");

        cfg.Scenes.ActiveScene = scene.Name;
        b.SaveNow();
        return new CommandResult(true, $"已切换到场景「{scene.Name}」：{string.Join(" / ", parts)}");
    }

    public static CommandResult ApplySceneByName(string name)
    {
        var cfg = Bridge.Instance.Config;
        var scene = cfg.Scenes.Scenes.FirstOrDefault(s =>
            string.Equals(s.Name, name, StringComparison.OrdinalIgnoreCase));
        if (scene == null)
            return new CommandResult(false, $"找不到场景「{name}」");
        return ApplyScene(scene);
    }

    public static CommandResult ApplyPowerLinkState(bool onAc)
    {
        var b = Bridge.Instance;
        var cfg = b.Config;
        var link = cfg.PowerLink;
        if (!link.Enabled)
            return new CommandResult(false, "电源状态联动未启用");

        string cpuKey = onAc ? link.AcCpuProfileId : link.BatteryCpuProfileId;
        var parts = new List<string>();
        if (!string.IsNullOrWhiteSpace(cpuKey))
        {
            var cpuName = ApplyCpu(cfg, cpuKey);
            if (cpuName != null) parts.Add($"CPU: {cpuName}");
        }
        int coreCap = onAc ? link.AcGpuClockMax : link.BatteryGpuClockMax;
        int memCap = onAc ? link.AcMemoryClockMax : link.BatteryMemoryClockMax;
        if (ApplyGpu(cfg, coreCap, memCap, out var gpuErr))
            parts.Add(coreCap > 0 ? $"GPU≤{coreCap}MHz" : "GPU 不封顶");
        else
            parts.Add($"GPU 上限失败({gpuErr})");
        var fan = ApplyFan(cfg, onAc ? link.AcFanProfile : link.BatteryFanProfile);
        if (fan != null)
            parts.Add(b.AutoFan.RuntimeRunning ? $"风扇: {fan}" : $"风扇方案: {fan}（自动风扇未运行）");

        cfg.Scenes.ActiveScene = "";
        b.SaveNow();
        var mode = onAc ? "接通电源" : "使用电池";
        return new CommandResult(true, $"{mode}：已应用联动（{string.Join(" / ", parts)}）");
    }
}
