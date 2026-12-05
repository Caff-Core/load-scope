//! Desktop side of the privileged boundary (AC-006). The desktop stays unprivileged: it asks the
//! helper to act and reads polkit's own authorization state for the shield. Blocking: call from
//! background tasks only.

use monitor_core::ProcessId;
use process_control::{Action, Outcome, admin};
use std::{
    collections::HashMap,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zbus::{Connection, OwnedVariant, Variant};

const LINUX_ONLY: &str = "administrator actions are available only on Linux for now";
const POLKIT: &str = "org.freedesktop.PolicyKit1";
const POLKIT_PATH: &str = "/org/freedesktop/PolicyKit1/Authority";
const POLKIT_IFACE: &str = "org.freedesktop.PolicyKit1.Authority";

/// Asks the helper to act; polkit prompts if no authorization is held.
pub fn request(target: ProcessId, action: Action) -> Outcome {
    if cfg!(not(target_os = "linux")) {
        return Outcome::Unsupported(LINUX_ONLY.into());
    }
    let reply = zbus::block_on(async {
        let conn = Connection::system().await?;
        conn.call_method(
            Some(admin::BUS_NAME),
            admin::OBJECT_PATH,
            Some(admin::INTERFACE),
            "SignalProcess",
            &(target.pid, target.start_ticks, action.to_wire()),
        )
        .await?
        .body()
        .deserialize::<(String, bool, String)>()
    });
    match reply {
        Ok((kind, exited, detail)) => Outcome::from_wire(&kind, exited, &detail),
        Err(e) if e.to_string().contains("ServiceUnknown") => {
            Outcome::Unsupported("the administrator helper is not installed".into())
        }
        Err(e) => Outcome::Unsupported(e.to_string()),
    }
}

/// Whether the system bus can start the helper (installed) or already runs it. Never prompts.
#[cfg(target_os = "linux")]
pub fn helper_installed() -> Result<bool, String> {
    zbus::block_on(async {
        let conn = Connection::system().await?;
        let mut names = Vec::new();
        for method in ["ListActivatableNames", "ListNames"] {
            names.extend(
                conn.call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    method,
                    &(),
                )
                .await?
                .body()
                .deserialize::<Vec<String>>()?,
            );
        }
        Ok(names.iter().any(|n| n == admin::BUS_NAME))
    })
    .map_err(|e: zbus::Error| e.to_string())
}

/// What polkit currently says about administrator actions for this desktop process.
#[derive(Clone, Debug, PartialEq)]
pub enum Shield {
    Locked,
    /// `expires` is shown only when polkit exposes it for a temporary authorization.
    Authorized {
        expires: Option<SystemTime>,
    },
    Unavailable(String),
}

pub fn shield() -> Shield {
    check(admin::POLKIT_ACTION)
}

/// Non-interactive check (flags 0): never prompts.
fn check(action_id: &str) -> Shield {
    if cfg!(not(target_os = "linux")) {
        return Shield::Unavailable(LINUX_ONLY.into());
    }
    let Some(start) = std::fs::read_to_string("/proc/self/stat")
        .ok()
        .and_then(|t| collectors::linux::parse::pid_stat(&t))
    else {
        return Shield::Unavailable("cannot read own process start time".into());
    };
    let subject = (
        "unix-process",
        HashMap::from([
            ("pid", Variant::from(std::process::id())),
            ("start-time", Variant::from(start.start_ticks)),
        ]),
    );
    type Temporary = (
        String,
        String,
        (String, HashMap<String, OwnedVariant>),
        u64,
        u64,
    );
    let result = zbus::block_on(async {
        let conn = Connection::system().await?;
        let (authorized, _, _) = conn
            .call_method(
                Some(POLKIT),
                POLKIT_PATH,
                Some(POLKIT_IFACE),
                "CheckAuthorization",
                &(&subject, action_id, HashMap::<&str, &str>::new(), 0u32, ""),
            )
            .await?
            .body()
            .deserialize::<(bool, bool, HashMap<String, String>)>()?;
        if !authorized {
            return Ok(Shield::Locked);
        }
        let temporary = conn
            .call_method(
                Some(POLKIT),
                POLKIT_PATH,
                Some(POLKIT_IFACE),
                "EnumerateTemporaryAuthorizations",
                &(&subject,),
            )
            .await?
            .body()
            .deserialize::<Vec<Temporary>>()?;
        let expires = temporary
            .iter()
            .filter(|t| t.1 == action_id)
            .map(|t| t.4)
            .max()
            .map(|s| UNIX_EPOCH + Duration::from_secs(s));
        Ok(Shield::Authorized { expires })
    });
    result.unwrap_or_else(|e: zbus::Error| Shield::Unavailable(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::{Shield, check};

    /// Opt-in: needs a system bus and polkit. Checks the wire format against real polkit using
    /// an action every polkit install defines, without prompting.
    #[test]
    fn native_polkit_check_parses() {
        if std::env::var_os("LOAD_SCOPE_NATIVE_POLKIT").is_none() {
            eprintln!("skipped: set LOAD_SCOPE_NATIVE_POLKIT=1 to run");
            return;
        }
        let state = check("org.freedesktop.policykit.exec");
        assert!(
            matches!(state, Shield::Locked | Shield::Authorized { .. }),
            "{state:?}"
        );
    }
}
