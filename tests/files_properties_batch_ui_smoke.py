#!/usr/bin/env python3
"""Actual nested Files properties + two-phase batch rename in disposable HOME."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_menu_smoke import ROOT, prepare
from file_trash_smoke import startup_wait
from nested_smoke import Pointer
from notes_smoke import chord, keys
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen

FIRST, SECOND = (380, 127), (380, 152)
# 708x413 client at 30,34; 640x395 workflow card.
PREVIEW, APPLY = (479, 413), (623, 413)


def exercise(stage, theme, out):
    env = prepare(stage, theme)
    env.update(VEYRA_WINDOW_MOTION_TRACE="1", XKB_DEFAULT_LAYOUT="us")
    fixture = stage / "home" / "fixture"
    (stage / "fixture").rename(fixture)
    for item in fixture.iterdir():
        if item.is_dir():
            item.rmdir()
        else:
            item.unlink()
    env["VEYRA_FILES_START_DIR"] = str(fixture)
    for name, payload in {
        "alpha-one.txt": b"a" * 1741,
        "alpha-two.txt": b"second\x00binary fixture",
        "gamma-one.txt": b"must never overwrite",
    }.items():
        (fixture / name).write_bytes(payload)
    (fixture / "alpha-one.txt").chmod(0o640)

    def state():
        return {f.name: (f.read_bytes(), f.stat().st_ino, f.stat().st_mode & 0o777)
                for f in fixture.iterdir() if f.is_file()}

    before = state()
    log = stage / "native.log"
    ptr = None
    with log.open("w") as stream:
        proc = subprocess.Popen(
            [ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
            cwd=ROOT, stdout=stream, stderr=stream, env=env,
        )

        def event(callback, marker):
            n = log.read_text().count(marker)
            callback()
            return wait_log(proc, log, marker, n + 1)

        def snapshot(name):
            time.sleep(.25)
            if out:
                snapshot_if_requested(out, name, read_screen(draw_mouse=False))

        def add_second():
            def click():
                ptr.hold_key("Control_L", 1)
                try:
                    ptr.click(*SECOND)
                finally:
                    ptr.hold_key("Control_L", 0)
            event(click, "files selection count=2")

        def pattern(find, replacement):
            keys(ptr, find)
            ptr.key("Tab")
            keys(ptr, replacement)

        try:
            startup_wait(proc, log, "client surface mapped 708x413")
            startup_wait(proc, log, "window motion settled kind=first-map")
            ptr = Pointer()
            ptr.focus_outer()
            event(lambda: chord(ptr, "2"), "view=list")
            event(lambda: ptr.click(*FIRST), "files selection count=1")
            observed = event(lambda: chord(ptr, "i"), "files info ready rows=")
            assert "details=metadata" in observed
            witness = observed.split("files info ready rows=")[-1].splitlines()[0]
            if "bytes=" in witness:
                assert "bytes=1741" in witness, witness
                assert re.search(r"mode=0?640\b", witness), witness
            snapshot("info-top")
            for _ in range(11):
                ptr.key("Down")
            snapshot("info-permissions")
            assert state() == before, "Get Info must not change fixture"
            ptr.key("Escape")
            add_second()
            event(lambda: ptr.key("F2"), "files batch rename open")
            pattern("alpha", "beta")
            event(lambda: ptr.click(*PREVIEW), "files batch rename preview ready=true")
            snapshot("valid-preview")
            assert state() == before, "preview changed filename, inode, contents or mode"
            # Editing after preview must disable stale Apply.
            ptr.key("BackSpace")
            n = log.read_text().count("files batch rename applied=")
            ptr.click(*APPLY)
            time.sleep(.2)
            assert log.read_text().count("files batch rename applied=") == n
            assert state() == before, "editing a plan left stale Apply enabled"
            keys(ptr, "a")
            event(lambda: ptr.click(*PREVIEW), "files batch rename preview ready=true")
            event(lambda: ptr.click(*APPLY), "files batch rename applied=2/2")
            expected = {name.replace("alpha", "beta"): value for name, value in before.items()}
            assert state() == expected, (state(), expected)
            snapshot("applied")
            ptr.key("Escape")
            ptr.click(715, 350)
            event(lambda: ptr.click(*FIRST), "files selection count=1")
            add_second()
            event(lambda: ptr.key("F2"), "files batch rename open")
            pattern("beta", "gamma")
            event(lambda: ptr.click(*PREVIEW), "files batch rename preview ready=false")
            snapshot("conflict-preview")
            n = log.read_text().count("files batch rename applied=")
            ptr.click(*APPLY)
            time.sleep(.3)
            assert log.read_text().count("files batch rename applied=") == n
            assert state() == expected, "conflict overwrote a target or renamed sources"
            ptr.key("Escape")
            print(f"PASS Files properties + two-phase batch rename {theme}", flush=True)
        except Exception as exc:
            raise AssertionError(f"{exc}\n{log.read_text()}") from exc
        finally:
            if ptr:
                ptr.close()
            if proc.poll() is None:
                proc.terminate()
                assert proc.wait(timeout=5) == 0
            if out:
                (out / "native.log").write_text(log.read_text())


if __name__ == "__main__":
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "never use the real desktop"
    assert re.fullmatch(r":(?:96|97)(?:\.0)?", os.environ.get("DISPLAY", "")), "dedicated Xvfb only"
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    for theme in ("light", "dark"):
        out = args.out / theme if args.out else None
        if out:
            out.mkdir(parents=True, exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-properties-ui-") as tmp:
            exercise(Path(tmp), theme, out)
