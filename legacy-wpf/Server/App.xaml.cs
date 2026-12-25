using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Windows;
using JiaoLongControl.Server.Core.Services;
using JiaoLongControl.Server.Core.Utils;
using JiaoLongControl.Server.Interop;

namespace JiaoLongControl.Server
{
    public partial class App : Application
    {
        private static Mutex? _mutex;
        private static int _cleaned;
        private readonly Log Logger = Log.For<App>();

        protected override void OnStartup(StartupEventArgs e)
        {
            LogSetup.Initialize();
            bool cliInvocation = WriteCliCommand(e.Args);
            const string appName = "JiaoLongControl_Main_Instance";
            bool createdNew;
            _mutex = new Mutex(true, appName, out createdNew);
            if (!createdNew)
            {
                // 已有实例: 不再弹"程序已在运行中"打断用户, 直接把那个窗口拽到前台。
                // 命令行切换 (--scene/--cpu/--fan/--power) 只投递命令, 不要把用户窗口弹出来。
                // 旧实例在托盘时窗口句柄可能为空, 用 EnumWindows 按进程 ID 反查。
                if (!cliInvocation)
                    ActivateExistingInstance();
                Current.Shutdown();
                return;
            }

            var version = "0.0.0";
            foreach (var attr in Assembly.GetExecutingAssembly()
                         .GetCustomAttributes<AssemblyMetadataAttribute>())
            {
                if (attr.Key == "AppVersion")
                {
                    version = attr.Value ?? "0.0.0";
                    break;
                }
            }

            ConfigSerializer.Initialize(version);

            PreWarmHardwareMonitor();

            // 全局异常兜底：任何未处理异常都记录日志，避免闪退后无迹可查
            AppDomain.CurrentDomain.UnhandledException += (_, args) =>
            {
                Logger.Fatal("AppDomain 未处理异常（应用即将终止）: " +
                             (args.ExceptionObject as Exception), args.ExceptionObject as Exception);
                Cleanup();
            };

            // UI 线程（Dispatcher）未处理异常：记录日志并阻止闪退
            DispatcherUnhandledException += (_, e) =>
            {
                Logger.Error("UI 线程未处理异常: " + e.Exception, e.Exception);
                e.Handled = true;
            };

            TaskScheduler.UnobservedTaskException += (_, e) =>
            {
                Logger.Error("未观察到的 Task 异常: " + e.Exception, e.Exception);
                e.SetObserved();
            };

            AppDomain.CurrentDomain.ProcessExit += (_, __) => Cleanup();

            base.OnStartup(e);

            Task.Run(async () =>
            {
                var updater = new InnoUpdater(version);
                await updater.CheckForUpdatesAsync();
            });

            // THRM: 启动时探测本机是否有 THRM Core, 有则自动开启双向联动
            Task.Run(() =>
            {
                try
                {
                    // Rust 后端接管时由 daemon 启动时完成状态同步与自动开启，C# 控制器不再起循环
                    if (Bridge.Instance.RustActive) return;
                    Bridge.Instance.ThrmLink.ApplyStartupState();
                    Bridge.Instance.ThrmLink.AutoEnableIfPresent();
                }
                catch (Exception ex)
                {
                    Logger.Warn("THRM 自动开启检查失败: " + ex.Message);
                }
            });

            var mainWindow = new MainWindow();
            bool startInTray = Environment.GetCommandLineArgs()
                .Any(arg => arg.Equals("--boot", StringComparison.OrdinalIgnoreCase)) &&
                Bridge.Instance.Config.App.BootMinimized;

            if (!startInTray)
            {
                mainWindow.Show();
            }
        }

        /// <summary>
        /// 命令行切换: --scene 游戏 / --cpu 档位 / --fan 方案 / --power ac|battery。
        /// 写入命令文件由已运行实例轮询执行; 若本进程就是首个实例, 启动后由 Bridge 自动消费。
        /// </summary>
        private static bool WriteCliCommand(string[] args)
        {
            try
            {
                string? verb = null, value = null;
                for (int i = 0; i < args.Length; i++)
                {
                    string a = args[i].ToLowerInvariant();
                    if ((a == "--scene" || a == "--cpu" || a == "--fan" || a == "--power") && i + 1 < args.Length)
                    {
                        verb = a[2..];
                        value = args[i + 1];
                        break;
                    }
                }
                if (verb == null || string.IsNullOrWhiteSpace(value)) return false;
                Directory.CreateDirectory(ConfigSerializer.ConfigDir);
                File.WriteAllText(Path.Combine(ConfigSerializer.ConfigDir, "cli-command.txt"), $"{verb}:{value}");
                return true;
            }
            catch
            {
                // CLI 投递失败不影响正常启动
                return false;
            }
        }

        protected override void OnExit(ExitEventArgs e)
        {
            Cleanup();
            LogSetup.Shutdown();
            base.OnExit(e);
        }

        /// <summary>
        /// 把已在运行的实例窗口拉到前台。
        ///
        /// 只处理「本来就可见」的主窗口, 绝不 ShowWindow 硬拽隐藏窗口:
        /// WPF + 托盘图标会创建若干 0 尺寸/极小的辅助窗口 (NotifyIcon 的消息窗口、
        /// WebView2 的宿主窗口等), 一旦被 ShowWindow(SW_SHOW) 显示出来,
        /// 屏幕上就会出现一个既不能关也不响应的小白条, 还会抢走焦点让主界面点不动。
        /// 找不到合适窗口就直接静默退出, 宁可没有反馈也不要在别人屏幕上乱画东西。
        /// </summary>
        private static void ActivateExistingInstance()
        {
            try
            {
                int selfPid = Environment.ProcessId;
                foreach (var p in Process.GetProcessesByName("JiaoLongControl"))
                {
                    if (p.Id == selfPid) continue;

                    IntPtr hwnd = p.MainWindowHandle;
                    if (hwnd == IntPtr.Zero) continue;      // 主窗口隐藏到托盘: 不去猜句柄
                    if (!IsWindowVisible(hwnd)) continue;   // 隐藏窗口不硬显示
                    if (!IsRealWindow(hwnd)) continue;      // 尺寸异常的辅助窗口一律跳过

                    if (IsIconic(hwnd)) ShowWindow(hwnd, SwRestore);
                    SetForegroundWindow(hwnd);
                    return;
                }
            }
            catch
            {
                // 唤醒失败无所谓: 新进程安静退出即可, 不要再弹对话框
            }
        }

        /// <summary>窗口要有正常尺寸才算主窗口, 过滤掉 0×0 / 几十像素的辅助窗口</summary>
        private static bool IsRealWindow(IntPtr hWnd)
        {
            if (!GetWindowRect(hWnd, out Rect rect)) return false;
            return rect.Right - rect.Left >= 400 && rect.Bottom - rect.Top >= 300;
        }

        [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential)]
        private struct Rect
        {
            public int Left, Top, Right, Bottom;
        }

        private const int SwRestore = 9;

        [System.Runtime.InteropServices.DllImport("user32.dll")]
        private static extern bool SetForegroundWindow(IntPtr hWnd);

        [System.Runtime.InteropServices.DllImport("user32.dll")]
        private static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);

        [System.Runtime.InteropServices.DllImport("user32.dll")]
        private static extern bool IsWindowVisible(IntPtr hWnd);

        [System.Runtime.InteropServices.DllImport("user32.dll")]
        private static extern bool IsIconic(IntPtr hWnd);

        [System.Runtime.InteropServices.DllImport("user32.dll")]
        private static extern bool GetWindowRect(IntPtr hWnd, out Rect lpRect);

        private void PreWarmHardwareMonitor()
        {
            _ = Task.Run(async () =>
            {
                try
                {
                    // 延迟预热: 把 LHM 首次采集 (约 5s, CPU/IO 密集) 让到界面/WebView2 启动之后,
                    // 避免与冷启动争抢资源拖慢窗口显示
                    await Task.Delay(5000);
                    var sw = Stopwatch.StartNew();
                    HardwareMonitorService.ReadCpu();
                    Logger.Info($"LHM prewarm: {sw.ElapsedMilliseconds}ms");
                }
                catch
                {
                }
            });
        }

        private void Cleanup()
        {
            if (Interlocked.Exchange(ref _cleaned, 1) != 0)
                return;
            try
            {
                if (Bridge.Instance.RustActive)
                    Bridge.Instance.PrepareShutdown();
                else
                    Bridge.Instance.Fan.RemoveFanSpeed();
                Bridge.Instance.Dispose();
            }
            catch (Exception ex)
            {
                Logger.Error("Cleanup failed: " + ex.Message, ex);
            }
        }
    }
}