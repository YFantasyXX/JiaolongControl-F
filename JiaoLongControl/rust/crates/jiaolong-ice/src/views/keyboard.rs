//! 键盘页（按原版布局还原）：左侧预览键盘 + 快捷预设 + 渐变开关 + RGB 通道/亮度滑条 + 操作栏；右侧当前配色色板与使用说明。

use iced::widget::{Space, button, column, container, row, slider, text};
use iced::{Alignment, Border, Color, Length, Shadow, Vector};

use crate::app::{App, Msg};
use crate::ui::*;
use crate::views::{cols2, scroll_col};

const PRESETS: &[(&str, i32, i32, i32)] = &[
    ("炫彩紫", 138, 43, 226),
    ("冰晶蓝", 0, 240, 255),
    ("极光绿", 0, 255, 102),
    ("烈焰红", 255, 51, 102),
    ("暖阳黄", 255, 204, 0),
    ("纯净白", 255, 255, 255),
];

const C_RED: Color = Color::from_rgb8(0xEF, 0x44, 0x44);
const C_GREEN: Color = Color::from_rgb8(0x22, 0xC5, 0x5E);
const C_BLUE: Color = Color::from_rgb8(0x3B, 0x82, 0xF6);

fn rgb_color(r: i32, g: i32, b: i32) -> Color {
    Color::from_rgb8(r.clamp(0, 255) as u8, g.clamp(0, 255) as u8, b.clamp(0, 255) as u8)
}

fn hex_of(r: i32, g: i32, b: i32) -> String {
    format!("#{:02X}{:02X}{:02X}", r.clamp(0, 255), g.clamp(0, 255), b.clamp(0, 255))
}

/// 圆形色块（快捷预设 / 拾色器图标）
fn color_dot<'a>(col: Color, size: f32) -> El<'a> {
    container(Space::new().width(Length::Fixed(size)).height(Length::Fixed(size)))
        .style(move |_| container::Style {
            background: Some(col.into()),
            border: Border { color: Color::from_rgba(1.0, 1.0, 1.0, 0.22), width: 1.0, radius: (size / 2.0).into() },
            shadow: Shadow { color: col.scale_alpha(0.55), offset: Vector::new(0.0, 2.0), blur_radius: 8.0 },
            ..Default::default()
        })
        .into()
}

fn preview_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let (r, gg, b) = app.kb_color;
    let col = rgb_color(r, gg, b);
    let ratio = app.kb_bright.clamp(0, 3) as f32 / 3.0;
    let key_base = Color::from_rgb8(0x1a, 0x1b, 0x2b);
    let key_bg = if ratio <= 0.0 { key_base } else { mix(key_base, col, 0.10 + 0.40 * ratio) };
    let key_edge = if ratio <= 0.0 { Color::from_rgba(1.0, 1.0, 1.0, 0.06) } else { mix(Color::from_rgba(1.0, 1.0, 1.0, 0.06), col, 0.35 * ratio) };
    let dot_col = if ratio <= 0.0 { Color::from_rgba(1.0, 1.0, 1.0, 0.10) } else { mix(col, Color::WHITE, 0.28) };
    let panel_bg = Color::from_rgb8(0x0d, 0x0f, 0x1b);

    let header = row![
        section_title(pal, "灯效实时预览", pal.accent2),
        Space::new().width(Length::Fill),
        text("颜色拾取器").size(11).color(pal.dim),
        Space::new().width(6.0),
        color_dot(col, 20.0),
    ]
    .align_y(Alignment::Center);

    let mut keys: Vec<El<'a>> = Vec::new();
    for _row in 0..4 {
        let mut rr = row![].spacing(5);
        for _c in 0..13 {
            let cell: El<'a> = container(
                container(Space::new().width(Length::Fixed(5.0)).height(Length::Fixed(5.0)))
                    .style(move |_| container::Style {
                        background: Some(dot_col.into()),
                        border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 3.0.into() },
                        ..Default::default()
                    }),
            )
            .width(Length::FillPortion(1))
            .height(Length::Fixed(26.0))
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .style(move |_| container::Style {
                background: Some(key_bg.into()),
                border: Border { color: key_edge, width: 1.0, radius: 5.0.into() },
                ..Default::default()
            })
            .into();
            rr = rr.push(cell);
        }
        keys.push(rr.into());
    }

    let board = container(column(keys).spacing(5))
        .padding(14)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(panel_bg.into()),
            border: Border { color: Color::from_rgba(1.0, 1.0, 1.0, 0.08), width: 1.0, radius: 13.0.into() },
            shadow: Shadow {
                color: if ratio > 0.0 { col.scale_alpha(0.20 * ratio) } else { Color::TRANSPARENT },
                offset: Vector::new(0.0, 6.0),
                blur_radius: 26.0,
            },
            ..Default::default()
        });

    let mut items: Vec<El<'a>> = vec![header.into(), board.into()];
    if app.kb_gradient {
        items.push(
            row![
                color_dot(pal.ok, 7.0),
                Space::new().width(6.0),
                text("键盘渐变灯正在运行：颜色以启动时当前颜色为锚点循环变化。").size(11).color(pal.ok),
            ]
            .align_y(Alignment::Center)
            .into(),
        );
    }
    card(pal, column(items).spacing(12).width(Length::Fill))
}

fn preset_card<'a>(pal: Pal, name: &'a str, r: i32, g: i32, b: i32, active: bool) -> El<'a> {
    let col = rgb_color(r, g, b);
    let msg = Msg::KbPreset(r, g, b);
    let content = column![color_dot(col, 30.0), text(name.to_string()).size(12).color(if active { pal.text } else { pal.sub })]
        .align_x(Alignment::Center)
        .spacing(7);
    let btn = button(content)
        .on_press(msg)
        .padding([12, 6])
        .width(Length::Fill)
        .style(move |_theme, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let bg = if active {
                mix(pal.panel_hi, col, 0.14)
            } else if hovered {
                mix(pal.panel_hi, pal.text, 0.05)
            } else {
                pal.panel_hi
            };
            let border = if active {
                mix(pal.border, col, 0.75)
            } else if hovered {
                pal.border_hi
            } else {
                pal.border
            };
            button::Style {
                background: Some(bg.into()),
                text_color: pal.text,
                border: Border { color: border, width: 1.0, radius: 12.0.into() },
                ..Default::default()
            }
        });
    container(btn).width(Length::FillPortion(1)).into()
}

fn presets_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let (r, g, b) = app.kb_color;
    let mut items: Vec<El<'a>> = vec![section_title(pal, "快捷配色预设", pal.accent)];
    let mut row_el = row![].spacing(8);
    for (name, pr, pg, pb) in PRESETS {
        let active = (r, g, b) == (*pr, *pg, *pb);
        row_el = row_el.push(preset_card(pal, name, *pr, *pg, *pb, active));
    }
    items.push(row_el.into());
    card(pal, column(items).spacing(10).width(Length::Fill))
}

fn gradient_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let on = app.kb_gradient;
    let col = if on { pal.ok } else { pal.dim };
    let status = row![
        color_dot(col, 7.0),
        Space::new().width(6.0),
        text(if on { "渐变色环循环中" } else { "未运行" }).size(11).color(col),
    ]
    .align_y(Alignment::Center);
    let left = column![
        section_title(pal, "键盘渐变效果", pal.accent),
        desc(pal, "开启后以键盘当前颜色为锚点做 360° 色相循环渐变；停止时自动恢复启动前的颜色与模式。"),
        status,
    ]
    .spacing(5);
    let body = row![
        left,
        Space::new().width(12),
        toggle(pal, on, "", Msg::KbGradient(!on)),
    ]
    .align_y(Alignment::Center);
    card(pal, body)
}

fn channel_slider<'a>(pal: Pal, label: &'a str, value: i32, color: Color, ch: usize) -> El<'a> {
    column![
        row![
            text(format!("{label}")).size(12).color(color),
            Space::new().width(Length::Fill),
            text(format!("{value}")).size(12).color(color),
        ]
        .align_y(Alignment::Center),
        slider(0..=255, value.clamp(0, 255), move |v| Msg::KbChannel(ch, v))
            .step(1)
            .style(slider_color(pal, color))
            .width(Length::Fill),
    ]
    .spacing(4)
    .into()
}

fn channels_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let (r, g, b) = app.kb_color;
    let c_red = if app.dark { C_RED } else { Color::from_rgb8(0xDC, 0x26, 0x26) };
    let c_green = if app.dark { C_GREEN } else { Color::from_rgb8(0x16, 0xA3, 0x4A) };
    let c_blue = if app.dark { C_BLUE } else { Color::from_rgb8(0x25, 0x63, 0xEB) };
    card(
        pal,
        column![
            section_title(pal, "RGB 通道与亮度", pal.accent),
            channel_slider(pal, "红色通道 (R)", r, c_red, 0),
            gap(6.0),
            channel_slider(pal, "绿色通道 (G)", g, c_green, 1),
            gap(8.0),
            channel_slider(pal, "蓝色通道 (B)", b, c_blue, 2),
            gap(10.0),
            row![
                text("背光亮度等级").size(12).color(pal.sub),
                Space::new().width(Length::Fill),
                text(format!("Level {}", app.kb_bright.clamp(0, 3))).size(12).color(pal.accent),
            ]
            .align_y(Alignment::Center),
            slider(0..=3, app.kb_bright.clamp(0, 3), |v| Msg::KbBright(v))
                .step(1)
                .style(slider_color(pal, pal.accent))
                .width(Length::Fill),
            desc(pal, "亮度 0 = 关闭键盘背光；修改后点击下方「应用」写入硬件。"),
        ]
        .spacing(6)
        .width(Length::Fill),
    )
}

fn actions_row<'a>(app: &'a App, pal: Pal) -> El<'a> {
    row![
        btn(pal, "重置", Msg::KbReset),
        Space::new().width(10),
        if app.kb_loaded {
            badge(pal, "已读取当前灯效", pal.ok)
        } else {
            badge(pal, "等待读取当前灯效", pal.dim)
        },
        Space::new().width(Length::Fill),
        btn_kind(pal, "应用", Msg::KbApply, BtnKind::Accent, true),
    ]
    .align_y(Alignment::Center)
    .into()
}

fn swatch_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let (r, g, b) = app.kb_color;
    let col = rgb_color(r, g, b);
    let lum = 0.299 * r.clamp(0, 255) as f32 + 0.587 * g.clamp(0, 255) as f32 + 0.114 * b.clamp(0, 255) as f32;
    let tc = if lum > 150.0 { Color::from_rgb8(0x0b, 0x0d, 0x18) } else { Color::WHITE };
    let swatch = container(
        row![
            text(hex_of(r, g, b)).size(12).color(tc),
            Space::new().width(Length::Fill),
            text(format!("RGB({r}, {g}, {b})")).size(12).color(tc),
        ]
        .align_y(Alignment::Center),
    )
    .padding(iced::Padding { top: 0.0, right: 12.0, bottom: 10.0, left: 12.0 })
    .width(Length::Fill)
    .height(Length::Fixed(96.0))
    .align_y(Alignment::End)
    .style(move |_| container::Style {
        background: Some(col.into()),
        border: Border { color: pal.border_hi, width: 1.0, radius: 12.0.into() },
        shadow: Shadow { color: col.scale_alpha(0.30), offset: Vector::new(0.0, 4.0), blur_radius: 18.0 },
        ..Default::default()
    });
    card(
        pal,
        column![
            section_title(pal, "当前配色方案", pal.accent2),
            swatch,
            kv(pal, "当前亮度级别", format!("档位 {}", app.kb_bright.clamp(0, 3))),
            kv(pal, "渐变状态", if app.kb_gradient { "运行中" } else { "未运行" }),
        ]
        .spacing(10)
        .width(Length::Fill),
    )
}

fn tips_card<'a>(pal: Pal) -> El<'a> {
    card(
        pal,
        column![
            section_title(pal, "使用说明", pal.accent),
            desc(pal, "通过 R / G / B 三通道滑块或快捷预设设置背光颜色。"),
            desc(pal, "背光亮度设置为 0 时将关闭键盘灯光。"),
            desc(pal, "点击「应用」即可生效并保存硬件状态。"),
            desc(pal, "开机自动应用渐变：可在【系统设置 → 自启动与自动应用】里开启「自启动键盘渐变」。"),
        ]
        .spacing(7)
        .width(Length::Fill),
    )
}

pub fn view<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let top = row![
        preview_card(app, pal),
        Space::new().width(Length::Fixed(14.0)),
        container(swatch_card(app, pal)).width(Length::Fixed(320.0)),
    ]
    .align_y(Alignment::Start);
    let items: Vec<El<'a>> = vec![
        page_title(pal, "键盘 RGB 灯效", "自定义 RGB 背光颜色与灯光亮度，支持渐变循环。"),
        top.into(),
        presets_card(app, pal),
        cols2(
            vec![channels_card(app, pal), actions_row(app, pal)],
            vec![gradient_card(app, pal), tips_card(pal)],
        ),
    ];
    scroll_col(pal, items, 14.0)
}
