using System;
using System.Collections.Generic;
using System.IO;
using System.Text.Json;
using JiaoLongControl.Server.Core.Controllers;

namespace JiaoLongControl.Server.Core.Utils;

/// <summary>
/// 学习结果落盘: 与 config.yaml 分离, 避免学习数据频繁变化污染用户配置 diff。
/// 路径: &lt;程序目录&gt;/config/adaptive-fan.json
/// </summary>
public static class AdaptiveFanStore
{
    private const string FileName = "adaptive-fan.json";
    private static readonly Log Logger = Log.For("AdaptiveFanStore");

    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        WriteIndented = true,
    };

    public static string FilePath => Path.Combine(ConfigSerializer.ConfigDir, FileName);

    private sealed class Payload
    {
        public int Version { get; set; } = 1;
        public List<LearnedBin> Cpu { get; set; } = new();
        public List<LearnedBin> Gpu { get; set; } = new();
    }

    public static void Load(AdaptiveFanCurve cpu, AdaptiveFanCurve gpu)
    {
        try
        {
            if (!File.Exists(FilePath)) return;
            var payload = JsonSerializer.Deserialize<Payload>(File.ReadAllText(FilePath));
            if (payload == null) return;
            cpu.ImportBins(payload.Cpu);
            gpu.ImportBins(payload.Gpu);
            Logger.Info($"自适应学习数据已加载: CPU {payload.Cpu.Count} 箱 / GPU {payload.Gpu.Count} 箱");
        }
        catch (Exception ex)
        {
            Logger.Warn($"自适应学习数据加载失败: {ex.Message}");
        }
    }

    public static void Save(AdaptiveFanCurve cpu, AdaptiveFanCurve gpu)
    {
        try
        {
            var payload = new Payload
            {
                Cpu = cpu.ExportBins(),
                Gpu = gpu.ExportBins(),
            };

            Directory.CreateDirectory(ConfigSerializer.ConfigDir);
            string temp = FilePath + ".tmp";
            File.WriteAllText(temp, JsonSerializer.Serialize(payload, JsonOptions));
            File.Move(temp, FilePath, true);
        }
        catch (Exception ex)
        {
            Logger.Warn($"自适应学习数据保存失败: {ex.Message}");
        }
    }

    public static void Clear()
    {
        try
        {
            if (File.Exists(FilePath)) File.Delete(FilePath);
        }
        catch (Exception ex)
        {
            Logger.Warn($"自适应学习数据清除失败: {ex.Message}");
        }
    }
}
