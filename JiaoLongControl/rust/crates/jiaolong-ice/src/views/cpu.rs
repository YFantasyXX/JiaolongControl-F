//! 中央处理器页：配置文件管理、功耗/温度墙/最大频率/睿频/核心电压偏移，一键应用。

use iced::widget::{Space, column, row, text};
use iced::{Alignment, Length};
use serde_json::{json, Value};

use crate::app::{App, CpuDraft, Modal, Msg, TextPurpose};
use crate::chart::{Sparkline, curve};
use crate::jcfg as J;
use crate::ui::*;
use crate::views::{cols2, scroll_col};

fn profiles_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let profiles = J::arr(&app.cfg, "Cpu.Profiles");
    let selected = app.cpu_draft.id.clone();
    let selected_idx = profiles
        .iter()
        .position(|p| p.get("Id").and_then(Value::as_str) == Some(selected.as_str()))
        .unwrap_or(0);
    let sel = profiles.get(selected_idx);
    let builtin = sel
        .map(|p| matches!(J::s(p, "Id").as_str(), "default" | "performance" | "saving"))
        .unwrap_or(false);

    let mut head = row![
        section_title(pal, "CPU 配置文件", pal.accent2),
        Space::new().width(Length::Fill),
    ]
    .align_y(Alignment::Center);
    if sel.is_some() {
        head = head.push(btn(pal, "改名", Msg::ModalOpen(Modal::Text(TextPurpose::CpuRename(selected_idx)))));
        head = head.push(Space::new().width(8));
        if !builtin {
            head = head.push(btn_danger(pal, "删除", Msg::CpuProfileDel(selected_idx)));
            head = head.push(Space::new().width(8));
        }
    }
    head = head.push(btn(pal, "+ 新建配置", Msg::ModalOpen(Modal::Text(TextPurpose::CpuNew))));
    let mut items: Vec<El<'a>> = vec![head.into()];

    let mut pills = row![].spacing(8).align_y(Alignment::Center);
    for p in profiles {
        let id = J::s(p, "Id");
        let name = J::s(p, "Name");
        let on = id == selected;
        pills = pills.push(pill_fixed(pal, format!("{name}  ·  {}W/{}W", J::iv(p, "CpuLongPower"), J::iv(p, "CpuShortPower")), on, Msg::CpuSelect(id)));
    }
    items.push(pills.into());

    if let Some(p) = sel {
        let name = J::s(p, "Name");
        items.push(
            text(format!(
                "当前：{name}   ·   {} W / {} W · 温度墙 {} °C · 最大睿频 {} MHz · 睿频{}",
                J::iv(p, "CpuLongPower"),
                J::iv(p, "CpuShortPower"),
                J::iv(p, "CpuTempWall"),
                J::iv(p, "CpuMaxFrequency"),
                if J::b(p, "CpuTurbo") { "开" } else { "关" },
            ))
            .size(11)
            .color(pal.sub)
            .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
            .into(),
        );
    }
    items.push(desc(pal, "内置档位（default / performance / saving）不可删除，可改名；新建配置会复制当前选中档位的参数。").into());
    card(pal, column(items).spacing(10).width(Length::Fill))
}

fn tuning_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let d: CpuDraft = app.cpu_draft.clone();
    let per_core = J::b(&app.cfg, "App.CpuCurveOptimizerPerCore");
    let mut col: Vec<El<'a>> = vec![section_title(pal, "功耗与温度调节", pal.accent)];
    col.push(slider_row(pal, "长期功耗 PL1", 30, 255, d.pl1, 1, "W", |v| Msg::CpuField(0, v)).into());
    col.push(slider_row(pal, "短期功耗 PL2", 30, 255, d.pl2, 1, "W", |v| Msg::CpuField(1, v)).into());
    col.push(slider_row(pal, "温度墙", 60, 105, d.tw, 1, "°C", |v| Msg::CpuField(2, v)).into());
    col.push(slider_row(pal, "最大睿频", 1000, 5400, d.maxfreq, 100, "MHz", |v| Msg::CpuField(3, v)).into());
    col.push(toggle(pal, d.turbo, "启用睿频", Msg::CpuTurbo(!d.turbo)).into());
    if per_core {
        col.push(desc(pal, "已启用分核心降压：应用设置时将逐核心写入【Ryzen SMU】页面的分核 Curve Optimizer 数值（全核偏移栏替换为提示）。").into());
    } else {
        col.push(slider_row(pal, "核心电压偏移 (CO)", -50, 50, J::iv(&app.cfg, "Smu.CurveOptimizerAll"), 1, "", |v| Msg::Cfg("Smu.CurveOptimizerAll".to_string(), json!(v))).into());
        col.push(desc(pal, "Curve Optimizer：负值降压降温，正值加压超频，范围 -50 ~ 50。").into());
    }
    col.push(gap(4.0));
    col.push(row![
        btn(pal, "重置", Msg::ApplyCpu(true)),
        Space::new().width(8),
        btn(pal, "取消", Msg::CpuReload),
        Space::new().width(Length::Fill),
        btn_kind(pal, "应用", Msg::ApplyCpu(false), BtnKind::Accent, true),
    ]
    .align_y(Alignment::Center)
    .into());
    card(pal, column(col).spacing(9).width(Length::Fill))
}

fn info_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let s = &app.snap;
    let info = &app.cpu_info;
    let name = {
        let n = info.get("Name").and_then(Value::as_str).unwrap_or("");
        if n.is_empty() { s.cpu_name.clone() } else { n.to_string() }
    };
    card(
        pal,
        column![
            section_title(pal, "处理器信息", pal.accent2),
            kv(pal, "型号", name),
            kv(pal, "核心 / 线程", format!("{} / {}", s.cpu_cores, s.cpu_threads)),
            kv(pal, "当前档位", if s.cpu_profile.is_empty() { "—".to_string() } else { s.cpu_profile.clone() }),
            kv(pal, "当前频率", format!("{:.0} MHz", s.cpu_freq)),
            kv(pal, "使用率", format!("{:.0} %", s.cpu_usage)),
            kv(pal, "封装功耗", format!("{:.1} W", s.cpu_power)),
            kv(pal, "电压", format!("{:.3} V", s.cpu_volt)),
            kv(pal, "温度", format!("{} °C", temp_s(s.cpu_temp))),
            kv(pal, "温度墙", format!("{} °C", s.cpu_temp_wall)),
            kv(pal, "最大频率", format!("{} MHz", s.max_freq_mhz)),
            kv(pal, "睿频", if s.cpu_turbo { "已开启".to_string() } else { "已关闭".to_string() }),
        ]
        .spacing(6)
        .width(Length::Fill),
    )
}

fn history_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    card(
        pal,
        column![
            section_title(pal, "CPU 使用率与温度历史", pal.warn),
            curve(
                Sparkline::new(
                    app.hist.cpu_usage.slice().iter().copied(),
                    0.0,
                    100.0,
                    pal.accent,
                    pal.accent.scale_alpha(0.15),
                    pal.grid,
                )
                .axes("%", pal.dim),
                92.0
            ),
            curve(
                Sparkline::new(
                    app.hist.cpu_temp.slice().iter().copied(),
                    20.0,
                    105.0,
                    pal.warn,
                    pal.warn.scale_alpha(0.15),
                    pal.grid,
                )
                .axes("°C", pal.dim),
                92.0
            ),
            desc(pal, "上：使用率 %　下：封装温度 °C（最近 120 秒）"),
        ]
        .spacing(8)
        .width(Length::Fill),
    )
}

fn topology_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    use iced::widget::container;
    let topo = &app.topology;
    let source = topo.get("Source").and_then(Value::as_str).unwrap_or("");
    let src_txt = match source {
        "die" => "按 Windows Die 拓扑分区",
        "l3" => "按 L3 缓存域分区",
        "rust-heuristic" => "按核心数分组（CCD0 / CCD1）",
        _ => "",
    };
    let mut groups: Vec<(String, Vec<i64>)> = Vec::new();
    if let Some(arr) = topo.get("Groups").and_then(Value::as_array) {
        for g in arr {
            let name = g.get("Name").and_then(Value::as_str).unwrap_or("CCD").to_string();
            let cores: Vec<i64> = g
                .get("Cores")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_i64).collect())
                .unwrap_or_default();
            if !cores.is_empty() {
                groups.push((name, cores));
            }
        }
    }
    if groups.is_empty() {
        let n: i64 = if app.snap.cpu_cores > 0 { app.snap.cpu_cores as i64 } else { app.phys_cores.max(0) as i64 };
        if n > 0 {
            groups.push(("核心组".to_string(), (0..n).collect()));
        }
    }

    let tile = |c: i64| -> El<'a> {
        let bg = if app.dark {
            iced::Color::from_rgba8(0x8a, 0x2b, 0xe2, 0.14)
        } else {
            iced::Color::from_rgba8(0x0d, 0x0e, 0x15, 0.05)
        };
        let border = if app.dark {
            iced::Color::from_rgba8(0x8a, 0x2b, 0xe2, 0.35)
        } else {
            iced::Color::from_rgba8(0x0d, 0x0e, 0x15, 0.12)
        };
        container(
            text(format!("C{:02}", c))
                .size(11)
                .color(if app.dark { pal.text } else { pal.sub })
                .font(fnt(iced::font::Weight::Semibold)),
        )
        .width(Length::Fixed(50.0))
        .height(Length::Fixed(32.0))
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .center_x(Length::Fixed(50.0))
        .style(move |_| container::Style {
            background: Some(bg.into()),
            border: iced::Border { color: border, width: 1.0, radius: 9.0.into() },
            ..Default::default()
        })
        .into()
    };

    let mut col: Vec<El<'a>> = vec![row![
        section_title(pal, "核心分布", pal.accent2),
        Space::new().width(Length::Fill),
        if src_txt.is_empty() { text("").size(10).color(pal.dim) } else { text(src_txt.to_string()).size(10).color(pal.dim) },
    ]
    .align_y(Alignment::Center)
    .into()];
    if groups.is_empty() {
        col.push(desc(pal, "等待拓扑数据…").into());
    }
    for (name, cores) in groups {
        col.push(
            row![
                text(name).size(11).color(pal.accent).width(Length::Fixed(52.0)),
                text(format!("{} 核", cores.len())).size(10).color(pal.dim),
            ]
            .align_y(Alignment::Center)
            .spacing(6)
            .into(),
        );
        for chunk in cores.chunks(6) {
            let mut r = row![].spacing(6).align_y(Alignment::Center);
            for &c in chunk {
                r = r.push(tile(c));
            }
            col.push(r.into());
        }
        col.push(gap(4.0));
    }
    card(pal, column(col).spacing(6).width(Length::Fill))
}

pub fn view<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let per_core = J::b(&app.cfg, "App.CpuCurveOptimizerPerCore");
    let _ = per_core;
    let items: Vec<El<'a>> = vec![
        page_title(pal, "CPU 设置", "调整 CPU 的性能参数，发挥处理器最佳性能。"),
        profiles_card(app, pal),
        cols2(
            vec![tuning_card(app, pal), history_card(app, pal)],
            vec![info_card(app, pal), topology_card(app, pal)],
        ),
    ];
    scroll_col(pal, items, 14.0)
}
