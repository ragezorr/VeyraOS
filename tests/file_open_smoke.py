#!/usr/bin/env python3
"""Actual Files Open with GIO and harmless isolated local associations, inside Xvfb."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess as process
import tempfile
import time
import zipfile

from desktop_smoke import wait_log
from file_context_smoke import PARK, panel_box, rmb, tree_snapshot
from file_menu_smoke import ROOT, prepare, wait_frame
from file_trash_smoke import startup_wait
from files_smoke import fixture_png
from nested_smoke import Pointer
from notes_smoke import chord, keys
from notification_banner_smoke import changes, snapshot_if_requested
from settings_smoke import read_screen

MENU = "files context menu "
OPEN = "files open status="
BOUNDS = re.compile(MENU + r"bounds (\d+),(\d+) (\d+)x(\d+)")
TEXT = "-Документ с пробелом.txt"
PNG = "02 — Needle.PNG"
PDF = "03 — Справка с пробелом.pdf"
ZIP = "04 — Без приложения.zip"
SCRIPT = "05 — Не запускать.sh"
DESKTOP = "06 — Не запускать.desktop"
TEXT_POINT = (350, 146)
PNG_POINT = (457, 146)
PDF_POINT = (565, 146)
ZIP_POINT = (673, 146)
SCRIPT_POINT = (242, 258)
DESKTOP_POINT = (350, 258)
FOOTER = (179, 429, 735, 446)


def disposable_associations(stage, env):
    applications = stage / "data/applications"
    applications.mkdir()
    shared = stage / "empty-data-dirs"
    shared.mkdir()
    (shared / "mime").symlink_to("/usr/share/mime", target_is_directory=True)
    config = stage / "empty-config-dirs"
    config.mkdir()
    recorder = stage / "record.py"
    calls = stage / "recorder.jsonl"
    recorder.write_text(
        "import json, os, sys, time\n"
        "line = (json.dumps(sys.argv[1:], ensure_ascii=True) + '\\n').encode()\n"
        "fd = os.open(os.environ['VEYRA_OPEN_TEST_RECORD'], os.O_APPEND|os.O_CREAT|os.O_WRONLY, 0o600)\n"
        "os.write(fd, line)\n"
        "os.close(fd)\n"
        "time.sleep(.7)\n", encoding="utf-8")
    desktop_id = "local.Veyra.TestOpen.desktop"
    (applications / desktop_id).write_text(
        "[Desktop Entry]\nType=Application\nName=Veyra Test Open\n"
        f"Exec=/usr/bin/python3 {recorder} %f\n"
        "Terminal=false\nDBusActivatable=false\n"
        "MimeType=text/plain;image/png;application/pdf;\n", encoding="utf-8")
    associations = stage / "config/mimeapps.list"
    associations.write_text(
        "[Default Applications]\n" +
        "".join(f"{mime}={desktop_id};\n" for mime in ("text/plain","image/png","application/pdf")),
        encoding="utf-8")
    env.update(
        XDG_DATA_DIRS=str(shared), XDG_CONFIG_DIRS=str(config),
        XDG_CURRENT_DESKTOP="Veyra", GIO_USE_VFS="local",
        VEYRA_OPEN_TEST_RECORD=str(calls), VEYRA_FILES_TRACE="1",
        LC_ALL="C",
    )
    for key in ("DBUS_SESSION_BUS_ADDRESS", "GIO_EXTRA_MODULES", "GSETTINGS_SCHEMA_DIR"):
        env.pop(key, None)
    for mime in ("text/plain", "image/png", "application/pdf"):
        detected=process.check_output(["/usr/bin/gio","mime",mime],env=env,text=True,timeout=4)
        assert detected.splitlines()[0].endswith(desktop_id), detected
    missing=process.check_output(["/usr/bin/gio","mime","application/zip"],env=env,text=True,timeout=4)
    assert "No default applications" in missing, missing
    return calls, associations


def work(stage, theme, output):
    env=prepare(stage,theme)
    env["VEYRA_WINDOW_MOTION_TRACE"]="1"
    calls, associations=disposable_associations(stage,env)
    initial_mimeapps=associations.read_bytes()
    root=stage/"fixture"
    for p in root.glob("*.txt"):
        p.unlink()
    (root/TEXT).write_text("Test text. Do not modify.\n",encoding="utf-8")
    (root/PNG).write_bytes(fixture_png())
    (root/PDF).write_bytes(b"%PDF-1.4\n% Disposable fixture\n%%EOF\n")
    with zipfile.ZipFile(root/ZIP,"w") as archive:
        archive.writestr("probe.txt","Unassociated fixture.")
    (root/SCRIPT).write_text("#!/bin/sh\nexit 64\n",encoding="utf-8")
    (root/SCRIPT).chmod(0o700)
    (root/DESKTOP).write_text("[Desktop Entry]\nType=Application\nName=Refuse\nExec=/usr/bin/false\n")
    initial=tree_snapshot(root)
    log=stage/"nested.log"
    with log.open("w") as target:
        proc=process.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-files"],
                           cwd=ROOT,env=env,stdout=target,stderr=target,text=True)
        ptr=None
        try:
            startup_wait(proc,log,"client surface mapped 708x413")
            startup_wait(proc,log,"window motion settled kind=first-map")
            ptr=Pointer()
            ptr.focus_outer()

            def event(callback,token):
                n=log.read_text().count(token)
                callback()
                return wait_log(proc,log,token,n+1)

            def matches(name,n):
                deadline=time.monotonic()+5
                while time.monotonic()<deadline:
                    raw=calls.read_text() if calls.exists() else ""
                    rows=[json.loads(line) for line in raw.splitlines()]
                    if len(rows)>=n:
                        assert len(rows)==n and rows[-1]==[str(root/name)], (name,rows)
                        return
                    time.sleep(.035)
                raise AssertionError("Configured fixture handler failed to receive exact path")

            def context(point):
                trace=event(lambda:rmb(ptr,point),MENU+"open=true")
                bounds=tuple(map(int, BOUNDS.findall(trace)[-1]))
                (x,y,_,_)=panel_box(bounds)
                return x+45,y+16

            def twice(point):
                ptr.move(*point)
                for down in (1,0,1,0):
                    ptr.test.XTestFakeButtonEvent(ptr.d,1,down,0)
                ptr.lib.XFlush(ptr.d)

            def open_context(point, expected):
                p=context(point)
                event(lambda:ptr.click(*p),OPEN+expected)

            def snapshot(name, frame):
                if output:
                    snapshot_if_requested(output,name,frame)

            # Right click and same-row release deliver an exact argv (including
            # leading dash in basename, non-ASCII, and spaces), only once.
            open_context(TEXT_POINT,"opened")
            matches(TEXT,1)
            # A double click uses the same backend.
            event(lambda:twice(PDF_POINT),OPEN+"opened")
            matches(PDF,2)

            # Filtered visible index 0 must resolve the captured nonzero model
            # row. Context activation still passes the complete unaltered path.
            event(lambda:chord(ptr,"f"),"search=active")
            keys(ptr," needle ")
            open_context((242,146),"opened")
            matches(PNG,3)
            ptr.key("Escape")

            # A live application checkbox update while an external handler
            # sleeps is not blocked by the file open workflow.
            event(lambda:twice(TEXT_POINT),MENU.replace("context menu ","double-click ")+"action=file-open")
            event(lambda:chord(ptr,"2"),"view=list")
            matches(TEXT,4)
            event(lambda:chord(ptr,"1"),"view=grid")

            # Unassociated is a quiet inline message, not generic fallback.
            ptr.move(*PARK)
            time.sleep(.2)
            baseline=read_screen(draw_mouse=False)
            open_context(ZIP_POINT,"no-handler")
            no_handler=wait_frame(lambda frame:changes(frame,baseline,FOOTER)>70,
                                  "no-handler trace did not produce visible footer feedback")
            snapshot("no-handler",no_handler)

            for point in (SCRIPT_POINT,DESKTOP_POINT):
                open_context(point,"refused")
            assert len(calls.read_text().splitlines())==4,"unsupported/launchable files dispatched"
            assert "details=" not in log.read_text() and "quicklook=" not in log.read_text()
            assert tree_snapshot(root)==initial,"opening files amended the fixture tree"
            assert associations.read_bytes()==initial_mimeapps,"opening mutated association data"
            proc.terminate()
            assert proc.wait(timeout=5)==0
        except Exception as exc:
            raise AssertionError(f"{exc}\nOpen trace:\n{log.read_text()}") from exc
        finally:
            if ptr:
                ptr.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)
            if output:
                (output/"trace.log").write_text(log.read_text())


def main():
    arg=argparse.ArgumentParser(description=__doc__)
    arg.add_argument("--theme", choices=("light","dark"), action="append")
    arg.add_argument("--out", type=Path)
    args=arg.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB")=="1","requires isolated Xvfb"
    for theme in args.theme or ("light","dark"):
        out=args.out/theme if args.out else None
        if out:
            out.mkdir(parents=True,exist_ok=False)
        with tempfile.TemporaryDirectory(prefix=f"veyra-file-open-{theme}-") as directory:
            work(Path(directory),theme,out)
        print(f"PASS Files Open {theme}: actual XDG handler, exact argv via RMB/double-click/filter, no-handler/refusal, no writes",flush=True)


if __name__=="__main__":
    main()
