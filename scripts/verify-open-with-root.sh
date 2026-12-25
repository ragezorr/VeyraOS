#!/usr/bin/env bash
# Verify installed-document handler capabilities in an already created,
# isolated image root. This script does not install a package or launch apps.
set -euo pipefail
[[ $# == 1 ]] || exit 2
root=$(realpath -e -- "$1")
[[ "$root" != / && -d "$root/usr/bin" && -d "$root/usr/share/applications" ]] || exit 1
for binary in gio mousepad ristretto zathura file-roller mpv zip unzip; do
    test -x "$root/usr/bin/$binary"
    [[ $(stat -Lc %u "$root/usr/bin/$binary") == 0 ]]
done
for name in org.xfce.mousepad.desktop org.xfce.ristretto.desktop org.pwmt.zathura-pdf-poppler.desktop org.gnome.FileRoller.desktop mpv.desktop; do
    file="$root/usr/share/applications/$name"
    test -f "$file" && [[ $(stat -Lc %u "$file") == 0 ]]
    grep -q '^Type=Application$' "$file"
    grep -q '^MimeType=' "$file"
done
test -f "$root/usr/lib/zathura/libpdf-poppler.so"
test -f "$root/usr/share/mime/mime.cache"
