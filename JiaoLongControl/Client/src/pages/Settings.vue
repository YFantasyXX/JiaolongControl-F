<script setup lang="ts">
import {computed, onMounted, ref} from 'vue'
import SettingToggle from '@/components/common/SettingToggle.vue'
import PawnIODriverMode from './Settings/components/PawnIODriverMode.vue'
import SoftwareUpdate from './Settings/components/SoftwareUpdate.vue'
import ThemeSetting from './Settings/components/ThemeSetting.vue'
import BootAutoStart from './Settings/components/BootAutoStart.vue'
import ThrmLinkSetting from './Settings/components/ThrmLinkSetting.vue'
import ConfigBackupSetting from './Settings/components/ConfigBackupSetting.vue'
import AutoSwitchSetting from './Settings/components/AutoSwitchSetting.vue'
import PowerLinkSetting from './Settings/components/PowerLinkSetting.vue'
import DiagnosticsSetting from './Settings/components/DiagnosticsSetting.vue'
import {useConfigStore} from '@/stores/config'
import {Update} from '@/utils/bridge'
import type {JiaoLongConfigType} from '@/types/config'

const configStore = useConfigStore()

// 本地版本号: 直接问宿主, 不依赖网络, 断网也能看到自己在跑哪一版
const version = ref('')

onMounted(async () => {
  try {
    const res = await Update.Version()
    if (res.Success && typeof res.Data === 'string') version.value = res.Data
  } catch {
    /* 取不到就不显示, 不打扰用户 */
  }
})

// 布尔开关卡片配置: title/description + config JSON 路径, 由 SettingToggle 统一渲染
// visibleWhen 返回 false 时该卡片不渲染
interface ToggleCard {
  title: string
  description: string
  configPath: string
  visibleWhen?: (config: JiaoLongConfigType) => boolean
}

const toggleCards: ToggleCard[] = [
  {
    title: '自启动高级风扇控制系统',
    description: '启用后，软件将在后台实时监控硬件温度，并依据【风扇曲线】页面中用户自定义的策略来动态调整风扇转速',
    configPath: 'App.BootAdvancedFanControlSystem',
  },
  {
    title: 'CPU 参数自动应用',
    description: '在软件启动时，自动载入并应用【CPU】设置页面中保存的功耗、频率、温度墙等高级参数',
    configPath: 'App.BootAdvancedCPUSystem',
  },
  {
    title: 'CPU 分核心降压',
    description: '启用后，【CPU】页面的核心电压偏移将由全核滑条替换为分核心降压：应用设置时逐核心写入 Curve Optimizer 数值（各核心数值在【Ryzen SMU】页面的分核矩阵中设置）',
    configPath: 'App.CpuCurveOptimizerPerCore',
  },
  {
    title: 'GPU 参数自动应用',
    description: '在软件启动时，自动载入并应用【GPU】设置页面中保存的核心与显存超频、电压曲线、功耗目标等参数',
    configPath: 'App.BootAdvancedGPUSystem',
  },
  {
    title: 'GPU 自动应用高级超频数值',
    description: '启用后，开机自动应用 GPU 参数时改用【GPU】页面高级超频中保存的核心/显存频率偏移（V/F 曲线偏移），代替常规的频率锁定',
    configPath: 'App.BootGpuUseAdvancedOffsets',
    visibleWhen: (config) => config.App.BootAdvancedGPUSystem,
  },
  {
    title: 'RyzenSMU 降压自动应用',
    description: '在软件启动时，自动应用【Ryzen SMU】页面中保存的 Curve Optimizer 降压设定（全核或分核，由下方选项决定）',
    configPath: 'App.BootSetRyzenSmuCurveOptimizerAll',
  },
  {
    title: 'RyzenSMU 分核降压模式',
    description: '启用后，启动时逐核心应用【Ryzen SMU】页面中保存的分核心 Curve Optimizer 数值，代替全核偏移',
    configPath: 'App.BootSetRyzenSmuCurveOptimizerPerCore',
    visibleWhen: (config) => config.App.BootSetRyzenSmuCurveOptimizerAll,
  },
  {
    title: '自启动键盘渐变',
    description: '启用后，开机及睡眠唤醒时自动开启键盘渐变（以启动时键盘当前颜色为锚点循环渐变）',
    configPath: 'App.BootKeyboardGradient',
  },
]

// config 未加载完成时先隐藏带 visibleWhen 条件的卡片
const visibleCards = computed(() => {
  const config = configStore.config
  return toggleCards.filter((card) => !card.visibleWhen || (!!config && card.visibleWhen(config)))
})
</script>

<template>
  <div class="p-6 h-full overflow-y-auto space-y-5 text-ink no-scrollbar pb-20">
    <!-- Header -->
    <div class="max-w-[1000px] mx-auto flex items-start justify-between gap-4">
      <div>
        <h1 class="text-2xl font-bold tracking-wider">系统设置</h1>
        <p class="text-[13px] text-gray-500 mt-1.5">
          管理 JiaoLongControl 的全局参数、自启动行为及显示偏好。
        </p>
      </div>
      <span
        v-if="version"
        class="mt-1 shrink-0 px-2.5 py-1 rounded-lg text-[11px] font-mono text-gray-400 border border-ink/10 bg-ink/[0.02]"
        title="当前运行版本 · 前三位跟随上游，第四位是本分支修订号"
      >
        JiaoLong Control-F v{{ version }}
      </span>
    </div>

    <!-- Setting Grid: TransitionGroup 驱动 visibleWhen 卡片 (如 SMU 分核降压模式) 的弹出/收起动画 -->
    <TransitionGroup
      class="max-w-[1000px] mx-auto grid grid-cols-1 gap-4 pt-4"
      name="card-pop"
      tag="div"
    >
      <!-- 通用设置 -->
      <ThemeSetting key="theme" />

      <!-- 自启动与自动应用策略 -->
      <BootAutoStart key="bootautostart" />
      <SettingToggle
        v-for="card in visibleCards"
        :key="card.configPath"
        :title="card.title"
        :description="card.description"
        :config-path="card.configPath"
      />

      <!-- THRM 双向联动 (检测不到设备时可在此手动开启) -->
      <ThrmLinkSetting key="thrmlink" />

      <!-- 自动切换风扇方案 / 配置备份恢复 / 诊断 -->
      <AutoSwitchSetting key="autoswitch" />
      <PowerLinkSetting key="powerlink" />
      <ConfigBackupSetting key="backup" />
      <DiagnosticsSetting key="diagnostics" />

      <PawnIODriverMode key="pawnio" />

      <!-- 软件更新 -->
      <SoftwareUpdate key="update" />
    </TransitionGroup>
  </div>
</template>
