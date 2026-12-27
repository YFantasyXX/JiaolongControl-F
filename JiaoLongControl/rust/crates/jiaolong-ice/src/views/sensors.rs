//! 传感器页：温度预警（读数/阈值/历史）、传感器明细、逐核、扩展传感器、内存/磁盘、遥测、电池历史。

use iced::widget::{Space, column, row, text};
use iced::{Alignment, Length};
use serde_json::{Value, json};

use crate::app::{Act, App, Msg};
use crate::chart::xy;
use crate::jcfg as J;
use crate::ui::*;
use crate::views::{cols2, scroll_col, two};

fn alert_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let st = &app.alert_state;
    let readings: &[Value] = st.get("Readings").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
    let limits = st.get("Limits").unwrap_or(&Value::Null);
    let fallback = |k: &str, d: i32| -> i32 {
        let v = J::iv(&limits, k);
        if v > 0 { v } else { d }
    };
    let status_color = |s: &str| match s {
        "alert" => pal.danger,
        "warn" => pal.warn,
        "na" => pal.dim,
        _ => pal.ok,
    };
    let status_text = |s: &str| match s {
        "alert" => "超限",
        "warn" => "接近阈值",
        "na" => "无数据",
        _ => "正常",
    };

    let mut items: Vec<El<'a>> = vec![row![
        section_title(pal, "温度预警", pal.accent),
        Space::new().width(Length::Fill),
        badge(
            pal,
            if J::b(&app.cfg, "TempAlert.Enabled") { "已启用" } else { "已停用" },
            if J::b(&app.cfg, "TempAlert.Enabled") { pal.ok } else { pal.dim },
        ),
    ]
    .align_y(Alignment::Center)
    .into()];

    if readings.is_empty() {
        let defs = [
            ("cpu", "CPU 核心", fallback("CpuLimit", 95)),
            ("gpu", "GPU 核心", fallback("GpuLimit", 87)),
            ("vrm", "VRM 供电 (VDDCR_VDD)", fallback("VrmLimit", 95)),
            ("ssd", "硬盘 (SSD)", fallback("SsdLimit", 80)),
        ];
        let mut r = row![].spacing(10);
        for (_, label, lim) in defs {
            r = r.push(reading_tile(pal, label, 0.0, lim, "na", pal.dim, "无数据"));
        }
        items.push(r.into());
    } else {
        let mut r = row![].spacing(10);
        for rd in readings {
            let label = J::s(rd, "Label");
            let val = J::f(rd, "Value");
            let lim = J::iv(rd, "Limit");
            let status = J::s(rd, "Status");
            r = r.push(reading_tile(
                pal,
                &label,
                val,
                lim,
                &status,
                status_color(&status),
                status_text(&status),
            ));
        }
        items.push(r.into());
    }

    items.push(gap(4.0));
    items.push(toggle(pal, J::b(&app.cfg, "TempAlert.Enabled"), "启用温度预警", Msg::Cfg("TempAlert.Enabled".to_string(), json!(!J::b(&app.cfg, "TempAlert.Enabled")))).into());
    items.push(toggle(pal, J::b(&app.cfg, "TempAlert.OsdEnabled"), "预警时显示 OSD 提示", Msg::Cfg("TempAlert.OsdEnabled".to_string(), json!(!J::b(&app.cfg, "TempAlert.OsdEnabled")))).into());
    items.push(slider_row(pal, "CPU 预警阈值", 40, 130, J::iv(&app.cfg, "TempAlert.CpuLimit"), 1, "°C", |v| Msg::Cfg("TempAlert.CpuLimit".to_string(), json!(v))).into());
    items.push(slider_row(pal, "GPU 预警阈值", 40, 130, J::iv(&app.cfg, "TempAlert.GpuLimit"), 1, "°C", |v| Msg::Cfg("TempAlert.GpuLimit".to_string(), json!(v))).into());
    items.push(slider_row(pal, "VRM 预警阈值", 40, 130, J::iv(&app.cfg, "TempAlert.VrmLimit"), 1, "°C", |v| Msg::Cfg("TempAlert.VrmLimit".to_string(), json!(v))).into());
    items.push(slider_row(pal, "SSD 预警阈值", 40, 130, J::iv(&app.cfg, "TempAlert.SsdLimit"), 1, "°C", |v| Msg::Cfg("TempAlert.SsdLimit".to_string(), json!(v))).into());
    items.push(slider_row(pal, "恢复回差", 0, 20, J::iv(&app.cfg, "TempAlert.Hysteresis"), 1, "°C", |v| Msg::Cfg("TempAlert.Hysteresis".to_string(), json!(v))).into());

    // 预警历史
    let hist: &[Value] = st.get("History").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
    items.push(gap(6.0));
    items.push(row![
        text(format!("预警历史（{}）", hist.len())).size(12).color(pal.text),
        Space::new().width(Length::Fill),
        btn(pal, "导出 CSV", Msg::Act(Act::Call { method: "TempAlert.ExportCsv", params: json!({}) })),
        Space::new().width(6),
        btn_danger(pal, "清空历史", Msg::ModalOpen(crate::app::Modal::Confirm(crate::app::ConfirmKind::ClearAlertHistory))),
    ]
    .align_y(Alignment::Center)
    .into());
    let mut rows: Vec<El<'a>> = hist.iter().rev().take(12).map(|h| {
        let label = J::s(h, "Label");
        let lim = J::f(h, "Limit");
        let peak = J::f(h, "Peak");
        let started = h.get("StartedAt").and_then(Value::as_i64).unwrap_or(0);
        let ended = h.get("EndedAt").and_then(Value::as_i64).unwrap_or(0);
        let state = if ended > 0 {
            format!("已结束 · 持续 {}", fmt_dur_ms(ended - started))
        } else {
            "进行中".to_string()
        };
        desc(
            pal,
            format!("{} · {} · 峰值 {:.0}°C（阈值 {:.0}°C）· {} · {}", label, fmt_time_ms(started), peak, lim, state, fmt_time_ms(ended.max(started))),
        )
        .into()
    }).collect();
    if rows.is_empty() {
        rows.push(desc(pal, "暂无预警记录").into());
    }
    items.extend(rows);
    card(pal, column(items).spacing(7).width(Length::Fill))
}

fn reading_tile<'a>(pal: Pal, label: &str, val: f64, limit: i32, _st: &str, col: iced::Color, st_text: &str) -> El<'a> {
    let valid = val > 0.0 && val < 150.0;
    let border = if valid { col } else { pal.border };
    container_col(
        pal,
        border,
        column![
            text(label.to_string()).size(11).color(pal.sub),
            row![
                text(if valid { format!("{:.0}", val) } else { "—".to_string() }).size(22).color(if valid { col } else { pal.dim }),
                text(format!("°C / {}°C", limit)).size(10).color(pal.dim),
            ]
            .align_y(Alignment::End)
            .spacing(4),
            text(st_text.to_string()).size(10).color(pal.dim),
        ]
        .spacing(3),
    )
}

fn container_col<'a>(pal: Pal, border: iced::Color, content: impl Into<El<'a>>) -> El<'a> {
    use iced::widget::container;
    container(content)
        .padding(12)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(pal.panel_hi.into()),
            border: iced::Border { color: border, width: 1.0, radius: 10.0.into() },
            ..Default::default()
        })
        .into()
}

fn detail_cards<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let s = &app.snap;
    let f = |v: f64| -> String {
        if v > 0.0 && v < 150.0 { format!("{v:.1} °C") } else { "—".to_string() }
    };
    let cpu = card(
        pal,
        column![
            h1(pal, "CPU 传感器明细"),
            kv(pal, "封装温度", if s.cpu_temp > 0.0 && s.cpu_temp < 150.0 { format!("{:.1} °C", s.cpu_temp) } else { "—".to_string() }),
            kv(pal, "温度来源", if s.cpu_temp_source.is_empty() { "—".to_string() } else { s.cpu_temp_source.clone() }),
            kv(pal, "Tctl / Tdie", if s.tctl > 0.0 && s.tctl < 150.0 { format!("{:.1} °C", s.tctl) } else { "—".to_string() }),
            kv(pal, "CCD1 / CCD2", if s.ccd1 > 0.0 || s.ccd2 > 0.0 { format!("{} / {}", f(s.ccd1), f(s.ccd2)) } else { "—".to_string() }),
            kv(pal, "最高核心温度", if s.cpu_max_core_temp > 0.0 { format!("{:.0} °C", s.cpu_max_core_temp) } else { "—".to_string() }),
            kv(pal, "EC TSR6/7/8/9", format!("{} / {} / {} / {}", f(s.ec_tsr[0]), f(s.ec_tsr[1]), f(s.ec_tsr[2]), f(s.ec_tsr[3]))),
            kv(pal, "EC TSR2/3/4/5（低段）", format!("{} / {} / {} / {}", f(s.ec_tsr_aux[0]), f(s.ec_tsr_aux[1]), f(s.ec_tsr_aux[2]), f(s.ec_tsr_aux[3]))),
            kv(pal, "EC 温度计 (方法 22 · TSR6 失效时备用)", f(s.ec_cpu_thermometer)),
            kv(pal, "VRM VDD / SOC / MISC", format!("{} / {} / {}", f(s.vrm_vdd), f(s.vrm_soc), f(s.vrm_misc))),
            kv(pal, "VRM 表版本", if s.vrm_table_version.is_empty() { "—".to_string() } else { s.vrm_table_version.clone() }),
            kv(
                pal,
                "Vcore / Max VID",
                format!(
                    "{} / {}",
                    if s.vcore > 0.0 { format!("{:.3} V", s.vcore) } else { "—".to_string() },
                    if s.max_vid > 0.0 { format!("{:.3} V", s.max_vid) } else { "—".to_string() },
                ),
            ),
            kv(pal, "SoC 电压", format!("{:.3} V", s.soc_voltage)),
            kv(pal, "最大核心频率", format!("{:.0} MHz", s.max_core_clock)),
            kv(pal, "核心 / 线程", format!("{} / {}", s.cpu_cores, s.cpu_threads)),
            kv(pal, "基频", format!("{:.0} MHz", s.cpu_base_freq)),
        ]
        .spacing(6)
        .width(Length::Fill),
    );
    let gpu = card(
        pal,
        column![
            h1(pal, "GPU 传感器明细"),
            kv(pal, "型号", s.gpu_name.clone()),
            kv(pal, "驱动", s.gpu_driver.clone()),
            kv(pal, "温度", format!("{} °C", temp_s(s.gpu_temp))),
            kv(pal, "功耗 / 上限", format!("{:.1} W / {:.0} W", s.gpu_power, s.gpu_power_limit)),
            kv(pal, "使用率 / 显存使用率", format!("{:.0}% / {:.0}%", s.gpu_util, s.gpu_mem_util)),
            kv(pal, "核心频率", format!("{:.0} MHz（最高 {:.0}）", s.gpu_core_clk, s.max_sm_mhz)),
            kv(pal, "显存频率", format!("{:.0} MHz（最高 {:.0}）", s.gpu_mem_clk, s.max_mem_mhz)),
            kv(pal, "显存占用", format!("{:.0} / {:.0} MiB（空闲 {:.0}）", s.gpu_mem_used, s.gpu_mem_total_mb, s.gpu_mem_free)),
            kv(pal, "风扇", format!("{} RPM / {}%", rpm_s(s.gpu_fan_rpm), pct_s(s.gpu_fan_pct))),
            kv(pal, "P-State", format!("P{}", s.gpu_pstate)),
            kv(pal, "PCIe", format!("Gen{} x{}", s.pcie_gen, s.pcie_width)),
            kv(pal, "节流原因", if s.gpu_throttle.is_empty() { "无".to_string() } else { s.gpu_throttle.clone() }),
            kv(pal, "显存位宽", s.gpu_bus_width.clone()),
        ]
        .spacing(6)
        .width(Length::Fill),
    );
    two(cpu, gpu)
}

fn cores_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let cores = &app.snap.cores;
    let mut col: Vec<El<'a>> = vec![h1(pal, "逐核传感器")];
    for c in cores {
        let temp_el: El<'a> = if c.temp > 0 {
            text(format!("{:>3} °C", c.temp)).size(11).color(if c.temp >= 90 { pal.danger } else { pal.sub }).into()
        } else {
            text("—").size(11).color(pal.dim).into()
        };
        col.push(
            row![
                text(format!("核心 {:>2}", c.index)).size(11).color(pal.dim).width(Length::Fixed(54.0)),
                text(format!("{:>4} MHz", c.clock)).size(11).color(pal.sub).width(Length::Fixed(74.0)),
                bar(pal, c.load.clamp(0, 100) as f32, 118.0),
                text(format!("{:>3}%", c.load)).size(11).color(pal.text).width(Length::Fixed(36.0)),
                temp_el,
            ]
            .align_y(Alignment::Center)
            .spacing(6)
            .into(),
        );
    }
    if cores.is_empty() {
        col.push(desc(pal, "等待数据…").into());
    }
    card(pal, column(col).spacing(5).width(Length::Fill))
}

fn hw_sensors_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let groups = &app.snap.hw_groups;
    let mut col: Vec<El<'a>> = vec![h1(pal, "扩展硬件传感器")];
    if groups.is_empty() {
        col.push(desc(pal, "当前没有扩展传感器数据（LHM 扩展项为空）").into());
    }
    for g in groups {
        col.push(text(format!("{} · {}", g.category, g.name)).size(12).color(pal.accent).into());
        for s in &g.sensors {
            let unit = match s.kind.as_str() {
                "Temperature" => "°C",
                "Power" => "W",
                "Voltage" => "V",
                "Clock" => "MHz",
                "Fan" => "RPM",
                "Load" | "Control" => "%",
                "Factor" => "x",
                _ => "",
            };
            let value_txt = if unit.is_empty() {
                format!("{:.2}", s.value)
            } else {
                format!("{:.2} {}", s.value, unit)
            };
            col.push(kv(pal, s.name.clone(), value_txt).into());
        }
    }
    card(pal, column(col).spacing(6).width(Length::Fill))
}

fn memory_disks_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let s = &app.snap;
    let mut col: Vec<El<'a>> = vec![h1(pal, "内存条与物理磁盘")];
    if s.modules.is_empty() {
        col.push(desc(pal, "未读取到内存条信息").into());
    }
    for m in &s.modules {
        col.push(kv(
            pal,
            format!("{} · {}", m.slot, m.kind),
            format!("{:.0} GB · {} MHz（配置 {} MHz）· {} {}", m.capacity_gb, m.speed_mhz, m.configured_mhz, m.manufacturer, m.part_number),
        ).into());
    }
    if s.phys_disks.is_empty() {
        col.push(desc(pal, "未读取到物理磁盘信息").into());
    }
    for d in &s.phys_disks {
        col.push(kv(pal, d.model.clone(), format!("{:.0} GB · {} · {}", d.size_gb, d.interface, d.media)).into());
    }
    card(pal, column(col).spacing(6).width(Length::Fill))
}

fn telemetry_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let tel = &app.telemetry;
    let samples: &[Value] = tel.get("Samples").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
    let total = tel.get("Total").and_then(Value::as_i64).unwrap_or(samples.len() as i64);
    let mut col: Vec<El<'a>> = vec![row![
        section_title(pal, "遥测记录", pal.ok),
        Space::new().width(Length::Fill),
        btn(pal, "导出 CSV", Msg::Act(Act::Call { method: "Telemetry.ExportCsv", params: json!({}) })),
        Space::new().width(6),
        btn(pal, "清空", Msg::Act(Act::Call { method: "Telemetry.Clear", params: json!({}) })),
    ]
    .align_y(Alignment::Center)
    .into()];
    col.push(toggle(
        pal,
        J::b(&app.cfg, "Telemetry.Enabled"),
        "启用后台遥测记录（内存环形缓冲）",
        Msg::Cfg("Telemetry.Enabled".to_string(), json!(!J::b(&app.cfg, "Telemetry.Enabled"))),
    ).into());
    col.push(slider_row(pal, "采样间隔", 1000, 10000, J::iv(&app.cfg, "Telemetry.IntervalMs"), 500, "ms", |v| Msg::Cfg("Telemetry.IntervalMs".to_string(), json!(v))).into());
    col.push(slider_row(pal, "最大采样点数", 100, 7200, J::iv(&app.cfg, "Telemetry.Capacity"), 100, "点", |v| Msg::Cfg("Telemetry.Capacity".to_string(), json!(v))).into());
    col.push(desc(pal, format!("缓冲点数：{}（当前返回 {} 点）", total, samples.len())).into());
    if samples.len() >= 2 {
        let cpu_t: Vec<(f32, f32)> = samples.iter().enumerate().map(|(i, s)| (i as f32, s.get("CpuTemp").and_then(Value::as_f64).unwrap_or(0.0) as f32)).collect();
        let gpu_t: Vec<(f32, f32)> = samples.iter().enumerate().map(|(i, s)| (i as f32, s.get("GpuTemp").and_then(Value::as_f64).unwrap_or(0.0) as f32)).collect();
        let xmax = (samples.len() - 1).max(1) as f32;
        let c1 = crate::chart::XYChart {
            pts: cpu_t,
            x_min: 0.0,
            x_max: xmax,
            y_min: 20.0,
            y_max: 105.0,
            color: pal.accent,
            fill: pal.accent.scale_alpha(0.15),
            grid: pal.grid,
            markers: false,
            zero_line: false,
            ..crate::chart::XYChart::new(Vec::new(), 0.0, 1.0, 0.0, 1.0, pal.accent, pal.accent, pal.grid).with_axes("#", "°C", pal.dim)
        };
        let c2 = crate::chart::XYChart {
            pts: gpu_t,
            x_min: 0.0,
            x_max: xmax,
            y_min: 20.0,
            y_max: 105.0,
            color: pal.warn,
            fill: pal.warn.scale_alpha(0.15),
            grid: pal.grid,
            markers: false,
            zero_line: false,
            ..crate::chart::XYChart::new(Vec::new(), 0.0, 1.0, 0.0, 1.0, pal.accent, pal.accent, pal.grid).with_axes("#", "°C", pal.dim)
        };
        col.push(text("CPU 温度（遥测采样点）").size(11).color(pal.sub).into());
        col.push(xy(c1, 88.0).into());
        col.push(text("GPU 温度（遥测采样点）").size(11).color(pal.sub).into());
        col.push(xy(c2, 88.0).into());
    } else {
        col.push(desc(pal, "采样数据不足，等待后台记录…").into());
    }
    card(pal, column(col).spacing(7).width(Length::Fill))
}

fn battery_history_card<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let hist = &app.bat_hist;
    let items: &[Value] = hist.get("Items").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
    let cap = hist.get("Capacity").and_then(Value::as_i64).unwrap_or(items.len() as i64);
    // 导出按钮只发消息，CSV 在点击时由 Msg::BatHistExport 懒生成（原先每帧 view 都拼一遍历史 CSV）
    let mut col: Vec<El<'a>> = vec![row![
        section_title(pal, "电池 / 供电历史", pal.warn),
        Space::new().width(Length::Fill),
        btn(pal, "导出 CSV", Msg::BatHistExport),
        Space::new().width(6),
        btn(pal, "刷新", Msg::Act(Act::Call { method: "Battery.GetBatteryHistory", params: json!({}) })),
        Space::new().width(6),
        btn_danger(pal, "清空历史", Msg::Act(Act::Call { method: "Battery.ClearBatteryHistory", params: json!({}) })),
    ]
    .align_y(Alignment::Center)
    .into()];
    col.push(desc(pal, format!("历史点数：{} / 容量 {}", items.len(), cap)).into());
    if items.len() >= 2 {
        let take = items.len().min(120);
        let pts: Vec<(f32, f32)> = items[items.len() - take..]
            .iter()
            .enumerate()
            .map(|(i, x)| (i as f32, x.get("Soc").and_then(Value::as_f64).unwrap_or(0.0) as f32))
            .collect();
        let chart = crate::chart::XYChart::new(
            pts,
            0.0,
            (take - 1).max(1) as f32,
            0.0,
            100.0,
            pal.warn,
            pal.warn.scale_alpha(0.15),
            pal.grid,
        )
        .with_axes("#", "%", pal.dim);
        col.push(xy(chart, 88.0).into());
        col.push(desc(pal, "电量 %（最近历史）").into());
        if let Some(last) = items.last() {
            col.push(kv(
                pal,
                "最近采样",
                format!(
                    "{} · {:.0}% · {} · {:.1} W",
                    last.get("Time").and_then(Value::as_str).unwrap_or(""),
                    last.get("Soc").and_then(Value::as_f64).unwrap_or(0.0),
                    if last.get("OnAc").and_then(Value::as_bool).unwrap_or(false) { "接通电源" } else { "电池" },
                    last.get("PowerW").and_then(Value::as_f64).unwrap_or(0.0),
                ),
            ).into());
        }
    } else {
        col.push(desc(pal, "暂无电池历史采样").into());
    }
    card(pal, column(col).spacing(7).width(Length::Fill))
}

pub fn view<'a>(app: &'a App, pal: Pal) -> El<'a> {
    let items: Vec<El<'a>> = vec![
        page_title(pal, "传感器", "温度预警 · 传感器明细 · 逐核监控 · 遥测与历史"),
        alert_card(app, pal),
        detail_cards(app, pal),
        cols2(
            vec![cores_card(app, pal), battery_history_card(app, pal)],
            vec![hw_sensors_card(app, pal), memory_disks_card(app, pal)],
        ),
        telemetry_card(app, pal),
    ];
    scroll_col(pal, items, 14.0)
}
