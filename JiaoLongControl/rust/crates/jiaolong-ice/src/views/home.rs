//! 主页：CPU/GPU 实时卡片、性能模式、风扇概览、场景模式、系统信息、逐核监控、存储监控、场景管理。

use iced::widget::{Space, column, container, row, text, text_input};
use iced::{Alignment, Border, Color, Length};
use serde_json::{json, Value};

use crate::app::{Act, App, Msg, TextPurpose};
use crate::chart::{Sparkline, curve};
use crate::jcfg as J;
use crate::ui::*;
use crate::views::{cols2, scroll_col, two};

fn core_card<'a>(
    _app: &'a App,
    pal: Pal,
    label: &'a str,
    chip: String,
    temp: f64,
    color: Color,
    hist: impl Iterator<Item = f32>,
    stats: Vec<El<'a>>,
) -> El<'a> {
    let valid = temp > 0.0 && temp < 150.0;
    let temp_txt = temp_s(temp);
    let mut row_stats = row![].align_y(Alignment::End);
    let n = stats.len();
    for (i, it) in stats.into_iter().enumerate() {
        row_stats = row_stats.push(it);
        if i + 1 < n {
            row_stats = row_stats.push(Space::new().width(Length::Fill));
        }
    }
    card(
        pal,
        column![
            row![
                dot(color, 8.0),
                Space::new().width(Length::Fixed(8.0)),
                text(label).size(13).color(pal.text).font(fnt(iced::font::Weight::Semibold)),
                Space::new().width(Length::Fill),
                container(text(chip).size(10).color(pal.sub))
                    .padding([3, 9])
                    .style(move |_| iced::widget::container::Style {
                        background: Some(pal.panel_hi.into()),
                        border: iced::Border { color: pal.border, width: 1.0, radius: 999.0.into() },
                        ..Default::default()
                    }),
            ]
            .align_y(Alignment::Center),
            row![
                text(temp_txt).size(42).color(if valid { pal.text } else { pal.dim }).font(fnt(iced::font::Weight::Bold)),
                text("°C".to_string()).size(13).color(pal.sub),
            ]
            .align_y(Alignment::End)
            .spacing(4),
            curve(
                Sparkline::new(hist.collect::<Vec<_>>(), 0.0, 105.0, color, color.scale_alpha(0.16), pal.grid)
                    .axes("°C", pal.dim),
                60.0
            ),
            row_stats,
        ]
        .spacing(9)
        .width(Length::Fill),
    )
}

fn cpu_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let s = &app.snap;
    core_card(
        app,
        pal,
        "处理器",
        s.cpu_name.clone(),
        s.cpu_temp,
        pal.accent,
        app.hist.cpu_temp.slice().iter().copied(),
        vec![
            metric(pal, "功耗", format!("{:.1}", s.cpu_power), "W"),
            metric(pal, "使用率", format!("{:.0}", s.cpu_usage), "%"),
            metric(pal, "频率", format!("{:.0}", s.cpu_freq), "MHz"),
            metric(pal, "电压", format!("{:.3}", s.cpu_volt), "V"),
        ],
    )
}

fn gpu_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let s = &app.snap;
    core_card(
        app,
        pal,
        "显卡",
        s.gpu_name.clone(),
        s.gpu_temp,
        pal.ok,
        app.hist.gpu_temp.slice().iter().copied(),
        vec![
            metric(pal, "功耗", format!("{:.1}", s.gpu_power), "W"),
            metric(pal, "使用率", format!("{:.0}", s.gpu_util), "%"),
            metric(pal, "显存", format!("{:.0}/{:.0}", s.gpu_mem_used, s.gpu_mem_total_mb), "MiB"),
        ],
    )
}

fn perf_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let dark = app.dark;
    let mode = |id: i32, name: &'static str, icon_idx: usize| -> El<'a> {
        icon_tile(
            pal,
            icon_idx,
            name,
            app.perf_mode == id,
            dark,
            Msg::Act(Act::Call { method: "PerformanceMode.Set", params: json!({ "mode": id }) }),
        )
    };
    card(
        pal,
        column![
            h1(pal, "性能模式"),
            gap(12.0),
            row![
                mode(1, "高性能", crate::icons::PERF_HIGH),
                hgap(10.0),
                mode(0, "平衡", crate::icons::PERF_BALANCE),
                hgap(10.0),
                mode(2, "静音", crate::icons::PERF_QUIET),
            ]
            .width(Length::Fill),
        ]
        .width(Length::Fill),
    )
}

/// 风扇卡片转速块：上方 RPM、下方紧跟该风扇占比（原厂 RPM/60 口径，EC 读数不可用时 `--`）。
fn fan_stat<'a>(pal: Pal, label: &'a str, rpm: i32, pct: i32) -> El<'a> {
    let pct_txt = pct_s(pct);
    column![
        text(label).size(11).color(pal.dim),
        row![
            text(rpm_s(rpm)).size(22).color(pal.text).font(fnt(iced::font::Weight::Semibold)),
            text("RPM").size(11).color(pal.dim),
        ]
        .align_y(Alignment::End)
        .spacing(3),
        row![
            text("占比").size(11).color(pal.dim),
            text(pct_txt).size(15).color(pal.text).font(fnt(iced::font::Weight::Semibold)),
            text("%").size(11).color(pal.dim),
        ]
        .align_y(Alignment::End)
        .spacing(4),
    ]
    .spacing(4)
    .into()
}

fn fan_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let (tag, color) = if app.fan_locked {
        ("手动锁定", pal.warn)
    } else if app.auto_fan {
        ("曲线控制", pal.accent)
    } else {
        ("EC 自动", pal.ok)
    };
    card(
        pal,
        column![
            row![
                h1(pal, "风扇"),
                Space::new().width(Length::Fill),
                badge(pal, tag, color),
            ],
            row![
                fan_stat(pal, "CPU 风扇", app.snap.cpu_fan, app.snap.cpu_fan_pct),
                Space::new().width(Length::Fill),
                fan_stat(pal, "GPU 风扇", app.snap.gpu_fan, app.snap.gpu_fan_pct),
                Space::new().width(Length::Fill),
                btn(
                    pal,
                    if app.auto_fan { "停止曲线控制" } else { "启动曲线控制" },
                    Msg::Act(Act::FanAuto(!app.auto_fan)),
                ),
            ]
            .align_y(Alignment::Center)
            .width(Length::Fill),
        ]
        .spacing(12)
        .width(Length::Fill),
    )
}

fn scene_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let active = J::s(&app.cfg, "Scenes.ActiveScene");
    let scenes = J::arr(&app.cfg, "Scenes.Scenes");
    let active_el: El<'a> = if active.is_empty() {
        text(String::new()).size(11).color(pal.dim).into()
    } else {
        text(format!("当前：{active}")).size(11).color(pal.accent2).into()
    };
    let mut items: Vec<El<'a>> = vec![row![
        h1(pal, "场景模式"),
        Space::new().width(Length::Fill),
        active_el,
    ]
    .into()];
    let mut row_items: Vec<El<'a>> = Vec::new();
    for sc in scenes {
        let name = sc.get("Name").and_then(Value::as_str).unwrap_or("").to_string();
        let on = active == name;
        row_items.push(pill_fixed(
            pal,
            name.clone(),
            on,
            Msg::SceneApply(name),
        ));
        row_items.push(Space::new().width(8).into());
    }
    if row_items.is_empty() {
        items.push(desc(pal, "还没有场景，可在下方「场景管理」中新增").into());
    } else {
        let mut r = row![].align_y(Alignment::Center);
        for it in row_items {
            r = r.push(it);
        }
        items.push(r.into());
    }
    card(pal, column(items).spacing(10).width(Length::Fill))
}

fn sys_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let o = &app.sys_overview;
    let v = |key: &str| -> String { o.get(key).and_then(Value::as_str).unwrap_or("—").to_string() };
    card(
        pal,
        column![
            h1(pal, "系统信息"),
            kv(pal, "CPU", v("CpuName")),
            kv(pal, "GPU", v("GpuName")),
            kv(pal, "内存", v("MemoryInfo")),
            kv(pal, "系统", v("OsVersion")),
            kv(pal, "运行时间", app.snap.uptime.clone()),
        ]
        .spacing(7)
        .width(Length::Fill),
    )
}

fn cores_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let cores = &app.snap.cores;
    let mut col: Vec<El<'a>> = vec![h1(pal, "逐核监控")];
    for pair in cores.chunks(2) {
        let mut r = row![].spacing(14);
        for c in pair {
            let load = c.load.clamp(0, 100) as f32;
            r = r.push(
                row![
                    text(format!("核心 {:>2}", c.index)).size(11).color(pal.dim).width(Length::Fixed(58.0)),
                    text(format!("{:>4} MHz", c.clock)).size(11).color(pal.sub).width(Length::Fixed(76.0)),
                    bar(pal, load, 90.0),
                    text(format!("{:>3}%", c.load)).size(11).color(pal.text).width(Length::Fixed(38.0)),
                ]
                .align_y(Alignment::Center),
            );
        }
        col.push(r.into());
    }
    if cores.is_empty() {
        col.push(desc(pal, "等待数据…").into());
    }
    card(pal, column(col).spacing(6).width(Length::Fill))
}

fn storage_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let s = &app.snap;
    let gib = 1024.0 * 1024.0 * 1024.0;
    let mut col: Vec<El<'a>> = vec![
        h1(pal, "内存与存储"),
        kv(
            pal,
            "内存占用",
            format!(
                "{:.0}%  ·  {:.1} / {:.1} GB",
                s.mem_pct,
                s.mem_used_bytes as f64 / gib,
                s.mem_total_bytes as f64 / gib
            ),
        ),
        bar_fill(pal, s.mem_pct as f32),
        kv(
            pal,
            "页面文件",
            format!(
                "{:.0}%  ·  {:.1} / {:.1} GB",
                s.pagefile_pct,
                s.pagefile_used as f64 / gib,
                s.pagefile_total as f64 / gib
            ),
        ),
        bar_fill(pal, s.pagefile_pct as f32),
        gap(4.0),
    ];
    for d in &s.disks {
        let name = if d.label.is_empty() { d.name.clone() } else { format!("{} ({})", d.name, d.label) };
        col.push(kv(
            pal,
            name,
            format!("{:.0}%  ·  {:.1} / {:.1} GB", d.pct, d.used_bytes as f64 / gib, d.total_bytes as f64 / gib),
        ));
        col.push(bar_fill(pal, d.pct as f32));
    }
    if !s.modules.is_empty() {
        col.push(gap(4.0));
        col.push(h1(pal, "内存条"));
        for m in &s.modules {
            col.push(desc(
                pal,
                format!(
                    "{}  ·  {:.0} GB {} @ {} MHz{}",
                    m.slot,
                    m.capacity_gb,
                    m.kind,
                    m.speed_mhz,
                    if m.configured_mhz > 0 { format!(" / 实际 {} MHz", m.configured_mhz) } else { String::new() }
                ),
            )
            .into());
            if !m.manufacturer.is_empty() || !m.part_number.is_empty() {
                col.push(desc(pal, format!("{} {}", m.manufacturer, m.part_number)).into());
            }
        }
    }
    if !s.phys_disks.is_empty() {
        col.push(gap(4.0));
        col.push(h1(pal, "物理磁盘"));
        for d in &s.phys_disks {
            col.push(desc(
                pal,
                format!("{}  ·  {:.0} GB  ·  {}  ·  {}", d.model, d.size_gb, d.interface, d.media),
            )
            .into());
        }
    }
    card(pal, column(col).spacing(7).width(Length::Fill))
}

/// 场景「切换时命令」输入框：独立 Id（不与弹窗输入冲突），宽度随卡片自适应
fn cmd_input<'a>(pal: Pal, i: usize, value: &'a str) -> El<'a> {
    text_input("（可选）激活后执行的命令 / 脚本路径", value)
        .id(iced::widget::Id::from(format!("scene-cmd-{i}")))
        .on_input(move |v| Msg::Cfg(format!("Scenes.Scenes.{i}.OnActivateCommand"), json!(v)))
        .size(12)
        .padding([6, 8])
        .width(Length::Fill)
        .style(move |_theme, status| {
            let focused = matches!(status, text_input::Status::Focused { .. });
            text_input::Style {
                background: mix(pal.panel_hi, pal.panel, 0.35).into(),
                border: Border {
                    color: if focused { pal.accent } else { pal.border },
                    width: 1.0,
                    radius: 9.0.into(),
                },
                icon: pal.sub,
                placeholder: pal.dim,
                value: pal.text,
                selection: pal.accent.scale_alpha(0.5),
            }
        })
        .into()
}

fn scene_manage<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let scenes = J::arr(&app.cfg, "Scenes.Scenes");
    let cpu_opts: Vec<Opt> = J::arr(&app.cfg, "Cpu.Profiles")
        .iter()
        .map(|p| Opt {
            value: J::s(p, "Id"),
            label: format!("{} ({})", J::s(p, "Name"), J::s(p, "Id")),
        })
        .collect();
    let mut fan_opts: Vec<Opt> = vec![Opt { value: String::new(), label: "不切换".to_string() }];
    for p in J::arr(&app.cfg, "Fan.Profiles") {
        let n = J::s(p, "Name");
        fan_opts.push(Opt { value: n.clone(), label: n });
    }

    let mut items: Vec<El<'a>> = vec![row![
        section_title(pal, "场景管理", pal.accent2),
        Space::new().width(Length::Fill),
        btn(pal, "新增场景", Msg::ModalOpen(crate::app::Modal::Text(TextPurpose::SceneNew))),
        Space::new().width(8),
        btn_ok(pal, "保存场景", Msg::SaveCfgNow),
    ]
    .align_y(Alignment::Center)
    .into()];

    for (i, sc) in scenes.iter().enumerate() {
        let name = J::s(sc, "Name");
        let cpu_sel = J::s(sc, "CpuProfileId");
        let fan_sel = J::s(sc, "FanProfile");
        let gpu_max = J::iv(sc, "GpuClockMax");
        let mem_max = J::iv(sc, "MemoryClockMax");
        // 直接借用配置里的命令原文（生命周期随 app.cfg），不复制临时 String
        let cmd = sc.get("OnActivateCommand").and_then(Value::as_str).unwrap_or("");
        items.push(
            column![
                row![
                    text(format!("{} · {}", i + 1, name)).size(12).color(pal.text),
                    Space::new().width(Length::Fill),
                    btn(pal, "改名", Msg::ModalOpen(crate::app::Modal::Text(TextPurpose::SceneRename(i)))),
                    Space::new().width(6),
                    btn_danger(pal, "删除", Msg::SceneDel(i)),
                ]
                .align_y(Alignment::Center),
                row![
                    pick_v(
                        pal,
                        cpu_opts.clone(),
                        Some(cpu_sel.clone()),
                        move |v| Msg::Cfg(format!("Scenes.Scenes.{i}.CpuProfileId"), json!(v)),
                    ),
                    Space::new().width(10),
                    pick_v(
                        pal,
                        fan_opts.clone(),
                        Some(fan_sel),
                        move |v| Msg::Cfg(format!("Scenes.Scenes.{i}.FanProfile"), json!(v)),
                    ),
                ]
                .align_y(Alignment::Center),
                slider_row(
                    pal,
                    "GPU 核心上限 (0=不封顶)",
                    0,
                    4000,
                    if gpu_max > 4000 { 4000 } else { gpu_max },
                    50,
                    "MHz",
                    move |v| Msg::Cfg(format!("Scenes.Scenes.{i}.GpuClockMax"), json!(v)),
                ),
                slider_row(
                    pal,
                    "显存上限 (0=不封顶)",
                    0,
                    12000,
                    if mem_max > 12000 { 12000 } else { mem_max },
                    100,
                    "MHz",
                    move |v| Msg::Cfg(format!("Scenes.Scenes.{i}.MemoryClockMax"), json!(v)),
                ),
                row![
                    text("切换时命令").size(11).color(pal.dim),
                    Space::new().width(Length::Fixed(8.0)),
                    cmd_input(pal, i, cmd),
                ]
                .align_y(Alignment::Center)
                .width(Length::Fill),
            ]
            .spacing(6)
            .into(),
        );
    }
    items.push(desc(pal, "切换时命令：场景应用完成后经系统命令行无窗口后台执行，例如 C:\\scripts\\game.bat；最多 500 字符，失败不影响场景切换。").into());
    items.push(desc(pal, "提示：GPU/显存上限为 0 表示不封顶。修改后可点「保存场景」立即落盘，切换场景会同时应用 CPU 档位、GPU 封顶与风扇方案。").into());
    card(pal, column(items).spacing(10).width(Length::Fill))
}

fn header<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let (perf, perf_c) = match app.perf_mode {
        1 => ("高性能", pal.accent),
        2 => ("静音", pal.ok),
        _ => ("平衡", pal.accent2),
    };
    let (fan, fan_c) = if app.fan_locked {
        ("手动锁定", pal.warn)
    } else if app.auto_fan {
        ("曲线控制", pal.accent)
    } else {
        ("EC 自动", pal.ok)
    };
    let ct = app.snap.cpu_temp;
    let hot = ct > 0.0 && ct < 150.0 && ct >= 85.0;
    row![
        page_title(pal, "主页", "实时监控 · 性能模式 · 场景切换 · 系统概览"),
        Space::new().width(Length::Fill),
        status_chip(pal, "性能", perf, perf_c),
        hgap(8.0),
        status_chip(pal, "风扇", fan, fan_c),
        hgap(8.0),
        status_chip(pal, "CPU 温度", format!("{}°C", temp_s(ct)), if hot { pal.warn } else { pal.accent2 }),
    ]
    .align_y(Alignment::Center)
    .into()
}

pub fn view<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let items: Vec<El<'a>> = vec![
        header(app, pal),
        two(cpu_card(app, pal), gpu_card(app, pal)),
        two(perf_card(app, pal), fan_card(app, pal)),
        crate::views::trend::trend_card(app, pal),
        cols2(
            vec![scene_card(app, pal), cores_card(app, pal), scene_manage(app, pal)],
            vec![sys_card(app, pal), storage_card(app, pal)],
        ),
    ];
    scroll_col(pal, items, 14.0)
}
