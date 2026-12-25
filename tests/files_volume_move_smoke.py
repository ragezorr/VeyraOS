#!/usr/bin/env python3
"""Explicit verified regular-file moves across two disposable Linux filesystems.

Run only after the root has integrated the move UI. No physical USB, real HOME,
host clipboard, or installed-session mutations.
"""
import argparse
import hashlib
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

def digest(path):
    h=hashlib.sha256()
    with path.open("rb") as f:
        while chunk:=f.read(256*1024):
            h.update(chunk)
    return h.hexdigest()

def exercise(stage, second, theme, out):
    env=prepare(stage,theme)
    env["VEYRA_WINDOW_MOTION_TRACE"]="1"
    root=stage/"fixture"
    for item in root.iterdir():
        if item.is_dir():item.rmdir()
        else:item.unlink()
    (root/"Documents").mkdir()
    (root/"Folder"/"sub").mkdir(parents=True)
    (root/"Folder"/"sub"/"keep.txt").write_text("folder exact nested payload")
    (root/"a.txt").write_bytes(b"explicit move fixture\n"*30000)
    (root/"collision.txt").write_text("source collision")
    (root/"a.txt").chmod(0o640)
    assert root.stat().st_dev!=second.stat().st_dev
    env["HOME"]=str(second)
    catalog=second/".storage-fixtures"
    catalog.mkdir(mode=0o700)
    system=catalog/"System";usb=catalog/"USB"
    system.mkdir();usb.mkdir()
    (system/"protected.txt").write_text("protected system fixture")
    (usb/".unmounted").touch()
    (usb/"incoming.txt").write_text("source on USB")
    (usb/"collision.txt").write_text("destination already occupied")
    (usb/"incoming.txt").chmod(0o640)
    env["VEYRA_FILES_STORAGE_FIXTURE"]=str(catalog)
    source_hash=digest(root/"a.txt")
    source_mtime=(root/"a.txt").stat().st_mtime_ns
    incoming_hash=digest(usb/"incoming.txt")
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
                count=log.read_text().count(marker)
                cb()
                return wait_log(proc,log,marker,count+1)
            def snap(name):
                if out:
                    time.sleep(.2)
                    snapshot_if_requested(out,name,read_screen(draw_mouse=False))
            def twice(x,y):
                ptr.click(x,y);ptr.click(x,y)
            def row(n):return (360,127+n*25)
            def navigate_devices():
                event(lambda:ptr.click(80,241),"files storage view=locations")
            def select_usb():
                event(lambda:ptr.click(*row(1)),"selected=1")
            event(lambda:chord(ptr,"2"),"view=list")
            # Home list: Documents, Folder, a.txt, collision.txt.
            event(lambda:ptr.click(*row(2)),"selected=2")
            event(lambda:chord(ptr,"x"),"files clipboard status=copied")
            navigate_devices();select_usb()
            event(lambda:ptr.click(475,428),"files storage result=mounted-writable")
            wait_log(proc,log,"files refresh entries=2 incomplete=false unavailable=false selection=0")
            event(lambda:twice(*row(1)),"files storage view=volume readonly=false entries=2")
            event(lambda:chord(ptr,"v"),"files volume move complete=1/1 copied=1 failure=None")
            assert not (root/"a.txt").exists()
            assert digest(usb/"a.txt")==source_hash
            assert (usb/"a.txt").stat().st_mode&0o777==0o640
            assert (usb/"a.txt").stat().st_mtime_ns==source_mtime
            assert not list(root.glob("Veyra Move Recovery-*"))
            snap("move-home-to-usb")
            # Refresh list after successful move: a.txt, collision.txt, incoming.txt.
            wait_log(proc,log,"files refresh entries=3 incomplete=false unavailable=false selection=0")
            event(lambda:ptr.click(*row(2)),"selected=2")
            event(lambda:chord(ptr,"x"),"files volume clipboard cut ready")
            event(lambda:ptr.click(80,162),"nav depth=1 entries=0 unavailable=false")
            event(lambda:chord(ptr,"v"),"files volume move complete=1/1 copied=1 failure=None")
            assert not (usb/"incoming.txt").exists()
            assert digest(root/"Documents/incoming.txt")==incoming_hash
            assert not list(usb.glob("Veyra Move Recovery-*"))
            snap("move-usb-to-home")
            # Explicit copy+Ctrl+Shift+V is a move. Name collisions never
            # replace destination and never remove source.
            event(lambda:ptr.click(80,111),"nav depth=0 entries=3 unavailable=false")
            event(lambda:ptr.click(*row(2)),"selected=2")
            event(lambda:chord(ptr,"c"),"files clipboard status=copied")
            navigate_devices()
            event(lambda:twice(*row(1)),"files storage view=volume readonly=false entries=2")
            ptr.hold_key("Shift_L",1)
            try:
                event(lambda:chord(ptr,"v"),"files volume conflict id=")
            finally:ptr.hold_key("Shift_L",0)
            event(lambda:ptr.key("Return"),"files volume move complete=0/1 copied=0 failure=Some(Cancelled)")
            assert (root/"collision.txt").read_text()=="source collision"
            assert (usb/"collision.txt").read_text()=="destination already occupied"
            snap("move-collision-preserves-both")
            # Explicit, verified folder Cut from home to USB, then back
            # into Documents. All source data only removed once verified.
            event(lambda:ptr.click(80,111),"nav depth=0 entries=3 unavailable=false")
            event(lambda:ptr.click(*row(1)),"selected=1")
            folder_meta={rel:((root/"Folder"/rel).stat().st_mode&0o777,(root/"Folder"/rel).stat().st_mtime_ns)
                         for rel in ("","sub","sub/keep.txt")}
            event(lambda:chord(ptr,"x"),"files volume clipboard cut ready")
            navigate_devices()
            event(lambda:twice(*row(1)),"files storage view=volume readonly=false entries=2")
            event(lambda:chord(ptr,"v"),"files volume move complete=1/1 copied=1 failure=None")
            assert not (root/"Folder").exists()
            assert (usb/"Folder/sub/keep.txt").read_text()=="folder exact nested payload"
            for rel,meta in folder_meta.items():
                st=(usb/"Folder"/rel).stat();assert (st.st_mode&0o777,st.st_mtime_ns)==meta
            assert not list(root.glob("Veyra Move Recovery-*"))
            snap("folder-home-to-usb")
            wait_log(proc,log,"files refresh entries=3 incomplete=false unavailable=false selection=0",2)
            event(lambda:ptr.click(*row(0)),"selected=0")
            event(lambda:chord(ptr,"x"),"files volume clipboard cut ready")
            event(lambda:ptr.click(80,162),"nav depth=1 entries=1 unavailable=false")
            event(lambda:chord(ptr,"v"),"files volume move complete=1/1 copied=1 failure=None")
            assert not (usb/"Folder").exists()
            assert (root/"Documents/Folder/sub/keep.txt").read_text()=="folder exact nested payload"
            for rel,meta in folder_meta.items():
                st=(root/"Documents/Folder"/rel).stat();assert (st.st_mode&0o777,st.st_mtime_ns)==meta
            assert not list(usb.glob("Veyra Move Recovery-*"))
            snap("folder-usb-to-home")
            # Remount USB read-only; Cut cannot authorize source deletion.
            navigate_devices();select_usb()
            event(lambda:ptr.click(680,428),"files storage result=unmounted")
            wait_log(proc,log,"files refresh entries=2 incomplete=false unavailable=false selection=0",2)
            select_usb()
            event(lambda:ptr.click(580,428),"files storage result=mounted")
            wait_log(proc,log,"files refresh entries=2 incomplete=false unavailable=false selection=0",3)
            event(lambda:twice(*row(1)),"files storage view=volume readonly=true entries=2")
            event(lambda:ptr.click(*row(0)),"selected=0")
            event(lambda:chord(ptr,"x"),"files mutation status=volume-move-readonly")
            assert digest(usb/"a.txt")==source_hash
            assert (system/"protected.txt").read_text()=="protected system fixture"
            snap("readonly-source-cut-refused")
            proc.terminate(); assert proc.wait(timeout=5)==0
            print(f"PASS cross-filesystem move UI {theme}: home->USB and USB->home exact bytes/mode/mtime, collision, explicit move shortcut, folder move both ways, readonly refusal",flush=True)
        except Exception as exc:
            raise AssertionError(f"{exc}\n{log.read_text()}") from exc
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
        with tempfile.TemporaryDirectory(prefix="veyra-move-ui-",dir="/tmp") as tmp, tempfile.TemporaryDirectory(prefix="veyra-move-volume-",dir="/dev/shm") as second:
            exercise(Path(tmp),Path(second),theme,out)
