#!/usr/bin/env python3
"""Build a disposable native DRM VM initramfs from public local runtime files.
This is NOT an installation image. No root, network, block device or host
configuration is used; the generated guest-only /init starts seatd and Veyra.
Run from a matching Arch kernel userspace with normal Mesa and systemd-udev.
"""
from pathlib import Path
import argparse, os, shutil, subprocess, re, glob
repo=Path(__file__).resolve().parent.parent
parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument("--out",required=True,type=Path)
parser.add_argument("--two-head", action="store_true", help="Guest-only installed-shaped policy; default still refuses ambiguous developer outputs")
args=parser.parse_args()
stage=args.out.resolve()
if os.geteuid()==0 or not stage.is_relative_to((repo/"target").resolve()) or stage==(repo/"target").resolve():
    raise SystemExit("Use an unprivileged account and a fresh output directory inside target/")
stage.mkdir(parents=True,exist_ok=False)
guest=stage/'guest'
guest.mkdir(exist_ok=False)
for d in ('usr/bin','usr/lib','usr/share','proc','sys','dev','run','etc','tmp','home/veyra','opt/veyra'):
    (guest/d).mkdir(parents=True,exist_ok=True)
for name,target in [('bin','usr/bin'),('sbin','usr/bin'),('lib','usr/lib'),('lib64','usr/lib'),('usr/lib64','lib'),('usr/sbin','bin')]:
    (guest/name).symlink_to(target)
copied=set()
def copy(src,dest=None,scan=False):
    src=Path(src); dest=str(dest or src).lstrip('/')
    if dest.startswith('lib/'): dest='usr/'+dest
    if dest.startswith('lib64/'): dest='usr/lib/'+dest[6:]
    if dest.startswith('usr/lib64/'): dest='usr/lib/'+dest[10:]
    if dest in copied: return
    copied.add(dest); out=guest/dest
    out.parent.mkdir(parents=True,exist_ok=True)
    shutil.copy2(src,out,follow_symlinks=True)
    if scan:
        p=subprocess.run(['ldd',str(src)],text=True,capture_output=True)
        if 'not found' in p.stdout: raise RuntimeError(p.stdout)
        for line in p.stdout.splitlines():
            m=re.search(r'(/[^\s]+)\s+\(0x',line)
            if m: copy(m.group(1),scan=True)
def tree(src,dst=None):
    src=Path(src)
    for root,dirs,files in os.walk(src,followlinks=False):
        for f in files:
            a=Path(root)/f
            if a.is_file():
                copy(a, Path(dst or src)/a.relative_to(src))
for exe in ('bash','mount','mkdir','chmod','chown','setsid','setpriv','chvt','udevadm','modprobe','sleep','cat','seatd','ls','cp','find','readlink','env','true','touch','ln','reboot'):
    copy('/usr/bin/'+exe,scan=True)
copy('/usr/lib/systemd/systemd-udevd',scan=True)
for name in ('veyra-compositor','veyra-installer','veyra-files','veyra-settings','veyra-monitor','veyra-notes'):
    dest=Path('opt/veyra/bin' if args.two_head else 'opt/veyra')/name
    copy(repo/'target/debug'/name,dest,scan=True)
    subprocess.run(['strip','--strip-debug',str(guest/dest)],check=True)
    if args.two_head: (guest/'opt/veyra'/name).symlink_to('bin/'+name)
for lib in ('libEGL.so.1','libGLESv2.so.2','libGL.so.1','libEGL_mesa.so.0','libgbm.so.1','libglapi.so.0'):
    p=Path('/usr/lib')/lib
    if p.exists(): copy(p,scan=True)
for p in glob.glob('/usr/lib/libgallium-*.so')+glob.glob('/usr/lib/libLLVM.so*'):
    if Path(p).is_file():copy(p,scan=True)
for p in ('/usr/lib/dri/kms_swrast_dri.so','/usr/lib/dri/swrast_dri.so','/usr/lib/dri/libdril_dri.so','/usr/lib/gbm/dri_gbm.so'):
    copy(p,scan=True)
tree('/usr/share/glvnd/egl_vendor.d')
tree('/usr/share/X11/xkb','/usr/share/X11/xkb')
tree('/usr/share/X11/locale')
tree('/usr/share/xkeyboard-config-2')
tree('/usr/share/libinput')
tree(repo/'crates/veyra-ui/assets/colloid-core','/opt/veyra/colloid-core')
tree('/usr/lib/udev/rules.d')
# Public udev hardware metadata; no host /etc, homes, login or disk data.
for f in ('/usr/lib/udev/hwdb.bin','/usr/lib/udev/ata_id','/usr/lib/udev/input_id'):
    if Path(f).is_file(): copy(f,scan=not f.endswith('.bin'))
kernel=os.uname().release
for f in (Path('/usr/lib/modules')/kernel).glob('modules.*'):
    if f.is_file(): copy(f)
for mod in ('virtio_gpu','virtio_input','evdev'):
    p=subprocess.check_output(['modprobe','--show-depends',mod],text=True)
    for line in p.splitlines():
        if line.startswith('insmod '): copy(line.split()[1])
(guest/'etc/passwd').write_text('root:x:0:0:root:/root:/bin/bash\nveyra:x:1000:1000:Veyra:/home/veyra:/bin/bash\n')
(guest/'etc/group').write_text('root:x:0:\nveyra:x:1000:\ninput:x:101:\nvideo:x:102:\nrender:x:103:\ntty:x:5:\n')
(guest/'etc/nsswitch.conf').write_text('passwd: files\ngroup: files\nshadow: files\nhosts: files\n')
if args.two_head:
    marker=guest/'etc/veyra/native-session'
    marker.parent.mkdir()
    marker.write_text('passwordless:veyra\n')
    marker.chmod(0o644)
init='''#!/bin/bash
export PATH=/usr/bin
mount -t devtmpfs devtmpfs /dev
exec >/dev/ttyS0 2>&1
set -x
mount -t proc proc /proc
mount -t sysfs sysfs /sys
mount -t tmpfs tmpfs /run
mkdir -p /run/user/1000 /run/udev /dev/pts /home/veyra/.config
mount -t devpts devpts /dev/pts
modprobe virtio_gpu
modprobe virtio_input
/usr/lib/systemd/systemd-udevd --daemon
udevadm trigger --action=add
udevadm settle --timeout=15
ls -l /dev/dri /dev/input
cat /sys/class/tty/tty0/active
mkdir -p /home/veyra/.local/share/veyra/colloid-core
cp -R /opt/veyra/colloid-core/. /home/veyra/.local/share/veyra/colloid-core
find /home/veyra/.local/share/veyra/colloid-core -type d -exec chmod 700 {} +
find /home/veyra/.local/share/veyra/colloid-core -type f -exec chmod 600 {} +
chown -R 1000:1000 /home/veyra /run/user/1000
chmod 700 /run/user/1000
chmod 1777 /tmp
seatd -g veyra &
sleep 1
ls -l /run/seatd.sock
chvt 1
echo VEYRA_VM_START
setsid --ctty setpriv --reuid=1000 --regid=1000 --clear-groups env HOME=/home/veyra USER=veyra LOGNAME=veyra XDG_RUNTIME_DIR=/run/user/1000 XDG_SESSION_TYPE=tty LIBSEAT_BACKEND=seatd LIBGL_ALWAYS_SOFTWARE=1 MESA_LOADER_DRIVER_OVERRIDE=kms_swrast VEYRA_COLLOID_ICON_THEME=/home/veyra/.local/share/veyra/colloid-core VEYRA_EXPERIMENTAL_DRM=1 VEYRA_NATIVE_TRACE=1 VEYRA_DESKTOP_TRACE=1 VEYRA_INSTALLER_TRACE=1 VEYRA_SYSTEM_CONTROLS=readonly VEYRA_REDUCE_MOTION=1 /opt/veyra/veyra-compositor --native-desktop --open-installer </dev/tty1
echo VEYRA_VM_EXIT=$?
while true; do sleep 60; done
'''
if args.two_head:
    init=init.replace('echo VEYRA_VM_START', '''for connector in /sys/class/drm/card*-*/status; do
    [ -f "$connector" ] || continue
    read -r status <"$connector"
    echo "VEYRA_VM_CONNECTOR=$connector status=$status"
done
echo VEYRA_VM_START''').replace('/opt/veyra/veyra-compositor --native-desktop --open-installer','/opt/veyra/bin/veyra-compositor --native-desktop')
(guest/'init').write_text(init)
(guest/'init').chmod(0o755)
# Use guest-root ownership, not host identities. /init changes only guest dirs.
with (stage/'native-smoke.cpio.gz').open('wb') as out:
    a=subprocess.Popen(['find','.','-print0'],cwd=guest,stdout=subprocess.PIPE)
    b=subprocess.Popen(['cpio','--null','-o','-H','newc','--owner=0:0'],cwd=guest,stdin=a.stdout,stdout=subprocess.PIPE)
    a.stdout.close()
    subprocess.run(['gzip','-1'],stdin=b.stdout,stdout=out,check=True)
    b.stdout.close()
    if b.wait()!=0 or a.wait()!=0:
        raise SystemExit("Guest archive creation failed")
print('Guest initramfs built:',(stage/'native-smoke.cpio.gz').stat().st_size)
