//! Time-series line chart drawn on a canvas: gaps stay visible and downsampling keeps peaks.

use gpui_kit::*;
use std::time::Duration;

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

/// A 0–100% line chart over the `start..=until` time window.
pub fn percent_chart(
    id: &'static str,
    label: SharedString,
    samples: Vec<(Duration, Option<f32>)>,
    (start, until): (Duration, Duration),
    max_gap: Duration,
    stroke: Hsla,
    grid: Hsla,
) -> impl IntoElement {
    div()
        .id(id)
        .role(Role::Image)
        .aria_label(label)
        .size_full()
        .child(
            canvas(
                move |bounds, _, _| {
                    let columns = f32::from(bounds.size.width).max(1.0) as usize;
                    plot_runs(samples, start, until, columns, max_gap)
                },
                move |bounds, runs, window, _| {
                    let o = bounds.origin;
                    let (w, h) = (bounds.size.width, bounds.size.height);
                    for frac in [0.0, 0.5, 1.0] {
                        let y = o.y + h * frac;
                        let mut g = PathBuilder::stroke(px(1.)).dash_array(&[px(3.), px(3.)]);
                        g.move_to(point(o.x, y));
                        g.line_to(point(o.x + w, y));
                        if let Ok(p) = g.build() {
                            window.paint_path(p, grid);
                        }
                    }
                    for run in runs {
                        let mut b = PathBuilder::stroke(px(1.5));
                        let to_px = |(x, y): (f32, f32)| {
                            point(o.x + w * x, o.y + h * (1.0 - y.clamp(0.0, 100.0) / 100.0))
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
                            window.paint_path(p, stroke);
                        }
                    }
                },
            )
            .size_full(),
        )
}

#[cfg(test)]
mod tests {
    use super::plot_runs;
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
    fn only_samples_inside_window_are_plotted() {
        let samples = (0..10u64).map(|i| (ms(i * 100), Some(i as f32)));
        let runs = plot_runs(samples, ms(300), ms(600), 100, ms(150));
        let ys: Vec<f32> = runs[0].iter().map(|p| p.1).collect();
        assert_eq!(ys, [3.0, 4.0, 5.0, 6.0]);
        assert!(runs[0].iter().all(|p| (0.0..=1.0).contains(&p.0)));
    }
}
