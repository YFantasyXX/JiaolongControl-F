using System.Runtime.InteropServices;

namespace JiaoLongControl.Server.Core.Native;

public static class Kernel32
{
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Auto)]
    public static extern IntPtr LoadLibrary(string lpFileName);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool FreeLibrary(IntPtr hModule);

    [DllImport("kernel32.dll")]
    public static extern IntPtr GetCurrentThread();

    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern IntPtr SetThreadAffinityMask(IntPtr hThread, IntPtr dwThreadAffinityMask);

    /// <summary>
    /// 查询系统逻辑处理器拓扑 (缓存/核心/封装/Die/NUMA 关系)。
    /// relationship 取值见 <see cref="LogicalProcessorRelationship"/>。
    /// </summary>
    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool GetLogicalProcessorInformationEx(
        int relationship,
        IntPtr buffer,
        ref uint bufferLength);
}

/// <summary>LOGICAL_PROCESSOR_RELATIONSHIP 枚举值 (Windows SDK um/winnt.h)。</summary>
public static class LogicalProcessorRelationship
{
    public const int RelationProcessorCore = 0;
    public const int RelationNumaNode = 1;
    public const int RelationCache = 2;
    public const int RelationProcessorPackage = 3;
    public const int RelationGroup = 4;
    public const int RelationProcessorDie = 5;
    public const int RelationNumaNodeEx = 6;
    public const int RelationProcessorModule = 7;
}