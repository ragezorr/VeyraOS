#!/usr/bin/env python3
"""Capture actual private nested pixels for the Dock damage full/partial A/B.

Do not compare running snapshots taken merely at the same wall-clock time. We
compare settled snapshots and only identically presented poses by compositor trace.
Never runs a browser or reads an end-user profile.
"""
import argparse
import ctypes as c
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time
import zlib

import numpy as np

from dock_stateful_live_smoke import safe_authentication
from file_menu_smoke import prepare
from native_control_capture import move_pointer, stop, verify_root_geometry
from nested_smoke import Pointer
from notification_layout_live_smoke import compact_window
from notification_motion_smoke import FrameProbe

DAMAGE=re.compile(r"desktop damage path=(\S+) fallback=(\S+) age=(\S+) draw_px=(\d+) submit_px=(\d+) output_px=(\d+)([^\n]*)")
POSE=re.compile(r"pose=(\[[^\]]+\]/\[[^\]]+\]) label=(.*?)(?: [\w_]+=|$)")
ANCHOR=re.compile(r"desktop file menu anchor (\d+),(\d+)")
WAIT=12


def capture(args):
    if os.environ.get("VEYRA_HEADLESS_GPU_RUNTIME"):
        from headless_gpu_workload import validate
        validate()
    else:
        safe_authentication()
    root=Path(args.out)
    root.mkdir(parents=True, exist_ok=True)
    scale=args.scale; width,height=((1000,670) if scale==1 else (500,500))
    binary=args.binary.resolve(strict=True)
    def wait(fn, why, timeout=WAIT):
        end=time.monotonic()+timeout
        while time.monotonic()<end:
            val=fn()
            if val: return val
            if proc and proc.poll() is not None: break
            time.sleep(.015)
        raise AssertionError(why+'; trace tail:\n'+trace()[-1800:])

    with tempfile.TemporaryDirectory(prefix="veyra-damage-pixels.") as private:
        stage=Path(private)
        env=prepare(stage,args.theme)
        env.update(WINIT_X11_SCALE_FACTOR=str(scale), VEYRA_REDUCE_MOTION="1",
                   VEYRA_PERF_TRACE="1", VEYRA_DOCK_TRACE="1", VEYRA_APP_ICON_TRACE="1",
                   VEYRA_PARTIAL_REDRAW=args.mode, VEYRA_TEST_XVFB="1",
                   VEYRA_SYSTEM_CONTROLS="readonly", VEYRA_SETTINGS_PAGE="appearance",
                   VEYRA_SETTINGS_TRACE="1", VEYRA_SETTINGS_DATA_FIXTURE="full",
                   DBUS_SESSION_BUS_ADDRESS="unix:path="+str(stage/"no-session-bus"),
                   DBUS_SYSTEM_BUS_ADDRESS="unix:path="+str(stage/"no-system-bus"),
                   XDG_CONFIG_DIRS=str(stage/"config"), GIO_USE_VFS="local",
                   XKB_DEFAULT_LAYOUT="us", XKB_DEFAULT_VARIANT="")
        if os.environ.get("VEYRA_HEADLESS_GPU_RUNTIME"):
            env.pop("LIBGL_ALWAYS_SOFTWARE",None);env.pop("GALLIUM_DRIVER",None)
        # Give each private compositor the same *displayed* local time without
        # overriding libc, freezing animations, or changing the system clock.
        # POSIX TZ permits seconds in offsets; every scene finishes in one minute.
        utc=time.gmtime()
        delta=(utc.tm_hour*3600+utc.tm_min*60+utc.tm_sec)-(12*3600+34*60+1)
        sign="+" if delta>=0 else "-"
        hh,rem=divmod(abs(delta),3600);mm,ss=divmod(rem,60)
        env["TZ"]=f"VQA{sign}{hh:02}:{mm:02}:{ss:02}"
        if args.no_age:
            env["VEYRA_CAPTURE_SIZE"]=f"{width*scale}x{height*scale}"
            env["VEYRA_TEST_NO_BUFFER_AGE"]="1"
        if scale==2: env["WAYLAND_DEBUG"]="client"
        if args.colloid:
            pack=stage/"colloid"; pack.mkdir(mode=0o700); apps=pack/"apps"; apps.mkdir(mode=0o700)
            for key in ("file-manager","notes","systemsettings"):
                src=args.colloid/"apps"/(key+".png")
                assert not src.is_symlink() and src.is_file()
                shutil.copyfile(src,apps/src.name)
                (apps/src.name).chmod(0o600)
            env["VEYRA_COLLOID_ICON_THEME"]=str(pack)
        log=root/"render.log"
        proc=ptr=None
        poses={};samples={};scene={};event={};popup_ink={}
        trace=lambda:log.read_text(errors="replace")
        def marker(s,after=0,timeout=WAIT):
            return wait(lambda:s in trace()[after:],s,timeout)
        try:
            with log.open("w") as dump:
                proc=subprocess.Popen([binary,"--desktop"],env=env,
                                      cwd=binary.parent,stdin=subprocess.DEVNULL,stdout=dump,stderr=dump)
            marker("desktop frame ready",timeout=35)
            ptr=Pointer(); ptr.focus_outer()
            ptr.lib.XSync.argtypes=[c.c_void_p,c.c_int]
            compact_window(ptr,width*scale,height*scale)
            time.sleep(.4)
            verify_root_geometry(ptr,(width*scale,height*scale))
            probe=FrameProbe(ptr)
            def move(x,y):
                move_pointer(ptr,round(scale*x),round(scale*y))
            def press(which,down):
                ptr.test.XTestFakeButtonEvent(ptr.d,which,int(down),0);ptr.lib.XSync(ptr.d,0)
            def click(x,y,which=1):
                move(x,y);press(which,True);time.sleep(.04);press(which,False)
            def read(w,h):
                stride,buf=probe.read((0,0,w*scale,h*scale))
                return np.frombuffer(buf,np.uint8).reshape(h*scale,stride//4,4)[:,:w*scale,0:3]
            def record(name,action=None,w=width,h=height,settle=.4):
                if args.popup_only and name not in {"00-rest","04-notes","05-window-under-dock","08-exit-on-overlap","09-context","10-dismiss-context"}:return
                # Two pixel-identical captures of the affected band, after the
                # 105ms tooltip delay and the complete magnification response.
                at=len(trace());action and action();time.sleep(settle)
                prev=read(w,h)[-170*scale:].copy()
                def stable():
                    nonlocal prev
                    time.sleep(.075)
                    cur=read(w,h)[-170*scale:]
                    ready=np.array_equal(cur,prev);prev=cur.copy()
                    return ready
                wait(stable,"Dock band failed to settle: "+name)
                rgb=read(w,h)[:,:,::-1].copy()
                (root/(name+".rgbz")).write_bytes(zlib.compress(rgb.tobytes(),1))
                scene[name]=[w*scale,h*scale]
                text=trace()[at:]
                event[name]={"damage":[list(x[:6]) for x in DAMAGE.findall(text)],
                             "presented":text.count("dock perf interval_us=")}
            park=(round(width*.34),round(height*.50)); pitch=45 if width>900 else 35
            notes=(width//2,height-(35 if width>900 else 28))
            files=(notes[0]-pitch,notes[1]);settings=(notes[0]+pitch,notes[1])
            record("00-rest",lambda:move(*park))
            record("01-hover-files",lambda:move(*files))
            record("02-hover-settings",lambda:move(*settings))
            record("03-leave",lambda:move(*park))
            # If available, collect animated poses with post-submit trace and
            # a stable X read within the *same* trace generation. Compressed
            # pixel buffers are only saved for ordinary supported poses.
            if DAMAGE.search(trace()) and args.samples:
                collect_motion(ptr,probe,trace,poses,samples,root,scale,notes,park,args.samples,width,height)
            def open_notes():
                at=len(trace());click(*notes);marker("dock launch local.veyra.Notes pid=",at)
                marker("client surface mapped 475x340",at);move(*park)
            record("04-notes",open_notes,settle=.55)
            assert args.scale!=2 or "set_buffer_scale(2)" in trace(),"client did not commit a true 2x buffer"
            def drag():
                at=len(trace());move(100,94)
                ptr.hold_key("Alt_L",1);press(1,True);time.sleep(.04)
                tx,ty=width//2-10,height-195
                move(100+tx-30,94+ty-34);press(1,False);ptr.hold_key("Alt_L",0)
                marker(f"interactive move finished {tx},{ty}",at)
                move(*park)
            record("05-window-under-dock",drag)
            record("06-hover-running-notes",lambda:move(*notes))
            record("07-hover-stopped-files",lambda:move(*files))
            record("08-exit-on-overlap",lambda:move(*park))
            def context():
                at=len(trace());move(*notes);time.sleep(.45)
                before=read(width,height).copy()
                press(3,True);time.sleep(.04);press(3,False);marker("dock menu open=true",at)
                m=re.search(r"dock menu open=true id=\S+ x=(\d+) y=(\d+) w=(\d+) h=(\d+)",trace()[at:])
                assert m,m
                x,y,w,h=map(int,m.groups());r=(slice((y+4)*scale,(y+min(h-4,38))*scale),slice((x+3)*scale,(x+w-3)*scale))
                marker("dock perf interval_us=",at+m.end())
                def appeared():
                    diff=int(np.any(before[r]!=read(width,height)[r],axis=2).sum())
                    return diff if diff>=150*scale*scale else 0
                popup_ink["openTopRowChanged"]=wait(appeared,"no actual pixels in presented menu's top row")
            record("09-context",context)
            def close_context():
                at=len(trace());ptr.key("Escape");marker("dock menu open=false",at)
                k=trace().find("dock menu open=false",at)
                marker("dock perf interval_us=",k);move(*park)
            record("10-dismiss-context",close_context)
            def settings_open():
                at=len(trace());click(*settings);marker("dock launch local.veyra.Settings pid=",at)
                marker("client surface mapped",at);move(*park)
            record("11-settings",settings_open)
            def new_theme():
                new="dark" if args.theme=="light" else "light"
                ptr.key("2" if new=="dark" else "1")
                wait(lambda:(stage/"appearance").read_text().strip()==new,"style was not changed by a real Settings input")
                move(*notes)
            record("12-live-theme-flipped",new_theme,settle=.55)
            def resize():
                compact_window(ptr,(width-width//10)*scale,(height-60)*scale)
                time.sleep(.18);move(300,300)
            record("13-resize",resize,w=width-width//10,h=height-60,settle=.5)
            # Return to the original allocation with a new buffer history.
            record("14-original-size",lambda:(compact_window(ptr,width*scale,height*scale),move(*park)))
            record("15-new-hover-after-resize",lambda:move(*files))
            record("16-clean-exit",lambda:move(*park))
            if args.colloid:
                for key in ("files","notes","settings"):
                    assert f"native app icon app={key} source=colloid" in trace(),key
            assert not re.search(r"panicked at|fatal error|out of memory",trace(),re.I)
            (root/"capture.json").write_text(json.dumps({"theme":args.theme,"scale":scale,"mode":args.mode,
                      "noAge":args.no_age,"binary":str(binary),"scenes":scene,"actions":event,
                      "popupInk":popup_ink,"poses":poses,"rawPoseSamples":samples},indent=2)+"\n")
        finally:
            if ptr:ptr.close()
            if proc:stop(proc)


def collect_motion(ptr,probe,trace,poses,samples,root,s,notes,park,rounds,w,h):
    warp=ptr.lib.XWarpPointer
    warp.argtypes=[c.c_void_p,c.c_ulong,c.c_ulong,c.c_int,c.c_int,c.c_uint,c.c_uint,c.c_int,c.c_int]
    def direct(p):
        warp(ptr.d,0,ptr.lib.XDefaultRootWindow(ptr.d),0,0,0,0,p[0]*s,p[1]*s)
        ptr.lib.XSync(ptr.d,0)
    for i in range(rounds):
        for tag,target in (("enter",notes),("leave",park)):
            direct(target);end=time.monotonic()+.34
            seen=0
            while time.monotonic()<end:
                text=trace();all_poses=DAMAGE.findall(text)
                if len(all_poses)==seen:time.sleep(.002);continue
                seen=len(all_poses)
                if not all_poses:continue
                m=POSE.search(all_poses[-1][-1])
                if not m:continue
                key=tag+"|"+m[1]+"|"+m[2].strip()
                stride,buf=probe.read(((w//2-220)*s,(h-175)*s,440*s,175*s))
                if len(DAMAGE.findall(trace()))!=seen:continue
                # one pixel representation with no undefined BGRX padding
                rgb=np.frombuffer(buf,np.uint8).reshape(175*s,stride//4,4)[:,:440*s,:3][:,:,::-1].copy().tobytes()
                hash_=hashlib.sha256(rgb).hexdigest()
                samples[key]=samples.get(key,0)+1
                if key in poses and poses[key]!=hash_:poses[key]="ambiguous";continue
                poses[key]=hash_
            time.sleep(.05)


def main():
    ap=argparse.ArgumentParser()
    ap.add_argument("--out",type=Path,required=True);ap.add_argument("--binary",type=Path,required=True)
    ap.add_argument("--mode",choices=("on","off"),required=True);ap.add_argument("--scale",type=int,choices=(1,2),required=True)
    ap.add_argument("--theme",choices=("light","dark"),required=True)
    ap.add_argument("--no-age",action="store_true");ap.add_argument("--colloid",type=Path)
    ap.add_argument("--samples",type=int,default=4);ap.add_argument("--popup-only",action="store_true")
    capture(ap.parse_args())


if __name__=="__main__":main()
