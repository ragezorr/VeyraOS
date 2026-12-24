#!/usr/bin/env python3
"""Exercise the native demo Notification Center on isolated Xvfb in both themes."""

import os
from pathlib import Path
import re
import subprocess as p
import tempfile
import time

from desktop_smoke import NOTES, wait_log
from nested_smoke import Pointer, await_socket
from settings_smoke import read_screen

ROOT = Path(__file__).resolve().parents[1]
# At the standard 1000×670 viewport the 342px column starts at x=646, y=39.
PRIORITY_ROI = (665, 46, 965, 104)
PRIORITY_INK_ROI = (671, 58, 820, 92)
HISTORY_ROI = (664, 154, 976, 282)
FAR_ROI = (194, 90, 315, 152)
# V41 semantics: click the folded card's text area, not its dismiss affordance.
EXPAND = (780, 179)
COLLAPSE = (940, 161)
CLEAR_ALL = (969, 132)
PARK = (500, 460)


def differing_pixels(a, b, box):
    x0, y0, x1, y1 = box
    return sum(
        a[i:i + 3] != b[i:i + 3]
        for y in range(y0, y1)
        for i in range((y * 1000 + x0) * 3, (y * 1000 + x1) * 3, 3)
    )


def settled_frame():
    # Wait for the right-to-left opening motion and separate regional blur
    # fade. The latter is not a whole-desktop scrim.
    time.sleep(0.27)
    return read_screen(draw_mouse=False)


def wait_visual(predicate, description):
    # Trace records the input transition before software GL presents it.
    frame = settled_frame()
    deadline = time.monotonic() + 5
    while not predicate(frame):
        if time.monotonic() >= deadline:
            raise AssertionError(description)
        frame = read_screen(draw_mouse=False)
    return frame


def scenario(theme: str, stage: Path):
    appearance = stage / "appearance"
    appearance.write_text(theme + "\n")
    log = stage / "compositor.log"
    env = {
        **os.environ,
        "XDG_RUNTIME_DIR": str(stage),
        "XDG_DATA_HOME": str(stage / "data"),
        "XDG_CONFIG_HOME": str(stage / "config"),
        "VEYRA_SESSION_THEME_FILE": str(appearance),
        "VEYRA_SYSTEM_THEME": theme,
        "VEYRA_DOCK_LEGACY_TWO": "1",
        "VEYRA_DESKTOP_TRACE": "1",
        "VEYRA_NOTIFICATION_DEMO": "1",
        "LIBGL_ALWAYS_SOFTWARE": "1",
        "WINIT_UNIX_BACKEND": "x11",
        "WINIT_X11_SCALE_FACTOR": "1",
    }
    for name in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
        env.pop(name, None)
    with log.open("w") as out:
        compositor = p.Popen(
            [ROOT / "target/debug/veyra-compositor", "--desktop"], cwd=ROOT,
            env=env, stdout=p.PIPE, stderr=out, text=True,
        )
        pointer = None
        try:
            socket = await_socket(compositor)
            wait_log(compositor, log, "desktop frame ready 1000x670")
            for name in ("notifications", "wifi"):
                wait_log(compositor, log, f"desktop {name} anchor")
            pointer = Pointer()
            pointer.focus_outer()

            def click_anchor(name, *changes):
                trace = log.read_text()
                anchors = re.findall(fr"desktop {name} anchor (\d+),(\d+)", trace)
                assert anchors, f"missing {name} bounds"
                pointer.click(*map(int, anchors[-1]))
                for key, opened in changes:
                    token = f"desktop {key} menu open={str(opened).lower()}"
                    wait_log(compositor, log, token, trace.count(token) + 1)

            def click_action(point, action):
                marker = f"desktop notifications action {action}"
                previous = log.read_text().count(marker)
                pointer.click(*point)
                wait_log(compositor, log, marker, previous + 1)
                pointer.move(*PARK)

            pointer.move(*PARK)
            closed = settled_frame()
            click_anchor("notifications", ("notifications", True))
            pointer.move(*PARK)
            folded = wait_visual(
                lambda frame: differing_pixels(closed, frame, PRIORITY_ROI) > 1000
                and differing_pixels(closed, frame, HISTORY_ROI) > 1000,
                "priority card or history did not render",
            )
            assert differing_pixels(closed, folded, FAR_ROI) == 0, "panel affected distant desktop"

            start = log.read_text().count("desktop notifications action expand")
            pointer.move(*EXPAND)
            pointer.button(1)
            pointer.move(880, 94)  # another card: release must cancel the armed group hit
            pointer.button(0)
            assert log.read_text().count("desktop notifications action expand") == start
            click_action(EXPAND, "expand")
            wait_visual(lambda frame: differing_pixels(folded, frame, HISTORY_ROI) > 1000,
                        "stack did not expand visibly")
            click_action(COLLAPSE, "collapse")
            refolded = wait_visual(
                lambda frame: differing_pixels(folded, frame, HISTORY_ROI) < 200,
                "collapsed stack did not restore",
            )

            click_action(CLEAR_ALL, "clear-all")
            cleared = wait_visual(
                lambda frame: differing_pixels(refolded, frame, HISTORY_ROI) > 1000,
                "clear left ordinary cards",
            )
            assert differing_pixels(closed, cleared, PRIORITY_ROI) > 1000, "clear removed priority card"
            assert differing_pixels(folded, cleared, PRIORITY_INK_ROI) < 400, (
                "clear should preserve the original priority card and its text"
            )
            assert differing_pixels(closed, cleared, FAR_ROI) == 0

            close_marker = "desktop notifications menu open=false"
            count = log.read_text().count(close_marker)
            pointer.key("Escape")
            wait_log(compositor, log, close_marker, count + 1)
            wait_visual(lambda frame: differing_pixels(closed, frame, PRIORITY_ROI) == 0,
                        "Escape left material behind")

            click_anchor("notifications", ("notifications", True))
            pointer.move(*PARK)
            wait_visual(
                lambda frame: differing_pixels(cleared, frame, HISTORY_ROI) < 200,
                "cleared fixture history unexpectedly reset when reopening",
            )
            click_anchor("notifications", ("notifications", False))
            click_anchor("notifications", ("notifications", True))
            click_anchor("wifi", ("notifications", False), ("wifi", True))
            click_anchor("notifications", ("wifi", False), ("notifications", True))

            before_dismiss = log.read_text()
            pointer.click(*NOTES)
            dismissed = wait_log(compositor, log, close_marker, before_dismiss.count(close_marker) + 1)
            for action in ("launch", "focus"):
                token = f"dock {action} local.veyra.Notes"
                assert dismissed.count(token) == before_dismiss.count(token), "outside dismiss leaked to Dock"
            # A second, deliberate click proves the same spot is a live Dock item.
            marker = "dock launch local.veyra.Notes"
            pointer.click(*NOTES)
            wait_log(compositor, log, marker, dismissed.count(marker) + 1)

            compositor.terminate()
            assert compositor.wait(timeout=5) == 0
            assert not socket.parent.exists()
        finally:
            if pointer is not None:
                pointer.close()
            if compositor.poll() is None:
                compositor.terminate()
                compositor.wait(timeout=5)


def main():
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "run in isolated Xvfb, never on the real desktop"
    assert (ROOT / "target/debug/veyra-compositor").is_file(), "build Veyra before testing"
    for theme in ("light", "dark"):
        with tempfile.TemporaryDirectory(prefix=f"veyra-notifications-{theme}-") as temp:
            scenario(theme, Path(temp))
        print(f"PASS: Notification Center {theme}, grouping, clear, Escape and safe status-menu switching")


if __name__ == "__main__":
    main()
