#!/usr/bin/env python3
"""Real native titlebar and Window menu commands, isolated Xvfb only."""

import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

from app_menu_smoke import ANCHOR
from desktop_smoke import wait_log
from file_menu_smoke import ROOT, prepare
from nested_smoke import Pointer
from notification_motion_smoke import FrameProbe, fast_click
from window_state_smoke import (
    APPS, ORIGIN, PARK, STATE, dock_restore_point, plus, red_lamp, wait_for,
)


TITLE = (106, 27)
BODY_CONTROL = {"files": (595, 25), "notes": (180, 115), "settings": (200, 190)}
WINDOW_OPEN = "desktop window menu open=true"
WINDOW_CLOSE = "desktop window menu open=false"
MENU_MAX = "desktop window menu action=toggle-maximized"
MENU_MIN = "desktop window menu action=minimize"
DOUBLE = "window title double-click toggle-maximized"
FILLED = (0, 25, 1000, 578)


def click_sustained(ptr, point):
    # Each press must reach the live client and let it issue xdg_toplevel.move
    # before the release, exactly as a physical titlebar click does.
    ptr.move(*point)
    for down, delay in ((1, .065), (0, .045)):
        ptr.test.XTestFakeButtonEvent(ptr.d, 1, down, 0)
        ptr.lib.XFlush(ptr.d)
        time.sleep(delay)


def exercise(stage, name, theme):
    app, dock, size = APPS[name]
    app_id = "local.veyra." + app
    log = stage / "server.log"
    env = prepare(stage, theme)
    env.update(VEYRA_WINDOW_MOTION_TRACE="1", VEYRA_REDUCE_MOTION="1")
    with log.open("w") as server:
        proc = subprocess.Popen(
            [ROOT / "target/debug/veyra-compositor", "--desktop"], cwd=ROOT,
            env=env, stdout=server, stderr=server, text=True,
        )
        ptr = None
        try:
            wait_log(proc, log, "desktop frame ready 1000x670")
            ptr = Pointer()
            ptr.focus_outer()
            probe = FrameProbe(ptr)

            def dispatch(call, *messages):
                previous = log.read_text()
                call()
                for message in messages:
                    wait_log(proc, log, message, previous.count(message) + 1)
                return log.read_text()[len(previous):]

            def menu():
                anchors = {kind: (int(x), int(y)) for kind, x, y in ANCHOR.findall(log.read_text())}
                x, y = anchors["window"]
                dispatch(lambda: fast_click(ptr, (x, y)), WINDOW_OPEN)
                return (x + 24, 42), (x + 24, 65)

            def state(call, mode, rect, marker=None):
                suffix = dispatch(call, f"window state {mode} app={app_id}",
                                  *([marker] if marker else []))
                row = next((m for m in STATE.finditer(suffix) if m.groups()[:2] == (mode, app_id)), None)
                assert row and tuple(map(int, row.groups()[2:])) == rect, suffix
                if mode != "minimized":
                    wait_for(proc, log, lambda: red_lamp(probe, rect), "target did not paint")
                return suffix

            def inert(call, settle=.12):
                previous = log.read_text()
                call()
                time.sleep(settle)
                suffix = log.read_text()[len(previous):]
                assert not STATE.search(suffix) and MENU_MIN not in suffix and MENU_MAX not in suffix, suffix
                assert DOUBLE not in suffix, suffix
                return suffix

            # Disabled with no authenticated active window.
            minimize, toggle = menu()
            assert "hover=" not in inert(lambda: (fast_click(ptr, minimize), ptr.move(*toggle)))
            inert(lambda: fast_click(ptr, toggle))
            dispatch(lambda: ptr.key("Escape"), WINDOW_CLOSE)

            launch = f"dock launch {app_id} pid="
            proc_log = dispatch(lambda: fast_click(ptr, dock), launch,
                                f"client surface mapped {size[0]}x{size[1]}")
            pid = int(re.search(re.escape(launch) + r"(\d+)", proc_log)[1])
            wait_for(proc, log, lambda: red_lamp(probe, (*ORIGIN, *size)), "normal window did not paint")
            ptr.move(*PARK)

            # A genuine toolbar/editor/body target is not a title click.
            body = plus(ORIGIN, BODY_CONTROL[name])
            inert(lambda: (click_sustained(ptr, body), click_sustained(ptr, body)))
            if name == "files":
                ptr.key("Escape")

            # A genuine in-client title drag changes position, but is not
            # counted as either click of the next titlebar double-click.
            start = plus(ORIGIN, TITLE)
            delta = (24, 17)
            moved = plus(ORIGIN, delta)
            ptr.move(*start)
            dispatch(lambda: ptr.button(1), "interactive move started")
            ptr.move(*plus(start, delta))
            dispatch(lambda: ptr.button(0), f"interactive move finished {moved[0]},{moved[1]}")
            normal = (*moved, *size)

            title = plus(moved, TITLE)
            inert(lambda: click_sustained(ptr, title), settle=.02)
            # The second release is inside the double-click interval.
            state(lambda: click_sustained(ptr, title), "maximized", FILLED, DOUBLE)
            max_title = plus(FILLED[:2], TITLE)
            state(lambda: (click_sustained(ptr, max_title), click_sustained(ptr, max_title)),
                  "unmaximized", normal, DOUBLE)
            ptr.move(*PARK)

            # Press a different row from the one on release: no action.
            minimize, toggle = menu()
            def crossed():
                ptr.move(*minimize)
                ptr.button(1)
                ptr.move(*toggle)
                ptr.button(0)
            inert(crossed)
            dispatch(lambda: ptr.key("Escape"), WINDOW_CLOSE)

            # First click outside an open menu over the real green control
            # dismisses only the menu; must not click through.
            menu()
            outside = inert(lambda: fast_click(ptr, plus(moved, (65, 26))))
            assert WINDOW_CLOSE in outside, outside

            _, toggle = menu()
            state(lambda: fast_click(ptr, toggle), "maximized", FILLED, MENU_MAX)
            _, toggle = menu()
            state(lambda: fast_click(ptr, toggle), "unmaximized", normal, MENU_MAX)
            minimize, _ = menu()
            state(lambda: fast_click(ptr, minimize), "minimized", normal, MENU_MIN)
            ptr.move(*PARK)
            wait_for(proc, log, lambda: not red_lamp(probe, normal), "minimized client still visible")
            wait_log(proc, log, f"window dock thumbnail app={app_id}")
            target = dock_restore_point(log, app_id, dock)
            state(lambda: fast_click(ptr, target), "restored", normal)
            assert re.findall(re.escape(launch) + r"(\d+)", log.read_text()) == [str(pid)]
            assert Path(f"/proc/{pid}").exists()
            print(f"PASS {theme} {name}: real title double-click, drag, Window commands and safe dismissal")
        except Exception as exc:
            raise AssertionError(f"{exc}\n{log.read_text()}") from exc
        finally:
            if ptr is not None:
                ptr.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--theme", choices=("light", "dark"), action="append")
    parser.add_argument("--app", choices=APPS, action="append")
    opts = parser.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "only under private 1000×670 Xvfb"
    for theme in opts.theme or ("light", "dark"):
        for app in opts.app or APPS:
            with tempfile.TemporaryDirectory(prefix="veyra-window-commands-") as stage:
                exercise(Path(stage), app, theme)


if __name__ == "__main__":
    main()
