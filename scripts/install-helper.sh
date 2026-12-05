#!/usr/bin/env bash
# Installs the privileged helper for local testing (TEST-006 native). Run with pkexec or as root
# after `cargo build --release`. Undo with: scripts/install-helper.sh --remove
set -euo pipefail
cd "$(dirname "$0")/.."
files=(
  "target/release/load-scope-helper:/usr/libexec/load-scope-helper:0755"
  "packaging/linux/dev.caffcore.LoadScope.policy:/usr/share/polkit-1/actions/dev.caffcore.LoadScope.policy:0644"
  "packaging/linux/dev.caffcore.LoadScope.Helper.conf:/usr/share/dbus-1/system.d/dev.caffcore.LoadScope.Helper.conf:0644"
  "packaging/linux/dev.caffcore.LoadScope.Helper.service:/usr/share/dbus-1/system-services/dev.caffcore.LoadScope.Helper.service:0644"
)
for f in "${files[@]}"; do
  IFS=: read -r src dst mode <<<"$f"
  if [[ "${1:-}" == "--remove" ]]; then rm -f "$dst"; else install -D -m "$mode" "$src" "$dst"; fi
done
busctl call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus ReloadConfig || true
