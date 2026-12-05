# Performance and verification

## AC-004 · Resource budgets

Measure release builds on a documented Linux reference machine, including local helpers. Record desktop environment, hardware, fixture parameters, cadence, warm-up and sampling window. The figures below are proposed pending the prototype baseline.

| Scenario | Target |
|---|---|
| Overview with 1,000 processes | At most 80 MiB resident memory and average CPU at or below 2% of one logical CPU |
| Replay with 256 logical CPUs and 10,000 processes | At most 150 MiB resident memory and 95th percentile search keystroke to committed results under 50 ms |
| Minimized, recording and alerts off | Pause hidden visual work and expensive collectors. Average CPU at or below 0.5% of one logical CPU. |
| One-hour soak | Memory stabilizes after warm-up. Repeatedly opening and closing pop-outs releases their tasks and observers. |

Start with 500 ms core sampling and graph cadence, 1 s labels and process refresh, 2–5 s hardware readings, and 60 s or slower drive health. Honor collector minima. Keep numeric and graph updates independent. Cap in-memory history, share per-host buffers, coalesce UI backlog, batch disk writes, and skip hidden views. Downsample to visible plot width while preserving peaks. Apply optional exponential smoothing only to rendered series.

## Verification matrix

| Acceptance | Test and evidence | Status |
|---|---|---|
| AC-001 | TEST-001 · Native window smoke on Wayland/X11 where available. Buttons, native state, dragging, resizing, keyboard and pop-out teardown. | Partial: keyboard order and action routing automated; native checklist in [native checks](../docs/native-checks.md) not run. |
| AC-002 | TEST-002 · Theme switch, restart, invalid import and visual contrast checks under all four presets. | Automated: switching, settings round trip, invalid import and contrast minimums pass. Visual check in a real session not run. |
| AC-003 | TEST-003 · TCP and UDP fixtures on IPv4/IPv6 using disposable listeners. Verify validation, multiple owners and partial visibility. | Partial: IPv4, IPv6, wildcard, UDP, closed port, two SO_REUSEPORT owners, query validation and UI/global search automated with disposable listeners. Hidden-owner reporting is unit-level only; a real other-user listener was not run. |
| AC-004 | TEST-004 · Release profiling, deterministic heavy fixture and one-hour soak. Record timings and resource measurements. Unit-test rate math and reset gaps. | Partial: heavy replay memory and search p95 pass. Overview memory over the proposed budget (fixture and live); live Overview CPU within run-to-run noise of the 2% budget (0.75–3.5% across runs; same-conditions A/B 0.75–0.82% vs 1.0–1.1% before trimming; collection thread 1.37% → 0.9%). Hidden-window pausing is implemented and tested with simulated visibility; minimized CPU on a real compositor and the soak are not run. See [measurements](../docs/measurements.md). |
| AC-005 | TEST-005 · Find and terminate a disposable listener, then rebind. Test stale identities, multiple results and a respawning listener. | Automated: rebind after End Task, stale identity refused with target untouched, SIGTERM-ignoring listener needs Kill, exited and other-user targets, respawning listener reported, confirm/cancel through the UI panel. Native click-through not run. |
| AC-006 | TEST-006 · Mock authorization boundary and opt-in native polkit test. Verify denial, cancellation, expiry between confirmation and execution, and unchanged target on rejection. | Partial: mock boundary automated (refusal, cancellation, authorization error, expiry as refusal at execution, stale or missing target reported only after authorization, target gone during prompt, unchanged target on rejection); polkit wire format checked against the real authority without prompting. Native prompt and expiry checks in [native checks](../docs/native-checks.md) not run. |
| AC-007 | TEST-007 · Parallel build fixture with exited workers, phase markers and changed stage timings. Redact token and path fixtures, then import and reproduce totals. | Partial: capture format (round trip, missing values, truncated and newer-schema files) and `record` (exit code and signal passthrough, Git metadata, polling CPU/memory, cgroup scope with `memory.peak`) automated; Runs history lists complete, incomplete and unreadable captures (UI test); two-run compare aligns at command start with deltas that keep missing values visible (unit and UI tests). Repeated-trial spread (same command, commit and dirty state) and cursor contributors (busiest logical processors, top observed processes per sample) automated. Phase markers from `load-scope mark` automated (recorded on the command clock, drawn on compare charts, shown at the cursor); markers parsed from test-runner output not built. Process grouping (recorded workload scope, container cgroup, project root from the working directory, each with evidence; unknown otherwise) automated in the live Processes table; grouping inside replayed captures not built. Redacted export and import automated (TEST-007: token and path fixtures redacted, leak check over every exported file and the summary, import into a clean profile reproduces the comparison and spread). |
| AC-008 | TEST-008 · Cross-platform smoke and capability record. Exercise denied actions, absent sensors, and persistence after restart. | Not run |
| AC-009 | TEST-009 · Container throttled on an idle host, trigger capture limits, and remote disconnect and restart. Verify gaps, deduplication, alert recovery and bounded retention. | Not run |

Use Cargo Nextest for test execution, proptest where useful for parsers and counter math, and tracing for diagnostics. Keep synthetic fixtures runnable without elevation or special hardware. Report environment-dependent tests as skipped or not run when their prerequisites are absent.
