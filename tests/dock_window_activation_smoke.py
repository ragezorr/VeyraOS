#!/usr/bin/env python3
"""Two verified real XDG windows, an unrelated foreground app, and physical Dock input."""
import argparse
import json
from pathlib import Path
import re
import tempfile

from dock_catalog_live_smoke import executable_name, fixtures
from dock_stateful_live_smoke import KNOWN, PRIMARY_INK, SECONDARY_INK, native_run, safe_authentication


def exercise(t):
    app = "Cobalt"
    exe = executable_name(KNOWN[app])
    other = "Amber"
    other_exe = executable_name(KNOWN[other])
    for name in (app, other):
        t.toggle("pin", name)
    def click(name):
        t.settle()
        t.ptr.click(*t.coord(name))
    def focused(expected):
        at = len(t.events(exe))
        t.ptr.key("F8")
        event = t.wait(lambda: re.search(r"^window-f8 id=(\d+) pid=(\d+)$",
                                         t.events(exe)[at:], re.M),
                       "focused app did not receive the physical F8 key")
        result, real_pid = map(int, event.groups())
        assert (result, real_pid) == (expected, pid), (result, real_pid, expected, pid)
        return result
    def change_app():
        click(other)
        at = len(t.events(other_exe))
        t.ptr.key("F8")
        assert t.event(other_exe, "received-f8", at) == other_pid
    def is_minimized(rgb):
        t.wait(lambda: not t.window_color(rgb), "minimized fixture pixels still visible")

    click(app)
    pid = t.window_event(exe, "window-ready", 1)
    t.ptr.key("F7")
    assert t.window_event(exe, "window-focused", 2) == pid
    click(other)
    other_pid = t.window_event(other_exe, "window-focused", 1)
    click(app)
    assert focused(2) == 2, "return to app must prefer its frontmost document"

    # Repeated clicks switch between visible siblings, but returning from
    # a different app must not resurrect a separately minimized document.
    click(app)
    focused(1)
    t.ptr.key("F11")
    t.window_event(exe, "window-minimize-request", 1)
    is_minimized(PRIMARY_INK)
    change_app()
    click(app)
    focused(2)
    is_minimized(PRIMARY_INK)
    click(app)
    focused(2)
    is_minimized(PRIMARY_INK)

    # Both minimized: the app icon restores only its frontmost document.
    t.ptr.key("F11")
    t.window_event(exe, "window-minimize-request", 2)
    is_minimized(SECONDARY_INK)
    click(app)
    focused(2)
    is_minimized(PRIMARY_INK)

    # Window rows are explicit: the other minimized document remains
    # reachable, and closing it in the client must leave its sibling alive.
    menu, rows = t.context(app)
    documents = [row for row in rows.values() if row[0] == "window"]
    assert len(documents) == 2, rows
    t.ptr.click(*t.row_center(menu, documents[1]))
    focused(1)
    t.ptr.key("F10")
    assert t.window_event(exe, "window-closed", 1) == pid
    click(app)
    focused(2)
    assert t.events(exe).count("start pid=") == 1
    assert t.events(other_exe).count("start pid=") == 1
    # Both disposable clients end through their own keyboard handler.
    t.ptr.key("Escape")
    assert t.event(exe, "exit") == pid
    change_app()
    t.ptr.key("Escape")
    assert t.event(other_exe, "exit") == other_pid
    return {"frontmostReturn": 2, "visibleCycle": [2, 1], "restoredWhenAllMinimized": 2,
            "explicitWindowRestored": 1, "clientCloseSurvivor": 2, "launchesPerApp": 1}


def exercise_handoff(t):
    app = "Cobalt"
    exe = executable_name(KNOWN[app])
    t.toggle("pin", app)
    t.ptr.click(*t.coord(app))
    launcher = t.event(exe, "launcher-start")
    gui = t.window_event(exe, "window-focused", 1)
    assert launcher != gui
    t.action("mapped", app)
    t.ptr.key("F5")
    assert t.event(exe, "launcher-released") == gui
    t.wait(lambda: not Path(f"/proc/{launcher}").exists(), "private launcher has not exited")
    # Only the previously authenticated GUI connection survives. The second
    # real document is created after its original launcher has been reaped.
    t.ptr.key("F7")
    assert t.window_event(exe, "window-focused", 2) == gui
    menu, rows = t.context(app)
    docs = [row for row in rows.values() if row[0] == "window"]
    assert len(docs) == 2, ("two authenticated sibling documents expected", rows)
    at = len(t.events(exe))
    t.menu_action(menu, rows, "quit", "close", "close-windows", "close-app", "quit-app")
    for doc in (1, 2):
        assert t.window_event(exe, "window-close-request", doc, at) == gui
    t.ptr.key("Escape")
    assert t.event(exe, "exit") == gui
    return {"verifiedGuiSurvivedLauncher": True, "documentsClosedViaXdg": 2}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--theme", choices=("light", "dark"), required=True)
    parser.add_argument("--handoff", action="store_true")
    args = parser.parse_args()
    safe_authentication()
    with tempfile.TemporaryDirectory(prefix="veyra-dock-catalog.", dir="/tmp") as work:
        stage = Path(work)
        env, _ = fixtures(stage, args.theme, launcher_handoff=args.handoff)
        with native_run(stage, env, None, "window-activation") as t:
            result = exercise_handoff(t) if args.handoff else exercise(t)
    print(json.dumps({"theme": args.theme, **result}))


if __name__ == "__main__":
    main()
