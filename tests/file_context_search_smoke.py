#!/usr/bin/env python3
"""Exercise native context search inside a disposable non-root Files folder."""

import os
from pathlib import Path
import re
import subprocess
import tempfile

from desktop_smoke import wait_log
from file_context_smoke import BOUNDS, CLOSE, FOLDER, PARK, ROOT, TRACE
from file_context_smoke import panel_box, prepare_fixture, rmb, tree_snapshot
from file_menu_smoke import wait_frame
from nested_smoke import Pointer
from notification_banner_smoke import changes
from settings_smoke import read_screen


CONTENT = (184, 90, 725, 404)
# Files right padding: inside the browser body, but outside all grid cells.
BLANK = (734, 310)
FIRST_ITEM = (242, 146)
SECOND_ITEM = (350, 146)
SCROLLED_ITEM = (242, 146)


def type_ascii(pointer, text):
    for char in text:
        if char.isupper():
            pointer.hold_key("Shift_L", 1)
            try:
                pointer.key(char.lower())
            finally:
                pointer.hold_key("Shift_L", 0)
        else:
            pointer.key("space" if char == " " else char)


def exercise(stage):
    root, env = prepare_fixture(stage, "light")
    target = root / "Локальный пример"
    inner = target / "Inner"
    inner.mkdir()
    (inner / "nestedonly.txt").write_text("Search must never descend into this folder.\n")
    (root / "rootonly.txt").write_text("Search must never widen to the starting root.\n")
    (target / "01-LocalOnly.txt").write_text("This case-insensitive match is local.\n")
    for index in range(20):
        (target / f"fill-{index:02d}.txt").write_text("Non-matching filler.\n")
    initial_tree = tree_snapshot(root)
    log = stage / "native.log"
    with log.open("w") as stream:
        proc = subprocess.Popen([ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
                                cwd=ROOT, env=env, stdout=stream, stderr=stream, text=True)
        ptr = None
        try:
            trace = wait_log(proc, log, "desktop frame ready 1000x670")
            socket = Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$", trace, re.M)[1])
            wait_log(proc, log, "ready=708x413")
            ptr = Pointer()
            ptr.focus_outer()

            def event(callback, token):
                previous = log.read_text().count(token)
                callback()
                return wait_log(proc, log, token, previous + 1)

            def menu(point, kind):
                previous = len(BOUNDS.findall(log.read_text()))
                event(lambda: rmb(ptr, point), TRACE + f"kind={kind}")
                hit = wait_log(proc, log, TRACE + "bounds ", previous + 1)
                return panel_box(tuple(map(int, BOUNDS.findall(hit)[-1])))

            def parked_frame():
                ptr.move(*PARK)
                return read_screen(draw_mouse=False)

            def replace(old, new):
                for _ in old:
                    ptr.key("BackSpace")
                type_ascii(ptr, new)

            ptr.click(*FOLDER)
            ptr.key("Return")
            wait_log(proc, log, "nav depth=1 entries=23 unavailable=false")
            event(lambda: ptr.key("Page_Down"), "scroll=160")
            event(lambda: ptr.click(*SCROLLED_ITEM), "selected=")
            before_open = parked_frame()
            start = len(log.read_text())
            x, y, _, _ = menu(BLANK, "blank-grid")
            event(lambda: ptr.click(x + 50, y + 69), TRACE + "action=folder-search")
            wait_log(proc, log, "search=active")
            ptr.move(*PARK)
            untouched = wait_frame(
                lambda f: changes(f, before_open, CONTENT) == 0,
                "Opening folder search changed the visible rows, scroll or selection")
            assert changes(untouched, before_open, (551, 43, 727, 82)) > 12, "Search focus was not painted"
            unchanged = log.read_text()[start:]
            assert "nav depth=" not in unchanged and "selected=" not in unchanged, unchanged

            # Use the same rendered 'no matches' contents as the negative
            # control. The search box is outside CONTENT and may display its
            # own different query string without affecting this comparison.
            miss = "zznomatch"
            type_ascii(ptr, miss)
            empty = wait_frame(lambda f: changes(f, untouched, CONTENT) > 1800,
                              "Typing was not routed to the context-focused search")
            for forbidden_scope in ("nestedonly", "rootonly"):
                replace(miss, forbidden_scope)
                wait_frame(lambda f: changes(f, empty, CONTENT) == 0,
                           f"Search escaped current folder scope: {forbidden_scope}")
                miss = forbidden_scope

            local = "  LOCALONLY  "
            replace(miss, local)
            wait_frame(lambda f: changes(f, empty, CONTENT) > 400,
                       "Trimmed mixed-case query missed the current folder file")
            # Filtered item 0 is a real file (not its position in the original
            # listing) and slot 1 is blank; do not execute a default Open.
            menu(FIRST_ITEM, "file")
            event(lambda: ptr.key("Escape"), CLOSE)
            menu(SECOND_ITEM, "blank-grid")
            event(lambda: ptr.key("Escape"), CLOSE)

            ptr.key("Escape")
            wait_frame(lambda f: changes(f, empty, CONTENT) > 1800,
                       "Closing search did not restore the current folder listing")
            suffix = log.read_text()[start:]
            assert "nav depth=" not in suffix, suffix
            assert "quicklook=" not in suffix and "details=" not in suffix, suffix
            assert tree_snapshot(root) == initial_tree, "Search changed the fixture's files"
            proc.terminate()
            assert proc.wait(timeout=5) == 0 and not socket.parent.exists()
        except Exception:
            print(log.read_text())
            raise
        finally:
            if ptr is not None:
                ptr.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)


if __name__ == "__main__":
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "run only on an isolated Xvfb display"
    with tempfile.TemporaryDirectory(prefix="veyra-file-context-search-") as tmp:
        exercise(Path(tmp))
    print("PASS: Context search focuses the current folder, preserves the unfiltered view on focus,"
          " matches locally without recursive or root search, and does not change fixture files")
