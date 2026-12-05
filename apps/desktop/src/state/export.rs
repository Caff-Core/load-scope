//! Export a comparison (AC-007, TEST-007): redacted captures of both runs and their repeated
//! trials, plus a Markdown summary, verified before anything is written.

use crate::state::compare::{deltas, trials};
use capture::{
    Capture,
    export::{Redaction, Redactor, lines, verify},
};
use std::{fs, io, path::Path, path::PathBuf};

pub struct Prepared {
    /// A, B and every repeated trial of either, redacted, in time order.
    pub runs: Vec<Capture>,
    pub summary: String,
    /// Anything still identifying; writing is refused while this is not empty.
    pub problems: Vec<String>,
}

pub const REDACTION_NOTE: &str = "Command arguments are replaced by keyed aliases (equal \
arguments share an alias inside this export), working directories by project-N, host names by \
host-N, commits by keyed aliases, and absolute paths in phase names by <path>. Measurements are \
unchanged.";

fn describe(c: &Capture) -> String {
    let git = c.header.git.as_ref().map_or(String::new(), |g| {
        format!(" · {}{}", g.commit, if g.dirty { " (dirty)" } else { "" })
    });
    format!(
        "`{}` · {} · {:?} coverage{git}",
        c.header.command.join(" "),
        c.header.cwd,
        c.header.coverage
    )
}

pub fn summary(a: &Capture, b: &Capture, all: &[&Capture]) -> String {
    let mut md = format!(
        "# load-scope comparison\n\n- A (older): {}\n- B (newer): {}\n\n| Metric | A | B | B − A |\n|---|---|---|---|\n",
        describe(a),
        describe(b)
    );
    let rows = deltas(a, b, all);
    for r in &rows {
        md += &format!("| {} | {} | {} | {} |\n", r.metric, r.a, r.b, r.delta);
    }
    for r in &rows {
        if let Some(s) = &r.spread {
            md += &format!("\nRepeated trials, {}: {s}", r.metric);
        }
    }
    let phases = |c: &Capture| {
        c.markers
            .iter()
            .map(|m| format!("{} at {:.1} s", m.name, m.t_ms as f64 / 1000.0))
            .collect::<Vec<_>>()
            .join(", ")
    };
    md += &format!(
        "\n\nPhases: A: {} · B: {}\n\n## Redaction\n\n{REDACTION_NOTE}\n",
        phases(a),
        phases(b)
    );
    md
}

pub fn prepare(a: &Capture, b: &Capture, all: &[&Capture], opts: Redaction) -> Prepared {
    let mut set: Vec<&Capture> = trials(a, all);
    set.extend(trials(b, all));
    set.extend([a, b]);
    set.sort_by_key(|c| c.header.started_unix_ms);
    set.dedup_by_key(|c| c.header.started_unix_ms);
    let mut r = Redactor::new(opts);
    let runs: Vec<Capture> = set.iter().map(|c| r.redact(c)).collect();
    // Aliases are stable within one redactor, so these match their copies in `runs`.
    let (ra, rb) = (r.redact(a), r.redact(b));
    let refs: Vec<&Capture> = runs.iter().collect();
    let summary = summary(&ra, &rb, &refs);
    let text = runs
        .iter()
        .map(lines)
        .chain([summary.clone()])
        .collect::<Vec<_>>()
        .join("\n");
    let problems = verify(&text, &r.secrets);
    Prepared {
        runs,
        summary,
        problems,
    }
}

/// Writes `<exports>/<now ms>/`: one capture per run and `summary.md`. Refuses unverified sets.
pub fn write(exports: &Path, p: &Prepared, now_ms: u64) -> io::Result<PathBuf> {
    if !p.problems.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("export not redacted: {}", p.problems.join("; ")),
        ));
    }
    let dir = exports.join(now_ms.to_string());
    fs::create_dir_all(&dir)?;
    for c in &p.runs {
        let base = c.header.command.first().map_or("run", String::as_str);
        let name = format!("{}-{base}.{}", c.header.started_unix_ms, capture::EXTENSION);
        capture::export::write(&dir.join(name), c)?;
    }
    fs::write(dir.join("summary.md"), &p.summary)?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::runs::{load, tests::write as write_fixture};
    use capture::{Exit, Git};

    fn read_all(dir: &Path) -> Vec<Capture> {
        load(dir)
            .unwrap()
            .into_iter()
            .map(|r| r.capture.unwrap())
            .collect()
    }

    /// TEST-007: redact a token and path fixture, export, import into a clean profile, and
    /// reproduce the comparison's numbers, spread included.
    #[test]
    fn export_import_reproduces_the_comparison_without_secrets() {
        let base = std::env::temp_dir().join(format!("load-scope-export-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let mine = base.join("runs");
        let exports = base.join("exports");
        let clean = base.join("clean/runs");
        fs::create_dir_all(&mine).unwrap();
        let end = crate::ui::runs::tests::end;
        let token = "--api-token=sk_live_SECRETSECRET";
        let test_cmd = format!("cargo test {token}");
        write_fixture(&mine, 1_000, &test_cmd, Some(end(10_000, Exit::Code(0))));
        write_fixture(&mine, 2_000, &test_cmd, Some(end(11_000, Exit::Code(0))));
        write_fixture(
            &mine,
            3_000,
            "cargo build",
            Some(end(30_000, Exit::Code(1))),
        );
        let caps = read_all(&mine); // newest first
        let all: Vec<&Capture> = caps.iter().collect();
        let (a, b) = (&caps[2], &caps[0]); // test at 1000, build at 3000

        let p = prepare(a, b, &all, Redaction::default());
        assert!(p.problems.is_empty(), "{:?}", p.problems);
        assert_eq!(p.runs.len(), 3, "A's repeated trial travels with it");
        assert!(
            p.summary
                .contains("| Elapsed | 10.00 s | 30.00 s | +20.00 s (+200%) |"),
            "{}",
            p.summary
        );
        let dir = write(&exports, &p, 99).unwrap();

        // Nothing identifying on disk, in captures or summary.
        for entry in fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            let text = if path.extension().is_some_and(|e| e == "md") {
                fs::read_to_string(&path).unwrap()
            } else {
                capture::export::lines(&capture::read(&path).unwrap())
            };
            for secret in ["sk_live", "/work", "0123456789abcdef"] {
                assert!(!text.contains(secret), "{} leaks {secret}", path.display());
            }
        }

        assert_eq!(capture::export::import(&dir, &clean).unwrap(), 3);
        assert_eq!(
            capture::export::import(&dir, &clean).unwrap(),
            0,
            "no duplicates"
        );
        let imported = read_all(&clean);
        let refs: Vec<&Capture> = imported.iter().collect();
        let (ia, ib) = (&imported[2], &imported[0]);
        assert_eq!(
            deltas(ia, ib, &refs),
            deltas(a, b, &all),
            "comparison reproduced"
        );
        assert!(
            matches!(&ia.header.git, Some(Git { commit, .. }) if commit.starts_with("commit-"))
        );
    }

    #[test]
    fn unverified_exports_are_refused() {
        let c = Capture {
            header: crate::ui::runs::tests::header(1, "x"),
            samples: vec![],
            markers: vec![],
            end: None,
        };
        let mut p = prepare(&c, &c, &[&c], Redaction::default());
        p.problems.push("contains an absolute path".into());
        let dir = std::env::temp_dir().join(format!("load-scope-refuse-{}", std::process::id()));
        assert!(write(&dir, &p, 1).is_err());
        assert!(!dir.join("1").exists());
    }
}
