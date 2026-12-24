#!/usr/bin/env python3
"""Real Finder Column/Gallery navigation in isolated Xvfb, no writes to fixture."""
import argparse
import os
import re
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

def exercise(stage, theme, out):
    env=prepare(stage,theme)
    env["VEYRA_WINDOW_MOTION_TRACE"]="1"
    env["VEYRA_REDUCE_MOTION"]="0"
    fixture=stage/"fixture"
    for f in fixture.glob("*.txt"): f.unlink()
    alpha=fixture/"Alpha"
    beta=fixture/"Beta"
    alpha.mkdir()
    beta.mkdir()
    (alpha/"Deep").mkdir()
    (alpha/"Deep"/"inside.txt").write_text("read-only nested fixture")
    (alpha/"Alpha image.png").write_bytes(fixture_png())
    (beta/"01 picture.png").write_bytes(fixture_png())
    for n in range(10):
        (beta/f"{n+2:02d} text.txt").write_text(f"sample {n}")
    baseline=modified_tree(fixture)
    log=stage/"native.log"
    with log.open("w") as stream:
        proc=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-files"],
                              cwd=ROOT,env=env,stdout=stream,stderr=stream)
        ptr=None
        try:
            startup_wait(proc,log,"client surface mapped 708x413")
            startup_wait(proc,log,"window motion settled kind=first-map")
            ptr=Pointer();ptr.focus_outer()
            def event(cb,marker):
                n=log.read_text().count(marker);cb()
                return wait_log(proc,log,marker,n+1)
            def snap(name):
                if out:
                    time.sleep(.25);snapshot_if_requested(out,name,read_screen(draw_mouse=False))
            # Toolbar More menu and keyboard both reach the new native views.
            event(lambda:ptr.click(520,61),"more=true")
            event(lambda:ptr.click(450,176),"view=column")
            # Root active column; a plain folder click expands its next column.
            event(lambda:ptr.click(300,127),"nav depth=1 entries=2 unavailable=false")
            snap("column-alpha")
            event(lambda:ptr.click(430,152),"selected=1")
            wait_log(proc,log,"files thumbnails requested=1 ready=1")
            for _ in range(12):
                frame=read_screen(draw_mouse=False)
                if any(pixel(frame,x,y)==(212,41,119) for y in range(120,350,5) for x in range(555,733,5)):
                    break
                time.sleep(.05)
            else:
                raise AssertionError("Columns failed to paint selected PNG in its preview pane")
            snap("column-preview")
            # Current column has Deep and an image. Plain clicking the folder
            # expands; Left returns to Alpha and selects the departed child.
            event(lambda:ptr.click(430,127),"nav depth=2 entries=1 unavailable=false")
            event(lambda:ptr.key("Left"),"nav depth=1 entries=2 unavailable=false")
            # Earlier ancestor column remains a live navigation choice.
            event(lambda:ptr.click(260,152),"nav depth=1 entries=11 unavailable=false")
            event(lambda:chord(ptr,"4"),"view=gallery")
            wait_log(proc,log,"files thumbnails requested=")
            # The selected PNG and subsequent strip navigation use actual
            # thumbnails and existing stable entry identities.
            assert_image_visible()
            snap("gallery-image")
            event(lambda:ptr.key("Right"),"files selection count=1")
            snap("gallery-text")
            for _ in range(9): ptr.key("Right")
            # Horizontal reveal on keyboard progression.
            wait_log(proc,log,"scroll=")
            event(lambda:chord(ptr,"2"),"view=list")
            event(lambda:chord(ptr,"1"),"view=grid")
            event(lambda:chord(ptr,"3"),"view=column")
            state=event(lambda:ptr.click(95,60),"window state maximized app=local.veyra.Files")
            match=re.findall(r"window state maximized app=local.veyra.Files at=(-?\d+),(-?\d+) size=(\d+)x(\d+)",state)[-1]
            x,y,w,h=map(int,match)
            assert w>=900
            wait_log(proc,log,"window motion settled kind=resize")
            event(lambda:ptr.click(x+w-425,y+27),"view=gallery")
            snap("gallery-wide-direct")
            event(lambda:ptr.click(x+w-461,y+27),"view=column")
            snap("column-wide-direct")
            assert modified_tree(fixture)==baseline
            proc.terminate();assert proc.wait(timeout=5)==0
            print(f"PASS Finder views {theme}: More/shortcuts, column expand/ancestor/Left, selected image pixels, gallery scroll, preserve file tree",flush=True)
        except Exception as e:
            raise AssertionError(f"{e}\n{log.read_text()}") from e
        finally:
            if ptr:ptr.close()
            if proc.poll() is None:proc.terminate();proc.wait(timeout=5)
            if out:(out/"native.log").write_text(log.read_text())

if __name__=="__main__":
    assert os.environ.get("VEYRA_TEST_XVFB")=="1"
    ap=argparse.ArgumentParser();ap.add_argument("--out",type=Path);args=ap.parse_args()
    for theme in ("light","dark"):
        out=args.out/theme if args.out else None
        if out:out.mkdir(parents=True,exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-finder-modes-") as tmp:
            exercise(Path(tmp),theme,out)
