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

Known behavior: controls are only drawn under client-side decorations. When the window manager forces server-side decorations (X11 without compositor, some Wayland compositors), its own title bar provides them.
