#!/usr/bin/env bash
# Create a distinct installed Arch rootfs and a separate disposable QA disk
# IMAGE. Root is allowed only in the dedicated CI container, never on the PC.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
repo=$(pwd -P)
[[ ${VEYRA_ISOLATED_ISO_BUILDER:-} == 1 && $EUID == 0 && -e /.dockerenv ]] || {
 echo 'Refusing host build; run isolated installation-payload CI.' >&2; exit 1;
}
[[ ( $# == 4 || ( $# == 5 && $5 == --payload-only ) ) && $1 == --bins && $3 == --out ]] || exit 2
bins=$(realpath -e -- "$2")
out=$(realpath -m -- "$4")
[[ "$bins" == "$repo"/target/* && "$out" == "$repo"/target/* && ! -e "$out" ]] || exit 1
mkdir -p "$out/dist" "$out/root/etc/mkinitcpio.conf.d"
root="$out/root"
cat >"$out/pacman.conf" <<'CONF'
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
# NO live profile or archiso initramfs hooks. No live users/autologin.
grep -vEx 'mkinitcpio-archiso|arch-install-scripts' iso/live/packages.x86_64 >"$out/installed-packages.txt"
mapfile -t packages <"$out/installed-packages.txt"
cat >"$root/etc/mkinitcpio.conf.d/veyra-installed.conf" <<'CONF'
HOOKS=(base udev plymouth microcode modconf block filesystems keyboard fsck)
COMPRESSION="zstd"
CONF
bash scripts/install-boot-theme.sh "$root" "$bins/veyra-installer"
pacstrap -C "$out/pacman.conf" -c -G -M "$root" "${packages[@]}"
# Root remains locked. Production accounts are created only by a future
# reviewed installer worker with explicit user-selected credentials.
arch-chroot "$root" passwd -l root
mkdir -p "$root/etc/veyra" "$root/etc/systemd/system" "$root/etc/systemd/system-generators" "$root/opt/veyra/bin" "$root/etc/pacman.d"
ln -sf /dev/null "$root/etc/systemd/system-generators/systemd-gpt-auto-generator"
# The real installer sets these explicitly; no root-password prompts
# or console initial setup may occur before the graphical session.
ln -sf /dev/null "$root/etc/systemd/system/systemd-firstboot.service"
ln -sf /usr/share/zoneinfo/Etc/UTC "$root/etc/localtime"
printf 'Server = https://geo.mirror.pkgbuild.com/$repo/os/$arch\n' >"$root/etc/pacman.d/mirrorlist"
printf 'en_US.UTF-8 UTF-8\nru_RU.UTF-8 UTF-8\nuk_UA.UTF-8 UTF-8\n' >"$root/etc/locale.gen"
printf 'LANG=en_US.UTF-8\n' >"$root/etc/locale.conf"
arch-chroot "$root" locale-gen
# The chosen login map must exist in the installed payload, not just Live.
for keymap in us ru ua-utf pl de fr es it; do
  test -n "$(find "$root/usr/share/kbd/keymaps/i386" -name "$keymap.map.gz" -print -quit)"
done
# Regenerate generic initramfs in the installed root, with no host autodetect.
arch-chroot "$root" mkinitcpio -P
printf 'NAME="Veyra OS"\nID=veyra\nID_LIKE=arch\nPRETTY_NAME="Veyra OS (Arch Linux base)"\nVERSION_ID=0.1.0\n' >"$root/etc/veyra/os-release"
rm -f "$root/etc/os-release"
cp "$root/etc/veyra/os-release" "$root/etc/os-release"
printf 'veyra\n' >"$root/etc/hostname"
printf 'uninitialized\n' >"$root/etc/machine-id"
rm -f "$root/var/lib/dbus/machine-id"
# Generic payload intentionally contains no configured real disk target.
printf '# Filled by the verified installer for this installation only.\n' >"$root/etc/fstab"
for name in veyra-compositor veyra-installer veyra-greeter veyra-files veyra-settings veyra-monitor veyra-notes; do
 [[ -f "$bins/$name" && ! -L "$bins/$name" ]] || exit 1
 install -m 0755 "$bins/$name" "$root/opt/veyra/bin/$name"
done
install -m 0755 iso/installed/veyra-session "$root/opt/veyra/bin/veyra-session"
install -m 0755 iso/installed/veyra-greeter-session "$root/opt/veyra/bin/veyra-greeter-session"
install -m 0644 iso/installed/veyra-greetd-auth.py "$root/opt/veyra/veyra-greetd-auth.py"
# Independent system account, no user home, password or administrator group.
arch-chroot "$root" useradd --system --user-group --home-dir /var/lib/veyra-greeter --create-home --shell /usr/bin/bash veyra-greeter
arch-chroot "$root" passwd -l veyra-greeter
test "$(arch-chroot "$root" id -u veyra-greeter)" -lt 1000
test -x "$root/usr/bin/cage" && test -x "$root/usr/bin/greetd"
test -f "$root/etc/pam.d/greetd"
install -Dm0644 iso/common/veyra-local.pam "$root/etc/pam.d/veyra-local"
install -Dm0644 iso/common/veyra-unlock.pam "$root/etc/pam.d/veyra-unlock"
install -Dm0644 iso/common/veyra-desktop-services "$root/opt/veyra/veyra-desktop-services"
bash scripts/install-terminal-files.sh "$root"
arch-chroot "$root" /usr/bin/foot --config=/etc/veyra/terminal.ini --check-config
arch-chroot "$root" /usr/bin/ldd /usr/bin/foot >"$out/foot.ldd"
! grep -q 'not found' "$out/foot.ldd"
cp -R crates/veyra-ui/assets/colloid-core "$root/opt/veyra/colloid-core"
(cd "$root/opt/veyra/colloid-core"; find . -type f -print0 | sort -z | xargs -0 sha256sum >../colloid-core.sha256; mv ../colloid-core.sha256 SHA256SUMS)
install -Dm0644 crates/veyra-ui/assets/inter/LICENSE.txt "$root/opt/veyra/licenses/Inter-LICENSE.txt"
install -Dm0644 crates/veyra-ui/assets/monitor-colloid/LICENSE "$root/opt/veyra/licenses/Monitor-Colloid-LICENSE"
install -Dm0644 crates/veyra-ui/assets/monitor-colloid/utilities-system-monitor.svg "$root/opt/veyra/licenses/Monitor-Colloid-source.svg"
git -c safe.directory="$repo" rev-parse HEAD >"$root/opt/veyra/COMMIT"
# Generic rootfs manifest has no live or QA account, no password, no NVRAM.
rm -rf -- "$root/etc/pacman.d/gnupg"
[[ -z "$(awk -F: '$3>=1000 && $3<60000 {print $1}' "$root/etc/passwd")" ]]
[[ ! -e "$root/etc/systemd/system/veyra-live.service" ]]
[[ -f "$root/boot/vmlinuz-linux" && -f "$root/boot/initramfs-linux.img" ]]
# Fail build on missing packages, dependencies or dynamic executable libraries.
arch-chroot "$root" pacman -Dk
arch-chroot "$root" pacman -Qk >"$out/package-files-check.log"
for pkg in "${packages[@]}"; do arch-chroot "$root" pacman -Q "$pkg" >/dev/null; done
# Verify native Files Open With package entry points and MIME declarations.
bash scripts/verify-open-with-root.sh "$root"
for exe in gio mousepad ristretto zathura file-roller mpv; do
 arch-chroot "$root" ldd "/usr/bin/$exe" >"$out/open-with-$exe.ldd"
 ! grep -q 'not found' "$out/open-with-$exe.ldd" || exit 1
done
for name in veyra-compositor veyra-installer veyra-greeter veyra-files veyra-settings veyra-monitor veyra-notes; do
 arch-chroot "$root" ldd "/opt/veyra/bin/$name" >"$out/$name.ldd"
 if grep -q 'not found' "$out/$name.ldd"; then cat "$out/$name.ldd"; exit 1; fi
done
# Package DB, initramfs and EFI bootloader must exist before live ISO is built.
test -f "$root/usr/lib/systemd/boot/efi/systemd-bootx64.efi"
test -d "$root/usr/share/pacman/keyrings"
for exe in chpasswd useradd sudo nmcli wpctl pipewire wireplumber pacman-key bootctl mkinitcpio; do test -x "$root/usr/bin/$exe"; done
bash scripts/verify-native-services-root.sh "$root"
# Ensure no chroot mounts remain before packaging.
if findmnt -rn -o TARGET | grep -F "$root/" > /dev/null; then echo 'Unexpected rootfs mount'; exit 1; fi
tar --numeric-owner --acls --xattrs --one-file-system -C "$root" -cf - . | zstd -T2 -8 -o "$out/dist/veyra-installed-rootfs.tar.zst"
arch-chroot "$root" pacman -Q >"$out/dist/installed-package-versions.txt"
python - "$out/dist" "$(cat "$root/opt/veyra/COMMIT")" "$root" <<'PY'
from pathlib import Path
import sys,hashlib,json,subprocess
p=Path(sys.argv[1]);a=p/'veyra-installed-rootfs.tar.zst';root=Path(sys.argv[3])
reserved=sorted({line.split(':',1)[0] for file in (root/'etc/passwd',root/'etc/group') for line in file.read_text().splitlines() if line and not line.startswith('#')})
expanded=int(subprocess.check_output(['du','-sx','--apparent-size','--block-size=1',str(root)],text=True).split()[0])
h=hashlib.file_digest(a.open('rb'),'sha256').hexdigest()
(p/'install-payload.json').write_text(json.dumps({'schema':2,'kind':'installed-rootfs','architecture':'x86_64',
 'commit':sys.argv[2],'repo':'ragezorr/VeyraOS','file':a.name,'bytes':a.stat().st_size,'sha256':h,
 'minimum_disk_bytes':16*1024**3,'expanded_bytes':expanded,'reserved_accounts':reserved,'live_account':False,'configured_user':False},indent=2)+'\n')
PY
if [[ ${5:-} == --payload-only ]]; then
 (cd "$out/dist"; sha256sum veyra-installed-rootfs.tar.zst install-payload.json installed-package-versions.txt >SHA256SUMS)
 exit 0
fi
# Disposable QA-only root. The verified generic archive above has no QA changes.
qa="$out/qa-root"
mv -- "$root" "$qa"
arch-chroot "$qa" useradd --create-home --user-group --uid 1000 --shell /usr/bin/bash qa-session
arch-chroot "$qa" passwd -l qa-session
printf 'passwordless:qa-session\n' >"$qa/etc/veyra/native-session"
mkdir -p "$qa/etc/systemd/system/multi-user.target.wants"
sed 's/-g veyra/-g qa-session/;s/Before=veyra-live.service/Before=veyra-installed-qa.service/' iso/live/veyra-seatd.service >"$qa/etc/systemd/system/veyra-seatd.service"
sed '/OnFailure=veyra-live-recovery.service/d;s/Description=Veyra Live desktop (installer rehearsal only)/Description=Veyra installed VM QA desktop/; s/User=veyra$/User=qa-session/;s/Group=veyra$/Group=qa-session/;s|/home/veyra|/home/qa-session|g;s/USER=veyra$/USER=qa-session/;s/LOGNAME=veyra$/LOGNAME=qa-session/;s|/usr/local/bin/veyra-live-session|/opt/veyra/bin/veyra-session|' iso/live/veyra-live.service >"$qa/etc/systemd/system/veyra-installed-qa.service"
ln -sf /dev/null "$qa/etc/systemd/system/getty@tty1.service"
for service in veyra-seatd veyra-installed-qa; do ln -s "../$service.service" "$qa/etc/systemd/system/multi-user.target.wants/$service.service"; done
printf 'QA ONLY: synthetic locked account, auto-start for VM acceptance. Never this image for production installation.\n' >"$qa/opt/veyra/QA-ONLY"
bash scripts/build-qa-disk-image.sh "$qa" "$out"
(cd "$out/dist"; sha256sum veyra-installed-rootfs.tar.zst install-payload.json veyra-qa-installed.qcow2 >SHA256SUMS)
ls -lh "$out/dist"
