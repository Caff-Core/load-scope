//! Compare two recorded runs (AC-007): aligned at command start, with numeric deltas.

use crate::ui::overview::fmt_reading;
use capture::{Capture, Coverage, End, Sample};
use monitor_core::Reading;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub metric: &'static str,
    pub a: String,
    pub b: String,
    /// B relative to A; "—" when either side is missing.
    pub delta: String,
    /// Spread over repeated trials of each side, when either has at least two.
    pub spread: Option<String>,
}

/// Complete runs of the same command at the same commit and dirty state: repeated trials.
pub fn trials<'a>(of: &Capture, all: &[&'a Capture]) -> Vec<&'a Capture> {
    let key = |c: &Capture| {
        (
            c.header.command.clone(),
            c.header.git.as_ref().map(|g| (g.commit.clone(), g.dirty)),
        )
    };
    all.iter()
        .copied()
        .filter(|c| c.end.is_some() && key(c) == key(of))
        .collect()
}

/// "n=3: 9.80 s–10.40 s, median 10.00 s" over measured values; None below two trials.
pub fn spread(values: &mut [f64], fmt: fn(f64) -> String) -> Option<String> {
    if values.len() < 2 {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let n = values.len();
    let median = if n % 2 == 1 {
        values[n / 2]
    } else {
        (values[n / 2 - 1] + values[n / 2]) / 2.0
    };
    Some(format!(
        "n={n}: {}–{}, median {}",
        fmt(values[0]),
        fmt(values[n - 1]),
        fmt(median)
    ))
}

/// The busiest logical processors at a sample, highest first.
pub fn busiest_cpus(s: &Sample, n: usize) -> Vec<(usize, f32)> {
    let mut cpus: Vec<(usize, f32)> = s
        .per_cpu
        .iter()
        .enumerate()
        .filter_map(|(i, r)| Some((i, r.value()?)))
        .collect();
    cpus.sort_by(|a, b| b.1.total_cmp(&a.1));
    cpus.truncate(n);
    cpus
}

pub fn human_bytes(v: f64) -> String {
    let units = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = v;
    let mut i = 0;
    while v.abs() >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{v:.0} {}", units[i])
    } else {
        format!("{v:.1} {}", units[i])
    }
}

pub fn seconds(ms: f64) -> String {
    format!("{:.2} s", ms / 1000.0)
}

fn numeric(
    metric: &'static str,
    (a, b): (Option<&End>, Option<&End>),
    groups: (&[&Capture], &[&Capture]),
    pick: fn(&End) -> Reading<u64>,
    fmt: fn(f64) -> String,
) -> Row {
    let side = |group: &[&Capture]| {
        let mut v: Vec<f64> = group
            .iter()
            .filter_map(|c| pick(c.end.as_ref()?).value())
            .map(|v| v as f64)
            .collect();
        spread(&mut v, fmt)
    };
    let spread = match (side(groups.0), side(groups.1)) {
        (None, None) => None,
        (sa, sb) => Some(format!(
            "A {} · B {}",
            sa.unwrap_or_else(|| "single run".into()),
            sb.unwrap_or_else(|| "single run".into())
        )),
    };
    let cell = |e: Option<&End>| match e {
        None => (Reading::Unavailable, "incomplete".to_string()),
        Some(e) => {
            let r = pick(e);
            let text = fmt_reading(&r, |v| fmt(v as f64));
            (r, text)
        }
    };
    let ((ra, a), (rb, b)) = (cell(a), cell(b));
    let delta = match (ra.value(), rb.value()) {
        (Some(x), Some(y)) => {
            let d = y as f64 - x as f64;
            let sign = if d > 0.0 {
                "+"
            } else if d < 0.0 {
                "−"
            } else {
                "±"
            };
            let pct = if x > 0 {
                format!(" ({sign}{:.0}%)", (d / x as f64 * 100.0).abs())
            } else {
                String::new()
            };
            format!("{sign}{}{pct}", fmt(d.abs()))
        }
        _ => "—".into(),
    };
    Row {
        metric,
        a,
        b,
        delta,
        spread,
    }
}

/// `all` is every run on record; repeated trials of A and of B among them add spread.
pub fn deltas(a: &Capture, b: &Capture, all: &[&Capture]) -> Vec<Row> {
    let ends = (a.end.as_ref(), b.end.as_ref());
    let (ga, gb) = (trials(a, all), trials(b, all));
    let groups = (&ga[..], &gb[..]);
    let exit =
        |e: Option<&End>| e.map_or("incomplete".into(), |e| crate::ui::runs::exit_text(e.exit));
    let coverage = |c: &Capture| match c.header.coverage {
        Coverage::Cgroup => "cgroup".to_string(),
        Coverage::Polling => "polling (partial)".to_string(),
    };
    let text_row = |metric, a: String, b: String| Row {
        metric,
        delta: if a == b {
            "same".into()
        } else {
            "changed".into()
        },
        a,
        b,
        spread: None,
    };
    vec![
        numeric(
            "Elapsed",
            ends,
            groups,
            |e| Reading::Value(e.elapsed_ms),
            seconds,
        ),
        numeric("CPU time", ends, groups, |e| e.cpu_time_ms.clone(), seconds),
        numeric(
            "Peak memory",
            ends,
            groups,
            |e| e.peak_memory_bytes.clone(),
            human_bytes,
        ),
        numeric(
            "Disk read",
            ends,
            groups,
            |e| e.disk_read_bytes.clone(),
            human_bytes,
        ),
        numeric(
            "Disk written",
            ends,
            groups,
            |e| e.disk_write_bytes.clone(),
            human_bytes,
        ),
        text_row("Exit", exit(ends.0), exit(ends.1)),
        text_row("Coverage", coverage(a), coverage(b)),
    ]
}

/// Samples are already timed from command start, so both runs share one axis at zero.
pub fn series(c: &Capture, pick: fn(&Sample) -> Option<f32>) -> Vec<(Duration, Option<f32>)> {
    c.samples
        .iter()
        .map(|s| (Duration::from_millis(s.t_ms), pick(s)))
        .collect()
}

/// The time axis that fits both runs.
pub fn span(a: &Capture, b: &Capture) -> Duration {
    let end = |c: &Capture| {
        let last = c.samples.last().map_or(0, |s| s.t_ms);
        c.end.as_ref().map_or(last, |e| e.elapsed_ms.max(last))
    };
    Duration::from_millis(end(a).max(end(b)).max(1))
}

/// The sample nearest `t`, if within `max_gap`; otherwise the run has no data there.
pub fn at(c: &Capture, t: Duration, max_gap: Duration) -> Option<&Sample> {
    let t = t.as_millis() as u64;
    let i = c.samples.partition_point(|s| s.t_ms < t);
    [i.checked_sub(1), Some(i)]
        .into_iter()
        .flatten()
        .filter_map(|i| c.samples.get(i))
        .min_by_key(|s| s.t_ms.abs_diff(t))
        .filter(|s| s.t_ms.abs_diff(t) <= max_gap.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use capture::{Exit, Workload};

    fn sample(t_ms: u64, cpu: Reading<f32>) -> Sample {
        Sample {
            t_ms,
            host_cpu: Reading::Unavailable,
            per_cpu: vec![],
            memory_used: Reading::Unavailable,
            disk_read: Reading::Unavailable,
            disk_write: Reading::Unavailable,
            net_read: Reading::Unavailable,
            net_write: Reading::Unavailable,
            workload: Workload {
                cpu_percent: cpu,
                memory_bytes: Reading::Value(1 << 20),
                disk_read: Reading::Unavailable,
                disk_write: Reading::Unavailable,
                processes: Reading::Value(1),
            },
            top: vec![],
        }
    }

    fn run(started: u64, end: Option<capture::End>, samples: Vec<Sample>) -> Capture {
        Capture {
            header: crate::ui::runs::tests::header(started, "cargo test"),
            samples,
            markers: vec![],
            end,
        }
    }

    #[test]
    fn deltas_compare_b_to_a_and_keep_missing_values_visible() {
        let a = run(
            0,
            Some(crate::ui::runs::tests::end(10_000, Exit::Code(0))),
            vec![],
        );
        let mut eb = crate::ui::runs::tests::end(12_500, Exit::Code(101));
        eb.peak_memory_bytes = Reading::Stale;
        let b = run(1, Some(eb), vec![]);
        let rows = deltas(&a, &b, &[]);
        let row = |m: &str| rows.iter().find(|r| r.metric == m).unwrap().clone();
        assert_eq!(row("Elapsed").delta, "+2.50 s (+25%)");
        assert_eq!(row("CPU time").delta, "+1.25 s (+25%)");
        assert_eq!(row("Peak memory").b, "stale");
        assert_eq!(row("Peak memory").delta, "—");
        assert_eq!(row("Disk read").a, "unavailable");
        assert_eq!(row("Disk written").delta, "±0 B (±0%)");
        assert_eq!(row("Exit").delta, "changed");
        assert_eq!(row("Coverage").delta, "same");

        let incomplete = run(2, None, vec![]);
        let rows = deltas(&a, &incomplete, &[]);
        assert_eq!(rows[0].b, "incomplete");
        assert_eq!(rows[0].delta, "—");
        assert_eq!(deltas(&b, &a, &[])[0].delta, "−2.50 s (−20%)");
    }

    /// Repeated trials (same command, commit, dirty state) give min–max and median per side;
    /// a different commit or an incomplete run is not a trial of the same thing.
    #[test]
    fn spread_over_repeated_trials() {
        use crate::ui::runs::tests::end;
        let a1 = run(0, Some(end(10_000, Exit::Code(0))), vec![]);
        let a2 = run(1, Some(end(12_000, Exit::Code(0))), vec![]);
        let a3 = run(2, Some(end(11_000, Exit::Code(0))), vec![]);
        let unfinished = run(3, None, vec![]);
        let mut other = run(4, Some(end(30_000, Exit::Code(0))), vec![]);
        other.header.git.as_mut().unwrap().commit = "fedcba9876543210".into();
        let all = [&a1, &a2, &a3, &unfinished, &other];
        assert_eq!(trials(&a1, &all).len(), 3);
        let rows = deltas(&a1, &other, &all);
        assert_eq!(
            rows[0].spread.as_deref(),
            Some("A n=3: 10.00 s–12.00 s, median 11.00 s · B single run")
        );
        assert_eq!(rows[5].spread, None, "exit has no spread");
        assert_eq!(deltas(&a1, &other, &[&a1, &other])[0].spread, None);
        let mut even = [4.0, 1.0, 3.0, 2.0];
        assert_eq!(
            spread(&mut even, |v| v.to_string()).unwrap(),
            "n=4: 1–4, median 2.5"
        );
    }

    #[test]
    fn busiest_processors_and_observed_contributors_at_the_cursor() {
        let mut s = sample(500, Reading::Value(80.0));
        s.per_cpu = vec![
            Reading::Value(10.0),
            Reading::Unavailable,
            Reading::Value(95.0),
            Reading::Value(40.0),
        ];
        s.top = vec![capture::Contributor {
            pid: 7,
            name: "rustc".into(),
            cpu_percent: Reading::Value(75.0),
            memory_bytes: 1 << 20,
        }];
        assert_eq!(busiest_cpus(&s, 2), [(2, 95.0), (3, 40.0)]);
        let c = run(0, None, vec![s]);
        let text =
            crate::ui::compare::at_text(&c, Duration::from_millis(500), Duration::from_secs(1));
        assert!(
            text.contains("busiest CPU 2 95%, CPU 3 40%, CPU 0 10%"),
            "{text}"
        );
        assert!(text.contains("observed rustc (7) 75.0%"), "{text}");
        let mut phased = c.clone();
        phased.markers = vec![capture::Marker {
            t_ms: 200,
            name: "link".into(),
        }];
        let text = crate::ui::compare::at_text(
            &phased,
            Duration::from_millis(500),
            Duration::from_secs(1),
        );
        assert!(text.starts_with("[link] CPU"), "{text}");
        let empty = run(0, None, vec![sample(0, Reading::Unavailable)]);
        let text = crate::ui::compare::at_text(&empty, Duration::ZERO, Duration::from_secs(1));
        assert!(
            text.contains("busiest unavailable · observed no processes"),
            "{text}"
        );
    }

    #[test]
    fn runs_align_at_start_and_gaps_stay_gaps() {
        let a = run(
            0,
            None,
            vec![
                sample(0, Reading::Unavailable),
                sample(500, Reading::Value(90.0)),
                sample(3000, Reading::Value(10.0)),
            ],
        );
        let b = run(
            5,
            Some(crate::ui::runs::tests::end(4000, Exit::Code(0))),
            vec![sample(0, Reading::Value(50.0))],
        );
        assert_eq!(span(&a, &b), Duration::from_secs(4));
        let s = series(&a, |s| s.workload.cpu_percent.value());
        assert_eq!(s[0], (Duration::ZERO, None));
        assert_eq!(s[1], (Duration::from_millis(500), Some(90.0)));
        let gap = Duration::from_millis(900);
        assert_eq!(at(&a, Duration::from_millis(600), gap).unwrap().t_ms, 500);
        assert!(
            at(&a, Duration::from_millis(2000), gap).is_none(),
            "no sample near 2 s"
        );
        assert!(at(&b, Duration::from_millis(3000), gap).is_none());
    }
}
