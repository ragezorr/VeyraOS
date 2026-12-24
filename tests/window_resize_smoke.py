#!/usr/bin/env python3
"""Nested outer resize must not replace a managed window's saved normal rect."""
import ctypes
import os
from pathlib import Path
from subprocess import PIPE, Popen
from tempfile import TemporaryDirectory

from desktop_smoke import wait_log
from file_menu_smoke import ROOT, prepare
from nested_smoke import Pointer, await_socket
from notification_motion_smoke import FrameProbe, fast_click
from window_state_smoke import APPS, MAXIMIZE, MINIMIZE, MOVED, STATE, THUMB, drag, plus, red_lamp, wait_for


def exercise(stage):
    env = prepare(stage, "dark")
    env.update(VEYRA_WINDOW_MOTION_TRACE="1", VEYRA_REDUCE_MOTION="1")
    log = stage / "server.log"
    with log.open("w") as output:
        process = Popen(
            [ROOT / "target/debug/veyra-compositor", "--desktop"],
            env=env,
            stdout=PIPE,
            stderr=output,
            text=True,
        )
        pointer = None
        try:
            await_socket(process)
            wait_log(process, log, "desktop frame ready 1000x670")
            pointer = Pointer()
            pointer.focus_outer()
            probe = FrameProbe(pointer)
            outer = ctypes.c_ulong()
            revert = ctypes.c_int()
            pointer.lib.XGetInputFocus.argtypes = (
                ctypes.c_void_p,
                ctypes.POINTER(ctypes.c_ulong),
                ctypes.POINTER(ctypes.c_int),
            )
            pointer.lib.XResizeWindow.argtypes = (
                ctypes.c_void_p, ctypes.c_ulong, ctypes.c_uint, ctypes.c_uint,
            )
            pointer.lib.XGetInputFocus(pointer.d, ctypes.byref(outer), ctypes.byref(revert))
            assert outer.value > 1
            pointer.click(*APPS["files"][1])
            wait_log(process, log, "client surface mapped 708x413")
            drag(pointer)
            wait_log(process, log, "interactive move finished 67,57")

            def operation(label, perform):
                offset = len(log.read_text())
                perform()
                match = wait_for(
                    process, log,
                    lambda: next(
                        (m for m in STATE.finditer(log.read_text()[offset:])
                         if m[1] == label and m[2] == "local.veyra.Files"), None,
                    ),
                    f"missing {label} event",
                )
                return tuple(map(int, match.groups()[2:]))

            first = operation("maximized", lambda: fast_click(pointer, plus(MOVED, MAXIMIZE)))
            assert first == (0, 25, 1000, 578), first
            wait_for(process, log, lambda: red_lamp(probe, first), "initial maximized frame")

            def resize():
                pointer.lib.XResizeWindow(pointer.d, outer, 800, 540)
                pointer.lib.XFlush(pointer.d)

            second = operation("maximized", resize)
            assert second == (0, 25, 800, 458), second
            minimized = operation("minimized", lambda: fast_click(pointer, plus(second[:2], MINIMIZE)))
            assert minimized == second, minimized
            thumb = wait_for(
                process, log, lambda: next(iter(THUMB.finditer(log.read_text())), None),
                "no thumbnail after resizing nested host",
            )
            x, y, w, h = map(int, thumb.groups()[1:])
            restored = operation("restored", lambda: fast_click(pointer, (x + w // 2, y + h // 2)))
            assert restored == second, restored
            last = operation("unmaximized", lambda: fast_click(pointer, plus(restored[:2], MAXIMIZE)))
            assert last == (*MOVED, 708, 413), last
            wait_for(process, log, lambda: red_lamp(probe, last), "original rect did not paint after restore")
            print(f"PASS host resize while maximized, retained thumbnail, normal rect: {first} -> {second} -> {last}")
        finally:
            if pointer:
                pointer.close()
            process.terminate()
            process.wait(timeout=5)


if __name__ == "__main__":
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "only on isolated 1000×670 Xvfb"
    with TemporaryDirectory(prefix="veyra-window-resize-") as directory:
        exercise(Path(directory))
