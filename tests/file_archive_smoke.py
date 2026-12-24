#!/usr/bin/env python3
"""Real Quick Look and explicit ZIP extraction; only private Xvfb and disposable HOME."""
import argparse
from pathlib import Path
import subprocess
import tempfile
import time
from zipfile import ZIP_DEFLATED, ZIP_STORED, ZipFile

from desktop_smoke import wait_log
from dock_stateful_live_smoke import safe_authentication
from file_menu_smoke import ROOT, prepare
from file_trash_smoke import startup_wait
from nested_smoke import Pointer
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen


def run(stage,theme,out):
    env=prepare(stage,theme)
    env["VEYRA_WINDOW_MOTION_TRACE"] = "1"
    env["VEYRA_REDUCE_MOTION"] = "0"
    root=Path(env["HOME"])/"zip-fixture";root.mkdir(mode=0o700)
    env.update(VEYRA_FILES_START_DIR=str(root),VEYRA_FILES_TRACE="1")
    archive=root/"Черновик.zip"
    with ZipFile(archive,"w") as z:
        z.writestr("Каталог/readme.txt","Только для проверки\n".encode(),compress_type=ZIP_DEFLATED)
        z.writestr("empty/",b"",compress_type=ZIP_STORED)
        for i in range(10):
            z.writestr(f"note-{i}.txt", f"sample {i}".encode(),compress_type=ZIP_STORED)
    original=archive.read_bytes()
    first=(242,146); second=(350,146); button=(624,137)
    path=stage/"native.log"
    with path.open("w") as log:
        p=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-files"],env=env,cwd=ROOT,stdout=log,stderr=log)
        ptr=None
        try:
            startup_wait(p,path,"client surface mapped 708x413")
            startup_wait(p,path,"window motion settled kind=first-map")
            ptr=Pointer();ptr.focus_outer()
            def event(fn,token):
                before=path.read_text().count(token);fn();return wait_log(p,path,token,before+1)
            def preview(pos):
                ptr.click(*pos)
                event(lambda:ptr.key("space"),"quicklook=archive")
            preview(first)
            assert list(root.iterdir())==[archive]  # listing alone publishes/creates nothing
            ptr.key("End");ptr.key("Home")
            if out:
                time.sleep(.2);snapshot_if_requested(out,"zip-preview",read_screen(draw_mouse=False))
            ptr.key("Escape")
            assert list(root.iterdir())==[archive]
            preview(first)
            event(lambda:ptr.click(*button),"files mutation status=extracted")
            extracted=root/"Черновик"
            assert (extracted/"Каталог"/"readme.txt").read_text()=="Только для проверки\n"
            assert (extracted/"empty").is_dir() and list((extracted/"empty").iterdir())==[]
            assert (extracted/"note-9.txt").read_bytes()==b"sample 9"
            assert (extracted/"note-9.txt").stat().st_mode&0o777==0o600 and extracted.stat().st_mode&0o777==0o700
            assert archive.read_bytes()==original
            sentinel=extracted/"note-0.txt";sentinel.write_bytes(b"private existing fixture")
            before=sentinel.stat().st_ino
            preview(second)
            event(lambda:ptr.click(*button),"files mutation status=archive-exists")
            assert sentinel.read_bytes()==b"private existing fixture" and sentinel.stat().st_ino==before
        except Exception as err:
            raise AssertionError(f"{err}\n{path.read_text()}") from err
        finally:
            if ptr:ptr.close()
            if p.poll() is None:p.terminate();p.wait(timeout=8)
            if out:(out/"native.log").write_text(path.read_text())

def main():
    p=argparse.ArgumentParser();p.add_argument("--out",type=Path);args=p.parse_args()
    safe_authentication()
    for theme in ("light","dark"):
        out=args.out/theme if args.out else None
        if out:out.mkdir(parents=True,exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-private-zip-") as tmp:run(Path(tmp),theme,out)
        print(f"PASS Files ZIP {theme}: listing, dismiss without write, explicit extraction, contents, empty folder and no overwrite",flush=True)
if __name__=="__main__":main()
