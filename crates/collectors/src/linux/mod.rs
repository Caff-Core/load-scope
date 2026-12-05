//! Linux host collector reading /proc and /sys directly.

pub mod parse;

use crate::Source;
use monitor_core::{
    CpuSample, HostSnapshot, IoSample, MemorySample, ProcessId, ProcessRow, Reading,
    rates::{Counter, busy_percent},
};
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

/// Process list refresh period (specs/performance-and-tests.md: 1 s labels and process refresh).
const PROCESS_REFRESH: Duration = Duration::from_secs(1);

fn read(path: &Path) -> Result<String, Reading<f32>> {
    fs::read_to_string(path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => Reading::Unavailable,
        io::ErrorKind::PermissionDenied => Reading::Denied,
        _ => Reading::Error(e.to_string().into()),
    })
}

/// Reason a value is missing, carried into a reading of another type.
fn missing<T>(r: &Reading<f32>) -> Reading<T> {
    match r {
        Reading::Denied => Reading::Denied,
        Reading::Error(e) => Reading::Error(e.clone()),
        _ => Reading::Unavailable,
    }
}

pub struct LinuxSource {
    proc: PathBuf,
    sys: PathBuf,
    prev_cpu: Option<(parse::Ticks, Vec<parse::Ticks>)>,
    disk: (Counter, Counter),
    net: (Counter, Counter),
    prev_proc: HashMap<ProcessId, (u64, Duration)>,
    processes: Arc<[ProcessRow]>,
    processes_at: Option<Duration>,
    users: HashMap<u32, Arc<str>>,
    clk_tck: f64,
    page: u64,
}

impl Default for LinuxSource {
    fn default() -> Self {
        Self::new("/proc", "/sys")
    }
}

impl LinuxSource {
    pub fn new(proc: impl Into<PathBuf>, sys: impl Into<PathBuf>) -> Self {
        let users = fs::read_to_string("/etc/passwd")
            .map(|t| parse::passwd(&t))
            .unwrap_or_default()
            .into_iter()
            .map(|(uid, name)| (uid, Arc::from(name)))
            .collect();
        Self {
            proc: proc.into(),
            sys: sys.into(),
            prev_cpu: None,
            disk: Default::default(),
            net: Default::default(),
            prev_proc: HashMap::new(),
            processes: Arc::from([]),
            processes_at: None,
            users,
            clk_tck: rustix::param::clock_ticks_per_second() as f64,
            page: rustix::param::page_size() as u64,
        }
    }

    fn cpu(&mut self) -> CpuSample {
        let (total, per_cpu) = match read(&self.proc.join("stat")) {
            Ok(text) => parse::cpu_ticks(&text),
            Err(r) => {
                return CpuSample {
                    total_percent: r,
                    per_cpu_percent: Arc::from([]),
                };
            }
        };
        let Some(total) = total else {
            return CpuSample {
                total_percent: Reading::Error("no aggregate cpu line".into()),
                per_cpu_percent: Arc::from([]),
            };
        };
        let sample = match &self.prev_cpu {
            Some((pt, pc)) => CpuSample {
                total_percent: busy_percent(*pt, total),
                per_cpu_percent: per_cpu
                    .iter()
                    .enumerate()
                    .map(|(i, now)| match pc.get(i) {
                        // A changed processor count (hotplug) is a gap for that sample.
                        Some(prev) if pc.len() == per_cpu.len() => busy_percent(*prev, *now),
                        _ => Reading::Unavailable,
                    })
                    .collect(),
            },
            None => CpuSample {
                total_percent: Reading::Unavailable,
                per_cpu_percent: per_cpu.iter().map(|_| Reading::Unavailable).collect(),
            },
        };
        self.prev_cpu = Some((total, per_cpu));
        sample
    }

    fn memory(&self) -> MemorySample {
        let info = match read(&self.proc.join("meminfo")) {
            Ok(t) => t,
            Err(r) => {
                let mut m = MemorySample::unavailable();
                m.total = missing(&r);
                return m;
            }
        };
        let m = parse::meminfo(&info);
        let get = |k: &str| {
            m.get(k)
                .copied()
                .map_or(Reading::Unavailable, Reading::Value)
        };
        let diff = |a: &str, b: &str| match (m.get(a), m.get(b)) {
            (Some(a), Some(b)) => Reading::Value(a.saturating_sub(*b)),
            _ => Reading::Unavailable,
        };
        let pressure = match read(&self.proc.join("pressure/memory")) {
            Ok(t) => parse::psi_some_avg10(&t).map_or(Reading::Unavailable, Reading::Value),
            Err(r) => r,
        };
        MemorySample {
            total: get("MemTotal"),
            used: diff("MemTotal", "MemAvailable"),
            cached: match (m.get("Cached"), m.get("Buffers")) {
                (Some(c), Some(b)) => Reading::Value(c + b),
                _ => Reading::Unavailable,
            },
            swap_total: get("SwapTotal"),
            swap_used: diff("SwapTotal", "SwapFree"),
            pressure,
        }
    }

    /// Physical devices have a `device` link; partitions, loop, dm and md devices do not.
    fn physical(&self, class: &str, name: &str) -> bool {
        self.sys.join(class).join(name).join("device").exists()
    }

    fn io(&mut self, at: Duration, file: &str, class: &str, disk: bool) -> IoSample {
        let text = match read(&self.proc.join(file)) {
            Ok(t) => t,
            Err(r) => {
                return IoSample {
                    read: missing(&r),
                    write: missing(&r),
                };
            }
        };
        let include = |n: &str| self.physical(class, n);
        let (r, w) = if disk {
            parse::diskstats(&text, include)
        } else {
            parse::net_dev(&text, include)
        };
        let counters = if disk { &mut self.disk } else { &mut self.net };
        IoSample {
            read: counters.0.rate(at, r),
            write: counters.1.rate(at, w),
        }
    }

    fn processes(&mut self, at: Duration) -> Arc<[ProcessRow]> {
        if self
            .processes_at
            .is_some_and(|t| at.saturating_sub(t) < PROCESS_REFRESH)
        {
            return self.processes.clone();
        }
        let mut seen = HashMap::with_capacity(self.prev_proc.len());
        let mut rows = Vec::with_capacity(self.prev_proc.len());
        let Ok(dir) = fs::read_dir(&self.proc) else {
            return self.processes.clone();
        };
        for entry in dir.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|s| s.parse::<u32>().ok())
            else {
                continue;
            };
            // A process can exit between listing and reading; skip it quietly.
            let Some(stat) = fs::read_to_string(entry.path().join("stat"))
                .ok()
                .and_then(|t| parse::pid_stat(&t))
            else {
                continue;
            };
            let id = ProcessId {
                pid,
                start_ticks: stat.start_ticks,
            };
            let cpu = match self.prev_proc.get(&id) {
                Some(&(ticks, t0)) if at > t0 && stat.cpu_ticks >= ticks => Reading::Value(
                    ((stat.cpu_ticks - ticks) as f64 / self.clk_tck / (at - t0).as_secs_f64()
                        * 100.0) as f32,
                ),
                _ => Reading::Unavailable,
            };
            seen.insert(id, (stat.cpu_ticks, at));
            let user = match fs::read_to_string(entry.path().join("status")) {
                Ok(t) => parse::status_uid(&t).map_or(Reading::Unavailable, |uid| {
                    Reading::Value(
                        self.users
                            .get(&uid)
                            .cloned()
                            .unwrap_or_else(|| Arc::from(uid.to_string())),
                    )
                }),
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Reading::Denied,
                Err(_) => Reading::Unavailable,
            };
            rows.push(ProcessRow {
                id,
                name: stat.comm.into(),
                user,
                cpu_percent: cpu,
                memory_bytes: Reading::Value(stat.rss_pages * self.page),
            });
        }
        self.prev_proc = seen;
        self.processes = rows.into();
        self.processes_at = Some(at);
        self.processes.clone()
    }
}

impl Source for LinuxSource {
    fn sample(&mut self, seq: u64, at: Duration) -> HostSnapshot {
        HostSnapshot {
            seq,
            at,
            cpu: self.cpu(),
            memory: self.memory(),
            disk: self.io(at, "diskstats", "block", true),
            network: self.io(at, "net/dev", "class/net", false),
            processes: self.processes(at),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads the real host; skipped where /proc is absent.
    #[test]
    fn samples_this_host() {
        if !Path::new("/proc/stat").exists() {
            eprintln!("skipped: no /proc");
            return;
        }
        let mut src = LinuxSource::default();
        let first = src.sample(0, Duration::ZERO);
        assert_eq!(
            first.cpu.total_percent,
            Reading::Unavailable,
            "warm-up is a gap"
        );
        assert!(matches!(first.memory.total, Reading::Value(t) if t > 0));
        std::thread::sleep(Duration::from_millis(1100));
        let second = src.sample(1, Duration::from_millis(1100));
        let cpu = second.cpu.total_percent.value().expect("cpu after warm-up");
        assert!((0.0..=100.0).contains(&cpu));
        assert_eq!(
            second.cpu.per_cpu_percent.len(),
            std::thread::available_parallelism().unwrap().get()
        );
        let me = std::process::id();
        let row = second
            .processes
            .iter()
            .find(|p| p.id.pid == me)
            .expect("own process listed");
        assert!(
            row.cpu_percent.value().is_some(),
            "own CPU measured on second refresh"
        );
        assert!(matches!(second.disk.read, Reading::Value(v) if v >= 0.0));
    }

    #[test]
    fn missing_proc_is_unavailable_not_zero() {
        let mut src = LinuxSource::new("/nonexistent-proc", "/nonexistent-sys");
        let s = src.sample(0, Duration::ZERO);
        assert_eq!(s.cpu.total_percent, Reading::Unavailable);
        assert_eq!(s.memory.total, Reading::Unavailable);
        assert_eq!(s.disk.read, Reading::Unavailable);
        assert!(s.processes.is_empty());
    }
}
