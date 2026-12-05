mod admin;
mod state;
mod ui;

use gpui_kit::component::TitleBar;
use gpui_kit::*;

/// `--fixture=<default|stress|CPUSxPROCS>` replays a scenario instead of monitoring this machine.
fn fixture_from_args() -> Option<monitor_core::fixture::FixtureSpec> {
    let arg = std::env::args().find_map(|a| a.strip_prefix("--fixture=").map(str::to_owned));
    match arg.map(|a| a.parse()) {
        None => None,
        Some(Ok(spec)) => Some(spec),
        Some(Err(e)) => {
            eprintln!("load-scope: {e}");
            std::process::exit(2);
        }
    }
}

/// `--route=<overview|processes|ports|settings>` opens on a route (used for measurements).
fn route_from_args() -> state::navigation::Route {
    use state::navigation::Route;
    let arg = std::env::args().find_map(|a| a.strip_prefix("--route=").map(str::to_lowercase));
    match arg {
        None => Route::default(),
        Some(name) => Route::ALL
            .into_iter()
            .find(|r| r.label().eq_ignore_ascii_case(&name))
            .unwrap_or_else(|| {
                eprintln!("load-scope: unknown route {name:?}");
                std::process::exit(2);
            }),
    }
}

fn main() {
    let fixture = fixture_from_args();
    let route = route_from_args();
    application().with_assets(assets::Assets).run(move |cx| {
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
            cx.new(|cx| {
                let mut shell = ui::shell::Shell::new(fixture, window, cx);
                shell.navigate(route, window, cx);
                shell
            })
        })
        .expect("open main window");
        cx.activate(true);
    });
}
