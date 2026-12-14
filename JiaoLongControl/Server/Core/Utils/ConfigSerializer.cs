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
            return MigrateFanProfiles(Deserializer.Deserialize<JiaoLongConfig>(yaml) ?? new JiaoLongConfig());
        }
        catch (Exception)
        {
            if (File.Exists(BackupPath))
            {
                try
                {
                var yaml = File.ReadAllText(BackupPath);
                yaml = MigrateLegacyKeys(yaml);
                return MigrateFanProfiles(Deserializer.Deserialize<JiaoLongConfig>(yaml) ?? new JiaoLongConfig());
                }
                catch
                {
                    // 原始文件和备份文件均读取失败
                }
            }

            return new JiaoLongConfig();
        }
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

    public static void Save(JiaoLongConfig config)
    {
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