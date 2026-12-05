use gpui_kit::*;

struct Shell;

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child("load-scope")
    }
}

fn main() {
    application().with_assets(assets::Assets).run(|cx| {
        init(cx);
        let options = WindowOptions {
            app_id: Some("dev.caffcore.LoadScope".into()),
            ..Default::default()
        };
        open_window(options, cx, |_, cx| cx.new(|_| Shell)).expect("open main window");
        cx.activate(true);
    });
}
