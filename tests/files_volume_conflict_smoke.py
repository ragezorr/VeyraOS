#!/usr/bin/env python3
"""Actual Finder conflict choices on two disposable Linux mounts only."""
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
from nested_smoke import Pointer
from notes_smoke import chord
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen

STOP, SKIP, KEEP = (335,413),(479,413),(623,413)

def exercise(stage,second,theme,out):
    env=prepare(stage,theme)
    env["VEYRA_WINDOW_MOTION_TRACE"]="1"
    root=stage/"fixture"
    for item in root.iterdir():
        if item.is_dir():item.rmdir()
        else:item.unlink()
    (root/"Folder/sub").mkdir(parents=True)
    (root/"Folder/sub/child.txt").write_bytes(b"folder contents must survive")
    (root/"alpha.txt").write_bytes(b"file contents must survive")
    (root/"alpha.txt").chmod(0o640)
    (root/"halt.txt").write_bytes(b"stop source")
    (root/"Folder/sub").chmod(0o750)
    expected_alpha=(root/"alpha.txt").stat()
    expected_sub=(root/"Folder/sub").stat()
    assert root.stat().st_dev!=second.stat().st_dev
    env["HOME"]=str(second)
    catalog=second/".storage-fixtures";catalog.mkdir(mode=0o700)
    system=catalog/"System";usb=catalog/"USB"
    system.mkdir();usb.mkdir()
    (system/"protected.txt").write_text("protected fixture")
    (usb/".unmounted").touch()
    (usb/"Folder").mkdir()
    (usb/"Folder/original.txt").write_bytes(b"occupied folder")
    (usb/"alpha.txt").write_bytes(b"occupied original file")
    (usb/"alpha copy.txt").write_bytes(b"occupied first suffix")
    (usb/"halt.txt").write_bytes(b"occupied stop target")
    env["VEYRA_FILES_STORAGE_FIXTURE"]=str(catalog)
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
                count=log.read_text().count(marker);cb()
                return wait_log(proc,log,marker,count+1)
            def snap(name):
                if out:
                    time.sleep(.25)
                    snapshot_if_requested(out,name,read_screen(draw_mouse=False))
            def twice(x,y):ptr.click(x,y);ptr.click(x,y)
            def row(n):return (360,127+n*25)
            def locations():
                event(lambda:ptr.click(80,241),"files storage view=locations")
            def open_usb():
                event(lambda:twice(*row(1)),"files storage view=volume readonly=false")
            def home(entries):
                event(lambda:ptr.click(80,111),f"nav depth=0 entries={entries} unavailable=false")
            def copy_from_home(n,key="c"):
                event(lambda:ptr.click(*row(n)),f"selected={n}")
                event(lambda:chord(ptr,key),"files clipboard status=copied" if key=="c" else "files clipboard status=copied")
            def present(name):
                event(lambda:chord(ptr,"v"),"files volume conflict id=")
                snap(name)
            def decision(cb,marker):
                event(cb,marker)
            event(lambda:chord(ptr,"2"),"view=list")
            # Home: Folder, alpha, halt. Copy alpha to USB's already occupied
            # alpha plus first suffix, then Keep Both; originals intact.
            copy_from_home(1)
            locations()
            event(lambda:ptr.click(*row(1)),"selected=1")
            event(lambda:ptr.click(475,428),"files storage result=mounted-writable")
            wait_log(proc,log,"files refresh entries=2 incomplete=false unavailable=false selection=0")
            open_usb()
            present("copy-keep-both-modal")
            decision(lambda:ptr.click(*KEEP),"files volume copy complete=1/1 failure=None")
            assert (usb/"alpha copy 2.txt").read_bytes()==b"file contents must survive"
            assert (root/"alpha.txt").read_bytes()==b"file contents must survive"
            assert (usb/"alpha.txt").read_bytes()==b"occupied original file"
            assert (usb/"alpha copy.txt").read_bytes()==b"occupied first suffix"
            snap("copy-kept-both")
            # Move with Skip: source and destination unchanged, no suffix.
            home(3);copy_from_home(1,"x");locations();open_usb()
            present("move-skip-modal")
            decision(lambda:ptr.click(*SKIP),"files volume move complete=0/1 copied=0 failure=None")
            assert (root/"alpha.txt").exists()
            assert not (usb/"alpha copy 3.txt").exists()
            # Explicit move, same collision, choose Keep Both. Exact metadata.
            home(3);copy_from_home(1,"x");locations();open_usb()
            present("move-keep-both-modal")
            decision(lambda:ptr.click(*KEEP),"files volume move complete=1/1 copied=1 failure=None")
            assert not (root/"alpha.txt").exists()
            new=usb/"alpha copy 3.txt"
            assert new.read_bytes()==b"file contents must survive"
            assert (new.stat().st_mode&0o777,new.stat().st_mtime_ns)==(expected_alpha.st_mode&0o777,expected_alpha.st_mtime_ns)
            assert (usb/"alpha.txt").read_bytes()==b"occupied original file"
            # Folder conflict uses named destination through durable move.
            home(2)
            event(lambda:ptr.click(*row(0)),"selected=0")
            event(lambda:chord(ptr,"x"),"files volume clipboard cut ready")
            locations();open_usb()
            present("folder-keep-both-modal")
            decision(lambda:ptr.click(*KEEP),"files volume move complete=1/1 copied=1 failure=None")
            assert not (root/"Folder").exists()
            assert (usb/"Folder/original.txt").read_bytes()==b"occupied folder"
            assert (usb/"Folder copy/sub/child.txt").read_bytes()==b"folder contents must survive"
            moved_sub=(usb/"Folder copy/sub").stat()
            assert (moved_sub.st_mode&0o777,moved_sub.st_mtime_ns)==(expected_sub.st_mode&0o777,expected_sub.st_mtime_ns)
            # Stop explicitly (Enter must not authorize creating a copy).
            home(1);copy_from_home(0,"x");locations();open_usb()
            present("move-stop-modal")
            decision(lambda:ptr.key("Return"),"files volume move complete=0/1 copied=0 failure=Some(Cancelled)")
            assert (root/"halt.txt").read_bytes()==b"stop source"
            assert (usb/"halt.txt").read_bytes()==b"occupied stop target"
            assert not (usb/"halt copy.txt").exists()
            # Opening the same conflict again and Escape also preserves both.
            present("move-escape-modal")
            decision(lambda:ptr.key("Escape"),"files volume move complete=0/1 copied=0 failure=Some(Cancelled)")
            assert (root/"halt.txt").read_bytes()==b"stop source"
            assert not list(root.glob("Veyra Move Recovery-*"))
            assert not list(usb.glob("Veyra Move Recovery-*"))
            assert (system/"protected.txt").read_text()=="protected fixture"
            snap("final")
            proc.terminate();assert proc.wait(timeout=5)==0
            print(f"PASS volume conflict {theme}: copy keep both, skip, file+folder move keep both, Enter Stop and Escape, exact metadata, original collision untouched",flush=True)
        except Exception as exc:
            raise AssertionError(f"{exc}\n{log.read_text()}") from exc
        finally:
            if ptr:ptr.close()
            if proc.poll() is None:proc.terminate();proc.wait(timeout=5)
            if out:(out/"native.log").write_text(log.read_text())

if __name__=="__main__":
    assert os.environ.get("VEYRA_TEST_XVFB")=="1"
    assert re.fullmatch(r":(?:131|132)(?:\.0)?",os.environ.get("DISPLAY","")), "dedicated virtual display only"
    ap=argparse.ArgumentParser();ap.add_argument("--out",type=Path)
    ap.add_argument("--theme",choices=["light","dark","both"],default="both")
    args=ap.parse_args()
    for theme in ("light","dark") if args.theme=="both" else (args.theme,):
        out=args.out/theme if args.out else None
        if out:out.mkdir(parents=True,exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-conflict-ui-",dir="/tmp") as tmp,tempfile.TemporaryDirectory(prefix="veyra-conflict-volume-",dir="/dev/shm") as second:
            exercise(Path(tmp),Path(second),theme,out)
