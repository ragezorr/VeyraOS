#!/usr/bin/env python3
"""Exercise grouping together with the animated local search, on real scratch files."""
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
from settings_smoke import read_screen, pixel

NEEDLE=(217,42,119)
def run(stage,theme,out):
    env=prepare(stage,theme)
    env.update(VEYRA_WINDOW_MOTION_TRACE="1",VEYRA_REDUCE_MOTION="0",XKB_DEFAULT_LAYOUT="us")
    root=stage/"home"/"fixture"
    (stage/"fixture").rename(root)
    env["VEYRA_FILES_START_DIR"]=str(root)
    (root/"Alpha folder").mkdir()
    (root/"Beta folder").mkdir()
    (root/"Needle.png").write_bytes(fixture_png(NEEDLE))
    (root/"Other.png").write_bytes(fixture_png((58,158,66)))
    (root/"A document.txt").write_text("read-only scratch fixture")
    baseline=modified_tree(root)
    log=stage/"native.log"
    with log.open("w") as stream:
        proc=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-files"],cwd=ROOT,env=env,stdout=stream,stderr=stream)
        ptr=None
        try:
            startup_wait(proc,log,"client surface mapped 708x413")
            startup_wait(proc,log,"window motion settled kind=first-map")
            ptr=Pointer();ptr.focus_outer()
            def event(fn, marker):
                n=log.read_text().count(marker)+1
                fn()
                return wait_log(proc,log,marker,n)
            def frame(name):
                ptr.move(845,520);time.sleep(.45)
                buf=read_screen(draw_mouse=False)
                snapshot_if_requested(out,name,buf)
                return buf
            def diff(a,b):
                return sum(pixel(a,x,y)!=pixel(b,x,y)
                           for y in range(90,400,3) for x in range(185,725,3))
            before=frame("01-ungrouped")
            event(lambda:ptr.click(542,61),"files toolbar sort open")
            frame("02-sort-and-group-menu")
            event(lambda:ptr.click(460,293),"files group=Kind")
            grouped=frame("03-grouped-by-kind")
            assert diff(before,grouped)>100, "grouping did not change actual content layout"
            event(lambda:chord(ptr,"f"),"search=active")
            # Start entering a real query before the search field has reached its final width.
            for ch in "needle":ptr.key(ch)
            filtered=frame("04-grouped-filtered-search")
            assert diff(grouped,filtered)>100, "grouped local search did not filter content"
            event(lambda:ptr.key("Down"),"files selection count=1")
            ptr.key("Escape")
            frame("05-search-closed-group-retained")
            # The selected identity must still be the exact image, not the
            # previous position in the unfiltered/grouped listing.
            event(lambda:ptr.key("space"),"quicklook=image")
            assert_image_visible(NEEDLE,4)
            frame("06-quick-look-original-matched-image")
            ptr.key("Escape")
            event(lambda:chord(ptr,"2"),"view=list")
            listed=frame("07-grouped-list")
            event(lambda:ptr.click(542,61),"files toolbar sort open")
            event(lambda:ptr.click(460,247),"files group=None")
            ungrouped=frame("08-ungrouped-list")
            assert diff(listed,ungrouped)>100, "disabling grouping did not remove real section layout"
            assert modified_tree(root)==baseline, "grouping/search modified original file tree"
            proc.terminate();assert proc.wait(timeout=5)==0
            print(f"PASS integrated toolbar {theme}: grouping + animated query + exact image Quick Look + mode + ungroup, unchanged fixture",flush=True)
        except Exception as exc:
            raise AssertionError(f"{exc}\n{log.read_text()}") from exc
        finally:
            if ptr:ptr.close()
            if proc.poll() is None:proc.terminate();proc.wait(timeout=5)
            (out/"native.log").write_text(log.read_text())

if __name__=="__main__":
    assert os.environ.get("VEYRA_TEST_XVFB")=="1"
    ap=argparse.ArgumentParser();ap.add_argument("--out",type=Path,required=True);args=ap.parse_args()
    for theme in ("light","dark"):
        out=args.out/theme;out.mkdir(parents=True,exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-group-search-") as tmp:
            run(Path(tmp),theme,out)
