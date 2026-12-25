//! 实时运行趋势：温度 / 风扇转速 / 功耗 多序列时间图（左右双轴 + 悬停读数 + 时间窗切换 + CSV 导出）。

use iced::widget::{Space, column, container, row, text};
use iced::{Alignment, Length};

use crate::app::{App, Msg};
use crate::chart::{TrendChart, TrendSeries, trend};
use crate::ui::*;

const C_CPU_TEMP: iced::Color = iced::Color::from_rgb8(0x3B, 0x82, 0xF6);
const C_GPU_TEMP: iced::Color = iced::Color::from_rgb8(0xF5, 0x9E, 0x0B);
const C_CPU_FAN: iced::Color = iced::Color::from_rgb8(0x10, 0xB9, 0x81);
const C_GPU_FAN: iced::Color = iced::Color::from_rgb8(0x8B, 0x5C, 0xF6);
const C_CPU_PWR: iced::Color = iced::Color::from_rgb8(0xF4, 0x3F, 0x5E);
const C_GPU_PWR: iced::Color = iced::Color::from_rgb8(0x22, 0xD3, 0xEE);

const WINDOWS: &[usize] = &[1, 3, 5, 10, 15, 30];
const PLOT_H: f32 = 200.0;

fn start_index(app: &App) -> usize {
    let n = app.trend.len();
    let w = app.trend_win * 60;
    n.saturating_sub(w)
}

fn rpm_max_of(app: &App, start: usize) -> f32 {
    let mut peak = 0.0_f32;
    if app.trend_show[1] {
        peak = peak
            .max(app.trend.cpu_fan[start..].iter().copied().fold(0.0, f32::max))
            .max(app.trend.gpu_fan[start..].iter().copied().fold(0.0, f32::max));
    }
    let m = (peak * 1.15 / 1000.0).ceil() * 1000.0;
    m.max(4000.0)
}

pub fn trend_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let start = start_index(app);
    let n = app.trend.len() - start;
    let window_points = app.trend_win * 60;
    let rpm_max = rpm_max_of(app, start);

    // 序列数据是 Arc 共享缓冲：这里只 clone Arc（O(1)），窗口切片由 TrendChart 按 start 零拷贝完成，
    // 不再每帧把 6 条序列各复制一遍（原先 hover 每次鼠标移动都要复制 6 × ≤1800 个 f32）
    let mut series: Vec<TrendSeries> = Vec::new();
    if app.trend_show[0] {
        series.push(TrendSeries { color: C_CPU_TEMP, axis: 0, data: app.trend.cpu_temp.clone() });
        series.push(TrendSeries { color: C_GPU_TEMP, axis: 0, data: app.trend.gpu_temp.clone() });
    }
    if app.trend_show[1] {
        series.push(TrendSeries { color: C_CPU_FAN, axis: 1, data: app.trend.cpu_fan.clone() });
        series.push(TrendSeries { color: C_GPU_FAN, axis: 1, data: app.trend.gpu_fan.clone() });
    }
    if app.trend_show[2] {
        series.push(TrendSeries { color: C_CPU_PWR, axis: 2, data: app.trend.cpu_power.clone() });
        series.push(TrendSeries { color: C_GPU_PWR, axis: 2, data: app.trend.gpu_power.clone() });
    }
    let hover = app.trend_hover.filter(|&h| h < n);
    let guide = if app.dark {
        iced::Color::from_rgba(1.0, 1.0, 1.0, 0.28)
    } else {
        iced::Color::from_rgba(0.1, 0.1, 0.15, 0.28)
    };
    let chart = TrendChart {
        series,
        start,
        window_points,
        hover,
        grid: pal.grid,
        guide,
        rpm_max,
    };

    // 头部：标题 + 时间窗 + 导出
    let mut win_row = row![].spacing(6).align_y(Alignment::Center);
    for &w in WINDOWS {
        win_row = win_row.push(pill_fixed(pal, format!("{w} 分"), app.trend_win == w, Msg::TrendWin(w)));
    }
    let header = row![
        section_title(pal, "实时运行趋势", pal.ok),
        Space::new().width(12),
        win_row,
        Space::new().width(Length::Fill),
        btn(pal, "导出 CSV", Msg::TrendExport),
    ]
    .align_y(Alignment::Center);

    // 图例开关 + 当前/悬停读数
    let legend = row![
        pill_fixed(pal, "温度", app.trend_show[0], Msg::TrendToggle(0)),
        Space::new().width(6),
        pill_fixed(pal, "风扇转速", app.trend_show[1], Msg::TrendToggle(1)),
        Space::new().width(6),
        pill_fixed(pal, "功耗", app.trend_show[2], Msg::TrendToggle(2)),
    ]
    .align_y(Alignment::Center);

    let idx = hover.unwrap_or_else(|| n.saturating_sub(1));
    let has_sample = n > 0 && idx < n;
    let stamp = if has_sample {
        app.trend.stamps.get(start + idx).cloned().unwrap_or_default()
    } else {
        String::new()
    };
    let val = |v: &Vec<f32>, fmt: &dyn Fn(f32) -> String| -> String {
        if has_sample { fmt(v[start + idx]) } else { "—".to_string() }
    };
    let mut readout = row![].spacing(12).align_y(Alignment::Center);
    if !stamp.is_empty() {
        readout = readout.push(text(format!("{}{}", if hover.is_some() { "" } else { "当前 " }, stamp)).size(11).color(pal.dim));
    }
    let chip = |c: iced::Color, s: String| -> El<'a> {
        row![
            container(Space::new().width(Length::Fixed(8.0)).height(Length::Fixed(8.0))).style(move |_| container::Style {
                background: Some(c.into()),
                border: iced::Border { color: c, width: 0.0, radius: 4.0.into() },
                ..Default::default()
            }),
            Space::new().width(5),
            text(s).size(11).color(pal.text),
        ]
        .align_y(Alignment::Center)
        .into()
    };
    if app.trend_show[0] {
        readout = readout.push(chip(C_CPU_TEMP, format!("CPU {}", val(&app.trend.cpu_temp, &|v| if v > 0.0 && v < 150.0 { format!("{v:.0}°C") } else { "--".into() }))));
        readout = readout.push(chip(C_GPU_TEMP, format!("GPU {}", val(&app.trend.gpu_temp, &|v| if v > 0.0 && v < 150.0 { format!("{v:.0}°C") } else { "--".into() }))));
    }
    if app.trend_show[1] {
        readout = readout.push(chip(C_CPU_FAN, format!("CPU 风扇 {}", val(&app.trend.cpu_fan, &|v| if v >= 0.0 { format!("{v:.0} RPM") } else { "--".into() }))));
        readout = readout.push(chip(C_GPU_FAN, format!("GPU 风扇 {}", val(&app.trend.gpu_fan, &|v| if v >= 0.0 { format!("{v:.0} RPM") } else { "--".into() }))));
    }
    if app.trend_show[2] {
        readout = readout.push(chip(C_CPU_PWR, format!("CPU 功耗 {}", val(&app.trend.cpu_power, &|v| format!("{v:.1} W")))));
        readout = readout.push(chip(C_GPU_PWR, format!("GPU 功耗 {}", val(&app.trend.gpu_power, &|v| format!("{v:.1} W")))));
    }

    // 轴标签
    let axis_label = |s: String| -> El<'a> {
        container(text(s).size(10).color(pal.dim)).height(Length::Fixed(14.0)).width(Length::Fill).align_y(Alignment::Center).into()
    };
    let mut left = column![].width(Length::Fixed(34.0)).spacing(33.0);
    for t in ["90°C", "75°C", "60°C", "45°C", "30°C"] {
        left = left.push(axis_label(t.to_string()));
    }
    let mut right = column![].width(Length::Fixed(46.0)).spacing(33.0);
    for k in (0..=4).rev() {
        let v = (rpm_max * k as f32 / 4.0).round() as i32;
        right = right.push(axis_label(format!("{v}")));
    }
    let plot = row![
        container(left).padding(iced::Padding { top: 0.0, right: 0.0, bottom: 0.0, left: 0.0 }),
        trend(chart, PLOT_H),
        container(right).padding(iced::Padding { top: 0.0, right: 0.0, bottom: 0.0, left: 0.0 }),
    ]
    .align_y(Alignment::Start)
    .width(Length::Fill);

    // X 轴相对时间标签（与竖向网格对齐：0 / 25% / 50% / 75% / 100%）
    let w = app.trend_win;
    let lbl = |frac_num: usize| -> String {
        let total = 4;
        if frac_num == total {
            "现在".to_string()
        } else {
            let mins = (w * (total - frac_num)) as f32 / total as f32;
            if (mins - mins.round()).abs() < 0.05 {
                format!("-{} 分", mins.round() as i32)
            } else {
                format!("-{mins:.1} 分")
            }
        }
    };
    let xaxis = row![
        Space::new().width(Length::Fixed(34.0)),
        text(lbl(0)).size(10).color(pal.dim),
        Space::new().width(Length::Fill),
        text(lbl(1)).size(10).color(pal.dim),
        Space::new().width(Length::Fill),
        text(lbl(2)).size(10).color(pal.dim),
        Space::new().width(Length::Fill),
        text(lbl(3)).size(10).color(pal.dim),
        Space::new().width(Length::Fill),
        text(lbl(4)).size(10).color(pal.dim),
        Space::new().width(Length::Fixed(46.0)),
    ]
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let mut items: Vec<El<'a>> = vec![header.into(), legend.into(), readout.into()];
    if n >= 1 {
        items.push(plot.into());
        items.push(xaxis.into());
    } else {
        items.push(desc(pal, "正在采样趋势数据…").into());
    }
    items.push(desc(pal, "左轴：温度 30~90°C；右轴：风扇转速 RPM（功耗按自身量程等比映射，悬停可看精确值）。悬停图表可查看任意时刻读数。").into());
    card(pal, column(items).spacing(8).width(Length::Fill))
}
