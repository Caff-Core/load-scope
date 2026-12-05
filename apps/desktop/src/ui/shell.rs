//! Window root: header, sidebar navigation, toolbar, route content and status bar.

use crate::state::{host::Host, navigation::Route};
use crate::ui::chart;
use crate::ui::header::{Header, window_action_handlers};
use crate::ui::processes::ProcessesView;
use crate::ui::settings::SettingsView;
use crate::ui::theme;
use std::time::Duration;

const CHART_SPAN_SECS: u64 = 60;
use gpui_kit::component::{
    ActiveTheme as _, IconName, Selectable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::*;
use monitor_core::{Cadence, Reading, fixture::FixtureSpec};

actions!(shell, [GoOverview, GoProcesses, GoPorts, GoSettings]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(Route::Overview.shortcut(), GoOverview, None),
        KeyBinding::new(Route::Processes.shortcut(), GoProcesses, None),
        KeyBinding::new(Route::Ports.shortcut(), GoPorts, None),
        KeyBinding::new(Route::Settings.shortcut(), GoSettings, None),
    ]);
}

fn icon(route: Route) -> IconName {
    match route {
        Route::Overview => IconName::LayoutDashboard,
        Route::Processes => IconName::SquareTerminal,
        Route::Ports => IconName::Network,
        Route::Settings => IconName::Settings,
    }
}

pub struct Shell {
    header: Entity<Header>,
    focus: FocusHandle,
    pub route: Route,
    pub host: Entity<Host>,
    pub processes: Entity<ProcessesView>,
    settings: Entity<SettingsView>,
    _observe_host: Subscription,
    _observe_appearance: Subscription,
}

/// Formats a reading, naming the reason when it is missing.
pub fn fmt_reading<T: Copy>(r: &Reading<T>, f: impl Fn(T) -> String) -> String {
    match r {
        Reading::Value(v) => f(*v),
        Reading::Unavailable => "unavailable".into(),
        Reading::Denied => "denied".into(),
        Reading::Stale => "stale".into(),
        Reading::Error(e) => format!("error: {e}"),
    }
}

pub fn percent(r: &Reading<f32>) -> String {
    fmt_reading(r, |v| format!("{v:.1}%"))
}

pub fn bytes(r: &Reading<u64>) -> String {
    fmt_reading(r, |v| format!("{:.1} GiB", v as f64 / (1u64 << 30) as f64))
}

pub fn rate(r: &Reading<f64>) -> String {
    fmt_reading(r, |v| match v {
        v if v >= 1e9 => format!("{:.2} GB/s", v / 1e9),
        v if v >= 1e6 => format!("{:.1} MB/s", v / 1e6),
        v => format!("{:.0} kB/s", v / 1e3),
    })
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
        let processes = cx.new(|cx| ProcessesView::new(host.clone(), window, cx));
        Self {
            header: cx.new(|_| Header::new("load-scope")),
            focus,
            route: Route::default(),
            _observe_host: cx.observe(&host, |_, _, cx| cx.notify()),
            host,
            processes,
            settings: cx.new(|_| SettingsView),
            _observe_appearance: cx.observe_window_appearance(window, |_, window, cx| {
                theme::apply(theme::is_dark(window.appearance()), cx)
            }),
        }
    }

    pub fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        if self.route != route {
            self.route = route;
            self.processes
                .update(cx, |p, cx| p.set_visible(route == Route::Processes, cx));
            cx.notify();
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
                    .on_click(cx.listener(move |this, _, _, cx| this.navigate(route, cx)))
            }))
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .h(px(40.))
            .px_4()
            .flex_shrink_0()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.route.label()),
            )
    }

    fn content(&self, cx: &mut Context<Self>) -> AnyElement {
        let host = self.host.read(cx);
        match (self.route, &host.model.readout) {
            (Route::Overview, Some(r)) => {
                let model = &host.model;
                let until = model.graph_until.unwrap_or_default();
                let samples = model
                    .cpu_history
                    .iter()
                    .map(|(t, v)| (*t, v.value()))
                    .collect();
                let busiest = match r.busiest {
                    Some((i, v)) => format!("busiest CPU {i} at {v:.1}%"),
                    None => "busiest unavailable".into(),
                };
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_3()
                            .font_family("monospace")
                            .child(div().font_weight(FontWeight::SEMIBOLD).child("CPU"))
                            .child(percent(&r.cpu_total))
                            .child(format!("{} logical processors", r.logical_cpus))
                            .child(busiest)
                            .child(format!("{} processes", r.processes.len())),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .font_family("monospace")
                            .child(div().font_weight(FontWeight::SEMIBOLD).child("Memory"))
                            .child(format!(
                                "{} used of {}",
                                bytes(&r.memory.used),
                                bytes(&r.memory.total)
                            ))
                            .child(format!("cached {}", bytes(&r.memory.cached)))
                            .child(format!(
                                "swap {} of {}",
                                bytes(&r.memory.swap_used),
                                bytes(&r.memory.swap_total)
                            ))
                            .child(format!("pressure {}", percent(&r.memory.pressure))),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .font_family("monospace")
                            .child(div().font_weight(FontWeight::SEMIBOLD).child("Disk"))
                            .child(format!("read {}", rate(&r.disk.read)))
                            .child(format!("write {}", rate(&r.disk.write)))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child("Network"))
                            .child(format!("down {}", rate(&r.network.read)))
                            .child(format!("up {}", rate(&r.network.write))),
                    )
                    .child(
                        div()
                            .h(px(180.))
                            .w_full()
                            .p_1()
                            .border_1()
                            .border_color(cx.theme().border)
                            .rounded(cx.theme().radius)
                            .child(chart::percent_chart(
                                "cpu-chart",
                                format!(
                                    "CPU usage, last {CHART_SPAN_SECS} seconds, now {}",
                                    percent(&r.cpu_total)
                                )
                                .into(),
                                samples,
                                (
                                    until.saturating_sub(Duration::from_secs(CHART_SPAN_SECS)),
                                    until,
                                ),
                                model.cadence.sample * 5 / 2,
                                cx.theme().chart_1,
                                cx.theme().border,
                            )),
                    )
                    .into_any_element()
            }
            (Route::Processes, _) => self.processes.clone().into_any_element(),
            (Route::Settings, _) => self.settings.clone().into_any_element(),
            (Route::Overview, None) => div().child("Waiting for first sample…").into_any_element(),
            (route, _) => div().child(route.label()).into_any_element(),
        }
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
            .child(concat!("v", env!("CARGO_PKG_VERSION")))
    }
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window_action_handlers(div().track_focus(&self.focus))
            .on_action(
                cx.listener(|this, _: &GoOverview, _, cx| this.navigate(Route::Overview, cx)),
            )
            .on_action(
                cx.listener(|this, _: &GoProcesses, _, cx| this.navigate(Route::Processes, cx)),
            )
            .on_action(cx.listener(|this, _: &GoPorts, _, cx| this.navigate(Route::Ports, cx)))
            .on_action(
                cx.listener(|this, _: &GoSettings, _, cx| this.navigate(Route::Settings, cx)),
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
        VisualTestContext,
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

    #[gpui::test]
    fn ctrl_digit_shortcuts_switch_routes(cx: &mut TestAppContext) {
        let (mut cx, shell) = open_shell(cx);
        for route in [
            Route::Ports,
            Route::Settings,
            Route::Processes,
            Route::Overview,
        ] {
            cx.simulate_keystrokes(route.shortcut());
            assert_eq!(shell.read_with(&cx, |s, _| s.route), route);
        }
    }

    #[gpui::test]
    fn sidebar_is_keyboard_operable(cx: &mut TestAppContext) {
        // Test windows default to server decorations, so the header draws no controls
        // and the first tab stops are the sidebar entries.
        let (mut cx, shell) = open_shell(cx);
        cx.simulate_keystrokes("tab tab");
        press(&mut cx, "enter");
        assert_eq!(shell.read_with(&cx, |s, _| s.route), Route::Processes);
    }
}
