using System.Diagnostics;
using System.Net.Http;
using System.Text.Json;
using System.Windows;

namespace JiaoLongControl.Server.Core.Utils
{
    public class InnoUpdater
    {
        private const string RepoApiUrl = "https://api.github.com/repos/YFantasyXX/JiaolongControl-F/releases/latest";
        private const string AtomUrl = "https://github.com/YFantasyXX/JiaolongControl-F/releases.atom";
        private const string MirrorPrefix = "https://gh-proxy.org/";
        private const string SetupDownloadBase = "https://github.com/YFantasyXX/JiaolongControl-F/releases/download/";
        private static readonly TimeSpan ProbeTimeout = TimeSpan.FromSeconds(6);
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

        private static HttpClient CreateProbeClient()
        {
            var client = new HttpClient { Timeout = ProbeTimeout };
            client.DefaultRequestHeaders.UserAgent.ParseAdd("Mozilla/5.0 (Windows NT 10.0; Win64; x64)");
            return client;
        }

        /// <summary>
        /// 读取最新 Release。两条检测链路**并行**跑, 每条都配国内镜像兜底:
        ///  1) GitHub REST API —— 元数据最全 (说明/体积/附件地址)
        ///  2) Release Atom feed —— 纯 XML, 不走 API 配额, 附件地址按命名规则拼
        /// 全部失败或没有 _Setup.exe 时返回 null。整体耗时受 ProbeTimeout 约束 (~6s),
        /// 不会撞上桥调用的 15s 超时。
        /// </summary>
        public static async Task<ReleaseInfo?> FetchLatestAsync()
        {
            var apiDirect = TryGetApiAsync(RepoApiUrl);
            var apiMirror = TryGetApiAsync(MirrorPrefix + RepoApiUrl);
            var atomDirect = TryGetAtomAsync(AtomUrl);
            var atomMirror = TryGetAtomAsync(MirrorPrefix + AtomUrl);

            await Task.WhenAll(apiDirect, apiMirror, atomDirect, atomMirror).ConfigureAwait(false);

            // API 元数据优先 (有体积/更新说明), 其次 Atom 兜底
            return await apiDirect.ConfigureAwait(false)
                   ?? await apiMirror.ConfigureAwait(false)
                   ?? await atomDirect.ConfigureAwait(false)
                   ?? await atomMirror.ConfigureAwait(false);
        }

        private static async Task<ReleaseInfo?> TryGetApiAsync(string url)
        {
            try
            {
                using var client = CreateProbeClient();
                string jsonResponse = await client.GetStringAsync(url).ConfigureAwait(false);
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

        private static async Task<ReleaseInfo?> TryGetAtomAsync(string url)
        {
            try
            {
                using var client = CreateProbeClient();
                string xml = await client.GetStringAsync(url).ConfigureAwait(false);
                var doc = System.Xml.Linq.XDocument.Parse(xml);
                System.Xml.Linq.XNamespace atom = "http://www.w3.org/2005/Atom";
                var entry = doc.Root?.Element(atom + "entry");
                if (entry == null) return null;

                string link = entry.Elements(atom + "link")
                    .Select(e => (string?)e.Attribute("href"))
                    .FirstOrDefault(h => !string.IsNullOrEmpty(h)) ?? "";
                const string marker = "/releases/tag/";
                int idx = link.LastIndexOf(marker, StringComparison.OrdinalIgnoreCase);
                if (idx < 0) return null;

                string tag = Uri.UnescapeDataString(link[(idx + marker.Length)..]);
                if (string.IsNullOrEmpty(tag)) return null;

                // Atom 不带附件清单, 按 Release 命名规则拼安装包地址 (与上传产物一致)
                string fileName = $"JiaoLongControl-{tag}-Setup.exe";
                string setupUrl = $"{SetupDownloadBase}{Uri.EscapeDataString(tag)}/{Uri.EscapeDataString(fileName)}";

                return new ReleaseInfo
                {
                    Tag = tag,
                    Name = (string?)entry.Element(atom + "title") ?? tag,
                    Notes = "",
                    PublishedAt = (string?)entry.Element(atom + "updated") ?? "",
                    SetupUrl = setupUrl,
                };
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
                // 走统一的双链路检测 (REST API + Atom feed, 各含镜像兜底)
                var info = await FetchLatestAsync().ConfigureAwait(false);
                if (info == null) return;

                string latestVersion = info.Tag;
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
                string releaseNotes = info.Notes;
                string downloadUrl = info.SetupUrl;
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