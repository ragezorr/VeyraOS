#!/usr/bin/env python3
"""Actual Files UI, distinct scratch filesystems, no physical media modification."""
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
    (root/"Folder"/"sub"/"tree.txt").write_text("verified folder contents")
    (root/"a.txt").write_bytes(b"cross filesystem fixture\n"*100000)
    # Catalog lives on tmpfs, compared with the ordinary fixture on /tmp.
    assert root.stat().st_dev!=second.stat().st_dev, "separate scratch filesystems required"
    env["HOME"]=str(second)
    catalog=second/".storage-fixtures"
    catalog.mkdir(mode=0o700)
    system=catalog/"System";usb=catalog/"USB"
    system.mkdir();usb.mkdir()
    (system/"protected.txt").write_text("protected system fixture")
    (usb/".unmounted").touch()
    (usb/"incoming.txt").write_text("source on USB")
    env["VEYRA_FILES_STORAGE_FIXTURE"]=str(catalog)
    source_hash=digest(root/"a.txt")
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
            event(lambda:ptr.click(*row(1)),"selected=1")
            ptr.hold_key("Control_L",1)
            try:event(lambda:ptr.click(*row(2)),"files selection count=2")
            finally:ptr.hold_key("Control_L",0)
            event(lambda:chord(ptr,"c"),"files volume clipboard ready")
            navigate_devices();select_usb()
            # Three buttons: writable at 475, read-only at 580, eject at 680.
            snap("write-mount-choice")
            event(lambda:ptr.click(475,428),"files storage result=mounted-writable")
            wait_log(proc,log,"files refresh entries=2 incomplete=false unavailable=false selection=0")
            event(lambda:twice(*row(1)),"files storage view=volume readonly=false entries=1")
            snap("writable-volume")
            event(lambda:chord(ptr,"v"),"files volume copy complete=2/2 failure=None")
            assert digest(usb/"a.txt")==source_hash and digest(root/"a.txt")==source_hash
            assert (usb/"Folder/sub/tree.txt").read_text()==(root/"Folder/sub/tree.txt").read_text()
            assert not list(usb.glob(".veyra-transfer-*"))
            snap("copy-complete")
            event(lambda:chord(ptr,"v"),"files volume conflict id=")
            event(lambda:ptr.key("Return"),"files volume copy complete=0/2 failure=Some(Cancelled)")
            assert digest(usb/"a.txt")==source_hash
            snap("collision")
            # Explicit move collides with already-published copy; no source deleted.
            ptr.hold_key("Shift_L",1)
            try:event(lambda:chord(ptr,"v"),"files volume conflict id=")
            finally:ptr.hold_key("Shift_L",0)
            event(lambda:ptr.key("Return"),"files volume move complete=0/2 copied=0 failure=Some(Cancelled)")
            assert (root/"a.txt").exists() and (root/"Folder/sub/tree.txt").exists()
            # USB -> ordinary home folder. Clicking Copy is also supported.
            event(lambda:ptr.click(*row(2)),"selected=2")
            snap("copy-button")
            event(lambda:ptr.click(580,428),"files volume clipboard ready")
            event(lambda:ptr.click(80,162),"nav depth=1 entries=0 unavailable=false")
            event(lambda:chord(ptr,"v"),"files volume copy complete=1/1 failure=None")
            assert (root/"Documents/incoming.txt").read_text()==(usb/"incoming.txt").read_text()
            # Return to USB as read-only, verify writes denied.
            event(lambda:ptr.click(80,111),"nav depth=0 entries=3 unavailable=false")
            event(lambda:ptr.click(*row(2)),"selected=2")
            event(lambda:chord(ptr,"c"),"files clipboard status=copied")
            navigate_devices();select_usb()
            event(lambda:ptr.click(680,428),"files storage result=unmounted")
            wait_log(proc,log,"files refresh entries=2 incomplete=false unavailable=false selection=0",2)
            select_usb()
            event(lambda:ptr.click(580,428),"files storage result=mounted")
            wait_log(proc,log,"files refresh entries=2 incomplete=false unavailable=false selection=0",3)
            event(lambda:twice(*row(1)),"files storage view=volume readonly=true entries=3")
            event(lambda:chord(ptr,"v"),"files mutation status=volume-readonly")
            assert digest(usb/"a.txt")==source_hash
            assert (system/"protected.txt").read_text()=="protected system fixture"
            snap("readonly-refused")
            proc.terminate();assert proc.wait(timeout=5)==0
            print(f"PASS cross-filesystem UI {theme}: writable mount, mixed folder/file copy, same name refusal, USB->home, move collision refused, read-only refusal, identical SHA256",flush=True)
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
        with tempfile.TemporaryDirectory(prefix="veyra-transfer-ui-",dir="/tmp") as tmp, tempfile.TemporaryDirectory(prefix="veyra-volume-ui-",dir="/dev/shm") as second:
            exercise(Path(tmp),Path(second),theme,out)
