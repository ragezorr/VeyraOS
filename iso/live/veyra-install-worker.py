#!/usr/bin/python
"""Privileged offline installer, available only inside the Veyra Live boot.
Initial scope: exactly one blank non-removable disk, UEFI, x86_64.
No existing partitions or signatures are erased. No host tools or network.
"""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import socket
import stat
import struct
import subprocess
import time
import uuid

SOCKET = Path('/run/veyra-install/worker.sock')
PAYLOAD = Path('/opt/veyra/install-payload')
SYS = Path('/sys/class/block')
MIN = 16 * 1024**3
LOCALES = {'en_US.UTF-8', 'ru_RU.UTF-8', 'uk_UA.UTF-8'}
ZONES = {'Europe/Kyiv', 'Europe/Warsaw', 'UTC'}
KEYS = {'us', 'ru', 'ua', 'pl', 'de', 'fr', 'es', 'it'}
ENV = {'PATH': '/usr/bin', 'LANG': 'C', 'LC_ALL': 'C', 'HOME': '/root'}
DISK_NAME = re.compile(r'(?:sd[a-z]+|vd[a-z]+|nvme[0-9]+n[0-9]+)\Z')
USERNAME = re.compile(r'[a-z][a-z0-9_-]{0,31}\Z')
HOSTNAME = re.compile(r'[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\Z')

class Refusal(Exception):
    pass

def require(ok, message):
    if not ok:
        raise Refusal(message)

def cmd(*args, data=None, fd=(), allowed=(0,), capture=False):
    p = subprocess.run(['/usr/bin/' + args[0], *args[1:]], input=data,
        stdin=subprocess.DEVNULL if data is None else None, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, pass_fds=fd, env=ENV, check=False)
    # Do not expose command output (particularly account operations) to logs.
    if p.returncode not in allowed:
        raise Refusal(f'{args[0]} failed (exit {p.returncode})')
    return p if capture else None

def read(p):
    return p.read_text().strip()

def live_gate():
    require(os.geteuid() == 0 and Path('/sys/firmware/efi').is_dir(), 'UEFI Live boot required')
    require(Path('/opt/veyra/LIVE-PREVIEW.txt').is_file() and
        'archisobasedir=veyra' in read(Path('/proc/cmdline')).split(),
        'Not a Veyra Live installation session')
    # Archiso keeps boot media mounted read-only, separate from the overlay.
    p = cmd('findmnt','-rn','-M','/run/archiso/bootmnt','-o','OPTIONS',capture=True)
    require('ro' in p.stdout.decode().strip().split(','), 'Read-only Live medium required')
    require(not Path('/etc/veyra/installed').exists(), 'Installed system cannot run installer')

def active_devices():
    # All readable mount namespaces; fail closed on unexpected access errors.
    mounted = set()
    for proc in Path('/proc').iterdir():
        if not proc.name.isdecimal():
            continue
        try:
            for line in (proc/'mountinfo').read_text().splitlines():
                mounted.add(line.split()[2])
        except (FileNotFoundError, ProcessLookupError):
            continue
    for line in Path('/proc/swaps').read_text().splitlines()[1:]:
        path = line.split()[0]
        require('\\' not in path and path.startswith('/'), 'Unresolved swap')
        info = os.stat(path)
        dev = info.st_rdev if stat.S_ISBLK(info.st_mode) else info.st_dev
        mounted.add(f'{os.major(dev)}:{os.minor(dev)}')
    return mounted

def snapshot(name, active, *, blank=True):
    require(DISK_NAME.fullmatch(name), 'Unsupported disk')
    path = (SYS/name).resolve(strict=True)
    require('/virtual/' not in str(path) and '/usb' not in str(path), 'Virtual stack or USB excluded')
    require(not (path/'partition').exists() and read(path/'ro') == '0' and
            read(path/'removable') == '0', 'Protected device')
    require(not list((path/'holders').iterdir()) and not list((path/'slaves').iterdir()), 'Active stack')
    children = [p for p in path.iterdir() if (p/'partition').is_file()]
    if blank:
        require(not children, 'Existing partitions are protected')
    for child in [path, *children]:
        require(read(child/'dev') not in active and not list((child/'holders').iterdir()), 'Mounted or active device')
    size = int(read(path/'size')) * 512
    logical = int(read(path/'queue/logical_block_size'))
    physical = int(read(path/'queue/physical_block_size'))
    require(size >= MIN and logical in {512, 4096} and physical >= logical and size % logical == 0, 'Unsupported capacity or geometry')
    stable = None
    for field in ('wwid', 'device/wwid', 'device/serial', 'serial'):
        try:
            value = read(path/field)
            if value and len(value) <= 256:
                stable = field + ':' + value
                break
        except OSError:
            pass
    require(stable is not None, 'No stable disk identity')
    ident = (name, str(path), read(path/'dev'), size, logical, physical, stable)
    info = os.lstat('/dev/' + name)
    require(stat.S_ISBLK(info.st_mode) and f'{os.major(info.st_rdev)}:{os.minor(info.st_rdev)}' == ident[2], 'Device changed')
    return ident

def signature_free(fd):
    p = cmd('blkid','-p','-o','value',f'/proc/self/fd/{fd}',fd=(fd,),allowed=(0,2,8),capture=True)
    return p.returncode == 2 and not p.stdout.strip()

def inventory():
    active = active_devices()
    items = []
    for entry in sorted(SYS.iterdir()):
        if not DISK_NAME.fullmatch(entry.name):
            continue
        try:
            item = snapshot(entry.name, active)
            fd = os.open('/dev/'+entry.name, os.O_RDONLY|os.O_NOFOLLOW|os.O_NONBLOCK)
            try:
                if signature_free(fd):
                    items.append(item)
            finally:
                os.close(fd)
        except (OSError, ValueError, Refusal):
            continue
    # Restrict first installer to a single blank disk, no implicit selection.
    return items[0] if len(items) == 1 else None

def token(item):
    return hashlib.sha256(repr(item).encode()).hexdigest()

def validate_request(header, password):
    parts = header.split()
    require(len(parts) == 8 and parts[0] == 'INSTALL', 'Malformed request')
    _, fingerprint, user, host, locale, zone, keys, count = parts
    require(re.fullmatch('[0-9a-f]{64}', fingerprint), 'Invalid disk selection')
    require(USERNAME.fullmatch(user) and user not in {'root','daemon','bin','sys','nobody','wheel','admin','seatd','systemd','dbus'}, 'Invalid or reserved username')
    # "veyra" is the wizard default; it is allowed in the independent payload.
    require(HOSTNAME.fullmatch(host) and locale in LOCALES and zone in ZONES, 'Invalid settings')
    layouts = keys.split(',')
    require(1 <= len(layouts) <= 4 and set(layouts) <= KEYS and len(set(layouts)) == len(layouts), 'Invalid layouts')
    require(count.isdecimal() and int(count) == len(password) <= 256, 'Invalid password length')
    text = password.decode('utf-8')
    require(not any(ord(c) < 32 or 127 <= ord(c) <= 159 for c in text), 'Invalid password')
    return fingerprint, user, host, locale, zone, keys

def verified_payload():
    manifest = json.loads((PAYLOAD/'install-payload.json').read_text())
    archive = PAYLOAD/'veyra-installed-rootfs.tar.zst'
    require(manifest.get('schema') == 1 and manifest.get('architecture') == 'x86_64' and
            manifest.get('kind') == 'installed-rootfs' and manifest.get('repo') == 'ragezorr/VeyraOS' and
            manifest.get('file') == archive.name and manifest.get('configured_user') is False and
            manifest.get('live_account') is False and archive.stat().st_size == manifest.get('bytes'), 'Invalid payload manifest')
    require(manifest.get('commit') in read(Path('/opt/veyra/LIVE-PREVIEW.txt')), 'Payload/Live source mismatch')
    with archive.open('rb') as f:
        require(hashlib.file_digest(f,'sha256').hexdigest() == manifest.get('sha256'), 'Payload checksum failed')
    cmd('zstd','-t',str(archive))
    return archive

def matching_fd(item, writable):
    require(snapshot(item[0],active_devices()) == item, 'Disk changed; select again')
    fd = os.open('/dev/'+item[0], (os.O_RDWR|os.O_EXCL if writable else os.O_RDONLY)|os.O_NOFOLLOW)
    try:
        st = os.fstat(fd)
        require(stat.S_ISBLK(st.st_mode) and f'{os.major(st.st_rdev)}:{os.minor(st.st_rdev)}' == item[2], 'Device changed')
        require(signature_free(fd), 'Existing data/signature protected')
        return fd
    except BaseException:
        os.close(fd)
        raise

def partition_disk(item):
    fd = matching_fd(item, True)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX|fcntl.LOCK_NB)
        sectors = item[3] // item[4]
        align = 1024**2 // item[4]
        esp = 1024**3 // item[4]
        root = align + esp
        end = sectors // align * align - align
        script = (f'label: gpt\nunit: sectors\nstart={align},size={esp},type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B,name="VEYRA-EFI"\n'
            f'start={root},size={end-root},type=0FC63DAF-8483-4772-8E79-3D69D8477DE4,name="VEYRA-ROOT"\n').encode()
        # Operate through the pinned open block device, never a user-supplied path.
        cmd('sfdisk','--no-reread','--no-tell-kernel','--wipe','never','--wipe-partitions','never',
            f'/proc/self/fd/{fd}',data=script,fd=(fd,))
        os.fsync(fd)
        fcntl.ioctl(fd,0x125f) # BLKRRPART
    finally:
        os.close(fd)
    cmd('udevadm','settle','--timeout=30')
    return partitions(item)

def partitions(item):
    require(snapshot(item[0], active_devices(), blank=False) == item, 'Parent disk changed')
    parent = Path(item[1])
    found = {}
    for p in parent.iterdir():
        if (p/'partition').is_file():
            part = int(read(p/'partition'))
            path = '/dev/'+p.name
            st = os.lstat(path)
            require(stat.S_ISBLK(st.st_mode) and f'{os.major(st.st_rdev)}:{os.minor(st.st_rdev)}' == read(p/'dev'), 'Partition changed')
            found[part] = path
    require(set(found) == {1,2}, 'Unexpected partition layout')
    return found[1],found[2]

def partition_fd(item, index, exclusive=False):
    paths = partitions(item)
    path = paths[index-1]
    fd = os.open(path, os.O_RDWR|os.O_NOFOLLOW|(os.O_EXCL if exclusive else 0))
    try:
        info=os.fstat(fd)
        require(stat.S_ISBLK(info.st_mode) and read(Path(item[1])/Path(path).name/'dev') ==
                f'{os.major(info.st_rdev)}:{os.minor(info.st_rdev)}', 'Partition changed')
        return fd
    except BaseException:
        os.close(fd)
        raise

def write(root, relative, text, mode=0o644):
    p = root/relative
    p.parent.mkdir(parents=True,exist_ok=True)
    p.write_text(text)
    p.chmod(mode)

def configure(root, user, host, locale, zone, keys, password, espid, rootid):
    ch = lambda *args, **kw: cmd('arch-chroot',str(root),*args,**kw)
    write(root,'etc/fstab',f'UUID={rootid} / ext4 defaults 0 1\nUUID={espid} /boot vfat umask=0077 0 2\n')
    write(root,'etc/hostname',host+'\n')
    write(root,'etc/locale.conf','LANG='+locale+'\n')
    (root/'etc/localtime').unlink(missing_ok=True)
    (root/'etc/localtime').symlink_to('/usr/share/zoneinfo/'+zone)
    ch('useradd','--create-home','--user-group','--uid','1000','--shell','/usr/bin/bash',user)
    home = root/'home'/user
    write(root,f'home/{user}/.config/veyra/input-sources',f'VEYRA-INPUT-SOURCES-1\nsources={keys}\nshow-indicator=1\nalt-shift=0\n',0o600)
    for p in [home/'.config',home/'.config/veyra']:
        p.chmod(0o700)
        os.chown(p,1000,1000)
    os.chown(home/'.config/veyra/input-sources',1000,1000)
    write(root,'etc/systemd/system/veyra-seatd.service',f'''[Unit]
Description=Veyra seat manager
After=systemd-udev-trigger.service
[Service]
ExecStart=/usr/bin/seatd -g {user}
NoNewPrivileges=yes
[Install]
WantedBy=multi-user.target
''')
    if password:
        # Root remains locked. Only a password-protected user may use sudo.
        ch('chpasswd','-c','SHA512',data=user.encode()+b':'+password+b'\n')
        ch('usermod','-aG','wheel',user)
        write(root,'etc/sudoers.d/10-veyra-wheel','%wheel ALL=(ALL:ALL) ALL\n',0o440)
        write(root,f'home/{user}/.bash_profile','if [[ "$(tty)" == /dev/tty1 ]]; then exec /opt/veyra/bin/veyra-session; fi\n',0o600)
        os.chown(home/'.bash_profile',1000,1000)
    else:
        ch('passwd','-l',user)
        # Explicit passwordless local session; no sudo, no network login.
        write(root,'etc/systemd/system/veyra-installed.service',f'''[Unit]
Description=Veyra passwordless local desktop
Requires=veyra-seatd.service
After=veyra-seatd.service systemd-user-sessions.service
Conflicts=getty@tty1.service
[Service]
User={user}
Group={user}
WorkingDirectory=/home/{user}
RuntimeDirectory=veyra-installed
RuntimeDirectoryMode=0700
Environment=HOME=/home/{user}
Environment=USER={user}
Environment=LOGNAME={user}
Environment=LANG={locale}
Environment=XDG_RUNTIME_DIR=/run/veyra-installed
TTYPath=/dev/tty1
StandardInput=tty-force
StandardOutput=journal+console
StandardError=journal+console
TTYReset=yes
TTYVHangup=yes
ExecStart=/opt/veyra/bin/veyra-session
NoNewPrivileges=true
[Install]
WantedBy=multi-user.target
''')
        (root/'etc/systemd/system/getty@tty1.service').symlink_to('/dev/null')
        cmd('systemctl','--root='+str(root),'enable','veyra-installed.service')
    cmd('systemctl','--root='+str(root),'enable','veyra-seatd.service','NetworkManager.service','bluetooth.service')
    write(root,'etc/veyra/installed','1\n')
    # Unique keyring in installed root, never a copied builder private key.
    ch('pacman-key','--init')
    ch('pacman-key','--populate','archlinux')
    ch('pacman','-Dk')
    # EFI has already been mounted at /boot AFTER the archive was extracted.
    ch('mkinitcpio','-P')
    boot = root/'boot'
    (boot/'EFI/BOOT').mkdir(parents=True,exist_ok=True)
    import shutil
    shutil.copyfile(root/'usr/lib/systemd/boot/efi/systemd-bootx64.efi',boot/'EFI/BOOT/BOOTX64.EFI')
    write(root,'boot/loader/loader.conf','default veyra.conf\ntimeout 2\neditor no\n')
    write(root,'boot/loader/entries/veyra.conf',f'title VeyraOS\nlinux /vmlinuz-linux\ninitrd /initramfs-linux.img\noptions root=UUID={rootid} rw console=tty1 console=ttyS0,115200n8\n')
    for name in ('vmlinuz-linux','initramfs-linux.img','EFI/BOOT/BOOTX64.EFI'):
        require((boot/name).stat().st_size > 0, 'Missing boot artifact')
    os.sync()

def install(item, request, password, send):
    archive = verified_payload()
    for name in ('sfdisk','blkid','mkfs.fat','mkfs.ext4','e2fsck','fsck.fat','mount','umount','arch-chroot','tar','zstd','udevadm','systemctl'):
        require(os.access('/usr/bin/'+name,os.X_OK), 'Missing installer command: '+name)
    require(inventory() == item, 'Disk selection changed')
    send('PARTITION')
    esp, rfs = partition_disk(item)
    send('FILESYSTEMS')
    require(partitions(item) == (esp,rfs), 'Partition device changed')
    for index, args in ((1,('mkfs.fat','-F32','-n','VEYRA_EFI')),(2,('mkfs.ext4','-F','-L','VEYRA_ROOT'))):
        fd=partition_fd(item,index)
        try:
            cmd(*args,f'/proc/self/fd/{fd}',fd=(fd,))
            os.fsync(fd)
        finally:
            os.close(fd)
    getuuid = lambda p: cmd('blkid','-s','UUID','-o','value',p,capture=True).stdout.decode().strip()
    espid, rootid = getuuid(esp),getuuid(rfs)
    require(re.fullmatch('[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}',espid) and str(uuid.UUID(rootid)) == rootid, 'Invalid filesystem UUID')
    root = Path('/run/veyra-install/root')
    root.mkdir(mode=0o700,exist_ok=False)
    mounted = []
    rootfd=partition_fd(item,2)
    espfd=partition_fd(item,1)
    try:
        cmd('mount','--no-canonicalize',f'/proc/self/fd/{rootfd}',str(root),fd=(rootfd,)); mounted.append(root)
        send('FIXTURE')
        cmd('tar','--zstd','--numeric-owner','--acls','--xattrs','--xattrs-include=*','-xpf',str(archive),'-C',str(root))
        # Mount ESP only after extraction, copy matching kernel to it.
        kernel = root/'boot/vmlinuz-linux'
        require(kernel.is_file(), 'Payload kernel missing')
        import shutil
        saved = root/'opt/veyra/.installer-kernel'
        shutil.copyfile(kernel,saved)
        kernel.unlink()
        (root/'boot/initramfs-linux.img').unlink(missing_ok=True)
        cmd('mount','--no-canonicalize',f'/proc/self/fd/{espfd}',str(root/'boot'),fd=(espfd,)); mounted.append(root/'boot')
        shutil.move(saved,root/'boot/vmlinuz-linux')
        configure(root,*request[1:],password,espid,rootid)
        send('VERIFY')
        cmd('findmnt','-rn','-M',str(root/'boot'))
        require((root/'etc/veyra/installed').is_file() and (root/'boot/loader/entries/veyra.conf').is_file(), 'Installed state not complete')
    finally:
        os.sync()
        for mount in reversed(mounted):
            cmd('umount',str(mount))
        root.rmdir()
        os.close(rootfd)
        os.close(espfd)
    require(partitions(item)==(esp,rfs),'Installed target changed')
    cmd('e2fsck','-fn',rfs)
    cmd('fsck.fat','-n',esp)
    send('DONE')

def serve():
    live_gate()
    require(not SOCKET.exists(), 'Socket already exists')
    with socket.socket(socket.AF_UNIX) as srv:
        srv.bind(str(SOCKET))
        os.chown(SOCKET,0,1000)
        SOCKET.chmod(0o660)
        srv.listen(2)
        while True:
            conn,_ = srv.accept()
            with conn:
                conn.settimeout(15)
                uid = struct.unpack('3i',conn.getsockopt(socket.SOL_SOCKET,socket.SO_PEERCRED,12))[1]
                if uid != 1000:
                    continue
                with conn.makefile('rb') as stream:
                    def send(msg):
                        try:
                            conn.sendall((msg+'\n').encode())
                        except OSError:
                            # Once confirmed, complete even if UI disconnects.
                            pass
                    try:
                        line = stream.readline(1024)
                        require(line.endswith(b'\n'),'Incomplete request')
                        header = line.decode().strip()
                        if header == 'LIST':
                            item = inventory()
                            send('NONE' if item is None else f'DISK {item[0]} {item[3]} {token(item)}')
                            continue
                        count = header.split()[-1]
                        require(count.isdecimal() and int(count)<=256,'Invalid request')
                        password = stream.read(int(count))
                        req = validate_request(header,password)
                        item = inventory()
                        require(item is not None and token(item) == req[0], 'Disk missing, changed, or protected')
                        conn.settimeout(None)
                        install(item,req,password,send)
                        print('VEYRA_OFFLINE_INSTALL=complete',flush=True)
                    except (Refusal,OSError,ValueError,IndexError,UnicodeError,subprocess.SubprocessError) as e:
                        # No passwords, raw serial, paths or commands in errors.
                        msg = str(e) if isinstance(e,Refusal) else 'Installer preflight or I/O failed'
                        send('ERROR '+msg)
                        print('VEYRA_OFFLINE_INSTALL_ERROR='+msg,flush=True)
                    finally:
                        password = b''

if __name__ == '__main__':
    serve()
