<script setup lang="ts">
import {computed, onMounted, onUnmounted, ref} from 'vue'
import {Message} from '@arco-design/web-vue'
import SettingCardComponent from '@/components/common/SettingCardComponent.vue'
import {SystemInfo, Update} from '@/utils/bridge'
import type {InstallProgressType, UpdateCheckInfo} from '@/utils/bridge'

/**
 * 软件更新: 直接读 GitHub Release, 不走启动弹窗那条 WPF 路径。
 * 点「更新」后轮询后端下载进度画进度条 —— 之前只弹一句"正在安装中",
 * 56MB 下载干等几十秒完全不知道有没有在动。
 */

const checking = ref(false)
const installing = ref(false)
const info = ref<UpdateCheckInfo | null>(null)
const error = ref('')

// 下载/安装进度
const progress = ref<InstallProgressType | null>(null)
let progressTimer: number | null = null
const PROGRESS_POLL_MS = 400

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
      error.value = 'GitHub API 与 Release Atom 两种方式均无法访问，请检查网络或代理'
    } else if (!info.value.HasUpdate) {
      Message.success('已是最新版本')
    }
  } catch (e) {
    error.value = e instanceof Error ? e.message : '检查更新失败'
  } finally {
    checking.value = false
  }
}

function stopProgressPolling() {
  if (progressTimer !== null) {
    window.clearInterval(progressTimer)
    progressTimer = null
  }
}

async function pollProgress() {
  try {
    const res = await Update.GetInstallProgress()
    if (!res.Success) return
    const p = res.Data as InstallProgressType
    progress.value = p
    if (p.State === 'error') {
      installing.value = false
      error.value = p.Message || '下载失败'
      stopProgressPolling()
    }
  } catch {
    /* 单次轮询失败忽略, 下一拍再试 */
  }
}

function startProgressPolling() {
  stopProgressPolling()
  void pollProgress()
  progressTimer = window.setInterval(pollProgress, PROGRESS_POLL_MS)
}

async function install(useMirror: boolean) {
  if (installing.value) return
  installing.value = true
  error.value = ''
  progress.value = {State: 'downloading', Downloaded: 0, Total: 0, Percent: 0, Message: ''}
  try {
    const res = await Update.Install(useMirror)
    if (res.Success) {
      startProgressPolling()
    } else {
      Message.error(res.Message || '安装失败')
      installing.value = false
      progress.value = null
    }
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '安装失败')
    installing.value = false
    progress.value = null
  }
}

// 进度展示
const progressPercent = computed(() => {
  const p = progress.value
  if (!p) return 0
  if (p.Total > 0) return Math.min(100, Math.round(p.Percent))
  return 0
})

const progressStateText = computed(() => {
  const s = progress.value?.State
  if (s === 'launching') return '下载完成，正在启动安装程序…'
  if (s === 'error') return '下载失败'
  return '正在下载安装包'
})

function mb(bytes: number) {
  return (bytes / 1048576).toFixed(1)
}

const progressSizeText = computed(() => {
  const p = progress.value
  if (!p) return ''
  if (p.Total > 0) return `${mb(p.Downloaded)} / ${mb(p.Total)} MB`
  return p.Downloaded > 0 ? `已下载 ${mb(p.Downloaded)} MB` : ''
})

const installButtonText = computed(() => {
  if (!installing.value) return `更新到 ${info.value?.Latest ?? ''}`
  const p = progress.value
  if (!p) return '准备下载…'
  if (p.State === 'launching') return '启动安装程序…'
  if (p.Total > 0) return `下载中 ${progressPercent.value}%`
  return '下载中…'
})

async function openReleasePage() {
  try {
    await SystemInfo.OpenUrl('https://github.com/YFantasyXX/JiaolongControl-F/releases')
  } catch {
    /* 忽略 */
  }
}

async function openRepoHome() {
  try {
    await SystemInfo.OpenUrl('https://github.com/YFantasyXX/JiaolongControl-F')
  } catch {
    /* 忽略 */
  }
}

onMounted(() => {
  void check()
})

onUnmounted(() => {
  stopProgressPolling()
})
</script>

<template>
  <div class="space-y-4">
  <setting-card-component
    title="软件更新"
    description="同时通过 GitHub REST API 与 Release Atom 源两种方式检测新版本（各自带国内镜像兜底），可直接下载并静默安装（安装时程序会退出，完成后自动重新打开）。"
  >
    <template #extra>
      <div class="flex items-center gap-2">
        <span v-if="info" class="text-[11px] font-mono text-gray-500">
          v{{ info.Current }}
        </span>
        <button
          v-if="!info?.HasUpdate"
          :disabled="checking"
          class="px-3 py-1.5 rounded-lg text-xs font-semibold text-gray-300 border border-ink/10 hover:border-ink/25 bg-ink/[0.02] hover:bg-ink/[0.06] disabled:opacity-50 transition"
          @click="check"
        >
          {{ checking ? '检查中...' : '检查更新' }}
        </button>
        <template v-else>
          <button
            :disabled="installing"
            class="px-3 py-1.5 rounded-lg text-xs font-semibold text-white bg-gradient-to-r from-purple-700 to-indigo-600 hover:from-purple-600 hover:to-indigo-500 disabled:opacity-70 transition min-w-[112px]"
            @click="install(false)"
          >
            {{ installButtonText }}
          </button>
          <button
            :disabled="installing"
            class="px-3 py-1.5 rounded-lg text-xs font-semibold text-gray-300 border border-ink/10 hover:border-ink/25 bg-ink/[0.02] hover:bg-ink/[0.06] disabled:opacity-50 transition"
            title="直连 GitHub 太慢时用国内镜像下载同一个安装包"
            @click="install(true)"
          >
            镜像更新
          </button>
        </template>
      </div>
    </template>
  </setting-card-component>

  <!-- 下载进度: 点更新后立刻出现, 56MB 不再干等 -->
  <div v-if="installing && progress" class="glass-card px-5 py-3.5 -mt-1 space-y-2">
    <div class="flex items-center justify-between gap-3 text-[11px]">
      <span class="flex items-center gap-2 text-gray-400">
        <span
          class="w-1.5 h-1.5 rounded-full"
          :class="progress.State === 'launching' ? 'bg-emerald-400' : 'bg-sky-400 animate-pulse'"
        ></span>
        {{ progressStateText }}
      </span>
      <span class="font-mono text-gray-500">
        {{ progressSizeText }}<template v-if="progress.Total > 0"> · {{ progressPercent }}%</template>
      </span>
    </div>
    <div class="h-1.5 rounded-full bg-ink/[0.08] overflow-hidden">
      <div
        class="h-full rounded-full bg-gradient-to-r from-purple-500 to-indigo-400 transition-[width] duration-200"
        :class="{ 'animate-pulse': progress.Total <= 0 && progress.State === 'downloading' }"
        :style="{
          width:
            (progress.Total > 0
              ? progressPercent
              : progress.State === 'launching'
                ? 100
                : 8) + '%',
        }"
      ></div>
    </div>
    <div v-if="progress.Total <= 0 && progress.State === 'downloading'" class="text-[10px] text-gray-500">
      服务器未返回文件体积，仅显示已下载量
    </div>
  </div>

  <!-- 有新版本时展开说明 -->
  <div v-if="info?.HasUpdate" class="glass-card p-5 space-y-2 -mt-1">
    <div class="flex items-center justify-between gap-3">
      <div class="flex items-center gap-2">
        <span class="w-1.5 h-1.5 rounded-full bg-emerald-400 animate-pulse"></span>
        <h3 class="text-[13px] font-semibold text-ink">发现新版本 {{ info.Latest }}</h3>
      </div>
      <span class="text-[11px] text-gray-500 font-mono">
        <template v-if="info.SizeMb > 0">{{ info.SizeMb }} MB</template><template
          v-if="info.SizeMb > 0 && info.PublishedAt"
        >
          · </template
        ><template v-if="info.PublishedAt">{{ info.PublishedAt.slice(0, 10) }}</template>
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

  <!-- 开源地址 -->
  <div class="flex items-center gap-2 text-[11px] text-gray-500 px-1 -mt-1">
    <span>开源地址</span>
    <button
      class="text-gray-400 hover:text-ink underline underline-offset-2 font-mono"
      @click="openRepoHome"
    >
      github.com/YFantasyXX/JiaolongControl-F
    </button>
  </div>
  </div>
</template>
