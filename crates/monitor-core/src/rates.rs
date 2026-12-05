//! Counter-to-rate conversion over monotonic time. Warm-up and counter resets are gaps.

use crate::Reading;
use std::time::Duration;

#[derive(Clone, Debug, Default)]
pub struct Counter {
    last: Option<(Duration, u64)>,
}

impl Counter {
    /// Units per second since the previous total. The first observation, a counter that went
    /// backwards (reset, device swap) or a non-advancing clock yields `Unavailable`.
    pub fn rate(&mut self, at: Duration, total: u64) -> Reading<f64> {
        let prev = self.last.replace((at, total));
        match prev {
            Some((t0, v0)) if at > t0 && total >= v0 => {
                Reading::Value((total - v0) as f64 / (at - t0).as_secs_f64())
            }
            _ => Reading::Unavailable,
        }
    }
}

/// Busy share between two cumulative (busy, total) tick pairs, as 0–100%.
pub fn busy_percent(prev: (u64, u64), now: (u64, u64)) -> Reading<f32> {
    let (busy, total) = (now.0.checked_sub(prev.0), now.1.checked_sub(prev.1));
    match (busy, total) {
        (Some(b), Some(t)) if t > 0 && b <= t => Reading::Value(b as f32 / t as f32 * 100.0),
        _ => Reading::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn s(v: u64) -> Duration {
        Duration::from_secs(v)
    }

    #[test]
    fn warm_up_reset_and_steady_rate() {
        let mut c = Counter::default();
        assert_eq!(c.rate(s(0), 1000), Reading::Unavailable);
        assert_eq!(c.rate(s(2), 3000), Reading::Value(1000.0));
        assert_eq!(c.rate(s(3), 10), Reading::Unavailable, "reset is a gap");
        assert_eq!(c.rate(s(4), 110), Reading::Value(100.0));
        assert_eq!(c.rate(s(4), 200), Reading::Unavailable, "no elapsed time");
    }

    proptest! {
        #[test]
        fn rate_is_never_negative_and_matches_delta(
            start in 0u64..1u64 << 40,
            deltas in prop::collection::vec((1u64..10_000, 0u64..1u64 << 30), 1..50),
        ) {
            let mut c = Counter::default();
            let (mut t, mut v) = (Duration::ZERO, start);
            c.rate(t, v);
            for (ms, add) in deltas {
                t += Duration::from_millis(ms);
                v += add;
                let r = c.rate(t, v).value().unwrap();
                prop_assert!(r >= 0.0);
                prop_assert!((r - add as f64 / (ms as f64 / 1000.0)).abs() <= 1e-6 * r.max(1.0));
            }
        }

        #[test]
        fn busy_percent_bounded(b0 in 0u64..1 << 40, t0 in 0u64..1 << 40, db in 0u64..1 << 20, extra in 0u64..1 << 20) {
            match busy_percent((b0, t0), (b0 + db, t0 + db + extra)) {
                Reading::Value(p) => prop_assert!((0.0..=100.0).contains(&p)),
                other => prop_assert!(db + extra == 0 && other == Reading::Unavailable),
            }
        }
    }
}
