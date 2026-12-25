#!/usr/bin/env python3
"""Two compositor-launched Files windows; actual Wayland DnD on disposable files."""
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
from nested_smoke import Pointer
from notes_smoke import chord
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen

def exercise(stage, theme, out):
    env=prepare(stage,theme)
    env.update(VEYRA_WINDOW_MOTION_TRACE="1",VEYRA_REDUCE_MOTION="0")
    root=stage/"fixture"
    for p in root.glob("*.txt"):p.unlink()
    (root/"Локальный пример").rmdir()
    dest=root/"Documents";dest.mkdir()
    for n in "ABCDE":(dest/n).mkdir()
    folder=root/"FolderMove";folder.mkdir();(folder/"inside.txt").write_text("folder payload")
    inode=folder.stat().st_ino
    for name in ("01-move","02-copy","03-cancel","04-conflict"):
        (root/(name+".txt")).write_text(name)
    (dest/"04-conflict.txt").write_text("untouched existing")
    log=stage/"native.log"
    with log.open("w") as stream:
        proc=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-files"],cwd=ROOT,env=env,stdout=stream,stderr=stream)
        ptr=None
        try:
            startup_wait(proc,log,"window motion settled kind=first-map")
            ptr=Pointer();ptr.focus_outer()
            def event(cb,marker,slow=False):
                n=log.read_text().count(marker);cb()
                return (startup_wait if slow else wait_log)(proc,log,marker,n+1)
            def snap(name):
                if out:time.sleep(.2);snapshot_if_requested(out,name,read_screen(draw_mouse=False))
            # Ctrl+N opens a verified second native process/window.
            event(lambda:chord(ptr,"n"),"desktop extra Files launch pid=")
            startup_wait(proc,log,"window motion settled kind=first-map",2)
            snap("two-windows-initial")
            # Second Files origin 72,72: open Documents in its default grid.
            ptr.move(284,184)
            for down in (1,0,1,0):ptr.test.XTestFakeButtonEvent(ptr.d,1,down,0)
            ptr.lib.XFlush(ptr.d)
            wait_log(proc,log,"nav depth=1 entries=6 unavailable=false")
            # Move secondary to the right so target content is exposed.
            ptr.move(192,97);ptr.hold_key("Alt_L",1);ptr.button(1)
            ptr.move(412,97);ptr.button(0);ptr.hold_key("Alt_L",0)
            wait_log(proc,log,"interactive move finished 292,72")
            # Raise primary via its exposed list body, then switch to List.
            ptr.click(220,300);event(lambda:chord(ptr,"2"),"view=list")
            snap("two-windows-ready")
            def drag(row,target,copy=False,cancel=False,shot=None):
                start=(220,127+row*25)
                ptr.move(*start);ptr.button(1)
                event(lambda:ptr.move(start[0]+13,start[1]+12),"files drag start count=")
                if copy:ptr.hold_key("Alt_L",1)
                try:
                    # Cross the source surface's right edge; this promotes the
                    # existing local drag to a real wl_data_device grab.
                    event(lambda:ptr.move(750,350),"files cross drag start")
                    ptr.move(*target);time.sleep(.28)
                    if shot:snap(shot)
                    if cancel:
                        event(lambda:ptr.key("Escape"),"desktop files dnd ended validated=false")
                    ptr.button(0)
                finally:
                    if copy:ptr.hold_key("Alt_L",0)
            # Move into the other window's blank current-directory pane.
            count=log.read_text().count("files cross drag source refreshed")
            event(lambda:drag(2,(950,420),shot="cross-move-target"),"files drag result confirmed=1 total=1 outcome=Moved",slow=True)
            wait_log(proc,log,"files cross drag source refreshed",count+1)
            assert not (root/"01-move.txt").exists()
            assert (dest/"01-move.txt").read_text()=="01-move"
            # Alt is held after the local threshold but before protocol
            # promotion; action negotiated as copy to child E in target window.
            event(lambda:drag(2,(935,184),copy=True,shot="cross-copy-child"),"files drag result confirmed=1 total=1 outcome=Copied",slow=True)
            assert (root/"02-copy.txt").read_text()=="02-copy"
            assert (dest/"E/02-copy.txt").read_text()=="02-copy"
            # Escape invalidates accepted Wayland target before releasing.
            drag(3,(950,420),cancel=True);time.sleep(.2)
            assert (root/"03-cancel.txt").exists() and not(dest/"03-cancel.txt").exists()
            # A nested lock while the pointer is held must invalidate the
            # negotiated offer before Smithay's unset (which otherwise drops).
            ptr.move(220,202);ptr.button(1)
            event(lambda:ptr.move(235,214),"files drag start count=")
            event(lambda:ptr.move(750,350),"files cross drag start")
            ptr.move(950,420);time.sleep(.18)
            ptr.hold_key("Control_L",1);ptr.hold_key("Super_L",1)
            try:event(lambda:ptr.key("q"),"session screen Desktop->Locked")
            finally:ptr.hold_key("Super_L",0);ptr.hold_key("Control_L",0)
            ptr.button(0)
            assert (root/"03-cancel.txt").exists() and not(dest/"03-cancel.txt").exists()
            locked=wait_log(proc,log,"session primary button center=")
            x,y=map(int,re.findall(r"session primary button center=(-?\d+),(-?\d+)",locked)[-1])
            event(lambda:ptr.click(x,y),"session screen Locked->Desktop")
            time.sleep(.2)
            # Existing name remains untouched; no-replace transaction reports.
            event(lambda:drag(4,(950,420)),"files drag result confirmed=0 total=1 outcome=AlreadyExists",slow=True)
            assert (root/"04-conflict.txt").read_text()=="04-conflict"
            assert (dest/"04-conflict.txt").read_text()=="untouched existing"
            # Cross-window folder move preserves its inode and payload.
            event(lambda:drag(1,(950,420)),"files drag result confirmed=1 total=1 outcome=Moved",slow=True)
            assert not folder.exists()
            assert (dest/"FolderMove").stat().st_ino==inode
            assert (dest/"FolderMove/inside.txt").read_text()=="folder payload"
            wait_log(proc,log,"files cross drag source refreshed",4)
            snap("cross-result")
            ptr.click(950,420);event(lambda:ptr.click(311,98),"desktop extra Files exit pid=",slow=True)
            # Super+N also works via the trusted native app focus.
            ptr.click(220,300);ptr.hold_key("Super_L",1)
            try:event(lambda:ptr.key("n"),"desktop extra Files launch pid=")
            finally:ptr.hold_key("Super_L",0)
            startup_wait(proc,log,"window motion settled kind=first-map",3)
            # The primary can close while another Files window remains.
            # A Dock activation must focus the verified survivor, not start
            # another primary or create a distinct application identity.
            snap("super-n")
            primary=re.search(r"dock launch local.veyra.Files pid=(\d+)",log.read_text())[1]
            ptr.click(145,60)  # empty left title bar, not the new Favorites rows
            event(lambda:ptr.click(49,60),f"desktop child exit pid={primary}",slow=True)
            launches=log.read_text().count("dock launch local.veyra.Files pid=")
            ptr.click(455,636);time.sleep(.2)
            assert log.read_text().count("dock launch local.veyra.Files pid=")==launches
            event(lambda:chord(ptr,"n"),"desktop extra Files launch pid=")
            startup_wait(proc,log,"window motion settled kind=first-map",4)
            event(lambda:ptr.key("Escape"),"desktop extra Files exit pid=",slow=True)
            event(lambda:ptr.key("Escape"),"desktop extra Files exit pid=",slow=True)
            proc.terminate();assert proc.wait(timeout=10)==0
            print(f"PASS cross-window DnD {theme}: Ctrl/Super+N, move to current directory, Alt child copy, Escape/lock, no-replace, folder inode, source refresh, primary close/survivor",flush=True)
        except Exception as e:
            raise AssertionError(f"{e}\n{log.read_text()}") from e
        finally:
            if ptr:ptr.close()
            if proc.poll() is None:proc.terminate();proc.wait(timeout=10)
            if out:(out/"native.log").write_text(log.read_text())

if __name__=="__main__":
    assert os.environ.get("VEYRA_TEST_XVFB")=="1"
    p=argparse.ArgumentParser();p.add_argument("--out",type=Path);args=p.parse_args()
    for theme in ("light","dark"):
        out=args.out/theme if args.out else None
        if out:out.mkdir(parents=True,exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-cross-window-dnd-") as tmp:exercise(Path(tmp),theme,out)
