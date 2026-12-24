#!/usr/bin/env python3
"""Boot an already-created disposable QA installed disk twice via UEFI.

The provided QCOW2 stays read-only through a fresh overlay. A second *writable*
virtual disk with sentinels must remain byte-identical. This tests installed
boot, NOT real installer erasure, and never passes through physical disks.
"""
import argparse, hashlib, json, os, shutil, socket, subprocess, tempfile, time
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
        if a.terminal_qa: argv+=['-device','virtio-tablet-pci']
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
                    return t.count('VEYRA_INSTALLED_ARTWORK=colloid-core-verified')>=count and t.count('desktop frame ready')>=count and t.count('dock glass gpu active')>=count
                def capture(name):
                    f=out/(name+'.ppm')
                    qmp('screendump',{'filename':str(f)})
                    with f.open('rb') as g:
                        assert g.readline().strip()==b'P6'
                        dims=tuple(map(int,g.readline().split()));assert g.readline().strip()==b'255'
                        pixels=g.read();assert len(pixels)==dims[0]*dims[1]*3 and len(set(pixels))>10
                    return dims
                qmp('qmp_capabilities')
                t=wait(lambda t:booted(t,1),'Installed disk first UEFI boot',300)
                time.sleep(1)
                dims=capture('01-installed-boot')
                # Firmware reset is in the isolated guest only. Verify reboot of
                # the same independent ESP/root. No attempt to reboot host.
                qmp('system_reset')
                t=wait(lambda t:booted(t,2),'Installed disk second UEFI boot',300)
                time.sleep(1)
                assert capture('02-installed-reboot')==dims
                if a.terminal_qa:
                    from terminal_vm_qa import terminal_qa
                    terminal=terminal_qa(qmp,read,wait,capture,out,dims)
                    (out/'terminal-acceptance.json').write_text(json.dumps(terminal,indent=2))
                qmp('quit')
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
    a=p.parse_args()
    if not 1024<=a.memory<=4096:p.error('memory must be 1024–4096 MiB')
    run(a)
