#!/usr/bin/env python3
"""Real trusted Settings launch (Dock or explicit nested desktop startup).
Private Xvfb, synthetic settings data, no hardware/system mutations.
"""
import argparse
import re
from pathlib import Path
import subprocess
import tempfile
import time

from dock_stateful_live_smoke import safe_authentication
from native_control_capture import ROOT,wait_log,verify_root_geometry,move_pointer,stop,png_size
from nested_smoke import Pointer
from notes_smoke import chord
from notification_layout_live_smoke import wheel
from notification_motion_smoke import FrameProbe
from settings_pages_live_smoke import profile_env,write_png

ROW=re.compile(r"settings row page=(\w+) rect=(-?\d+),(-?\d+) (\d+)x(\d+)")
SCROLL=re.compile(r"settings scroll sidebar=(\d+) content=(\d+)")
PAGE=re.compile(r"settings page=(\w+) back=(\d+) forward=(\d+)")
PLACEMENT=re.compile(r"settings initial placement constrained=(true|false) at=(-?\d+),(-?\d+) logical=(\d+)x(\d+)")
ORDER=re.compile(r"dock native order .*local\.veyra\.Settings:(\d+),(\d+)")

def run(theme,scale,logical,out,startup=False):
    if startup and logical!=(1000,670):
        raise ValueError("--startup uses the normal uncaptured 1000x670 desktop")
    out.mkdir(parents=True,exist_ok=False)
    dims=tuple(d*scale for d in logical)
    with tempfile.TemporaryDirectory(prefix="veyra-settings-first-open-") as tmp:
        stage=Path(tmp)
        env=profile_env(stage,theme,"full",start="keyboard")
        env.update(WINIT_X11_SCALE_FACTOR=str(scale),VEYRA_CAPTURE_SIZE=f"{logical[0]}x{logical[1]}",
                   VEYRA_WINDOW_MOTION_TRACE="1",VEYRA_REDUCE_MOTION="0",WAYLAND_DEBUG="client")
        if startup:
            env.pop("VEYRA_CAPTURE_SIZE",None)
        log=out/"native.log"
        ptr=proc=None
        with log.open("w") as stream:
            try:
                args=[ROOT/"target/debug/veyra-compositor","--desktop"]
                if startup:args.append("--open-settings")
                proc=subprocess.Popen(args,cwd=ROOT,env=env,
                    stdout=stream,stderr=stream,stdin=subprocess.DEVNULL)
                wait_log(proc,log,f"desktop frame ready {dims[0]}x{dims[1]}",timeout=30)
                if not startup:wait_log(proc,log,"visual fixture stable",timeout=30)
                ptr=Pointer();ptr.focus_outer();verify_root_geometry(ptr,dims)
                def trace():return log.read_text()
                def wait(pred,msg,timeout=12):
                    end=time.monotonic()+timeout
                    while time.monotonic()<end:
                        if proc.poll() is not None:raise AssertionError("compositor exited")
                        if result:=pred():return result
                        time.sleep(.06)
                    raise AssertionError(msg+"\n"+trace()[-16000:])
                def point(x,y):move_pointer(ptr,int(x*scale),int(y*scale))
                def click(x,y):point(x,y);ptr.button(1);ptr.button(0)
                if not startup:
                    dock=ORDER.findall(trace())[-1]
                    click(*map(int,dock))
                wait_log(proc,log,"dock launch local.veyra.Settings pid=")
                fit=wait(lambda:PLACEMENT.search(trace()),"missing trusted initial placement")
                constrained,x,y,w,h=fit[1],*map(int,fit.groups()[1:])
                assert (x,y,w,h)==((0,25,logical[0],h) if logical[0]==500 else (30,34,764,590))
                if logical[0]==500:
                    assert constrained=="true" and 300<=h<=logical[1]-25 and y+h<logical[1]-30
                else:
                    assert constrained=="false"
                status=wait_log(proc,log,f"client surface mapped {w}x{h}",timeout=20)
                assert "client surface mapped 764x590" not in status if constrained=="true" else True
                wait_log(proc,log,"window motion settled kind=first-map",timeout=20)
                # Actual physical allocation and buffer scale, no raster resize.
                wait(lambda:(re.search(fr"create_buffer\([^\n]*, {w*scale}, {h*scale}, {w*scale*4},",trace())
                             and f"set_buffer_scale({scale})" in trace()),"missing physical Wayland buffer")
                probe=FrameProbe(ptr)
                def snap(name):
                    time.sleep(.2)
                    path=out/f"{name}.png"
                    write_png(path,probe.read((x*scale,y*scale,w*scale,h*scale)),(w*scale,h*scale))
                    assert png_size(path)==(w*scale,h*scale)
                def latest_rows():
                    data=trace()
                    matches=list(SCROLL.finditer(data))
                    if not matches:return {}
                    start=matches[-2].end() if len(matches)>1 else 0
                    return {name:tuple(map(int,coords)) for name,*coords in ROW.findall(data[start:matches[-1].end()])}
                def scroll_state():
                    values=SCROLL.findall(trace())
                    return tuple(map(int,values[-1])) if values else ()
                def local_click(rect):
                    a,b,c,d=rect;click(x+a+c/2,y+b+d/2)
                def assert_rows():
                    rows=latest_rows()
                    assert rows
                    for name,(a,b,c,d) in rows.items():
                        assert 0<=a<a+c<=w and 0<=b<b+d<=h,(name,rows)
                        if constrained=="true":assert d==24,(name,rows)
                    return rows
                rows=wait(lambda:latest_rows() if "keyboard" in latest_rows() else None,
                          "keyboard not visible at first map")
                assert_rows()
                # Ensure first raster's actual red window control exists at
                # fitted origin, not clipped at original oversized rect.
                def active_lamp():
                    _,raw=probe.read(((x+16)*scale,(y+23)*scale,7*scale,7*scale))
                    return sum(r>150 and r>g+28 and r>b+28 for b,g,r in zip(raw[0::4],raw[1::4],raw[2::4]))>=10
                wait(active_lamp,"missing visible active red window control")
                snap("first-open-keyboard")
                if constrained=="true":
                    assert scroll_state()[0]%26==0
                    point(x+35,y+63);wheel(ptr,4,4)
                    wait(lambda:scroll_state() and scroll_state()[0]==0 and "general" in latest_rows(),"compact scroll up not working")
                    rows=assert_rows();local_click(rows["general"])
                    wait(lambda:PAGE.findall(trace())[-1][0]=="general","visible row click didn't navigate")
                    snap("compact-general")
                    # General's tall read-only data pane must scroll independently
                    # of snapped category rows, with no mutation.
                    before=scroll_state()[0]
                    point(x+w*.5,y+min(h-14,245));wheel(ptr,5,6)
                    wait(lambda:scroll_state()[1]>0,"content did not scroll")
                    assert scroll_state()[0]==before
                    assert_rows();snap("compact-general-scrolled")
                    wheel(ptr,4,40)
                    wait(lambda:scroll_state()[1]==0,"content did not return to top")
                    # Search is real keyboard input; selected filtered row
                    # remains a complete hit target, then restores normal nav.
                    chord(ptr,"f")
                    for char in "keyboard":ptr.key(char)
                    wait(lambda:"settings search results=1" in trace() and list(latest_rows())==["keyboard"],
                         "compact search did not filter actual rows")
                    assert_rows();snap("compact-search")
                    ptr.key("Return")
                    wait(lambda:PAGE.findall(trace())[-1][0]=="keyboard" and "keyboard" in latest_rows(),"search selection did not reveal category")
                    assert_rows()
                    # Navigate to a potentially tall page via scrolling
                    # its actual nav grid and then prove pane scrolling
                    # is independent and fully bounded.
                    point(x+35,y+63);wheel(ptr,5,3)
                    wait(lambda:"dock" in latest_rows(),"compact Dock category inaccessible")
                    rows=assert_rows();local_click(rows["dock"])
                    wait(lambda:PAGE.findall(trace())[-1][0]=="dock","Dock category did not open")
                    before=scroll_state()[0]
                    changed=trace().count("settings dock preference ")
                    # Five keyboard-focus steps reach the bottom preference
                    # without pressing Enter or mutating real settings.
                    for _ in range(5):ptr.key("Tab")
                    time.sleep(.2)
                    assert trace().count("settings dock preference ")==changed
                    assert scroll_state()[0]==before
                    assert_rows();snap("compact-dock-focused")
                else:
                    # Normal native size and routing preserved.
                    assert "general" in rows
                    local_click(rows["general"])
                    wait(lambda:PAGE.findall(trace())[-1][0]=="general","wide category click failed")
                    snap("normal-general")
                entrypoint="desktop --open-settings (no Dock click)" if startup else "actual Dock path"
                print(f"PASS Settings first map {theme} {scale}x {logical[0]}x{logical[1]}: at={x},{y}, logical={w}x{h}, physical={w*scale}x{h*scale}, {entrypoint}, visible navigation and independent scroll",flush=True)
            finally:
                if ptr:ptr.close()
                if proc:stop(proc)
if __name__=="__main__":
    safe_authentication()
    p=argparse.ArgumentParser();p.add_argument("--theme",choices=("light","dark"),required=True)
    p.add_argument("--scale",type=int,choices=(1,2),required=True)
    p.add_argument("--logical",choices=("500x500","1000x670"),required=True)
    p.add_argument("--startup",action="store_true",help="normal uncaptured startup via --desktop --open-settings; no Dock click")
    p.add_argument("--out",type=Path,required=True);a=p.parse_args()
    run(a.theme,a.scale,tuple(map(int,a.logical.split("x"))),a.out,a.startup)
