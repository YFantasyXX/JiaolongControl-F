<script setup lang="ts">
import {computed, onMounted, ref} from 'vue'
import {Message} from '@arco-design/web-vue'
import {Fan} from '@/utils/bridge'
import {stopAutoFanIfRunning} from '@/utils/fanControl'
import {useConfigStore} from '@/stores/config'
import FanSpeed from '@/components/common/FanSpeed.vue'
import EditableValue from '@/components/common/EditableValue.vue'
import {FAN_MAX_RPM, FAN_MIN_RPM} from '@/constants'

const loading = ref(false)
const visible = ref(false)
// 是否真的处于手动锁定状态: 由后端标记决定, 不能只看配置里的 ManualFanSpeed
// (解除锁定/交还 EC 或自动控制接管后, 配置里仍保留上次的数值, 否则会一直显示「已锁定」)
const locked = ref(false)
const configStore = useConfigStore()

async function refreshLockState() {
  try {
    const res = await Fan.GetLockState()
    if (res.Success && res.Data) locked.value = !!res.Data.Locked
  } catch {
    /* 忽略 */
  }
}

onMounted(() => {
  void refreshLockState()
})

const FanPageStore = computed(() => configStore.config?.Fan)

const handleClick = () => {
  if (!FanPageStore.value) return
  if (FanPageStore.value.ManualFanSpeed > FAN_MAX_RPM || FanPageStore.value.ManualFanSpeed < FAN_MIN_RPM) {
    visible.value = true
  } else {
    handleOk()
  }
}

const handleOk = async () => {
  if (!FanPageStore.value) return
  visible.value = false
  loading.value = true
  try {
    await stopAutoFanIfRunning()
    const res = await Fan.SetFanSpeed(FanPageStore.value.ManualFanSpeed)
    if (res.Success) {
      Message.success(res.Message)
      locked.value = true
      configStore.debouncedSave()
    } else {
      Message.error(res.Message)
    }
  } catch {
    Message.error('应用失败，请检查桥接服务')
  } finally {
    loading.value = false
  }
}

const handleCancel = () => {
  visible.value = false
}

/** 固定转速预设: 点一次直接锁定, 不再走滑块 + 应用两步 */
const presets = [1500, 2000, 2500, 3000, 3500, 4000, 4800, 5800]
const activePreset = computed(() => {
  const v = FanPageStore.value?.ManualFanSpeed ?? -1
  return presets.includes(v) ? v : null
})

async function applyPreset(rpm: number) {
  if (!FanPageStore.value || loading.value) return
  loading.value = true
  try {
    FanPageStore.value.ManualFanSpeed = rpm
    await stopAutoFanIfRunning()
    const res = await Fan.SetFanSpeed(rpm)
    if (res.Success) {
      Message.success(`已锁定 ${rpm} RPM`)
      locked.value = true
      configStore.debouncedSave()
    } else {
      Message.error(res.Message)
    }
  } catch {
    Message.error('应用失败，请检查桥接服务')
  } finally {
    loading.value = false
  }
}

async function handleRemoveFanClick() {
  try {
    // 只解除手动固定转速/交还 EC, 不能顺手停掉正在运行的曲线接管 (AutoFan)——
    // 否则点「解除锁定」会把风扇曲线控制一起关掉
    const res = await Fan.RemoveFanSpeed()
    if (res.Success) {
      locked.value = false
      Message.success(res.Message)
    } else {
      Message.error(res.Message)
    }
  } catch {
    Message.error('操作失败，请检查桥接服务')
  }
}

</script>

<template>
  <div v-if="FanPageStore" class="h-full overflow-y-auto text-ink p-6 no-scrollbar">
    <div class="max-w-[1300px] mx-auto flex flex-col lg:flex-row gap-6">
      <!-- ==================== 左侧：手动风扇控制区 ==================== -->
      <div class="flex-1 space-y-6">
        <!-- 头部标题 -->
        <div>
          <h1 class="text-2xl font-bold tracking-wide">风扇控制</h1>
          <p class="text-[13px] text-gray-500 mt-1">手动调节风扇转速或恢复自动控制</p>
        </div>

        <!-- 转速调节磨砂卡片 -->
        <div
          class="panel-card p-6"
        >
          <div class="flex flex-col gap-6">
            <div class="flex justify-between items-end">
              <div>
                <span class="text-[10px] font-bold text-purple-400 uppercase tracking-widest block"
                  >Manual Control</span
                >
                <h2 class="text-base font-semibold mt-1 text-gray-200">目标转速设定</h2>
              </div>
              <div class="text-right">
                <EditableValue
                  v-model="FanPageStore.ManualFanSpeed"
                  :max="8000"
                  :min="0"
                  :step="100"
                  class="text-3xl font-black font-mono text-ink leading-none"
                />
                <span class="text-gray-500 text-xs ml-1 font-bold font-mono">RPM</span>
              </div>
            </div>

            <!-- 自定义发光滑块 -->
            <a-slider
              v-model="FanPageStore.ManualFanSpeed"
              :min="0"
              :max="8000"
              :step="100"
              class="w-full"
            />

            <!-- 动作按钮组 -->
            <div class="grid grid-cols-2 gap-4 mt-2">
              <button
                :disabled="loading"
                class="text-xs font-semibold text-white bg-gradient-to-r from-purple-700 to-indigo-600 hover:from-purple-600 hover:to-indigo-500 disabled:opacity-50 py-2.5 rounded-lg transition shadow-[0_0_15px_rgba(138,43,226,0.3)]"
                @click="handleClick"
              >
                {{ loading ? '应用中...' : '应用设定' }}
              </button>
              <button
                class="text-xs font-semibold text-gray-300 hover:text-ink border border-ink/10 hover:border-ink/20 bg-ink/[0.02] hover:bg-ink/[0.05] py-2.5 rounded-lg transition"
                @click="handleRemoveFanClick"
              >
                移除限制
              </button>
            </div>
          </div>
        </div>

        <!-- ==================== 固定转速: 一键锁定 ==================== -->
        <div class="panel-card p-6">
          <div class="flex items-start justify-between gap-4">
            <div>
              <span class="text-[10px] font-bold text-purple-400 uppercase tracking-widest block"
                >Fixed Speed</span
              >
              <h2 class="text-base font-semibold mt-1 text-gray-200">固定转速</h2>
              <p class="text-[11px] text-gray-500 mt-1">
                点一下即锁定到该转速，自动关闭曲线温控。想回到自动控制点「解除锁定」。
              </p>
            </div>
            <div class="text-right shrink-0">
              <span class="text-[10px] text-gray-500 block">当前</span>
              <span class="text-lg font-black font-mono text-ink leading-none">
                {{ FanPageStore.ManualFanSpeed }}
              </span>
              <span class="text-gray-500 text-[10px] font-bold font-mono ml-1">RPM</span>
            </div>
          </div>

          <div class="grid grid-cols-4 gap-2.5 mt-4">
            <button
              v-for="rpm in presets"
              :key="rpm"
              :disabled="loading"
              class="preset-btn"
              :class="{ active: locked && activePreset === rpm }"
              @click="applyPreset(rpm)"
            >
              {{ rpm }}
            </button>
          </div>

          <div class="flex items-center justify-between gap-3 mt-4">
            <span class="text-[11px] text-gray-500">
              <template v-if="locked && activePreset !== null">
                已锁定
                <span class="text-emerald-400 font-mono font-bold">{{ activePreset }}</span> RPM
              </template>
              <template v-else-if="locked">
                已锁定 <span class="text-emerald-400 font-mono font-bold">{{ FanPageStore.ManualFanSpeed }}</span> RPM（自定义）
              </template>
              <template v-else>未锁定 · 当前由 EC / 自动控制接管</template>
            </span>
            <button
              class="text-xs font-semibold text-gray-300 hover:text-ink border border-ink/10 hover:border-ink/20 bg-ink/[0.02] hover:bg-ink/[0.05] px-4 py-1.5 rounded-lg transition"
              @click="handleRemoveFanClick"
            >
              解除锁定
            </button>
          </div>
        </div>
      </div>

      <!-- ==================== 右侧：实时监控与安全提醒栏 ==================== -->
      <div class="w-full lg:w-[360px] shrink-0 space-y-6 lg:pt-[115px]">
        <!-- 1. 实时状态监控（原先直接跟在下方的监控改到右侧排版） -->
        <FanSpeed />

        <!-- 2. 安全说明卡片 -->
        <div
          class="panel-card space-y-2.5 select-none"
        >
          <h2 class="text-[13px] font-semibold text-gray-300">安全提示</h2>
          <div class="text-[11px] text-gray-500 leading-relaxed space-y-2">
            <p><strong>手动设定</strong>: 会关闭自动风扇温控后台，使转速锁定在您调整的设定值上。</p>
            <p>
              <strong>高转速磨损</strong>: 长时间处于超过 5800 RPM
              极高转速可能会缩短电机寿命并产生刺耳噪音。
            </p>
            <p>
              <strong>低转速降频</strong>:
              重载时转速过低会导致处理器和图形芯片因过热而发生降频物理限速。
            </p>
          </div>
        </div>
      </div>
    </div>

    <!-- 安全警告暗色模态窗口 -->
    <a-modal
      v-model:visible="visible"
      simple
      :mask-closable="false"
      @ok="handleOk"
      @cancel="handleCancel"
    >
      <template #title>安全警告</template>
      <div class="text-[12px] text-gray-300 leading-relaxed">
        设定目标转速高于 <span class="text-rose-400 font-bold font-mono">5800 RPM</span> 或低于
        <span class="text-rose-400 font-bold font-mono">1500 RPM</span
        >，可能会引起系统噪音剧增、硬件热量积攒异常。请确认您在清楚此操作后果的前提下继续。
      </div>
    </a-modal>
  </div>

  <div v-else class="flex items-center justify-center h-full">
    <a-spin dot />
  </div>
</template>

<style scoped>
.preset-btn {
  padding: 10px 0;
  border-radius: 10px;
  font-size: 13px;
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  font-weight: 700;
  color: color-mix(in srgb, var(--color-text-main) 78%, transparent);
  border: 1px solid color-mix(in srgb, var(--color-text-main) 10%, transparent);
  background: color-mix(in srgb, var(--color-text-main) 3%, transparent);
  transition: all 0.15s ease;
}

.preset-btn:hover:not(:disabled) {
  color: var(--color-text-main);
  border-color: color-mix(in srgb, #8a2be2 45%, transparent);
  background: color-mix(in srgb, #8a2be2 10%, transparent);
}

.preset-btn.active {
  color: #fff;
  border-color: transparent;
  background: linear-gradient(90deg, #7c3aed, #4f46e5);
  box-shadow: 0 0 14px rgba(138, 43, 226, 0.35);
}

.preset-btn:disabled {
  opacity: 0.5;
}
</style>
