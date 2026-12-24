#!/usr/bin/env python3
"""Real private Xvfb acceptance of stateful external Dock operations.

Each installed entry and xdg_toplevel is a disposable local fixture. Only
manual physical key/pointer input requests actions. Restarts use the same
private XDG config, never the real session or the user's config/apps.
"""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import shutil
import stat
import tempfile
import time

from dock_catalog_live_smoke import ANCHOR, APPS, ID_PREFIX, LiveDock, ROGUE, center, color_bbox, executable_name, fixtures
from notification_layout_live_smoke import compact_window
from notification_live_smoke import compositor
from notification_motion_smoke import fast_click

PIN_HEADER = "VEYRA-DOCK-PINS-1\n"
MENU_BOUNDS = re.compile(r"dock menu open=true id=(\S+) x=(-?\d+) y=(-?\d+) w=(\d+) h=(\d+)")
MENU_CLOSED = "dock menu open=false"
MENU_ROW = re.compile(r"dock menu row index=(\d+) kind=([^\s]+)(?: center=(-?\d+),(-?\d+))? y=(-?\d+)(?: h=(\d+))?")
SUBMENU_BOUNDS = re.compile(r"dock submenu open=true(?: id=\S+)? x=(-?\d+) y=(-?\d+) w=(\d+) h=(\d+)")
SUBMENU_ROW = re.compile(r"dock submenu row index=(\d+) kind=([^\s]+)(?: center=(-?\d+),(-?\d+))? y=(-?\d+)(?: h=(\d+))?")
PRIMARY_INK=(38,119,191)
SECONDARY_INK=(162,87,220)
UNVERIFIED_INK=(207,80,41)
KNOWN = {name:i for i,(name,_) in enumerate(APPS)}


def file_bytes(order):
    return (PIN_HEADER+"".join(f"{ID_PREFIX}{app}\n" for app in order)).encode()


def safe_authentication():
    auth=Path(os.environ.get("XAUTHORITY","/missing"))
    assert (os.environ.get("VEYRA_TEST_XVFB")=="1" and os.environ.get("DISPLAY","").startswith(":")
            and auth.is_file() and auth.parent.name.startswith("xvfb-run.")), "use authenticated private Xvfb"


def button(pointer,num,down):
    pointer.test.XTestFakeButtonEvent(pointer.d,num,down,0)
    pointer.lib.XFlush(pointer.d)
    time.sleep(.09)


@contextmanager
def native_run(stage,env,output,label):
    with compositor(stage,env,label) as (proc,log):
        from nested_smoke import Pointer
        p=Pointer()
        try:
            p.focus_outer()
            t=StatefulDock(proc,log,p,stage,output)
            t.marker("desktop spotlight anchor")
            t.settle()
            yield t
        finally:
            p.close()
            if output:
                shutil.copyfile(log,output/f"{label}.log")
                for event in stage.glob("*.events"):
                    shutil.copyfile(event,output/event.name)


class StatefulDock(LiveDock):
    @property
    def pin_path(self):
        return self.catalog/"config/veyra/dock-pins"

    def physical_order(self,apps=KNOWN):
        present=[]
        for name in apps:
            box=self.dock_rect(KNOWN[name],wait=False)
            if box:
                present.append((box[0],name))
        return [name for _,name in sorted(present)]

    def expect_order(self,order):
        self.wait(lambda:self.physical_order()==list(order),f"incorrect actual painted Dock order, expected {order}")
        return [(name,self.dock_rect(KNOWN[name])) for name in order]

    def saved(self,order):
        path=self.pin_path
        contents=file_bytes(order)
        self.wait(lambda:path.is_file() and path.read_bytes()==contents,"wrong actual persisted canonical app ordering")
        assert stat.S_IMODE(path.stat().st_mode)==0o600
        assert stat.S_IMODE(path.parent.stat().st_mode)==0o700
        assert not path.is_symlink()
        return path.stat().st_ino

    def starts(self):
        return sum(path.read_text().count("start pid=") for path in self.catalog.glob("*.events"))

    def coord(self,name):
        return center(self.dock_rect(KNOWN[name]))

    def at_size(self,width):
        start=len(self.trace())
        compact_window(self.ptr,width)
        self.wait(lambda:any((int(x)<390)==(width==390) for x,y in ANCHOR.findall(self.trace()[start:])),
                  f"actual outer viewport didn't become {width}px")
        self.width=width
        self.settle()

    def gesture(self,source,target=None,*,escape=False,outside=False):
        x,y=self.coord(source)
        tx,ty=self.coord(target) if target else (min(self.width-4,x+35),y)
        start=len(self.trace())
        starts=self.starts()
        self.ptr.move(x,y)
        self.ptr.button(1)
        self.ptr.move(x+(tx-x)//2,y)
        self.ptr.move(tx,ty)
        # Magnification shifts the rendered neighboring cells. Aim at the
        # destination actually presented after the pointer approaches it,
        # not merely the old resting coordinate (which can be another ID).
        if target:
            for _ in range(3):
                time.sleep(.13)
                rx,ry=self.coord(target)
                if abs(tx-rx)<=2 and abs(ty-ry)<=2:
                    break
                tx,ty=rx,ry
                self.ptr.move(tx,ty)
        if escape:
            self.ptr.key("Escape")
        if outside:
            self.ptr.move(tx,580)
        self.ptr.button(0)
        self.settle()
        assert self.starts()==starts,"drag started an application"
        assert all(action not in ("launch","focus") for action,id in self.actions(start)),self.trace()[start:]

    def window_event(self,name,kind,ident,after=0):
        return self.wait(
            lambda:next((int(x[1]) for x in re.finditer(
                fr"^{kind} id={ident} pid=(\d+)$",self.events(name)[after:],re.M)),None),
            f"no actual Wayland fixture event {kind} for window {ident}",
        )

    def context(self,name):
        return self.context_at(self.coord(name),ID_PREFIX+name)

    def context_at(self,p,expected_id):
        offset=len(self.trace())
        self.ptr.move(*p)
        button(self.ptr,3,1)
        button(self.ptr,3,0)
        m=self.wait(lambda:MENU_BOUNDS.search(self.trace()[offset:]),"actual Dock menu did not open or trace bounds")
        assert m[1]==expected_id,(m.groups(),expected_id)
        box=tuple(map(int,m.groups()[1:]))
        assert 7<=box[0]<=self.width-box[2]-7 and 25<=box[1]<670-box[3],box
        self.settle(park=False)
        details={int(i):(action,int(y),int(h) if h else 24)
                 for i,action,cx,cy,y,h in MENU_ROW.findall(self.trace()[offset:])}
        assert details, self.trace()[offset:]
        return box,details

    def submenu(self,box,rows,*,keyboard=False):
        choices=[(i,r) for i,r in sorted(rows.items()) if r[0] in ("options","submenu")]
        assert len(choices)==1,rows
        index,record=choices[0]
        anchor=self.row_center(box,record)
        offset=len(self.trace())
        if keyboard:
            for _ in range(sorted(rows).index(index)+1):
                self.ptr.key("Down")
            self.ptr.key("Right")
        else:
            self.ptr.move(*anchor)
        return self.submenu_result(offset,box,anchor)

    def submenu_result(self,offset,box,anchor):
        opened=self.wait(lambda:SUBMENU_BOUNDS.search(self.trace()[offset:]),"actual Options child not opened")
        panel=tuple(map(int,opened.groups()))
        rows={int(i):(label,int(y),int(h) if h else 24)
              for i,label,cx,cy,y,h in SUBMENU_ROW.findall(self.trace()[offset:])}
        assert rows and 7<=panel[0]<=self.width-panel[2]-7 and 25<=panel[1]<670-panel[3],(panel,rows)
        expected_overlap=6
        overlap=min(box[0]+box[2],panel[0]+panel[2])-max(box[0],panel[0])
        assert overlap==expected_overlap,(box,panel,overlap)
        return panel,rows,anchor

    def submenu_pointer_pick(self,main,child,rows,anchor,*kinds,capture=False):
        matches=[v for v in rows.values() if v[0] in kinds]
        assert len(matches)==1,(rows,kinds)
        target=self.row_center(child,matches[0])
        edge_main=main[0]+main[2] if child[0]>main[0] else main[0]
        edge_child=child[0] if child[0]>main[0] else child[0]+child[2]
        self.ptr.move((edge_main+edge_child)//2,anchor[1])
        if capture:
            self.ptr.move(*target)
            self.settle(park=False)
            self.menu_snapshot("dock-submenu-child-hover",child,rows)
        self.ptr.click(*target)

    def window_color(self,rgb):
        return color_bbox(self.probe,(0,25,min(self.width,445),260),rgb,tolerance=2)

    def menu_snapshot(self,name,geometry,rows):
        self.snapshot(name)
        if self.output:
            (self.output/f"{name}.json").write_text(json.dumps(
                {"viewport":[self.width,670],"box":geometry,"rows":rows},indent=2)+"\n")

    def row_center(self,box,record):
        _,y,h=record
        if y<box[1]:
            y+=box[1]
        point=(box[0]+box[2]//2,y+h//2)
        assert box[1]<point[1]<box[1]+box[3],(point,box,record)
        return point

    def menu_action(self,box,details,*kinds):
        matches=[record for record in details.values() if record[0] in kinds]
        assert len(matches)==1,(details,kinds)
        self.ptr.click(*self.row_center(box,matches[0]))

    def menu_cancel(self,action):
        offset=len(self.trace())
        started=self.starts()
        action()
        self.settle()
        assert self.starts()==started and not self.actions(offset),self.trace()[offset:]
        assert MENU_CLOSED in self.trace()[offset:],self.trace()[offset:]


def order_before_restart(t):
    assert not t.pin_path.exists(), "Dock created pin state without a user choice"
    assert not t.physical_order() and not t.starts()
    for name in ("Cobalt","Amber","Jade"):
        t.toggle("pin",name)
    order=("Cobalt","Amber","Jade")
    t.expect_order(order)
    before=t.saved(order)
    t.snapshot("dock-order-initial")
    # Both cancellation paths leave physical order and persisted inode
    # untouched. A simple pointer release is never confused with a launch.
    cancel_at=len(t.trace())
    t.gesture("Cobalt","Jade",escape=True)
    t.marker("dock drag cancel",cancel_at)
    t.expect_order(order)
    assert t.saved(order)==before
    cancel_at=len(t.trace())
    t.gesture("Cobalt","Jade",outside=True)
    t.marker("dock drag cancel",cancel_at)
    t.expect_order(order)
    assert t.saved(order)==before
    reorder_at=len(t.trace())
    t.gesture("Cobalt","Jade")
    t.marker("dock drag reorder",reorder_at)
    reordered=("Amber","Jade","Cobalt")
    t.expect_order(reordered)
    t.saved(reordered)
    assert not t.starts()
    t.snapshot("dock-order-reordered")
    return reordered


def restart_and_compact(t,order):
    t.marker(f"dock pins restored={len(order)} saved={len(order)}")
    assert not t.starts()
    positions=t.expect_order(order)
    t.saved(order)
    t.snapshot("dock-order-restored-after-restart")
    t.at_size(390)
    compact=t.expect_order(order)
    assert all(5<x1<x2<385 and 615<y1<y2<667 for n,(x1,y1,x2,y2) in compact),compact
    before=len(t.trace())
    t.gesture("Cobalt","Amber")
    t.marker("dock drag reorder",before)
    changed=("Cobalt","Amber","Jade")
    t.expect_order(changed)
    t.saved(changed)
    t.snapshot("dock-order-reordered-390")
    # Actual context exposes only a supported action in the narrow output.
    box,details=t.context("Jade")
    t.menu_snapshot("dock-context-compact",box,details)
    saved=t.pin_path.read_bytes()
    child,options,_=t.submenu(box,details)
    t.menu_snapshot("dock-submenu-compact",child,options)
    assert child[0]<box[0],(box,child)
    t.menu_cancel(lambda:t.ptr.click(45,405))
    assert t.pin_path.read_bytes()==saved
    box,details=t.context("Jade")
    keyboard_at=len(t.trace())
    child,options,_=t.submenu(box,details,keyboard=True)
    t.ptr.key("Left")
    t.marker("dock submenu open=false",keyboard_at)
    assert MENU_CLOSED not in t.trace()[keyboard_at:]
    t.menu_cancel(lambda:t.ptr.key("Escape"))
    assert t.pin_path.read_bytes()==saved
    assert not t.starts(),t.trace()[before:]
    t.at_size(1000)
    return positions,compact,box


def safe_restart_checks(stage,env,out):
    path=stage/"config/veyra/dock-pins"
    old_id_bytes=path.read_bytes()
    missing=stage/f"{ID_PREFIX}Jade.desktop"
    missing.unlink()
    with native_run(stage,env,out,"missing") as t:
        t.marker("dock pins restored=2 saved=3")
        assert t.physical_order()==["Cobalt","Amber"],t.physical_order()
        assert path.read_bytes()==old_id_bytes
        assert not t.actions() and t.starts()==0, t.trace()
        t.snapshot("dock-restart-missing-preserved")

    # Failure is all-or-nothing, and probing a damaged record is non-writing.
    stale=b"VEYRA-DOCK-PINS-0\n"+file_bytes(("Cobalt",))
    path.write_bytes(stale)
    with native_run(stage,env,out,"bad-format") as t:
        t.marker("dock pins load-failed")
        assert not t.physical_order()
        assert path.read_bytes()==stale
        t.toggle("pin","Amber")  # safe session-only changes remain usable
        t.expect_order(["Amber"])
        assert path.read_bytes()==stale and not t.starts()

    canary=stage/"not-dock-state"
    canary.write_bytes(file_bytes(("Cobalt",)))
    path.unlink()
    path.symlink_to(canary)
    with native_run(stage,env,out,"symlink-config") as t:
        t.marker("dock pins load-failed")
        assert not t.physical_order()
        t.toggle("pin","Amber")
        t.expect_order(["Amber"])
        assert path.is_symlink() and path.readlink()==canary
        assert canary.read_bytes()==file_bytes(("Cobalt",))
        assert not t.starts()
    return {"staleSkippedOnRestart":True,"staleIdsPreserved":True,
            "corruptUnchanged":True,"symlinkTargetUnchangedAndNotUsed":True}



def real_windows_and_context(t,env):
    app="Cobalt"
    exe=executable_name(KNOWN[app])
    t.toggle("pin",app)
    t.saved([app])
    start=len(t.trace())
    box,rows=t.context(app)
    t.menu_snapshot("dock-context-stopped",box,rows)
    t.menu_action(box,rows,"open","launch","show")
    t.action("launch",app,start)
    pid=t.window_event(exe,"window-ready",1)
    assert Path(f"/proc/{pid}/exe").resolve()==t.catalog/exe
    t.action("mapped",app,start)

    # Build two real surfaces through a single authenticated Wayland client.
    t.ptr.key("F7")
    assert t.window_event(exe,"window-ready",2)==pid
    assert t.window_event(exe,"window-focused",2)==pid
    assert t.events(exe).count("start pid=")==1
    cases=[]
    with t.unbound_peer(env) as rogue:
        assert t.window_event(ROGUE,"window-focused",1)==rogue.pid
        menu,rows=t.context(app)
        windows=[r for r in rows.values() if r[0] in ("window","show-window","focus-window")]
        assert len(windows)==2,rows
        t.menu_snapshot("dock-context-two-windows",menu,rows)
        hovered=t.row_center(menu,windows[0])
        # Compare actual hover pixels, not merely a state trace.
        probe=(hovered[0]-25,hovered[1]-7,50,14)
        saved=t.probe.read(probe)
        t.ptr.move(*hovered)
        t.wait(lambda:t.probe.read(probe)!=saved,"frame did not paint position-dependent menu hover")
        t.menu_snapshot("dock-context-two-windows-hover",menu,rows)

        # Starting on a title row and releasing over a different row must
        # do nothing, regardless of any hover or cached command index.
        displaced=t.row_center(menu,windows[1])
        no_action=len(t.trace())
        t.ptr.button(1)
        t.ptr.move(*displaced)
        t.ptr.button(0)
        assert "dock menu action " not in t.trace()[no_action:],t.trace()[no_action:]
        t.ptr.move(*hovered)
        active_at=len(t.events(exe))
        trace_at=len(t.trace())
        t.ptr.click(*hovered)
        t.marker(MENU_CLOSED,trace_at)
        t.ptr.key("F8")
        match=t.wait(lambda:re.search(r"^window-f8 id=([12]) pid=(\d+)$",
                                       t.events(exe)[active_at:],re.M),
                     "selected first real menu row did not focus its advertised client window")
        assert int(match[2])==pid
        cases.append(int(match[1]))

        # A menu reopen at the actual compact width must still let us choose
        # the other real window. Row order may express MRU, so check both
        # advertised targets rather than assuming a sorting convention.
        t.at_size(390)
        for i in range(2):
            menu,rows=t.context(app)
            assert 6<=menu[0] and menu[0]+menu[2]<=384,menu
            compact=[r for r in rows.values() if r[0] in ("window","show-window","focus-window")]
            assert len(compact)==2,rows
            if i==0:
                t.menu_snapshot("dock-context-two-windows-390",menu,rows)
            at=len(t.events(exe))
            t.ptr.click(*t.row_center(menu,compact[i]))
            t.ptr.key("F8")
            other=t.wait(lambda:re.search(r"^window-f8 id=([12]) pid=(\d+)$",
                                            t.events(exe)[at:],re.M),
                         "compact window row did not focus a verified live window")
            assert int(other[2])==pid
            cases.append(int(other[1]))
            if set(cases)=={1,2}:
                break
        assert set(cases)=={1,2},cases
        assert t.events(exe).count("start pid=")==1
        t.at_size(1000)

        # Hide is genuine per-app, not a disguised Minimize. Minimize
        # window 1 using the actual client's XDG request, then prove the
        # ordinary Show does not restore that separately minimized window.
        assert cases[-1]==1,cases
        marked=len(t.events(exe))
        t.ptr.key("F11")
        assert t.window_event(exe,"window-minimize-request",1,marked)==pid
        t.wait(lambda:not t.window_color(PRIMARY_INK) and t.window_color(SECONDARY_INK),
               "ordinary XDG minimize did not remove only the first window")
        box,rows=t.context(app)
        assert any(r[0]=="overview" for r in rows.values()),rows
        t.menu_action(box,rows,"hide")
        t.wait(lambda:not t.window_color(PRIMARY_INK) and not t.window_color(SECONDARY_INK)
               and t.window_color(UNVERIFIED_INK),"Hide did not isolate verified app's windows")
        t.snapshot("dock-context-hidden-windows")
        box,rows=t.context(app)
        t.menu_action(box,rows,"show")
        t.wait(lambda:t.window_color(SECONDARY_INK) and not t.window_color(PRIMARY_INK)
               and t.window_color(UNVERIFIED_INK), "Show resurrected an unrelated or separately minimized window")
        t.snapshot("dock-context-shown-still-minimized")

        # Non-destructive close semantics: the fixture delays consent.
        # Both real toplevels receive XDG close, but neither PID nor unrelated
        # same-app-ID peer may be terminated or sent a matching close event.
        box,rows=t.context(app)
        before=len(t.events(exe))
        wrong_before=len(t.events(ROGUE))
        t.menu_action(box,rows,"quit","close","close-windows","close-app","quit-app")
        assert t.window_event(exe,"window-close-request",1,before)==pid
        assert t.window_event(exe,"window-close-request",2,before)==pid
        t.settle()
        assert rogue.poll() is None and "window-close-request" not in t.events(ROGUE)[wrong_before:]
        assert (Path(f"/proc/{pid}/exe").resolve()==t.catalog/exe
                and not re.search(r"^(window-closed|exit) ",t.events(exe)[before:],re.M))
        for i in (1,2):
            assert t.events(exe)[before:].count(f"window-close-request id={i} pid=")==1

        # Unpin keeps the running record, rather than killing/relaunching.
        box,rows=t.context(app)
        submenu,actions,anchor=t.submenu(box,rows)
        t.menu_snapshot("dock-submenu-native",submenu,actions)
        t.submenu_pointer_pick(box,submenu,actions,anchor,"unpin","remove",capture=True)
        t.saved([])
        t.expect_order([app])
        box,rows=t.context(app)
        submenu,actions,_=t.submenu(box,rows,keyboard=True)
        assert list(r[0] for r in actions.values())==["pin"],actions
        t.ptr.key("Down")
        t.ptr.key("Return")
        t.saved([app])
        assert t.events(exe).count("start pid=")==1

    # A client handles its own unsaved-document policy and closes one
    # toplevel on F10. Reopening the menu shows one real surviving window.
    box,rows=t.context(app)
    last=[r for r in rows.values() if r[0] in ("window","show-window","focus-window")]
    assert len(last)==2,rows
    at=len(t.events(exe))
    t.ptr.click(*t.row_center(box,last[0]))
    t.ptr.key("F8")
    active=t.wait(lambda:re.search(r"^window-f8 id=([12]) pid=(\d+)$",
                                    t.events(exe)[at:],re.M),"no last focused window for client's own close")
    which=int(active[1])
    t.ptr.key("F10")
    assert t.window_event(exe,"window-closed",which,at)==pid
    box,rows=t.context(app)
    listed=[r for r in rows.values() if r[0]=="window"]
    if listed:
        assert len(listed)==1,rows
        remaining=listed
        focus_at=len(t.events(exe))
        t.ptr.click(*t.row_center(box,remaining[0]))
    else:
        remaining=[r for r in rows.values() if r[0] in ("show","show-window","focus-window","open","restore")]
        focus_at=len(t.events(exe))
        if remaining:
            assert len(remaining)==1,rows
            t.ptr.click(*t.row_center(box,remaining[0]))
        else:
            # Visible singleton may no longer offer an explicit Show row:
            # dismiss and use the real icon to focus the existing client.
            t.ptr.key("Escape")
            t.ptr.click(*t.coord(app))
    t.ptr.key("F8")
    assert t.window_event(exe,"window-f8",3-which,focus_at)==pid
    t.ptr.key("Escape")
    assert t.event(exe,"exit",focus_at)==pid
    t.action("unmapped",app,start)
    box,rows=t.context(app)
    submenu,actions,anchor=t.submenu(box,rows)
    t.submenu_pointer_pick(box,submenu,actions,anchor,"unpin","remove")
    t.saved([])
    t.expect_order([])
    return {"verifiedMultiwindowPid":pid,"physicalWindowRowTargets":cases,
            "unverifiedPeerExcluded":True,"xdgCloseRequestedAllWithoutKilling":True,
            "contextPinAndUnpin":True,"hideShowPreservedSeparatelyMinimized":True}



def native_reference_menu(t):
    """Use Files' actual native menu for a like-for-like V41 idle/hover crop."""
    offset=len(t.trace())
    t.ptr.click(455,635)
    t.marker("dock launch local.veyra.Files pid=",offset)
    t.settle()
    menu,rows=t.context_at((455,635),"local.veyra.Files")
    assert 100<=menu[2]<=300 and 50<=menu[3]<200,menu
    t.marker("desktop dock-context glass gpu active")
    t.menu_snapshot("dock-context-native-files",menu,rows)
    first=next(iter(rows.values()))
    t.ptr.move(*t.row_center(menu,first))
    t.settle(park=False)
    t.menu_snapshot("dock-context-native-files-hover",menu,rows)
    t.menu_cancel(lambda:t.ptr.key("Escape"))
    return menu


def main():
    cli=argparse.ArgumentParser()
    cli.add_argument("--theme",required=True,choices=("light","dark"))
    cli.add_argument("--out",type=Path)
    args=cli.parse_args()
    safe_authentication()
    if args.out:
        args.out.mkdir(exist_ok=True,parents=True)
    with tempfile.TemporaryDirectory(prefix="veyra-dock-catalog.",dir="/tmp") as work:
        stage=Path(work)
        env,_=fixtures(stage,args.theme)
        with native_run(stage,env,args.out,"first") as active:
            restored=order_before_restart(active)
        with native_run(stage,env,args.out,"second") as active:
            order,compact,menu=restart_and_compact(active,restored)
        safe=safe_restart_checks(stage,env,args.out)
        (stage/"config/veyra/dock-pins").unlink()  # discard only synthetic symlink fixture
        with native_run(stage,env,args.out,"multiwindow") as active:
            advanced=real_windows_and_context(active,env)
            native_menu=native_reference_menu(active)
    report={"reorderedAndRestored":order,"compactPhysical":compact,"compactMenu":menu,
            "nativeFilesMenuBody":native_menu,**safe,**advanced}
    if args.out:
        (args.out/"acceptance.json").write_text(json.dumps(report,indent=2)+"\n")
    print(json.dumps(report,ensure_ascii=False))
    print(f"PASS {args.theme}: isolated pins, reorder, safe restart, true multiwindow menu and close")


if __name__=="__main__":
    main()
