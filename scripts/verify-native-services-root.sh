#!/usr/bin/env bash
# Packaging verification only: never starts a daemon or touches live devices.
set -euo pipefail
[[ $# == 1 && "$1" == /* ]] || exit 2
root=$(realpath -e -- "$1")
[[ -d "$root" && "$root" != / ]] || exit 2
check_unit() {
    local file="$root/usr/lib/systemd/$1/$2.service"
    [[ -f "$file" && -s "$file" && ! -L "$file" ]] || {
        echo "Missing native service: $1/$2.service" >&2; return 1;
    }
}
for unit in NetworkManager bluetooth udisks2 systemd-logind; do check_unit system "$unit"; done
for unit in pipewire pipewire-pulse wireplumber; do check_unit user "$unit"; done
# Arch's installed entry points must be in this prepared root; no fallback
# to a host binary through an absolute symlink.
for exe in nmcli bluetoothctl busctl loginctl wpctl systemctl dbus-update-activation-environment; do
    path="$root/usr/bin/$exe"
    [[ -x "$path" && -f "$path" && ! -L "$path" ]] || {
        echo "Missing native command: $exe" >&2; exit 1;
    }
done
echo "VEYRA_NATIVE_SERVICE_MANIFEST=ready"
