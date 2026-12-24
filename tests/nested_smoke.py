#!/usr/bin/env python3
"""Black-box M1 check. Run only on an isolated display from xvfb-run."""
import ctypes as C
import os
from pathlib import Path
import select
import signal
import subprocess as P
import tempfile
import time

def await_socket(proc):
    if not select.select([proc.stdout], [], [], 8)[0]:
        raise RuntimeError("Veyra did not announce a socket")
    line = proc.stdout.readline().strip()
    if not line.startswith("VEYRA_WAYLAND_DISPLAY="):
        raise RuntimeError(f"Unexpected startup output: {line!r}")
    sock = Path(line.split("=", 1)[1])
    assert sock.is_socket(), sock
    return sock

class Pointer:
    def __init__(self):
        self.lib = C.CDLL("libX11.so.6")
        self.test = C.CDLL("libXtst.so.6")
        self.lib.XOpenDisplay.argtypes = [C.c_char_p]
        self.lib.XOpenDisplay.restype = C.c_void_p
        self.d = self.lib.XOpenDisplay(None)
        if not self.d: raise RuntimeError("cannot open isolated X server")
        for name, args in {
            "XDefaultRootWindow":[C.c_void_p],
            "XStringToKeysym":[C.c_char_p],
            "XKeysymToKeycode":[C.c_void_p,C.c_ulong],
            "XQueryTree":[C.c_void_p,C.c_ulong,C.POINTER(C.c_ulong),C.POINTER(C.c_ulong),C.POINTER(C.POINTER(C.c_ulong)),C.POINTER(C.c_uint)],
            "XFetchName":[C.c_void_p,C.c_ulong,C.POINTER(C.c_char_p)],
            "XFree":[C.c_void_p],
            "XSetInputFocus":[C.c_void_p,C.c_ulong,C.c_int,C.c_ulong],
            "XFlush":[C.c_void_p],
            "XCloseDisplay":[C.c_void_p],
        }.items():
            getattr(self.lib,name).argtypes = args
        for name, result in [("XDefaultRootWindow",C.c_ulong),("XStringToKeysym",C.c_ulong),("XKeysymToKeycode",C.c_ubyte)]:
            getattr(self.lib,name).restype = result
        self.test.XTestFakeMotionEvent.argtypes = [C.c_void_p,C.c_int,C.c_int,C.c_int,C.c_ulong]
        self.test.XTestFakeButtonEvent.argtypes = [C.c_void_p,C.c_uint,C.c_int,C.c_ulong]
        self.test.XTestFakeKeyEvent.argtypes = [C.c_void_p,C.c_uint,C.c_int,C.c_ulong]
    def focus_outer(self):
        tree=C.c_ulong(); parent=C.c_ulong(); kids=C.POINTER(C.c_ulong)(); count=C.c_uint()
        self.lib.XQueryTree(self.d,self.lib.XDefaultRootWindow(self.d),C.byref(tree),C.byref(parent),C.byref(kids),C.byref(count))
        try:
            for i in range(count.value):
                name=C.c_char_p()
                if self.lib.XFetchName(self.d,kids[i],C.byref(name)):
                    try:
                        if name.value and name.value.startswith(b"Veyra"):
                            self.lib.XSetInputFocus(self.d,kids[i],1,0)
                            self.lib.XFlush(self.d)
                            return
                    finally: self.lib.XFree(name)
        finally:
            if kids: self.lib.XFree(kids)
        raise RuntimeError("No Veyra window on the isolated display")
    def move(self,x,y):
        self.test.XTestFakeMotionEvent(self.d,-1,x,y,0);self.lib.XFlush(self.d);time.sleep(.07)
    def button(self,down):
        self.test.XTestFakeButtonEvent(self.d,1,down,0);self.lib.XFlush(self.d);time.sleep(.12)
    def click(self,x,y):
        self.move(x,y);self.button(1);self.button(0)
    def hold_key(self,name,down):
        code=self.lib.XKeysymToKeycode(self.d,self.lib.XStringToKeysym(name.encode()))
        assert code, name
        self.test.XTestFakeKeyEvent(self.d,code,down,0);self.lib.XFlush(self.d);time.sleep(.10)
    def key(self,name):
        code=self.lib.XKeysymToKeycode(self.d,self.lib.XStringToKeysym(name.encode()))
        assert code, name
        for down in [1,0]: self.test.XTestFakeKeyEvent(self.d,code,down,0)
        self.lib.XFlush(self.d);time.sleep(.09)
    def close(self):
        self.lib.XCloseDisplay(self.d)

def live(proc, logfile):
    if proc.poll() is not None:
        raise RuntimeError(f"process ended {proc.returncode}: {logfile.read_text()}")

def wait_mapped(proc, logfile, count):
    for _ in range(50):
        live(proc,logfile)
        if logfile.read_text().count("client surface mapped")>=count:return
        time.sleep(.1)
    raise RuntimeError(f"Timed out waiting for surface {count}: {logfile.read_text()}")

def main():
    exe=Path("target/debug/veyra-compositor").resolve()
    assert exe.is_file(), "build the workspace before running this smoke test"
    assert os.environ.get("VEYRA_TEST_XVFB")=="1", "run: xvfb-run -a -s '-screen 0 1000x670x24' env VEYRA_TEST_XVFB=1 python3 tests/nested_smoke.py"
    env=dict(os.environ)
    for key in ["WAYLAND_DISPLAY","WAYLAND_SOCKET"]: env.pop(key,None)
    with tempfile.TemporaryDirectory(prefix="veyra-smoke-") as tmp:
        stage=Path(tmp)
        env["XDG_RUNTIME_DIR"]=tmp
        env["WINIT_UNIX_BACKEND"]="x11"
        env["LIBGL_ALWAYS_SOFTWARE"]="1"
        logs=stage/"compositor.log"
        clients=[]
        pointer=None
        with logs.open("w") as out:
            proc=P.Popen([exe],env=env,text=True,stdout=P.PIPE,stderr=out)
            try:
                sock=await_socket(proc)
                cenv={**env,"WAYLAND_DISPLAY":str(sock),"GDK_BACKEND":"wayland"}
                for i in range(2):
                    clients.append(P.Popen(["zenity","--entry","--title",f"Veyra test {i+1}","--text","Test"],env=cenv,stdout=P.PIPE,stderr=P.PIPE,text=True))
                    wait_mapped(proc,logs,i+1)
                pointer=Pointer()
                pointer.focus_outer()
                time.sleep(.2)
                if os.environ.get("VEYRA_TEST_CAPTURE"):
                    P.run(["ffmpeg","-loglevel","error","-y","-f","x11grab","-video_size","1000x670","-i",os.environ["DISPLAY"],"-frames:v","1",os.environ["VEYRA_TEST_CAPTURE"]],check=True)
                # A starts at (30,34), B at (72,72). Move B via the compositor’s Alt+drag first.
                pointer.move(192,138);pointer.hold_key("Alt_L",1);pointer.button(1)
                for x,y in [(208,158),(270,184),(330,210),(395,248)]:pointer.move(x,y)
                pointer.button(0);pointer.hold_key("Alt_L",0)
                expected=logs.read_text()
                assert "interactive move finished" in expected,expected
                # B is now to the right. Click A to take focus, type one character, then accept.
                pointer.click(161,186);pointer.key("a");pointer.key("Return")
                output_a,err=clients[0].communicate(timeout=5)
                assert clients[0].returncode==0 and output_a.strip()=="a",(output_a,err,logs.read_text())
                assert clients[1].poll() is None
                # Keyboard focus returns to B after A departs.
                pointer.key("b");pointer.key("Return")
                output_b,err=clients[1].communicate(timeout=5)
                assert clients[1].returncode==0 and output_b.strip()=="b",(output_b,err,logs.read_text())
                live(proc,logs)
                proc.send_signal(signal.SIGTERM)
                assert proc.wait(timeout=5)==0
                assert not sock.parent.exists(), "session data did not get cleaned up"
                retry=P.Popen([exe],env=env,text=True,stdout=P.PIPE,stderr=out)
                try:
                    next_sock=await_socket(retry)
                    assert next_sock!=sock
                finally:
                    retry.send_signal(signal.SIGTERM)
                    assert retry.wait(timeout=5)==0
                assert not next_sock.parent.exists()
                print(logs.read_text(),end="")
                print("PASS: two GTK clients, pointer drag, keyboard routed to A then B, clean shutdown and restart")
            finally:
                if pointer is not None:pointer.close()
                for c in clients:
                    if c.poll() is None:c.terminate()
                    c.wait(timeout=5)
                if proc.poll() is None:proc.terminate()
                proc.wait(timeout=5)
                if proc.returncode:
                    print(logs.read_text())

if __name__=="__main__":main()
