#!/usr/bin/env python3
"""Actual Wayland overview/switcher acceptance, only on authenticated private Xvfb.

Uses native compositor, disposable catalog apps, same-id unverified peer,
real input events and physical framebuffer pixels, never the host session.
"""
import argparse
import ctypes as c
import json
import os
from pathlib import Path
import re
import statistics
import subprocess
import tempfile
import time

from dock_catalog_live_smoke import APPS, ROGUE, center, executable_name, fixtures
from dock_perf import TRACE, percentile
from dock_stateful_live_smoke import native_run, safe_authentication
from notification_layout_live_smoke import compact_window
from spotlight_live_smoke import ANCHOR

COBALT = executable_name(0)
AMBER = executable_name(1)
PAINT = {
    "cobalt-1": (38, 119, 191),
    "cobalt-2": (162, 87, 220),
    "amber": (218, 141, 30),
    "rogue": (207, 80, 41),
}
CLIENTS = (COBALT, AMBER, ROGUE)
OPEN = re.compile(r"overview open mode=(mission-control|app-expose) windows=(\d+)")
WINDOW = re.compile(r"overview window surface=(\S+) preview=(-?\d+),(-?\d+) (\d+)x(\d+)")
CLOSE = re.compile(r"overview close selected=(\S+)")
SWITCH_OPEN = re.compile(r"switcher open apps=(\d+)")
SWITCH_SELECT = re.compile(r"switcher selected surface=(\S+)")
SWITCH_CLOSE = re.compile(r"switcher close selected=(\S+)")
PARK = (15, 350)


def color_bbox(probe, roi, rgb):
    # Synthetic clients/icon sources paint an opaque constant RGB core.
    # Require exact original pixels rather than loose tolerance matching.
    # Search in C-backed bytes operations by scanline, preserving channel
    # alignment (a color straddling two pixels is not a match).
    x,y,w,h=roi
    stride,raw=probe.read(roi)
    pattern=bytes(reversed(rgb))
    minimum_x,maximum_x,minimum_y,maximum_y=w,-1,h,-1
    count=0
    for yy in range(h):
        row=raw[yy*stride:yy*stride+w*4]
        first=row.find(pattern)
        while first>=0 and first%4:
            first=row.find(pattern,first+1)
        if first<0:
            continue
        last=row.rfind(pattern)
        while last>=first and last%4:
            last=row.rfind(pattern,0,last+2)
        if last<first:
            continue
        minimum_x=min(minimum_x,first//4)
        maximum_x=max(maximum_x,last//4)
        minimum_y=min(minimum_y,yy)
        maximum_y=yy
        count+=row.count(pattern)
    if count<20:
        return None
    return x+minimum_x,y+minimum_y,x+maximum_x+1,y+maximum_y+1


def overlap(a, b):
    x,y,w,h=a
    X,Y,W,H=b
    return min(x+w,X+W)>max(x,X) and min(y+h,Y+H)>max(y,Y)


def xywh_center(box):
    x,y,w,h=box
    return x+w//2,y+h//2


def keyhold(ptr, mod, key):
    ptr.hold_key(mod, 1)
    try:
        ptr.key(key)
    finally:
        ptr.hold_key(mod, 0)


def events_mark(t):
    return {client:len(t.events(client)) for client in CLIENTS}


def no_button_delivery(t, marks):
    for client in CLIENTS:
        assert "window-button" not in t.events(client)[marks[client]:], (
            "modal click leaked into actual app",client,t.events(client)[marks[client]:],
        )


def no_keys_delivered(t, marks, evdev_codes):
    for client in CLIENTS:
        for code in evdev_codes:
            assert not re.search(fr"window-key id=\d+ code={code} ",t.events(client)[marks[client]:]), (
                "reserved hotkey leaked into app",client,t.events(client)[marks[client]:],
            )


def expect_focus(t, client, window, pid):
    marks=events_mark(t)
    t.ptr.key("F8")
    assert t.window_event(client,"window-f8",window,marks[client])==pid
    for other in CLIENTS:
        if other!=client:
            assert "window-f8" not in t.events(other)[marks[other]:], t.events(other)
    return (client,window)


def launch(t, app):
    i=next(i for i,(name,_) in enumerate(APPS) if name==app)
    t.toggle("pin",app)
    trace=len(t.trace())
    box,rows=t.context(app)
    t.menu_action(box,rows,"open","launch","show")
    t.action("launch",app,trace)
    exe=executable_name(i)
    pid=t.window_event(exe,"window-ready",1)
    assert Path(f"/proc/{pid}/exe").resolve()==t.catalog/exe
    assert t.window_event(exe,"window-focused",1)==pid
    t.action("mapped",app,trace)
    t.settle()
    return pid


def overview(t, mode, names, trigger=None, *, snapshot=None):
    """Take advertised geometry only after the actual on-screen preview exists.

    Names identify original-color solid marker regions from genuine shm buffers.
    Every box must have a distinct corresponding marker; trace-only state does
    not pass. Native app captures can pass names=None for geometry-only sampling.
    """
    mark=len(t.trace())
    height=getattr(t,"height",670)
    t.ptr.move(*PARK)
    before=t.probe.read((0,25,t.width,height-90))
    if trigger is None:
        trigger=(lambda:t.ptr.key("F3")) if mode=="mission-control" else (
            lambda:keyhold(t.ptr,"Control_L","Down")
        )
    trigger()
    opened=t.wait(lambda:OPEN.search(t.trace()[mark:]),f"no actual {mode} open")
    assert opened[1]==mode,opened.groups()
    count=int(opened[2])
    if names is not None:
        assert count==len(names),(mode,count,names,t.trace()[mark:])
    t.settle(park=False)

    def advertised():
        matches=WINDOW.findall(t.trace()[mark:])
        # A render trace can be repeated by a later frame. Use the most
        # recent advertised group, not state from a previous overlay.
        if len(matches)<count or count==0:
            return None
        records=matches[-count:]
        return [(token,tuple(map(int,(x,y,w,h)))) for token,x,y,w,h in records]
    entries=t.wait(advertised,"overview did not present stable geometry")
    assert len(entries)==count and len(set(b for _,b in entries))==count,entries
    for i,(_,box) in enumerate(entries):
        x,y,w,h=box
        assert 0<=x and 0<=y and x+w<=t.width and y+h<=height and w>=8 and h>=8,box
        assert not any(overlap(box,b) for _,b in entries[:i]),entries
    assert t.probe.read((0,25,t.width,height-90))!=before,"overview trace without visible presentation"
    mapping={}
    if names is not None:
        for token,box in entries:
            # A preview includes a real 256x69 colored band and its native
            # surface aspect ratio, not a generic icon or a rectangle.
            matches={name:c for name in names if (c:=color_bbox(t.probe,box,PAINT[name]))}
            assert len(matches)==1,(token,box,matches,names)
            name,marker=next(iter(matches.items()))
            assert name not in mapping, (name,entries)
            assert marker[2]-marker[0]>=8 and marker[3]-marker[1]>=6,marker
            mapping[name]={"surface":token,"preview":list(box),"marker":list(marker)}
        assert set(mapping)==set(names),mapping
    else:
        mapping={token:{"surface":token,"preview":list(box)} for token,box in entries}
    if snapshot:
        t.snapshot(snapshot)
        if t.output:
            (t.output/f"{snapshot}.json").write_text(json.dumps(
                {"viewport":[t.width,height],"mode":mode,"entries":entries,"marked":mapping},
                ensure_ascii=False,indent=2)+"\n")
    return mark,mapping


def hover_preview(t,mapping,name,snapshot):
    x,y,w,h=mapping[name]["preview"]
    height=getattr(t,"height",670)
    x0,y0=max(0,x-8),max(0,y-8)
    roi=x0,y0,min(t.width,x+w+8)-x0,min(height,y+h+8)-y0
    before=t.probe.read(roi)
    t.ptr.move(x+w//2,y+h//2)
    t.wait(lambda:t.probe.read(roi)!=before,"actual preview hover contour did not paint")
    t.settle(park=False)
    t.snapshot(snapshot)


def check_renderer(t):
    errors=("Overview window penumbra unavailable","Overview window rounded clip unavailable",
            "Overview Spaces wallpaper softening unavailable")
    assert not any(e in t.trace() for e in errors),t.trace()
    if SWITCH_OPEN.search(t.trace()):
        assert "desktop app-switcher glass gpu active" in t.trace(),"GPU switcher glass not active"


def close_overview(t, action, selected=False):
    mark=len(t.trace())
    action()
    closed=t.wait(lambda:CLOSE.search(t.trace()[mark:]),"overview failed to close")
    assert (closed[1]!="none")==selected,closed.group(0)
    t.settle(park=False)
    return closed[1]


def choose(t, mapping,name):
    mark=events_mark(t)
    token=mapping[name]["surface"]
    xy=center(mapping[name]["marker"])
    selected=close_overview(t,lambda:t.ptr.click(*xy),True)
    assert selected==token,(selected,token)
    no_button_delivery(t,mark)


def blank_point(t,mapping):
    rects=[m["preview"] for m in mapping.values()]
    for p in ((10,320),(t.width-10,320),(t.width//2,55),(t.width//2,580)):
        if not any(x-12<=p[0]<x+w+12 and y-20<=p[1]<y+h+30 for x,y,w,h in rects):
            return p
    raise AssertionError("no unused overview point")


def dock_expose(t, name, count, *, snapshot=None):
    begin=len(t.trace())
    box,rows=t.context(name)
    assert sum(r[0]=="overview" for r in rows.values())==1,rows
    # Geometry and markers are captured using the same function as hotkeys.
    _,result=overview(t,"app-expose",count,
                      lambda:t.menu_action(box,rows,"overview"),snapshot=snapshot)
    assert OPEN.search(t.trace()[begin:]),t.trace()[begin:]
    return result


def idle_frames(t, period=.7):
    t.settle(park=False)
    before=len(TRACE.findall(t.trace()))
    time.sleep(period)
    return len(TRACE.findall(t.trace()))-before


def switcher_open(t, count, *, reverse=False, snapshot=None, pointer=True, verify_icons=True):
    # Keep Alt held deliberately: the selected app should not receive F8
    # or Tab until releasing the modifier.
    mark=len(t.trace())
    if pointer:
        t.ptr.move(*PARK)
    roi=(0,140,t.width,390)
    baseline=t.probe.read(roi)
    t.ptr.hold_key("Alt_L",1)
    if reverse:
        t.ptr.hold_key("Shift_L",1)
    try:
        t.ptr.key("Tab")
        opened=t.wait(lambda:SWITCH_OPEN.search(t.trace()[mark:]),"Alt+Tab did not open app switcher")
        assert int(opened[1])==count,opened.group(0)
        sel=t.wait(lambda:SWITCH_SELECT.search(t.trace()[mark:]),"switcher did not select a live app")
        t.settle(park=False)
        assert t.probe.read(roi)!=baseline,"switcher state changed without painting"
        if verify_icons:
            for app,color in APPS[:2]:
                assert color_bbox(t.probe,roi,color),(
                    "verified app icon missing from actual switcher",app)
        if snapshot:
            t.snapshot(snapshot)
        return mark,sel[1]
    finally:
        if reverse:
            t.ptr.hold_key("Shift_L",0)


def switcher_step(t, reverse=False):
    mark=len(t.trace())
    roi=(0,140,t.width,390)
    before=t.probe.read(roi)
    if reverse:
        t.ptr.hold_key("Shift_L",1)
    try:
        t.ptr.key("Tab")
        match=t.wait(lambda:SWITCH_SELECT.search(t.trace()[mark:]),"Tab cycle did not change selection")
        t.settle(park=False)
        assert t.probe.read(roi)!=before,"switcher selection was not painted"
        return match[1]
    finally:
        if reverse:
            t.ptr.hold_key("Shift_L",0)


def switcher_close(t, selected, cancel=False):
    trace=len(t.trace())
    if cancel:
        t.ptr.key("Escape")
    t.ptr.hold_key("Alt_L",0)
    closed=t.wait(lambda:SWITCH_CLOSE.search(t.trace()[trace:]),"switcher did not close on release/Escape")
    assert closed[1]==("none" if cancel else selected),closed.group(0)
    t.settle(park=False)


def overview_perf(t,window_count):
    # Nested Mesa/Xvfb frame submissions, not physical monitor latency.
    mark=len(t.trace())
    for _ in range(5):
        t.ptr.key("F3")
        time.sleep(.40)
        t.ptr.key("Escape")
        time.sleep(.40)
    trace=t.trace()[mark:]
    assert len(OPEN.findall(trace))==5 and len(CLOSE.findall(trace))==5,trace
    assert all(mode=="mission-control" and int(count)==window_count for mode,count in OPEN.findall(trace))
    rows=[tuple(map(int,row)) for row in TRACE.findall(trace)]
    animated=[row for row in rows if row[4] and 0<row[0]<100000]
    assert len(animated)>=8,("no actual animation frames",rows)
    perf={"visible_windows":window_count}
    for label,i in (("cadence",0),("prepare",1),("draw",2),("submit",3)):
        values=[row[i] for row in animated]
        perf[label+"_ms"]={"p50":round(statistics.median(values)/1000,3),
                          "p95":round(percentile(values,.95)/1000,3)}
    perf["animated_frames"]=len(animated)
    perf["frames_above_25ms"]=sum(row[0]>25000 for row in animated)
    return perf


def exercise(t,env):
    cobalt=launch(t,"Cobalt")
    t.ptr.key("F7")
    assert t.window_event(COBALT,"window-ready",2)==cobalt
    assert t.window_event(COBALT,"window-focused",2)==cobalt
    amber=launch(t,"Amber")
    names=("cobalt-1","cobalt-2","amber","rogue")
    visible_three=("cobalt-1","cobalt-2","amber")
    with t.unbound_peer(env) as rogue:
        assert t.window_event(ROGUE,"window-focused",1)==rogue.pid
        # Mission shows all actual windows, including a non-catalog peer.
        marks=events_mark(t)
        _,mission=overview(t,"mission-control",names,snapshot="mission-four-live")
        initial=mission
        hover_preview(t,mission,"cobalt-2","mission-four-live-hover")
        t.ptr.move(*PARK)
        t.ptr.key("F8") # arbitrary client key while overlay owns focus
        no_keys_delivered(t,marks,[61,66])  # KEY_F3, KEY_F8
        modal_idle=idle_frames(t)
        assert modal_idle==0,("idle overview redraws",modal_idle)

        # A cross-target mouse release must not choose either tile or leak.
        marks=events_mark(t)
        start=len(t.trace())
        t.ptr.move(*center(mission["cobalt-1"]["marker"]))
        t.ptr.button(1)
        t.ptr.move(*center(mission["amber"]["marker"]))
        t.ptr.button(0)
        t.settle(park=False)
        assert CLOSE.search(t.trace()[start:]) is None,"cross-target release chose a preview"
        no_button_delivery(t,marks)
        close_overview(t,lambda:t.ptr.key("Escape"))
        no_keys_delivered(t,marks,[1])  # KEY_ESC
        expect_focus(t,ROGUE,1,rogue.pid)
        _,up=overview(t,"mission-control",names,lambda:keyhold(t.ptr,"Control_L","Up"))
        close_overview(t,lambda:keyhold(t.ptr,"Control_L","Up"))
        expect_focus(t,ROGUE,1,rogue.pid)
        perf=overview_perf(t,4)

        # The real rogue test client independently uploads a *new* shm
        # buffer while overview owns the UI. A static screenshot, cached
        # stale image, or invented preview could not reproduce this change.
        before=len(t.events(ROGUE))
        t.ptr.key("F6")
        assert t.window_event(ROGUE,"window-repaint-armed",1,before)==rogue.pid
        opened,repaint=overview(t,"mission-control",names,snapshot="mission-before-live-repaint")
        roi=tuple(repaint["rogue"]["preview"])
        inverted=tuple(255-component for component in PAINT["rogue"])
        assert not color_bbox(t.probe,roi,inverted), "fixture repainted too early"
        assert t.window_event(ROGUE,"window-repaint",1,before)==rogue.pid
        t.wait(lambda:color_bbox(t.probe,roi,inverted)
               and not color_bbox(t.probe,roi,PAINT["rogue"]),
               "opened overview did not follow actual later Wayland buffer commit")
        assert CLOSE.search(t.trace()[opened:]) is None,"live content update unexpectedly closed overview"
        t.snapshot("mission-after-live-repaint")
        close_overview(t,lambda:t.ptr.key("Escape"))
        expect_focus(t,ROGUE,1,rogue.pid)
        before=len(t.events(ROGUE))
        t.ptr.key("F6")
        assert t.window_event(ROGUE,"window-repaint",1,before)==rogue.pid

        # Background dismissal cannot go through to the original scene.
        _,mission=overview(t,"mission-control",names)
        marks=events_mark(t)
        close_overview(t,lambda:t.ptr.click(*blank_point(t,mission)))
        no_button_delivery(t,marks)
        expect_focus(t,ROGUE,1,rogue.pid)

        _,mission=overview(t,"mission-control",names)
        choose(t,mission,"cobalt-1")
        expect_focus(t,COBALT,1,cobalt)
        # Ctrl+Down focuses only this authenticated group (not rogue which
        # declares the same app id but is a different unverified executable).
        _,app=overview(t,"app-expose",("cobalt-1","cobalt-2"),snapshot="app-expose-shortcut")
        hover_preview(t,app,"cobalt-2","app-expose-shortcut-hover")
        choose(t,app,"cobalt-2")
        expect_focus(t,COBALT,2,cobalt)
        app=dock_expose(t,"Cobalt",("cobalt-1","cobalt-2"),snapshot="app-expose-dock")
        choose(t,app,"cobalt-1")
        expect_focus(t,COBALT,1,cobalt)

        # Genuine client minimization removes only the corresponding preview.
        before=len(t.events(COBALT))
        t.ptr.key("F11")
        assert t.window_event(COBALT,"window-minimize-request",1,before)==cobalt
        _,after_min=overview(t,"mission-control",("cobalt-2","amber","rogue"),
                            snapshot="mission-minimized-excluded")
        choose(t,after_min,"cobalt-2")
        expect_focus(t,COBALT,2,cobalt)
        app=dock_expose(t,"Cobalt",("cobalt-2",),snapshot="app-expose-minimized-excluded")
        close_overview(t,lambda:t.ptr.key("Escape"))

        # Switcher groups two mapped Cobalt toplevels into one app; the
        # unverified peer with matching announced ID remains independent.
        _,current=overview(t,"mission-control",("cobalt-2","amber","rogue"))
        choose(t,current,"amber")
        expect_focus(t,AMBER,1,amber)
        marks=events_mark(t)
        _,first=switcher_open(t,3,snapshot="app-switcher-three-groups")
        try:
            assert first==current["cobalt-2"]["surface"],(first,current)
            t.ptr.key("F8")
            second=switcher_step(t)
            assert first!=second and second==current["rogue"]["surface"],(first,second,current)
            reverse=switcher_step(t,True)
            assert reverse==first,(reverse,first)
            switcher_close(t,first)
        finally:
            t.ptr.hold_key("Shift_L",0)
            t.ptr.hold_key("Alt_L",0)
        no_keys_delivered(t,marks,[15,66])  # KEY_TAB / arbitrary underlying F8
        expect_focus(t,COBALT,2,cobalt)

        # Initial Shift+Alt+Tab cycles backwards. Escape returns to Cobalt,
        # never goes to its client as KEY_ESC (the fixture would quit).
        marks=events_mark(t)
        _,back=switcher_open(t,3,reverse=True,snapshot="app-switcher-reverse")
        try:
            assert back==current["rogue"]["surface"],(back,current)
            switcher_close(t,back,cancel=True)
        finally:
            t.ptr.hold_key("Shift_L",0)
            t.ptr.hold_key("Alt_L",0)
        no_keys_delivered(t,marks,[15,1])
        expect_focus(t,COBALT,2,cobalt)

        # With Alt held, select the actual verified Amber icon at the
        # presented on-screen position. A cross-icon release still cannot
        # select or deliver a button to an underlying Wayland window.
        marks=events_mark(t)
        _,selected=switcher_open(t,3,snapshot="app-switcher-pointer")
        try:
            roi=(0,140,t.width,390)
            cobalt_icon=center(color_bbox(t.probe,roi,APPS[0][1]))
            amber_icon=center(color_bbox(t.probe,roi,APPS[1][1]))
            before=len(t.trace())
            t.ptr.move(*cobalt_icon)
            t.ptr.button(1)
            t.ptr.move(*amber_icon)
            t.ptr.button(0)
            t.settle(park=False)
            assert SWITCH_CLOSE.search(t.trace()[before:]) is None,"cross-icon release selected"
            no_button_delivery(t,marks)
            before=len(t.trace())
            t.ptr.click(*amber_icon)
            end=t.wait(lambda:SWITCH_CLOSE.search(t.trace()[before:]),"switcher mouse selection failed")
            assert end[1]==current["amber"]["surface"],(end.group(0),current)
        finally:
            t.ptr.hold_key("Alt_L",0)
        no_button_delivery(t,marks)
        expect_focus(t,AMBER,1,amber)
        _,return_cobalt=overview(t,"mission-control",("cobalt-2","amber","rogue"))
        choose(t,return_cobalt,"cobalt-2")
        expect_focus(t,COBALT,2,cobalt)

        # Hide Cobalt-2 via real Dock command, leave Cobalt-1 minimized.
        box,rows=t.context("Cobalt")
        t.menu_action(box,rows,"hide")
        _,hidden=overview(t,"mission-control",("amber","rogue"),snapshot="mission-hidden-excluded")
        choose(t,hidden,"amber")
        expect_focus(t,AMBER,1,amber)
        box,rows=t.context("Cobalt")
        assert not any(r[0]=="overview" for r in rows.values()),rows
        t.menu_cancel(lambda:t.ptr.key("Escape"))
        # Hidden/minimized apps remain switchable, but restoring the hidden
        # group must not unexpectedly resurrect the separately minimized peer.
        _,first=switcher_open(t,3,snapshot="app-switcher-includes-hidden")
        try:
            assert first==current["cobalt-2"]["surface"],(first,current)
            switcher_close(t,first)
        finally:
            t.ptr.hold_key("Alt_L",0)
        expect_focus(t,COBALT,2,cobalt)
        _,mission=overview(t,"mission-control",("cobalt-2","amber","rogue"))
        close_overview(t,lambda:t.ptr.key("Escape"))

        # Resize with the overlay open: stale preview geometry must be
        # discarded, then a new compact frame remains fully clickable.
        _,mission=overview(t,"mission-control",("cobalt-2","amber","rogue"))
        close_overview(t,lambda:t.at_size(390))
        _,compact=overview(t,"mission-control",("cobalt-2","amber","rogue"),
                            snapshot="mission-390")
        choose(t,compact,"amber")
        expect_focus(t,AMBER,1,amber)
        _,selected=switcher_open(t,3,snapshot="app-switcher-390")
        try:
            switcher_close(t,selected,cancel=True)
        finally:
            t.ptr.hold_key("Alt_L",0)
        expect_focus(t,AMBER,1,amber)
        t.at_size(1000)

        # Closing the actual selected client during Alt+Tab must invalidate
        # the switcher's captured group before a modifier release can select.
        _,selected=switcher_open(t,3)
        try:
            if selected!=current["rogue"]["surface"]:
                selected=switcher_step(t)
            assert selected==current["rogue"]["surface"],(selected,current)
            before=len(t.trace())
            rogue.terminate()
            rogue.wait(timeout=5)
            result=t.wait(lambda:SWITCH_CLOSE.search(t.trace()[before:]),
                          "client removal did not invalidate switcher")
            assert result[1]=="none",result.group(0)
        finally:
            t.ptr.hold_key("Alt_L",0)
        expect_focus(t,AMBER,1,amber)

    # Open a second isolated real peer, choose another window, and terminate
    # the peer during the overview. No stale hit survives that unmap either.
    peer_at=len(t.events(ROGUE))
    with t.unbound_peer(env) as second_peer:
        assert t.window_event(ROGUE,"window-focused",1,peer_at)==second_peer.pid
        _,mission=overview(t,"mission-control",("cobalt-2","amber","rogue"))
        choose(t,mission,"amber")
        expect_focus(t,AMBER,1,amber)
        _,mission=overview(t,"mission-control",("cobalt-2","amber","rogue"))
        close_overview(t,lambda:(second_peer.terminate(),second_peer.wait(timeout=5)))
        expect_focus(t,AMBER,1,amber)
        _,remaining=overview(t,"mission-control",("cobalt-2","amber"))
        choose(t,remaining,"cobalt-2")
        expect_focus(t,COBALT,2,cobalt)

    # Closed toplevel from same real client disappears from App Exposé.
    before=len(t.events(COBALT))
    t.ptr.key("F10")
    assert t.window_event(COBALT,"window-closed",2,before)==cobalt
    _,remaining=overview(t,"mission-control",("amber",))
    choose(t,remaining,"amber")
    expect_focus(t,AMBER,1,amber)
    assert t.events(COBALT).count("start pid=")==1
    assert t.events(AMBER).count("start pid=")==1

    # The only remaining Cobalt window was genuinely minimized by its
    # client. It is absent from the overview but still switchable.
    _,restored=switcher_open(t,2,snapshot="app-switcher-minimized-only")
    try:
        assert restored==initial["cobalt-1"]["surface"],(restored,initial)
        switcher_close(t,restored)
    finally:
        t.ptr.hold_key("Alt_L",0)
    expect_focus(t,COBALT,1,cobalt)
    _,both=overview(t,"mission-control",("cobalt-1","amber"))
    close_overview(t,lambda:t.ptr.key("Escape"))
    perf["overview_idle_frames"]=modal_idle
    perf["desktop_idle_frames"]=idle_frames(t)
    perf["viewport"]=[1000,670]
    for label,pattern in (("first_overview",OPEN),("first_switcher",SWITCH_OPEN)):
        opened=pattern.search(t.trace())
        first=TRACE.search(t.trace()[opened.end():]) if opened else None
        assert first,(label,"no first presented frame timing")
        perf[label+"_draw_ms"]=round(int(first[3])/1000,3)
        perf[label+"_prepare_ms"]=round(int(first[2])/1000,3)
    assert perf["desktop_idle_frames"]==0,perf
    check_renderer(t)
    return {"trueWaylandMultiwindowPid":cobalt,"distinctAppPid":amber,
            "overviewVerifiedGroupExcludesSameIdUnverifiedPeer":True,
            "missionIncludesUnverifiedRealWindow":True,"previewFollowsLaterRealShmCommit":True,
            "noClickthrough":True,
            "appSwitcherGroupedAndReleaseReverse":True,"switcherPointerSelectNoClickthrough":True,
            "minimizedOnlyAppSwitchRestores":True,"escapeRestoresFocus":True,
            "minimizedHiddenExcludedFromOverview":True,
            "hiddenRestorePreservesMinimized":True,"clientRemovalInvalidatesBothModals":True,
            "compactLiveViewport":390,"performance":perf}


def capture_physical(t,name):
    if not t.output:
        return
    stride,raw=t.probe.read((0,0,t.width,t.height))
    assert stride==t.width*4
    subprocess.run(["ffmpeg","-nostdin","-v","error","-f","rawvideo",
                    "-video_size",f"{t.width}x{t.height}","-pixel_format","bgr0",
                    "-i","pipe:0","-frames:v","1","-threads","1",
                    str(t.output/f"{name}.png")],input=raw,check=True,timeout=10)


def resize_reference(t):
    # This changes the actual compositor's output and reads its framebuffer
    # 1:1. Never enlarge a previous 1000x670 capture for comparison.
    for method,minimum in (("XDisplayWidth",1280),("XDisplayHeight",720)):
        f=getattr(t.ptr.lib,method)
        f.argtypes=[c.c_void_p,c.c_int]
        f.restype=c.c_int
        assert f(t.ptr.d,0)>=minimum,"use Xvfb -screen 0 1280x720x24"
    before=len(t.trace())
    compact_window(t.ptr,1280,720)
    t.wait(lambda:any(int(x)>1000 for x,y in ANCHOR.findall(t.trace()[before:])),
           "actual output did not become 1280x720")
    t.width,t.height=1280,720
    t.snapshot=lambda name:capture_physical(t,name)
    t.settle()


def native_captures(t,reference_resolution=False):
    # Actual native Rust clients, not only synthetic fixture windows, for
    # visual review. Fresh compositor and test directories; no user app use.
    for name,x in (("Files",454),("Notes",500),("Settings",545)):
        mark=len(t.trace())
        t.ptr.click(x,635)
        t.marker(f"dock launch local.veyra.{name} pid=",mark)
        t.marker("client surface mapped",mark)
        t.settle()
    if reference_resolution:
        resize_reference(t)
    t.snapshot("native-apps-desktop")
    _,mission=overview(t,"mission-control",None,snapshot="native-apps-mission")
    hover_preview(t,mission,next(iter(mission)),"native-apps-mission-hover")
    close_overview(t,lambda:t.ptr.key("Escape"))
    _,exposed=overview(t,"app-expose",None,snapshot="native-apps-expose")
    hover_preview(t,exposed,next(iter(exposed)),"native-apps-expose-hover")
    close_overview(t,lambda:t.ptr.key("Escape"))
    _,selection=switcher_open(t,3,snapshot="native-apps-switcher",verify_icons=False)
    try:
        switcher_close(t,selection,cancel=True)
    finally:
        t.ptr.hold_key("Alt_L",0)
    check_renderer(t)


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--theme",required=True,choices=("light","dark"))
    parser.add_argument("--out",type=Path)
    parser.add_argument("--reference-resolution",action="store_true",
                        help="capture real native app views at actual 1280x720; start Xvfb at least that large")
    args=parser.parse_args()
    safe_authentication()
    if args.out:
        args.out.mkdir(exist_ok=True,parents=True)
    with tempfile.TemporaryDirectory(prefix="veyra-dock-catalog.",dir="/tmp") as work:
        stage=Path(work)
        env,_=fixtures(stage,args.theme)
        env.pop("VEYRA_REDUCE_MOTION",None)
        env["VEYRA_PERF_TRACE"]="1"
        env["VEYRA_OVERVIEW_TRACE"]="1"
        with native_run(stage,env,args.out,"overview") as t:
            report=exercise(t,env)
    with tempfile.TemporaryDirectory(prefix="veyra-dock-catalog.",dir="/tmp") as work:
        stage=Path(work)
        env,_=fixtures(stage,args.theme)
        env.pop("VEYRA_REDUCE_MOTION",None)
        env["VEYRA_OVERVIEW_TRACE"]="1"
        env["VEYRA_SETTINGS_PAGE"]="appearance"  # preserve original comparison workload
        with native_run(stage,env,args.out,"native-overview") as t:
            native_captures(t,args.reference_resolution)
    report["nativeCaptureViewport"]=[1280,720] if args.reference_resolution else [1000,670]
    report["theme"]=args.theme
    report["nativeFilesNotesSettings"]=True
    if args.out:
        (args.out/"acceptance.json").write_text(json.dumps(report,ensure_ascii=False,indent=2)+"\n")
    print(json.dumps(report,ensure_ascii=False,indent=2))
    print(f"PASS {args.theme}: actual window overview, Exposé, switcher, focus and modal routing")


if __name__=="__main__":
    main()
