//! `load-scope record -- <cmd>` (AC-007): run a command, sample it, write a capture.

use crate::{
    Contributor, Coverage, End, Exit, Git, Header, Host, MARKS_ENV, Marker, SCHEMA, Sample,
    Workload, Writer,
};
use collectors::{Source, linux::LinuxSource, linux::parse};
use monitor_core::{HostSnapshot, Reading};
use std::io::Write as _;
use std::{
    collections::HashMap,
    fs, io,
    os::unix::process::ExitStatusExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, atomic::AtomicBool, mpsc},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub struct Options {
    pub command: Vec<String>,
    pub cwd: PathBuf,
    pub out_dir: PathBuf,
    pub sample: Duration,
    /// Try a cgroup v2 scope through `systemd-run --user --scope`; polling otherwise.
    pub cgroup: bool,
}

pub struct Recorded {
    pub path: PathBuf,
    pub exit: Exit,
    pub coverage: Coverage,
}

impl Exit {
    /// Shell convention: 128 + signal number for a signalled command.
    pub fn code(self) -> i32 {
        match self {
            Exit::Code(c) => c,
            Exit::Signal(s) => 128 + s,
        }
    }
}

/// Phase markers `load-scope mark` appends while the command runs: `<unix ms>\t<name>` lines.
struct Marks {
    path: PathBuf,
    read: usize,
    started_unix_ms: u64,
}

impl Marks {
    fn create(dir: &Path, started_unix_ms: u64) -> io::Result<Self> {
        let path = dir.join(format!(".marks-{}-{started_unix_ms}", std::process::id()));
        fs::File::create_new(&path)?;
        Ok(Self {
            path,
            read: 0,
            started_unix_ms,
        })
    }

    /// Complete lines appended since the last call.
    fn drain(&mut self) -> Vec<Marker> {
        let Ok(bytes) = fs::read(&self.path) else {
            return Vec::new();
        };
        let new = &bytes[self.read.min(bytes.len())..];
        let Some(end) = new.iter().rposition(|&b| b == b'\n') else {
            return Vec::new();
        };
        self.read += end + 1;
        String::from_utf8_lossy(&new[..end])
            .lines()
            .filter_map(|l| {
                let (ms, name) = l.split_once('\t')?;
                Some(Marker {
                    t_ms: ms.parse::<u64>().ok()?.saturating_sub(self.started_unix_ms),
                    name: name.to_string(),
                })
            })
            .collect()
    }
}

impl Drop for Marks {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// `load-scope mark <name>`: records a phase in the enclosing `load-scope record`.
/// Returns false outside a recording, so scripts can mark unconditionally.
pub fn mark(name: &str) -> io::Result<bool> {
    let Some(path) = std::env::var_os(MARKS_ENV) else {
        return Ok(false);
    };
    let name: String = name
        .trim()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    // Append only, never create: a stale variable must not leave files behind.
    let mut f = fs::OpenOptions::new().append(true).open(path)?;
    f.write_all(format!("{}\t{name}\n", now_unix_ms()).as_bytes())?;
    Ok(true)
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn git(cwd: &Path) -> Option<Git> {
    let run = |args: &[&str]| {
        // Metadata only: never let repository config start programs (fsmonitor, hooks)
        // or take locks. Filters need config a clone cannot carry.
        Command::new("git")
            .args([
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .arg("--no-optional-locks")
            .args(args)
            .current_dir(cwd)
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    Some(Git {
        commit: run(&["rev-parse", "HEAD"])?,
        dirty: !run(&["status", "--porcelain"])?.is_empty(),
    })
}

fn kernel_value(name: &str) -> Option<String> {
    fs::read_to_string(format!("/proc/sys/kernel/{name}"))
        .ok()
        .map(|s| s.trim().to_string())
}

fn own_cgroup(pid: &str) -> Option<String> {
    fs::read_to_string(format!("/proc/{pid}/cgroup"))
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("0::").map(str::to_string))
}

/// Whether `systemd-run --user --scope` works in this session (a cgroup per recording).
pub fn scope_available() -> bool {
    Command::new("systemd-run")
        .args(["--user", "--scope", "--quiet", "--collect", "--", "true"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// The scope `systemd-run` moved `pid` into, once it differs from ours.
fn resolve_scope(pid: u32) -> Option<PathBuf> {
    let ours = own_cgroup("self")?;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        match own_cgroup(&pid.to_string()) {
            Some(cg) if cg != ours && cg.ends_with(".scope") => {
                return Some(PathBuf::from("/sys/fs/cgroup").join(cg.trim_start_matches('/')));
            }
            None => return None, // already exited and reaped
            _ => {}
        }
        thread::sleep(Duration::from_millis(2));
    }
    None
}

/// CPU ticks of children this process has reaped.
fn reaped_child_ticks() -> u64 {
    fs::read_to_string("/proc/self/stat")
        .ok()
        .and_then(|t| parse::pid_stat(&t))
        .map_or(0, |s| s.child_cpu_ticks)
}

#[derive(Clone, Copy, Default)]
struct Counters {
    cpu_usec: u64,
    read: u64,
    write: u64,
    peak: u64,
}

fn read_cgroup(dir: &Path) -> io::Result<(Counters, u64, u32)> {
    let text = |f: &str| fs::read_to_string(dir.join(f));
    let field = |t: &str, k: &str| {
        t.lines()
            .find_map(|l| l.strip_prefix(k)?.trim().parse::<u64>().ok())
    };
    let cpu = text("cpu.stat")?;
    let (mut read, mut write) = (0, 0);
    // io.stat: "<maj>:<min> rbytes=.. wbytes=.. ..." per device; absent without the io controller.
    for line in text("io.stat").unwrap_or_default().lines() {
        for kv in line.split_ascii_whitespace() {
            match kv.split_once('=') {
                Some(("rbytes", v)) => read += v.parse::<u64>().unwrap_or(0),
                Some(("wbytes", v)) => write += v.parse::<u64>().unwrap_or(0),
                _ => {}
            }
        }
    }
    let counters = Counters {
        cpu_usec: field(&cpu, "usage_usec ").unwrap_or(0),
        read,
        write,
        peak: text("memory.peak")?.trim().parse().unwrap_or(0),
    };
    let current = text("memory.current")?.trim().parse().unwrap_or(0);
    let procs = text("cgroup.procs")?.lines().count() as u32;
    Ok((counters, current, procs))
}

/// CPU ticks per process identity (pid, start ticks).
type Ticks = HashMap<(u32, u64), u64>;

enum Meter {
    Cgroup {
        dir: PathBuf,
        prev: Option<(Counters, Duration)>,
        has_io: bool,
        procs: Option<(Ticks, Duration)>,
    },
    Polling {
        root: u32,
        peak: u64,
        procs: Option<(Ticks, Duration)>,
    },
}

/// How many contributors each sample keeps.
const TOP: usize = 5;

/// Members' total CPU and memory, and the busiest of them, from per-identity tick deltas
/// (so a reused PID never yields a bogus delta).
fn observe(
    members: &HashMap<u32, parse::PidStat>,
    prev: &mut Option<(Ticks, Duration)>,
    at: Duration,
) -> (Reading<f32>, u64, Vec<Contributor>) {
    let page = rustix::param::page_size() as u64;
    let clk = rustix::param::clock_ticks_per_second() as f64;
    let before = prev.take().filter(|(_, t0)| at > *t0);
    let used = |pid: u32, s: &parse::PidStat| {
        let (b, t0) = before.as_ref()?;
        let then = b.get(&(pid, s.start_ticks))?;
        Some((s.cpu_ticks.saturating_sub(*then), *t0))
    };
    let pct =
        |ticks: u64, t0: Duration| (ticks as f64 / clk / (at - t0).as_secs_f64() * 100.0) as f32;
    let total = before.as_ref().map_or(Reading::Unavailable, |(_, t0)| {
        let ticks = members
            .iter()
            .filter_map(|(p, s)| used(*p, s))
            .map(|(u, _)| u)
            .sum();
        Reading::Value(pct(ticks, *t0))
    });
    let mut top: Vec<Contributor> = members
        .iter()
        .map(|(pid, s)| Contributor {
            pid: *pid,
            name: s.comm.clone(),
            cpu_percent: used(*pid, s)
                .map_or(Reading::Unavailable, |(u, t0)| Reading::Value(pct(u, t0))),
            memory_bytes: s.rss_pages * page,
        })
        .collect();
    let mem = top.iter().map(|c| c.memory_bytes).sum();
    let cpu = |c: &Contributor| c.cpu_percent.value().unwrap_or(-1.0);
    top.sort_by(|a, b| {
        cpu(b)
            .total_cmp(&cpu(a))
            .then(b.memory_bytes.cmp(&a.memory_bytes))
    });
    top.truncate(TOP);
    *prev = Some((
        members
            .iter()
            .map(|(p, s)| ((*p, s.start_ticks), s.cpu_ticks))
            .collect(),
        at,
    ));
    (total, mem, top)
}

/// Processes in a cgroup, read through /proc.
fn cgroup_members(dir: &Path) -> HashMap<u32, parse::PidStat> {
    fs::read_to_string(dir.join("cgroup.procs"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.trim().parse::<u32>().ok())
        .filter_map(|pid| {
            let s = parse::pid_stat(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)?;
            Some((pid, s))
        })
        .collect()
}

impl Meter {
    fn sample(&mut self, at: Duration) -> (Workload, Vec<Contributor>) {
        let gap = Workload {
            cpu_percent: Reading::Unavailable,
            memory_bytes: Reading::Unavailable,
            disk_read: Reading::Unavailable,
            disk_write: Reading::Unavailable,
            processes: Reading::Unavailable,
        };
        match self {
            Meter::Cgroup {
                dir,
                prev,
                has_io,
                procs,
            } => {
                let (_, _, top) = observe(&cgroup_members(dir), procs, at);
                let Ok((now, current, nprocs)) = read_cgroup(dir) else {
                    return (gap, top);
                };
                *has_io = dir.join("io.stat").exists();
                let rate =
                    |a: u64, b: u64, dt: f64| Reading::Value(a.saturating_sub(b) as f64 / dt);
                let io = |has: bool, r: Reading<f64>| if has { r } else { Reading::Unavailable };
                let w = match *prev {
                    Some((p, t0)) if at > t0 => {
                        let dt = (at - t0).as_secs_f64();
                        Workload {
                            cpu_percent: Reading::Value(
                                (now.cpu_usec.saturating_sub(p.cpu_usec) as f64 / 1e6 / dt * 100.0)
                                    as f32,
                            ),
                            memory_bytes: Reading::Value(current),
                            disk_read: io(*has_io, rate(now.read, p.read, dt)),
                            disk_write: io(*has_io, rate(now.write, p.write, dt)),
                            processes: Reading::Value(nprocs),
                        }
                    }
                    _ => Workload {
                        memory_bytes: Reading::Value(current),
                        processes: Reading::Value(nprocs),
                        ..gap
                    },
                };
                *prev = Some((now, at));
                (w, top)
            }
            Meter::Polling { root, peak, procs } => {
                let members = descendants(*root);
                let (cpu, mem, top) = observe(&members, procs, at);
                *peak = (*peak).max(mem);
                let w = Workload {
                    cpu_percent: cpu,
                    memory_bytes: if members.is_empty() {
                        Reading::Unavailable
                    } else {
                        Reading::Value(mem)
                    },
                    processes: Reading::Value(members.len() as u32),
                    ..gap
                };
                (w, top)
            }
        }
    }

    fn end(&self, elapsed_ms: u64, exit: Exit, cpu_ticks: u64) -> End {
        let clk = rustix::param::clock_ticks_per_second();
        let cpu_time_ms = Reading::Value(cpu_ticks * 1000 / clk);
        match self {
            Meter::Cgroup { dir, has_io, .. } => {
                // The scope disappears soon after its last process exits; a lost race is Stale.
                let fin = read_cgroup(dir).ok().map(|r| r.0);
                let io = |v: fn(&Counters) -> u64| match fin {
                    Some(c) if *has_io => Reading::Value(v(&c)),
                    Some(_) => Reading::Unavailable,
                    None => Reading::Stale,
                };
                End {
                    elapsed_ms,
                    exit,
                    cpu_time_ms,
                    peak_memory_bytes: fin.map_or(Reading::Stale, |c| Reading::Value(c.peak)),
                    peak_memory_note: "cgroup memory.peak: peak memory charged to the workload, \
                        including file cache charged to it"
                        .into(),
                    disk_read_bytes: io(|c| c.read),
                    disk_write_bytes: io(|c| c.write),
                }
            }
            Meter::Polling { peak, .. } => End {
                elapsed_ms,
                exit,
                cpu_time_ms,
                peak_memory_bytes: Reading::Value(*peak),
                peak_memory_note: "polling: largest sum of process RSS at sample times; \
                    peaks between samples and short-lived processes are missed"
                    .into(),
                disk_read_bytes: Reading::Unavailable,
                disk_write_bytes: Reading::Unavailable,
            },
        }
    }
}

/// `root` and every live process descending from it, from one pass over /proc.
fn descendants(root: u32) -> HashMap<u32, parse::PidStat> {
    let mut stats = HashMap::new();
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse().ok()) else {
            continue;
        };
        if let Some(s) = fs::read_to_string(entry.path().join("stat"))
            .ok()
            .and_then(|t| parse::pid_stat(&t))
        {
            children.entry(s.ppid).or_default().push(pid);
            stats.insert(pid, s);
        }
    }
    let mut out = HashMap::new();
    let mut stack = vec![root];
    while let Some(p) = stack.pop() {
        if let Some(s) = stats.remove(&p) {
            out.insert(p, s);
            stack.extend(children.get(&p).into_iter().flatten());
        }
    }
    out
}

fn snapshot_to_sample(
    at: Duration,
    snap: &HostSnapshot,
    workload: Workload,
    top: Vec<Contributor>,
) -> Sample {
    Sample {
        t_ms: at.as_millis() as u64,
        host_cpu: snap.cpu.total_percent.clone(),
        per_cpu: snap.cpu.per_cpu_percent.to_vec(),
        memory_used: snap.memory.used.clone(),
        disk_read: snap.disk.read.clone(),
        disk_write: snap.disk.write.clone(),
        net_read: snap.network.read.clone(),
        net_write: snap.network.write.clone(),
        workload,
        top,
    }
}

pub fn record(opts: &Options) -> io::Result<Recorded> {
    let Some((program, args)) = opts.command.split_first() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no command to record",
        ));
    };
    // Ctrl-C reaches the command through the terminal; the recorder stays to write the end.
    // A handler (unlike SIG_IGN) is reset to default in the child on exec.
    let _ = signal_hook::flag::register(
        signal_hook::consts::SIGINT,
        Arc::new(AtomicBool::new(false)),
    );

    let use_scope = opts.cgroup && scope_available();
    let mut cmd = if use_scope {
        let mut c = Command::new("systemd-run");
        // A recognisable unit name lets the Processes view group the workload.
        let unit = format!(
            "{}{}-{}",
            collectors::linux::WORKLOAD_SCOPE_PREFIX,
            std::process::id(),
            now_unix_ms()
        );
        c.args([
            "--user",
            "--scope",
            "--quiet",
            "--collect",
            "--unit",
            &unit,
            "--",
        ])
        .arg(program);
        c
    } else {
        Command::new(program)
    };
    cmd.args(args).current_dir(&opts.cwd);

    let mut host = LinuxSource::default();
    host.set_process_details(false);
    let ticks_before = reaped_child_ticks();
    let started_unix_ms = now_unix_ms();
    fs::create_dir_all(&opts.out_dir)?;
    let mut marks = Marks::create(&opts.out_dir, started_unix_ms)?;
    cmd.env(MARKS_ENV, &marks.path);
    let started = Instant::now();
    let mut child = cmd.spawn()?;
    let pid = child.id();
    let (tx, exited) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send((child.wait(), Instant::now()));
    });

    let scope = if use_scope { resolve_scope(pid) } else { None };
    let coverage = if scope.is_some() {
        Coverage::Cgroup
    } else {
        Coverage::Polling
    };
    let mut meter = match scope {
        Some(dir) => Meter::Cgroup {
            dir,
            prev: None,
            has_io: false,
            procs: None,
        },
        None => Meter::Polling {
            root: pid,
            peak: 0,
            procs: None,
        },
    };

    let first = host.sample(0, started.elapsed());
    let header = Header {
        schema: SCHEMA,
        app_version: env!("CARGO_PKG_VERSION").into(),
        started_unix_ms,
        command: opts.command.clone(),
        cwd: opts.cwd.to_string_lossy().into(),
        git: git(&opts.cwd),
        host: Host {
            hostname: kernel_value("hostname"),
            kernel: kernel_value("osrelease"),
            logical_cpus: first.cpu.per_cpu_percent.len() as u32,
        },
        coverage,
        sample_ms: opts.sample.as_millis() as u64,
    };
    fs::create_dir_all(&opts.out_dir)?;
    let name = Path::new(program).file_name().map_or("run".into(), |n| {
        n.to_string_lossy()
            .replace(|c: char| !c.is_ascii_alphanumeric() && c != '-', "_")
    });
    let path = opts
        .out_dir
        .join(format!("{started_unix_ms}-{name}.{}", crate::EXTENSION));
    let mut writer = Writer::create(&path, &header)?;

    let mut snap = first;
    let mut seq = 0;
    let mut next = started;
    let (status, finished) = loop {
        let at = snap.at;
        let (workload, top) = meter.sample(at);
        for m in marks.drain() {
            writer.marker(&m)?;
        }
        writer.sample(&snapshot_to_sample(at, &snap, workload, top))?;
        next += opts.sample;
        match exited.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok((status, at)) => break (status?, at),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other("lost track of the command"));
            }
        }
        seq += 1;
        snap = host.sample(seq, started.elapsed());
    };
    let elapsed_ms = finished.duration_since(started).as_millis() as u64;
    let exit = match (status.code(), status.signal()) {
        (Some(c), _) => Exit::Code(c),
        (None, Some(s)) => Exit::Signal(s),
        (None, None) => Exit::Code(-1),
    };
    let end = meter.end(
        elapsed_ms,
        exit,
        reaped_child_ticks().saturating_sub(ticks_before),
    );
    for m in marks.drain() {
        writer.marker(&m)?;
    }
    writer.finish(&end)?;
    Ok(Recorded {
        path,
        exit,
        coverage,
    })
}

#[cfg(test)]
mod tests;
