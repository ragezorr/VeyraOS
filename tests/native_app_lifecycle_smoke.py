#!/usr/bin/env python3
"""Managed native XDG close != Quit: private Xvfb and disposable data."""
import argparse
import json
import os
from pathlib import Path
import re
import tempfile
import time

from dock_catalog_live_smoke import PICK
from dock_stateful_live_smoke import native_run, safe_authentication
from dock_running_indicator_smoke import dot_centers, same_centers
from file_menu_smoke import prepare
from notification_motion_smoke import fast_click
from spotlight_live_smoke import fast_keys
from window_state_smoke import ORIGIN, CLOSE, plus, fast_chord

APPS = {
    "Files": (455,637),
    "Notes": (500,637),
    "Settings": (545,637),
    "Monitor": (568,637),
}
NOTE="lifecycleretainednote"
MAP=re.compile(r"space window mapped surface=(\S+) .*accessory=false")


def run(stage, name, theme, out, pack):
    env=prepare(stage,theme)
    env.update(VEYRA_NATIVE_LIFECYCLE="managed", VEYRA_DOCK_SYSTEM_ITEMS="0",
               VEYRA_REDUCE_MOTION="1", VEYRA_WINDOW_MOTION_TRACE="1",
               VEYRA_DOCK_TRACE="1", VEYRA_MONITOR_QA_TRACE="1",
               VEYRA_NOTES_TRACE="1", VEYRA_SYSTEM_CONTROLS="readonly",
               DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={stage/'no-system-bus'}",
               DBUS_SESSION_BUS_ADDRESS=f"unix:path={stage/'no-session-bus'}")
    if pack:
        env["VEYRA_COLLOID_ICON_THEME"]=str(pack.resolve(strict=True))
    appid="local.veyra."+name
    point=APPS[name]
    note=Path(env["XDG_DATA_HOME"])/"veyra/notes/note.txt"
    with native_run(stage,env,out,f"lifecycle-{theme}-{name.lower()}") as t:
        if name=="Monitor":
            # Pin the otherwise transient app without starting it, so the
            # same slot stays available for stopped-dot comparison after Quit.
            t.open()
            start=len(t.trace())
            fast_keys(t.ptr,"monitor")
            t.marker("native=1 apps=0 files=0",start)
            t.settle(park=False)
            fast_click(t.ptr,PICK)
            t.wait(lambda:t.pin_path.is_file() and appid in t.pin_path.read_text(),"Monitor pin")
            t.close()
        t.settle()
        launch=f"dock launch {appid} pid="
        start=len(t.trace())
        fast_click(t.ptr,point)
        t.marker(launch,start)
        t.marker("client surface mapped",start)
        pid=int(re.search(re.escape(launch)+r"(\d+)",t.trace()[start:])[1])
        first=t.wait(lambda: MAP.search(t.trace()[start:]),"first actual toplevel mapped")[1]
        assert Path(f"/proc/{pid}/exe").exists()
        # The inherited descriptor is a real private endpoint and is
        # CLOEXEC before any app workers spawn descendants.
        child_env=dict(kv.split(b"=",1) for kv in Path(f"/proc/{pid}/environ").read_bytes().split(b"\0") if b"=" in kv)
        fd=int(child_env[b"VEYRA_NATIVE_LIFECYCLE_FD"])
        info=Path(f"/proc/{pid}/fdinfo/{fd}").read_text()
        flags=int(re.search(r"flags:\s*([0-7]+)",info)[1],8)
        assert flags & os.O_CLOEXEC, info

        # A distinct note survives in memory across Close, not silently
        # persisted until explicit Save or actual Quit.
        if name=="Notes":
            t.settle()
            fast_chord(t.ptr,"a")
            fast_keys(t.ptr,NOTE)
            t.settle()
            assert not note.exists()
        t.settle()
        assert same_centers(dot_centers(t,theme),[point[0]],3),dot_centers(t,theme)
        t.snapshot(f"{theme}-{name}-running")
        start=len(t.trace())
        fast_click(t.ptr,plus(ORIGIN,CLOSE))
        t.marker(f"native lifecycle window closed app={name.lower()}",start)
        t.settle()
        assert Path(f"/proc/{pid}/exe").exists(), "red Close exited app"
        assert same_centers(dot_centers(t,theme),[point[0]],3),dot_centers(t,theme)
        if name=="Notes":
            assert not note.exists(), "closing window autosaved instead of preserving edit"
        if name=="Monitor":
            # Let any already-running sample finish. The closed app should
            # not schedule another, even beyond its ordinary 2s sample period.
            time.sleep(.3)
            samples=t.trace().count("monitor sample:")
            time.sleep(2.3)
            assert t.trace().count("monitor sample:")==samples, "closed monitor kept sampling"
        box,rows=t.context_at(point,appid)
        kinds={r[0] for r in rows.values()}
        assert "window" not in kinds and {"open","quit"}<=kinds,kinds
        t.ptr.key("Escape")
        t.settle()
        t.snapshot(f"{theme}-{name}-closed")
        start=len(t.trace())
        fast_click(t.ptr,point)
        t.marker(f"native lifecycle window reopened app={name.lower()}",start)
        t.marker("client surface mapped",start)
        second=t.wait(lambda:MAP.search(t.trace()[start:]),"second actual toplevel mapped")[1]
        assert first!=second, (first,second)
        assert Path(f"/proc/{pid}/exe").exists()
        assert t.trace().count(launch)==1
        t.settle()
        t.snapshot(f"{theme}-{name}-reopened")
        box,rows=t.context_at(point,appid)
        kinds={r[0] for r in rows.values()}
        assert {"window","close","quit"}<=kinds,kinds
        start=len(t.trace())
        t.menu_action(box,rows,"close")
        t.marker(f"native lifecycle window closed app={name.lower()}",start)
        t.settle()
        assert Path(f"/proc/{pid}/exe").exists()
        box,rows=t.context_at(point,appid)
        kinds={r[0] for r in rows.values()}
        assert "window" not in kinds and "quit" in kinds,kinds
        t.menu_action(box,rows,"quit")
        t.wait(lambda:not Path(f"/proc/{pid}/exe").exists(),"Quit did not reap managed app")
        t.settle()
        assert not dot_centers(t,theme),dot_centers(t,theme)
        assert t.trace().count(launch)==1
        if name=="Notes":
            assert note.read_text()==NOTE, note.read_text()
        t.snapshot(f"{theme}-{name}-quit")
        return {"pid":pid,"oldSurface":first,"newSurface":second,
                "closeKeptPid":True,"reopenKeptPid":True,"quitReaped":True,
                "privateFdCloseOnExec":True}


def main():
    safe_authentication()
    assert not os.environ.get("WAYLAND_DISPLAY") and not os.environ.get("WAYLAND_SOCKET")
    ap=argparse.ArgumentParser()
    ap.add_argument("--theme",choices=("light","dark"),required=True)
    ap.add_argument("--app",choices=tuple(APPS))
    ap.add_argument("--out",type=Path)
    ap.add_argument("--pack",type=Path)
    args=ap.parse_args()
    if args.out:
        args.out.mkdir(parents=True,exist_ok=True)
    result={}
    for name in [args.app] if args.app else APPS:
        with tempfile.TemporaryDirectory(prefix="veyra-native-lifecycle-") as td:
            result[name]=run(Path(td),name,args.theme,args.out,args.pack)
    if args.out:
        (args.out/f"lifecycle-{args.theme}.json").write_text(json.dumps(result,indent=2))
    print(json.dumps(result),flush=True)

if __name__=="__main__":
    main()
