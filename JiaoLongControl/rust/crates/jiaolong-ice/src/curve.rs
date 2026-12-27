//! 风扇曲线交互编辑器（iced canvas）：
//! - 左键拖拽节点调整温度 / 转速（受相邻节点约束，与相邻点至少间隔 1°C）
//! - 双击空白区域在该处添加节点
//! - 右键节点删除（至少保留 2 个点）
//! - 悬停显示十字参考线、基础曲线/学习曲线读数与学习修正
//! - 完整坐标轴（温度 °C / 转速 RPM）、网格、目标温度带、当前温度线与自适应等效曲线叠加

use std::cell::Cell;
use std::time::Instant;

use iced::alignment::Vertical as VAlign;
use iced::widget::canvas::{
    self, Action as CanvasAction, Event as CanvasEvent, Geometry, LineDash, LineJoin, Path, Program,
    Stroke, Style, Text,
};
use iced::widget::text::Alignment as TextAlign;
use iced::{Color, Length, Point, Rectangle, Renderer, Size, Theme, mouse};

use crate::app::{CurveWhich, Msg};
use crate::ui::{Pal, mix};

pub const T_MIN: f32 = 30.0;
pub const T_MAX: f32 = 110.0;
pub const S_MAX: f32 = 6800.0;

const ML: f32 = 46.0;
const MR: f32 = 12.0;
const MT: f32 = 14.0;
const MB: f32 = 24.0;
const HIT_R: f32 = 15.0;

#[derive(Clone, Copy)]
struct Plot {
    l: f32,
    t: f32,
    w: f32,
    h: f32,
}

impl Plot {
    fn new(w: f32, h: f32) -> Self {
        Self { l: ML, t: MT, w: (w - ML - MR).max(10.0), h: (h - MT - MB).max(10.0) }
    }
    fn x(&self, t: f32) -> f32 {
        self.l + ((t - T_MIN) / (T_MAX - T_MIN)).clamp(0.0, 1.0) * self.w
    }
    fn y(&self, s: f32) -> f32 {
        self.t + (1.0 - (s / S_MAX).clamp(0.0, 1.0)) * self.h
    }
    fn unmap_x(&self, x: f32) -> f32 {
        T_MIN + ((x - self.l) / self.w).clamp(0.0, 1.0) * (T_MAX - T_MIN)
    }
    fn unmap_y(&self, y: f32) -> f32 {
        ((self.t + self.h - y) / self.h).clamp(0.0, 1.0) * S_MAX
    }
    fn contains(&self, p: Point) -> bool {
        p.x >= self.l && p.x <= self.l + self.w && p.y >= self.t && p.y <= self.t + self.h
    }
    fn bottom(&self) -> f32 {
        self.t + self.h
    }
}

pub struct CurveEditor {
    pub pal: Pal,
    /// 本次构建时绑定的目标曲线：拖拽/插入消息带上它，避免拖拽过程中切换曲线或合并开关导致 index 写错曲线
    pub which: CurveWhich,
    /// 按温度升序排列的 (温度, 转速)
    pub pts: Vec<(f32, f32)>,
    pub color: Color,
    pub fill: Color,
    /// 自适应学习后的等效曲线（橙色虚线）
    pub overlay: Vec<(f32, f32)>,
    pub overlay_color: Color,
    pub show_learned: bool,
    /// 目标温度带
    pub band: Option<(f32, f32)>,
    pub band_color: Color,
    /// 当前温度竖线
    pub vline: Option<f32>,
    pub vline_color: Color,
    /// 实时运行点 (当前温度 °C, 当前风扇转速 RPM)；无效为 None
    pub live: Option<(f32, f32)>,
    pub live_color: Color,
    /// 当前选中节点下标（按温度升序，与 pts 一致）；由参数栏点击/画布点击共同维护
    pub selected: Option<usize>,
}

#[derive(Default)]
pub struct CurveState {
    cache: canvas::Cache,
    hash: Cell<u64>,
    drag: Option<usize>,
    hover_node: Option<usize>,
    cursor: Option<Point>,
    hover_temp: Option<i32>,
    last_click: Option<(Instant, Point)>,
}

impl CurveEditor {
    fn hit(&self, pos: Point, pl: &Plot) -> Option<usize> {
        let mut best: Option<(usize, f32)> = None;
        for (i, &(t, s)) in self.pts.iter().enumerate() {
            let p = Point::new(pl.x(t), pl.y(s));
            let d = p.distance(pos);
            if d <= HIT_R && best.map(|(_, bd)| d < bd).unwrap_or(true) {
                best = Some((i, d));
            }
        }
        best.map(|(i, _)| i)
    }

    fn drag_values(&self, pos: Point, idx: usize, pl: &Plot) -> (i32, i32) {
        let raw_t = pl.unmap_x(pos.x);
        let raw_s = pl.unmap_y(pos.y);
        let mut t = raw_t.round() as i32;
        let s = ((raw_s / 10.0).round() * 10.0) as i32;
        let n = self.pts.len();
        let lo = if idx == 0 { T_MIN as i32 } else { (self.pts[idx - 1].0 as i32 + 1).min(T_MAX as i32) };
        let hi = if idx + 1 >= n { T_MAX as i32 } else { (self.pts[idx + 1].0 as i32 - 1).max(lo) };
        t = t.clamp(lo, hi.max(lo));
        (t, s.clamp(0, S_MAX as i32))
    }

    fn hover_temp_at(&self, pos: Point, pl: &Plot) -> Option<i32> {
        if !pl.contains(pos) {
            return None;
        }
        Some(pl.unmap_x(pos.x).round().clamp(T_MIN, T_MAX) as i32)
    }
}

fn hash_str(mut h: u64, s: &str) -> u64 {
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn hash_color(mut h: u64, c: Color) -> u64 {
    for v in [c.r, c.g, c.b, c.a] {
        h ^= v.to_bits() as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn interp(pts: &[(f32, f32)], t: f32) -> f32 {
    if pts.is_empty() {
        return 0.0;
    }
    if t <= pts[0].0 {
        return pts[0].1;
    }
    let last = pts[pts.len() - 1];
    if t >= last.0 {
        return last.1;
    }
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if t >= a.0 && t <= b.0 {
            let r = (t - a.0) / (b.0 - a.0).max(0.001);
            return a.1 + (b.1 - a.1) * r;
        }
    }
    last.1
}

/// 估算单行文本宽度（中文按 1em，ASCII 按 ~0.56em）
fn text_w(s: &str, size: f32) -> f32 {
    s.chars().map(|c| if (c as u32) >= 0x2E80 { size } else { size * 0.56 }).sum()
}

fn fill_text(frame: &mut canvas::Frame, s: impl Into<String>, pos: Point, size: f32, color: Color, ax: TextAlign, ay: VAlign) {
    frame.fill_text(Text {
        content: s.into(),
        position: pos,
        color,
        size: size.into(),
        align_x: ax,
        align_y: ay,
        ..Default::default()
    });
}

fn dot(frame: &mut canvas::Frame, p: Point, color: Color, r: f32) {
    frame.fill(&Path::circle(p, r + 1.5), Color::WHITE);
    frame.fill(&Path::circle(p, r), color);
}

impl CurveEditor {
    fn draw_static(&self, frame: &mut canvas::Frame, w: f32, h: f32) {
        let pl = Plot::new(w, h);
        let pal = self.pal;
        let grid = mix(pal.panel, pal.text, 0.10);
        let axis = pal.dim;

        // 网格 + 刻度标签
        for i in 0..=4 {
            let tv = T_MIN + (T_MAX - T_MIN) * i as f32 / 4.0;
            let x = pl.x(tv);
            frame.fill_rectangle(Point::new(x - 0.5, pl.t), Size::new(1.0, pl.h), grid);
            let axl = if i == 0 { TextAlign::Left } else if i == 4 { TextAlign::Right } else { TextAlign::Center };
            fill_text(frame, format!("{:.0}°C", tv), Point::new(x, pl.bottom() + 11.0), 10.0, axis, axl, VAlign::Center);
        }
        for i in 0..=4 {
            let sv = S_MAX * (4 - i) as f32 / 4.0;
            let y = pl.y(sv);
            frame.fill_rectangle(Point::new(pl.l, y - 0.5), Size::new(pl.w, 1.0), grid);
            fill_text(frame, format!("{:.0}", sv), Point::new(pl.l - 7.0, y), 10.0, axis, TextAlign::Right, VAlign::Center);
        }
        // 轴标题
        fill_text(frame, "RPM", Point::new(pl.l, pl.t - 2.0), 9.0, axis, TextAlign::Left, VAlign::Bottom);

        // 目标温度带
        if let Some((a, b)) = self.band {
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            let x1 = pl.x(lo);
            let x2 = pl.x(hi);
            if x2 > x1 {
                frame.fill_rectangle(Point::new(x1, pl.t), Size::new(x2 - x1, pl.h), self.band_color);
                let edge = Stroke {
                    style: Style::Solid(self.band_color.scale_alpha(2.2)),
                    width: 1.0,
                    line_dash: LineDash { segments: &[4.0, 4.0], offset: 0 },
                    ..Default::default()
                };
                frame.stroke(&Path::line(Point::new(x1, pl.t), Point::new(x1, pl.bottom())), edge);
                frame.stroke(&Path::line(Point::new(x2, pl.t), Point::new(x2, pl.bottom())), edge);
            }
        }

        // 当前温度竖线已移到 draw_dynamic：温度每秒变化不再击穿静态层缓存（网格/曲线/节点不重绘）

        // 曲线面积 + 折线
        if self.pts.len() >= 2 {
            let line = Path::new(|b| {
                b.move_to(Point::new(pl.x(self.pts[0].0), pl.y(self.pts[0].1)));
                for &(t, s) in &self.pts[1..] {
                    b.line_to(Point::new(pl.x(t), pl.y(s)));
                }
            });
            let base = pl.bottom();
            let area = Path::new(|b| {
                let first = self.pts[0];
                let last = self.pts[self.pts.len() - 1];
                b.move_to(Point::new(pl.x(first.0), base));
                b.line_to(Point::new(pl.x(first.0), pl.y(first.1)));
                for &(t, s) in &self.pts[1..] {
                    b.line_to(Point::new(pl.x(t), pl.y(s)));
                }
                b.line_to(Point::new(pl.x(last.0), base));
                b.close();
            });
            frame.fill(&area, self.fill);
            frame.stroke(
                &line,
                Stroke::default().with_color(self.color).with_width(2.5).with_line_join(LineJoin::Round),
            );
        }

        // 自适应学习后的等效曲线
        if self.show_learned && self.overlay.len() >= 2 {
            let line = Path::new(|b| {
                b.move_to(Point::new(pl.x(self.overlay[0].0), pl.y(self.overlay[0].1)));
                for &(t, s) in &self.overlay[1..] {
                    b.line_to(Point::new(pl.x(t), pl.y(s)));
                }
            });
            let dash = Stroke {
                style: Style::Solid(self.overlay_color),
                width: 2.2,
                line_join: LineJoin::Round,
                line_dash: LineDash { segments: &[7.0, 4.0], offset: 0 },
                ..Default::default()
            };
            frame.stroke(&line, dash);
        }

        // 节点（选中态与悬停/临时高亮区分：选中节点常驻外光环 + 粗描边 + 更大实心圆）
        for (i, &(t, s)) in self.pts.iter().enumerate() {
            let p = Point::new(pl.x(t), pl.y(s));
            let sel = self.selected == Some(i);
            if sel {
                frame.fill(&Path::circle(p, 14.0), self.color.scale_alpha(0.16));
                frame.stroke(
                    &Path::circle(p, 10.5),
                    Stroke { style: Style::Solid(self.color), width: 2.4, ..Default::default() },
                );
            }
            let r = if sel { 6.2 } else { 5.0 };
            frame.fill(&Path::circle(p, 6.8), self.color.scale_alpha(0.18));
            frame.fill(&Path::circle(p, r), self.color);
            frame.stroke(
                &Path::circle(p, r),
                Stroke { style: Style::Solid(Color::WHITE), width: if sel { 2.0 } else { 1.5 }, ..Default::default() },
            );
        }

    }

    fn draw_dynamic(&self, frame: &mut canvas::Frame, state: &CurveState, w: f32, h: f32) {
        let pl = Plot::new(w, h);
        let pal = self.pal;

        // 当前温度竖线（每秒随温度变化，放动态层避免静态层重绘）
        if let Some(t) = self.vline {
            if (T_MIN..=T_MAX).contains(&t) {
                let x = pl.x(t);
                let st = Stroke {
                    style: Style::Solid(self.vline_color),
                    width: 1.4,
                    line_dash: LineDash { segments: &[4.0, 3.0], offset: 0 },
                    ..Default::default()
                };
                frame.stroke(&Path::line(Point::new(x, pl.t), Point::new(x, pl.bottom())), st);
                let txt = format!("当前 {:.0}°C", t);
                let bw = text_w(&txt, 10.0) + 12.0;
                let bx = (x - bw / 2.0).clamp(pl.l, w - bw - 2.0);
                let by = pl.t + 2.0;
                frame.fill(&Path::rounded_rectangle(Point::new(bx, by), Size::new(bw, 16.0), 4.0.into()), self.vline_color);
                fill_text(frame, txt, Point::new(bx + bw / 2.0, by + 8.0), 10.0, Color::WHITE, TextAlign::Center, VAlign::Center);
            }
        }

        // 实时运行点（当前温度 × 当前实际转速）：水平虚线引导 + 光点标记 + 胶囊标签
        // 画在曲线与节点之上，避免被选中光环 / 学习曲线遮挡
        if let Some((lt, ls)) = self.live {
            if (T_MIN..=T_MAX).contains(&lt) && (0.0..=S_MAX).contains(&ls) {
                let lc = self.live_color;
                let lp = Point::new(pl.x(lt), pl.y(ls));
                // 1) 水平引导虚线：绘图区左边 → 运行点
                let guide = Stroke {
                    style: Style::Solid(lc.scale_alpha(0.55)),
                    width: 1.2,
                    line_dash: LineDash { segments: &[3.0, 3.0], offset: 0 },
                    ..Default::default()
                };
                frame.stroke(&Path::line(Point::new(pl.l, lp.y), lp), guide);
                // 2) 光晕圆 + 外环 + 白色实心内点
                frame.fill(&Path::circle(lp, 11.0), lc.scale_alpha(0.18));
                frame.stroke(
                    &Path::circle(lp, 6.0),
                    Stroke { style: Style::Solid(lc), width: 2.0, ..Default::default() },
                );
                frame.fill(&Path::circle(lp, 3.5), Color::WHITE);
                // 3) 胶囊标签：默认右上方；右侧越界改放左侧，上方越界改放下方，始终夹在绘图区内
                let txt = format!("运行点 {:.0}°C · {:.0} RPM", lt, ls);
                let bw = text_w(&txt, 10.5) + 14.0;
                let bh = 18.0;
                let gap = 12.0;
                let bx = if lp.x + gap + bw <= pl.l + pl.w {
                    lp.x + gap
                } else {
                    (lp.x - gap - bw).max(pl.l)
                };
                let by = if lp.y - gap - bh >= pl.t { lp.y - gap - bh } else { lp.y + gap };
                let by = by.clamp(pl.t, (pl.bottom() - bh).max(pl.t));
                frame.fill(&Path::rounded_rectangle(Point::new(bx, by), Size::new(bw, bh), 9.0.into()), pal.panel.scale_alpha(0.96));
                frame.stroke(
                    &Path::rounded_rectangle(Point::new(bx, by), Size::new(bw, bh), 9.0.into()),
                    Stroke { style: Style::Solid(lc.scale_alpha(0.85)), width: 1.0, ..Default::default() },
                );
                fill_text(frame, txt, Point::new(bx + bw / 2.0, by + bh / 2.0), 10.5, pal.text, TextAlign::Center, VAlign::Center);
            }
        }


        // 选中 / 悬停 / 拖拽节点高亮
        if let Some(idx) = state.drag.or(state.hover_node) {
            if let Some(&(t, s)) = self.pts.get(idx) {
                let p = Point::new(pl.x(t), pl.y(s));
                let dragging = state.drag.is_some();
                frame.stroke(
                    &Path::circle(p, 9.5),
                    Stroke {
                        style: Style::Solid(self.color.scale_alpha(if dragging { 0.95 } else { 0.5 })),
                        width: 2.0,
                        ..Default::default()
                    },
                );
                frame.fill(&Path::circle(p, 6.2), self.color);
                frame.fill(&Path::circle(p, 2.2), Color::WHITE);
                if dragging {
                    let txt = format!("{}°C / {} RPM", t.round() as i32, s.round() as i32);
                    let bw = text_w(&txt, 11.0) + 16.0;
                    let bx = (p.x - bw / 2.0).clamp(pl.l, w - bw - 4.0);
                    let by = if p.y - 36.0 > 2.0 { p.y - 36.0 } else { p.y + 14.0 };
                    frame.fill(&Path::rounded_rectangle(Point::new(bx, by), Size::new(bw, 22.0), 6.0.into()), pal.panel.scale_alpha(0.97));
                    frame.stroke(
                        &Path::rounded_rectangle(Point::new(bx, by), Size::new(bw, 22.0), 6.0.into()),
                        Stroke { style: Style::Solid(self.color), width: 1.0, ..Default::default() },
                    );
                    fill_text(frame, txt, Point::new(bx + bw / 2.0, by + 11.0), 11.0, pal.text, TextAlign::Center, VAlign::Center);
                }
            }
        }

        // 悬停参考线与读数
        if state.drag.is_none() {
            if let (Some(t), Some(cur)) = (state.hover_temp, state.cursor) {
                let tf = t as f32;
                let x = pl.x(tf);
                let guide = Stroke {
                    style: Style::Solid(pal.dim.scale_alpha(0.7)),
                    width: 1.0,
                    line_dash: LineDash { segments: &[2.0, 3.0], offset: 0 },
                    ..Default::default()
                };
                frame.stroke(&Path::line(Point::new(x, pl.t), Point::new(x, pl.bottom())), guide);

                let base = interp(&self.pts, tf).round();
                dot(frame, Point::new(x, pl.y(base)), self.color, 4.0);
                let learned = if self.show_learned { Some(interp(&self.overlay, tf).round()) } else { None };
                if let Some(lv) = learned {
                    dot(frame, Point::new(x, pl.y(lv)), self.overlay_color, 3.6);
                }

                // tooltip 跟随主题：浅色白底深字、深色深底浅字；学习曲线橙色按底色微调保证对比度
                let tip_bg = pal.panel.scale_alpha(0.97);
                let tip_border = if pal.dark {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.16)
                } else {
                    Color::from_rgba(0.06, 0.09, 0.16, 0.12)
                };
                let tip_shadow = Color::from_rgba(0.0, 0.0, 0.0, if pal.dark { 0.35 } else { 0.08 });
                let tip_learn = if pal.dark {
                    mix(self.overlay_color, Color::WHITE, 0.30)
                } else {
                    mix(self.overlay_color, pal.text, 0.35)
                };
                let base_c = if pal.dark { Color::from_rgb8(0xd8, 0xde, 0xea) } else { pal.text };
                // tooltip
                let mut rows: Vec<(String, String, Color)> = Vec::new();
                if let Some(lv) = learned {
                    let delta = lv - base;
                    rows.push(("基础曲线".into(), format!("{base:.0} RPM"), base_c));
                    rows.push(("学习曲线".into(), format!("{lv:.0} RPM"), tip_learn));
                    if delta.abs() >= 1.0 {
                        let dc = if delta > 0.0 { pal.danger } else { pal.ok };
                        rows.push(("学习修正".into(), format!("{delta:+.0} RPM"), dc));
                    }
                } else {
                    rows.push(("基础曲线".into(), format!("{base:.0} RPM"), base_c));
                }
                let title = format!("温度 {}°C", t);
                let mut bw = text_w(&title, 11.0) + 24.0;
                for (l, v, _) in &rows {
                    bw = bw.max(text_w(l, 10.5) + text_w(v, 10.5) + 44.0);
                }
                let bh = 26.0 + rows.len() as f32 * 18.0 + 8.0;
                let tx = if cur.x + 14.0 + bw > w - 4.0 { cur.x - bw - 12.0 } else { cur.x + 14.0 };
                let tx = tx.clamp(2.0, (w - bw - 2.0).max(2.0));
                let ty = (cur.y - bh / 2.0).clamp(pl.t + 2.0, (pl.bottom() - bh - 2.0).max(pl.t + 2.0));
                // 柔和投影 + 圆角卡片背景 + 细边框
                frame.fill(&Path::rounded_rectangle(Point::new(tx, ty + 3.0), Size::new(bw, bh), 8.0.into()), tip_shadow);
                frame.fill(&Path::rounded_rectangle(Point::new(tx, ty), Size::new(bw, bh), 8.0.into()), tip_bg);
                frame.stroke(
                    &Path::rounded_rectangle(Point::new(tx, ty), Size::new(bw, bh), 8.0.into()),
                    Stroke { style: Style::Solid(tip_border), width: 1.0, ..Default::default() },
                );
                fill_text(frame, title, Point::new(tx + 12.0, ty + 14.0), 11.0, pal.text, TextAlign::Left, VAlign::Center);
                let mut ry = ty + 32.0;
                for (l, v, c) in &rows {
                    fill_text(frame, l.as_str(), Point::new(tx + 12.0, ry), 10.5, pal.dim, TextAlign::Left, VAlign::Center);
                    fill_text(frame, v.as_str(), Point::new(tx + bw - 12.0, ry), 10.5, *c, TextAlign::Right, VAlign::Center);
                    ry += 18.0;
                }
            }
        }
    }
}

impl Program<Msg> for CurveEditor {
    type State = CurveState;

    fn update(
        &self,
        state: &mut CurveState,
        event: &CanvasEvent,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<CanvasAction<Msg>> {
        let CanvasEvent::Mouse(mev) = event else { return None };
        let pl = Plot::new(bounds.width, bounds.height);
        match mev {
            mouse::Event::CursorMoved { .. } => {
                let Some(pos) = cursor.position_in(bounds) else { return None };
                state.cursor = Some(pos);
                if let Some(idx) = state.drag {
                    if idx < self.pts.len() {
                        let (t, s) = self.drag_values(pos, idx, &pl);
                        let cur = self.pts[idx];
                        if (cur.0 - t as f32).abs() > 0.5 || (cur.1 - s as f32).abs() > 5.0 {
                            return Some(
                                CanvasAction::publish(Msg::FcMove { which: self.which, idx, temp: t, speed: s }).and_capture(),
                            );
                        }
                    }
                    return Some(CanvasAction::request_redraw().and_capture());
                }
                let hn = self.hit(pos, &pl);
                let ht = self.hover_temp_at(pos, &pl);
                let changed = hn != state.hover_node || ht != state.hover_temp;
                state.hover_node = hn;
                state.hover_temp = ht;
                if changed { Some(CanvasAction::request_redraw()) } else { None }
            }
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                let Some(pos) = cursor.position_in(bounds) else { return None };
                state.cursor = Some(pos);
                if let Some(idx) = self.hit(pos, &pl) {
                    state.drag = Some(idx);
                    state.hover_node = Some(idx);
                    state.last_click = None;
                    // 点击节点即选中：通知参数栏显示该节点精确温度 / 转速（publish 自带重绘）
                    return Some(CanvasAction::publish(Msg::FcNodeSel(Some(idx))).and_capture());
                }
                let now = Instant::now();
                let dbl = state
                    .last_click
                    .map(|(t, p)| now.duration_since(t).as_millis() < 420 && p.distance(pos) < 8.0)
                    .unwrap_or(false);
                if dbl {
                    state.last_click = None;
                    if pl.contains(pos) {
                        let t = pl.unmap_x(pos.x).round().clamp(T_MIN, T_MAX) as i32;
                        let s = ((pl.unmap_y(pos.y) / 10.0).round() * 10.0) as i32;
                        return Some(
                            CanvasAction::publish(Msg::FcInsert { which: self.which, temp: t, speed: s }).and_capture(),
                        );
                    }
                    // 双击落在坐标轴/绘图区外：等同点击空白处，取消选中
                    return Some(CanvasAction::publish(Msg::FcNodeSel(None)).and_capture());
                }
                state.last_click = Some((now, pos));
                // 单击空白处（非双击添加）：取消选中节点
                Some(CanvasAction::publish(Msg::FcNodeSel(None)).and_capture())
            }
            mouse::Event::ButtonPressed(mouse::Button::Right) => {
                let pos = cursor.position_in(bounds)?;
                if let Some(idx) = self.hit(pos, &pl) {
                    if self.pts.len() > 2 {
                        state.last_click = None;
                        return Some(CanvasAction::publish(Msg::FcDel(idx)).and_capture());
                    }
                }
                None
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) => {
                if state.drag.take().is_some() {
                    return Some(CanvasAction::request_redraw().and_capture());
                }
                None
            }
            mouse::Event::CursorLeft => {
                // 拖拽中鼠标移出画布（松手发生在画布外时收不到 ButtonReleased）：
                // 以最后一次在画布内的光标位置（钳制到绘图区）算出最终值并提交，避免丢失最后一段拖拽 / 卡在拖拽态
                let was_dragging = state.drag.is_some();
                let mut publish: Option<Msg> = None;
                if let Some(idx) = state.drag.take() {
                    if idx < self.pts.len() {
                        if let Some(cur) = state.cursor {
                            let pos = Point::new(cur.x.clamp(pl.l, pl.l + pl.w), cur.y.clamp(pl.t, pl.t + pl.h));
                            let (t, s) = self.drag_values(pos, idx, &pl);
                            let cur_v = self.pts[idx];
                            if (cur_v.0 - t as f32).abs() > 0.5 || (cur_v.1 - s as f32).abs() > 5.0 {
                                publish = Some(Msg::FcMove { which: self.which, idx, temp: t, speed: s });
                            }
                        }
                    }
                }
                let had = was_dragging | state.hover_node.take().is_some() | state.hover_temp.take().is_some();
                state.cursor = None;
                if let Some(m) = publish {
                    return Some(CanvasAction::publish(m).and_capture());
                }
                if had { Some(CanvasAction::request_redraw()) } else { None }
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &CurveState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry<Renderer>> {
        let mut hh = 0xcbf29ce484222325u64;
        for &(t, s) in &self.pts {
            hh ^= (t.to_bits() as u64).wrapping_mul(0x9E3779B97F4A7C15);
            hh = hh.rotate_left(11) ^ (s.to_bits() as u64);
        }
        for &(t, s) in &self.overlay {
            hh ^= (t.to_bits() as u64).wrapping_mul(0x9E3779B97F4A7C15);
            hh = hh.rotate_left(7) ^ (s.to_bits() as u64);
        }
        if let Some((a, b)) = self.band {
            hh = hh.rotate_left(5) ^ a.to_bits() as u64 ^ (b.to_bits() as u64).rotate_left(17);
        }
        // vline（当前温度竖线）已移至动态层，不进静态缓存哈希
        hh = hh.wrapping_mul(31) ^ u64::from(self.show_learned);
        // 选中节点画在静态层上：下标变化必须让缓存失效（+1 区分 None 与 Some(0)）
        hh = hh.rotate_left(13) ^ u64::from(self.selected.map(|i| i as u32 + 1).unwrap_or(0));
        hh = hash_color(hh, self.color);
        hh = hash_color(hh, self.fill);
        hh = hash_color(hh, self.overlay_color);
        hh = hash_color(hh, self.band_color);
        hh = hash_color(hh, self.vline_color);
        hh = hash_color(hh, self.live_color);
        hh = hash_color(hh, self.pal.panel);
        hh = hash_color(hh, self.pal.text);
        hh = hash_color(hh, self.pal.dim);
        let _ = hash_str(hh, "curve");
        if state.hash.get() != hh {
            state.cache.clear();
            state.hash.set(hh);
        }
        let w = bounds.width;
        let h = bounds.height;
        let base = state.cache.draw(renderer, bounds.size(), |frame| {
            self.draw_static(frame, w, h);
        });
        let mut dynamic = canvas::Frame::new(renderer, bounds.size());
        self.draw_dynamic(&mut dynamic, state, w, h);
        vec![base, dynamic.into_geometry()]
    }

    fn mouse_interaction(&self, state: &CurveState, bounds: Rectangle, cursor: mouse::Cursor) -> mouse::Interaction {
        if state.drag.is_some() {
            mouse::Interaction::Grabbing
        } else if state.hover_node.is_some() {
            mouse::Interaction::Pointer
        } else if cursor.is_over(bounds) {
            mouse::Interaction::Crosshair
        } else {
            mouse::Interaction::default()
        }
    }
}

pub fn curve_editor(c: CurveEditor, height: f32) -> iced::Element<'static, Msg> {
    canvas::Canvas::new(c).width(Length::Fill).height(Length::Fixed(height)).into()
}
