#!/usr/bin/python
"""Privileged offline installer, available only inside the Veyra Live boot.
Explicit whole-disk installation, UEFI, x86_64.
Only a selected, revalidated non-removable idle disk may be repartitioned.
USB, mounted devices, active storage stacks and unstable identities are protected.
"""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import platform
import selectors
import contextlib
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
MAX_DISKS = 64
LOG = Path('/run/veyra-install/install.log')
GIB = 1024**3
REQUIRED_COMMANDS = ('sfdisk','blkid','mkfs.fat','mkfs.ext4','e2fsck','fsck.fat','mount','umount','findmnt','arch-chroot','tar','zstd','sha256sum','udevadm','systemctl','systemd-inhibit','python')
LOCALES = {'en_US.UTF-8', 'ru_RU.UTF-8', 'uk_UA.UTF-8'}
ZONES = {'Europe/Kyiv', 'Europe/Warsaw', 'UTC'}
KEYS = {'us', 'ru', 'ua', 'pl', 'de', 'fr', 'es', 'it'}
CONSOLE_KEYS={'us':'us','ru':'ru','ua':'ua-utf','pl':'pl','de':'de','fr':'fr','es':'es','it':'it'}
ENV = {'PATH': '/usr/bin', 'LANG': 'C', 'LC_ALL': 'C', 'HOME': '/root'}
DISK_NAME = re.compile(r'(?:sd[a-z]+|vd[a-z]+|nvme[0-9]+n[0-9]+)\Z')
USERNAME = re.compile(r'[a-z][a-z0-9_-]{0,31}\Z')
HOSTNAME = re.compile(r'[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\Z')

class Refusal(Exception):
    pass

def require(ok, message):
    if not ok:
        raise Refusal(message)

def journal(message):
    # Only fixed stage/command/error strings; never arguments, output, SSIDs,
    # raw identity tokens or passwords. Best effort diagnostic, not a gate.
    try:
        fd=os.open(LOG,os.O_WRONLY|os.O_CREAT|os.O_APPEND|os.O_NOFOLLOW,0o644)
        try:
            os.fchmod(fd,0o644)
            os.write(fd,(time.strftime('%Y-%m-%dT%H:%M:%SZ',time.gmtime())+' '+message+'\n').encode())
        finally: os.close(fd)
    except OSError: pass

def cmd(*args, data=None, fd=(), allowed=(0,), capture=False, timeout=120):
    name=args[0]
    journal('start '+name)
    try:
        p = subprocess.run(['/usr/bin/' + name, *args[1:]], input=data,
            stdin=subprocess.DEVNULL if data is None else None, stdout=subprocess.PIPE,
            stderr=subprocess.PIPE, pass_fds=fd, env=ENV, check=False,timeout=timeout)
    except subprocess.TimeoutExpired:
        journal('timeout '+name)
        raise Refusal(f'{name} timed out; inspect installation log') from None
    journal(f'end {name} exit={p.returncode}')
    # Do not expose command output (particularly account operations) to logs.
    if p.returncode not in allowed:
        raise Refusal(f'{name} failed (exit {p.returncode})')
    return p if capture else None

@contextlib.contextmanager
def power_inhibitor():
    # systemd-inhibit starts this harmless pipe waiter only after acquiring
    # its inhibitor. Keep stdin open until all writes/checks have completed.
    # It cannot protect against a physical hard power cut.
    args=['/usr/bin/systemd-inhibit','--what=shutdown:sleep:handle-lid-switch:handle-power-key:handle-suspend-key:handle-hibernate-key',
          '--mode=block','--who=VeyraOS Installer','--why=Installing system; do not interrupt',
          '/usr/bin/python','-c','import sys;print("READY",flush=True);sys.stdin.buffer.read()']
    p=subprocess.Popen(args,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,env=ENV)
    try:
        with selectors.DefaultSelector() as sel:
            sel.register(p.stdout,selectors.EVENT_READ)
            require(bool(sel.select(8)) and p.stdout.readline(32)==b'READY\n' and p.poll() is None,'Could not inhibit sleep and shutdown')
        journal('power inhibitor acquired')
        yield p
    finally:
        if p.stdin: p.stdin.close()
        try: p.wait(timeout=8)
        except subprocess.TimeoutExpired:
            p.terminate()
            try:p.wait(timeout=3)
            except subprocess.TimeoutExpired:p.kill();p.wait()
        if p.stdout:p.stdout.close()
        journal('power inhibitor released')

def read(p):
    return p.read_text().strip()

def live_gate():
    require(os.geteuid() == 0 and platform.machine() == 'x86_64' and Path('/sys/firmware/efi').is_dir(), 'x86_64 UEFI Live boot required')
    args=read(Path('/proc/cmdline')).split()
    require(Path('/opt/veyra/LIVE-PREVIEW.txt').is_file() and 'archisobasedir=veyra' in args, 'Not a Veyra Live installation session')
    require('veyra.diagnostics=1' not in args,'Installation is disabled in diagnostic mode')
    require([a for a in args if a.startswith('copytoram=')]==['copytoram=n'], 'Reboot using normal Veyra Live (copytoram=n required)')
    require(not any(a.startswith(('cow_device=','cow_label=')) for a in args),'Persistent Live overlays are unsupported for installation')
    # Keep the original mounted-source protection, never infer its identity
    # from RAM content. A tmpfs overlay cannot be an additional writable disk.
    p=cmd('findmnt','-rn','-M','/run/archiso/bootmnt','-o','OPTIONS',capture=True,timeout=5)
    require('ro' in p.stdout.decode().strip().split(','),'Read-only Live medium required')
    p=cmd('findmnt','-rn','-M','/run/archiso/cowspace','-o','FSTYPE',capture=True,timeout=5)
    require(p.stdout.decode().strip()=='tmpfs','Live writable layer must be tmpfs')
    require(not Path('/etc/veyra/installed').exists(),'Installed system cannot run installer')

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

def snapshot(name, active, *, blank=False):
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
        require(read(child/'ro') == '0', 'Read-only device')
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
    diskseq = read(path/'diskseq')
    require(diskseq.isdecimal(), 'No stable disk insertion identity')
    ident = (name, str(path), read(path/'dev'), size, logical, physical, stable, diskseq)
    info = os.lstat('/dev/' + name)
    require(stat.S_ISBLK(info.st_mode) and f'{os.major(info.st_rdev)}:{os.minor(info.st_rdev)}' == ident[2], 'Device changed')
    return ident

def partition_layout(item):
    # Kernel start/size fields use 512-byte sectors, even for 4Kn devices.
    result = []
    for p in Path(item[1]).iterdir():
        if (p/'partition').is_file():
            result.append((int(read(p/'partition')), p.name, read(p/'dev'),
                           int(read(p/'start')), int(read(p/'size'))))
    require(len(result) <= 256, 'Unsupported partition count')
    return tuple(sorted(result))

def signature_digest(fd):
    p = cmd('blkid','-p','-o','export',f'/proc/self/fd/{fd}',fd=(fd,),allowed=(0,2,8),capture=True,timeout=8)
    # Bind even unknown/ambivalent signatures to the reviewed fingerprint;
    # no signature contents leave the worker. Exit 8 is ambiguous: refuse.
    require(p.returncode != 8, 'Ambiguous disk signatures')
    stable = b'\n'.join(line for line in p.stdout.splitlines() if not line.startswith(b'DEVNAME='))
    return (p.returncode, hashlib.sha256(stable).hexdigest())

def review_fingerprint(item, fd):
    layout = partition_layout(item)
    signature = signature_digest(fd)
    require(partition_layout(item) == layout, 'Disk layout changed during review')
    return token((item, layout, signature))

def display_model(path, name):
    for field in ('device/model','device/name'):
        try:
            value = read(path/field)
            # Untrusted firmware strings: printable, bounded, no control codes.
            value = ''.join(c for c in value if c.isprintable()).strip()[:60]
            if value:
                return value
        except (OSError, UnicodeError):
            pass
    return name

def protection_code(error):
    msg = str(error)
    if 'USB' in msg or 'removable' in msg: return 'usb'
    if 'Mounted' in msg or 'Active stack' in msg: return 'active'
    if 'capacity' in msg or 'geometry' in msg: return 'size'
    if 'identity' in msg: return 'identity'
    if 'Unsupported' in msg: return 'unsupported'
    if 'signature' in msg: return 'signature'
    return 'protected'

def inventory():
    active = active_devices()
    records = []
    for entry in sorted(SYS.iterdir()):
        if not re.fullmatch(r'(?:sd[a-z]+|vd[a-z]+|nvme[0-9]+n[0-9]+|mmcblk[0-9]+|xvd[a-z]+|hd[a-z]+)', entry.name):
            continue
        require(len(records) < MAX_DISKS, 'Too many disks to review safely')
        try:
            path = entry.resolve(strict=True)
            size = int(read(path/'size')) * 512
            count = sum((p/'partition').is_file() for p in path.iterdir())
            if size < 0 or count > 256: continue
            model = display_model(path, entry.name)
        except (OSError, ValueError, UnicodeError):
            continue
        item = None
        fingerprint = None
        reason = 'protected'
        try:
            if '/usb' in str(path) or read(path/'removable') != '0':
                raise Refusal('USB or removable device excluded')
            item = snapshot(entry.name, active)
            fd = os.open('/dev/'+entry.name, os.O_RDONLY|os.O_NOFOLLOW|os.O_NONBLOCK)
            try:
                info = os.fstat(fd)
                require(stat.S_ISBLK(info.st_mode) and f'{os.major(info.st_rdev)}:{os.minor(info.st_rdev)}' == item[2], 'Device changed')
                fingerprint = review_fingerprint(item, fd)
                count = len(partition_layout(item))
                require(snapshot(entry.name, active_devices()) == item and review_fingerprint(item, fd) == fingerprint, 'Device changed during review')
                reason = 'ready'
            finally:
                os.close(fd)
        except (OSError, ValueError, UnicodeError, Refusal) as e:
            item = None
            fingerprint = None
            reason = protection_code(e)
        records.append((entry.name,size,count,model,reason,item,fingerprint))
    return records

def partition_summary(item):
    # Bounded read-only signature checks on the explicitly selected disk.
    # Never mount old volumes or infer OS names from arbitrary file contents.
    records=partition_layout(item)
    if not records: return 'empty'
    summary=[]
    for number,name,dev,start,sectors in records[:3]:
        fs_type='unknown'
        try:
            fd=os.open('/dev/'+name,os.O_RDONLY|os.O_NOFOLLOW|os.O_NONBLOCK)
            try:
                info=os.fstat(fd)
                require(stat.S_ISBLK(info.st_mode) and f'{os.major(info.st_rdev)}:{os.minor(info.st_rdev)}'==dev,'Partition identity changed')
                p=cmd('blkid','-p','-s','TYPE','-o','value',f'/proc/self/fd/{fd}',fd=(fd,),allowed=(0,2,8),capture=True,timeout=5)
                detected=p.stdout.decode().strip()
                if p.returncode==0 and re.fullmatch('[a-zA-Z0-9_+-]{1,20}',detected):fs_type=detected
            finally:os.close(fd)
        except (OSError,ValueError,UnicodeError,Refusal): pass
        size=sectors*512
        amount=f'{size/1024**3:.1f} GiB' if size>=1024**3 else f'{size/1024**2:.0f} MiB'
        summary.append(f'{number}: {fs_type} {amount}')
    if len(records)>3:summary.append(f'+{len(records)-3}')
    return ' · '.join(summary)

def reviewed_item(fingerprint):
    matching = [r[5] for r in inventory() if r[4] == 'ready' and r[6] == fingerprint]
    require(len(matching) == 1 and matching[0] is not None, 'Disk missing, changed, or protected')
    return matching[0]

def token(item):
    return hashlib.sha256(repr(item).encode()).hexdigest()

def validate_request(header, password):
    parts = header.split()
    require(len(parts) in (9,10) and parts[0] == 'ERASE_INSTALL' and parts[2] == 'CONFIRM_ALL_DATA', 'Malformed request')
    _, fingerprint, _, user, host, locale, zone, keys = parts[:8]
    login_key=parts[8] if len(parts)==10 else keys.split(',')[0]
    count=parts[-1]
    require(re.fullmatch('[0-9a-f]{64}', fingerprint), 'Invalid disk selection')
    require(USERNAME.fullmatch(user) and user not in {'root','daemon','bin','sys','nobody','wheel','admin','seatd','systemd','dbus'}, 'Invalid or reserved username')
    # "veyra" is the wizard default; it is allowed in the independent payload.
    require(HOSTNAME.fullmatch(host) and locale in LOCALES and zone in ZONES, 'Invalid settings')
    layouts = keys.split(',')
    require(1 <= len(layouts) <= 4 and set(layouts) <= KEYS and len(set(layouts)) == len(layouts), 'Invalid layouts')
    require(login_key in layouts,'Invalid login keyboard')
    require(count.isdecimal() and int(count) == len(password) <= 256, 'Invalid password length')
    text = password.decode('utf-8')
    require(not any(ord(c) < 32 or 127 <= ord(c) <= 159 for c in text), 'Invalid password')
    return fingerprint, user, host, locale, zone, keys, login_key

def checked_manifest(manifest):
    require(isinstance(manifest,dict) and manifest.get('schema') == 2 and manifest.get('architecture') == 'x86_64' and
        manifest.get('kind') == 'installed-rootfs' and manifest.get('repo') == 'ragezorr/VeyraOS' and
        manifest.get('file') == 'veyra-installed-rootfs.tar.zst' and manifest.get('configured_user') is False and
        manifest.get('live_account') is False and type(manifest.get('expanded_bytes')) is int and
        0 < manifest['expanded_bytes'] < 256*GIB and manifest.get('minimum_disk_bytes') == MIN and
        type(manifest.get('bytes')) is int and manifest['bytes'] > 0 and
        isinstance(manifest.get('commit'),str) and re.fullmatch('[0-9a-f]{40}',manifest['commit']) and
        isinstance(manifest.get('sha256'),str) and re.fullmatch('[0-9a-f]{64}',manifest['sha256']), 'Invalid payload manifest')
    names=manifest.get('reserved_accounts')
    require(isinstance(names,list) and len(names)<=4096 and all(isinstance(n,str) and 0<len(n)<=64 and '\x00' not in n for n in names), 'Invalid payload account inventory')
    require('root' in names, 'Incomplete payload account inventory')
    return manifest

def verified_payload():
    manifest = checked_manifest(json.loads((PAYLOAD/'install-payload.json').read_text()))
    archive = PAYLOAD/'veyra-installed-rootfs.tar.zst'
    require(archive.stat().st_size == manifest['bytes'], 'Payload size mismatch')
    require(manifest['commit'] in read(Path('/opt/veyra/LIVE-PREVIEW.txt')), 'Payload/Live source mismatch')
    actual=cmd('sha256sum',str(archive),capture=True,timeout=300).stdout.decode().split()[0]
    require(actual == manifest['sha256'], 'Payload checksum failed')
    cmd('zstd','-t',str(archive),timeout=300)
    return archive,manifest

def check_plan(item, request, manifest):
    require(request[1] not in manifest['reserved_accounts'], 'Account name already reserved by system packages')
    # Expanded bytes plus ESP, filesystem metadata/headroom, package cache and
    # future changes. Never size solely from the compressed archive.
    needed=max(MIN, manifest['expanded_bytes'] + max(2*GIB,manifest['expanded_bytes']//5) + 2*GIB)
    require(item[3]>=needed, 'Insufficient capacity for expanded system and reserve')
    return needed

def ready_check():
    live_gate()
    for name in REQUIRED_COMMANDS:
        require(os.access('/usr/bin/'+name,os.X_OK),'Missing installer command: '+name)
    manifest=checked_manifest(json.loads((PAYLOAD/'install-payload.json').read_text()))
    archive=PAYLOAD/manifest['file']
    require(archive.is_file() and archive.stat().st_size==manifest['bytes'],'Payload missing or size mismatch')
    require(manifest['commit'] in read(Path('/opt/veyra/LIVE-PREVIEW.txt')),'Payload/Live source mismatch')
    # Full hash and zstd test still precede every final installation.

def notify_ready():
    address=os.environ.get('NOTIFY_SOCKET')
    if address:
        if address.startswith('@'):address='\0'+address[1:]
        with socket.socket(socket.AF_UNIX,socket.SOCK_DGRAM) as sock:
            sock.settimeout(2);sock.connect(address);sock.sendall(b'READY=1\nSTATUS=Installer socket ready; read-only Live medium verified')
    print('VEYRA_INSTALL_WORKER=ready media=readonly cow=tmpfs',flush=True)

def preflight(item,request):
    live_gate()
    for name in REQUIRED_COMMANDS:
        require(os.access('/usr/bin/'+name,os.X_OK), 'Missing installer command: '+name)
    require(not Path('/run/veyra-install/root').exists(), 'Previous installation mount needs attention')
    mem=re.search(r'^MemTotal:\s+(\d+) kB$',read(Path('/proc/meminfo')),re.M)
    require(mem is not None and int(mem[1])>=1024*1024,'At least 1 GiB total RAM required')
    secure=Path('/sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c')
    if secure.is_file():
        raw=secure.read_bytes();require(len(raw)>=5 and raw[4]==0,'Secure Boot is active; unsigned Veyra boot chain unsupported')
    for supply in Path('/sys/class/power_supply').glob('*'):
        try:
            if read(supply/'type')=='Battery' and read(supply/'status')=='Discharging':
                require(int(read(supply/'capacity'))>10,'Connect AC power before installation (battery critically low)')
        except (OSError,ValueError): pass
    archive,manifest=verified_payload()
    check_plan(item,request,manifest)
    require(reviewed_item(request[0]) == item, 'Disk selection changed')
    return archive

def validate_check(header):
    parts=header.split()
    require(len(parts)==8 and parts[0]=='CHECK4','Malformed preflight request')
    return validate_request('ERASE_INSTALL '+parts[1]+' CONFIRM_ALL_DATA '+' '.join(parts[2:])+' 0',b'')

def matching_fd(item, writable, fingerprint):
    require(snapshot(item[0],active_devices()) == item, 'Disk changed; select again')
    fd = os.open('/dev/'+item[0], (os.O_RDWR|os.O_EXCL if writable else os.O_RDONLY)|os.O_NOFOLLOW)
    try:
        st = os.fstat(fd)
        require(stat.S_ISBLK(st.st_mode) and f'{os.major(st.st_rdev)}:{os.minor(st.st_rdev)}' == item[2], 'Device changed')
        require(snapshot(item[0],active_devices()) == item, 'Disk changed during open')
        require(review_fingerprint(item, fd) == fingerprint, 'Disk layout or signature changed; select again')
        return fd
    except BaseException:
        os.close(fd)
        raise

def partition_disk(item, fingerprint, before_write=lambda:None):
    fd = matching_fd(item, True, fingerprint)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX|fcntl.LOCK_NB)
        require(snapshot(item[0],active_devices()) == item and review_fingerprint(item,fd) == fingerprint, 'Disk changed before erase')
        sectors = item[3] // item[4]
        align = 1024**2 // item[4]
        esp = 1024**3 // item[4]
        root = align + esp
        end = sectors // align * align - align
        script = (f'label: gpt\nunit: sectors\nstart={align},size={esp},type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B,name="VEYRA-EFI"\n'
            f'start={root},size={end-root},type=0FC63DAF-8483-4772-8E79-3D69D8477DE4,name="VEYRA-ROOT"\n').encode()
        # Operate through the pinned open block device, never a user-supplied path.
        before_write()
        cmd('sfdisk','--no-reread','--no-tell-kernel','--wipe','always','--wipe-partitions','always',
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
    layout = partition_layout(item)
    sectors = item[3] // item[4]
    align = 1024**2 // item[4]
    esp = 1024**3 // item[4]
    root = align + esp
    end = sectors // align * align - align
    units = item[4] // 512
    require([(r[0],r[3],r[4]) for r in layout] == [(1,align*units,esp*units),(2,root*units,(end-root)*units)], 'Unexpected partition geometry')
    return found[1],found[2]

def partition_fd(item, index, exclusive=False):
    paths = partitions(item)
    path = paths[index-1]
    fd = os.open(path, os.O_RDWR|os.O_NOFOLLOW|(os.O_EXCL if exclusive else 0))
    try:
        info=os.fstat(fd)
        require(stat.S_ISBLK(info.st_mode) and read(Path(item[1])/Path(path).name/'dev') ==
                f'{os.major(info.st_rdev)}:{os.minor(info.st_rdev)}', 'Partition changed')
        require(partitions(item) == paths, 'Partition changed during open')
        return fd
    except BaseException:
        os.close(fd)
        raise

def write(root, relative, text, mode=0o644):
    p = root/relative
    p.parent.mkdir(parents=True,exist_ok=True)
    p.write_text(text)
    p.chmod(mode)

def installed_network_rule(user):
    # Passwordless service opens a real local PAM/logind session. Limit the
    # rule to the exact locked user on the active physical seat and only
    # that account's own NetworkManager connection profiles.
    require(USERNAME.fullmatch(user), 'Invalid installed network user')
    return '''polkit.addRule(function(action, subject) {
    if (subject.user !== %s || subject.local !== true || subject.active !== true ||
        subject.seat !== "seat0" || !subject.session) return;
    switch (action.id) {
        case "org.freedesktop.NetworkManager.enable-disable-wifi":
        case "org.freedesktop.NetworkManager.wifi.scan":
        case "org.freedesktop.NetworkManager.network-control":
        case "org.freedesktop.NetworkManager.settings.modify.own":
            return polkit.Result.YES;
    }
});
''' % json.dumps(user)

def configure(root, user, host, locale, zone, keys, login_key, password, espid, rootid):
    ch = lambda *args, **kw: cmd('arch-chroot',str(root),*args,**kw)
    write(root,'etc/fstab',f'UUID={rootid} / ext4 defaults 0 1\nUUID={espid} /boot vfat umask=0077 0 2\n')
    write(root,'etc/hostname',host+'\n')
    write(root,'etc/locale.conf','LANG='+locale+'\n')
    write(root,'etc/vconsole.conf','KEYMAP='+CONSOLE_KEYS[login_key]+'\n')
    (root/'etc/localtime').unlink(missing_ok=True)
    (root/'etc/localtime').symlink_to('/usr/share/zoneinfo/'+zone)
    ch('useradd','--create-home','--user-group','--uid','1000','--shell','/usr/bin/bash',user)
    home = root/'home'/user
    home.chmod(0o700)
    write(root,f'home/{user}/.config/veyra/input-sources',f'VEYRA-INPUT-SOURCES-1\nsources={keys}\nshow-indicator=1\nalt-shift=0\n',0o600)
    for p in [home/'.config',home/'.config/veyra']:
        p.chmod(0o700)
        os.chown(p,1000,1000)
    os.chown(home/'.config/veyra/input-sources',1000,1000)
    write(root,'etc/systemd/system/veyra-seatd.service',f'''[Unit]
Description=Veyra seat manager
After=systemd-udev-trigger.service plymouth-quit.service
Wants=plymouth-quit.service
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
        # Dedicated pre-login user and cage own the screen until real PAM
        # authentication succeeds. No user home, desktop or client before it.
        ordered=[login_key]+[x for x in keys.split(',') if x!=login_key]
        write(root,'etc/veyra/greeter.conf',user+'\n'+','.join(ordered)+'\n')
        write(root,'etc/greetd/config.toml','''[terminal]
vt = 1
switch = true
[general]
source_profile = false
[default_session]
command = "/opt/veyra/bin/veyra-greeter-session"
user = "veyra-greeter"
''')
        write(root,'etc/systemd/system/greetd.service.d/veyra.conf',f'''[Unit]
Requires=veyra-seatd.service
After=veyra-seatd.service systemd-user-sessions.service systemd-logind.service NetworkManager.service plymouth-quit.service
Wants=NetworkManager.service plymouth-quit.service bluetooth.service udisks2.service
Conflicts=getty@tty1.service
[Service]
Environment=LANG={locale}
StandardOutput=journal+console
StandardError=journal+console
Restart=on-failure
RestartSec=3s
''')
        (root/'etc/systemd/system/getty@tty1.service').symlink_to('/dev/null')
        cmd('systemctl','--root='+str(root),'enable','greetd.service')
        cmd('systemctl','--root='+str(root),'set-default','graphical.target')
    else:
        ch('passwd','-l',user)
        # Explicit passwordless local session; no sudo, no network login.
        write(root,'etc/polkit-1/rules.d/49-veyra-installed-network.rules',installed_network_rule(user))
        write(root,'etc/systemd/system/veyra-installed.service',f'''[Unit]
Description=Veyra passwordless local desktop
Requires=veyra-seatd.service
After=veyra-seatd.service systemd-logind.service systemd-user-sessions.service NetworkManager.service
Wants=NetworkManager.service systemd-logind.service bluetooth.service udisks2.service
Conflicts=getty@tty1.service
[Service]
User={user}
Group={user}
WorkingDirectory=/home/{user}
PAMName=veyra-local
RuntimeDirectory=veyra-native-return
RuntimeDirectoryMode=0700
RuntimeDirectoryPreserve=restart
Environment=HOME=/home/{user}
Environment=USER={user}
Environment=LOGNAME={user}
Environment=LANG={locale}
Environment=XDG_SESSION_TYPE=wayland
Environment=XDG_SESSION_CLASS=user
Environment=XDG_SEAT=seat0
Environment=XDG_VTNR=1
TTYPath=/dev/tty1
StandardInput=tty-force
StandardOutput=journal+console
StandardError=journal+console
TTYReset=yes
TTYVHangup=yes
ExecStart=/opt/veyra/bin/veyra-session
Restart=no
SuccessExitStatus=76
RestartForceExitStatus=76
RestartSec=1s
NoNewPrivileges=true
[Install]
WantedBy=multi-user.target
''')
        (root/'etc/systemd/system/getty@tty1.service').symlink_to('/dev/null')
        cmd('systemctl','--root='+str(root),'enable','veyra-installed.service')
    cmd('systemctl','--root='+str(root),'enable','veyra-seatd.service','NetworkManager.service','bluetooth.service','udisks2.service','systemd-boot-update.service')
    write(root,'etc/veyra/native-session',('password' if password else 'passwordless')+':'+user+'\n')
    write(root,'etc/veyra/installed','1\n')
    # Unique keyring in installed root, never a copied builder private key.
    ch('pacman-key','--init')
    ch('pacman-key','--populate','archlinux',timeout=300)
    ch('pacman','-Dk')
    # EFI has already been mounted at /boot AFTER the archive was extracted.
    ch('mkinitcpio','-P',timeout=900)
    boot = root/'boot'
    (boot/'EFI/BOOT').mkdir(parents=True,exist_ok=True)
    import shutil
    (boot/'EFI/systemd').mkdir(parents=True,exist_ok=True)
    shutil.copyfile(root/'usr/lib/systemd/boot/efi/systemd-bootx64.efi',boot/'EFI/systemd/systemd-bootx64.efi')
    shutil.copyfile(boot/'EFI/systemd/systemd-bootx64.efi',boot/'EFI/BOOT/BOOTX64.EFI')
    write(root,'boot/loader/loader.conf','default veyra.conf\ntimeout 2\neditor no\n')
    write(root,'boot/loader/entries/veyra.conf',f'title VeyraOS\nlinux /vmlinuz-linux\ninitrd /initramfs-linux.img\noptions root=UUID={rootid} rw console=tty1 console=ttyS0,115200n8 plymouth.enable=0 disablehooks=plymouth\n')
    write(root,'boot/loader/entries/veyra-splash.conf',f'title VeyraOS (graphical boot logo preview)\nlinux /vmlinuz-linux\ninitrd /initramfs-linux.img\noptions root=UUID={rootid} rw console=tty1 console=ttyS0,115200n8 quiet splash\n')
    for name in ('vmlinuz-linux','initramfs-linux.img','EFI/BOOT/BOOTX64.EFI'):
        require((boot/name).stat().st_size > 0, 'Missing boot artifact')
    os.sync()

def register_efi_entry(item,esp):
    # Optional firmware registration, after successful installation and fsck.
    # Never reorder/delete/replace existing EFI entries, or set BootNext.
    try:
        require(partitions(item)[0]==esp,'Selected EFI partition changed')
        guid=cmd('blkid','-s','PARTUUID','-o','value',esp,capture=True,timeout=10).stdout.decode().strip().lower()
        require(str(uuid.UUID(guid))==guid,'Invalid EFI partition identity')
        label='VeyraOS '+guid[:8]
        loader=r'\EFI\systemd\systemd-bootx64.efi'
        def get_entries():return cmd('efibootmgr','-v',capture=True,timeout=10).stdout.decode(errors='replace').lower()
        def matches(entries):return any(label.lower() in line and guid in line and loader.lower() in line for line in entries.splitlines() if re.match(r'^boot[0-9a-f]{4}\*?\s',line))
        entries=get_entries()
        if not matches(entries):
            require(partitions(item)[0]==esp,'Selected EFI partition changed')
            cmd('efibootmgr','--create-only','--disk','/dev/'+item[0],'--part','1','--label',label,'--loader',loader,timeout=20)
            require(matches(get_entries()),'EFI entry readback unavailable')
        journal('EFI entry registered; firmware boot order untouched')
        return True
    except (Refusal,OSError,ValueError,UnicodeError):
        journal('EFI entry unavailable; verified fallback EFI/BOOT retained')
        return False

def install(item, request, password, send, before_write):
    send('PREFLIGHT')
    archive=preflight(item,request)
    with power_inhibitor() as inhibitor:
        def guarded_write():
            require(inhibitor.poll() is None,'Power protection lost before erase')
            before_write()
        require(inhibitor.poll() is None,'Power protection lost before erase')
        install_protected(item,request,password,send,guarded_write,archive)
    send('DONE')

def install_protected(item,request,password,send,before_write,archive):
    send('PARTITION')
    esp, rfs = partition_disk(item, request[0],before_write)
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
    rootfd=espfd=None
    try:
        rootfd=partition_fd(item,2)
        espfd=partition_fd(item,1)
        cmd('mount','--no-canonicalize',f'/proc/self/fd/{rootfd}',str(root),fd=(rootfd,)); mounted.append(root)
        send('COPY')
        cmd('tar','--zstd','--numeric-owner','--acls','--xattrs','--xattrs-include=*','-xpf',str(archive),'-C',str(root),timeout=1800)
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
        send('CONFIGURE')
        configure(root,*request[1:],password,espid,rootid)
        if LOG.is_file():
            journal('installed configuration ready; final filesystem checks follow unmount')
            shutil.copyfile(LOG,root/'var/log/veyra-install.log')
            (root/'var/log/veyra-install.log').chmod(0o644)
        send('VERIFY')
        cmd('findmnt','-rn','-M',str(root/'boot'))
        require((root/'etc/veyra/installed').is_file() and (root/'boot/loader/entries/veyra.conf').is_file(), 'Installed state not complete')
    finally:
        cleanup_failed=False
        try:
            os.sync()
            # Include a mount that succeeded immediately before a timeout.
            for mount in [root/'boot', root]:
                probe=cmd('findmnt','-rn','-M',str(mount),allowed=(0,1),capture=True,timeout=10)
                if probe.returncode==0:
                    try:cmd('umount',str(mount),timeout=60)
                    except (Refusal,OSError):cleanup_failed=True
            if not cleanup_failed:root.rmdir()
        finally:
            for fd in (rootfd,espfd):
                if fd is not None:os.close(fd)
        require(not cleanup_failed,'Installation mounts could not be safely released; restart Live before retrying')
    require(partitions(item)==(esp,rfs),'Installed target changed')
    cmd('e2fsck','-fn',rfs,timeout=900)
    cmd('fsck.fat','-n',esp,timeout=300)
    send('EFI_ENTRY' if register_efi_entry(item,esp) else 'EFI_FALLBACK')

def peer_allowed(pid, uid):
    # This worker now has authority to erase an explicitly selected existing
    # disk. Do not expose that authority to arbitrary terminal processes.
    if uid != 1000 or pid <= 0:
        return False
    try:
        expected = Path('/opt/veyra/bin/veyra-installer')
        image = Path('/proc')/str(pid)/'exe'
        original = expected.lstat()
        actual = image.stat()
        return (image.readlink() == expected and stat.S_ISREG(original.st_mode)
                and original.st_uid == 0 and not original.st_mode & 0o022
                and (original.st_dev, original.st_ino) == (actual.st_dev, actual.st_ino))
    except (OSError, ValueError):
        return False

def serve():
    ready_check()
    require(not SOCKET.exists(), 'Socket already exists')
    with socket.socket(socket.AF_UNIX) as srv:
        srv.bind(str(SOCKET))
        os.chown(SOCKET,0,1000)
        SOCKET.chmod(0o660)
        srv.listen(2)
        notify_ready()
        while True:
            conn,_ = srv.accept()
            with conn:
                conn.settimeout(15)
                pid, uid, _ = struct.unpack('3i',conn.getsockopt(socket.SOL_SOCKET,socket.SO_PEERCRED,12))
                if not peer_allowed(pid, uid):
                    continue
                with conn.makefile('rb') as stream:
                    changed=False
                    def send(msg):
                        journal('stage '+msg if msg in {'PREFLIGHT','PARTITION','WRITE_BEGIN','FILESYSTEMS','COPY','CONFIGURE','VERIFY','DONE'} else 'response')
                        try:
                            conn.sendall((msg+'\n').encode())
                        except OSError:
                            # Once confirmed, complete even if UI disconnects.
                            pass
                    def before_write():
                        nonlocal changed
                        changed=True
                        send('WRITE_BEGIN')
                    try:
                        line = stream.readline(1024)
                        require(line.endswith(b'\n'),'Incomplete request')
                        header = line.decode().strip()
                        if header == 'READY5':
                            ready_check();send('READY');continue
                        if header == 'LIST2':
                            for name,size,count,model,reason,item,fingerprint in inventory():
                                send(f'DISK {name} {size} {count} {reason} {model.encode().hex()} {fingerprint or "-"}')
                            send('END')
                            continue
                        if header.startswith('CHECK4 '):
                            req=validate_check(header)
                            conn.settimeout(None)
                            target=reviewed_item(req[0]);preflight(target,req)
                            details=partition_summary(target)
                            require(reviewed_item(req[0])==target,'Disk changed after preflight')
                            send('CHECK_OK '+details.encode().hex())
                            continue
                        count = header.split()[-1]
                        require(count.isdecimal() and int(count)<=256,'Invalid request')
                        password = stream.read(int(count))
                        req = validate_request(header,password)
                        item = reviewed_item(req[0])
                        conn.settimeout(None)
                        install(item,req,password,send,before_write)
                        print('VEYRA_OFFLINE_INSTALL=complete',flush=True)
                    except (Refusal,OSError,ValueError,IndexError,UnicodeError,subprocess.SubprocessError) as e:
                        # No passwords, raw serial, paths or commands in errors.
                        msg = str(e) if isinstance(e,Refusal) else 'Installer preflight or I/O failed'
                        send('ERROR '+('CHANGED ' if changed else 'SAFE ')+msg)
                        journal(('changed ' if changed else 'safe ')+msg)
                        print('VEYRA_OFFLINE_INSTALL_ERROR='+msg,flush=True)
                    finally:
                        password = b''

if __name__ == '__main__':
    try:serve()
    except (Refusal,OSError,ValueError,UnicodeError,TypeError) as err:
        reason=str(err) if isinstance(err,Refusal) else 'Live service initialization failed'
        journal('startup '+reason);print('VEYRA_INSTALL_WORKER=unavailable '+reason,flush=True);raise SystemExit(1)
