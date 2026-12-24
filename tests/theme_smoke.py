#!/usr/bin/env python3
"""Exercise live theme changes across two visible Veyra apps in Xvfb."""

import os
from pathlib import Path
import subprocess as p
import tempfile
import time

from nested_smoke import Pointer, await_socket, live, wait_mapped
from notes_smoke import chord, keys, wait_text_files
from settings_smoke import pixel, read_screen


def check_palette(coords, dark):
    for _ in range(7):
        frame = read_screen()
        samples = [pixel(frame, *coord) for coord in coords]
        if samples[0] == samples[1]:
            if (dark and max(samples[0]) < 85) or (not dark and min(samples[0]) > 210):
                return
        time.sleep(.08)
    raise AssertionError(f"theme dark={dark} never reached both displayed windows: {samples!r}")


def main():
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "run in Xvfb, never on the real desktop"
    apps = Path("target/debug").resolve()
    with tempfile.TemporaryDirectory(prefix="veyra-theme-smoke-") as tmp:
        stage = Path(tmp)
        data = stage / "data"
        theme = stage / "appearance"
        env = {
            **os.environ, "XDG_RUNTIME_DIR": tmp, "XDG_DATA_HOME": str(data),
            "XDG_CONFIG_HOME": str(stage / "config"), "LIBGL_ALWAYS_SOFTWARE": "1",
            "VEYRA_SESSION_THEME_FILE": str(theme), "VEYRA_SYSTEM_THEME": "light",
            "VEYRA_SETTINGS_PAGE": "appearance",
        }
        for key in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
            env.pop(key, None)
        cl = stage / "compositor.log"
        al = stage / "apps.log"
        pointer = None
        clients = []
        with cl.open("w") as clog, al.open("w") as out:
            compositor = p.Popen([apps / "veyra-compositor"], env=env, stdout=p.PIPE, stderr=clog, text=True)
            try:
                socket = await_socket(compositor)
                inner = {**env, "WAYLAND_DISPLAY": str(socket)}
                inner.pop("DISPLAY", None)
                for app in ("veyra-settings", "veyra-notes"):
                    clients.append(p.Popen([apps / app], env=inner, stdout=out, stderr=out))
                    wait_mapped(compositor, cl, len(clients))
                pointer = Pointer()
                pointer.focus_outer()
                # Put Notes partly to the right of Settings, with the cards uncovered.
                pointer.move(230, 90)
                pointer.hold_key("Alt_L", 1)
                pointer.button(1)
                pointer.move(636, 198)
                pointer.button(0)
                pointer.hold_key("Alt_L", 0)
                assert "interactive move finished 478,180" in cl.read_text(), cl.read_text()

                coords = ((730, 565), (910, 455))
                check_palette(coords, dark=False)
                # Keep an unsaved edit in Notes while changing the theme from Settings.
                pointer.click(860, 310)
                chord(pointer, "a")
                keys(pointer, "preserve draft")
                for card_x, dark in ((632, True), (724, False), (632, True), (540, False)):
                    pointer.click(card_x, 140)
                    # Do not focus or otherwise stimulate Notes before seeing the change.
                    check_palette(coords, dark)
                    live(clients[0], al)
                    live(clients[1], al)
                    assert not any(data.rglob("*.txt")), "changing theme saved an unsaved note"
                assert theme.read_text().strip() == "light"

                pointer.click(860, 310)
                chord(pointer, "s")
                wait_text_files(data, "preserve draft")

                for client in clients:
                    client.terminate()
                    client.wait(timeout=5)
                compositor.terminate()
                assert compositor.wait(timeout=5) == 0
                assert not socket.parent.exists()
                print("PASS: live Light/Dark/Auto in existing Notes, same process and unsaved draft intact, clean session")
            finally:
                if pointer is not None:
                    pointer.close()
                for proc in (*clients, compositor):
                    if proc.poll() is None:
                        proc.terminate()
                    proc.wait(timeout=5)


if __name__ == "__main__":
    main()
