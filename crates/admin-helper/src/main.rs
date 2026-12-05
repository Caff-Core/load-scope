//! load-scope-helper: a system-bus service started on demand by D-Bus activation, running as
//! root. It performs typed process actions only after polkit authorizes the calling bus client:
//! signals (end, kill, suspend, resume) under `dev.caffcore.LoadScope.signal-process`, priority
//! and affinity under `dev.caffcore.LoadScope.tune-process`. polkit owns prompting, temporary
//! authorization and expiry; the helper keeps no authorization state. Linux only.
#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]

use monitor_core::ProcessId;
use process_control::{
    Action, Outcome,
    admin::{self, Authorization},
};
use std::{
    collections::HashMap,
    sync::atomic::{AtomicU64, AtomicUsize, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zbus::{Connection, Variant, fdo, interface, message::Header};

const EXIT_WAIT: Duration = Duration::from_secs(3);
/// Exit when idle; the bus starts the helper again on the next request.
const IDLE_EXIT: Duration = Duration::from_secs(120);

static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
static LAST_CALL: AtomicU64 = AtomicU64::new(0);

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Asks polkit about the caller, identified by its unique bus name from the message header.
async fn authorize(conn: &Connection, sender: &str, action_id: &str) -> Authorization {
    const ALLOW_USER_INTERACTION: u32 = 1;
    let subject = (
        "system-bus-name",
        HashMap::from([("name", Variant::from(sender))]),
    );
    let details: HashMap<&str, &str> = HashMap::new();
    let reply = conn
        .call_method(
            Some("org.freedesktop.PolicyKit1"),
            "/org/freedesktop/PolicyKit1/Authority",
            Some("org.freedesktop.PolicyKit1.Authority"),
            "CheckAuthorization",
            &(subject, action_id, details, ALLOW_USER_INTERACTION, ""),
        )
        .await;
    match reply.and_then(|m| {
        m.body()
            .deserialize::<(bool, bool, HashMap<String, String>)>()
    }) {
        Ok((true, _, _)) => Authorization::Authorized,
        Ok((false, _, d)) if d.get("polkit.dismissed").is_some_and(|v| v == "true") => {
            Authorization::Cancelled
        }
        Ok(_) => Authorization::NotAuthorized,
        Err(e) => Authorization::Error(e.to_string()),
    }
}

struct Helper;

#[interface(name = "dev.caffcore.LoadScope.Helper1")]
impl Helper {
    /// Performs a typed action (`Action::to_wire`: `end-task`, `kill`, `suspend`, `resume`,
    /// `priority:N`, `affinity:LIST`) on `pid` if it still started at `start_ticks`. Returns
    /// (kind, exited, detail) as encoded by `Outcome::to_wire`. The name predates non-signal
    /// actions and is kept for compatibility with installed desktops.
    async fn signal_process(
        &self,
        pid: u32,
        start_ticks: u64,
        action: String,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> fdo::Result<(String, bool, String)> {
        let action = Action::from_wire(&action)
            .ok_or_else(|| fdo::Error::InvalidArgs(format!("unknown action {action:?}")))?;
        let sender = header
            .sender()
            .ok_or_else(|| fdo::Error::AccessDenied("caller has no bus name".into()))?
            .to_string();
        let target = ProcessId { pid, start_ticks };
        IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
        let outcome = match admin::precheck(target, std::process::id()) {
            Err(outcome) => outcome,
            Ok(()) => {
                let auth = authorize(conn, &sender, action.polkit_action()).await;
                // Waiting for exit blocks; keep it off the bus executor.
                let (tx, rx) = async_channel::bounded(1);
                std::thread::spawn(move || {
                    let _ = tx.send_blocking(admin::execute(target, action, auth, EXIT_WAIT));
                });
                rx.recv()
                    .await
                    .unwrap_or_else(|_| Outcome::Unsupported("helper worker failed".into()))
            }
        };
        LAST_CALL.store(now_secs(), Ordering::SeqCst);
        IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
        Ok(outcome.to_wire())
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("load-scope-helper runs only on Linux (polkit and the system bus)");
    std::process::exit(1);
}

#[cfg(target_os = "linux")]
fn main() -> zbus::Result<()> {
    LAST_CALL.store(now_secs(), Ordering::SeqCst);
    std::thread::spawn(|| {
        loop {
            std::thread::sleep(Duration::from_secs(10));
            let idle = now_secs().saturating_sub(LAST_CALL.load(Ordering::SeqCst));
            if IN_FLIGHT.load(Ordering::SeqCst) == 0 && idle >= IDLE_EXIT.as_secs() {
                std::process::exit(0);
            }
        }
    });
    zbus::block_on(async {
        let _conn = zbus::connection::Builder::system()
            .name(admin::BUS_NAME)
            .serve_at(admin::OBJECT_PATH, Helper)
            .build()
            .await?;
        std::future::pending::<zbus::Result<()>>().await
    })
}
