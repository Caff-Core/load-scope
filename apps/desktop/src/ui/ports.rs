//! Ports route (AC-003): find which process owns a TCP listener or UDP socket.

use crate::ui::actions::{ActionEvent, ActionPanel, Target};
use collectors::{
    linux::{ProcessDetails, process_details},
    ports::{PortScan, PortStatus, Protocol, Socket, parse_port_query, scan},
};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _,
    button::Button,
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::*;
use monitor_core::{ProcessId, Reading};
use process_control::Action;
use std::collections::HashMap;

pub enum PortsEvent {
    ShowProcess(ProcessId),
}

pub struct PortsView {
    pub input: Entity<InputState>,
    pub protocol: Protocol,
    pub port: Option<u16>,
    error: Option<String>,
    pub result: Option<Result<PortScan, String>>,
    /// Working directories of owners on the queried port, resolved after the scan.
    details: HashMap<ProcessId, Option<ProcessDetails>>,
    scanning: Option<Task<()>>,
    pub actions: Entity<ActionPanel>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<PortsEvent> for PortsView {}

impl PortsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Port, e.g. 8000"));
        let subscription = cx.subscribe(&input, |this: &mut Self, input, e: &InputEvent, cx| {
            if let InputEvent::Change | InputEvent::PressEnter { .. } = e {
                let text = input.read(cx).value().to_string();
                this.set_query(&text, cx);
            }
        });
        let actions = cx.new(|_| ActionPanel::new());
        let rescan = cx.subscribe(&actions, |this: &mut Self, _, _: &ActionEvent, cx| {
            this.refresh(cx)
        });
        Self {
            actions,
            input,
            protocol: Protocol::Tcp,
            port: None,
            error: None,
            result: None,
            details: HashMap::new(),
            scanning: None,
            _subscriptions: [subscription, rescan],
        }
    }

    fn set_query(&mut self, text: &str, cx: &mut Context<Self>) {
        let (port, error) = if text.trim().is_empty() {
            (None, None)
        } else {
            match parse_port_query(text) {
                Ok(p) => (Some(p), None),
                Err(e) => (None, Some(e)),
            }
        };
        self.error = error;
        if port != self.port || self.result.is_none() {
            self.port = port;
            self.refresh(cx);
        }
        cx.notify();
    }

    /// Opens with a query from global search and focuses the field.
    pub fn search(&mut self, port: u16, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.set_value(port.to_string(), window, cx);
            input.focus(window, cx);
        });
        self.set_query(&port.to_string(), cx);
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn set_protocol(&mut self, protocol: Protocol, cx: &mut Context<Self>) {
        if self.protocol != protocol {
            self.protocol = protocol;
            self.refresh(cx);
        }
    }

    /// Rescans off the UI thread; owner details are resolved only for the queried port.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let (protocol, port) = (self.protocol, self.port);
        self.scanning = Some(cx.spawn(async move |this, cx| {
            let (result, details) = cx
                .background_spawn(async move {
                    let result = scan(protocol).map_err(|e| format!("socket scan failed: {e}"));
                    let details: HashMap<_, _> = match (&result, port) {
                        (Ok(s), Some(p)) => s
                            .on_port(p)
                            .flat_map(|s| s.owners.iter().map(|o| o.id))
                            .map(|id| (id, process_details(id)))
                            .collect(),
                        _ => HashMap::new(),
                    };
                    (result, details)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.result = Some(result);
                this.details = details;
                cx.notify();
            });
        }));
    }

    fn summary(&self) -> Option<String> {
        let scan = self.result.as_ref()?.as_ref().ok()?;
        let port = self.port?;
        let p = scan.protocol.label();
        Some(match scan.status(port) {
            PortStatus::NoListener => format!(
                "No {p} {} on port {port} in this network namespace.",
                if scan.protocol == Protocol::Tcp {
                    "listener"
                } else {
                    "socket"
                }
            ),
            PortStatus::Owned => {
                let n = scan.on_port(port).count();
                format!(
                    "{p} port {port}: {n} socket{} found.",
                    if n == 1 { "" } else { "s" }
                )
            }
            PortStatus::OwnerHidden => {
                let users: Vec<String> = scan
                    .on_port(port)
                    .filter(|s| s.owners.is_empty())
                    .map(|s| s.user.to_string())
                    .collect();
                format!(
                    "{p} port {port} is in use, but its owner is not visible to you (socket user {}). Ownership is incomplete.",
                    users.join(", ")
                )
            }
        })
    }

    fn row(&self, i: usize, s: &Socket, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let cell = |w: f32, text: String| div().w(px(w)).flex_shrink_0().child(text);
        let owners: Vec<AnyElement> = if s.owners.is_empty() {
            vec![
                div()
                    .text_color(theme.muted_foreground)
                    .child("owner not visible")
                    .into_any_element(),
            ]
        } else {
            s.owners
                .iter()
                .map(|o| {
                    let id = o.id;
                    let cwd = match self.details.get(&id) {
                        Some(Some(ProcessDetails {
                            cwd: Reading::Value(c),
                            ..
                        })) => format!(" · {c}"),
                        Some(Some(ProcessDetails {
                            cwd: Reading::Denied,
                            ..
                        })) => " · cwd denied".into(),
                        Some(None) => " · exited".into(),
                        _ => String::new(),
                    };
                    let key = (i << 32) | o.id.pid as usize;
                    let target = Target {
                        id,
                        name: o.name.to_string().into(),
                        port: Some((s.protocol, s.local.port(), s.local.to_string().into())),
                    };
                    let act = |label: &'static str, action: Action| {
                        let (target, actions) = (target.clone(), self.actions.clone());
                        Button::new((label, key))
                            .xsmall()
                            .outline()
                            .label(action.label())
                            .on_click(move |_, _, cx| {
                                actions.update(cx, |a, cx| a.request(target.clone(), action, cx))
                            })
                    };
                    h_flex()
                        .gap_2()
                        .child(format!("{} ({}){cwd}", o.name, o.id.pid))
                        .child(act("end", Action::EndTask))
                        .child(act("kill", Action::Kill))
                        .child(
                            Button::new(("show", key))
                                .xsmall()
                                .label("Show in Processes")
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(PortsEvent::ShowProcess(id))
                                })),
                        )
                        .into_any_element()
                })
                .collect()
        };
        h_flex()
            .gap_3()
            .py_1()
            .border_b_1()
            .border_color(theme.border)
            .font_family("monospace")
            .text_sm()
            .child(cell(48., s.protocol.label().into()))
            .child(cell(
                260.,
                if s.wildcard() {
                    format!("{} (all addresses)", s.local.ip())
                } else {
                    s.local.ip().to_string()
                },
            ))
            .child(cell(64., s.local.port().to_string()))
            .child(cell(90., s.user.to_string()))
            .child(v_flex().gap_1().children(owners))
    }
}

impl Render for PortsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let protocols = [Protocol::Tcp, Protocol::Udp].map(|p| {
            Button::new(p.label())
                .outline()
                .label(if p == Protocol::Tcp {
                    "TCP listeners"
                } else {
                    "UDP sockets"
                })
                .selected(self.protocol == p)
                .on_click(cx.listener(move |this, _, _, cx| this.set_protocol(p, cx)))
        });
        let header = h_flex()
            .gap_2()
            .child(
                div()
                    .w(px(220.))
                    .child(Input::new(&self.input).cleanable(true)),
            )
            .children(protocols)
            .child(
                Button::new("rescan")
                    .outline()
                    .label("Rescan")
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            );
        let mut body = v_flex().gap_1();
        if let Some(e) = &self.error {
            body = body.child(div().text_color(theme.danger).child(e.clone()));
        }
        match &self.result {
            None => body = body.child("Scanning…"),
            Some(Err(e)) => body = body.child(div().text_color(theme.danger).child(e.clone())),
            Some(Ok(scan)) => {
                let scope = match &scan.namespace {
                    Reading::Value(ns) => format!("Scope: this network namespace ({ns})"),
                    _ => "Scope: this network namespace".into(),
                };
                let hidden = if scan.hidden_processes > 0 {
                    format!(
                        " · {} processes owned by other users cannot be inspected",
                        scan.hidden_processes
                    )
                } else {
                    String::new()
                };
                body = body
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("{scope}{hidden}")),
                    )
                    .children(
                        self.summary()
                            .map(|s| div().font_weight(FontWeight::SEMIBOLD).child(s)),
                    );
                let rows: Vec<(usize, Socket)> = match self.port {
                    Some(p) => scan.on_port(p).cloned().enumerate().collect(),
                    None => scan.sockets.iter().cloned().enumerate().collect(),
                };
                let rows: Vec<Div> = rows.iter().map(|(i, s)| self.row(*i, s, cx)).collect();
                body = body.children(rows);
            }
        }
        v_flex()
            .size_full()
            .gap_3()
            .child(header)
            .child(self.actions.clone())
            .child(
                div()
                    .id("ports-results")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
    }
}

#[cfg(test)]
// The listener test is Linux-only; its helpers go unused elsewhere.
#[cfg_attr(not(target_os = "linux"), allow(unused_imports, dead_code))]
mod tests {
    use super::PortsView;
    use crate::ui::shell::tests::open_shell;
    use collectors::ports::{PortStatus, Protocol};
    use gpui::{AppContext as _, TestAppContext, VisualTestContext};

    fn settle(cx: &mut VisualTestContext, done: impl Fn(&mut VisualTestContext) -> bool) {
        for _ in 0..5000 {
            cx.run_until_parked();
            if done(cx) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("condition not reached");
    }

    #[cfg(target_os = "linux")]
    #[gpui::test]
    fn search_finds_a_disposable_listener(cx: &mut TestAppContext) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (mut cx, _) = open_shell(cx);
        let view = cx.update(|window, cx| cx.new(|cx| PortsView::new(window, cx)));
        cx.update(|window, cx| view.update(cx, |v, cx| v.search(port, window, cx)));
        settle(&mut cx, |cx| {
            view.read_with(cx, |v, _| v.result.is_some() && v.port == Some(port))
        });
        view.read_with(&cx, |v, _| {
            let scan = v.result.as_ref().unwrap().as_ref().unwrap();
            assert_eq!(scan.protocol, Protocol::Tcp);
            assert_eq!(scan.status(port), PortStatus::Owned);
            assert!(v.summary().unwrap().contains("1 socket found"));
        });
        drop(listener);
        view.update(&mut cx, |v, cx| {
            v.result = None;
            v.refresh(cx)
        });
        settle(&mut cx, |cx| view.read_with(cx, |v, _| v.result.is_some()));
        view.read_with(&cx, |v, _| {
            assert!(v.summary().unwrap().starts_with("No TCP listener"))
        });
    }

    #[gpui::test]
    fn invalid_queries_are_explained(cx: &mut TestAppContext) {
        let (mut cx, _) = open_shell(cx);
        let view = cx.update(|window, cx| cx.new(|cx| PortsView::new(window, cx)));
        view.update(&mut cx, |v, cx| v.set_query("70000", cx));
        view.read_with(&cx, |v, _| {
            assert_eq!(v.port, None);
            assert!(v.error.as_deref().unwrap().contains("outside 1–65535"));
        });
    }
}
