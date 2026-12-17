using System.IO;
using System.IO.Compression;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.Principal;
using System.Text;
using JiaoLongControl.Server.Core.Models;
using JiaoLongControl.Server.Core.Services;
using JiaoLongControl.Server.Core.Utils;
using JiaoLongControl.Server.Interop;

namespace JiaoLongControl.Server.Core.Controllers;

/// <summary>
/// 运行记录导出 / 配置备份恢复 / 一键诊断。
/// 所有文件只落在程序目录的 exports 与 backups 下, 不写注册表/系统目录;
/// 备份恢复严格按白名单条目解压 (防 zip slip), CSV 名称先清洗。
/// </summary>
[ComVisible(true)]
[ClassInterface(ClassInterfaceType.AutoDual)]
public class MaintenanceController
{
    private static readonly Log Logger = Log.For<MaintenanceController>();
    private const int MaxCsvBytes = 8 * 1024 * 1024;
    private const int MaxBackups = 12;

    private static string AppDir => AppContext.BaseDirectory;
    private static string ExportDir => Path.Combine(AppDir, "exports");
    private static string BackupDir => Path.Combine(AppDir, "backups");
    private static readonly string[] BackupEntries = { "config.yaml", "adaptive-fan.json" };

    // ---------- 运行记录 CSV ----------

    public CommandResult ExportCsv(string fileName, string content)
    {
        try
        {
            if (string.IsNullOrWhiteSpace(content))
                return new CommandResult(false, "没有可导出的数据");
            if (Encoding.UTF8.GetByteCount(content) > MaxCsvBytes)
                return new CommandResult(false, "数据超过 8MB 上限，请缩小时间窗后再导出");

            var safe = SanitizeName(fileName);
            if (string.IsNullOrEmpty(safe)) safe = "runtime-history";
            if (!safe.EndsWith(".csv", StringComparison.OrdinalIgnoreCase)) safe += ".csv";

            Directory.CreateDirectory(ExportDir);
            var stamp = DateTime.Now.ToString("yyyyMMdd-HHmmss");
            var path = Path.Combine(ExportDir, $"{safe}-{stamp}.csv");
            // UTF-8 BOM: Excel 直接打开中文表头不乱码
            File.WriteAllText(path, content, new UTF8Encoding(true));
            Logger.Info($"已导出 CSV: {path}");
            return new CommandResult(true, "导出成功", path);
        }
        catch (Exception ex)
        {
            Logger.Warn($"导出 CSV 失败: {ex.Message}");
            return new CommandResult(false, $"导出失败: {ex.Message}");
        }
    }

    // ---------- 配置备份 / 恢复 ----------

    public CommandResult CreateBackup()
    {
        try
        {
            Directory.CreateDirectory(BackupDir);
            var stamp = DateTime.Now.ToString("yyyyMMdd-HHmmss");
            var zipPath = Path.Combine(BackupDir, $"JiaoLongControl-config-{stamp}.zip");

            using (var fs = new FileStream(zipPath, FileMode.Create, FileAccess.Write))
            using (var zip = new ZipArchive(fs, ZipArchiveMode.Create))
            {
                int added = 0;
                foreach (var name in BackupEntries)
                {
                    var src = Path.Combine(ConfigSerializer.ConfigDir, name);
                    if (!File.Exists(src)) continue;
                    zip.CreateEntryFromFile(src, name, CompressionLevel.Optimal);
                    added++;
                }
                if (added == 0)
                {
                    fs.Dispose();
                    try { File.Delete(zipPath); } catch { }
                    return new CommandResult(false, "没有找到可备份的配置文件");
                }
            }

            // 只保留最近若干个备份, 防止无限增长
            try
            {
                var stale = new DirectoryInfo(BackupDir)
                    .GetFiles("JiaoLongControl-config-*.zip")
                    .OrderByDescending(f => f.CreationTimeUtc)
                    .Skip(MaxBackups);
                foreach (var f in stale)
                    try { f.Delete(); } catch { }
            }
            catch { }

            Logger.Info($"配置已备份: {zipPath}");
            return new CommandResult(true, "备份成功", new { Path = zipPath, Name = Path.GetFileName(zipPath) });
        }
        catch (Exception ex)
        {
            Logger.Warn($"创建备份失败: {ex.Message}");
            return new CommandResult(false, $"备份失败: {ex.Message}");
        }
    }

    public CommandResult ListBackups()
    {
        try
        {
            if (!Directory.Exists(BackupDir))
                return new CommandResult(true, "获取成功", Array.Empty<object>());
            var list = new DirectoryInfo(BackupDir)
                .GetFiles("JiaoLongControl-config-*.zip")
                .OrderByDescending(f => f.CreationTimeUtc)
                .Select(f => new
                {
                    Name = f.Name,
                    SizeBytes = f.Length,
                    Time = f.LastWriteTime.ToString("yyyy-MM-dd HH:mm:ss"),
                })
                .ToList();
            return new CommandResult(true, "获取成功", list);
        }
        catch (Exception ex)
        {
            return new CommandResult(false, $"读取备份失败: {ex.Message}");
        }
    }

    public CommandResult RestoreBackup(string name)
    {
        try
        {
            if (!Directory.Exists(BackupDir))
                return new CommandResult(false, "还没有任何备份");
            FileInfo? file;
            if (string.IsNullOrWhiteSpace(name))
            {
                file = new DirectoryInfo(BackupDir)
                    .GetFiles("JiaoLongControl-config-*.zip")
                    .OrderByDescending(f => f.LastWriteTimeUtc)
                    .FirstOrDefault();
            }
            else
            {
                // 只允许纯文件名, 防止路径穿越
                var safe = SanitizeName(name);
                if (!safe.EndsWith(".zip", StringComparison.OrdinalIgnoreCase)) safe += ".zip";
                file = new FileInfo(Path.Combine(BackupDir, safe));
                if (!file.Exists || !file.FullName.StartsWith(BackupDir, StringComparison.OrdinalIgnoreCase))
                    return new CommandResult(false, "备份文件不存在");
            }
            if (file == null || !file.Exists)
                return new CommandResult(false, "没有可恢复的备份");

            Directory.CreateDirectory(ConfigSerializer.ConfigDir);
            int restored = 0;
            using (var zip = ZipFile.OpenRead(file.FullName))
            {
                foreach (var entry in zip.Entries)
                {
                    // 只认白名单条目, 忽略目录与其他文件, 防 zip slip
                    if (!BackupEntries.Contains(entry.Name, StringComparer.OrdinalIgnoreCase)) continue;
                    var dest = Path.Combine(ConfigSerializer.ConfigDir, entry.Name);
                    var tmp = dest + ".restore.tmp";
                    entry.ExtractToFile(tmp, overwrite: true);
                    File.Move(tmp, dest, overwrite: true);
                    restored++;
                }
            }
            if (restored == 0)
                return new CommandResult(false, "备份内没有可恢复的配置文件");

            Bridge.Instance.ReloadConfigFromDisk();
            Logger.Info($"已从备份恢复: {file.Name} ({restored} 个文件)");
            return new CommandResult(true, "已恢复配置，界面已刷新", new { Name = file.Name, Files = restored });
        }
        catch (Exception ex)
        {
            Logger.Warn($"恢复备份失败: {ex.Message}");
            return new CommandResult(false, $"恢复失败: {ex.Message}");
        }
    }

    // ---------- 一键诊断 ----------

    public CommandResult RunDiagnostics()
    {
        var checks = new List<object>();
        var lines = new List<string>
        {
            "JiaoLongControl 诊断报告",
            "生成时间: " + DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss"),
            "----------------------------------------",
        };

        void Add(string name, bool ok, string detail)
        {
            checks.Add(new { Name = name, Ok = ok, Detail = detail });
            lines.Add($"[{(ok ? "OK" : "!!")}] {name}: {detail}");
        }

        string version = "unknown";
        try
        {
            version = System.Reflection.Assembly.GetExecutingAssembly()
                .GetCustomAttributes<System.Reflection.AssemblyMetadataAttribute>()
                .FirstOrDefault(a => a.Key == "AppVersion")?.Value ?? version;
        }
        catch { }
        Add("程序版本", true, "v" + version);

        bool isAdmin = false;
        try
        {
            using var identity = WindowsIdentity.GetCurrent();
            isAdmin = new WindowsPrincipal(identity).IsInRole(WindowsBuiltInRole.Administrator);
        }
        catch { }
        Add("管理员权限", isAdmin, isAdmin ? "已以管理员身份运行" : "未提权，风扇写入/THRM 联动可能不可用");

        bool driverReady = Bridge.Instance.Fan.IsInitialized;
        Add("EC 风扇驱动", driverReady, driverReady
            ? "JiaoLongDriver64 已加载并初始化"
            : "未初始化：" + (Bridge.Instance.Fan.LastError is { Length: > 0 } e ? e : "请检查 Drivers/Blding 下的驱动文件"));

        bool cpuTempOk = false;
        string cpuTempDetail = "";
        try
        {
            var r = Bridge.Instance.CPU.GetCPUThermometer();
            cpuTempOk = r.Success && r.Data != null && Convert.ToInt32(r.Data) > 0;
            cpuTempDetail = cpuTempOk ? $"CPU 温度读数: {r.Data}℃" : "CPU 温度读取失败或为 0";
        }
        catch (Exception ex) { cpuTempDetail = ex.Message; }
        Add("CPU 温度传感器", cpuTempOk, cpuTempDetail);

        bool gpuTempOk = false;
        string gpuTempDetail = "";
        try
        {
            var r = Bridge.Instance.NvidiaGpu.GetGpuTemperature();
            gpuTempOk = r.Success && r.Data != null && Convert.ToDouble(r.Data) > 0;
            gpuTempDetail = gpuTempOk ? $"GPU 温度读数: {r.Data}℃" : "GPU 温度读取失败（无 NVIDIA 显卡或驱动未就绪）";
        }
        catch (Exception ex) { gpuTempDetail = ex.Message; }
        Add("GPU 温度传感器", gpuTempOk, gpuTempDetail);

        bool fanOk = false;
        string fanDetail = "";
        try
        {
            var r = Bridge.Instance.Fan.GetFanSpeed();
            if (r.Success && r.Data is FanSpeedInfo f)
            {
                fanOk = true;
                fanDetail = $"CPU {f.CPUFanSpeed} RPM / GPU {f.GPUFanSpeed} RPM";
            }
            else fanDetail = "风扇转速读取失败";
        }
        catch (Exception ex) { fanDetail = ex.Message; }
        Add("风扇转速读取", fanOk, fanDetail);

        bool thrmPresent = ThrmIpcClient.IsPipeAvailable(300);
        Add("THRM Core", thrmPresent, thrmPresent
            ? "已检测到 THRM 管道（联动可用）"
            : "未检测到 THRM Core（不影响本机风扇控制）");

        try
        {
            if (EcKbcChannel.IsPoisoned)
                Add("EC KBC 通道 (电池)", false, "已锁定：" + EcKbcChannel.PoisonReason + "（可在「电池」页点击「重置通道」）");
            else if (!driverReady)
                Add("EC KBC 通道 (电池)", false, "EC 驱动未初始化");
            else
            {
                // 诊断只探测, 不因探测失败锁定通道 (poisonOnFail:false)
                byte soc = 0;
                byte mode = 0;
                string socErr = "";
                string modeErr = "";
                bool okSoc = EcKbcChannel.Read(0x847C, out soc, out socErr, poisonOnFail: false);
                bool okMode = okSoc && EcKbcChannel.Read(0x83C0, out mode, out modeErr, poisonOnFail: false);
                Add("EC KBC 通道 (电池)", okMode, okMode
                    ? $"0x92 事务可读 (电量 {soc}%, 模式 0x{mode:X2})"
                    : $"KBC 0x92 读取失败（本机固件可能不支持该通道；电池功能不可用）{(okSoc ? modeErr : socErr)}");
            }
        }
        catch (Exception ex)
        {
            Add("EC KBC 通道 (电池)", false, ex.Message);
        }

        bool pawnIo = false;
        try
        {
            using var key = Microsoft.Win32.Registry.LocalMachine.OpenSubKey(
                @"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO");
            pawnIo = key != null ||
                     File.Exists(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "PawnIO", "PawnIOLib.dll"));
        }
        catch { }
        Add("PawnIO 运行时", pawnIo, pawnIo ? "已安装（Ryzen SMU 功能可用）" : "未安装（仅 Ryzen SMU 降压页面受影响）");

        bool cfgWritable = true;
        try
        {
            Directory.CreateDirectory(ConfigSerializer.ConfigDir);
            var probe = Path.Combine(ConfigSerializer.ConfigDir, ".write-test");
            File.WriteAllText(probe, "ok");
            File.Delete(probe);
        }
        catch { cfgWritable = false; }
        Add("配置目录可写", cfgWritable, ConfigSerializer.ConfigDir);

        string autoError = Bridge.Instance.AutoFan.LastError;
        Add("最近控制异常", string.IsNullOrEmpty(autoError),
            string.IsNullOrEmpty(autoError) ? "无" : $"{autoError} ({Bridge.Instance.AutoFan.LastErrorUtc})");

        bool autoRunning = Bridge.Instance.AutoFan.RuntimeRunning;
        Add("自动风扇控制", true, autoRunning ? "运行中（曲线接管）" : "未运行（原厂 EC 或手动锁定）");
        Add("当前方案 / 学习", true,
            $"方案「{Bridge.Instance.Config.Fan.ActiveProfile}」，自适应学习: {(Bridge.Instance.Config.Fan.Adaptive.Enabled ? "开" : "关")}");
        lines.Add("----------------------------------------");
        lines.Add("说明: 本报告不包含用户名、序列号或网络请求信息。");

        string reportPath = "";
        try
        {
            Directory.CreateDirectory(ExportDir);
            reportPath = Path.Combine(ExportDir, $"diagnostic-{DateTime.Now:yyyyMMdd-HHmmss}.txt");
            File.WriteAllLines(reportPath, lines, new UTF8Encoding(true));
        }
        catch (Exception ex)
        {
            Logger.Warn($"写入诊断报告失败: {ex.Message}");
        }

        return new CommandResult(true, "诊断完成", new
        {
            ReportPath = reportPath,
            Checks = checks,
            Summary = $"{checks.Count} 项检查",
        });
    }

    private static string SanitizeName(string? name)
    {
        if (string.IsNullOrWhiteSpace(name)) return "";
        var invalid = Path.GetInvalidFileNameChars();
        var sb = new StringBuilder();
        foreach (var ch in name.Trim())
        {
            if (ch == '/' || ch == '\\' || ch == ':' || ch == '*' || ch == '?' || ch == '"' ||
                ch == '<' || ch == '>' || ch == '|' || invalid.Contains(ch))
                continue;
            if (sb.Length >= 80) break;
            sb.Append(ch);
        }
        var result = sb.ToString().Trim('.');
        return result == ".." ? "" : result;
    }
}
