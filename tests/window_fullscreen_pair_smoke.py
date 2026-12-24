#!/usr/bin/env python3
"""Real xdg fullscreen and desktop tiling on a private Veyra Winit output."""
import argparse
from pathlib import Path
import tempfile
import time
from window_decoration_live_smoke import (Decorations,prepare_fixture,SERVER,CLIENT,BARE,
                                         exact_bounds,compositor,Pointer)
from window_advanced_integration_smoke import physical_drag
from dock_stateful_live_smoke import safe_authentication
from notification_layout_live_smoke import compact_window

def chord(p, key):
    def emit(name,down):
        code=p.lib.XKeysymToKeycode(p.d,p.lib.XStringToKeysym(name.encode()))
        assert code
        p.test.XTestFakeKeyEvent(p.d,code,down,0)
    for k,d in (("Control_L",1),("Super_L",1),(key,1),(key,0),("Super_L",0),("Control_L",0)):
        emit(k,d)
    p.lib.XFlush(p.d)

def spaces_scenario(t):
    from window_spaces_live_smoke import ADD,SWITCH,parsed_strip,fast_chord
    def center(r):
        x,y,w,h=r
        return x+w//2,y+h//2
    def wait_strip(start, predicate):
        return t.wait(lambda:m if (m:=parsed_strip(t.trace()[start:])) and predicate(m) else None,"real Spaces strip did not reach expected state")
    t.start_ssd()
    at=len(t.trace());t.ptr.key("F3")
    collapsed=wait_strip(at,lambda m:len(m["cards"])==1)
    t.ptr.move(*center(collapsed["rect"]))
    expanded=wait_strip(at,lambda m:m["expanded"] and m["plus"])
    mark=len(t.trace());t.ptr.click(*center(expanded["plus"]))
    t.wait(lambda:ADD.search(t.trace()[mark:]),"create real second Space")
    wait_strip(mark,lambda m:len(m["cards"])==2)
    t.ptr.key("Escape");time.sleep(.3)
    off=len(t.events_text());t.ptr.key("F6");t.config(off,lambda s:s[1:5]==(1000,670,0,1))
    ink=lambda pt:tuple(reversed(t.probe.read((*pt,1,1))[1][:3]))
    pts=((6,6),(500,635),(821,12),(790,630))
    t.wait(lambda:all(ink(pt)==SERVER for pt in pts),"first Space absent fullscreen")
    at=len(t.trace());fast_chord(t.ptr,"Control_L","Right");t.wait(lambda:SWITCH.search(t.trace()[at:]),"switch from fullscreen Space")
    t.wait(lambda:all(ink(pt)!=SERVER for pt in pts),"fullscreen leaked onto second Space")
    pos=tuple(map(int,__import__("spotlight_live_smoke").ANCHOR.findall(t.trace())[-1]))
    mark=len(t.trace());t.ptr.click(*pos);t.marker("desktop spotlight menu open=true",mark);t.ptr.key("Escape");t.marker("desktop spotlight menu open=false",mark)
    at=len(t.trace());fast_chord(t.ptr,"Control_L","Left");t.wait(lambda:SWITCH.search(t.trace()[at:]),"return to fullscreen Space")
    t.wait(lambda:all(ink(pt)==SERVER for pt in pts),"focused fullscreen did not reappear")
    off=len(t.events_text());t.ptr.key("F6");t.config(off,lambda s:s[4]==0)
    print("PASS 2 genuine Spaces: full pixels on #1, normal interactive Spotlight and no full pixels on #2; returning restores fullscreen/focus.")

def scenario(t,env):
    t.start_ssd()
    orig=t.visible(SERVER)
    full=lambda s:s[1:5]==(1000,670,0,1)
    get=lambda xy:tuple(reversed(t.probe.read((*xy,1,1))[1][:3]))
    corners=[(6,6),(990,8),(6,661),(990,661),(500,635),(821,12)]
    off=len(t.events_text());t.ptr.key("F6");t.config(off,full)
    t.wait(lambda:all(get(pt)==SERVER for pt in corners),"shell/SSD leaked over real fullscreen")
    t.snapshot("app-request-fullscreen")
    # Both former shell hot zones must now be actual content.
    off=len(t.events_text());t.ptr.click(821,12);t.ptr.click(500,635)
    t.wait(lambda:t.events_text()[off:].count("content-button ")>=4,"topbar/Dock swallowed fullscreen clicks")
    off=len(t.events_text());compact_window(t.ptr,800,540)
    t.config(off,lambda s:s[1:5]==(800,540,0,1))
    t.wait(lambda: get((790,530))==SERVER and get((6,6))==SERVER,"resized fullscreen output")
    off=len(t.events_text());compact_window(t.ptr,1000,670);t.config(off,full)
    off=len(t.events_text());t.ptr.key("F6");t.config(off,lambda s:s[1:5]==(316,210,0,0))
    t.wait(lambda:t.pixels_in(SERVER)==orig,"normal origin/size failed to restore")
    # A restored window formerly on the bottom-right must remain reachable
    # if the output shrank while fullscreen. The real peer still owns its size.
    physical_drag(t.ptr,(orig[0]+150,orig[1]-15),(770,465))
    moved=t.wait(lambda:r if (r:=t.pixels_in(SERVER)) and r[0]>500 and r[1]>300 else None,"fixture did not move")
    off=len(t.events_text());t.ptr.key("F6");t.config(off,full)
    off=len(t.events_text());compact_window(t.ptr,430,360)
    t.config(off,lambda s:s[1:5]==(430,360,0,1))
    off=len(t.events_text());t.ptr.key("F6");t.config(off,lambda s:s[1:5]==(316,210,0,0))
    r=t.wait(lambda:r if (r:=exact_bounds(t.probe,(0,0,430,360),SERVER)) and r[2]-r[0]==316 and r[3]-r[1]==210 and r[1]-30>=25 and r[3]<=354 else None,"normal frame outside shrunken work area")
    assert r!=moved
    compact_window(t.ptr,1000,670);time.sleep(.35);orig=t.visible(SERVER)
    # Green fill is not fullscreen. Round trip through compositor fullscreen
    # must restore this *previous mode*, not unconditionally return to normal.
    t.ptr.click(orig[0]+65,orig[1]-15)
    t.config(off,lambda s:s[3:5]==(1,0))
    off=len(t.events_text());chord(t.ptr,"f");t.config(off,full)
    t.wait(lambda:all(get(pt)==SERVER for pt in corners),"shortcut fullscreen did not cover output")
    off=len(t.events_text());t.ptr.key("Escape");t.config(off,lambda s:s[3:5]==(1,0))
    fill=t.visible(SERVER);assert fill[0]==0 and fill[1]==55,fill
    t.ptr.click(fill[0]+65,fill[1]-15)
    t.wait(lambda:t.pixels_in(SERVER)==orig,"restore from original Fill corrected incorrectly")
    # No phantom peer: a single window remains untouched on the pair shortcut.
    chord(t.ptr,"Left");time.sleep(.18);assert t.pixels_in(SERVER)==orig
    with t.peer(env,"client") as (_,peer):
        t.visible(CLIENT)
        off0=len(t.events_text());off1=len(t.events_text(peer));chord(t.ptr,"Left")
        t.config(off0,lambda s:s[1:5]==(500,548,0,0));t.config(off1,lambda s:s[1:5]==(500,578,0,0),peer)
        # One client-side and one server-side window: their outer top and
        # bottom agree even though only one needs compositor chrome.
        both=lambda: (t.pixels_in(SERVER),t.pixels_in(CLIENT))
        t.wait(lambda: both()==((500,55,1000,603),(0,53,500,603)),f"real pair not presented: {both()}")
        assert get((500,635))!=SERVER
        t.snapshot("two-real-windows")
        off0=len(t.events_text());off1=len(t.events_text(peer));chord(t.ptr,"Right")
        t.wait(lambda: both()==((0,55,500,603),(500,53,1000,603)),"reverse actual pair failed")
    # Before the very first buffer commit no normal client size exists:
    # unset_fullscreen must allow the client to choose its first native size.
    with t.peer({**env,"VEYRA_QA_INITIAL_FULLSCREEN":"1"},"bare") as (_,peer):
        t.config(0,full,peer)
        t.wait(lambda:all(get(pt)==BARE for pt in corners),"pre-map fullscreen didn't own output")
        off=len(t.events_text(peer));t.ptr.key("F6")
        t.config(off,lambda s:s[1:5]==(316,210,0,0),peer)
        assert t.visible(BARE) is not None
    print("PASS xdg fullscreen/restore; hidden shell routes input; retained Fill; keyboard fullscreen/Escape; 2 real peers tile+swap; no phantom.")

if __name__=="__main__":
    safe_authentication()
    cli=argparse.ArgumentParser();cli.add_argument("--theme",choices=("light","dark"),required=True);cli.add_argument("--out",type=Path)
    cli.add_argument("--spaces",action="store_true");a=cli.parse_args()
    if a.out:a.out.mkdir(exist_ok=True,parents=True)
    with tempfile.TemporaryDirectory(prefix="veyra-dock-catalog.",dir="/tmp") as tmp:
        stage=Path(tmp);env=prepare_fixture(stage,a.theme)
        with compositor(stage,env) as (proc,log):
            p=Pointer()
            try:
                p.focus_outer();t=Decorations(proc,log,p,stage,a.out)
                if a.spaces:spaces_scenario(t)
                else:scenario(t,env)
            finally:p.close()
