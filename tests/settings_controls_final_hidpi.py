#!/usr/bin/env python3
"""Actual 2× native Settings controls on fit-to-output private Xvfb.
Launch through native Dock, use measured hit rects and typed fixture only.
"""
import argparse,json,re,subprocess,tempfile,time
from pathlib import Path
from dock_stateful_live_smoke import safe_authentication,StatefulDock
from settings_controls_live_smoke import Controls,env_for,ROW,kind_matches,pointer_position
from native_control_capture import ROOT,wait_log,verify_root_geometry,stop
from notification_layout_live_smoke import compact_window
from nested_smoke import Pointer
from settings_pages_live_smoke import RECT,box,center
from dock_preferences_native_smoke import ROW as DOCK_ROW,saved

LOGICAL=(620,500); PHYSICAL=(1240,1000)

def exercise(theme,out):
    out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-settings-controls-native2.",dir="/tmp") as tmp:
        stage=Path(tmp)
        env=env_for(stage,theme,delay=150,start="sound")
        env.update(WINIT_X11_SCALE_FACTOR="2",WAYLAND_DEBUG="client")
        log=out/"native.log"; proc=ptr=None
        with log.open("w") as output:
            try:
                proc=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop"],cwd=ROOT,env=env,stdout=output,stderr=output,stdin=subprocess.DEVNULL)
                wait_log(proc,log,"desktop frame ready 2000x1340",timeout=25)
                ptr=Pointer();ptr.focus_outer()
                # Resize the real private outer window (not debug capture
                # mode, which deliberately has no active hardware broker).
                compact_window(ptr,*PHYSICAL)
                time.sleep(.5);verify_root_geometry(ptr,PHYSICAL)
                t=StatefulDock(proc,log,ptr,stage,out)
                s=Controls(t,scale=2);s.host_height=LOGICAL[1]
                match=t.wait(lambda: next((m for m in reversed(re.findall(r"local\.veyra\.Settings:(\d+),(\d+)",t.trace())) if int(m[1])<500),None),"actual resized Dock geometry missing")
                at=len(t.trace());s.fast_screen_click(tuple(map(int,match)))
                m=t.wait(lambda:re.search(r"dock launch local\.veyra\.Settings pid=(\d+)",t.trace()[at:]),"actual Settings Dock launch missing")
                s.pid=int(m[1])
                m=t.wait(lambda:re.search(r"client surface mapped (\d+)x(\d+)",t.trace()[at:]),"native Settings map missing")
                s.size=tuple(map(int,m.groups()))
                t.marker(f"ready={s.size[0]}x{s.size[1]}",at)
                s.page("sound",at,0,0)
                assert s.size[0]<=LOGICAL[0] and s.size[1]<=LOGICAL[1]
                s.settle(park=False)
                # The adaptive placement trace is measured compositor
                # geometry. Confirm the actual active traffic lamp at its
                # physical coordinate; never crop a guessed old rect.
                placement=re.search(r"settings initial placement constrained=true at=(\d+),(\d+) logical=(\d+)x(\d+)",t.trace()[at:])
                assert placement and tuple(map(int,placement.groups()[2:]))==s.size
                s.origin=tuple(map(int,placement.groups()[:2]))
                def red_at_origin():
                    _,px=t.probe.read(((s.origin[0]+16)*2,(s.origin[1]+23)*2,14,14))
                    return sum(r>150 and r>g+33 and r>b+33 for b,g,r in zip(px[0::4],px[1::4],px[2::4]))>20
                t.wait(red_at_origin,"real active native 2x lamp absent at traced origin")
                s.wait_state({"volume":55,"output-mute":False})
                def ensure(kind,from_at=0):
                    for _ in range(5):
                        if any(kind_matches(m[1],kind) for m in ROW.finditer(s.trace()[from_at:])):
                            return
                        s.scroll("content",1,2)
                    raise AssertionError(f"{kind} actual control never visible")
                ensure("volume",at)
                r=s.control_rect("volume")
                assert r[3]==24,r
                center_x=s.rail_point("volume",50)[0]
                # Deliberately click the upper expanded hit area outside
                # the 16-point painted thumb; broker must confirm same 50.
                s.change("volume",50,activate=lambda:s.fast_click((center_x,r[1]+1)),expected={"volume":50})
                s.snapshot("sound-expanded-hit-50")
                def route(query,page):
                    begin=s.query(query,1)
                    ptr.key("Return")
                    s.page(page,begin)
                    # This audio/brightness broker publishes authoritative
                    # snapshots; it deliberately does not require the separate
                    # typed data worker on Display. Wait for broker below.
                    s.settle()
                    return begin
                begin=route("display","display")
                s.wait_state({"brightness":72})
                ensure("brightness",begin)
                r=s.control_rect("brightness");assert r[3]==24,r
                s.change("brightness",50,expected={"brightness":50})
                s.snapshot("display-50")
                for query,page in (("wifi","wifi"),("bluetooth","bluetooth")):
                    route(query,page)
                    s.snapshot(page+"-readonly")
                begin=route("dock","dock")
                # Private persisted preference toggle through actual 2x visible
                # row hit. Scroll only if the adaptive panel extends below it.
                for _ in range(5):
                    items={m[1]:box(m.groups()[1:]) for m in DOCK_ROW.finditer(s.trace()[begin:])}
                    if "indicators" in items:break
                    s.scroll("content",1,2)
                else:raise AssertionError("Dock indicator switch never visible")
                s.fast_click(center(items["indicators"]))
                t.marker("settings dock preference indicators=0")
                t.wait(lambda:saved(stage,[100,100,0,0,0]),"private 2x toggle did not persist")
                s.snapshot("dock-switch-persisted")
                pw,ph=(n*2 for n in s.size)
                trace=s.trace()
                assert re.search(rf"create_buffer\([^\n]*, {pw}, {ph}, {pw*4},",trace) and "set_buffer_scale(2)" in trace, "not a real 2× Wayland buffer"
                result={"theme":theme,"logicalWindow":s.size,"physicalBuffer":(pw,ph),
                    "physicalOutput":PHYSICAL,"actualNativeScale":2,"expandedHit50":True,
                    "brightness50":True,"privateTogglePersisted":True,"captureHashes":s.capture_hashes}
                (out/"acceptance.json").write_text(json.dumps(result,ensure_ascii=False,indent=2)+"\n")
                print(f"PASS {theme} native true 2× controls on adaptive output: {result}",flush=True)
            finally:
                if ptr:ptr.close()
                if proc:stop(proc)

def main():
    safe_authentication()
    p=argparse.ArgumentParser(description=__doc__);p.add_argument("--theme",required=True,choices=("light","dark"));p.add_argument("--out",type=Path,required=True);a=p.parse_args()
    exercise(a.theme,a.out)
if __name__=="__main__":main()
