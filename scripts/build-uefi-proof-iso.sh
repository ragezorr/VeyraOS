#!/usr/bin/env bash
# RAM-only developer proof, NOT an installable OS. All outputs regular files.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
repo=$(pwd -P)
[[ $# == 3 ]] || { echo 'Usage: build-uefi-proof-iso.sh KERNEL INITRAMFS FRESH_TARGET_DIR' >&2; exit 2; }
kernel=$(realpath -e -- "$1")
initrd=$(realpath -e -- "$2")
out=$(realpath -m -- "$3")
[[ -f "$kernel" && -f "$initrd" && "$out" == "$repo"/target/* && ! -e "$out" && $EUID != 0 ]] || exit 1
mkdir -p "$out/isofs/EFI"
img="$out/esp.img"
iso="$out/VeyraOS-native-live-proof-x86_64.iso"
printf 'VeyraOS RAM-only developer boot proof. Installer rehearsal only. Not an installable OS.\n' >"$out/isofs/README.txt"
printf 'default veyra-proof.conf\ntimeout 0\neditor no\n' >"$out/loader.conf"
printf 'title VeyraOS native Live proof (no disk installation)\nlinux /veyra/vmlinuz-linux\ninitrd /veyra/initrd.gz\noptions console=ttyS0 console=tty1 rdinit=/init loglevel=4\n' >"$out/entry.conf"
# At most 256 MiB; refuse an unexpectedly large fixture before formatting.
(( $(stat -c %s "$kernel") + $(stat -c %s "$initrd") < 250*1024*1024 )) || exit 1
truncate -s 256M "$img"
mkfs.fat -F32 -n VEYRA_BOOT "$img"
mmd -i "$img" ::/EFI ::/EFI/BOOT ::/loader ::/loader/entries ::/veyra
mcopy -i "$img" /usr/lib/systemd/boot/efi/systemd-bootx64.efi ::/EFI/BOOT/BOOTX64.EFI
mcopy -i "$img" "$out/loader.conf" ::/loader/loader.conf
mcopy -i "$img" "$out/entry.conf" ::/loader/entries/veyra-proof.conf
mcopy -i "$img" "$kernel" ::/veyra/vmlinuz-linux
mcopy -i "$img" "$initrd" ::/veyra/initrd.gz
# UEFI appended ESP + El Torito exactly as in official Archiso UEFI scheme.
xorriso -no_rc -as mkisofs -iso-level 3 -r -V VEYRA_LIVE_PROOF -partition_offset 16 \
 -append_partition 2 C12A7328-F81F-11D2-BA4B-00A0C93EC93B "$img" \
 -appended_part_as_gpt -eltorito-alt-boot -e --interval:appended_partition_2:all:: \
 -no-emul-boot -eltorito-catalog EFI/boot.cat -o "$iso" "$out/isofs"
xorriso -indev "$iso" -report_el_torito plain -report_system_area plain
(cd "$out"; sha256sum "$(basename "$iso")" >SHA256SUMS)
