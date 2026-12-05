//! Time-series line chart drawn on a canvas: gaps stay visible and downsampling keeps peaks.

use gpui_kit::*;
use std::{cell::Cell, rc::Rc, time::Duration};

/// A drawable run of `(x, y)` points: x in 0..=1 across the time window, y as given.
pub type Run = Vec<(f32, f32)>;

/// Splits samples into runs broken at missing values or at time jumps longer than `max_gap`,
/// keeping only samples inside `start..=end`. Each of the `columns` pixel columns keeps the
/// minimum and maximum of its samples, in time order, so spikes survive downsampling.
pub fn plot_runs(
    samples: impl IntoIterator<Item = (Duration, Option<f32>)>,
    start: Duration,
    end: Duration,
    columns: usize,
    max_gap: Duration,
) -> Vec<Run> {
    let span = end.saturating_sub(start).as_secs_f32();
    if span <= 0.0 || columns == 0 {
        return Vec::new();
    }
    let mut runs: Vec<Run> = Vec::new();
    let mut run: Run = Vec::new();
    // Current column: index, x, and the (first, min, max, last) values with min/max order.
    let mut col: Option<(usize, f32, [f32; 4], bool)> = None;
    let mut prev_t: Option<Duration> = None;

    let flush_col = |run: &mut Run, col: &mut Option<(usize, f32, [f32; 4], bool)>| {
        if let Some((_, x, [first, min, max, last], min_first)) = col.take() {
            let mut ys = vec![first];
            let (a, b) = if min_first { (min, max) } else { (max, min) };
            ys.extend([a, b, last]);
            ys.dedup();
            run.extend(ys.into_iter().map(|y| (x, y)));
        }
    };

    for (t, value) in samples {
        if t < start || t > end {
            continue;
        }
        let gap = prev_t.is_some_and(|p| t.saturating_sub(p) > max_gap);
        prev_t = Some(t);
        let Some(y) = value.filter(|_| !gap) else {
            flush_col(&mut run, &mut col);
            if !run.is_empty() {
                runs.push(std::mem::take(&mut run));
            }
            // A time gap ends the run; the sample after it starts the next one.
            if let (true, Some(y)) = (gap, value) {
                let x = (t - start).as_secs_f32() / span;
                let i = ((x * columns as f32) as usize).min(columns - 1);
                col = Some((i, x, [y; 4], true));
            }
            continue;
        };
        let x = (t - start).as_secs_f32() / span;
        let i = ((x * columns as f32) as usize).min(columns - 1);
        match &mut col {
            Some((ci, _, v, min_first)) if *ci == i => {
                if y < v[1] {
                    v[1] = y;
                    *min_first = false;
                }
                if y > v[2] {
                    v[2] = y;
                    *min_first = true;
                }
                v[3] = y;
            }
            _ => {
                flush_col(&mut run, &mut col);
                col = Some((i, x, [y; 4], true));
            }
        }
    }
    flush_col(&mut run, &mut col);
    if !run.is_empty() {
        runs.push(run);
    }
    runs
}

pub struct Series {
    pub samples: Vec<(Duration, Option<f32>)>,
    pub color: Hsla,
    /// Second series in a chart is dashed so color is never the only cue.
    pub dashed: bool,
}

pub type HoverHandler = Rc<dyn Fn(Option<Duration>, &mut Window, &mut App)>;

/// Line chart over the `start..=until` time window with y from 0 to `y_max`.
#[derive(IntoElement)]
pub struct LineChart {
    pub id: &'static str,
    pub label: SharedString,
    pub series: Vec<Series>,
    pub window: (Duration, Duration),
    pub max_gap: Duration,
    pub y_max: f32,
    pub grid: Hsla,
    /// Shared cursor time drawn as a vertical line on every synchronized chart.
    pub cursor: Option<Duration>,
    pub cursor_color: Hsla,
    /// Vertical phase marks: time, color, and dashed (second series) or solid.
    pub markers: Vec<(Duration, Hsla, bool)>,
    pub on_hover: HoverHandler,
}

/// Time under horizontal position `x` within `bounds`, for a chart spanning `window`.
pub fn time_at(
    x: Pixels,
    bounds: Bounds<Pixels>,
    (start, until): (Duration, Duration),
) -> Duration {
    let w = f32::from(bounds.size.width).max(1.0);
    let frac = (f32::from(x - bounds.origin.x) / w).clamp(0.0, 1.0);
    start + (until - start).mul_f32(frac)
}

/// A round axis maximum at or above `peak`, never below `floor`.
pub fn nice_max(peak: f32, floor: f32) -> f32 {
    let v = peak.max(floor);
    let mag = 10f32.powf(v.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|m| m * mag)
        .find(|&m| m >= v)
        .unwrap_or(10.0 * mag)
}

impl RenderOnce for LineChart {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let Self {
            id,
            label,
            series,
            window,
            max_gap,
            y_max,
            grid,
            cursor,
            cursor_color,
            markers,
            on_hover,
        } = self;
        let (start, until) = window;
        let bounds_cell: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::default();
        let (cell_move, hover_move, hover_leave) =
            (bounds_cell.clone(), on_hover.clone(), on_hover);
        div()
            .id(id)
            .role(Role::Image)
            .aria_label(label)
            .size_full()
            .on_mouse_move(move |e: &MouseMoveEvent, window_, cx| {
                if let Some(b) = cell_move.get()
                    && b.contains(&e.position)
                {
                    hover_move(Some(time_at(e.position.x, b, window)), window_, cx);
                }
            })
            .on_hover(move |hovered, window_, cx| {
                if !*hovered {
                    hover_leave(None, window_, cx);
                }
            })
            .child(
                canvas(
                    move |bounds, _, _| {
                        bounds_cell.set(Some(bounds));
                        let columns = f32::from(bounds.size.width).max(1.0) as usize;
                        series
                            .into_iter()
                            .map(|s| {
                                (
                                    plot_runs(s.samples, start, until, columns, max_gap),
                                    s.color,
                                    s.dashed,
                                )
                            })
                            .collect::<Vec<_>>()
                    },
                    move |bounds, plotted, window_, _| {
                        let o = bounds.origin;
                        let (w, h) = (bounds.size.width, bounds.size.height);
                        let line =
                            |from: Point<Pixels>, to: Point<Pixels>, width: f32, dash: bool| {
                                let mut b = PathBuilder::stroke(px(width));
                                if dash {
                                    b = b.dash_array(&[px(4.), px(3.)]);
                                }
                                b.move_to(from);
                                b.line_to(to);
                                b.build().ok()
                            };
                        for frac in [0.0, 0.5, 1.0] {
                            let y = o.y + h * frac;
                            if let Some(p) = line(point(o.x, y), point(o.x + w, y), 1.0, true) {
                                window_.paint_path(p, grid);
                            }
                        }
                        for (runs, color, dashed) in plotted {
                            for run in runs {
                                let mut b = PathBuilder::stroke(px(1.5));
                                if dashed {
                                    b = b.dash_array(&[px(5.), px(3.)]);
                                }
                                let to_px = |(x, y): (f32, f32)| {
                                    point(
                                        o.x + w * x,
                                        o.y + h * (1.0 - (y / y_max).clamp(0.0, 1.0)),
                                    )
                                };
                                let mut pts = run.into_iter().map(to_px);
                                let Some(first) = pts.next() else { continue };
                                b.move_to(first);
                                let mut drew = false;
                                for p in pts {
                                    b.line_to(p);
                                    drew = true;
                                }
                                if !drew {
                                    // A lone sample between gaps still needs a visible mark.
                                    b.line_to(point(first.x + px(1.5), first.y));
                                }
                                if let Ok(p) = b.build() {
                                    window_.paint_path(p, color);
                                }
                            }
                        }
                        let span = (until - start).as_secs_f32().max(f32::EPSILON);
                        for (t, color, dashed) in &markers {
                            if (start..=until).contains(t) {
                                let x = o.x + w * ((*t - start).as_secs_f32() / span);
                                let p = line(point(x, o.y), point(x, o.y + h), 1.0, *dashed);
                                if let Some(p) = p {
                                    window_.paint_path(p, color.opacity(0.6));
                                }
                            }
                        }
                        if let Some(t) = cursor.filter(|t| (start..=until).contains(t)) {
                            let x = o.x + w * ((t - start).as_secs_f32() / span);
                            if let Some(p) = line(point(x, o.y), point(x, o.y + h), 1.0, false) {
                                window_.paint_path(p, cursor_color);
                            }
                        }
                    },
                )
                .size_full(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{nice_max, plot_runs, time_at};
    use gpui::{Bounds, point, px, size};
    use std::time::Duration;

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    #[test]
    fn missing_values_and_time_jumps_split_runs() {
        let samples = [
            (ms(0), Some(10.0)),
            (ms(500), Some(20.0)),
            (ms(1000), None), // unavailable
            (ms(1500), Some(30.0)),
            (ms(2000), Some(40.0)),
            (ms(5000), Some(50.0)), // sampler stalled
            (ms(5500), Some(60.0)),
        ];
        let runs = plot_runs(samples, ms(0), ms(6000), 1000, ms(1250));
        let ys: Vec<Vec<f32>> = runs
            .iter()
            .map(|r| r.iter().map(|p| p.1).collect())
            .collect();
        assert_eq!(ys, [vec![10.0, 20.0], vec![30.0, 40.0], vec![50.0, 60.0]]);
    }

    #[test]
    fn downsampling_keeps_spikes() {
        // 1000 samples into 10 columns; one 99% spike in a sea of 5%.
        let samples = (0..1000u64).map(|i| (ms(i), Some(if i == 437 { 99.0 } else { 5.0 })));
        let runs = plot_runs(samples, ms(0), ms(999), 10, ms(10));
        assert_eq!(runs.len(), 1);
        assert!(runs[0].len() <= 10 * 4);
        assert!(
            runs[0].iter().any(|p| p.1 == 99.0),
            "spike lost: {:?}",
            runs[0]
        );
    }

    #[test]
    fn cursor_time_maps_position_into_window() {
        let b = Bounds::new(point(px(100.), px(0.)), size(px(200.), px(50.)));
        let w = (ms(10_000), ms(70_000));
        assert_eq!(time_at(px(100.), b, w), ms(10_000));
        assert_eq!(time_at(px(200.), b, w), ms(40_000));
        assert_eq!(
            time_at(px(999.), b, w),
            ms(70_000),
            "clamped to the right edge"
        );
    }

    #[test]
    fn axis_max_is_round_and_floored() {
        assert_eq!(nice_max(0.0, 1e3), 1e3);
        assert_eq!(nice_max(3.2e6, 1e3), 5e6);
        assert_eq!(nice_max(7e6, 1e3), 1e7);
        assert_eq!(nice_max(1e6, 1e3), 1e6);
    }

    #[test]
    fn only_samples_inside_window_are_plotted() {
        let samples = (0..10u64).map(|i| (ms(i * 100), Some(i as f32)));
        let runs = plot_runs(samples, ms(300), ms(600), 100, ms(150));
        let ys: Vec<f32> = runs[0].iter().map(|p| p.1).collect();
        assert_eq!(ys, [3.0, 4.0, 5.0, 6.0]);
        assert!(runs[0].iter().all(|p| (0.0..=1.0).contains(&p.0)));
    }
}
