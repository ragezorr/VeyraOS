#!/usr/bin/env python3
"""Actual recursive-search modal and precise result reveal on private Xvfb."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_context_smoke import tree_snapshot, PARK
from file_context_search_smoke import type_ascii
from file_menu_smoke import ROOT, prepare, wait_frame
from nested_smoke import Pointer
from notification_banner_smoke import changes, snapshot_if_requested
from settings_smoke import read_screen

# Native 708x413 Files viewport at (30,34); workflow card 640x395.
FIND = (448, 442-18)
REVEAL = (592, 442-18)
SECOND_ROW = (330, 34+9+54+3*37+48)


def open_search(ptr):
    ptr.hold_key("Control_L", 1)
    ptr.hold_key("Shift_L", 1)
    try:
        ptr.key("f")
    finally:
        ptr.hold_key("Shift_L", 0)
        ptr.hold_key("Control_L", 0)


def exercise(stage, theme, out):
    env = prepare(stage, theme)
    env["VEYRA_WINDOW_MOTION_TRACE"] = "1"
    env["VEYRA_REDUCE_MOTION"] = "0"
    root = stage / "fixture"
    for f in root.glob("*.txt"):
        f.unlink()
    (root / "Локальный пример").rmdir()
    scope = root / "scope"
    (scope / "a").mkdir(parents=True)
    (scope / "b" / "inner").mkdir(parents=True)
    for path in (root / "needle.txt", scope / "a/needle.txt",
                 scope / "b/inner/00.txt", scope / "b/inner/needle.txt",
                 scope / "b/inner/zz.txt"):
        path.write_text("Synthetic metadata fixture\n")
    initial = tree_snapshot(root)
    log = stage / "native.log"
    with log.open("w") as stream:
        proc = subprocess.Popen([ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
                                cwd=ROOT, env=env, stdout=stream, stderr=stream, text=True)
        ptr = None
        try:
            trace = wait_log(proc, log, "desktop frame ready 1000x670")
            socket = Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$", trace, re.M)[1])
            wait_log(proc, log, "ready=708x413")
            wait_log(proc, log, "window motion settled kind=first-map")
            ptr = Pointer()
            ptr.focus_outer()
            ptr.click(242, 146)
            ptr.click(242, 146)
            wait_log(proc, log, "nav depth=1 entries=2 unavailable=false")
            ptr.move(*PARK)
            base = read_screen(draw_mouse=False)
            open_search(ptr)
            wait_log(proc, log, "files recursive search open")
            modal = wait_frame(lambda frame: changes(frame, base, (105,90,680,405)) > 4000,
                               "recursive modal not painted")
            snapshot_if_requested(out, f"recursive-{theme}-open", modal)
            type_ascii(ptr, "NEEDLE")
            ptr.click(*FIND)
            wait_log(proc, log, "files recursive search results=2 partial=false")
            ptr.move(*PARK)
            results = wait_frame(lambda frame: changes(frame, modal, (90,205,680,335)) > 400,
                                 "two recursively matched rows not painted")
            snapshot_if_requested(out, f"recursive-{theme}-results", results)

            # Editing invalidates pending/results immediately: clicking reveal
            # cannot navigate using the now-stale result, even if a previous
            # asynchronous reply was already delivered.
            ptr.click(*SECOND_ROW)
            ptr.key("BackSpace")
            offset = len(log.read_text())
            ptr.click(*REVEAL)
            time.sleep(.3)
            assert "nav depth=" not in log.read_text()[offset:], "stale result navigated"
            assert "files recursive search revealed" not in log.read_text()[offset:]
            ptr.key("Escape")
            open_search(ptr)
            wait_log(proc, log, "files recursive search open", 2)
            type_ascii(ptr, "needle")
            ptr.click(*FIND)
            wait_log(proc, log, "files recursive search results=2 partial=false", 2)
            ptr.click(*SECOND_ROW)
            ptr.move(*PARK)
            selected = wait_frame(lambda frame: changes(frame, results, (90,245,680,288)) > 1000,
                                  "second result not visibly selected")
            snapshot_if_requested(out, f"recursive-{theme}-selected", selected)
            offset = len(log.read_text())
            ptr.click(*REVEAL)
            wait_log(proc, log, "files recursive search revealed")
            tail = log.read_text()[offset:]
            assert "nav depth=3 entries=3 unavailable=false" in tail, tail
            assert "files inline selected=1" in tail, tail
            assert tree_snapshot(root) == initial, "search modified fixture data"
            ptr.move(*PARK)
            snapshot_if_requested(out, f"recursive-{theme}-revealed", read_screen(draw_mouse=False))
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
    parser = argparse.ArgumentParser()
    parser.add_argument("--theme", choices=("light", "dark"), required=True)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "private Xvfb only"
    if args.out:
        args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-recursive-ui-") as tmp:
        exercise(Path(tmp), args.theme, args.out)
    print(f"PASS {args.theme}: real recursive modal, scoped nested results, stale result invalidation, exact parent/source selected, unchanged fixture")
