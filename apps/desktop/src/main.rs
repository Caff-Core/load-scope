mod admin;
mod capabilities;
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

/// `--route=<overview|cpu|processes|ports|runs|settings>` opens on a route (used for measurements).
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

#[cfg(not(target_os = "linux"))]
fn record(_: &[String]) -> ! {
    eprintln!("load-scope: recording is available only on Linux for now");
    std::process::exit(2);
}

#[cfg(not(target_os = "linux"))]
fn mark(_: &[String]) -> ! {
    eprintln!("load-scope: recording is available only on Linux for now; phase not marked");
    std::process::exit(0);
}

/// `load-scope record [--] <command> [args…]`: headless; exits with the command's code (AC-007).
#[cfg(target_os = "linux")]
fn record(args: &[String]) -> ! {
    let command = match args.first().map(String::as_str) {
        Some("--") => &args[1..],
        _ => args,
    };
    if command.is_empty() {
        eprintln!("usage: load-scope record [--] <command> [args…]");
        std::process::exit(2);
    }
    let Some(out_dir) = persistence::data_dir().map(|d| d.join("runs")) else {
        eprintln!("load-scope: no data directory (set XDG_DATA_HOME or HOME)");
        std::process::exit(2);
    };
    let opts = capture::record::Options {
        command: command.to_vec(),
        cwd: std::env::current_dir().unwrap_or_else(|_| ".".into()),
        out_dir,
        sample: monitor_core::Cadence::default().sample,
        cgroup: true,
    };
    match capture::record::record(&opts) {
        Ok(r) => {
            let coverage = match r.coverage {
                capture::Coverage::Cgroup => "cgroup",
                capture::Coverage::Polling => "polling, partial",
            };
            eprintln!("load-scope: recorded {} ({coverage})", r.path.display());
            std::process::exit(r.exit.code());
        }
        Err(e) => {
            eprintln!("load-scope: cannot record {:?}: {e}", command[0]);
            std::process::exit(127);
        }
    }
}

/// `load-scope mark <phase>`: marks a phase inside `load-scope record`; a no-op elsewhere.
#[cfg(target_os = "linux")]
fn mark(args: &[String]) -> ! {
    let name = args.join(" ");
    if name.trim().is_empty() {
        eprintln!("usage: load-scope mark <phase name>");
        std::process::exit(2);
    }
    match capture::record::mark(&name) {
        Ok(true) => std::process::exit(0),
        Ok(false) => {
            eprintln!("load-scope: not inside load-scope record; phase {name:?} not marked");
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("load-scope: cannot mark phase {name:?}: {e}");
            std::process::exit(1);
        }
    }
}

/// `load-scope import <export folder>`: adds exported runs to this profile's Runs.
fn import(args: &[String]) -> ! {
    let [from] = args else {
        eprintln!("usage: load-scope import <export folder>");
        std::process::exit(2);
    };
    let Some(runs) = persistence::data_dir().map(|d| d.join("runs")) else {
        eprintln!("load-scope: no data directory (set XDG_DATA_HOME or HOME)");
        std::process::exit(2);
    };
    match capture::export::import(std::path::Path::new(from), &runs) {
        Ok(n) => {
            eprintln!("load-scope: imported {n} run(s) into {}", runs.display());
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("load-scope: cannot import {from:?}: {e}");
            std::process::exit(1);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("record") => record(&args[1..]),
        Some("mark") => mark(&args[1..]),
        Some("import") => import(&args[1..]),
        Some("capabilities") => {
            print!("{}", capabilities::markdown(&capabilities::probe()));
            std::process::exit(0);
        }
        _ => {}
    }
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
