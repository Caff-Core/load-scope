//! App-owned window header (AC-001).

use gpui_kit::component::{
    ActiveTheme as _, IconName, InteractiveElementExt as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};

actions!(window, [Minimize, ToggleMaximize, CloseWindow]);

pub const HEADER_HEIGHT: Pixels = px(36.);

/// Icon and accessible label for the maximize control, derived from native window state.
pub fn maximize_control(is_maximized: bool) -> (IconName, &'static str) {
    if is_maximized {
        (IconName::WindowRestore, "Restore")
    } else {
        (IconName::WindowMaximize, "Maximize")
    }
}

/// Server-decorated windows already show the window manager's controls; drawing ours would duplicate them.
pub fn draws_controls(decorations: Decorations) -> bool {
    matches!(decorations, Decorations::Client { .. })
}

/// Routes the header actions to real window operations. Register on the window's root view.
pub fn window_action_handlers<E: InteractiveElement>(el: E) -> E {
    el.on_action(|_: &Minimize, window, _| window.minimize_window())
        .on_action(|_: &ToggleMaximize, window, _| window.zoom_window())
        .on_action(|_: &CloseWindow, window, _| window.remove_window())
}

pub struct Header {
    title: SharedString,
    /// Set on a left press in the drag region; the first motion then starts a native move,
    /// so a plain double-click still reaches the maximize toggle.
    should_move: bool,
}

impl Header {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            should_move: false,
        }
    }
}

fn control(id: &'static str, icon: IconName, label: &'static str, action: impl Action) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .icon(icon)
        .accessibility_label(label)
        .tooltip(label)
        .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
}

impl Render for Header {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (max_icon, max_label) = maximize_control(window.is_maximized());

        h_flex()
            .id("header")
            .h(HEADER_HEIGHT)
            .w_full()
            .flex_shrink_0()
            .pr_1()
            .gap_1()
            .bg(cx.theme().title_bar)
            .border_b_1()
            .border_color(cx.theme().title_bar_border)
            .child(
                // Drag region. Interactive controls must stay outside it (AC-001).
                h_flex()
                    .id("header-drag-region")
                    .h_full()
                    .flex_1()
                    .pl_3()
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, _| {
                            this.should_move = !window.default_prevented();
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.should_move = false),
                    )
                    .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, window, _| {
                        let pressed = e.pressed_button == Some(MouseButton::Left);
                        if std::mem::take(&mut this.should_move) && pressed {
                            window.start_window_move();
                        }
                    }))
                    .on_mouse_down(MouseButton::Right, |e, window, _| {
                        window.show_window_menu(e.position)
                    })
                    .on_double_click(|_, window, cx| {
                        window.dispatch_action(ToggleMaximize.boxed_clone(), cx)
                    })
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.title.clone()),
                    ),
            )
            .when(draws_controls(window.window_decorations()), |this| {
                this.child(control(
                    "minimize",
                    IconName::WindowMinimize,
                    "Minimize",
                    Minimize,
                ))
                .child(control("maximize", max_icon, max_label, ToggleMaximize))
                .child(control(
                    "close",
                    IconName::WindowClose,
                    "Close",
                    CloseWindow,
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    // No glob imports here: gpui re-exports a `test` macro that would shadow `#[test]`.
    use super::{CloseWindow, Header, Minimize, ToggleMaximize, draws_controls, maximize_control};
    use gpui::{
        AppContext as _, Context, Decorations, Entity, FocusHandle, InteractiveElement as _,
        IntoElement, KeyDownEvent, KeyUpEvent, Keystroke, ParentElement as _, Render, Styled as _,
        TestAppContext, Tiling, VisualTestContext, Window, div,
    };
    use std::{cell::RefCell, rc::Rc};

    #[test]
    fn maximize_label_follows_native_state() {
        assert_eq!(maximize_control(false).1, "Maximize");
        assert_eq!(maximize_control(true).1, "Restore");
    }

    #[test]
    fn controls_only_under_client_decorations() {
        assert!(!draws_controls(Decorations::Server));
        assert!(draws_controls(Decorations::Client {
            tiling: Tiling::default()
        }));
    }

    /// Records header actions instead of calling the test platform's unimplemented window ops.
    struct Harness {
        header: Entity<Header>,
        focus: FocusHandle,
        log: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Render for Harness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (a, b, c) = (self.log.clone(), self.log.clone(), self.log.clone());
            div()
                .track_focus(&self.focus)
                .size_full()
                .on_action(move |_: &Minimize, _, _| a.borrow_mut().push("minimize"))
                .on_action(move |_: &ToggleMaximize, _, _| b.borrow_mut().push("maximize"))
                .on_action(move |_: &CloseWindow, _, _| c.borrow_mut().push("close"))
                .child(self.header.clone())
        }
    }

    fn open(cx: &mut TestAppContext) -> (VisualTestContext, Rc<RefCell<Vec<&'static str>>>) {
        cx.update(gpui_kit::init);
        let log = Rc::new(RefCell::new(Vec::new()));
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |window, cx| {
                let focus = cx.focus_handle();
                focus.focus(window, cx);
                let harness = cx.new(|cx| Harness {
                    header: cx.new(|_| Header::new("load-scope")),
                    focus,
                    log: log.clone(),
                });
                cx.new(|cx| gpui_kit::component::Root::new(harness, window, cx))
            })
            .unwrap()
        });
        cx.simulate_window_decorations_change(
            window.into(),
            Decorations::Client {
                tiling: Tiling::default(),
            },
        );
        let cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        (cx, log)
    }

    /// Tab to the next control, then activate it with a full key press as a user would.
    fn tab_and_press(cx: &mut VisualTestContext, key: &'static str) {
        cx.simulate_keystrokes("tab");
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
    fn keyboard_reaches_each_control_in_order(cx: &mut TestAppContext) {
        let (mut cx, log) = open(cx);
        tab_and_press(&mut cx, "enter");
        tab_and_press(&mut cx, "space");
        tab_and_press(&mut cx, "enter");
        assert_eq!(*log.borrow(), ["minimize", "maximize", "close"]);
    }
}
