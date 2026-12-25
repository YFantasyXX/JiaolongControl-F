using System.Runtime.InteropServices;

namespace JiaoLongControl.Server.Core.Services;

/// <summary>Windows 电源状态读取 (AC / 电池 / 电量)。</summary>
public static class PowerState
{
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

    /// <summary>true=接通电源, false=电池, null=未知。</summary>
    public static bool? IsOnAc()
    {
        try
        {
            if (!GetSystemPowerStatus(out var st)) return null;
            if (st.ACLineStatus == 255) return null;
            return st.ACLineStatus == 1;
        }
        catch
        {
            return null;
        }
    }

    /// <summary>电池电量 0~100; 无电池/未知返回 -1。</summary>
    public static int BatteryPercent()
    {
        try
        {
            if (!GetSystemPowerStatus(out var st)) return -1;
            return st.BatteryLifePercent == 255 ? -1 : st.BatteryLifePercent;
        }
        catch
        {
            return -1;
        }
    }
}
