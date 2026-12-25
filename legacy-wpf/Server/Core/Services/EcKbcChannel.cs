using System.Diagnostics;
using JiaoLongControl.Server.Core.Drivers;
using JiaoLongControl.Server.Core.Utils;
using JiaoLongControl.Server.Interop;

namespace JiaoLongControl.Server.Core.Services;

/// <summary>
/// 宝龙达 (Bitland) / 同方 EC 的 KBC 事务通道: 状态/命令口 0x66 + 数据口 0x62;
/// 命令 0x92 = 读 EC RAM, 0x93 = 写 EC RAM (地址高字节先发, 再发低字节, 写命令再跟数据字节)。
/// 协议移植自 Zcodeoooo/JiaoLong16Pro-Battery-threshold (BM5235/MRID6 固件分析) —— 宝龙达模具的
/// EC 内存布局 (0x8150~0x8154 mailbox, 0x83C0 mode, 0x83A0~0x83A2 等) 与该分析一致时可用。
///
/// 安全约束 (与参考实现一致):
/// - 任何一次事务失败 (含超时/状态口异常/EC 忙) 立即进入 poisoned 状态, 之后拒绝一切 I/O,
///   必须由用户显式调用 <see cref="ResetPoison"/> 复位; 绝不自动重试。
/// - 每次事务独占 <see cref="Blding64.IoLock"/>, 与现有 ACPI-EC (0x4E/0x4F) 通道串行访问同一颗 EC。
/// - 读/写地址与写入值均经过白名单校验, 只允许分析过的 mailbox/状态寄存器。
/// </summary>
public static class EcKbcChannel
{
    public const ushort PortStatus = 0x66;
    public const ushort PortData = 0x62;
    private const byte CmdRead = 0x92;
    private const byte CmdWrite = 0x93;
    /// <summary>单步端口等待上限。EC 在风扇 PWM 写入 / 电池轮询期间可能短暂忙, 250ms 太紧会误判超时。</summary>
    private const int TimeoutMs = 600;
    private static readonly Log Logger = Log.For(nameof(EcKbcChannel));

    private static readonly object StateGate = new();
    private static bool _poisoned;
    private static string _poisonReason = "";

    public static bool IsPoisoned
    {
        get { lock (StateGate) return _poisoned; }
    }

    public static string PoisonReason
    {
        get { lock (StateGate) return _poisonReason; }
    }

    /// <summary>协议层校验失败 (如 mailbox 回读不一致) 时由调用方标记锁定; 需人工 Reset。</summary>
    public static void MarkPoisoned(string reason)
    {
        lock (StateGate)
        {
            _poisoned = true;
            _poisonReason = reason;
        }
        Logger.Warn("EC KBC 通道已锁定: " + reason);
    }

    public static void ResetPoison()
    {
        lock (StateGate)
        {
            _poisoned = false;
            _poisonReason = "";
        }
        Logger.Info("EC KBC 通道已人工重置");
    }

    /// <summary>允许读取的 EC RAM 地址白名单 (只读寄存器: mailbox / 状态 / 固件版本)</summary>
    public static readonly HashSet<ushort> AllowedReadAddresses = new()
    {
        // mailbox 与充电策略状态
        0x8150, 0x8151, 0x8152, 0x8153, 0x8154,
        0x83C0, 0x8370, 0x8394, 0x8395, 0x83A0, 0x83A1, 0x83A2,
        0x837C, 0x837D, 0x8460, 0x847C, 0x83C1,
        // 固件版本 0x8410..0x8413
        0x8410, 0x8411, 0x8412, 0x8413,
        // EC 内部温度寄存器 TSR6..TSR9 (只读): TSR6=CPU 温度, TSR7/TSR8 为附加温度通道
        0x841C, 0x841D, 0x841E, 0x841F,
    };

    /// <summary>
    /// 允许写入的 (地址, 值) 白名单: 只限 mailbox 子命令/触发/阈值参数。
    /// 0x8150 只允许写 0x10 (触发); 0x8151 只允许 0x0D/0x0E/0x0F; 0x8153/0x8154 只允许 1..100 的百分比。
    /// 不写 0x83A0/0x83C0/0x83C1 等固件内部状态。
    /// </summary>
    public static bool IsAllowedWrite(ushort address, byte value)
    {
        return address switch
        {
            0x8150 => value == 0x10,
            0x8151 => value is 0x0D or 0x0E or 0x0F,
            0x8153 or 0x8154 => value >= 1 && value <= 100,
            _ => false,
        };
    }

    private static Blding64? Acquire(out string error)
    {
        error = "";
        Blding64? drv;
        try
        {
            drv = Bridge.Instance.Fan;
        }
        catch (Exception ex)
        {
            error = $"无法获取 EC 驱动：{ex.Message}";
            return null;
        }
        if (drv == null || !drv.IsInitialized)
        {
            error = "EC 驱动未初始化（需以管理员身份运行）";
            return null;
        }
        if (IsPoisoned)
        {
            error = $"EC 通道已锁定：{PoisonReason}（确认状态后点击「重置通道」）";
            return null;
        }
        return drv;
    }

    /// <summary>等待状态口满足 (status &amp; mask) == expected; status 0xFF 视为控制器不可用。</summary>
    private static bool WaitFor(Blding64 drv, byte mask, byte expected, out string error)
    {
        error = "";
        var sw = Stopwatch.StartNew();
        while (true)
        {
            if (!drv.IoRead(PortStatus, out byte status))
            {
                error = "读取 EC 状态口 0x66 失败";
                return false;
            }
            if (status == 0xFF)
            {
                error = "EC 状态为 0xFF（控制器/通道不可用）";
                return false;
            }
            if ((status & mask) == expected) return true;
            if (sw.ElapsedMilliseconds >= TimeoutMs)
            {
                error = "EC 端口等待超时，事务状态不确定";
                return false;
            }
            Thread.Sleep(1);
        }
    }

    /// <summary>
    /// 一次完整 KBC 事务 (调用方必须已持有 <see cref="Blding64.IoLock"/>)。
    /// 失败返回 false, 由调用方标 poison。
    /// </summary>
    private static bool Transact(Blding64 drv, byte command, ReadOnlySpan<byte> data, bool expectOutput,
        out byte output, out string error)
    {
        output = 0;
        error = "";

        if (!drv.IoRead(PortStatus, out byte status))
        {
            error = "读取 EC 状态口 0x66 失败";
            return false;
        }
        if (status == 0xFF)
        {
            error = "EC 状态为 0xFF（控制器/通道不可用）";
            return false;
        }
        // 不抢占他人输出/未处理的 SCI 事件
        if ((status & 0x23) != 0)
        {
            error = $"EC 忙或 SCI 待处理 (0x{status:X2})，未提交命令";
            return false;
        }

        if (!drv.IoWrite(PortStatus, command))
        {
            error = "写入 EC 命令口 0x66 失败";
            return false;
        }

        foreach (byte value in data)
        {
            if (!WaitFor(drv, 0x02, 0x00, out error)) return false; // IBF 清空
            if (!drv.IoWrite(PortData, value))
            {
                error = "写入 EC 数据口 0x62 失败";
                return false;
            }
            if (!WaitFor(drv, 0x02, 0x00, out error)) return false;
        }

        if (expectOutput)
        {
            if (!WaitFor(drv, 0x01, 0x01, out error)) return false; // OBF 置位
            if (!drv.IoRead(PortData, out output))
            {
                error = "读取 EC 数据口 0x62 失败";
                return false;
            }
        }
        return true;
    }

    /// <summary>
    /// 读 EC RAM 单字节 (0x92, 地址高字节先发)。读本身无副作用: 偶发超时/忙只返回错误,
    /// 不锁定通道, 下一轮轮询自动恢复; <paramref name="poisonOnFail"/>=true 时由调用方要求锁定
    /// (如写事务中途的校验读)。
    /// </summary>
    public static bool Read(ushort address, out byte value, out string error, bool poisonOnFail = false)
    {
        value = 0;
        error = "";
        if (!AllowedReadAddresses.Contains(address))
        {
            error = $"读取地址 0x{address:X4} 不在白名单内";
            return false;
        }

        var drv = Acquire(out error);
        if (drv == null) return false;

        lock (Blding64.IoLock)
        {
            if (Transact(drv, CmdRead, new[] { (byte)(address >> 8), (byte)(address & 0xFF) }, true,
                    out value, out error))
                return true;
            if (poisonOnFail) MarkPoisoned(error);
            return false;
        }
    }

    /// <summary>写 EC RAM 单字节 (0x93, 地址高字节先发, 再跟数据)。只接受白名单内的 (地址, 值)。</summary>
    public static bool Write(ushort address, byte value, out string error)
    {
        error = "";
        if (!IsAllowedWrite(address, value))
        {
            error = $"写入 (0x{address:X4}=0x{value:X2}) 不在白名单内，已拒绝";
            return false;
        }

        var drv = Acquire(out error);
        if (drv == null) return false;

        lock (Blding64.IoLock)
        {
            if (Transact(drv, CmdWrite,
                    new[] { (byte)(address >> 8), (byte)(address & 0xFF), value }, false,
                    out _, out error))
                return true;
            MarkPoisoned(error);
            return false;
        }
    }
}
