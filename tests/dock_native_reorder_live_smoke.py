#!/usr/bin/env python3
"""Native drag reorder, cancellation/removal, Spotlight repin and durable restart.

Authenticated private Xvfb only; every application is a real Veyra app, all
configuration and Notes data use a disposable owner-only fixture.
"""
import argparse
import json
import os
from pathlib import Path
import re
import tempfile
import time

from dock_catalog_live_smoke import PICK
from dock_stateful_live_smoke import safe_authentication, native_run
from notification_motion_smoke import fast_click
from spotlight_live_smoke import fast_keys, setup

PREFIX = "local.veyra."
HEADER = "VEYRA-DOCK-PINS-2\n"

def run(stage, theme, output, pack, normal_motion=False):
    env, _, _ = setup(stage, theme)
    env.pop("VEYRA_DOCK_SYSTEM_ITEMS", None)
    env.pop("VEYRA_NATIVE_LIFECYCLE", None)
    env.update(VEYRA_TEST_XVFB="1", VEYRA_REDUCE_MOTION=str(int(not normal_motion)), VEYRA_SYSTEM_CONTROLS="readonly",
        DBUS_SESSION_BUS_ADDRESS=f"unix:path={stage/'no-bus'}",
        DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={stage/'no-system-bus'}")
    if pack:
        env["VEYRA_COLLOID_ICON_THEME"] = str(pack.resolve(strict=True))
    pins = stage/"config/veyra/dock-pins"
    def order(t):
        lines = re.findall(r"^dock native order (.+)$", t.trace(), re.M)
        if not lines: return {}
        return {n:(int(x), int(y)) for n,x,y in re.findall(r"local[.]veyra[.](\w+):(-?\d+),(-?\d+)",lines[-1])}
    def expect(t, names):
        t.wait(lambda:list(order(t))==names, f"incorrect actual rendered native order {names}")
        assert list(order(t).values()) == sorted(order(t).values())
    def saved(t,names):
        expected=HEADER+"".join(PREFIX+n+"\n" for n in names)
        t.wait(lambda:pins.is_file() and pins.read_text()==expected,"explicit order did not persist")
        assert pins.stat().st_mode & 0o777 == 0o600
    def drag(t,src,dest=None,remove=False,cancel=False):
        old=len(t.trace())
        pt=order(t)[src]
        t.ptr.move(*pt)
        if normal_motion:
            time.sleep(.35);pt=order(t)[src];t.ptr.move(*pt);time.sleep(.15)
        t.ptr.button(1)
        if remove:
            t.ptr.move(pt[0], pt[1]-170)
            t.marker("dock drag remove-hint=true",old)
            time.sleep(.2)
            if output: t.snapshot("remove-hover-cancel" if cancel else "remove-hover")
        else: t.ptr.move(*order(t)[dest])
        if cancel: t.ptr.key("Escape")
        t.ptr.button(0)
        t.settle()
        return old

    with native_run(stage,env,output,"native-reorder-first") as t:
        expect(t,["Files","Notes","Settings"])
        assert not pins.exists()
        old=drag(t,"Notes","Settings",cancel=True)
        t.marker("dock drag cancel",old)
        assert not pins.exists()
        old=drag(t,"Files","Settings")
        t.marker("dock drag cancel",old)
        assert not pins.exists()
        old=drag(t,"Notes","Settings")
        t.marker("dock drag reorder",old)
        expect(t,["Files","Settings","Notes"]);saved(t,["Files","Settings","Notes"])
        old=drag(t,"Notes",remove=True,cancel=True)
        t.marker("dock drag cancel",old)
        saved(t,["Files","Settings","Notes"]);expect(t,["Files","Settings","Notes"])
        old=drag(t,"Notes",remove=True)
        t.marker("dock drag remove",old);saved(t,["Files","Settings"]);expect(t,["Files","Settings"])
        assert "dock launch local.veyra.Notes pid=" not in t.trace()
        t.snapshot("native-removed")
    with native_run(stage,env,output,"native-reorder-restart") as t:
        expect(t,["Files","Settings"]);saved(t,["Files","Settings"])
        # Spotlight repins the app but does not launch a second copy.
        t.open()
        start=len(t.trace());fast_keys(t.ptr,"notes")
        t.marker("native=1 apps=0 files=0",start)
        t.settle(park=False);fast_click(t.ptr,PICK)
        saved(t,["Files","Settings","Notes"]);expect(t,["Files","Settings","Notes"])
        assert "dock launch local.veyra.Notes pid=" not in t.trace()
        if t.selection_stays_open(start):
            t.close()
        # A real click still launches; then unpin from menu while running.
        old=len(t.trace());fast_click(t.ptr,order(t)["Notes"])
        t.marker("dock launch local.veyra.Notes pid=",old)
        t.marker("client surface mapped",old)
        t.settle()
        box,rows=t.context_at(order(t)["Notes"],PREFIX+"Notes")
        child,choices,anchor=t.submenu(box,rows)
        t.submenu_pointer_pick(box,child,choices,anchor,"unpin")
        saved(t,["Files","Settings"]);expect(t,["Files","Settings","Notes"])
        t.settle()
        box,rows=t.context_at(order(t)["Notes"],PREFIX+"Notes")
        t.menu_action(box,rows,"quit")
        expect(t,["Files","Settings"])
        assert t.trace().count("dock launch local.veyra.Notes pid=")==1
    return {"theme":theme,"normalMotion":normal_motion,"reorder":True,"escape":True,"fixedFiles":True,"dragOut":True,
            "persisted":True,"rePin":True,"runningUnpinRetained":True,"quitRemovesUnpinned":True}

if __name__=="__main__":
    safe_authentication()
    assert not os.environ.get("WAYLAND_DISPLAY") and not os.environ.get("WAYLAND_SOCKET")
    p=argparse.ArgumentParser()
    p.add_argument("--theme",choices=("light","dark"),required=True)
    p.add_argument("--out",type=Path,required=True)
    p.add_argument("--pack",type=Path)
    p.add_argument("--normal-motion",action="store_true")
    args=p.parse_args()
    args.out.mkdir(parents=True,exist_ok=False)
    with tempfile.TemporaryDirectory(prefix="veyra-native-dock-reorder-") as d:
        result=run(Path(d),args.theme,args.out,args.pack,args.normal_motion)
    (args.out/"result.json").write_text(json.dumps(result,indent=2)+"\n")
    print(json.dumps(result),flush=True)
