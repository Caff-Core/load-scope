mod state;
mod ui;

use gpui_kit::component::TitleBar;
use gpui_kit::*;

fn main() {
    application().with_assets(assets::Assets).run(|cx| {
        init(cx);
        ui::shell::bind_keys(cx);
        cx.set_global(ui::theme::Appearance::load());
        ui::theme::apply(ui::theme::is_dark(cx.window_appearance()), cx);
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
            cx.new(|cx| ui::shell::Shell::new(window, cx))
        })
        .expect("open main window");
        cx.activate(true);
    });
}
