//! Window root: header, sidebar navigation, toolbar, route content and status bar.

use crate::admin::Shield;
use crate::state::{host::Host, navigation::Route};
use crate::ui::cpu::CpuView;
use crate::ui::hardware::HardwareView;
use crate::ui::header::{Header, window_action_handlers};
use crate::ui::ports::{PortsEvent, PortsView};
use crate::ui::processes::ProcessesView;
use crate::ui::runs::RunsView;
use crate::ui::settings::SettingsView;
use crate::ui::theme;
use crate::ui::{chart, overview};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use std::rc::Rc;
use std::time::Duration;
use std::time::SystemTime;

use gpui_kit::component::{
    ActiveTheme as _, IconName, Selectable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::*;
use monitor_core::{Cadence, fixture::FixtureSpec};

actions!(
    shell,
    [
        GoOverview,
        GoCpu,
        GoProcesses,
        GoPorts,
        GoHardware,
        GoRuns,
        GoSettings
    ]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(Route::Overview.shortcut(), GoOverview, None),
        KeyBinding::new(Route::Cpu.shortcut(), GoCpu, None),
        KeyBinding::new(Route::Processes.shortcut(), GoProcesses, None),
        KeyBinding::new(Route::Ports.shortcut(), GoPorts, None),
        KeyBinding::new(Route::Hardware.shortcut(), GoHardware, None),
        KeyBinding::new(Route::Runs.shortcut(), GoRuns, None),
        KeyBinding::new(Route::Settings.shortcut(), GoSettings, None),
    ]);
}

fn icon(route: Route) -> IconName {
    match route {
        Route::Overview => IconName::LayoutDashboard,
        Route::Cpu => IconName::Cpu,
        Route::Processes => IconName::SquareTerminal,
        Route::Ports => IconName::Network,
        Route::Hardware => IconName::HardDrive,
        Route::Runs => IconName::Play,
        Route::Settings => IconName::Settings,
    }
}

pub struct Shell {
    header: Entity<Header>,
    focus: FocusHandle,
    pub route: Route,
    pub host: Entity<Host>,
    /// Shared chart cursor: the time under the pointer on any Overview chart.
    pub cursor: Option<Duration>,
    pub cpu: Entity<CpuView>,
    pub processes: Entity<ProcessesView>,
    pub ports: Entity<PortsView>,
    pub hardware: Entity<HardwareView>,
    pub runs: Entity<RunsView>,
    search: Entity<InputState>,
    search_error: Option<String>,
    /// polkit's view of administrator authorization; live data only.
    shield: Option<Shield>,
    _shield_poll: Option<Task<()>>,
    settings: Entity<SettingsView>,
    _observe_host: Subscription,
    _observe_appearance: Subscription,
    _observe_visibility: Subscription,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    /// `fixture` replays a deterministic scenario; `None` monitors this machine.
    pub fn new(fixture: Option<FixtureSpec>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let host = cx.new(|cx| match fixture {
            Some(spec) => Host::fixture(spec, Cadence::default(), cx),
            None => Host::live(Cadence::default(), cx),
        });
        host.read(cx)
            .feed()
            .set_process_details(Route::default() == Route::Processes);
        let processes = cx.new(|cx| ProcessesView::new(host.clone(), window, cx));
        let cpu = cx.new(|cx| CpuView::new(host.clone(), false, cx));
        let hardware = cx.new(|_| {
            let live = fixture.is_none();
            // Drives, sensors, startup apps and services are read on Linux only for now.
            HardwareView::new(
                (live && cfg!(target_os = "linux"))
                    .then(collectors::linux::hardware::HardwareReader::default),
                live,
            )
        });
        let window_id = window.window_handle().window_id();
        host.update(cx, |h, _| h.set_window_visible(window_id, Some(true)));
        let ports = cx.new(|cx| PortsView::new(window, cx));
        let runs = cx.new(|_| RunsView::new(persistence::data_dir().map(|d| d.join("runs"))));
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search processes or port:8000"));
        let subscriptions = vec![
            cx.subscribe_in(
                &ports,
                window,
                |this: &mut Self, _, e: &PortsEvent, window, cx| {
                    let PortsEvent::ShowProcess(id) = e;
                    this.navigate(Route::Processes, window, cx);
                    this.processes.update(cx, |p, cx| p.select(*id, cx));
                },
            ),
            cx.subscribe_in(
                &search,
                window,
                |this: &mut Self, _, e: &InputEvent, window, cx| match e {
                    InputEvent::PressEnter { .. } => this.global_search(window, cx),
                    InputEvent::Change => this.search_error = None,
                    _ => {}
                },
            ),
            // A pop-out may outlive this window; stop counting it once it closes.
            cx.on_release({
                let host = host.clone();
                move |_, cx| host.update(cx, |h, _| h.set_window_visible(window_id, None))
            }),
        ];
        Self {
            header: cx.new(|_| Header::new("load-scope")),
            focus,
            route: Route::default(),
            cursor: None,
            _observe_host: cx.observe(&host, |_, _, cx| cx.notify()),
            host,
            cpu,
            processes,
            ports,
            hardware,
            runs,
            search,
            search_error: None,
            shield: None,
            _shield_poll: fixture.is_none().then(|| Self::poll_shield(cx)),
            _subscriptions: subscriptions,
            settings: cx.new(|_| SettingsView),
            _observe_appearance: cx.observe_window_appearance(window, |_, window, cx| {
                theme::apply(theme::is_dark(window.appearance()), cx)
            }),
            // Minimized or suspended by the compositor: stop sampling until shown, unless a
            // pop-out still shows this host (AC-004).
            _observe_visibility: cx.observe_window_visibility(
                window,
                move |this, visibility, _, cx| {
                    this.host.update(cx, |h, _| {
                        h.set_window_visible(window_id, Some(visibility.is_visible()))
                    });
                },
            ),
        }
    }

    pub fn navigate(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        if self.route != route {
            self.route = route;
            self.processes
                .update(cx, |p, cx| p.set_visible(route == Route::Processes, cx));
            self.host
                .read(cx)
                .feed()
                .set_process_details(route == Route::Processes);
            self.hardware
                .update(cx, |h, cx| h.set_visible(route == Route::Hardware, cx));
            cx.notify();
        }
        if route == Route::Runs {
            // Recordings come from another process; reread on every visit.
            self.runs.update(cx, |r, cx| r.refresh(cx));
        }
        if route != Route::Ports {
            // Focus may sit in a field of the route just hidden; keep shortcuts working.
            self.focus.focus(window, cx);
        } else {
            // The Ports route focuses its own field and scans on first visit.
            self.ports.update(cx, |p, cx| {
                p.focus(window, cx);
                if p.result.is_none() {
                    p.refresh(cx);
                }
            });
        }
    }

    /// Global search: `port:8000` opens Port Finder; other text filters processes.
    fn global_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.search.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        if text.starts_with("port:") {
            match collectors::ports::parse_port_query(&text) {
                Ok(port) => {
                    self.navigate(Route::Ports, window, cx);
                    self.ports.update(cx, |p, cx| p.search(port, window, cx));
                }
                Err(e) => {
                    self.search_error = Some(e);
                    cx.notify();
                }
            }
        } else {
            self.navigate(Route::Processes, window, cx);
            self.processes
                .update(cx, |p, cx| p.set_filter(&text, window, cx));
        }
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("sidebar")
            .w(px(180.))
            .h_full()
            .p_2()
            .gap_1()
            .border_r_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar)
            .children(Route::ALL.into_iter().map(|route| {
                Button::new(route.label())
                    .ghost()
                    .w_full()
                    .justify_start()
                    .icon(icon(route))
                    .label(route.label())
                    .tooltip(format!("{} ({})", route.label(), route.shortcut()))
                    .selected(self.route == route)
                    .on_click(cx.listener(move |this, _, w, cx| this.navigate(route, w, cx)))
            }))
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .h(px(44.))
            .px_4()
            .gap_3()
            .flex_shrink_0()
            .justify_between()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.route.label()),
            )
            .child(
                h_flex()
                    .gap_2()
                    .children(
                        self.search_error
                            .clone()
                            .map(|e| div().text_sm().text_color(cx.theme().danger).child(e)),
                    )
                    .child(
                        div()
                            .w(px(280.))
                            .child(Input::new(&self.search).cleanable(true)),
                    ),
            )
    }

    fn content(&self, cx: &mut Context<Self>) -> AnyElement {
        let host = self.host.read(cx);
        match (self.route, &host.model.readout) {
            (Route::Overview, Some(r)) => {
                let shell = cx.entity().downgrade();
                let on_hover: chart::HoverHandler = Rc::new(move |t, _, cx| {
                    let _ = shell.update(cx, |shell, cx| {
                        if shell.cursor != t {
                            shell.cursor = t;
                            cx.notify();
                        }
                    });
                });
                overview::overview(&host.model, r, self.cursor, on_hover, cx).into_any_element()
            }
            (Route::Cpu, _) => self.cpu.clone().into_any_element(),
            (Route::Processes, _) => self.processes.clone().into_any_element(),
            (Route::Settings, _) => self.settings.clone().into_any_element(),
            (Route::Ports, _) => self.ports.clone().into_any_element(),
            (Route::Hardware, _) => self.hardware.clone().into_any_element(),
            (Route::Runs, _) => self.runs.clone().into_any_element(),
            (Route::Overview, None) => div().child("Waiting for first sample…").into_any_element(),
        }
    }

    /// Reads authorization from polkit every few seconds, off the UI thread. No local timer
    /// decides whether rights are held: the shield only mirrors what polkit reports.
    fn poll_shield(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                let state = cx.background_spawn(async { crate::admin::shield() }).await;
                let alive = this.update(cx, |this, cx| {
                    if this.shield.as_ref() != Some(&state) {
                        this.shield = Some(state);
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(5)).await;
            }
        })
    }

    fn shield_text(&self) -> Option<String> {
        Some(match self.shield.as_ref()? {
            Shield::Locked => "Admin: locked".into(),
            Shield::Authorized { expires: None } => "Admin: authorized".into(),
            Shield::Authorized { expires: Some(at) } => {
                let left = at.duration_since(SystemTime::now()).unwrap_or_default();
                format!(
                    "Admin: authorized · expires in ~{} min",
                    left.as_secs().div_ceil(60)
                )
            }
            Shield::Unavailable(_) => "Admin: unavailable".into(),
        })
    }

    fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let host = self.host.read(cx);
        let status = format!(
            "{} · {} samples · {} dropped",
            host.source,
            host.model.samples,
            host.dropped()
        );
        h_flex()
            .h(px(26.))
            .px_3()
            .flex_shrink_0()
            .justify_between()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .border_t_1()
            .border_color(cx.theme().border)
            .child(status)
            .child(
                h_flex()
                    .gap_3()
                    .children(self.shield_text().map(|t| {
                        let reason = match &self.shield {
                            Some(Shield::Unavailable(e)) => e.clone(),
                            _ => "Administrator authorization as reported by polkit".into(),
                        };
                        div().id("shield").child(t).tooltip(move |w, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(reason.clone()).build(w, cx)
                        })
                    }))
                    .child(concat!("v", env!("CARGO_PKG_VERSION"))),
            )
    }
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window_action_handlers(div().track_focus(&self.focus))
            .on_action(
                cx.listener(|this, _: &GoOverview, w, cx| this.navigate(Route::Overview, w, cx)),
            )
            .on_action(cx.listener(|this, _: &GoCpu, w, cx| this.navigate(Route::Cpu, w, cx)))
            .on_action(
                cx.listener(|this, _: &GoProcesses, w, cx| this.navigate(Route::Processes, w, cx)),
            )
            .on_action(cx.listener(|this, _: &GoPorts, w, cx| this.navigate(Route::Ports, w, cx)))
            .on_action(
                cx.listener(|this, _: &GoHardware, w, cx| this.navigate(Route::Hardware, w, cx)),
            )
            .on_action(cx.listener(|this, _: &GoRuns, w, cx| this.navigate(Route::Runs, w, cx)))
            .on_action(
                cx.listener(|this, _: &GoSettings, w, cx| this.navigate(Route::Settings, w, cx)),
            )
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.header.clone())
            .child(
                h_flex().flex_1().min_h_0().child(self.sidebar(cx)).child(
                    v_flex()
                        .flex_1()
                        .h_full()
                        .min_w_0()
                        .child(self.toolbar(cx))
                        .child(div().id("content").flex_1().p_4().child(self.content(cx))),
                ),
            )
            .child(self.status_bar(cx))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    // No glob imports: gpui re-exports a `test` macro that would shadow `#[test]`.
    use super::{Shell, bind_keys};
    use crate::state::navigation::Route;
    use gpui::{
        AppContext as _, Entity, KeyDownEvent, KeyUpEvent, Keystroke, TestAppContext,
        VisualTestContext, WindowVisibility,
    };
    use monitor_core::fixture::FixtureSpec;

    pub(crate) fn open_shell(cx: &mut TestAppContext) -> (VisualTestContext, Entity<Shell>) {
        // The shell runs a real sampler thread, whose wake-ups the deterministic scheduler must tolerate.
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            bind_keys(cx);
            cx.set_global(crate::ui::theme::Appearance::in_memory());
        });
        let mut shell = None;
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |window, cx| {
                let view = cx.new(|cx| Shell::new(Some(FixtureSpec::DEFAULT), window, cx));
                shell = Some(view.clone());
                cx.new(|cx| gpui_kit::component::Root::new(view, window, cx))
            })
            .unwrap()
        });
        let cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        (cx, shell.unwrap())
    }

    /// A full key press (down + up), which kit buttons need for activation.
    pub(crate) fn press(cx: &mut VisualTestContext, key: &'static str) {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let keystroke = Keystroke::parse(key).unwrap();
        cx.simulate_event(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(KeyUpEvent { keystroke });
    }

    /// Samples arriving at the host, waiting up to `ms` for at least `want` more.
    fn samples_after(cx: &mut VisualTestContext, shell: &Entity<Shell>, ms: u64, want: u64) -> u64 {
        let host = shell.read_with(cx, |s, _| s.host.clone());
        let start = host.read_with(cx, |h, _| h.model.samples);
        for _ in 0..ms {
            cx.run_until_parked();
            if host.read_with(cx, |h, _| h.model.samples) >= start.saturating_add(want) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        host.read_with(cx, |h, _| h.model.samples) - start
    }

    /// AC-004: a hidden (minimized or suspended) window stops sampling; showing it resumes.
    #[gpui::test]
    fn hidden_window_pauses_sampling(cx: &mut TestAppContext) {
        let (mut cx, shell) = open_shell(cx);
        assert!(samples_after(&mut cx, &shell, 3000, 1) >= 1);
        cx.simulate_visibility_change(WindowVisibility::Hidden);
        samples_after(&mut cx, &shell, 50, u64::MAX); // drain anything already queued
        assert_eq!(samples_after(&mut cx, &shell, 1200, u64::MAX), 0);
        cx.simulate_visibility_change(WindowVisibility::Visible);
        assert!(samples_after(&mut cx, &shell, 3000, 1) >= 1);
    }

    #[gpui::test]
    fn ctrl_digit_shortcuts_switch_routes(cx: &mut TestAppContext) {
        let (mut cx, shell) = open_shell(cx);
        for route in [
            Route::Hardware,
            Route::Cpu,
            Route::Ports,
            Route::Settings,
            Route::Runs,
            Route::Processes,
            Route::Overview,
        ] {
            cx.simulate_keystrokes(route.shortcut());
            assert_eq!(shell.read_with(&cx, |s, _| s.route), route);
        }
    }

    #[gpui::test]
    fn global_port_search_opens_port_finder(cx: &mut TestAppContext) {
        let (mut cx, shell) = open_shell(cx);
        let search = shell.read_with(&cx, |s, _| s.search.clone());
        cx.update(|window, cx| search.update(cx, |s, cx| s.focus(window, cx)));
        cx.simulate_input("port:8123");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(shell.read_with(&cx, |s, _| s.route), Route::Ports);
        let ports = shell.read_with(&cx, |s, _| s.ports.clone());
        assert_eq!(ports.read_with(&cx, |p, _| p.port), Some(8123));
    }

    #[gpui::test]
    fn sidebar_is_keyboard_operable(cx: &mut TestAppContext) {
        // Test windows default to server decorations, so the header draws no controls
        // and the first tab stops are the sidebar entries.
        let (mut cx, shell) = open_shell(cx);
        cx.simulate_keystrokes("tab tab");
        press(&mut cx, "enter");
        assert_eq!(shell.read_with(&cx, |s, _| s.route), Route::ALL[1]);
    }
}
