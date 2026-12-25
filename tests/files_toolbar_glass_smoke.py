#!/usr/bin/env python3
"""Native Finder toolbar: real scrolling, search expansion, theme and wide geometry."""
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
from files_smoke import fixture_png, modified_tree
from nested_smoke import Pointer
from notes_smoke import chord
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen, pixel

def run(stage, theme, out):
    env = prepare(stage, theme)
    env.update(VEYRA_WINDOW_MOTION_TRACE="1", XKB_DEFAULT_LAYOUT="us")
    root = stage / "home" / "fixture"
    (stage/"fixture").rename(root)
    env["VEYRA_FILES_START_DIR"]=str(root)
    for i in range(65):
        if i % 3 == 0:
            (root / f"Folder-{i:02}").mkdir()
        else:
            (root / f"Photo-{i:02}.png").write_bytes(fixture_png((40+i*3, 70, 235-i*2)))
    baseline = modified_tree(root)
    log = stage / "native.log"
    with log.open("w") as stream:
        proc = subprocess.Popen([ROOT/"target/debug/veyra-compositor", "--desktop", "--open-files"],
                                cwd=ROOT, env=env, stdout=stream, stderr=stream)
        ptr = None
        try:
            startup_wait(proc, log, "client surface mapped 708x413")
            startup_wait(proc, log, "window motion settled kind=first-map")
            ptr = Pointer()
            ptr.focus_outer()
            def event(fn, marker):
                n = log.read_text().count(marker) + 1
                fn()
                return wait_log(proc, log, marker, n)
            def frame(name, delay=.25):
                ptr.move(850, 520)
                time.sleep(delay)
                img = read_screen(draw_mouse=False)
                snapshot_if_requested(out, name, img)
                return img
            def diff(a, b, bounds):
                x0, y0, x1, y1 = bounds
                return sum(pixel(a,x,y) != pixel(b,x,y) for y in range(y0,y1) for x in range(x0,x1))
            rest = frame("01-grid-rest")
            event(lambda: ptr.click(542,61), "files toolbar sort open")
            frame("01a-sort-menu")
            event(lambda: ptr.click(460,194), "files sort=Size descending=false")
            # Default keyboard selection follows the current checkmark: Return
            # reverses the order, exactly as clicking the active list header.
            event(lambda: ptr.click(542,61), "files toolbar sort open")
            event(lambda: ptr.key("Return"), "files sort=Size descending=true")
            event(lambda: ptr.click(542,61), "files toolbar sort open")
            event(lambda: ptr.click(460,117), "files sort=Name descending=false")
            # Tag opens the existing real, exact-identity editor, not a mock.
            ptr.click(242,146)
            event(lambda:ptr.click(627,61),"files tags open")
            frame("01b-tag-editor")
            event(lambda:ptr.click(479,413),"files tags set")
            store=stage/"config/veyra-files/tags.v1"
            assert store.is_file() and store.read_text().splitlines()[0]=="VEYRA-FILES-TAGS-1"
            event(lambda:ptr.click(627,61),"files tags open")
            event(lambda:ptr.click(623,413),"files tags remove")
            ptr.click(730,91)
            rest = frame("01c-grid-rest")
            # The magnifying glass is a real, working standalone capsule.
            event(lambda: ptr.click(706,61), "search=active")
            active = frame("02-expanded-search")
            assert diff(rest, active, (545,46,724,80)) > 300
            ptr.key("Escape")
            collapsed = frame("03-collapsed-search")
            assert diff(rest, collapsed, (545,46,724,80)) == 0
            chord(ptr, "2")
            wait_log(proc, log, "view=list")
            ptr.key("Down")
            at_rest = frame("04-list-rest")
            event(lambda: ptr.key("Page_Down"), "scroll=160")
            scrolled = frame("05-list-scrolled")
            # Compare content-responsive optical pixels, with no pointer or
            # state changes inside the toolbar. Sticky list heading is stable.
            assert diff(at_rest, scrolled, (265,49,730,83)) > 100
            assert diff(at_rest, scrolled, (305,89,690,113)) == 0
            settled = frame("06-list-settled", .5)
            assert diff(scrolled, settled, (180,46,732,84)) == 0
            chord(ptr, "1")
            wait_log(proc, log, "view=grid")
            state = event(lambda:ptr.click(95,60), "window state maximized app=local.veyra.Files")
            x,y,w,h = map(int,re.findall(r"window state maximized app=local.veyra.Files at=(-?\d+),(-?\d+) size=(\d+)x(\d+)",state)[-1])
            assert w >= 890
            wait_log(proc,log,"window motion settled kind=resize")
            frame("07-wide-grid")
            event(lambda:ptr.click(x+w-31,y+27),"search=active")
            frame("08-wide-search")
            ptr.key("Escape")
            frame("09-wide-search-closed")
            assert modified_tree(root) == baseline
            proc.terminate()
            assert proc.wait(timeout=5) == 0
            print(f"PASS toolbar {theme}: sort pointer/keyboard, tag assign/remove, compact/expanded search, content glass, cached raster, sticky header, wide layout, unchanged fixture",flush=True)
        except Exception as e:
            raise AssertionError(f"{e}\n{log.read_text()}") from e
        finally:
            if ptr: ptr.close()
            if proc.poll() is None: proc.terminate(); proc.wait(timeout=5)
            (out/"native.log").write_text(log.read_text())

if __name__ == "__main__":
    assert os.environ.get("VEYRA_TEST_XVFB") == "1"
    ap=argparse.ArgumentParser(); ap.add_argument("--out",type=Path,required=True); args=ap.parse_args()
    for theme in ("light","dark"):
        out=args.out/theme; out.mkdir(parents=True,exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-toolbar-glass-") as tmp:
            run(Path(tmp),theme,out)
