"""Retained-memory capture of the private Weston framebuffer. No home/host socket fallback."""
import os
from pathlib import Path
import select
import socket
import subprocess as sp
from headless_gpu_workload import validate

class PresentedProbe:
    def __init__(self,w,h):
        m=validate()
        if not m.get("output_witness"):raise RuntimeError("no permission on owned test Weston")
        d=Path(os.environ["VEYRA_HEADLESS_GPU_RUNTIME"])
        # Only the validated private parent may be connected, never the user socket.
        path=d/"runtime"/"wayland-gpu-test"
        runtime=d/"probe-build";runtime.mkdir(mode=0o700)
        weston=Path(os.readlink(f"/proc/{m['weston']}/exe")).resolve().parents[1]
        protos=list((weston/"share").glob("libweston-*/protocols/weston-output-capture.xml"))
        if len(protos)!=1:raise RuntimeError("no exact Weston capture protocol")
        src=Path(__file__).with_name("weston_framebuffer_probe.c")
        for mode,name in (("client-header","capture.h"),("private-code","capture.c")):
            sp.run(["wayland-scanner",mode,protos[0],runtime/name],check=True,timeout=8)
        binary=runtime/"probe"
        sp.run(["cc","-std=c11","-O2","-Wall","-Wextra","-Werror","-I",runtime,src,runtime/"capture.c","-lwayland-client","-o",binary],timeout=12,check=True)
        with socket.socket(socket.AF_UNIX,socket.SOCK_STREAM) as sock:
            sock.connect(str(path))
            self.p=sp.Popen([binary,str(sock.fileno()),str(w),str(h)],pass_fds=(sock.fileno(),),stdin=sp.PIPE,stdout=sp.PIPE,
                            env={"LANG":"C","PATH":"/usr/bin"},cwd=runtime,text=True,bufsize=1)
        if self.readline(5)!="READY":raise RuntimeError("private framebuffer capture not ready")
    def readline(self,timeout):
        if not select.select([self.p.stdout],[],[],timeout)[0]:
            self.close();raise RuntimeError("private framebuffer capture timeout; not input latency")
        line=self.p.stdout.readline().strip()
        if not line:raise RuntimeError(f"private capture helper exited {self.p.poll()}")
        return line
    def capture(self,cmd,rect):
        self.p.stdin.write(cmd+" "+" ".join(map(str,rect))+"\n");self.p.stdin.flush()
        line=self.readline(4)
        if line not in ("0","1"):raise RuntimeError("unexpected capture result")
        return line=="1"
    def close(self):
        if self.p.poll() is None:
            self.p.stdin.close()
            try:self.p.wait(timeout=1)
            except sp.TimeoutExpired:self.p.terminate();self.p.wait(timeout=3)
