#!/usr/bin/env python3
"""Move one exact local file via Files, through a private nested Xvfb window."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_context_smoke import BOUNDS, TRACE, panel_box, rmb
from file_copy_smoke import CLIP, MUT, CLAMP_POINT
from file_menu_smoke import ROOT, prepare
from nested_smoke import Pointer
from notes_smoke import chord
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen
from file_trash_smoke import startup_wait

NAME = "01 — переместить.txt"
SECOND = "02 — ещё.txt"
FIRST_ROW = (305, 34 + 81 + 3 * 25 + 12)


def exercise(stage, theme, output):
    env = prepare(stage, theme)
    root = stage / "fixture"
    for entry in root.iterdir():
        if entry.is_file():
            entry.unlink()
        else:
            entry.rmdir()
    for name in ("Desktop", "Documents", "Downloads"):
        (root/name).mkdir()
    original = root/NAME
    original.write_bytes(b"move bytes; must survive")
    original_inode = original.stat().st_ino
    second = root/SECOND
    second.write_bytes(b"second move fixture")
    second_inode = second.stat().st_ino
    duplicate = root/"Documents"/NAME
    duplicate.write_bytes(b"keep the existing destination")
    env["VEYRA_FILES_TRACE"] = "1"

    logfile = stage/"native.log"
    with logfile.open("w") as log:
        proc = subprocess.Popen([ROOT/"target/debug/veyra-compositor", "--desktop", "--open-files"],
                                cwd=ROOT, stdout=log, stderr=log, env=env, text=True)
        pointer = None
        try:
            startup_wait(proc, logfile, "ready=708x413")
            pointer = Pointer()
            pointer.focus_outer()

            def event(action, token):
                before = logfile.read_text().count(token)
                action()
                return wait_log(proc, logfile, token, before + 1)

            def sidebar(index, depth):
                event(lambda: pointer.click(80, 34 + 79 + 25 * index), f"nav depth={depth}")

            def open_blank():
                trace = event(lambda: rmb(pointer, CLAMP_POINT), TRACE + "kind=blank-list")
                x, y, right, bottom = panel_box(tuple(map(int, BOUNDS.findall(trace)[-1])))
                assert (right-x, bottom-y) == (184, 160)
                return x, y

            def move_by_key():
                pointer.hold_key("Control_L", 1)
                pointer.hold_key("Shift_L", 1)
                try:
                    pointer.key("v")
                finally:
                    pointer.hold_key("Shift_L", 0)
                    pointer.hold_key("Control_L", 0)

            event(lambda: chord(pointer, "2"), "view=list")
            a, b = open_blank()
            # Before Copy, the Move row is not actionable.
            pointer.click(a+45, b+144)
            assert TRACE + "action=move" not in logfile.read_text()
            pointer.key("Escape")

            pointer.click(*FIRST_ROW)
            event(lambda: chord(pointer, "c"), CLIP + "copied")
            event(move_by_key, MUT + "unchanged")
            assert original.stat().st_ino == original_inode
            assert CLIP + "cleared" not in logfile.read_text()

            sidebar(2, 1)
            a, b = open_blank()
            if output:
                pointer.move(a+45, b+144)
                wait_log(proc, logfile, TRACE + "hover=5")
                time.sleep(.18)
                snapshot_if_requested(output, "move-enabled", read_screen(draw_mouse=False))
            event(lambda: pointer.click(a+45, b+144), MUT + "already-exists")
            assert original.stat().st_ino == original_inode
            assert duplicate.read_bytes() == b"keep the existing destination"
            assert CLIP + "cleared" not in logfile.read_text()

            # Ordinary Paste still creates a copy, not a move.
            sidebar(1, 1)
            event(lambda: chord(pointer, "v"), MUT + "copied")
            assert original.is_file()
            assert (root/"Desktop"/NAME).stat().st_ino != original_inode

            sidebar(3, 1)
            a, b = open_blank()
            event(lambda: pointer.click(a+45, b+144), MUT + "moved")
            moved = root/"Downloads"/NAME
            assert moved.read_bytes() == b"move bytes; must survive"
            assert moved.stat().st_ino == original_inode, "must rename, not copy/delete"
            assert not original.exists()
            assert CLIP + "cleared" in logfile.read_text()
            assert CLIP + "selected" in logfile.read_text()
            before = logfile.read_text().count(MUT + "pending")
            move_by_key()
            time.sleep(.12)
            assert logfile.read_text().count(MUT + "pending") == before

            # Navigation back reloads the source. The second file now occupies
            # the prior first slot; Ctrl+Shift+V moves it to an exact new path.
            sidebar(0, 0)
            pointer.click(*FIRST_ROW)
            event(lambda: chord(pointer, "c"), CLIP + "copied")
            sidebar(2, 1)
            event(move_by_key, MUT + "moved")
            assert not second.exists()
            assert (root/"Documents"/SECOND).stat().st_ino == second_inode

            # A stale snapshot after external replacement must never move the
            # unrelated new file now using that name.
            replacement = root/"03 — changed.txt"
            replacement.write_bytes(b"before")
            sidebar(0, 0)
            pointer.click(*FIRST_ROW)
            event(lambda: chord(pointer, "c"), CLIP + "copied")
            replacement.unlink()
            replacement.write_bytes(b"after replacement")
            sidebar(1, 1)
            event(move_by_key, MUT + "changed")
            assert replacement.read_bytes() == b"after replacement"
            assert sorted(x.name for x in (root/"Desktop").iterdir()) == [NAME]

            # Three source inodes, conflict on the second. Retrying at a new
            # destination consumes the unresolved suffix, not the published first file.
            names = ("20 group A.txt", "21 group B.txt", "22 group C.txt")
            for name in names:
                (root/name).write_text(name)
            source_ids = [(root/name).stat().st_ino for name in names]
            blocked = root/"Documents"/names[1]
            blocked.write_bytes(b"never replace")
            sidebar(0, 0)
            pointer.click(FIRST_ROW[0], FIRST_ROW[1]+25)
            pointer.hold_key("Shift_L", 1)
            try:
                event(lambda: pointer.click(FIRST_ROW[0], FIRST_ROW[1]+75), "files selection count=3")
            finally:
                pointer.hold_key("Shift_L", 0)
            event(lambda: chord(pointer, "c"), CLIP+"batch-copied count=3")
            sidebar(2, 1)
            a, b = open_blank()
            event(lambda: pointer.click(a+45,b+144), "files batch move confirmed=1 total=3 outcome=AlreadyExists")
            assert (root/"Documents"/names[0]).stat().st_ino == source_ids[0]
            assert blocked.read_bytes() == b"never replace" and not (root/names[0]).exists()
            assert [(root/n).stat().st_ino for n in names[1:]] == source_ids[1:]
            sidebar(3, 1)
            event(move_by_key, "files batch move confirmed=2 total=2 outcome=Moved")
            assert [(root/"Downloads"/n).stat().st_ino for n in names[1:]] == source_ids[1:]
            assert (root/"Documents"/names[0]).stat().st_ino == source_ids[0]
            assert all(not (root/n).exists() for n in names)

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
        with tempfile.TemporaryDirectory(prefix="veyra-file-move-") as temp:
            exercise(Path(temp), theme, output)
        print(f"PASS Files Move {theme}: RMB + Ctrl+Shift+V, exact inode, no overwrite, stale refusal, group partial conflict and retry", flush=True)


if __name__ == "__main__":
    main()
