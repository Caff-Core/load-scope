# Port Finder and admin actions

## AC-003 · Find a port owner

Accept a numeric port from 1 to 65535 in Ports and from global search as port:8000. Default to TCP listeners and offer UDP separately. Show protocol, bind address, port, process name, identifier, user and working directory when known. Preserve IPv4/IPv6, wildcard binds and multiple owners. Distinguish no listener found from incomplete ownership visibility.

Use Linux socket diagnostics with netlink-packet-sock-diag and map socket identities to process handles via /proc where visible. Scope early results to the observed network namespace and label that scope. Resolve details on demand. Later adapters can use Windows extended TCP/UDP tables and platform-supported macOS discovery.

## AC-005 · End Task and Kill

Expose Show in Processes, End Task and Kill. On Linux, send SIGTERM for End Task and SIGKILL for the separately confirmed Kill action. Confirm the target process and endpoint for port actions. Revalidate process identity and its ownership immediately before dispatch. Prefer pidfd for signalling to prevent targeting a recycled process ID. Ownership can also change within a live process, so refresh after the action and report whether the port is clear, still occupied, ownership is incomplete, or a new listener appeared.

Operate only on the selected target. Surface exited, replaced, denied and unsupported results. Test disposable listeners only. Later process controls include suspend/resume, priority and affinity where supported.

## AC-006 · Shield authorization

The shield invokes the operating system prompt. Use a narrowly scoped action identifier for eligible process operations and let polkit manage temporary authorization and expiry. Keep the desktop unprivileged. Each privileged request is checked by the helper for its actual calling subject and action immediately before execution. Resolve caller identity from the transport, validate typed parameters and use a separate authorization action for any future capability with different policy.

Show enabled only while the operating system confirms authorization. Display a countdown only when polkit exposes expiry for that authorization. Use no independent privilege timer and leave sudoers and terminal sudo authentication alone. If policy grants only a single action, prompt on the next action as required. Cancellation leaves the target untouched. Offer Lock now only if supported revocation is verified for the relevant authorization. [polkit policy](https://www.freedesktop.org/software/polkit/docs/latest/polkit.8)

Later platforms use their native elevation models, including Windows User Account Control and macOS Service Management where appropriate. Document platform differences in available scope and expiry.
