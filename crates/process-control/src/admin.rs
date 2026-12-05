//! The privileged boundary (AC-006), independent of D-Bus so it can be tested with a mock
//! authorizer. The helper resolves the caller from the bus, asks polkit, and calls [`handle`].

use crate::{Action, Outcome, Scope, act_in};
use monitor_core::ProcessId;
use std::time::Duration;

pub const BUS_NAME: &str = "dev.caffcore.LoadScope.Helper";
pub const OBJECT_PATH: &str = "/dev/caffcore/LoadScope/Helper";
pub const INTERFACE: &str = "dev.caffcore.LoadScope.Helper1";
/// Polkit action for signals: end, kill, suspend, resume.
pub const POLKIT_ACTION: &str = "dev.caffcore.LoadScope.signal-process";
/// Polkit action for scheduling changes: priority and affinity.
pub const TUNE_POLKIT_ACTION: &str = "dev.caffcore.LoadScope.tune-process";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Authorization {
    Authorized,
    /// Refused, or a temporary authorization expired and was not renewed.
    NotAuthorized,
    /// The user dismissed the prompt.
    Cancelled,
    Error(String),
}

/// Checks that need no authorization. It deliberately does not look the target up: the helper
/// runs as root and could see processes hidden from the caller (`hidepid`), so whether a PID
/// exists is only reported after polkit authorizes the caller. The desktop rejects stale targets
/// before calling, so a stale target reaching the prompt needs a race.
pub fn precheck(target: ProcessId, helper_pid: u32) -> Result<(), Outcome> {
    if target.pid <= 1 || target.pid == helper_pid {
        return Err(Outcome::Unsupported(
            "refusing to signal init or the helper".into(),
        ));
    }
    Ok(())
}

/// Runs an authorized action. Identity is revalidated after pinning, because the prompt may
/// have been open for minutes.
pub fn execute(target: ProcessId, action: Action, auth: Authorization, wait: Duration) -> Outcome {
    match auth {
        Authorization::Authorized => act_in(target, action, wait, Scope::AnyUser),
        Authorization::NotAuthorized => Outcome::NotAuthorized,
        Authorization::Cancelled => Outcome::Cancelled,
        Authorization::Error(e) => Outcome::Unsupported(format!("authorization failed: {e}")),
    }
}

/// [`precheck`], then `authorize` (which may prompt), then [`execute`].
pub fn handle(
    target: ProcessId,
    action: Action,
    helper_pid: u32,
    authorize: impl FnOnce() -> Authorization,
    wait: Duration,
) -> Outcome {
    if let Err(outcome) = precheck(target, helper_pid) {
        return outcome;
    }
    execute(target, action, authorize(), wait)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::identity;
    use std::process::{Child, Command};

    fn sleeper() -> (Child, ProcessId) {
        let child = Command::new("sleep").arg("30").spawn().unwrap();
        let (start_ticks, _) = identity(child.id()).unwrap();
        let id = ProcessId {
            pid: child.id(),
            start_ticks,
        };
        (child, id)
    }

    const WAIT: Duration = Duration::from_secs(5);

    #[test]
    fn rejection_cancellation_and_expiry_leave_the_target_untouched() {
        let (mut child, id) = sleeper();
        for (auth, expected) in [
            (Authorization::NotAuthorized, Outcome::NotAuthorized),
            (Authorization::Cancelled, Outcome::Cancelled),
            (
                Authorization::Error("bus".into()),
                Outcome::Unsupported("authorization failed: bus".into()),
            ),
        ] {
            assert_eq!(handle(id, Action::Kill, 0, || auth, WAIT), expected);
            assert!(
                child.try_wait().unwrap().is_none(),
                "target must survive {expected:?}"
            );
        }
        let _ = (child.kill(), child.wait());
    }

    #[test]
    fn authorized_request_signals_through_the_helper_path() {
        let (mut child, id) = sleeper();
        assert_eq!(
            handle(id, Action::EndTask, 0, || Authorization::Authorized, WAIT),
            Outcome::Signalled { exited: true }
        );
        let _ = child.wait();
    }

    /// Unauthorized callers learn nothing about the target; authorized ones get the real result.
    #[test]
    fn stale_target_is_only_reported_after_authorization() {
        let (mut child, mut id) = sleeper();
        id.start_ticks += 1;
        let gone = ProcessId {
            pid: u32::MAX - 1,
            start_ticks: 0,
        };
        for t in [id, gone] {
            let refused = handle(t, Action::Kill, 0, || Authorization::NotAuthorized, WAIT);
            assert_eq!(refused, Outcome::NotAuthorized);
        }
        let authorized = handle(id, Action::Kill, 0, || Authorization::Authorized, WAIT);
        assert_eq!(authorized, Outcome::Replaced);
        assert!(child.try_wait().unwrap().is_none());
        let _ = (child.kill(), child.wait());
        assert!(matches!(
            handle(
                ProcessId {
                    pid: 1,
                    start_ticks: 0
                },
                Action::Kill,
                0,
                || panic!(),
                WAIT
            ),
            Outcome::Unsupported(_)
        ));
        assert!(matches!(
            handle(
                ProcessId {
                    pid: 77,
                    start_ticks: 0
                },
                Action::Kill,
                77,
                || panic!(),
                WAIT
            ),
            Outcome::Unsupported(_)
        ));
    }

    /// The target exits while the prompt is open: the revalidation after authorization catches it.
    #[test]
    fn target_gone_during_prompt_is_reported() {
        let (mut child, id) = sleeper();
        let outcome = handle(
            id,
            Action::Kill,
            0,
            || {
                child.kill().unwrap();
                child.wait().unwrap();
                Authorization::Authorized
            },
            WAIT,
        );
        assert_eq!(outcome, Outcome::Exited);
    }

    #[test]
    fn wire_round_trip() {
        for o in [
            Outcome::Signalled { exited: true },
            Outcome::Exited,
            Outcome::Replaced,
            Outcome::Denied,
            Outcome::NotAuthorized,
            Outcome::Cancelled,
            Outcome::Unsupported("x".into()),
        ] {
            let (k, e, d) = o.to_wire();
            assert_eq!(Outcome::from_wire(&k, e, &d), o);
        }
        let cpus = crate::Cpus::parse("0-3,8").unwrap();
        for a in [
            Action::EndTask,
            Action::Kill,
            Action::Suspend,
            Action::Resume,
            Action::Priority(-20),
            Action::Priority(19),
            Action::Affinity(cpus),
        ] {
            assert_eq!(Action::from_wire(&a.to_wire()), Some(a));
        }
        assert_eq!(Action::Affinity(cpus).to_wire(), "affinity:0-3,8");
        for bad in [
            "stop",
            "priority:20",
            "priority:-21",
            "priority:x",
            "affinity:",
            "affinity:3-1",
            "affinity:1024",
        ] {
            assert_eq!(Action::from_wire(bad), None, "{bad}");
        }
        assert_eq!(Action::Kill.polkit_action(), POLKIT_ACTION);
        assert_eq!(Action::Priority(0).polkit_action(), TUNE_POLKIT_ACTION);
    }
}
