using System.Runtime.InteropServices;
using JiaoLongControl.Server.Core.Native;

namespace JiaoLongControl.Server.Core.Services;

/// <summary>一个 CCD (计算核心簇) 分组</summary>
public sealed class CpuCoreGroup
{
    /// <summary>分组序号 (0 起)</summary>
    public int Index { get; set; }

    /// <summary>分组显示名 (如 CCD0 / CCD1)</summary>
    public string Name { get; set; } = "";

    /// <summary>该分组包含的物理核心序号 (全局编号, 与 SMU 分核编号一致)</summary>
    public List<int> Cores { get; set; } = new();
}

/// <summary>CPU 物理核心拓扑 (按 CCD 分组)</summary>
public sealed class CpuTopology
{
    public int Cores { get; set; }
    public int Threads { get; set; }

    /// <summary>分组来源: die / l3 / single —— 前端用于说明分组依据</summary>
    public string Source { get; set; } = "single";

    public List<CpuCoreGroup> Groups { get; set; } = new();
}

/// <summary>
/// 读取 Windows 逻辑处理器拓扑, 把物理核心按 CCD 分组。
///
/// 数据来源 (按优先级):
///   1. RelationProcessorDie  (rel=5)  —— Windows 直接给出的 Die 拓扑, 最准
///   2. RelationCache level=3 (rel=2)  —— 每个 L3 域对应一个 CCD, 作为兜底
///   3. 单组 (探测失败时退回平铺)
///
/// 核心编号: RelationProcessorCore (rel=0) 的记录顺序 (即逻辑处理器升序),
/// 与 SMU 分核编号 (0..N-1) 保持一致。
/// </summary>
public static class CpuTopologyService
{
    private const int RelProcessorCore = LogicalProcessorRelationship.RelationProcessorCore;
    private const int RelCache = LogicalProcessorRelationship.RelationCache;
    private const int RelProcessorDie = LogicalProcessorRelationship.RelationProcessorDie;

    // PROCESSOR_RELATIONSHIP: Flags(0) EfficiencyClass(1) Reserved[20](2..21) GroupCount(22) GroupMask[](24)
    private const int ProcessorRelGroupCountOffset = 22;
    private const int ProcessorRelGroupMaskOffset = 24;

    // CACHE_RELATIONSHIP: Level(0) Assoc(1) LineSize(2..3) CacheSize(4..7) Type(8..11)
    //                     Reserved[18](12..29) GroupCount(30) GroupMask[](32)
    private const int CacheRelLevelOffset = 0;
    private const int CacheRelGroupCountOffset = 30;
    private const int CacheRelGroupMaskOffset = 32;

    // x64 GROUP_AFFINITY: KAFFINITY Mask(8) + WORD Rsvd[3](6) + WORD Group(2) => 16 字节
    private const int GroupAffinitySize = 16;
    private const int GroupAffinityGroupOffset = 14;

    private static readonly object Gate = new();
    private static CpuTopology? _cached;

    public static CpuTopology Read()
    {
        lock (Gate)
        {
            if (_cached != null) return _cached;
            try
            {
                _cached = Probe();
            }
            catch
            {
                _cached = new CpuTopology
                {
                    Cores = Environment.ProcessorCount / 2,
                    Threads = Environment.ProcessorCount,
                    Source = "single",
                    Groups = new List<CpuCoreGroup>
                    {
                        new CpuCoreGroup { Index = 0, Name = "核心组 0" },
                    },
                };
            }
            return _cached;
        }
    }

    private static CpuTopology Probe()
    {
        // 1) 物理核心 -> 逻辑处理器集合
        var coreLps = ReadCoreLogicalProcessors();
        int coreCount = coreLps.Count;

        // 2) CCD 分组 (Die 优先, L3 兜底)
        var groups = new List<(string name, HashSet<int> lps)>();
        string source = "single";

        var dies = ReadDieLogicalProcessors();
        if (dies.Count >= 2)
        {
            source = "die";
            foreach (var die in dies)
                groups.Add(($"CCD{groups.Count}", die));
        }
        else
        {
            var l3Domains = ReadL3LogicalProcessors();
            if (l3Domains.Count >= 2)
            {
                source = "l3";
                foreach (var dom in l3Domains)
                    groups.Add(($"CCD{groups.Count}", dom));
            }
        }

        var topo = new CpuTopology
        {
            Cores = coreCount,
            Threads = Environment.ProcessorCount,
            Source = source,
        };

        if (groups.Count == 0)
        {
            // 探测不到分组信息: 全部核心归一组
            var all = new CpuCoreGroup { Index = 0, Name = "核心组 0" };
            for (int i = 0; i < coreCount; i++) all.Cores.Add(i);
            topo.Groups.Add(all);
            return topo;
        }

        // 3) 核心归组: 核心的逻辑处理器与分组掩码有交集即属于该组
        var result = groups
            .Select((g, i) => new CpuCoreGroup { Index = i, Name = g.name })
            .ToList();

        for (int core = 0; core < coreCount; core++)
        {
            var lps = coreLps[core];
            int target = -1;
            for (int gi = 0; gi < groups.Count; gi++)
            {
                if (lps.Overlaps(groups[gi].lps))
                {
                    target = gi;
                    break;
                }
            }
            if (target < 0) target = 0;
            result[target].Cores.Add(core);
        }

        // 过滤掉空组 (极端拓扑下可能出现)
        var nonEmpty = result.Where(g => g.Cores.Count > 0).ToList();
        if (nonEmpty.Count == 0)
        {
            var all = new CpuCoreGroup { Index = 0, Name = "核心组 0" };
            for (int i = 0; i < coreCount; i++) all.Cores.Add(i);
            topo.Groups.Add(all);
            return topo;
        }

        for (int i = 0; i < nonEmpty.Count; i++)
        {
            nonEmpty[i].Index = i;
            nonEmpty[i].Name = $"CCD{i}";
            topo.Groups.Add(nonEmpty[i]);
        }
        return topo;
    }

    /// <summary>读取物理核心列表, 每项是该核心占用的逻辑处理器 (全局编号) 集合</summary>
    private static List<HashSet<int>> ReadCoreLogicalProcessors()
    {
        var list = new List<HashSet<int>>();
        foreach (var rec in Query(RelProcessorCore))
        {
            var masks = ReadProcessorRelGroupMasks(rec.Data);
            list.Add(ExpandMasks(masks));
        }
        return list;
    }

    /// <summary>读取 Die (CCD) 拓扑, 每个 Die 返回其逻辑处理器集合</summary>
    private static List<HashSet<int>> ReadDieLogicalProcessors()
    {
        var list = new List<HashSet<int>>();
        foreach (var rec in Query(RelProcessorDie))
        {
            var masks = ReadProcessorRelGroupMasks(rec.Data);
            list.Add(ExpandMasks(masks));
        }
        return list;
    }

    /// <summary>读取 L3 缓存域 (每个 L3 域对应一个 CCD), 兜底用</summary>
    private static List<HashSet<int>> ReadL3LogicalProcessors()
    {
        var list = new List<HashSet<int>>();
        foreach (var rec in Query(RelCache))
        {
            if (rec.Data.Length <= CacheRelLevelOffset) continue;
            byte level = rec.Data[CacheRelLevelOffset];
            if (level != 3) continue;

            var masks = ReadCacheRelGroupMasks(rec.Data);
            var lps = ExpandMasks(masks);
            if (lps.Count > 0) list.Add(lps);
        }
        return list;
    }

    /// <summary>把 (mask, group) 列表展开为全局逻辑处理器编号集合</summary>
    private static HashSet<int> ExpandMasks(List<(ulong mask, ushort group)> masks)
    {
        var lps = new HashSet<int>();
        foreach (var (mask, group) in masks)
        {
            for (int bit = 0; bit < 64; bit++)
            {
                if ((mask & (1UL << bit)) != 0)
                    lps.Add(group * 64 + bit);
            }
        }
        return lps;
    }

    private static List<(ulong mask, ushort group)> ReadProcessorRelGroupMasks(byte[] data)
    {
        var result = new List<(ulong, ushort)>();
        if (data.Length < ProcessorRelGroupCountOffset + 2) return result;
        ushort count = BitConverter.ToUInt16(data, ProcessorRelGroupCountOffset);
        if (count == 0) return result;

        for (int i = 0; i < count; i++)
        {
            int off = ProcessorRelGroupMaskOffset + i * GroupAffinitySize;
            if (off + GroupAffinitySize > data.Length) break;
            ulong mask = BitConverter.ToUInt64(data, off);
            ushort group = BitConverter.ToUInt16(data, off + GroupAffinityGroupOffset);
            result.Add((mask, group));
        }
        return result;
    }

    private static List<(ulong mask, ushort group)> ReadCacheRelGroupMasks(byte[] data)
    {
        var result = new List<(ulong, ushort)>();
        if (data.Length < CacheRelGroupCountOffset + 2) return result;
        ushort count = BitConverter.ToUInt16(data, CacheRelGroupCountOffset);
        if (count == 0) return result;

        for (int i = 0; i < count; i++)
        {
            int off = CacheRelGroupMaskOffset + i * GroupAffinitySize;
            if (off + GroupAffinitySize > data.Length) break;
            ulong mask = BitConverter.ToUInt64(data, off);
            ushort group = BitConverter.ToUInt16(data, off + GroupAffinityGroupOffset);
            result.Add((mask, group));
        }
        return result;
    }

    private readonly record struct TopologyRecord(byte[] Data);

    /// <summary>
    /// 查询一类拓扑关系, 返回各记录的负载数据副本。
    /// 必须拷贝: 底层缓冲区查询结束即释放, 指针不能外传。
    /// </summary>
    private static List<TopologyRecord> Query(int relationship)
    {
        var result = new List<TopologyRecord>();
        uint len = 0;
        Kernel32.GetLogicalProcessorInformationEx(relationship, IntPtr.Zero, ref len);
        if (len == 0) return result;

        IntPtr buffer = Marshal.AllocHGlobal((int)len);
        try
        {
            if (!Kernel32.GetLogicalProcessorInformationEx(relationship, buffer, ref len))
                return result;

            int offset = 0;
            while (offset + 8 <= (int)len)
            {
                // SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX: Relationship(4) Size(4) Data(...)
                int size = Marshal.ReadInt32(buffer, offset + 4);
                if (size <= 8) break;
                int dataSize = size - 8;
                var data = new byte[dataSize];
                Marshal.Copy(IntPtr.Add(buffer, offset + 8), data, 0, dataSize);
                result.Add(new TopologyRecord(data));
                offset += size;
            }
        }
        finally
        {
            Marshal.FreeHGlobal(buffer);
        }
        return result;
    }
}
