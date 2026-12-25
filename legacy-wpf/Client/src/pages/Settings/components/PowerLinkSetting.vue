<script setup lang="ts">
import {computed} from 'vue'
import {Message} from '@arco-design/web-vue'
import {useConfigStore} from '@/stores/config'

const configStore = useConfigStore()
const cfg = computed(() => configStore.config?.PowerLink)
const cpuProfiles = computed(() => configStore.config?.Cpu?.Profiles ?? [])
const fanProfiles = computed(() => configStore.config?.Fan?.Profiles ?? [])

async function save() {
  const res = await configStore.saveConfig()
  if (!res?.Success) Message.error(res?.Message || '保存失败')
}

function update(patch: Record<string, unknown>) {
  if (!cfg.value) return
  Object.assign(cfg.value, patch)
  void save()
}
</script>

<template>
  <div class="glass-card p-5 space-y-4 transition duration-300 hover:border-cyber-purple/30 bg-cyber-card/40">
    <div class="flex items-center justify-between gap-4">
      <div class="space-y-1">
        <h3 class="text-[15px] font-semibold text-ink tracking-wide">电源状态联动（CPU / GPU / 风扇）</h3>
        <p class="text-xs text-gray-400 leading-relaxed max-w-[600px]">
          检测到接通电源 / 改用电池时，自动应用对应 CPU 档位、GPU 频率封顶和风扇方案（后端每 5 秒检测一次）。
        </p>
      </div>
      <a-switch :model-value="!!cfg?.Enabled" @change="(v: unknown) => update({Enabled: !!v})" />
    </div>

    <div
      class="space-y-4"
      :class="{'opacity-50 pointer-events-none': !cfg?.Enabled}"
    >
      <div class="grid grid-cols-1 lg:grid-cols-2 gap-3">
        <!-- AC -->
        <div class="rounded-xl border border-ink/10 bg-ink/[0.02] p-3 space-y-2.5">
          <div class="text-xs font-semibold text-sky-400">接通电源</div>
          <div class="grid grid-cols-2 gap-2">
            <div class="space-y-1">
              <div class="text-[10px] text-gray-500">CPU 档位</div>
              <a-select
                :model-value="cfg?.AcCpuProfileId || ''"
                size="mini"
                placeholder="不切换"
                @change="(v: unknown) => update({AcCpuProfileId: String(v ?? '')})"
              >
                <a-option value="">不切换</a-option>
                <a-option v-for="p in cpuProfiles" :key="p.Id" :value="p.Id">{{ p.Name }}</a-option>
              </a-select>
            </div>
            <div class="space-y-1">
              <div class="text-[10px] text-gray-500">风扇方案</div>
              <a-select
                :model-value="cfg?.AcFanProfile || ''"
                size="mini"
                placeholder="不切换"
                @change="(v: unknown) => update({AcFanProfile: String(v ?? '')})"
              >
                <a-option value="">不切换</a-option>
                <a-option v-for="p in fanProfiles" :key="p.Name" :value="p.Name">{{ p.Name }}</a-option>
              </a-select>
            </div>
            <div class="space-y-1">
              <div class="text-[10px] text-gray-500">GPU 核心上限 (MHz, 0=不封顶)</div>
              <a-input-number
                :model-value="cfg?.AcGpuClockMax ?? 0"
                size="mini"
                :min="0"
                :max="4000"
                :step="50"
                @change="(v: unknown) => update({AcGpuClockMax: Math.max(0, Number(v) || 0)})"
              />
            </div>
            <div class="space-y-1">
              <div class="text-[10px] text-gray-500">显存上限 (MHz, 0=不封顶)</div>
              <a-input-number
                :model-value="cfg?.AcMemoryClockMax ?? 0"
                size="mini"
                :min="0"
                :max="12000"
                :step="50"
                @change="(v: unknown) => update({AcMemoryClockMax: Math.max(0, Number(v) || 0)})"
              />
            </div>
          </div>
        </div>

        <!-- Battery -->
        <div class="rounded-xl border border-ink/10 bg-ink/[0.02] p-3 space-y-2.5">
          <div class="text-xs font-semibold text-amber-400">使用电池</div>
          <div class="grid grid-cols-2 gap-2">
            <div class="space-y-1">
              <div class="text-[10px] text-gray-500">CPU 档位</div>
              <a-select
                :model-value="cfg?.BatteryCpuProfileId || ''"
                size="mini"
                placeholder="不切换"
                @change="(v: unknown) => update({BatteryCpuProfileId: String(v ?? '')})"
              >
                <a-option value="">不切换</a-option>
                <a-option v-for="p in cpuProfiles" :key="p.Id" :value="p.Id">{{ p.Name }}</a-option>
              </a-select>
            </div>
            <div class="space-y-1">
              <div class="text-[10px] text-gray-500">风扇方案</div>
              <a-select
                :model-value="cfg?.BatteryFanProfile || ''"
                size="mini"
                placeholder="不切换"
                @change="(v: unknown) => update({BatteryFanProfile: String(v ?? '')})"
              >
                <a-option value="">不切换</a-option>
                <a-option v-for="p in fanProfiles" :key="p.Name" :value="p.Name">{{ p.Name }}</a-option>
              </a-select>
            </div>
            <div class="space-y-1">
              <div class="text-[10px] text-gray-500">GPU 核心上限 (MHz, 0=不封顶)</div>
              <a-input-number
                :model-value="cfg?.BatteryGpuClockMax ?? 0"
                size="mini"
                :min="0"
                :max="4000"
                :step="50"
                @change="(v: unknown) => update({BatteryGpuClockMax: Math.max(0, Number(v) || 0)})"
              />
            </div>
            <div class="space-y-1">
              <div class="text-[10px] text-gray-500">显存上限 (MHz, 0=不封顶)</div>
              <a-input-number
                :model-value="cfg?.BatteryMemoryClockMax ?? 0"
                size="mini"
                :min="0"
                :max="12000"
                :step="50"
                @change="(v: unknown) => update({BatteryMemoryClockMax: Math.max(0, Number(v) || 0)})"
              />
            </div>
          </div>
        </div>
      </div>
      <p class="text-[10px] text-gray-500">
        提示：插电时 GPU 上限通常填 0（不封顶）；用电池可把 CPU 切到省电档位并把 GPU 封顶降低功耗。
      </p>
    </div>
  </div>
</template>
