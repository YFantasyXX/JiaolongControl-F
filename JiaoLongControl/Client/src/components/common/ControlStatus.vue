<script setup lang="ts">
import {computed, onMounted, onUnmounted, ref} from 'vue'
import {Status} from '@/utils/bridge'
import type {RuntimeStatusType} from '@/types/config'

/**
 * 控制状态总览：明确当前谁在接管（蛟龙曲线 / 手动锁定 / 原厂 EC），
 * 实际读数与最近一次控制异常，避免“开关亮了但没生效”。
 */
const status = ref<RuntimeStatusType | null>(null)
const failed = ref(false)
let timer: number | null = null
let alive = true
const POLL_MS = 2000

const ownerText = computed(() => {
  switch (status.value?.ControlOwner) {
    case 'auto':
      return '蛟龙曲线接管中'
    case 'manual':
      return '手动转速锁定'
    default:
      return '原厂 EC 温控'
  }
})

const ownerClass = computed(() => {
  switch (status.value?.ControlOwner) {
    case 'auto':
      return 'text-emerald-400 bg-emerald-500/10 border-emerald-500/25'
    case 'manual':
      return 'text-amber-400 bg-amber-500/10 border-amber-500/25'
    default:
      return 'text-gray-400 bg-ink/[0.04] border-ink/10'
  }
})

const errorText = computed(() => status.value?.LastError || status.value?.FanLastError || '')

/** 已开机时长 (用于状态胶囊; 开机时刻放在 title) */
const uptimeText = computed(() => {
  const total = Math.max(0, Math.floor(status.value?.UptimeSeconds ?? 0))
  const d = Math.floor(total / 86400)
  const h = Math.floor((total % 86400) / 3600)
  const m = Math.floor((total % 3600) / 60)
  if (d > 0) return `${d}天${h}小时`
  if (h > 0) return `${h}小时${m}分`
  if (m > 0) return `${m}分钟`
  return '不到1分钟'
})

async function poll() {
  if (!alive) return
  if (!document.hidden) {
    try {
      const res = await Status.GetStatus()
      if (res.Success && res.Data) {
        status.value = res.Data
        failed.value = false
      } else {
        failed.value = true
      }
    } catch {
      failed.value = true
    }
  }
  if (!alive) return
  timer = window.setTimeout(poll, POLL_MS)
}

onMounted(() => {
  void poll()
})

onUnmounted(() => {
  alive = false
  if (timer !== null) window.clearTimeout(timer)
})
</script>

<template>
  <div class="glass-card px-5 py-4 flex flex-wrap items-center gap-x-5 gap-y-2 text-[11px]">
    <div class="flex items-center gap-2 shrink-0">
      <span class="w-1.5 h-1.5 rounded-full bg-purple-400"></span>
      <span class="text-[13px] font-semibold text-ink">控制状态</span>
      <span
        class="px-2 py-0.5 rounded-full border font-medium"
        :class="ownerClass"
      >
        {{ failed && !status ? '读取失败' : ownerText }}
      </span>
    </div>

    <template v-if="status">
      <div class="flex items-center gap-4 text-gray-400">
        <span>
          CPU
          <b class="text-ink font-mono" :title="status.CpuTempSource === 'LHM' ? 'EC 原生温度不可用，已降级为 LHM 温度' : status.CpuTempSource === 'None' ? 'EC / LHM 温度均不可用' : 'EC 原生温度传感器'">
            {{ status.CpuTemp }}°C
          </b>
          <span class="text-gray-500">/</span>
          <b class="text-ink font-mono">{{ status.CpuFanRpm }}</b> RPM
        </span>
        <span>
          GPU <b class="text-ink font-mono">{{ status.GpuTemp }}°C</b>
          <span class="text-gray-500">/</span>
          <b class="text-ink font-mono">{{ status.GpuFanRpm }}</b> RPM
        </span>
        <span>
          方案 <b class="text-ink">{{ status.ActiveProfile || '默认' }}</b>
          <span class="text-gray-500">·</span>
          学习 <b :class="status.AdaptiveEnabled ? 'text-emerald-400' : 'text-gray-500'">{{ status.AdaptiveEnabled ? '开' : '关' }}</b>
        </span>
        <span v-if="status.ThrmPresent">
          散热器 <b class="text-ink">{{ status.ThrmName || 'THRM' }}</b>
          <b :class="status.ThrmConnected ? 'text-emerald-400' : 'text-amber-400'">
            {{ status.ThrmConnected ? '已连接' : '未连接' }}
          </b>
        </span>
        <span v-if="status.ChargePaused">
          充电 <b class="text-amber-400">已暂停</b>
        </span>
        <template v-else>
          <span v-if="status.ChargeThresholdEnabled">
            充电 <b class="text-emerald-400 font-mono">{{ status.ChargeLow }}%~{{ status.ChargeHigh }}%</b>
          </span>
          <span v-if="status.ChargeFullOnce">
            充满一次 <b class="text-sky-400">中 → 100%</b>
          </span>
        </template>
      </div>

      <div class="ml-auto flex items-center gap-2 shrink-0">
        <span
          v-if="errorText"
          class="text-rose-400 max-w-[360px] truncate"
          :title="`${errorText}${status.LastErrorUtc ? ' · ' + status.LastErrorUtc : ''}`"
        >
          ⚠ {{ errorText }}
        </span>
        <span
          v-else
          class="flex items-center gap-1.5 text-gray-500"
          :title="status.BootTime ? `开机时间：${status.BootTime}` : ''"
        >
          <span class="w-1.5 h-1.5 rounded-full bg-emerald-400"></span>
          运行正常
          <template v-if="status.UptimeSeconds > 0">· 已开机 {{ uptimeText }}</template>
        </span>
      </div>
    </template>
    <span v-else-if="failed" class="text-rose-400">无法读取控制状态，请查看日志</span>
    <span v-else class="text-gray-500">读取中…</span>
  </div>
</template>
