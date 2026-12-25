#!/usr/bin/env python3
"""Actual Files UI with explicitly labelled disposable volume fixtures."""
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
    catalog = stage / "home" / ".storage-fixtures"
    catalog.mkdir(mode=0o700)
    system = catalog / "System"
    stick = catalog / "USB"
    system.mkdir()
    stick.mkdir()
    (system / "etc").mkdir()
    (system / "etc" / "example.txt").write_text("system fixture only")
    (stick / "Documents").mkdir()
    (stick / "readme.txt").write_text("read-only removable fixture")
    (stick / "ignored-link").symlink_to(stage / "fixture", target_is_directory=True)
    (stick / ".hidden").write_text("hidden")
    env["VEYRA_FILES_STORAGE_FIXTURE"] = str(catalog)
    log = stage / "native.log"
    with log.open("w") as stream:
        proc = subprocess.Popen([ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
                                cwd=ROOT, env=env, stdout=stream, stderr=stream)
        ptr = None
        try:
            startup_wait(proc, log, "client surface mapped 708x413")
            startup_wait(proc, log, "window motion settled kind=first-map")
            ptr = Pointer()
            ptr.focus_outer()
            def event(cb, marker):
                number = log.read_text().count(marker)
                cb()
                wait_log(proc, log, marker, number + 1)
            def snap(name):
                if out:
                    time.sleep(.2)
                    snapshot_if_requested(out, name, read_screen(draw_mouse=False))
            def twice(x, y):
                ptr.click(x,y)
                ptr.click(x,y)
            event(lambda: chord(ptr, "2"), "view=list")
            event(lambda: ptr.click(80, 241), "files storage view=locations readonly=true entries=2")
            snap("locations")
            event(lambda: twice(370, 152), "files storage view=volume readonly=true entries=2")
            snap("usb")
            event(lambda: ptr.click(370, 152), "selected=1")
            event(lambda: ptr.key("space"), "quicklook=text")
            snap("usb-quicklook")
            event(lambda: ptr.key("space"), "files preview closed")
            event(lambda: ptr.key("F2"), "files mutation status=storage-readonly")
            assert "files inline edit=rename" not in log.read_text()
            event(lambda: twice(370, 127), "files storage view=volume readonly=true entries=0")
            event(lambda: (stick / "Documents" / "new.txt").write_text("external"), "files refresh entries=1 incomplete=false unavailable=false selection=0")
            event(lambda: ptr.click(80, 111), "nav depth=0 entries=13 unavailable=false")
            event(lambda: ptr.click(209, 61), "files storage view=volume readonly=true entries=1")
            # Simulate removal and replacement with same displayed name.
            event(lambda: stick.rename(stage / "removed-usb"), "files refresh entries=0 incomplete=false unavailable=true selection=0")
            snap("removed")
            stick.mkdir()
            (stick / "different.txt").write_text("new incarnation")
            event(lambda: ptr.click(80, 241), "files storage view=locations readonly=true entries=2")
            event(lambda: twice(370, 152), "files storage view=volume readonly=true entries=1")
            snap("new-incarnation")
            assert (stage / "removed-usb/readme.txt").read_text() == "read-only removable fixture"
            assert (stage / "removed-usb/Documents/new.txt").read_text() == "external"
            event(lambda: ptr.click(80, 241), "files storage view=locations readonly=true entries=2")
            # A newly connected fixture appears without re-opening the list.
            event(lambda: (catalog / "Third").mkdir(), "files refresh entries=3 incomplete=false unavailable=false selection=0")
            snap("hotplug-list")
            proc.terminate()
            assert proc.wait(timeout=5) == 0
            print(f"PASS Files storage {theme}: actual fixture browse, preview, read-only rights, mount loss/replacement, hotplug, home/history", flush=True)
        except Exception as exc:
            raise AssertionError(f"{exc}\n{log.read_text()}") from exc
        finally:
            if ptr:
                ptr.close()
            if proc.poll() is None:
                proc.terminate(); proc.wait(timeout=5)
            if out:
                (out / "native.log").write_text(log.read_text())

if __name__ == "__main__":
    assert os.environ.get("VEYRA_TEST_XVFB") == "1"
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    for theme in ("light","dark"):
        out = args.out / theme if args.out else None
        if out:
            out.mkdir(parents=True, exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-storage-") as tmp:
            exercise(Path(tmp), theme, out)
