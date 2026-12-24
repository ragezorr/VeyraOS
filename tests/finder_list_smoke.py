#!/usr/bin/env python3
"""Finder-style metadata sorting, keyboard selection and Quick Look on isolated fixtures."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_menu_smoke import ROOT, prepare
from file_trash_smoke import startup_wait
from files_smoke import fixture_png, modified_tree, assert_image_visible
from nested_smoke import Pointer
from notes_smoke import chord
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen

NAME, DATE, KIND, SIZE = (300, 100), (450, 100), (590, 100), (697, 100)
def row(n): return (380, 127 + n*25)
COUNT = "files selection count="

def exercise(stage, theme, out):
    env = prepare(stage, theme)
    env["VEYRA_WINDOW_MOTION_TRACE"] = "1"
    env["VEYRA_REDUCE_MOTION"] = "0"
    fixture = stage / 'fixture'
    for p in fixture.glob("*.txt"): p.unlink()
    (fixture / "A-small.txt").write_bytes(b"x")
    (fixture / "B-image.png").write_bytes(fixture_png())
    (fixture / "C-large.pdf").write_bytes(b"placeholder" * 900)
    # Known relative times, not current wall-clock timestamps.
    for index, name in enumerate(("B-image.png", "A-small.txt", "C-large.pdf", "Локальный пример")):
        os.utime(fixture/name, (1700000000+index*86400,)*2)
    baseline = modified_tree(fixture)
    log = stage / "native.log"
    with log.open("w") as stream:
        proc = subprocess.Popen([ROOT/'target/debug/veyra-compositor','--desktop','--open-files'],
                                cwd=ROOT,env=env,stdout=stream,stderr=stream)
        ptr = None
        try:
            startup_wait(proc,log,"ready=708x413")
            startup_wait(proc,log,"window motion settled kind=first-map")
            ptr=Pointer(); ptr.focus_outer()
            def event(cb, marker):
                count=log.read_text().count(marker)
                cb()
                wait_log(proc,log,marker,count+1)
            def snap(name):
                if out:
                    time.sleep(.25)
                    snapshot_if_requested(out,name,read_screen(draw_mouse=False))
            event(lambda: chord(ptr,"2"), "view=list")
            event(lambda: ptr.click(*row(2)), "selected=2")
            event(lambda: ptr.click(*SIZE), "files sort=Size descending=false")
            # Previously selected PNG is now row 1, not row 2.
            event(lambda: ptr.key("space"), "quicklook=image")
            assert_image_visible()
            event(lambda: ptr.key("space"), "files preview closed")
            snap("list-size-ascending")
            event(lambda: ptr.click(*SIZE), "files sort=Size descending=true")
            event(lambda: ptr.click(*row(0)), "selected=0")
            event(lambda: ptr.key("space"), "quicklook=metadata")
            event(lambda: ptr.key("space"), "files preview closed")
            ptr.hold_key("Shift_L",1)
            try: event(lambda: ptr.key("Down"), COUNT+"2")
            finally: ptr.hold_key("Shift_L",0)
            event(lambda: ptr.key("space"), "files quicklook position=2/2")
            wait_log(proc,log,"quicklook=image",2)
            snap("quick-look-multiple")
            event(lambda: ptr.key("Left"), "files quicklook position=1/2")
            wait_log(proc,log,"quicklook=metadata",2)
            event(lambda: ptr.key("Right"), "files quicklook position=2/2")
            wait_log(proc,log,"quicklook=image",3)
            event(lambda: ptr.key("space"), "files preview closed")
            event(lambda: chord(ptr,"a"), COUNT+"4")
            event(lambda: ptr.click(*DATE), "files sort=Modified descending=false")
            event(lambda: ptr.click(*row(0)), "selected=0")
            event(lambda: ptr.key("space"), "quicklook=image")
            event(lambda: ptr.key("Escape"), "files preview closed")
            event(lambda: ptr.click(*KIND), "files sort=Kind descending=false")
            event(lambda: ptr.click(*NAME), "files sort=Name descending=false")
            assert modified_tree(fixture)==baseline
            proc.terminate(); assert proc.wait(timeout=5)==0
            print(f"PASS Finder list {theme}: size/date/type/name, preserved identity, Shift+Down, Ctrl+A, multi Quick Look, no mutation")
        except Exception as e:
            raise AssertionError(f"{e}\n{log.read_text()}") from e
        finally:
            if ptr: ptr.close()
            if proc.poll() is None: proc.terminate(); proc.wait(timeout=5)
            if out: (out/'native.log').write_text(log.read_text())

if __name__ == "__main__":
    assert os.environ.get("VEYRA_TEST_XVFB") == "1"
    ap=argparse.ArgumentParser(); ap.add_argument("--out",type=Path); args=ap.parse_args()
    for theme in ("light","dark"):
        out = args.out/theme if args.out else None
        if out: out.mkdir(parents=True)
        with tempfile.TemporaryDirectory(prefix="veyra-finder-list-") as tmp:
            exercise(Path(tmp),theme,out)
