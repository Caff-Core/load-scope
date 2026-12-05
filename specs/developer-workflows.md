# Developer workflows

## AC-007 · Compare Runs and redacted replay

- Launch an explicit recording command for a build or test. Record Git commit, dirty state, exit code, elapsed time, CPU time, workload peak memory, and disk bytes where measurable. Use cgroup v2 counters where delegated. Describe peak charged memory and possible file cache inclusion. Mark polling-only workload coverage as partial.
- Align runs at command start, show both timelines and numerical deltas, and present spread for repeated trials. Record phase markers from a CLI or test runner and correlate them with telemetry. Retain short-lived workers in replay where the source observed them.
- Group observed processes by recorded workload, project root, or container and show the evidence for group membership. Treat unresolved membership as unknown.
- Scrub one time cursor across metrics, show the busiest logical processors and top observed contributors, and preserve gaps. Contributor rankings describe observations.
- Export a versioned capture and Markdown summary with a preview. Exclude command arguments and absolute paths by default and alias hosts and projects. Verify all export members are redacted. Import in a clean profile and reproduce the comparison.

## Later features

- Explain resource limits using CPU throttling, memory events and I/O pressure in the workload's control group.
- Explain port conflicts using bind scope, dual-stack behavior, published ports, and verified links to containers or services. Show when a replacement listener appears.
- Trigger bounded pre/post recordings on thresholds or port ownership changes.
- Show the monitor's own CPU, memory, sample lag and costly collectors. Provide a low-overhead benchmarking profile.
- Compare resource budgets in continuous integration. Start report-only, add tolerances and repeated runs before blocking a build.
- Use per-device GPU totals and host disk/network rates as fallbacks when process attribution is missing or too costly.

[Linux control group v2](https://docs.kernel.org/admin-guide/cgroup-v2.html)
