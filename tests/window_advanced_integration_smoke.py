#!/usr/bin/env python3
"""Independent Xvfb integration through real Files resize, title, bar and Dock."""

import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_menu_smoke import ROOT, prepare
from nested_smoke import Pointer
from notification_banner_smoke import snapshot_if_requested
from notification_motion_smoke import FrameProbe, fast_click
from settings_smoke import read_screen
from window_state_smoke import (
    APPS, CLOSE, MAXIMIZE, dock_restore_point, plus, red_lamp, wait_for,
)

APP = "local.veyra.Files"
INITIAL = (30, 34, 708, 413)
PARK = (978, 452)
MENU = "desktop window menu "
ANCHOR = re.compile(MENU + r"anchor (\d+),(\d+)")
POPUP = re.compile(r"window arrange popup x=(-?\d+) y=(-?\d+) w=(\d+) h=(\d+)")
STATE = re.compile(
    r"window state (minimized|restored|maximized|unmaximized|tiled-left|tiled-right) "
    r"app=(\S+) at=(-?\d+),(-?\d+) size=(\d+)x(\d+)"
)
REAL_RESIZE = re.compile(
    r"window resize committed app=local\.veyra\.Files at=(-?\d+),(-?\d+) "
    r"size=(\d+)x(\d+) active=(true|false)"
)
LEFT, RIGHT, RESTORE = (42, 51), (101, 51), (101, 130)
FILL = (0, 25, 1000, 578)
LEFT_HALF, RIGHT_HALF = (0, 25, 500, 578), (500, 25, 500, 578)


def moved_rect(rect, delta, *, corner):
    x, y, w, h = rect
    dx, dy = delta
    return (x + dx, y + dy, w - dx, h - dy) if corner else (x + dx, y, w - dx, h)


def physical_drag(pointer, point, delta):
    pointer.move(*point)
    pointer.button(1)
    try:
        pointer.move(*plus(point, (delta[0] // 2, delta[1] // 2)))
        pointer.move(*plus(point, delta))
    finally:
        pointer.button(0)


def double_click(pointer, point):
    pointer.move(*point)
    # Leave each button down long enough for the native titlebar's
    # asynchronous xdg_toplevel.move request to reach the compositor.
    for _ in range(2):
        pointer.button(1)
        pointer.button(0)


def exercise(stage, theme, output):
    env = prepare(stage, theme)
    env.update(VEYRA_WINDOW_MOTION_TRACE="1", VEYRA_WINDOW_ARRANGE_TRACE="1",
               VEYRA_REDUCE_MOTION="1")
    log = stage / "server.log"
    with log.open("w") as out:
        proc = subprocess.Popen(
            [ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
            cwd=ROOT, env=env, stdout=out, stderr=out, text=True,
        )
        pointer = None
        try:
            startup = wait_log(proc, log, "client surface mapped 708x413")
            sock = Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$", startup, re.M)[1])
            assert sock.is_socket()
            launch = re.compile(r"dock launch local\.veyra\.Files pid=(\d+)")
            pid = int(launch.search(startup)[1])
            pointer = Pointer()
            pointer.focus_outer()
            probe = FrameProbe(pointer)

            def trace():
                return log.read_text()

            def pending(predicate, complaint):
                return wait_for(proc, log, predicate, complaint)

            def image(name):
                if output:
                    snapshot_if_requested(output, name, read_screen(draw_mouse=False))

            def wait_red(rect):
                pointer.move(*PARK)
                pending(lambda: red_lamp(probe, rect), f"active controls not at {rect[:2]}")

            def state(offset, want):
                match = pending(
                    lambda: next((m for m in STATE.finditer(trace()[offset:])
                                  if m[1] == want and m[2] == APP), None),
                    f"no {want} transition",
                )
                return tuple(map(int, match.groups()[2:]))

            def resize(rect, delta, *, corner):
                point = plus(rect[:2], (4, 9 if corner else 205))
                expected = moved_rect(rect, delta, corner=corner)
                offset = len(trace())
                physical_drag(pointer, point, delta)
                # Match final released configure, not a provisional hint or
                # intermediate mouse sample.
                final = pending(
                    lambda: next((m for m in REAL_RESIZE.finditer(trace()[offset:])
                                  if m[5] == "false"), None),
                    "no final committed edge or corner resize",
                )
                rect_after = tuple(map(int, final.groups()[:4]))
                assert rect_after == expected, (point, rect, rect_after, expected)
                assert rect_after[0] + rect_after[2] == rect[0] + rect[2]
                assert rect_after[1] + rect_after[3] == rect[1] + rect[3]
                wait_red(rect_after)
                return rect_after

            def menu(row, action=None):
                anchor = tuple(map(int, ANCHOR.findall(trace())[-1]))
                start = len(trace())
                fast_click(pointer, anchor)
                pending(lambda: MENU + "open=true" in trace()[start:], "Window menu did not open")
                fast_click(pointer, (anchor[0] + 18, 42 + 23 * row))
                if action:
                    pending(lambda: MENU + f"action={action}" in trace()[start:],
                            f"Window menu did not invoke {action}")
                else:
                    # Disabled rows ignore the click and retain the menu.
                    time.sleep(.08)
                    pointer.key("Escape")
                pending(lambda: MENU + "open=false" in trace()[start:], "Window menu did not close")
                return start

            def popup(rect):
                start = len(trace())
                pointer.move(*plus(rect[:2], MAXIMIZE))
                bounds = pending(lambda: POPUP.search(trace()[start:]), "green hover popup did not open")
                x, y, w, h = map(int, bounds.groups())
                assert 0 <= x < x + w <= 1000 and 25 <= y < y + h <= 670, bounds.groups()
                assert x <= rect[0] + MAXIMIZE[0] <= x + w and y > rect[1] + MAXIMIZE[1]
                return x, y

            wait_red(INITIAL)
            edge = resize(INITIAL, (24, 0), corner=False)
            rect = resize(edge, (18, 20), corner=True)
            image("corner-resized")

            mark = len(trace())
            double_click(pointer, (rect[0] + rect[2] - 30, rect[1] + 27))
            pending(lambda: "search=active" in trace()[mark:], "toolbar search did not receive click")
            assert "window state maximized" not in trace()[mark:], "toolbar double-click also maximized"
            pointer.key("Escape")

            mark = len(trace())
            double_click(pointer, plus(rect[:2], (105, 27)))
            assert state(mark, "maximized") == FILL
            wait_red(FILL)
            mark = menu(1, "toggle-maximized")
            assert state(mark, "unmaximized") == rect
            wait_red(rect)

            mark = len(trace())
            pointer.move(*plus(rect[:2], MAXIMIZE))
            pointer.move(*PARK)
            time.sleep(.65)
            assert not POPUP.search(trace()[mark:]), "short hover opened a popup after leaving"

            popup(rect)
            image("green-hover")
            mark = len(trace())
            # An outside click closes this modal popover. It must not close
            # the window beneath the red control at the same coordinates.
            fast_click(pointer, plus(rect[:2], CLOSE))
            time.sleep(.18)
            assert Path(f"/proc/{pid}").exists(), "popup dismissal leaked a click to Close"
            assert not STATE.search(trace()[mark:]), "outside click performed a window action"

            pointer.move(*PARK)
            pos = popup(rect)
            mark = len(trace())
            fast_click(pointer, plus(pos, LEFT))
            assert state(mark, "tiled-left") == LEFT_HALF
            wait_red(LEFT_HALF)
            image("left-half")

            pos = popup(LEFT_HALF)
            mark = len(trace())
            fast_click(pointer, plus(pos, RIGHT))
            assert state(mark, "tiled-right") == RIGHT_HALF
            wait_red(RIGHT_HALF)
            image("right-half")

            mark = menu(0, "minimize")
            assert state(mark, "minimized") == RIGHT_HALF
            pointer.move(*PARK)
            pending(lambda: not red_lamp(probe, RIGHT_HALF), "tiled window remained visible")
            image("dock-thumbnail")
            fast_click(pointer, plus(RIGHT_HALF[:2], CLOSE))
            time.sleep(.18)
            assert Path(f"/proc/{pid}").exists(), "minimized tiled window still caught Close"
            mark = menu(1)
            time.sleep(.10)
            assert not STATE.search(trace()[mark:]), "inactive Window menu affected a minimized app"
            assert "action=toggle-maximized" not in trace()[mark:]

            point = dock_restore_point(log, APP, APPS["files"][1])
            assert point != APPS["files"][1], "expected real Dock thumbnail coordinates"
            mark = len(trace())
            fast_click(pointer, point)
            assert state(mark, "restored") == RIGHT_HALF
            wait_red(RIGHT_HALF)
            assert launch.findall(trace()) == [str(pid)], "Dock restoration relaunched Files"

            pos = popup(RIGHT_HALF)
            mark = len(trace())
            fast_click(pointer, plus(pos, RESTORE))
            assert state(mark, "unmaximized") == rect
            wait_red(rect)
            image("normal-restored")
            fast_click(pointer, plus(rect[:2], CLOSE))
            wait_log(proc, log, f"desktop child exit pid={pid} ")
            print(f"PASS {theme}: anchored edge/corner {INITIAL} -> {edge} -> {rect}; "
                  "toolbar double-click isolated; title Fill and Window restore; "
                  "hover popup, no ghost Close, Left/Right; Window minimize and "
                  "same-PID thumbnail restore preserving tile and resized normal", flush=True)

            proc.terminate()
            assert proc.wait(timeout=5) == 0 and not sock.parent.exists()
        finally:
            if pointer:
                pointer.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)
            if output:
                (output / "server.log").write_text(log.read_text())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--theme", choices=("light", "dark"), action="append")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "only under private 1000×670 Xvfb"
    for theme in args.theme or ("light", "dark"):
        output = args.out / theme if args.out else None
        if output:
            output.mkdir(parents=True, exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-advanced-integration-") as tmp:
            exercise(Path(tmp), theme, output)


if __name__ == "__main__":
    main()
