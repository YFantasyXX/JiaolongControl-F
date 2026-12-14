<script setup lang="ts">
import {onMounted, ref} from 'vue'
import {Message} from '@arco-design/web-vue'
import SettingCardComponent from '@/components/common/SettingCardComponent.vue'
import {SystemInfo, Update} from '@/utils/bridge'
import type {UpdateCheckInfo} from '@/utils/bridge'

/**
 * 软件更新: 直接读 GitHub Release, 不走启动弹窗那条 WPF 路径。
 * 只提示与安装, 不主动跳转浏览器 —— 一键装完自动重启更省事。
 */

const checking = ref(false)
const installing = ref(false)
const info = ref<UpdateCheckInfo | null>(null)
const error = ref('')

async function check() {
  if (checking.value) return
  checking.value = true
  error.value = ''
  try {
    const res = await Update.Check()
    if (!res.Success) {
      error.value = res.Message || '检查失败'
      return
    }
    info.value = (res.Data as UpdateCheckInfo) ?? null
    if (!info.value?.Reachable) {
      error.value = '无法访问 GitHub Release，请检查网络或代理'
    } else if (!info.value.HasUpdate) {
      Message.success('已是最新版本')
    }
  } catch (e) {
    error.value = e instanceof Error ? e.message : '检查更新失败'
  } finally {
    checking.value = false
  }
}

async function install(useMirror: boolean) {
  if (installing.value) return
  installing.value = true
  try {
    const res = await Update.Install(useMirror)
    if (res.Success) {
      Message.success(res.Message || '已开始下载更新')
    } else {
      Message.error(res.Message || '安装失败')
      installing.value = false
    }
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '安装失败')
    installing.value = false
  }
}

async function openReleasePage() {
  try {
    await SystemInfo.OpenUrl('https://github.com/YFantasyXX/JiaolongControl-F/releases')
  } catch {
    /* 忽略 */
  }
}

onMounted(() => {
  void check()
})
</script>

<template>
  <setting-card-component
    title="软件更新"
    description="从 GitHub Release 检查新版本，可直接下载并静默安装（安装时程序会退出，完成后自动重新打开）。"
  >
    <template #extra>
      <div class="flex items-center gap-2">
        <span v-if="info" class="text-[11px] font-mono text-gray-500">
          v{{ info.Current }}
        </span>
        <button
          v-if="!info?.HasUpdate"
          :disabled="checking"
          class="px-3 py-1.5 rounded-lg text-xs font-semibold text-gray-300 border border-ink/10 hover:border-ink/25 bg-ink/[0.02] hover:bg-ink/[0.06] disabled:opacity-50 transition-all"
          @click="check"
        >
          {{ checking ? '检查中...' : '检查更新' }}
        </button>
        <template v-else>
          <button
            :disabled="installing"
            class="px-3 py-1.5 rounded-lg text-xs font-semibold text-white bg-gradient-to-r from-purple-700 to-indigo-600 hover:from-purple-600 hover:to-indigo-500 disabled:opacity-50 transition-all"
            @click="install(false)"
          >
            {{ installing ? '准备中...' : `更新到 ${info.Latest}` }}
          </button>
          <button
            :disabled="installing"
            class="px-3 py-1.5 rounded-lg text-xs font-semibold text-gray-300 border border-ink/10 hover:border-ink/25 bg-ink/[0.02] hover:bg-ink/[0.06] disabled:opacity-50 transition-all"
            title="直连 GitHub 太慢时用国内镜像下载同一个安装包"
            @click="install(true)"
          >
            镜像更新
          </button>
        </template>
      </div>
    </template>
  </setting-card-component>

  <!-- 有新版本时展开说明 -->
  <div v-if="info?.HasUpdate" class="glass-card p-5 space-y-2 -mt-1">
    <div class="flex items-center justify-between gap-3">
      <div class="flex items-center gap-2">
        <span class="w-1.5 h-1.5 rounded-full bg-emerald-400 animate-pulse"></span>
        <h3 class="text-[13px] font-semibold text-ink">发现新版本 {{ info.Latest }}</h3>
      </div>
      <span class="text-[11px] text-gray-500 font-mono">
        {{ info.SizeMb }} MB<template v-if="info.PublishedAt">
          · {{ info.PublishedAt.slice(0, 10) }}</template
        >
      </span>
    </div>
    <pre
      v-if="info.Notes"
      class="text-[11px] leading-relaxed text-gray-400 whitespace-pre-wrap max-h-[220px] overflow-y-auto no-scrollbar font-sans"
      >{{ info.Notes }}</pre
    >
    <button
      class="text-[11px] text-gray-500 hover:text-ink underline underline-offset-2 self-start"
      @click="openReleasePage"
    >
      在浏览器中查看 Release
    </button>
  </div>

  <div v-if="error" class="text-[11px] text-rose-400 px-1 -mt-1">{{ error }}</div>
</template>
