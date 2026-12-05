//! TEST-005 with disposable listeners only.

use super::*;
use collectors::ports::{Protocol, scan};
use std::{
    io::{BufRead, BufReader},
    net::TcpListener,
    process::{Child, Command, Stdio},
};

const WAIT: Duration = Duration::from_secs(5);

/// A python listener on 127.0.0.1:`port` (0 = any); returns the child and the bound port.
fn listener(port: u16, ignore_term: bool) -> Option<(Child, u16)> {
    let script = format!(
        "import socket,signal,sys,time\n{}s=socket.socket()\ns.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)\ns.bind(('127.0.0.1',{port}))\ns.listen()\nprint(s.getsockname()[1],flush=True)\ntime.sleep(60)",
        if ignore_term {
            "signal.signal(signal.SIGTERM,signal.SIG_IGN)\n"
        } else {
            ""
        }
    );
    let mut child = Command::new("python3")
        .args(["-c", &script])
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let mut line = String::new();
    BufReader::new(child.stdout.take()?)
        .read_line(&mut line)
        .ok()?;
    Some((child, line.trim().parse().ok()?))
}

fn id_of(child: &Child) -> ProcessId {
    let (start_ticks, _) = identity(child.id()).expect("child alive");
    ProcessId {
        pid: child.id(),
        start_ticks,
    }
}

fn alive(child: &mut Child) -> bool {
    child.try_wait().unwrap().is_none()
}

macro_rules! need_python {
    ($e:expr) => {
        match $e {
            Some(v) => v,
            None => {
                eprintln!("skipped: python3 not available");
                return;
            }
        }
    };
}

/// The FastAPI-style conflict: a second bind fails, End Task frees the port, rebinding works.
#[test]
fn end_task_frees_port_for_rebind() {
    let (mut child, port) = need_python!(listener(0, false));
    let err = TcpListener::bind(("127.0.0.1", port)).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AddrInUse);

    let target = id_of(&child);
    let before = scan(Protocol::Tcp).unwrap();
    assert!(
        before
            .on_port(port)
            .any(|s| s.owners.iter().any(|o| o.id == target))
    );

    assert_eq!(
        act(target, Action::EndTask, WAIT),
        Outcome::Signalled { exited: true }
    );
    let _ = child.wait();
    assert_eq!(
        port_after(&scan(Protocol::Tcp).unwrap(), port, target),
        PortAfter::Clear
    );
    TcpListener::bind(("127.0.0.1", port)).expect("port can be rebound");
}

#[test]
fn stale_identity_is_refused_and_target_untouched() {
    let (mut child, _) = need_python!(listener(0, false));
    let mut target = id_of(&child);
    target.start_ticks += 1;
    assert_eq!(act(target, Action::Kill, WAIT), Outcome::Replaced);
    assert!(
        alive(&mut child),
        "a mismatched identity must not be signalled"
    );
    let _ = (child.kill(), child.wait());
}

#[test]
fn kill_is_separate_from_end_task() {
    let (mut child, _) = need_python!(listener(0, true));
    let target = id_of(&child);
    assert_eq!(
        act(target, Action::EndTask, Duration::from_millis(300)),
        Outcome::Signalled { exited: false },
        "SIGTERM ignored"
    );
    assert!(alive(&mut child));
    assert_eq!(
        act(target, Action::Kill, WAIT),
        Outcome::Signalled { exited: true }
    );
    let _ = child.wait();
}

#[test]
fn exited_target_reports_exited() {
    let mut child = Command::new("true").spawn().unwrap();
    let target = ProcessId {
        pid: child.id(),
        start_ticks: 0,
    };
    child.wait().unwrap();
    assert_eq!(act(target, Action::EndTask, WAIT), Outcome::Exited);
}

#[test]
fn other_users_process_is_denied_without_signalling() {
    if rustix::process::getuid().is_root() {
        eprintln!("skipped: running as root");
        return;
    }
    let (start_ticks, uid) = identity(1).expect("init visible");
    assert_ne!(uid, rustix::process::getuid().as_raw());
    assert_eq!(
        act(
            ProcessId {
                pid: 1,
                start_ticks
            },
            Action::EndTask,
            WAIT
        ),
        Outcome::Denied
    );
}

/// One of two owners is stopped: the other still holds the port and is reported as such.
#[test]
fn respawned_or_sibling_listener_is_reported() {
    let script = "import os,socket,subprocess,sys,time\nport=int(sys.argv[1])\nwhile True:\n    p=subprocess.Popen([sys.executable,'-c','import socket,time\\ns=socket.socket()\\ns.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)\\ns.bind((\"127.0.0.1\",%d))\\ns.listen()\\nprint(os.getpid() if False else 0,flush=True)\\ntime.sleep(60)' % port],stdout=subprocess.DEVNULL)\n    print(p.pid,flush=True)\n    p.wait()\n    time.sleep(0.1)";
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let Ok(mut supervisor) = Command::new("python3")
        .args(["-c", script, &port.to_string()])
        .stdout(Stdio::piped())
        .spawn()
    else {
        eprintln!("skipped: python3 not available");
        return;
    };
    let mut out = BufReader::new(supervisor.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    let first: u32 = line.trim().parse().unwrap();

    // Wait for the first worker to listen.
    let owner = (0..100)
        .find_map(|_| {
            std::thread::sleep(Duration::from_millis(30));
            scan(Protocol::Tcp)
                .unwrap()
                .on_port(port)
                .flat_map(|s| s.owners.clone())
                .find(|o| o.id.pid == first)
        })
        .expect("first worker listening");

    assert_eq!(
        act(owner.id, Action::EndTask, WAIT),
        Outcome::Signalled { exited: true }
    );
    line.clear();
    out.read_line(&mut line).unwrap();
    let second: u32 = line.trim().parse().unwrap();
    let after = (0..100)
        .map(|_| {
            std::thread::sleep(Duration::from_millis(30));
            port_after(&scan(Protocol::Tcp).unwrap(), port, owner.id)
        })
        .find(|a| matches!(a, PortAfter::NewListener(_)));
    let _ = Command::new("kill").arg(second.to_string()).status();
    let _ = (supervisor.kill(), supervisor.wait());
    match after {
        Some(PortAfter::NewListener(owners)) => assert!(owners.iter().any(|o| o.id.pid == second)),
        other => panic!("expected a new listener, got {other:?}"),
    }
}

fn task_field(pid: u32, read: impl Fn(&str) -> Option<String>) -> Vec<String> {
    std::fs::read_dir(format!("/proc/{pid}/task"))
        .unwrap()
        .flatten()
        .filter_map(|t| read(&t.path().to_string_lossy()))
        .collect()
}

fn state(pid: u32) -> char {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    parse::pid_stat(&stat).unwrap().state
}

/// AC-008: suspend stops the process and resume continues it; a stale identity is untouched.
#[test]
fn suspend_and_resume_a_disposable_process() {
    let mut child = Command::new("sleep").arg("30").spawn().unwrap();
    let id = id_of(&child);
    assert_eq!(act(id, Action::Suspend, WAIT), Outcome::Applied);
    assert_eq!(state(id.pid), 'T');
    let stale = ProcessId {
        start_ticks: id.start_ticks + 1,
        ..id
    };
    assert_eq!(act(stale, Action::Resume, WAIT), Outcome::Replaced);
    assert_eq!(state(id.pid), 'T', "stale request changed nothing");
    assert_eq!(act(id, Action::Resume, WAIT), Outcome::Applied);
    assert_ne!(state(id.pid), 'T');
    let _ = (child.kill(), child.wait());
}

/// Priority and affinity reach every thread, not only the main one. Runs on this test process
/// (nextest gives each test its own), which has extra threads.
#[test]
fn priority_and_affinity_apply_to_every_thread() {
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let workers: Vec<_> = (0..3)
        .map(|_| {
            let rx_ok = tx.clone();
            std::thread::spawn(move || {
                drop(rx_ok);
                std::thread::park_timeout(Duration::from_secs(5));
            })
        })
        .collect();
    drop(tx);
    let _ = rx.recv();
    let me = std::process::id();
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    let id = ProcessId {
        pid: me,
        start_ticks: parse::pid_stat(&stat).unwrap().start_ticks,
    };
    let current = parse::pid_stat(&stat).unwrap().nice;
    let lower = (current + 3).min(19);
    assert_eq!(act(id, Action::Priority(lower), WAIT), Outcome::Applied);
    let nices = task_field(me, |t| {
        parse::pid_stat(&std::fs::read_to_string(format!("{t}/stat")).ok()?)
            .map(|s| s.nice.to_string())
    });
    assert!(nices.len() >= 2, "{nices:?}");
    assert!(nices.iter().all(|n| *n == lower.to_string()), "{nices:?}");
    // Raising priority back needs CAP_SYS_NICE or RLIMIT_NICE: either applied or denied, never
    // claimed without effect.
    match act(id, Action::Priority(current), WAIT) {
        Outcome::Applied | Outcome::Denied => {}
        other => panic!("unexpected {other:?}"),
    }

    let allowed = |t: &str| {
        std::fs::read_to_string(format!("{t}/status"))
            .ok()?
            .lines()
            .find_map(|l| l.strip_prefix("Cpus_allowed_list:"))
            .map(|v| v.trim().to_string())
    };
    let first = Cpus::parse(&allowed("/proc/self").unwrap())
        .unwrap()
        .iter()
        .next()
        .unwrap();
    let one = Cpus::parse(&first.to_string()).unwrap();
    assert_eq!(act(id, Action::Affinity(one), WAIT), Outcome::Applied);
    let lists = task_field(me, allowed);
    assert!(lists.iter().all(|l| *l == first.to_string()), "{lists:?}");
    let none = Cpus::parse("1023").unwrap();
    assert!(matches!(
        act(id, Action::Affinity(none), WAIT),
        Outcome::Unsupported(_)
    ));
    for w in workers {
        w.thread().unpark();
        let _ = w.join();
    }
}

#[test]
fn cpu_lists_round_trip() {
    let c = Cpus::parse(" 0-3, 8,10-11 ").unwrap();
    assert_eq!(c.to_string(), "0-3,8,10-11");
    assert_eq!(c.iter().collect::<Vec<_>>(), [0, 1, 2, 3, 8, 10, 11]);
    assert_eq!(Cpus::parse("1023").unwrap().to_string(), "1023");
    for bad in ["", "a", "3-1", "1024", "0,,1"] {
        assert_eq!(Cpus::parse(bad), None, "{bad}");
    }
}
