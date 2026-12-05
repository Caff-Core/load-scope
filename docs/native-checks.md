# Native window checks (TEST-001)

Fixture tests cover keyboard order, activation and action routing of the header controls. Native window behavior needs a real session; record results here per compositor.

Run `cargo run -p load-scope` (Wayland) and `WAYLAND_DISPLAY= cargo run -p load-scope` (X11 via XWayland).

| Check | GNOME Wayland | X11 / XWayland |
|---|---|---|
| Single app-drawn header, no duplicate system title bar | Not run | Not run |
| Minimize minimizes | Not run | Not run |
| Maximize toggles; icon and tooltip switch to Restore while maximized | Not run | Not run |
| Close closes the window and quits when it was the last | Not run | Not run |
| Drag from title area moves the window; buttons never start a drag | Not run | Not run |
| Double-click title area maximizes/restores | Not run | Not run |
| Right-click title area opens the window menu | Not run | Not run |
| Edge resizing works on all sides | Not run | Not run |
| Tab reaches Minimize, Maximize, Close with a visible focus ring; Enter/Space activate | Not run | Not run |
| OS shortcuts (Super+Up/Down, Alt+F4) still work | Not run | Not run |
| Minimized for 60 s: average CPU at or below 0.5% (`top -p <pid>`); restoring resumes charts with a visible gap | Not run | Not run |
| CPU route (Ctrl+2) → Pop out opens a second window with its own header and controls; per-processor charts keep moving in both | Not run | Not run |
| Minimize the main window while the pop-out is visible: pop-out charts keep moving; minimize both: CPU drops as above | Not run | Not run |
| Open and close the pop-out 20 times: memory returns near its starting value (`ps -o rss -p <pid>`) | Not run | Not run |
| Hardware → GPU on a machine with an NVIDIA driver: utilization, memory, temperature and power match `nvidia-smi` within its sampling period; without the driver the tab names the reason | Not run | Not run |
| Windows and macOS desktop session: app opens with a custom title bar; Overview CPU and memory and the Processes table match Task Manager / Activity Monitor; Ports, actions and Hardware (except GPU) say they are not available on this platform | Not run | Not run |
| Hardware → Startup Apps matches GNOME Settings / Tweaks startup list; Services matches `systemctl list-units --type=service` and `systemctl --user list-units --type=service` | Not run | Not run |
| Hardware (Ctrl+5): Drives lists real drives with read/write rates after 2 s and temperature where the drive reports it; Sensors shows `sensors` (lm_sensors) values within rounding | Not run | Not run |

Known behavior: controls are only drawn under client-side decorations. When the window manager forces server-side decorations (X11 without compositor, some Wayland compositors), its own title bar provides them.

# Shield authorization (TEST-006, native, opt-in)

The authorization boundary is tested automatically with a mock authorizer (`process-control` `admin` tests: refusal, cancellation, authorization error, stale or missing target reported only after authorization, target gone during the prompt). The polkit wire format is checked against the real authority with `LOAD_SCOPE_NATIVE_POLKIT=1 cargo nextest run native_polkit` (non-interactive, never prompts). Everything below needs the helper installed:

```sh
cargo build --release
pkexec "$PWD/scripts/install-helper.sh"          # remove later with --remove
python3 -c "import socket,time;s=socket.socket();s.bind(('127.0.0.1',8765));s.listen();time.sleep(600)" &
sudo -u nobody python3 -c "import time;time.sleep(600)" &   # a process owned by another user
```

| Check | Result |
|---|---|
| End Task on another user's process reports "belongs to another user" and offers Use administrator rights… | Not run |
| Use administrator rights… shows the system polkit prompt; Cancel leaves the target running and reports cancellation | Not run |
| Wrong password / deny leaves the target running and reports refusal | Not run |
| Authenticate ends the target; status bar shows Admin: authorized with expiry only if polkit lists the temporary authorization | Not run |
| A second action within the keep period does not prompt; after polkit expiry it prompts again | Not run |
| Status bar returns to Admin: locked when polkit expires the authorization; no app timer extends it | Not run |
| Helper exits after about two minutes idle | Not run |
| Suspend / Resume on another user's process go through the same signal-process prompt | Not run |
| Set priority to -5 on your own process reports "needs administrator rights"; Use administrator rights… prompts for the separate tune-process action and then applies to every thread (`ps -L -o tid,ni -p PID`) | Not run |
| Set processors on another user's multi-threaded process applies to every thread (`grep Cpus_allowed_list /proc/PID/task/*/status`) | Not run |

Lock now is not offered: revocation of the temporary authorization has not been verified on a real system.
