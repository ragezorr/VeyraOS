#!/usr/bin/env python3
"""Actual running-dot pixels from two native apps in a private Xvfb session."""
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
from window_state_smoke import ORIGIN, MINIMIZE, plus


def dot_centers(t, theme):
    # The running dots are painted as an opaque 4-logical-pixel core above
    # the tray. Read actual X11 pixels, not status flags or app traces.
    left, top, width, height = 295, 656, 410, 8
    stride, pixels = t.probe.read((left, top, width, height))
    target = (233, 234, 241) if theme == "dark" else (0, 0, 0)
    xs = set()
    for y in range(height):
        for x in range(width):
            i = y * stride + x * 4
            b, g, r = pixels[i:i+3]
            if max(abs(v - c) for v, c in zip((r, g, b), target)) <= 7:
                xs.add(x+left)
    groups = []
    for x in sorted(xs):
        if not groups or x != groups[-1][-1]+1:
            groups.append([])
        groups[-1].append(x)
    return [(g[0]+g[-1]+1)*.5 for g in groups]


def same_centers(actual, expected, tolerance=2.0):
    return len(actual)==len(expected) and all(
        abs(a-b)<=tolerance for a,b in zip(actual,expected))


def run(stage, theme, out, pack):
    env = prepare(stage, theme)
    env.update(VEYRA_REDUCE_MOTION="0", VEYRA_WINDOW_MOTION_TRACE="1",
               VEYRA_DOCK_TRACE="1", VEYRA_SYSTEM_CONTROLS="readonly",
               DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={stage/'no-system-bus'}",
               DBUS_SESSION_BUS_ADDRESS=f"unix:path={stage/'no-session-bus'}",
               WINIT_X11_SCALE_FACTOR="1")
    if pack is not None:
        env["VEYRA_COLLOID_ICON_THEME"] = str(pack.resolve(strict=True))
    phases = {}
    with native_run(stage, env, out, f"running-indicator-{theme}") as t:
        def check(name, expected):
            t.settle()
            dots = t.wait(lambda: dot_centers(t,theme) if expected and
                          same_centers(dot_centers(t,theme),expected) else
                          True if not expected and not dot_centers(t,theme) else
                          None, f"{name}: expected {expected}, measured {dot_centers(t,theme)}")
            measured=dot_centers(t,theme)
            phases[name]=measured
            t.snapshot(f"{theme}-{name}")
            return measured

        check("empty", [])
        def launch(name, point):
            mark = len(t.trace())
            fast_click(t.ptr,point)
            trace = f"dock launch local.veyra.{name} pid="
            t.marker(trace,mark)
            t.marker("client surface mapped",mark)
            return int(re.search(re.escape(trace)+r"(\d+)",t.trace()[mark:])[1])

        files_pid=launch("Files",(455,637))
        check("files", [455])
        notes_pid=launch("Notes",(500,637))
        # Notes is frontmost but Files must retain its own normal dot.
        check("notes-frontmost", [455,500])

        # Real magnification spreads the two running icons sideways. Their
        # dots must also move; there must still only be one point per app.
        t.ptr.move(500,637)
        time.sleep(.65)
        hovered = dot_centers(t,theme)
        assert len(hovered)==2 and abs(hovered[0]-455)>5, hovered
        phases["magnified"]=hovered
        t.snapshot(f"{theme}-magnified")

        t.settle()
        box, rows=t.context_at((455,637),"local.veyra.Files")
        offset=len(t.trace())
        t.menu_action(box,rows,"hide")
        t.marker("dock menu action hide id=local.veyra.Files",offset)
        check("hidden-files", [455,500])
        fast_click(t.ptr,(455,637))
        check("shown-files", [455,500])
        assert Path(f"/proc/{files_pid}/exe").exists()
        assert t.trace().count("dock launch local.veyra.Files pid=")==1

        offset=len(t.trace())
        fast_click(t.ptr,plus(ORIGIN,MINIMIZE))
        t.marker("window state minimized app=local.veyra.Files",offset)
        # A separate thumbnail widens tray by one cell plus its gutter.
        check("minimized-files", [428,473])
        offset=len(t.trace())
        fast_click(t.ptr,(428,637))
        t.marker("window state restored app=local.veyra.Files",offset)
        check("restored-files", [455,500])
        assert t.trace().count("dock launch local.veyra.Files pid=")==1

        for app, pid, point, remaining in (
            ("Files",files_pid,(455,637),[500]), ("Notes",notes_pid,(500,637),[]),
        ):
            box, rows=t.context_at(point,"local.veyra."+app)
            t.menu_action(box,rows,"close","quit","close-windows","close-app","quit-app")
            t.wait(lambda:not Path(f"/proc/{pid}/exe").exists(),f"{app} did not quit")
            check("quit-"+app.lower(),remaining)
            assert t.trace().count(f"dock launch local.veyra.{app} pid=")==1
        assert phases["empty"]==phases["quit-notes"]==[]
    return phases


def main():
    safe_authentication()
    assert not os.environ.get("WAYLAND_DISPLAY") and not os.environ.get("WAYLAND_SOCKET")
    ap=argparse.ArgumentParser()
    ap.add_argument("--theme", choices=("light","dark"), required=True)
    ap.add_argument("--out",type=Path)
    ap.add_argument("--pack",type=Path)
    args=ap.parse_args()
    if args.out:
        args.out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-running-indicator-") as tmp:
        result=run(Path(tmp),args.theme,args.out,args.pack)
    if args.out:
        (args.out/f"{args.theme}.json").write_text(json.dumps(result,indent=2))
    print(json.dumps(result),flush=True)

if __name__=="__main__":
    main()
