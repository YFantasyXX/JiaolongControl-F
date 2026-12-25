//! 风扇页：手动目标转速、固定转速预设、解除锁定、实时转速监控。

use iced::widget::{Space, column, row, text};
use iced::{Alignment, Length};

use crate::app::{Act, App, Msg};
use crate::chart::{Sparkline, curve};
use crate::jcfg as J;
use crate::ui::*;
use crate::views::{scroll_col, two};

const PRESETS: &[i32] = &[1500, 2000, 2500, 3000, 3500, 4000, 4800, 5800];

fn manual_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let cur = J::iv(&app.cfg, "Fan.ManualFanSpeed");
    card(
        pal,
        column![
            row![
                section_title(pal, "手动控制 · 目标转速设定", pal.accent2),
                Space::new().width(Length::Fill),
                badge(
                    pal,
                    if app.fan_locked {
                        format!("已锁定 {} RPM", app.fan_rpm)
                    } else if app.auto_fan {
                        "曲线接管中".to_string()
                    } else {
                        "EC 自动".to_string()
                    },
                    if app.fan_locked { pal.warn } else if app.auto_fan { pal.accent } else { pal.ok },
                ),
            ]
            .align_y(Alignment::Center),
            row![
                text(format!("{:>5}", app.fan_rpm)).size(34).color(pal.text),
                text(" RPM").size(12).color(pal.dim),
                Space::new().width(Length::Fill),
                desc(pal, format!("配置保存值：{cur} RPM")),
            ]
            .align_y(Alignment::End),
            slider_row(pal, "目标转速", 0, 8000, app.fan_rpm, 100, "RPM", Msg::FanRpm),
            row![
                btn_kind(pal, "应用设定", Msg::FanApply, BtnKind::Accent, true),
                Space::new().width(8),
                btn(pal, "移除限制（交还 EC）", Msg::FanRemove),
            ]
            .align_y(Alignment::Center),
            desc(pal, "步进 100 RPM = EC 字节 1（0~255 × 100 RPM）"),
        ]
        .spacing(10)
        .width(Length::Fill),
    )
}

fn presets_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let mut items: Vec<El<'a>> = vec![
        section_title(pal, "固定转速（一键锁定）", pal.accent),
        desc(pal, "点一下即锁定到该转速并关闭曲线温控；想回到自动控制点「解除锁定」。"),
    ];
    for chunk in PRESETS.chunks(4) {
        let mut r = row![].spacing(8);
        for &rpm in chunk {
            let active = app.fan_locked && app.fan_rpm == rpm;
            r = r.push(pill_fixed(pal, format!("{rpm}"), active, Msg::FanApplyPreset(rpm)));
        }
        items.push(r.into());
    }
    items.push(
        row![
            text(if app.fan_locked {
                format!("当前已锁定：{} RPM", app.fan_rpm)
            } else if app.auto_fan {
                "当前由曲线接管（自动风扇控制系统运行中）".to_string()
            } else {
                "当前未锁定 · 由 EC 自动控制".to_string()
            })
            .size(11)
            .color(pal.sub),
            Space::new().width(Length::Fill),
            btn(pal, "解除锁定", Msg::FanRemove),
        ]
        .align_y(Alignment::Center)
        .into(),
    );
    card(pal, column(items).spacing(9).width(Length::Fill))
}

fn live_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let s = &app.snap;
    card(
        pal,
        column![
            row![
                section_title(pal, "实时监控", pal.ok),
                Space::new().width(Length::Fill),
                btn(
                    pal,
                    if app.auto_fan { "停止曲线控制" } else { "启动曲线控制" },
                    Msg::Act(Act::FanAuto(!app.auto_fan)),
                ),
            ]
            .align_y(Alignment::Center),
            row![
                metric(pal, "CPU 风扇", rpm_s(s.cpu_fan), "RPM"),
                Space::new().width(Length::Fill),
                metric(pal, "GPU 风扇", rpm_s(s.gpu_fan), "RPM"),
                Space::new().width(Length::Fill),
                metric(pal, "GPU 占空比", format!("{}", s.gpu_fan_pct), "%"),
                Space::new().width(Length::Fill),
                metric(pal, "CPU 温度", temp_s(s.cpu_temp), "°C"),
            ],
            curve(
                Sparkline::new(
                    app.hist.cpu_fan.slice().iter().copied(),
                    0.0,
                    6500.0,
                    pal.ok,
                    pal.ok.scale_alpha(0.16),
                    pal.grid,
                )
                .axes("RPM", pal.dim),
                86.0
            ),
            curve(
                Sparkline::new(
                    app.hist.gpu_fan.slice().iter().copied(),
                    0.0,
                    6500.0,
                    pal.accent,
                    pal.accent.scale_alpha(0.16),
                    pal.grid,
                )
                .axes("RPM", pal.dim),
                86.0
            ),
            desc(pal, "上：CPU 风扇 RPM　下：GPU 风扇 RPM（最近 120 秒）"),
        ]
        .spacing(9)
        .width(Length::Fill),
    )
}

pub fn view<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let items: Vec<El<'a>> = vec![
        page_title(pal, "风扇控制", "手动调节风扇转速或恢复自动控制"),
        two(manual_card(app, pal), presets_card(app, pal)),
        crate::views::trend::trend_card(app, pal),
        live_card(app, pal),
    ];
    scroll_col(pal, items, 14.0)
}
