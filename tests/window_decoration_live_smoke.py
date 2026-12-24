#!/usr/bin/env python3
"""Real xdg-decoration protocol, server chrome, stacking and native parity QA."""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import tempfile
import time

from dock_catalog_live_smoke import ANCHOR, LiveDock, WAYLAND, descriptor, png, xdg_protocol
from file_menu_smoke import ROOT, prepare
from nested_smoke import Pointer
from notification_layout_live_smoke import compact_window
from notification_live_smoke import compositor
from notification_motion_smoke import fast_click
from settings_smoke import read_screen
from window_advanced_integration_smoke import physical_drag

MANAGED="org.veyra.qa.ServerDecor"
HEADER=30
NATIVE_HEADER=53
CONTROLS=((19,15),(42,15),(65,15))
NATIVE_CONTROLS=((19,26),(42,26),(65,26))
HEADER_TRACE = re.compile(r"window decoration bounds x=(-?\d+) y=(-?\d+) w=(\d+) h=(\d+)")
SERVER=(49,125,135)
CLIENT=(74,131,190)
CSD_HEAD=(24,68,113)
BARE=(152,44,107)
SSD_ICON=(18,182,147)
PARK=(850,480)
DECO_ACTION="window decoration action "
COMMIT = re.compile(r"commit mode=(\d+) size=(\d+)x(\d+) max=(\d) full=(\d) resizing=(\d) active=(\d)")
DOCK_SLOT = re.compile(r"dock external slot id=org\.veyra\.qa\.ServerDecor index=\d+ center=(\d+),(\d+)")
CLIENT_PID = re.compile(r"^start pid=(\d+)$",re.M)


def prepare_fixture(stage,theme,*,popup=False):
    env=prepare(stage,theme)
    generated=stage/"generated"
    generated.mkdir(mode=0o700)
    alternatives=(
        Path("/usr/share/wayland-protocols/unstable/xdg-decoration/xdg-decoration-unstable-v1.xml"),
        Path("/usr/share/qt6/wayland/protocols/xdg-decoration/xdg-decoration-unstable-v1.xml"),
    )
    decoration=next((p for p in alternatives if p.is_file()),None)
    assert decoration, "Install the public xdg-decoration-v1 protocol XML"
    sources=[]
    for name,xml in (("xdg-shell",xdg_protocol()),("xdg-decoration",decoration)):
        header=generated/f"{name}-client-protocol.h"
        source=generated/f"{name}-protocol.c"
        for mode,output in (("client-header",header),("private-code",source)):
            subprocess.run(["wayland-scanner",mode,xml,output],check=True,timeout=10)
        sources.append(source)
    libs=shlex.split(subprocess.check_output(["pkg-config","--cflags","--libs","wayland-client"],
                                           text=True,timeout=8))
    managed=stage/"veyra-dock-test-client"
    subprocess.run(
        ["cc","-std=c11","-Wall","-Wextra","-Wno-unused-parameter","-Werror","-I",generated,
         *(["-DVEYRA_QA_POPUP"] if popup else []),ROOT/"tests/window_decoration_test_client.c",*sources,"-o",managed,*libs],
        check=True,timeout=15,
    )
    managed.chmod(0o700)
    peer=stage/"decoration-peer"
    shutil.copyfile(managed,peer)
    peer.chmod(0o700)
    pixmaps=stage/"pixmaps"
    pixmaps.mkdir(mode=0o700)
    png(pixmaps/"veyra-decor-qa.png",SSD_ICON)
    entry=stage/f"{MANAGED}.desktop"
    entry.write_text(descriptor("DecorQA",managed,"Icon=veyra-decor-qa\n"))
    entry.chmod(0o600)
    env.update(VEYRA_TEST_XVFB="1",VEYRA_SPOTLIGHT_TRACE="1",VEYRA_EXTERNAL_CHROME_TRACE="1",
               VEYRA_WINDOW_MOTION_TRACE="1",VEYRA_REDUCE_MOTION="1",
               VEYRA_SPOTLIGHT_TEST_APPS=str(stage),VEYRA_DOCK_TEST_CLIENT="1",
               XKB_DEFAULT_LAYOUT="us",DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={stage/'no-system-bus'}",
               DBUS_SESSION_BUS_ADDRESS=f"unix:path={stage/'no-session-bus'}")
    return env


def exact_bounds(pixels,roi,rgb):
    x,y,w,h=roi
    stride,payload=pixels.read(roi)
    pattern=bytes(reversed(rgb))
    xmin,xmax=10000,-1
    occupied=[]
    for yy in range(h):
        row=payload[yy*stride:yy*stride+4*w]
        left=row.find(pattern)
        while left>=0 and left%4:
            left=row.find(pattern,left+1)
        right=row.rfind(pattern)
        while right>=0 and right%4:
            right=row.rfind(pattern,0,right+2)
        if left>=0 and right-left>=25*4:
            xmin=min(xmin,x+left//4)
            xmax=max(xmax,x+right//4+1)
            occupied.append(y+yy)
    if len(occupied)>=13:
        return xmin,occupied[0],xmax,occupied[-1]+1
    return None


def repoint(rect,local):
    return rect[0]+local[0],rect[1]+local[1]


def chrome_point(content,index,*,native=False):
    controls=NATIVE_CONTROLS if native else CONTROLS
    height=NATIVE_HEADER if native else HEADER
    rel=controls[index]
    return content[0]+rel[0],content[1]-height+rel[1]


def chrome_colors(pixels,content,size=6,*,native=False):
    groups=[]
    for i in range(3):
        x,y=chrome_point(content,i,native=native)
        _,raw=pixels.read((x-size//2,y-size//2,size,size))
        groups.append(tuple((r,g,b) for b,g,r in zip(raw[0::4],raw[1::4],raw[2::4])))
    return tuple(groups)


def active_rgb(samples):
    red,yellow,green=samples
    return (
        sum(r>180 and r-g>55 and r-b>55 for r,g,b in red)>=10
        and sum(r>180 and g>120 and g-b>78 for r,g,b in yellow)>=10
        and sum(g>148 and g-r>35 and g-b>54 for r,g,b in green)>=10
    )


def locate_shared_lamps(probe,exact):
    # Note windows have a per-application position, not the fixed origin
    # of a third-party window. Find exact 6x6 red lamp sample in the native
    # framebuffer, then independently require the full color trio.
    left,top,width,height=(0,28,810,402)
    stride,data=probe.read((left,top,width,height))
    needle=b"".join(bytes((b,g,r)) for r,g,b in exact[0][:6])
    first=needle[:3]
    for row in range(height-6):
        data_row=data[row*stride:row*stride+width*4]
        i=data_row.find(first)
        while i>=0:
            if i%4==0 and i>=16*4 and i<=stride-54*4:
                channels=b"".join(data_row[j:j+3] for j in range(i,i+6*4,4))
                if channels==needle:
                    x=left+i//4+3-NATIVE_CONTROLS[0][0]
                    y=top+row+3-NATIVE_CONTROLS[0][1]
                    candidate=(x,y+NATIVE_HEADER,0,0)
                    if x>=0 and y>=25 and chrome_colors(probe,candidate,native=True)==exact:
                        return candidate
            i=data_row.find(first,i+1)
    return None


def crop(frame,rect):
    x,y,w,h=rect
    return b"".join(frame[(yy*1000+x)*3:(yy*1000+x+w)*3] for yy in range(y,y+h))


class Decorations(LiveDock):
    @property
    def managed(self):
        return self.catalog/"veyra-dock-test-client-server.events"

    def events_text(self,path=None):
        path=path or self.managed
        return path.read_text() if path.is_file() else ""

    def case_trace(self,token,offset=0,path=None):
        return self.wait(lambda:token in self.events_text(path)[offset:], f"no real client event {token!r}")

    def config(self,offset,check,path=None):
        return self.wait(lambda: next((tuple(map(int,x.groups())) for x in COMMIT.finditer(
            self.events_text(path)[offset:]) if check(tuple(map(int,x.groups())))),None),
            "client did not commit requested protocol window state")

    def pixels_in(self,rgb):
        return exact_bounds(self.probe,(0,25,self.width,580),rgb)

    def visible(self,rgb):
        return self.wait(lambda:self.pixels_in(rgb),f"no physical client pixels for RGB {rgb}")

    def parked(self):
        self.ptr.move(PARK[0] if self.width>400 else 380,PARK[1])
        time.sleep(.29)

    def action_at(self,position,action):
        at=len(self.trace())
        self.ptr.click(*position)
        self.marker(DECO_ACTION+action,at)

    def ensure_no_input(self,before,path=None):
        assert self.events_text(path).count("content-button ")==before,self.events_text(path)

    def width_change(self,width):
        offset=len(self.trace())
        compact_window(self.ptr,width)
        self.wait(lambda: any((int(x)<390)==(width==390) for x,y in ANCHOR.findall(self.trace()[offset:])),
                  f"host window did not become {width}px")
        self.width=width
        self.parked()

    def start_ssd(self):
        self.search("DecorQA")
        before=len(self.trace())
        fast_click(self.ptr,(414,150))
        self.marker(CLOSED_MARK,before)
        self.marker(f"dock external mapped id={MANAGED}",before)
        self.case_trace("decoration mode=2")
        self.config(0,lambda s:s==(2,316,210,0,0,0,1))
        pid=int(CLIENT_PID.search(self.events_text())[1])
        assert Path(f"/proc/{pid}/exe").resolve()==self.catalog/"veyra-dock-test-client"
        self.parked()
        return pid

    @contextmanager
    def peer(self,env,mode):
        nested=WAYLAND.search(self.trace())[1]
        exe=self.catalog/"decoration-peer"
        path=self.catalog/f"decoration-peer-{mode}.events"
        launch={**env,"WAYLAND_DISPLAY":nested}
        for key in ("DISPLAY","XAUTHORITY","WAYLAND_SOCKET","LD_PRELOAD","LD_LIBRARY_PATH"):
            launch.pop(key,None)
        child=subprocess.Popen([exe,mode],env=launch,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
        try:
            self.case_trace("commit mode=",path=path)
            yield child,path
        finally:
            if child.poll() is None:
                child.terminate()
            child.wait(timeout=5)

    def live_dock_center(self):
        return self.wait(lambda:tuple(map(int,DOCK_SLOT.findall(self.trace())[-1]))
                         if DOCK_SLOT.findall(self.trace()) else None,"managed Dock slot absent")


CLOSED_MARK="desktop spotlight menu open=false"


def scenario(t,env):
    pid=t.start_ssd()
    anchored=t.visible(SERVER)
    assert anchored[1]>=HEADER+25, anchored
    assert (anchored[2]-anchored[0],anchored[3]-anchored[1])==(316,210),anchored
    expected_header=(anchored[0],anchored[1]-HEADER,316,HEADER)
    assert expected_header in [tuple(map(int,v)) for v in HEADER_TRACE.findall(t.trace())],t.trace()
    # Confirm the join in actual pixels as well as the logged layout. The
    # final header pixel cannot be the client body; the next one must be.
    join=anchored[1]
    _,paint=t.probe.read((anchored[0]+243,join-1,1,2))
    client_color=bytes(reversed(SERVER))
    assert paint[:3]!=client_color and paint[4:7]==client_color,(expected_header,paint)
    t.wait(lambda:active_rgb(chrome_colors(t.probe,anchored)), "shared three SSD traffic lights absent/incorrect")
    still=chrome_colors(t.probe,anchored)
    t.snapshot("external-server-side")
    t.ptr.move(*chrome_point(anchored,0))
    t.wait(lambda:chrome_colors(t.probe,anchored)!=still,"shared hover glyphs never rendered")
    t.snapshot("external-server-side-hover")
    t.parked()

    # Real client input confirms correct header-height offset and real focus.
    at=len(t.events_text())
    t.ptr.click(*repoint(anchored,(88,68)))
    t.case_trace("content-button state=1 button=272 at=88,68",at)
    t.ptr.key("F8")
    t.case_trace(f"received-f8 pid={pid}",at)
    buttons=t.events_text().count("content-button ")
    shift=(42,111)
    before_drag_uploads=t.trace().count("external chrome upload")
    physical_drag(t.ptr,(anchored[0]+188,anchored[1]-HEADER+HEADER//2),shift)
    moved=t.wait(lambda:(r if r and r[:2]==(anchored[0]+shift[0],anchored[1]+shift[1]) else None)
                 if (r:=t.pixels_in(SERVER)) else None,"painted titlebar did not perform exact actual drag")
    t.ensure_no_input(buttons)
    t.parked()
    t.snapshot("external-dragged")
    assert t.trace().count("external chrome upload")==before_drag_uploads, (
        "dragging a titlebar recreated its unchanged pixels",t.trace())

    before=len(t.events_text())
    t.action_at(chrome_point(moved,2),"maximize")
    max_config=t.config(before,lambda s:s[3:5]==(1,0) and s[1]>316 and s[2]>210)
    t.parked()
    maximized=t.visible(SERVER)
    assert maximized==(0,25+HEADER,1000,603),maximized
    assert max_config[1:3]==(1000,578-HEADER),max_config
    t.wait(lambda:active_rgb(chrome_colors(t.probe,maximized)),"maximize lost the actual SSD controls")
    t.snapshot("external-maximized")
    before=len(t.events_text())
    # Some traces label both directions toggle; Wayland commit is definitive.
    t.ptr.click(*chrome_point(maximized,2))
    t.config(before,lambda s:s[1:5]==(316,210,0,0))
    t.wait(lambda:t.pixels_in(SERVER)==moved,"restore did not return exact moved client geometry")
    t.ensure_no_input(buttons)

    before=len(t.events_text())
    t.action_at(chrome_point(moved,1),"minimize")
    t.wait(lambda:t.pixels_in(SERVER) is None,"yellow control left visible client pixels")
    t.wait(lambda:not active_rgb(chrome_colors(t.probe,moved)),"minimized client left ghost controls")
    t.snapshot("external-minimized")
    t.ptr.click(*t.live_dock_center())
    t.wait(lambda:t.pixels_in(SERVER)==moved,"Dock restore lost exact window geometry")
    t.ptr.key("F8")
    t.case_trace(f"received-f8 pid={pid}",before)
    assert t.events_text().count("start pid=")==1
    t.ensure_no_input(buttons)

    # Separate real CSD protocol peer covers another surface's header. Its
    # own title stays client-provided and primary click reaches only the top
    # surface rather than activating an obscured Close or focus.
    with t.peer(env,"client") as (peer,events):
        t.case_trace("decoration mode=1",path=events)
        csd=t.visible(CLIENT)
        overlap=chrome_point(moved,0)
        assert csd[0]<=overlap[0]<csd[2] and csd[1]<=overlap[1]<csd[3],(overlap,csd,moved)
        rgb=bytes(reversed(CLIENT))
        t.wait(lambda:t.probe.read((*overlap,1,1))[1][:3]==rgb,"upper CSD surface did not occlude lower header")
        t.parked()
        t.snapshot("external-header-occluded")
        peer_before=len(t.events_text(events))
        trace_before=len(t.trace())
        t.ptr.click(*overlap)
        t.case_trace("content-button state=1",peer_before,events)
        assert DECO_ACTION not in t.trace()[trace_before:], "covered lower titlebar intercepted click"
        assert "close-event" not in t.events_text()
        lower=(moved[0]+90,moved[3]-24)
        assert lower[1]>=csd[3],(lower,csd,moved)
        t.ptr.click(*lower)
        t.parked()
        t.wait(lambda:active_rgb(chrome_colors(t.probe,moved)),"raising lower client did not re-expose its chrome")
        t.snapshot("external-header-raised")
    t.parked()

    before=len(t.events_text())
    t.ptr.key("F6")
    t.case_trace("request-fullscreen",before)
    t.parked()
    time.sleep(.30)
    supports_fullscreen=any(int(m[5])==1 for m in COMMIT.finditer(t.events_text()[before:]))
    if supports_fullscreen:
        full=t.visible(SERVER)
        assert full[0]==0 and full[2]>=990 and full[1]<55,full
        assert not active_rgb(chrome_colors(t.probe,moved))
        t.snapshot("external-fullscreen")
    else:
        # The current nested compositor may correctly decline real fullscreen.
        # Do not present green/maximize or this negative case as fullscreen.
        assert t.pixels_in(SERVER)==moved
        assert active_rgb(chrome_colors(t.probe,moved))
    before=len(t.events_text())
    t.ptr.key("F6")
    t.case_trace("request-unfullscreen",before)
    if supports_fullscreen:
        t.config(before,lambda s:s[1:5]==(316,210,0,0))
    t.wait(lambda:t.pixels_in(SERVER)==moved,"fullscreen cycle unexpectedly moved the normal client")
    t.parked()

    # Actual compact output; same native header controls remain hittable.
    physical_drag(t.ptr,(moved[0]+171,moved[1]-HEADER+HEADER//2),(-42,-51))
    reanchored=t.visible(SERVER)
    assert reanchored[0]==anchored[0],(reanchored,anchored)
    t.width_change(390)
    compact=t.visible(SERVER)
    assert compact[2]<=390 and compact[1]-HEADER>=25,compact
    t.wait(lambda:active_rgb(chrome_colors(t.probe,compact)),"390px titlebar hit group missing")
    t.snapshot("external-compact")
    t.width_change(1000)
    restored_width=t.visible(SERVER)
    before=len(t.events_text())
    t.action_at(chrome_point(restored_width,0),"close")
    t.case_trace(f"close-event pid={pid}",before)
    t.case_trace(f"exit pid={pid}",before)
    t.wait(lambda:t.pixels_in(SERVER) is None,"red server close left visible pixels")
    t.parked()

    # Clean reference: no implicit duplicate server titlebar for genuine
    # client-side agreement or when a client never requests this protocol.
    for mode,ink,head in (("client",CLIENT,28),("bare",BARE,0)):
        before_frame=read_screen(draw_mouse=False)
        with t.peer(env,mode) as (peer,path):
            known=t.visible(ink)
            start=known[1]-head
            assert start>=25
            area=(known[0]+3,max(25,start-42),102,min(38,start-25))
            assert area[3]>=5,area
            assert crop(read_screen(draw_mouse=False),area)==crop(before_frame,area),(
                mode,"painted a second fake server bar above client content",area)
            if mode=="client":
                t.case_trace("decoration mode=1",path=path)
                assert t.probe.read((known[0]+60,start+10,1,1))[1][:3]==bytes(reversed(CSD_HEAD))
            else:
                assert "decoration mode=" not in t.events_text(path)
            t.snapshot("external-client-side" if mode=="client" else "external-no-protocol")
        t.parked()

    # Blender launched from outside Veyra lacks a verified Dock record.
    # Its shared header works, but yellow is disabled until restoration
    # could be guaranteed; never leave it invisibly stranded.
    with t.peer(env,"server") as (untracked,path):
        t.case_trace("decoration mode=2",path=path)
        loose=t.visible(SERVER)
        lamps=t.wait(lambda: groups if (groups:=chrome_colors(t.probe,loose))[0]==still[0] else None,
                     "untracked server-side client lost active close control")
        assert lamps[2]==still[2] and lamps[1]!=still[1], "only minimize should be unavailable"
        trace_at=len(t.trace())
        input_at=t.events_text(path).count("content-button ")
        t.ptr.click(*chrome_point(loose,1))
        t.parked()
        assert t.pixels_in(SERVER)==loose, "untracked server app was minimized without restore path"
        t.ensure_no_input(input_at,path)
        assert DECO_ACTION+"minimize" not in t.trace()[trace_at:]
        t.snapshot("external-untracked-disable-minimize")
        offset=len(t.events_text(path))
        t.action_at(chrome_point(loose,0),"close")
        t.case_trace(f"close-event pid={untracked.pid}",offset,path)
        assert untracked.wait(timeout=5)==0
    t.parked()

    # Compare the visible active lamp pixels against an actual existing
    # native app rather than approximating them from a Rust color literal.
    t.ptr.click(500,635)
    t.marker("dock launch local.veyra.Notes pid=")
    t.parked()
    t.snapshot("native-notes-shared")
    notes_bounds=t.wait(lambda:locate_shared_lamps(t.probe,still),
                        "native Notes and external SSD active light samples were not byte-identical")
    assert active_rgb(chrome_colors(t.probe,notes_bounds,native=True))
    t.ptr.click(*chrome_point(notes_bounds,0,native=True))
    return {"serverMode":2,"clientMode":1,"header":HEADER,"nativeHeader":NATIVE_HEADER,
            "centers":CONTROLS,"nativeLampPixelsExact":True,"actualHeaderAt":expected_header,
            "initial":anchored,"moved":moved,"maximized":maximized,"maximizedContent":max_config[1:3],
            "compact":compact,"samePid":pid,
            "fullscreenSupported":supports_fullscreen,"nativeChromeAt":[notes_bounds[0],notes_bounds[1]-NATIVE_HEADER],
            "dragTextureUploads":0}


def main():
    cli=argparse.ArgumentParser()
    cli.add_argument("--theme",choices=("light","dark"),required=True)
    cli.add_argument("--out",type=Path)
    args=cli.parse_args()
    auth=Path(os.environ.get("XAUTHORITY","/missing"))
    assert (os.environ.get("VEYRA_TEST_XVFB")=="1" and os.environ.get("DISPLAY","").startswith(":")
            and auth.is_file() and auth.parent.name.startswith("xvfb-run.")), "use authenticated private Xvfb only"
    if args.out:
        args.out.mkdir(exist_ok=True,parents=True)
    with tempfile.TemporaryDirectory(prefix="veyra-dock-catalog.",dir="/tmp") as tmp:
        stage=Path(tmp)
        env=prepare_fixture(stage,args.theme)
        with compositor(stage,env) as (proc,log):
            pointer=Pointer()
            try:
                pointer.focus_outer()
                report=scenario(Decorations(proc,log,pointer,stage,args.out),env)
            finally:
                pointer.close()
                if args.out:
                    shutil.copyfile(log,args.out/"native.log")
                    for event in stage.glob("*.events"):
                        shutil.copyfile(event,args.out/event.name)
        print(json.dumps(report,ensure_ascii=False))
        if args.out:
            (args.out/"acceptance.json").write_text(json.dumps(report,indent=2)+"\n")
    print(f"PASS {args.theme}: negotiated SSD, real native controls, CSD occlusion and compact")


if __name__=="__main__":
    main()
