# Architecture and tech stack

| Path | Responsibility and dependencies |
|---|---|
| apps/desktop/src/ui/ | GPUI Kit Root, Sidebar, custom TitleBar, charts, DataTable, dialogs and themes. Open windows through GPUI. |
| apps/desktop/src/state/ | AppState, per-host domain entities, subscriptions, preferences and navigation. |
| crates/monitor-core/src/ | metrics.rs, identity.rs, capabilities.rs, rates.rs and fixture contracts. No desktop dependency. |
| crates/collectors/src/ | scheduler.rs, linux/, ports/, and later windows/, macos/ and gpu/. Use sysinfo, native filesystem reads, and Netlink as appropriate. |
| crates/process-control/src/ | Typed actions and target revalidation using rustix or nix. Separate privileged helper entry point, zbus and polkit on Linux. |
| crates/persistence/src/ | serde, toml and directories for settings. Add rusqlite and migrations with persistent history. |
| crates/remote/src/, apps/agent/src/ | Later versioned telemetry, OpenSSH transport, optional Tokio agent and TLS. |

Use stable Rust and Cargo. Pin the version of GPUI Kit and its compatible Zed GPUI snapshot together. Kit currently documents the snapshot under the package name gpui-pre. Inspect the resolved dependency graph for duplicate incompatible GPUI versions. [Kit installation](https://gpui-kit.com/docs/installation/)

## Data flow

Collectors run on workers and publish timestamped domain snapshots over bounded channels. A GPUI Entity<T> is a handle to app-owned state. Create it through cx.new and update it through its context. A Render view composes elements with builders such as div().child(...). Use Context<T> and cx.notify() to invalidate the entity whose visible values changed.

Use cx.spawn for the foreground future waiting on snapshots. Sample system APIs, sort large snapshots, call drivers and write databases off the UI thread. Store task and subscription handles with their owner, use weak entity references, and cancel window subscriptions when a window closes. Share per-host collectors and immutable buffers across windows. [Zed context guide](https://github.com/zed-industries/zed/blob/main/crates/gpui/docs/contexts.md)

## Collection strategy

| Domain | Linux first | Later platform adapters |
|---|---|---|
| CPU | sysinfo aggregate and logical processors, sysfs topology for physical groupings | sysinfo plus native topology and processor groups |
| Memory | /proc/meminfo, /proc/pressure/memory, swap | Mach and Dispatch pressure on macOS, available and committed memory on Windows |
| Network and storage throughput | sysinfo interface counters, /proc/diskstats | I/O Kit block statistics on macOS, Windows Performance Data Helper |
| Processes | sysinfo plus /proc for identity and I/O | libproc on macOS and windows crate on Windows. Keep broad I/O distinct from physical disk I/O. |
| Attribution | Linux graphics-driver fdinfo, optional aya tracing when justified | Windows Event Tracing and GPU performance counters where supported. Host totals are the fallback. |
| Startup and services | Desktop autostart entries and systemd via zbus | Windows Registry, Startup folders and Service Control Manager. macOS launchd and observable login items. |
| GPU | nvml-wrapper first, optional AMD SMI and Intel Level Zero Sysman adapters | Windows GPU counters or vendor APIs. Track engines, dedicated and shared memory, temperature and power separately. |
| Storage and sensors | smartctl JSON, NVMe temperature, mdstat/mdadm, ZFS pool status, hwmon and powercap | Capability-gated native and vendor adapters. Sum CPU and GPU watts only for compatible intervals and distinct power domains. |

Store counter totals as integers and calculate rates with monotonic elapsed time. Use bytes, bytes/s, Celsius and watts. Treat warm-up, resets, hotplug and disconnects as gaps. Host CPU is 0–100%. Process CPU uses 100% per logical processor. Use stable host, boot, process start and device identities. Encode unavailable, denied, stale and error distinctly. Keep device aggregation free of double-counted partitions and virtual interfaces.

## Remote and retention

Start with read-only telemetry from a fixed OpenSSH command with normal host-key verification. Later add per-host capabilities, protocol versions, authenticated TLS, sequence tracking, reconnect gaps and bounded replay. Evaluate alerts in an always-on agent or service. Proposed defaults are 24 hours of raw host samples and 30 days of minute rollups. Keep process history opt-in. Keep alert input unsmoothed.
