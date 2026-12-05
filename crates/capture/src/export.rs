//! Redacted export (AC-007, TEST-007): captures that can be shared without command
//! arguments, absolute paths, host names, project directories or commits.

use crate::{Capture, Git, Line, Writer};
use std::{
    collections::HashMap,
    hash::{BuildHasher, RandomState},
    io,
    path::Path,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Redaction {
    /// Keep command arguments (absolute paths in them are still removed).
    pub keep_args: bool,
}

/// One export's aliases. The keyed hash uses a random key that is never written, so equal
/// inputs share an alias inside one export but cannot be recovered by guessing.
pub struct Redactor {
    key: RandomState,
    opts: Redaction,
    hosts: HashMap<String, String>,
    projects: HashMap<String, String>,
    /// Original values that must not appear anywhere in the export.
    pub secrets: Vec<String>,
}

fn is_abs_path(s: &str) -> bool {
    s.starts_with('/') && s.len() > 1
}

/// A path may start after these, e.g. `--config=/x`, `file:/x`, `"/x"`, `(/x`.
fn path_may_start_after(c: char) -> bool {
    c.is_whitespace() || "=:,;'\"([{".contains(c)
}

fn path_ends_at(c: char) -> bool {
    c.is_whitespace() || "'\",;)]}".contains(c)
}

/// Replaces every absolute path in free text with `<path>`, wherever it starts.
/// `verify` uses the same rule, so whatever this misses the check also refuses.
pub fn scrub_paths(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev = None;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let starts = c == '/'
            && prev.is_none_or(path_may_start_after)
            && text[i + 1..]
                .chars()
                .next()
                .is_some_and(|n| !path_ends_at(n));
        if starts {
            out.push_str("<path>");
            while chars.next_if(|&(_, n)| !path_ends_at(n)).is_some() {}
            prev = Some('>');
        } else {
            out.push(c);
            prev = Some(c);
        }
    }
    out
}

/// Whether `text` holds an absolute path by the rule `scrub_paths` removes.
pub fn has_abs_path(text: &str) -> bool {
    scrub_paths(text) != text
}

impl Redactor {
    pub fn new(opts: Redaction) -> Self {
        Self {
            key: RandomState::new(),
            opts,
            hosts: HashMap::new(),
            projects: HashMap::new(),
            secrets: Vec::new(),
        }
    }

    fn alias(&self, kind: &str, value: &str) -> String {
        format!("{kind}-{:08x}", self.key.hash_one(value) as u32)
    }

    fn numbered(map: &mut HashMap<String, String>, kind: &str, value: &str) -> String {
        let n = map.len() + 1;
        map.entry(value.to_string())
            .or_insert_with(|| format!("{kind}-{n}"))
            .clone()
    }

    pub fn redact(&mut self, c: &Capture) -> Capture {
        let mut out = c.clone();
        let h = &mut out.header;
        let program = h.command.first().cloned().unwrap_or_default();
        let base = Path::new(&program)
            .file_name()
            .map_or_else(|| "command".into(), |n| n.to_string_lossy().into_owned());
        if is_abs_path(&program) {
            self.secrets.push(program.clone());
        }
        let args = &h.command[h.command.len().min(1)..];
        let mut command = vec![base];
        if self.opts.keep_args {
            command.extend(args.iter().map(|a| scrub_paths(a)));
        } else if !args.is_empty() {
            // Keep runs of the same arguments comparable without revealing them. Only
            // token-like arguments are leak-checked; short words such as `test` would
            // flag ordinary phase names.
            command.push(format!("<args {}>", self.alias("args", &args.join("\0"))));
            self.secrets
                .extend(args.iter().filter(|a| a.len() >= 8).cloned());
        }
        h.command = command;
        self.secrets.push(h.cwd.clone());
        h.cwd = Self::numbered(&mut self.projects, "project", &h.cwd);
        if let Some(name) = h.host.hostname.take() {
            h.host.hostname = Some(Self::numbered(&mut self.hosts, "host", &name));
            self.secrets.push(name);
        }
        if let Some(g) = &h.git {
            self.secrets.push(g.commit.clone());
            h.git = Some(Git {
                commit: self.alias("commit", &g.commit),
                dirty: g.dirty,
            });
        }
        for m in &mut out.markers {
            m.name = scrub_paths(&m.name);
        }
        for t in out.samples.iter_mut().flat_map(|s| &mut s.top) {
            t.name = scrub_paths(&t.name);
        }
        out
    }
}

/// Problems that make `text` unsafe to share: any secret it still contains, and any absolute
/// path anywhere in it (same rule as `scrub_paths`).
pub fn verify(text: &str, secrets: &[String]) -> Vec<String> {
    let mut problems: Vec<String> = secrets
        .iter()
        .filter(|s| s.len() >= 4 && text.contains(s.as_str()))
        .map(|s| format!("contains an original value ({} characters)", s.len()))
        .collect();
    if has_abs_path(text) {
        problems.push("contains an absolute path".into());
    }
    problems
}

/// Serialized lines of a capture, as written to disk.
pub fn lines(c: &Capture) -> String {
    let mut out = Vec::new();
    out.push(Line::Header(c.header.clone()));
    out.extend(c.markers.iter().cloned().map(Line::Marker));
    out.extend(c.samples.iter().cloned().map(Line::Sample));
    out.extend(c.end.clone().map(Line::End));
    out.iter()
        .filter_map(|l| serde_json::to_string(l).ok())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Writes a capture file (no `end` line for an incomplete capture).
pub fn write(path: &Path, c: &Capture) -> io::Result<()> {
    let mut w = Writer::create(path, &c.header)?;
    for m in &c.markers {
        w.marker(m)?;
    }
    for s in &c.samples {
        w.sample(s)?;
    }
    match &c.end {
        Some(end) => w.finish(end),
        None => Ok(()),
    }
}

/// Copies every readable capture in `from` into `runs`, skipping names already there.
/// Unreadable files are refused, not copied. Returns how many were imported.
pub fn import(from: &Path, runs: &Path) -> io::Result<usize> {
    std::fs::create_dir_all(runs)?;
    let mut n = 0;
    for entry in std::fs::read_dir(from)?.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if !name
            .to_string_lossy()
            .ends_with(&format!(".{}", crate::EXTENSION))
        {
            continue;
        }
        crate::read(&path).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: {e}", name.to_string_lossy()),
            )
        })?;
        let target = runs.join(&name);
        if !target.exists() {
            std::fs::copy(&path, &target)?;
            n += 1;
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Coverage, End, Exit, Header, Host, Marker, SCHEMA};
    use monitor_core::Reading;

    fn capture(args: &[&str], cwd: &str) -> Capture {
        let mut command = vec!["/home/dev/.cargo/bin/cargo".to_string()];
        command.extend(args.iter().map(|s| s.to_string()));
        Capture {
            header: Header {
                schema: SCHEMA,
                app_version: "t".into(),
                started_unix_ms: 1,
                command,
                cwd: cwd.into(),
                git: Some(Git {
                    commit: "4f2a9c1d00112233445566778899aabbccddeeff".into(),
                    dirty: true,
                }),
                host: Host {
                    hostname: Some("dev-laptop.corp.example".into()),
                    kernel: Some("6.0".into()),
                    logical_cpus: 8,
                },
                coverage: Coverage::Cgroup,
                sample_ms: 500,
            },
            samples: vec![],
            markers: vec![Marker {
                t_ms: 5,
                name: "load /home/dev/secret-project/data.csv".into(),
            }],
            end: Some(End {
                elapsed_ms: 1000,
                exit: Exit::Code(0),
                cpu_time_ms: Reading::Value(900),
                peak_memory_bytes: Reading::Value(1 << 20),
                peak_memory_note: "note".into(),
                disk_read_bytes: Reading::Unavailable,
                disk_write_bytes: Reading::Value(7),
            }),
        }
    }

    /// TEST-007: a token in the arguments and every path, host and commit are gone; equal
    /// arguments share an alias so repeated runs still group; measurements are unchanged.
    #[test]
    fn redaction_removes_tokens_paths_hosts_projects_and_commits() {
        let token = "--token=ghp_SuperSecretValue123";
        let a = capture(&["test", token], "/home/dev/secret-project");
        let b = capture(&["test", token], "/home/dev/secret-project");
        let mut r = Redactor::new(Redaction::default());
        let (ra, rb) = (r.redact(&a), r.redact(&b));
        let text = format!("{}\n{}", lines(&ra), lines(&rb));
        assert_eq!(verify(&text, &r.secrets), Vec::<String>::new(), "{text}");
        assert!(!text.contains("ghp_"));
        assert!(!text.contains("secret-project"));
        assert!(!text.contains("dev-laptop"));
        assert!(!text.contains("4f2a9c1d"));
        assert_eq!(ra.header.command[0], "cargo");
        assert_eq!(
            ra.header.command, rb.header.command,
            "same args, same alias"
        );
        assert_eq!(ra.header.cwd, "project-1");
        assert_eq!(ra.header.host.hostname.as_deref(), Some("host-1"));
        assert_eq!(ra.markers[0].name, "load <path>");
        assert_eq!(ra.end, a.end);

        let other = r.redact(&capture(&["build"], "/srv/other"));
        assert_ne!(other.header.command, ra.header.command);
        assert_eq!(other.header.cwd, "project-2");
    }

    #[test]
    fn verify_catches_leaks() {
        let secrets = vec!["hunter2-password".to_string()];
        assert_eq!(verify(r#"{"cwd":"project-1"}"#, &secrets).len(), 0);
        assert_eq!(verify(r#"{"x":"hunter2-password"}"#, &secrets).len(), 1);
        assert_eq!(verify(r#"{"cwd":"/home/dev"}"#, &[]).len(), 1);
        // Paths inside a value are caught too, not only at its start.
        assert_eq!(verify(r#"{"m":"load file:/home/dev/x"}"#, &[]).len(), 1);
        assert_eq!(verify(r#"{"a":"--config=/etc/x"}"#, &[]).len(), 1);
        // Ordinary slashes are not paths.
        assert_eq!(verify("rate kB/s, kworker/0:1, a / b", &[]).len(), 0);
    }

    #[test]
    fn paths_are_scrubbed_wherever_they_start() {
        assert_eq!(scrub_paths("--config=/home/dev/x.toml"), "--config=<path>");
        assert_eq!(
            scrub_paths("load file:/home/dev/d.csv now"),
            "load file:<path> now"
        );
        assert_eq!(
            scrub_paths("open(/tmp/x) '/srv/y'"),
            "open(<path>) '<path>'"
        );
        assert_eq!(scrub_paths("/usr/bin/sh"), "<path>");
        assert_eq!(scrub_paths("kB/s a / b x//y"), "kB/s a / b x//y");
    }

    #[test]
    fn keeping_arguments_still_removes_paths() {
        let mut r = Redactor::new(Redaction { keep_args: true });
        let c = r.redact(&capture(
            &[
                "test",
                "/home/dev/x.toml",
                "--manifest-path=/home/dev/Cargo.toml",
            ],
            "/w",
        ));
        assert_eq!(
            c.header.command,
            ["cargo", "test", "<path>", "--manifest-path=<path>"]
        );
        assert!(verify(&lines(&c), &r.secrets).is_empty());
    }
}
