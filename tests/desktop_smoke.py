#!/usr/bin/env python3
"""Click real Dock icons, verify rendered running indicators and window reuse."""

import os
from pathlib import Path
import re
import subprocess as p
import tempfile
import time

from nested_smoke import Pointer, await_socket, live
from notes_smoke import chord, keys, wait_text_files
from settings_smoke import pixel, read_screen

SETTINGS = (522, 635)
NOTES = (477, 635)
DOT_Y = 658


def wait_log(compositor, log, text, count=1):
    for _ in range(80):
        live(compositor, log)
        status = log.read_text()
        if status.count(text) >= count:
            return status
        time.sleep(.05)
    raise AssertionError(f"did not see {text!r} {count} times:\n{log.read_text()}")


def dot_contrast(frame, x):
    center = sum(pixel(frame, x, DOT_Y)) / 3
    sides = [sum(pixel(frame, px, DOT_Y)) / 3 for px in (x - 5, x - 4, x + 4, x + 5)]
    return sum(sides) / len(sides) - center


def wait_dot(pointer, center, *, active):
    pointer.move(302, 465)  # sample the original, not magnified, dot position
    x = center[0]
    for _ in range(12):
        contrast = dot_contrast(read_screen(), x)
        if (contrast > 12) == active:
            return
        time.sleep(.06)
    raise AssertionError(f"wrong Dock indicator at {(x, DOT_Y)}, contrast={contrast:.1f}")


def has_bar_ink(frame, xs):
    # A full-coverage glyph reaches the same foreground endpoint everywhere.
    return any(min(c) >= 250
               for c in (pixel(frame, x, y) for x in xs for y in range(5, 20)))


def wait_desktop_theme(path, choice, dark):
    start = time.monotonic()
    value = None
    while time.monotonic() - start < 6:
        if path.is_file() and path.read_text().strip() == choice:
            # Read the wallpaper through an empty part of the V41 bar.
            frame = read_screen(draw_mouse=False)
            value = pixel(frame, 500, 12)
            if ((dark and value[0] < 175) or (not dark and value[0] > 195)) and all(
                has_bar_ink(frame, xs)
                for xs in [range(14, 30), range(46, 410), range(745, 876), range(920, 987)]
            ):
                return
        else:
            time.sleep(.08)
    written = path.read_text() if path.is_file() else "no theme file"
    raise AssertionError(f"desktop theme {choice}: state={written!r}, bar pixel={value!r}")


def exercise_battery(pointer, compositor, log, *, count):
    trace = log.read_text()
    if "desktop battery=Some(" not in trace:
        return count  # No synthetic hardware or host settings changes.
    trace = wait_log(compositor, log, "desktop battery anchor")
    anchor = tuple(map(int, re.findall(r"desktop battery anchor (\d+),(\d+)", trace)[-1]))
    point = (970, 54)  # Within the right-anchored panel at this test viewport.
    before = read_screen(draw_mouse=False)
    pointer.click(*anchor)
    wait_log(compositor, log, "desktop battery menu open=true", count=count + 1)
    for _ in range(10):
        opened = read_screen(draw_mouse=False)
        if sum(abs(a - b) for a, b in zip(pixel(opened, *point), pixel(before, *point))) > 12:
            break
    else:
        raise AssertionError("battery menu opened but did not paint")
    assert pixel(opened, 538, 52) == pixel(before, 538, 52), "battery panel changed distant pixels"
    pointer.key("Escape")
    wait_log(compositor, log, "desktop battery menu open=false", count=count + 1)
    pointer.click(*anchor)
    wait_log(compositor, log, "desktop battery menu open=true", count=count + 2)
    # A dismiss click on the Dock must not launch or focus Notes.
    old = log.read_text()
    pointer.click(*NOTES)
    landed = wait_log(compositor, log, "desktop battery menu open=false", count=count + 2)
    assert landed.count("dock launch local.veyra.Notes") == old.count("dock launch local.veyra.Notes")
    assert landed.count("dock focus local.veyra.Notes") == old.count("dock focus local.veyra.Notes")
    return count + 2


def exercise_wifi(pointer, compositor, log, *, count):
    trace = wait_log(compositor, log, "desktop wifi anchor")
    anchor = tuple(map(int, re.findall(r"desktop wifi anchor (\d+),(\d+)", trace)[-1]))
    point = (970, 54)
    before = read_screen(draw_mouse=False)
    pointer.click(*anchor)
    wait_log(compositor, log, "desktop wifi menu open=true", count=count + 1)
    for _ in range(10):
        opened = read_screen(draw_mouse=False)
        if sum(abs(a - b) for a, b in zip(pixel(opened, *point), pixel(before, *point))) > 12:
            break
    else:
        raise AssertionError("Wi-Fi menu opened but did not paint")
    assert pixel(opened, 538, 52) == pixel(before, 538, 52)
    pointer.click(970, 82)  # Read-only popup: no close or selection inside it.
    assert log.read_text().count("desktop wifi menu open=false") == count
    pointer.key("Escape")
    wait_log(compositor, log, "desktop wifi menu open=false", count=count + 1)
    pointer.click(*anchor)
    wait_log(compositor, log, "desktop wifi menu open=true", count=count + 2)
    trace = log.read_text()
    battery = re.findall(r"desktop battery anchor (\d+),(\d+)", trace)
    if battery:
        opened = trace.count("desktop battery menu open=true")
        closed = trace.count("desktop battery menu open=false")
        pointer.click(*map(int, battery[-1]))
        wait_log(compositor, log, "desktop wifi menu open=false", count=count + 2)
        wait_log(compositor, log, "desktop battery menu open=true", count=opened + 1)
        pointer.key("Escape")
        wait_log(compositor, log, "desktop battery menu open=false", count=closed + 1)
    else:
        pointer.click(350, 461)
        wait_log(compositor, log, "desktop wifi menu open=false", count=count + 2)
    return count + 2


def exercise_control(pointer, compositor, log):
    trace = wait_log(compositor, log, "desktop control anchor")
    trace = wait_log(compositor, log, "desktop wifi anchor")
    anchor = tuple(map(int, re.findall(r"desktop control anchor (\d+),(\d+)", trace)[-1]))
    wifi_anchor = tuple(map(int, re.findall(r"desktop wifi anchor (\d+),(\d+)", trace)[-1]))
    control_open = trace.count("desktop control menu open=true")
    control_closed = trace.count("desktop control menu open=false")
    wifi_open = trace.count("desktop wifi menu open=true")
    wifi_closed = trace.count("desktop wifi menu open=false")

    before = read_screen(draw_mouse=False)
    pointer.click(*anchor)
    wait_log(compositor, log, "desktop control menu open=true", count=control_open + 1)
    # The main tiles paint, while open air between their rounded corners stays exact.
    tile = (716, 62)  # Wi-Fi token center, present in both theme previews.
    for _ in range(10):
        opened = read_screen(draw_mouse=False)
        if sum(abs(a - b) for a, b in zip(pixel(opened, *tile), pixel(before, *tile))) > 12:
            break
    else:
        raise AssertionError("Control Center opened but did not paint")
    for gap in [(838, 166), (500, 180)]:
        assert pixel(opened, *gap) == pixel(before, *gap), f"outside glass changed at {gap}"

    # Click targets are previews, not host actions. Whole tile and slider stay unchanged.
    for point in [tile, (825, 350)]:
        pointer.click(*point)
        assert log.read_text().count("desktop control menu open=false") == control_closed
        after_click = read_screen(draw_mouse=False)
        for x, y in [tile, (824, 350), (920, 350)]:
            assert pixel(after_click, x, y) == pixel(opened, x, y), "preview control altered its state"

    pointer.key("Escape")
    wait_log(compositor, log, "desktop control menu open=false", count=control_closed + 1)
    pointer.click(*anchor)
    wait_log(compositor, log, "desktop control menu open=true", count=control_open + 2)

    pointer.click(*wifi_anchor)
    wait_log(compositor, log, "desktop control menu open=false", count=control_closed + 2)
    wait_log(compositor, log, "desktop wifi menu open=true", count=wifi_open + 1)
    pointer.click(*anchor)
    wait_log(compositor, log, "desktop wifi menu open=false", count=wifi_closed + 1)
    wait_log(compositor, log, "desktop control menu open=true", count=control_open + 3)

    old = log.read_text()
    pointer.click(*NOTES)
    landed = wait_log(compositor, log, "desktop control menu open=false", count=control_closed + 3)
    assert landed.count("dock launch local.veyra.Notes") == old.count("dock launch local.veyra.Notes")
    assert landed.count("dock focus local.veyra.Notes") == old.count("dock focus local.veyra.Notes")


def main():
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "run in Xvfb, never on the real desktop"
    bin_dir = Path("target/debug").resolve()
    with tempfile.TemporaryDirectory(prefix="veyra-desktop-smoke-") as tmp:
        stage = Path(tmp)
        data = stage / "data"
        log = stage / "compositor.log"
        env = {
            **os.environ, "XDG_RUNTIME_DIR": tmp, "XDG_DATA_HOME": str(data),
            "XDG_CONFIG_HOME": str(stage / "config"), "LIBGL_ALWAYS_SOFTWARE": "1",
            "VEYRA_SESSION_THEME_FILE": str(stage / "appearance"), "VEYRA_SYSTEM_THEME": "light",
            "VEYRA_DOCK_LEGACY_TWO": "1", "VEYRA_DESKTOP_TRACE": "1",
            "VEYRA_SETTINGS_PAGE": "appearance",
        }
        for key in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
            env.pop(key, None)
        with log.open("w") as out:
            compositor = p.Popen(
                [bin_dir / "veyra-compositor", "--desktop"],
                env=env, stdout=p.PIPE, stderr=out, text=True,
            )
            pointer = None
            try:
                socket = await_socket(compositor)
                wait_log(compositor, log, "desktop frame ready 1000x670")
                first = read_screen(draw_mouse=False)
                assert pixel(first, 80, 200) != pixel(first, 880, 440), "expected drawn wallpaper"
                assert has_bar_ink(first, range(14, 30)), "missing top bar symbol"
                assert has_bar_ink(first, range(745, 876)), "missing white status symbols"
                assert max(abs(a - b) for a, b in zip(
                    pixel(first, 500, 24), pixel(first, 500, 25)
                )) <= 4, "the transparent bar must not draw a seam"
                pointer = Pointer()
                pointer.focus_outer()
                pointer.move(350, 461)
                before_hover = read_screen(draw_mouse=False)
                for target in [(115, 12), (851, 12)]:
                    pointer.move(*target)
                    hovered = read_screen(draw_mouse=False)
                    # Exclude only the wall clock so a minute rollover is harmless.
                    assert all(before_hover[y * 3000:y * 3000 + 875 * 3] ==
                               hovered[y * 3000:y * 3000 + 875 * 3] for y in range(25)), (
                        "plain menubar hover changed pixels"
                    )
                exercise_battery(pointer, compositor, log, count=0)
                exercise_wifi(pointer, compositor, log, count=0)
                exercise_control(pointer, compositor, log)
                pointer.click(*SETTINGS)
                wait_log(compositor, log, "dock launch local.veyra.Settings pid=")
                wait_log(compositor, log, "client surface mapped 764x590")
                wait_dot(pointer, SETTINGS, active=True)
                pointer.click(*SETTINGS)
                wait_log(compositor, log, "dock focus local.veyra.Settings")
                pointer.key("2")
                wait_desktop_theme(stage / "appearance", "dark", True)
                exercise_battery(pointer, compositor, log, count=log.read_text().count("desktop battery menu open=true"))
                exercise_wifi(pointer, compositor, log, count=log.read_text().count("desktop wifi menu open=true"))
                exercise_control(pointer, compositor, log)
                pointer.key("1")
                wait_desktop_theme(stage / "appearance", "light", False)
                pointer.click(*NOTES)
                wait_log(compositor, log, "dock launch local.veyra.Notes pid=")
                wait_log(compositor, log, "client surface mapped 475x340")
                wait_dot(pointer, NOTES, active=True)
                pointer.click(*SETTINGS)
                wait_log(compositor, log, "dock focus local.veyra.Settings", count=2)
                pointer.click(*NOTES)
                status = wait_log(compositor, log, "dock focus local.veyra.Notes")
                assert status.count("dock launch local.veyra.Notes pid=") == 1
                assert status.count("dock launch local.veyra.Settings pid=") == 1
                # Verify Notes really got keyboard focus after raising, not only the log.
                chord(pointer, "a")
                keys(pointer, "dock focus")
                chord(pointer, "s")
                saved = wait_text_files(data, "dock focus")
                pointer.key("Escape")
                wait_dot(pointer, NOTES, active=False)
                pointer.click(*NOTES)
                final = wait_log(compositor, log, "dock launch local.veyra.Notes pid=", count=2)
                assert len(set(re.findall(r"dock launch local\.veyra\.Notes pid=(\d+)", final))) == 2
                wait_log(compositor, log, "client surface mapped 475x340", count=2)
                wait_dot(pointer, NOTES, active=True)
                assert saved.read_text() == "dock focus"
                compositor.terminate()
                assert compositor.wait(timeout=5) == 0
                assert not socket.parent.exists()
                print("PASS: nested wallpaper and bar, battery, Wi-Fi and Control Center, Dock launches/raises one of each app, indicators track close/reopen, real keyboard focus")
            finally:
                if pointer is not None:
                    pointer.close()
                if compositor.poll() is None:
                    compositor.terminate()
                    compositor.wait(timeout=5)


if __name__ == "__main__":
    main()
