using System.Diagnostics;
using System.Net.Http;
using System.Text.Json;
using System.Windows;

namespace JiaoLongControl.Server.Core.Utils
{
    public class InnoUpdater
    {
        private const string RepoApiUrl = "https://api.github.com/repos/YFantasyXX/JiaolongControl-F/releases/latest";
        private readonly Log Logger= Log.For<InnoUpdater>();
        private readonly string _currentVersion;

        public InnoUpdater(string currentVersion)
        {
            _currentVersion = currentVersion;
        }

        /// <summary>GitHub 最新 Release 的关键信息 (供界面内检查更新复用)</summary>
        public sealed class ReleaseInfo
        {
            public string Tag { get; set; } = "";
            public string Name { get; set; } = "";
            public string Notes { get; set; } = "";
            public string SetupUrl { get; set; } = "";
            public long SetupSize { get; set; }
            public string PublishedAt { get; set; } = "";
        }

        /// <summary>
        /// 读取最新 Release。网络失败或没有 _Setup.exe 附件时返回 null。
        /// 与 <see cref="CheckForUpdatesAsync"/> 共用同一套解析规则, 避免两处逻辑漂移。
        /// </summary>
        public static async Task<ReleaseInfo?> FetchLatestAsync()
        {
            try
            {
                using var client = new HttpClient();
                client.DefaultRequestHeaders.UserAgent.ParseAdd("Mozilla/5.0 (Windows NT 10.0; Win64; x64)");
                client.Timeout = TimeSpan.FromSeconds(20);

                string jsonResponse = await client.GetStringAsync(RepoApiUrl).ConfigureAwait(false);
                using var doc = JsonDocument.Parse(jsonResponse);
                var root = doc.RootElement;

                var info = new ReleaseInfo
                {
                    Tag = root.TryGetProperty("tag_name", out var t) ? t.GetString() ?? "" : "",
                    Name = root.TryGetProperty("name", out var n) ? n.GetString() ?? "" : "",
                    Notes = root.TryGetProperty("body", out var b) ? b.GetString() ?? "" : "",
                    PublishedAt = root.TryGetProperty("published_at", out var p) ? p.GetString() ?? "" : "",
                };
                if (string.IsNullOrEmpty(info.Tag)) return null;

                if (root.TryGetProperty("assets", out var assets))
                {
                    foreach (var asset in assets.EnumerateArray())
                    {
                        string assetName = asset.TryGetProperty("name", out var an) ? an.GetString() ?? "" : "";
                        if (!assetName.EndsWith("_Setup.exe", StringComparison.OrdinalIgnoreCase)) continue;
                        info.SetupUrl = asset.TryGetProperty("browser_download_url", out var u)
                            ? u.GetString() ?? ""
                            : "";
                        info.SetupSize = asset.TryGetProperty("size", out var s) ? s.GetInt64() : 0;
                        break;
                    }
                }

                return info.SetupUrl.Length == 0 ? null : info;
            }
            catch
            {
                return null;
            }
        }

        /// <summary>latest 是否比 current 新 (支持 v 前缀、四段号、.A/.B 后缀)</summary>
        public static bool IsNewer(string latest, string current)
        {
            try
            {
                return new AppVersion(latest).CompareTo(new AppVersion(current)) > 0;
            }
            catch
            {
                return false;
            }
        }

        public async Task CheckForUpdatesAsync()
        {
            try
            {
                using var client = new HttpClient();
                client.DefaultRequestHeaders.UserAgent.ParseAdd("Mozilla/5.0 (Windows NT 10.0; Win64; x64)");

                string jsonResponse = await client.GetStringAsync(RepoApiUrl);
                using var doc = JsonDocument.Parse(jsonResponse);
                var root = doc.RootElement;
                string latestVersion = root.GetProperty("tag_name").GetString() ?? "";
                if (string.IsNullOrEmpty(latestVersion)) return;
                if (!IsNewerVersion(latestVersion, _currentVersion))
                {
                    return;
                }

                string skippedVersion = UpdateSettings.GetSkippedVersion();
                if (latestVersion == skippedVersion)
                {
                    return; 
                }
                string releaseNotes = root.GetProperty("body").GetString() ?? "";
                string downloadUrl = "";
                var assets = root.GetProperty("assets");
                foreach (var asset in assets.EnumerateArray())
                {
                    string assetName = asset.GetProperty("name").GetString() ?? "";
                    if (assetName.EndsWith("_Setup.exe", StringComparison.OrdinalIgnoreCase))
                    {
                        downloadUrl = asset.GetProperty("browser_download_url").GetString() ?? "";
                        break;
                    }
                }
                if (string.IsNullOrEmpty(downloadUrl)) return;
                bool shouldUpdate = false;
                bool shouldSkip = false;
                bool manualInstall = false;
                string downloadPath = "";

                Application.Current.Dispatcher.Invoke(() =>
                {
                    var dialog = new UpdateDialog(latestVersion, _currentVersion, releaseNotes, downloadUrl);
                    if (dialog.ShowDialog() == true)
                    {
                        if (dialog.Result == UpdateDialog.UpdateChoice.UpdateNow)
                        {
                            shouldUpdate = true;
                            downloadPath = dialog.DownloadedFilePath;
                            manualInstall = dialog.ManualInstall;
                        }
                        else if (dialog.Result == UpdateDialog.UpdateChoice.SkipVersion)
                        {
                            shouldSkip = true;
                        }
                    }
                });

                if (shouldSkip)
                {
                    UpdateSettings.SaveSkippedVersion(latestVersion);
                    return;
                }

                if (shouldUpdate)
                {
                    ExecuteInstaller(downloadPath, !manualInstall);
                }
            }
            catch (Exception ex)
            {
                Logger.Info($"更新检查失败: {ex.Message}");
            }
        }

        private void ExecuteInstaller(string filePath, bool silent)
        {
            try
            {
                if (silent)
                {
                    // 静默更新: 交给一个独立 cmd 先等本进程真正退出, 再跑安装包。
                    // 直接 Process.Start 后马上 Shutdown 会有竞态 —— 安装包启动时旧进程
                    // 可能还持有单实例 Mutex, 导致新版本启动时被拦下("程序已在运行中")。
                    // /CLOSEAPPLICATIONS /FORCECLOSEAPPLICATIONS 再兜一层, 强杀残留进程。
                    // 安装完成后由安装包 [Run] 段自动拉起新版本, 这里不自己启动。
                    string args =
                        $"/c ping 127.0.0.1 -n 3 >nul & \"{filePath}\" " +
                        "/SILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS /FORCECLOSEAPPLICATIONS";

                    Process.Start(new ProcessStartInfo
                    {
                        FileName = "cmd.exe",
                        Arguments = args,
                        UseShellExecute = false,
                        CreateNoWindow = true,
                        WindowStyle = ProcessWindowStyle.Hidden
                    });
                }
                else
                {
                    // 手动安装: 打开中文向导, 用户自己点下一步
                    Process.Start(new ProcessStartInfo
                    {
                        FileName = filePath,
                        UseShellExecute = true,
                        Verb = "runas"
                    });
                }

                Application.Current.Dispatcher.Invoke(() => Application.Current.Shutdown());
            }
            catch (Exception ex)
            {
                MessageBox.Show($"安装程序执行失败: {ex.Message}", "错误", MessageBoxButton.OK, MessageBoxImage.Error);
            }
        }

        private bool IsNewerVersion(string latest, string current)
        {
            return IsNewer(latest, current);
        }

        /// <summary>
        /// 自定义版本解析类
        /// </summary>
        private class AppVersion : IComparable<AppVersion>
        {
            public AppVersion(string versionStr)
            {
                versionStr = versionStr.Trim();
                if (versionStr.StartsWith("v", StringComparison.OrdinalIgnoreCase))
                    versionStr = versionStr[1..];

                string suffix = "";
                int lastDot = versionStr.LastIndexOf('.');
                if (lastDot > 0)
                {
                    string lastPart = versionStr[(lastDot + 1)..];
                    if (lastPart is "A" or "B")
                    {
                        suffix = lastPart;
                        versionStr = versionStr[..lastDot];
                    }
                }

                BaseVersion = Version.TryParse(versionStr, out Version? parsedBase)
                    ? parsedBase
                    : new Version(0, 0, 0);
                SuffixPriority = suffix switch
                {
                    "A" => 1,
                    "B" => 2,
                    _ => 3
                };
            }

            public Version BaseVersion { get; }
            public int SuffixPriority { get; } // 1: Alpha(.A), 2: Beta(.B), 3: Stable

            public int CompareTo(AppVersion? other)
            {
                if (other == null) return 1;
                int baseComparison = BaseVersion.CompareTo(other.BaseVersion);
                if (baseComparison != 0)
                {
                    return baseComparison;
                }
                return SuffixPriority.CompareTo(other.SuffixPriority);
            }
        }
    }
}