//! Window root: header, sidebar navigation, toolbar, route content and status bar.

use crate::state::navigation::Route;
use crate::ui::header::{Header, window_action_handlers};
use gpui_kit::component::{
    ActiveTheme as _, IconName, Selectable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::*;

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
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            header: cx.new(|_| Header::new("load-scope")),
            focus,
            route: Route::default(),
        }
    }

    fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        if self.route != route {
            self.route = route;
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

    fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .h(px(26.))
            .px_3()
            .flex_shrink_0()
            .justify_between()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .border_t_1()
            .border_color(cx.theme().border)
            .child("Fixture data")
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
                        .child(div().id("content").flex_1().p_4().child(self.route.label())),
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

    pub(crate) fn open_shell(cx: &mut TestAppContext) -> (VisualTestContext, Entity<Shell>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            bind_keys(cx);
        });
        let mut shell = None;
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |window, cx| {
                let view = cx.new(|cx| Shell::new(window, cx));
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
