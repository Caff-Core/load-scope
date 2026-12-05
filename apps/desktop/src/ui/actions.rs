//! Process actions (AC-005, AC-008): confirm the target, act off the UI thread, then re-check
//! the port.

use collectors::ports::{Protocol, scan};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
};
use gpui_kit::*;
use monitor_core::ProcessId;
use process_control::{Action, Outcome, PortAfter, act, port_after};
use std::time::Duration;

/// How long to wait for the process to exit before reporting that it is still running.
const EXIT_WAIT: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub id: ProcessId,
    pub name: SharedString,
    /// Set for actions started from Port Finder: the endpoint to confirm and re-check.
    pub port: Option<(Protocol, u16, SharedString)>,
}

impl Target {
    fn describe(&self) -> String {
        let mut s = format!("{} (PID {})", self.name, self.id.pid);
        if let Some((p, _, endpoint)) = &self.port {
            s += &format!(" listening on {} {endpoint}", p.label());
        }
        s
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Idle,
    Confirm(Target, Action),
    Running(Target, Action),
    /// Result text, and the request to retry with administrator rights when it was denied.
    Done(String, Option<(Target, Action)>),
}

pub enum ActionEvent {
    Finished,
}

pub struct ActionPanel {
    pub state: State,
    task: Option<Task<()>>,
}

impl EventEmitter<ActionEvent> for ActionPanel {}

pub fn outcome_text(
    target: &Target,
    action: Action,
    outcome: &Outcome,
    port: Option<&PortAfter>,
) -> String {
    let who = format!("{} (PID {})", target.name, target.id.pid);
    let mut s = match outcome {
        Outcome::Signalled { exited: true } => format!("{}: {who} exited.", action.label()),
        Outcome::Signalled { exited: false } => {
            format!(
                "{}: signal sent, but {who} is still running.",
                action.label()
            )
        }
        Outcome::Applied => match action {
            Action::Suspend => format!("{who} is suspended."),
            Action::Resume => format!("{who} is resumed."),
            Action::Priority(n) => format!("{who} now runs at nice {n} on every thread."),
            Action::Affinity(c) => {
                format!("{who} may now run only on processors {c}, on every thread.")
            }
            Action::EndTask | Action::Kill => format!("{}: {who} done.", action.label()),
        },
        Outcome::Denied if matches!(action, Action::Priority(_) | Action::Affinity(_)) => {
            format!(
                "{} for {who} needs administrator rights; nothing was changed.",
                action.label()
            )
        }
        Outcome::Exited => format!("{who} had already exited; nothing was sent."),
        Outcome::Replaced => {
            format!(
                "PID {} now belongs to a different process; nothing was sent.",
                target.id.pid
            )
        }
        Outcome::Denied => format!("{who} belongs to another user; nothing was sent."),
        Outcome::NotAuthorized => {
            format!("Administrator authorization was refused or expired; {who} was not touched.")
        }
        Outcome::Cancelled => format!("Authorization cancelled; {who} was not touched."),
        Outcome::Unsupported(e) => format!("{} is not supported here: {e}", action.label()),
    };
    if let (Some((_, port, _)), Some(after)) = (&target.port, port) {
        s += &match after {
            PortAfter::Clear => format!(" Port {port} is clear."),
            PortAfter::StillOccupied => format!(" Port {port} is still held by {who}."),
            PortAfter::OwnershipIncomplete => {
                format!(" Port {port} is still in use by a process you cannot see.")
            }
            PortAfter::NewListener(owners) => {
                let names: Vec<String> = owners
                    .iter()
                    .map(|o| format!("{} (PID {})", o.name, o.id.pid))
                    .collect();
                format!(" Port {port} is now held by {}.", names.join(", "))
            }
        };
    }
    s
}

impl ActionPanel {
    pub fn new() -> Self {
        Self {
            state: State::Idle,
            task: None,
        }
    }

    pub fn request(&mut self, target: Target, action: Action, cx: &mut Context<Self>) {
        if !matches!(self.state, State::Running(..)) {
            self.state = State::Confirm(target, action);
            cx.notify();
        }
    }

    /// Shows why a request could not be made, e.g. an invalid priority.
    pub fn reject(&mut self, text: String, cx: &mut Context<Self>) {
        if !matches!(self.state, State::Running(..)) {
            self.state = State::Done(text, None);
            cx.notify();
        }
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.state, State::Running(..)) {
            self.state = State::Idle;
            cx.notify();
        }
    }

    pub fn confirm(&mut self, cx: &mut Context<Self>) {
        if let State::Confirm(target, action) = self.state.clone() {
            self.run(target, action, false, cx);
        }
    }

    /// Retries a denied request through the privileged helper; polkit decides and prompts.
    pub fn elevate(&mut self, cx: &mut Context<Self>) {
        if let State::Done(_, Some((target, action))) = self.state.clone() {
            self.run(target, action, true, cx);
        }
    }

    fn run(&mut self, target: Target, action: Action, admin: bool, cx: &mut Context<Self>) {
        self.state = State::Running(target.clone(), action);
        cx.notify();
        self.task = Some(cx.spawn(async move |this, cx| {
            let t = target.clone();
            let text = cx
                .background_spawn(async move {
                    let outcome = if admin {
                        crate::admin::request(t.id, action)
                    } else {
                        act(t.id, action, EXIT_WAIT)
                    };
                    let after = t.port.as_ref().and_then(|(protocol, port, _)| {
                        scan(*protocol).ok().map(|s| port_after(&s, *port, t.id))
                    });
                    let retry = (outcome == Outcome::Denied).then(|| (t.clone(), action));
                    (outcome_text(&t, action, &outcome, after.as_ref()), retry)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.state = State::Done(text.0, text.1);
                cx.emit(ActionEvent::Finished);
                cx.notify();
            });
        }));
    }
}

impl Render for ActionPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = h_flex().gap_2().p_2().text_sm();
        match &self.state {
            State::Idle => div(),
            State::Confirm(target, action) => {
                let question = match action {
                    Action::EndTask => format!(
                        "End Task {}? It will be asked to exit (SIGTERM).",
                        target.describe()
                    ),
                    Action::Kill => format!(
                        "Kill {}? It stops immediately without cleanup (SIGKILL).",
                        target.describe()
                    ),
                    Action::Suspend => format!(
                        "Suspend {}? It stops running until resumed (SIGSTOP).",
                        target.describe()
                    ),
                    Action::Resume => format!("Resume {} (SIGCONT)?", target.describe()),
                    Action::Priority(n) => format!(
                        "Set {} to nice {n} on every thread? Lower values run first; raising \
                         priority usually needs administrator rights.",
                        target.describe()
                    ),
                    Action::Affinity(c) => format!(
                        "Limit {} to processors {c} on every thread?",
                        target.describe()
                    ),
                };
                let confirm = Button::new("confirm-action")
                    .small()
                    .label(format!("Confirm {}", action.label()))
                    .on_click(cx.listener(|this, _, _, cx| this.confirm(cx)));
                bar.bg(cx.theme().warning)
                    .text_color(cx.theme().warning_foreground)
                    .child(div().flex_1().child(question))
                    .child(if *action == Action::Kill {
                        confirm.danger()
                    } else {
                        confirm.primary()
                    })
                    .child(
                        Button::new("cancel-action")
                            .small()
                            .outline()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                    )
            }
            State::Running(target, action) => {
                bar.child(format!("{}: {}…", action.label(), target.describe()))
            }
            State::Done(text, retry) => bar
                .child(div().flex_1().child(text.clone()))
                .children(retry.as_ref().map(|_| {
                    Button::new("elevate-action")
                        .small()
                        .outline()
                        .label("Use administrator rights…")
                        .tooltip("The system asks for authorization before anything is sent")
                        .on_click(cx.listener(|this, _, _, cx| this.elevate(cx)))
                }))
                .child(
                    Button::new("dismiss-action")
                        .small()
                        .ghost()
                        .label("Dismiss")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state = State::Idle;
                            cx.notify();
                        })),
                ),
        }
    }
}

#[cfg(test)]
// The listener test is Linux-only; its imports go unused elsewhere.
#[cfg_attr(not(target_os = "linux"), allow(unused_imports))]
mod tests {
    use super::{ActionPanel, State, Target, outcome_text};
    use crate::ui::shell::tests::open_shell;
    use collectors::ports::Protocol;
    use gpui::{AppContext as _, TestAppContext};
    use monitor_core::ProcessId;
    use process_control::{Action, Outcome, PortAfter};
    use std::io::{BufRead, BufReader};

    fn target(port: Option<u16>) -> Target {
        Target {
            id: ProcessId {
                pid: 42,
                start_ticks: 7,
            },
            name: "uvicorn".into(),
            port: port.map(|p| (Protocol::Tcp, p, format!("127.0.0.1:{p}").into())),
        }
    }

    #[test]
    fn outcome_messages_name_every_result() {
        let t = target(Some(8000));
        let ok = Outcome::Signalled { exited: true };
        assert_eq!(
            outcome_text(&t, Action::EndTask, &ok, Some(&PortAfter::Clear)),
            "End Task: uvicorn (PID 42) exited. Port 8000 is clear."
        );
        assert!(
            outcome_text(&t, Action::Kill, &Outcome::Replaced, None).contains("different process")
        );
        assert!(outcome_text(&t, Action::Kill, &Outcome::Denied, None).contains("another user"));
        assert!(
            outcome_text(&t, Action::Priority(-5), &Outcome::Denied, None)
                .contains("needs administrator rights")
        );
        let cpus = process_control::Cpus::parse("0-1").unwrap();
        assert!(
            outcome_text(&t, Action::Affinity(cpus), &Outcome::Applied, None)
                .contains("processors 0-1")
        );
        assert!(outcome_text(&t, Action::Suspend, &Outcome::Applied, None).contains("suspended"));
        assert!(
            outcome_text(
                &t,
                Action::EndTask,
                &ok,
                Some(&PortAfter::OwnershipIncomplete)
            )
            .contains("cannot see")
        );
    }

    /// Cancel never signals; Confirm ends a disposable listener and reports the port clear.
    #[cfg(target_os = "linux")]
    #[gpui::test]
    fn confirm_ends_listener_and_cancel_does_not(cx: &mut TestAppContext) {
        let Ok(mut child) = std::process::Command::new("python3")
            .args(["-c", "import socket,time\ns=socket.socket()\ns.bind(('127.0.0.1',0))\ns.listen()\nprint(s.getsockname()[1],flush=True)\ntime.sleep(60)"])
            .stdout(std::process::Stdio::piped())
            .spawn()
        else {
            eprintln!("skipped: python3 not available");
            return;
        };
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let port: u16 = line.trim().parse().unwrap();
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", child.id())).unwrap();
        let start_ticks = collectors::linux::parse::pid_stat(&stat)
            .unwrap()
            .start_ticks;
        let t = Target {
            id: ProcessId {
                pid: child.id(),
                start_ticks,
            },
            name: "python3".into(),
            port: Some((Protocol::Tcp, port, format!("127.0.0.1:{port}").into())),
        };

        let (mut cx, _) = open_shell(cx);
        let panel = cx.new(|_| ActionPanel::new());
        panel.update(&mut cx, |p, cx| {
            p.request(t.clone(), Action::EndTask, cx);
            p.cancel(cx);
        });
        assert!(
            child.try_wait().unwrap().is_none(),
            "cancel leaves the target running"
        );

        panel.update(&mut cx, |p, cx| {
            p.request(t, Action::EndTask, cx);
            p.confirm(cx);
        });
        for _ in 0..5000 {
            cx.run_until_parked();
            if panel.read_with(&cx, |p, _| matches!(p.state, State::Done(..))) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let _ = child.wait();
        panel.read_with(&cx, |p, _| {
            assert_eq!(
                p.state,
                State::Done(
                    format!(
                        "End Task: python3 (PID {}) exited. Port {port} is clear.",
                        child.id()
                    ),
                    None
                )
            )
        });
    }
}
