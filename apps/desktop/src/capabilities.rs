//! Capability record (AC-008, TEST-008): what this platform and session let load-scope observe
//! and do, probed without prompting. `load-scope capabilities` prints it as Markdown.

use collectors::gpu::{GpuReader, Gpus};
use collectors::linux::{hardware::HardwareReader, system};
use monitor_core::Reading;
use std::{fmt::Write as _, fs, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Available,
    /// Works with gaps, e.g. only the user's own processes.
    Partial,
    Unavailable,
    Denied,
}

impl Status {
    fn label(self) -> &'static str {
        match self {
            Status::Available => "available",
            Status::Partial => "partial",
            Status::Unavailable => "unavailable",
            Status::Denied => "denied",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Capability {
    pub area: &'static str,
    pub source: &'static str,
    pub status: Status,
    /// What was observed.
    pub detail: String,
}

fn cap(area: &'static str, source: &'static str, status: Status, detail: String) -> Capability {
    Capability {
        area,
        source,
        status,
        detail,
    }
}

fn file(area: &'static str, source: &'static str, path: &str) -> Capability {
    match fs::read_to_string(path) {
        Ok(_) => cap(area, source, Status::Available, format!("{path} readable")),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            cap(area, source, Status::Denied, format!("{path}: {e}"))
        }
        Err(e) => cap(area, source, Status::Unavailable, format!("{path}: {e}")),
    }
}

/// (available, denied, other) among `items`.
fn counts<T>(items: &[T], status: impl Fn(&T) -> Status) -> (usize, usize, usize) {
    items
        .iter()
        .fold((0, 0, 0), |(a, d, u), i| match status(i) {
            Status::Available => (a + 1, d, u),
            Status::Denied => (a, d + 1, u),
            _ => (a, d, u + 1),
        })
}

fn reading_status<T>(r: &Reading<T>) -> Status {
    match r {
        Reading::Value(_) => Status::Available,
        Reading::Denied => Status::Denied,
        _ => Status::Unavailable,
    }
}

/// Mixed results: all available, all denied, all missing, or partial.
fn summarize(total: usize, (ok, denied, missing): (usize, usize, usize)) -> Status {
    if total == 0 || missing == total {
        Status::Unavailable
    } else if ok == total {
        Status::Available
    } else if denied == total {
        Status::Denied
    } else {
        Status::Partial
    }
}

fn io_status(r: std::io::Result<impl Sized>) -> Status {
    match r {
        Ok(_) => Status::Available,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Status::Denied,
        Err(_) => Status::Unavailable,
    }
}

fn found(n: usize) -> Status {
    if n > 0 {
        Status::Available
    } else {
        Status::Unavailable
    }
}

/// Probes every source. Blocking (files, D-Bus, `systemd-run`, NVML): not for the UI thread.
pub fn probe() -> Vec<Capability> {
    let mut out = Vec::new();
    let cpus = fs::read_to_string("/proc/stat")
        .map(|t| {
            t.lines()
                .filter(|l| l.starts_with("cpu") && !l.starts_with("cpu "))
                .count()
        })
        .unwrap_or(0);
    out.push(cap(
        "CPU",
        "per logical processor (/proc/stat)",
        found(cpus),
        format!("{cpus} logical processors"),
    ));
    out.push(file("Memory", "usage (/proc/meminfo)", "/proc/meminfo"));
    out.push(file(
        "Memory",
        "pressure (/proc/pressure/memory)",
        "/proc/pressure/memory",
    ));
    out.push(file(
        "Disk",
        "host throughput (/proc/diskstats)",
        "/proc/diskstats",
    ));
    out.push(file(
        "Network",
        "host throughput (/proc/net/dev)",
        "/proc/net/dev",
    ));

    // Processes: other users' I/O and working directories are usually hidden.
    let pids: Vec<u32> = fs::read_dir("/proc")
        .map(|d| {
            d.flatten()
                .filter_map(|e| e.file_name().to_str()?.parse().ok())
                .collect()
        })
        .unwrap_or_default();
    out.push(cap(
        "Processes",
        "list, CPU and memory (/proc/<pid>/stat)",
        found(pids.len()),
        format!("{} processes visible", pids.len()),
    ));
    let io = counts(&pids, |p| {
        io_status(fs::read_to_string(format!("/proc/{p}/io")))
    });
    out.push(cap(
        "Processes",
        "disk I/O (/proc/<pid>/io)",
        summarize(pids.len(), io),
        format!(
            "readable for {} of {}, denied for {}",
            io.0,
            pids.len(),
            io.1
        ),
    ));
    let cwd = counts(&pids, |p| {
        io_status(fs::read_link(format!("/proc/{p}/cwd")))
    });
    out.push(cap(
        "Processes",
        "details and project grouping (/proc/<pid>/cwd)",
        summarize(pids.len(), cwd),
        format!(
            "readable for {} of {}, denied for {}",
            cwd.0,
            pids.len(),
            cwd.1
        ),
    ));

    const PORTS: &str = "TCP sockets and owners (sock_diag)";
    out.push(
        match collectors::ports::scan(collectors::ports::Protocol::Tcp) {
            Ok(s) => cap(
                "Ports",
                PORTS,
                if s.hidden_processes == 0 {
                    Status::Available
                } else {
                    Status::Partial
                },
                format!(
                    "{} sockets; owners not visible in {} processes of other users",
                    s.sockets.len(),
                    s.hidden_processes
                ),
            ),
            Err(e) => cap("Ports", PORTS, Status::Unavailable, e.to_string()),
        },
    );

    const OWN: &str = "own processes: end, kill, suspend, resume, priority, affinity (pidfd)";
    out.push(
        match rustix::process::pidfd_open(
            rustix::process::getpid(),
            rustix::process::PidfdFlags::empty(),
        ) {
            Ok(_) => cap("Actions", OWN, Status::Available, "pidfd supported".into()),
            Err(e) => cap("Actions", OWN, Status::Unavailable, e.to_string()),
        },
    );
    const OTHERS: &str = "other users' processes (helper + polkit)";
    out.push(match crate::admin::helper_installed() {
        Ok(true) => cap(
            "Actions",
            OTHERS,
            Status::Available,
            "helper activatable on the system bus; polkit decides per action".into(),
        ),
        Ok(false) => cap(
            "Actions",
            OTHERS,
            Status::Unavailable,
            "helper not installed (scripts/install-helper.sh)".into(),
        ),
        Err(e) => cap(
            "Actions",
            OTHERS,
            Status::Unavailable,
            format!("system bus: {e}"),
        ),
    });

    const SCOPE: &str = "workload cgroup (systemd-run --user --scope)";
    out.push(if capture::record::scope_available() {
        cap(
            "Recording",
            SCOPE,
            Status::Available,
            "every child counted".into(),
        )
    } else {
        cap(
            "Recording",
            SCOPE,
            Status::Unavailable,
            "falls back to polling the process tree (partial coverage)".into(),
        )
    });

    let hw = HardwareReader::default().read(Duration::ZERO);
    let n = hw.drives.len();
    let names: Vec<String> = hw.drives.iter().map(|d| d.name.to_string()).collect();
    out.push(cap(
        "Drives",
        "per-device throughput (/proc/diskstats)",
        found(n),
        format!("{n} drives: {}", names.join(", ")),
    ));
    let temps = counts(&hw.drives, |d| reading_status(&d.temperature));
    out.push(cap(
        "Drives",
        "temperature (drive hwmon)",
        summarize(n, temps),
        format!("{} of {n} drives report a temperature", temps.0),
    ));
    let health = counts(&hw.drives, |d| reading_status(&d.health));
    out.push(cap(
        "Drives",
        "SMART health (smartctl)",
        summarize(n, health),
        format!(
            "result for {}, denied for {}, unavailable for {}",
            health.0, health.1, health.2
        ),
    ));
    let (rapl, hwmon): (Vec<_>, Vec<_>) = hw.sensors.iter().partition(|s| &*s.chip == "powercap");
    let hw_counts = counts(&hwmon, |s| reading_status(&s.value));
    out.push(cap(
        "Sensors",
        "temperatures, fans, power (hwmon)",
        summarize(hwmon.len(), hw_counts),
        format!("{} of {} channels readable", hw_counts.0, hwmon.len()),
    ));
    let rapl_counts = counts(&rapl, |s| match &s.value {
        // A first read has no rate yet; a readable counter is what counts here.
        Reading::Unavailable => Status::Available,
        r => reading_status(r),
    });
    out.push(cap(
        "Sensors",
        "CPU package power (powercap RAPL)",
        summarize(rapl.len(), rapl_counts),
        format!(
            "{} zones, {} denied (energy_uj is root-only on recent kernels)",
            rapl.len(),
            rapl_counts.1
        ),
    ));

    out.push(match GpuReader::default().read() {
        Gpus::Devices(d) => cap(
            "GPU",
            "NVIDIA (NVML)",
            Status::Available,
            d.iter()
                .map(|g| g.name.to_string())
                .collect::<Vec<_>>()
                .join(", "),
        ),
        Gpus::Absent(why) => cap("GPU", "NVIDIA (NVML)", Status::Unavailable, why.to_string()),
    });

    let (user, dirs) = system::autostart_dirs();
    let apps = system::startup_apps(user.as_deref(), &dirs, &[]);
    out.push(cap(
        "System",
        "startup apps (XDG autostart)",
        Status::Available,
        format!("{} entries", apps.len()),
    ));
    for (scope, source) in [
        (
            system::Scope::System,
            "system services (systemd over D-Bus)",
        ),
        (system::Scope::User, "user services (systemd over D-Bus)"),
    ] {
        out.push(match system::services(scope) {
            Ok(l) => cap(
                "System",
                source,
                Status::Available,
                format!("{} services", l.len()),
            ),
            Err(e) => cap("System", source, Status::Unavailable, e.to_string()),
        });
    }
    out
}

/// The record as Markdown: session facts, then one row per source.
pub fn markdown(caps: &[Capability]) -> String {
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| "unknown".into());
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let mut md = format!(
        "# load-scope capability record\n\n- load-scope {}\n- Linux {}\n- Session: {} on {}\n- Normal user (not root): {}\n\n| Area | Source | Status | Observed |\n|---|---|---|---|\n",
        env!("CARGO_PKG_VERSION"),
        kernel.trim(),
        env("XDG_CURRENT_DESKTOP"),
        env("XDG_SESSION_TYPE"),
        !rustix::process::getuid().is_root(),
    );
    for c in caps {
        let _ = writeln!(
            md,
            "| {} | {} | {} | {} |",
            c.area,
            c.source,
            c.status.label(),
            c.detail.replace('|', "/")
        );
    }
    md
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_status_names_gaps() {
        assert_eq!(summarize(0, (0, 0, 0)), Status::Unavailable);
        assert_eq!(summarize(3, (3, 0, 0)), Status::Available);
        assert_eq!(summarize(3, (0, 3, 0)), Status::Denied);
        assert_eq!(summarize(3, (1, 2, 0)), Status::Partial);
        assert_eq!(summarize(3, (0, 0, 3)), Status::Unavailable);
    }

    /// TEST-008 smoke: an action on another user's process is denied without touching it, absent
    /// sensors and GPUs are reported rather than zeroed, and settings survive a restart.
    #[test]
    fn test_008_smoke_denied_absent_and_persisted() {
        use monitor_core::ProcessId;
        use process_control::{Action, Outcome, act};

        // Denied: PID 1 belongs to root. Pinned and checked before anything is sent.
        if rustix::process::getuid().is_root() {
            eprintln!("skipped denied-action check: running as root");
        } else {
            let stat = fs::read_to_string("/proc/1/stat").unwrap();
            let start_ticks = collectors::linux::parse::pid_stat(&stat)
                .unwrap()
                .start_ticks;
            let init = ProcessId {
                pid: 1,
                start_ticks,
            };
            for action in [Action::Suspend, Action::Priority(5), Action::EndTask] {
                assert_eq!(
                    act(init, action, Duration::ZERO),
                    Outcome::Denied,
                    "{action:?}"
                );
            }
            assert_ne!(
                collectors::linux::parse::pid_stat(&fs::read_to_string("/proc/1/stat").unwrap())
                    .unwrap()
                    .state,
                'T',
                "init untouched"
            );
        }

        // Absent: no hardware tree reads as nothing found, not as zero values.
        let none = std::env::temp_dir().join("load-scope-test008-none");
        let hw = HardwareReader::new(none.join("sys"), none.join("proc"), |_| {
            Reading::Unavailable
        })
        .read(Duration::ZERO);
        assert!(hw.drives.is_empty() && hw.sensors.is_empty());

        // Persisted: a theme choice saved by one run is loaded by the next.
        let dir = std::env::temp_dir().join(format!("load-scope-test008-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        // SAFETY: nextest runs each test in its own process; nothing else reads it concurrently.
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &dir) };
        let mut first = crate::ui::theme::Appearance::load();
        let other = first
            .presets(true)
            .map(|t| t.name.to_string())
            .find(|n| *n != first.prefs.dark)
            .expect("two dark presets");
        first.prefs.dark = other.clone();
        first.save();
        let restarted = crate::ui::theme::Appearance::load();
        assert_eq!(restarted.prefs.dark, other);
        assert!(restarted.notice.is_none(), "{:?}", restarted.notice);
        let _ = fs::remove_dir_all(dir);
    }

    /// TEST-008 capability record: every area is probed and every row says what was observed;
    /// absent sources are recorded, never omitted.
    #[test]
    fn test_008_capability_record_covers_every_area() {
        let caps = probe();
        for area in [
            "CPU",
            "Memory",
            "Disk",
            "Network",
            "Processes",
            "Ports",
            "Actions",
            "Recording",
            "Drives",
            "Sensors",
            "GPU",
            "System",
        ] {
            assert!(caps.iter().any(|c| c.area == area), "{area} missing");
        }
        assert!(caps.iter().all(|c| !c.detail.is_empty()));
        let md = markdown(&caps);
        assert_eq!(md.matches("\n| ").count(), caps.len() + 1, "{md}");
    }
}
