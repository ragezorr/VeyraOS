#!/usr/bin/env python3
"""Single-file clipboard commands through native nested Files; temporary fixtures only."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_context_smoke import BOUNDS, TRACE, panel_box, rmb
from file_menu_smoke import ROOT, prepare
from nested_smoke import Pointer
from notes_smoke import chord
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen

CLIP = "files clipboard status="
MUT = "files mutation status="
NAME = "точный файл.txt"
CLAMP_POINT = (705, 302)


def exercise(stage, theme, output):
    env = prepare(stage, theme)
    fixture = stage / "fixture"
    for path in fixture.iterdir():
        if path.is_file():
            path.unlink()
        elif path.name == "Локальный пример":
            path.rmdir()
    for name in ("Desktop", "Documents", "Downloads"):
        (fixture / name).mkdir()
    payload = b"clipboard fixture: content must be kept\n"
    source = fixture / NAME
    source.write_bytes(payload)
    env["VEYRA_FILES_TRACE"] = "1"
    env["VEYRA_WINDOW_MOTION_TRACE"] = "1"

    logfile = stage / "native.log"
    with logfile.open("w") as log:
        proc = subprocess.Popen([ROOT/"target/debug/veyra-compositor", "--desktop", "--open-files"],
                                cwd=ROOT, stdout=log, stderr=log, env=env, text=True)
        pointer = None
        try:
            wait_log(proc, logfile, "ready=708x413")
            # Client readiness precedes the compositor first-map reveal.
            wait_log(proc, logfile, "window motion settled kind=first-map")
            pointer = Pointer()
            pointer.focus_outer()

            def event(callback, message):
                count = logfile.read_text().count(message)
                callback()
                return wait_log(proc, logfile, message, count + 1)

            def open_menu(point, kind):
                trace = event(lambda: rmb(pointer, point), TRACE + "kind=" + kind)
                return panel_box(tuple(map(int, BOUNDS.findall(trace)[-1])))[:2]

            def sidebar(index, depth):
                event(lambda: pointer.click(80, 34 + 79 + 25 * index), f"nav depth={depth}")

            # Default Paste is disabled and stays inert on press+release.
            a, b = open_menu(CLAMP_POINT, "blank-grid")
            pointer.click(a + 52, b + 122)
            assert TRACE + "action=paste" not in logfile.read_text()
            pointer.key("Escape")

            # Search owns text shortcuts; actual file context still addresses
            # the exact filtered result while displaying a Cyrillic filename.
            event(lambda: chord(pointer, "f"), "search=active")
            pointer.key("space")
            chord(pointer, "c")
            chord(pointer, "v")
            assert CLIP not in logfile.read_text() and MUT not in logfile.read_text()
            pointer.key("Escape")
            event(lambda: chord(pointer, "2"), "view=list")
            file_row = (300, 34 + 81 + 3 * 25 + 12)
            a, b = open_menu(file_row, "file")
            event(lambda: pointer.click(a + 52, b + 113), CLIP + "copied")
            assert source.read_bytes() == payload
            assert not (fixture/"Documents"/NAME).exists(), "Copy wrote before Paste"

            sidebar(2, 1)
            a, b = open_menu(CLAMP_POINT, "blank-list")
            if output:
                snapshot_if_requested(output, "paste-enabled", read_screen(draw_mouse=False))
            event(lambda: pointer.click(a + 52, b + 122), MUT + "copied")
            assert (fixture/"Documents"/NAME).read_bytes() == payload
            assert source.read_bytes() == payload
            assert CLIP + "selected" in logfile.read_text()
            alias = fixture/"Documents"/NAME
            alias.write_bytes(b"pre-existing destination must survive")
            event(lambda: chord(pointer, "v"), MUT + "already-exists")
            assert alias.read_bytes() == b"pre-existing destination must survive"

            # Same clipboard pastes unchanged into a second folder. Ctrl+C
            # also captures a nominated file, detected independently of RMB.
            sidebar(0, 0)
            pointer.click(*file_row)
            event(lambda: chord(pointer, "c"), CLIP + "copied")
            sidebar(3, 1)
            event(lambda: chord(pointer, "v"), MUT + "copied")
            assert (fixture/"Downloads"/NAME).read_bytes() == payload

            # Original is externally changed after Copy: another folder stays
            # completely untouched (not even a hidden failed temporary file).
            source.write_bytes(b"changed after Copy")
            sidebar(1, 1)
            event(lambda: chord(pointer, "v"), MUT + "changed")
            assert not list((fixture/"Desktop").iterdir())
            assert source.read_bytes() == b"changed after Copy"

            # Rename in-place owns text shortcuts, so Ctrl+V is not a file
            # command there even with an armed Files clipboard.
            sidebar(0, 0)
            pointer.click(*file_row)
            event(lambda: pointer.key("F2"), "files inline edit=rename")
            before = logfile.read_text().count(MUT + "pending")
            chord(pointer, "v")
            time.sleep(.15)
            pointer.key("Escape")
            assert logfile.read_text().count(MUT + "pending") == before
            proc.terminate()
            assert proc.wait(timeout=5) == 0
        except Exception as failure:
            raise AssertionError(f"{failure}\n{logfile.read_text()}") from failure
        finally:
            if pointer:
                pointer.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)
            if output:
                (output/"native.log").write_text(logfile.read_text())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB") == "1"
    for theme in ("light", "dark"):
        output = args.out/theme if args.out else None
        if output:
            output.mkdir(parents=True, exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-file-copy-") as temp:
            exercise(Path(temp), theme, output)
        print(f"PASS Files Copy/Paste {theme}: RMB and Ctrl shortcuts, no overwrite, retained original, stale refusal", flush=True)


if __name__ == "__main__":
    main()
