#!/usr/bin/env python3
"""Read-only native Files screenshots of known XDG role folders, modes and tabs."""
import argparse
import os
from pathlib import Path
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
from settings_smoke import read_screen

def run(stage, theme, out):
    env=prepare(stage,theme)
    env["VEYRA_WINDOW_MOTION_TRACE"]="1"
    env["VEYRA_REDUCE_MOTION"]="0"
    home=stage/"home"
    env["VEYRA_FILES_START_DIR"]=str(home)
    for name in ("Desktop","Documents","Downloads","Music","Pictures","Public","Templates","Videos"):
        (home/name).mkdir()
    (home/"Documents"/"note.txt").write_text("Read-only artwork fixture.")
    (home/"Photo.png").write_bytes(fixture_png())
    (home/"Readme.txt").write_text("Visual test")
    # The runtime can create private recovery journals under HOME.
    # Only the explicit fixture content is compared; no user paths exist.
    protected=set(modified_tree(home))
    def fixture_tree():
        return {key:value for key,value in modified_tree(home).items()
                if key in protected or key.split("/")[0] in protected}
    baseline=fixture_tree()
    log=stage/"native.log"
    with log.open("w") as stream:
        proc=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-files"],
                             cwd=ROOT,env=env,stdout=stream,stderr=stream)
        ptr=None
        try:
            startup_wait(proc,log,"client surface mapped 708x413")
            startup_wait(proc,log,"window motion settled kind=first-map")
            ptr=Pointer();ptr.focus_outer()
            def click_event(cb,marker):
                n=log.read_text().count(marker)
                cb()
                return wait_log(proc,log,marker,n+1)
            def snap(name):
                ptr.move(890,530)
                time.sleep(.30)
                snapshot_if_requested(out,name,read_screen(draw_mouse=False))
            snap("home")
            click_event(lambda:ptr.click(424,61),"view=list")
            snap("list")
            click_event(lambda:ptr.click(389,61),"view=grid")
            click_event(lambda:ptr.click(566,290),"files selection count=1")
            click_event(lambda:ptr.click(494,61),"view=gallery")
            time.sleep(.3)
            snap("gallery")
            click_event(lambda:ptr.click(389,61),"view=grid")
            click_event(lambda:chord(ptr,"t"),"total=2")
            snap("tabs")
            click_event(lambda:ptr.click(728,99),"total=3")
            snap("tabs-three")
            click_event(lambda:chord(ptr,"w"),"total=2")
            click_event(lambda:chord(ptr,"w"),"total=1")
            click_event(lambda:ptr.click(95,60),"window state maximized app=local.veyra.Files")
            wait_log(proc,log,"window motion settled kind=resize")
            snap("home-wide")
            assert fixture_tree()==baseline
            proc.terminate();assert proc.wait(timeout=5)==0
            print("PASS native visual fixture",theme,flush=True)
        except Exception as e:
            raise AssertionError(f"{e}\n{log.read_text()}") from e
        finally:
            if ptr:ptr.close()
            if proc.poll() is None:proc.terminate();proc.wait(timeout=5)
            (out/"native.log").write_text(log.read_text())

if __name__=="__main__":
    assert os.environ.get("VEYRA_TEST_XVFB")=="1"
    ap=argparse.ArgumentParser();ap.add_argument("--out",type=Path,required=True);args=ap.parse_args()
    for theme in ("light","dark"):
        out=args.out/theme;out.mkdir(parents=True,exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-finder-visual-") as tmp:
            run(Path(tmp),theme,out)
