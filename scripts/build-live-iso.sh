#!/usr/bin/env bash
# Build a full Archiso live development ISO only inside an isolated CI container.
# The independent installed package payload is embedded for offline installation.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
repo=$(pwd -P)
[[ ${VEYRA_ISOLATED_ISO_BUILDER:-} == 1 && $EUID == 0 && -e /.dockerenv ]] || {
  echo 'Refusing host root build. Run the isolated Veyra Live ISO CI workflow.' >&2; exit 1;
}
[[ ${1:-} == --bins && ${3:-} == --out && $# == 4 ]] || {
  echo 'Usage: build-live-iso.sh --bins TARGET_DIR --out FRESH_TARGET_DIR' >&2; exit 2;
}
bins=$(realpath -e -- "$2")
out=$(realpath -m -- "$4")
[[ "$bins" == "$repo"/target/* && "$out" == "$repo"/target/* && ! -e "$out" ]] || exit 1
mkdir -p -- "$out/profile" "$out/dist"
bash scripts/build-install-payload.sh --bins "$bins" --out "$out/payload-build" --payload-only
mkdir -p "$out/profile/airootfs/opt/veyra/install-payload"
cp "$out/payload-build/dist/"{veyra-installed-rootfs.tar.zst,install-payload.json,installed-package-versions.txt,SHA256SUMS} "$out/profile/airootfs/opt/veyra/install-payload/"
# Keep only the immutable compressed archive in the live profile, not a second uncompressed root.
rm -rf -- "$out/payload-build/root"
profile="$out/profile"
root="$profile/airootfs"
releng=/usr/share/archiso/configs/releng
[[ -f "$releng/airootfs/etc/mkinitcpio.conf.d/archiso.conf" ]] || exit 1
mkdir -p "$root"/{etc/mkinitcpio.conf.d,etc/systemd/system/multi-user.target.wants,etc/systemd/system-generators,etc/pacman.d/hooks,etc/skel,opt/veyra/bin,usr/local/bin}
cp iso/live/profiledef.sh iso/live/packages.x86_64 "$profile/"
cat > "$profile/pacman.conf" <<'CONF'
[options]
Architecture = auto
ParallelDownloads = 5
SigLevel = Required DatabaseOptional
LocalFileSigLevel = Required
[core]
Server = https://geo.mirror.pkgbuild.com/$repo/os/$arch
[extra]
Server = https://geo.mirror.pkgbuild.com/$repo/os/$arch
CONF
mkdir -p "$profile/efiboot/loader/entries"
cp "$releng/efiboot/loader/entries/01-archiso-linux.conf" "$profile/efiboot/loader/entries/01-veyra.conf"
sed -i 's/^title.*/title VeyraOS Live (offline installer development)/; s/^options.*/& console=tty1 console=ttyS0,115200n8/' "$profile/efiboot/loader/entries/01-veyra.conf"
printf 'default 01-veyra.conf\ntimeout 0\neditor no\n' >"$profile/efiboot/loader/loader.conf"
cp "$releng/airootfs/etc/mkinitcpio.conf.d/archiso.conf" "$root/etc/mkinitcpio.conf.d/"
# Locked system accounts; no root autologin, no SSH service, no sudo group.
printf 'root:x:0:0:root:/root:/usr/bin/bash\nveyra:x:1000:1000:Veyra Live:/home/veyra:/usr/bin/bash\n' >"$root/etc/passwd"
printf 'root:x:0:\nveyra:x:1000:\n' >"$root/etc/group"
printf 'root:!:0:0:99999:7:::\nveyra:!:0:0:99999:7:::\n' >"$root/etc/shadow"
printf 'veyra-live\n' >"$root/etc/hostname"
printf 'LANG=en_US.UTF-8\n' >"$root/etc/locale.conf"
printf 'en_US.UTF-8 UTF-8\nru_RU.UTF-8 UTF-8\nuk_UA.UTF-8 UTF-8\n' >"$root/etc/locale.gen"
cat >"$root/etc/pacman.d/hooks/90-veyra-locales.hook" <<'HOOK'
[Trigger]
Operation = Install
Type = Package
Target = glibc

[Action]
Description = Generating Veyra live locales
When = PostTransaction
Exec = /usr/bin/locale-gen
HOOK
ln -s /dev/null "$root/etc/systemd/system-generators/systemd-gpt-auto-generator"
# A Live image has no interactive host/console firstboot; locale/timezone
# are chosen in the Veyra wizard. A new machine-id remains per boot.
ln -s /dev/null "$root/etc/systemd/system/systemd-firstboot.service"
ln -s /usr/share/zoneinfo/Etc/UTC "$root/etc/localtime"
ln -s /dev/null "$root/etc/systemd/system/getty@tty1.service"
install -m 0644 iso/live/veyra-install-worker.service iso/live/veyra-seatd.service iso/live/veyra-live.service "$root/etc/systemd/system/"
install -m 0644 iso/live/veyra-install-worker.py "$root/opt/veyra/"
for name in veyra-seatd veyra-live veyra-install-worker; do
  ln -s "../$name.service" "$root/etc/systemd/system/multi-user.target.wants/$name.service"
done
install -m 0755 iso/live/veyra-live-session "$root/usr/local/bin/"
for name in veyra-compositor veyra-installer veyra-files veyra-settings veyra-monitor veyra-notes; do
  [[ -f "$bins/$name" && ! -L "$bins/$name" ]] || exit 1
  install -m 0755 "$bins/$name" "$root/opt/veyra/bin/$name"
done
bash scripts/install-terminal-files.sh "$root"
cp -R crates/veyra-ui/assets/colloid-core "$root/opt/veyra/colloid-core"
(cd "$root/opt/veyra/colloid-core"; find . -type f -print0 | sort -z | xargs -0 sha256sum >../colloid-core.sha256; mv ../colloid-core.sha256 SHA256SUMS)
install -Dm0644 crates/veyra-ui/assets/inter/LICENSE.txt "$root/opt/veyra/licenses/Inter-LICENSE.txt"
install -Dm0644 crates/veyra-ui/assets/monitor-colloid/LICENSE "$root/opt/veyra/licenses/Monitor-Colloid-LICENSE"
install -Dm0644 crates/veyra-ui/assets/monitor-colloid/utilities-system-monitor.svg "$root/opt/veyra/licenses/Monitor-Colloid-source.svg"
printf 'VeyraOS Live offline installer development. Verify in VM before hardware.\nSource commit: %s\n' "$(git -c safe.directory="$repo" rev-parse HEAD)" >"$root/opt/veyra/LIVE-PREVIEW.txt"
mkarchiso -v -w "$out/work" -o "$out/dist" "$profile"
cp "$root/opt/veyra/install-payload/installed-package-versions.txt" "$out/dist/"
(cd "$out/dist"; sha256sum ./*.iso installed-package-versions.txt >SHA256SUMS)
# Record actual package list exposed by the official Archiso build.
if [[ -f "$out/work/iso/veyra/pkglist.x86_64.txt" ]]; then
 cp "$out/work/iso/veyra/pkglist.x86_64.txt" "$out/dist/"
fi
ls -lh "$out/dist"
