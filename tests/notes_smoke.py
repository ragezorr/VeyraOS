#!/usr/bin/env python3
"""Round-trip a native note inside an isolated nested window."""

import os
from pathlib import Path
import subprocess as p
import tempfile
import time

from nested_smoke import Pointer, await_socket, live, wait_mapped
from settings_smoke import pixel, read_screen

EXPECTED = "veyra note\nsa"


def keys(pointer, text):
    key_names = {" ": "space", "\n": "Return"}
    for ch in text:
        pointer.key(key_names.get(ch, ch))


def chord(pointer, key):
    pointer.hold_key("Control_L", 1)
    try:
        pointer.key(key)
    finally:
        pointer.hold_key("Control_L", 0)


def wait_text_files(path, text):
    for _ in range(60):
        files = [candidate for candidate in path.rglob("*") if candidate.is_file()]
        if len(files) == 1 and files[0].read_text() == text:
            return files[0]
        time.sleep(.05)
    raise AssertionError(f"saved note not found in isolated XDG_DATA_HOME: {files!r}")


def wait_trace(client, logfile, marker):
    for _ in range(60):
        live(client, logfile)
        if marker in logfile.read_text():
            return
        time.sleep(.05)
    raise AssertionError(f"missing trace {marker!r}: {logfile.read_text()!r}")


def main():
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "run in Xvfb, never on the real desktop"
    apps = Path("target/debug").resolve()
    assert all((apps / name).is_file() for name in ("veyra-compositor", "veyra-settings", "veyra-notes"))
    with tempfile.TemporaryDirectory(prefix="veyra-notes-smoke-") as tmp:
        stage = Path(tmp)
        data = stage / "data"
        env = {
            **os.environ, "XDG_RUNTIME_DIR": tmp, "XDG_DATA_HOME": str(data),
            "XDG_CONFIG_HOME": str(stage / "config"), "LIBGL_ALWAYS_SOFTWARE": "1",
            "VEYRA_NOTES_TRACE": "1", "VEYRA_SYSTEM_THEME": "dark",
            "VEYRA_SETTINGS_PAGE": "appearance",
        }
        for key in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
            env.pop(key, None)
        compositor_log, notes_log = stage / "compositor.log", stage / "notes.log"
        clients = []
        pointer = None
        with compositor_log.open("w") as clog, notes_log.open("w") as nlog:
            compositor = p.Popen([apps / "veyra-compositor"], env=env, stdout=p.PIPE, stderr=clog, text=True)
            try:
                socket = await_socket(compositor)
                nested = {**env, "WAYLAND_DISPLAY": str(socket)}
                nested.pop("DISPLAY", None)
                settings = p.Popen([apps / "veyra-settings"], env=nested)
                clients.append(settings)
                wait_mapped(compositor, compositor_log, 1)
                notes = p.Popen([apps / "veyra-notes"], env=nested, stdout=nlog, stderr=nlog)
                clients.append(notes)
                wait_mapped(compositor, compositor_log, 2)
                frame = read_screen()
                notes_surface = pixel(frame, 512, 390)
                settings_surface = pixel(frame, 730, 534)
                assert notes_surface == settings_surface and max(notes_surface) < 85, (
                    notes_surface, settings_surface
                )
                pointer = Pointer()
                pointer.focus_outer()
                pointer.click(282, 202)  # Editor center (210,130) + second window origin.
                chord(pointer, "a")
                keys(pointer, EXPECTED + "x")
                pointer.key("BackSpace")
                assert not any(x.is_file() for x in data.rglob("*")), "typing wrote a file before Ctrl+S"
                chord(pointer, "s")
                saved = wait_text_files(data, EXPECTED)
                live(settings, compositor_log)
                live(compositor, compositor_log)
                # Close only the Notes client via its own window control, then open it again.
                pointer.click(91, 98)  # V41 close center (19,26) + second window origin (72,72).
                assert notes.wait(timeout=5) == 0
                live(settings, compositor_log)
                reopened_log = stage / "reopened.log"
                with reopened_log.open("w") as out:
                    reopened = p.Popen([apps / "veyra-notes"], env=nested, stdout=out, stderr=out)
                    clients.append(reopened)
                    wait_mapped(compositor, compositor_log, 3)
                    wait_trace(reopened, reopened_log, f"loaded={len(EXPECTED.encode())}")
                    assert saved.read_text() == EXPECTED, "reopening changed the note"
                compositor.terminate()
                assert compositor.wait(timeout=5) == 0
                assert not socket.parent.exists()
                print("PASS: settings and notes share a dark palette; real keyboard editing, explicit save, reopen from disk, isolated data and clean socket")
            finally:
                if pointer is not None:
                    pointer.close()
                for proc in (*clients, compositor):
                    if proc.poll() is None:
                        proc.terminate()
                    proc.wait(timeout=5)


if __name__ == "__main__":
    main()
