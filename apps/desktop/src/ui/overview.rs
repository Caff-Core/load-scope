//! Overview route: CPU, memory, disk and network charts on one time axis with a shared cursor.

use crate::state::host::{HostModel, Point, Readout, nearest};
use crate::ui::chart::{HoverHandler, LineChart, Series, nice_max};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;
use monitor_core::Reading;
use std::time::Duration;

/// Visible history span shared by every Overview chart.
pub const SPAN: Duration = Duration::from_secs(60);

/// Formats a reading, naming the reason when it is missing.
pub fn fmt_reading<T: Copy>(r: &Reading<T>, f: impl Fn(T) -> String) -> String {
    match r {
        Reading::Value(v) => f(*v),
        Reading::Unavailable => "unavailable".into(),
        Reading::Denied => "denied".into(),
        Reading::Stale => "stale".into(),
        Reading::Error(e) => format!("error: {e}"),
    }
}

pub fn percent(r: &Reading<f32>) -> String {
    fmt_reading(r, |v| format!("{v:.1}%"))
}

pub fn bytes(r: &Reading<u64>) -> String {
    fmt_reading(r, |v| format!("{:.1} GiB", v as f64 / (1u64 << 30) as f64))
}

pub fn rate(r: &Reading<f64>) -> String {
    fmt_reading(r, |v| match v {
        v if v >= 1e9 => format!("{:.2} GB/s", v / 1e9),
        v if v >= 1e6 => format!("{:.1} MB/s", v / 1e6),
        v => format!("{:.0} kB/s", v / 1e3),
    })
}

fn series(
    history: &std::collections::VecDeque<Point>,
    pick: impl Fn(&Point) -> Option<f32>,
    color: Hsla,
    dashed: bool,
) -> Series {
    Series {
        samples: history.iter().map(|p| (p.at, pick(p))).collect(),
        color,
        dashed,
    }
}

fn f32_of(r: &Reading<f64>) -> Option<f32> {
    r.value().map(|v| v as f32)
}

struct Card {
    id: &'static str,
    title: &'static str,
    values: String,
    legend: Option<(&'static str, &'static str)>,
    series: Vec<Series>,
    y_max: f32,
}

/// Explains the cursor position: values at that time or why there are none.
pub fn cursor_details(
    history: &std::collections::VecDeque<Point>,
    t: Duration,
    until: Duration,
    max_gap: Duration,
) -> String {
    let ago = until.saturating_sub(t).as_secs_f32();
    match nearest(history, t, max_gap) {
        None => {
            format!("−{ago:.1} s: no sample (collection was paused, stalled or not yet running)")
        }
        Some(p) => format!(
            "−{ago:.1} s · CPU {} · Memory {} · pressure {} · Disk read {} write {} · Network down {} up {}",
            percent(&p.cpu),
            percent(&p.memory),
            percent(&p.pressure),
            rate(&p.disk.read),
            rate(&p.disk.write),
            rate(&p.network.read),
            rate(&p.network.write),
        ),
    }
}

pub fn overview(
    model: &HostModel,
    r: &Readout,
    cursor: Option<Duration>,
    on_hover: HoverHandler,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let until = model.graph_until.unwrap_or_default();
    let window = (until.saturating_sub(SPAN), until);
    let max_gap = model.cadence.sample * 5 / 2;
    let h = &model.history;
    let visible = |pick: &dyn Fn(&Point) -> Option<f32>| {
        h.iter()
            .filter(|p| p.at >= window.0)
            .filter_map(pick)
            .fold(0.0f32, f32::max)
    };
    let busiest = match r.busiest {
        Some((i, v)) => format!("busiest CPU {i} at {v:.1}%"),
        None => "busiest unavailable".into(),
    };
    let disk_peak = visible(&|p| f32_of(&p.disk.read)).max(visible(&|p| f32_of(&p.disk.write)));
    let net_peak =
        visible(&|p| f32_of(&p.network.read)).max(visible(&|p| f32_of(&p.network.write)));
    let cards = [
        Card {
            id: "chart-cpu",
            title: "CPU",
            values: format!(
                "{} · {} logical · {busiest}",
                percent(&r.cpu_total),
                r.logical_cpus
            ),
            legend: None,
            series: vec![series(h, |p| p.cpu.value(), theme.chart_1, false)],
            y_max: 100.0,
        },
        Card {
            id: "chart-memory",
            title: "Memory",
            values: format!(
                "{} of {} · cached {} · swap {} of {}",
                bytes(&r.memory.used),
                bytes(&r.memory.total),
                bytes(&r.memory.cached),
                bytes(&r.memory.swap_used),
                bytes(&r.memory.swap_total)
            ),
            legend: Some(("used %", "pressure %")),
            series: vec![
                series(h, |p| p.memory.value(), theme.chart_1, false),
                series(h, |p| p.pressure.value(), theme.warning, true),
            ],
            y_max: 100.0,
        },
        Card {
            id: "chart-disk",
            title: "Disk",
            values: format!(
                "read {} · write {}",
                rate(&r.disk.read),
                rate(&r.disk.write)
            ),
            legend: Some(("read", "write")),
            series: vec![
                series(h, |p| f32_of(&p.disk.read), theme.chart_1, false),
                series(h, |p| f32_of(&p.disk.write), theme.chart_2, true),
            ],
            y_max: nice_max(disk_peak, 1e5),
        },
        Card {
            id: "chart-network",
            title: "Network",
            values: format!(
                "down {} · up {}",
                rate(&r.network.read),
                rate(&r.network.write)
            ),
            legend: Some(("down", "up")),
            series: vec![
                series(h, |p| f32_of(&p.network.read), theme.chart_1, false),
                series(h, |p| f32_of(&p.network.write), theme.chart_2, true),
            ],
            y_max: nice_max(net_peak, 1e5),
        },
    ];

    let card = |c: Card| {
        let scale = if c.y_max == 100.0 {
            "0–100%".to_string()
        } else {
            format!("0–{}", rate(&Reading::Value(c.y_max as f64)))
        };
        v_flex()
            .flex_1()
            .min_w(px(320.))
            .gap_1()
            .p_2()
            .border_1()
            .border_color(theme.border)
            .rounded(theme.radius)
            .child(
                h_flex()
                    .gap_2()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(c.title))
                    .child(
                        div()
                            .text_sm()
                            .font_family("monospace")
                            .child(c.values.clone()),
                    ),
            )
            .child(
                h_flex()
                    .gap_3()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(scale)
                    .children(
                        c.legend
                            .map(|(solid, dashed)| format!("── {solid}   ╌╌ {dashed}")),
                    ),
            )
            .child(
                div().h(px(120.)).w_full().child(LineChart {
                    id: c.id.into(),
                    label: format!(
                        "{} over the last {} seconds: {}",
                        c.title,
                        SPAN.as_secs(),
                        c.values
                    )
                    .into(),
                    series: c.series,
                    window,
                    max_gap,
                    y_max: c.y_max,
                    grid: theme.border,
                    cursor,
                    cursor_color: theme.foreground,
                    markers: Vec::new(),
                    on_hover: on_hover.clone(),
                }),
            )
    };

    let [cpu, memory, disk, network] = cards;
    v_flex()
        .gap_2()
        .child(h_flex().gap_2().child(card(cpu)).child(card(memory)))
        .child(h_flex().gap_2().child(card(disk)).child(card(network)))
        .child(
            div()
                .text_sm()
                .font_family("monospace")
                .text_color(theme.muted_foreground)
                .child(match cursor {
                    Some(t) => cursor_details(h, t, until, max_gap),
                    None => format!(
                        "{} processes · hover a chart to inspect a moment",
                        r.processes.len()
                    ),
                }),
        )
}

#[cfg(test)]
mod tests {
    use super::cursor_details;
    use crate::state::host::Point;
    use monitor_core::{IoSample, Reading};
    use std::{collections::VecDeque, time::Duration};

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    #[test]
    fn details_explain_values_and_gaps() {
        let point = |at, disk| Point {
            at,
            cpu: Reading::Value(12.5),
            per_cpu: std::sync::Arc::from([]),
            memory: Reading::Value(40.0),
            pressure: Reading::Denied,
            disk,
            network: IoSample {
                read: Reading::Value(2e6),
                write: Reading::Value(5e5),
            },
        };
        let h: VecDeque<Point> = [
            point(ms(0), IoSample::unavailable()),
            point(ms(500), IoSample::unavailable()),
            point(
                ms(5000),
                IoSample {
                    read: Reading::Value(1.5e6),
                    write: Reading::Value(0.0),
                },
            ),
        ]
        .into();
        let at_start = cursor_details(&h, ms(400), ms(5000), ms(1250));
        assert!(at_start.starts_with("−4.6 s"), "{at_start}");
        assert!(
            at_start.contains("CPU 12.5%") && at_start.contains("pressure denied"),
            "{at_start}"
        );
        assert!(at_start.contains("Disk read unavailable"), "{at_start}");
        let in_gap = cursor_details(&h, ms(3000), ms(5000), ms(1250));
        assert!(in_gap.contains("no sample"), "{in_gap}");
        let end = cursor_details(&h, ms(5000), ms(5000), ms(1250));
        assert!(
            end.contains("Disk read 1.5 MB/s") && end.contains("down 2.0 MB/s"),
            "{end}"
        );
    }
}
