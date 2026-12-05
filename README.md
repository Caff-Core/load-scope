# Developer System Monitor

An open-source, Linux-first Rust desktop monitor for developers. Find what owns a port, understand resource spikes, and compare the resource cost of builds across commits.

| Document | Purpose |
|---|---|
| [Product and roadmap](docs/product.md) | Scope, rationale, decisions, and delivery milestones |
| [Architecture and stack](docs/architecture.md) | Workspace, collection, state, and platform adapters |
| [Desktop UX](specs/desktop-ux.md) | Custom header, layouts, navigation, and themes |
| [Ports and admin](specs/ports-and-admin.md) | Port Finder, safe process control, and polkit |
| [Developer workflows](specs/developer-workflows.md) | Comparison, replay, export, and future features |
| [Performance and tests](specs/performance-and-tests.md) | Budgets, acceptance matrix, and verification |
| [Coding agent prompt](CODING_AGENT_PROMPT.md) | Paste-ready implementation kickoff |

This pack is a specification baseline. Product tests are **Not run**.

## Build and run (Linux)

Requires a Wayland or X11 graphical session with a working Vulkan driver. The Rust toolchain (1.100.1) is pinned in `rust-toolchain.toml` and installed by rustup automatically.

Fedora:

```sh
sudo dnf install gcc gcc-c++ clang pkgconf-pkg-config fontconfig-devel wayland-devel \
  libxkbcommon-x11-devel libxcb-devel openssl-devel libzstd-devel vulkan-loader
```

Ubuntu 24.04:

```sh
sudo apt install gcc g++ clang pkg-config libfontconfig-dev libwayland-dev \
  libxkbcommon-x11-dev libx11-xcb-dev libssl-dev libzstd-dev libvulkan1
```

Run, test and build:

```sh
cargo run -p load-scope                 # debug
cargo install cargo-nextest --locked    # once
cargo nextest run --workspace
cargo build --release && ./target/release/load-scope
```

The app reads live data from /proc, /sys and socket diagnostics. `--fixture=default` replays a deterministic fixture instead; `--fixture=stress` selects 256 logical CPUs and 10,000 processes, `--fixture=<cpus>x<processes>` any size, and `--route=cpu` (or `processes`, `ports`, `hardware`, `runs`, `settings`) opens on a route. `scripts/measure.py` records memory and CPU for a run; results are in [docs/measurements.md](docs/measurements.md).

`load-scope record -- cargo test` runs a command and records it for Compare Runs: Git commit and dirty state, exit code, elapsed and CPU time, peak memory, disk bytes and host samples, written to `$XDG_DATA_HOME/load-scope/runs/` as zstd JSON Lines. It exits with the command's code. With a systemd user session the command runs in its own cgroup v2 scope (`systemd-run --user --scope`) so every child is counted; otherwise it polls the process tree and marks the capture as partial coverage. Inside a recorded command, `load-scope mark <phase>` (for example from a build script or test wrapper) adds a phase marker; outside a recording it does nothing. In the Runs route, select two runs to compare them; **Export…** previews a redacted bundle (both runs, their repeated trials and `summary.md`, without command arguments, absolute paths, host names, project directories or commits) and writes it to `$XDG_DATA_HOME/load-scope/exports/`. `load-scope import <folder>` adds such a bundle to another profile.

`load-scope capabilities` prints which sources and actions this session can use (available, partial, denied or unavailable, with what was observed). Records: [Linux reference machine](docs/capabilities-linux.md), [Windows CI runner](docs/capabilities-windows.md), [macOS CI runner](docs/capabilities-macos.md). On Windows and macOS only the baseline (CPU, memory, processes) is implemented; ports, actions, recording, drives, sensors, startup apps and services are Linux-only for now.

Ending processes of other users goes through an optional privileged helper that asks polkit before every action; the desktop itself never runs privileged. To try it, `cargo build --release` and run `pkexec "$PWD/scripts/install-helper.sh"` (`--remove` undoes it). See [native checks](docs/native-checks.md).

UI dependencies are pinned together: `gpui-kit =0.12.0`, which hard-pins its Zed GPUI snapshot `gpui-pre =0.3.15`. Upgrade them as a pair and check `cargo tree -i gpui-pre` resolves a single version.

Contributors and coding agents: see [AGENTS.md](AGENTS.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
