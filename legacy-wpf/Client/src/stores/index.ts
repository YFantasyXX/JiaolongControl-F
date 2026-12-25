import {defineStore} from 'pinia'
import HOME from '@/assets/icon/HOME.png'
import CPU from '@/assets/icon/CPU.png'
import Fan from '@/assets/icon/Fan.png'
import Keyboard from '@/assets/icon/Keyboard.png'
import Settings from '@/assets/icon/Settings.png'
import Settings2 from '@/assets/icon/Settings2.png'
import AMD from '@/assets/icon/AMD.png'
import GPU from '@/assets/icon/GPU.png'
import FanCurve from '@/assets/icon/FanCurve.png'
import OSD from '@/assets/icon/Monitoring.png'
import HOME_Page from '@/pages/Home.vue'
import CPU_Page from '@/pages/CPU.vue'
import Fan_Page from '@/pages/Fan.vue'
import Keyboard_Page from '@/pages/KeyBoard.vue'
import Settings_Page from '@/pages/Settings.vue'
import GPU_Page from '@/pages/GPU.vue'
import RyzenSmu_Page from '@/pages/RyzenSmu.vue'
import FanCurveEditor from '@/pages/FanCurveEditor.vue'
import Osd_Page from '@/pages/Osd.vue'
import Sensors_Page from '@/pages/Sensors.vue'
import General_Page from '@/pages/General.vue'
import Battery_Page from '@/pages/Battery.vue'
import BatteryIcon from '@/assets/icon/Battery.png'

const PAGE_STORAGE_KEY = 'jl-ui-page'
const HIDDEN_NAV_KEY = 'jl-hidden-nav'
/** 侧边栏固定显示顺序（按标题匹配，num 稳定不变；隐藏栏目/页面记忆仍按 num 存） */
const NAV_FIXED_ORDER = [
  '主页',
  '传感器',
  '中央处理器',
  '图形处理器',
  'Ryzen SMU',
  '电池',
  '风扇',
  '风扇曲线',
  '键盘',
  'OSD',
  '常规设置',
  '系统设置',
]

/** 隐藏的导航项 (num 列表)。用户在「常规设置 → 界面栏目」里自由开关, 关掉的栏目不再出现在侧边栏 */
function loadHiddenNav(): number[] {
  try {
    const raw = localStorage.getItem(HIDDEN_NAV_KEY)
    const arr = raw ? JSON.parse(raw) : []
    if (!Array.isArray(arr)) return []
    return arr.filter((n) => Number.isInteger(n))
  } catch {
    return []
  }
}

const useStore = defineStore('store', {
  state: () => {
    // 页面状态持久化：记住上次停留的页面，重启后恢复
    let initialPage = HomeCardType[0]!.num
    const hidden = loadHiddenNav()
    try {
      const saved = Number(localStorage.getItem(PAGE_STORAGE_KEY))
      if (Number.isInteger(saved) && saved >= 1 && saved <= HomeCardType.length) {
        initialPage = saved
      }
    } catch {
      /* localStorage 不可用时使用默认页 */
    }
    // 上次停留的页被隐藏了: 退回主页, 别一启动就停在不可达页面
    if (hidden.includes(initialPage)) initialPage = HomeCardType[0]!.num
    return {
      SwitchPages: initialPage,
      HiddenNav: hidden,
    }
  },

  getters: {
    /** 固定顺序排列的全部栏目 (未知/新增项按默认顺序补在后面) */
    navItems() {
      const rank = (title: string) => {
        const i = NAV_FIXED_ORDER.indexOf(title)
        return i < 0 ? NAV_FIXED_ORDER.length + 1 : i
      }
      return [...HomeCardType].sort((a, b) => rank(a.title) - rank(b.title))
    },
  },

  actions: {
    setPage(page: number) {
      this.SwitchPages = page
      try {
        localStorage.setItem(PAGE_STORAGE_KEY, String(page))
      } catch {
        /* 忽略持久化失败 */
      }
    },
    setNavVisible(num: number, visible: boolean) {
      const set = new Set(this.HiddenNav)
      if (visible) set.delete(num)
      else set.add(num)
      this.HiddenNav = [...set]
      try {
        localStorage.setItem(HIDDEN_NAV_KEY, JSON.stringify(this.HiddenNav))
      } catch {
        /* 忽略持久化失败 */
      }
      // 正在看的栏目被关掉: 立即回主页
      if (!visible && this.SwitchPages === num) {
        this.setPage(HomeCardType[0]!.num)
      }
    },
  },
})
export const HomeCardType = [
  { title: '主页', icon: HOME, page: HOME_Page },
  { title: '中央处理器', icon: CPU, page: CPU_Page },
  { title: '图形处理器', icon: GPU, page: GPU_Page },
  { title: 'Ryzen SMU', icon: AMD, page: RyzenSmu_Page },
  { title: '风扇曲线', icon: FanCurve, page: FanCurveEditor },
  { title: '风扇', icon: Fan, page: Fan_Page },
  { title: '电池', icon: BatteryIcon, page: Battery_Page },
  { title: '键盘', icon: Keyboard, page: Keyboard_Page },
  { title: 'OSD', icon: OSD, page: Osd_Page },
  { title: '常规设置', icon: Settings2, page: General_Page },
  { title: '系统设置', icon: Settings, page: Settings_Page },
  // 新栏目追加在末尾, 保持旧版 localStorage 里记的页面序号不偏移
  { title: '传感器', icon: OSD, page: Sensors_Page },
].map((item, index) => ({
  ...item,
  num: index + 1,
}))

/** 「系统设置」页在侧边栏底部, 需按标题定位 (不依赖固定序号) */
export const SETTINGS_PAGE_NUM =
  HomeCardType.find((item) => item.title === '系统设置')?.num ?? HomeCardType.length

export default useStore
