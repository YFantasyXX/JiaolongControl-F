<script setup lang="ts">
import {computed, ref} from 'vue'
import {Message} from '@arco-design/web-vue'
import {Scene} from '@/utils/bridge'
import {useConfigStore} from '@/stores/config'
import type {SceneProfileType} from '@/types/config'

const configStore = useConfigStore()
const scenes = computed(() => configStore.config?.Scenes?.Scenes ?? [])
const activeScene = computed(() => configStore.config?.Scenes?.ActiveScene ?? '')
const applying = ref('')

async function applyScene(scene: SceneProfileType) {
  if (applying.value) return
  applying.value = scene.Name
  try {
    const res = await Scene.Apply(scene.Name)
    if (res.Success) {
      Message.success(res.Message || `已切换到「${scene.Name}」`)
      await configStore.refresh()
    } else {
      Message.error(res.Message || '场景切换失败')
    }
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '场景切换失败')
  } finally {
    applying.value = ''
  }
}

// --- 管理面板 ---
const manageVisible = ref(false)
const draft = ref<SceneProfileType[]>([])
const saving = ref(false)

const cpuProfiles = computed(() => configStore.config?.Cpu?.Profiles ?? [])
const fanProfiles = computed(() => configStore.config?.Fan?.Profiles ?? [])

function openManage() {
  draft.value = scenes.value.map((s) => ({...s}))
  manageVisible.value = true
}

function addScene() {
  const names = new Set(draft.value.map((s) => s.Name))
  let n = 1
  let name = `新场景 ${n}`
  while (names.has(name)) name = `新场景 ${++n}`
  draft.value.push({
    Name: name,
    CpuProfileId: cpuProfiles.value[0]?.Id ?? 'default',
    GpuClockMax: 0,
    MemoryClockMax: 0,
    FanProfile: '',
  })
}

function removeScene(index: number) {
  if (draft.value.length <= 1) {
    Message.warning('至少保留一个场景')
    return
  }
  draft.value.splice(index, 1)
}

async function saveManage() {
  if (!configStore.config) return
  const cleaned: SceneProfileType[] = []
  const seen = new Set<string>()
  for (const raw of draft.value) {
    const name = raw.Name.trim()
    if (!name) {
      Message.warning('场景名称不能为空')
      return
    }
    if (name.length > 16) {
      Message.warning('场景名称最多 16 个字符')
      return
    }
    if (seen.has(name)) {
      Message.warning(`场景名称「${name}」重复`)
      return
    }
    seen.add(name)
    cleaned.push({
      Name: name,
      CpuProfileId: raw.CpuProfileId || 'default',
      GpuClockMax: Math.max(0, Math.round(Number(raw.GpuClockMax) || 0)),
      MemoryClockMax: Math.max(0, Math.round(Number(raw.MemoryClockMax) || 0)),
      FanProfile: raw.FanProfile || '',
    })
  }
  saving.value = true
  const prevActive = configStore.config.Scenes.ActiveScene
  try {
    const prev = configStore.config.Scenes.Scenes
    configStore.config.Scenes.Scenes = cleaned
    if (configStore.config.Scenes.ActiveScene && !cleaned.some((s) => s.Name === configStore.config!.Scenes.ActiveScene))
      configStore.config.Scenes.ActiveScene = ''
    const res = await configStore.saveConfig()
    if (!res?.Success) {
      configStore.config.Scenes.Scenes = prev
      configStore.config.Scenes.ActiveScene = prevActive
      Message.error(res?.Message || '保存场景失败')
      return
    }
    manageVisible.value = false
    Message.success('场景已保存')
  } catch (e) {
    Message.error(e instanceof Error ? e.message : '保存场景失败')
  } finally {
    saving.value = false
  }
}
</script>

<template>
  <div class="panel-card space-y-3">
    <div class="flex items-center justify-between gap-3">
      <div class="flex items-center gap-2">
        <h2 class="text-[13px] font-semibold text-gray-300">场景模式</h2>
        <span v-if="activeScene" class="text-[10px] text-purple-400">当前：{{ activeScene }}</span>
      </div>
      <button
        class="text-[11px] text-gray-400 hover:text-ink border border-ink/10 hover:border-ink/25 px-2.5 py-1 rounded-lg transition-colors"
        @click="openManage"
      >
        管理场景
      </button>
    </div>
    <div v-if="scenes.length" class="grid grid-cols-2 md:grid-cols-4 gap-2">
      <button
        v-for="s in scenes"
        :key="s.Name"
        :disabled="!!applying"
        :class="[
          'text-left rounded-lg border px-3 py-2 transition-all duration-200 disabled:opacity-60',
          activeScene === s.Name
            ? 'border-cyber-purple bg-panel-active shadow-[0_0_12px_rgba(138,43,226,0.2)]'
            : 'border-ink/[0.08] bg-ink/[0.02] hover:border-ink/25 hover:bg-ink/[0.05]',
        ]"
        @click="applyScene(s)"
      >
        <div class="text-xs font-semibold text-ink truncate">{{ s.Name }}</div>
        <div class="text-[10px] text-gray-500 truncate mt-0.5">
          {{
            applying === s.Name
              ? '切换中…'
              : `CPU ${cpuProfiles.find((p) => p.Id === s.CpuProfileId)?.Name ?? s.CpuProfileId} · GPU ${
                  s.GpuClockMax > 0 ? `≤${s.GpuClockMax}MHz` : '不封顶'
                }`
          }}
        </div>
      </button>
    </div>
    <div v-else class="text-[11px] text-gray-500">还没有场景，点击「管理场景」新建。</div>

    <a-modal
      v-model:visible="manageVisible"
      title="管理场景"
      :footer="false"
      :width="720"
      :mask-closable="false"
    >
      <div class="space-y-3">
        <p class="text-[11px] text-gray-500">
          场景会依次应用 CPU 档位、GPU 频率封顶、风扇方案。GPU 上限填 0 表示不封顶。
        </p>
        <div class="space-y-2 max-h-[340px] overflow-y-auto pr-1">
          <div
            v-for="(s, idx) in draft"
            :key="idx"
            class="grid grid-cols-[1.1fr_1.2fr_0.8fr_0.8fr_1fr_auto] gap-2 items-center p-2 rounded-lg border border-ink/10 bg-ink/[0.02]"
          >
            <a-input v-model="s.Name" size="small" placeholder="场景名" :max-length="16" />
            <a-select v-model="s.CpuProfileId" size="small" placeholder="CPU 档位">
              <a-option v-for="p in cpuProfiles" :key="p.Id" :value="p.Id">{{ p.Name }}</a-option>
            </a-select>
            <a-input-number
              v-model="s.GpuClockMax"
              size="small"
              :min="0"
              :max="4000"
              :step="50"
              placeholder="GPU上限"
            />
            <a-input-number
              v-model="s.MemoryClockMax"
              size="small"
              :min="0"
              :max="12000"
              :step="50"
              placeholder="显存上限"
            />
            <a-select v-model="s.FanProfile" size="small" placeholder="不切换风扇">
              <a-option value="">不切换</a-option>
              <a-option v-for="p in fanProfiles" :key="p.Name" :value="p.Name">{{ p.Name }}</a-option>
            </a-select>
            <button
              class="w-6 h-6 flex items-center justify-center rounded text-rose-400/80 hover:text-rose-400 hover:bg-rose-500/10"
              title="删除场景"
              @click="removeScene(idx)"
            >
              ×
            </button>
          </div>
        </div>
        <div class="flex items-center justify-between pt-1">
          <button
            class="text-xs text-gray-400 hover:text-ink border border-dashed border-ink/20 hover:border-ink/40 px-3 py-1.5 rounded-lg transition-colors"
            @click="addScene"
          >
            ＋ 新建场景
          </button>
          <div class="flex gap-2">
            <button
              class="text-xs text-gray-400 hover:text-ink border border-ink/10 hover:border-ink/25 px-4 py-1.5 rounded-lg transition-colors"
              @click="manageVisible = false"
            >
              取消
            </button>
            <button
              :disabled="saving"
              class="text-xs font-medium text-white bg-gradient-to-r from-purple-700 to-indigo-600 hover:from-purple-600 hover:to-indigo-500 disabled:opacity-50 px-5 py-1.5 rounded-lg transition"
              @click="saveManage"
            >
              {{ saving ? '保存中…' : '保存' }}
            </button>
          </div>
        </div>
      </div>
    </a-modal>
  </div>
</template>
