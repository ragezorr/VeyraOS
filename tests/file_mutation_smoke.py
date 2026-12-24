#!/usr/bin/env python3
"""Finder-like native inline create/rename in private Xvfb; disposable fixture only."""
import argparse
import os
from pathlib import Path
import re
import subprocess as process
import tempfile

from desktop_smoke import wait_log
from file_context_smoke import BOUNDS, BLANK, PARK, TRACE, panel_box, prepare_fixture, rmb
from file_menu_smoke import ROOT, blue_count, wait_frame
from nested_smoke import Pointer
from notes_smoke import chord, keys
from notification_banner_smoke import changes, snapshot_if_requested
from settings_smoke import read_screen

STATUS = "files mutation status="
INLINE = "files inline edit="
DEFAULT = "папка без названия"
ITEM = "02 — Needle.PNG"
OTHER = "other.PNG"
BODY = (180, 89, 731, 401)


def exercise(stage, theme, out):
    root, env = prepare_fixture(stage, theme)
    (root / OTHER).write_bytes(b"must remain unchanged")
    log = stage / "native.log"
    with log.open("w") as stream:
        proc = process.Popen([ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
                           cwd=ROOT, env=env, stdout=stream, stderr=stream, text=True)
        ptr = None
        try:
            wait_log(proc, log, "ready=708x413")
            ptr = Pointer()
            ptr.focus_outer()
            ptr.move(*PARK)
            base = read_screen(draw_mouse=False)
            retained = (root / ITEM).read_bytes()

            def event(callback, token):
                count = log.read_text().count(token)
                callback()
                return wait_log(proc, log, token, count+1)

            def popup(point, kind):
                trace = event(lambda: rmb(ptr, point), TRACE + "kind=" + kind)
                bounds = BOUNDS.findall(trace)[-1]
                return panel_box(tuple(map(int, bounds)))[:2]

            def enter(status):
                event(lambda: ptr.key("Return"), STATUS + status)

            def cancel():
                event(lambda: ptr.key("Escape"), INLINE + "canceled")

            def save_frame(name, frame):
                if out is not None:
                    snapshot_if_requested(out, name, frame)

            def new_folder(kind, expected):
                x, y = popup(BLANK, kind)
                event(lambda: ptr.click(x+42, y+16), INLINE + "created")
                assert (root / expected).is_dir(), "folder must exist before name commit"
                trace = log.read_text()
                assert re.search(r"files inline selection=0,\d+", trace)
                shown = wait_frame(lambda f: changes(f, base, BODY) > 900 and blue_count(f, BODY) > 25,
                                   "inline focused filename did not paint")
                save_frame(f"{kind}-inline-{1 if expected == DEFAULT else 2}", shown)

            new_folder("blank-grid", DEFAULT)
            cancel()
            assert (root / DEFAULT).is_dir(), "Esc must keep the default folder"
            new_folder("blank-grid", DEFAULT + " 2")
            keys(ptr, "newfolder")
            enter("renamed")
            assert (root / "newfolder").is_dir()
            assert (root / DEFAULT).is_dir() and not (root / (DEFAULT + " 2")).exists()

            # Rename the filtered visible slot zero, which is not offset zero
            # in the underlying model. Old .PNG is outside the selection.
            event(lambda: chord(ptr, "f"), "search=active")
            keys(ptr, " needle ")
            x, y = popup((242,146), "file")
            trace = event(lambda: ptr.click(x+45, y+69), INLINE + "rename")
            expected_stem = len(ITEM.removesuffix(".PNG").encode())
            assert f"files inline selection=0,{expected_stem}" in trace
            keys(ptr, "other")
            enter("already-exists")
            assert (root / ITEM).read_bytes() == retained
            assert (root / OTHER).read_bytes() == b"must remain unchanged"
            # Still editing after collision; explicitly selecting everything and
            # changing extension must remain a safe, visible refusal.
            chord(ptr, "a")
            keys(ptr, "other")
            ptr.key("period")
            keys(ptr, "pdf")
            enter("extension-blocked")
            assert not (root / "other.pdf").exists()
            cancel()
            assert (root / ITEM).read_bytes() == retained

            x, y = popup((242,146), "file")
            event(lambda: ptr.click(x+45, y+69), INLINE + "rename")
            keys(ptr, "renamed")
            enter("renamed")
            assert not (root / ITEM).exists()
            assert (root / "renamed.PNG").read_bytes() == retained
            # Query did not clear automatically: the renamed item no longer
            # matches, and the original grid tile location is now blank.
            popup((242, 146), "blank-grid")
            ptr.key("Escape")
            ptr.key("Escape")

            event(lambda: chord(ptr, "2"), "view=list")
            # Super+Shift+N is forwarded by the nested compositor; verify the
            # same immediate-create workflow is reachable in List.
            ptr.hold_key("Super_L", 1)
            ptr.hold_key("Shift_L", 1)
            try:
                event(lambda: ptr.key("n"), INLINE + "created")
            finally:
                ptr.hold_key("Shift_L", 0)
                ptr.hold_key("Super_L", 0)
            assert (root / (DEFAULT + " 2")).is_dir()
            save_frame("list-inline-shortcut", read_screen(draw_mouse=False))
            index = int(re.findall(r"files inline selected=(\d+)", log.read_text())[-1])
            # Real pointer placement in the row's editor, not the toolbar or
            # another row. Escape must still cancel without committing.
            ptr.click(222, 34+81+index*25+12)
            keys(ptr, "x")
            cancel()
            # Return in Files (not while typing Search) starts editing, not
            # navigation. Keep existing folder unchanged on Escape.
            trace = event(lambda: ptr.key("Return"), INLINE + "rename")
            assert "nav depth=1" not in trace
            keys(ptr, "notcommitted")
            cancel()
            assert (root / (DEFAULT + " 2")).is_dir()
            assert not (root / "notcommitted").exists()
            assert (root / OTHER).read_bytes() == b"must remain unchanged"
            assert (root / "Локальный пример/Внутри.txt").read_text() == "Nested fixture.\n"
            proc.terminate()
            assert proc.wait(timeout=5) == 0
        except Exception as err:
            raise AssertionError(f"{err}\n{log.read_text()}") from err
        finally:
            if ptr is not None:
                ptr.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)
            if out is not None:
                (out/"native.log").write_text(log.read_text())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--theme", choices=("light", "dark"), action="append")
    parser.add_argument("--out", type=Path)
    opts = parser.parse_args()
    assert os.getenv("VEYRA_TEST_XVFB") == "1"
    for theme in opts.theme or ("light", "dark"):
        dest = opts.out/theme if opts.out else None
        if dest:
            dest.mkdir(parents=True)
        with tempfile.TemporaryDirectory(prefix=f"veyra-file-mutation-{theme}-") as temp:
            exercise(Path(temp), theme, dest)
        print(f"PASS Files inline {theme}: immediate folder, cancel, collision, captured filter, extension, Finder Return/shortcut", flush=True)


if __name__ == "__main__":
    main()
