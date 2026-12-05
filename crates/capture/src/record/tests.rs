use super::*;
use crate::read;

fn out_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("load-scope-rec-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    d
}

fn opts(name: &str, cmd: &[&str], cgroup: bool) -> Options {
    Options {
        command: cmd.iter().map(|s| s.to_string()).collect(),
        cwd: std::env::current_dir().unwrap(),
        out_dir: out_dir(name),
        sample: Duration::from_millis(100),
        cgroup,
    }
}

#[test]
fn exit_code_and_signal_pass_through() {
    let r = record(&opts("code", &["sh", "-c", "exit 3"], false)).unwrap();
    assert_eq!(r.exit, Exit::Code(3));
    assert_eq!(r.exit.code(), 3);
    let c = read(&r.path).unwrap();
    assert_eq!(c.end.unwrap().exit, Exit::Code(3));
    assert_eq!(c.header.command, ["sh", "-c", "exit 3"]);

    let r = record(&opts("sig", &["sh", "-c", "kill -TERM $$"], false)).unwrap();
    assert_eq!(r.exit, Exit::Signal(15));
    assert_eq!(r.exit.code(), 143);
}

#[test]
fn missing_command_is_an_error_not_a_capture() {
    let o = opts("missing", &["load-scope-no-such-command"], false);
    assert!(record(&o).is_err());
    assert!(fs::read_dir(&o.out_dir).map_or(true, |mut d| d.next().is_none()));
}

/// Polling coverage: CPU time comes from the reaped children, memory from sampled RSS,
/// disk bytes are not measured and say so.
#[test]
fn polling_measures_a_busy_child_and_marks_partial_coverage() {
    let busy = "i=0; while [ $i -lt 400000 ]; do i=$((i+1)); done";
    let r = record(&opts("poll", &["sh", "-c", busy], false)).unwrap();
    assert_eq!(r.coverage, Coverage::Polling);
    let c = read(&r.path).unwrap();
    let end = c.end.unwrap();
    assert!(
        end.cpu_time_ms.value().unwrap() >= 100,
        "{:?}",
        end.cpu_time_ms
    );
    assert!(end.peak_memory_bytes.value().unwrap() > 0);
    assert!(end.peak_memory_note.contains("polling"));
    assert_eq!(end.disk_read_bytes, Reading::Unavailable);
    assert!(c.samples.len() >= 2);
    assert!(
        c.samples
            .iter()
            .any(|s| s.workload.cpu_percent.value().is_some_and(|v| v > 10.0)),
        "workload CPU seen while busy"
    );
    // The busy shell is observed as a top contributor with measured CPU.
    assert!(c.samples.iter().any(|s| {
        s.top
            .first()
            .is_some_and(|t| t.name == "sh" && t.cpu_percent.value().is_some_and(|v| v > 10.0))
    }));
    assert!(c.samples.iter().all(|s| s.top.len() <= 5));
}

/// cgroup coverage where `systemd-run --user --scope` works; otherwise the fallback is used
/// and reported, never claimed as cgroup.
#[test]
fn cgroup_scope_or_reported_fallback() {
    let alloc = "python3 -c 'b = bytearray(64 << 20); import time; time.sleep(0.4)' || true";
    let r = record(&opts("cg", &["sh", "-c", alloc], true)).unwrap();
    let c = read(&r.path).unwrap();
    assert_eq!(c.header.coverage, r.coverage);
    let end = c.end.unwrap();
    if r.coverage == Coverage::Cgroup {
        assert!(end.peak_memory_note.contains("memory.peak"));
        match end.peak_memory_bytes {
            Reading::Value(v) => assert!(v >= 64 << 20, "peak {v}"),
            Reading::Stale => eprintln!("final cgroup read lost the race; reported as stale"),
            other => panic!("unexpected {other:?}"),
        }
        assert!(
            c.samples
                .iter()
                .any(|s| s.workload.processes.value().is_some())
        );
        assert!(
            c.samples
                .iter()
                .any(|s| s.top.iter().any(|t| t.name.starts_with("python"))),
            "cgroup members are observed as contributors"
        );
    } else {
        eprintln!("skipped cgroup assertions: systemd-run --user --scope unavailable");
    }
}

#[test]
fn git_metadata_inside_a_repository() {
    let repo = out_dir("repo");
    fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .current_dir(&repo)
            .output()
    };
    if git(&["init", "-q"]).is_err() {
        eprintln!("skipped: git not available");
        return;
    }
    fs::write(repo.join("f"), "1").unwrap();
    git(&["add", "f"]).unwrap();
    git(&["commit", "-q", "-m", "x"]).unwrap();
    let mut o = opts("git", &["true"], false);
    o.cwd = repo.clone();
    let clean = read(&record(&o).unwrap().path).unwrap().header.git.unwrap();
    assert_eq!(clean.commit.len(), 40);
    assert!(!clean.dirty);
    fs::write(repo.join("f"), "2").unwrap();
    let dirty = read(&record(&o).unwrap().path).unwrap().header.git.unwrap();
    assert!(dirty.dirty);
    assert_eq!(dirty.commit, clean.commit);
}
