#!/usr/bin/env python3
"""Verify Spotlight Cyrillic search and keyboard isolation inside Veyra, on Xvfb only."""
import os
from pathlib import Path
import re
import subprocess as p
import tempfile

from desktop_smoke import NOTES, wait_log
from nested_smoke import Pointer, await_socket, live
from notes_smoke import chord, keys, wait_text_files
from settings_smoke import pixel, read_screen

SENTINEL = "quiet note"
ROOT = Path(__file__).resolve().parents[1]
CHROMA_ROI = (270, 64, 710, 108)
RESULT_ROI = (270, 130, 710, 169)


def different_pixels(a, b, box):
    x0, y0, x1, y1 = box
    return sum(a[i:i+3] != b[i:i+3] for y in range(y0, y1)
               for i in range((y * 1000 + x0) * 3, (y * 1000 + x1) * 3, 3))


def await_frame_change(before, box, *, message):
    for _ in range(12):
        frame = read_screen(draw_mouse=False)
        if different_pixels(before, frame, box) >= 800:
            return frame
    raise AssertionError(message)


def switch_layout(pointer):
    pointer.hold_key("Alt_L", 1)
    try:
        pointer.key("Shift_L")
    finally:
        pointer.hold_key("Alt_L", 0)


def scenario(theme, stage):
    appearance = stage / "appearance"
    appearance.write_text(theme + "\n")
    data = stage / "data"
    log = stage / "compositor.log"
    env = {
        **os.environ,
        "XDG_RUNTIME_DIR": str(stage), "XDG_DATA_HOME": str(data),
        "XDG_CONFIG_HOME": str(stage / "config"), "LIBGL_ALWAYS_SOFTWARE": "1",
        "VEYRA_SESSION_THEME_FILE": str(appearance),
        "VEYRA_SYSTEM_THEME": theme, "VEYRA_DOCK_LEGACY_TWO": "1",
        "VEYRA_DESKTOP_TRACE": "1", "XKB_DEFAULT_LAYOUT": "us,ru",
        "XKB_DEFAULT_OPTIONS": "grp:alt_shift_toggle", "XKB_DEFAULT_VARIANT": "",
        "WINIT_UNIX_BACKEND": "x11", "WINIT_X11_SCALE_FACTOR": "1",
    }
    for name in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
        env.pop(name, None)
    with log.open("w") as out:
        compositor = p.Popen(
            [ROOT / "target/debug/veyra-compositor", "--desktop"],
            cwd=ROOT, env=env, stdout=p.PIPE, stderr=out, text=True,
        )
        pointer = None
        try:
            socket = await_socket(compositor)
            wait_log(compositor, log, "desktop frame ready 1000x670")
            wait_log(compositor, log, "desktop spotlight anchor")
            wait_log(compositor, log, "desktop wifi anchor")

            def current_anchor(name):
                found = re.findall(fr"desktop {name} anchor (\d+),(\d+)", log.read_text())
                assert found, (name, log.read_text())
                return tuple(map(int, found[-1]))

            def click_status(name, *events):
                markers = [f"desktop {which} menu open={str(opened).lower()}"
                           for which, opened in events]
                before = log.read_text()
                pointer.click(*current_anchor(name))
                for marker in markers:
                    wait_log(compositor, log, marker, before.count(marker) + 1)

            def close_with_escape():
                marker = "desktop spotlight menu open=false"
                before = log.read_text().count(marker)
                pointer.key("Escape")
                wait_log(compositor, log, marker, before + 1)

            def query_count(n):
                marker = f"desktop spotlight preview query_chars={n}\n"
                before = log.read_text().count(marker)
                return lambda: wait_log(compositor, log, marker, before + 1)

            pointer = Pointer()
            pointer.focus_outer()
            pointer.click(*NOTES)
            wait_log(compositor, log, "dock launch local.veyra.Notes")
            wait_log(compositor, log, "client surface mapped 475x340")
            pointer.click(225, 167)
            chord(pointer, "a")
            keys(pointer, SENTINEL)
            chord(pointer, "s")
            note = wait_text_files(data, SENTINEL)
            original = note.stat().st_mtime_ns
            closed_frame = read_screen(draw_mouse=False)
            click_status("spotlight", ("spotlight", True))
            empty_frame = await_frame_change(
                closed_frame, CHROMA_ROI, message="empty Spotlight surface did not paint",
            )

            # The outer X server stays US; Smithay's isolated seat has a Russian group.
            switch_layout(pointer)
            wait_three = query_count(3)
            keys(pointer, "afq")  # physical keys → ф, а, й in RU layout
            typed_log = wait_three()
            wait_log(compositor, log, "native=1 apps=0 files=0 total=1")
            assert "фай" not in typed_log, "query contents must not be traced"
            shown = await_frame_change(
                empty_frame, RESULT_ROI, message="typing did not paint real native-app results",
            )
            # The native catalog matches this Cyrillic query to the Files app.
            blues = lambda frame: sum(
                b - r > 55 and g - r > 25
                for r, g, b in (pixel(frame, x, y)
                                for x in range(271, 298) for y in range(136, 164))
            )
            assert blues(shown) - blues(empty_frame) > 35, "expected Files icon after typing фай"
            assert "dock launch local.veyra.Files" not in log.read_text()
            assert "dock launch local.veyra.Settings" not in log.read_text()
            assert note.stat().st_mtime_ns == original

            # Backspace stays local and removes the result area when empty again.
            wait_zero = query_count(0)
            for _ in range(3):
                pointer.key("BackSpace")
            wait_zero()
            cleared = await_frame_change(
                shown, RESULT_ROI, message="deleting query did not fold results",
            )
            assert different_pixels(empty_frame, cleared, RESULT_ROI) < 50, (
                "blank query should restore the empty search"
            )
            switch_layout(pointer)
            chord(pointer, "s")
            assert note.stat().st_mtime_ns == original, "Ctrl+S leaked to Notes while Spotlight was open"
            close_with_escape()
            pointer.key("x")
            chord(pointer, "s")
            wait_text_files(data, SENTINEL + "x")
            assert note.read_text() == SENTINEL + "x", "Spotlight leaked input to Notes"
            # Typing and Escape may not launch clients; ensure the same Notes survived.
            assert log.read_text().count("dock launch local.veyra.Notes") == 1

            click_status("spotlight", ("spotlight", True))
            click_status("spotlight", ("spotlight", False))
            click_status("spotlight", ("spotlight", True))
            closed_by_button = log.read_text().count("desktop spotlight menu open=false")
            pointer.click(714, 85)  # Center of the measured V41 Esc control.
            wait_log(compositor, log, "desktop spotlight menu open=false", closed_by_button + 1)
            click_status("spotlight", ("spotlight", True))
            click_status("wifi", ("spotlight", False), ("wifi", True))
            click_status("spotlight", ("wifi", False), ("spotlight", True))
            marker = "desktop spotlight menu open=false"
            before = log.read_text()
            pointer.click(*NOTES)  # outside dismissal is consumed, not a Dock action
            after = wait_log(compositor, log, marker, before.count(marker) + 1)
            for action in ("launch", "focus"):
                event = f"dock {action} local.veyra.Notes"
                assert after.count(event) == before.count(event), "dismiss click leaked to Dock"

            live(compositor, log)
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
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "run in isolated Xvfb, never on the host desktop"
    assert (ROOT / "target/debug/veyra-compositor").is_file(), "build Veyra before running"
    for theme in ("light", "dark"):
        with tempfile.TemporaryDirectory(prefix=f"veyra-spotlight-{theme}-") as temp:
            scenario(theme, Path(temp))
        print(f"PASS: Spotlight {theme}, Cyrillic search, safe dismissal and Notes isolation")


if __name__ == "__main__":
    main()
