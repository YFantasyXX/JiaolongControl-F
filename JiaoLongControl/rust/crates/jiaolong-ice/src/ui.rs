//! 设计系统：配色、渐变、按钮 / 开关 / 滑条 / 下拉 / 卡片等通用控件。

use iced::widget::{
    Space, button, checkbox, container, pick_list, scrollable, slider, text, text_input, toggler,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Shadow, Theme, Vector};

use crate::app::Msg;

pub type El<'a> = Element<'a, Msg>;

pub const MODAL_INPUT_ID: &str = "jlc-modal-input";

pub fn mix(a: Color, b: Color, t: f32) -> Color {
    Color {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

/// 仅调整不透明度（保留 RGB），用于动画淡入/淡出（不改色相，可叠在任意背景/渐变上）
pub fn with_a(c: Color, a: f32) -> Color {
    Color { a: c.a * a.clamp(0.0, 1.0), ..c }
}

#[derive(Clone, Copy)]
pub struct Pal {
    pub dark: bool,
    pub bg: Color,
    pub sidebar: Color,
    pub panel: Color,
    pub panel_hi: Color,
    pub border: Color,
    pub border_hi: Color,
    pub text: Color,
    pub sub: Color,
    pub dim: Color,
    pub accent: Color,
    pub accent2: Color,
    pub accent_soft: Color,
    pub ok: Color,
    pub warn: Color,
    pub danger: Color,
    pub grid: Color,
    pub primary2: Color,
}

impl Pal {
    pub fn of(dark: bool) -> Self {
        if dark {
            Self {
                dark: true,
                bg: Color::from_rgb8(0x07, 0x0a, 0x12),
                sidebar: Color::from_rgb8(0x0a, 0x0e, 0x18),
                panel: Color::from_rgb8(0x11, 0x17, 0x25),
                panel_hi: Color::from_rgb8(0x19, 0x21, 0x32),
                border: Color::from_rgba8(0x94, 0xa3, 0xb8, 0.16),
                border_hi: Color::from_rgba8(0x94, 0xa3, 0xb8, 0.30),
                text: Color::from_rgb8(0xf4, 0xf7, 0xfc),
                sub: Color::from_rgb8(0xae, 0xba, 0xcc),
                dim: Color::from_rgb8(0x80, 0x8f, 0xa6),
                accent: Color::from_rgb8(0x8b, 0x5c, 0xf6),
                accent2: Color::from_rgb8(0x3b, 0x82, 0xf6),
                accent_soft: Color::from_rgb8(0x1c, 0x1b, 0x38),
                ok: Color::from_rgb8(0x34, 0xd3, 0x99),
                warn: Color::from_rgb8(0xfb, 0xbf, 0x24),
                danger: Color::from_rgb8(0xfb, 0x71, 0x85),
                grid: Color::from_rgba8(0x94, 0xa3, 0xb8, 0.11),
                primary2: Color::from_rgb8(0x63, 0x66, 0xf1),
            }
        } else {
            Self {
                dark: false,
                bg: Color::from_rgb8(0xee, 0xf1, 0xf7),
                sidebar: Color::from_rgb8(0xf8, 0xfa, 0xfd),
                panel: Color::from_rgb8(0xff, 0xff, 0xff),
                panel_hi: Color::from_rgb8(0xf0, 0xf3, 0xf9),
                border: Color::from_rgba8(0x0f, 0x17, 0x2a, 0.10),
                border_hi: Color::from_rgba8(0x0f, 0x17, 0x2a, 0.20),
                text: Color::from_rgb8(0x0f, 0x17, 0x2a),
                sub: Color::from_rgb8(0x47, 0x55, 0x69),
                dim: Color::from_rgb8(0x64, 0x74, 0x8b),
                accent: Color::from_rgb8(0x7c, 0x3a, 0xed),
                accent2: Color::from_rgb8(0x25, 0x63, 0xeb),
                accent_soft: Color::from_rgb8(0xf3, 0xee, 0xfe),
                ok: Color::from_rgb8(0x05, 0x96, 0x69),
                warn: Color::from_rgb8(0xd9, 0x77, 0x06),
                danger: Color::from_rgb8(0xe1, 0x1d, 0x48),
                grid: Color::from_rgba8(0x0f, 0x17, 0x2a, 0.09),
                primary2: Color::from_rgb8(0x63, 0x66, 0xf1),
            }
        }
    }

    /// 页面切换过渡：所有前景色从背景色淡入（t=0 全背景，t=1 正常）
    pub fn fade(self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let bg = self.bg;
        let f = move |c: Color| mix(bg, c, t);
        Self {
            dark: self.dark,
            bg,
            sidebar: f(self.sidebar),
            panel: f(self.panel),
            panel_hi: f(self.panel_hi),
            border: f(self.border),
            border_hi: f(self.border_hi),
            text: f(self.text),
            sub: f(self.sub),
            dim: f(self.dim),
            accent: f(self.accent),
            accent2: f(self.accent2),
            accent_soft: f(self.accent_soft),
            ok: f(self.ok),
            warn: f(self.warn),
            danger: f(self.danger),
            grid: Color { a: self.grid.a * t, ..f(self.grid) },
            primary2: f(self.primary2),
        }
    }

    /// 整组配色按不透明度淡入（t=0 全透明，t=1 原样）：弹窗入场时遮罩/卡片/文字一起淡入
    pub fn with_alpha(self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let f = move |c: Color| with_a(c, t);
        Self {
            dark: self.dark,
            bg: f(self.bg),
            sidebar: f(self.sidebar),
            panel: f(self.panel),
            panel_hi: f(self.panel_hi),
            border: f(self.border),
            border_hi: f(self.border_hi),
            text: f(self.text),
            sub: f(self.sub),
            dim: f(self.dim),
            accent: f(self.accent),
            accent2: f(self.accent2),
            accent_soft: f(self.accent_soft),
            ok: f(self.ok),
            warn: f(self.warn),
            danger: f(self.danger),
            grid: f(self.grid),
            primary2: f(self.primary2),
        }
    }

    pub fn card_style(self) -> container::Style {
        // 全部颜色从调色板派生（不硬编码）：页面淡入（Pal::fade）/弹窗淡入（with_alpha）时卡片背景同步过渡
        let (top, bottom) = if self.dark {
            (mix(self.panel, self.panel_hi, 0.62), mix(self.panel, self.bg, 0.40))
        } else {
            (mix(self.panel, self.panel_hi, 0.18), mix(self.panel, self.bg, 0.35))
        };
        // 柔和边框差：深色提亮少许形成受光描边，浅色略收紧，避免纯白卡片在浅底上发灰
        let border = mix(self.border, self.text, if self.dark { 0.10 } else { 0.06 });
        // 深色主题：顶部 ~5% 叠一层极淡高光（模拟上缘受光），主体仍为纵向渐变
        let bg = if self.dark {
            lin3(mix(top, self.text, 0.045), top, bottom, 0.05)
        } else {
            lin(top, bottom)
        };
        container::Style {
            background: Some(bg),
            border: Border { color: border, width: 1.0, radius: 16.0.into() },
            shadow: self.card_shadow(),
            ..Default::default()
        }
    }

    pub fn card_shadow(self) -> Shadow {
        if self.dark {
            Shadow {
                color: with_a(mix(self.bg, Color::BLACK, 0.55), 0.42),
                offset: Vector::new(0.0, 8.0),
                blur_radius: 20.0,
            }
        } else {
            Shadow {
                color: with_a(mix(self.text, Color::BLACK, 0.15), 0.085),
                offset: Vector::new(0.0, 5.0),
                blur_radius: 16.0,
            }
        }
    }

    /// 窗口内容区背景（极淡的纵向渐变，避免纯平死板）
    pub fn bg_grad(self) -> Background {
        if self.dark {
            lin(Color::from_rgb8(0x09, 0x0c, 0x16), Color::from_rgb8(0x06, 0x08, 0x10))
        } else {
            lin(Color::from_rgb8(0xf3, 0xf6, 0xfc), Color::from_rgb8(0xe9, 0xed, 0xf6))
        }
    }

    pub fn sidebar_grad(self) -> Background {
        if self.dark {
            lin(Color::from_rgb8(0x0c, 0x11, 0x1e), Color::from_rgb8(0x08, 0x0b, 0x15))
        } else {
            lin(Color::from_rgb8(0xfb, 0xfc, 0xff), Color::from_rgb8(0xf1, 0xf4, 0xfa))
        }
    }

    pub fn accent_grad(self) -> Background {
        // 与强调色同透明度：配合 Pal::with_alpha 做整体淡入时不会提前露出不透明高光
        let w = with_a(Color::WHITE, self.accent.a);
        lin(mix(self.accent, w, 0.08), self.primary2)
    }
}

/// 线性渐变：默认从上到下
pub fn lin(top: Color, bottom: Color) -> Background {
    Background::Gradient(
        iced::Gradient::Linear(
            iced::gradient::Linear::new(iced::Radians(std::f32::consts::FRAC_PI_2))
                .add_stop(0.0, top)
                .add_stop(1.0, bottom),
        ),
    )
}

/// 横向渐变
pub fn lin_h(left: Color, right: Color) -> Background {
    Background::Gradient(
        iced::Gradient::Linear(
            iced::gradient::Linear::new(iced::Radians(0.0))
                .add_stop(0.0, left)
                .add_stop(1.0, right),
        ),
    )
}

/// 三段纵向渐变（顶部高光 → 主体 → 底部），用于卡片上缘的柔和受光
fn lin3(top_hi: Color, top: Color, bottom: Color, hi_stop: f32) -> Background {
    Background::Gradient(
        iced::Gradient::Linear(
            iced::gradient::Linear::new(iced::Radians(std::f32::consts::FRAC_PI_2))
                .add_stop(0.0, top_hi)
                .add_stop(hi_stop.clamp(0.01, 0.5), top)
                .add_stop(1.0, bottom),
        ),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BtnKind {
    Normal,
    Accent,
    Ok,
    Warn,
    Danger,
    Ghost,
}

pub fn btn_style(pal: Pal, kind: BtnKind, active: bool) -> impl Fn(&Theme, button::Status) -> button::Style + 'static {
    move |_theme, status| {
        // 悬停：提亮背景 + 边框混入强调色；按下：在悬停基础上再压一档，阴影收紧
        let hovered = matches!(status, button::Status::Hovered);
        let pressed = matches!(status, button::Status::Pressed);
        let disabled = matches!(status, button::Status::Disabled);
        let radius = 10.0;
        let mut style = button::Style {
            background: Some(pal.panel_hi.into()),
            text_color: pal.sub,
            border: Border { color: pal.border, width: 1.0, radius: radius.into() },
            ..Default::default()
        };
        match kind {
            BtnKind::Accent => {
                let w = with_a(Color::WHITE, pal.text.a);
                style.background = Some(if pressed {
                    lin(mix(pal.accent, pal.primary2, 0.45), mix(pal.primary2, pal.bg, 0.08))
                } else if hovered {
                    lin(mix(pal.accent, w, 0.16), mix(pal.primary2, w, 0.08))
                } else {
                    pal.accent_grad()
                });
                style.text_color = w;
                style.border = Border { color: Color::TRANSPARENT, width: 0.0, radius: radius.into() };
                style.shadow = Shadow {
                    color: mix(Color::TRANSPARENT, pal.accent, if pressed { 0.20 } else if hovered { 0.42 } else { 0.28 }),
                    offset: Vector::new(0.0, if pressed { 1.0 } else { 3.0 }),
                    blur_radius: if pressed { 6.0 } else if hovered { 14.0 } else { 10.0 },
                };
            }
            BtnKind::Ok | BtnKind::Warn | BtnKind::Danger => {
                // 语义色按钮共用同一套三档（常态 / 悬停 / 按下）明度阶梯
                let (tone, base, hover, down) = match kind {
                    BtnKind::Ok => (pal.ok, 0.14, 0.30, 0.42),
                    BtnKind::Warn => (pal.warn, 0.12, 0.28, 0.40),
                    _ => (pal.danger, 0.12, 0.30, 0.42),
                };
                let k = if pressed { down } else if hovered { hover } else { base };
                let edge = if pressed { 0.92 } else if hovered { 0.75 } else { 0.45 };
                style.background = Some(mix(pal.panel, tone, k).into());
                style.text_color = tone;
                style.border = Border { color: mix(pal.border, tone, edge), width: 1.0, radius: radius.into() };
            }
            BtnKind::Ghost | BtnKind::Normal => {
                let (bg, border, fg) = if pressed {
                    (mix(pal.panel_hi, pal.bg, 0.32), mix(pal.border, pal.accent, 0.55), pal.text)
                } else if hovered {
                    (pal.panel_hi, mix(pal.border_hi, pal.accent, 0.30), pal.text)
                } else {
                    (Color::TRANSPARENT, pal.border, pal.sub)
                };
                style.background = Some(bg.into());
                style.text_color = fg;
                style.border = Border { color: border, width: 1.0, radius: radius.into() };
            }
        }
        if active && matches!(kind, BtnKind::Normal | BtnKind::Ghost) {
            let bg = if pressed {
                mix(pal.accent_soft, pal.accent, 0.16)
            } else if hovered {
                mix(pal.accent_soft, pal.accent, 0.09)
            } else {
                pal.accent_soft
            };
            let edge = if pressed { 0.80 } else if hovered { 0.68 } else { 0.55 };
            style.background = Some(bg.into());
            style.text_color = pal.accent;
            style.border = Border { color: mix(pal.border, pal.accent, edge), width: 1.0, radius: radius.into() };
        }
        if disabled {
            style.text_color = pal.dim;
            style.background = Some(pal.panel_hi.scale_alpha(0.5).into());
            style.shadow = Shadow::default();
        }
        style
    }
}

pub fn scroll_style(pal: Pal) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style + 'static {
    move |_theme, status| {
        let hovered = matches!(status, scrollable::Status::Hovered { .. } | scrollable::Status::Dragged { .. });
        scrollable::Style {
            container: container::Style::default(),
            vertical_rail: scrollable::Rail {
                background: Some(Color::TRANSPARENT.into()),
                border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 0.0.into() },
                scroller: scrollable::Scroller {
                    background: if hovered {
                        mix(pal.panel_hi, pal.accent, 0.72).into()
                    } else {
                        mix(pal.panel_hi, pal.text, 0.18).into()
                    },
                    border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 4.0.into() },
                },
            },
            horizontal_rail: scrollable::Rail {
                background: None,
                border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 0.0.into() },
                scroller: scrollable::Scroller {
                    background: Color::TRANSPARENT.into(),
                    border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 0.0.into() },
                },
            },
            gap: None,
            auto_scroll: scrollable::AutoScroll {
                background: pal.panel.into(),
                border: Border { color: pal.border, width: 1.0, radius: 8.0.into() },
                shadow: Default::default(),
                icon: pal.text,
            },
        }
    }
}

pub fn card<'a>(pal: Pal, content: impl Into<El<'a>>) -> El<'a> {
    container(content)
        .padding(22)
        .width(Length::Fill)
        .style(move |_| pal.card_style())
        .into()
}

/// 卡片（标题 + 内容）
pub fn panel<'a>(pal: Pal, title: &'a str, content: impl Into<El<'a>>) -> El<'a> {
    card(
        pal,
        iced::widget::column![
            section_title(pal, title, pal.accent),
            gap(10.0),
            content.into(),
        ],
    )
}

/// 统一字体：显式指定微软雅黑 UI，避免自定义字重时回退到默认字体导致拉丁字形错乱
pub fn fnt(weight: iced::font::Weight) -> iced::Font {
    iced::Font {
        family: iced::font::Family::Name("Microsoft YaHei UI"),
        weight,
        ..Default::default()
    }
}

fn bold(_size: f32) -> iced::Font {
    fnt(iced::font::Weight::Bold)
}

fn semibold(_size: f32) -> iced::Font {
    fnt(iced::font::Weight::Semibold)
}

/// 小节标题：统一左侧强调竖条 + 半粗标题（全站同款式；竖条沿用调用方传入的语义色并带极淡同色辉光）
pub fn section_title<'a>(pal: Pal, title: &'a str, color: Color) -> El<'a> {
    let bar = iced::widget::container(Space::new().width(Length::Fixed(3.0)).height(Length::Fixed(15.0))).style(
        move |_| container::Style {
            background: Some(lin_h(color, mix(color, pal.accent2, 0.55))),
            border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 2.0.into() },
            shadow: Shadow {
                color: mix(Color::TRANSPARENT, color, 0.50),
                offset: Vector::new(0.0, 0.0),
                blur_radius: 6.0,
            },
            ..Default::default()
        },
    );
    iced::widget::row![bar, Space::new().width(Length::Fixed(8.0)), text(title).size(13).color(pal.text).font(semibold(13.0))]
        .align_y(Alignment::Center)
        .into()
}

pub fn page_title<'a>(pal: Pal, title: &'a str, sub: &'a str) -> El<'a> {
    iced::widget::column![
        text(title).size(27).color(pal.text).font(bold(27.0)),
        text(sub).size(12).color(pal.sub),
    ]
    .spacing(6)
    .into()
}

pub fn h1<'a>(pal: Pal, title: &'a str) -> El<'a> {
    section_title(pal, title, pal.accent)
}

/// 顶部状态胶囊：彩色状态点 + 标签 + 当前值
pub fn status_chip<'a>(pal: Pal, label: &'a str, value: impl Into<String>, color: Color) -> El<'a> {
    let value = value.into();
    iced::widget::container(
        iced::widget::row![
            dot(color, 6.0),
            Space::new().width(Length::Fixed(6.0)),
            text(label).size(10.5).color(pal.dim),
            Space::new().width(Length::Fixed(6.0)),
            text(value).size(10.5).color(pal.text).font(fnt(iced::font::Weight::Semibold)),
        ]
        .align_y(Alignment::Center),
    )
    .padding([5, 12])
    .style(move |_| container::Style {
        background: Some(mix(pal.panel_hi, pal.bg, 0.25).into()),
        border: Border { color: pal.border, width: 1.0, radius: 999.0.into() },
        ..Default::default()
    })
    .into()
}

pub fn label<'a>(pal: Pal, s: impl Into<String>) -> El<'a> {
    text(s.into()).size(12).color(pal.dim).into()
}

pub fn desc<'a>(pal: Pal, s: impl Into<String>) -> El<'a> {
    // 1.55 行高：多行说明段落行距舒展，不一行贴一行
    text(s.into())
        .size(11)
        .color(pal.dim)
        .line_height(1.55)
        .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
        .into()
}

pub fn kv<'a>(pal: Pal, k: impl Into<String>, v: impl Into<String>) -> El<'a> {
    // 上下各 3px 行内留白 + 16px 键值间距：与所在列的 spacing 叠加后行距更舒展，长值换行也不贴键名
    iced::widget::container(
        iced::widget::row![
            text(k.into()).size(12).color(pal.sub),
            Space::new().width(Length::Fixed(16.0)),
            text(v.into())
                .size(12)
                .color(pal.text)
                .width(Length::Fill)
                .align_x(Alignment::End)
                .line_height(1.35)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
        ]
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([3, 0])
    .into()
}

pub fn kv_colored<'a>(pal: Pal, k: impl Into<String>, v: impl Into<String>, color: Color) -> El<'a> {
    iced::widget::container(
        iced::widget::row![
            text(k.into()).size(12).color(pal.sub),
            Space::new().width(Length::Fill),
            text(v.into()).size(12).color(color),
        ]
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([3, 0])
    .into()
}

pub fn metric<'a>(pal: Pal, k: impl Into<String>, v: impl Into<String>, unit: &'a str) -> El<'a> {
    iced::widget::column![
        text(k.into()).size(11).color(pal.dim),
        iced::widget::row![
            text(v.into()).size(22).color(pal.text).font(semibold(22.0)),
            text(unit).size(11).color(pal.dim),
        ]
        .align_y(Alignment::End)
        .spacing(3),
    ]
    .spacing(3)
    .into()
}

pub fn big_metric<'a>(pal: Pal, v: String, unit: &'a str, color: Color) -> El<'a> {
    iced::widget::row![
        text(v).size(40).color(color),
        text(unit).size(13).color(pal.sub),
    ]
    .align_y(Alignment::End)
    .spacing(5)
    .into()
}

pub fn bar<'a>(pal: Pal, pct: f32, width: f32) -> El<'a> {
    let p = (pct / 100.0).clamp(0.0, 1.0);
    let warn = p > 0.72;
    let color = if p > 0.9 {
        pal.danger
    } else if warn {
        pal.warn
    } else {
        pal.accent
    };
    let fill: Background = if warn { color.into() } else { lin_h(pal.accent, pal.accent2) };
    iced::widget::row![
        container(Space::new().width(Length::Fixed((width * p).max(0.5)))).height(Length::Fixed(8.0)).style(
            move |_| container::Style {
                background: Some(fill),
                border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 4.0.into() },
                ..Default::default()
            }
        ),
        container(Space::new().width(Length::Fixed((width * (1.0 - p)).max(0.0))))
            .height(Length::Fixed(8.0))
            .style(move |_| container::Style {
                background: Some(pal.panel_hi.into()),
                border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 4.0.into() },
                ..Default::default()
            }),
    ]
    .into()
}

/// 占满父容器宽度的进度条（按百分比分配两侧比例）
pub fn bar_fill<'a>(pal: Pal, pct: f32) -> El<'a> {
    let p = (pct / 100.0).clamp(0.0, 1.0);
    let warn = p > 0.72;
    let color = if p > 0.9 {
        pal.danger
    } else if warn {
        pal.warn
    } else {
        pal.accent
    };
    let fill: Background = if warn { color.into() } else { lin_h(pal.accent, pal.accent2) };
    let f = ((p * 1000.0).round() as u16).max(1);
    let rest = (1000u16.saturating_sub(f)).max(1);
    iced::widget::row![
        container(Space::new().width(Length::Fill))
            .width(Length::FillPortion(f))
            .height(Length::Fixed(8.0))
            .style(move |_| container::Style {
                background: Some(fill),
                border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 4.0.into() },
                ..Default::default()
            }),
        container(Space::new().width(Length::Fill))
            .width(Length::FillPortion(rest))
            .height(Length::Fixed(8.0))
            .style(move |_| container::Style {
                background: Some(pal.panel_hi.into()),
                border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 4.0.into() },
                ..Default::default()
            }),
    ]
    .width(Length::Fill)
    .into()
}

pub fn btn<'a>(pal: Pal, label: impl Into<String>, msg: Msg) -> El<'a> {
    btn_kind(pal, label, msg, BtnKind::Ghost, false)
}

pub fn btn_kind<'a>(
    pal: Pal,
    label: impl Into<String>,
    msg: Msg,
    kind: BtnKind,
    active: bool,
) -> El<'a> {
    let label = label.into();
    let fg = match kind {
        BtnKind::Accent => with_a(Color::WHITE, pal.text.a),
        BtnKind::Ok => pal.ok,
        BtnKind::Warn => pal.warn,
        BtnKind::Danger => pal.danger,
        _ if active => pal.accent,
        _ => pal.text,
    };
    let weight = if matches!(kind, BtnKind::Accent) || active { iced::font::Weight::Semibold } else { iced::font::Weight::Medium };
    button(
        container(text(label).size(12).color(fg).font(fnt(weight)))
            .center_x(Length::Shrink)
            .center_y(Length::Shrink)
            .padding([1, 4]),
    )
    .on_press(msg)
    .padding([10, 17])
    .style(btn_style(pal, kind, active))
    .into()
}

/// 占满整行的按钮（用于纵向列表）
pub fn btn_fill<'a>(pal: Pal, label: impl Into<String>, msg: Msg, kind: BtnKind, active: bool) -> El<'a> {
    let label = label.into();
    let fg = match kind {
        BtnKind::Accent => with_a(Color::WHITE, pal.text.a),
        BtnKind::Ok => pal.ok,
        BtnKind::Warn => pal.warn,
        BtnKind::Danger => pal.danger,
        _ if active => pal.accent,
        _ => pal.text,
    };
    button(container(text(label).size(12).color(fg)).width(Length::Fill).padding([1, 4]))
        .on_press(msg)
        .padding([10, 15])
        .width(Length::Fill)
        .style(btn_style(pal, kind, active))
        .into()
}

pub fn btn_danger<'a>(pal: Pal, label: impl Into<String>, msg: Msg) -> El<'a> {
    btn_kind(pal, label, msg, BtnKind::Danger, false)
}

pub fn btn_ok<'a>(pal: Pal, label: impl Into<String>, msg: Msg) -> El<'a> {
    btn_kind(pal, label, msg, BtnKind::Ok, false)
}

pub fn btn_warn<'a>(pal: Pal, label: impl Into<String>, msg: Msg) -> El<'a> {
    btn_kind(pal, label, msg, BtnKind::Warn, false)
}

/// 选项胶囊：选中态为淡强调底色 + 强调描边（不使用大块渐变填充）
/// 悬停：底色向强调色微混、描边提亮；按下：底色压暗、描边再收紧
fn pill_style(pal: Pal, active: bool) -> impl Fn(&Theme, button::Status) -> button::Style + 'static {
    move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered);
        let pressed = matches!(status, button::Status::Pressed);
        if active {
            let bg = if pal.dark {
                let (a, b) = if pressed {
                    (0.26, 0.16)
                } else if hovered {
                    (0.22, 0.12)
                } else {
                    (0.16, 0.09)
                };
                lin(mix(pal.panel_hi, pal.accent, a), mix(pal.panel_hi, pal.accent, b))
            } else {
                let (a, b) = if pressed {
                    (0.15, 0.07)
                } else if hovered {
                    (0.12, 0.04)
                } else {
                    (0.06, 0.0)
                };
                lin(mix(pal.accent_soft, pal.accent, a), mix(pal.accent_soft, pal.accent, b))
            };
            let edge = if pressed { 0.80 } else if hovered { 0.72 } else { 0.62 };
            if pal.dark {
                let glow = if pressed { 0.14 } else if hovered { 0.30 } else { 0.22 };
                return button::Style {
                    background: Some(bg),
                    text_color: pal.text,
                    border: Border { color: mix(pal.border, pal.accent, edge), width: 1.0, radius: 10.0.into() },
                    shadow: Shadow {
                        color: mix(Color::TRANSPARENT, pal.accent, glow),
                        offset: Vector::new(0.0, if pressed { 1.0 } else { 2.0 }),
                        blur_radius: if pressed { 5.0 } else { 9.0 },
                    },
                    ..Default::default()
                };
            }
            return button::Style {
                background: Some(bg),
                text_color: pal.accent,
                border: Border { color: mix(pal.border, pal.accent, edge), width: 1.0, radius: 10.0.into() },
                ..Default::default()
            };
        }
        let (bg, border, fg) = if pressed {
            (mix(pal.panel_hi, pal.bg, 0.28), mix(pal.border, pal.accent, 0.55), pal.text)
        } else if hovered {
            (mix(pal.panel_hi, pal.accent, 0.10), mix(pal.border_hi, pal.accent, 0.32), pal.text)
        } else {
            (pal.panel_hi, pal.border, pal.sub)
        };
        button::Style {
            background: Some(bg.into()),
            text_color: fg,
            border: Border { color: border, width: 1.0, radius: 10.0.into() },
            ..Default::default()
        }
    }
}

fn pill_fg(pal: Pal, active: bool) -> Color {
    if active {
        if pal.dark { pal.text } else { pal.accent }
    } else {
        pal.sub
    }
}

/// 等宽分段按钮
pub fn pill<'a>(pal: Pal, label: impl Into<String>, active: bool, msg: Msg) -> El<'a> {
    let label = label.into();
    let weight = if active { iced::font::Weight::Semibold } else { iced::font::Weight::Medium };
    button(
        container(text(label).size(12).color(pill_fg(pal, active)).font(fnt(weight)))
            .center_x(Length::Fill)
            .padding([9, 13]),
    )
    .on_press(msg)
    .padding(0)
    .width(Length::Fill)
    .style(pill_style(pal, active))
    .into()
}

pub fn pill_fixed<'a>(pal: Pal, label: impl Into<String>, active: bool, msg: Msg) -> El<'a> {
    let label = label.into();
    let weight = if active { iced::font::Weight::Semibold } else { iced::font::Weight::Medium };
    button(
        container(text(label).size(12).color(pill_fg(pal, active)).font(fnt(weight)))
            .center_x(Length::Shrink)
            .center_y(Length::Shrink)
            .padding([1, 3]),
    )
    .on_press(msg)
    .padding([9, 16])
    .style(pill_style(pal, active))
    .into()
}

/// 图标选项卡（原版性能模式大按钮：图标 + 文字）
pub fn icon_tile<'a>(pal: Pal, icon_idx: usize, label: impl Into<String>, active: bool, dark: bool, msg: Msg) -> El<'a> {
    let label = label.into();
    let icon = crate::icons::icon(icon_idx, dark, active, 30.0);
    let icon_box = container(icon)
        .width(Length::Fill)
        .height(Length::Fixed(32.0))
        .align_x(Alignment::Center)
        .align_y(Alignment::Center);
    let content = container(
        iced::widget::column![
            icon_box,
            gap(9.0),
            text(label).size(12).color(if active { pal.text } else { pal.sub }).font(fnt(if active { iced::font::Weight::Semibold } else { iced::font::Weight::Medium })),
        ]
        .align_x(Alignment::Center),
    )
    .width(Length::Fill)
    .center_x(Length::Fill)
    .padding([16, 10]);
    button(content)
        .on_press(msg)
        .padding(0)
        .width(Length::Fill)
        .style(move |_t, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let (bg, border) = if active {
                let b = lin(mix(pal.panel, pal.accent, 0.26), mix(pal.panel, pal.accent2, 0.14));
                (b, mix(pal.border, pal.accent, 0.70))
            } else if hovered {
                (lin(mix(pal.panel_hi, pal.text, 0.05), pal.panel_hi), pal.border_hi)
            } else {
                (pal.panel_hi.into(), pal.border)
            };
            button::Style {
                background: Some(bg),
                text_color: pal.text,
                border: Border { color: border, width: 1.0, radius: 14.0.into() },
                shadow: if active {
                    Shadow {
                        color: mix(Color::TRANSPARENT, pal.accent, 0.22),
                        offset: Vector::new(0.0, 3.0),
                        blur_radius: 12.0,
                    }
                } else {
                    Shadow::default()
                },
                ..Default::default()
            }
        })
        .into()
}

pub fn toggle<'a>(pal: Pal, checked: bool, label: impl Into<String>, msg: Msg) -> El<'a> {
    toggler(checked)
        .label(label.into())
        .text_size(12)
        .spacing(10)
        .on_toggle(move |_| msg.clone())
        .style(move |_theme, status| {
            let hovered = matches!(status, toggler::Status::Hovered { .. });
            let (bg, border) = if checked {
                (pal.accent_grad(), Color::TRANSPARENT)
            } else if hovered {
                (lin(mix(pal.panel_hi, pal.text, 0.05), pal.panel_hi), pal.border_hi)
            } else {
                (pal.panel_hi.into(), pal.border)
            };
            toggler::Style {
                background: bg,
                background_border_width: 1.0,
                background_border_color: border,
                foreground: Color::WHITE.into(),
                foreground_border_width: 0.0,
                foreground_border_color: Color::TRANSPARENT,
                text_color: Some(if checked { pal.text } else { pal.sub }),
                border_radius: Some(11.0.into()),
                padding_ratio: 0.25,
            }
        })
        .into()
}

pub fn check<'a>(pal: Pal, checked: bool, label: impl Into<String>, msg: Msg) -> El<'a> {
    checkbox(checked)
        .label(label.into())
        .text_size(12)
        .size(16)
        .spacing(10)
        .on_toggle(move |_| msg.clone())
        .style(move |_theme, status| {
            let hovered = matches!(status, checkbox::Status::Hovered { .. });
            checkbox::Style {
                background: if checked { pal.accent_grad() } else { pal.panel_hi.into() },
                icon_color: Color::WHITE,
                border: Border {
                    color: if checked || hovered { pal.accent } else { pal.border },
                    width: 1.0,
                    radius: 5.0.into(),
                },
                text_color: Some(pal.sub),
            }
        })
        .into()
}

/// 自定义强调色的滑条（键盘 RGB 通道等使用）
pub fn slider_color(pal: Pal, color: Color) -> impl Fn(&Theme, slider::Status) -> slider::Style + 'static {
    move |_theme, status| {
        let hovered = !matches!(status, slider::Status::Active);
        slider::Style {
            rail: slider::Rail {
                backgrounds: (color.into(), pal.panel_hi.into()),
                width: 5.0,
                border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 4.0.into() },
            },
            handle: slider::Handle {
                shape: slider::HandleShape::Circle { radius: if hovered { 8.0 } else { 7.0 } },
                background: Color::WHITE.into(),
                border_width: 2.0,
                border_color: color,
            },
        }
    }
}

fn style_slider(pal: Pal) -> impl Fn(&Theme, slider::Status) -> slider::Style + 'static {
    move |_theme, status| {
        let hovered = !matches!(status, slider::Status::Active);
        slider::Style {
            rail: slider::Rail {
                backgrounds: (lin_h(pal.accent, mix(pal.accent, pal.accent2, 0.55)), pal.panel_hi.into()),
                width: 5.0,
                border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 4.0.into() },
            },
            handle: slider::Handle {
                shape: slider::HandleShape::Circle { radius: if hovered { 8.0 } else { 7.0 } },
                background: Color::WHITE.into(),
                border_width: 2.0,
                border_color: pal.accent,
            },
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn slider_row<'a>(
    pal: Pal,
    label: impl Into<String>,
    min: i32,
    max: i32,
    value: i32,
    step: i32,
    unit: &'a str,
    on: impl Fn(i32) -> Msg + 'a,
) -> El<'a> {
    let step = step.max(1);
    let clamped = value.clamp(min, max);
    let idx = ((clamped - min) / step).min(((max - min + step - 1) / step).max(1));
    let lo = 0_i32;
    let hi = ((max - min + step - 1) / step).max(1);
    iced::widget::row![
        text(label.into()).size(12).color(pal.sub).width(Length::Fixed(140.0)).wrapping(iced::widget::text::Wrapping::WordOrGlyph),
        slider(lo..=hi, idx, move |v| on((min + v * step).min(max))).step(1).style(style_slider(pal)).width(Length::Fill),
        text(format!("{:>6} {unit}", clamped)).size(12).color(pal.text).width(Length::Fixed(86.0)),
    ]
    .align_y(Alignment::Center)
    .spacing(12)
    .into()
}

#[allow(clippy::too_many_arguments)]
pub fn slider_row_fmt<'a>(
    pal: Pal,
    label: impl Into<String>,
    min: i32,
    max: i32,
    value: i32,
    step: i32,
    fmt: impl Fn(i32) -> String + 'a,
    on: impl Fn(i32) -> Msg + 'a,
) -> El<'a> {
    let step = step.max(1);
    let clamped = value.clamp(min, max);
    let idx = ((clamped - min) / step).min(((max - min + step - 1) / step).max(1));
    let hi = ((max - min + step - 1) / step).max(1);
    iced::widget::row![
        text(label.into()).size(12).color(pal.sub).width(Length::Fixed(146.0)).wrapping(iced::widget::text::Wrapping::WordOrGlyph),
        slider(0..=hi, idx, move |v| on((min + v * step).min(max))).step(1).style(style_slider(pal)).width(Length::Fill),
        text(fmt(clamped)).size(12).color(pal.text).width(Length::Fixed(92.0)),
    ]
    .align_y(Alignment::Center)
    .spacing(12)
    .into()
}

pub fn input<'a>(
    pal: Pal,
    placeholder: &'a str,
    value: &'a str,
    on_input: impl Fn(String) -> Msg + 'a,
) -> El<'a> {
    text_input(placeholder, value)
        .id(iced::widget::Id::new(MODAL_INPUT_ID))
        .on_input(on_input)
        .on_submit(Msg::ModalConfirm)
        .size(13)
        .padding([10, 12])
        .width(Length::Fill)
        .style(move |_theme, status| {
            let focused = matches!(status, text_input::Status::Focused { .. });
            text_input::Style {
                background: mix(pal.panel_hi, pal.panel, 0.35).into(),
                border: Border {
                    color: if focused { pal.accent } else { pal.border },
                    width: 1.0,
                    radius: 10.0.into(),
                },
                icon: pal.sub,
                placeholder: pal.dim,
                value: pal.text,
                selection: pal.accent.scale_alpha(0.5),
            }
        })
        .into()
}

pub fn pick<'a>(
    pal: Pal,
    options: Vec<String>,
    selected: Option<String>,
    on: impl Fn(String) -> Msg + 'a,
) -> El<'a> {
    pick_list(options, selected, on)
        .text_size(12)
        .padding([8, 10])
        .width(Length::Fixed(190.0))
        .style(move |_theme, _status| pick_list::Style {
            text_color: pal.text,
            placeholder_color: pal.dim,
            handle_color: pal.sub,
            background: pal.panel_hi.into(),
            border: Border { color: pal.border, width: 1.0, radius: 9.0.into() },
        })
        .into()
}

/// 状态小标签
pub fn badge<'a>(pal: Pal, txt: impl Into<String>, color: Color) -> El<'a> {
    container(text(txt.into()).size(10.5).color(color).font(fnt(iced::font::Weight::Semibold)))
        .padding([4, 11])
        .style(move |_| container::Style {
            background: Some(mix(pal.panel, color, 0.15).into()),
            border: Border { color: mix(pal.border, color, 0.45), width: 1.0, radius: 999.0.into() },
            ..Default::default()
        })
        .into()
}

/// 温度显示：无效读数（传感器未就绪/负数）显示 --，避免出现 -1°C
pub fn temp_s(v: impl Into<f64>) -> String {
    let v = v.into();
    if v.is_finite() && v > 0.0 && v < 150.0 {
        format!("{v:.0}")
    } else {
        "--".to_string()
    }
}

/// 转速显示：负数读数显示 --
pub fn rpm_s(v: impl Into<f64>) -> String {
    let v = v.into();
    if v.is_finite() && v >= 0.0 && v < 30000.0 {
        format!("{v:.0}")
    } else {
        "--".to_string()
    }
}

/// 百分比显示：越界/负数显示 --
pub fn pct_s(v: impl Into<f64>) -> String {
    let v = v.into();
    if v.is_finite() && (0.0..=100.0).contains(&v) {
        format!("{v:.0}")
    } else {
        "--".to_string()
    }
}

/// 圆形状态点
pub fn dot<'a>(color: Color, size: f32) -> El<'a> {
    container(Space::new().width(Length::Fixed(size)).height(Length::Fixed(size))).style(move |_| container::Style {
        background: Some(color.into()),
        border: Border { color: Color::TRANSPARENT, width: 0.0, radius: (size / 2.0).into() },
        shadow: Shadow {
            color: mix(Color::TRANSPARENT, color, 0.6),
            offset: Vector::new(0.0, 0.0),
            blur_radius: size * 1.2,
        },
        ..Default::default()
    }).into()
}

pub fn gap<'a>(h: f32) -> El<'a> {
    Space::new().height(Length::Fixed(h)).into()
}

pub fn hgap<'a>(w: f32) -> El<'a> {
    Space::new().width(Length::Fixed(w)).into()
}

/// 下拉选项（显示 label，回调 value）
#[derive(Clone, PartialEq, Eq)]
pub struct Opt {
    pub value: String,
    pub label: String,
}

impl std::fmt::Display for Opt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

pub fn pick_v<'a>(
    pal: Pal,
    options: Vec<Opt>,
    selected: Option<String>,
    on: impl Fn(String) -> Msg + 'a,
) -> El<'a> {
    let sel = selected.and_then(|v| options.iter().find(|o| o.value == v).cloned());
    pick_list(options, sel, move |o: Opt| on(o.value))
        .text_size(12)
        .padding([8, 10])
        // 170：保证 1120 最小窗宽、236 侧栏、卡片 padding 22 下「两个下拉 + 10px 间隔」= 350px 不超出卡片内宽(~360)
        .width(Length::Fixed(170.0))
        .style(move |_theme, _status| pick_list::Style {
            text_color: pal.text,
            placeholder_color: pal.dim,
            handle_color: pal.sub,
            background: pal.panel_hi.into(),
            border: Border { color: pal.border, width: 1.0, radius: 9.0.into() },
        })
        .into()
}

/// Unix 毫秒 → "YYYY-MM-DD HH:MM:SS"（UTC+8，用于本机日志/历史展示）
pub fn fmt_time_ms(ms: i64) -> String {
    if ms <= 0 {
        return "--".into();
    }
    let secs = ms / 1000 + 8 * 3600;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let (y, mo, d) = civil_from_days(days);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{m:02}:{s:02}")
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn fmt_dur_ms(ms: i64) -> String {
    let sec = (ms.max(0)) / 1000;
    if sec < 60 {
        format!("{sec} 秒")
    } else if sec < 3600 {
        format!("{} 分 {} 秒", sec / 60, sec % 60)
    } else {
        format!("{} 小时 {} 分", sec / 3600, (sec % 3600) / 60)
    }
}

/// 供页面使用：标准滚动容器
pub fn scroll_page<'a>(pal: Pal, items: Vec<El<'a>>, spacing: f32) -> El<'a> {
    // with_children 按 items.len() 预分配，避免逐个 push 触发扩容
    let c: iced::widget::Column<'a, Msg> = iced::widget::Column::with_children(items).padding([26, 30]).spacing(spacing + 4.0);
    scrollable(c).height(Length::Fill).style(scroll_style(pal)).into()
}
