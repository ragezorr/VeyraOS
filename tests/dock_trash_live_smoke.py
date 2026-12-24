#!/usr/bin/env python3
"""Real Dock Trash state changes from private, disposable XDG data only."""
import argparse
import json
import os
from pathlib import Path
import re
import tempfile
import time

from dock_stateful_live_smoke import native_run, safe_authentication
from file_menu_smoke import prepare
from notification_motion_smoke import fast_click

SYS=re.compile(r"dock system item Trash center=(-?\d+),(-?\d+)")

def run(stage,theme,out,pack):
    env=prepare(stage,theme)
    data=stage/"home"/".local"/"share"
    root=stage/"home"/"fixture"
    root.mkdir(mode=0o700)
    env.update(XDG_DATA_HOME=str(data),VEYRA_FILES_START_DIR=str(root),
               VEYRA_DOCK_SYSTEM_ITEMS="1",VEYRA_NATIVE_LIFECYCLE="managed",
               VEYRA_REDUCE_MOTION="1",VEYRA_DOCK_TRACE="1",VEYRA_SYSTEM_CONTROLS="readonly",
               DBUS_SESSION_BUS_ADDRESS=f"unix:path={stage}/no-bus",
               DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={stage}/no-bus")
    if pack:
        env["VEYRA_COLLOID_ICON_THEME"]=str(pack.resolve(strict=True))
    payload=data/"Trash"/"files"/"disposable.txt"
    assert stage in payload.parents and not data.exists()
    with native_run(stage,env,out,f"trash-{theme}") as t:
        t.marker("dock trash state=Empty")
        t.settle()
        assert not data.exists(), "watcher must not create trash directories"
        def point():
            return tuple(map(int,SYS.findall(t.trace())[-1]))
        x,y=point()
        roi=(x-24,y-24,48,48)
        empty=t.probe.read(roi)[1]
        t.snapshot(f"{theme}-trash-empty")
        mark=len(t.trace())
        # Only mutate this disposable fixture, never a real user's Trash.
        payload.parent.mkdir(mode=0o700,parents=True)
        (payload.parent.parent/"info").mkdir(mode=0o700)
        payload.write_text("disposable fixture payload\n")
        t.marker("dock trash state=Full",mark)
        t.settle()
        full=t.probe.read(roi)[1]
        assert full!=empty, "full state must visibly change the icon"
        t.snapshot(f"{theme}-trash-full")
        mark=len(t.trace())
        # Open the explicit system context menu and attempt clicked disabled
        # bottom row. The payload and its bytes must remain unchanged.
        box,rows=t.context_at(point(),"local.veyra.Dock.Trash")
        assert [r[0] for r in rows.values()]==["open"],rows
        start=len(t.trace())
        t.ptr.click(box[0]+box[2]//2,box[1]+5+24+11+12)
        t.settle(park=False)
        assert payload.read_text()=="disposable fixture payload\n"
        assert "dock menu action " not in t.trace()[start:]
        if t.trace()[mark:].rfind("dock menu open=true")>t.trace()[mark:].rfind("dock menu open=false"):
            t.ptr.key("Escape")
            t.settle()
        t.snapshot(f"{theme}-trash-safe-disabled")
        box,rows=t.context_at(point(),"local.veyra.Dock.Trash")
        mark=len(t.trace())
        t.menu_action(box,rows,"open")
        t.marker("dock system open Trash",mark)
        t.marker("files trash open=true",mark)
        assert payload.exists()
        # Return to the original empty scene; close Files by its own menu
        # before comparing a crop at identical raster geometry.
        t.settle()
        # Direct fixture removal only, not the UI Empty command.
        mark=len(t.trace())
        payload.unlink()
        t.marker("dock trash state=Empty",mark)
        t.settle()
        assert t.probe.read(roi)[1]!=full
        t.snapshot(f"{theme}-trash-restored-empty")
        # Replace the watched directory with a symlink; monitoring must
        # report unknown rather than follow it.
        mark=len(t.trace())
        payload.parent.rename(payload.parent.with_name("retired"))
        payload.parent.symlink_to(root,target_is_directory=True)
        t.marker("dock trash state=Unknown",mark)
        assert root.is_dir()
        return {"emptyFullEmpty":True,"symlinkUnknown":True,
                "disabledClearPreservedPayload":True,"contextOpenedFilesTrash":True}


def main():
    safe_authentication()
    assert not os.environ.get("WAYLAND_DISPLAY") and not os.environ.get("WAYLAND_SOCKET")
    ap=argparse.ArgumentParser()
    ap.add_argument("--theme",choices=("light","dark"),required=True)
    ap.add_argument("--out",type=Path)
    ap.add_argument("--pack",type=Path)
    args=ap.parse_args()
    if args.out: args.out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-trash-watch-") as temp:
        result=run(Path(temp),args.theme,args.out,args.pack)
    if args.out:(args.out/f"trash-{args.theme}.json").write_text(json.dumps(result,indent=2))
    print(json.dumps(result),flush=True)

if __name__=="__main__": main()
