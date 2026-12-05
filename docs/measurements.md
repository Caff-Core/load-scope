# Resource measurements (AC-004, TEST-004)

## 2026-12-05 · v0.2.7 · hidden-window pausing and trimmed collection

Changes: the sampler pauses while GPUI reports the window `Hidden` (minimized or suspended by the compositor) and resets rate baselines on resume; `/proc/<pid>/io` is read only while the Processes route is shown; `/proc/<pid>/status` is read once per process identity.

Same machine and method as below, about 550 live processes, Overview route, 40 s window after 10 s warm-up. The old (v0.2.6, `main`) and new binaries were alternated to share conditions:

| Round | v0.2.6 CPU | v0.2.7 CPU | RSS avg (both) |
|---|---|---|---|
| 1 | 4.57% | 0.82% | 104.9–108.8 MiB |
| 2 | 1.02% | 0.75% | 104.4–104.6 MiB |
| 3 | 1.10% | 0.77% | 104.9 MiB |

Separate 60 s runs of v0.2.7 alone measured 3.00%, 3.48% and (first run) 7.50%; the host was busy at the time (gnome-shell at about 58% CPU, a browser at 27%), so absolute totals here depend heavily on compositor load and whether the window is being presented. Whether the window was visible or covered during each run was not recorded. Per-thread over 20 s: `sampler` 0.85–0.90% (v0.2.6: 1.37%), UI thread about 1.0%.

Findings:

- Collection cost fell by about a third. Under equal conditions v0.2.7 is consistently below v0.2.6, but the 2% Overview budget cannot be called met or missed from these runs: the spread between runs is larger than the margin.
- Memory is unchanged (renderer baseline).

Not measured: minimized CPU on a real compositor (GNOME Wayland offers no scripted minimize; pausing is covered by `hidden_window_pauses_sampling` with simulated visibility, and depends on the compositor sending the xdg-shell `suspended` state; see docs/native-checks.md), one-hour soak, X11.

## 2026-12-05 · v0.2.5 · live collectors (milestone 01.02)

Environment and method as below (same machine, release build, default cadence, window visible, no interaction). Live data: about 540–550 processes on the host during the runs. 60 s window after 10 s warm-up.

| Scenario | Route | RSS avg / max | CPU avg | Budget | Result |
|---|---|---|---|---|---|
| Live, ~550 processes | Overview | 103.0 / 103.4 MiB | 2.42% | ≤ 80 MiB, ≤ 2% | **Memory and CPU over budget** |
| Live, ~550 processes | Processes | 104.5 / 104.5 MiB | 3.05% | n/a | Reference |
| Live, ~550 processes | Ports | 103.8 / 103.9 MiB | 3.46% | n/a | Reference |

CPU by thread over a separate 30 s Overview run (utime+stime per `/proc/<pid>/task/*/stat`): total 2.37%, of which the `sampler` thread (live /proc and /sys collection) 1.37% and the UI thread 0.97%; all other threads idle.

Findings:

- Live collection costs about 1.4% of one CPU at the default cadence. Per-process work dominates: every 1 s refresh reads `stat`, `status` and `io` for each process. Reading `status` (only needed for the user) once per process identity, or lowering the process refresh rate while the Processes route is hidden, are the obvious reductions; neither is done yet.
- Memory is dominated by the ~98 MiB renderer and asset baseline, as in the fixture runs; live data adds about 5 MiB.
- The Ports route's extra CPU in this run is within run-to-run noise of the Processes route; the Port Finder only scans on entry, query and Rescan.

Not measured: Overview with 1,000 live processes (this host runs ~550; the 1,000-process fixture result is below), minimized/hidden CPU (the window is not paused when minimized yet, and GNOME Wayland offers no scripted minimize), one-hour soak, X11.

## 2026-12-05 · v0.1.7 · fixture replay (milestone 01.01)

Environment: Fedora 44, Linux 7.3.6, GNOME Shell 50.6 on Wayland, Intel Core i5-13420H (12 logical CPUs), 15 GiB RAM, Mesa 26.2.7 Intel RPL-P (Vulkan 1.4). Release build, default cadence (500 ms sample and graph, 1 s labels and process refresh). Window open and visible at default size, no interaction.

Method: `scripts/measure.py --warmup 10 --window 60 -- ./target/release/load-scope --fixture=<spec> --route=<route>`. RSS sampled from `/proc/<pid>/status` once per second; CPU from utime+stime over the window, as % of one logical CPU.

| Scenario | Fixture | Route | RSS avg / max | CPU avg | Budget | Result |
|---|---|---|---|---|---|---|
| Empty-data baseline | 1 CPU, 0 processes | Settings | 97.9 / 97.9 MiB (30 s window) | 0.67% | n/a | Reference |
| Overview with 1,000 processes | 16 CPUs, 1,000 | Overview | 104.9 / 105.0 MiB | 0.97% | ≤ 80 MiB, ≤ 2% | **Memory over budget**, CPU pass |
| Heavy replay | 256 CPUs, 10,000 | Overview | 101.5 / 101.6 MiB | 1.00% | ≤ 150 MiB | Pass |
| Heavy replay | 256 CPUs, 10,000 | Processes | 106.0 / 106.0 MiB | 2.85% | ≤ 150 MiB | Pass |

Search latency, heavy replay (`cargo nextest run --release -E 'test(stress)' --no-capture`): filter and sort of 10,000 processes over 85 keystroke queries, p95 2.1 ms, max 2.7 ms (budget p95 < 50 ms: pass). This times the background `arrange` step, not the frame that displays the result. Fixture generation for the heavy scenario: worst 1.0 ms of 10 samples.

Findings:

- The empty-data baseline (GPUI, Vulkan driver, fonts and the bundled assets) is already about 98 MiB, so the proposed 80 MiB Overview budget cannot be met by app data reductions alone. The budget needs revisiting against this baseline, or the renderer and asset footprint need investigation.
- Memory was flat after warm-up in every run (max − avg ≤ 0.1 MiB). A one-hour soak has not been run.

Not measured: minimized/hidden CPU (hidden-window pausing was planned for 01.02 and is still open), keystroke-to-frame latency in the real UI, one-hour soak, pop-out teardown (no pop-outs yet), X11.
