//! Runs a snapshot source on its own thread and publishes over a bounded channel.

use monitor_core::{HostSnapshot, fixture::Fixture};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Produces host snapshots. Called only on the worker thread, so it may block.
pub trait Source: Send + 'static {
    fn sample(&mut self, seq: u64, at: Duration) -> HostSnapshot;
}

impl Source for Fixture {
    fn sample(&mut self, seq: u64, at: Duration) -> HostSnapshot {
        self.snapshot(seq, at)
    }
}

/// Handle to a running worker. Dropping it stops and joins the thread.
pub struct Feed {
    rx: async_channel::Receiver<HostSnapshot>,
    stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    thread: Option<JoinHandle<()>>,
}

impl Feed {
    /// Samples `source` every `period`. When the consumer falls behind, the oldest queued
    /// snapshot is discarded so the queue never exceeds `capacity`.
    pub fn spawn(mut source: impl Source, period: Duration, capacity: usize) -> Self {
        let (tx, rx) = async_channel::bounded(capacity);
        let stop = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicU64::new(0));
        let thread = thread::Builder::new()
            .name("sampler".into())
            .spawn({
                let (stop, dropped) = (stop.clone(), dropped.clone());
                move || {
                    let start = Instant::now();
                    let mut seq = 0u64;
                    while !stop.load(Ordering::Acquire) {
                        let snap = source.sample(seq, start.elapsed());
                        match tx.force_send(snap) {
                            Ok(Some(_)) => {
                                dropped.fetch_add(1, Ordering::Relaxed);
                            }
                            Ok(None) => {}
                            Err(_) => break, // receiver gone
                        }
                        seq += 1;
                        // Schedule from the start time so sampling does not drift.
                        let next = start + period.saturating_mul(seq as u32);
                        thread::park_timeout(next.saturating_duration_since(Instant::now()));
                    }
                }
            })
            .expect("spawn sampler thread");
        Self {
            rx,
            stop,
            dropped,
            thread: Some(thread),
        }
    }

    pub fn receiver(&self) -> async_channel::Receiver<HostSnapshot> {
        self.rx.clone()
    }

    /// Snapshots discarded because the consumer fell behind.
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            t.thread().unpark();
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use monitor_core::fixture::FixtureSpec;

    #[test]
    fn queue_stays_bounded_and_keeps_newest() {
        let feed = Feed::spawn(
            Fixture::new(FixtureSpec::DEFAULT),
            Duration::from_millis(1),
            4,
        );
        while feed.dropped() < 10 {
            thread::sleep(Duration::from_millis(1));
        }
        let rx = feed.receiver();
        assert!(rx.len() <= 4);
        let first = rx.try_recv().unwrap().seq;
        assert!(
            first >= 10,
            "oldest snapshots should have been discarded, got seq {first}"
        );
        let mut last = first;
        while let Ok(s) = rx.try_recv() {
            assert!(s.seq > last, "sequence must be monotonic");
            last = s.seq;
        }
    }

    #[test]
    fn drop_stops_the_worker_promptly() {
        let feed = Feed::spawn(
            Fixture::new(FixtureSpec::DEFAULT),
            Duration::from_secs(3600),
            1,
        );
        let rx = feed.receiver();
        let started = Instant::now();
        drop(feed);
        assert!(started.elapsed() < Duration::from_secs(1));
        while rx.try_recv().is_ok() {}
        assert!(rx.is_closed(), "worker exit closes the channel");
    }
}
