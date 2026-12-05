# Implementation kickoff prompt

You are implementing the first milestone of an open-source Rust and GPUI desktop system monitor. Read README.md and all linked specifications before editing. Inspect the repository and follow its existing AGENTS.md and contribution rules. If the repository is empty, create a Cargo workspace with apps/desktop and the monitor-core, collectors and process-control crates as their first implementations require them. Use a neutral working title until the product name is decided.

## Implement milestone 01.01

1. Pin GPUI Kit and its compatible Zed GPUI snapshot. Commit Cargo.lock for the app. Document reproducible Linux prerequisites and startup commands.
2. Build an app-owned header with actual Minimize, Maximize/Restore and Close controls, a usable drag region, accessible focus and labels, and app content below it. Check decoration behavior in the active Linux graphical environment.
3. Implement Overview, Processes, Ports and Settings navigation. Bind deterministic fixture data to a live CPU chart and virtualized process table through a bounded worker-to-GPUI path. Make the independent sample, graph and label clocks observable in tests.
4. Add two light and two dark presets, independent preferences, and System mode. Use consistent semantic colors in the header, charts and tables.
5. Add a stress fixture for 256 logical processors and 10,000 processes. Write the relevant acceptance tests before completing the feature. Run formatting, linting, automated tests, and a release build. Capture initial resource measurements where the environment supports a real GUI.

## Continue to milestone 01.02

After verifying the shell, wire live core collectors and synchronized charts. Add real Port Finder for TCP listeners and UDP sockets, then same-user process actions and polkit-backed actions using the typed helper. Apply AC-003, AC-005 and AC-006. Verify the FastAPI-style conflict with a disposable listener and a second bind. Keep hardware integrations, persistent recordings and remote networking in their scheduled milestones.

## Working rules

Keep the UI unprivileged and delegate OS authorization expiry to polkit. Use short entity updates, bounded queues and shared snapshots. Keep native or blocking work off the UI thread. Model unavailable data explicitly. Follow the spec identifiers and update implementation evidence as milestones land.

At handoff, provide the changed files, exact run commands, pass/fail/skip status, and any observed dependency or compositor limits. Report unmeasured budgets as unverified. Do not claim native permission or window behavior from fixture-only tests.
