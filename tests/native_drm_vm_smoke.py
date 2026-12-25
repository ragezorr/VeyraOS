#!/usr/bin/env python3
"""Boot the diskless DRM fixture in an owned QEMU VM and assert real scanout.

No physical disks, GPU passthrough, network, or host input is used.
The fixture is deliberately not an installable ISO.
"""
import argparse, hashlib, json, shutil, socket, subprocess, tempfile, time
from pathlib import Path

ROOT=Path(__file__).resolve().parents[1]

def run(args):
    out=args.out.resolve()
    if not out.is_relative_to((ROOT/"target").resolve()) or out==(ROOT/"target").resolve():
        raise SystemExit("Use a fresh output directory inside target/")
    if args.iso:
        if args.kernel or args.initrd or not all(p and p.is_file() for p in (args.iso,args.ovmf_code,args.ovmf_vars)):
            raise SystemExit("ISO boot requires ISO + read-only OVMF code and OVMF vars template")
    elif not all(p and p.is_file() for p in (args.kernel,args.initrd)):
        raise SystemExit("Missing guest kernel or initramfs")
    out.mkdir(parents=True,exist_ok=False)
    log=out/"serial.log"
    if args.install_qa:
        assert args.iso and args.cursor_qa
        target=out/"new-target.qcow2"
        witnessraw=out/"witness-source.raw"
        witness=out/"protected-witness.qcow2"
        if args.legacy_install2:
            subprocess.run(["qemu-img","create","-f","qcow2",str(target),"24G"],check=True)
        else:
            targetraw=out/"selected-existing.raw"
            with targetraw.open("xb") as f:
                f.truncate(24*1024**3)
                f.seek(4*1024**2);f.write(b"OLD TARGET DATA"*512)
            subprocess.run(["sfdisk","--no-reread","--no-tell-kernel",str(targetraw)],
                input=b"label: gpt\nstart=2048,size=65536,type=linux\n",check=True)
            subprocess.run(["qemu-img","convert","-f","raw","-O","qcow2",str(targetraw),str(target)],check=True)
            targetraw.unlink()
        with witnessraw.open("xb") as f:
            f.truncate(24*1024**3)
            f.seek(4*1024**2);f.write(b"VEYRA PROTECTED WITNESS"*512)
        # Another eligible existing GPT is a witness: it must remain unchanged.
        subprocess.run(["sfdisk","--no-reread","--no-tell-kernel",str(witnessraw)],
            input=b"label: gpt\nstart=2048,size=65536,type=linux\n",check=True)
        subprocess.run(["qemu-img","convert","-f","raw","-O","qcow2",str(witnessraw),str(witness)],check=True)
        witnessraw.unlink()
        def sha(path):
            with path.open("rb") as f:return hashlib.file_digest(f,"sha256").hexdigest()
        witness_before=sha(witness)
    with tempfile.TemporaryDirectory(prefix="veyra-native-qmp-") as td, (out/"qemu.log").open("w") as qlog:
        path=Path(td)/"qmp.sock"
        command=[str(args.qemu)]
        if args.firmware:
            command+=["-L",str(args.firmware)]
        command+=["-machine","q35,accel=tcg","-cpu","max","-smp","2","-m",str(args.memory),
                  "-no-reboot","-nodefaults","-display","none","-nic","none",
                  "-device","virtio-vga","-device","virtio-keyboard-pci","-device","virtio-mouse-pci",
                  "-serial","file:"+str(log),"-qmp","unix:"+str(path)+",server=on,wait=off"]
        if args.cursor_qa:
            command+=["-device","virtio-tablet-pci"]
        if args.iso:
            if not args.legacy_install2:
                command += ["-audiodev", "none,id=qa_audio", "-device", "intel-hda", "-device", "hda-duplex,audiodev=qa_audio"]
            vars_file=out/"OVMF_VARS.private.fd"
            shutil.copyfile(args.ovmf_vars,vars_file)
            command+=["-drive","if=pflash,format=raw,readonly=on,file="+str(args.ovmf_code),
                      "-drive","if=pflash,format=raw,file="+str(vars_file),
                      ]
            if args.usb_live and not args.install_qa:
                command+=["-device","qemu-xhci","-drive","if=none,id=usbiso,format=raw,readonly=on,file="+str(args.iso),"-device","usb-storage,drive=usbiso,bootindex=1"]
            elif args.install_qa:
                # Actual hybrid ISO presented as USB storage, not a CD-ROM.
                command+=["-device","qemu-xhci",
                    "-drive","if=none,id=usbiso,format=raw,readonly=on,file="+str(args.iso),
                    "-device","usb-storage,drive=usbiso,bootindex=1",
                    "-drive","if=none,id=installtarget,format=qcow2,file="+str(target),
                    "-device","virtio-blk-pci,drive=installtarget,serial=VEYRA_OFFLINE_TARGET,bootindex=2",
                    "-drive","if=none,id=witness,format=qcow2,file="+str(witness),
                    "-device","virtio-blk-pci,drive=witness,serial=VEYRA_PROTECTED_WITNESS"]
            else:
                command+=["-cdrom",str(args.iso),"-boot","order=d"]
        else:
            command+=["-kernel",str(args.kernel),"-initrd",str(args.initrd),
                      "-append","console=ttyS0 console=tty1 rdinit=/init loglevel=4"]
        proc=subprocess.Popen(command,stdout=qlog,stderr=qlog,stdin=subprocess.DEVNULL)
        def read_log():
            return log.read_text(errors="replace") if log.exists() else ""
        def wait(pred,label,seconds):
            end=time.monotonic()+seconds
            while time.monotonic()<end:
                t=read_log()
                if proc.poll() is not None or "VEYRA_VM_EXIT=" in t:
                    raise RuntimeError(label+"\n"+t[-4000:])
                if pred(t): return t
                time.sleep(.2)
            raise TimeoutError(label+"\n"+read_log()[-4000:])
        def flip_after(t,label):
            where=t.rfind(label)
            return where>=0 and t.rfind("native DRM frame presented")>where
        try:
            wait(lambda _:path.exists(),"QMP socket",20)
            with socket.socket(socket.AF_UNIX) as s:
                s.settimeout(15);s.connect(str(path))
                f=s.makefile('rw');f.readline()
                def qmp(cmd,params=None):
                    f.write(json.dumps({"execute":cmd,**({"arguments":params} if params else {})})+"\n")
                    f.flush()
                    while True:
                        line=f.readline()
                        if not line: raise RuntimeError("QMP disconnected")
                        r=json.loads(line)
                        if "error" in r: raise RuntimeError(str(r))
                        if "return" in r: return r["return"]
                def capture(name):
                    dest=out/(name+".ppm")
                    qmp("screendump",{"filename":str(dest)})
                    # QEMU creates a P6 PPM; confirm frame dimensions and pixel data.
                    with dest.open("rb") as raw:
                        assert raw.readline().strip()==b"P6"
                        dim=tuple(map(int,raw.readline().split()))
                        assert raw.readline().strip()==b"255"
                        pixels=raw.read()
                    assert len(dim)==2 and min(dim)>0 and len(pixels)==dim[0]*dim[1]*3
                    assert len(set(pixels))>10
                    return dim,pixels
                qmp("qmp_capabilities")
                def ocr(name):
                    path=out/(name+".ppm")
                    qmp("screendump",{"filename":str(path)})
                    return subprocess.run(["tesseract",str(path),"stdout","--psm","6"],stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,text=True,timeout=5,check=False).stdout.lower()
                if args.boot_mode!="normal":
                    assert args.iso and not args.legacy_install2
                    end=time.monotonic()+45
                    while time.monotonic()<end:
                        words=ocr("00-boot-menu")
                        if "veyraos" in words and "verify" in words and "diagnostics" in words:break
                        time.sleep(.25)
                    else:raise AssertionError("Veyra boot menu not recognized")
                    choice={"check":1,"diagnostics":2,"splash":3}[args.boot_mode]
                    for key in ["home"]+["down"]*choice+["ret"]:
                        qmp("send-key",{"keys":[{"type":"qcode","data":key}],"hold-time":80});time.sleep(.15)
                    if args.boot_mode=="diagnostics":
                        end=time.monotonic()+300
                        while time.monotonic()<end:
                            words=ocr("01-diagnostics")
                            if "veyraos" in words and "hardware diagnostics" in words and "detected drives" in words:break
                            time.sleep(1)
                        else:raise AssertionError("Read-only diagnostic menu not displayed")
                        assert "VEYRA_INSTALL_WORKER=ready" not in read_log() and "installer step=Splash" not in read_log()
                        (out/"acceptance.json").write_text(json.dumps({"diagnostic_menu":True,"worker_not_started":True,"installer_not_started":True,"physical_disks":False},indent=2));qmp("quit");return
                    if args.boot_mode=="check":wait(lambda t:"Checksum is OK" in t,"Archiso checksum before boot",600)
                wait(lambda t:flip_after(t,"installer step=Splash"),"DRM scanout of installer splash",300 if args.iso else 180)
                if args.iso and not args.legacy_install2:
                    wait(lambda t:"VEYRA_INSTALL_WORKER=ready media=readonly cow=tmpfs" in t and "installer Live ready=true" in t,"Read-only USB and installer startup readiness",45)
                    wait(lambda t:"VEYRA_LIVE_NETWORK=ready" in t,"Live NetworkManager and scoped Wi-Fi permissions",30)
                    wait(lambda t:"VEYRA_NATIVE_SESSION=ready" in t and "VEYRA_NATIVE_AUDIO=ready" in t and "VEYRA_NATIVE_AUDIO_SINK=ready" in t,"Live active local session and emulated audio sink",45)
                time.sleep(.3)
                dim,splash=capture("01-splash")
                qmp("send-key",{"keys":[{"type":"qcode","data":"ret"}],"hold-time":100})
                wait(lambda t:flip_after(t,"installer step=Welcome"),"Keyboard changed wizard to Welcome",60)
                time.sleep(.3)
                dim2,welcome=capture("02-welcome")
                assert dim==dim2 and splash!=welcome
                before=read_log().count("native DRM frame presented")
                qmp("input-send-event",{"events":[{"type":"rel","data":{"axis":"x","value":180}},
                                                  {"type":"rel","data":{"axis":"y","value":100}}]})
                t=wait(lambda t:t.count("native DRM frame presented")>before,"Relative mouse move caused scanout",60)
                time.sleep(.3)
                dim3,pointer=capture("03-pointer")
                assert dim3==dim and pointer!=welcome
                if args.cursor_qa:
                    def move_abs(x,y):
                        before=read_log().count("native DRM frame presented")
                        qmp("input-send-event",{"events":[
                            {"type":"abs","data":{"axis":"x","value":round(x*32767/(dim[0]-1))}},
                            {"type":"abs","data":{"axis":"y","value":round(y*32767/(dim[1]-1))}}]})
                        wait(lambda t:t.count("native DRM frame presented")>before,"Absolute move changed native scanout",45)
                        time.sleep(2.5)
                    move_abs(855,420)
                    capture("04-arrow")
                    # No drag or disk operation. Hover only on the real
                    # bottom-right edge of the standard 740x548 app window.
                    move_abs(766,578)
                    wait(lambda t:flip_after(t,"native cursor shape=NwseResize"),"Presented diagonal resize cursor",45)
                    capture("05-resize")
                    def enter_step(name):
                        qmp("send-key",{"keys":[{"type":"qcode","data":"ret"}],"hold-time":100})
                        wait(lambda t:flip_after(t,"installer step="+name),"Account navigation "+name,45)
                    move_abs(855,420)
                    for step in ["Keyboard","KeyboardOffer","Region","Disk"]:
                        enter_step(step)
                    if args.iso and not args.install_qa and not args.legacy_install2:
                        t=wait(lambda t:"installer live inventory disks=" in t and "eligible=0 unavailable=false" in t,"Live disk inventory with no target",30)
                        qmp("send-key",{"keys":[{"type":"qcode","data":"ret"}],"hold-time":100})
                        time.sleep(2)
                        t=read_log()
                        assert "installer step=Account" not in t and "installer step=Installing" not in t
                        capture("06-no-disks")
                        (out/"cursor-acceptance.json").write_text(json.dumps({"arrow":True,"diagonal_resize":True,"wayland_named_text":False,"diskless_install_blocked":True,"raw_disks":False},indent=2))
                    else:
                        # Select the existing non-bootable test image row, then
                        # navigate only to the Account page. Never activate install.
                        def key_and_flip(key):
                            before=read_log().count("native DRM frame presented")
                            qmp("send-key",{"keys":[{"type":"qcode","data":key}],"hold-time":150})
                            wait(lambda t:t.count("native DRM frame presented")>before,
                                 "Keyboard action "+key,45)
                            time.sleep(2.0)
                        # Real inventory order: selected vda, other eligible vdb, Refresh, Back, Next.
                        keys=["tab","spc","tab","tab","tab","tab"] if args.install_qa and not args.legacy_install2 else ["tab","spc","tab","tab"]
                        for key in keys:
                            key_and_flip(key)
                        if args.install_qa and not args.legacy_install2:
                            assert "installer live inventory disks=3 eligible=2 unavailable=false" in read_log()
                            assert "installer selected disk=vda" in read_log()
                            assert "installer selected disk=vdb" not in read_log()
                        enter_step("Account")
                        move_abs(445,250)
                        t=wait(lambda t:"installer named cursor=Text" in t and flip_after(t,"native cursor shape=Text"),
                               "Presented I-beam from real Wayland cursor-shape request",45)
                        capture("06-text")
                        assert "installer step=Installing" not in t
                        if args.install_qa:
                            # Same wizard and real selection as a user; no root
                            # console, no test bypass, no preinstalled disk.
                            if args.password_qa:
                                # Known synthetic fixture, not a real credential.
                                for key in ("tab","tab","tab",*"veyra","tab",*"veyra"):
                                    key_and_flip(key)
                            enter_step("Review")
                            if not args.legacy_install2:
                                wait(lambda t:"installer preflight ready=true" in t,"Read-only preflight before erasure confirmation",700)
                                time.sleep(.4)
                            capture("07-review")
                            # Explicit target confirmation before install.
                            for key in ["tab","spc","tab","tab"]:
                                key_and_flip(key)
                            enter_step("Installing")
                            # The root service logs to journald, NOT serial.
                            # The real GUI receives DONE only after worker unmount
                            # and fsck; its non-fixture receipt is on serial.
                            receipt = ("installer verified: Receipt { gpt: true, efi: true, ext4: true, "
                                       "fixture: false, logical_bytes: 25769803776, allocated_bytes: 0 }")
                            t=wait(lambda t:receipt in t or "installer step=Failed" in t
                                   or "installer error:" in t,"Real offline installation receipt",1800)
                            if receipt not in t:
                                raise RuntimeError(t[-7000:])
                            phases=("Partition","Filesystems","Fixture","Verify") if args.legacy_install2 else ("Preflight","Partition","Filesystems","Copy","Configure","Verify")
                            for phase in phases:
                                assert "installer phase="+phase in t, phase
                            t=wait(lambda t:receipt in t and flip_after(t,"installer step=Done"),
                                   "Verified wizard success after actual receipt",90)
                            capture("08-installed")
                        (out/"cursor-acceptance.json").write_text(json.dumps({"arrow":True,"diagonal_resize":True,
                           "wayland_named_text":True,"raw_disks":False},indent=2))
                flips=[line for line in t.splitlines() if "native DRM frame presented" in line]
                assert len(flips)>=3
                if args.require_glass:
                    assert "dock glass gpu active" in t and "Dock glass unavailable during composition" not in t
                record={"resolution":dim,"flip_count":len(flips),"keyboard_welcome":True,
                        "relative_mouse_changed_pixels":True,"no_disks":not args.install_qa,"no_network":True,
                        "uefi_iso_boot":bool(args.iso),"dock_glass_active":"dock glass gpu active" in t}
                (out/"acceptance.json").write_text(json.dumps(record,indent=2))
                print(json.dumps(record))
                # Quit only our exact child, never a different VM.
                qmp("quit")
                if args.install_qa:
                    proc.wait(timeout=30)
                    assert sha(witness)==witness_before
                    record.update({"offline_gui_install":True,"worker_verified_receipt":True,"usb_boot":True,"witness_unchanged":True,
                                   "witness_sha256":witness_before,"selected_existing_disk_erased":not args.legacy_install2,"physical_disks":False})
                    (out/"acceptance.json").write_text(json.dumps(record,indent=2))
        finally:
            if proc.poll() is None:
                proc.terminate()
                try: proc.wait(timeout=10)
                except subprocess.TimeoutExpired: proc.kill();proc.wait()

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--kernel",type=Path)
    p.add_argument("--initrd",type=Path)
    p.add_argument("--iso",type=Path)
    p.add_argument("--usb-live",action="store_true",help="USB boot with no installation target")
    p.add_argument("--boot-mode",choices=("normal","check","diagnostics","splash"),default="normal")
    p.add_argument("--ovmf-code",type=Path)
    p.add_argument("--ovmf-vars",type=Path)
    p.add_argument("--require-glass",action="store_true")
    p.add_argument("--cursor-qa",action="store_true")
    p.add_argument("--install-qa",action="store_true")
    p.add_argument("--password-qa",action="store_true",help="Set a synthetic password in the actual installed account")
    p.add_argument("--legacy-install2",action="store_true",help="Only for the immutable historical install.2 artifact")
    p.add_argument("--out",type=Path,required=True)
    p.add_argument("--qemu",type=Path,default=Path("/usr/bin/qemu-system-x86_64"))
    p.add_argument("--firmware",type=Path)
    p.add_argument("--memory",type=int,default=2000)
    args=p.parse_args()
    if not 1024<=args.memory<=8192: p.error("memory must be 1024–8192 MiB")
    if args.password_qa and (not args.install_qa or args.legacy_install2 or not args.cursor_qa):p.error("password QA needs current real installer GUI")
    run(args)
