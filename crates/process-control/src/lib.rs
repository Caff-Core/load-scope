//! Process actions (AC-005). Every action names its target by identity (pid + start time),
//! pins it with a pidfd, revalidates identity and ownership, and only then signals.

use collectors::{
    linux::parse,
    ports::{Owner, PortScan},
};
use monitor_core::ProcessId;
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fd::OwnedFd,
    io::Errno,
    process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal},
};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// SIGTERM: ask the process to exit.
    EndTask,
    /// SIGKILL: stop immediately, no cleanup. Confirm separately.
    Kill,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Action::EndTask => "End Task",
            Action::Kill => "Kill",
        }
    }

    pub fn to_wire(self) -> &'static str {
        match self {
            Action::EndTask => "end-task",
            Action::Kill => "kill",
        }
    }

    pub fn from_wire(s: &str) -> Option<Self> {
        [Action::EndTask, Action::Kill]
            .into_iter()
            .find(|a| a.to_wire() == s)
    }

    fn signal(self) -> Signal {
        match self {
            Action::EndTask => Signal::TERM,
            Action::Kill => Signal::KILL,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Signal delivered; `exited` tells whether the process ended within the wait.
    Signalled {
        exited: bool,
    },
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
fn identity(pid: u32) -> Option<(u64, u32)> {
    let dir = format!("/proc/{pid}");
    let stat = parse::pid_stat(&std::fs::read_to_string(format!("{dir}/stat")).ok()?)?;
    let uid = parse::status_uid(&std::fs::read_to_string(format!("{dir}/status")).ok()?)?;
    Some((stat.start_ticks, uid))
}

/// Opens a pidfd for `target` and confirms it is still the same process (and, for
/// [`Scope::OwnProcesses`], owned by the caller).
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

pub fn act_in(target: ProcessId, action: Action, wait: Duration, scope: Scope) -> Outcome {
    let fd = match pin(target, scope) {
        Ok(fd) => fd,
        Err(outcome) => return outcome,
    };
    match pidfd_send_signal(&fd, action.signal()) {
        Ok(()) => {}
        Err(Errno::PERM) => return Outcome::Denied,
        Err(Errno::SRCH) => return Outcome::Exited,
        Err(e) => return Outcome::Unsupported(e.to_string()),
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

#[cfg(test)]
mod tests;
