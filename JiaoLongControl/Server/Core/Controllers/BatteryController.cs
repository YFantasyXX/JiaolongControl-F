using System.Runtime.InteropServices;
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
///   - 参数校验 0 &lt; 下限 &lt; 上限 ≤ 100; 电量 ≥ 上限时默认拒绝启用 (除非显式允许初始化放电)
///   - 每步提交前检查 mailbox 空闲 (0x8150==0) 与模式一致 (0x83C0==期望值), 不提交"盲命令"
///   - 提交后强制回读校验 (0x8152==0x55, 模式, native 高低阈值), 不一致则锁定通道
///   - 任意通讯失败后通道 poison, 拒绝后续一切 I/O, 只能人工 ResetChannel 复位
///   - 同一时间只允许一个 EC 操作 (非阻塞互斥)
///   - 0x83C1 bit4 关机标志仅只读展示, 不提供写入
/// </summary>
[ComVisible(true)]
[ClassInterface(ClassInterfaceType.AutoDual)]
public class BatteryController
{
    private static readonly Log Logger = Log.For<BatteryController>();
    private readonly object _opLock = new();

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
    /// 0 &lt; low &lt; high ≤ 100; 默认要求当前电量 &lt; high (否则首次启用可能触发固件放电)。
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
            return new CommandResult(true, $"已启用充电阈值：{low}% ~ {high}%", BuildStatus(after, ""));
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

    private static bool NativeStateClean(EcSnapshot s) => s.SubState == 0 && (s.R8395 & 0x07) == 0;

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
            error = $"当前电量 {detail} ≥ 上限 {high}%。首次启用时固件可能先保持停充甚至放电；" +
                    "请先放电到低于上限，或勾选「允许高电量初始化放电」后再试";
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
        if (before.Mode == ModeNative && before.State == StateNative &&
            (before.SubState == 2 || before.SubState == 3) &&
            before.NativeLow == low && before.NativeHigh == high)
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

    private static object BuildStatus(EcSnapshot? s, string error)
    {
        var cfg = Bridge.Instance.Config.Battery;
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
        };
    }

    /// <summary>
    /// 轻量充电阈值摘要 (供主页状态条, 5s 缓存): 只读 0x83C0 模式与 0x83A1/0x83A2 原生阈值,
    /// 读失败沿用上次成功值且不锁定通道。
    /// </summary>
    internal (bool Enabled, int Low, int High) GetChargeSummaryCached()
    {
        lock (_summaryGate)
        {
            if (Environment.TickCount64 - _summaryTick < 5000)
                return (_sumEnabled, _sumLow, _sumHigh);
        }

        bool enabled = false;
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
            }
            _summaryTick = Environment.TickCount64;
            return (_sumEnabled, _sumLow, _sumHigh);
        }
    }

    // ===================== 平台辅助 =====================

    private static readonly object _summaryGate = new();
    private static long _summaryTick;
    private static bool _sumEnabled;
    private static int _sumLow;
    private static int _sumHigh;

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
}
