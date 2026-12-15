<script setup lang="ts">
import {computed, onMounted, ref} from 'vue'
import {Message} from '@arco-design/web-vue'
import SettingCardComponent from '@/components/common/SettingCardComponent.vue'
import {useConfigStore} from '@/stores/config'
import {ThrmLink} from '@/utils/bridge'

/**
 * THRM 双向联动开关。
 *
 * 两条逻辑 (与【风扇曲线】页的 THRM 区块一致):
 *   1. 检测到本机存在 THRM Core -> 允许自动开启联动 (AutoEnable)
 *   2. 未检测到 -> 由用户在这里自行开启
 */
const configStore = useConfigStore()

const loading = ref(false)
const detecting = ref(false)
/** 本机是否检测到 THRM Core */
const devicePresent = ref(false)
const deviceName = ref('')

const thrmConfig = computed(() => configStore.config?.Fan?.ThrmLink)
const enabled = computed(() => !!thrmConfig.value?.Enabled)
const autoEnable = computed(() => thrmConfig.value?.AutoEnable ?? true)

async function detect() {
  if (detecting.value) return
  detecting.value = true
  try {
    const res = await ThrmLink.DetectDevice()
    if (res.Success && res.Data) {
      devicePresent.value = !!res.Data.Present
      deviceName.value = res.Data.DeviceName || ''
    }
  } catch (e) {
    console.error('检测 THRM 设备失败:', e)
  } finally {
    detecting.value = false
  }
}

async function onToggleEnabled(next: string | number | boolean) {
  if (typeof next !== 'boolean' || !configStore.config) return
  const cfg = configStore.config.Fan.ThrmLink
  const prev = cfg.Enabled
  loading.value = true
  try {
    cfg.Enabled = next
    // 手动关闭即视为用户接管: 不再自动开启
    if (!next) cfg.AutoEnable = false
    // 先切后端运行态 (后端为权威), 再落盘配置, 避免旧快照把状态覆盖回去
    const link = await ThrmLink.SetEnabled(next)
    if (!link.Success) Message.error(link.Message || '联动服务切换失败')
    const res = await configStore.saveConfig()
    if (!res?.Success) {
      cfg.Enabled = prev
      Message.error(res?.Message || '保存失败')
      return
    }
    Message.success(next ? '已开启 THRM 联动' : '已关闭 THRM 联动')
  } catch (e) {
    cfg.Enabled = prev
    Message.error('操作失败，请检查日志')
    console.error(e)
  } finally {
    loading.value = false
  }
}

async function onToggleAuto(next: string | number | boolean) {
  if (typeof next !== 'boolean' || !configStore.config) return
  const cfg = configStore.config.Fan.ThrmLink
  const prev = cfg.AutoEnable
  loading.value = true
  try {
    cfg.AutoEnable = next
    const res = await configStore.saveConfig()
    if (!res?.Success) {
      cfg.AutoEnable = prev
      Message.error(res?.Message || '保存失败')
    }
  } catch (e) {
    cfg.AutoEnable = prev
    Message.error('保存失败')
    console.error(e)
  } finally {
    loading.value = false
  }
}

onMounted(async () => {
  if (!configStore.config) {
    try {
      await configStore.fetchConfig()
    } catch {
      /* 后端未就绪时忽略 */
    }
  }
  await detect()
})
</script>

<template>
  <setting-card-component
    title="THRM 双向联动"
    description="与飞智 BS 系列散热器控制中心（THRM Core）双向同步：目标温度、学习倾向与风扇曲线自动保持一致。检测到本机存在 THRM 设备时会自动开启；未检测到时可在此手动开启。需以管理员身份启动本软件。"
  >
    <template #extra>
      <div class="flex items-center gap-3">
        <a-tag size="small" :color="devicePresent ? 'green' : 'red'" bordered>
          {{ detecting ? '检测中' : devicePresent ? deviceName || '已检测到设备' : '未检测到设备' }}
        </a-tag>
        <a-tooltip content="检测到本机 THRM Core 时自动开启联动" position="top">
          <label class="flex items-center gap-1.5 cursor-help text-[11px] text-gray-500">
            <a-checkbox
              :model-value="autoEnable"
              :disabled="loading"
              @change="onToggleAuto"
            />
            自动开启
          </label>
        </a-tooltip>
        <a-switch
          :model-value="enabled"
          :loading="loading"
          @change="onToggleEnabled($event)"
        >
          <template #checked-icon>
            <icon-check />
          </template>
          <template #unchecked-icon>
            <icon-close />
          </template>
        </a-switch>
      </div>
    </template>
  </setting-card-component>
</template>
