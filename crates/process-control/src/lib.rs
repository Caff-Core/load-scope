//! Process actions (AC-005, AC-008). Every action names its target by identity (pid + start
//! time), pins it with a pidfd, revalidates identity and ownership, and only then acts.
//! Actions are Linux-only for now; elsewhere every action reports itself unsupported.

#[cfg(target_os = "linux")]
use collectors::linux::parse;
use collectors::ports::{Owner, PortScan};
use monitor_core::ProcessId;
#[cfg(target_os = "linux")]
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fd::OwnedFd,
    io::Errno,
    process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal, setpriority_process},
    thread::{CpuSet, sched_setaffinity},
};
use std::{fmt, time::Duration};

/// A set of logical processors, up to the kernel's default `CPU_SETSIZE` of 1024.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cpus([u64; 16]);

impl Cpus {
    pub const MAX: usize = 1024;

    /// Parses a list such as `0-3,8` (the `taskset -c` and `Cpus_allowed_list` form).
    /// Empty sets, reversed ranges and CPUs past [`Self::MAX`] are refused.
    pub fn parse(list: &str) -> Option<Self> {
        let mut set = Cpus::default();
        for part in list.split(',').map(str::trim) {
            let (a, b) = part.split_once('-').unwrap_or((part, part));
            let (a, b): (usize, usize) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
            if a > b || b >= Self::MAX {
                return None;
            }
            for c in a..=b {
                set.0[c / 64] |= 1 << (c % 64);
            }
        }
        (set != Cpus::default()).then_some(set)
    }

    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        (0..Self::MAX).filter(|&c| self.0[c / 64] & (1 << (c % 64)) != 0)
    }

    #[cfg(target_os = "linux")]
    fn to_set(self) -> CpuSet {
        let mut set = CpuSet::new();
        for c in self.iter().filter(|&c| c < CpuSet::MAX_CPU) {
            set.set(c);
        }
        set
    }
}

/// The list form `0-3,8`, which [`Cpus::parse`] reads back.
impl fmt::Display for Cpus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let cpus: Vec<usize> = self.iter().collect();
        let mut parts = Vec::new();
        let mut i = 0;
        while i < cpus.len() {
            let start = cpus[i];
            while i + 1 < cpus.len() && cpus[i + 1] == cpus[i] + 1 {
                i += 1;
            }
            parts.push(if cpus[i] == start {
                start.to_string()
            } else {
                format!("{start}-{}", cpus[i])
            });
            i += 1;
        }
        f.write_str(&parts.join(","))
    }
}

/// Lowest and highest nice values on Linux; lower runs first.
pub const NICE_RANGE: std::ops::RangeInclusive<i8> = -20..=19;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// SIGTERM: ask the process to exit.
    EndTask,
    /// SIGKILL: stop immediately, no cleanup. Confirm separately.
    Kill,
    /// SIGSTOP: pause every thread until resumed.
    Suspend,
    /// SIGCONT: continue a suspended process.
    Resume,
    /// Nice value for every thread. Raising priority (lower nice) usually needs administrator
    /// rights.
    Priority(i8),
    /// Processors every thread may run on.
    Affinity(Cpus),
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Action::EndTask => "End Task",
            Action::Kill => "Kill",
            Action::Suspend => "Suspend",
            Action::Resume => "Resume",
            Action::Priority(_) => "Set priority",
            Action::Affinity(_) => "Set affinity",
        }
    }

    pub fn to_wire(self) -> String {
        match self {
            Action::EndTask => "end-task".into(),
            Action::Kill => "kill".into(),
            Action::Suspend => "suspend".into(),
            Action::Resume => "resume".into(),
            Action::Priority(n) => format!("priority:{n}"),
            Action::Affinity(c) => format!("affinity:{c}"),
        }
    }

    /// Strict parse of [`Self::to_wire`]; anything else, including out-of-range values, is `None`.
    pub fn from_wire(s: &str) -> Option<Self> {
        match s {
            "end-task" => Some(Action::EndTask),
            "kill" => Some(Action::Kill),
            "suspend" => Some(Action::Suspend),
            "resume" => Some(Action::Resume),
            _ => {
                if let Some(n) = s.strip_prefix("priority:") {
                    let n: i8 = n.parse().ok()?;
                    NICE_RANGE.contains(&n).then_some(Action::Priority(n))
                } else {
                    Cpus::parse(s.strip_prefix("affinity:")?).map(Action::Affinity)
                }
            }
        }
    }

    /// The polkit action the helper checks: signals and scheduling changes are authorized
    /// separately.
    pub fn polkit_action(self) -> &'static str {
        match self {
            Action::Priority(_) | Action::Affinity(_) => admin::TUNE_POLKIT_ACTION,
            _ => admin::POLKIT_ACTION,
        }
    }

    #[cfg(target_os = "linux")]
    fn signal(self) -> Option<Signal> {
        match self {
            Action::EndTask => Some(Signal::TERM),
            Action::Kill => Some(Signal::KILL),
            Action::Suspend => Some(Signal::STOP),
            Action::Resume => Some(Signal::CONT),
            Action::Priority(_) | Action::Affinity(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Signal delivered; `exited` tells whether the process ended within the wait.
    Signalled {
        exited: bool,
    },
    /// Suspend, resume, priority or affinity took effect on every thread.
    Applied,
    /// The target had already exited.
    Exited,
    /// The PID now belongs to a different process; nothing was signalled.
    Replaced,
    /// The process belongs to another user (or the kernel refused); nothing was signalled.
    Denied,
    /// Administrator authorization was refused or has expired; nothing was signalled.
    NotAuthorized,
    /// The authorization prompt was dismissed; nothing was signalled.
    Cancelled,
    Unsupported(String),
}

impl Outcome {
    /// D-Bus encoding: (kind, exited, detail).
    pub fn to_wire(&self) -> (String, bool, String) {
        let (kind, exited, detail) = match self {
            Outcome::Signalled { exited } => ("signalled", *exited, ""),
            Outcome::Applied => ("applied", false, ""),
            Outcome::Exited => ("exited", false, ""),
            Outcome::Replaced => ("replaced", false, ""),
            Outcome::Denied => ("denied", false, ""),
            Outcome::NotAuthorized => ("not-authorized", false, ""),
            Outcome::Cancelled => ("cancelled", false, ""),
            Outcome::Unsupported(d) => ("unsupported", false, d.as_str()),
        };
        (kind.into(), exited, detail.into())
    }

    pub fn from_wire(kind: &str, exited: bool, detail: &str) -> Self {
        match kind {
            "signalled" => Outcome::Signalled { exited },
            "applied" => Outcome::Applied,
            "exited" => Outcome::Exited,
            "replaced" => Outcome::Replaced,
            "denied" => Outcome::Denied,
            "not-authorized" => Outcome::NotAuthorized,
            "cancelled" => Outcome::Cancelled,
            "unsupported" => Outcome::Unsupported(detail.into()),
            other => Outcome::Unsupported(format!("unknown helper reply {other:?}")),
        }
    }
}

/// Whose processes an action may target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The desktop: only processes of the calling user.
    OwnProcesses,
    /// The privileged helper, after polkit authorized the caller.
    AnyUser,
}

/// (start ticks, real uid) of a live PID.
#[cfg(target_os = "linux")]
fn identity(pid: u32) -> Option<(u64, u32)> {
    let dir = format!("/proc/{pid}");
    let stat = parse::pid_stat(&std::fs::read_to_string(format!("{dir}/stat")).ok()?)?;
    let uid = parse::status_uid(&std::fs::read_to_string(format!("{dir}/status")).ok()?)?;
    Some((stat.start_ticks, uid))
}

/// Opens a pidfd for `target` and confirms it is still the same process (and, for
/// [`Scope::OwnProcesses`], owned by the caller).
#[cfg(target_os = "linux")]
fn pin(target: ProcessId, scope: Scope) -> Result<OwnedFd, Outcome> {
    let pid = i32::try_from(target.pid)
        .ok()
        .and_then(Pid::from_raw)
        .ok_or_else(|| Outcome::Unsupported(format!("invalid pid {}", target.pid)))?;
    let fd = match pidfd_open(pid, PidfdFlags::empty()) {
        Ok(fd) => fd,
        Err(Errno::SRCH) => return Err(Outcome::Exited),
        Err(Errno::NOSYS) => return Err(Outcome::Unsupported("kernel lacks pidfd".into())),
        Err(e) => return Err(Outcome::Unsupported(e.to_string())),
    };
    // The pidfd now pins one process; checking identity after opening it rules out reuse.
    match identity(target.pid) {
        None => Err(Outcome::Exited),
        Some((start, _)) if start != target.start_ticks => Err(Outcome::Replaced),
        Some((_, uid))
            if scope == Scope::OwnProcesses && uid != rustix::process::getuid().as_raw() =>
        {
            Err(Outcome::Denied)
        }
        Some(_) => Ok(fd),
    }
}

/// Performs `action` on a same-user process and waits up to `wait` for it to exit.
/// Blocking: call off the UI thread.
pub fn act(target: ProcessId, action: Action, wait: Duration) -> Outcome {
    act_in(target, action, wait, Scope::OwnProcesses)
}

#[cfg(target_os = "linux")]
fn exited_now(fd: &OwnedFd) -> bool {
    poll(
        &mut [PollFd::new(fd, PollFlags::IN)],
        Some(&Timespec::default()),
    )
    .is_ok_and(|n| n > 0)
}

/// Applies a priority or affinity change to every thread: on Linux both are per thread, so
/// changing only the main thread would leave the others as they were. Threads that exit
/// meanwhile are skipped.
#[cfg(target_os = "linux")]
fn tune(pid: u32, action: Action) -> Result<(), Errno> {
    let tasks = std::fs::read_dir(format!("/proc/{pid}/task")).map_err(|_| Errno::SRCH)?;
    let mut changed = false;
    for task in tasks.flatten() {
        let Some(tid) = task
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<i32>().ok())
            .and_then(Pid::from_raw)
        else {
            continue;
        };
        let result = match action {
            Action::Priority(n) => setpriority_process(Some(tid), n.into()),
            Action::Affinity(cpus) => sched_setaffinity(Some(tid), &cpus.to_set()),
            _ => return Ok(()),
        };
        match result {
            Ok(()) => changed = true,
            Err(Errno::SRCH) => {}
            // shortcut: threads already changed keep the change; roll back if partial results matter.
            Err(e) => return Err(e),
        }
    }
    if changed { Ok(()) } else { Err(Errno::SRCH) }
}

#[cfg(not(target_os = "linux"))]
pub fn act_in(_: ProcessId, _: Action, _: Duration, _: Scope) -> Outcome {
    Outcome::Unsupported("process actions are not available on this platform yet".into())
}

#[cfg(target_os = "linux")]
pub fn act_in(target: ProcessId, action: Action, wait: Duration, scope: Scope) -> Outcome {
    let fd = match pin(target, scope) {
        Ok(fd) => fd,
        Err(outcome) => return outcome,
    };
    let Some(signal) = action.signal() else {
        // No pidfd form of setpriority or sched_setaffinity exists: they name threads by ID.
        // The pidfd pins the process; if it has exited afterwards the IDs may name another
        // process, so that case is reported rather than claimed as applied.
        let result = tune(target.pid, action);
        if exited_now(&fd) {
            return Outcome::Exited;
        }
        return match result {
            Ok(()) => Outcome::Applied,
            Err(Errno::PERM | Errno::ACCESS) => Outcome::Denied,
            Err(Errno::SRCH) => Outcome::Exited,
            Err(Errno::INVAL) if matches!(action, Action::Affinity(_)) => {
                Outcome::Unsupported("none of the chosen processors is available to it".into())
            }
            Err(e) => Outcome::Unsupported(e.to_string()),
        };
    };
    match pidfd_send_signal(&fd, signal) {
        Ok(()) => {}
        Err(Errno::PERM) => return Outcome::Denied,
        Err(Errno::SRCH) => return Outcome::Exited,
        Err(e) => return Outcome::Unsupported(e.to_string()),
    }
    if matches!(action, Action::Suspend | Action::Resume) {
        return Outcome::Applied;
    }
    let timeout = Timespec::try_from(wait).unwrap_or(Timespec {
        tv_sec: 5,
        tv_nsec: 0,
    });
    // A pidfd becomes readable when its process exits.
    let exited = poll(&mut [PollFd::new(&fd, PollFlags::IN)], Some(&timeout)).is_ok_and(|n| n > 0);
    Outcome::Signalled { exited }
}

/// The state of a port after acting on one of its owners.
#[derive(Clone, Debug, PartialEq)]
pub enum PortAfter {
    Clear,
    /// The targeted process still holds a socket on the port.
    StillOccupied,
    /// A socket remains whose owner we cannot see.
    OwnershipIncomplete,
    /// Other processes hold the port now (a sibling owner or a respawned listener).
    NewListener(Vec<Owner>),
}

pub fn port_after(scan: &PortScan, port: u16, target: ProcessId) -> PortAfter {
    let sockets: Vec<_> = scan.on_port(port).collect();
    if sockets.is_empty() {
        PortAfter::Clear
    } else if sockets
        .iter()
        .any(|s| s.owners.iter().any(|o| o.id == target))
    {
        PortAfter::StillOccupied
    } else if sockets.iter().any(|s| s.owners.is_empty()) {
        PortAfter::OwnershipIncomplete
    } else {
        let mut owners: Vec<Owner> = sockets.iter().flat_map(|s| s.owners.clone()).collect();
        owners.dedup_by_key(|o| o.id);
        PortAfter::NewListener(owners)
    }
}

pub mod admin;

#[cfg(all(test, target_os = "linux"))]
mod tests;
