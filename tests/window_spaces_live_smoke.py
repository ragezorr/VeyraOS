#!/usr/bin/env python3
"""Independent real Wayland/Xvfb acceptance of native Veyra Spaces.

No host workspace API, user files or app session is used. All windows in
functional tests are actual disposable xdg_toplevels. Native screenshot
fixtures open the real Rust Files, Notes and Settings in isolated HOME.
"""
import argparse
import json
import re
import statistics
import subprocess
from pathlib import Path
import tempfile
import time

from dock_catalog_live_smoke import APPS, ROGUE, center, executable_name, fixtures
from dock_perf import TRACE, percentile
from dock_stateful_live_smoke import native_run, safe_authentication
from file_menu_smoke import prepare
from notification_layout_live_smoke import compact_window
from window_overview_live_smoke import (
    AMBER, COBALT, CLOSE, OPEN, SWITCH_OPEN, SWITCH_CLOSE, color_bbox, keyhold, launch,
    idle_frames, resize_reference, switcher_open, switcher_step, switcher_close, xywh_center,
)

JADE=executable_name(2)
CLIENTS=(COBALT,AMBER,ROGUE,JADE)
INK={
    "cobalt-1":(38,119,191), "cobalt-2":(162,87,220), "amber":(218,141,30),
    "rogue":(207,80,41), "jade":(24,158,118),
}
RECT=r"(-?\d+),(-?\d+) (\d+)x(\d+)"
STRIP=re.compile(r"spaces strip expanded=(true|false) current=(\d+) rect="+RECT)
CARD=re.compile(r"spaces card id=(\d+) active=(true|false) rect="+RECT+
                r" thumbnail=(?:"+RECT+r"|none) close=(?:"+RECT+r"|none)")
PLUS=re.compile(r"spaces plus rect=(?:"+RECT+r"|none)")
ADD=re.compile(r"space add id=(\d+) current=(\d+) total=(\d+)")
SWITCH=re.compile(r"space switch from=(\d+) to=(\d+) reverse=(true|false)")
REMOVE=re.compile(r"space remove id=(\d+) destination=(\d+) current=(\d+)")
MOVE=re.compile(r"space move surface=(\S+) from=(\d+) to=(\d+)")
PREVIEW=re.compile(r"overview window surface=(\S+) preview="+RECT+r" desk=(\d+)")
PARK=(12,350)


def rect(groups):
    return tuple(map(int,groups)) if all(v is not None for v in groups) else None


def height(t):
    return getattr(t,"height",670)


def inside(t,b):
    if b is None:
        return True
    x,y,w,h=b
    return 0<=x and 0<=y and w>0 and h>0 and x+w<=t.width and y+h<=height(t)


def nonoverlap(a,b):
    x,y,w,h=a
    X,Y,W,H=b
    return min(x+w,X+W)<=max(x,X) or min(y+h,Y+H)<=max(y,Y)


def marks(t):
    return {client:len(t.events(client)) for client in CLIENTS}


def no_client_input(t,at,keys=()):
    for client,offset in at.items():
        delta=t.events(client)[offset:]
        assert "window-button" not in delta,("modal button leaked",client,delta)
        for code in keys:
            assert not re.search(fr"window-key id=\d+ code={code} ",delta),("modal key leaked",client,delta)


def focus(t,client,window,pid):
    before=marks(t)
    t.ptr.key("F8")
    assert t.window_event(client,"window-f8",window,before[client])==pid
    for other in CLIENTS:
        if other!=client:
            assert "window-f8" not in t.events(other)[before[other]:],t.events(other)


def desktop_marker(t,name,ink=INK):
    return color_bbox(t.probe,(0,25,t.width,height(t)-95),ink[name])


def desktop(t,expected,positions=None,*,snap=None):
    t.settle(park=False)
    measured={name:desktop_marker(t,name) for name in INK}
    assert {name for name,b in measured.items() if b is not None}==set(expected),(
        "actual desktop paint is not isolated",expected,measured)
    if positions:
        for name,box in positions.items():
            assert measured[name]==tuple(box),(name,measured[name],box,"transferred window moved unexpectedly")
    if snap:
        t.snapshot(snap)
    return {name:b for name,b in measured.items() if b is not None}


def place(t,name,target):
    """Move currently focused synthetic bare xdg_toplevel via real Alt+drag."""
    measured=t.wait(lambda:desktop_marker(t,name),f"client {name} not painted")
    origin=(measured[0]-11,measured[1])
    dx,dy=target[0]-origin[0],target[1]-origin[1]
    x,y=center(measured)
    t.ptr.move(x,y)
    t.ptr.hold_key("Alt_L",1)
    try:
        t.ptr.button(1)
        t.ptr.move(x+dx//2,y+dy//2)
        t.ptr.move(x+dx,y+dy)
        t.ptr.button(0)
    finally:
        t.ptr.hold_key("Alt_L",0)
    expected=(measured[0]+dx,measured[1]+dy,measured[2]+dx,measured[3]+dy)
    t.wait(lambda:desktop_marker(t,name)==expected,f"real drag could not place {name} at {target}")
    t.settle()
    return expected


def parsed_strip(log):
    records=list(STRIP.finditer(log))
    if not records:
        return None
    found=records[-1]
    tail=log[found.end():]
    cards={}
    for item in CARD.finditer(tail):
        g=item.groups()
        ident=int(g[0])
        thumbnail=rect(g[6:10])
        if thumbnail and (thumbnail[2]==0 or thumbnail[3]==0):
            thumbnail=None  # collapsed chip intentionally has no image
        cards[ident]={"active":g[1]=="true","rect":rect(g[2:6]),
                      "thumbnail":thumbnail,"close":rect(g[10:14])}
    plus=PLUS.search(tail)
    if not cards or not plus:
        return None
    return {"expanded":found[1]=="true","current":int(found[2]),
            "rect":rect(found.groups()[2:]),"cards":cards,"plus":rect(plus.groups()),
            "offset":found.start()}


class Mission:
    def __init__(self,t):
        self.t=t
        self.open_at=0
        self.active=False
        self.window_ids={}
    def trace(self):
        return self.t.trace()
    def state(self,*,expanded=None,ids=None,current=None,after=0):
        def match():
            m=parsed_strip(self.trace())
            if not m or m["offset"]<after:
                return None
            if expanded is not None and m["expanded"]!=expanded:
                return None
            if ids is not None and tuple(m["cards"])!=tuple(ids):
                return None
            if current is not None and m["current"]!=current:
                return None
            return m
        m=self.t.wait(match,"actual Spaces strip geometry not presented")
        assert m["current"] in m["cards"],m
        assert [k for k,v in m["cards"].items() if v["active"]]==[m["current"]],m
        assert inside(self.t,m["rect"]) and inside(self.t,m["plus"]),m
        for i,card in enumerate(m["cards"].values()):
            assert inside(self.t,card["rect"]) and inside(self.t,card["thumbnail"]) and inside(self.t,card["close"]),m
            assert all(nonoverlap(card["rect"],prev["rect"]) for prev in list(m["cards"].values())[:i]),m
            if m["expanded"]:
                assert card["thumbnail"] is not None,m
        if len(m["cards"])==1:
            assert all(card["close"] is None for card in m["cards"].values()),"last desktop has destructive close"
        return m
    def open(self,expected=None):
        t=self.t
        self.open_at=len(self.trace())
        t.ptr.move(*PARK)
        t.ptr.key("F3")
        hit=t.wait(lambda:OPEN.search(self.trace()[self.open_at:]),"F3 failed to open Mission Control")
        assert hit[1]=="mission-control",hit.group(0)
        if expected is not None:
            assert int(hit[2])==expected,(hit.group(0),expected)
        t.settle(park=False)
        self.active=True
        return self.state(after=self.open_at)
    def close(self):
        t=self.t
        if not self.active:
            return
        before=len(self.trace())
        input_at=marks(t)
        t.ptr.key("Escape")
        item=t.wait(lambda:CLOSE.search(self.trace()[before:]),"Mission Control Escape failed")
        assert item[1]=="none",item.group(0)
        t.settle(park=False)
        no_client_input(t,input_at,keys=(1,))
        self.active=False
    def expand(self):
        t=self.t
        state=self.state()
        if not state["expanded"]:
            x,y,w,h=state["rect"]
            t.ptr.move(x+w//2,y+h//2)
        return self.state(expanded=True)
    def park(self):
        t=self.t
        before=self.state()
        t.ptr.move(*PARK)
        # Golden Gate's expanded strip remains expanded until Mission
        # Control itself exits; do not demand invented hover-collapse.
        t.settle(park=False)
        return self.state(expanded=before["expanded"])
    def views(self,count,desk,*,after=None,names=None,snapshot=None):
        """Current desk's actual settled preview boxes and distinct pixels."""
        t=self.t
        if after is None:
            after=self.open_at
        def recent():
            wins=PREVIEW.findall(self.trace()[after:])
            wins=[(g[0],tuple(map(int,g[1:5]))) for g in wins if int(g[5])==desk]
            if count==0:
                return [] if not wins else None
            return wins[-count:] if len(wins)>=count and len(set(v[0] for v in wins[-count:]))==count else None
        if count==0:
            assert recent()==[],"empty desk still presented window preview"
            entries=[]
        else:
            entries=t.wait(recent,"actual current desktop preview layout absent")
        result={}
        for i,(token,b) in enumerate(entries):
            assert inside(t,b) and all(nonoverlap(b,p) for _,p in entries[:i]),entries
            if names is not None:
                candidates=[(name,mark) for name in names
                            if (mark:=color_bbox(t.probe,b,INK[name]))]
                assert len(candidates)==1,(token,b,names,candidates)
                name,marker=candidates[0]
                assert name not in result,(name,entries)
                result[name]={"surface":token,"preview":b,"marker":marker}
                self.window_ids.setdefault(name,token)
                assert self.window_ids[name]==token,(name,token,self.window_ids)
            else:
                result[token]={"surface":token,"preview":b}
        if names is not None:
            assert set(result)==set(names),(names,result)
        if snapshot:
            t.snapshot(snapshot)
            if t.output:
                (t.output/f"{snapshot}.json").write_text(json.dumps(
                  {"viewport":[t.width,height(t)],"desk":desk,"entries":result},
                  indent=2,ensure_ascii=False)+"\n")
        return result
    def thumbs(self,content,*,positions=None,snapshot=None):
        t=self.t
        s=self.expand()
        assert set(s["cards"])==set(content),(s,content)
        for desk,expected in content.items():
            thumb=s["cards"][desk]["thumbnail"]
            found={name:b for name in INK if (b:=color_bbox(t.probe,thumb,INK[name]))}
            assert set(found)==set(expected),("noncurrent thumbnail not real isolated content",desk,expected,found,s)
            if positions:
                x,y,w,h=thumb
                sx,sy=w/t.width,h/height(t)
                for name,marker in found.items():
                    original=positions[name]
                    want=(x+sx*original[0],y+sy*original[1],x+sx*original[2],y+sy*original[3])
                    assert all(abs(a-b)<4 for a,b in zip(marker,want)),(
                        "thumbnail does not preserve actual window placement",desk,name,marker,want)
        if snapshot:
            t.snapshot(snapshot)
            if t.output:
                (t.output/f"{snapshot}.json").write_text(json.dumps(s,ensure_ascii=False,indent=2)+"\n")
        return s
    def add(self):
        t=self.t
        before=self.expand()
        assert before["plus"] is not None,before
        original=set(before["cards"])
        current=before["current"]
        at=len(self.trace())
        input_at=marks(t)
        t.ptr.click(*xywh_center(before["plus"]))
        change=t.wait(lambda:ADD.search(self.trace()[at:]),"actual Spaces plus did not add desktop")
        new,active,total=map(int,change.groups())
        assert new not in original and active==current and total==len(original)+1,change.group(0)
        t.settle(park=False)
        self.state(ids=tuple(before["cards"])+(new,),current=current,after=at)
        no_client_input(t,input_at)
        return new
    def select(self,desk):
        t=self.t
        s=self.expand()
        current=s["current"]
        assert desk!=current and desk in s["cards"],(current,desk)
        at=len(self.trace())
        input_at=marks(t)
        t.ptr.click(*xywh_center(s["cards"][desk]["thumbnail"]))
        switch=t.wait(lambda:SWITCH.search(self.trace()[at:]),"thumbnail click didn't switch")
        assert tuple(map(int,switch.groups()[:2]))==(current,desk),switch.group(0)
        t.wait(lambda:CLOSE.search(self.trace()[at:]),"thumbnail selection did not dismiss Mission Control")
        t.settle(park=False)
        self.active=False
        no_client_input(t,input_at)
    def drag(self,preview,destination,*,snapshot=None):
        t=self.t
        # Caller supplies the actual current layout. A drag from initially
        # collapsed Mission may expand the strip; re-hit the presented
        # destination, not stale pre-expansion geometry.
        start=self.state()
        token=preview["surface"]
        point=xywh_center(preview["preview"])
        old=start["current"]
        assert destination!=old
        input_at=marks(t)
        at=len(self.trace())
        t.ptr.move(*point)
        t.ptr.button(1)
        try:
            t.ptr.move(point[0],max(8,point[1]//2))
            t.ptr.move(t.width//2,16)
            expanded=self.state(expanded=True)
            dest=xywh_center(expanded["cards"][destination]["thumbnail"])
            t.ptr.move(*dest)
            t.settle(park=False)
            if snapshot:
                t.snapshot(snapshot)
        finally:
            t.ptr.button(0)
        change=t.wait(lambda:MOVE.search(self.trace()[at:]),"drag to actual desktop thumbnail failed")
        assert change.groups()==(token,str(old),str(destination)),change.group(0)
        t.settle(park=False)
        self.state(current=old,after=at)
        assert CLOSE.search(self.trace()[at:]) is None,"drag transfer dismissed current Mission"
        no_client_input(t,input_at)
        return at
    def close_card(self,desk,*,snapshot=None):
        t=self.t
        s=self.expand()
        assert len(s["cards"])>1
        t.ptr.move(*xywh_center(s["cards"][desk]["thumbnail"]))
        def hover():
            state=parsed_strip(self.trace())
            return state if state and state["cards"].get(desk,{}).get("close") else None
        hovered=t.wait(hover,"hovered desktop did not expose its close control")
        if snapshot:
            t.snapshot(snapshot)
        at=len(self.trace())
        input_at=marks(t)
        t.ptr.click(*xywh_center(hovered["cards"][desk]["close"]))
        removed=t.wait(lambda:REMOVE.search(self.trace()[at:]),"actual close control didn't remove desktop")
        gone,destination,current=map(int,removed.groups())
        assert gone==desk and destination!=gone and destination in s["cards"],removed.group(0)
        expected=tuple(v for v in s["cards"] if v!=desk)
        t.settle(park=False)
        self.state(ids=expected,current=current,after=at)
        assert CLOSE.search(self.trace()[at:]) is None,"removal dismissed Mission Control"
        no_client_input(t,input_at)
        return destination,current,at


def adjacent(t,old,new,direction):
    mark=len(t.trace())
    at=marks(t)
    keyhold(t.ptr,"Control_L",direction)
    change=t.wait(lambda:SWITCH.search(t.trace()[mark:]),"Ctrl+Arrow did not switch real desktop")
    assert tuple(map(int,change.groups()[:2]))==(old,new),change.group(0)
    t.settle(park=False)
    no_client_input(t,at,keys=(105 if direction=="Left" else 106,))


def fast_chord(ptr,modifier,key):
    for name,down in ((modifier,1),(key,1),(key,0),(modifier,0)):
        code=ptr.lib.XKeysymToKeycode(ptr.d,ptr.lib.XStringToKeysym(name.encode()))
        assert code,name
        ptr.test.XTestFakeKeyEvent(ptr.d,code,down,0)
    ptr.lib.XFlush(ptr.d)


def slide_probe(t,one,two,positions):
    # Verify actual intermediate horizontal translation of a genuine
    # client marker during the transition, not only "animation=true".
    class Sample:
        def __init__(self,raw):
            self.raw=raw
        def read(self,roi):
            return self.raw
    roi=(0,25,t.width,height(t)-95)
    input_at=marks(t)
    mark=len(t.trace())
    start=time.monotonic()
    fast_chord(t.ptr,"Control_L","Right")
    intermediate=[]
    captured=None
    while time.monotonic()-start<.48:
        raw=t.probe.read(roi)
        frozen=Sample(raw)
        source=color_bbox(frozen,roi,INK["cobalt-1"])
        dest=color_bbox(frozen,roi,INK["cobalt-2"])
        moved=(source and source[0]<positions["cobalt-1"][0]-3) or (
            dest and dest[2]>positions["cobalt-2"][2]+3)
        if moved:
            intermediate.append({"t_ms":round((time.monotonic()-start)*1000,1),
                                 "oldMarker":source,"newMarker":dest})
            if captured is None:
                captured=t.probe.read((0,0,t.width,height(t)))
        time.sleep(.006)
    change=t.wait(lambda:SWITCH.search(t.trace()[mark:]),"fast Ctrl+Right failed to switch")
    assert tuple(map(int,change.groups()[:2]))==(one,two),change.group(0)
    assert intermediate, "actual real windows did not horizontally slide"
    if t.output and captured:
        stride,data=captured
        assert stride==t.width*4
        subprocess.run(["ffmpeg","-nostdin","-v","error","-f","rawvideo",
                        "-video_size",f"{t.width}x{height(t)}","-pixel_format","bgr0",
                        "-i","pipe:0","-frames:v","1","-threads","1",
                        str(t.output/"spaces-slide-intermediate.png")],input=data,check=True,timeout=10)
    t.settle(park=False)
    no_client_input(t,input_at,keys=(106,))
    return intermediate


def perf_switch(t,one,two,positions):
    mark=len(t.trace())
    samples=slide_probe(t,one,two,positions)
    adjacent(t,two,one,"Left")
    for _ in range(2):
        adjacent(t,one,two,"Right")
        adjacent(t,two,one,"Left")
    rows=[tuple(map(int,row)) for row in TRACE.findall(t.trace()[mark:])]
    active=[row for row in rows if row[4] and 0<row[0]<100000]
    assert active,"space transitions did not report any rendered animation frames"
    result={"animatedFrames":len(active),"over25ms":sum(r[0]>25000 for r in active),
            "actualHorizontalMarkerSamples":samples}
    for label,i in (("cadence",0),("prepare",1),("draw",2),("submit",3)):
        values=[r[i] for r in active]
        result[label+"_ms"]={"p50":round(statistics.median(values)/1000,3),"p95":round(percentile(values,.95)/1000,3)}
    t.settle()
    before=len(TRACE.findall(t.trace()))
    time.sleep(.7)
    result["idleFrames"]=len(TRACE.findall(t.trace()))-before
    assert result["idleFrames"]==0,result
    return result


def assert_alive(pid,path):
    assert Path(f"/proc/{pid}/exe").resolve()==path,(pid,path)


def run_functional(t,env):
    m=Mission(t)
    # Mission must operate even with no guest windows; plus is meaningful,
    # unlike previous single-space mode. The last space remains protected.
    empty=m.open(0)
    first=empty["current"]
    m.expand()
    assert len(m.state()["cards"])==1
    m.close()

    cobalt=launch(t,"Cobalt")
    positions={"cobalt-1":place(t,"cobalt-1",(45,80))}
    t.ptr.key("F7")
    assert t.window_event(COBALT,"window-ready",2)==cobalt
    assert t.window_event(COBALT,"window-focused",2)==cobalt
    positions["cobalt-2"]=place(t,"cobalt-2",(600,85))
    amber=launch(t,"Amber")
    positions["amber"]=place(t,"amber",(45,355))
    with t.unbound_peer(env) as rogue:
        assert t.window_event(ROGUE,"window-focused",1)==rogue.pid
        positions["rogue"]=place(t,"rogue",(600,355))
        all_initial=("cobalt-1","cobalt-2","amber","rogue")
        desktop(t,all_initial,positions,snap="spaces-desktop1-original")
        m.open(4)
        original=m.views(4,first,names=all_initial,snapshot="spaces-before-add")
        second=m.add()
        m.thumbs({first:all_initial,second:()},positions=positions,snapshot="spaces-empty-second")
        m.park()
        original=m.views(4,first,names=all_initial)
        transfer_at=m.drag(original["cobalt-2"],second,snapshot="spaces-drag-to-desktop2")
        left=("cobalt-1","amber","rogue")
        m.thumbs({first:left,second:("cobalt-2",)},positions=positions,
                 snapshot="spaces-after-drag-real-thumbnails")
        m.park()
        m.views(3,first,after=transfer_at,names=left)
        m.close()
        desktop(t,left,{n:positions[n] for n in left},snap="spaces-desktop1-after-transfer")
        focus(t,ROGUE,1,rogue.pid)
        adjacent(t,first,second,"Right")
        desktop(t,("cobalt-2",),{"cobalt-2":positions["cobalt-2"]},snap="spaces-desktop2-live")
        focus(t,COBALT,2,cobalt)
        at=len(t.trace())
        input_at=marks(t)
        keyhold(t.ptr,"Control_L","Right")
        t.settle(park=False)
        assert SWITCH.search(t.trace()[at:]) is None,"Ctrl+Right wrapped past last desktop"
        no_client_input(t,input_at,keys=(106,))
        focus(t,COBALT,2,cobalt)

        # Actual second buffer independently committed on the noncurrent
        # desktop. Its miniature must update even though client is hidden
        # from the current desktop, not a screenshot of its last frame.
        before=len(t.events(COBALT))
        t.ptr.key("F6")
        assert t.window_event(COBALT,"window-repaint-armed",2,before)==cobalt
        adjacent(t,second,first,"Left")
        m.open(3)
        initial_thumbs=m.expand()
        second_thumb=initial_thumbs["cards"][second]["thumbnail"]
        old=INK["cobalt-2"]
        inverted=tuple(255-v for v in old)
        assert color_bbox(t.probe,second_thumb,old),"second desktop initially lost real content"
        assert not color_bbox(t.probe,second_thumb,inverted),"timed repaint happened before preview"
        t.snapshot("spaces-other-desk-before-repaint")
        assert t.window_event(COBALT,"window-repaint",2,before)==cobalt
        t.wait(lambda:color_bbox(t.probe,second_thumb,inverted)
               and not color_bbox(t.probe,second_thumb,old),
               "noncurrent rendered thumbnail did not follow real shm commit")
        t.snapshot("spaces-other-desk-after-repaint")
        m.select(second)
        updated={**INK,"cobalt-2":inverted}
        assert desktop_marker(t,"cobalt-2",updated)==positions["cobalt-2"]
        assert all(desktop_marker(t,n) is None for n in left)
        focus(t,COBALT,2,cobalt)
        before=len(t.events(COBALT))
        t.ptr.key("F6")
        assert t.window_event(COBALT,"window-repaint",2,before)==cobalt
        t.wait(lambda:desktop_marker(t,"cobalt-2")==positions["cobalt-2"],"restore fixture color")

        # New application starts on *current* desktop and existing
        # applications remain globally switchable without relaunch.
        jade=launch(t,"Jade")
        positions["jade"]=place(t,"jade",(45,210))
        desktop(t,("cobalt-2","jade"),{n:positions[n] for n in ("cobalt-2","jade")})
        t.settle()
        started=t.starts()
        input_at=marks(t)
        mark,selected=switcher_open(t,4,verify_icons=False,snapshot="spaces-global-switcher")
        try:
            for _ in range(4):
                if selected==original["amber"]["surface"]:
                    break
                selected=switcher_step(t)
            assert selected==original["amber"]["surface"],(selected,original)
            switcher_close(t,selected)
        finally:
            t.ptr.hold_key("Alt_L",0)
        assert any((int(a),int(b))==(second,first) for a,b,_ in SWITCH.findall(t.trace()[mark:])),t.trace()[mark:]
        no_client_input(t,input_at,keys=(15,))
        desktop(t,left,{n:positions[n] for n in left})
        focus(t,AMBER,1,amber)
        assert t.starts()==started,"switcher launched a second process"
        perf=perf_switch(t,first,second,positions)

        # The Dock context menu must enumerate both real windows even on
        # different desks. Activating the remote exact row restores Cobalt2
        # instead of launching, jumping to the local sibling, or the rogue.
        remote=False
        for index in range(2):
            box,rows=t.context("Cobalt")
            choices=[row for row in rows.values() if row[0]=="window"]
            assert len(choices)==2,("global Dock menu missed verified remote window",rows)
            mark=len(t.trace())
            input_at=marks(t)
            t.ptr.click(*t.row_center(box,choices[index]))
            t.settle(park=False)
            no_client_input(t,input_at)
            switched=SWITCH.search(t.trace()[mark:])
            if switched:
                assert tuple(map(int,switched.groups()[:2]))==(first,second),switched.group(0)
                desktop(t,("cobalt-2","jade"),{n:positions[n] for n in ("cobalt-2","jade")})
                focus(t,COBALT,2,cobalt)
                remote=True
                adjacent(t,second,first,"Left")
                break
            focus(t,COBALT,1,cobalt)
        assert remote,"Dock menu never restored its verified remote exact toplevel"
        assert t.starts()==started

        # Dock click on the exact globally running app restores its existing
        # window on another desk; never creates a second process or same-ID peer.
        mark=len(t.trace())
        t.ptr.click(*t.coord("Jade"))
        t.wait(lambda:SWITCH.search(t.trace()[mark:]),"Dock global activation did not change desktop")
        t.settle()
        desktop(t,("cobalt-2","jade"),{n:positions[n] for n in ("cobalt-2","jade")})
        focus(t,JADE,1,jade)
        assert t.starts()==started

        # Removing a noncurrent Desk 3 transfers existing windows into the
        # adjacent surviving Desk 2, without changing their identity/position.
        m.open(2)
        current=m.views(2,second,names=("cobalt-2","jade"))
        third=m.add()
        m.park()
        current=m.views(2,second,names=("cobalt-2","jade"),after=m.open_at)
        at=m.drag(current["jade"],third)
        m.thumbs({first:left,second:("cobalt-2",),third:("jade",)},positions=positions,
                 snapshot="spaces-three-real-desktops")
        dest,active,_=m.close_card(third,snapshot="spaces-close-hover")
        assert (dest,active)==(second,second),(dest,active)
        m.thumbs({first:left,second:("cobalt-2","jade")},positions=positions)
        m.close()
        desktop(t,("cobalt-2","jade"),{n:positions[n] for n in ("cobalt-2","jade")})
        for pid,name in ((cobalt,COBALT),(amber,AMBER),(jade,JADE)):
            assert_alive(pid,t.catalog/name)
        assert t.starts()==started

        # Removing current Desk 2 relocates windows onto Desk 1 and updates
        # the actual active desk. Select each real relocated surface and
        # prove exact position/identity instead of assuming stacking order.
        m.open(2)
        dest,active,at=m.close_card(second)
        assert (dest,active)==(first,first),(dest,active)
        m.park()
        all_names=all_initial+("jade",)
        combined=m.views(5,first,after=at,names=all_names)
        assert combined["cobalt-2"]["surface"]==original["cobalt-2"]["surface"]
        assert combined["amber"]["surface"]==original["amber"]["surface"]
        last=m.expand()
        assert len(last["cards"])==1 and last["cards"][first]["close"] is None
        t.ptr.move(*xywh_center(last["cards"][first]["thumbnail"]))
        t.settle(park=False)
        assert m.state()["cards"][first]["close"] is None
        t.snapshot("spaces-last-protected")
        m.park()
        combined=m.views(5,first,names=all_names)
        for name,client,window,pid in (("cobalt-2",COBALT,2,cobalt),("jade",JADE,1,jade)):
            if not m.active:
                m.open(5)
                combined=m.views(5,first,names=all_names)
            at=len(t.trace())
            input_at=marks(t)
            t.ptr.click(*center(combined[name]["marker"]))
            picked=t.wait(lambda:CLOSE.search(t.trace()[at:]),"relocated real preview not selectable")
            assert picked[1]==combined[name]["surface"],(picked.group(0),combined[name])
            m.active=False
            t.settle(park=False)
            no_client_input(t,input_at)
            focus(t,client,window,pid)
            assert desktop_marker(t,name)==positions[name],(name,desktop_marker(t,name),positions[name])
        assert t.starts()==started
        for name in CLIENTS:
            assert "window-close-request" not in t.events(name),("desktop removal sent close",name,t.events(name))

        # Stale drag while an actual resize happens must cancel the modal and
        # never deliver the paired release or transfer to a stale desktop.
        m.open(5)
        compact_dest=m.add()
        m.park()
        previews=m.views(5,first,names=all_names)
        at=len(t.trace())
        input_at=marks(t)
        t.ptr.move(*center(previews["rogue"]["marker"]))
        t.ptr.button(1)
        t.ptr.move(t.width//2,16)
        m.state(expanded=True)
        t.at_size(390)
        t.ptr.button(0)
        t.wait(lambda:CLOSE.search(t.trace()[at:]),"resize left stale Spaces modal")
        assert not MOVE.search(t.trace()[at:]),"resize committed stale transfer"
        no_client_input(t,input_at)
        m.active=False

        # Actual 390px compact strip remains bounded, thumbnails real, plus
        # and close hitboxes still work without overlap or clickthrough.
        m.open(5)
        compact=m.expand()
        assert compact["current"]==first and set(compact["cards"])=={first,compact_dest}
        t.snapshot("spaces-expanded-390")
        m.select(compact_dest)
        desktop(t,(),snap="spaces-empty-390")
        adjacent(t,compact_dest,first,"Left")
        m.open(5)
        m.expand()
        dest,active,_=m.close_card(compact_dest)
        assert (dest,active)==(first,first)
        # Exercise Add and drag at actual 390px width as well, not simply
        # a wide-output operation followed by a small screenshot.
        new_compact=m.add()
        m.park()
        current=m.views(5,first,names=all_names)
        token=current["jade"]["surface"]
        m.drag(current["jade"],new_compact,snapshot="spaces-drag-390")
        state=m.expand()
        thumb=state["cards"][new_compact]["thumbnail"]
        assert color_bbox(t.probe,thumb,INK["jade"]), "compact noncurrent thumbnail missing actual window"
        m.select(new_compact)
        desktop(t,("jade",),snap="spaces-moved-390")
        focus(t,JADE,1,jade)
        m.open(1)
        assert m.views(1,new_compact,names=("jade",))["jade"]["surface"]==token
        m.expand()
        dest,active,_=m.close_card(new_compact)
        assert (dest,active)==(first,first)
        m.close()
        t.at_size(1000)

        # Stale selectable client disappears mid-drag while user is holding
        # the actual pointer. Reject stale identity, don't move another app.
        m.open(5)
        stale_dest=m.add()
        m.park()
        current=m.views(5,first,names=all_names)
        at=len(t.trace())
        input_at=marks(t)
        t.ptr.move(*center(current["rogue"]["marker"]))
        t.ptr.button(1)
        t.ptr.move(t.width//2,16)
        m.state(expanded=True)
        rogue.terminate()
        rogue.wait(timeout=5)
        t.wait(lambda:CLOSE.search(t.trace()[at:]),"destroyed source left overview armed")
        t.ptr.button(0)
        assert not MOVE.search(t.trace()[at:]),"destroyed source transferred"
        no_client_input(t,input_at)
        m.active=False
        m.open(4)
        m.expand()
        m.close_card(stale_dest)
        m.close()
    # Three actual client processes survive, including verified multi-window app.
    for pid,name in ((cobalt,COBALT),(amber,AMBER),(jade,JADE)):
        assert_alive(pid,t.catalog/name)
    assert t.events(COBALT).count("start pid=")==1
    assert t.events(AMBER).count("start pid=")==1
    assert t.events(JADE).count("start pid=")==1
    return {"trueWaylandPids":{"cobalt":cobalt,"amber":amber,"jade":jade},
            "emptyMissionCanAdd":True,"lastProtected":True,"dragKeepsSurfacePidPosition":True,
            "noncurrentThumbnailLiveRepaint":True,"realDesktopIsolation":True,
            "crossDesktopKeyboardSwitcher":True,"crossDesktopDockExistingApp":True,
            "globalDockExactWindowRow":True,
            "removeActiveAndInactiveRelocates":True,"noTerminateNoClickthrough":True,
            "compact390":True,"staleResizeAndDestroyedDragCancelled":True,
            "switchPerformance1000x670":perf}


def active_outline(t,card):
    # Look just outside the real thumbnail's straight top edge, not inside
    # arbitrary application content. The selected Space has a visibly blue
    # contour, other desktop figures do not.
    x,y,w,h=card["thumbnail"]
    if y<4 or w<20:
        return 0
    _,data=t.probe.read((x+8,y-4,w-16,4))
    return sum(b>150 and b-r>55 and g-r>20 for b,g,r in zip(data[0::4],data[1::4],data[2::4]))


def first_timing(t,pattern):
    opened=pattern.search(t.trace())
    match=TRACE.search(t.trace()[opened.end():]) if opened else None
    assert match,("missing first presented native frame timing",pattern)
    _,prepare,draw,submit,_=map(int,match.groups())
    return {"prepare_ms":prepare/1000,"draw_ms":draw/1000,"submit_ms":submit/1000}


def native_reference(t):
    for app,x in (("Files",454),("Notes",500),("Settings",545)):
        at=len(t.trace())
        t.ptr.click(x,635)
        t.marker(f"dock launch local.veyra.{app} pid=",at)
        t.marker("client surface mapped",at)
        t.settle()
    resize_reference(t)
    m=Mission(t)
    t.ptr.move(*PARK)
    t.settle(park=False)
    t.snapshot("native-apps-desktop")
    roi=(0,25,t.width,height(t)-95)
    before=t.probe.read(roi)
    # Identical initial three-native-window 1280×720 workload used by
    # window_overview_warm_smoke.py before Spaces. Measure the *first*
    # actual opening, before creating or populating any additional desk.
    first=m.open(3)["current"]
    idle=m.views(3,first,snapshot="native-apps-mission")
    mission_first=first_timing(t,OPEN)
    mission_idle=idle_frames(t)
    t.ptr.move(*xywh_center(next(iter(idle.values()))["preview"]))
    t.settle(park=False)
    t.snapshot("native-apps-mission-hover")
    m.close()
    t.ptr.move(*PARK)
    t.wait(lambda:t.probe.read(roi)==before,"first Mission did not restore native desktop exactly")
    t.snapshot("native-apps-mission-closed")
    _,chosen=switcher_open(t,3,snapshot="native-apps-switcher",verify_icons=False)
    try:
        switch_first=first_timing(t,SWITCH_OPEN)
        switch_idle=idle_frames(t)
        switcher_close(t,chosen,cancel=True)
    finally:
        t.ptr.hold_key("Alt_L",0)
    t.ptr.move(*PARK)
    t.wait(lambda:t.probe.read(roi)==before,"first switcher did not restore native desktop exactly")
    t.snapshot("native-apps-switcher-closed")
    desk_idle=idle_frames(t)
    assert mission_idle==switch_idle==desk_idle==0,(mission_idle,switch_idle,desk_idle)
    m.open(3)
    m.park()
    old=m.views(3,first)
    # Native client source ratios differ, allowing exact selection of their
    # actual toplevel images without inventing app labels.
    ratios={"Files":708/413,"Notes":475/340,"Settings":764/590}
    tokens={}
    for label,ratio in ratios.items():
        best=min(old.values(),key=lambda v:abs(v["preview"][2]/v["preview"][3]-ratio))
        assert abs(best["preview"][2]/best["preview"][3]-ratio)<.04,(label,best)
        tokens[label]=best["surface"]
    assert len(set(tokens.values()))==3,tokens
    st=m.expand()
    t.snapshot("native-spaces-single-expanded")
    assert st["plus"]
    t.ptr.move(*xywh_center(st["plus"]))
    t.settle(park=False)
    assert len(m.state()["cards"])==1,"hovering plus created desktop without click"
    t.snapshot("native-spaces-plus-hover")
    second=m.add()
    # Like-count collapsed and hover-close captures against verified
    # two-desktop release footage, then continue actual three-desk transfer.
    m.close()
    st=m.open(3)
    assert not st["expanded"] and list(st["cards"])==[first,second],st
    t.snapshot("native-spaces-collapsed-two")
    st=m.expand()
    t.ptr.move(*xywh_center(st["cards"][second]["thumbnail"]))
    t.wait(lambda:(shown:=parsed_strip(t.trace())) and shown["cards"][second]["close"],
           "two-space native hover close not exposed")
    t.settle(park=False)
    t.snapshot("native-spaces-hover-close-two")
    third=m.add()
    m.park()
    boxes=m.views(3,first)
    at=m.drag(boxes[tokens["Settings"]],second,snapshot="native-spaces-drag-settings")
    m.park()
    boxes=m.views(2,first,after=at)
    m.drag(boxes[tokens["Notes"]],third)
    # Expanded stays sticky for the invocation. Reopen to capture the actual
    # collapsed three-space initial state, then hover-expand again.
    m.close()
    collapsed=m.open(1)
    assert collapsed["expanded"] is False and list(collapsed["cards"])==[first,second,third],collapsed
    t.snapshot("native-spaces-collapsed")
    m.expand()
    t.snapshot("native-spaces-expanded")
    st=m.state()
    assert list(st["cards"])==[first,second,third]
    selected_pixels=active_outline(t,st["cards"][first])
    other_pixels=[active_outline(t,st["cards"][d]) for d in (second,third)]
    assert selected_pixels>=20 and selected_pixels>max(other_pixels)+12,(selected_pixels,other_pixels,st)
    t.ptr.move(*xywh_center(st["cards"][second]["thumbnail"]))
    t.wait(lambda:(s:=parsed_strip(t.trace())) and s["cards"][second]["close"],
           "native hover close not exposed")
    t.settle(park=False)
    t.snapshot("native-spaces-hover-close")
    if t.output:
        (t.output/"native-spaces-geometry.json").write_text(json.dumps(m.state(),ensure_ascii=False,indent=2)+"\n")
    m.select(second)
    t.snapshot("native-space2-desktop")
    m.open(1)
    m.expand()
    t.snapshot("native-spaces-selected2")
    m.close()
    return {"nativeViewport":[1280,720],"nativeThreeRealSpaces":True,
            "nativeFirstMissionSurfaceCount":3,"nativeFirstMissionSame1280Workload":mission_first,
            "nativeFirstSwitcherSame1280Workload":switch_first,
            "nativeFirstMissionIdleFrames":mission_idle,"nativeFirstSwitcherIdleFrames":switch_idle,
            "nativeDesktopIdleFrames":desk_idle,"nativeClosedRestoresExactPixels":True}


def reduced(t):
    m=Mission(t)
    first=m.open(0)["current"]
    second=m.add()
    m.close()
    adjacent(t,first,second,"Right")
    m.open(0)
    dest,active,_=m.close_card(second)
    assert (dest,active)==(first,first)
    m.close()
    t.settle()
    count=len(TRACE.findall(t.trace()))
    time.sleep(.6)
    assert len(TRACE.findall(t.trace()))==count
    return {"reducedMotionActualAddSwitchRemove":True,"reducedIdleFrames":0}


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--theme",required=True,choices=("light","dark"))
    p.add_argument("--out",type=Path,required=True)
    p.add_argument("--skip-native",action="store_true")
    p.add_argument("--skip-reduced",action="store_true")
    a=p.parse_args()
    safe_authentication()
    a.out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-dock-catalog.",dir="/tmp") as work:
        stage=Path(work)
        env,_=fixtures(stage,a.theme)
        env.pop("VEYRA_REDUCE_MOTION",None)
        env["VEYRA_PERF_TRACE"]="1"
        with native_run(stage,env,a.out,"spaces-functional") as t:
            report=run_functional(t,env)
    if not a.skip_native:
        with tempfile.TemporaryDirectory(prefix="veyra-dock-catalog.",dir="/tmp") as work:
            stage=Path(work)
            env=prepare(stage,a.theme)
            env.update(VEYRA_TEST_XVFB="1",VEYRA_PERF_TRACE="1",XKB_DEFAULT_LAYOUT="us",
                       VEYRA_SETTINGS_PAGE="appearance",  # identical previous native performance workload
                       DBUS_SESSION_BUS_ADDRESS=f"unix:path={stage/'no-session-bus'}",
                       DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={stage/'no-system-bus'}")
            with native_run(stage,env,a.out,"spaces-native") as t:
                report.update(native_reference(t))
    if not a.skip_reduced:
        with tempfile.TemporaryDirectory(prefix="veyra-dock-catalog.",dir="/tmp") as work:
            stage=Path(work)
            env=prepare(stage,a.theme)
            env.update(VEYRA_TEST_XVFB="1",VEYRA_REDUCE_MOTION="1",VEYRA_PERF_TRACE="1",
                       XKB_DEFAULT_LAYOUT="us",DBUS_SESSION_BUS_ADDRESS=f"unix:path={stage/'no-session-bus'}",
                       DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={stage/'no-system-bus'}")
            with native_run(stage,env,a.out,"spaces-reduced") as t:
                report.update(reduced(t))
    report["theme"]=a.theme
    (a.out/"acceptance.json").write_text(json.dumps(report,ensure_ascii=False,indent=2)+"\n")
    print(json.dumps(report,ensure_ascii=False,indent=2))
    print(f"PASS {a.theme}: actual Spaces, window transfer, cross-space app selection, remove/restore/compact")

if __name__=="__main__":
    main()
