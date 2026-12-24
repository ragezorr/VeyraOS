#!/usr/bin/env python3
"""Real pointer drop and copy modifier; private Xvfb, scoped disposable files only."""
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

GRID = [(x, 146) for x in (242, 350, 457, 565, 673)]
DOCUMENTS = (80, 163)
BLANK = (720, 375)
COUNT = "files selection count="

def exercise(stage, theme, out):
    env = prepare(stage, theme)
    env.update(VEYRA_WINDOW_MOTION_TRACE="1", VEYRA_REDUCE_MOTION="0")
    root = stage/"fixture"
    for p in root.glob("*.txt"): p.unlink()
    (root/"Локальный пример").rmdir()
    for folder in ("Destination", "Documents"):
        (root/folder).mkdir()
    for name in ("01-alpha.txt", "02-beta.txt", "03-gamma.txt"):
        (root/name).write_text(name)
    log = stage/"native.log"
    with log.open("w") as stream:
        proc=subprocess.Popen([ROOT/"target/debug/veyra-compositor", "--desktop", "--open-files"],
                              cwd=ROOT,env=env,stdout=stream,stderr=stream)
        ptr=None
        try:
            startup_wait(proc,log,"ready=708x413")
            startup_wait(proc,log,"window motion settled kind=first-map")
            ptr=Pointer(); ptr.focus_outer()
            def event(cb, marker):
                count=log.read_text().count(marker); cb()
                return wait_log(proc,log,marker,count+1)
            def button(down):
                ptr.test.XTestFakeButtonEvent(ptr.d,1,down,0)
                ptr.lib.XFlush(ptr.d)
                time.sleep(.06)
            def drag(source,target,copy=False,snap=None):
                ptr.move(*source); button(1)
                event(lambda: ptr.move(source[0]-12,source[1]+12), "files drag start count=")
                if copy: ptr.hold_key("Alt_L",1)
                try:
                    ptr.move(*target); time.sleep(.20)
                    if snap and out: snapshot_if_requested(out,snap,read_screen(draw_mouse=False))
                    button(0)
                finally:
                    if copy: ptr.hold_key("Alt_L",0)

            # Copy an unrelated item first; drop must never publish or consume
            # the file clipboard even for a move.
            event(lambda: ptr.click(*GRID[4]), COUNT+"1")
            event(lambda: chord(ptr,"c"), "files clipboard status=copied")
            clipboard_count=log.read_text().count("files clipboard status=copied")
            event(lambda: drag(GRID[2],GRID[0],snap="move-target"), "files drag result confirmed=1 total=1 outcome=Moved")
            assert not (root/"01-alpha.txt").exists()
            assert (root/"Destination/01-alpha.txt").read_text()=="01-alpha.txt"
            assert log.read_text().count("files clipboard status=copied")==clipboard_count
            assert "files clipboard status=cleared" not in log.read_text()

            # Option after crossing the drag threshold (Alt+press is the host
            # window-drag chord); the shortcut changes move into copy.
            event(lambda: drag(GRID[2], DOCUMENTS, copy=True,snap="copy-target"),
                  "files drag result confirmed=1 total=1 outcome=Copied")
            assert (root/"02-beta.txt").read_text()=="02-beta.txt"
            assert (root/"Documents/02-beta.txt").read_text()=="02-beta.txt"

            # Escape cancels an active drag even if the pointer is hovering
            # a legal target when the mouse button is released.
            ptr.move(*GRID[3]); button(1)
            event(lambda:ptr.move(GRID[3][0]-12,GRID[3][1]+12),"files drag start")
            ptr.move(*GRID[0]);time.sleep(.12)
            event(lambda:ptr.key("Escape"),"files drag cancelled")
            button(0);time.sleep(.15)
            assert (root/"03-gamma.txt").exists()
            assert not (root/"Destination/03-gamma.txt").exists()
            assert log.read_text().count("files drag result")==2

            # An explicitly selected regular-file group moves as a batch.
            event(lambda:ptr.click(*GRID[2]),COUNT+"1")
            ptr.hold_key("Control_L",1)
            try: event(lambda:ptr.click(*GRID[3]),COUNT+"2")
            finally:ptr.hold_key("Control_L",0)
            event(lambda:drag(GRID[2],GRID[0]),"files drag result confirmed=2 total=2 outcome=Moved")
            for name in ("02-beta.txt","03-gamma.txt"):
                assert not (root/name).exists()
                assert (root/"Destination"/name).read_text()==name

            # Folder-as-source move is atomic: preserve the directory inode
            # and the content previously copied to it.
            inode = (root/"Documents").stat().st_ino
            event(lambda:drag(GRID[1],GRID[0],snap="folder-target"),
                  "files drag result confirmed=1 total=1 outcome=Moved")
            assert not (root/"Documents").exists()
            assert (root/"Destination/Documents").stat().st_ino == inode
            assert (root/"Destination/Documents/02-beta.txt").read_text()=="02-beta.txt"

            # Open the destination and Option-copy the one moved folder
            # back to Home. Its source and full contents must remain there.
            def open_destination():
                ptr.move(*GRID[0])
                for down in (1,0,1,0):
                    ptr.test.XTestFakeButtonEvent(ptr.d,1,down,0)
                ptr.lib.XFlush(ptr.d)
            event(open_destination,"nav depth=1 entries=4 unavailable=false")
            event(lambda:drag(GRID[0],(80,113),copy=True,snap="folder-copy-target"),
                  "files drag result confirmed=1 total=1 outcome=Copied")
            assert (root/"Destination/Documents").stat().st_ino == inode
            assert (root/"Documents").stat().st_ino != inode
            assert (root/"Documents/02-beta.txt").read_text()=="02-beta.txt"

            proc.terminate(); assert proc.wait(timeout=5)==0
            print(f"PASS Files drag/drop {theme}: move, Option copy, target highlight, group, folder move/copy inode, Escape, untouched clipboard",flush=True)
        except Exception as e:
            raise AssertionError(f"{e}\n{log.read_text()}") from e
        finally:
            if ptr: ptr.close()
            if proc.poll() is None: proc.terminate(); proc.wait(timeout=5)
            if out: (out/"native.log").write_text(log.read_text())

if __name__=="__main__":
    assert os.environ.get("VEYRA_TEST_XVFB")=="1"
    parser=argparse.ArgumentParser();parser.add_argument("--out",type=Path);args=parser.parse_args()
    for theme in ("light","dark"):
        out=args.out/theme if args.out else None
        if out:out.mkdir(parents=True,exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-finder-drop-") as tmp:
            exercise(Path(tmp),theme,out)
