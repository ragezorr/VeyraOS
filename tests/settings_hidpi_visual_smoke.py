#!/usr/bin/env python3
"""Native Appearance at true Wayland buffer scale 2 in authenticated Xvfb.
No screenshot enlargement and no host apps/settings. Verify wl_shm buffer,
set_buffer_scale and native physical screenshot extent."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import tempfile
import time

from dock_stateful_live_smoke import safe_authentication
from native_control_capture import ROOT, wait_log, verify_root_geometry, move_pointer, stop, png_size
from nested_smoke import Pointer
from notification_motion_smoke import FrameProbe
from settings_pages_live_smoke import profile_env, write_png

def run(theme,out):
    out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-settings-hidpi.",dir="/tmp") as work:
        stage=Path(work)
        env=profile_env(stage,theme,"full",start="appearance")
        env.update(WINIT_X11_SCALE_FACTOR="2",VEYRA_CAPTURE_SIZE="1000x740")
        compositor_log=out/"compositor.log"
        app_log=out/"settings.log"
        pointer=None
        proc=app=None
        with compositor_log.open("w") as comp_output, app_log.open("w") as app_output:
            try:
                proc=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop"],cwd=ROOT,
                                      env=env,stdout=comp_output,stderr=comp_output,stdin=subprocess.DEVNULL)
                data=wait_log(proc,compositor_log,"desktop frame ready 2000x1480",timeout=25)
                match=re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$",data,re.M)
                assert match
                sock=Path(match[1]).resolve()
                assert sock.is_socket() and sock.is_relative_to((stage/"runtime").resolve())
                pointer=Pointer()
                pointer.focus_outer()
                verify_root_geometry(pointer,(2000,1480))
                # Direct native client against private socket, not a capture
                # mock. This avoids a known XTest absolute-pointer clamp on
                # very wide 2× Xvfb; real Dock launch is tested separately.
                app_env={**env,"WAYLAND_DISPLAY":str(sock),"WAYLAND_DEBUG":"client"}
                app=subprocess.Popen([ROOT/"target/debug/veyra-settings"],cwd=ROOT,env=app_env,
                                     stdout=app_output,stderr=app_output,stdin=subprocess.DEVNULL)
                wait_log(app,app_log,"ready=764x590",timeout=15)
                wait_log(app,app_log,"settings page=appearance back=0 forward=0")
                wait_log(proc,compositor_log,"client surface mapped 764x590")
                deadline=time.monotonic()+12
                while time.monotonic()<deadline:
                    trace=app_log.read_text()
                    if (re.search(r"create_buffer\([^\n]*, 1528, 1180, 6112,",trace) and
                            "set_buffer_scale(2)" in trace):
                        break
                    time.sleep(.05)
                else:
                    raise AssertionError("no actual full-resolution Wayland buffer and scale 2")
                move_pointer(pointer,1920,1140)
                time.sleep(.5)
                probe=FrameProbe(pointer)
                # First native toplevel's normal origin is x30,y34 logical.
                # Confirm actual active red lamp, never crop guessed content.
                _,px=probe.read((60+(20-3)*2,68+(27-3)*2,12,12))
                colors=zip(px[0::4],px[1::4],px[2::4])
                assert sum(r>150 and r>g+33 and r>b+33 for b,g,r in colors)>30,(
                    "2× native window wasn't at expected normal rect")
                path=out/"appearance-2x.png"
                write_png(path,probe.read((60,68,1528,1180)),(1528,1180))
                assert png_size(path)==(1528,1180)
                assert app.poll() is None and proc.poll() is None
                report={"theme":theme,"logicalWindow":[764,590],"physicalBuffer":[1528,1180],
                        "physicalOutput":[2000,1480],"actualShmScale":2,
                        "actualNativeScreenshot":str(path)}
                (out/"acceptance.json").write_text(json.dumps(report,ensure_ascii=False,indent=2)+"\n")
                print(json.dumps(report),flush=True)
                print("PASS actual native Appearance 2×")
            finally:
                if pointer: pointer.close()
                if app: stop(app)
                if proc: stop(proc)

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--theme",required=True,choices=("light","dark"))
    p.add_argument("--out",required=True,type=Path)
    a=p.parse_args()
    safe_authentication()
    run(a.theme,a.out)
