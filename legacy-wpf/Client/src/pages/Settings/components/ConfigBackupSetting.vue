<script setup lang="ts">
import {onMounted, ref} from 'vue'
import {Message, Modal} from '@arco-design/web-vue'
import SettingCardComponent from '@/components/common/SettingCardComponent.vue'
import {Maintenance, Config} from '@/utils/bridge'
import {useConfigStore} from '@/stores/config'
import type {BackupItemType} from '@/types/config'

const configStore = useConfigStore()
const exporting = ref(false)
const importing = ref(false)

async function exportConfig() {
  if (exporting.value) return
  exporting.value = true
  try {
    const res = await Config.ExportConfig()
    if (res.Success) Message.success(res.Message || `已导出：${res.Data ?? ''}`)
    else if (res.Message && res.Message !== '已取消导出') Message.warning(res.Message)
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '导出配置失败')
  } finally {
    exporting.value = false
  }
}

async function importConfig() {
  if (importing.value) return
  importing.value = true
  try {
    const res = await Config.ImportConfig()
    if (res.Success) {
      await configStore.refresh()
      Message.success(res.Message || '配置已导入')
      await refreshList()
    } else if (res.Message && res.Message !== '已取消导入') {
      Message.warning(res.Message)
    }
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '导入配置失败')
  } finally {
    importing.value = false
  }
}

/**
 * 配置与学习数据备份/恢复：
 * 备份 config.yaml + adaptive-fan.json 到程序目录 backups/，可一键恢复最近备份。
 */
const backups = ref<BackupItemType[]>([])
const loading = ref(false)
const restoring = ref(false)

function fmtSize(bytes: number) {
  if (bytes >= 1048576) return `${(bytes / 1048576).toFixed(2)} MB`
  return `${Math.max(1, Math.round(bytes / 1024))} KB`
}

async function refreshList() {
  try {
    const res = await Maintenance.ListBackups()
    if (res.Success && res.Data) backups.value = res.Data
  } catch {
    /* 忽略 */
  }
}

async function createBackup() {
  if (loading.value) return
  loading.value = true
  try {
    const res = await Maintenance.CreateBackup()
    if (res.Success) {
      Message.success(`已备份：${res.Data?.Path ?? ''}`)
      await refreshList()
    } else {
      Message.error(res.Message || '备份失败')
    }
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '备份失败')
  } finally {
    loading.value = false
  }
}

function askRestore() {
  if (restoring.value) return
  if (backups.value.length === 0) {
    Message.warning('还没有可恢复的备份')
    return
  }
  Modal.warning({
    title: '恢复最近备份',
    content: `将覆盖当前设置与自适应学习数据，恢复为备份「${backups.value[0]!.Name}」。`,
    hideCancel: false,
    okText: '恢复',
    cancelText: '取消',
    onOk: () => {
      void restoreLatest()
    },
  })
}

async function restoreLatest() {
  restoring.value = true
  try {
    const res = await Maintenance.RestoreBackup('')
    if (res.Success) {
      Message.success(`已恢复备份「${res.Data?.Name ?? ''}」`)
    } else {
      Message.error(res.Message || '恢复失败')
    }
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '恢复失败')
  } finally {
    restoring.value = false
  }
}

onMounted(() => {
  void refreshList()
})
</script>

<template>
  <setting-card-component
    title="配置与学习数据备份"
    description="把风扇方案、全部设置和自适应学习数据（config.yaml / adaptive-fan.json）打包到程序目录的 backups 文件夹；支持一键恢复最近备份。"
  >
    <template #extra>
      <div class="flex items-center gap-2">
        <span v-if="backups.length" class="text-[10px] text-gray-500 font-mono">
          最近 {{ backups[0]!.Time }} · {{ fmtSize(backups[0]!.SizeBytes) }}
        </span>
        <span v-else class="text-[10px] text-gray-500">暂无备份</span>
        <button
          :disabled="exporting || importing"
          class="px-3 py-1.5 rounded-lg text-xs font-semibold text-gray-300 border border-ink/10 hover:border-ink/25 bg-ink/[0.02] hover:bg-ink/[0.06] disabled:opacity-50 transition"
          title="导出整套配置为 JSON 文件（可备份到网盘或分享）"
          @click="exportConfig"
        >
          {{ exporting ? '导出中…' : '导出配置' }}
        </button>
        <button
          :disabled="importing || exporting"
          class="px-3 py-1.5 rounded-lg text-xs font-semibold text-gray-300 border border-ink/10 hover:border-ink/25 bg-ink/[0.02] hover:bg-ink/[0.06] disabled:opacity-50 transition"
          title="从 JSON 文件导入整套配置，将覆盖当前配置"
          @click="importConfig"
        >
          {{ importing ? '导入中…' : '导入配置' }}
        </button>
        <button
          :disabled="loading"
          class="px-3 py-1.5 rounded-lg text-xs font-semibold text-gray-300 border border-ink/10 hover:border-ink/25 bg-ink/[0.02] hover:bg-ink/[0.06] disabled:opacity-50 transition"
          @click="createBackup"
        >
          {{ loading ? '备份中…' : '备份配置' }}
        </button>
        <button
          :disabled="restoring || backups.length === 0"
          class="action-btn action-btn--sm action-btn--amber"
          @click="askRestore"
        >
          {{ restoring ? '恢复中…' : '恢复备份' }}
        </button>
      </div>
    </template>
  </setting-card-component>
</template>
