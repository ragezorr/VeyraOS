#!/usr/bin/env bash
# Isolated disposable regular-file QCOW2 QA image ONLY. Never accepts /dev paths.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
repo=$(pwd -P)
[[ ${VEYRA_ISOLATED_ISO_BUILDER:-} == 1 && $EUID == 0 && -e /.dockerenv && $# == 2 ]] || exit 1
root=$(realpath -e "$1"); out=$(realpath -e "$2")
[[ "$out" == "$repo"/target/* && "$root" == "$out/qa-root" && -f "$root/opt/veyra/QA-ONLY" ]] || exit 1
dir="$out/image-stage"
mkdir "$dir"
esp="$dir/esp.img"; rfs="$dir/root.img"; disk="$dir/disk.raw"
# Explicitly new regular files only; no loop or host block devices.
for f in "$esp" "$rfs" "$disk"; do (set -o noclobber; : >"$f"); [[ -f "$f" && ! -L "$f" ]] || exit 1; done
size=$((24*1024*1024*1024)); start=2048; esp_sectors=$((1024*1024*1024/512))
root_start=$((start+esp_sectors)); root_sectors=$((size/512-root_start-2048))
root_uuid=$(uuidgen); fatid=$(od -An -N4 -tx4 /dev/urandom | tr -d ' \n')
fat_uuid="${fatid:0:4}-${fatid:4:4}"; fat_uuid="${fat_uuid^^}"
truncate -s "$((esp_sectors*512))" "$esp"
truncate -s "$((root_sectors*512))" "$rfs"
truncate -s "$size" "$disk"
cat >"$root/etc/fstab" <<FSTAB
UUID=$root_uuid / ext4 defaults 0 1
UUID=$fat_uuid /boot vfat umask=0077 0 2
FSTAB
mkfs.fat -F32 -n VEYRA_EFI -i "$fatid" "$esp"
mmd -i "$esp" ::/EFI ::/EFI/BOOT ::/loader ::/loader/entries
mcopy -i "$esp" "$root/usr/lib/systemd/boot/efi/systemd-bootx64.efi" ::/EFI/BOOT/BOOTX64.EFI
mcopy -i "$esp" "$root/boot/vmlinuz-linux" ::/vmlinuz-linux
mcopy -i "$esp" "$root/boot/initramfs-linux.img" ::/initramfs-linux.img
printf 'default veyra-qa.conf\ntimeout 0\neditor no\n' >"$dir/loader.conf"
printf 'title VeyraOS installed QA image\nlinux /vmlinuz-linux\ninitrd /initramfs-linux.img\noptions root=UUID=%s rw console=tty1 console=ttyS0,115200n8\n' "$root_uuid" >"$dir/entry.conf"
mcopy -i "$esp" "$dir/loader.conf" ::/loader/loader.conf
mcopy -i "$esp" "$dir/entry.conf" ::/loader/entries/veyra-qa.conf
# EFI contains boot artifacts; root/boot is a mountpoint, not a duplicate.
rm -- "$root/boot/vmlinuz-linux" "$root/boot/initramfs-linux.img"
mke2fs -q -t ext4 -F -U "$root_uuid" -d "$root" "$rfs"
e2fsck -fn "$rfs"
printf 'label: gpt\nunit: sectors\nstart=%s,size=%s,type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B\nstart=%s,size=%s,type=0FC63DAF-8483-4772-8E79-3D69D8477DE4\n' "$start" "$esp_sectors" "$root_start" "$root_sectors" |
 sfdisk --no-reread --no-tell-kernel --wipe never --wipe-partitions never "$disk"
python - "$dir" "$start" "$root_start" <<'PY'
import os,sys,stat,errno
from pathlib import Path
p=Path(sys.argv[1]); disk=p/'disk.raw'
def open_regular(path,writable=False):
 fd=os.open(path,os.O_NOFOLLOW|(os.O_RDWR if writable else os.O_RDONLY))
 st=os.fstat(fd)
 if not stat.S_ISREG(st.st_mode) or st.st_nlink!=1: raise RuntimeError('not a unique regular file')
 return fd,st.st_size
out,limit=open_regular(disk,True)
try:
 for name,start in zip(('esp.img','root.img'),map(int,sys.argv[2:])):
  src,size=open_regular(p/name); off=start*512
  try:
   assert off+size<=limit-1024*1024
   pos=0
   while pos<size:
    try: data=os.lseek(src,pos,os.SEEK_DATA)
    except OSError as err:
     if err.errno==errno.ENXIO: break
     raise
    hole=min(os.lseek(src,data,os.SEEK_HOLE),size)
    assert data<hole<=size
    while data<hole:
     chunk=os.pread(src,min(1024*1024,hole-data),data)
     assert chunk and os.pwrite(out,chunk,off+data)==len(chunk)
     assert os.pread(out,len(chunk),off+data)==chunk
     data+=len(chunk)
    pos=hole
  finally: os.close(src)
 os.fsync(out)
finally: os.close(out)
PY
sfdisk --verify "$disk"
test "$(blkid -p -O "$((start*512))" -S "$((esp_sectors*512))" -s TYPE -o value "$disk")" = vfat
test "$(blkid -p -O "$((root_start*512))" -S "$((root_sectors*512))" -s UUID -o value "$disk")" = "$root_uuid"
rm -- "$esp" "$rfs"
qemu-img convert -c -f raw -O qcow2 "$disk" "$out/dist/veyra-qa-installed.qcow2"
qemu-img check "$out/dist/veyra-qa-installed.qcow2"
printf 'QA-only image. Synthetic user locked; no production deployment. Root UUID: %s\nESP UUID: %s\n' "$root_uuid" "$fat_uuid" >"$out/dist/qa-disk.txt"
