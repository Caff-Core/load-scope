use std::time::Duration;

/// Update schedules. Sampling, graph redraw and numeric labels run on independent clocks
/// (specs/performance-and-tests.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cadence {
    pub sample: Duration,
    pub graph: Duration,
    pub label: Duration,
}

impl Default for Cadence {
    fn default() -> Self {
        Self {
            sample: Duration::from_millis(500),
            graph: Duration::from_millis(500),
            label: Duration::from_secs(1),
        }
    }
}

/// Fires at most once per period on a monotonic timeline; missed periods are skipped, not replayed.
#[derive(Clone, Debug)]
pub struct Ticker {
    period: Duration,
    next: Option<Duration>,
}

impl Ticker {
    pub fn new(period: Duration) -> Self {
        assert!(!period.is_zero(), "ticker period must be positive");
        Self { period, next: None }
    }

    pub fn due(&mut self, now: Duration) -> bool {
        match self.next {
            Some(next) if now < next => false,
            Some(mut next) => {
                while next <= now {
                    next += self.period;
                }
                self.next = Some(next);
                true
            }
            None => {
                self.next = Some(now + self.period);
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    #[test]
    fn fires_once_per_period_and_skips_missed() {
        let mut t = Ticker::new(MS(1000));
        let fired: Vec<u64> = [0, 500, 999, 1000, 1500, 4200, 4900, 5000]
            .into_iter()
            .filter(|&ms| t.due(MS(ms)))
            .collect();
        assert_eq!(fired, [0, 1000, 4200, 5000]);
    }
}
