use std::{sync::Arc, time::Duration};

/// A measured value or the explicit reason it is missing. Never substitute zero for a missing value.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "lowercase")
)]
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
    /// Process start time: clock ticks since boot on Linux (/proc/<pid>/stat field 22),
    /// seconds since the Unix epoch from the sysinfo baseline elsewhere.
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
    /// Storage read + write bytes/s (`/proc/<pid>/io` read_bytes/write_bytes). Excludes
    /// page-cache hits and pipes, unlike broad rchar/wchar I/O.
    pub disk_io: Reading<f64>,
    /// What the process belongs to; unknown membership is a missing reading, never a guess.
    pub group: Reading<Group>,
    /// Parent PID as the kernel reports it; `None` for none (PID 0). A PID can be reused, so
    /// consumers link to a parent only if it started no later than this process.
    pub parent: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupKind {
    /// Started by `load-scope record` (its own cgroup scope).
    Workload,
    Container,
    /// Working directory inside a project (Git root or build manifest).
    Project,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub kind: GroupKind,
    pub label: Arc<str>,
    /// Why the process is in this group, e.g. its cgroup path or working directory.
    pub evidence: Arc<str>,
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

/// Memory in bytes. `used` excludes reclaimable cache (total − available).
#[derive(Clone, Debug, PartialEq)]
pub struct MemorySample {
    pub total: Reading<u64>,
    pub used: Reading<u64>,
    pub cached: Reading<u64>,
    pub swap_total: Reading<u64>,
    pub swap_used: Reading<u64>,
    /// Share of the last 10 s in which some task stalled on memory (PSI "some avg10"), 0–100.
    pub pressure: Reading<f32>,
}

impl MemorySample {
    pub fn unavailable() -> Self {
        Self {
            total: Reading::Unavailable,
            used: Reading::Unavailable,
            cached: Reading::Unavailable,
            swap_total: Reading::Unavailable,
            swap_used: Reading::Unavailable,
            pressure: Reading::Unavailable,
        }
    }
}

/// Throughput in bytes/s for a direction pair: disk read/write or network download/upload.
#[derive(Clone, Debug, PartialEq)]
pub struct IoSample {
    pub read: Reading<f64>,
    pub write: Reading<f64>,
}

impl IoSample {
    pub fn unavailable() -> Self {
        Self {
            read: Reading::Unavailable,
            write: Reading::Unavailable,
        }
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
    pub memory: MemorySample,
    /// Physical disks only; partitions and virtual block devices are excluded.
    pub disk: IoSample,
    /// Physical interfaces only: `read` is download, `write` is upload.
    pub network: IoSample,
    pub processes: Arc<[ProcessRow]>,
}
