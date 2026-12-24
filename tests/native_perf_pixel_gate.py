#!/usr/bin/env python3
"""Exact interior RGB parity for real Files, Notes and Settings surfaces.
Both versions launch their own matched binaries on authenticated private Xvfb,
using disposable profiles/content. No host applications or data.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time
from dock_stateful_live_smoke import safe_authentication
from file_menu_smoke import prepare
from native_control_capture import ROOT, wait_log, verify_root_geometry, stop
from nested_smoke import Pointer
from notification_motion_smoke import FrameProbe
from settings_pages_live_smoke import write_png

WINDOWS={"files":(708,413),"notes":(475,340),"settings":(764,590)}

def snapshot(binary, app, theme, scale, out):
    width,height=WINDOWS[app]; out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-native-pixels.",dir="/tmp") as tmp:
        stage=Path(tmp)
        env=prepare(stage,theme)
        env.update(WINIT_X11_SCALE_FACTOR=str(scale), VEYRA_CAPTURE_SIZE="1000x740",
                   VEYRA_TEST_XVFB="1", VEYRA_REDUCE_MOTION="1",
                   VEYRA_SETTINGS_PAGE="appearance", VEYRA_SETTINGS_DATA_FIXTURE="full",
                   VEYRA_NOTES_TRACE="1", VEYRA_SETTINGS_TRACE="1",
                   DBUS_SESSION_BUS_ADDRESS=f"unix:path={stage/'no-bus'}",
                   DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={stage/'no-system-bus'}",
                   VEYRA_SYSTEM_CONTROLS="readonly")
        for f in (stage/"fixture").iterdir(): os.utime(f,(1700000000,1700000000))
        log=out/"comp.log";app_log=out/"app.log";comp=client=ptr=None
        with log.open("w") as co,app_log.open("w") as ao:
            try:
                comp=subprocess.Popen([binary/"veyra-compositor","--desktop"],cwd=ROOT,env=env,stdout=co,stderr=co,stdin=subprocess.DEVNULL)
                text=wait_log(comp,log,f"desktop frame ready {1000*scale}x{740*scale}",30)
                wait_log(comp,log,"visual fixture stable",30)
                sock=Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$",text,re.M)[1])
                assert sock.is_socket() and sock.is_relative_to(stage/"runtime")
                ptr=Pointer();ptr.focus_outer();verify_root_geometry(ptr,(1000*scale,740*scale))
                ptr.move(10,704*scale)
                client=subprocess.Popen([binary/f"veyra-{app}"],cwd=ROOT,env={**env,"WAYLAND_DISPLAY":str(sock),"WAYLAND_DEBUG":"client"},stdout=ao,stderr=ao,stdin=subprocess.DEVNULL)
                wait_log(comp,log,f"client surface mapped {width}x{height}",30)
                wait_log(client,app_log,f"set_buffer_scale({scale})",30)
                # Confirm the expected native buffer was actually attached.
                assert re.search(fr"create_buffer\([^\n]*, {width*scale}, {height*scale}, {width*scale*4},",app_log.read_text())
                probe=FrameProbe(ptr)
                # First real toplevel starts at (30,34), verify its active lamp
                # before using the crop. Hide only the 15px rounded border to
                # exclude composition against independently rendered desktop.
                roi=tuple(v*scale for v in (45,49,width-30,height-30))
                lamp=tuple(v*scale for v in (46,56,9,9))
                deadline=time.monotonic()+10
                raw=None
                while time.monotonic()<deadline:
                    px=probe.read(lamp)[1]
                    red=sum(r>150 and r>g+33 and r>b+33 for b,g,r in zip(px[::4],px[1::4],px[2::4]))
                    if red>4*scale*scale:
                        before=probe.read(roi)
                        time.sleep(.18)
                        after=probe.read(roi)
                        if before==after:
                            raw=after;break
                    time.sleep(.08)
                assert raw is not None,"stable native active window not observed"
                assert client.poll() is None and comp.poll() is None
                (_,buf)=raw
                # XGetImage padding/unused alpha is not a visible color.
                rgb=bytearray(len(buf)//4*3)
                rgb[0::3]=buf[2::4];rgb[1::3]=buf[1::4];rgb[2::3]=buf[0::4]
                write_png(out/"interior.png",raw,roi[2:])
                return bytes(rgb),roi[2:]
            finally:
                if ptr:ptr.close()
                if client:stop(client)
                if comp:stop(comp)

def run(a):
    safe_authentication()
    results={}
    for app in a.apps:
        one,wh=snapshot(a.before.resolve(),app,a.theme,a.scale,a.out/"before"/app)
        two,wh2=snapshot(a.after.resolve(),app,a.theme,a.scale,a.out/"after"/app)
        assert wh==wh2
        changes=sum(1 for x,y,z,u,v,w in zip(one[::3],one[1::3],one[2::3],two[::3],two[1::3],two[2::3]) if (x,y,z)!=(u,v,w))
        results[app]={"pixels":wh[0]*wh[1],"changed":changes,"physical":wh,
                      "before_sha256":hashlib.sha256(one).hexdigest(),"after_sha256":hashlib.sha256(two).hexdigest()}
        print(app,results[app],flush=True)
    (a.out/"metrics.json").write_text(json.dumps(results,indent=2)+"\n")
    assert all(row["changed"]==0 for row in results.values()),"native pixel parity failed"

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--before",type=Path,required=True);p.add_argument("--after",type=Path,required=True)
    p.add_argument("--theme",choices=("light","dark"),required=True);p.add_argument("--scale",type=int,choices=(1,2),required=True)
    p.add_argument("--out",type=Path,required=True);p.add_argument("--apps",nargs="+",choices=WINDOWS,default=list(WINDOWS))
    run(p.parse_args())
