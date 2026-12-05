use super::*;
use std::{fs, path::PathBuf};

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("load-scope-capture-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{name}.{EXTENSION}"));
    let _ = fs::remove_file(&path);
    path
}

fn header() -> Header {
    Header {
        schema: SCHEMA,
        app_version: "0.0.0-test".into(),
        started_unix_ms: 1_700_000_000_000,
        command: vec!["cargo".into(), "test".into()],
        cwd: "/work/project".into(),
        git: Some(Git {
            commit: "abc123".into(),
            dirty: true,
        }),
        host: Host {
            hostname: Some("box".into()),
            kernel: Some("6.0".into()),
            logical_cpus: 2,
        },
        coverage: Coverage::Cgroup,
        sample_ms: 500,
    }
}

fn sample(t_ms: u64) -> Sample {
    Sample {
        t_ms,
        host_cpu: Reading::Value(12.5),
        per_cpu: vec![Reading::Value(20.0), Reading::Unavailable],
        memory_used: Reading::Value(1 << 30),
        disk_read: Reading::Denied,
        disk_write: Reading::Stale,
        net_read: Reading::Error("gone".into()),
        net_write: Reading::Value(0.0),
        workload: Workload {
            cpu_percent: Reading::Value(95.0),
            memory_bytes: Reading::Value(4096),
            disk_read: Reading::Unavailable,
            disk_write: Reading::Value(1.5),
            processes: Reading::Value(3),
        },
        top: vec![Contributor {
            pid: 42,
            name: "rustc".into(),
            cpu_percent: Reading::Unavailable,
            memory_bytes: 1 << 20,
        }],
    }
}

fn end() -> End {
    End {
        elapsed_ms: 1000,
        exit: Exit::Signal(9),
        cpu_time_ms: Reading::Value(900),
        peak_memory_bytes: Reading::Value(8192),
        peak_memory_note: "cgroup memory.peak".into(),
        disk_read_bytes: Reading::Unavailable,
        disk_write_bytes: Reading::Value(10),
    }
}

/// Missing readings of every kind survive, and are not turned into zero.
#[test]
fn round_trip_keeps_missing_values() {
    let path = temp("rt");
    let mut w = Writer::create(&path, &header()).unwrap();
    w.sample(&sample(0)).unwrap();
    let late = Marker {
        t_ms: 700,
        name: "test".into(),
    };
    let early = Marker {
        t_ms: 100,
        name: "build".into(),
    };
    w.marker(&late).unwrap();
    w.marker(&early).unwrap();
    w.sample(&sample(500)).unwrap();
    w.finish(&end()).unwrap();
    let c = read(&path).unwrap();
    assert_eq!(c.header, header());
    assert_eq!(c.samples, vec![sample(0), sample(500)]);
    assert_eq!(
        c.markers,
        vec![early.clone(), late.clone()],
        "sorted by time"
    );
    assert_eq!(phase_at(&c.markers, 50), None);
    assert_eq!(phase_at(&c.markers, 700), Some(&late));
    assert_eq!(phase_at(&c.markers, 699), Some(&early));
    assert_eq!(c.end, Some(end()));
    assert!(
        Writer::create(&path, &header()).is_err(),
        "never overwrites"
    );
}

#[test]
fn crashed_recorder_leaves_a_readable_incomplete_capture() {
    let path = temp("crash");
    let mut w = Writer::create(&path, &header()).unwrap();
    w.sample(&sample(0)).unwrap();
    w.sample(&sample(500)).unwrap();
    drop(w); // no finish: the zstd frame is never closed
    let c = read(&path).unwrap();
    assert_eq!(c.samples.len(), 2);
    assert_eq!(c.end, None);

    // Cut mid-file as well: the readable prefix is kept.
    let bytes = fs::read(&path).unwrap();
    fs::write(&path, &bytes[..bytes.len() - 7]).unwrap();
    let c = read(&path).unwrap();
    assert!(c.samples.len() <= 2 && c.end.is_none());
}

fn write_raw(path: &Path, lines: &[&str]) {
    let mut e = zstd::Encoder::new(File::create(path).unwrap(), 3).unwrap();
    for l in lines {
        writeln!(e, "{l}").unwrap();
    }
    e.finish().unwrap();
}

#[test]
fn newer_schema_and_foreign_files_are_refused_clearly() {
    let path = temp("newer");
    write_raw(&path, &[r#"{"kind":"header","schema":99,"future":true}"#]);
    let err = read(&path).unwrap_err();
    assert!(matches!(err, ReadError::NewerSchema(99)));
    assert!(err.to_string().contains("update load-scope"));

    fs::write(&path, b"plain text").unwrap();
    assert!(matches!(read(&path), Err(ReadError::NotCapture(_))));

    write_raw(&path, &[r#"{"kind":"sample","schema":1}"#]);
    assert!(matches!(read(&path), Err(ReadError::NotCapture(_))));
}

#[test]
fn corruption_before_the_last_line_is_an_error() {
    let path = temp("corrupt");
    let h = serde_json::to_string(&Line::Header(header())).unwrap();
    let s = serde_json::to_string(&Line::Sample(sample(0))).unwrap();
    write_raw(&path, &[&h, "{oops", &s]);
    assert!(matches!(read(&path), Err(ReadError::Line { line: 2, .. })));
}

/// Captures written before `top` existed still read, with no contributors.
#[test]
fn samples_without_contributors_still_read() {
    let mut line = serde_json::to_value(Line::Sample(sample(0))).unwrap();
    line.as_object_mut().unwrap().remove("top");
    let Line::Sample(s) = serde_json::from_value(line).unwrap() else {
        panic!("not a sample")
    };
    assert!(s.top.is_empty());
}

#[test]
fn reading_wire_form_is_explicit() {
    let json = serde_json::to_string(&sample(0).workload).unwrap();
    assert!(json.contains(r#""cpu_percent":{"value":95.0}"#), "{json}");
    assert!(json.contains(r#""disk_read":"unavailable""#), "{json}");
}
