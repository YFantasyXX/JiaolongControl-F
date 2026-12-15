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

        // 下载进度: 由 DownloadAndRun 后台线程写, GetInstallProgress 由桥调用读
        private sealed class InstallProgress
        {
            public string State { get; set; } = "idle";   // idle / downloading / launching / error
            public long Downloaded { get; set; }
            public long Total { get; set; }
            public string Message { get; set; } = "";
        }

        private readonly object _progressGate = new();
        private InstallProgress _progress = new();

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

        /// <summary>
        /// 下载/安装进度快照。前端在点「更新」后轮询它画进度条 ——
        /// 原来点完只弹一句"正在安装中"，用户干等 56MB 下载没有任何反馈。
        /// </summary>
        public CommandResult GetInstallProgress()
        {
            lock (_progressGate)
            {
                double percent = _progress.Total > 0
                    ? Math.Round(100.0 * _progress.Downloaded / _progress.Total, 1)
                    : 0;
                return new CommandResult(true, "获取成功", new
                {
                    _progress.State,
                    _progress.Downloaded,
                    _progress.Total,
                    Percent = Math.Min(100, percent),
                    _progress.Message,
                });
            }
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

            // 重置进度, 前端立刻能拿到 0% 开始画进度条
            lock (_progressGate)
            {
                _progress = new InstallProgress
                {
                    State = "downloading",
                    Total = info.SetupSize > 0 ? info.SetupSize : 0,
                };
            }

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
                long done = 0;
                using (var client = new HttpClient())
                {
                    client.Timeout = TimeSpan.FromMinutes(30);
                    client.DefaultRequestHeaders.UserAgent.ParseAdd(
                        "Mozilla/5.0 (Windows NT 10.0; Win64; x64)");
                    using var resp = client.GetAsync(url, HttpCompletionOption.ResponseHeadersRead)
                        .GetAwaiter().GetResult();
                    resp.EnsureSuccessStatusCode();

                    // 以响应头为准 (Release 上的 SetupSize 偶尔取不到), 没有就沿用列表里的体积
                    long contentLength = resp.Content.Headers.ContentLength ?? 0;
                    lock (_progressGate)
                    {
                        if (contentLength > 0) _progress.Total = contentLength;
                        _progress.Downloaded = 0;
                    }

                    // 分块读并上报进度: CopyTo 是一次性阻塞, 前端看不到任何东西
                    using var src = resp.Content.ReadAsStream();
                    using var dst = File.Create(file);
                    var buffer = new byte[81920];
                    int read;
                    while ((read = src.Read(buffer, 0, buffer.Length)) > 0)
                    {
                        dst.Write(buffer, 0, read);
                        done += read;
                        lock (_progressGate)
                        {
                            _progress.Downloaded = done;
                        }
                    }
                }

                var info = new FileInfo(file);
                Logger.Info($"下载完成: {file} ({info.Length} 字节)");
                if (info.Length < 1024 * 1024)
                    throw new InvalidOperationException("安装包体积异常, 可能下载被拦截");

                lock (_progressGate)
                {
                    _progress.State = "launching";
                    _progress.Downloaded = info.Length;
                    if (_progress.Total <= 0) _progress.Total = info.Length;
                }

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

                // 失败状态交给前端进度区展示, 不再弹 WPF MessageBox 打断用户
                lock (_progressGate)
                {
                    _progress.State = "error";
                    _progress.Message = ex.Message;
                }
            }
        }
    }
}
