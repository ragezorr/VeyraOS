#!/usr/bin/env bash
# Package configuration only in an isolated image staging root, not /.
set -euo pipefail
[[ ${VEYRA_ISOLATED_ISO_BUILDER:-} == 1 && $EUID == 0 && -e /.dockerenv && $# == 1 ]] || exit 1
cd -- "$(dirname -- "$0")/.."
repo=$(pwd -P)
root=$(realpath -e -- "$1")
[[ "$root" == "$repo"/target/* ]] || exit 1
install -Dm0644 iso/common/terminal/terminal.ini "$root/etc/veyra/terminal.ini"
install -Dm0644 iso/common/terminal/foot.desktop "$root/usr/local/share/applications/foot.desktop"
install -Dm0644 iso/common/terminal/foot-client-hidden.desktop "$root/usr/local/share/applications/footclient.desktop"
install -Dm0644 iso/common/terminal/foot-server-hidden.desktop "$root/usr/local/share/applications/foot-server.desktop"
