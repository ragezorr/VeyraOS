#!/usr/bin/env python3
"""Boot an already-created disposable QA installed disk twice via UEFI.

The provided QCOW2 stays read-only through a fresh overlay. A second *writable*
virtual disk with sentinels must remain byte-identical. This tests installed
boot, NOT real installer erasure, and never passes through physical disks.
"""
import argparse, hashlib, json, os, re, shutil, socket, subprocess, tempfile, time
from pathlib import Path

ROOT=Path(__file__).resolve().parents[1]

def sha(path):
    with path.open('rb') as f: return hashlib.file_digest(f,'sha256').hexdigest()

def run(a):
    out=a.out.resolve()
    image=a.image.resolve()
    if not out.is_relative_to((ROOT/'target').resolve()) or out==(ROOT/'target').resolve():
        raise SystemExit('Use a fresh output directory inside target/')
    if not image.is_file() or not all(p.is_file() for p in (a.ovmf_code,a.ovmf_vars)):
        raise SystemExit('Missing QA image or firmware')
    if ',' in str(image) or ',' in str(out): raise SystemExit('Unsupported comma in path')
    out.mkdir(parents=True,exist_ok=False)
    prior=sha(image)
    overlay=out/'target-overlay.qcow2'
    witness=out/'witness.raw'
    with witness.open('xb') as f:
        f.truncate(128*1024*1024)
        for offset in (0,1024*1024,63*1024*1024,127*1024*1024):
            f.seek(offset);f.write(b'VEYRA UNRELATED DISK DO NOT MODIFY\n'+bytes(range(256))*8)
    witness_before=sha(witness)
    subprocess.run([str(a.qemu_img),'create','-f','qcow2','-F','qcow2','-b',str(image),str(overlay)],check=True)
    private_vars=out/'OVMF_VARS.private.fd'
    shutil.copyfile(a.ovmf_vars,private_vars)
    log=out/'serial.log'
    with tempfile.TemporaryDirectory(prefix='veyra-installed-qmp-') as td,(out/'qemu.log').open('w') as qlog:
        path=Path(td)/'qmp.sock'
        argv=[str(a.qemu)]
        if a.firmware: argv+=['-L',str(a.firmware)]
        argv+=['-machine','q35,accel=tcg','-cpu','max','-smp','2','-m',str(a.memory),
          '-nodefaults','-display','none','-nic','none',
          '-device','virtio-vga','-device','virtio-keyboard-pci','-device','virtio-mouse-pci',
          '-drive','if=pflash,format=raw,readonly=on,file='+str(a.ovmf_code),
          '-drive','if=pflash,format=raw,file='+str(private_vars),
          '-drive','if=none,id=target,format=qcow2,file='+str(overlay),
          '-device','virtio-blk-pci,drive=target,serial=VEYRA_QA_TARGET,bootindex=1',
          '-drive','if=none,id=witness,format=raw,file='+str(witness),
          '-device','virtio-blk-pci,drive=witness,serial=VEYRA_QA_WITNESS',
          '-serial','file:'+str(log),'-qmp','unix:'+str(path)+',server=on,wait=off']
        if a.terminal_qa or a.native_services_qa: argv+=['-device','virtio-tablet-pci']
        if a.native_services_qa: argv+=['-audiodev','none,id=qa_audio','-device','intel-hda','-device','hda-duplex,audiodev=qa_audio']
        proc=subprocess.Popen(argv,stdout=qlog,stderr=qlog,stdin=subprocess.DEVNULL)
        def read():return log.read_text(errors='replace') if log.exists() else ''
        def wait(pred,desc,timeout):
            end=time.monotonic()+timeout
            while time.monotonic()<end:
                text=read()
                if proc.poll() is not None: raise RuntimeError(desc+'\n'+text[-5000:])
                if pred(text):return text
                time.sleep(.25)
            raise TimeoutError(desc+'\n'+read()[-5000:])
        try:
            wait(lambda _:path.exists(),'QMP socket',20)
            with socket.socket(socket.AF_UNIX) as s:
                s.settimeout(20);s.connect(str(path))
                io=s.makefile('rw');io.readline()
                def qmp(command,args=None):
                    io.write(json.dumps({'execute':command,**({'arguments':args} if args else {})})+'\n');io.flush()
                    while True:
                        l=io.readline()
                        if not l:raise RuntimeError('QMP disconnected')
                        r=json.loads(l)
                        if 'error' in r:raise RuntimeError(r)
                        if 'return' in r:return r['return']
                def booted(t,count):
                    graphics = t.count('VEYRA_INSTALLED_ARTWORK=colloid-core-verified')>=count and t.count('desktop frame ready')>=count and t.count('dock glass gpu active')>=count
                    services = all(t.count(marker)>=count for marker in ('VEYRA_NATIVE_SESSION=ready','VEYRA_NATIVE_AUDIO=ready','VEYRA_NATIVE_AUDIO_SINK=ready'))
                    return graphics and (not a.native_services_qa or services)
                def capture(name):
                    f=out/(name+'.ppm')
                    qmp('screendump',{'filename':str(f)})
                    with f.open('rb') as g:
                        assert g.readline().strip()==b'P6'
                        dims=tuple(map(int,g.readline().split()));assert g.readline().strip()==b'255'
                        pixels=g.read();assert len(pixels)==dims[0]*dims[1]*3 and len(set(pixels))>10
                    return dims
                def send_keys(keys):
                    for key in keys:
                        qmp('send-key',{'keys':[{'type':'qcode','data':key}],'hold-time':80});time.sleep(.25)
                def sign_in(mark,number):
                    if a.password_login_qa:
                        wait(lambda t:'VEYRA_GREETER=ready' in t[mark:], 'Isolated password greeter',180)
                        time.sleep(1);capture(f'login-{number}-before')
                        assert 'desktop frame ready' not in read()[mark:]
                        if number==1:
                            send_keys([*"wrong","ret"])
                            wait(lambda t:'VEYRA_GREETER=auth-rejected' in t[mark:],"Wrong password rejected",60)
                            assert 'desktop frame ready' not in read()[mark:]
                            time.sleep(2)
                        send_keys([*"veyra","ret"])
                        wait(lambda t:'VEYRA_GREETER=authenticated' in t[mark:],"Real greetd/PAM success",60)
                    elif a.first_login:
                        wait(lambda t:'session secure frame screen=Login' in t[mark:] and 'ui=1 clients=0' in t[mark:], 'Passwordless first-login screen',180)
                        time.sleep(.5);capture(f'login-{number}-before')
                        send_keys(["tab","ret"])
                        wait(lambda t:'session screen Login->Desktop' in t[mark:],"Explicit passwordless sign-in",90)
                qmp('qmp_capabilities')
                sign_in(0,1)
                t=wait(lambda t:booted(t,1),'Installed disk first UEFI boot',300)
                time.sleep(1)
                dims=capture('01-installed-boot')
                # Firmware reset is in the isolated guest only. Verify reboot of
                # the same independent ESP/root. No attempt to reboot host.
                mark=len(read())
                if a.native_services_qa and not a.password_login_qa:
                    from native_power_vm_qa import controller
                    lock,power=controller(qmp,read,wait,dims)
                    lock();power('Sleep',False);power('Restart',False)
                    mark=power('Restart')
                else: qmp('system_reset')
                sign_in(mark,2)
                t=wait(lambda t:booted(t,2),'Installed disk second UEFI boot',300)
                time.sleep(1)
                assert capture('02-installed-reboot')==dims
                if a.native_services_qa and not a.password_login_qa: assert 'native power dispatch action=Restart' in read()[mark:]
                if a.terminal_qa:
                    from terminal_vm_qa import terminal_qa
                    terminal=terminal_qa(qmp,read,wait,capture,out,dims)
                    (out/'terminal-acceptance.json').write_text(json.dumps(terminal,indent=2))
                if a.password_login_qa:
                    time.sleep(2)
                    from native_power_vm_qa import controller
                    _,power=controller(qmp,read,wait,dims)
                    mark=power('Logout')
                    sign_in(mark,3)
                    wait(lambda t:'desktop frame ready' in t[mark:],'Authenticated desktop after logout',120)
                    qmp('quit')
                elif a.native_services_qa:
                    time.sleep(2)
                    lock,power=controller(qmp,read,wait,dims)
                    mark=power('Logout')
                    wait(lambda t:'session secure frame screen=Login' in t[mark:] and 'ui=1 clients=0' in t[mark:] and 'VEYRA_NATIVE_SESSION=ready' in t[mark:], 'Passwordless native logout creates a fresh login',120)
                    # The explicit keyboard focus/activation is not auto-login.
                    for key in ('tab','ret'):
                        qmp('send-key',{'keys':[{'type':'qcode','data':key}],'hold-time':80});time.sleep(.4)
                    wait(lambda t:'session screen Login->Desktop' in t[mark:] and 'desktop frame ready' in t[mark:], 'Explicit native sign-in',90)
                    lock,power=controller(qmp,read,wait,dims)
                    mark=power('Shutdown')
                    proc.wait(timeout=120)
                    assert proc.returncode==0 and 'native power dispatch action=Shutdown' in read()[mark:]
                    (out/'native-power-acceptance.json').write_text(json.dumps({'locked_without_clients':True,'cancel_preserved_session':True,'native_reboot':True,'native_shutdown':True,'real_passwordless_logout_and_login':True,'physical_host_actions':False},indent=2))
                else: qmp('quit')
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:proc.wait(timeout=10)
                except subprocess.TimeoutExpired:proc.kill();proc.wait()
    assert sha(image)==prior
    assert sha(witness)==witness_before
    record={'uefi_disk_boots':2,'resolution':dims,'original_qcow2_unchanged':True,
            'writable_witness_sha256_before':witness_before,'writable_witness_sha256_after':sha(witness),
            'network':False,'physical_disks':False,'dock_glass_active':True}
    (out/'acceptance.json').write_text(json.dumps(record,indent=2))
    print(json.dumps(record))

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--image',required=True,type=Path)
    p.add_argument('--out',required=True,type=Path)
    p.add_argument('--qemu',type=Path,default=Path('/usr/bin/qemu-system-x86_64'))
    p.add_argument('--qemu-img',type=Path,default=Path('/usr/bin/qemu-img'))
    p.add_argument('--firmware',type=Path)
    p.add_argument('--ovmf-code',required=True,type=Path)
    p.add_argument('--ovmf-vars',required=True,type=Path)
    p.add_argument('--memory',type=int,default=2200)
    p.add_argument('--terminal-qa',action='store_true')
    p.add_argument('--native-services-qa',action='store_true')
    p.add_argument('--first-login',action='store_true',help='Installed passwordless account requires explicit login')
    p.add_argument('--password-login-qa',action='store_true',help='Installed QA account with synthetic password')
    a=p.parse_args()
    if not 1024<=a.memory<=4096:p.error('memory must be 1024–4096 MiB')
    run(a)
