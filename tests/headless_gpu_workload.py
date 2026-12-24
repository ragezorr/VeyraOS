#!/usr/bin/env python3
"""Launch ONLY an authenticated private headless Weston→Xwayland for Veyra perf.
Weston may be installed or supplied as a verified extracted Arch package via
--weston-root (/path/to/extracted/usr). No DRM backend, host DISPLAY, session
bus, seat or physical output. No package installation; errors fail closed.
"""
import argparse
import json
import os
import re
import secrets
import select
import struct
import subprocess as sp
import sys
import tempfile
import time
from pathlib import Path

ROOT=Path(__file__).resolve().parents[1]


def validate():
    """Check BOTH our X server and its headless parent before injecting any input."""
    d=Path(os.environ["VEYRA_HEADLESS_GPU_RUNTIME"])
    if d.parent!=Path("/tmp") or not d.name.startswith("xvfb-run.veyra-perf-gpu."):
        raise RuntimeError("not private GPU test runtime")
    if d.stat().st_uid!=os.getuid() or d.stat().st_mode&0o077 or d.is_symlink():
        raise RuntimeError("unsafe private GPU runtime")
    m=json.loads((d/"manifest.json").read_text())
    if Path(os.environ.get("XAUTHORITY",""))!=d/"Xauthority" or (d/"Xauthority").stat().st_mode&0o077:
        raise RuntimeError("not the private authenticated Xwayland")
    display=os.environ.get("DISPLAY","")
    if not re.fullmatch(r":\d+", display) or display!=m["display"]:
        raise RuntimeError("unexpected X display")
    xpid=m["xwayland"]; wp=m["weston"]
    args=Path(f"/proc/{xpid}/cmdline").read_bytes().split(b"\0")[:-1]
    wa=Path(f"/proc/{wp}/cmdline").read_bytes().split(b"\0")[:-1]
    assert os.path.samefile(f"/proc/{xpid}/exe","/usr/bin/Xwayland") and args[0]==b"/usr/bin/Xwayland"
    assert args[args.index(b"-auth")+1]==bytes(d/"Xauthority") and args[args.index(b"-nolisten")+1]==b"tcp" and b"-displayfd" in args
    assert os.path.basename(os.readlink(f"/proc/{wp}/exe"))=="weston" and b"--backend=headless" in wa and b"--renderer=gl" in wa
    xe=Path(f"/proc/{xpid}/environ").read_bytes().split(b"\0")
    assert b"XDG_RUNTIME_DIR="+bytes(d/"runtime") in xe and b"WAYLAND_DISPLAY=wayland-gpu-test" in xe and (d/"runtime/wayland-gpu-test").is_socket()
    assert "Mesa Intel" in m["renderer"] or any(x in m["renderer"].lower() for x in ("radeon","nvidia","amd "))
    return m


def stop(p):
    if p and p.poll() is None:
        p.terminate()
        try:p.wait(5)
        except sp.TimeoutExpired:p.kill();p.wait(5)


def main():
    ap=argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--weston-root",type=Path,default=Path("/usr"))
    ap.add_argument("--scale",type=int,choices=(1,2),required=True)
    ap.add_argument("--scenario",choices=("workload","pixels","window-pixels","popup-lifecycle","session-visual"),default="workload")
    ap.add_argument("--presented-probes",action="store_true",help="enable scoped private Weston framebuffer capture for latency only (no Xwayland protocol tracing)")
    ap.add_argument("--witness",action="store_true",help="Enable private headless Weston output capture and Xwayland Wayland protocol trace (diagnostics only)")
    ap.add_argument("--out",type=Path,required=True)
    ap.add_argument("args",nargs=argparse.REMAINDER)
    a=ap.parse_args()
    assert a.args[:1]==["--"]
    a.out=a.out.resolve();a.out.mkdir(parents=True,exist_ok=True,mode=0o700)
    os.umask(0o077)
    # The compositor's isolated fixture guard requires an Xauthority in a
    # private /tmp/xvfb-run.* directory. The hardware runner independently
    # verifies that its X server is the exact private headless Xwayland child.
    with tempfile.TemporaryDirectory(prefix="xvfb-run.veyra-perf-gpu.",dir="/tmp") as t:
        d=Path(t); home=d/"home";rt=d/"runtime";cache=d/"cache"
        for f in (home,rt,cache):f.mkdir(mode=0o700)
        weston=a.weston_root.resolve();wexe=weston/"bin/weston"
        mods=sorted((weston/"lib").glob("libweston-*/headless-backend.so"))
        assert len(mods)==1
        lib=mods[0].parent
        module_map=";".join(f"{p.name}={p}" for p in (lib/"headless-backend.so",lib/"gl-renderer.so",weston/"lib/weston/kiosk-shell.so"))
        base={"PATH":"/usr/bin","LANG":"C.UTF-8","XDG_RUNTIME_DIR":str(rt),"HOME":str(home),"XDG_CACHE_HOME":str(cache),
              "DBUS_SYSTEM_BUS_ADDRESS":f"unix:path={d}/no-system-bus","DBUS_SESSION_BUS_ADDRESS":f"unix:path={d}/no-session-bus"}
        we={**base,"LD_LIBRARY_PATH":f"{weston}/lib:{weston}/lib/weston","WESTON_MODULE_MAP":module_map,"WESTON_DATA_DIR":str(weston/"share/weston")}
        wlog=a.out/"weston.log";xlog=a.out/"xwayland.log";s=a.scale
        w,h=(500,500) if a.scenario=="popup-lifecycle" or (a.scenario in ("window-pixels","session-visual") and s==2) else (1000,670) if a.scenario in ("pixels","window-pixels","session-visual") else (800,500)
        # FamilyWild with an empty display number: generate the MIT cookie
        # BEFORE opening an auto-assigned -displayfd server.
        field=lambda b:struct.pack(">H",len(b))+b
        auth=d/"Xauthority"
        auth.write_bytes(struct.pack(">H",65535)+field(b"")+field(b"")+field(b"MIT-MAGIC-COOKIE-1")+field(secrets.token_bytes(16)))
        wp=xp=None
        try:
            wp=sp.Popen([wexe,"--backend=headless","--renderer=gl","--no-config",*(["--debug"] if a.witness or a.presented_probes else []),f"--width={w*s}",f"--height={h*s}","--fake-seat","--shell=kiosk","--socket=wayland-gpu-test",f"--log={wlog}"],env=we,stdin=sp.DEVNULL,stdout=sp.DEVNULL,stderr=sp.DEVNULL)
            deadline=time.monotonic()+10
            while not (rt/"wayland-gpu-test").is_socket():
                if wp.poll() is not None or time.monotonic()>deadline:raise RuntimeError("headless Weston failed")
                time.sleep(.05)
            read,write=os.pipe()
            try:
                with xlog.open("w") as stream:
                    xp=sp.Popen(["/usr/bin/Xwayland","-displayfd",str(write),"-auth",str(auth),"-noreset","-nolisten","tcp","-geometry",f"{w*s}x{h*s}","-glamor","gl"],
                                env={**base,"WAYLAND_DISPLAY":"wayland-gpu-test",**({"WAYLAND_DEBUG":"client"} if a.witness else {})},pass_fds=(write,),stdout=stream,stderr=stream,stdin=sp.DEVNULL)
                os.close(write);write=-1
                if not select.select([read],[],[],15)[0]:raise RuntimeError("private Xwayland did not start")
                number=os.read(read,32).strip();assert number.isdigit(),xlog.read_text()
            finally:
                os.close(read)
                if write!=-1:os.close(write)
            match=re.search(r"GL renderer: (.+)",wlog.read_text());assert match, "unknown headless renderer"
            m={"display":":"+number.decode(),"xwayland":xp.pid,"weston":wp.pid,"renderer":match[1],"output_witness":a.witness or a.presented_probes}
            (d/"manifest.json").write_text(json.dumps(m))
            # The workload receives no parent Wayland socket, domestic app env or host buses.
            # Preserve only Xauthority and the verified private display/ticket.
            en={**base,"DISPLAY":m["display"],"XAUTHORITY":str(auth),"VEYRA_HEADLESS_GPU_RUNTIME":str(d),"VEYRA_TEST_XVFB":"1"}
            script={"workload":"desktop_workload_perf.py","pixels":"dock_partial_pixel_gate.py","window-pixels":"window_damage_pixel_gate.py","popup-lifecycle":"xdg_popup_lifecycle_qa.py","session-visual":"session_visual_material_smoke.py"}[a.scenario]
            assert sp.run([sys.executable,"-B",ROOT/"tests"/script,"--scale",str(s),"--out",a.out,*a.args[1:]],env=en,cwd=ROOT).returncode==0
        finally:
            stop(xp);stop(wp)

if __name__=="__main__":main()
