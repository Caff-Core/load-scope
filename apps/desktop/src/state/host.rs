//! Per-host state fed by a sampling worker.

use collectors::{Feed, Source};
use gpui_kit::{Context, Task, WindowId};
use monitor_core::{
    Cadence, HostSnapshot, IoSample, MemorySample, ProcessRow, Reading, Ticker,
    fixture::{Fixture, FixtureSpec},
};
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::Duration,
};

/// 10 minutes at the default 500 ms cadence.
pub const HISTORY_SAMPLES: usize = 1200;
/// Worker-to-UI queue depth; older snapshots are dropped beyond this.
const QUEUE: usize = 8;

/// Numeric labels and the process list. Refreshed on the label clock only.
#[derive(Clone, Debug, PartialEq)]
pub struct Readout {
    pub cpu_total: Reading<f32>,
    pub busiest: Option<(usize, f32)>,
    pub logical_cpus: usize,
    pub memory: MemorySample,
    pub disk: IoSample,
    pub network: IoSample,
    pub processes: Arc<[ProcessRow]>,
}

impl Readout {
    fn of(snap: &HostSnapshot) -> Self {
        Self {
            cpu_total: snap.cpu.total_percent.clone(),
            busiest: snap.cpu.busiest(),
            logical_cpus: snap.cpu.per_cpu_percent.len(),
            memory: snap.memory.clone(),
            disk: snap.disk.clone(),
            network: snap.network.clone(),
            processes: snap.processes.clone(),
        }
    }
}

/// One history sample: the values the Overview charts plot, on a shared time axis.
#[derive(Clone, Debug, PartialEq)]
pub struct Point {
    pub at: Duration,
    pub cpu: Reading<f32>,
    /// Per logical processor; shares the snapshot's buffer, no copy.
    pub per_cpu: Arc<[Reading<f32>]>,
    /// Used memory as % of total.
    pub memory: Reading<f32>,
    pub pressure: Reading<f32>,
    pub disk: IoSample,
    pub network: IoSample,
}

impl Point {
    fn of(s: &HostSnapshot) -> Self {
        let memory = match (&s.memory.used, &s.memory.total) {
            (Reading::Value(u), Reading::Value(t)) if *t > 0 => {
                Reading::Value(*u as f32 / *t as f32 * 100.0)
            }
            (Reading::Value(_), other) | (other, _) => match other {
                Reading::Denied => Reading::Denied,
                Reading::Stale => Reading::Stale,
                Reading::Error(e) => Reading::Error(e.clone()),
                _ => Reading::Unavailable,
            },
        };
        Self {
            at: s.at,
            cpu: s.cpu.total_percent.clone(),
            per_cpu: s.cpu.per_cpu_percent.clone(),
            memory,
            pressure: s.memory.pressure.clone(),
            disk: s.disk.clone(),
            network: s.network.clone(),
        }
    }
}

/// The sample nearest to `t`, if one lies within `max_gap` of it.
pub fn nearest(history: &VecDeque<Point>, t: Duration, max_gap: Duration) -> Option<&Point> {
    let i = history.partition_point(|p| p.at < t);
    [i.checked_sub(1), Some(i)]
        .into_iter()
        .flatten()
        .filter_map(|i| history.get(i))
        .min_by_key(|p| p.at.abs_diff(t))
        .filter(|p| p.at.abs_diff(t) <= max_gap)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changed {
    pub graph: bool,
    pub readout: bool,
}

/// UI-side host model. Plain data so the independent sample, graph and label clocks are
/// observable in tests without a window.
pub struct HostModel {
    pub cadence: Cadence,
    graph_clock: Ticker,
    label_clock: Ticker,
    /// Chart history, bounded to [`HISTORY_SAMPLES`].
    pub history: VecDeque<Point>,
    /// Charts draw history up to this time; it advances on the graph clock only.
    pub graph_until: Option<Duration>,
    pub readout: Option<Readout>,
    pub samples: u64,
    pub graph_frames: u64,
    pub readout_updates: u64,
}

impl HostModel {
    pub fn new(cadence: Cadence) -> Self {
        Self {
            cadence,
            graph_clock: Ticker::new(cadence.graph),
            label_clock: Ticker::new(cadence.label),
            history: VecDeque::with_capacity(HISTORY_SAMPLES),
            graph_until: None,
            readout: None,
            samples: 0,
            graph_frames: 0,
            readout_updates: 0,
        }
    }

    pub fn ingest(&mut self, snap: HostSnapshot) -> Changed {
        self.samples += 1;
        if self.history.len() == HISTORY_SAMPLES {
            self.history.pop_front();
        }
        self.history.push_back(Point::of(&snap));
        let graph = self.graph_clock.due(snap.at);
        if graph {
            self.graph_until = Some(snap.at);
            self.graph_frames += 1;
        }
        let readout = self.label_clock.due(snap.at);
        if readout {
            self.readout = Some(Readout::of(&snap));
            self.readout_updates += 1;
        }
        Changed { graph, readout }
    }
}

/// GPUI entity owning the worker and the foreground task that drains it.
pub struct Host {
    pub model: HostModel,
    pub source: &'static str,
    feed: Feed,
    /// Visibility of each window showing this host.
    windows: HashMap<WindowId, bool>,
    _drain: Task<()>,
}

impl Host {
    pub fn fixture(spec: FixtureSpec, cadence: Cadence, cx: &mut Context<Self>) -> Self {
        Self::new(Fixture::new(spec), "Fixture", cadence, cx)
    }

    #[cfg(target_os = "linux")]
    pub fn live(cadence: Cadence, cx: &mut Context<Self>) -> Self {
        Self::new(
            collectors::linux::LinuxSource::default(),
            "Live",
            cadence,
            cx,
        )
    }

    pub fn new(
        source: impl Source,
        name: &'static str,
        cadence: Cadence,
        cx: &mut Context<Self>,
    ) -> Self {
        let feed = Feed::spawn(source, cadence.sample, QUEUE);
        let rx = feed.receiver();
        let drain = cx.spawn(async move |this, cx| {
            while let Ok(first) = rx.recv().await {
                // Coalesce any backlog into one entity update and at most one redraw.
                let mut batch = vec![first];
                batch.extend(std::iter::from_fn(|| rx.try_recv().ok()));
                let alive = this.update(cx, |host, cx| {
                    let mut redraw = false;
                    for snap in batch {
                        let c = host.model.ingest(snap);
                        redraw |= c.graph || c.readout;
                    }
                    if redraw {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        Self {
            model: HostModel::new(cadence),
            source: name,
            feed,
            windows: HashMap::new(),
            _drain: drain,
        }
    }

    pub fn feed(&self) -> &Feed {
        &self.feed
    }

    /// Records a window's visibility (`None` when it closes). Sampling pauses only while every
    /// window showing this host is hidden (AC-004).
    pub fn set_window_visible(&mut self, window: WindowId, visible: Option<bool>) {
        match visible {
            Some(v) => self.windows.insert(window, v),
            None => self.windows.remove(&window),
        };
        let all_hidden = !self.windows.is_empty() && self.windows.values().all(|v| !v);
        self.feed.set_paused(all_hidden);
    }

    pub fn dropped(&self) -> u64 {
        self.feed.dropped()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, TestAppContext};

    fn run(cadence: Cadence, step_ms: u64, until_ms: u64) -> HostModel {
        let fixture = Fixture::new(FixtureSpec::DEFAULT);
        let mut model = HostModel::new(cadence);
        for (seq, ms) in (0..until_ms).step_by(step_ms as usize).enumerate() {
            model.ingest(fixture.snapshot(seq as u64, Duration::from_millis(ms)));
        }
        model
    }

    #[test]
    fn default_cadence_clocks() {
        let m = run(Cadence::default(), 500, 3000);
        assert_eq!((m.samples, m.graph_frames, m.readout_updates), (6, 6, 3));
    }

    #[test]
    fn clocks_are_independent_of_sample_rate() {
        let cadence = Cadence {
            sample: Duration::from_millis(250),
            ..Cadence::default()
        };
        let m = run(cadence, 250, 3000);
        assert_eq!((m.samples, m.graph_frames, m.readout_updates), (12, 6, 3));
        // The chart cutoff only advances on graph ticks, never past the newest sample.
        assert_eq!(m.graph_until, Some(Duration::from_millis(2500)));
        assert_eq!(m.history.back().unwrap().at, Duration::from_millis(2750));
    }

    #[test]
    fn history_is_bounded() {
        let m = run(Cadence::default(), 500, 500 * (HISTORY_SAMPLES as u64 + 50));
        assert_eq!(m.history.len(), HISTORY_SAMPLES);
        assert_eq!(m.samples, HISTORY_SAMPLES as u64 + 50);
    }

    #[test]
    fn nearest_sample_respects_gaps() {
        let m = run(Cadence::default(), 500, 3000);
        let ms = Duration::from_millis;
        assert_eq!(
            nearest(&m.history, ms(1200), ms(1250)).unwrap().at,
            ms(1000)
        );
        assert_eq!(
            nearest(&m.history, ms(1300), ms(1250)).unwrap().at,
            ms(1500)
        );
        assert!(
            nearest(&m.history, ms(9000), ms(1250)).is_none(),
            "past the end is a gap"
        );
    }

    #[gpui::test]
    fn worker_snapshots_reach_the_entity(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let cadence = Cadence {
            sample: Duration::from_millis(1),
            graph: Duration::from_millis(1),
            label: Duration::from_millis(1),
        };
        let host = cx.new(|cx| Host::fixture(FixtureSpec::DEFAULT, cadence, cx));
        for _ in 0..2000 {
            cx.run_until_parked();
            if host.read_with(cx, |h, _| h.model.samples) >= 5 {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        host.read_with(cx, |h, _| {
            assert!(
                h.model.samples >= 5,
                "only {} samples arrived",
                h.model.samples
            );
            assert!(h.model.readout.is_some());
        });
    }
}
