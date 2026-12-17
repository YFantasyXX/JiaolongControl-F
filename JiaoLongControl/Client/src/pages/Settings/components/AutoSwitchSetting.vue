<script setup lang="ts">
import {computed} from 'vue'
import {Message} from '@arco-design/web-vue'
import {useConfigStore} from '@/stores/config'

/**
 * 自动切换方案（默认关闭）：接电源 / 用电池时自动切到指定方案。
 * 实际切换逻辑在 App.vue 定时检测电源状态并写回配置。
 */
const configStore = useConfigStore()
const cfg = computed(() => configStore.config?.Fan?.AutoSwitch)
const profiles = computed(() => configStore.config?.Fan?.Profiles ?? [])

async function update(patch: Partial<{Enabled: boolean; AcProfile: string; BatteryProfile: string}>) {
  if (!cfg.value) return
  Object.assign(cfg.value, patch)
  const res = await configStore.saveConfig()
  if (!res?.Success) {
    Message.error(res?.Message || '保存失败')
  } else {
    Message.success('已保存')
  }
}
</script>

<template>
  <div class="glass-card p-5 space-y-4 transition duration-300 hover:border-cyber-purple/30 bg-cyber-card/40">
    <div class="flex items-center justify-between gap-4">
      <div class="space-y-1">
        <h3 class="text-[15px] font-semibold text-ink tracking-wide">自动切换风扇方案</h3>
        <p class="text-xs text-gray-400 leading-relaxed max-w-[550px]">
          按电源状态自动切换当前风扇方案；默认关闭，避免自动切换打扰。仅当所选方案存在时生效。
        </p>
      </div>
      <a-switch
        :model-value="!!cfg?.Enabled"
        @change="(v: unknown) => update({Enabled: !!v})"
      />
    </div>

    <div class="grid grid-cols-1 sm:grid-cols-2 gap-3" :class="{ 'opacity-50 pointer-events-none': !cfg?.Enabled }">
      <div class="flex items-center justify-between gap-3 px-3 py-2 rounded-lg border border-ink/10 bg-ink/[0.02]">
        <span class="text-[12px] text-gray-400">接通电源时使用</span>
        <a-select
          :model-value="cfg?.AcProfile || ''"
          size="mini"
          style="width: 140px"
          placeholder="不切换"
          @change="(v: unknown) => update({AcProfile: String(v)})"
        >
          <a-option value="">不切换</a-option>
          <a-option v-for="p in profiles" :key="p.Name" :value="p.Name">{{ p.Name }}</a-option>
        </a-select>
      </div>
      <div class="flex items-center justify-between gap-3 px-3 py-2 rounded-lg border border-ink/10 bg-ink/[0.02]">
        <span class="text-[12px] text-gray-400">使用电池时使用</span>
        <a-select
          :model-value="cfg?.BatteryProfile || ''"
          size="mini"
          style="width: 140px"
          placeholder="不切换"
          @change="(v: unknown) => update({BatteryProfile: String(v)})"
        >
          <a-option value="">不切换</a-option>
          <a-option v-for="p in profiles" :key="p.Name" :value="p.Name">{{ p.Name }}</a-option>
        </a-select>
      </div>
    </div>
  </div>
</template>
