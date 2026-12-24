#!/usr/bin/env python3
"""Exercise the Rust settings client through real nested Wayland input on Xvfb."""

import os
from pathlib import Path
import subprocess as p
import tempfile
import time

from nested_smoke import Pointer, await_socket, live, wait_mapped

ORIGIN = (30, 34)  # first client in a fresh Veyra session


def wait_theme(client, log, theme):
    for _ in range(60):
        live(client, log)
        if f"theme={theme}" in log.read_text().splitlines():
            return
        time.sleep(0.05)
    raise AssertionError(f"theme {theme} never selected: {log.read_text()}")


def read_screen(*, draw_mouse=True):
    return p.check_output(
        [
            "ffmpeg", "-v", "error", "-f", "x11grab", "-video_size", "1000x670",
            "-draw_mouse", "1" if draw_mouse else "0",
            "-i", os.environ["DISPLAY"], "-frames:v", "1", "-f", "rawvideo",
            "-pix_fmt", "rgb24", "-threads:v", "1", "pipe:1",
        ],
        timeout=5,
    )


def pixel(buf, x, y):
    offset = (y * 1000 + x) * 3
    return tuple(buf[offset : offset + 3])


def thumb(x, y):
    return x + ORIGIN[0], y + ORIGIN[1]


def main():
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "run in Xvfb, never on the real desktop"
    exe = Path("target/debug/veyra-compositor").resolve()
    settings = Path("target/debug/veyra-settings").resolve()
    assert exe.is_file() and settings.is_file(), "build both binaries first"
    env = {
        **os.environ,
        "LIBGL_ALWAYS_SOFTWARE": "1",
        "VEYRA_SETTINGS_TRACE": "1",
        "VEYRA_SETTINGS_PAGE": "appearance",
        "VEYRA_SYSTEM_THEME": "light",
    }
    for key in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
        env.pop(key, None)
    with tempfile.TemporaryDirectory(prefix="veyra-appearance-smoke-") as tmp:
        stage = Path(tmp)
        env["XDG_RUNTIME_DIR"] = tmp
        env["XDG_CONFIG_HOME"] = str(stage / "config")
        compositor_log = stage / "compositor.log"
        settings_log = stage / "settings.log"
        with compositor_log.open("w") as clog, settings_log.open("w") as slog:
            compositor = p.Popen([exe], env=env, stdout=p.PIPE, stderr=clog, text=True)
            client = pointer = None
            try:
                socket = await_socket(compositor)
                client_env = {**env, "WAYLAND_DISPLAY": str(socket)}
                client_env.pop("DISPLAY", None)
                client = p.Popen([settings], env=client_env, stdout=slog, stderr=slog)
                wait_mapped(compositor, compositor_log, 1)
                live(client, settings_log)
                pointer = Pointer()
                pointer.focus_outer()
                pointer.click(*thumb(450, 320))  # Focus without selecting a theme.
                pointer.key("2")
                wait_theme(client, settings_log, "dark")
                dark = read_screen()
                pointer.click(*thumb(510, 106))  # Light card at the default V41 size.
                wait_theme(client, settings_log, "light")
                light = read_screen()
                pointer.key("3")
                wait_theme(client, settings_log, "auto")
                auto = read_screen()

                sample = thumb(620, 475)
                assert max(pixel(dark, *sample)) < 85, pixel(dark, *sample)
                assert min(pixel(light, *sample)) > 210, pixel(light, *sample)
                assert pixel(light, *sample) == pixel(auto, *sample)
                assert pixel(dark, 900, 645) == pixel(light, 900, 645), "theme colored the compositor backdrop"
                live(compositor, compositor_log)
                live(client, settings_log)
                compositor.terminate()
                assert compositor.wait(timeout=5) == 0
                assert not socket.parent.exists()
                print("PASS: native Appearance window, Dark/Light/Auto via Wayland keyboard and pointer, rendered theme pixels, unchanged backdrop, clean socket")
            finally:
                if pointer is not None:
                    pointer.close()
                for proc in (client, compositor):
                    if proc is not None:
                        if proc.poll() is None:
                            proc.terminate()
                        proc.wait(timeout=5)


if __name__ == "__main__":
    main()
