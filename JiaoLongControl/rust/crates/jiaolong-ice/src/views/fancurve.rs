//! 风扇曲线页：多方案管理、可拖拽温度-转速曲线编辑（坐标轴 + 自适应等效曲线叠加）、自适应学习、THRM 双向联动。

use iced::widget::{Space, button, column, container, row, text, text_input};
use iced::{Alignment, Border, Length};
use serde_json::{json, Value};

use crate::app::{Act, App, ConfirmKind, CurvePt, CurveWhich, Modal, Msg};
use crate::curve::{CurveEditor, curve_editor};
use crate::jcfg as J;
use crate::ui::*;
use crate::views::scroll_col;

const GPU_COLOR: iced::Color = iced::Color::from_rgb8(0x10, 0xB9, 0x81);

/// 实时运行点青色：深色主题用亮天蓝，浅色主题压深一档保证胶囊白字可读；
/// 与紫色 CPU 曲线、绿色 GPU 曲线以及红色当前温度线都能区分
const LIVE_CYAN_DARK: iced::Color = iced::Color::from_rgb8(0x0E, 0xA5, 0xE9);
const LIVE_CYAN_LIGHT: iced::Color = iced::Color::from_rgb8(0x02, 0x84, 0xC7);
fn live_color(pal: Pal) -> iced::Color {
    if pal.dark { LIVE_CYAN_DARK } else { LIVE_CYAN_LIGHT }
}

/// 学习曲线橙色：深色主题用亮橙；浅色主题用深一档橙（#B45309），白底上对比度足够
const LEARN_ORANGE_DARK: iced::Color = iced::Color::from_rgb8(0xF5, 0x9E, 0x0B);
const LEARN_ORANGE_LIGHT: iced::Color = iced::Color::from_rgb8(0xB4, 0x53, 0x09);
fn learn_orange(pal: Pal) -> iced::Color {
    if pal.dark { LEARN_ORANGE_DARK } else { LEARN_ORANGE_LIGHT }
}
/// 琥珀色提示文字：浅色主题同样加深，避免白底发黄看不清
fn warn_text_color(pal: Pal) -> iced::Color {
    if pal.dark { iced::Color::from_rgb8(0xFB, 0xBF, 0x24) } else { iced::Color::from_rgb8(0xB4, 0x53, 0x09) }
}

fn profile_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let profiles = J::arr(&app.cfg, "Fan.Profiles");
    let mut items: Vec<El<'a>> = vec![section_title(pal, "风扇曲线方案", pal.accent2)];

    let mut r = row![].spacing(8).align_y(Alignment::Center);
    for p in profiles {
        let name = J::s(p, "Name");
        let on = app.fc_profile == name;
        r = r.push(pill_fixed(pal, name.clone(), on, Msg::FcSelect(name)));
    }
    items.push(r.into());

    let mut ops = row![].spacing(8).align_y(Alignment::Center);
    ops = ops.push(btn(
        pal,
        if app.auto_fan { "停止曲线控制" } else { "启动曲线控制" },
        Msg::Act(Act::FanAuto(!app.auto_fan)),
    ));
    ops = ops.push(btn(pal, "+ 新建方案", Msg::FcProfileNew));
    ops = ops.push(btn(pal, "改名", Msg::FcProfileRename));
    ops = ops.push(btn_danger(pal, "删除方案", Msg::FcProfileDel(app.fc_profile.clone())));
    items.push(ops.into());

    let merge = J::b(&app.cfg, "Fan.FanCurveMerge");
    items.push(desc(pal, format!("当前方案：{}　·　曲线合并：{}　·　活动方案随保存即时生效", app.fc_profile, if merge { "开（CPU/GPU 共用一条曲线）" } else { "关" })).into());
    card(pal, column(items).spacing(10).width(Length::Fill))
}

// ─────────────────────────────────────────── 自适应等效曲线计算（与原版前端一致）

fn active_is_cpu(app: &App) -> bool {
    J::b(&app.cfg, "Fan.FanCurveMerge") || app.fc_which == CurveWhich::Cpu
}

fn base_points(app: &App) -> &[CurvePt] {
    if active_is_cpu(app) { &app.fc_cpu } else { &app.fc_gpu }
}

fn sorted_base(pts: &[CurvePt]) -> Vec<(f32, f32)> {
    let mut v: Vec<(f32, f32)> = pts.iter().map(|p| (p.temp as f32, p.speed as f32)).collect();
    v.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    v
}

/// 原曲线在某温度下的插值转速
fn curve_rpm_at(sorted: &[(f32, f32)], temp: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    let first = sorted[0];
    let last = sorted[sorted.len() - 1];
    if temp <= first.0 {
        return first.1;
    }
    if temp >= last.0 {
        return last.1;
    }
    for w in sorted.windows(2) {
        let (a, b) = (w[0], w[1]);
        if temp >= a.0 && temp <= b.0 {
            let ratio = (temp - a.0) / (b.0 - a.0).max(0.001);
            return a.1 + (b.1 - a.1) * ratio;
        }
    }
    last.1
}

const NULL_V: Value = Value::Null;

fn active_state(app: &App) -> &Value {
    let ad = &app.adaptive;
    let key = if active_is_cpu(app) { "Cpu" } else { "Gpu" };
    ad.get(key).unwrap_or(&NULL_V)
}

/// 自适应最大修正量：优先取后端学习状态里的值，缺省回退配置
fn max_offset_of(app: &App) -> f32 {
    active_state(app)
        .get("MaxOffsetRpm")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| J::iv(&app.cfg, "Fan.Adaptive.MaxOffsetRpm") as f64) as f32
}

fn state_for<'a>(app: &'a App, key: &str) -> &'a Value {
    app.adaptive.get(key).unwrap_or(&NULL_V)
}

/// 已学分箱（Temp, Rpm），按温度升序
fn learned_bins(state: &Value) -> Vec<(f32, f32)> {
    let mut v: Vec<(f32, f32)> = state
        .get("Bins")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|b| {
                    let t = b.get("Temp").and_then(Value::as_f64)? as f32;
                    let r = b.get("Rpm").and_then(Value::as_f64)? as f32;
                    if r > 0.0 { Some((t, r)) } else { None }
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    v
}

const LEARN_EDGE_C: f32 = 6.0;

fn learned_rpm_at(bins: &[(f32, f32)], temp: f32) -> Option<f32> {
    if bins.is_empty() {
        return None;
    }
    let first = bins[0];
    let last = bins[bins.len() - 1];
    if temp < first.0 - LEARN_EDGE_C || temp > last.0 + LEARN_EDGE_C {
        return None;
    }
    if bins.len() == 1 || temp <= first.0 {
        return Some(first.1);
    }
    if temp >= last.0 {
        return Some(last.1);
    }
    for w in bins.windows(2) {
        let (a, b) = (w[0], w[1]);
        if temp >= a.0 && temp <= b.0 {
            let ratio = (temp - a.0) / (b.0 - a.0).max(0.001);
            return Some(a.1 + (b.1 - a.1) * ratio);
        }
    }
    Some(last.1)
}

struct Effective {
    curve: Vec<(f32, f32)>,
    offsets: Vec<(i32, i32)>,
    has_dev: bool,
}

/// 沿温度轴逐度采样学习后的等效曲线
fn effective_curve(base: &[(f32, f32)], bins: &[(f32, f32)], max_offset: f32) -> Effective {
    let mut curve = Vec::new();
    let mut all_offs: Vec<(i32, i32)> = Vec::new();
    let mut has_dev = false;
    let mut t = 30_i32;
    while t <= 110 {
        let tf = t as f32;
        let b = curve_rpm_at(base, tf);
        let delta = match learned_rpm_at(bins, tf) {
            Some(required) => (required - b).clamp(-max_offset, max_offset),
            None => 0.0,
        };
        let speed = (b + delta).clamp(0.0, 6000.0);
        curve.push((tf, speed));
        if delta.abs() >= 40.0 {
            has_dev = true;
        }
        if delta.abs() >= 10.0 {
            all_offs.push((t, delta.round() as i32));
        }
        t += 1;
    }
    all_offs.sort_by(|a, b| b.1.abs().cmp(&a.1.abs()));
    all_offs.truncate(4);
    Effective { curve, offsets: all_offs, has_dev }
}

fn legend_line<'a>(pal: Pal, color: iced::Color, label: &'a str, dashed: bool) -> El<'a> {
    use iced::widget::container;
    let seg = |wd: f32| -> El<'a> {
        container(Space::new().width(Length::Fixed(wd)).height(Length::Fixed(2.0)))
            .style(move |_| container::Style { background: Some(color.into()), ..Default::default() })
            .into()
    };
    let sw: El<'a> = if dashed {
        row![seg(5.0), Space::new().width(2.0), seg(5.0)].align_y(Alignment::Center).into()
    } else {
        seg(14.0)
    };
    row![sw, Space::new().width(5.0), text(label.to_string()).size(11).color(pal.sub)]
        .align_y(Alignment::Center)
        .into()
}

fn legend_box<'a>(pal: Pal, fill: iced::Color, border: iced::Color, label: &'a str) -> El<'a> {
    use iced::widget::container;
    let sw: El<'a> = container(Space::new().width(Length::Fixed(12.0)).height(Length::Fixed(9.0)))
        .style(move |_| container::Style {
            background: Some(fill.into()),
            border: iced::Border { color: border, width: 1.0, radius: 2.0.into() },
            ..Default::default()
        })
        .into();
    row![sw, Space::new().width(5.0), text(label.to_string()).size(11).color(pal.sub)]
        .align_y(Alignment::Center)
        .into()
}

/// 紧凑工具按钮：小号胶囊（比通用 btn 更窄更矮，用于参数栏顶部的撤销 / 重做 / 复制 / 粘贴）
/// enabled 为 false 时灰显且不可点（on_press_maybe(None) 让 iced 进入 Disabled 状态）
fn tool_btn<'a>(pal: Pal, label: &'a str, msg: Msg, enabled: bool) -> El<'a> {
    let fg = if enabled { pal.text } else { pal.dim };
    let weight = if enabled { iced::font::Weight::Semibold } else { iced::font::Weight::Medium };
    button(
        container(text(label.to_string()).size(11).color(fg).font(fnt(weight)))
            .center_x(Length::Shrink)
            .center_y(Length::Shrink)
            .padding([1, 2]),
    )
    .on_press_maybe(if enabled { Some(msg) } else { None })
    .padding([5, 11])
    .style(move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let disabled = matches!(status, button::Status::Disabled);
        let bg = if disabled {
            pal.panel_hi.scale_alpha(0.45)
        } else if hovered {
            mix(pal.panel_hi, pal.text, 0.10)
        } else {
            mix(pal.panel, pal.panel_hi, 0.55)
        };
        let border_color = if hovered && !disabled { pal.border_hi } else { pal.border };
        button::Style {
            background: Some(bg.into()),
            text_color: fg,
            border: Border { color: border_color, width: 1.0, radius: 999.0.into() },
            ..Default::default()
        }
    })
    .into()
}

fn curve_canvas<'a>(app: &'a App, pal: Pal, bins: &[(f32, f32)], eff: &Effective) -> El<'a> {
    let use_cpu = active_is_cpu(app);
    let mut pts: Vec<(f32, f32)> = base_points(app).iter().map(|p| (p.temp as f32, p.speed as f32)).collect();
    pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let color = if use_cpu { pal.accent } else { GPU_COLOR };
    let orange = learn_orange(pal);

    let cfg_on = J::b(&app.cfg, "Fan.Adaptive.Enabled");
    let state = active_state(app);
    let state_on = state.get("Enabled").and_then(Value::as_bool).unwrap_or(false);

    let selected = app.fc_sel.filter(|&i| i < pts.len());
    let live_c = live_color(pal);
    let mut ed = CurveEditor {
        pal,
        which: if use_cpu { CurveWhich::Cpu } else { CurveWhich::Gpu },
        pts,
        color,
        fill: color.scale_alpha(if app.dark { 0.16 } else { 0.09 }),
        overlay: Vec::new(),
        overlay_color: orange,
        show_learned: false,
        band: None,
        band_color: iced::Color::from_rgba8(0x10, 0xB9, 0x81, 0.10),
        vline: None,
        vline_color: iced::Color::from_rgb8(0xE1, 0x1D, 0x48),
        live: None,
        live_color: live_c,
        selected,
    };

    let mut legend_text: Option<String> = None;
    let mut offsets: Vec<(i32, i32)> = Vec::new();
    if cfg_on && state_on {
        ed.show_learned = true;
        ed.overlay = eff.curve.clone();
        let target = J::iv(&app.cfg, "Fan.Adaptive.TargetTemp").clamp(60, 95) as f32;
        ed.band = Some(((target - 10.0).max(30.0), target.min(110.0)));
        offsets = eff.offsets.clone();
        legend_text = Some(if bins.is_empty() {
            "橙色虚线已画出、但当前与基础曲线重合 —— 尚无学习数据，需稳态持续 30 秒以上才会开始学".to_string()
        } else if !eff.has_dev {
            format!("已学 {} 个分箱，但修正量都小于 40 RPM，两条线基本重合", bins.len())
        } else {
            format!("橙色虚线为学习后的等效曲线，已偏离基础曲线（覆盖 {} 个分箱）", bins.len())
        });
    } else if cfg_on {
        legend_text = Some("自适应学习已开启，但曲线控制未运行或学习状态未就绪时不会产生学习修正".to_string());
    }
    let cur_temp = if use_cpu { app.snap.cpu_temp } else { app.snap.gpu_temp };
    let cur_rpm = if use_cpu { app.snap.cpu_fan } else { app.snap.gpu_fan };
    if cur_temp > 0.0 && cur_temp < 120.0 {
        ed.vline = Some(cur_temp as f32);
        // 实时运行点：温度有效且转速 > 0 时才画（停转 / 未采样时不显示，避免贴在 0 RPM 底边）
        if cur_rpm > 0 {
            ed.live = Some((cur_temp as f32, cur_rpm as f32));
        }
    }

    let legend = row![
        legend_line(pal, color, if use_cpu { "基础曲线" } else { "基础曲线（GPU）" }, false),
        Space::new().width(14),
        legend_line(pal, orange, "学习曲线", true),
        Space::new().width(14),
        legend_box(pal, iced::Color::from_rgba8(0x10, 0xB9, 0x81, 0.12), iced::Color::from_rgba8(0x10, 0xB9, 0x81, 0.55), "目标温度带"),
        Space::new().width(14),
        legend_line(pal, ed.vline_color, "当前温度", true),
        Space::new().width(14),
        legend_line(pal, live_c, "运行点", false),
        Space::new().width(Length::Fill),
        text(format!("{} 个点", ed.pts.len())).size(11).color(pal.dim),
    ]
    .align_y(Alignment::Center);

    let mut items: Vec<El<'a>> = vec![legend.into(), curve_editor(ed, 300.0)];
    if let Some(t) = legend_text {
        let col = if !offsets.is_empty() && eff.has_dev {
            iced::Color::from_rgb8(0x34, 0xD3, 0x99)
        } else {
            warn_text_color(pal)
        };
        items.push(text(t).size(11).color(col).into());
    }
    if !offsets.is_empty() {
        let mut r = row![].spacing(8).align_y(Alignment::Center);
        r = r.push(text("主要修正点").size(11).color(pal.dim));
        for (temp, d) in &offsets {
            r = r.push(badge(pal, format!("{}°C {:+} RPM", temp, d), orange));
        }
        items.push(r.into());
    }
    column(items).spacing(6).into()
}

/// 节点参数输入框：独立 Id（不与弹窗输入冲突），回车直接应用节点参数
fn param_input<'a>(
    pal: Pal,
    id: &'static str,
    placeholder: &'a str,
    value: &'a str,
    width: f32,
    on_input: impl Fn(String) -> Msg + 'a,
) -> El<'a> {
    text_input(placeholder, value)
        .id(iced::widget::Id::new(id))
        .on_input(on_input)
        .on_submit(Msg::FcParamApply)
        .size(13)
        .padding([8, 10])
        .width(Length::Fixed(width))
        .align_x(Alignment::Center)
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

/// 当前活动曲线（与 active_is_cpu / base_points 判定一致）中选中的有效节点
fn selected_point(app: &App) -> Option<(usize, CurvePt)> {
    let i = app.fc_sel?;
    base_points(app).get(i).copied().map(|p| (i, p))
}

/// 曲线画布下方的节点参数栏：
/// - 顶部工具行：撤销 / 重做 / 复制 / 粘贴（按历史栈、选中节点、剪贴板状态灰显）+ 右侧快捷键提示
/// - 未选中节点时仅一行操作提示；选中后可精确编辑当前节点温度 / 转速
fn node_param_bar<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let sel = selected_point(app);
    let toolbar = row![
        tool_btn(pal, "撤销", Msg::FcUndo, !app.fc_undo.is_empty()),
        Space::new().width(6),
        tool_btn(pal, "重做", Msg::FcRedo, !app.fc_redo.is_empty()),
        Space::new().width(10),
        tool_btn(pal, "复制", Msg::FcCopy, sel.is_some()),
        Space::new().width(6),
        tool_btn(pal, "粘贴", Msg::FcPaste, app.fc_clip.is_some()),
        Space::new().width(Length::Fill),
        text("Ctrl+Z 撤销 · Ctrl+Y 重做 · Ctrl+C / Ctrl+V 复制粘贴节点").size(11).color(pal.dim),
    ]
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let body: El<'a> = match sel {
        Some((idx, cur)) => {
            let head = row![
                badge(pal, format!("节点 #{}", idx + 1), pal.accent),
                Space::new().width(8),
                text(format!("当前 {}°C · {} RPM", cur.temp, cur.speed)).size(12).color(pal.sub),
                Space::new().width(Length::Fill),
                btn_danger(pal, "删除节点", Msg::FcDel(idx)),
                Space::new().width(8),
                btn_kind(pal, "应用", Msg::FcParamApply, BtnKind::Accent, true),
            ]
            .align_y(Alignment::Center);

            let editors = row![
                text("温度").size(12).color(pal.sub),
                Space::new().width(6),
                btn(pal, "−", Msg::FcParamStep(-1, 0)),
                Space::new().width(4),
                param_input(pal, "fc-temp-edit", "温度", app.fc_t_draft.as_str(), 70.0, |s| Msg::FcParamDraft(true, s)),
                Space::new().width(4),
                btn(pal, "+", Msg::FcParamStep(1, 0)),
                Space::new().width(5),
                text("°C").size(12).color(pal.dim),
                Space::new().width(18),
                text("转速").size(12).color(pal.sub),
                Space::new().width(6),
                btn(pal, "−", Msg::FcParamStep(0, -100)),
                Space::new().width(4),
                param_input(pal, "fc-rpm-edit", "转速", app.fc_s_draft.as_str(), 80.0, |s| Msg::FcParamDraft(false, s)),
                Space::new().width(4),
                btn(pal, "+", Msg::FcParamStep(0, 100)),
                Space::new().width(5),
                text("RPM").size(12).color(pal.dim),
                Space::new().width(Length::Fill),
            ]
            .align_y(Alignment::Center);

            let hint = desc(pal, "输入后回车或点「应用」生效；受 30–110°C / 0–6800 RPM 与相邻节点至少间隔 1°C 限制");

            column![head, editors, hint].spacing(8).width(Length::Fill).into()
        }
        None => desc(pal, "点击曲线上任一节点可查看并微调精确温度 / 转速 · 拖拽节点调整 · 双击空白添加 · 右键删除").into(),
    };

    container(column![toolbar, body].spacing(9).width(Length::Fill))
        .padding([10, 12])
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(mix(pal.panel, pal.panel_hi, 0.6).into()),
            border: Border { color: pal.border, width: 1.0, radius: 12.0.into() },
            ..container::Style::default()
        })
        .into()
}

fn curve_editor_card<'a>(app: &'a App, pal: Pal, bins: &[(f32, f32)], eff: &Effective) -> El<'a> {
    let merge = J::b(&app.cfg, "Fan.FanCurveMerge");
    let mut head = row![section_title(pal, "曲线编辑", pal.accent), Space::new().width(12)].align_y(Alignment::Center);
    if merge {
        head = head.push(badge(pal, "CPU / GPU 合并编辑", pal.warn));
    } else {
        head = head.push(pill_fixed(pal, "CPU 风扇曲线", app.fc_which == CurveWhich::Cpu, Msg::FcWhich(CurveWhich::Cpu)));
        head = head.push(Space::new().width(8));
        head = head.push(pill_fixed(pal, "GPU 风扇曲线", app.fc_which == CurveWhich::Gpu, Msg::FcWhich(CurveWhich::Gpu)));
    }
    head = head.push(Space::new().width(Length::Fill));
    if app.fc_dirty {
        head = head.push(badge(pal, "有未保存的修改", pal.warn));
        head = head.push(Space::new().width(8));
    }
    head = head.push(btn(pal, "+ 添加点", Msg::FcAdd));
    head = head.push(Space::new().width(8));
    head = head.push(btn(pal, "恢复默认曲线", Msg::FcReset));

    let mut items: Vec<El<'a>> = vec![head.into()];
    if merge {
        items.push(desc(pal, "已开启「风扇曲线合并」：编辑的是 CPU 曲线，保存时会同步写入 GPU 曲线。").into());
    }
    items.push(curve_canvas(app, pal, bins, eff));
    items.push(node_param_bar(app, pal));
    items.push(
        row![
            desc(pal, "修改会立即反映在曲线上，点击「保存曲线」写入当前方案 · 白色/亮色光点为当前实际转速落点，随实时数据刷新"),
            Space::new().width(Length::Fill),
            btn_kind(pal, "保存曲线", Msg::FcSave, BtnKind::Accent, true),
        ]
        .align_y(Alignment::Center)
        .into(),
    );
    card(pal, column(items).spacing(9).width(Length::Fill))
}

fn adaptive_card<'a>(app: &'a App, pal: Pal, bins: &[(f32, f32)], eff: &Effective) -> El<'a> {
    let enabled = J::b(&app.cfg, "Fan.Adaptive.Enabled");
    let mode = J::s(&app.cfg, "Fan.Adaptive.LearnMode");
    let smooth = J::s(&app.cfg, "Fan.Adaptive.SmoothLevel");
    let target = J::iv(&app.cfg, "Fan.Adaptive.TargetTemp");
    let state = active_state(app);
    // 等效曲线由 view() 统一计算一次后传入（原先此处与 curve_canvas 各自重算一遍）
    let active_bins = state.get("LearnedBinCount").and_then(Value::as_i64).unwrap_or(bins.len() as i64);
    let maturity = state.get("Maturity").and_then(Value::as_i64).unwrap_or(0);
    let updated = state.get("LastUpdateUtc").and_then(Value::as_str).unwrap_or("—").to_string();

    let mut items: Vec<El<'a>> = vec![row![
        section_title(pal, "自适应学习", pal.ok),
        Space::new().width(Length::Fill),
        toggle(pal, enabled, if enabled { "已开启" } else { "已关闭" }, Msg::Cfg("Fan.Adaptive.Enabled".to_string(), json!(!enabled))),
    ]
    .align_y(Alignment::Center)
    .into()];
    items.push(desc(pal, "长时间运行后，自动微调每个温度点的目标转速，使实际温度更贴近曲线设定值。学到的偏移随时可一键重置。").into());

    items.push(
        row![
            text("学习倾向").size(12).color(pal.sub).width(Length::Fixed(150.0)),
            pill_fixed(pal, "偏散热", mode == "cool", Msg::Cfg("Fan.Adaptive.LearnMode".to_string(), json!("cool"))),
            Space::new().width(8),
            pill_fixed(pal, "均衡", mode == "balanced", Msg::Cfg("Fan.Adaptive.LearnMode".to_string(), json!("balanced"))),
            Space::new().width(8),
            pill_fixed(pal, "偏静音", mode == "quiet", Msg::Cfg("Fan.Adaptive.LearnMode".to_string(), json!("quiet"))),
            Space::new().width(12),
            desc(pal, "允许学习曲线在基础曲线上下微调"),
        ]
        .align_y(Alignment::Center)
        .into(),
    );
    items.push(toggle(pal, J::b(&app.cfg, "Fan.Adaptive.SpikeFilter"), "温度尖峰过滤（忽略单次异常跳温，避免孤立跳点干扰采样）", Msg::Cfg("Fan.Adaptive.SpikeFilter".to_string(), json!(!J::b(&app.cfg, "Fan.Adaptive.SpikeFilter")))).into());

    items.push(
        row![
            text("曲线过渡平滑等级").size(12).color(pal.sub).width(Length::Fixed(150.0)),
            pill_fixed(pal, "低 · 灵敏", smooth == "low", Msg::Cfg("Fan.Adaptive.SmoothLevel".to_string(), json!("low"))),
            Space::new().width(8),
            pill_fixed(pal, "中 · 均衡", smooth == "medium", Msg::Cfg("Fan.Adaptive.SmoothLevel".to_string(), json!("medium"))),
            Space::new().width(8),
            pill_fixed(pal, "高 · 平滑", smooth == "high", Msg::Cfg("Fan.Adaptive.SmoothLevel".to_string(), json!("high"))),
        ]
        .align_y(Alignment::Center)
        .into(),
    );
    items.push(desc(pal, match smooth.as_str() {
        "low" => "当前：升温约 2 秒跟上，适合游戏帧数波动大、需要快速压温的场景。",
        "high" => "当前：升温约 12 秒跟上，转速阶梯感最弱，适合办公/影音静音。",
        _ => "当前：升温约 4 秒跟上，兼顾压温速度与听感，日常推荐。",
    }).into());
    items.push(slider_row(pal, "目标温度", 60, 95, target, 1, "°C", |v| Msg::Cfg("Fan.Adaptive.TargetTemp".to_string(), json!(v))).into());
    items.push(desc(pal, "学习模式会尽量把稳态温度收敛到目标上限附近。调低偏散热，调高更偏静音。").into());

    items.push(gap(4.0));
    items.push(
        row![
            text("学习偏移").size(12).color(pal.text),
            Space::new().width(Length::Fill),
            btn_warn(pal, "重置学习", Msg::ModalOpen(Modal::Confirm(ConfirmKind::ResetAdaptive))),
        ]
        .align_y(Alignment::Center)
        .into(),
    );
    let (st_text, st_col) = if !enabled {
        ("自适应学习未开启，橙色虚线不会出现".to_string(), warn_text_color(pal))
    } else if bins.is_empty() {
        ("橙色虚线已画出、但当前与基础曲线重合 —— 尚无学习数据，需稳态持续 30 秒以上才会开始学".to_string(), warn_text_color(pal))
    } else if !eff.has_dev {
        (format!("已学 {} 个分箱，但修正量都小于 40 RPM，两条线基本重合", active_bins), warn_text_color(pal))
    } else {
        (format!("橙色虚线已偏离基础曲线，覆盖 {} 个分箱", active_bins), iced::Color::from_rgb8(0x34, 0xD3, 0x99))
    };
    items.push(text(st_text).size(11).color(st_col).into());
    if eff.offsets.is_empty() {
        items.push(desc(pal, "暂无学习数据，运行一段时间后自动出现").into());
    } else {
        let orange = learn_orange(pal);
        let mut r = row![].spacing(8).align_y(Alignment::Center);
        for (temp, d) in &eff.offsets {
            r = r.push(badge(pal, format!("{}°C {:+} RPM", temp, d), orange));
        }
        items.push(r.into());
    }

    items.push(gap(4.0));
    items.push(slider_row(pal, "最大修正量", 0, 3000, J::iv(&app.cfg, "Fan.Adaptive.MaxOffsetRpm"), 100, "RPM", |v| Msg::Cfg("Fan.Adaptive.MaxOffsetRpm".to_string(), json!(v))).into());
    items.push(slider_row(pal, "硬保护温度（到此即满速）", 80, 105, J::iv(&app.cfg, "Fan.Adaptive.HardLimitTemp"), 1, "°C", |v| Msg::Cfg("Fan.Adaptive.HardLimitTemp".to_string(), json!(v))).into());
    items.push(toggle(pal, J::b(&app.cfg, "Fan.Adaptive.PersistLearning"), "学习结果落盘（adaptive-fan.json）", Msg::Cfg("Fan.Adaptive.PersistLearning".to_string(), json!(!J::b(&app.cfg, "Fan.Adaptive.PersistLearning")))).into());

    // 学习状态（当前生效风扇 + CPU / GPU 各自明细）
    items.push(gap(4.0));
    items.push(text("学习状态").size(12).color(pal.text).into());
    items.push(
        kv(
            pal,
            if active_is_cpu(app) { "当前曲线（CPU 风扇）" } else { "当前曲线（GPU 风扇）" },
            format!(
                "已学 {} 箱 · 成熟度 {}% · 样本 {} · 当前修正 {:+} RPM · 更新于 {}",
                active_bins,
                maturity,
                state.get("TotalSamples").and_then(Value::as_i64).unwrap_or(0),
                state.get("CurrentOffsetRpm").and_then(Value::as_i64).unwrap_or(0),
                updated,
            ),
        )
        .into(),
    );
    for (label, key) in [("CPU 风扇", "Cpu"), ("GPU 风扇", "Gpu")] {
        let st = state_for(app, key);
        if st.is_null() {
            continue;
        }
        let samples = st.get("TotalSamples").and_then(Value::as_i64).unwrap_or(0);
        let learned = st.get("LearnedBinCount").and_then(Value::as_i64).unwrap_or(0);
        let mat = st.get("Maturity").and_then(Value::as_i64).unwrap_or(0);
        let off = st.get("CurrentOffsetRpm").and_then(Value::as_i64).unwrap_or(0);
        let up = st.get("LastUpdateUtc").and_then(Value::as_str).unwrap_or("—");
        items.push(kv(pal, format!("{label} 学习"), format!("样本 {samples} · 分箱 {learned} · 成熟度 {mat}% · 当前修正 {off:+} RPM · 更新于 {up}")).into());
    }
    items.push(desc(pal, "成熟度只是样本充足度参考（每箱累计 20 个有效样本记满），不代表学习停止：开关开着时仍会持续微调，环境变了会继续校准。").into());
    card(pal, column(items).spacing(7).width(Length::Fill))
}

fn thrm_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let cfg_on = J::b(&app.cfg, "Fan.ThrmLink.Enabled");
    let st = &app.thrm_state;
    let running = J::b(st, "Running");
    let connected = J::b(st, "Connected");
    let pref = J::s(&app.cfg, "Fan.ThrmLink.PreferredSource");
    let mut items: Vec<El<'a>> = vec![row![
        section_title(pal, "THRM 双向联动", pal.warn),
        Space::new().width(Length::Fill),
        badge(
            pal,
            if app.thrm_present {
                format!("已检测到 {}", if app.thrm_name.is_empty() { "THRM Core" } else { app.thrm_name.as_str() })
            } else {
                "未检测到 THRM Core".to_string()
            },
            if app.thrm_present { pal.ok } else { pal.dim },
        ),
    ]
    .align_y(Alignment::Center)
    .into()];

    items.push(toggle(pal, cfg_on, "启用 THRM 双向联动", Msg::ThrmToggle(!cfg_on)).into());
    items.push(toggle(pal, J::b(&app.cfg, "Fan.ThrmLink.AutoEnable"), "检测到 THRM Core 时自动开启", Msg::Cfg("Fan.ThrmLink.AutoEnable".to_string(), json!(!J::b(&app.cfg, "Fan.ThrmLink.AutoEnable")))).into());
    items.push(toggle(pal, J::b(&app.cfg, "Fan.ThrmLink.SyncTargetTemp"), "同步目标温度", Msg::Cfg("Fan.ThrmLink.SyncTargetTemp".to_string(), json!(!J::b(&app.cfg, "Fan.ThrmLink.SyncTargetTemp")))).into());
    items.push(toggle(pal, J::b(&app.cfg, "Fan.ThrmLink.SyncLearnMode"), "同步学习倾向", Msg::Cfg("Fan.ThrmLink.SyncLearnMode".to_string(), json!(!J::b(&app.cfg, "Fan.ThrmLink.SyncLearnMode")))).into());
    items.push(toggle(pal, J::b(&app.cfg, "Fan.ThrmLink.SyncCurve"), "同步曲线方案", Msg::Cfg("Fan.ThrmLink.SyncCurve".to_string(), json!(!J::b(&app.cfg, "Fan.ThrmLink.SyncCurve")))).into());
    items.push(toggle(pal, J::b(&app.cfg, "Fan.ThrmLink.SyncAutoControl"), "同步智能变频开关", Msg::Cfg("Fan.ThrmLink.SyncAutoControl".to_string(), json!(!J::b(&app.cfg, "Fan.ThrmLink.SyncAutoControl")))).into());
    items.push(slider_row(pal, "联动轮询间隔", 1000, 10000, J::iv(&app.cfg, "Fan.ThrmLink.PollIntervalMs"), 100, "ms", |v| Msg::Cfg("Fan.ThrmLink.PollIntervalMs".to_string(), json!(v))).into());
    items.push(
        row![
            text("冲突主导方").size(12).color(pal.sub).width(Length::Fixed(150.0)),
            pill_fixed(pal, "本机优先", pref != "thrm", Msg::Cfg("Fan.ThrmLink.PreferredSource".to_string(), json!("jiaolong"))),
            Space::new().width(8),
            pill_fixed(pal, "THRM 优先", pref == "thrm", Msg::Cfg("Fan.ThrmLink.PreferredSource".to_string(), json!("thrm"))),
        ]
        .align_y(Alignment::Center)
        .into(),
    );
    items.push(gap(4.0));
    items.push(
        row![
            text("联动状态").size(12).color(pal.text),
            Space::new().width(Length::Fill),
            badge(pal, if running { "服务运行中" } else { "服务未运行" }, if running { pal.ok } else { pal.dim }),
            Space::new().width(6),
            badge(pal, if connected { "已连接" } else { "未连接" }, if connected { pal.ok } else { pal.warn }),
        ]
        .align_y(Alignment::Center)
        .into(),
    );
    items.push(kv(pal, "设备", J::s(st, "DeviceName")).into());
    items.push(kv(pal, "目标温度 / 当前 CPU / GPU", format!("{}°C / {:.1}°C / {:.1}°C", J::f(st, "TargetTemp"), J::f(st, "CpuTemp"), J::f(st, "GpuTemp"))).into());
    items.push(kv(pal, "散热器转速 / 自动控制", format!("{} RPM · {}", J::f(st, "FanRpm"), if J::b(st, "AutoControl") { "开" } else { "关" })).into());
    items.push(kv(pal, "活动方案 / 曲线点数", format!("{} · {}", J::s(st, "ActiveProfileName"), J::iv(st, "CurvePointCount"))).into());
    items.push(kv(pal, "同步成功 / 失败", format!("{} / {}", J::iv(st, "SuccessCount"), J::iv(st, "FailCount"))).into());
    items.push(kv(pal, "最近同步", J::s(st, "LastSyncUtc")).into());
    if !J::s(st, "LastError").is_empty() {
        items.push(desc(pal, format!("最近错误：{}", J::s(st, "LastError"))).into());
    }
    items.push(
        row![
            btn(pal, "测试连接", Msg::Act(Act::ThrmAction("ThrmLink.TestConnection"))),
            Space::new().width(8),
            btn(pal, "推送到 THRM", Msg::Act(Act::ThrmAction("ThrmLink.PushToThrm"))),
            Space::new().width(8),
            btn(pal, "从 THRM 拉取", Msg::Act(Act::ThrmAction("ThrmLink.PullFromThrm"))),
        ]
        .align_y(Alignment::Center)
        .into(),
    );
    card(pal, column(items).spacing(7).width(Length::Fill))
}

pub fn view<'a>(app: &'a App, pal: Pal) -> El<'a> {
    // 自适应等效曲线只计算一次，曲线画布与自适应卡片共用（原先两处各自重算一遍逐度采样）
    let bins = learned_bins(active_state(app));
    let eff = effective_curve(&sorted_base(base_points(app)), &bins, max_offset_of(app));
    let items: Vec<El<'a>> = vec![
        page_title(pal, "风扇曲线", "温度-转速曲线编辑 · 自适应学习 · THRM 双向联动"),
        profile_card(app, pal),
        curve_editor_card(app, pal, &bins, &eff),
        adaptive_card(app, pal, &bins, &eff),
        thrm_card(app, pal),
    ];
    scroll_col(pal, items, 14.0)
}
