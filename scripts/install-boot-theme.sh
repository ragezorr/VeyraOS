#!/usr/bin/env bash
# Copy only into the explicit isolated image root. Never start plymouth here.
set -euo pipefail
[[ ${VEYRA_ISOLATED_ISO_BUILDER:-} == 1 && $EUID == 0 && -e /.dockerenv && $# == 2 ]] || exit 1
cd -- "$(dirname -- "$0")/.."
root=$(realpath -m -- "$1")
binary=$(realpath -e -- "$2")
[[ "$root" == "$PWD/target/"* && "$root" != "$PWD/target" && "$binary" == "$PWD/target/"* ]] || exit 1
theme="$root/usr/share/plymouth/themes/veyra"
install -d -m0755 "$theme"
install -m0644 iso/common/plymouth/veyra.plymouth iso/common/plymouth/veyra.script "$theme/"
install -Dm0644 iso/common/plymouth/plymouthd.conf "$root/etc/plymouth/plymouthd.conf"
for art in logo track fill; do
  "$binary" "--boot-art-$art" > "$theme/$art.png"
  chmod 0644 "$theme/$art.png"
  test -s "$theme/$art.png"
done
