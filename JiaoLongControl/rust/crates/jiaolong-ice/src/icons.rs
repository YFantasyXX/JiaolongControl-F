//! 原版侧边栏 / 性能模式图标（由原 Vue 工程 PNG 预先着色为各主题状态下的 RGBA 原始像素）：
//! 深色未选中 #a0aec0 / 深色选中 #ffffff / 浅色未选中 #5a6478 / 浅色选中 #8a2be2。

use std::sync::OnceLock;

use iced::widget::{image, Image};
use iced::{Element, Length};

use crate::app::Msg;

const SZ: usize = 40;
const STRIDE: usize = SZ * SZ * 4;

static DARK_INACTIVE: &[u8] = include_bytes!("../assets/dark_inactive.bin");
static DARK_ACTIVE: &[u8] = include_bytes!("../assets/dark_active.bin");
static LIGHT_INACTIVE: &[u8] = include_bytes!("../assets/light_inactive.bin");
static LIGHT_ACTIVE: &[u8] = include_bytes!("../assets/light_active.bin");

static CACHE_DI: OnceLock<[image::Handle; 15]> = OnceLock::new();
static CACHE_DA: OnceLock<[image::Handle; 15]> = OnceLock::new();
static CACHE_LI: OnceLock<[image::Handle; 15]> = OnceLock::new();
static CACHE_LA: OnceLock<[image::Handle; 15]> = OnceLock::new();
static APP_ICON: OnceLock<image::Handle> = OnceLock::new();
static APP_ICON_RAW: &[u8] = include_bytes!("../assets/app_icon.rgba");

fn handles(which: (bool, bool)) -> &'static [image::Handle; 15] {
    let (data, cell): (&[u8], &OnceLock<[image::Handle; 15]>) = match which {
        (true, true) => (DARK_ACTIVE, &CACHE_DA),
        (true, false) => (DARK_INACTIVE, &CACHE_DI),
        (false, true) => (LIGHT_ACTIVE, &CACHE_LA),
        (false, false) => (LIGHT_INACTIVE, &CACHE_LI),
    };
    cell.get_or_init(|| {
        std::array::from_fn(|i| {
            let off = i * STRIDE;
            image::Handle::from_rgba(SZ as u32, SZ as u32, data[off..off + STRIDE].to_vec())
        })
    })
}

/// 图标索引：0..11 = 导航页面 1..12，12/13/14 = 性能模式 高性能/平衡/静音
pub fn icon<'a>(idx: usize, dark: bool, active: bool, size: f32) -> Element<'a, Msg> {
    let h = handles((dark, active))[idx.min(14)].clone();
    Image::new(h).width(Length::Fixed(size)).height(Length::Fixed(size)).into()
}

/// 应用图标（原版 icon.ico 的 256×256 RGBA，圆角透明）
pub fn app_icon<'a>(size: f32) -> Element<'a, Msg> {
    let h = APP_ICON
        .get_or_init(|| image::Handle::from_rgba(256, 256, APP_ICON_RAW.to_vec()))
        .clone();
    Image::new(h).width(Length::Fixed(size)).height(Length::Fixed(size)).into()
}

pub const PERF_HIGH: usize = 12;
pub const PERF_BALANCE: usize = 13;
pub const PERF_QUIET: usize = 14;
