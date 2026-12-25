using System.IO;
using System.Management;
using System.Runtime.InteropServices;
using System.Text.Json;
using JiaoLongControl.Server.Core.Models;
using JiaoLongControl.Server.Core.Services;
using JiaoLongControl.Server.Core.Utils;
using JiaoLongControl.Server.Interop;

namespace JiaoLongControl.Server.Core.Controllers;

/// <summary>
/// 电池充电阈值 (宝龙达 BM5235 / MRID6 EC mailbox 协议)。
///
/// 流程移植自 Zcodeoooo/JiaoLong16Pro-Battery-threshold:
///   - 读状态: 0x92 KBC 事务读 EC RAM (0x847C 电量, 0x8460 标志, 0x83C0 模式, 0x83A0~0x83A2 阈值等)
///   - 启用阈值: 0x8153=上限, 0x8154=下限, 0x8151=0x0D, 0x8150=0x10 触发, 回读 0x8152==0x55 与阈值确认
///   - 恢复默认: 0x8151=0x0F, 0x8150=0x10
///
/// 风险防护:
///   - 默认禁止写入 (配置 Battery.AllowWrite 默认 false); 未打开时 Enable 直接拒绝
///   - 参数校验 0 &lt; 下限 &lt; 上限 ≤ 100; 电量 ≥ 上限时默认拒绝写入 (除非显式允许高电量写入)
///   - 每步提交前检查 mailbox 空闲 (0x8150==0) 与模式一致 (0x83C0==期望值), 不提交"盲命令"
///   - 提交后强制回读校验 (0x8152==0x55, 模式, native 高低阈值), 不一致则锁定通道
///   - 任意通讯失败后通道 poison, 拒绝后续一切 I/O, 只能人工 ResetChannel 复位
///   - 同一时间只允许一个 EC 操作 (非阻塞互斥)
///   - 0x83C1 bit4 关机标志仅只读展示, 不提供写入
/// </summary>
[ComVisible(true)]
[ClassInterface(ClassInterfaceType.AutoDual)]
public class BatteryController : IDisposable
{
    private static readonly Log Logger = Log.For<BatteryController>();
    private readonly object _opLock = new();
    private readonly object _guardGate = new();
    private readonly Timer _guardTimer;
    private readonly Timer _powerTimer;
    private readonly Timer _historyTimer;
    private readonly object _historyGate = new();
    private readonly List<BatteryHistoryPoint> _batteryHistory = new();
    private bool _historyLoaded;
    private const int BatteryHistoryCapacity = 2000;
    private static readonly JsonSerializerOptions HistoryJson = new() { WriteIndented = false };
    private string _guardLastMessage = "";
    private string _guardLastUtc = "";
    private bool _disposed;

    // 「充满一次」: 临时取消阈值充到 100%, 后台每 20s 检查并在条件满足时恢复原阈值
    private volatile bool _fullChargeOnceActive;
    public bool FullChargeOnceActive => _fullChargeOnceActive;
    private int _fullChargeOnceLow;
    private int _fullChargeOnceHigh;

    // 过充看门狗: 原生阈值模式已生效但电量高于上限仍在充电的连续确认次数 (仅在 _opLock 内访问)
    private int _overHighStreak;
    // 当前暂停是否由过充看门狗自动触发 (用于界面给出原因)
    private bool _autoPausedForOverHigh;

    // 充电功率/电流曲线采样 (仅 WMI, 不访问 EC)
    private const int PowerSampleIntervalMs = 3000;
    private const int PowerHistoryCapacity = 200; // 600s / 3s
    private readonly object _powerGate = new();
    private readonly Queue<PowerSample> _powerSamples = new();
    private bool _powerWarned;

    // 阈值守护: 启动 15s 后首查, 之后每 20s 一次 (只在 GuardEnabled && AllowWrite 为真时访问 EC)
    public BatteryController()
    {
        _guardTimer = new Timer(_ => Tick(), null, 15000, 20000);
        _powerTimer = new Timer(_ => SamplePower(), null, 2000, PowerSampleIntervalMs);
        _historyTimer = new Timer(_ => RecordBatteryHistory(), null, 20000, 60000);
    }

    /// <summary>Rust 后端接管电池阈值/功率采样/守护时停用 C# 定时器，避免重复访问 EC。</summary>
    public void SetEnabled(bool enabled)
    {
        try
        {
            if (enabled)
            {
                _guardTimer.Change(15000, 20000);
                _powerTimer.Change(2000, PowerSampleIntervalMs);
                _historyTimer.Change(20000, 60000);
            }
            else
            {
                _guardTimer.Change(Timeout.Infinite, Timeout.Infinite);
                _powerTimer.Change(Timeout.Infinite, Timeout.Infinite);
                _historyTimer.Change(Timeout.Infinite, Timeout.Infinite);
            }
        }
        catch { /* 已释放忽略 */ }
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _guardTimer.Dispose();
        _powerTimer.Dispose();
        _historyTimer.Dispose();
    }

    private void SetGuardState(string message)
    {
        lock (_guardGate)
        {
            _guardLastMessage = message;
            _guardLastUtc = DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss");
        }
    }

    private (string Message, string Utc) GetGuardState()
    {
        lock (_guardGate) return (_guardLastMessage, _guardLastUtc);
    }

    private const byte ModeNormal = 0x00;
    private const byte ModeNormalPolicy = 0x02;
    private const byte ModeNative = 0x48;
    private const byte StateNative = 0x32;
    private const byte StateStopped = 0x31;
    private const byte MailboxDone = 0x55;
    private const byte SubSetThreshold = 0x0D;
    private const byte SubStop = 0x0E;
    private const byte SubRestore = 0x0F;
    private const byte Trigger = 0x10;
    private static readonly byte[] NormalStates = { 0x01, 0x02, 0x04, 0x05, 0x10, 0x11, 0x12, 0x20 };

    private static bool IsNormalState(byte state) => Array.IndexOf(NormalStates, state) >= 0;

    private sealed class EcSnapshot
    {
        public byte Soc;
        public byte Flags;
        public byte Mode;
        public byte State;
        public byte SubState;
        public byte NativeHigh;
        public byte NativeLow;
        public byte MailboxCommand;
        public byte MailboxResult;
        public byte MailboxHigh;
        public byte MailboxLow;
        public byte R8394;
        public byte R8395;
        public byte R837C;
        public byte R837D;
        public byte R83C1;
        public byte[] Version = Array.Empty<byte>();

        public bool Ac => (Flags & 0x01) != 0;
        public bool BatteryPresent => (Flags & 0x02) != 0;
        public bool Charging => (Flags & 0x04) != 0;
        public bool Discharging => (Flags & 0x08) != 0;
        public bool ShutdownFlag => (R83C1 & 0x10) != 0;
        public bool RequestedCurrentZero => R837C == 0 && R837D == 0;
        public string FirmwareVersion => Version.Length == 4
            ? $"{Version[0]:X2}.{Version[1]:X2}.{Version[2]:X2}.{Version[3]:X2}"
            : "";
    }

    // ===================== 只读状态 =====================

    /// <summary>读取电池充电阈值与 EC 状态快照 (只读, 不写任何寄存器)。</summary>
    public CommandResult GetStatus()
    {
        if (!Monitor.TryEnter(_opLock))
            return new CommandResult(false, "上一次 EC 操作仍在执行，请稍候", BuildStatus(null, "正在执行其他 EC 操作"));
        try
        {
            if (!Bridge.Instance.Fan.IsInitialized)
            {
                string m = "EC 驱动未初始化（需以管理员身份运行）";
                return new CommandResult(false, m, BuildStatus(null, m));
            }
            if (EcKbcChannel.IsPoisoned)
            {
                string m = $"EC 通道已锁定：{EcKbcChannel.PoisonReason}";
                return new CommandResult(false, m, BuildStatus(null, m));
            }
            var snap = ReadSnapshot(out string error);
            if (snap == null)
                return new CommandResult(false, error, BuildStatus(null, error));
            return new CommandResult(true, "获取成功", BuildStatus(snap, ""));
        }
        finally
        {
            Monitor.Exit(_opLock);
        }
    }

    /// <summary>人工解除通道锁定 (仅在确认过 EC 状态后使用)。不解锁配置层的写入开关。</summary>
    public CommandResult ResetChannel()
    {
        if (!Monitor.TryEnter(_opLock))
            return new CommandResult(false, "上一次 EC 操作仍在执行，请稍候");
        try
        {
            EcKbcChannel.ResetPoison();
            InvalidateChargeSummary();
            return new CommandResult(true, "EC 通道已重置，可重新读取状态");
        }
        finally
        {
            Monitor.Exit(_opLock);
        }
    }

    // ===================== 写入操作 =====================

    /// <summary>
    /// 启用充电阈值。需要配置 Battery.AllowWrite 已打开。
    /// 0 &lt; low &lt; high ≤ 100; 默认要求当前电量 &lt; high; 固件阈值只停充、不主动放电。
    /// </summary>
    public CommandResult Enable(int low, int high, bool allowInitialDischarge)
    {
        if (low < 1 || high > 100 || low >= high)
            return new CommandResult(false, "参数无效：需满足 0 < 下限 < 上限 ≤ 100", BuildStatus(null, "参数无效"));

        var cfg = Bridge.Instance.Config.Battery;
        if (!cfg.AllowWrite)
            return new CommandResult(false,
                "未允许写入 EC：请先打开「允许写入 EC」开关并确认风险后再启用",
                BuildStatus(null, "未允许写入 EC"));

        if (!Monitor.TryEnter(_opLock))
            return new CommandResult(false, "上一次 EC 操作仍在执行，请稍候", BuildStatus(null, "正在执行其他 EC 操作"));
        try
        {
            if (!Bridge.Instance.Fan.IsInitialized)
                return new CommandResult(false, "EC 驱动未初始化（需以管理员身份运行）", BuildStatus(null, "EC 驱动未初始化"));
            if (EcKbcChannel.IsPoisoned)
                return new CommandResult(false,
                    $"EC 通道已锁定：{EcKbcChannel.PoisonReason}（确认状态后点击「重置通道」）",
                    BuildStatus(null, EcKbcChannel.PoisonReason));

            var after = EnableCore(low, high, allowInitialDischarge, out string error);
            if (after == null)
            {
                Logger.Warn($"启用充电阈值失败 (low={low}, high={high}, allowInitDischarge={allowInitialDischarge}): {error}");
                return new CommandResult(false, error, BuildStatus(null, error));
            }
            Logger.Info($"已启用充电阈值: low={low}%, high={high}%, allowInitDischarge={allowInitialDischarge}");
            _fullChargeOnceActive = false;
            _autoPausedForOverHigh = false;
            InvalidateChargeSummary();
            // 立即刷新守护消息, 避免上一轮"待恢复"提示滞留最多 20 秒
            SetGuardState($"阈值 {low}%~{high}% 已生效（固件停充，不主动放电）");
            return new CommandResult(true, $"已启用充电阈值：{low}% ~ {high}%（当前电量高于上限时固件会停充，不会主动放电）", BuildStatus(after, ""));
        }
        catch (Exception ex)
        {
            Logger.Error("启用充电阈值异常", ex);
            return new CommandResult(false, $"启用充电阈值异常：{ex.Message}", BuildStatus(null, ex.Message));
        }
        finally
        {
            Monitor.Exit(_opLock);
        }
    }

    /// <summary>恢复默认充电 (取消阈值)。作为回退路径，不受 AllowWrite 开关限制。</summary>
    public CommandResult Disable()
    {
        if (!Monitor.TryEnter(_opLock))
            return new CommandResult(false, "上一次 EC 操作仍在执行，请稍候", BuildStatus(null, "正在执行其他 EC 操作"));
        try
        {
            if (!Bridge.Instance.Fan.IsInitialized)
                return new CommandResult(false, "EC 驱动未初始化（需以管理员身份运行）", BuildStatus(null, "EC 驱动未初始化"));
            if (EcKbcChannel.IsPoisoned)
                return new CommandResult(false,
                    $"EC 通道已锁定：{EcKbcChannel.PoisonReason}（确认状态后点击「重置通道」）",
                    BuildStatus(null, EcKbcChannel.PoisonReason));

            var after = DisableCore(out string error);
            if (after == null)
            {
                Logger.Warn($"恢复默认充电失败: {error}");
                return new CommandResult(false, error, BuildStatus(null, error));
            }
            Logger.Info("已恢复默认充电（取消阈值）");
            _fullChargeOnceActive = false;
            _autoPausedForOverHigh = false;
            InvalidateChargeSummary();
            return new CommandResult(true, "已恢复默认充电", BuildStatus(after, ""));
        }
        catch (Exception ex)
        {
            Logger.Error("恢复默认充电异常", ex);
            return new CommandResult(false, $"恢复默认充电异常：{ex.Message}", BuildStatus(null, ex.Message));
        }
        finally
        {
            Monitor.Exit(_opLock);
        }
    }

    /// <summary>
    /// 暂停充电: 向 mailbox 写入停止子命令 (0x8151=0x0E → 0x8150=0x10),
    /// 固件进入策略态 (mode 0x02 / state 0x31 / 0x8394 0x22 / 请求电流 0)。需 AllowWrite。
    /// </summary>
    public CommandResult Pause()
    {
        var cfg = Bridge.Instance.Config.Battery;
        if (!cfg.AllowWrite)
            return new CommandResult(false, "未允许写入 EC：请先打开「允许写入 EC」开关", BuildStatus(null, "未允许写入 EC"));
        if (!Monitor.TryEnter(_opLock))
            return new CommandResult(false, "上一次 EC 操作仍在执行，请稍候", BuildStatus(null, "正在执行其他 EC 操作"));
        try
        {
            if (!Bridge.Instance.Fan.IsInitialized)
                return new CommandResult(false, "EC 驱动未初始化（需以管理员身份运行）", BuildStatus(null, "EC 驱动未初始化"));
            if (EcKbcChannel.IsPoisoned)
                return new CommandResult(false,
                    $"EC 通道已锁定：{EcKbcChannel.PoisonReason}（确认状态后点击「重置通道」）",
                    BuildStatus(null, EcKbcChannel.PoisonReason));

            var before = ReadSnapshot(out string error);
            if (before == null) return new CommandResult(false, error, BuildStatus(null, error));
            if (!Validate(before, requireAc: false, out error))
                return new CommandResult(false, error, BuildStatus(null, error));
            if (IsPausedState(before))
                return new CommandResult(true, "已处于暂停充电状态", BuildStatus(before, ""));

            // 原生阈值模式 / 其它过渡态先恢复默认策略, 暂停序列要求从干净默认态开始
            if (before.Mode != ModeNormal)
            {
                var restored = DisableCore(out error);
                if (restored == null)
                {
                    SetGuardState("暂停充电失败：" + error);
                    return new CommandResult(false, error, BuildStatus(null, error));
                }
                before = restored;
            }
            if (!NormalPolicyActive(before) || !NativeStateClean(before))
            {
                error = $"EC 当前状态无法直接暂停（{StateDetail(before)}），请先恢复默认充电后再试";
                return new CommandResult(false, error, BuildStatus(before, error));
            }

            if (!CheckMailbox(ModeNormal, out error)) return new CommandResult(false, error, BuildStatus(null, error));
            if (!EcKbcChannel.Write(0x8151, SubStop, out error)) return new CommandResult(false, error, BuildStatus(null, error));
            if (!CheckMailbox(ModeNormal, out error)) return new CommandResult(false, error, BuildStatus(null, error));
            if (!EcKbcChannel.Write(0x8150, Trigger, out error)) return new CommandResult(false, error, BuildStatus(null, error));
            if (!FinishCommand(ModeNormalPolicy, out error)) return new CommandResult(false, error, BuildStatus(null, error));

            long deadline = Environment.TickCount64 + 8000;
            while (true)
            {
                var s = ReadSnapshot(out error);
                if (s != null && IsPausedState(s) && s.RequestedCurrentZero)
                {
                    _fullChargeOnceActive = false;
                    _autoPausedForOverHigh = false;
                    InvalidateChargeSummary();
                    SetGuardState("充电已暂停，恢复充电后守护才继续生效");
                    Logger.Info("已暂停充电 (mailbox 0x0E)");
                    return new CommandResult(true, "已暂停充电（固件停止向电池充电）", BuildStatus(s, ""));
                }
                if (Environment.TickCount64 >= deadline)
                {
                    error = s != null
                        ? $"暂停充电状态未确认（{StateDetail(s)}）"
                        : $"暂停充电状态未确认（{error}）";
                    return new CommandResult(false, error, BuildStatus(null, error));
                }
                Thread.Sleep(250);
            }
        }
        catch (Exception ex)
        {
            Logger.Error("暂停充电异常", ex);
            return new CommandResult(false, $"暂停充电异常：{ex.Message}", BuildStatus(null, ex.Message));
        }
        finally
        {
            Monitor.Exit(_opLock);
        }
    }

    /// <summary>恢复充电: 从暂停态写回恢复默认命令 (等同 Disable), 不受 AllowWrite 限制的回退路径。</summary>
    public CommandResult Resume()
    {
        if (!Monitor.TryEnter(_opLock))
            return new CommandResult(false, "上一次 EC 操作仍在执行，请稍候", BuildStatus(null, "正在执行其他 EC 操作"));
        try
        {
            if (!Bridge.Instance.Fan.IsInitialized)
                return new CommandResult(false, "EC 驱动未初始化（需以管理员身份运行）", BuildStatus(null, "EC 驱动未初始化"));
            if (EcKbcChannel.IsPoisoned)
                return new CommandResult(false,
                    $"EC 通道已锁定：{EcKbcChannel.PoisonReason}（确认状态后点击「重置通道」）",
                    BuildStatus(null, EcKbcChannel.PoisonReason));

            var before = ReadSnapshot(out string error);
            if (before == null) return new CommandResult(false, error, BuildStatus(null, error));
            if (!Validate(before, requireAc: false, out error))
                return new CommandResult(false, error, BuildStatus(null, error));
            if (before.Mode == ModeNormal)
                return new CommandResult(true, "当前未暂停充电（已是默认策略）", BuildStatus(before, ""));

            // 守护开启时: 恢复充电直接按配置的阈值重新启用, 不回到默认策略把电量充到 100%;
            // 电量 ≥ 上限时 EnableCore 的守卫会拦截并给出明确原因。
            var cfg = Bridge.Instance.Config.Battery;
            if (cfg.GuardEnabled && cfg.AllowWrite)
            {
                int low = Math.Clamp(cfg.Low, 1, 99);
                int high = Math.Clamp(cfg.High, 2, 100);
                if (low < high)
                {
                    var afterThr = EnableCore(low, high, false, out string thrErr);
                    if (afterThr == null)
                    {
                        SetGuardState($"恢复充电被拦截：{thrErr}");
                        return new CommandResult(false, $"恢复充电被拦截：{thrErr}", BuildStatus(before, thrErr));
                    }
                    _overHighStreak = 0;
                    _autoPausedForOverHigh = false;
                    InvalidateChargeSummary();
                    SetGuardState($"已恢复充电并重新启用阈值 {low}%~{high}%");
                    Logger.Info($"恢复充电: 直接重新启用阈值 {low}%~{high}%");
                    return new CommandResult(true, $"已恢复充电并重新启用阈值 {low}%~{high}%", BuildStatus(afterThr, ""));
                }
            }

            var after = DisableCore(out error);
            if (after == null)
                return new CommandResult(false, error, BuildStatus(null, error));
            InvalidateChargeSummary();
            Logger.Info("已恢复充电（默认策略）");
            return new CommandResult(true, "已恢复充电（按默认策略）", BuildStatus(after, ""));
        }
        catch (Exception ex)
        {
            Logger.Error("恢复充电异常", ex);
            return new CommandResult(false, $"恢复充电异常：{ex.Message}", BuildStatus(null, ex.Message));
        }
        finally
        {
            Monitor.Exit(_opLock);
        }
    }

    /// <summary>
    /// 充满一次: 记录当前原生阈值并临时恢复默认策略充到 100%;
    /// 后台每 20s 检查, 电量低于上限且接通电源时自动恢复原阈值 (电量 100% 时需用户允许高电量写入或点「立即恢复阈值」)。
    /// </summary>
    public CommandResult ChargeToFullOnce()
    {
        var cfg = Bridge.Instance.Config.Battery;
        if (!cfg.AllowWrite)
            return new CommandResult(false, "未允许写入 EC：请先打开「允许写入 EC」开关", BuildStatus(null, "未允许写入 EC"));
        if (!Monitor.TryEnter(_opLock))
            return new CommandResult(false, "上一次 EC 操作仍在执行，请稍候", BuildStatus(null, "正在执行其他 EC 操作"));
        try
        {
            if (!Bridge.Instance.Fan.IsInitialized)
                return new CommandResult(false, "EC 驱动未初始化（需以管理员身份运行）", BuildStatus(null, "EC 驱动未初始化"));
            if (EcKbcChannel.IsPoisoned)
                return new CommandResult(false,
                    $"EC 通道已锁定：{EcKbcChannel.PoisonReason}（确认状态后点击「重置通道」）",
                    BuildStatus(null, EcKbcChannel.PoisonReason));

            var before = ReadSnapshot(out string error);
            if (before == null) return new CommandResult(false, error, BuildStatus(null, error));
            if (!Validate(before, requireAc: false, out error))
                return new CommandResult(false, error, BuildStatus(null, error));
            if (_fullChargeOnceActive)
                return new CommandResult(true, "已在充满一次过程中", BuildStatus(before, ""));
            if (before.Mode != ModeNative || before.State != StateNative)
                return new CommandResult(false, "当前未启用充电阈值，无需「充满一次」", BuildStatus(before, "当前未启用充电阈值"));

            int low = before.NativeLow;
            int high = before.NativeHigh;
            if (low < 1 || high > 100 || low >= high)
            {
                low = cfg.Low;
                high = cfg.High;
            }

            var after = DisableCore(out error);
            if (after == null)
            {
                SetGuardState("充满一次启动失败：" + error);
                return new CommandResult(false, error, BuildStatus(null, error));
            }
            _fullChargeOnceLow = low;
            _fullChargeOnceHigh = high;
            _fullChargeOnceActive = true;
            InvalidateChargeSummary();
            SetGuardState($"充满一次中：临时取消阈值，充满 100% 后恢复 {low}%~{high}%");
            Logger.Info($"充满一次开始: 原阈值 {low}%~{high}%");
            return new CommandResult(true,
                $"已临时取消阈值，正在充至 100%；拔电使电量低于上限后再插电、或点「立即恢复阈值」可恢复 {low}%~{high}%",
                BuildStatus(after, ""));
        }
        catch (Exception ex)
        {
            Logger.Error("充满一次异常", ex);
            return new CommandResult(false, $"充满一次异常：{ex.Message}", BuildStatus(null, ex.Message));
        }
        finally
        {
            Monitor.Exit(_opLock);
        }
    }

    /// <summary>结束「充满一次」并立即恢复原阈值; allowHighSoc=true 允许电量高于上限时写入 (由用户确认)。</summary>
    public CommandResult CancelFullChargeOnce(bool allowHighSoc)
    {
        if (!Monitor.TryEnter(_opLock))
            return new CommandResult(false, "上一次 EC 操作仍在执行，请稍候", BuildStatus(null, "正在执行其他 EC 操作"));
        try
        {
            if (!Bridge.Instance.Fan.IsInitialized)
                return new CommandResult(false, "EC 驱动未初始化（需以管理员身份运行）", BuildStatus(null, "EC 驱动未初始化"));
            if (EcKbcChannel.IsPoisoned)
                return new CommandResult(false,
                    $"EC 通道已锁定：{EcKbcChannel.PoisonReason}（确认状态后点击「重置通道」）",
                    BuildStatus(null, EcKbcChannel.PoisonReason));

            var before = ReadSnapshot(out string error);
            if (before == null) return new CommandResult(false, error, BuildStatus(null, error));
            if (_fullChargeOnceActive)
            {
                if (!Validate(before, requireAc: false, out error))
                    return new CommandResult(false, error, BuildStatus(before, error));
                int low = _fullChargeOnceLow;
                int high = _fullChargeOnceHigh;
                if (low < 1 || high > 100 || low >= high)
                {
                    _fullChargeOnceActive = false;
                    return new CommandResult(false, "原阈值参数无效，已取消「充满一次」，请重新设置阈值", BuildStatus(before, ""));
                }
                var after = EnableCore(low, high, allowHighSoc, out error);
                if (after == null)
                {
                    SetGuardState($"充满一次恢复阈值失败：{error}");
                    return new CommandResult(false, error, BuildStatus(before, error));
                }
                _fullChargeOnceActive = false;
                _autoPausedForOverHigh = false;
                InvalidateChargeSummary();
                SetGuardState($"充满一次已结束：已恢复阈值 {low}%~{high}%");
                Logger.Info($"充满一次已手动恢复阈值: {low}%~{high}%");
                return new CommandResult(true, $"已恢复阈值 {low}% ~ {high}%", BuildStatus(after, ""));
            }
            return new CommandResult(true, "当前没有进行中的「充满一次」", BuildStatus(before, ""));
        }
        catch (Exception ex)
        {
            Logger.Error("恢复阈值异常", ex);
            return new CommandResult(false, $"恢复阈值异常：{ex.Message}", BuildStatus(null, ex.Message));
        }
        finally
        {
            Monitor.Exit(_opLock);
        }
    }

    // ===================== 协议核心 (所有调用都在 _opLock 内) =====================

    private EcSnapshot? ReadSnapshot(out string error)
    {
        error = "";
        string fail = "";
        var s = new EcSnapshot();

        bool Get(ushort addr, Action<byte> assign)
        {
            if (EcKbcChannel.Read(addr, out byte v, out string err))
            {
                assign(v);
                return true;
            }
            fail = err;
            return false;
        }

        if (!Get(0x847C, v => s.Soc = v)) { error = fail; return null; }
        if (!Get(0x8460, v => s.Flags = v)) { error = fail; return null; }
        if (!Get(0x83C0, v => s.Mode = v)) { error = fail; return null; }
        if (!Get(0x8370, v => s.State = v)) { error = fail; return null; }
        if (!Get(0x83A0, v => s.SubState = v)) { error = fail; return null; }
        if (!Get(0x83A1, v => s.NativeHigh = v)) { error = fail; return null; }
        if (!Get(0x83A2, v => s.NativeLow = v)) { error = fail; return null; }
        if (!Get(0x8150, v => s.MailboxCommand = v)) { error = fail; return null; }
        if (!Get(0x8152, v => s.MailboxResult = v)) { error = fail; return null; }
        if (!Get(0x8153, v => s.MailboxHigh = v)) { error = fail; return null; }
        if (!Get(0x8154, v => s.MailboxLow = v)) { error = fail; return null; }
        if (!Get(0x8394, v => s.R8394 = v)) { error = fail; return null; }
        if (!Get(0x8395, v => s.R8395 = v)) { error = fail; return null; }
        if (!Get(0x837C, v => s.R837C = v)) { error = fail; return null; }
        if (!Get(0x837D, v => s.R837D = v)) { error = fail; return null; }
        if (!Get(0x83C1, v => s.R83C1 = v)) { error = fail; return null; }

        var ver = new byte[4];
        for (int i = 0; i < 4; i++)
        {
            int idx = i;
            if (!Get((ushort)(0x8410 + i), v => ver[idx] = v)) { error = fail; return null; }
        }
        s.Version = ver;
        return s;
    }

    private static bool NormalPolicyActive(EcSnapshot s) =>
        s.Mode == ModeNormal && IsNormalState(s.State) && s.R8394 == 0;

    /// <summary>暂停充电态: 固件策略态 0x02 + 状态 0x31 (substop 后固件停充)。</summary>
    private static bool IsPausedState(EcSnapshot s) =>
        s.Mode == ModeNormalPolicy && s.State == StateStopped;

    private static bool NativeStateClean(EcSnapshot s) => s.SubState == 0 && (s.R8395 & 0x07) == 0;

    /// <summary>
    /// 原生阈值模式已生效: 模式 0x48 + 状态 0x32 + 上下限与期望一致。
    /// 不依赖 0x83A0 子状态 (稳态为 0, 过渡期 1~3 都代表固件已在阈值模式, 不能当作失效去重复写入)。
    /// </summary>
    private static bool IsNativeThresholdActive(EcSnapshot s, int low, int high) =>
        s.Mode == ModeNative && s.State == StateNative &&
        s.NativeLow == low && s.NativeHigh == high;

    private static string StateDetail(EcSnapshot s) =>
        $"mode=0x{s.Mode:X2}, state=0x{s.State:X2}, 83A0=0x{s.SubState:X2}, 8394=0x{s.R8394:X2}, 8395=0x{s.R8395:X2}";

    private static bool Validate(EcSnapshot s, bool requireAc, out string error)
    {
        error = "";
        if (s.Soc > 100)
        {
            error = $"EC 电量读数异常 ({s.Soc}%)";
            return false;
        }
        if (s.Mode != ModeNormal && s.Mode != ModeNormalPolicy && s.Mode != ModeNative)
        {
            error = $"EC 模式异常 (0x{s.Mode:X2})，未执行任何操作";
            return false;
        }
        if (requireAc && !s.Ac)
        {
            error = "请连接电源适配器后再操作";
            return false;
        }
        if (!s.BatteryPresent)
        {
            error = "未检测到电池";
            return false;
        }
        return true;
    }

    /// <summary>启用前的电量守卫: 默认禁止电量 ≥ 上限时启用 (固件初始化分支可能先放电)。</summary>
    private static bool GuardStart(EcSnapshot s, int high, bool allowInitialDischarge, out string error)
    {
        if (!Validate(s, requireAc: true, out error)) return false;
        int win = WindowsSocPercent();
        int soc = Math.Max(s.Soc, win); // EC 与系统电量取较大值做保守判断
        if (!allowInitialDischarge && soc >= high)
        {
            string detail = win >= 0 && win != s.Soc ? $"系统 {win}% / EC {s.Soc}%" : $"{soc}%";
            error = $"当前电量 {detail} ≥ 上限 {high}%。固件只会停止充电、不会主动放电；" +
                    "请先拔电用到低于上限，或勾选「允许高电量时写入阈值」后再试";
            return false;
        }
        return true;
    }

    /// <summary>提交命令前确认 mailbox 空闲且 EC 仍处于期望模式。</summary>
    private static bool CheckMailbox(byte expectedMode, out string error)
    {
        error = "";
        if (!EcKbcChannel.Read(0x8150, out byte cmd, out error)) return false;
        if (cmd != 0)
        {
            error = $"EC mailbox 忙 (0x8150=0x{cmd:X2})，未提交命令";
            return false;
        }
        if (!EcKbcChannel.Read(0x83C0, out byte mode, out error)) return false;
        if (mode != expectedMode)
        {
            error = $"EC 模式已变化 (期望 0x{expectedMode:X2}，实际 0x{mode:X2})，未提交命令";
            return false;
        }
        return true;
    }

    /// <summary>等待 mailbox 完成 (0x8150 归零 ≤3s) 并校验结果 0x8152==0x55 与模式。</summary>
    private static bool FinishCommand(byte expectedMode, out string error)
    {
        error = "";
        long deadline = Environment.TickCount64 + 3000;
        while (true)
        {
            // 已提交写命令, 中途读失败属于状态不确定, 必须锁定通道
            if (!EcKbcChannel.Read(0x8150, out byte cmd, out error, poisonOnFail: true)) return false;
            if (cmd == 0) break;
            if (Environment.TickCount64 >= deadline)
            {
                error = "mailbox 等待超时（0x8150 未归零），事务状态不确定";
                EcKbcChannel.MarkPoisoned(error);
                return false;
            }
            Thread.Sleep(20);
        }
        if (!EcKbcChannel.Read(0x8152, out byte result, out error, poisonOnFail: true)) return false;
        if (!EcKbcChannel.Read(0x83C0, out byte mode, out error, poisonOnFail: true)) return false;
        if (result != MailboxDone || mode != expectedMode)
        {
            error = $"mailbox 结果校验失败 (0x8152=0x{result:X2}, 模式=0x{mode:X2}；" +
                    $"期望 0x{MailboxDone:X2} / 0x{expectedMode:X2})";
            EcKbcChannel.MarkPoisoned(error);
            return false;
        }
        return true;
    }

    /// <summary>等待回到正常充电策略 (mode=0, 正常 state, 8394=0)。</summary>
    private EcSnapshot? WaitNormal(bool requireClean, out string error)
    {
        error = "";
        long deadline = Environment.TickCount64 + 8000;
        while (true)
        {
            var snap = ReadSnapshot(out string err);
            if (snap == null)
            {
                error = err;
                return null;
            }
            if (!Validate(snap, requireAc: false, out err))
            {
                error = err;
                return null;
            }
            if (NormalPolicyActive(snap) && (!requireClean || NativeStateClean(snap)))
                return snap;
            if (Environment.TickCount64 >= deadline)
            {
                error = $"{(requireClean ? "固件初始化状态未清理" : "未回到正常充电模式")}超时（{StateDetail(snap)}）";
                return null;
            }
            Thread.Sleep(250);
        }
    }

    /// <summary>处理残留的 native 状态 (已知的有界清理序列, 不重试)。</summary>
    private EcSnapshot? PrepareNativeState(EcSnapshot snap, out string error)
    {
        error = "";
        if (NativeStateClean(snap)) return snap;
        if (!NormalPolicyActive(snap) || snap.SubState > 3)
        {
            error = $"无法识别的残留 EC 状态（{StateDetail(snap)}），未提交任何写入";
            return null;
        }

        if (!CheckMailbox(ModeNormal, out error)) return null;
        if (!EcKbcChannel.Write(0x8151, SubStop, out error)) return null;
        if (!CheckMailbox(ModeNormal, out error)) return null;
        if (!EcKbcChannel.Write(0x8150, Trigger, out error)) return null;
        if (!FinishCommand(ModeNormalPolicy, out error)) return null;

        long deadline = Environment.TickCount64 + 8000;
        while (true)
        {
            var s = ReadSnapshot(out error);
            if (s == null) return null;
            if (s.Mode == ModeNormalPolicy && s.State == StateStopped && s.R8394 == 0x22 && s.RequestedCurrentZero)
                break;
            if (Environment.TickCount64 >= deadline)
            {
                error = $"EC 清理停止状态未确认（{StateDetail(s)}），未继续执行";
                return null;
            }
            Thread.Sleep(250);
        }

        if (!CheckMailbox(ModeNormalPolicy, out error)) return null;
        if (!EcKbcChannel.Write(0x8151, SubRestore, out error)) return null;
        if (!CheckMailbox(ModeNormalPolicy, out error)) return null;
        if (!EcKbcChannel.Write(0x8150, Trigger, out error)) return null;
        if (!FinishCommand(ModeNormal, out error)) return null;

        return WaitNormal(requireClean: true, out error);
    }

    private EcSnapshot? DisableCore(out string error)
    {
        error = "";
        var before = ReadSnapshot(out error);
        if (before == null) return null;
        if (!Validate(before, requireAc: false, out error)) return null;
        if (before.Mode == ModeNormal) return before; // 已是默认充电策略

        if (!CheckMailbox(before.Mode, out error)) return null;
        if (!EcKbcChannel.Write(0x8151, SubRestore, out error)) return null;
        if (!EcKbcChannel.Write(0x8150, Trigger, out error)) return null;
        if (!FinishCommand(ModeNormal, out error)) return null;
        return WaitNormal(requireClean: false, out error);
    }

    private EcSnapshot? EnableCore(int low, int high, bool allowInitialDischarge, out string error)
    {
        error = "";
        var before = ReadSnapshot(out error);
        if (before == null) return null;
        if (!Validate(before, requireAc: false, out error)) return null;

        // 已是完全相同的 native 阈值配置: 直接复用, 不改任何寄存器
        if (IsNativeThresholdActive(before, low, high))
            return before;

        if (!GuardStart(before, high, allowInitialDischarge, out error)) return null;

        // 非正常模式时先恢复默认策略
        var prepared = before.Mode != ModeNormal
            ? DisableCore(out error)
            : WaitNormal(requireClean: false, out error);
        if (prepared == null) return null;

        if (!GuardStart(prepared, high, allowInitialDischarge, out error)) return null;

        var clean = PrepareNativeState(prepared, out error);
        if (clean == null) return null;

        if (!GuardStart(clean, high, allowInitialDischarge, out error)) return null;

        // 参数先写, 子命令次之, 触发命令最后 (不直接写 0x83A0/0x83C0)
        if (!CheckMailbox(ModeNormal, out error)) return null;
        if (!EcKbcChannel.Write(0x8153, (byte)high, out error)) return null;
        if (!CheckMailbox(ModeNormal, out error)) return null;
        if (!EcKbcChannel.Write(0x8154, (byte)low, out error)) return null;
        if (!CheckMailbox(ModeNormal, out error)) return null;

        if (!EcKbcChannel.Read(0x8153, out byte rbHigh, out error)) return null;
        if (!EcKbcChannel.Read(0x8154, out byte rbLow, out error)) return null;
        if (rbHigh != high || rbLow != low)
        {
            error = $"阈值参数回读不一致 (0x8153=0x{rbHigh:X2}, 0x8154=0x{rbLow:X2})，未触发启用";
            EcKbcChannel.MarkPoisoned(error);
            return null;
        }

        if (!EcKbcChannel.Write(0x8151, SubSetThreshold, out error)) return null;

        // 触发前最后一次电量守卫
        var mid = ReadSnapshot(out error);
        if (mid == null) return null;
        if (!GuardStart(mid, high, allowInitialDischarge, out error)) return null;

        if (!CheckMailbox(ModeNormal, out error)) return null;
        if (!EcKbcChannel.Write(0x8150, Trigger, out error)) return null;
        if (!FinishCommand(ModeNative, out error)) return null;

        var after = ReadSnapshot(out error);
        if (after == null) return null;
        if (after.NativeHigh != high || after.NativeLow != low)
        {
            error = $"启用后阈值回读不一致 (nativeHigh=0x{after.NativeHigh:X2}, nativeLow=0x{after.NativeLow:X2})";
            EcKbcChannel.MarkPoisoned(error);
            return null;
        }
        return after;
    }

    // ===================== DTO / 平台辅助 =====================

    // ===================== 平台辅助 =====================

    private object BuildStatus(EcSnapshot? s, string error)
    {
        var cfg = Bridge.Instance.Config.Battery;
        var guard = GetGuardState();
        bool guardOn = cfg.GuardEnabled;
        return new
        {
            Available = s != null,
            Poisoned = EcKbcChannel.IsPoisoned,
            PoisonReason = EcKbcChannel.PoisonReason,
            Error = error,
            Soc = s?.Soc ?? 0,
            // Windows 电量 (与任务栏一致): EC 0x847C 可能与系统电量计存在偏差, 前端优先展示系统值
            WindowsSoc = WindowsSocPercent(),
            AcOnline = s?.Ac ?? false,
            BatteryPresent = s?.BatteryPresent ?? false,
            Charging = s?.Charging ?? false,
            Discharging = s?.Discharging ?? false,
            Mode = s?.Mode ?? 0,
            State = s?.State ?? 0,
            NativeSubstate = s?.SubState ?? 0,
            NativeHigh = s?.NativeHigh ?? 0,
            NativeLow = s?.NativeLow ?? 0,
            MailboxCommand = s?.MailboxCommand ?? 0,
            MailboxResult = s?.MailboxResult ?? 0,
            MailboxHigh = s?.MailboxHigh ?? 0,
            MailboxLow = s?.MailboxLow ?? 0,
            FirmwareVersion = s?.FirmwareVersion ?? "",
            ShutdownFlag = s?.ShutdownFlag ?? false,
            RequestedCurrentZero = s?.RequestedCurrentZero ?? false,
            Raw8394 = s?.R8394 ?? 0,
            Raw8395 = s?.R8395 ?? 0,
            AllowWrite = cfg.AllowWrite,
            ConfigLow = cfg.Low,
            ConfigHigh = cfg.High,
            AllowInitialDischarge = cfg.AllowInitialDischarge,
            DriverReady = Bridge.Instance.Fan.IsInitialized,
            // 暂停充电 (策略态 0x02 + 状态 0x31) / 充满一次状态
            Paused = s != null && IsPausedState(s),
            FullChargeOnceActive = _fullChargeOnceActive,
            FullChargeOnceLow = _fullChargeOnceLow,
            FullChargeOnceHigh = _fullChargeOnceHigh,
            GuardEnabled = guardOn,
            GuardLastMessage = guardOn ? guard.Message : "",
            GuardLastUtc = guardOn ? guard.Utc : "",
            // EC 适配器类型原始码 (MethodName.SystemAcType): -1=读取失败/未支持
            AcType = s != null ? ReadAcType() : -1,
        };
    }

    /// <summary>EC 适配器类型原始码; 失败或未支持返回 -1。</summary>
    private static int ReadAcType()
    {
        try
        {
            byte v = MethodServices.GetValue<byte>(MethodName.SystemAcType);
            return v == byte.MaxValue ? -1 : v;
        }
        catch
        {
            return -1;
        }
    }

    /// <summary>后台定时 (20s): 充满一次期间只执行恢复检查; 否则执行阈值守护。</summary>
    private void Tick()
    {
        try
        {
            if (_disposed) return;
            if (_fullChargeOnceActive)
            {
                ProcessFullChargeOnce();
                return;
            }
            GuardTick();
        }
        catch (Exception ex)
        {
            Logger.Warn("电池后台任务异常: " + ex.Message);
        }
    }

    /// <summary>
    /// 充满一次恢复检查: 电量低于上限且接通电源→按原阈值重新启用;
    /// 电量 100% 时只有勾选「允许高电量时写入阈值」才自动恢复, 否则等待拔电/手动「立即恢复阈值」。
    /// </summary>
    private void ProcessFullChargeOnce()
    {
        if (!_fullChargeOnceActive) return;
        if (!Monitor.TryEnter(_opLock)) return;
        try
        {
            if (_disposed || !_fullChargeOnceActive) return;
            var cfg = Bridge.Instance.Config.Battery;
            if (!cfg.AllowWrite || EcKbcChannel.IsPoisoned || !Bridge.Instance.Fan.IsInitialized) return;
            int low = _fullChargeOnceLow;
            int high = _fullChargeOnceHigh;
            if (low < 1 || high > 100 || low >= high)
            {
                _fullChargeOnceActive = false;
                return;
            }

            bool ac = WindowsAcOnline();
            int soc = WindowsSocPercent();
            bool canTry = ac && soc >= 0 && (soc < high || (soc >= 100 && cfg.AllowInitialDischarge));
            if (!canTry)
            {
                // 电量介于上限与 100% 之间时, 固件只停充不放电, 后台不会自动写回;
                // 必须给用户明确提示, 否则界面会一直显示「充满一次中」却没有任何说明。
                if (soc >= 100)
                    SetGuardState(
                        $"已充满 100%：请拔电用到低于 {high}% 后再插电（固件不会主动放电），或点「立即恢复阈值」恢复 {low}%~{high}%");
                else if (soc >= high)
                    SetGuardState(
                        $"当前电量 {soc}% 仍高于上限 {high}%：固件不会主动放电，请拔电用到 {high}% 以下再插电，或点「立即恢复阈值」恢复 {low}%~{high}%");
                return;
            }

            var snap = ReadSnapshot(out string error);
            if (snap == null)
            {
                SetGuardState("充满一次：回读 EC 失败 " + error);
                return;
            }
            if (!Validate(snap, requireAc: true, out error))
            {
                SetGuardState("充满一次：等待恢复条件 " + error);
                return;
            }
            int ecSoc = Math.Max((int)snap.Soc, soc);
            if (ecSoc >= high && !(ecSoc >= 100 && cfg.AllowInitialDischarge))
            {
                SetGuardState($"充满一次：电量 {ecSoc}% 仍高于上限 {high}%，等待放电");
                return;
            }

            var after = EnableCore(low, high, cfg.AllowInitialDischarge, out error);
            if (after == null)
            {
                SetGuardState($"充满一次：恢复阈值 {low}%~{high}% 失败：{error}");
                return;
            }
            _fullChargeOnceActive = false;
            _autoPausedForOverHigh = false;
            InvalidateChargeSummary();
            SetGuardState($"充满一次完成：已恢复阈值 {low}%~{high}%");
            Logger.Info($"充满一次完成: 已恢复阈值 {low}%~{high}%");
        }
        catch (Exception ex)
        {
            Logger.Warn("充满一次后台恢复异常: " + ex.Message);
        }
        finally
        {
            Monitor.Exit(_opLock);
        }
    }

    /// <summary>
    /// 阈值守护 (后台 20s): GuardEnabled && AllowWrite 且通道未锁定时回读 EC,
    /// 阈值被重启/官方控制台重置或与配置不一致时, 按配置 Low/High 重新启用 (不自动允许高电量写入)。
    /// 充电已暂停或充满一次期间不覆盖固件状态。
    /// </summary>
    private void GuardTick()
    {
        try
        {
            if (_disposed) return;
            if (_fullChargeOnceActive) return;
            var cfg = Bridge.Instance.Config.Battery;
            if (!cfg.GuardEnabled || !cfg.AllowWrite) return;
            if (EcKbcChannel.IsPoisoned || !Bridge.Instance.Fan.IsInitialized) return;
            int low = Math.Clamp(cfg.Low, 1, 99);
            int high = Math.Clamp(cfg.High, 2, 100);
            if (low >= high) return;

            if (!Monitor.TryEnter(_opLock)) return;
            try
            {
                var snap = ReadSnapshot(out string error);
                if (snap == null)
                {
                    SetGuardState($"读取失败: {error}");
                    return;
                }
                if (IsPausedState(snap))
                {
                    _overHighStreak = 0;
                    SetGuardState(_autoPausedForOverHigh
                        ? "阈值未停充：已自动暂停充电；降到上限以下后点「恢复充电」会按阈值重新启用"
                        : "充电已暂停中，恢复充电后守护继续生效");
                    return;
                }
                if (IsNativeThresholdActive(snap, low, high))
                {
                    // 过充检测: 固件寄存器已是原生阈值模式 (0x48/0x32) 且上下限一致, 但电量已高于上限仍在充电。
                    // 固件在拔插电源/复位后可能不再执行阈值停充, 而寄存器读数保持不变, 只看寄存器会误判「已生效」。
                    // 连续两次 (约 40s) 确认后自动暂停充电, 阻止继续充过上限。
                    int socNow = Math.Max(snap.Soc, WindowsSocPercent());
                    if (snap.Ac && snap.Charging && socNow > high)
                    {
                        _overHighStreak++;
                        if (_overHighStreak < 2)
                        {
                            SetGuardState($"阈值未停充：电量 {socNow}% 超过上限 {high}% 仍在充电，正在确认…");
                            return;
                        }
                        _overHighStreak = 0;
                        if (AutoPauseForOverHigh(snap, out string pauseErr))
                        {
                            InvalidateChargeSummary();
                            SetGuardState(
                                $"阈值未停充：电量 {socNow}% 超过上限 {high}% 仍在充电，已自动暂停充电；" +
                                $"降到 {high}% 以下后点「恢复充电」会按 {low}%~{high}% 重新启用");
                            Logger.Warn($"阈值守护: 过充检测 {socNow}% > {high}% 仍在充电, 已自动暂停充电");
                        }
                        else
                        {
                            SetGuardState($"阈值未停充：电量 {socNow}% 超过上限 {high}% 仍在充电，自动暂停失败：{pauseErr}");
                            Logger.Warn($"阈值守护: 过充自动暂停失败: {pauseErr}");
                        }
                        return;
                    }
                    _overHighStreak = 0;
                    SetGuardState($"守护中：阈值 {low}%~{high}% 已生效");
                    return; // 已生效
                }

                var after = EnableCore(low, high, false, out string err);
                if (after == null)
                {
                    SetGuardState($"待恢复 {low}%~{high}%：{err}");
                    return;
                }
                InvalidateChargeSummary();
                SetGuardState($"已自动恢复阈值 {low}%~{high}%");
                Logger.Info($"阈值守护: 已自动恢复 {low}%~{high}%");
            }
            finally
            {
                Monitor.Exit(_opLock);
            }
        }
        catch (Exception ex)
        {
            Logger.Warn("阈值守护异常: " + ex.Message);
        }
    }

    /// <summary>
    /// 过充兜底: 原生阈值模式 (0x48) 下高于上限仍充电时, 用已验证的 0x0E 暂停序列物理停充。
    /// 调用方必须持有 _opLock。
    /// </summary>
    private bool AutoPauseForOverHigh(EcSnapshot snap, out string error)
    {
        error = "";
        if (!Bridge.Instance.Config.Battery.AllowWrite)
        {
            error = "未允许写入 EC";
            return false;
        }
        if (snap.Mode != ModeNormal)
        {
            var restored = DisableCore(out error);
            if (restored == null) return false;
            snap = restored;
        }
        if (!NormalPolicyActive(snap) || !NativeStateClean(snap))
        {
            error = $"EC 当前状态无法暂停（{StateDetail(snap)}）";
            return false;
        }

        if (!CheckMailbox(ModeNormal, out error)) return false;
        if (!EcKbcChannel.Write(0x8151, SubStop, out error)) return false;
        if (!CheckMailbox(ModeNormal, out error)) return false;
        if (!EcKbcChannel.Write(0x8150, Trigger, out error)) return false;
        if (!FinishCommand(ModeNormalPolicy, out error)) return false;

        long deadline = Environment.TickCount64 + 8000;
        while (true)
        {
            var s = ReadSnapshot(out error);
            if (s != null && IsPausedState(s) && s.RequestedCurrentZero)
            {
                _fullChargeOnceActive = false;
                _autoPausedForOverHigh = true;
                return true;
            }
            if (Environment.TickCount64 >= deadline)
            {
                error = s != null ? $"暂停状态未确认（{StateDetail(s)}）" : (string.IsNullOrEmpty(error) ? "读取失败" : error);
                return false;
            }
            Thread.Sleep(250);
        }
    }

    /// <summary>EC 只读诊断: 白名单寄存器原始值列表 (不写入、失败不锁通道)。</summary>
    public CommandResult GetDiagnostics()
    {
        if (!Monitor.TryEnter(_opLock))
            return new CommandResult(false, "上一次 EC 操作仍在执行，请稍候");
        try
        {
            bool driverReady = Bridge.Instance.Fan.IsInitialized;
            bool poisoned = EcKbcChannel.IsPoisoned;
            var regs = new (string Name, ushort Addr, string Note)[]
            {
                ("电量 SOC", 0x847C, "0x847C: EC 电量百分比"),
                ("电源/电池标志", 0x8460, "bit0 接电 / bit1 电池存在 / bit2 充电 / bit3 放电"),
                ("EC 模式", 0x83C0, "0x00 默认 / 0x02 策略态 / 0x48 原生阈值"),
                ("EC 状态", 0x8370, "正常状态码集合见协议"),
                ("原生阈值子状态", 0x83A0, "0 空闲 / >0 过渡态"),
                ("原生上限阈值", 0x83A1, "电量达到该值时停充 (%)"),
                ("原生下限阈值", 0x83A2, "电量降到该值时开始充电 (%)"),
                ("Mailbox 命令", 0x8150, "0 空闲; 0x10 触发命令"),
                ("Mailbox 子命令", 0x8151, "0x0D 设阈值 / 0x0E 停充 / 0x0F 恢复默认"),
                ("Mailbox 结果", 0x8152, "0x55 成功"),
                ("Mailbox 上限参数", 0x8153, "最近写入的上限 (%)"),
                ("Mailbox 下限参数", 0x8154, "最近写入的下限 (%)"),
                ("状态寄存器 8394", 0x8394, "过渡/异常辅助判断"),
                ("状态寄存器 8395", 0x8395, "bit0~2 过渡标志"),
                ("请求电流高字节", 0x837C, "与 0x837D 同为 0 表示请求电流 0"),
                ("请求电流低字节", 0x837D, "语义未完全确认"),
                ("关机标志寄存器", 0x83C1, "bit4 关机标志 (只读)"),
                ("固件版本字节 1", 0x8410, "版本显示 XX.XX.XX.XX"),
                ("固件版本字节 2", 0x8411, ""),
                ("固件版本字节 3", 0x8412, ""),
                ("固件版本字节 4", 0x8413, ""),
            };

            var items = new List<object>(regs.Length);
            string firstError = "";
            foreach (var (name, addr, note) in regs)
            {
                byte val = 0;
                bool ok = driverReady && !poisoned &&
                          EcKbcChannel.Read(addr, out val, out string err, poisonOnFail: false);
                if (!ok && string.IsNullOrEmpty(firstError))
                    firstError = driverReady ? (poisoned ? EcKbcChannel.PoisonReason : "读取失败") : "EC 驱动未初始化";
                items.Add(new
                {
                    Name = name,
                    Address = $"0x{addr:X4}",
                    Value = ok ? (int)val : -1,
                    Hex = ok ? $"0x{val:X2}" : "--",
                    Note = note,
                });
            }

            return new CommandResult(true, "获取成功", new
            {
                DriverReady = driverReady,
                Poisoned = poisoned,
                PoisonReason = EcKbcChannel.PoisonReason,
                Error = firstError,
                Items = items,
            });
        }
        finally
        {
            Monitor.Exit(_opLock);
        }
    }

    /// <summary>电池健康度与充放电状态 (Windows WMI root\WMI 电池类, 不访问 EC, 只读)。</summary>
    public CommandResult GetHealth()
    {
        try
        {
            ulong designed = QueryWmiUInt("BatteryStaticData", "DesignedCapacity");
            ulong full = QueryWmiUInt("BatteryFullChargedCapacity", "FullChargedCapacity");
            int cycle = -1;
            long voltage = -1, chargeRate = -1, dischargeRate = -1;
            bool online = false;

            try
            {
                using var s = new ManagementObjectSearcher("root\\WMI",
                    "SELECT CycleCount FROM BatteryCycleCount");
                foreach (ManagementObject mo in s.Get())
                {
                    using (mo)
                    {
                        if (mo["CycleCount"] != null)
                            cycle = Convert.ToInt32(mo["CycleCount"]);
                    }
                    break;
                }
            }
            catch { /* 部分机型不支持循环次数 */ }

            try
            {
                using var s = new ManagementObjectSearcher("root\\WMI",
                    "SELECT Voltage,ChargeRate,DischargeRate,PowerOnline FROM BatteryStatus");
                foreach (ManagementObject mo in s.Get())
                {
                    using (mo)
                    {
                        voltage = WmiLong(mo["Voltage"], -1);
                        chargeRate = WmiLong(mo["ChargeRate"], -1);
                        dischargeRate = WmiLong(mo["DischargeRate"], -1);
                        if (mo["PowerOnline"] is bool b) online = b;
                    }
                    break;
                }
            }
            catch { /* 忽略, 其余字段仍可用 */ }

            bool supported = designed > 0 && full > 0;
            // 满充容量由电池电量计动态学习, 单次读数会大幅波动 (47.1 → 58.6 Wh)。
            // 本次运行内记录最高读数作为健康度估算, 避免临时低值把百分比拉低; 原始读数单独返回供界面说明。
            ulong rawFull = full;
            if (supported)
            {
                lock (_healthGate)
                {
                    if (full > _maxFullMwh) _maxFullMwh = full;
                    full = _maxFullMwh;
                }
            }
            int health = supported ? Math.Min(100, (int)Math.Round(100.0 * full / designed)) : -1;
            return new CommandResult(true, "获取成功", new
            {
                Supported = supported,
                DesignedCapacityMwh = designed,
                FullChargedCapacityMwh = full,
                RawFullChargedCapacityMwh = rawFull,
                HealthPercent = health,
                CycleCount = cycle,
                VoltageMv = voltage,
                ChargeRateMw = chargeRate,
                DischargeRateMw = dischargeRate,
                PowerOnline = online,
                Error = supported ? "" : "系统未提供设计容量/满充容量（可能未安装电池驱动或为虚拟机）",
            });
        }
        catch (Exception ex)
        {
            return new CommandResult(false, $"读取电池健康信息失败：{ex.Message}");
        }
    }

    private static ulong QueryWmiUInt(string wmiClass, string prop)
    {
        try
        {
            using var s = new ManagementObjectSearcher("root\\WMI", $"SELECT {prop} FROM {wmiClass}");
            foreach (ManagementObject mo in s.Get())
            {
                using (mo)
                {
                    if (mo[prop] != null) return Convert.ToUInt64(mo[prop]);
                }
                break;
            }
        }
        catch { /* 忽略 */ }
        return 0;
    }

    private static long WmiLong(object? value, long fallback)
    {
        try
        {
            return value == null ? fallback : Convert.ToInt64(value);
        }
        catch
        {
            return fallback;
        }
    }

    /// <summary>
    /// 轻量充电状态摘要 (供主页状态条, 5s 缓存): 只读 0x83C0 模式 / 0x8370 状态 / 0x83A1-0x83A2 原生阈值,
    /// 读失败沿用上次成功值且不锁定通道。
    /// </summary>
    internal (bool Enabled, int Low, int High, bool Paused) GetChargeSummaryCached()
    {
        lock (_summaryGate)
        {
            if (_summaryTick >= 0 && Environment.TickCount64 - _summaryTick < 5000)
                return (_sumEnabled, _sumLow, _sumHigh, _sumPaused);
        }

        bool enabled = false;
        bool paused = false;
        int low = 0, high = 0;
        bool ok = false;
        try
        {
            if (Bridge.Instance.Fan.IsInitialized &&
                !EcKbcChannel.IsPoisoned &&
                EcKbcChannel.Read(0x83C0, out byte mode, out _))
            {
                if (mode != ModeNative)
                {
                    if (mode == ModeNormalPolicy &&
                        EcKbcChannel.Read(0x8370, out byte state, out _) &&
                        state == StateStopped)
                        paused = true;
                    ok = true; // 明确未启用
                }
                else if (EcKbcChannel.Read(0x83A1, out byte h, out _) &&
                         EcKbcChannel.Read(0x83A2, out byte l, out _) &&
                         l >= 1 && h <= 100 && l < h)
                {
                    enabled = true;
                    low = l;
                    high = h;
                    ok = true;
                }
            }
        }
        catch
        {
            /* 沿用上次值 */
        }

        lock (_summaryGate)
        {
            if (ok)
            {
                _sumEnabled = enabled;
                _sumLow = low;
                _sumHigh = high;
                _sumPaused = paused;
            }
            _summaryTick = Environment.TickCount64;
            return (_sumEnabled, _sumLow, _sumHigh, _sumPaused);
        }
    }

    // ===================== 充电功率 / 电流曲线 (WMI, 不访问 EC) =====================

    private sealed class PowerSample
    {
        public long T;
        public double PowerW;
        public double CurrentA;
        public double VoltageV;
        public int Soc;
        public bool AcOnline;
    }

    /// <summary>采样一次充放电功率/电流 (WMI BatteryStatus + GetSystemPowerStatus), 失败跳过。</summary>
    private void SamplePower()
    {
        try
        {
            if (_disposed) return;
            double powerW = 0, voltageV = 0;
            bool got = false;
            try
            {
                using var s = new ManagementObjectSearcher("root\\WMI",
                    "SELECT ChargeRate,DischargeRate,Voltage,PowerOnline FROM BatteryStatus");
                foreach (ManagementObject mo in s.Get())
                {
                    using (mo)
                    {
                        long charge = WmiLong(mo["ChargeRate"], 0);
                        long discharge = WmiLong(mo["DischargeRate"], 0);
                        long mv = WmiLong(mo["Voltage"], 0);
                        if (mv > 0) voltageV = mv / 1000.0;
                        if (charge > 0) powerW = charge / 1000.0;
                        else if (discharge > 0) powerW = -discharge / 1000.0;
                        got = true;
                    }
                    break;
                }
            }
            catch
            {
                got = false;
            }
            if (!got) return;

            double currentA = voltageV > 0.05 ? powerW / voltageV : 0;
            var item = new PowerSample
            {
                T = DateTimeOffset.Now.ToUnixTimeMilliseconds(),
                PowerW = Math.Round(powerW, 2),
                CurrentA = Math.Round(currentA, 2),
                VoltageV = Math.Round(voltageV, 3),
                Soc = WindowsSocPercent(),
                AcOnline = WindowsAcOnline(),
            };
            lock (_powerGate)
            {
                _powerSamples.Enqueue(item);
                while (_powerSamples.Count > PowerHistoryCapacity)
                    _powerSamples.Dequeue();
            }
        }
        catch (Exception ex)
        {
            if (!_powerWarned)
            {
                _powerWarned = true;
                Logger.Warn("充电功率采样失败: " + ex.Message);
            }
        }
    }

    /// <summary>最近 10 分钟充电功率/电流采样 (3s 一点, 最多 200 点, 供电池页曲线)。</summary>
    public CommandResult GetPowerHistory()
    {
        lock (_powerGate)
        {
            var items = _powerSamples.Select(p => new
            {
                p.T,
                p.PowerW,
                p.CurrentA,
                p.VoltageV,
                p.Soc,
                p.AcOnline,
            }).ToList();
            return new CommandResult(true, "获取成功", new
            {
                Supported = items.Count > 0,
                IntervalMs = PowerSampleIntervalMs,
                Capacity = PowerHistoryCapacity,
                Items = items,
            });
        }
    }

    // ===================== 电池 / 供电历史记录 (每分钟落盘, 最多 2000 点) =====================

    public sealed class BatteryHistoryPoint
    {
        public long T { get; set; }
        public string Time { get; set; } = "";
        public int Soc { get; set; }
        public bool OnAc { get; set; }
        public double PowerW { get; set; }
        public double CurrentA { get; set; }
        public double VoltageV { get; set; }
        public int HealthPercent { get; set; }
        public int FullMWh { get; set; }
        public int DesignedMWh { get; set; }
        public int CycleCount { get; set; }
    }

    private static string BatteryHistoryPath =>
        Path.Combine(ConfigSerializer.ConfigDir, "battery-history.json");

    private void EnsureHistoryLoadedLocked()
    {
        if (_historyLoaded) return;
        _historyLoaded = true;
        try
        {
            if (!File.Exists(BatteryHistoryPath)) return;
            var loaded = JsonSerializer.Deserialize<List<BatteryHistoryPoint>>(
                File.ReadAllText(BatteryHistoryPath));
            if (loaded == null) return;
            _batteryHistory.Clear();
            _batteryHistory.AddRange(loaded.OrderBy(p => p.T).TakeLast(BatteryHistoryCapacity));
        }
        catch (Exception ex)
        {
            Logger.Warn($"读取电池历史失败: {ex.Message}");
        }
    }

    private void RecordBatteryHistory()
    {
        if (_disposed) return;
        try
        {
            PowerSample? lastPower;
            lock (_powerGate)
            {
                lastPower = _powerSamples.LastOrDefault();
            }
            if (lastPower == null) return; // 无电池或 WMI 不支持, 不记录空行

            ulong designed = QueryWmiUInt("BatteryStaticData", "DesignedCapacity");
            ulong full = QueryWmiUInt("BatteryFullChargedCapacity", "FullChargedCapacity");
            int cycle = -1;
            try
            {
                using var s = new ManagementObjectSearcher("root\\WMI",
                    "SELECT CycleCount FROM BatteryCycleCount");
                foreach (ManagementObject mo in s.Get())
                {
                    using (mo)
                    {
                        if (mo["CycleCount"] != null) cycle = Convert.ToInt32(mo["CycleCount"]);
                    }
                    break;
                }
            }
            catch { /* 部分机型不支持循环次数 */ }

            int health = -1;
            if (designed > 0 && full > 0)
            {
                lock (_healthGate)
                {
                    if (full > _maxFullMwh) _maxFullMwh = full;
                    health = Math.Min(100, (int)Math.Round(100.0 * _maxFullMwh / designed));
                }
            }

            var now = DateTimeOffset.Now;
            var point = new BatteryHistoryPoint
            {
                T = now.ToUnixTimeSeconds(),
                Time = now.ToLocalTime().ToString("yyyy-MM-dd HH:mm:ss"),
                Soc = WindowsSocPercent(),
                OnAc = lastPower.AcOnline,
                PowerW = lastPower.PowerW,
                CurrentA = lastPower.CurrentA,
                VoltageV = lastPower.VoltageV,
                HealthPercent = health,
                FullMWh = (int)Math.Min(int.MaxValue, full),
                DesignedMWh = (int)Math.Min(int.MaxValue, designed),
                CycleCount = cycle,
            };

            List<BatteryHistoryPoint> snapshot;
            lock (_historyGate)
            {
                EnsureHistoryLoadedLocked();
                _batteryHistory.Add(point);
                while (_batteryHistory.Count > BatteryHistoryCapacity) _batteryHistory.RemoveAt(0);
                snapshot = new List<BatteryHistoryPoint>(_batteryHistory);
            }
            try
            {
                Directory.CreateDirectory(ConfigSerializer.ConfigDir);
                File.WriteAllText(BatteryHistoryPath, JsonSerializer.Serialize(snapshot, HistoryJson));
            }
            catch (Exception ex)
            {
                Logger.Warn($"写入电池历史失败: {ex.Message}");
            }
        }
        catch (Exception ex)
        {
            Logger.Warn($"记录电池历史失败: {ex.Message}");
        }
    }

    public CommandResult GetBatteryHistory()
    {
        lock (_historyGate)
        {
            EnsureHistoryLoadedLocked();
            var items = new List<BatteryHistoryPoint>(_batteryHistory);
            return new CommandResult(true, "获取成功", new
            {
                Capacity = BatteryHistoryCapacity,
                File = BatteryHistoryPath,
                Items = items,
            });
        }
    }

    public CommandResult ClearBatteryHistory()
    {
        lock (_historyGate)
        {
            _batteryHistory.Clear();
            _historyLoaded = true;
            try { if (File.Exists(BatteryHistoryPath)) File.Delete(BatteryHistoryPath); } catch { }
        }
        return new CommandResult(true, "已清空电池历史记录");
    }

    // ===================== 平台辅助 =====================

    /// <summary>阈值可能已变化: 清空状态条缓存, 下一拍立刻回读 EC。</summary>
    private static void InvalidateChargeSummary()
    {
        lock (_summaryGate)
        {
            _summaryTick = -1;
        }
    }

    private static readonly object _summaryGate = new();
    private static readonly object _healthGate = new();
    private static ulong _maxFullMwh;
    private static long _summaryTick = -1;
    private static bool _sumEnabled;
    private static int _sumLow;
    private static int _sumHigh;
    private static bool _sumPaused;

    [StructLayout(LayoutKind.Sequential)]
    private struct SystemPowerStatus
    {
        public byte ACLineStatus;
        public byte BatteryFlag;
        public byte BatteryLifePercent;
        public byte SystemStatusFlag;
        public int BatteryLifeTime;
        public int BatteryFullLifeTime;
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetSystemPowerStatus(out SystemPowerStatus status);

    /// <summary>Windows 上报的电量 (与 EC 0x847C 取较大值做保守判断); 未知返回 -1。</summary>
    private static int WindowsSocPercent()
    {
        try
        {
            if (GetSystemPowerStatus(out var st) && st.BatteryLifePercent != 255)
                return st.BatteryLifePercent;
        }
        catch
        {
            /* 忽略 */
        }
        return -1;
    }

    /// <summary>Windows 是否接通电源 (ACLineStatus: 1=接通, 0=电池, 255=未知); 未知按否处理。</summary>
    private static bool WindowsAcOnline()
    {
        try
        {
            if (GetSystemPowerStatus(out var st) && st.ACLineStatus != 255)
                return st.ACLineStatus == 1;
        }
        catch
        {
            /* 忽略 */
        }
        return false;
    }
}
