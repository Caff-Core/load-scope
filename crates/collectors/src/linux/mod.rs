//! Linux host collector reading /proc and /sys directly.
// shortcut: helpers only the Linux source uses are unused elsewhere; split the module if it grows.
#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]

pub mod hardware;
pub mod parse;
pub mod system;

use crate::Source;
use monitor_core::{
    CpuSample, Group, GroupKind, HostSnapshot, IoSample, MemorySample, ProcessId, ProcessRow,
    Reading,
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

/// What the last refresh read for one process.
struct Seen {
    cpu_ticks: u64,
    /// Storage read + write bytes, when read and readable.
    io: Option<u64>,
    at: Duration,
    /// The owner never changes for one identity, so `status` is read once.
    user: Reading<Arc<str>>,
    /// Resolved once per identity while the process table is shown.
    /// shortcut: a later `cd` is not noticed; re-resolve on a timer if that matters.
    group: Option<Reading<Group>>,
}

/// Unit name prefix `load-scope record` gives its scope, so recorded workloads are known.
pub const WORKLOAD_SCOPE_PREFIX: &str = "load-scope-run-";

/// Workload or container membership from a cgroup v2 path.
pub fn classify_cgroup(path: &str) -> Option<(GroupKind, String)> {
    for seg in path.split('/') {
        if let Some(rest) = seg.strip_prefix(WORKLOAD_SCOPE_PREFIX) {
            let run = rest.trim_end_matches(".scope");
            return Some((GroupKind::Workload, format!("recording {run}")));
        }
        let id = ["docker-", "libpod-", "cri-containerd-", "crio-"]
            .iter()
            .find_map(|p| seg.strip_prefix(p)?.strip_suffix(".scope"));
        if let Some(id) =
            id.filter(|id| id.len() >= 12 && id.chars().all(|c| c.is_ascii_hexdigit()))
        {
            return Some((GroupKind::Container, format!("container {}", &id[..12])));
        }
    }
    None
}

/// Files that mark a project root; a Git root wins over a nearer manifest.
const PROJECT_MARKERS: [&str; 5] = [
    ".git",
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "go.mod",
];

/// The project containing `cwd`, searching up to (not including) `/` and the home directory.
pub fn project_of(cwd: &Path, home: Option<&Path>) -> Option<(String, String)> {
    let mut nearest = None;
    for dir in cwd.ancestors() {
        if dir.parent().is_none() || Some(dir) == home {
            break;
        }
        for marker in PROJECT_MARKERS {
            if dir.join(marker).exists() {
                if marker == ".git" {
                    return Some(describe_project(cwd)((dir, marker)));
                }
                nearest.get_or_insert((dir, marker));
            }
        }
    }
    nearest.map(describe_project(cwd))
}

fn describe_project(cwd: &Path) -> impl Fn((&Path, &str)) -> (String, String) + '_ {
    move |(dir, marker)| {
        let name = dir
            .file_name()
            .map_or_else(|| dir.display().to_string(), |n| n.to_string_lossy().into());
        (
            name,
            format!(
                "working directory {}; {} exists",
                cwd.display(),
                dir.join(marker).display()
            ),
        )
    }
}

/// Group membership with evidence: recorded workload or container from the cgroup, else the
/// project around the working directory. Unknown when none applies or access is denied.
pub fn group_of(proc: &Path, pid: u32) -> Reading<Group> {
    let dir = proc.join(pid.to_string());
    let cgroup = fs::read_to_string(dir.join("cgroup")).ok();
    let cgroup_path = cgroup
        .as_deref()
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("0::")));
    if let Some(path) = cgroup_path
        && let Some((kind, label)) = classify_cgroup(path)
    {
        return Reading::Value(Group {
            kind,
            label: label.into(),
            evidence: format!("cgroup {path}").into(),
        });
    }
    let cwd = match fs::read_link(dir.join("cwd")) {
        Ok(c) => c,
        Err(e) => return io_reading(&e),
    };
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match project_of(&cwd, home.as_deref()) {
        Some((label, evidence)) => Reading::Value(Group {
            kind: GroupKind::Project,
            label: label.into(),
            evidence: evidence.into(),
        }),
        None => Reading::Unavailable,
    }
}

#[cfg(target_os = "linux")]
pub struct LinuxSource {
    proc: PathBuf,
    sys: PathBuf,
    prev_cpu: Option<(parse::Ticks, Vec<parse::Ticks>)>,
    disk: (Counter, Counter),
    net: (Counter, Counter),
    prev_proc: HashMap<ProcessId, Seen>,
    /// Read `/proc/<pid>/io` (Disk I/O column); off while the process table is hidden.
    details: bool,
    processes: Arc<[ProcessRow]>,
    processes_at: Option<Duration>,
    users: HashMap<u32, Arc<str>>,
    clk_tck: f64,
    page: u64,
}

#[cfg(target_os = "linux")]
impl Default for LinuxSource {
    fn default() -> Self {
        Self::new("/proc", "/sys")
    }
}

#[cfg(target_os = "linux")]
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
            details: true,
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
            let prev = self.prev_proc.remove(&id);
            let cpu = match &prev {
                Some(p) if at > p.at && stat.cpu_ticks >= p.cpu_ticks => Reading::Value(
                    ((stat.cpu_ticks - p.cpu_ticks) as f64
                        / self.clk_tck
                        / (at - p.at).as_secs_f64()
                        * 100.0) as f32,
                ),
                _ => Reading::Unavailable,
            };
            // Not collected while the table is hidden: a gap, not zero.
            let io_total = self.details.then(|| {
                fs::read_to_string(entry.path().join("io"))
                    .map(|t| parse::pid_io(&t).map(|(r, w)| r + w))
            });
            let disk_io = match (&io_total, &prev) {
                (Some(Err(e)), _) if e.kind() == io::ErrorKind::PermissionDenied => Reading::Denied,
                (Some(Ok(Some(now))), Some(p)) => match p.io {
                    Some(then) if at > p.at && *now >= then => {
                        Reading::Value((now - then) as f64 / (at - p.at).as_secs_f64())
                    }
                    _ => Reading::Unavailable,
                },
                _ => Reading::Unavailable,
            };
            let user = match prev {
                Some(ref p) => p.user.clone(),
                None => match fs::read_to_string(entry.path().join("status")) {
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
                },
            };
            let group = match prev.as_ref().and_then(|p| p.group.clone()) {
                Some(g) => Some(g),
                None if self.details => Some(group_of(&self.proc, pid)),
                None => None,
            };
            seen.insert(
                id,
                Seen {
                    group: group.clone(),
                    cpu_ticks: stat.cpu_ticks,
                    io: io_total.and_then(|r| r.ok().flatten()),
                    at,
                    user: user.clone(),
                },
            );
            rows.push(ProcessRow {
                id,
                name: stat.comm.into(),
                user,
                cpu_percent: cpu,
                memory_bytes: Reading::Value(stat.rss_pages * self.page),
                disk_io,
                // Not resolved while the table is hidden: unknown, not a guess.
                group: group.unwrap_or(Reading::Unavailable),
                parent: (stat.ppid != 0).then_some(stat.ppid),
            });
        }
        self.prev_proc = seen;
        self.processes = rows.into();
        self.processes_at = Some(at);
        self.processes.clone()
    }
}

/// On-demand details for one process, read only after confirming it is still the same process.
#[derive(Clone, Debug, PartialEq)]
pub struct ProcessDetails {
    pub cwd: Reading<Arc<str>>,
    pub cmdline: Reading<Arc<str>>,
    /// Main thread's nice value; other threads can differ.
    pub nice: Reading<i8>,
    /// Stopped by a signal such as SIGSTOP (state `T`).
    pub suspended: Reading<bool>,
    /// Processors the main thread may run on (`Cpus_allowed_list`).
    pub cpus: Reading<Arc<str>>,
}

fn io_reading<T>(e: &io::Error) -> Reading<T> {
    match e.kind() {
        io::ErrorKind::PermissionDenied => Reading::Denied,
        io::ErrorKind::NotFound => Reading::Unavailable,
        _ => Reading::Error(e.to_string().into()),
    }
}

/// `None` when `id` no longer names a running process (exited, or its PID was reused).
pub fn process_details(id: ProcessId) -> Option<ProcessDetails> {
    let dir = PathBuf::from(format!("/proc/{}", id.pid));
    let stat = |dir: &Path| {
        fs::read_to_string(dir.join("stat"))
            .ok()
            .and_then(|t| parse::pid_stat(&t))
            .filter(|s| s.start_ticks == id.start_ticks)
    };
    let alive = |dir: &Path| stat(dir).is_some();
    let s = stat(&dir)?;
    let details = ProcessDetails {
        nice: Reading::Value(s.nice),
        suspended: Reading::Value(s.state == 'T'),
        cpus: fs::read_to_string(dir.join("status")).map_or_else(
            |e| io_reading(&e),
            |t| {
                t.lines()
                    .find_map(|l| l.strip_prefix("Cpus_allowed_list:"))
                    .map_or(Reading::Unavailable, |v| Reading::Value(v.trim().into()))
            },
        ),
        cwd: fs::read_link(dir.join("cwd")).map_or_else(
            |e| io_reading(&e),
            |p| Reading::Value(p.to_string_lossy().into()),
        ),
        cmdline: fs::read(dir.join("cmdline")).map_or_else(
            |e| io_reading(&e),
            |raw| Reading::Value(parse::cmdline(&raw).into()),
        ),
    };
    // Re-check: the PID could have been reused while we were reading.
    alive(&dir).then_some(details)
}

#[cfg(target_os = "linux")]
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

    fn resume(&mut self) {
        self.prev_cpu = None;
        self.disk = Default::default();
        self.net = Default::default();
        // Keep the cached users; drop the per-process rate baselines.
        for p in self.prev_proc.values_mut() {
            p.at = Duration::MAX; // later than any sample: no rate until the next refresh
        }
        self.processes_at = None;
    }

    fn set_process_details(&mut self, wanted: bool) {
        self.details = wanted;
    }
}

#[cfg(all(test, target_os = "linux"))]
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
        assert_eq!(row.parent, Some(std::os::unix::process::parent_id()));
        assert!(matches!(second.disk.read, Reading::Value(v) if v >= 0.0));
    }

    #[test]
    fn details_for_self_and_stale_identity() {
        if !Path::new("/proc/self/stat").exists() {
            return;
        }
        let me = std::process::id();
        let stat = parse::pid_stat(&fs::read_to_string("/proc/self/stat").unwrap()).unwrap();
        let id = ProcessId {
            pid: me,
            start_ticks: stat.start_ticks,
        };
        let d = process_details(id).expect("own process");
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(d.cwd, Reading::Value(cwd.to_string_lossy().into()));
        assert!(matches!(d.cmdline, Reading::Value(ref c) if !c.is_empty()));
        let stale = ProcessId {
            pid: me,
            start_ticks: stat.start_ticks + 1,
        };
        assert_eq!(
            process_details(stale),
            None,
            "different start time is a different process"
        );
    }

    /// Hidden table: no Disk I/O reads, reported as a gap. Resume: the first rates are gaps.
    #[test]
    fn details_off_and_resume_give_gaps_not_zero() {
        if !Path::new("/proc/self/io").exists() {
            eprintln!("skipped: no /proc/<pid>/io");
            return;
        }
        let me = std::process::id();
        let mine = |s: &HostSnapshot| {
            s.processes
                .iter()
                .find(|p| p.id.pid == me)
                .cloned()
                .unwrap()
        };
        let mut src = LinuxSource::default();
        src.set_process_details(false);
        src.sample(0, Duration::ZERO);
        let s = src.sample(1, Duration::from_secs(2));
        assert_eq!(mine(&s).disk_io, Reading::Unavailable);
        assert!(mine(&s).cpu_percent.value().is_some(), "CPU still measured");
        assert!(
            matches!(mine(&s).user, Reading::Value(_)),
            "user cached from first read"
        );
        src.set_process_details(true);
        let s = src.sample(2, Duration::from_secs(4));
        assert_eq!(mine(&s).disk_io, Reading::Unavailable, "no baseline yet");
        let s = src.sample(3, Duration::from_secs(6));
        assert!(mine(&s).disk_io.value().is_some());

        src.resume();
        let s = src.sample(4, Duration::from_secs(60));
        assert_eq!(s.cpu.total_percent, Reading::Unavailable);
        assert_eq!(s.disk.read, Reading::Unavailable);
        assert_eq!(mine(&s).cpu_percent, Reading::Unavailable);
        assert_eq!(mine(&s).disk_io, Reading::Unavailable);
        assert!(matches!(mine(&s).user, Reading::Value(_)));
        let s = src.sample(5, Duration::from_secs(62));
        assert!(mine(&s).cpu_percent.value().is_some());
    }

    #[test]
    fn cgroup_paths_name_workloads_and_containers() {
        let w =
            "/user.slice/user-1000.slice/user@1000.service/app.slice/load-scope-run-42-1700.scope";
        assert_eq!(
            classify_cgroup(w),
            Some((GroupKind::Workload, "recording 42-1700".into()))
        );
        let c = "/machine.slice/libpod-0123456789abcdef0123.scope/container";
        assert_eq!(
            classify_cgroup(c),
            Some((GroupKind::Container, "container 0123456789ab".into()))
        );
        assert_eq!(classify_cgroup("/system.slice/docker-notahex.scope"), None);
        assert_eq!(
            classify_cgroup("/user.slice/app.slice/run-p1-i2.scope"),
            None
        );
    }

    /// A Git root wins over a nearer manifest; nothing found is unknown, and the search stops
    /// at the home directory.
    #[test]
    fn project_roots_from_working_directory() {
        let base = std::env::temp_dir().join(format!("load-scope-proj-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let crate_dir = base.join("repo/crates/core/src");
        fs::create_dir_all(&crate_dir).unwrap();
        fs::create_dir_all(base.join("repo/.git")).unwrap();
        fs::write(base.join("repo/crates/core/Cargo.toml"), "").unwrap();
        let (label, evidence) = project_of(&crate_dir, None).unwrap();
        assert_eq!(label, "repo");
        assert!(evidence.ends_with("repo/.git exists"), "{evidence}");
        fs::remove_dir_all(base.join("repo/.git")).unwrap();
        assert_eq!(project_of(&crate_dir, None).unwrap().0, "core");
        assert_eq!(
            project_of(&crate_dir, Some(&base.join("repo/crates/core"))),
            None
        );
        assert_eq!(project_of(&base, None), None);

        // A live process in the project gets the group with its evidence.
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .current_dir(&crate_dir)
            .spawn()
            .unwrap();
        match group_of(Path::new("/proc"), child.id()) {
            Reading::Value(g) => {
                assert_eq!((g.kind, g.label.as_ref()), (GroupKind::Project, "core"));
            }
            // (Run outside `load-scope record`: inside one, the workload scope wins.)
            other => panic!("unexpected {other:?}"),
        }
        let _ = (child.kill(), child.wait());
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
