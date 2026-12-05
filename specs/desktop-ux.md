# Desktop UX

## AC-001 · App-owned window header

Every primary and pop-out window has an app-drawn header with **Minimize**, **Maximize/Restore**, and **Close**. Configure GPUI window decorations to avoid duplicate title bars where supported. Use GPUI Kit TitleBar primitives where they give the needed window behavior. Route buttons to real window actions and derive the maximize icon and label from native state. Closing a pop-out releases its subscriptions while other windows keep updating.

Leave an identifiable draggable region. Use platform window dragging from that region and wire double-click there to maximize or restore where supported. Keep buttons, search, host selection and the admin shield outside drag hit targets. Preserve edge resizing and supported OS shortcuts. Keep button labels accessible and visibly focusable. Document and test compositor-specific behavior on Wayland and X11 where available. [GPUI Kit components](https://gpui-kit.com/component/)

## Screens

| Screen | What it shows |
|---|---|
| Overview | CPU and busiest logical processor, memory breakdown and pressure, disk and network. Shared chart time range and cursor. Details explain missing samples. |
| CPU | Responsive, virtualized rows of per-core and per-thread charts, grouped by socket or core where known. Later pop-out shares host data. |
| Processes | Virtualized DataTable, sortable selectable columns, live filter, row menu and resizable details. Preserve selection by process identity. Tree mode flattens visible nodes into the same table. |
| Ports | Global search accepts port:8000, and the Ports route focuses its own field. Show socket and owner details with keyboard-accessible actions. |
| Hardware and system | GPU, drives and sensors tabs, plus Startup Apps and System Services tabs when supported. |
| Runs and Hosts | Side-by-side comparisons, replay, remote host selection, stale status and alert rules as those features land. |

Use a sidebar, a window-root theme provider, a top toolbar and a status bar. Keep buttons predictable. Use monospaced values for ports, rates and process IDs. Show throughput and numeric labels on independent update schedules.

## AC-002 · Themes

Ship two light and two dark presets. Offer System, Light and Dark modes. Persist one preferred preset per appearance and react to OS appearance changes in System mode. Validate versioned local theme imports before applying them. Keep the last valid theme if an import fails.

Theme semantic colors for surfaces, text, focus, chart series, warning, pressure and stale data. Use labels, line styles or markers with color. Check contrast, visible focus, chart readability and settings persistence across all presets.
