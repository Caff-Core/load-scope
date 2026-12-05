//! Baseline host collector through `sysinfo` (AC-008): CPU, memory and processes on platforms
//! without a native adapter (Windows, macOS). Built everywhere so it is tested on Linux too.
//! Values sysinfo cannot provide faithfully here (disk, network, memory pressure, per-process
//! storage I/O, grouping) are unavailable, never zero.

use crate::{Source, linux::ProcessDetails};
use monitor_core::{
    CpuSample, HostSnapshot, IoSample, MemorySample, ProcessId, ProcessRow, Reading,
};
use std::{collections::HashSet, sync::Arc, time::Duration};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind, Users};

const PROCESS_REFRESH: Duration = Duration::from_secs(1);

pub struct BaselineSource {
    sys: Result<System, Arc<str>>,
    users: Option<Users>,
    /// CPU usage is a difference between refreshes: the first one has no value yet.
    cpu_primed: bool,
    /// Processes already refreshed once, so their CPU usage is a real difference.
    seen: HashSet<Pid>,
    processes_at: Option<Duration>,
    processes: Arc<[ProcessRow]>,
}

impl Default for BaselineSource {
    fn default() -> Self {
        Self {
            sys: System::new().map_err(|e| e.to_string().into()),
            users: Users::new_with_refreshed_list().ok(),
            cpu_primed: false,
            seen: HashSet::new(),
            processes_at: None,
            processes: Arc::from([]),
        }
    }
}

fn refresh_kind() -> ProcessRefreshKind {
    ProcessRefreshKind::nothing()
        .with_cpu()
        .with_memory()
        .with_user(UpdateKind::OnlyIfNotSet)
}

impl BaselineSource {
    fn cpu(sys: &mut System, primed: bool) -> CpuSample {
        sys.refresh_cpu_usage();
        let value = |v: f32| {
            if primed {
                Reading::Value(v.clamp(0.0, 100.0))
            } else {
                Reading::Unavailable
            }
        };
        CpuSample {
            total_percent: value(sys.global_cpu_usage()),
            per_cpu_percent: sys.cpus().iter().map(|c| value(c.usage())).collect(),
        }
    }

    fn memory(sys: &mut System) -> MemorySample {
        sys.refresh_memory();
        let total = sys.total_memory();
        if total == 0 {
            return MemorySample::unavailable();
        }
        MemorySample {
            total: Reading::Value(total),
            // Same definition as Linux: total − available, so reclaimable cache is not "used".
            used: Reading::Value(total.saturating_sub(sys.available_memory())),
            cached: Reading::Unavailable,
            swap_total: Reading::Value(sys.total_swap()),
            swap_used: Reading::Value(sys.used_swap()),
            pressure: Reading::Unavailable,
        }
    }

    fn processes(&mut self, at: Duration) -> Arc<[ProcessRow]> {
        let Ok(sys) = &mut self.sys else {
            return Arc::from([]);
        };
        if self
            .processes_at
            .is_some_and(|t| at.saturating_sub(t) < PROCESS_REFRESH)
        {
            return self.processes.clone();
        }
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, refresh_kind());
        let users = self.users.as_ref();
        self.processes = sys
            .processes()
            .iter()
            .map(|(pid, p)| ProcessRow {
                id: ProcessId {
                    pid: pid.as_u32(),
                    start_ticks: p.start_time(),
                },
                name: p.name().to_string_lossy().into(),
                user: p
                    .user_id()
                    .and_then(|u| users?.get_user_by_id(u))
                    .map_or(Reading::Unavailable, |u| Reading::Value(u.name().into())),
                cpu_percent: if self.seen.contains(pid) {
                    Reading::Value(p.cpu_usage())
                } else {
                    Reading::Unavailable
                },
                memory_bytes: Reading::Value(p.memory()),
                // shortcut: sysinfo's per-process I/O mixes storage with other I/O on Windows;
                // add a native storage counter before showing it.
                disk_io: Reading::Unavailable,
                group: Reading::Unavailable,
                parent: p.parent().map(Pid::as_u32),
            })
            .collect();
        self.seen = sys.processes().keys().copied().collect();
        self.processes_at = Some(at);
        self.processes.clone()
    }
}

impl Source for BaselineSource {
    fn sample(&mut self, seq: u64, at: Duration) -> HostSnapshot {
        let (cpu, memory) = match &mut self.sys {
            Ok(sys) => (Self::cpu(sys, self.cpu_primed), Self::memory(sys)),
            Err(why) => (
                CpuSample {
                    total_percent: Reading::Error(why.clone()),
                    per_cpu_percent: Arc::from([]),
                },
                MemorySample::unavailable(),
            ),
        };
        self.cpu_primed = true;
        HostSnapshot {
            seq,
            at,
            cpu,
            memory,
            disk: IoSample::unavailable(),
            network: IoSample::unavailable(),
            processes: self.processes(at),
        }
    }

    fn resume(&mut self) {
        self.cpu_primed = false;
        self.seen.clear();
        self.processes_at = None;
    }
}

/// `None` when `id` no longer names a running process (exited, or its PID was reused).
pub fn process_details(id: ProcessId) -> Option<ProcessDetails> {
    let mut sys = System::new().ok()?;
    let pid = Pid::from_u32(id.pid);
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_cwd(UpdateKind::Always),
    );
    let p = sys
        .process(pid)
        .filter(|p| p.start_time() == id.start_ticks)?;
    let cmd: Vec<_> = p.cmd().iter().map(|a| a.to_string_lossy()).collect();
    Some(ProcessDetails {
        cwd: p.cwd().map_or(Reading::Unavailable, |c| {
            Reading::Value(c.to_string_lossy().into())
        }),
        cmdline: if cmd.is_empty() {
            Reading::Unavailable
        } else {
            Reading::Value(cmd.join(" ").into())
        },
        nice: Reading::Unavailable,
        suspended: Reading::Unavailable,
        cpus: Reading::Unavailable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Live: CPU waits for a second refresh, memory and the process list are read, and this
    /// process is found with its own details.
    #[test]
    fn live_baseline_reads_cpu_memory_and_processes() {
        let mut src = BaselineSource::default();
        let first = src.sample(0, Duration::ZERO);
        assert_eq!(
            first.cpu.total_percent,
            Reading::Unavailable,
            "no difference yet"
        );
        assert!(
            first
                .processes
                .iter()
                .all(|p| p.cpu_percent == Reading::Unavailable)
        );
        std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL.max(PROCESS_REFRESH));
        let s = src.sample(1, PROCESS_REFRESH);
        assert!(s.cpu.total_percent.value().is_some());
        assert!(!s.cpu.per_cpu_percent.is_empty());
        assert!(s.memory.total.value().is_some_and(|t| t > 0));
        let me = s
            .processes
            .iter()
            .find(|p| p.id.pid == std::process::id())
            .expect("own process listed");
        assert!(me.cpu_percent.value().is_some(), "{me:?}");
        assert!(me.memory_bytes.value().is_some_and(|m| m > 0));
        assert_eq!(me.disk_io, Reading::Unavailable);
        let d = process_details(me.id).expect("own details");
        assert!(matches!(d.cmdline, Reading::Value(_)), "{d:?}");
        let stale = ProcessId {
            start_ticks: me.id.start_ticks + 1,
            ..me.id
        };
        assert!(process_details(stale).is_none(), "reused PID not matched");
        src.resume();
        let resumed = src.sample(2, PROCESS_REFRESH * 3);
        assert_eq!(resumed.cpu.total_percent, Reading::Unavailable);
    }
}
