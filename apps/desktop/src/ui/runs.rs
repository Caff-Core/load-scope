//! Runs route (AC-007): recorded runs from `load-scope record`, newest first.

use crate::state::export::{self, Prepared, prepare};
use crate::ui::chart::HoverHandler;
use capture::export::Redaction;
use capture::{Capture, Coverage, Exit};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, button::Button,
    button::ButtonVariants as _, h_flex, v_flex,
};
use gpui_kit::*;
use std::rc::Rc;
use std::time::Duration;
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub struct Run {
    pub file: String,
    pub capture: Result<Capture, String>,
}

/// shortcut: keeps every capture in memory; read summaries only once history grows large.
pub fn load(dir: &Path) -> Result<Vec<Run>, String> {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("cannot read {}: {e}", dir.display())),
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.to_string_lossy()
                .ends_with(&format!(".{}", capture::EXTENSION))
        })
        .collect();
    // Names start with the start time in Unix ms, so name order is time order.
    paths.sort_unstable_by(|a, b| b.cmp(a));
    Ok(paths
        .into_iter()
        .map(|p| Run {
            file: p.file_name().unwrap_or_default().to_string_lossy().into(),
            capture: capture::read(&p).map_err(|e| e.to_string()),
        })
        .collect())
}

fn age(started_ms: u64, now_ms: u64) -> String {
    let min = now_ms.saturating_sub(started_ms) / 60_000;
    match min {
        0 => "just now".into(),
        1..60 => format!("{min} min ago"),
        60..1440 => format!("{} h ago", min / 60),
        _ => format!("{} d ago", min / 1440),
    }
}

pub fn duration(ms: u64) -> String {
    if ms < 60_000 {
        format!("{:.1} s", ms as f64 / 1000.0)
    } else {
        format!("{}m {:02}s", ms / 60_000, ms / 1000 % 60)
    }
}

pub fn exit_text(exit: Exit) -> String {
    match exit {
        Exit::Code(0) => "exit 0".into(),
        Exit::Code(c) => format!("failed, exit {c}"),
        Exit::Signal(s) => format!("killed by signal {s}"),
    }
}

/// One line describing the run, and the problem to show in place of a result, if any.
pub fn describe(c: &Capture, now_ms: u64) -> (String, Option<String>) {
    let h = &c.header;
    let mut parts = vec![age(h.started_unix_ms, now_ms)];
    if let Some(end) = &c.end {
        parts.push(duration(end.elapsed_ms));
        parts.push(exit_text(end.exit));
    }
    parts.push(match h.coverage {
        Coverage::Cgroup => "cgroup".into(),
        Coverage::Polling => "polling (partial)".into(),
    });
    if let Some(g) = &h.git {
        let short = g.commit.get(..8).unwrap_or(&g.commit);
        parts.push(if g.dirty {
            format!("{short} (dirty)")
        } else {
            short.into()
        });
    }
    let problem = c
        .end
        .is_none()
        .then(|| "Incomplete: the recorder stopped before the command finished".to_string());
    (parts.join(" · "), problem)
}

pub enum Export {
    Preview(Box<Prepared>, Redaction),
    Writing,
    Written(Result<PathBuf, String>),
}

pub struct RunsView {
    dir: Option<PathBuf>,
    pub runs: Option<Result<Vec<Run>, String>>,
    loading: Option<Task<()>>,
    /// Indices into `runs`, at most two, in selection order.
    pub selected: Vec<usize>,
    pub comparing: bool,
    pub export: Option<Export>,
    cursor: Option<Duration>,
}

impl RunsView {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self {
            dir,
            runs: None,
            loading: None,
            selected: Vec::new(),
            comparing: false,
            cursor: None,
            export: None,
        }
    }

    /// Builds the redacted export of the current comparison for preview; nothing is written.
    pub fn preview_export(&mut self, opts: Redaction, cx: &mut Context<Self>) {
        if let Some((a, b)) = self.pair() {
            let all: Vec<&Capture> = self.all();
            self.export = Some(Export::Preview(Box::new(prepare(a, b, &all, opts)), opts));
            cx.notify();
        }
    }

    fn all(&self) -> Vec<&Capture> {
        self.runs
            .iter()
            .flatten()
            .flatten()
            .filter_map(|r| r.capture.as_ref().ok())
            .collect()
    }

    /// Writes the previewed export next to the runs directory, off the UI thread.
    pub fn write_export(&mut self, cx: &mut Context<Self>) {
        let Some(Export::Preview(p, _)) = self.export.take() else {
            return;
        };
        let Some(exports) = self
            .dir
            .as_ref()
            .and_then(|d| d.parent())
            .map(|d| d.join("exports"))
        else {
            self.export = Some(Export::Written(Err("No data directory".into())));
            cx.notify();
            return;
        };
        self.export = Some(Export::Writing);
        cx.notify();
        self.loading = Some(cx.spawn(async move |this, cx| {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64);
            let result = cx
                .background_spawn(async move {
                    export::write(&exports, &p, now).map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.export = Some(Export::Written(result));
                cx.notify();
            });
        }));
    }

    /// Selects up to two readable runs; a third replaces the earliest selection.
    pub fn toggle(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(pos) = self.selected.iter().position(|&s| s == i) {
            self.selected.remove(pos);
        } else {
            self.selected.push(i);
            if self.selected.len() > 2 {
                self.selected.remove(0);
            }
        }
        cx.notify();
    }

    /// The selected runs as (older, newer).
    pub fn pair(&self) -> Option<(&Capture, &Capture)> {
        let runs = self.runs.as_ref()?.as_ref().ok()?;
        let [x, y] = self.selected[..] else {
            return None;
        };
        let (x, y) = (
            runs.get(x)?.capture.as_ref().ok()?,
            runs.get(y)?.capture.as_ref().ok()?,
        );
        Some(if x.header.started_unix_ms <= y.header.started_unix_ms {
            (x, y)
        } else {
            (y, x)
        })
    }

    pub fn set_comparing(&mut self, on: bool, cx: &mut Context<Self>) {
        self.comparing = on && self.pair().is_some();
        self.cursor = None;
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.dir.clone() else {
            self.runs = Some(Err("No data directory (set XDG_DATA_HOME or HOME)".into()));
            cx.notify();
            return;
        };
        self.loading = Some(cx.spawn(async move |this, cx| {
            let runs = cx.background_spawn(async move { load(&dir) }).await;
            let _ = this.update(cx, |this, cx| {
                this.runs = Some(runs);
                // Indices refer to the old list.
                this.selected.clear();
                this.comparing = false;
                this.export = None;
                cx.notify();
            });
        }));
    }
}

impl RunsView {
    fn export_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        let theme = cx.theme();
        let panel = v_flex()
            .gap_2()
            .p_2()
            .border_1()
            .border_color(theme.border)
            .rounded_md();
        let dismiss = Button::new("dismiss-export")
            .ghost()
            .label("Close")
            .on_click(cx.listener(|this, _, _, cx| {
                this.export = None;
                cx.notify();
            }));
        Some(match self.export.as_ref()? {
            Export::Writing => panel.child("Writing export…"),
            Export::Written(Ok(dir)) => panel
                .child(format!("Exported to {}", dir.display()))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Import elsewhere with: load-scope import <folder>"),
                )
                .child(dismiss),
            Export::Written(Err(e)) => panel
                .child(
                    div()
                        .text_color(theme.danger)
                        .child(format!("Export failed: {e}")),
                )
                .child(dismiss),
            Export::Preview(p, opts) => {
                let keep = opts.keep_args;
                panel
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(format!(
                        "Export preview: {} runs and summary.md",
                        p.runs.len()
                    )))
                    .child(div().text_xs().child(export::REDACTION_NOTE))
                    .children(p.problems.iter().map(|e| {
                        div()
                            .text_sm()
                            .text_color(theme.danger)
                            .child(format!("Not redacted: {e}. Writing is disabled."))
                    }))
                    .child(
                        div()
                            .id("export-preview")
                            .max_h(px(220.))
                            .overflow_y_scroll()
                            .p_2()
                            .bg(theme.muted)
                            .font_family("monospace")
                            .text_xs()
                            .child(p.summary.clone()),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("write-export")
                                    .primary()
                                    .label("Write export")
                                    .disabled(!p.problems.is_empty())
                                    .on_click(cx.listener(|this, _, _, cx| this.write_export(cx))),
                            )
                            .child(
                                Button::new("export-args")
                                    .outline()
                                    .label(if keep {
                                        "Command arguments: included"
                                    } else {
                                        "Command arguments: removed"
                                    })
                                    .selected(keep)
                                    .tooltip("Arguments can hold tokens; absolute paths are removed either way")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.preview_export(Redaction { keep_args: !keep }, cx)
                                    })),
                            )
                            .child(dismiss),
                    )
            }
        })
    }
}

impl Render for RunsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        if self.comparing
            && let Some((a, b)) = self.pair()
        {
            let view = cx.entity().downgrade();
            let on_hover: HoverHandler = Rc::new(move |t, _, cx| {
                let _ = view.update(cx, |v, cx| {
                    if v.cursor != t {
                        v.cursor = t;
                        cx.notify();
                    }
                });
            });
            let all = self.all();
            let export_panel = self.export_panel(cx);
            let panel = crate::ui::compare::compare(a, b, &all, self.cursor, on_hover, cx);
            return v_flex()
                .size_full()
                .gap_3()
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("back-to-runs")
                                .outline()
                                .label("Back to runs")
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.set_comparing(false, cx)),
                                ),
                        )
                        .child(
                            Button::new("export-comparison")
                                .outline()
                                .label("Export…")
                                .tooltip("Preview a redacted export of both runs and a summary")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.preview_export(Redaction::default(), cx)
                                })),
                        ),
                )
                .children(export_panel)
                .child(
                    div()
                        .id("compare")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(panel),
                );
        }
        let selected = self.selected.clone();
        let body = match &self.runs {
            None => v_flex().child("Loading runs…"),
            Some(Err(e)) => v_flex().child(div().text_color(theme.danger).child(e.clone())),
            Some(Ok(runs)) if runs.is_empty() => {
                v_flex().gap_1().child("No recorded runs yet.").child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("Record one with: load-scope record -- <command>"),
                )
            }
            Some(Ok(runs)) => v_flex().children(runs.iter().enumerate().map(|(i, run)| {
                let is_selected = selected.contains(&i);
                let select = Button::new(("select-run", i))
                    .xsmall()
                    .outline()
                    .label(if is_selected { "Selected" } else { "Select" })
                    .selected(is_selected)
                    .disabled(run.capture.is_err())
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(i, cx)));
                let (title, detail, problem) = match &run.capture {
                    Ok(c) => {
                        let (detail, problem) = describe(c, now_ms);
                        (c.header.command.join(" "), detail, problem)
                    }
                    Err(e) => (run.file.clone(), String::new(), Some(e.clone())),
                };
                let row = v_flex()
                    .py_2()
                    .child(div().font_family("monospace").text_sm().child(title))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(detail),
                    )
                    .children(problem.map(|p| div().text_xs().text_color(theme.danger).child(p)));
                h_flex()
                    .gap_3()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(select)
                    .child(row)
            })),
        };
        v_flex()
            .size_full()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("compare-runs")
                            .primary()
                            .label("Compare selected")
                            .tooltip("Select two runs to compare them from command start")
                            .disabled(selected.len() != 2)
                            .on_click(cx.listener(|this, _, _, cx| this.set_comparing(true, cx))),
                    )
                    .child(
                        Button::new("rescan-runs")
                            .outline()
                            .label("Rescan")
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    ),
            )
            .child(
                div()
                    .id("runs-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{RunsView, age, describe, duration};
    use crate::ui::shell::tests::open_shell;
    use capture::{Coverage, End, Exit, Git, Header, Host, Writer};
    use gpui::{AppContext as _, TestAppContext};
    use monitor_core::Reading;
    use std::{fs, path::Path};

    pub(crate) fn header(started: u64, command: &str) -> Header {
        Header {
            schema: capture::SCHEMA,
            app_version: "test".into(),
            started_unix_ms: started,
            command: command.split(' ').map(String::from).collect(),
            cwd: "/work".into(),
            git: Some(Git {
                commit: "0123456789abcdef".into(),
                dirty: true,
            }),
            host: Host {
                hostname: None,
                kernel: None,
                logical_cpus: 4,
            },
            coverage: Coverage::Cgroup,
            sample_ms: 500,
        }
    }

    pub(crate) fn end(elapsed_ms: u64, exit: Exit) -> End {
        End {
            elapsed_ms,
            exit,
            cpu_time_ms: Reading::Value(elapsed_ms / 2),
            peak_memory_bytes: Reading::Value(64 << 20),
            peak_memory_note: "test".into(),
            disk_read_bytes: Reading::Unavailable,
            disk_write_bytes: Reading::Value(1 << 20),
        }
    }

    pub(crate) fn write(dir: &Path, started: u64, command: &str, end_: Option<End>) {
        let name = format!("{started}-x.{}", capture::EXTENSION);
        let w = Writer::create(&dir.join(name), &header(started, command)).unwrap();
        if let Some(e) = end_ {
            w.finish(&e).unwrap();
        }
    }

    fn settle(cx: &mut gpui::VisualTestContext, view: &gpui::Entity<RunsView>) {
        for _ in 0..5000 {
            cx.run_until_parked();
            if view.read_with(cx, |v, _| v.runs.is_some()) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("runs never loaded");
    }

    /// Pick two runs, compare them (older is A), draw the panel, and go back.
    #[gpui::test]
    fn select_two_runs_and_compare(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir()
            .join(format!("load-scope-cmp-{}", std::process::id()))
            .join("runs");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        write(&dir, 1_000, "cargo test", Some(end(10_000, Exit::Code(0))));
        write(&dir, 2_000, "cargo test", Some(end(12_000, Exit::Code(0))));
        write(&dir, 3_000, "cargo build", None);
        fs::write(
            dir.join(format!("4000-bad.{}", capture::EXTENSION)),
            b"junk",
        )
        .unwrap();

        let (mut cx, shell) = open_shell(cx);
        let view = cx.new(|_| RunsView::new(Some(dir.clone())));
        // Show this view in the window so drawing renders the compare panel.
        shell.update(&mut cx, |s, _| {
            s.runs = view.clone();
            s.route = crate::state::navigation::Route::Runs;
        });
        view.update(&mut cx, |v, cx| v.refresh(cx));
        settle(&mut cx, &view);
        view.update(&mut cx, |v, cx| {
            v.set_comparing(true, cx);
            assert!(!v.comparing, "nothing selected yet");
            // Newest first: 0 bad, 1 incomplete build, 2 and 3 the two test runs.
            v.toggle(1, cx);
            v.toggle(2, cx);
            v.toggle(3, cx);
            assert_eq!(v.selected, [2, 3], "a third selection replaces the first");
            let (a, b) = v.pair().unwrap();
            assert_eq!(
                (a.header.started_unix_ms, b.header.started_unix_ms),
                (1_000, 2_000)
            );
            v.set_comparing(true, cx);
            assert!(v.comparing);
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        // Export: preview first (drawn), then write next to the runs directory.
        view.update(&mut cx, |v, cx| {
            v.preview_export(capture::export::Redaction::default(), cx)
        });
        view.read_with(&cx, |v, _| {
            let Some(super::Export::Preview(p, _)) = &v.export else {
                panic!("no preview")
            };
            assert!(p.problems.is_empty(), "{:?}", p.problems);
            assert!(p.summary.contains("## Redaction"));
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        view.update(&mut cx, |v, cx| v.write_export(cx));
        let mut written = None;
        for _ in 0..5000 {
            cx.run_until_parked();
            written = view.read_with(&cx, |v, _| match &v.export {
                Some(super::Export::Written(r)) => Some(r.clone()),
                _ => None,
            });
            if written.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let out = written.expect("export finished").expect("export written");
        assert!(out.starts_with(dir.parent().unwrap().join("exports")));
        assert!(out.join("summary.md").exists());

        view.update(&mut cx, |v, cx| v.set_comparing(false, cx));
        view.update(&mut cx, |v, cx| v.refresh(cx));
        view.update(&mut cx, |v, _| v.runs = None);
        settle(&mut cx, &view);
        view.read_with(&cx, |v, _| assert!(v.selected.is_empty() && !v.comparing));
    }

    #[test]
    fn text_helpers() {
        assert_eq!(age(0, 30_000), "just now");
        assert_eq!(age(0, 5 * 60_000), "5 min ago");
        assert_eq!(age(0, 3 * 3_600_000), "3 h ago");
        assert_eq!(duration(1_500), "1.5 s");
        assert_eq!(duration(125_000), "2m 05s");
    }

    /// Complete, incomplete and unreadable captures are all listed, newest first.
    #[gpui::test]
    fn lists_complete_incomplete_and_unreadable_runs(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("load-scope-runs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        write(
            &dir,
            1_000,
            "cargo test",
            Some(end(90_000, Exit::Code(101))),
        );
        write(&dir, 2_000, "cargo build", None);
        fs::write(
            dir.join(format!("3000-bad.{}", capture::EXTENSION)),
            b"junk",
        )
        .unwrap();
        fs::write(dir.join("notes.txt"), b"ignored").unwrap();

        let (mut cx, _) = open_shell(cx);
        let view = cx.new(|_| RunsView::new(Some(dir.clone())));
        view.update(&mut cx, |v, cx| v.refresh(cx));
        for _ in 0..5000 {
            cx.run_until_parked();
            if view.read_with(&cx, |v, _| v.runs.is_some()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        view.read_with(&cx, |v, _| {
            let runs = v.runs.as_ref().unwrap().as_ref().unwrap();
            let files: Vec<&str> = runs.iter().map(|r| r.file.as_str()).collect();
            assert_eq!(files.len(), 3);
            assert!(files[0].starts_with("3000-"));
            assert!(
                runs[0]
                    .capture
                    .as_ref()
                    .unwrap_err()
                    .contains("not a load-scope capture")
            );
            let (_, problem) = describe(runs[1].capture.as_ref().unwrap(), 2_000);
            assert!(problem.unwrap().starts_with("Incomplete"));
            let (detail, problem) = describe(runs[2].capture.as_ref().unwrap(), 61_000);
            assert_eq!(
                detail,
                "1 min ago · 1m 30s · failed, exit 101 · cgroup · 01234567 (dirty)"
            );
            assert_eq!(problem, None);
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }
}
