#!/usr/bin/env python3
"""Real grouped Column/Gallery, per-directory restart, exact image selection.
All file contents reside in a disposable fixture and must remain unchanged.
"""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_menu_smoke import ROOT, prepare
from file_trash_smoke import startup_wait
from files_smoke import fixture_png, modified_tree, assert_image_visible, alt
from nested_smoke import Pointer
from notes_smoke import chord
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen, pixel

IMAGE=(212,41,119)

def exercise(stage,theme,out):
    env=prepare(stage,theme)
    env.update(VEYRA_WINDOW_MOTION_TRACE="1",XKB_DEFAULT_LAYOUT="us")
    fixture=stage/"home"/"fixture"
    (stage/"fixture").rename(fixture)
    env["VEYRA_FILES_START_DIR"]=str(fixture)
    for f in fixture.iterdir():
        if f.is_dir():f.rmdir()
        else:f.unlink()
    folder=fixture/"A-Folder"
    folder.mkdir()
    (folder/"Deep").mkdir()
    (folder/"Inside.png").write_bytes(fixture_png(IMAGE))
    for n in range(12):
        (folder/f"{n:02d}-text.txt").write_text(f"Disposable grouped text {n}\n")
    (fixture/"B-Root.png").write_bytes(fixture_png((24,183,127)))
    (fixture/"C-Root.txt").write_text("Disposable root text")
    baseline=modified_tree(fixture)

    def run(label,first):
        log=stage/f"{label}.log"
        with log.open("w") as stream:
            proc=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-files"],
                                  cwd=ROOT,env=env,stdout=stream,stderr=stream)
            ptr=None
            try:
                startup_wait(proc,log,"client surface mapped 708x413")
                startup_wait(proc,log,"window motion settled kind=first-map")
                ptr=Pointer();ptr.focus_outer()
                def event(cb,marker):
                    count=log.read_text().count(marker)
                    cb()
                    return wait_log(proc,log,marker,count+1)
                def snap(name):
                    ptr.move(850,520)
                    time.sleep(.22)
                    image=read_screen(draw_mouse=False)
                    snapshot_if_requested(out,label+"-"+name,image)
                    return image
                def group_kind(name):
                    event(lambda:ptr.click(542,61),"files toolbar sort open")
                    snap(name+"-group-menu")
                    event(lambda:ptr.click(460,293),"files group=Kind sections=3")
                def find_image(region):
                    x0,y0,x1,y1=region
                    for _ in range(20):
                        frame=read_screen(draw_mouse=False)
                        if any(pixel(frame,x,y)==IMAGE for y in range(y0,y1,5) for x in range(x0,x1,5)):
                            return
                        time.sleep(.1)
                    raise AssertionError("Exact grouped image pixels did not appear in the selected preview")
                if first:
                    group_kind("root")
                    event(lambda:chord(ptr,"3"),"view=column")
                snap("root-column")
                # A group heading is not a file. The following click, at the
                # exact first grouped row, opens the folder in the active column.
                before=log.read_text().count("files selection count=")
                ptr.click(300,125)
                time.sleep(.15)
                assert log.read_text().count("files selection count=")==before
                event(lambda:ptr.click(300,151),"nav depth=1 entries=14 unavailable=false")
                if first:
                    group_kind("child")
                    snap("child-column")
                    event(lambda:ptr.click(430,204),"selected=1")
                    find_image((555,122,732,350))
                    snap("column-selected-image")
                    event(lambda:ptr.key("space"),"quicklook=image")
                    assert_image_visible(IMAGE)
                    ptr.key("Escape")
                    event(lambda:chord(ptr,"4"),"view=gallery")
                    find_image((210,100,580,295))
                    snap("gallery-grouped-image")
                # Child gallery preference survives restart. The second
                # horizontal group has its own header/extent, followed by
                # the exact same Inside.png in the filmstrip.
                ptr.click(350,365)
                find_image((210,100,580,295))
                snap("gallery-clicked-image")
                event(lambda:ptr.key("space"),"quicklook=image")
                assert_image_visible(IMAGE)
                ptr.key("Escape")
                if first:
                    for _ in range(9):ptr.key("Right")
                    wait_log(proc,log,"scroll=")
                    snap("gallery-horizontal-scroll")
                    event(lambda:alt(ptr,"Left"),"nav depth=0 entries=3 unavailable=false")
                    snap("root-column-restored")
                assert modified_tree(fixture)==baseline
                proc.terminate()
                assert proc.wait(timeout=5)==0
            except Exception as e:
                raise AssertionError(f"{e}\n{log.read_text()}") from e
            finally:
                if ptr:ptr.close()
                if proc.poll() is None:proc.terminate();proc.wait(timeout=5)
                (out/f"{label}.log").write_text(log.read_text())
    run("first",True)
    store=stage/"config/veyra-files/views.v1"
    records=store.read_text().splitlines()[1:]
    assert sum(line.endswith(" k") for line in records)==2
    run("restart",False)
    assert modified_tree(fixture)==baseline
    print(f"PASS grouped modes {theme}: actual Column group heading exclusion, exact current column image, Gallery horizontal grouping and scroll, per-folder restart, unchanged fixture",flush=True)

if __name__=="__main__":
    assert os.environ.get("VEYRA_TEST_XVFB")=="1"
    ap=argparse.ArgumentParser();ap.add_argument("--out",type=Path,required=True);args=ap.parse_args()
    for theme in ("light","dark"):
        out=args.out/theme;out.mkdir(parents=True,exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-grouped-modes-") as tmp:
            exercise(Path(tmp),theme,out)
