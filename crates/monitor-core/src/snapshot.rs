use std::{sync::Arc, time::Duration};

/// A measured value or the explicit reason it is missing. Never substitute zero for a missing value.
#[derive(Clone, Debug, PartialEq)]
pub enum Reading<T> {
    Value(T),
    /// The platform or hardware does not provide it.
    Unavailable,
    /// The OS refused access (permissions).
    Denied,
    /// The last value is too old to trust.
    Stale,
    Error(Arc<str>),
}

impl<T: Copy> Reading<T> {
    pub fn value(&self) -> Option<T> {
        match self {
            Reading::Value(v) => Some(*v),
            _ => None,
        }
    }
}

/// Stable process identity: a PID alone can be recycled, so pair it with the start time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProcessId {
    pub pid: u32,
    /// Process start time in clock ticks since boot (Linux /proc/<pid>/stat field 22).
    pub start_ticks: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProcessRow {
    pub id: ProcessId,
    pub name: Arc<str>,
    pub user: Reading<Arc<str>>,
    /// 100% per logical processor.
    pub cpu_percent: Reading<f32>,
    pub memory_bytes: Reading<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CpuSample {
    /// Host CPU, 0–100%.
    pub total_percent: Reading<f32>,
    pub per_cpu_percent: Arc<[Reading<f32>]>,
}

impl CpuSample {
    /// Index and load of the busiest logical processor with a value.
    pub fn busiest(&self) -> Option<(usize, f32)> {
        self.per_cpu_percent
            .iter()
            .enumerate()
            .filter_map(|(i, r)| r.value().map(|v| (i, v)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
    }
}

/// One timestamped, immutable sample of a host. Cheap to clone and share across windows.
#[derive(Clone, Debug)]
pub struct HostSnapshot {
    /// Monotonic sample sequence number from the source.
    pub seq: u64,
    /// Monotonic time since the source started.
    pub at: Duration,
    pub cpu: CpuSample,
    pub processes: Arc<[ProcessRow]>,
}
