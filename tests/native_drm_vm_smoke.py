#!/usr/bin/env python3
"""Boot the diskless DRM fixture in an owned QEMU VM and assert real scanout.

No physical disks, GPU passthrough, network, or host input is used.
The fixture is deliberately not an installable ISO.
"""
import argparse, json, socket, subprocess, tempfile, time
from pathlib import Path

ROOT=Path(__file__).resolve().parents[1]

def run(args):
    out=args.out.resolve()
    if not out.is_relative_to((ROOT/"target").resolve()) or out==(ROOT/"target").resolve():
        raise SystemExit("Use a fresh output directory inside target/")
    if not args.kernel.is_file() or not args.initrd.is_file():
        raise SystemExit("Missing guest kernel or initramfs")
    out.mkdir(parents=True,exist_ok=False)
    log=out/"serial.log"
    with tempfile.TemporaryDirectory(prefix="veyra-native-qmp-") as td, (out/"qemu.log").open("w") as qlog:
        path=Path(td)/"qmp.sock"
        command=[str(args.qemu)]
        if args.firmware:
            command+=["-L",str(args.firmware)]
        command+=["-machine","q35,accel=tcg","-cpu","max","-smp","2","-m",str(args.memory),
                  "-no-reboot","-nodefaults","-display","none","-nic","none",
                  "-device","virtio-vga","-device","virtio-keyboard-pci","-device","virtio-mouse-pci",
                  "-kernel",str(args.kernel),"-initrd",str(args.initrd),
                  "-append","console=ttyS0 console=tty1 rdinit=/init loglevel=4",
                  "-serial","file:"+str(log),"-qmp","unix:"+str(path)+",server=on,wait=off"]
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
                wait(lambda t:flip_after(t,"installer step=Splash"),"DRM scanout of installer splash",180)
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
                flips=[line for line in t.splitlines() if "native DRM frame presented" in line]
                assert len(flips)>=3
                record={"resolution":dim,"flip_count":len(flips),"keyboard_welcome":True,
                        "relative_mouse_changed_pixels":True,"no_disks":True,"no_network":True}
                (out/"acceptance.json").write_text(json.dumps(record,indent=2))
                print(json.dumps(record))
                # Quit only our exact child, never a different VM.
                qmp("quit")
        finally:
            if proc.poll() is None:
                proc.terminate()
                try: proc.wait(timeout=10)
                except subprocess.TimeoutExpired: proc.kill();proc.wait()

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--kernel",type=Path,required=True)
    p.add_argument("--initrd",type=Path,required=True)
    p.add_argument("--out",type=Path,required=True)
    p.add_argument("--qemu",type=Path,default=Path("/usr/bin/qemu-system-x86_64"))
    p.add_argument("--firmware",type=Path)
    p.add_argument("--memory",type=int,default=2000)
    args=p.parse_args()
    if not 1024<=args.memory<=4096: p.error("memory must be 1024–4096 MiB")
    run(args)
