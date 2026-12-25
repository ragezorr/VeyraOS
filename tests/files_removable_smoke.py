#!/usr/bin/env python3
"""Full UI action cycle against explicitly labelled disposable volume fixtures.
No contact with the physical host's UDisks or block devices."""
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

def exercise(stage, theme, out):
    env=prepare(stage,theme)
    env["VEYRA_WINDOW_MOTION_TRACE"]="1"
    catalog=stage/"home"/".storage-fixtures"
    catalog.mkdir(mode=0o700)
    system=catalog/"System"
    usb=catalog/"USB"
    system.mkdir(); usb.mkdir()
    (system/"system.txt").write_text("protected system fixture")
    (usb/"data.txt").write_text("do not change contents")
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
                n=log.read_text().count(marker)
                cb()
                return wait_log(proc,log,marker,n+1)
            def snap(name):
                if out:
                    time.sleep(.2)
                    snapshot_if_requested(out,name,read_screen(draw_mouse=False))
            event(lambda:chord(ptr,"2"),"view=list")
            event(lambda:ptr.click(80,241),"files storage view=locations readonly=true entries=2")
            # Selecting the system row exposes no destructive controls.
            event(lambda:ptr.click(350,127),"selected=0")
            snap("protected-system")
            n=log.read_text().count("files storage action=")
            ptr.click(680,430)
            time.sleep(.3)
            assert log.read_text().count("files storage action=")==n
            # Selected mounted USB has only Unmount.
            event(lambda:ptr.click(350,152),"selected=1")
            snap("usb-mounted")
            event(lambda:ptr.click(680,428),"files storage result=unmounted")
            assert (usb/".unmounted").is_file()
            snap("unmounted")
            # On an unmounted volume Mount and Eject appear separately.
            event(lambda:ptr.click(350,152),"selected=1")
            snap("usb-unmounted-controls")
            event(lambda:ptr.click(580,428),"files storage result=mounted")
            assert not (usb/".unmounted").exists()
            snap("mounted")
            # Real file contents survive every fixture action. Open USB,
            # then return to Computer and explicitly unmount+eject.
            def twice():ptr.click(350,152);ptr.click(350,152)
            event(twice,"files storage view=volume readonly=true entries=1")
            event(lambda:ptr.click(80,241),"files storage view=locations readonly=true entries=2")
            event(lambda:ptr.click(350,152),"selected=1")
            event(lambda:ptr.click(680,428),"files storage result=unmounted")
            (usb/"data.txt").stat()
            event(lambda:ptr.click(350,152),"selected=1")
            event(lambda:ptr.click(680,428),"files storage result=ejected")
            wait_log(proc,log,"files refresh entries=1 incomplete=false unavailable=false selection=0")
            snap("ejected")
            assert (usb/".ejected").is_file()
            assert (usb/"data.txt").read_text()=="do not change contents"
            assert (system/"system.txt").read_text()=="protected system fixture"
            assert not (system/".unmounted").exists() and not (system/".ejected").exists()
            proc.terminate();assert proc.wait(timeout=5)==0
            print(f"PASS removable actions {theme}: system protected, fixture unmount/mount/eject, state observed, original files unchanged",flush=True)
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
        with tempfile.TemporaryDirectory(prefix="veyra-removable-") as tmp:
            exercise(Path(tmp),theme,out)
