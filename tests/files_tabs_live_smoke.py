#!/usr/bin/env python3
"""Native isolated Files tab navigation, stale-selection safety and persistence."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_menu_smoke import ROOT, prepare
from file_trash_smoke import startup_wait
from nested_smoke import Pointer
from notes_smoke import chord
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen

def exercise(stage, theme, out):
    env = prepare(stage, theme)
    env["VEYRA_WINDOW_MOTION_TRACE"] = "1"
    root = stage / "fixture"
    for item in root.iterdir():
        if item.is_dir():
            item.rmdir()
        else:
            item.unlink()
    a, b = root / "A", root / "B"
    a.mkdir()
    b.mkdir()
    (a / "a-unchanged.txt").write_text("original kept")
    (a / "z-replace.txt").write_text("original replaced")
    (b / "b.txt").write_text("second folder")
    log = stage / "native.log"

    def start(log):
        stream = log.open("w")
        proc = subprocess.Popen(
            [ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
            cwd=ROOT, env=env, stdout=stream, stderr=stream,
        )
        startup_wait(proc, log, "client surface mapped 708x413")
        startup_wait(proc, log, "window motion settled kind=first-map")
        pointer = Pointer()
        pointer.focus_outer()
        return stream, proc, pointer

    def snap(name):
        if out:
            time.sleep(.2)
            snapshot_if_requested(out, name, read_screen(draw_mouse=False))

    stream = proc = ptr = None
    try:
        stream, proc, ptr = start(log)

        def event(callback, marker):
            old = log.read_text()
            callback()
            current = wait_log(proc, log, marker, old.count(marker) + 1)
            return current[len(old):]

        def twice(x, y):
            ptr.click(x, y)
            ptr.click(x, y)

        event(lambda: chord(ptr, "2"), "view=list")
        event(lambda: twice(355, 127), "nav depth=1 entries=2 unavailable=false")
        event(lambda: chord(ptr, "2"), "view=list")
        event(lambda: chord(ptr, "a"), "files selection count=2")
        event(lambda: chord(ptr, "t"), "files tab active=2 total=2")
        # New tab duplicates location but has no copied back history.
        prior = log.read_text().count("nav depth=")
        ptr.hold_key("Alt_L", 1)
        try:
            ptr.key("Left")
        finally:
            ptr.hold_key("Alt_L", 0)
        time.sleep(.15)
        assert log.read_text().count("nav depth=") == prior
        event(lambda: ptr.click(80, 112), "nav depth=0 entries=2 unavailable=false")
        event(lambda: twice(355, 180), "nav depth=1 entries=1 unavailable=false")
        event(lambda: chord(ptr, "1"), "view=grid")
        snap("second-tab-grid")
        # First tab inactive; change an existing selected path, not only name.
        (a / "z-replace.txt").rename(a / "old.txt")
        (a / "z-replace.txt").write_text("replacement must not be selected")
        delta = event(lambda: ptr.click(300, 101), "files tab active=1 total=2")
        assert "nav depth=1 entries=3 unavailable=false" in delta
        assert "files selection count=1" in delta, delta
        snap("first-tab-restored-list")
        # Copy the restored selection. It must be exactly the unchanged source.
        event(lambda: chord(ptr, "c"), "files clipboard status=copied")
        delta = event(lambda: chord(ptr, "Tab"), "files tab active=2 total=2")
        assert "nav depth=1 entries=1 unavailable=false" in delta
        event(lambda: chord(ptr, "v"), "files mutation status=copied")
        assert (b / "a-unchanged.txt").read_text() == "original kept"
        assert not (b / "z-replace.txt").exists()
        assert not (b / "old.txt").exists()
        assert (a / "z-replace.txt").read_text() == "replacement must not be selected"

        # Closing active tab returns to A; Back belongs to A's own history.
        event(lambda: chord(ptr, "w"), "files tab active=1 total=1")
        def back():
            ptr.hold_key("Alt_L", 1)
            try:
                ptr.key("Left")
            finally:
                ptr.hold_key("Alt_L", 0)
        event(back, "nav depth=0 entries=2 unavailable=false")
        snap("single-tab-home-list")
        pref = stage / "config/veyra-files/views.v1"
        assert pref.is_file()
        assert pref.stat().st_mode & 0o777 == 0o600
        assert " l 64\n" in pref.read_text() and " g 64\n" in pref.read_text()
        ptr.close(); ptr = None
        proc.terminate(); assert proc.wait(timeout=5) == 0; proc = None
        stream.close(); stream = None
        # Restart actual client with the same private configuration. Home
        # must begin in its saved List view without any mode keystroke.
        log = stage / "restart.log"
        stream, proc, ptr = start(log)
        snap("restarted-home-list")
        event(lambda: twice(355, 152), "nav depth=1 entries=2 unavailable=false")
        snap("restarted-second-folder-grid")
        assert (b / "b.txt").read_text() == "second folder"
        print(f"PASS Files tabs {theme}: own histories, safe selection, mouse and keyboard switching, close, persisted views on actual restart", flush=True)
    except Exception as exc:
        raise AssertionError(f"{exc}\n{log.read_text()}") from exc
    finally:
        if ptr: ptr.close()
        if proc and proc.poll() is None:
            proc.terminate()
            assert proc.wait(timeout=5) == 0
        if stream: stream.close()
        if out:
            for name in ["native.log", "restart.log"]:
                src = stage / name
                if src.exists():
                    (out / name).write_text(src.read_text())

if __name__ == "__main__":
    assert os.environ.get("VEYRA_TEST_XVFB") == "1"
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    for theme in ("light", "dark"):
        out = args.out / theme if args.out else None
        if out: out.mkdir(parents=True, exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-tabs-ui-") as tmp:
            exercise(Path(tmp), theme, out)
