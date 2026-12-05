//! Compare panel (AC-007): two runs aligned at command start, numeric deltas, shared cursor.

use crate::state::compare::{Row, at, busiest_cpus, deltas, human_bytes, series, span};
use crate::ui::chart::{HoverHandler, LineChart, Series, nice_max};
use crate::ui::overview::{fmt_reading, percent, rate};
use capture::{Capture, Sample};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{prelude::FluentBuilder as _, *};
use std::time::Duration;

struct Metric {
    id: &'static str,
    title: &'static str,
    unit: &'static str,
    floor: f32,
    pick: fn(&Sample) -> Option<f32>,
}

const METRICS: [Metric; 4] = [
    Metric {
        id: "cmp-cpu",
        title: "Workload CPU",
        unit: "%",
        floor: 100.0,
        pick: |s| s.workload.cpu_percent.value(),
    },
    Metric {
        id: "cmp-memory",
        title: "Workload memory",
        unit: "MiB",
        floor: 1.0,
        pick: |s| {
            s.workload
                .memory_bytes
                .value()
                .map(|v| v as f32 / (1 << 20) as f32)
        },
    },
    Metric {
        id: "cmp-disk",
        title: "Workload disk write",
        unit: "MB/s",
        floor: 1.0,
        pick: |s| s.workload.disk_write.value().map(|v| (v / 1e6) as f32),
    },
    Metric {
        id: "cmp-host",
        title: "Host CPU",
        unit: "%",
        floor: 100.0,
        pick: |s| s.host_cpu.value(),
    },
];

/// Values of one run at the cursor, or why there are none: workload totals, the busiest
/// logical processors, and the top processes the recorder observed then.
pub fn at_text(c: &Capture, t: Duration, max_gap: Duration) -> String {
    let phase = capture::phase_at(&c.markers, t.as_millis() as u64)
        .map(|m| format!("[{}] ", m.name))
        .unwrap_or_default();
    let Some(s) = at(c, t, max_gap) else {
        return format!("{phase}no sample");
    };
    let cpus: Vec<String> = busiest_cpus(s, 3)
        .iter()
        .map(|(i, v)| format!("CPU {i} {v:.0}%"))
        .collect();
    let top: Vec<String> = s
        .top
        .iter()
        .take(3)
        .map(|p| format!("{} ({}) {}", p.name, p.pid, percent(&p.cpu_percent)))
        .collect();
    format!(
        "{phase}CPU {} · memory {} · disk write {} · busiest {} · observed {}",
        percent(&s.workload.cpu_percent),
        fmt_reading(&s.workload.memory_bytes, |v| human_bytes(v as f64)),
        rate(&s.workload.disk_write),
        if cpus.is_empty() {
            "unavailable".into()
        } else {
            cpus.join(", ")
        },
        if top.is_empty() {
            "no processes".into()
        } else {
            top.join(", ")
        },
    )
}

pub fn compare(
    a: &Capture,
    b: &Capture,
    all: &[&Capture],
    cursor: Option<Duration>,
    on_hover: HoverHandler,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let window = (Duration::ZERO, span(a, b));
    let sample_ms = a.header.sample_ms.max(b.header.sample_ms).max(1);
    let max_gap = Duration::from_millis(sample_ms * 5 / 2);
    let cell = |w: f32, text: String| div().w(px(w)).flex_shrink_0().child(text);
    let table_row = |r: &Row, bold: bool| {
        v_flex()
            .py_1()
            .border_b_1()
            .border_color(theme.border)
            .when(bold, |d| d.font_weight(FontWeight::SEMIBOLD))
            .child(
                h_flex()
                    .gap_3()
                    .child(cell(120., r.metric.into()))
                    .child(cell(180., r.a.clone()))
                    .child(cell(180., r.b.clone()))
                    .child(cell(180., r.delta.clone())),
            )
            .children(r.spread.clone().map(|s| {
                div()
                    .pl(px(132.))
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!("repeated trials (same command and commit): {s}"))
            }))
    };
    let heading = Row {
        metric: "",
        a: "A (older)".into(),
        b: "B (newer)".into(),
        delta: "B − A".into(),
        spread: None,
    };
    let cursor_text = match cursor {
        Some(t) => format!(
            "{:.1} s after start · A: {} · B: {}",
            t.as_secs_f32(),
            at_text(a, t, max_gap),
            at_text(b, t, max_gap)
        ),
        None => "Hover a chart to compare both runs at the same moment after start.".into(),
    };
    let marks: Vec<(Duration, Hsla, bool)> = [(a, theme.chart_1, false), (b, theme.chart_2, true)]
        .iter()
        .flat_map(|(c, color, dashed)| {
            c.markers
                .iter()
                .map(move |m| (Duration::from_millis(m.t_ms), *color, *dashed))
        })
        .collect();
    let phases = |c: &Capture| {
        if c.markers.is_empty() {
            "no phase markers".to_string()
        } else {
            c.markers
                .iter()
                .map(|m| format!("{} at {:.1} s", m.name, m.t_ms as f64 / 1000.0))
                .collect::<Vec<_>>()
                .join(", ")
        }
    };
    let charts = METRICS.iter().map(|m| {
        let (sa, sb) = (series(a, m.pick), series(b, m.pick));
        let peak = sa
            .iter()
            .chain(&sb)
            .filter_map(|(_, v)| *v)
            .fold(0.0f32, f32::max);
        let y_max = nice_max(peak, m.floor);
        v_flex()
            .flex_1()
            .min_w(px(260.))
            .p_2()
            .gap_1()
            .border_1()
            .border_color(theme.border)
            .rounded_md()
            .child(
                h_flex()
                    .justify_between()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(m.title))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("0–{y_max} {}", m.unit)),
                    ),
            )
            .child(
                div().h(px(110.)).w_full().child(LineChart {
                    id: m.id.into(),
                    label: format!(
                        "{} of run A (solid) and run B (dashed) from command start",
                        m.title
                    )
                    .into(),
                    series: vec![
                        Series {
                            samples: sa,
                            color: theme.chart_1,
                            dashed: false,
                        },
                        Series {
                            samples: sb,
                            color: theme.chart_2,
                            dashed: true,
                        },
                    ],
                    window,
                    max_gap,
                    y_max,
                    grid: theme.border,
                    cursor,
                    cursor_color: theme.foreground,
                    markers: marks.clone(),
                    on_hover: on_hover.clone(),
                }),
            )
    });
    v_flex()
        .gap_3()
        .child(
            v_flex()
                .text_sm()
                .font_family("monospace")
                .child(table_row(&heading, true))
                .children(deltas(a, b, all).iter().map(|r| table_row(r, false))),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!(
                    "── A: {}   ╌╌ B: {}   · aligned at command start; gaps are periods without samples",
                    a.header.command.join(" "),
                    b.header.command.join(" ")
                )),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("Phases · A: {} · B: {}", phases(a), phases(b))),
        )
        .child(div().text_sm().font_family("monospace").child(cursor_text))
        .child(h_flex().flex_wrap().gap_2().children(charts))
}
