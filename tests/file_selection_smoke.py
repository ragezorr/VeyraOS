#!/usr/bin/env python3
"""Real nested Files selection and single-object guards, using disposable files only."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile
import time

from file_trash_smoke import startup_wait
from desktop_smoke import wait_log
from file_context_smoke import BOUNDS, TRACE, panel_box, rmb
from file_menu_smoke import ROOT, prepare, ANCHOR, MENU
from file_open_smoke import disposable_associations
from nested_smoke import Pointer
from notes_smoke import chord, keys
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen

COUNT = "files selection count="
GRID = tuple((x, 146) for x in (242, 350, 457, 565, 673))
LIST = tuple((380, 34 + 81 + n * 25 + 12) for n in range(5))
BLANK = (715, 357)
BLOCKED = ("files mutation status=pending", "files open status=", "files clipboard status=copied",
           "files inline edit=rename", "files context menu action=", "desktop file menu action=",
           "preview=", "details=metadata")


def exercise(stage, theme, out):
    env = prepare(stage, theme)
    env["VEYRA_WINDOW_MOTION_TRACE"] = "1"
    env["VEYRA_REDUCE_MOTION"] = "0"
    calls, _ = disposable_associations(stage, env)
    root = stage / "fixture"
    for item in root.glob("*.txt"):
        item.unlink()
    folder = root / "Локальный пример"
    body = b"Protected temporary selection fixture.\n"
    originals = tuple(root / file for file in
                      ("01 Alpha needle.txt", "02 Beta.txt", "03 Gamma needle.txt", "04 Delta.txt"))
    for file in originals:
        file.write_bytes(body)
    (folder / "same location.txt").write_bytes(body)
    log = stage / "native.log"
    with log.open("w") as stream:
        proc = subprocess.Popen([ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
                                cwd=ROOT, stdout=stream, stderr=stream, env=env, text=True)
        pointer = None
        try:
            startup_wait(proc, log, "ready=708x413")
            startup_wait(proc,log,"window motion settled kind=first-map")
            pointer = Pointer()
            pointer.focus_outer()

            def event(cb, marker):
                old = log.read_text().count(marker)
                cb()
                return wait_log(proc, log, marker, old + 1)

            def click(xy, n, *modifiers):
                def run():
                    for mod in modifiers:
                        pointer.hold_key(mod, 1)
                    try:
                        pointer.click(*xy)
                    finally:
                        for mod in reversed(modifiers):
                            pointer.hold_key(mod, 0)
                event(run, COUNT + str(n))

            def open_menu(point, kind):
                trace = event(lambda: rmb(pointer, point), TRACE + "kind=" + kind)
                return panel_box(tuple(map(int, BOUNDS.findall(trace)[-1])))[:2]

            # Seed the clipboard and prove multi-selection can block the file
            # transfer safely even when Paste and Move would otherwise be live.
            click(GRID[1], 1)
            event(lambda: chord(pointer, "c"), "files clipboard status=copied")
            click(GRID[3], 2, "Control_L")
            if out:
                snapshot_if_requested(out, "grid-disjoint", read_screen(draw_mouse=False))

            # Select a reverse row-major range; then shrink it from same anchor.
            click(GRID[1], 3, "Shift_L")
            click(GRID[2], 2, "Shift_L")
            before = {marker: log.read_text().count(marker) for marker in BLOCKED}
            a, b = open_menu(GRID[3], "file")
            if out:
                snapshot_if_requested(out, "grid-member-menu", read_screen(draw_mouse=False))
            for offset in (16, 38, 69, 91):  # Copy/Trash are now valid for an ordinary group.
                pointer.click(a + 45, b + offset)
            pointer.key("Escape")
            pointer.key("F2")
            pointer.key("Return")
            # Quick Look is now explicitly read-only for a group; exercise it below.
            # Copy now captures the exact all-regular group, but Paste and
            # Move remain blocked until a different, clear folder is opened.
            event(lambda: chord(pointer, "c"), "files clipboard status=batch-copied count=2")
            chord(pointer, "v")
            pointer.hold_key("Control_L", 1)
            pointer.hold_key("Shift_L", 1)
            try:
                pointer.key("v")
            finally:
                pointer.hold_key("Shift_L", 0)
                pointer.hold_key("Control_L", 0)

            a, b = open_menu(BLANK, "blank-grid")
            pointer.click(a + 45, b + 122)
            pointer.click(a + 45, b + 144)
            pointer.key("Escape")
            anchors = ANCHOR.findall(wait_log(proc, log, "desktop file menu anchor", 2))
            x, y = map(int, anchors[-1])
            event(lambda: pointer.click(x, y), MENU + "true")
            pointer.click(x + 48, 97)
            event(lambda: pointer.key("Escape"), MENU + "false")
            assert {marker: log.read_text().count(marker) for marker in BLOCKED} == before
            assert not calls.exists(), "a guarded group invoked the opener"
            event(lambda: pointer.key("space"), "files quicklook position=1/2")
            event(lambda: pointer.key("Right"), "files quicklook position=2/2")
            event(lambda: pointer.key("space"), "files preview closed")
            assert [line for line in log.read_text().splitlines() if line.startswith(COUNT)][-1] == COUNT + "2"


            # List reuses the same visible order; view change retains selection.
            event(lambda: chord(pointer, "2"), "view=list")
            if out:
                snapshot_if_requested(out, "list-retained", read_screen(draw_mouse=False))
            click(LIST[2], 1, "Super_L")
            click(LIST[1], 2, "Control_L")
            event(lambda: chord(pointer, "f"), "search=active")
            keys(pointer, "needle")
            # Both of these selected items survive. Widening the query cannot
            # revive a previous selection that was hidden by filtering.
            traces = [line for line in log.read_text().splitlines() if line.startswith(COUNT)]
            assert traces[-1] == COUNT + "2", traces
            keys(pointer, " gamma")
            # "needle gamma" is not found verbatim; all now hidden.
            wait_log(proc, log, COUNT + "0")
            pointer.key("Escape")
            traces = [line for line in log.read_text().splitlines() if line.startswith(COUNT)]
            assert traces[-1] == COUNT + "0", traces

            click(LIST[1], 1)
            click(LIST[2], 2, "Control_L")
            # An ordinary click explicitly chooses one, but cannot use the
            # preceding multi-selection gesture as a double-click to Open.
            click(LIST[2], 1)
            assert log.read_text().count("files open status=") == before["files open status="]
            click(LIST[1], 2, "Control_L")
            click(BLANK, 0)
            click(LIST[1], 1)
            click(LIST[2], 2, "Control_L")
            # RMB outside the group explicitly selects that single item.
            open_menu(LIST[4], "file")
            pointer.key("Escape")
            assert [line for line in log.read_text().splitlines() if line.startswith(COUNT)][-1] == COUNT + "1"
            event(lambda: pointer.key("F2"), "files inline edit=rename")
            event(lambda: pointer.key("Escape"), "files inline edit=canceled")

            click(LIST[0], 1)
            click(LIST[1], 2, "Control_L")
            a, b = open_menu(LIST[0], "folder")
            pointer.click(a+45, b+16)
            assert "nav depth=1" not in log.read_text()
            pointer.key("Escape")
            click(LIST[0], 1)
            a, b = open_menu(LIST[0], "folder")
            event(lambda: pointer.click(a+45, b+16), "nav depth=1")
            assert [line for line in log.read_text().splitlines() if line.startswith(COUNT)][-1] == COUNT + "0"
            assert all(file.read_bytes() == body for file in originals)
            assert sorted(item.name for item in folder.iterdir()) == ["same location.txt"]
            proc.terminate()
            assert proc.wait(timeout=5) == 0
        except Exception as failure:
            raise AssertionError(f"{failure}\n{log.read_text()}") from failure
        finally:
            if pointer:
                pointer.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)
            if out:
                (out/"native.log").write_text(log.read_text())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB") == "1"
    for theme in ("light", "dark"):
        out = args.out / theme if args.out else None
        if out:
            out.mkdir(parents=True, exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-files-selection-") as temp:
            exercise(Path(temp), theme, out)
        print(f"PASS Files selection {theme}: Ctrl/Super/Shift, grid/list, filter, all guarded actions, navigation", flush=True)


if __name__ == "__main__":
    main()
