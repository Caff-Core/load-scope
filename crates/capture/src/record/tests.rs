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

/// A script inside the recording marks phases; the capture keeps them on the command's clock.
#[test]
fn phase_markers_from_inside_the_recording() {
    // The same line `load-scope mark` appends.
    let mark = |n: &str| format!(r#"printf '%s\t%s\n' "$(date +%s%3N)" '{n}' >> "${MARKS_ENV}""#);
    let script = format!(
        "{}; sleep 0.3; {}; sleep 0.2",
        mark("build"),
        mark("unit tests")
    );
    let o = opts("marks", &["sh", "-c", &script], false);
    let r = record(&o).unwrap();
    let c = read(&r.path).unwrap();
    let names: Vec<&str> = c.markers.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["build", "unit tests"]);
    assert!(c.markers[0].t_ms < 300, "{:?}", c.markers);
    assert!(c.markers[1].t_ms >= 300 && c.markers[1].t_ms < c.end.unwrap().elapsed_ms);
    let leftovers: Vec<_> = fs::read_dir(&o.out_dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(".marks"))
        .collect();
    assert!(leftovers.is_empty(), "marks file removed");
}

/// nextest runs each test in its own process, so setting the variable here is isolated.
#[test]
fn mark_appends_a_clean_line_and_is_a_no_op_outside_a_recording() {
    let file = out_dir("mark-fn").with_extension("marks");
    let _ = fs::remove_file(&file);
    // SAFETY: single-threaded at this point of the test; no other code reads the variable.
    unsafe { std::env::remove_var(MARKS_ENV) };
    assert!(!mark("x").unwrap());
    unsafe { std::env::set_var(MARKS_ENV, &file) };
    assert!(mark("x").is_err(), "never creates the file");
    fs::write(&file, "").unwrap();
    assert!(mark("  unit\ttests\n ").unwrap());
    let text = fs::read_to_string(&file).unwrap();
    let (ms, name) = text.trim_end_matches('\n').split_once('\t').unwrap();
    assert!(ms.parse::<u64>().is_ok());
    assert_eq!(name, "unit tests");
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
