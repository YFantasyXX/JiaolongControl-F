//! 页面分发与通用布局。

pub mod battery;
pub mod cpu;
pub mod fan;
pub mod fancurve;
pub mod general;
pub mod gpu;
pub mod home;
pub mod keyboard;
pub mod osd;
pub mod sensors;
pub mod settings;
pub mod smu;
pub mod trend;

use iced::widget::{Space, row};
use iced::Length;

use crate::app::{App, Page};
use crate::ui::{El, Pal};

pub fn view<'a>(app: &'a App, pal: Pal) -> El<'a> {
    match app.page {
        Page::Home => home::view(app, pal),
        Page::Sensors => sensors::view(app, pal),
        Page::Cpu => cpu::view(app, pal),
        Page::Gpu => gpu::view(app, pal),
        Page::Smu => smu::view(app, pal),
        Page::Battery => battery::view(app, pal),
        Page::Fan => fan::view(app, pal),
        Page::FanCurve => fancurve::view(app, pal),
        Page::Keyboard => keyboard::view(app, pal),
        Page::Osd => osd::view(app, pal),
        Page::General => general::view(app, pal),
        Page::Settings => settings::view(app, pal),
    }
}

/// 标准滚动容器：26px 左右内边距 + 垂直间距 + 自定义细滚动条
pub fn scroll_col<'a>(pal: Pal, items: Vec<El<'a>>, spacing: f32) -> El<'a> {
    crate::ui::scroll_page(pal, items, spacing)
}

/// 两栏并排
pub fn two<'a>(a: El<'a>, b: El<'a>) -> El<'a> {
    row![a, Space::new().width(Length::Fixed(14.0)), b].into()
}

/// 两列流式布局：每列内部卡片竖向堆叠、紧密衔接，避免逐行等高造成的卡片下方空位。
pub fn cols2<'a>(left: Vec<El<'a>>, right: Vec<El<'a>>) -> El<'a> {
    let mut lc = iced::widget::Column::new().width(Length::Fill).spacing(14.0);
    for e in left {
        lc = lc.push(e);
    }
    let mut rc = iced::widget::Column::new().width(Length::Fill).spacing(14.0);
    for e in right {
        rc = rc.push(e);
    }
    row![lc, Space::new().width(Length::Fixed(14.0)), rc].into()
}

/// 三栏并排
pub fn three<'a>(a: El<'a>, b: El<'a>, c: El<'a>) -> El<'a> {
    row![
        a,
        Space::new().width(Length::Fixed(14.0)),
        b,
        Space::new().width(Length::Fixed(14.0)),
        c
    ]
    .into()
}
