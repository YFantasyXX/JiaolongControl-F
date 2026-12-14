using System.Diagnostics;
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
            const string appName = "JiaoLongControl_Main_Instance";
            bool createdNew;
            _mutex = new Mutex(true, appName, out createdNew);
            if (!createdNew)
            {
                // 已有实例: 不再弹"程序已在运行中"打断用户, 直接把那个窗口拽到前台。
                // 旧实例在托盘时窗口句柄可能为空, 用 EnumWindows 按进程 ID 反查。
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

            var mainWindow = new MainWindow();
            bool startInTray = Environment.GetCommandLineArgs()
                .Any(arg => arg.Equals("--boot", StringComparison.OrdinalIgnoreCase)) &&
                Bridge.Instance.Config.App.BootMinimized;

            if (!startInTray)
            {
                mainWindow.Show();
            }
        }

        protected override void OnExit(ExitEventArgs e)
        {
            Cleanup();
            LogSetup.Shutdown();
            base.OnExit(e);
        }

        /// <summary>把已在运行的实例窗口恢复到前台(含托盘隐藏的情况)。失败时静默, 不打断用户。</summary>
        private static void ActivateExistingInstance()
        {
            try
            {
                int selfPid = Environment.ProcessId;
                foreach (var p in Process.GetProcessesByName("JiaoLongControl"))
                {
                    if (p.Id == selfPid) continue;
                    IntPtr hwnd = p.MainWindowHandle;
                    if (hwnd == IntPtr.Zero) hwnd = FindMainWindow(p.Id);
                    if (hwnd == IntPtr.Zero) continue;
                    ShowWindow(hwnd, SwRestore);
                    ShowWindow(hwnd, SwShow);
                    SetForegroundWindow(hwnd);
                    return;
                }
            }
            catch
            {
                // 唤醒失败无所谓: 新进程安静退出即可, 不要再弹对话框
            }
        }

        private const int SwShow = 5;
        private const int SwRestore = 9;

        [System.Runtime.InteropServices.DllImport("user32.dll")]
        private static extern bool SetForegroundWindow(IntPtr hWnd);

        [System.Runtime.InteropServices.DllImport("user32.dll")]
        private static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);

        private delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

        [System.Runtime.InteropServices.DllImport("user32.dll")]
        private static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);

        [System.Runtime.InteropServices.DllImport("user32.dll")]
        private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);

        [System.Runtime.InteropServices.DllImport("user32.dll")]
        private static extern bool IsWindowVisible(IntPtr hWnd);

        /// <summary>按进程 ID 找它的顶层窗口。优先可见窗口; 全部隐藏(托盘)时退回第一个窗口。</summary>
        private static IntPtr FindMainWindow(int pid)
        {
            IntPtr first = IntPtr.Zero;
            IntPtr visible = IntPtr.Zero;
            EnumWindows((hWnd, _) =>
            {
                GetWindowThreadProcessId(hWnd, out uint winPid);
                if (winPid != (uint)pid) return true;
                if (first == IntPtr.Zero) first = hWnd;
                if (IsWindowVisible(hWnd))
                {
                    visible = hWnd;
                    return false;
                }
                return true;
            }, IntPtr.Zero);
            return visible != IntPtr.Zero ? visible : first;
        }

        private void PreWarmHardwareMonitor()
        {
            _ = Task.Run(() =>
            {
                try
                {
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