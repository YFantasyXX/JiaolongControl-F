using System.Diagnostics;
using System.IO;
using System.Net.Http;
using System.Reflection;
using System.Threading.Tasks;
using System.Windows;
using JiaoLongControl.Server.Core.Utils;

namespace JiaoLongControl.Server.Core.Controllers
{
    /// <summary>
    /// 界面内检查 / 安装更新。
    /// 与启动时的 <see cref="InnoUpdater"/> 弹窗共用同一套 Release 解析规则，
    /// 区别是这里不弹 WPF 窗口，结果直接回给前端渲染。
    /// </summary>
    public class UpdateController
    {
        /// <summary>中国大陆镜像前缀, 直连 GitHub 慢时使用</summary>
        private const string MirrorPrefix = "https://gh-proxy.org/";

        private readonly Log Logger = Log.For<UpdateController>();
        private readonly object _gate = new();

        private InnoUpdater.ReleaseInfo? _latest;
        private bool _installing;

        public string CurrentVersion
        {
            get
            {
                foreach (var attr in Assembly.GetExecutingAssembly()
                             .GetCustomAttributes<AssemblyMetadataAttribute>())
                {
                    if (attr.Key == "AppVersion" && !string.IsNullOrWhiteSpace(attr.Value))
                        return attr.Value!;
                }

                return "0.0.0";
            }
        }

        /// <summary>本地版本号 (不联网, 供设置页直接展示)</summary>
        public CommandResult Version()
        {
            return new CommandResult(true, "获取成功", CurrentVersion);
        }

        /// <summary>检查是否有新版本 (同步封装, 供 bridge 调用)</summary>
        public CommandResult Check()
        {
            try
            {
                // must run off the UI thread: bridge 调用发生在 UI 线程上,
                // 直接在 UI 线程 GetResult() 等一个还带着 SynchronizationContext 的 await,
                // 就是标准死锁 —— 界面会卡住直到 20s 超时。
                var info = Task.Run(() => InnoUpdater.FetchLatestAsync()).GetAwaiter().GetResult();
                if (info == null)
                {
                    return new CommandResult(true, "无法获取更新信息 (网络或 Release 附件缺失)", new
                    {
                        HasUpdate = false,
                        Current = CurrentVersion,
                        Latest = "",
                        Notes = "",
                        SizeMb = 0,
                        PublishedAt = "",
                        Reachable = false,
                    });
                }

                bool hasUpdate = InnoUpdater.IsNewer(info.Tag, CurrentVersion);
                lock (_gate) _latest = hasUpdate ? info : null;

                return new CommandResult(true, hasUpdate ? $"发现新版本 {info.Tag}" : "已是最新版本", new
                {
                    HasUpdate = hasUpdate,
                    Current = CurrentVersion,
                    Latest = info.Tag,
                    Notes = info.Notes,
                    SizeMb = Math.Round(info.SetupSize / 1048576.0, 2),
                    PublishedAt = info.PublishedAt,
                    Reachable = true,
                });
            }
            catch (Exception ex)
            {
                Logger.Warn($"检查更新失败: {ex.Message}");
                return new CommandResult(false, $"检查更新失败: {ex.Message}");
            }
        }

        /// <summary>
        /// 下载并静默安装最新版本, 安装前退出本程序。
        /// 立即返回, 实际下载在后台线程进行。
        /// </summary>
        public CommandResult Install(bool useMirror = false)
        {
            InnoUpdater.ReleaseInfo? info;
            lock (_gate) info = _latest;

            if (info == null || string.IsNullOrEmpty(info.SetupUrl))
                return new CommandResult(false, "没有可安装的更新, 请先检查更新");

            if (_installing)
                return new CommandResult(false, "正在安装中, 请稍候");

            _installing = true;
            string url = useMirror ? MirrorPrefix + info.SetupUrl : info.SetupUrl;
            string version = info.Tag;

            _ = Task.Run(() => DownloadAndRun(url, version));

            return new CommandResult(true,
                useMirror ? "已开始通过镜像下载更新, 完成后程序会自动重启" : "已开始下载更新, 完成后程序会自动重启");
        }

        private void DownloadAndRun(string url, string version)
        {
            try
            {
                string dir = Path.Combine(Path.GetTempPath(), "JiaoLongControl-update");
                Directory.CreateDirectory(dir);
                string file = Path.Combine(dir, $"JiaoLongControl-{version}-Setup.exe");

                Logger.Info($"开始下载更新: {url}");
                using (var client = new HttpClient())
                {
                    client.Timeout = TimeSpan.FromMinutes(30);
                    client.DefaultRequestHeaders.UserAgent.ParseAdd(
                        "Mozilla/5.0 (Windows NT 10.0; Win64; x64)");
                    using var resp = client.GetAsync(url, HttpCompletionOption.ResponseHeadersRead)
                        .GetAwaiter().GetResult();
                    resp.EnsureSuccessStatusCode();
                    using var src = resp.Content.ReadAsStream();
                    using var dst = File.Create(file);
                    src.CopyTo(dst);
                }

                var info = new FileInfo(file);
                Logger.Info($"下载完成: {file} ({info.Length} 字节)");
                if (info.Length < 1024 * 1024)
                    throw new InvalidOperationException("安装包体积异常, 可能下载被拦截");

                // 用独立 cmd 先等本进程退出再跑安装包: 直接 Start 后马上 Shutdown 有竞态,
                // 安装包启动时旧进程可能仍在, 装完自动拉起的新版本会被单实例 Mutex 拦下
                // (表现为"程序已在运行中"且看不到新版本)。装完由安装包 [Run] 段自动启动。
                string args =
                    $"/c ping 127.0.0.1 -n 3 >nul & \"{file}\" " +
                    "/SILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS /FORCECLOSEAPPLICATIONS";
                Process.Start(new ProcessStartInfo
                {
                    FileName = "cmd.exe",
                    Arguments = args,
                    UseShellExecute = false,
                    CreateNoWindow = true,
                    WindowStyle = ProcessWindowStyle.Hidden,
                });

                // 让安装包接管文件替换, 本进程必须退出
                Application.Current?.Dispatcher.Invoke(() => Application.Current.Shutdown());
            }
            catch (Exception ex)
            {
                _installing = false;
                Logger.Error($"下载或启动更新失败: {ex.Message}", ex);
                try
                {
                    Application.Current?.Dispatcher.Invoke(() =>
                        MessageBox.Show($"更新失败: {ex.Message}", "更新", MessageBoxButton.OK,
                            MessageBoxImage.Error));
                }
                catch
                {
                    // 无 UI 线程时忽略
                }
            }
        }
    }
}
