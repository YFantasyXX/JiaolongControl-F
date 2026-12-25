using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Threading;
using Hardcodet.Wpf.TaskbarNotification;
using JiaoLongControl.Server.Core.Models;
using JiaoLongControl.Server.Core.Utils;
using JiaoLongControl.Server.Interop;
using Microsoft.Web.WebView2.Core;
using Microsoft.Web.WebView2.Wpf;
using Microsoft.Win32;
using Color = System.Drawing.Color;

namespace JiaoLongControl.Server
{
    public partial class MainWindow : Window
    {
        private static readonly Log Logger =
            Log.For<MainWindow>();

        private bool _allowClose;

        private Grid? _errorOverlay;

        // 是否已浅色主题: 由配置(App.Theme)解析, 前端切换主题时经 theme-changed 消息同步
        private bool _isLight;

        // 退出中：抑制退出阶段 ProcessFailed 等无意义日志/重建（浏览器进程被销毁时正常退出）
        private bool _isShuttingDown;

        private Grid? _loadingOverlay;

        // 进程崩溃连续计数：渲染/GPU 进程崩溃先轻量 Reload，连续崩溃则整体重建
        private int _processFailCount;

        // ProcessFailed 处理器引用：ConfigureWebView 订阅、DestroyWebView 注销，保证重建后旧回调不再触发
        private EventHandler<CoreWebView2ProcessFailedEventArgs>? _processFailedHandler;

        // 连续重建计数：自动重建超过上限则停止，避免进程反复崩溃时无限重建
        private int _recreateCount;

        private TaskbarIcon _taskbarIcon = null!;
        private string _webRoot = string.Empty;

        // ===== 托盘菜单实时读数 (CPU/GPU 温度、功耗、风扇转速) =====
        private static readonly string[] TrayReadoutPlaceholders =
        {
            "CPU 温度：--", "GPU 温度：--", "CPU 功耗：--", "GPU 功耗：--", "风扇转速：--",
        };
        private readonly MenuItem[] _trayReadoutItems = new MenuItem[5];
        private string[] _trayReadoutCache = TrayReadoutPlaceholders;
        private bool _trayRefreshing;

        private WebView2? _webView;

        // 是否已销毁：仅表示 WebView 对象的有无，不能代表 CoreWebView2 已初始化完成。
        // CoreWebView2 是异步初始化的，因此判断"能否使用"必须看 SafeCore(_webView) 是否为 null。
        private bool _webViewDestroyed = true;

        // WebView 重建代次：异步初始化完成后需校验代次，避免旧任务的错误覆盖层/导航落到新 WebView 或已销毁的 UI 树
        private int _webViewGeneration;

        public MainWindow()
        {
            InitializeComponent();
            // 配置已在 App.OnStartup 初始化完成, 此处解析主题并先于 WebView 创建着色, 避免启动闪色
            _isLight = UiTheme.IsLight(Bridge.Instance.Config.App.Theme);
            ApplyThemeColors();
            InitializePaths();
            InitializeTray();
            // WebView 等窗口 Loaded (已有 HWND 且可见) 后再创建并初始化:
            // 构造阶段窗口尚未显示时调用 EnsureCoreWebView2Async 在冷启动时偶发长时间挂起,
            // 旧重试逻辑还会因更换 Environment 必然失败, 只能手动点「重新加载」。
            // --boot 隐藏启动不会触发 Loaded: 常驻托盘时零 WebView 开销, 首次打开窗口才初始化。
            Loaded += (_, _) =>
            {
                if (_webView == null)
                    CreateWebView();
            };
            Logger.Info($"MainWindow 构造完成 (Loaded={IsLoaded})");

            // 启动后立刻在后台恢复开机策略，不依赖窗口显示。
            // 注意：--boot 隐藏启动时 App.OnStartup 不会 Show 本窗口，Loaded 事件永远不触发，
            // 若把 SelfStart 放在 Loaded 里策略将永不应用。后台线程避免驱动加载/WMI 查询阻塞窗口显示。
            _ = RunSelfStartAsync();

            // OSD 全局键盘钩子需在带消息泵的 UI 线程安装; 窗口本体在首次触发时才创建
            Bridge.Instance.Osd.Start();

            Closing += OnClosing;
            SizeChanged += OnWindowSizeChanged;
            // 窗口尺寸/状态/DPI 变化后兜底让 WebView2 重新布局并重绘:
            // 减少「缩放/最大化或快速滚动后主内容区局部留白不刷新」的概率
            SizeChanged += (_, _) => ScheduleWebViewRelayout();
            StateChanged += (_, _) => ScheduleWebViewRelayout();
            DpiChanged += (_, _) => ScheduleWebViewRelayout();
            SystemEvents.PowerModeChanged += OnPowerModeChanged;
        }

        private DispatcherTimer? _webViewRelayoutTimer;

        /// <summary>合并短时间内的多次尺寸变化, 等布局稳定后触发一次 WebView 重排/重绘。</summary>
        private void ScheduleWebViewRelayout()
        {
            if (_webView == null || _webViewDestroyed)
                return;
            if (_webViewRelayoutTimer == null)
            {
                _webViewRelayoutTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(180) };
                _webViewRelayoutTimer.Tick += OnWebViewRelayoutTick;
            }
            _webViewRelayoutTimer.Stop();
            _webViewRelayoutTimer.Start();
        }

        private void OnWebViewRelayoutTick(object? sender, EventArgs e)
        {
            _webViewRelayoutTimer?.Stop();
            var core = SafeCore(_webView);
            if (core == null)
                return;
            try
            {
                _webView?.InvalidateVisual();
                // 让页面按新视口重算 vh/滚动容器尺寸, 强制合成器重建可见区域栅格
                _ = core.ExecuteScriptAsync("window.dispatchEvent(new Event('resize'));void 0");
            }
            catch (Exception ex)
            {
                Logger.Warn($"WebView 重排触发失败: {ex.Message}");
            }
        }

        /// <summary>
        /// 恢复记忆尺寸 (WindowWidth/Height, DIP): 无记忆沿用 XAML 默认值。
        /// 统一钳制到工作区 95% (自愈被旧版配置撑爆的存量值), 再按工作区重新居中
        /// —— CenterScreen 只按句柄创建时的 XAML 尺寸居中一次, 恢复尺寸后会偏移。
        /// </summary>
        protected override void OnSourceInitialized(EventArgs e)
        {
            base.OnSourceInitialized(e);
            ApplyDwmFrame();
            RestoreWindowSize();
        }

        private const int DwmwaUseImmersiveDarkMode = 20;
        private const int DwmwaBorderColor = 34;

        [System.Runtime.InteropServices.DllImport("dwmapi.dll")]
        private static extern int DwmSetWindowAttribute(IntPtr hwnd, int attribute, ref int value, int size);

        /// <summary>
        /// 压掉系统绘制的那圈白边。
        /// 本窗口是 WindowStyle=None + WindowChrome, Windows 11 仍会沿边缘画一条系统边框,
        /// 颜色跟系统主题走 —— 在浅色系统上就是一圈刺眼的白线。
        /// 直接把 DWM 的边框色指到窗口底色, 同时声明暗色模式让阴影/圆角配色一起对齐。
        /// </summary>
        private void ApplyDwmFrame()
        {
            try
            {
                IntPtr hwnd = new System.Windows.Interop.WindowInteropHelper(this).Handle;
                if (hwnd == IntPtr.Zero) return;

                // 跟随界面主题声明深浅色, 浅色主题下不再被系统按暗色去配阴影/描边
                int dark = _isLight ? 0 : 1;
                DwmSetWindowAttribute(hwnd, DwmwaUseImmersiveDarkMode, ref dark, sizeof(int));

                // COLORREF = 0x00BBGGRR, 取窗口底色渐变的中间值, 把系统边框压成隐形
                int border = _isLight
                    ? 0xF0 | (0xF3 << 8) | (0xF9 << 16)   // ~#F0F3F9
                    : 0x0C | (0x0E << 8) | (0x20 << 16);  // ~#0C0E20
                int hr = DwmSetWindowAttribute(hwnd, DwmwaBorderColor, ref border, sizeof(int));
                if (hr != 0)
                    Logger.Warn($"DwmSetWindowAttribute(BorderColor) 返回 0x{hr:X8}（系统不支持时可能仍显示默认边框）");
            }
            catch (Exception ex)
            {
                Logger.Warn($"设置窗口边框颜色失败: {ex.Message}");
            }
        }

        private void RestoreWindowSize()
        {
            var app = Bridge.Instance.Config?.App;
            var work = SystemParameters.WorkArea;
            Width = Math.Min(app?.WindowWidth > 0 ? app.WindowWidth : Width, work.Width * 0.95);
            Height = Math.Min(app?.WindowHeight > 0 ? app.WindowHeight : Height, work.Height * 0.95);
            Left = work.Left + (work.Width - Width) / 2;
            Top = work.Top + (work.Height - Height) / 2;
        }

        /// <summary>
        /// 记忆窗口尺寸 (DIP): Normal 状态下直接写入, 由 Bridge.FlushIfDirty 定时落盘。
        /// DPI 变化引发的 SizeChanged 同样写入 —— DIP 语义下尺寸随缩放漂移是预期行为。
        /// </summary>
        private void OnWindowSizeChanged(object sender, SizeChangedEventArgs e)
        {
            if (WindowState != WindowState.Normal)
                return;

            var app = Bridge.Instance.Config?.App;
            if (app == null)
                return;

            var work = SystemParameters.WorkArea;
            app.WindowWidth = (int)Math.Min(Width, work.Width * 0.95);
            app.WindowHeight = (int)Math.Min(Height, work.Height * 0.95);
        }

        /// <summary>在后台应用开机自启策略，异常不外泄。</summary>
        private static async Task RunSelfStartAsync()
        {
            try
            {
                await Task.Run(() => new SelfStart());
            }
            catch (Exception ex)
            {
                Logger.Error("SelfStart 执行异常", ex);
            }
        }

        private void OnPowerModeChanged(object sender, PowerModeChangedEventArgs e)
        {
            // 当系统从休眠/睡眠中恢复时，在后台重新应用开机策略
            if (e.Mode == PowerModes.Resume)
            {
                _ = RunSelfStartAsync();
            }
        }

        #region 初始化

        /// <summary>
        /// 安全获取 CoreWebView2。
        /// 浏览器进程崩溃后，WebView2.CoreWebView2 属性 getter 会抛 InvalidOperationException
        /// （VerifyBrowserNotCrashed）而非返回 null，所有访问都必须经此封装。
        /// 初始化为 null 也代表"当前不可用"，调用方应据此重建而不是尝试 Resume。
        /// </summary>
        private static CoreWebView2? SafeCore(WebView2? view)
        {
            if (view == null)
                return null;
            try
            {
                return view.CoreWebView2;
            }
            catch
            {
                return null;
            }
        }

        private void InitializePaths()
        {
            var exeDir = Path.GetDirectoryName(
                Process.GetCurrentProcess().MainModule!.FileName!
            )!;

            _webRoot = Path.Combine(exeDir, "WebRoot");
        }

        private void CreateWebView()
        {
            // 存在未销毁的 WebView 时拒绝新建，避免重复创建。注意：_webViewDestroyed 为 false
            // 不代表 CoreWebView2 已可用，重建路径需先 DestroyWebView 再调用本方法。
            if (!_webViewDestroyed)
                return;

            int generation = ++_webViewGeneration;
            _processFailCount = 0;

            _webView = new WebView2
            {
                DefaultBackgroundColor = DrawingColorFrom(UiTheme.Background(_isLight))
            };
            WebViewHost.Children.Clear();
            WebViewHost.Children.Add(_webView);
            ShowLoadingOverlay();

            _webViewDestroyed = false;

            // fire-and-forget：内部已做异常处理与重试，绝不让启动阶段崩溃/白屏
            _ = InitializeWebViewAsync(_webView, generation);
        }

        /// <summary>
        /// 初始化 WebView2 并加载前端页面。
        /// 环境创建失败（Runtime 缺失 / userDataFolder 被残留进程锁定等）时按递增间隔重试，
        /// 页面导航失败自动重试；最终失败显示带「重新加载」按钮的错误提示而不是静默白屏。
        /// 每步完成后校验 generation，若期间窗口被销毁或 WebView 被重建则立即放弃，防止操作旧实例。
        /// </summary>
        // 全进程共用一个 Environment: 同一个 WebView 只能绑定一个 Environment, 每次新建 Environment 再 Ensure
        // 必定抛 "already initialized with a different CoreWebView2Environment"。
        private static Task<CoreWebView2Environment>? _envCreateTask;
        private static readonly object _envCreateGate = new();

        private static Task<CoreWebView2Environment> GetWebViewEnvironmentAsync(string userDataFolder)
        {
            lock (_envCreateGate)
            {
                if (_envCreateTask == null || _envCreateTask.IsFaulted || _envCreateTask.IsCanceled)
                {
                    // WebView2 浏览器进程参数:
                    // 1) CalculateNativeWinOcclusion: 关闭 Chromium 原生遮挡判定, 窗口被遮挡/失焦时不再降频停画,
                    //    避免回到前台后局部区域残留空白不刷新;
                    // 2) disable-gpu-rasterization: 栅格化改走 CPU, 规避混合显卡(核显+独显)下快速滚动出现的
                    //    「tile 没画出来留一片底色」问题, 由合成器继续负责滚动/动画。
                    const string extraArgs = "--disable-features=CalculateNativeWinOcclusion --disable-gpu-rasterization";
                    try
                    {
                        string existing = Environment.GetEnvironmentVariable("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS") ?? "";
                        if (!existing.Contains("CalculateNativeWinOcclusion", StringComparison.Ordinal))
                        {
                            Environment.SetEnvironmentVariable("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
                                string.IsNullOrWhiteSpace(existing) ? extraArgs : existing.TrimEnd() + " " + extraArgs);
                        }
                    }
                    catch (Exception ex)
                    {
                        Logger.Warn($"设置 WebView2 启动参数失败: {ex.Message}");
                    }

                    Directory.CreateDirectory(userDataFolder);
                    _envCreateTask = CoreWebView2Environment.CreateAsync(null, userDataFolder);
                }
                return _envCreateTask;
            }
        }

        private static string GetAppVersion()
        {
            foreach (var attr in Assembly.GetExecutingAssembly().GetCustomAttributes<AssemblyMetadataAttribute>())
            {
                if (attr.Key == "AppVersion")
                    return attr.Value ?? "0.0.0";
            }
            return "0.0.0";
        }

        /// <summary>
        /// 仅在程序版本变化 (升级安装) 时清一次 WebView2 磁盘缓存:
        /// 升级会整目录替换 WebRoot 且资源文件名带哈希, 需避免虚拟域名命中旧版 index.html;
        /// 平时启动不清可省掉每次 1~2 秒的阻塞。只清 DiskCache, 不动 localStorage(主题缓存)。
        /// </summary>
        private static async Task ClearWebViewDiskCacheOnUpgradeAsync(CoreWebView2 core, string userDataFolder)
        {
            try
            {
                string marker = Path.Combine(userDataFolder, "webroot-version.txt");
                string version = GetAppVersion();
                string last = File.Exists(marker) ? File.ReadAllText(marker).Trim() : "";
                if (string.Equals(last, version, StringComparison.Ordinal))
                    return;

                await core.Profile.ClearBrowsingDataAsync(CoreWebView2BrowsingDataKinds.DiskCache);
                try
                {
                    File.WriteAllText(marker, version);
                }
                catch
                {
                    // 写标记失败只影响下次清缓存, 忽略
                }
            }
            catch (Exception ex)
            {
                Logger.Error($"清理 WebView2 磁盘缓存失败: {ex.Message}");
            }
        }

        private async Task InitializeWebViewAsync(WebView2 view, int generation)
        {
            // 阶段一：创建/复用 WebView2 环境并初始化核心。
            // Environment 只创建一次并缓存, 超时后继续等待同一个初始化任务:
            // 旧逻辑超时后每次重建 Environment 重试, 同一个 WebView 换 Environment 必定抛
            // "already initialized with a different CoreWebView2Environment", 3 次全败只能手动「重新加载」。
            string userDataFolder = Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                "JiaoLongControl",
                "WebView2"
            );

            bool envReady = false;
            Task? initTask = null;
            for (int attempt = 1; attempt <= 3 && !envReady; attempt++)
            {
                try
                {
                    // CoreWebView2Environment.CreateAsync 在 userDataFolder 被残留进程锁定时可能长时间挂起而非抛异常
                    var envTask = GetWebViewEnvironmentAsync(userDataFolder);
                    var envDone = await Task.WhenAny(envTask, Task.Delay(TimeSpan.FromSeconds(20)));
                    if (envDone != envTask)
                        throw new TimeoutException("WebView2 环境创建超时（userDataFolder 可能被残留进程锁定）");
                    var env = await envTask;

                    if (generation != _webViewGeneration || _webViewDestroyed)
                        return;

                    initTask ??= view.EnsureCoreWebView2Async(env);
                    var initDone = await Task.WhenAny(initTask,
                        Task.Delay(TimeSpan.FromSeconds(attempt == 1 ? 25 : 20)));
                    if (initDone != initTask)
                        throw new TimeoutException("WebView2 初始化超时（仍在前台等待冷启动完成）");
                    await initTask;

                    if (generation != _webViewGeneration || _webViewDestroyed)
                        return;

                    ConfigureWebView(view, generation);
                    Bridge.Instance.InitWebView(SafeCore(view)!);
                    Logger.Info("WebView2 核心初始化完成");

                    // 升级安装后清一次磁盘缓存, 必须清完再导航 (避免旧 index.html 引用已删除资源)
                    await ClearWebViewDiskCacheOnUpgradeAsync(SafeCore(view)!, userDataFolder);

                    envReady = true;
                }
                catch (Exception ex)
                {
                    Logger.Error($"WebView2 初始化失败（第 {attempt} 次）: {ex.Message}");

                    if (IsWebView2RuntimeMissing(ex))
                    {
                        if (generation == _webViewGeneration && !_webViewDestroyed)
                            PromptWebView2RuntimeMissing();
                        return;
                    }

                    // 初始化任务本身已失败 (非超时): 同一个 WebView 不能换 Environment 重试,
                    // 直接显示错误, 由「重新加载」销毁并重建 WebView + 新浏览器进程。
                    bool initFaulted = initTask is { IsFaulted: true };
                    if (initFaulted || attempt == 3)
                    {
                        if (generation == _webViewGeneration && !_webViewDestroyed)
                            ShowWebViewError($"界面初始化失败：{ex.Message}\n请点击「重新加载」重试。");
                        return;
                    }

                    await Task.Delay(800);
                    if (generation != _webViewGeneration || _webViewDestroyed)
                        return;
                }
            }

            // 阶段二：页面导航 + 失败重试（最多 2 次）
            await RetryNavigationAsync(view, generation);
        }

        private static bool IsWebView2RuntimeMissing(Exception ex)
        {
            for (Exception? e = ex; e != null; e = e.InnerException)
            {
                if (e is WebView2RuntimeNotFoundException)
                    return true;
            }
            return false;
        }

        private void PromptWebView2RuntimeMissing()
        {
            var result = MessageBox.Show(
                this,
                "未检测到 Microsoft Edge WebView2 Runtime，JiaoLongControl 的界面需要它才能显示。\n\n" +
                "是否立即前往微软官网下载并安装？\n（安装完成后回到本窗口点击「重新加载」即可继续，无需重启软件）",
                "缺少 WebView2 Runtime",
                MessageBoxButton.YesNo,
                MessageBoxImage.Warning
            );

            if (result == MessageBoxResult.Yes)
            {
                try
                {
                    Process.Start(new ProcessStartInfo(
                        "https://go.microsoft.com/fwlink/p/?LinkId=2124703")
                    {
                        UseShellExecute = true
                    });
                }
                catch (Exception ex)
                {
                    Logger.Error("打开 WebView2 Runtime 下载页失败", ex);
                }
                ShowWebViewError(
                    "未检测到 Microsoft Edge WebView2 Runtime。\n请在浏览器中完成下载与安装，之后点击「重新加载」继续。");
            }
            else
            {
                ShutdownApp();
            }
        }

        /// <summary>统一退出序列：标记允许关闭 → 销毁 WebView → 释放托盘图标 → 关闭应用。</summary>
        private void ShutdownApp()
        {
            // 标记允许真正关闭，否则 OnClosing 会拦截（隐藏到托盘）
            _allowClose = true;
            _isShuttingDown = true;
            DestroyWebView();
            _taskbarIcon.Dispose();
            Application.Current.Shutdown();
        }

        /// <summary>导航并等待 NavigationCompleted，返回是否成功</summary>
        private async Task<bool> NavigateWithTimeoutAsync(WebView2 view, int generation, TimeSpan timeout)
        {
            if (generation != _webViewGeneration || _webViewDestroyed)
                return false;

            var core = SafeCore(view);
            if (core == null)
                return false;

            var tcs = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
            EventHandler<CoreWebView2NavigationCompletedEventArgs> handler = (sender, e) =>
            {
                // 只响应本实例自己的导航事件，避免旧导航的完成事件误触超时结果
                if (ReferenceEquals(sender, core))
                    tcs.TrySetResult(e.IsSuccess && e.HttpStatusCode == 200);
            };
            core.NavigationCompleted += handler;
            try
            {
                view.Source = Directory.Exists(_webRoot)
                    ? new Uri("https://app.local/index.html")
                    : new Uri("http://localhost:5173");

                var finished = await Task.WhenAny(tcs.Task, Task.Delay(timeout)) == tcs.Task;
                return finished && tcs.Task.Result;
            }
            catch (Exception ex)
            {
                Debug.WriteLine($"导航异常: {ex.Message}");
                return false;
            }
            finally
            {
                // 若期间 WebView 已被销毁/浏览器进程崩溃，用 SafeCore 容错
                try
                {
                    var c = SafeCore(view);
                    if (c != null)
                        c.NavigationCompleted -= handler;
                }
                catch
                {
                }
            }
        }

        /// <summary>页面导航失败重试（最多 2 次），成功后移除加载层；供初始化与 Resume 恢复共用</summary>
        private async Task RetryNavigationAsync(WebView2 view, int generation)
        {
            for (int attempt = 1; attempt <= 2; attempt++)
            {
                bool ok = await NavigateWithTimeoutAsync(view, generation, TimeSpan.FromSeconds(20));
                if (ok)
                {
                    // 校验代次，避免旧任务的加载层移除误伤新实例的加载层
                    if (generation == _webViewGeneration && !_webViewDestroyed)
                        RemoveLoadingOverlay();
                    return;
                }

                Logger.Warn($"WebView 页面加载失败，第 {attempt} 次重试");
                await Task.Delay(1000);

                if (generation != _webViewGeneration || _webViewDestroyed)
                    return;
            }

            if (generation == _webViewGeneration && !_webViewDestroyed)
                ShowWebViewError("界面加载失败，请点击「重新加载」重试。");
        }

        private void ConfigureWebView(WebView2 view, int generation)
        {
            // 初始化正常阶段可安全访问（刚 EnsureCoreWebView2Async 成功）
            var core = SafeCore(view);
            if (core == null)
                throw new InvalidOperationException("CoreWebView2 不可用");

            core.Settings.IsNonClientRegionSupportEnabled = true;
            core.WebMessageReceived += OnWebMessageReceived;

            // 子进程崩溃恢复。注意：崩溃后 CoreWebView2 属性 getter 会抛异常，
            // 因此回调内只用闭包捕获的 core/generation 判断，绝不访问 _webView.CoreWebView2
            _processFailedHandler = (sender, e) =>
            {
                try
                {
                    Dispatcher.BeginInvoke(() => HandleProcessFailed(sender, e, core, generation));
                }
                catch (Exception ex)
                {
                    // 应用退出中 Dispatcher 可能已关闭
                    Logger.Warn($"ProcessFailed 回调分发失败: {ex.Message}");
                }
            };
            core.ProcessFailed += _processFailedHandler;

            // 任何成功的导航都清掉错误覆盖层，并重置崩溃/重建计数
            core.NavigationCompleted += (sender, e) =>
            {
                // 只响应当前实例，防止旧 WebView 的回调误伤新实例
                if (generation != _webViewGeneration || _webViewDestroyed)
                    return;
                if (!ReferenceEquals(sender, core))
                    return;
                if (e.IsSuccess && e.HttpStatusCode == 200)
                {
                    _processFailCount = 0;
                    _recreateCount = 0;
                    RemoveErrorOverlay();
                }
            };

            core.AddHostObjectToScript("bridge", Bridge.Instance);

            if (Directory.Exists(_webRoot))
            {
                core.SetVirtualHostNameToFolderMapping(
                    "app.local",
                    _webRoot,
                    CoreWebView2HostResourceAccessKind.Allow
                );
            }
        }

        /// <summary>
        /// WebView2 子进程崩溃处理（经 Dispatcher 转到 UI 线程执行，入参均为闭包捕获的稳定引用）。
        /// 浏览器进程退出必须整体重建；渲染/GPU 进程先轻量 Reload，连续崩溃再重建。
        /// </summary>
        private void HandleProcessFailed(object? sender, CoreWebView2ProcessFailedEventArgs e, CoreWebView2 core, int generation)
        {
            try
            {
                // 退出阶段浏览器进程被销毁属正常，直接忽略
                if (_isShuttingDown)
                    return;
                // 只处理当前实例的崩溃，忽略旧 WebView 排队的事件
                if (generation != _webViewGeneration || _webViewDestroyed)
                    return;
                if (!ReferenceEquals(sender, core))
                    return;

                Logger.Warn($"WebView2 子进程异常退出: kind={e.ProcessFailedKind}, exitCode={e.ExitCode}");

                if (e.ProcessFailedKind == CoreWebView2ProcessFailedKind.BrowserProcessExited)
                {
                    _ = DelayedRecreateWebViewAsync(generation, "浏览器进程退出，重建界面");
                    return;
                }

                _processFailCount++;
                if (_processFailCount >= 2)
                {
                    _ = DelayedRecreateWebViewAsync(generation, $"子进程连续崩溃（{_processFailCount} 次），重建界面");
                    return;
                }

                // 渲染/GPU 进程崩溃：轻量恢复——重新加载当前页面（用闭包 core，避免触碰已崩溃的属性 getter）
                try
                {
                    Logger.Warn("尝试 Reload 恢复渲染");
                    core.Reload();
                }
                catch (Exception ex)
                {
                    Logger.Error("Reload 恢复失败", ex);
                    _ = DelayedRecreateWebViewAsync(generation, "Reload 恢复失败，重建界面");
                }
            }
            catch (Exception ex)
            {
                // 兜底：任何异常都不应从这里逃逸到 Dispatcher 导致闪退
                Logger.Error("ProcessFailed 处理异常", ex);
            }
        }

        /// <summary>
        /// 延迟重建：浏览器进程崩溃瞬间重建新 WebView 可能引发原生资源竞争导致二次崩溃，
        /// 等待 1s 让崩溃余波平息后再重建。
        /// </summary>
        private async Task DelayedRecreateWebViewAsync(int generation, string reason)
        {
            try
            {
                await Task.Delay(1000);
                if (generation != _webViewGeneration || _webViewDestroyed)
                    return;
                RecreateWebView(reason);
            }
            catch (Exception ex)
            {
                Logger.Error("延迟重建失败", ex);
            }
        }

        /// <summary>销毁并重建 WebView（含错误/加载覆盖层清理）；连续重建超上限则停止，避免无限循环</summary>
        private void RecreateWebView(string reason)
        {
            try
            {
                _recreateCount++;
                if (_recreateCount > 3)
                {
                    Logger.Error($"WebView 连续重建超过上限，停止自动重建: {reason}");
                    RemoveErrorOverlay();
                    ShowWebViewError("界面连续加载失败，请重启应用。");
                    return;
                }

                Logger.Warn($"重建 WebView: {reason}");
                DestroyWebView();
                if (IsLoaded && Visibility == Visibility.Visible)
                    CreateWebView();
            }
            catch (Exception ex)
            {
                Logger.Error("重建 WebView 失败", ex);
            }
        }

        private void ShowLoadingOverlay()
        {
            try
            {
                var overlay = new Grid
                {
                    Background = new SolidColorBrush(UiTheme.Background(_isLight)),
                    HorizontalAlignment = HorizontalAlignment.Stretch,
                    VerticalAlignment = VerticalAlignment.Stretch
                };
                var text = new TextBlock
                {
                    Text = "正在加载界面…",
                    Foreground = new SolidColorBrush(UiTheme.OverlayText(_isLight)),
                    FontSize = 14,
                    HorizontalAlignment = HorizontalAlignment.Center,
                    VerticalAlignment = VerticalAlignment.Center
                };
                overlay.Children.Add(text);
                WebViewHost.Children.Add(overlay); // 后添加，位于 WebView 上层
                _loadingOverlay = overlay;
            }
            catch
            {
            }
        }

        /// <summary>从 WebViewHost 移除指定遮罩层（加载/错误共用）。</summary>
        private void RemoveOverlay(ref Grid? overlay)
        {
            try
            {
                if (overlay != null && WebViewHost.Children.Contains(overlay))
                    WebViewHost.Children.Remove(overlay);
                overlay = null;
            }
            catch
            {
            }
        }

        private void RemoveLoadingOverlay() => RemoveOverlay(ref _loadingOverlay);

        private void RemoveErrorOverlay() => RemoveOverlay(ref _errorOverlay);

        /// <summary>在 WebView 区域显示错误提示 + 重新加载按钮（兜底，避免白屏无反馈）</summary>
        private void ShowWebViewError(string message)
        {
            try
            {
                RemoveLoadingOverlay();

                var overlay = new Grid
                {
                    Background = new SolidColorBrush(UiTheme.Background(_isLight)),
                    HorizontalAlignment = HorizontalAlignment.Stretch,
                    VerticalAlignment = VerticalAlignment.Stretch
                };
                var stack = new StackPanel
                {
                    HorizontalAlignment = HorizontalAlignment.Center,
                    VerticalAlignment = VerticalAlignment.Center
                };
                var text = new TextBlock
                {
                    Text = message,
                    Foreground = new SolidColorBrush(UiTheme.OverlayText(_isLight)),
                    FontSize = 14,
                    TextWrapping = TextWrapping.Wrap,
                    TextAlignment = TextAlignment.Center,
                    Margin = new Thickness(40, 0, 40, 20)
                };
                stack.Children.Add(text);

                var retryBtn = new Button
                {
                    Content = "重新加载",
                    Width = 140,
                    Height = 38,
                    HorizontalAlignment = HorizontalAlignment.Center,
                    FontSize = 13
                };
                retryBtn.Click += (_, _) =>
                {
                    try
                    {
                        WebViewHost.Children.Remove(overlay);
                        _errorOverlay = null;
                        // 用户手动重载不占用自动重建计数，重置后走标准重建流程
                        _recreateCount = 0;
                        DestroyWebView();
                        if (IsLoaded && Visibility == Visibility.Visible)
                            CreateWebView();
                    }
                    catch (Exception ex)
                    {
                        Logger.Error("手动重新加载失败", ex);
                    }
                };
                stack.Children.Add(retryBtn);

                overlay.Children.Add(stack);
                WebViewHost.Children.Add(overlay);
                _errorOverlay = overlay;
            }
            catch (Exception ex)
            {
                Logger.Error("显示错误提示失败", ex);
            }
        }

        private void InitializeTray()
        {
            _taskbarIcon = new TaskbarIcon
            {
                Icon = System.Drawing.Icon.ExtractAssociatedIcon(
                    Assembly.GetEntryAssembly()!.Location
                ),
                ToolTipText = "JiaoLong Control"
            };

            _taskbarIcon.TrayMouseDoubleClick += (_, _) => ShowMainWindow();

            var menu = new ContextMenu();

            var show = new MenuItem { Header = "显示界面" };
            show.Click += (_, _) => ShowMainWindow();

            // 风扇方案快捷切换: 每次打开托盘菜单时按当前配置重建, 避免方案增删后菜单过期
            var profileMenu = new MenuItem { Header = "风扇方案" };
            menu.Opened += (_, _) =>
            {
                try
                {
                    profileMenu.Items.Clear();
                    var fan = Bridge.Instance.Config.Fan;
                    var profiles = fan.Profiles;
                    if (profiles.Count == 0)
                    {
                        profileMenu.Items.Add(new MenuItem { Header = "（暂无方案）", IsEnabled = false });
                        return;
                    }
                    foreach (var p in profiles)
                    {
                        var name = p.Name;
                        var item = new MenuItem { Header = name, IsCheckable = true, IsChecked = name == fan.ActiveProfile };
                        item.Click += (_, _) =>
                        {
                            try
                            {
                                Bridge.Instance.SetActiveFanProfile(name);
                            }
                            catch (Exception ex)
                            {
                                Logger.Warn($"托盘切换方案失败: {ex.Message}");
                            }
                        };
                        profileMenu.Items.Add(item);
                    }
                }
                catch (Exception ex)
                {
                    Logger.Warn($"刷新托盘方案菜单失败: {ex.Message}");
                }
            };

            var openSource = new MenuItem { Header = "开源地址" };
            openSource.Click += (_, _) =>
            {
                try
                {
                    Process.Start(new ProcessStartInfo("https://github.com/YFantasyXX/JiaolongControl-F")
                    {
                        UseShellExecute = true,
                    });
                }
                catch (Exception ex)
                {
                    Logger.Warn($"打开开源地址失败: {ex.Message}");
                }
            };

            var exit = new MenuItem { Header = "退出" };
            exit.Click += (_, _) => ShutdownApp();

            // 实时读数置顶: 只读禁用项 (点击不关闭菜单也不触发动作)
            for (int i = 0; i < _trayReadoutItems.Length; i++)
            {
                int idx = i;
                _trayReadoutItems[i] = new MenuItem
                {
                    Header = TrayReadoutPlaceholders[idx],
                    IsEnabled = false,
                    IsHitTestVisible = false,
                };
                menu.Items.Add(_trayReadoutItems[i]);
            }
            menu.Items.Add(new Separator());

            menu.Items.Add(show);
            menu.Items.Add(profileMenu);
            menu.Items.Add(new Separator());
            menu.Items.Add(openSource);
            menu.Items.Add(exit);

            // 每次打开菜单刷新读数: 同步显示上次缓存, 后台读最新值回来再更新
            menu.Opened += (_, _) => _ = RefreshTrayReadoutsAsync(menu);

            _taskbarIcon.ContextMenu = menu;
        }

        /// <summary>读取托盘菜单要显示的 5 项实时读数 (失败项保持 "--" 不抛异常)</summary>
        private string[] ReadTrayReadouts()
        {
            var b = Bridge.Instance;
            string cpuTemp = "--", gpuTemp = "--", cpuPower = "--", gpuPower = "--", fanRpm = "--";

            try
            {
                var r = b.CPU.GetCPUThermometer();
                if (r.Success && r.Data != null) cpuTemp = $"{Convert.ToInt32(r.Data)}°C";
            }
            catch (Exception ex) { Logger.Warn($"托盘读取 CPU 温度失败: {ex.Message}"); }

            try
            {
                var r = b.NvidiaGpu.GetGpuTemperature();
                if (r.Success && r.Data != null) gpuTemp = $"{Convert.ToInt32(r.Data)}°C";
            }
            catch (Exception ex) { Logger.Warn($"托盘读取 GPU 温度失败: {ex.Message}"); }

            try
            {
                var r = b.CPU.GetCpuPower();
                if (r.Success && r.Data != null) cpuPower = $"{Convert.ToDouble(r.Data):F1} W";
            }
            catch (Exception ex) { Logger.Warn($"托盘读取 CPU 功耗失败: {ex.Message}"); }

            try
            {
                var r = b.NvidiaGpu.GetGpuPower();
                if (r.Success && r.Data != null) gpuPower = $"{Convert.ToDouble(r.Data):F1} W";
            }
            catch (Exception ex) { Logger.Warn($"托盘读取 GPU 功耗失败: {ex.Message}"); }

            try
            {
                var r = b.Fan.GetFanSpeed();
                if (r.Success && r.Data is FanSpeedInfo info)
                {
                    int rpm = info.CPUFanSpeed;
                    if (rpm < 0 || rpm > FanSpeedInfo.ValidMaxRpm) rpm = 0;
                    fanRpm = $"{rpm} RPM";
                }
            }
            catch (Exception ex) { Logger.Warn($"托盘读取风扇转速失败: {ex.Message}"); }

            return new[]
            {
                $"CPU 温度：{cpuTemp}",
                $"GPU 温度：{gpuTemp}",
                $"CPU 功耗：{cpuPower}",
                $"GPU 功耗：{gpuPower}",
                $"风扇转速：{fanRpm}",
            };
        }

        private void ApplyTrayReadouts(string[] values)
        {
            int n = Math.Min(_trayReadoutItems.Length, values.Length);
            for (int i = 0; i < n; i++)
            {
                if (!Equals(_trayReadoutItems[i].Header, values[i]))
                    _trayReadoutItems[i].Header = values[i];
            }
        }

        private async Task RefreshTrayReadoutsAsync(ContextMenu menu)
        {
            if (_trayRefreshing) return;
            _trayRefreshing = true;
            try
            {
                // 先显示上次读数, 避免打开瞬间停在占位符
                ApplyTrayReadouts(_trayReadoutCache);
                var fresh = await Task.Run(ReadTrayReadouts);
                _trayReadoutCache = fresh;
                if (menu.IsOpen) ApplyTrayReadouts(fresh);
            }
            catch (Exception ex)
            {
                Logger.Warn($"刷新托盘读数失败: {ex.Message}");
            }
            finally
            {
                _trayRefreshing = false;
            }
        }

        #endregion

        #region WebView 管理

        private void DestroyWebView()
        {
            if (_webViewDestroyed)
                return;

            try
            {
                var core = SafeCore(_webView);
                if (core != null)
                {
                    core.WebMessageReceived -= OnWebMessageReceived;
                    if (_processFailedHandler != null)
                        core.ProcessFailed -= _processFailedHandler;
                    _processFailedHandler = null;
                    core.Stop();
                }
                _webView?.Dispose();
            }
            catch
            {
                // 防止关闭阶段异常
            }

            WebViewHost.Children.Clear();
            _webView = null;
            _loadingOverlay = null;
            _errorOverlay = null;
            _webViewDestroyed = true;
        }

        /// <summary>判断 WebView 是否处于「已就绪」状态，即对象存在且 CoreWebView2 已初始化可用。</summary>
        private bool IsWebViewReady()
        {
            return !_webViewDestroyed && SafeCore(_webView) != null;
        }

        /// <summary>
        /// 确保 WebView 就绪：已可用则直接返回 true；否则销毁未初始化成功的旧实例并触发重建，返回 false
        /// （重建是异步的，调用方在本轮不应再假设 CoreWebView2 可用）。
        /// </summary>
        private bool EnsureWebViewReady()
        {
            if (IsWebViewReady())
                return true;
            // 初始化进行中（Loaded 后刚创建）时不再销毁重来, 等待其完成;
            // 仅当 WebView 完全不存在（从未创建/已销毁）时才创建。
            if (_webViewDestroyed)
                CreateWebView();
            return false;
        }

        private void OnWebMessageReceived(object? sender, CoreWebView2WebMessageReceivedEventArgs e)
        {
            try
            {
                string message = e.TryGetWebMessageAsString();

                if (message.StartsWith("[timing]", StringComparison.Ordinal))
                {
                    Logger.Info(message);
                    return;
                }

                if (message.StartsWith("theme-changed:", StringComparison.Ordinal))
                {
                    // 前端切换主题后同步窗口/WebView 底色
                    bool isLight = message.EndsWith(":light", StringComparison.Ordinal);
                    if (_isLight != isLight)
                    {
                        _isLight = isLight;
                        ApplyThemeColors();
                    }
                    return;
                }

                switch (message)
                {
                    case "window-minimize":
                        WindowState = WindowState.Minimized;
                        break;
                    case "window-maximize":
                        WindowState = WindowState == WindowState.Maximized
                            ? WindowState.Normal
                            : WindowState.Maximized;
                        break;
                    case "window-drag":
                        DragMove();
                        break;
                    case "window-close":
                        Close();
                        break;
                }
            }
            catch (Exception ex)
            {
                Debug.WriteLine($"处理前端窗口控制消息时发生错误: {ex.Message}");
            }
        }

        /// <summary>按当前主题刷新窗口/WebView/遮罩配色(启动与 theme-changed 时调用)</summary>
        private void ApplyThemeColors()
        {
            // 2px 拖拽外框由 WindowFrame 这层 Border 自己画, 不依赖 Window 背景 / DWM 玻璃框:
            // 必须和前端 body 主背景渐变一致 (Global.scss --color-bg-grad-top/bottom),
            // 固定深色会在浅色主题四周露一圈黑边, 固定浅色又会在深色主题露白边。
            var frameBrush = CreateWindowFrameBrush(_isLight);
            Background = frameBrush;
            WindowFrame.Background = frameBrush;
            ApplyDwmFrame();
            if (_webView != null)
            {
                _webView.DefaultBackgroundColor = DrawingColorFrom(UiTheme.Background(_isLight));
            }
            if (_loadingOverlay != null)
            {
                _loadingOverlay.Background = new SolidColorBrush(UiTheme.Background(_isLight));
            }
            if (_errorOverlay != null)
            {
                _errorOverlay.Background = new SolidColorBrush(UiTheme.Background(_isLight));
                foreach (var textBlock in FindVisualChildren<TextBlock>(_errorOverlay))
                {
                    textBlock.Foreground = new SolidColorBrush(UiTheme.OverlayText(_isLight));
                }
            }
        }

        /// <summary>
        /// 2px 拖拽外框的底色画刷: 与前端 body 主背景同向渐变。
        /// 只追主渐变不追径向光晕, 但边缘 2px 的色差已不可辨。
        /// </summary>
        private static Brush CreateWindowFrameBrush(bool isLight)
        {
            var brush = new LinearGradientBrush
            {
                StartPoint = new Point(0, 0),
                EndPoint = new Point(0, 1),
            };
            if (isLight)
            {
                brush.GradientStops.Add(new GradientStop(
                    System.Windows.Media.Color.FromRgb(0xF7, 0xF9, 0xFD), 0));
                brush.GradientStops.Add(new GradientStop(
                    System.Windows.Media.Color.FromRgb(0xE9, 0xED, 0xF5), 1));
            }
            else
            {
                brush.GradientStops.Add(new GradientStop(
                    System.Windows.Media.Color.FromRgb(0x0D, 0x10, 0x25), 0));
                brush.GradientStops.Add(new GradientStop(
                    System.Windows.Media.Color.FromRgb(0x07, 0x0B, 0x1C), 1));
            }
            brush.Freeze();
            return brush;
        }

        private static Color DrawingColorFrom(System.Windows.Media.Color color)
        {
            return Color.FromArgb(color.A, color.R, color.G, color.B);
        }

        private static IEnumerable<T> FindVisualChildren<T>(DependencyObject? root)
            where T : DependencyObject
        {
            if (root == null)
            {
                yield break;
            }
            int count = VisualTreeHelper.GetChildrenCount(root);
            for (int i = 0; i < count; i++)
            {
                var child = VisualTreeHelper.GetChild(root, i);
                if (child is T typed)
                {
                    yield return typed;
                }
                foreach (var descendant in FindVisualChildren<T>(child))
                {
                    yield return descendant;
                }
            }
        }

        private async Task SuspendWebViewAsync()
        {
            try
            {
                var core = SafeCore(_webView);
                if (core != null)
                {
                    await core.TrySuspendAsync();
                }
            }
            catch (Exception ex)
            {
                Debug.WriteLine($"Suspend WebView2 异常: {ex.Message}");
            }
        }

        private void ResumeWebView()
        {
            try
            {
                var core = SafeCore(_webView);
                if (core != null)
                {
                    core.Resume();
                    // 自启最小化场景：Suspend 时导航被挂起、必然超时并留下错误层；
                    // 恢复后主动重新导航，错误层由导航成功自动移除
                    if (_errorOverlay != null)
                    {
                        RemoveErrorOverlay();
                        _ = RetryNavigationAsync(_webView!, _webViewGeneration);
                    }
                }
            }
            catch (Exception ex)
            {
                Debug.WriteLine($"Resume WebView2 异常: {ex.Message}");
            }
        }

        #endregion

        #region 窗口控制

        private void ShowMainWindow()
        {
            // 必须先显示窗口，再处理 WebView 的恢复/重建。
            // --boot 隐藏启动时 App.OnStartup 不会 Show 本窗口；若在显示前调用 EnsureWebViewReady 触发重建，
            // 隐藏状态下 WebView2 初始化会失败并返回 false，随后 Show 出来就是白屏。
            Show();
            WindowState = WindowState.Normal;
            ShowInTaskbar = true;
            Activate();

            // 窗口已可见：CoreWebView2 可用则恢复（Suspend 后仍可用），不可用（隐藏期初始化未完成/失败）则销毁重建。
            if (IsWebViewReady())
                ResumeWebView();
            else
                EnsureWebViewReady();
        }

        private async void OnClosing(object? sender, CancelEventArgs e)
        {
            // 仅托盘菜单「退出」时允许真正关闭；其余情况（标题栏关闭按钮/前端 window-close）隐藏到托盘
            if (_allowClose)
                return;

            e.Cancel = true;
            Hide();
            await SuspendWebViewAsync();
        }

        #endregion
    }
}
