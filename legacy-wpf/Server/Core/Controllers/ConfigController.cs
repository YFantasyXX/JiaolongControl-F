using System.IO;
using System.Runtime.InteropServices;
using System.Text.Encodings.Web;
using System.Text.Json;
using Microsoft.Win32;
using JiaoLongControl.Server.Core.Models;
using JiaoLongControl.Server.Core.Utils;
using JiaoLongControl.Server.Interop;

namespace JiaoLongControl.Server.Core.Controllers;

[ComVisible(true)]
[ClassInterface(ClassInterfaceType.AutoDual)]
public class ConfigController
{
    public CommandResult GetConfig()
    {
        try
        {
            Bridge.Instance.SyncConfigFromDiskIfChanged();
            return new CommandResult(true, "成功", Bridge.Instance.Config);
        }
        catch (Exception ex)
        {
            return new CommandResult(false, ex.Message);
        }
    }

    public CommandResult SetConfig(string configJson)
    {
        try
        {
            var config = JsonSerializer.Deserialize<JiaoLongConfig>(configJson);
            if (config == null)
                return new CommandResult(false, "配置数据无效");
            if (config.App == null || config.Cpu == null || config.Gpu == null ||
                config.Fan == null || config.Battery == null || config.Smu == null || config.Osd == null)
                return new CommandResult(false, "配置缺少必要配置节，已拒绝保存");
            ConfigSerializer.NormalizeCpuProfiles(config);
            ConfigSerializer.NormalizeScenes(config);
            Bridge.Instance.ApplyConfig(config);
            return new CommandResult(true, "保存成功");
        }
        catch (Exception ex)
        {
            return new CommandResult(false, ex.Message);
        }
    }

    private static readonly JsonSerializerOptions ExportJson = new()
    {
        WriteIndented = true,
        Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping,
    };

    private static readonly JsonSerializerOptions ImportJson = new()
    {
        PropertyNameCaseInsensitive = true,
    };

    /// <summary>导出整套配置为 JSON 文件 (包含 CPU 档位、场景、风扇方案、电源联动等全部设置)。</summary>
    public CommandResult ExportConfig()
    {
        try
        {
            var dlg = new SaveFileDialog
            {
                Title = "导出 JiaoLongControl 配置",
                Filter = "JSON 配置 (*.json)|*.json",
                FileName = $"JiaoLongControl-config-{DateTime.Now:yyyyMMdd-HHmm}.json",
                DefaultExt = ".json",
                AddExtension = true,
            };
            if (dlg.ShowDialog() != true)
                return new CommandResult(false, "已取消导出");
            var json = JsonSerializer.Serialize(Bridge.Instance.Config, ExportJson);
            File.WriteAllText(dlg.FileName, json, new System.Text.UTF8Encoding(false));
            return new CommandResult(true, $"已导出配置: {dlg.FileName}", dlg.FileName);
        }
        catch (Exception ex)
        {
            return new CommandResult(false, $"导出配置失败: {ex.Message}");
        }
    }

    /// <summary>从 JSON 文件导入配置 (校验后覆盖当前配置并落盘)。</summary>
    public CommandResult ImportConfig()
    {
        try
        {
            var dlg = new OpenFileDialog
            {
                Title = "导入 JiaoLongControl 配置",
                Filter = "JSON 配置 (*.json)|*.json|所有文件 (*.*)|*.*",
                CheckFileExists = true,
            };
            if (dlg.ShowDialog() != true)
                return new CommandResult(false, "已取消导入");
            string text = File.ReadAllText(dlg.FileName);
            if (text.Length > 2 * 1024 * 1024)
                return new CommandResult(false, "配置文件过大 (>2MB)，已拒绝导入");
            var config = JsonSerializer.Deserialize<JiaoLongConfig>(text, ImportJson);
            if (config == null)
                return new CommandResult(false, "配置文件内容无效");
            if (config.App == null || config.Cpu == null || config.Gpu == null ||
                config.Fan == null || config.Battery == null || config.Smu == null || config.Osd == null)
                return new CommandResult(false, "配置文件缺少必要配置节，已拒绝导入");
            ConfigSerializer.NormalizeCpuProfiles(config);
            ConfigSerializer.NormalizeScenes(config);
            Bridge.Instance.ApplyConfig(config);
            Bridge.Instance.SaveNow();
            return new CommandResult(true, $"已导入配置：CPU 档位 {config.Cpu.Profiles.Count} 个 / 场景 {config.Scenes.Scenes.Count} 个 / 风扇方案 {config.Fan.Profiles.Count} 个");
        }
        catch (Exception ex)
        {
            return new CommandResult(false, $"导入配置失败: {ex.Message}");
        }
    }
}
