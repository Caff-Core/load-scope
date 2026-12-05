# Product and roadmap

## Product brief

The primary user is a developer diagnosing a local machine, build, test run, or development server. The core journey moves from a symptom to a specific resource or workload, then to a verified action or shareable evidence.

### Requirements

| ID | Requirement |
|---|---|
| REQ-001 | Ship a native, open-source Rust desktop app with a custom window header, keyboard navigation, and configurable light and dark themes. |
| REQ-002 | Monitor CPU, including high logical-processor counts, memory/cache/swap/pressure, disk read/write, and network upload/download. |
| REQ-003 | Find and manage processes, search ports, and authorize privileged actions through system policy. |
| REQ-004 | Keep memory use, CPU overhead, and interaction latency within measured budgets. |
| REQ-005 | Record and compare developer workloads and share redacted, replayable evidence. |
| REQ-006 | Add platform-aware hardware, startup, service, and remote monitoring. |

### Research behind the product

- Sparse per-core load can disappear in aggregate graphs. CPU and GPU charts are easier to compare on a common time axis. [btop per-core request](https://github.com/aristocratos/btop/issues/271) · [btop chart alignment request](https://github.com/aristocratos/btop/issues/1836)
- Developers want process working directories and parent navigation, and history that exists when the UI opens. [btop working directory request](https://github.com/aristocratos/btop/issues/1883) · [btop history request](https://github.com/aristocratos/btop/issues/1397)
- Hyperfine documents the distinction between individual process peaks and simultaneous workload memory. Existing tools cover aspects of grouping, tracing, and history. The proposed differentiator is Git-aware workload comparison with synchronized replay and a redacted issue attachment. [Hyperfine](https://github.com/sharkdp/hyperfine) · [Atop](https://github.com/Atoptool/atop) · [Perfetto](https://github.com/google/perfetto)

## Delivery

| Phase | Milestone and tasks | Integrated exit evidence |
|---|---|---|
| 01 · MVP | 01.01 Native shell and fixture replay. Pin dependencies, render the custom header, add four theme presets, and connect a fixture worker to a chart and virtualized table. | Launch a release build, exercise the window controls and theme switching, and replay high-core data. AC-001, AC-002, AC-004. |
| 01 · MVP | 01.02 Live local monitoring and Port Finder. Add baseline collectors, synchronized plots, sortable process table, port lookup, termination, and polkit. | Find and stop a disposable listener, verify the port can be rebound, demonstrate authorization expiry, and record release performance. AC-003 through AC-006. |
| 02 · Developer release | 02.01 Compare Runs, project view, phase markers, local history and redacted replay export. | Compare two fixture runs, export the result, and reproduce it in a clean profile. AC-007. |
| 02 · Developer release | 02.02 Desktop management and hardware. Add CPU pop-outs, tree mode, startup and services tabs, suspend/resume, priority and affinity, NVIDIA metrics, storage and sensor basics. Add Windows and macOS baseline adapters as validated. | Test a normal-user session on each declared platform and publish the observed capability matrix. AC-008. |
| 03 · Advanced | 03.01 Add trigger capture, resource-limit explanations, container-aware port diagnosis, optional continuous integration budgets, AMD and Intel adapters, advanced attribution, and multi-host remote monitoring. | Exercise tracing overhead, capture recovery, remote reconnect, alert delivery and retention. AC-009. |

Desktop engineering owns shell, themes and interaction. Platform engineering owns collectors, port lookup and privilege integration. Verification owns fixture and native test evidence. These roles can be held by the same contributor.

## Decisions

- Confirmed · Open source, spec-driven implementation, tests, Rust and GPUI, configurable themes, custom window controls, port lookup with termination, and OS-managed admin expiry.
- Proposed defaults · Linux first, local-first monitoring, two light and two dark presets, read-only remote monitoring, and the performance budgets in the test spec.
- Open · Project name and open-source license before public release. Confirm supported distributions and reference hardware during the shell milestone. Decide always-on agent and trust provisioning before Phase 03.
- Maintain contribution instructions, fixture schema and platform capability records as the repository grows. Add remote protocol and deployment documentation when that milestone starts.
