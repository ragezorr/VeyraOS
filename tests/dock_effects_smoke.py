#!/usr/bin/env python3
"""Verify visible Dock effects on isolated Xvfb; no desktop capture."""

import os
from pathlib import Path
import subprocess as p
import tempfile
import time

from desktop_smoke import NOTES, SETTINGS, wait_log
from nested_smoke import Pointer, await_socket
from settings_smoke import pixel, read_screen


def difference(a, b):
    return sum(abs(x - y) for x, y in zip(a, b))


def wait_pixels(a, b, func):
    for _ in range(9):
        screen = read_screen()
        if func(pixel(screen, *a), pixel(screen, *b)):
            return screen
        time.sleep(.08)
    raise AssertionError(f"expected effect not visible: {pixel(screen, *a)} {pixel(screen, *b)}")


def main():
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "run in Xvfb, not on the real desktop"
    fallback = os.environ.get("VEYRA_DOCK_GLASS") == "off"
    compositor_exe = Path("target/debug/veyra-compositor").resolve()
    with tempfile.TemporaryDirectory(prefix="veyra-dock-effects-") as tmp:
        stage = Path(tmp)
        env = {
            **os.environ, "XDG_RUNTIME_DIR": tmp, "XDG_DATA_HOME": str(stage / "data"),
            "XDG_CONFIG_HOME": str(stage / "config"), "LIBGL_ALWAYS_SOFTWARE": "1",
            "VEYRA_DOCK_LEGACY_TWO": "1", "VEYRA_DESKTOP_TRACE": "1", "VEYRA_SYSTEM_THEME": os.environ.get("VEYRA_SYSTEM_THEME", "light"),
        }
        for key in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
            env.pop(key, None)
        log = stage / "compositor.log"
        pointer = None
        with log.open("w") as out:
            compositor = p.Popen([compositor_exe, "--desktop"], env=env, stdout=p.PIPE, stderr=out, text=True)
            try:
                socket = await_socket(compositor)
                wait_log(compositor, log, "desktop frame ready 1000x670")
                if fallback:
                    assert "dock glass gpu active" not in log.read_text()
                else:
                    wait_log(compositor, log, "dock glass gpu active")
                pointer = Pointer()
                pointer.focus_outer()
                pointer.move(300, 350)
                still = read_screen()
                icon, label = (532, 599), (532, 562)
                initial = (pixel(still, *icon), pixel(still, *label))
                pointer.move(*SETTINGS)
                hover = wait_pixels(icon, label, lambda a, b:
                            difference(a, initial[0]) > 10 and difference(b, initial[1]) > 10)
                # V41 expands the glass horizontally while keeping its bottom and height.
                assert any(
                    difference(pixel(still, x, 657), pixel(hover, x, 657)) > 4
                    for x in range(423, 445)
                ), "V41 tray did not expand beyond its resting left edge"
                assert "dock launch " not in log.read_text(), "hover launched an app"
                pointer.move(300, 350)
                wait_pixels(icon, label, lambda a, b: (a, b) == initial)

                if not fallback:
                    # Drag an ordinary client under the glass. The left end of the
                    # tray doesn't contain icons or dots at this sampled point.
                    glass_point = (490, 651)
                    before = pixel(still, *glass_point)
                    pointer.click(*NOTES)
                    wait_log(compositor, log, "client surface mapped 475x340")

                    def drag_to(start, end, location):
                        pointer.move(*start)
                        pointer.hold_key("Alt_L", 1)
                        pointer.button(1)
                        pointer.move(*end)
                        pointer.button(0)
                        pointer.hold_key("Alt_L", 0)
                        wait_log(compositor, log, f"interactive move finished {location}")
                        pointer.move(300, 350)
                        time.sleep(.12)
                        return read_screen()

                    # Touch only the right of the tray (x500 onward), first
                    # meeting its top and then entering it by one pixel.
                    tangent = drag_to((180, 75), (650, 310), "500,269")
                    crossing = drag_to((650, 310), (650, 311), "500,270")
                    untouched = [(x, y) for x in range(448, 484) for y in range(609, 666)]
                    assert all(pixel(tangent, *xy) == pixel(crossing, *xy) for xy in untouched), (
                        "one-pixel overlap changed the untouched side of the Dock"
                    )
                    retreat = drag_to((650, 311), (650, 310), "500,269")
                    assert all(pixel(tangent, *xy) == pixel(retreat, *xy) for xy in untouched)
                    drag_to((650, 310), (180, 75), "30,34")

                    pointer.move(180, 75)
                    pointer.hold_key("Alt_L", 1)
                    pointer.button(1)
                    pointer.move(180, 580)
                    pointer.button(0)
                    pointer.hold_key("Alt_L", 0)
                    wait_log(compositor, log, "interactive move finished 30,539")
                    if env["VEYRA_SYSTEM_THEME"] == "light":
                        wait_pixels(glass_point, (430, 631), lambda a, _b: difference(a, before) > 20)

                    if env["VEYRA_SYSTEM_THEME"] == "light":
                        # Match the reported artifact: a straight light window
                        # edge crosses the dark area behind Dock. Its corners
                        # are outside the sampling area between the icons.
                        pointer.move(180, 580)
                        pointer.hold_key("Alt_L", 1)
                        pointer.button(1)
                        pointer.move(270, 330)
                        pointer.button(0)
                        pointer.hold_key("Alt_L", 0)
                        wait_log(compositor, log, "interactive move finished 120,289")
                        pointer.move(300, 350)
                        transition = wait_pixels(
                            (498, 625), (498, 632),
                            lambda a, b: sum(a) - sum(b) > 240,
                        )
                        profile = [
                            sum(pixel(transition, 498, y)) / 3
                            for y in range(625, 633)
                        ]
                        assert all(a - b > 4 for a, b in zip(profile, profile[1:])), (
                            f"horizontal steps in the glass blur: {profile}"
                        )
                        # Well below the window edge, the Gaussian samples
                        # flat wallpaper; overlap must not paint a white veil.
                        flat = [(498, y) for y in range(647, 656)]
                        surface = sum(sum(pixel(transition, *xy)) for xy in flat)
                        resting = sum(sum(pixel(still, *xy)) for xy in flat)
                        assert surface <= resting + 15 * len(flat), (
                            f"overlap brightened flat wallpaper: {surface=} {resting=}"
                        )

                compositor.terminate()
                assert compositor.wait(timeout=5) == 0
                assert not socket.parent.exists()
                mode = "tinted fallback" if fallback else "GPU glass samples a window under the Dock"
                print(f"PASS: {mode}; hover magnification, delayed text bubble, clean retreat")
            finally:
                if pointer is not None:
                    pointer.close()
                if compositor.poll() is None:
                    compositor.terminate()
                    compositor.wait(timeout=5)


if __name__ == "__main__":
    main()
