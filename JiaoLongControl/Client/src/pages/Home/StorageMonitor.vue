<script setup lang="ts">
import {computed} from 'vue'
import type {StorageDiskInfo, StorageInfo} from '@/utils/bridge'

/**
 * 主页存储与内存监控。
 * 数据来自 SystemInfo.GetStorageInfo()（GlobalMemoryStatusEx + DriveInfo），
 * 布局参考"环 + 名称 + 已用/总量"：内存占左侧独立列，各磁盘分区两列排开。
 */
const props = defineProps<{ storage: StorageInfo | null }>()

const mem = computed(() => props.storage?.Memory ?? {TotalBytes: 0, UsedBytes: 0, Percent: 0})
const disks = computed<StorageDiskInfo[]>(() => props.storage?.Disks ?? [])

function fmtSize(bytes: number) {
  const gb = bytes / 1073741824
  if (gb >= 1024) return `${(gb / 1024).toFixed(1)} TB`
  if (gb >= 10) return `${Math.round(gb)} GB`
  return `${gb.toFixed(1)} GB`
}

/** 使用率配色: 常规绿 → 偏高橙 → 接近满红 */
function colorFor(percent: number) {
  if (percent >= 90) return '#f43f5e'
  if (percent >= 75) return '#f59e0b'
  return '#10b981'
}

/** SVG circle 环配合 pathLength=100: dasharray 直接写百分比 */
function ringDash(percent: number) {
  const p = Math.max(0, Math.min(100, percent || 0))
  return `${p} ${100 - p}`
}
</script>

<template>
  <div class="glass-card p-6 flex flex-col">
    <h2 class="text-[15px] font-medium text-ink/90 mb-4">存储与内存</h2>

    <div class="flex-1 flex flex-wrap items-center gap-x-8 gap-y-5">
      <!-- 内存 -->
      <div class="flex items-center justify-center gap-3 pr-8 border-r border-ink/[0.08] shrink-0">
        <div class="relative w-14 h-14">
          <svg viewBox="0 0 36 36" class="w-full h-full -rotate-90">
            <circle cx="18" cy="18" r="15.5" fill="none" class="ring-track" stroke-width="3" />
            <circle
              cx="18"
              cy="18"
              r="15.5"
              fill="none"
              :stroke="colorFor(mem.Percent)"
              stroke-width="3"
              stroke-linecap="round"
              pathLength="100"
              :stroke-dasharray="ringDash(mem.Percent)"
            />
          </svg>
          <span class="absolute inset-0 flex items-center justify-center text-[11px] font-bold font-mono">
            {{ mem.Percent }}%
          </span>
        </div>
        <div>
          <div class="text-xs text-ink/90">内存</div>
          <div class="text-[11px] text-gray-500 font-mono mt-0.5">
            {{ fmtSize(mem.UsedBytes) }} / {{ fmtSize(mem.TotalBytes) }}
          </div>
        </div>
      </div>

      <!-- 磁盘分区 -->
      <div
        v-if="disks.length > 0"
        class="flex-1 grid grid-cols-1 sm:grid-cols-2 xl:grid-cols-3 gap-x-6 gap-y-3 min-w-[260px]"
      >
        <div v-for="d in disks" :key="d.Name" class="flex items-center gap-3 min-w-0">
          <div class="relative w-11 h-11 shrink-0">
            <svg viewBox="0 0 36 36" class="w-full h-full -rotate-90">
              <circle cx="18" cy="18" r="15.5" fill="none" class="ring-track" stroke-width="3.2" />
              <circle
                cx="18"
                cy="18"
                r="15.5"
                fill="none"
                :stroke="colorFor(d.Percent)"
                stroke-width="3.2"
                stroke-linecap="round"
                pathLength="100"
                :stroke-dasharray="ringDash(d.Percent)"
              />
            </svg>
            <span class="absolute inset-0 flex items-center justify-center text-[9px] font-bold font-mono">
              {{ d.Percent }}%
            </span>
          </div>
          <div class="min-w-0">
            <div class="text-xs text-ink/90 truncate">
              {{ d.Label || '本地磁盘' }}
              <span class="text-gray-500 font-mono">{{ d.Name }}</span>
            </div>
            <div class="text-[11px] text-gray-500 font-mono mt-0.5">
              {{ fmtSize(d.UsedBytes) }} / {{ fmtSize(d.TotalBytes) }}
            </div>
          </div>
        </div>
      </div>
      <div v-else class="text-[11px] text-gray-500">未读取到固定磁盘信息</div>
    </div>
  </div>
</template>

<style scoped>
.ring-track {
  stroke: color-mix(in srgb, var(--color-text-main) 10%, transparent);
}
</style>
