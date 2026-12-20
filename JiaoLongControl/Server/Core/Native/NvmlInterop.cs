using System.IO;
using System.Runtime.InteropServices;

namespace JiaoLongControl.Server.Core.Native;

/// <summary>
/// NVIDIA NVML (nvml.dll, 随驱动分发) 的最小互操作层。
/// nvidia-smi 本身就是 NVML 的前端, 本层替代原先经命令行子进程实现的
/// 锁频/功耗控制, 免去进程创建与文本解析, 错误码也结构化。
/// 锁频与功耗写入需要管理员权限 (程序清单已保证)。
/// </summary>
internal static class NvmlInterop
{
    private const int NvmlClockSm = 1;
    private const int NvmlClockMem = 2;

    private const string DllName = "nvml.dll";

    private static readonly object InitLock = new();
    private static bool _dllResolved;
    private static bool _initialized;

    // --- 原生导出 (nvmlReturn_t = int, 全部 cdecl) ---

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern int nvmlInit_v2();

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern int nvmlShutdown();

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern int nvmlDeviceGetHandleByIndex_v2(uint index, out IntPtr device);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern int nvmlDeviceSetGpuLockedClocks(IntPtr device, uint minGpuClockMHz, uint maxGpuClockMHz);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern int nvmlDeviceResetGpuLockedClocks(IntPtr device);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern int nvmlDeviceSetMemoryLockedClocks(IntPtr device, uint minMemClockMHz, uint maxMemClockMHz);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern int nvmlDeviceResetMemoryLockedClocks(IntPtr device);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern int nvmlDeviceGetMaxClockInfo(IntPtr device, int type, out uint clock);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern int nvmlDeviceGetPowerUsage(IntPtr device, out uint milliwatts);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern int nvmlDeviceGetPowerManagementLimit(IntPtr device, out uint milliwatts);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern int nvmlDeviceGetFanSpeed(IntPtr device, out uint percent);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern int nvmlDeviceGetPerformanceState(IntPtr device, out int pState);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern int nvmlDeviceGetCurrentClocksThrottleReasons(IntPtr device, out ulong reasons);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern int nvmlDeviceGetCurrPcieLinkGeneration(IntPtr device, out uint gen);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern int nvmlDeviceGetCurrPcieLinkWidth(IntPtr device, out uint width);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern int nvmlDeviceGetMemoryInfo(IntPtr device, out NvmlMemory memory);

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern int nvmlDeviceGetTemperature(IntPtr device, int sensorType, out uint temp);

    [StructLayout(LayoutKind.Sequential)]
    private struct NvmlMemory
    {
        public ulong Total;
        public ulong Free;
        public ulong Used;
    }

    [DllImport(DllName, CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr nvmlErrorString(int result);

    // --- 生命周期 ---

    /// <summary>首次调用时解析 nvml.dll 并初始化 NVML, 幂等。整个进程保持初始化。</summary>
    public static void EnsureInitialized()
    {
        lock (InitLock)
        {
            if (_initialized)
                return;
            ResolveDll();
            Check(nvmlInit_v2(), "nvmlInit_v2");
            _initialized = true;
        }
    }

    /// <summary>尽力关闭 NVML (卸载模块无意义, 句柄绑定由 DllImport 维护)。</summary>
    public static void Release()
    {
        lock (InitLock)
        {
            if (!_initialized)
                return;
            try { nvmlShutdown(); } catch { }
            _initialized = false;
        }
    }

    /// <summary>
    /// 新版驱动把 nvml.dll 放进 System32, 标准搜索即可命中;
    /// 旧版驱动只装在 NVSMI 目录, 需以绝对路径预加载。加载进进程后,
    /// 下方 DllImport("nvml.dll") 的绑定会命中已加载模块。
    /// </summary>
    private static void ResolveDll()
    {
        if (_dllResolved)
            return;
        if (Kernel32.LoadLibrary(DllName) == IntPtr.Zero)
        {
            string legacy = Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles),
                "NVIDIA Corporation", "NVSMI", DllName);
            if (!File.Exists(legacy) || Kernel32.LoadLibrary(legacy) == IntPtr.Zero)
                throw new InvalidOperationException("未找到 nvml.dll, 请确认已安装 NVIDIA 显卡驱动");
        }
        _dllResolved = true;
    }

    /// <summary>锁频/锁显存共用核心：范围颠倒自动交换，errName 仅用于失败消息。</summary>
    private static void SetLockedClockRange(int gpuIndex, int minMhz, int maxMhz, SetLockedClocks api, string errName)
    {
        if (minMhz > maxMhz)
            (minMhz, maxMhz) = (maxMhz, minMhz);
        EnsureInitialized();
        var device = GetDevice(gpuIndex);
        Check(api(device, (uint)Math.Max(0, minMhz), (uint)Math.Max(0, maxMhz)), errName);
    }

    private static void ResetLockedClockRange(int gpuIndex, ResetLockedClocks api, string errName)
    {
        EnsureInitialized();
        var device = GetDevice(gpuIndex);
        Check(api(device), errName);
    }

    /// <summary>
    /// 下限模式: 核心频率锁定在 [minMhz, 驱动最大SM频率],
    /// 负载下可自然睿频到上限, 不会降频到 minMhz 以下。
    /// minMhz 超过驱动上限时收敛为钉死在上限。
    /// </summary>
    public static void SetGpuClockFloor(int gpuIndex, int minMhz)
    {
        int max = (int)GetMaxClock(gpuIndex, NvmlClockSm);
        SetGpuLockedClocks(gpuIndex, Math.Min(minMhz, max), max);
    }

    /// <summary>显式范围锁核频 (min=max 即钉死)。</summary>
    public static void SetGpuLockedClocks(int gpuIndex, int minMhz, int maxMhz)
        => SetLockedClockRange(gpuIndex, minMhz, maxMhz, nvmlDeviceSetGpuLockedClocks, "nvmlDeviceSetGpuLockedClocks");

    public static void ResetGpuLockedClocks(int gpuIndex)
        => ResetLockedClockRange(gpuIndex, nvmlDeviceResetGpuLockedClocks, "nvmlDeviceResetGpuLockedClocks");

    /// <summary>下限模式锁显存频率, 语义同 <see cref="SetGpuClockFloor"/>。</summary>
    public static void SetMemoryClockFloor(int gpuIndex, int minMhz)
    {
        int max = (int)GetMaxClock(gpuIndex, NvmlClockMem);
        SetMemoryLockedClocks(gpuIndex, Math.Min(minMhz, max), max);
    }

    /// <summary>显式范围锁显存频率 (min=max 即钉死)。</summary>
    public static void SetMemoryLockedClocks(int gpuIndex, int minMhz, int maxMhz)
        => SetLockedClockRange(gpuIndex, minMhz, maxMhz, nvmlDeviceSetMemoryLockedClocks, "nvmlDeviceSetMemoryLockedClocks");

    public static void ResetMemoryLockedClocks(int gpuIndex)
        => ResetLockedClockRange(gpuIndex, nvmlDeviceResetMemoryLockedClocks, "nvmlDeviceResetMemoryLockedClocks");

    /// <summary>
    /// 驱动当前生效的最大 SM 频率 (MHz)。应用曲线偏移后该读数是否随偏移上移,
    /// 是「锁频上限是否动态含偏移」的观测点 — 决定锁最低频率与超频能否共存。
    /// </summary>
    public static int GetMaxSmClockMhz(int gpuIndex)
    {
        return (int)GetMaxClock(gpuIndex, NvmlClockSm);
    }

    /// <summary>整卡功耗 (W)。NVML 返回毫瓦, 注意 8bit 精度, 显示取一位小数无意义, 直接取整。</summary>
    public static double GetGpuPowerWatts(int gpuIndex)
    {
        var device = GetDevice(gpuIndex);
        Check(nvmlDeviceGetPowerUsage(device, out uint milliwatts), "nvmlDeviceGetPowerUsage");
        return milliwatts / 1000.0;
    }

    /// <summary>驱动当前生效的功耗上限 (W, nvmlDeviceGetPowerManagementLimit)。</summary>
    public static double GetGpuPowerLimitWatts(int gpuIndex)
    {
        var device = GetDevice(gpuIndex);
        Check(nvmlDeviceGetPowerManagementLimit(device, out uint milliwatts), "nvmlDeviceGetPowerManagementLimit");
        return milliwatts / 1000.0;
    }

    /// <summary>显卡风扇转速百分比 (0~100, nvmlDeviceGetFanSpeed)。</summary>
    public static int GetGpuFanPercent(int gpuIndex)
    {
        var device = GetDevice(gpuIndex);
        Check(nvmlDeviceGetFanSpeed(device, out uint percent), "nvmlDeviceGetFanSpeed");
        return (int)percent;
    }

    /// <summary>性能状态 P-State (0=P0 最高性能, 越大越省电; 常见 0/2/5/8)。</summary>
    public static int GetGpuPerformanceState(int gpuIndex)
    {
        var device = GetDevice(gpuIndex);
        Check(nvmlDeviceGetPerformanceState(device, out int state), "nvmlDeviceGetPerformanceState");
        return state;
    }

    /// <summary>当前降频/节流原因位掩码, 已翻译为中文原因列表; 无节流返回 “无”。</summary>
    public static string GetGpuThrottleReasons(int gpuIndex)
    {
        var device = GetDevice(gpuIndex);
        Check(nvmlDeviceGetCurrentClocksThrottleReasons(device, out ulong bits),
            "nvmlDeviceGetCurrentClocksThrottleReasons");
        if (bits == 0) return "无";
        var reasons = new List<string>();
        if ((bits & 0x1) != 0) reasons.Add("空闲");
        if ((bits & 0x2) != 0) reasons.Add("应用时钟设置");
        if ((bits & 0x4) != 0) reasons.Add("功耗墙");
        if ((bits & 0x8) != 0) reasons.Add("硬件降频");
        if ((bits & 0x10) != 0) reasons.Add("同步加速");
        if ((bits & 0x20) != 0) reasons.Add("温度墙");
        if ((bits & 0x40) != 0) reasons.Add("硬件温度墙");
        if ((bits & 0x80) != 0) reasons.Add("功耗制动");
        if ((bits & 0x100) != 0) reasons.Add("显示时钟限制");
        return reasons.Count > 0 ? string.Join(" / ", reasons) : $"0x{bits:X}";
    }

    /// <summary>当前 PCIe 链路代际与位宽 (如 Gen4 x8)。</summary>
    public static (int Gen, int Width) GetGpuPcieLink(int gpuIndex)
    {
        var device = GetDevice(gpuIndex);
        Check(nvmlDeviceGetCurrPcieLinkGeneration(device, out uint gen), "nvmlDeviceGetCurrPcieLinkGeneration");
        Check(nvmlDeviceGetCurrPcieLinkWidth(device, out uint width), "nvmlDeviceGetCurrPcieLinkWidth");
        return ((int)gen, (int)width);
    }

    /// <summary>显存占用 (MB), 来自 nvmlDeviceGetMemoryInfo。</summary>
    public static (double TotalMb, double UsedMb, double FreeMb) GetGpuMemoryInfo(int gpuIndex)
    {
        var device = GetDevice(gpuIndex);
        Check(nvmlDeviceGetMemoryInfo(device, out NvmlMemory memory), "nvmlDeviceGetMemoryInfo");
        const double mb = 1024.0 * 1024.0;
        return (memory.Total / mb, memory.Used / mb, memory.Free / mb);
    }

    /// <summary>驱动温度读数 (°C)。sensorType: 0=GPU 核心。</summary>
    public static int GetGpuTemperatureC(int gpuIndex, int sensorType = 0)
    {
        var device = GetDevice(gpuIndex);
        Check(nvmlDeviceGetTemperature(device, sensorType, out uint temp), "nvmlDeviceGetTemperature");
        return (int)temp;
    }

    /// <summary>驱动允许的最大显存频率 (MHz, clockType=2)。</summary>
    public static int GetMaxMemClockMhz(int gpuIndex)
    {
        return (int)GetMaxClock(gpuIndex, NvmlClockMem);
    }

    // --- 内部工具 ---

    private static IntPtr GetDevice(int gpuIndex)
    {
        EnsureInitialized();
        var device = IntPtr.Zero;
        Check(nvmlDeviceGetHandleByIndex_v2((uint)Math.Max(0, gpuIndex), out device),
            "nvmlDeviceGetHandleByIndex_v2");
        return device;
    }

    private static uint GetMaxClock(int gpuIndex, int clockType)
    {
        var device = GetDevice(gpuIndex);
        Check(nvmlDeviceGetMaxClockInfo(device, clockType, out uint mhz), "nvmlDeviceGetMaxClockInfo");
        return mhz;
    }

    private static void Check(int result, string api)
    {
        if (result == 0)
            return;
        string text = "";
        try { text = Marshal.PtrToStringAnsi(nvmlErrorString(result)) ?? ""; } catch { }
        throw new InvalidOperationException($"NVML {api} 失败 (代码 {result}): {text}");
    }

    // --- 锁频控制 ---

    private delegate int SetLockedClocks(IntPtr device, uint minMhz, uint maxMhz);

    private delegate int ResetLockedClocks(IntPtr device);
}
