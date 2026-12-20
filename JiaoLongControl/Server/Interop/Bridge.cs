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

        private CoreWebView2? _webView;

        public Bridge()
        {
            Config = ConfigSerializer.Load();
            _saveTimer = new Timer(
                _ => FlushIfDirty(),
                null,
                SaveIntervalMs,
                SaveIntervalMs);
            _cliTimer = new Timer(_ => ProcessCliCommand(), null, 800, 800);
            PowerLink = new PowerLinkService();
            TelemetryService = new TelemetryService();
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
        internal PowerLinkService? PowerLink { get; private set; }
        internal TelemetryService? TelemetryService { get; private set; }

        public void Dispose()
        {
            _saveTimer?.Dispose();
            _saveTimer = null;
            _cliTimer?.Dispose();
            _cliTimer = null;
            PowerLink?.Dispose();
            TelemetryService?.Dispose();
            FlushIfDirty();
            Battery.Dispose();
            Fan.Dispose();
            AutoFan.Dispose();
            ThrmLink.Dispose();
            KeyboardGradient.Dispose();
            RyzenSmu.Dispose();
            NvidiaGpu.Dispose();
            Osd.Dispose();
        }

        public void ApplyConfig(JiaoLongConfig config)
        {
            lock (_configLock)
            {
                Config = config;
            }

            // 前端持有的是配置快照, 可能落后于运行时状态 (如后端刚自动开启联动)。
            // 写回后让 THRM 控制器把自己的期望状态重新落进配置节, 避免被旧快照覆盖。
            ThrmLink.OnConfigApplied();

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
                string memoryYaml;
                lock (_configLock)
                {
                    memoryYaml = ConfigSerializer.Serialize(Config);
                }

                var diskYaml = ConfigSerializer.ReadFileContent();
                if (diskYaml != memoryYaml)
                {
                    lock (_configLock)
                    {
                        ConfigSerializer.Save(Config);
                    }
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
            ThrmLink.OnConfigApplied();
            try
            {
                _webView?.PostWebMessageAsJson("{\"type\":\"config-changed\"}");
            }
            catch (Exception ex)
            {
                Logger.Warn($"config-changed 通知失败: {ex.Message}");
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
