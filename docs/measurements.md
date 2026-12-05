# Resource measurements (AC-004, TEST-004)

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

Not measured: minimized/hidden CPU (hidden-window pausing lands with 01.02), keystroke-to-frame latency in the real UI, one-hour soak, pop-out teardown (no pop-outs yet), X11.
