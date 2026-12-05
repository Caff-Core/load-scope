mod ui;

use gpui_kit::component::TitleBar;
use gpui_kit::*;
use ui::header::{Header, window_action_handlers};

struct Shell {
    header: Entity<Header>,
    focus: FocusHandle,
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        window_action_handlers(div().track_focus(&self.focus))
            .size_full()
            .flex()
            .flex_col()
            .child(self.header.clone())
            .child(div().flex_1().p_4().child("load-scope"))
    }
}

fn main() {
    application().with_assets(assets::Assets).run(|cx| {
        init(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let options = WindowOptions {
            app_id: Some("dev.caffcore.LoadScope".into()),
            window_decorations: Some(WindowDecorations::Client),
            ..TitleBar::window_options()
        };
        open_window(options, cx, |window, cx| {
            cx.new(|cx| {
                let focus = cx.focus_handle();
                focus.focus(window, cx);
                Shell {
                    header: cx.new(|_| Header::new("load-scope")),
                    focus,
                }
            })
        })
        .expect("open main window");
        cx.activate(true);
    });
}
