#!/usr/bin/env python3
"""Native edge/corner resizing and client limits, through real X11 pointer events."""
import argparse
import os
from pathlib import Path
import re
from subprocess import Popen
from tempfile import TemporaryDirectory

from desktop_smoke import wait_log
from file_menu_smoke import ROOT, prepare
from nested_smoke import Pointer
from notification_motion_smoke import FrameProbe
from window_state_smoke import APPS, ORIGIN, PARK, plus, red_lamp, wait_for

LIMITS = {"files": (380, 230), "notes": (280, 180), "settings": (380, 300)}
RESIZE = re.compile(
    r"window resize committed app=(\S+) at=(-?\d+),(-?\d+) size=(\d+)x(\d+) active=(true|false)"
)


def drag(pointer, start, through, end):
    pointer.move(*start)
    pointer.button(1)
    try:
        pointer.move(*through)
        pointer.move(*end)
    finally:
        pointer.button(0)


def exercise(stage, app, theme):
    app_label, dock_icon, size = APPS[app]
    app_id = f"local.veyra.{app_label}"
    env = prepare(stage, theme)
    env["WAYLAND_DEBUG"] = "client"
    log = stage / "server.log"
    with log.open("w") as output:
        process = Popen(
            [ROOT / "target/debug/veyra-compositor", "--desktop"], cwd=ROOT,
            env=env, stdout=output, stderr=output, text=True,
        )
        pointer = None
        try:
            wait_log(process, log, "desktop frame ready 1000x670")
            pointer = Pointer()
            pointer.focus_outer()
            pointer.click(*dock_icon)
            initial = (*ORIGIN, *size)
            startup = wait_log(process, log, f"client surface mapped {size[0]}x{size[1]}")
            start_pid = re.search(rf"dock launch {re.escape(app_id)} pid=(\d+)", startup)[1]
            probe = FrameProbe(pointer)

            def perform(start, through, end, expected):
                offset = len(log.read_text())
                drag(pointer, start, through, end)

                def completed():
                    return next(
                        (m for m in RESIZE.finditer(log.read_text()[offset:])
                         if m[1] == app_id and m[6] == "false"), None,
                    )

                finish = wait_for(process, log, completed, "resize did not commit the released configure")
                rect = tuple(map(int, finish.groups()[1:5]))
                assert rect == expected, (rect, expected)
                trace = log.read_text()[offset:]
                assert any(m[1] == app_id and m[6] == "true" for m in RESIZE.finditer(trace)), trace
                assert re.search(rf"xdg_toplevel[#@]\d+\.configure\({expected[2]}, {expected[3]},", trace), trace
                assert re.search(r"xdg_surface[#@]\d+\.ack_configure\(", trace), trace
                assert not re.search(r"window state (?:maximized|minimized|tiled-)", trace), trace
                assert log.read_text().count(f"dock launch {app_id} pid=") == 1
                assert Path(f"/proc/{start_pid}").exists()
                pointer.move(*PARK)
                wait_for(process, log, lambda: red_lamp(probe, rect), "resized controls not at committed coordinates")
                return rect

            x, y, w, h = initial
            bottom_right = (x + w - 2, y + h - 2)
            growth = (36, 20)
            grown = perform(bottom_right, plus(bottom_right, (17, 8)), plus(bottom_right, growth),
                            (x, y, w + growth[0], h + growth[1]))
            # Shrink past both advertised limits; opposite edges must not move.
            x, y, w, h = grown
            min_w, min_h = LIMITS[app]
            top_left = (x + 2, y + 2)
            bounded = perform(top_left, (x + 32, y + 41), (x + w - 10, y + h - 10),
                              (x + w - min_w, y + h - min_h, min_w, min_h))
            # A side-only drag changes width, not its opposite side or height.
            x, y, w, h = bounded
            right = (x + w - 2, y + h // 2)
            widened = perform(right, plus(right, (15, 0)), plus(right, (27, 0)),
                              (x, y, w + 27, h))
            print(f"PASS {theme}/{app}: {initial} -> {grown} -> limits {bounded} -> edge {widened}; "
                  "accepted XDG resizes, opposite edges fixed, same process", flush=True)
        finally:
            if pointer:
                pointer.close()
            process.terminate()
            process.wait(timeout=5)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", choices=APPS, action="append")
    parser.add_argument("--theme", choices=("light", "dark"), action="append")
    args = parser.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "only under private 1000×670 Xvfb"
    for theme in args.theme or ("light", "dark"):
        for name in args.app or APPS:
            with TemporaryDirectory(prefix="veyra-edge-resize-") as td:
                exercise(Path(td), name, theme)
