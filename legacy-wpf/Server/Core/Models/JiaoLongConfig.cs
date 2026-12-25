using YamlDotNet.Serialization;

namespace JiaoLongControl.Server.Core.Models;

public class JiaoLongConfig
{
    public string Version { get; set; } = "";
    public AppSection App { get; set; } = new();
    public CpuSection Cpu { get; set; } = new();
    public GpuSection Gpu { get; set; } = new();
    public FanSection Fan { get; set; } = new();
    public BatterySection Battery { get; set; } = new();
    public SceneSection Scenes { get; set; } = new();
    public PowerLinkSection PowerLink { get; set; } = new();
    public TelemetrySection Telemetry { get; set; } = new();
    public TempAlertSection TempAlert { get; set; } = new();
    public SmuSection Smu { get; set; } = new();
    public OsdSection Osd { get; set; } = new();
}

public class AppSection
{
    [ConfigComment("开机后最小化到托盘")]
    public bool BootMinimized { get; set; }

    [ConfigComment("开机自动启动高级风扇控制系统")]
    public bool BootAdvancedFanControlSystem { get; set; }

    [ConfigComment("开机自动启动高级CPU系统")]
    public bool BootAdvancedCPUSystem { get; set; }

    [ConfigComment("开机自动启动高级GPU系统")]
    public bool BootAdvancedGPUSystem { get; set; }

    [ConfigComment("开机自动设置Ryzen SMU Curve Optimizer All")]
    public bool BootSetRyzenSmuCurveOptimizerAll { get; set; }

    [ConfigComment("开机自动应用Ryzen SMU Curve Optimizer时使用分核降压 (代替全核)")]
    public bool BootSetRyzenSmuCurveOptimizerPerCore { get; set; }

    [ConfigComment("开机自动开启键盘渐变")]
    public bool BootKeyboardGradient { get; set; }

    [ConfigComment("启用后 CPU 页面的核心电压偏移替换为分核心降压 (应用时逐核心写入 Curve Optimizer Per Core 数值)")]
    public bool CpuCurveOptimizerPerCore { get; set; }

    [ConfigComment("开机自动应用GPU参数时改用高级超频数值 (频率偏移代替频率锁定)")]
    public bool BootGpuUseAdvancedOffsets { get; set; }

    [ConfigComment("界面主题: light / dark / system (默认跟随系统)")]
    public string Theme { get; set; } = "system";

    [ConfigComment("主窗口记忆宽度 (DIP), 0 = 未记忆, 默认按 XAML 尺寸启动, 关闭时写入当前窗口大小")]
    public double WindowWidth { get; set; }

    [ConfigComment("主窗口记忆高度 (DIP), 0 = 未记忆, 默认按 XAML 尺寸启动, 关闭时写入当前窗口大小")]
    public double WindowHeight { get; set; }
}

public class CpuSection
{
    [ConfigComment("当前选中档位 Id (default / performance / saving 或自定义档位 Id)")]
    public string CpuProfile { get; set; } = "default";

    [ConfigComment("CPU 档位列表 (可新增/改名/删除; 内置 default/performance/saving 受保护)")]
    public List<CpuProfileEntry> Profiles { get; set; } = CreateDefaultProfiles();

    [YamlIgnore]
    public CpuProfileEntry Active
    {
        get
        {
            if (Profiles == null || Profiles.Count == 0)
                Profiles = CreateDefaultProfiles();
            return Profiles.FirstOrDefault(p => p.Id == CpuProfile) ?? Profiles[0];
        }
    }

    public static List<CpuProfileEntry> CreateDefaultProfiles() => new()
    {
        new CpuProfileEntry
        {
            Id = "default", Name = "默认配置",
            CpuLongPower = 45, CpuShortPower = 65, CpuTempWall = 90, CpuMaxFrequency = 4400
        },
        new CpuProfileEntry
        {
            Id = "performance", Name = "高性能模式",
            CpuLongPower = 65, CpuShortPower = 90, CpuTempWall = 95, CpuMaxFrequency = 4700
        },
        new CpuProfileEntry
        {
            Id = "saving", Name = "节能模式",
            CpuLongPower = 30, CpuShortPower = 45, CpuTempWall = 85, CpuMaxFrequency = 3800
        },
        new CpuProfileEntry
        {
            Id = "custom", Name = "自定义配置",
            CpuLongPower = 45, CpuShortPower = 55, CpuTempWall = 95, CpuMaxFrequency = 4800
        },
    };
}

public class CpuProfileEntry : CpuProfileData
{
    [ConfigComment("档位唯一标识")]
    public string Id { get; set; } = "";

    [ConfigComment("档位显示名称")]
    public string Name { get; set; } = "";
}

public class CpuProfileData
{
    [ConfigComment("CPU长期功率限制 (W)")]
    [ConfigRange(5, 120)]
    public byte CpuLongPower { get; set; } = 45;

    [ConfigComment("CPU短期功率限制 (W)")]
    [ConfigRange(5, 150)]
    public byte CpuShortPower { get; set; } = 55;

    [ConfigComment("CPU温度墙 (℃)")]
    [ConfigRange(60, 105)]
    public byte CpuTempWall { get; set; } = 95;

    [ConfigComment("CPU最大频率 (MHz)")]
    [ConfigRange(2000, 6000)]
    public uint CpuMaxFrequency { get; set; } = 4800;

    [ConfigComment("CPU睿频开关")]
    public bool CpuTurbo { get; set; } = true;
}

public class GpuSection
{
    [ConfigComment("GPU核心频率 (MHz)")]
    public int GpuClock { get; set; }

    [ConfigComment("GPU显存频率 (MHz)")]
    public int MemoryClock { get; set; } = 100;

    [ConfigComment("GPU核心最高频率封顶 (MHz, 0=不封顶)")]
    public int GpuClockMax { get; set; }

    [ConfigComment("显存最高频率封顶 (MHz, 0=不封顶)")]
    public int MemoryClockMax { get; set; }

    [ConfigComment("GPU核心频率偏移 (MHz, 负值为降压)")]
    public int CoreClockOffsetMhz { get; set; }

    [ConfigComment("GPU显存频率偏移 (MHz)")]
    public int MemoryClockOffsetMhz { get; set; }
}

public class FanSection
{
    [ConfigComment("合并CPU/GPU风扇曲线")]
    public bool FanCurveMerge { get; set; }

    [ConfigComment("手动风扇转速 (RPM)")]
    public int ManualFanSpeed { get; set; } = 1500;

    public List<FanPoint> CpuFanCurve { get; set; } = new()
    {
        new() { temp = 30, speed = 1500 }, new() { temp = 45, speed = 1500 },
        new() { temp = 55, speed = 1500 }, new() { temp = 60, speed = 1500 },
        new() { temp = 65, speed = 2104 }, new() { temp = 70, speed = 2778 },
        new() { temp = 75, speed = 3158 }, new() { temp = 80, speed = 3365 },
        new() { temp = 86, speed = 3607 }, new() { temp = 91, speed = 3849 },
        new() { temp = 94, speed = 4828 }, new() { temp = 97, speed = 5415 },
        new() { temp = 100, speed = 5800 }, new() { temp = 105, speed = 5800 },
        new() { temp = 110, speed = 5800 },
    };

    public List<FanPoint> GpuFanCurve { get; set; } = new()
    {
        new() { temp = 30, speed = 1500 }, new() { temp = 45, speed = 2500 },
        new() { temp = 55, speed = 2800 }, new() { temp = 60, speed = 3000 },
        new() { temp = 65, speed = 4000 }, new() { temp = 70, speed = 4800 },
        new() { temp = 75, speed = 5000 }, new() { temp = 80, speed = 5400 },
        new() { temp = 87, speed = 5800 }, new() { temp = 95, speed = 5800 },
        new() { temp = 110, speed = 5800 },
    };

    [ConfigComment("自适应学习优化 (在原曲线上叠加学习到的修正量, 不改写原曲线, 关闭即完全恢复)")]
    public AdaptiveFanSection Adaptive { get; set; } = new();

    [ConfigComment("THRM 双向联动 (与飞智 BS 系列散热器控制中心同步目标温度/学习倾向/曲线方案)")]
    public ThrmLinkSection ThrmLink { get; set; } = new();

    [ConfigComment("当前激活的风扇曲线方案名")]
    public string ActiveProfile { get; set; } = "默认";

    [ConfigComment("已废弃: 旧版风扇自动切换, 加载时迁移到 PowerLink 并清空")]
    public FanAutoSwitchSection AutoSwitch { get; set; } = new();

    [ConfigComment("风扇曲线方案列表 (可新建多套, 切换即时生效)")]
    public List<FanProfile> Profiles { get; set; } = new()
    {
        new FanProfile
        {
            Name = "默认",
            CpuFanCurve = new List<FanPoint>
            {
                new() { temp = 30, speed = 1500 }, new() { temp = 45, speed = 1500 },
                new() { temp = 55, speed = 1500 }, new() { temp = 60, speed = 1500 },
                new() { temp = 65, speed = 2104 }, new() { temp = 70, speed = 2778 },
                new() { temp = 75, speed = 3158 }, new() { temp = 80, speed = 3365 },
                new() { temp = 86, speed = 3607 }, new() { temp = 91, speed = 3849 },
                new() { temp = 94, speed = 4828 }, new() { temp = 97, speed = 5415 },
                new() { temp = 100, speed = 5800 }, new() { temp = 105, speed = 5800 },
                new() { temp = 110, speed = 5800 },
            },
            GpuFanCurve = new List<FanPoint>
            {
                new() { temp = 30, speed = 1500 }, new() { temp = 45, speed = 2500 },
                new() { temp = 55, speed = 2800 }, new() { temp = 60, speed = 3000 },
                new() { temp = 65, speed = 4000 }, new() { temp = 70, speed = 4800 },
                new() { temp = 75, speed = 5000 }, new() { temp = 80, speed = 5400 },
                new() { temp = 87, speed = 5800 }, new() { temp = 95, speed = 5800 },
                new() { temp = 110, speed = 5800 },
            },
        }
    };

    /// <summary>
    /// 当前生效方案 (找不到时回退到第一个)。
    /// 读取时同步旧字段 CpuFanCurve/GpuFanCurve, 保持老版本配置文件与 UI 兼容。
    /// </summary>
    [YamlIgnore]
    public FanProfile Active
    {
        get
        {
            var profile = Profiles.FirstOrDefault(p => p.Name == ActiveProfile)
                          ?? Profiles.FirstOrDefault()
                          ?? new FanProfile { Name = "默认" };
            CpuFanCurve = profile.CpuFanCurve;
            GpuFanCurve = profile.GpuFanCurve;
            return profile;
        }
    }
}

/// <summary>电池充电阈值 (宝龙达 BM5235 EC mailbox)。写入默认关闭, 需用户显式允许。</summary>
public class BatterySection
{
    [ConfigComment("允许写入 EC 启用/修改充电阈值 (默认关闭; 关闭时只读)")]
    public bool AllowWrite { get; set; }

    [ConfigComment("上次启用的充电下限 (%)")]
    [ConfigRange(1, 99)]
    public int Low { get; set; } = 60;

    [ConfigComment("上次启用的充电上限 (%)")]
    [ConfigRange(2, 100)]
    public int High { get; set; } = 80;

    [ConfigComment("允许高电量 (≥ 上限) 时写入阈值: 固件只停充、不主动放电; 默认关闭")]
    public bool AllowInitialDischarge { get; set; }

    [ConfigComment("阈值守护: 定时回读 EC, 阈值被重启/官方控制台重置时自动按 Low/High 重新启用 (需 AllowWrite)")]
    public bool GuardEnabled { get; set; }
}

/// <summary>场景一键切换: 打包 CPU 档位 + GPU 频率封顶 + 风扇方案。</summary>
public class SceneSection
{
    [ConfigComment("当前场景名 (空=未使用场景)")]
    public string ActiveScene { get; set; } = "";

    [ConfigComment("场景列表 (名称唯一; CpuProfileId 指向 Cpu.Profiles 的 Id; GPU 0=不封顶)")]
    public List<SceneProfile> Scenes { get; set; } = CreateDefaultScenes();

    public static List<SceneProfile> CreateDefaultScenes() => new()
    {
        new SceneProfile { Name = "游戏", CpuProfileId = "performance", GpuClockMax = 0, MemoryClockMax = 0, FanProfile = "" },
        new SceneProfile { Name = "均衡", CpuProfileId = "default", GpuClockMax = 0, MemoryClockMax = 0, FanProfile = "" },
        new SceneProfile { Name = "省电", CpuProfileId = "saving", GpuClockMax = 1800, MemoryClockMax = 0, FanProfile = "" },
    };
}

public class SceneProfile
{
    [ConfigComment("场景名称")]
    public string Name { get; set; } = "";

    [ConfigComment("应用的 CPU 档位 Id (Cpu.Profiles 中不存在时保持当前)")]
    public string CpuProfileId { get; set; } = "default";

    [ConfigComment("GPU 核心最高频率封顶 (MHz, 0=不封顶)")]
    public int GpuClockMax { get; set; }

    [ConfigComment("显存最高频率封顶 (MHz, 0=不封顶)")]
    public int MemoryClockMax { get; set; }

    [ConfigComment("风扇方案名 (空=不切换)")]
    public string FanProfile { get; set; } = "";
}

/// <summary>电源状态联动: 插电/电池时自动切换 CPU 档位、GPU 封顶、风扇方案。</summary>
public class PowerLinkSection
{
    [ConfigComment("启用电源状态联动 (默认关闭)")]
    public bool Enabled { get; set; }

    [ConfigComment("接通电源时应用的 CPU 档位 Id (空=不切换)")]
    public string AcCpuProfileId { get; set; } = "";

    [ConfigComment("使用电池时应用的 CPU 档位 Id (空=不切换)")]
    public string BatteryCpuProfileId { get; set; } = "saving";

    [ConfigComment("接通电源时 GPU 核心上限 (0=不封顶)")]
    public int AcGpuClockMax { get; set; }

    [ConfigComment("使用电池时 GPU 核心上限 (0=不封顶)")]
    public int BatteryGpuClockMax { get; set; }

    [ConfigComment("接通电源时显存上限 (0=不封顶)")]
    public int AcMemoryClockMax { get; set; }

    [ConfigComment("使用电池时显存上限 (0=不封顶)")]
    public int BatteryMemoryClockMax { get; set; }

    [ConfigComment("接通电源时风扇方案名 (空=不切换)")]
    public string AcFanProfile { get; set; } = "";

    [ConfigComment("使用电池时风扇方案名 (空=不切换)")]
    public string BatteryFanProfile { get; set; } = "";
}

/// <summary>遥测记录: 后台定时采样 CPU/GPU/风扇/电池, 供传感器页展示与 CSV 导出。</summary>
public class TelemetrySection
{
    [ConfigComment("启用后台遥测记录 (内存环形缓冲, 不写磁盘)")]
    public bool Enabled { get; set; } = true;

    [ConfigComment("采样间隔 (ms)")]
    [ConfigRange(1000, 10000)]
    public int IntervalMs { get; set; } = 2000;

    [ConfigComment("最多保留采样点数 (2s 一点约 2 小时)")]
    [ConfigRange(100, 7200)]
    public int Capacity { get; set; } = 3600;
}

/// <summary>温度预警: CPU / GPU / VRM(VDDCR_VDD) / 硬盘 超阈值时记录并提示。</summary>
public class TempAlertSection
{
    [ConfigComment("启用温度预警 (后台每 2 秒检查各部件温度, 超阈值记录历史并可弹 OSD)")]
    public bool Enabled { get; set; } = true;

    [ConfigComment("CPU 温度预警阈值 (°C)")]
    [ConfigRange(40, 130)]
    public int CpuLimit { get; set; } = 95;

    [ConfigComment("GPU 温度预警阈值 (°C)")]
    [ConfigRange(40, 130)]
    public int GpuLimit { get; set; } = 87;

    [ConfigComment("CPU 供电 VRM (VDDCR_VDD) 温度预警阈值 (°C)")]
    [ConfigRange(40, 130)]
    public int VrmLimit { get; set; } = 95;

    [ConfigComment("硬盘 (SMART 复合温度) 预警阈值 (°C)")]
    [ConfigRange(40, 130)]
    public int SsdLimit { get; set; } = 80;

    [ConfigComment("恢复回差 (°C): 降到 阈值-回差 以下才结束本次预警")]
    [ConfigRange(0, 20)]
    public int Hysteresis { get; set; } = 5;

    [ConfigComment("预警触发时显示 OSD 提示 (需 OSD 已启用)")]
    public bool OsdEnabled { get; set; } = true;
}

public class FanAutoSwitchSection
{
    [ConfigComment("启用自动切换方案 (默认关闭, 避免打扰)")]
    public bool Enabled { get; set; }

    [ConfigComment("接通电源时使用的方案名 (留空或不存在时不切换)")]
    public string AcProfile { get; set; } = "";

    [ConfigComment("使用电池时使用的方案名 (留空或不存在时不切换)")]
    public string BatteryProfile { get; set; } = "";
}

public class FanProfile
{
    [ConfigComment("方案名称")]
    public string Name { get; set; } = "";

    [ConfigComment("CPU 温度-转速曲线")]
    public List<FanPoint> CpuFanCurve { get; set; } = new();

    [ConfigComment("GPU 温度-转速曲线")]
    public List<FanPoint> GpuFanCurve { get; set; } = new();
}

public class AdaptiveFanSection
{
    [ConfigComment("启用自适应学习优化风扇曲线")]
    public bool Enabled { get; set; }

    [ConfigComment("CPU 目标温度带下限 (℃): 低于此值视为转速过剩, 学习降速降噪")]
    [ConfigRange(45, 95)]
    public int CpuTargetLow { get; set; } = 72;

    [ConfigComment("CPU 目标温度带上限 (℃): 高于此值视为转速不足, 学习加转压温")]
    [ConfigRange(50, 100)]
    public int CpuTargetHigh { get; set; } = 82;

    [ConfigComment("GPU 目标温度带下限 (℃)")]
    [ConfigRange(40, 90)]
    public int GpuTargetLow { get; set; } = 68;

    [ConfigComment("GPU 目标温度带上限 (℃)")]
    [ConfigRange(45, 95)]
    public int GpuTargetHigh { get; set; } = 78;

    [ConfigComment("相对原曲线的最大修正量 (RPM), 防止学偏 (0 = 不修正)")]
    [ConfigRange(0, 3000)]
    public int MaxOffsetRpm { get; set; } = 1200;

    [ConfigComment("硬保护温度 (℃): 达到即满速, 且该样本不参与学习")]
    [ConfigRange(80, 105)]
    public int HardLimitTemp { get; set; } = 93;

    [ConfigComment("学习结果落盘到 config/adaptive-fan.json")]
    public bool PersistLearning { get; set; } = true;

    [ConfigComment("学习倾向: cool=偏散热 / balanced=均衡 / quiet=偏静音")]
    public string LearnMode { get; set; } = "balanced";

    [ConfigComment("目标温度 (℃): 学习会把稳态温度收敛到这个上限附近, 调低偏散热, 调高偏静音")]
    [ConfigRange(50, 100)]
    public int TargetTemp { get; set; } = 80;

    [ConfigComment("温度尖峰过滤: 单次采样跳变超过 12℃ 视为异常跳点, 限幅后丢弃, 避免孤立跳点干扰学习采样与曲线响应")]
    public bool SpikeFilter { get; set; } = true;

    [ConfigComment("曲线过渡平滑等级: low=灵敏(快跟) / medium=均衡 / high=平滑(慢跟, 转速变化更柔和)")]
    public string SmoothLevel { get; set; } = "medium";
}

public class ThrmLinkSection
{
    [ConfigComment("启用 THRM 双向联动 (需 THRM Core 正在运行, 本程序以管理员身份启动)")]
    public bool Enabled { get; set; }

    [ConfigComment("自动开启: 程序启动时检测到本机存在 THRM Core 就直接打开联动; 关闭后仅能手动开启")]
    public bool AutoEnable { get; set; } = true;

    [ConfigComment("同步目标温度: JiaoLongControl.Adaptive.TargetTemp <-> THRM.smartControl.targetTemp")]
    public bool SyncTargetTemp { get; set; } = true;

    [ConfigComment("同步学习倾向: cool/balanced/quiet <-> cooling/balanced/quiet")]
    public bool SyncLearnMode { get; set; } = true;

    [ConfigComment("同步曲线方案: 使用双方当前激活方案的温度-转速点")]
    public bool SyncCurve { get; set; } = true;

    [ConfigComment("同步智能变频开关")]
    public bool SyncAutoControl { get; set; }

    [ConfigComment("联动轮询间隔 (ms)")]
    [ConfigRange(1000, 10000)]
    public int PollIntervalMs { get; set; } = 2000;

    [ConfigComment("冲突时的主导方: jiaolong=本机覆盖 THRM / thrm=THRM 覆盖本机")]
    public string PreferredSource { get; set; } = "jiaolong";
}

public class FanPoint
{
    [ConfigComment("温度 (℃)")]
    public int temp { get; set; }

    [ConfigComment("转速 (RPM)")]
    public int speed { get; set; }
}

public class SmuSection
{
    [ConfigComment("STAPM限制 (W)")]
    public int StapmLimit { get; set; }

    [ConfigComment("STAPM时间 (s)")]
    public int StapmTime { get; set; }

    [ConfigComment("快速功耗限制 (W)")]
    public int FastLimit { get; set; }

    [ConfigComment("慢速功耗限制 (W)")]
    public int SlowLimit { get; set; }

    [ConfigComment("慢速功耗时间 (s)")]
    public int SlowTime { get; set; }

    [ConfigComment("PPT限制 (RSMU, W)")]
    public int PptLimitRsmu { get; set; }

    [ConfigComment("VRM电流 MP1 (A)")]
    public int VrmCurrentMp1 { get; set; }

    [ConfigComment("VRM电流 RSMU (A)")]
    public int VrmCurrentRsmu { get; set; }

    [ConfigComment("EDC限制 MP1 (A)")]
    public int EdcLimitMp1 { get; set; }

    [ConfigComment("EDC限制 RSMU (A)")]
    public int EdcLimitRsmu { get; set; }

    [ConfigComment("温度限制 MP1 (℃)")]
    public int TempLimitMp1 { get; set; }

    [ConfigComment("温度限制 RSMU (℃)")]
    public int TempLimitRsmu { get; set; }

    [ConfigComment("PBO Scalar")]
    public int PboScalar { get; set; }

    [ConfigComment("超频频率 (MHz)")]
    public int OcClk { get; set; }

    [ConfigComment("超频电压 (mV)")]
    public int OcVolt { get; set; }

    [ConfigComment("Curve Optimizer All (负值为降压)")]
    public int CurveOptimizerAll { get; set; }

    [ConfigComment("Curve Optimizer 分核偏移 (负值为降压, 索引=核心号)")]
    public List<int> CurveOptimizerPerCore { get; set; } = new();

    [ConfigComment("开机自动应用的 SMU 字段名列表 (在 Ryzen SMU 页勾选「开机」生成; 值为 0 的项跳过不写入)")]
    public List<string> BootApplyItems { get; set; } = new();
}

public class OsdSection
{
    [ConfigComment("启用 OSD 屏幕显示 (音量/锁定键由键盘事件触发)")]
    public bool Enabled { get; set; } = true;

    [ConfigComment("显示项目: 音量指示")]
    public bool ShowVolume { get; set; } = true;

    [ConfigComment("显示项目: 大写/数字/滚动锁定")]
    public bool ShowLockKeys { get; set; } = true;

    [ConfigComment("显示项目: 键盘背光档位 (软件内调整时触发)")]
    public bool ShowKeyboardBacklight { get; set; } = true;

    [ConfigComment("显示项目: 性能模式切换 (软件内切换时触发)")]
    public bool ShowPerformanceMode { get; set; } = true;

    [ConfigComment("模式切换 OSD 附带 CPU/GPU 温度与风扇转速")]
    public bool ShowPerfTelemetry { get; set; } = true;

    [ConfigComment("显示项目: 功能键(Fn)锁定 (轮询EC检测)")]
    public bool ShowFnLock { get; set; } = true;

    [ConfigComment("显示项目: 触摸板锁定 (轮询EC检测)")]
    public bool ShowTouchpad { get; set; } = true;

    [ConfigComment("显示项目: 媒体播放提示 (系统有程序开始播放音乐或切歌时显示曲名与歌手)")]
    public bool ShowMedia { get; set; } = true;

    [ConfigComment("屏蔽 Windows 原生音量弹窗 (接管音量键: 由本程序调整音量并显示自绘 OSD, 需「启用 OSD」开启)")]
    public bool SuppressNativeVolumeOsd { get; set; } = false;

    [ConfigComment("EC 状态轮询间隔 (ms, 事件通道不可用时的兜底)")]
    [ConfigRange(500, 5000)]
    public int PollIntervalMs { get; set; } = 1000;

    [ConfigComment("出入场动画时长 (ms, 入场展开与出场收圆各占此时长)")]
    [ConfigRange(200, 3000)]
    public int AnimationMs { get; set; } = 480;

    [ConfigComment("OSD 显示时长 (ms, 完全展开后的驻留时间)")]
    [ConfigRange(500, 5000)]
    public int DurationMs { get; set; } = 2000;

    [ConfigComment("显示位置: TopCenter / BottomCenter / Custom")]
    public string Position { get; set; } = "TopCenter";

    [ConfigComment("自定义位置水平百分比 (胶囊在主屏工作区可移动行程的 0~100%, Position=Custom 时生效)")]
    [ConfigRange(0, 100)]
    public int CustomX { get; set; } = 50;

    [ConfigComment("自定义位置垂直百分比 (胶囊在主屏工作区可移动行程的 0~100%, Position=Custom 时生效)")]
    [ConfigRange(0, 100)]
    public int CustomY { get; set; } = 8;

    [ConfigComment("面板不透明度 (%)")]
    [ConfigRange(30, 100)]
    public int Opacity { get; set; } = 90;

    [ConfigComment("界面缩放 (%)")]
    [ConfigRange(100, 200)]
    public int Scale { get; set; } = 150;
}
