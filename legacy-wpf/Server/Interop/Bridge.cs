using System.IO;
using System.Runtime.InteropServices;
using JiaoLongControl.Server.Core.Controllers;
using JiaoLongControl.Server.Core.Models;
using JiaoLongControl.Server.Core.Services;
using JiaoLongControl.Server.Core.Utils;
using Microsoft.Web.WebView2.Core;

namespace JiaoLongControl.Server.Interop
{
    [ComVisible(true)]
    [ClassInterface(ClassInterfaceType.AutoDual)]
    public class Bridge : IDisposable
    {
        private const int SaveIntervalMs = 5000;

        private static readonly Log Logger =
            Log.For<Bridge>();

        private readonly object _configLock = new();
        private Timer? _saveTimer;
        private Timer? _cliTimer;
        private RustDaemonClient? _rust;
        private RustSnapshotEnricher? _snapshotEnricher;
        private string _lastSeenYaml = "";
        private int _fallbackActivated;

        private CoreWebView2? _webView;

        /// <summary>TS 侧约定：收到该 Message 视为 Rust 后端不可用，本次会话回退 C# 控制器</summary>
        public const string RustDownMarker =
            "{\"id\":0,\"Success\":false,\"Message\":\"__JLC_RUST_DOWN__\",\"Data\":null}";

        /// <summary>Rust daemon 当前是否可用（决定后台服务归属与 RPC 路由）</summary>
        public bool RustActive => _rust?.Available == true;

        public Bridge()
        {
            Config = ConfigSerializer.Load();
            _lastSeenYaml = ConfigSerializer.ReadFileContent() ?? "";
            // 极限性能路径：启动 Rust 常驻后端并接管热路径（失败时静默回退 C# 控制器）
            _rust = RustDaemonClient.TryStart(ConfigSerializer.ConfigPath);
            if (RustActive)
                _snapshotEnricher = new RustSnapshotEnricher();
            // 1s 巡检：外部（Rust）写盘后及时重载配置并通知前端
            _saveTimer = new Timer(
                _ => FlushIfDirty(),
                null,
                1000,
                1000);
            if (!RustActive)
                _cliTimer = new Timer(_ => ProcessCliCommand(), null, 800, 800);
            PowerLink = new PowerLinkService();
            TelemetryService = new TelemetryService();
            TempAlertService = new TempAlertService();
            if (RustActive)
            {
                // 防止与 Rust 后台循环重复写硬件/重复采样：电源联动、遥测、温度预警、电池守护与 THRM 全部由 Rust 接管
                PowerLink.SetEnabled(false);
                TelemetryService.SetEnabled(false);
                TempAlertService.Dispose();
                TempAlertService = null;
                Battery.SetEnabled(false);
            }
        }

        public static Bridge Instance { get; } = new();
        internal JiaoLongConfig Config { get; private set; } = null!;

        public CpuController CPU { get; } = new();
        public FanController Fan { get; } = new();
        public GpuController GPU { get; } = new();
        public LogoLightController LogoLight { get; } = new();
        public KeyboardController Keyboard { get; } = new();
        public PerformanceModeController PerformanceMode { get; } = new();
        public ConfigController ConfigCtrl { get; } = new();
        public AutoStartController AutoStart { get; } = new();
        public AutoFanControl AutoFan { get; } = new();
        public KeyboardGradientController KeyboardGradient { get; } = new();
        public PowerController Power { get; } = new();
        public NvidiaGpuController NvidiaGpu { get; } = new();
        public RyzenSmuController RyzenSmu { get; } = new();
        public SystemInfoController SystemInfo { get; } = new();
        public OsdController Osd { get; } = new();
        public ThrmLinkController ThrmLink { get; } = new();
        public UpdateController Update { get; } = new();
        public StatusController Status { get; } = new();
        public MaintenanceController Maintenance { get; } = new();
        public BatteryController Battery { get; } = new();
        public SceneController Scene { get; } = new();
        public SensorController Sensor { get; } = new();
        public TelemetryController Telemetry { get; } = new();
        public TempAlertController TempAlert { get; } = new();
        internal PowerLinkService? PowerLink { get; private set; }
        internal TelemetryService? TelemetryService { get; private set; }
        internal TempAlertService? TempAlertService { get; private set; }

        public void Dispose()
        {
            _saveTimer?.Dispose();
            _saveTimer = null;
            _cliTimer?.Dispose();
            _cliTimer = null;
            PowerLink?.Dispose();
            TelemetryService?.Dispose();
            TempAlertService?.Dispose();
            FlushIfDirty();
            Battery.Dispose();
            Fan.Dispose();
            AutoFan.Dispose();
            ThrmLink.Dispose();
            KeyboardGradient.Dispose();
            RyzenSmu.Dispose();
            NvidiaGpu.Dispose();
            Osd.Dispose();
            _snapshotEnricher?.Dispose();
            _snapshotEnricher = null;
            _rust?.Dispose();
            _rust = null;
        }

        /// <summary>退出前：Rust 接管时先停自动风扇并交还 EC 控制（对齐原 Fan.RemoveFanSpeed 清理语义）</summary>
        public void PrepareShutdown()
        {
            if (!RustActive) return;
            try
            {
                _rust?.Request("AutoFan.Stop", "{}");
                _rust?.Request("Fan.RemoveFanSpeed", "{}");
            }
            catch (Exception ex)
            {
                Logger.Warn($"Rust 退出清理失败: {ex.Message}");
            }
        }

        /// <summary>
        /// 通用 RPC 入口（前端 bridge.ts 经 WebView2 hostObjects 调用）：
        /// 直接返回 Rust daemon 的原始响应 JSON 行；传输失败返回 <see cref="RustDownMarker"/> 让前端回退。
        /// </summary>
        public string RpcInvoke(string method, string paramsJson)
        {
            var rust = _rust;
            if (rust == null || !rust.Available)
            {
                EnterFallbackMode();
                return RustDownMarker;
            }
            string? line = rust.Request(method ?? "", string.IsNullOrWhiteSpace(paramsJson) ? "{}" : paramsJson);
            if (line == null)
            {
                EnterFallbackMode();
                return RustDownMarker;
            }
            // 后台服务已切回 C# 时不再把请求送进半失效的 daemon；TS 也会缓存离线状态
            if (!rust.Available)
            {
                EnterFallbackMode();
                return RustDownMarker;
            }
            if (_snapshotEnricher != null)
            {
                if (method == "Sensor.GetSnapshot")
                    line = _snapshotEnricher.Merge(line);
                else if (method == "Status.GetStatus")
                    line = _snapshotEnricher.MergeStatus(line);
            }
            return line;
        }

        /// <summary>Rust 连接中断：恢复 C# 后台服务与 CLI 轮询，保证功能不中断</summary>
        private void EnterFallbackMode()
        {
            if (Interlocked.Exchange(ref _fallbackActivated, 1) != 0) return;
            try
            {
                _snapshotEnricher?.Dispose();
                _snapshotEnricher = null;
                PowerLink?.SetEnabled(true);
                if (_cliTimer == null)
                    _cliTimer = new Timer(_ => ProcessCliCommand(), null, 800, 800);
                Logger.Warn("Rust 后端不可用，已切换回 C# 控制器");
            }
            catch (Exception ex)
            {
                Logger.Warn($"切换回 C# 控制器失败: {ex.Message}");
            }
        }

        public void ApplyConfig(JiaoLongConfig config)
        {
            lock (_configLock)
            {
                Config = config;
                ConfigSerializer.Save(Config);
            }
            _lastSeenYaml = ConfigSerializer.ReadFileContent() ?? "";
            // 让 Rust 后端立即重载配置，避免 SetConfig 后马上切场景用到旧配置
            _rust?.Request("Config.Reload", "{}");

            // 前端持有的是配置快照, 可能落后于运行时状态 (如后端刚自动开启联动)。
            // 写回后让 THRM 控制器把自己的期望状态重新落进配置节, 避免被旧快照覆盖。
            ThrmLink.OnConfigApplied();
            NotifyConfigChanged();
        }

        private void NotifyConfigChanged()
        {
            try
            {
                _webView?.PostWebMessageAsJson("{\"type\":\"config-changed\"}");
            }
            catch (Exception ex)
            {
                Logger.Warn($"config-changed 通知失败: {ex.Message}");
            }
        }

        internal void FlushIfDirty()
        {
            try
            {
                // Rust 更新器下载/启动完成：宿主让出单实例 Mutex，安装包接管文件替换
                var pendingUpdate = Path.Combine(AppContext.BaseDirectory, "update-pending");
                if (File.Exists(pendingUpdate))
                {
                    try { File.Delete(pendingUpdate); } catch { }
                    System.Windows.Application.Current?.Dispatcher.BeginInvoke(() =>
                        System.Windows.Application.Current?.Shutdown());
                    return;
                }

                // Rust OSD 预览/音量信号：由宿主 WPF OSD 浮层展示
                var osdCmdFile = Path.Combine(ConfigSerializer.ConfigDir, "osd-command.json");
                if (File.Exists(osdCmdFile))
                {
                    try
                    {
                        var json = File.ReadAllText(osdCmdFile);
                        File.Delete(osdCmdFile);
                        var node = System.Text.Json.Nodes.JsonNode.Parse(json);
                        var kind = node?["kind"]?.GetValue<string>() ?? "";
                        var val = node?["value"]?.GetValue<int>() ?? 0;
                        if (!string.IsNullOrEmpty(kind))
                        {
                            System.Windows.Application.Current?.Dispatcher.BeginInvoke(() =>
                            {
                                try { Osd.ShowTest(kind, val); }
                                catch (Exception ex) { Logger.Warn($"OSD 信号展示失败: {ex.Message}"); }
                            });
                        }
                    }
                    catch (Exception ex)
                    {
                        Logger.Warn($"处理 OSD 信号失败: {ex.Message}");
                    }
                }

                // Rust 温度预警 OSD 信号：由宿主 WPF OSD 浮层展示
                var alertFile = Path.Combine(ConfigSerializer.ConfigDir, "temp-alert-osd.json");
                if (File.Exists(alertFile))
                {
                    try
                    {
                        var json = File.ReadAllText(alertFile);
                        File.Delete(alertFile);
                        var node = System.Text.Json.Nodes.JsonNode.Parse(json);
                        var title = node?["title"]?.GetValue<string>() ?? "温度过高";
                        var subtitle = node?["subtitle"]?.GetValue<string>() ?? "";
                        System.Windows.Application.Current?.Dispatcher.BeginInvoke(() => Osd.ShowTempAlert(title, subtitle));
                    }
                    catch (Exception ex)
                    {
                        Logger.Warn($"处理温度预警 OSD 信号失败: {ex.Message}");
                    }
                }

                var diskYaml = ConfigSerializer.ReadFileContent();

                // 磁盘被外部写入（Rust 后端切场景/电源联动/CLI/自适应学习）：重载而不是用旧内存覆盖
                if (diskYaml != null &&
                    !string.Equals(diskYaml, _lastSeenYaml, StringComparison.Ordinal))
                {
                    var fresh = ConfigSerializer.Load();
                    lock (_configLock)
                    {
                        Config = fresh;
                        // Rust(serde_yaml) 落盘不带注释/锚点：用 C# 序列化回写恢复规范格式与注释
                        ConfigSerializer.Save(Config);
                    }
                    _lastSeenYaml = ConfigSerializer.ReadFileContent() ?? "";
                    ThrmLink.OnConfigApplied();
                    NotifyConfigChanged();
                    return;
                }

                string memoryYaml;
                lock (_configLock)
                {
                    memoryYaml = ConfigSerializer.Serialize(Config);
                }

                if (diskYaml != memoryYaml)
                {
                    lock (_configLock)
                    {
                        ConfigSerializer.Save(Config);
                    }
                    _lastSeenYaml = ConfigSerializer.ReadFileContent() ?? memoryYaml;
                    _rust?.Request("Config.Reload", "{}");
                }
            }
            catch (Exception ex)
            {
                Logger.Warn($"配置差异落盘失败: {ex.Message}");
            }
        }

        /// <summary>立即把内存配置落盘并通知前端刷新 (场景/电源联动/CLI 使用)。</summary>
        public void SaveNow()
        {
            try
            {
                lock (_configLock)
                {
                    ConfigSerializer.Save(Config);
                }
                _lastSeenYaml = ConfigSerializer.ReadFileContent() ?? "";
                _rust?.Request("Config.Reload", "{}");
            }
            catch (Exception ex)
            {
                Logger.Warn($"保存配置失败: {ex.Message}");
                return;
            }
            PostWebMessage("{\"type\":\"config-changed\"}");
        }

        private static string CliCommandPath =>
            Path.Combine(ConfigSerializer.ConfigDir, "cli-command.txt");

        /// <summary>轮询命令行投递文件 (由新进程写入 --scene/--cpu/--fan/--power 触发)。</summary>
        private void ProcessCliCommand()
        {
            try
            {
                if (!File.Exists(CliCommandPath)) return;
                string raw = File.ReadAllText(CliCommandPath).Trim();
                File.Delete(CliCommandPath);
                if (string.IsNullOrEmpty(raw)) return;
                var res = ExecuteCliCommand(raw);
                Logger.Info($"CLI 命令 {raw} -> {(res.Success ? "成功" : "失败")}: {res.Message}");
            }
            catch (Exception ex)
            {
                Logger.Warn($"处理 CLI 命令失败: {ex.Message}");
            }
        }

        /// <summary>格式: scene:游戏 / cpu:高性能模式(或Id) / fan:默认 / power:ac|battery</summary>
        public CommandResult ExecuteCliCommand(string raw)
        {
            int idx = raw.IndexOf(':');
            if (idx <= 0)
                return new CommandResult(false, "命令格式应为 动作:参数");
            string verb = raw[..idx].Trim().ToLowerInvariant();
            string arg = raw[(idx + 1)..].Trim();
            if (string.IsNullOrWhiteSpace(arg))
                return new CommandResult(false, "缺少参数");
            switch (verb)
            {
                case "scene":
                    return ProfileApplier.ApplySceneByName(arg);
                case "cpu":
                {
                    var name = ProfileApplier.ApplyCpu(Config, arg);
                    if (name == null) return new CommandResult(false, $"找不到 CPU 档位「{arg}」");
                    Config.Scenes.ActiveScene = "";
                    SaveNow();
                    return new CommandResult(true, $"已切换 CPU 档位「{name}」");
                }
                case "fan":
                {
                    var name = ProfileApplier.ApplyFan(Config, arg);
                    if (name == null) return new CommandResult(false, $"找不到风扇方案「{arg}」");
                    Config.Scenes.ActiveScene = "";
                    SaveNow();
                    return new CommandResult(true, AutoFan.RuntimeRunning
                        ? $"已切换风扇方案「{name}」"
                        : $"已切换风扇方案「{name}」（自动风扇未运行，暂未生效）");
                }
                case "power":
                {
                    bool onAc = arg.Equals("ac", StringComparison.OrdinalIgnoreCase) ||
                                arg.Equals("on", StringComparison.OrdinalIgnoreCase) ||
                                arg == "1";
                    return ProfileApplier.ApplyPowerLinkState(onAc);
                }
                default:
                    return new CommandResult(false, $"未知命令: {verb}");
            }
        }

        /// <summary>从磁盘重新读取配置 (恢复备份后刷新运行时)</summary>
        public void ReloadConfigFromDisk()
        {
            JiaoLongConfig fresh;
            try
            {
                fresh = ConfigSerializer.Load();
            }
            catch (Exception ex)
            {
                Logger.Warn($"重新加载配置失败: {ex.Message}");
                return;
            }
            lock (_configLock)
            {
                Config = fresh;
            }
            _lastSeenYaml = ConfigSerializer.ReadFileContent() ?? "";
            _rust?.Request("Config.Reload", "{}");
            ThrmLink.OnConfigApplied();
            NotifyConfigChanged();
        }

        /// <summary>若磁盘配置被 Rust 后端更新，立即重载到 C# 侧（供 Config.GetConfig 等读路径前置调用）</summary>
        internal void SyncConfigFromDiskIfChanged()
        {
            try
            {
                var disk = ConfigSerializer.ReadFileContent();
                if (disk == null || string.Equals(disk, _lastSeenYaml, StringComparison.Ordinal))
                    return;
                var fresh = ConfigSerializer.Load();
                lock (_configLock)
                {
                    Config = fresh;
                    ConfigSerializer.Save(Config);
                }
                _lastSeenYaml = ConfigSerializer.ReadFileContent() ?? "";
                ThrmLink.OnConfigApplied();
            }
            catch (Exception ex)
            {
                Logger.Warn($"配置前置同步失败: {ex.Message}");
            }
        }

        /// <summary>托盘菜单切换风扇方案: 更新激活方案并立即落盘、通知前端刷新</summary>
        public void SetActiveFanProfile(string name)
        {
            if (string.IsNullOrWhiteSpace(name)) return;
            lock (_configLock)
            {
                var fan = Config.Fan;
                if (!fan.Profiles.Any(p => p.Name == name)) return;
                fan.ActiveProfile = name;
            }
            FlushIfDirty();
            try
            {
                _webView?.PostWebMessageAsJson("{\"type\":\"config-changed\"}");
            }
            catch (Exception ex)
            {
                Logger.Warn($"config-changed 通知失败: {ex.Message}");
            }
        }

        public void InitWebView(CoreWebView2 webView)
        {
            _webView = webView;
        }

        /// <summary>需在 UI 线程调用; WebView 未就绪时忽略。</summary>
        public void PostWebMessage(string json)
        {
            try
            {
                _webView?.PostWebMessageAsJson(json);
            }
            catch (Exception ex)
            {
                Logger.Warn($"web message 发送失败: {ex.Message}");
            }
        }
    }
}
