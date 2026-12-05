//! The privileged boundary (AC-006), independent of D-Bus so it can be tested with a mock
//! authorizer. The helper resolves the caller from the bus, asks polkit, and calls [`handle`].

use crate::{Action, Outcome, Scope, act_in, identity};
use monitor_core::ProcessId;
use std::time::Duration;

pub const BUS_NAME: &str = "dev.caffcore.LoadScope.Helper";
pub const OBJECT_PATH: &str = "/dev/caffcore/LoadScope/Helper";
pub const INTERFACE: &str = "dev.caffcore.LoadScope.Helper1";
/// The only polkit action the helper checks; future capabilities get their own action IDs.
pub const POLKIT_ACTION: &str = "dev.caffcore.LoadScope.signal-process";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Authorization {
    Authorized,
    /// Refused, or a temporary authorization expired and was not renewed.
    NotAuthorized,
    /// The user dismissed the prompt.
    Cancelled,
    Error(String),
}

/// Checks that need no authorization; a stale or forbidden target never triggers a prompt.
pub fn precheck(target: ProcessId, helper_pid: u32) -> Result<(), Outcome> {
    if target.pid <= 1 || target.pid == helper_pid {
        return Err(Outcome::Unsupported(
            "refusing to signal init or the helper".into(),
        ));
    }
    match identity(target.pid) {
        None => Err(Outcome::Exited),
        Some((start, _)) if start != target.start_ticks => Err(Outcome::Replaced),
        Some(_) => Ok(()),
    }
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

#[cfg(test)]
mod tests {
    use super::*;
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

    #[test]
    fn stale_target_is_refused_without_prompting() {
        let (mut child, mut id) = sleeper();
        id.start_ticks += 1;
        let outcome = handle(id, Action::Kill, 0, || panic!("must not prompt"), WAIT);
        assert_eq!(outcome, Outcome::Replaced);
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
        assert_eq!(Action::from_wire("kill"), Some(Action::Kill));
        assert_eq!(Action::from_wire("stop"), None);
    }
}
