using JiaoLongControl.Server.Core.Utils;
using JiaoLongControl.Server.Interop;

namespace JiaoLongControl.Server.Core.Services;

/// <summary>
/// 电源状态联动后台服务: 每 5 秒检测 AC/电池变化, 按 PowerLink 配置自动切换 CPU 档位、GPU 上限、风扇方案。
/// 首次运行或刚开启联动时也会按当前电源状态应用一次。
/// </summary>
public sealed class PowerLinkService : IDisposable
{
    private static readonly Log Logger = Log.For<PowerLinkService>();
    private readonly Timer _timer;
    private bool? _lastOnAc;
    private bool _lastEnabled;
    private string _lastSignature = "";
    private int _busy;
    private bool _disposed;
    /// <summary>Rust 后端接管时停用 C# 联动循环，避免双写硬件</summary>
    private volatile bool _enabled = true;

    public void SetEnabled(bool enabled)
    {
        _enabled = enabled;
        if (!enabled)
        {
            _lastOnAc = null;
            _lastEnabled = false;
            _lastSignature = "";
        }
    }

    public PowerLinkService()
    {
        _timer = new Timer(_ => Tick(), null, 6000, 5000);
    }

    private static string Signature(JiaoLongControl.Server.Core.Models.PowerLinkSection link) =>
        string.Join("|",
            link.AcCpuProfileId, link.AcGpuClockMax, link.AcMemoryClockMax, link.AcFanProfile,
            link.BatteryCpuProfileId, link.BatteryGpuClockMax, link.BatteryMemoryClockMax, link.BatteryFanProfile);

    private void Tick()
    {
        if (_disposed || !_enabled) return;
        if (Interlocked.Exchange(ref _busy, 1) != 0) return;
        try
        {
            var bridge = Bridge.Instance;
            var link = bridge.Config.PowerLink;
            if (!link.Enabled)
            {
                _lastOnAc = null;
                _lastEnabled = false;
                _lastSignature = "";
                return;
            }
            bool? onAc = PowerState.IsOnAc();
            if (onAc == null) return;
            string signature = Signature(link);
            if (_lastEnabled && _lastOnAc == onAc && _lastSignature == signature) return;
            _lastEnabled = true;
            _lastOnAc = onAc;
            _lastSignature = signature;
            var res = ProfileApplier.ApplyPowerLinkState(onAc.Value);
            Logger.Info($"电源状态联动: {(onAc.Value ? "AC" : "电池")} -> {res.Message}");
        }
        catch (Exception ex)
        {
            Logger.Warn($"电源状态联动失败: {ex.Message}");
        }
        finally
        {
            Interlocked.Exchange(ref _busy, 0);
        }
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _timer.Dispose();
    }
}
