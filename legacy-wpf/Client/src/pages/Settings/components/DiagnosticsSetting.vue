<script setup lang="ts">
import {ref} from 'vue'
import {Message} from '@arco-design/web-vue'
import {Maintenance} from '@/utils/bridge'
import type {DiagnosticResultType} from '@/types/config'

/**
 * 一键诊断：检查管理员权限、EC 驱动、温度/转速读取、THRM、PawnIO、配置目录等，
 * 并把脱敏报告写入 exports 目录。
 */
const loading = ref(false)
const result = ref<DiagnosticResultType | null>(null)

async function run() {
  if (loading.value) return
  loading.value = true
  try {
    const res = await Maintenance.RunDiagnostics()
    if (res.Success && res.Data) {
      result.value = res.Data
      const bad = res.Data.Checks.filter((c) => !c.Ok).length
      if (bad === 0) Message.success('诊断完成：全部正常')
      else Message.warning(`诊断完成：${bad} 项异常，详见下方`)
    } else {
      Message.error(res.Message || '诊断失败')
    }
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '诊断失败')
  } finally {
    loading.value = false
  }
}
</script>

<template>
  <div class="glass-card p-5 space-y-4 transition duration-300 hover:border-cyber-purple/30 bg-cyber-card/40">
    <div class="flex items-start justify-between gap-4">
      <div class="space-y-1">
        <h3 class="text-[15px] font-semibold text-ink tracking-wide">一键诊断报告</h3>
        <p class="text-xs text-gray-400 leading-relaxed max-w-[550px]">
          检查管理员权限、驱动、PawnIO、THRM 连接和温度/转速读取，生成脱敏报告（不包含用户名/序列号）。
        </p>
      </div>
      <button
        :disabled="loading"
        class="shrink-0 px-3 py-1.5 rounded-lg text-xs font-semibold text-gray-300 border border-ink/10 hover:border-ink/25 bg-ink/[0.02] hover:bg-ink/[0.06] disabled:opacity-50 transition"
        @click="run"
      >
        {{ loading ? '诊断中…' : '运行诊断' }}
      </button>
    </div>

    <div v-if="result" class="space-y-2">
      <div class="grid grid-cols-1 sm:grid-cols-2 gap-1.5">
        <div
          v-for="c in result.Checks"
          :key="c.Name"
          class="flex items-start gap-2 px-3 py-1.5 rounded-lg border text-[11px]"
          :class="c.Ok ? 'border-emerald-500/20 bg-emerald-500/[0.04]' : 'border-rose-500/25 bg-rose-500/[0.05]'"
        >
          <span :class="c.Ok ? 'text-emerald-400' : 'text-rose-400'">{{ c.Ok ? '✓' : '✕' }}</span>
          <div class="min-w-0">
            <div class="text-ink font-medium">{{ c.Name }}</div>
            <div class="text-gray-500 break-words">{{ c.Detail }}</div>
          </div>
        </div>
      </div>
      <div v-if="result.ReportPath" class="text-[10px] text-gray-500 font-mono break-all">
        报告已保存：{{ result.ReportPath }}
      </div>
    </div>
  </div>
</template>
