#!/usr/bin/env python3
"""Test a real terminal on native DRM in a diskless private QEMU guest."""
import argparse,json,socket,subprocess,tempfile,time
from pathlib import Path
from terminal_vm_qa import terminal_qa

ROOT=Path(__file__).resolve().parents[1]
def run(a):
    out=a.out.resolve()
    assert out.is_relative_to(ROOT/"target") and out != ROOT/"target"
    out.mkdir(parents=True,exist_ok=False)
    log=out/"serial.log"
    with tempfile.TemporaryDirectory(prefix="veyra-term-qmp-") as td,(out/"qemu.log").open("w") as qlog:
        path=Path(td)/"qmp.sock"
        argv=[str(a.qemu),"-L",str(a.firmware),"-machine","q35,accel=tcg","-cpu","max","-smp","2","-m","1800","-nodefaults","-display","none","-nic","none",
              "-device","virtio-vga","-device","virtio-keyboard-pci","-device","virtio-mouse-pci","-device","virtio-tablet-pci",
              "-serial","file:"+str(log),"-qmp","unix:"+str(path)+",server=on,wait=off",
              "-kernel",str(a.kernel),"-initrd",str(a.initrd),"-append","console=ttyS0 console=tty1 rdinit=/init loglevel=4"]
        proc=subprocess.Popen(argv,stdout=qlog,stderr=qlog,stdin=subprocess.DEVNULL)
        def read():return log.read_text(errors="replace") if log.exists() else ""
        def wait(pred,desc,timeout):
            end=time.monotonic()+timeout
            while time.monotonic()<end:
                t=read()
                if proc.poll() is not None or "VEYRA_VM_EXIT=" in t:raise RuntimeError(desc+"\n"+t[-5000:])
                if pred(t):return t
                time.sleep(.2)
            raise TimeoutError(desc+"\n"+read()[-5000:])
        try:
            wait(lambda _:path.exists(),"QMP",20)
            with socket.socket(socket.AF_UNIX) as s:
                s.settimeout(20);s.connect(str(path));io=s.makefile("rw");io.readline()
                def qmp(cmd,args=None):
                    io.write(json.dumps({"execute":cmd,**({"arguments":args} if args else {})})+"\n");io.flush()
                    while True:
                        line=io.readline()
                        if not line:raise RuntimeError("QMP disconnected")
                        res=json.loads(line)
                        if "error" in res:raise RuntimeError(res)
                        if "return" in res:return res["return"]
                def capture(name):
                    f=out/(name+".ppm");qmp("screendump",{"filename":str(f)})
                    with f.open("rb") as r:
                        assert r.readline().strip()==b"P6"
                        dims=tuple(map(int,r.readline().split()));assert r.readline().strip()==b"255"
                        pixels=r.read();assert len(pixels)==dims[0]*dims[1]*3 and len(set(pixels))>10
                    return dims
                qmp("qmp_capabilities")
                wait(lambda t:"desktop frame ready" in t and "desktop spotlight anchor" in t and "native DRM frame presented" in t,"Native desktop ready",180)
                time.sleep(2)
                dims=capture("01-desktop")
                result=terminal_qa(qmp,read,wait,capture,out,dims)
                result.update({"resolution":dims,"no_network":True,"no_disks":True})
                (out/"acceptance.json").write_text(json.dumps(result,indent=2))
                print(json.dumps(result))
                qmp("quit")
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:proc.wait(timeout=10)
                except subprocess.TimeoutExpired:proc.kill();proc.wait()
if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for name in ("qemu","firmware","kernel","initrd","out"):p.add_argument("--"+name,type=Path,required=True)
    run(p.parse_args())
