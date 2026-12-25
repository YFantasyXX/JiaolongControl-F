using System.Diagnostics;
using System.IO;
using System.Management;
using System.Runtime.InteropServices;
using JiaoLongControl.Server.Core.Utils;

namespace JiaoLongControl.Server.Core.Controllers
{
    public class SystemInfoController
    {
        private static readonly Log Logger = Log.For<SystemInfoController>();

        // 系统概览整会话不变: 只查一次, 失败时清空缓存允许下次轮询重试
        private static Task<CommandResult>? _overviewTask;

        /// <summary>使用系统默认浏览器打开外部链接（仅允许 http/https）</summary>
        public CommandResult OpenUrl(string url)
        {
            try
            {
                if (string.IsNullOrWhiteSpace(url))
                {
                    return new CommandResult(false, "无效的链接地址");
                }

                url = url.Trim();
                if (!Uri.TryCreate(url, UriKind.Absolute, out var uri) ||
                    (uri.Scheme != Uri.UriSchemeHttp && uri.Scheme != Uri.UriSchemeHttps))
                {
                    return new CommandResult(false, "无效的链接地址");
                }

                Process.Start(new ProcessStartInfo
                {
                    FileName = uri.AbsoluteUri,
                    UseShellExecute = true
                });
                return new CommandResult(true, "已打开浏览器");
            }
            catch (Exception ex)
            {
                return new CommandResult(false, $"打开浏览器失败: {ex.Message}");
            }
        }

        public Task<CommandResult> GetSystemOverview()
        {
            var task = _overviewTask;
            if (task != null)
                return task;

            task = Task.Run(QuerySystemOverview);
            _overviewTask = task;
            _ = task.ContinueWith(t =>
            {
                if (!t.Result.Success)
                    _overviewTask = null;
            });
            return task;
        }

        private static CommandResult QuerySystemOverview()
        {
            var overview = new SystemOverview();
            var sw = Stopwatch.StartNew();

            try
            {
                // 获取 CPU 信息
                using (var searcher = new ManagementObjectSearcher("select Name from Win32_Processor"))
                {
                    foreach (var item in searcher.Get())
                    {
                        overview.CpuName = item["Name"]?.ToString()?.Trim() ?? "Unknown CPU";
                        break;
                    }
                }

                Logger.Info($"overview CPU: {sw.ElapsedMilliseconds}ms");
                sw.Restart();

                // 获取 独立显卡 信息 (排除集显)
                using (var searcher = new ManagementObjectSearcher("select Name from Win32_VideoController"))
                {
                    foreach (var item in searcher.Get())
                    {
                        var name = item["Name"]?.ToString() ?? "";
                        if (name.Contains("NVIDIA", StringComparison.OrdinalIgnoreCase) || 
                            name.Contains("AMD Radeon RX", StringComparison.OrdinalIgnoreCase))
                        {
                            overview.GpuName = name;
                            break;
                        }
                        // 如果没有独显，记录第一个找到的显卡
                        if (string.IsNullOrEmpty(overview.GpuName) || overview.GpuName == "Unknown GPU")
                        {
                            overview.GpuName = name;
                        }
                    }
                }

                Logger.Info($"overview GPU: {sw.ElapsedMilliseconds}ms");
                sw.Restart();

                // 获取 操作系统 信息
                using (var searcher = new ManagementObjectSearcher("select Caption, Version from Win32_OperatingSystem"))
                {
                    foreach (var item in searcher.Get())
                    {
                        var caption = item["Caption"]?.ToString()?.Replace("Microsoft", "").Trim();
                        overview.OsVersion = $"{caption}";
                        break;
                    }
                }

                Logger.Info($"overview OS: {sw.ElapsedMilliseconds}ms");
                sw.Restart();

                // 获取 内存 信息
                long totalCapacity = 0;
                string speed = "";
                using (var searcher = new ManagementObjectSearcher("select Capacity, Speed from Win32_PhysicalMemory"))
                {
                    foreach (var item in searcher.Get())
                    {
                        if (long.TryParse(item["Capacity"]?.ToString(), out long capacity))
                        {
                            totalCapacity += capacity;
                        }
                        if (string.IsNullOrEmpty(speed) && item["Speed"] != null)
                        {
                            speed = item["Speed"].ToString();
                        }
                    }
                }
                
                Logger.Info($"overview RAM: {sw.ElapsedMilliseconds}ms");
                sw.Stop();

                if (totalCapacity > 0)
                {
                    var gb = Math.Round((double)totalCapacity / (1024 * 1024 * 1024));
                    overview.MemoryInfo = $"{gb}GB {(string.IsNullOrEmpty(speed) ? "" : speed + "MHz")}".Trim();
                }

                return new CommandResult(true, "Success", overview);
            }
            catch (Exception ex)
            {
                return new CommandResult(false, $"Failed to get system info: {ex.Message}");
            }
        }

        public class SystemOverview
        {
            public string CpuName { get; set; } = "Unknown CPU";
            public string GpuName { get; set; } = "Unknown GPU";
            public string OsVersion { get; set; } = "Unknown OS";
            public string MemoryInfo { get; set; } = "Unknown Memory";
        }

        // ---------- 供电状态 (自动方案切换用) ----------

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

        /// <summary>当前是接电还是用电池 (ACLineStatus: 1=接电, 0=电池, 255=未知)</summary>
        public CommandResult GetPowerStatus()
        {
            try
            {
                if (!GetSystemPowerStatus(out var st))
                    return new CommandResult(false, "读取电源状态失败");
                bool known = st.ACLineStatus != 255;
                bool onAc = st.ACLineStatus == 1;
                int percent = st.BatteryLifePercent == 255 ? -1 : st.BatteryLifePercent;
                bool hasBattery = st.BatteryFlag != 128 && st.BatteryFlag != 255;
                return new CommandResult(true, "获取成功", new
                {
                    Known = known,
                    OnAc = onAc,
                    HasBattery = hasBattery,
                    BatteryPercent = percent,
                });
            }
            catch (Exception ex)
            {
                return new CommandResult(false, $"读取电源状态失败: {ex.Message}");
            }
        }

        // ---------- 内存 / 磁盘 使用情况 (主页监控用) ----------

        [StructLayout(LayoutKind.Sequential)]
        private struct MemoryStatusEx
        {
            public uint Length;
            public uint MemoryLoadPercent;
            public ulong TotalPhys;
            public ulong AvailPhys;
            public ulong TotalPageFile;
            public ulong AvailPageFile;
            public ulong TotalVirtual;
            public ulong AvailVirtual;
            public ulong AvailExtendedVirtual;
        }

        [DllImport("kernel32.dll", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool GlobalMemoryStatusEx(ref MemoryStatusEx buffer);

        /// <summary>
        /// 实时内存占用 + 固定磁盘使用率。
        /// 用 GlobalMemoryStatusEx 而不是 WMI: WMI 查询要几百毫秒, 这个调用是微秒级。
        /// 磁盘走 DriveInfo, 输出与资源管理器一致的 "已用 / 总容量"。
        /// </summary>
        public CommandResult GetStorageInfo()
        {
            try
            {
                var ms = new MemoryStatusEx { Length = (uint)Marshal.SizeOf<MemoryStatusEx>() };
                ulong memTotal = 0, memUsed = 0, memAvailable = 0;
                ulong pageTotal = 0, pageUsed = 0;
                uint memPercent = 0, pagePercent = 0;
                if (GlobalMemoryStatusEx(ref ms))
                {
                    memTotal = ms.TotalPhys;
                    memAvailable = ms.AvailPhys;
                    memUsed = ms.TotalPhys > ms.AvailPhys ? ms.TotalPhys - ms.AvailPhys : 0;
                    memPercent = ms.MemoryLoadPercent;
                    pageTotal = ms.TotalPageFile;
                    pageUsed = ms.TotalPageFile > ms.AvailPageFile ? ms.TotalPageFile - ms.AvailPageFile : 0;
                    pagePercent = pageTotal > 0 ? (uint)Math.Round(100.0 * pageUsed / pageTotal) : 0;
                }

                var disks = new List<object>();
                try
                {
                    foreach (var drive in DriveInfo.GetDrives())
                    {
                        try
                        {
                            if (!drive.IsReady || drive.DriveType != DriveType.Fixed) continue;
                            long total = drive.TotalSize;
                            if (total <= 0) continue;
                            long used = total - drive.AvailableFreeSpace;
                            disks.Add(new
                            {
                                Name = drive.Name.TrimEnd('\\'),
                                Label = drive.VolumeLabel ?? "",
                                TotalBytes = total,
                                UsedBytes = used,
                                Percent = (int)Math.Round(100.0 * used / total),
                            });
                        }
                        catch
                        {
                            // 单个分区读不到 (已卸载/权限) 跳过, 不影响其它分区
                        }
                    }
                }
                catch (Exception ex)
                {
                    Logger.Warn($"读取磁盘信息失败: {ex.Message}");
                }

                return new CommandResult(true, "获取成功", new
                {
                    Memory = new
                    {
                        TotalBytes = memTotal,
                        UsedBytes = memUsed,
                        AvailableBytes = memAvailable,
                        Percent = (int)memPercent,
                        PageFileTotalBytes = pageTotal,
                        PageFileUsedBytes = pageUsed,
                        PageFilePercent = (int)pagePercent,
                    },
                    Disks = disks,
                });
            }
            catch (Exception ex)
            {
                return new CommandResult(false, $"读取存储信息失败: {ex.Message}");
            }
        }
    }
}
