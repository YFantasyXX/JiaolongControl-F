using System.IO;
using JiaoLongControl.Server.Core.Models;
using YamlDotNet.Core;
using YamlDotNet.Core.Events;
using YamlDotNet.Serialization;
using YamlDotNet.Serialization.ObjectGraphVisitors;

namespace JiaoLongControl.Server.Core.Utils;

public static class ConfigSerializer
{
    private const string FileName = "config.yaml";
    private const string BackupExt = ".bak";
    private const string TempExt = ".tmp";

    private static readonly IDeserializer Deserializer = new DeserializerBuilder()
        .IgnoreUnmatchedProperties()
        .Build();

    private static readonly ISerializer Serializer = new SerializerBuilder()
        .WithEmissionPhaseObjectGraphVisitor(args => new CommentsObjectGraphVisitor(args.InnerVisitor))
        .ConfigureDefaultValuesHandling(DefaultValuesHandling.Preserve)
        .Build();

    public static string ConfigDir { get; set; } = Path.Combine(AppContext.BaseDirectory, "config");
    public static string ConfigPath => Path.Combine(ConfigDir, FileName);
    private static string TempPath => ConfigPath + TempExt;
    private static string BackupPath => ConfigPath + BackupExt;

    public static string Serialize<T>(T config)
    {
        return Serializer.Serialize(config);
    }

    public static string? ReadFileContent()
    {
        if (!File.Exists(ConfigPath))
            return null;
        return File.ReadAllText(ConfigPath);
    }

    public static JiaoLongConfig Load()
    {
        if (!File.Exists(ConfigPath))
            return new JiaoLongConfig();

        try
        {
            var yaml = File.ReadAllText(ConfigPath);
            yaml = MigrateLegacyKeys(yaml);
            return LoadFromYaml(yaml);
        }
        catch (Exception)
        {
            if (File.Exists(BackupPath))
            {
                try
                {
                var yaml = File.ReadAllText(BackupPath);
                yaml = MigrateLegacyKeys(yaml);
                return LoadFromYaml(yaml);
                }
                catch
                {
                    // 原始文件和备份文件均读取失败
                }
            }

            return new JiaoLongConfig();
        }
    }

    private static JiaoLongConfig LoadFromYaml(string yaml)
    {
        var config = Deserializer.Deserialize<JiaoLongConfig>(yaml) ?? new JiaoLongConfig();
        config = MigrateFanProfiles(config);
        config = MigrateCpuProfiles(yaml, config);
        MigrateLegacyAutoSwitch(config);
        NormalizeScenes(config);
        return config;
    }

    /// <summary>
    /// 旧版「自动切换风扇方案」(Fan.AutoSwitch, 前端 15s 轮询写 ActiveProfile) 已并入
    /// 「电源状态联动」(PowerLink, 后端 5s 轮询, 含 CPU 档位/GPU 封顶/风扇方案)。
    /// 旧配置若启用过, 把 AC/电池风扇方案搬进 PowerLink 并打开联动, 然后清空旧字段避免重复执行。
    /// </summary>
    private static void MigrateLegacyAutoSwitch(JiaoLongConfig config)
    {
        var old = config.Fan.AutoSwitch;
        var link = config.PowerLink;
        var hadOld = old.Enabled
                     || !string.IsNullOrWhiteSpace(old.AcProfile)
                     || !string.IsNullOrWhiteSpace(old.BatteryProfile);
        if (!hadOld) return;

        if (string.IsNullOrWhiteSpace(link.AcFanProfile) && !string.IsNullOrWhiteSpace(old.AcProfile))
            link.AcFanProfile = old.AcProfile;
        if (string.IsNullOrWhiteSpace(link.BatteryFanProfile) && !string.IsNullOrWhiteSpace(old.BatteryProfile))
            link.BatteryFanProfile = old.BatteryProfile;
        if (old.Enabled)
            link.Enabled = true;

        old.Enabled = false;
        old.AcProfile = "";
        old.BatteryProfile = "";
    }

    private static string MigrateLegacyKeys(string yaml)
    {
        return yaml.Replace(
            "BootSetRyzenSumCurveOptimizerAll:",
            "BootSetRyzenSmuCurveOptimizerAll:");
    }

    /// <summary>
    /// 旧配置只有 Fan.CpuFanCurve/GpuFanCurve, 没有方案列表。
    /// 首次加载时包装成名为"默认"的方案, 避免升级后曲线丢失。
    /// </summary>
    private static JiaoLongConfig MigrateFanProfiles(JiaoLongConfig config)
    {
        try
        {
            var fan = config.Fan;
            fan.CpuFanCurve ??= new List<Models.FanPoint>();
            fan.GpuFanCurve ??= new List<Models.FanPoint>();
            fan.Profiles ??= new List<Models.FanProfile>();

            if (fan.Profiles.Count == 0)
            {
                fan.Profiles.Add(new Models.FanProfile
                {
                    Name = "默认",
                    CpuFanCurve = new List<Models.FanPoint>(fan.CpuFanCurve),
                    GpuFanCurve = new List<Models.FanPoint>(fan.GpuFanCurve),
                });
                fan.ActiveProfile = "默认";
                return config;
            }

            // 已有默认方案但 yaml 覆盖了旧字段 -> 说明是升级场景, 用旧曲线覆盖默认方案
            var first = fan.Profiles[0];
            if (fan.CpuFanCurve.Count > 0 && !SameCurve(first.CpuFanCurve, fan.CpuFanCurve))
                first.CpuFanCurve = new List<Models.FanPoint>(fan.CpuFanCurve);
            if (fan.GpuFanCurve.Count > 0 && !SameCurve(first.GpuFanCurve, fan.GpuFanCurve))
                first.GpuFanCurve = new List<Models.FanPoint>(fan.GpuFanCurve);
        }
        catch
        {
            // 迁移失败时保留原配置, 不阻断启动
        }
        return config;
    }

    private static bool SameCurve(List<Models.FanPoint> a, List<Models.FanPoint> b)
    {
        if (a.Count != b.Count) return false;
        for (int i = 0; i < a.Count; i++)
        {
            if (a[i].temp != b[i].temp || a[i].speed != b[i].speed) return false;
        }
        return true;
    }

    /// <summary>旧版固定四字段结构 (Default/Performance/Saving/Custom), 仅用于升级迁移读取。</summary>
    private class LegacyCpuProbe
    {
        public LegacyCpuSection? Cpu { get; set; }
    }

    private class LegacyCpuSection
    {
        public string? CpuProfile { get; set; }
        public CpuProfileData? Default { get; set; }
        public CpuProfileData? Performance { get; set; }
        public CpuProfileData? Saving { get; set; }
        public CpuProfileData? Custom { get; set; }
    }

    /// <summary>
    /// 旧配置 CPU 档位是 Default/Performance/Saving/Custom 四个固定字段, 新结构改为可增删改名的 Profiles 列表。
    /// 检测到旧字段时把旧数值搬进对应内置档位, 避免升级后丢失用户调好的参数。
    /// </summary>
    private static JiaoLongConfig MigrateCpuProfiles(string yaml, JiaoLongConfig config)
    {
        try
        {
            var legacy = Deserializer.Deserialize<LegacyCpuProbe>(yaml)?.Cpu;
            if (legacy != null && (legacy.Default != null || legacy.Performance != null || legacy.Saving != null || legacy.Custom != null))
            {
                var defaults = CpuSection.CreateDefaultProfiles();
                CopyCpuValues(legacy.Default, defaults[0]);
                CopyCpuValues(legacy.Performance, defaults[1]);
                CopyCpuValues(legacy.Saving, defaults[2]);
                CopyCpuValues(legacy.Custom, defaults[3]);
                config.Cpu.Profiles = defaults;
                if (!string.IsNullOrWhiteSpace(legacy.CpuProfile))
                    config.Cpu.CpuProfile = legacy.CpuProfile!;
            }
        }
        catch
        {
            // 迁移失败时保留默认档位, 不阻断启动
        }
        NormalizeCpuProfiles(config);
        return config;
    }

    private static void CopyCpuValues(CpuProfileData? src, CpuProfileEntry dst)
    {
        if (src == null) return;
        dst.CpuLongPower = src.CpuLongPower;
        dst.CpuShortPower = src.CpuShortPower;
        dst.CpuTempWall = src.CpuTempWall;
        dst.CpuMaxFrequency = src.CpuMaxFrequency;
        dst.CpuTurbo = src.CpuTurbo;
    }

    /// <summary>保证档位列表/Id/选中项始终合法, 防止手改配置或异常数据导致界面空白。</summary>
    public static void NormalizeCpuProfiles(JiaoLongConfig config)
    {
        if (config.Cpu == null) config.Cpu = new CpuSection();
        var cpu = config.Cpu;
        if (cpu.Profiles == null || cpu.Profiles.Count == 0)
            cpu.Profiles = CpuSection.CreateDefaultProfiles();

        var seen = new HashSet<string>();
        for (int i = 0; i < cpu.Profiles.Count; i++)
        {
            var p = cpu.Profiles[i];
            if (p == null)
            {
                p = new CpuProfileEntry();
                cpu.Profiles[i] = p;
            }
            if (string.IsNullOrWhiteSpace(p.Id) || !seen.Add(p.Id))
            {
                string id;
                int n = i;
                do { id = $"profile-{n++}"; } while (seen.Contains(id));
                p.Id = id;
                seen.Add(id);
            }
            if (string.IsNullOrWhiteSpace(p.Name))
                p.Name = $"配置 {i + 1}";
        }
        if (string.IsNullOrEmpty(cpu.CpuProfile) || !cpu.Profiles.Any(p => p.Id == cpu.CpuProfile))
            cpu.CpuProfile = cpu.Profiles[0].Id;
    }

    public static void NormalizeScenes(JiaoLongConfig config)
    {
        if (config.Scenes == null) config.Scenes = new SceneSection();
        var scenes = config.Scenes.Scenes;
        if (scenes == null || scenes.Count == 0)
            scenes = config.Scenes.Scenes = SceneSection.CreateDefaultScenes();
        for (int i = scenes.Count - 1; i >= 0; i--)
        {
            if (scenes[i] == null) scenes.RemoveAt(i);
        }
        var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        for (int i = 0; i < scenes.Count; i++)
        {
            var s = scenes[i];
            s.Name = (s.Name ?? "").Trim();
            if (s.Name.Length == 0 || !seen.Add(s.Name))
            {
                string baseName = string.IsNullOrWhiteSpace(s.Name) ? "场景" : s.Name;
                int n = i + 1;
                string name;
                do { name = $"{baseName} {n++}"; } while (!seen.Add(name));
                s.Name = name;
            }
            s.CpuProfileId ??= "default";
            s.FanProfile ??= "";
            s.GpuClockMax = Math.Max(0, s.GpuClockMax);
            s.MemoryClockMax = Math.Max(0, s.MemoryClockMax);
        }
        if (scenes.Count == 0)
            scenes.AddRange(SceneSection.CreateDefaultScenes());
        if (!string.IsNullOrEmpty(config.Scenes.ActiveScene) &&
            !scenes.Any(s => s.Name == config.Scenes.ActiveScene))
            config.Scenes.ActiveScene = "";
    }

    public static void Save(JiaoLongConfig config)
    {
        NormalizeCpuProfiles(config);
        NormalizeScenes(config);
        Directory.CreateDirectory(ConfigDir);
        var yaml = Serialize(config);
        if (File.Exists(ConfigPath))
            File.Copy(ConfigPath, BackupPath, overwrite: true);
        File.WriteAllText(TempPath, yaml);
        File.Move(TempPath, ConfigPath, overwrite: true);
    }

    public static void Initialize(string version)
    {
        // 如果配置文件不存在
        if (!File.Exists(ConfigPath))
        {
            Save(new JiaoLongConfig { Version = version });
        }

        var existing = Load();
        if (existing.Version != version)
        {
            Update(existing, version);
        }
    }

    public static void Update(JiaoLongConfig LowConfig, string version)
    {
        // 旧版本残留的窗口尺寸无法与当前 DIP 语义区分, 一并清零重记
        LowConfig.App.WindowWidth = 0;
        LowConfig.App.WindowHeight = 0;

        // VRM 预警阈值默认值 100 -> 95 (仅迁移仍为旧默认值的配置, 用户自定义不动)
        if (LowConfig.TempAlert.VrmLimit == 100)
            LowConfig.TempAlert.VrmLimit = 95;

        LowConfig.Version = version;
        Save(LowConfig);
    }

    private class CommentsObjectGraphVisitor : ChainedObjectGraphVisitor
    {
        public CommentsObjectGraphVisitor(IObjectGraphVisitor<IEmitter> nextVisitor)
            : base(nextVisitor)
        {
        }

        public override bool EnterMapping(IPropertyDescriptor key, IObjectDescriptor value, IEmitter context,
            ObjectSerializer serializer)
        {
            var commentAttr = key.GetCustomAttribute<ConfigCommentAttribute>();
            if (commentAttr != null)
            {
                context.Emit(new Comment(commentAttr.Comment, isInline: false));
            }

            var rangeAttr = key.GetCustomAttribute<ConfigRangeAttribute>();
            if (rangeAttr != null)
            {
                context.Emit(new Comment($"范围: {rangeAttr.Min} ~ {rangeAttr.Max}", isInline: false));
            }

            return base.EnterMapping(key, value, context, serializer);
        }
    }
}