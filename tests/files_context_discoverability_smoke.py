#!/usr/bin/env python3
"""Real menu dispatch for scoped search and batch rename; isolated Xvfb only."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_context_smoke import BOUNDS, TRACE, panel_box, rmb
from file_menu_smoke import ROOT, prepare
from file_trash_smoke import startup_wait
from nested_smoke import Pointer
from notes_smoke import chord, keys
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen


def exercise(stage, theme, out):
    env=prepare(stage,theme)
    env.update(VEYRA_WINDOW_MOTION_TRACE="1",XKB_DEFAULT_LAYOUT="us")
    fixture=stage/"home"/"fixture"
    (stage/"fixture").rename(fixture)
    for path in fixture.iterdir():
        path.rmdir() if path.is_dir() else path.unlink()
    (fixture/"nested").mkdir()
    (fixture/"nested"/"deep-needle.txt").write_bytes(b"scoped only")
    (fixture/"alpha-one.txt").write_bytes(b"first fixture")
    (fixture/"alpha-two.txt").write_bytes(b"second fixture")
    env["VEYRA_FILES_START_DIR"]=str(fixture)
    def snapshot():
        return {str(p.relative_to(fixture)):(p.stat().st_ino,p.stat().st_mode,p.read_bytes())
                for p in fixture.rglob("*") if p.is_file()}
    baseline=snapshot()
    log=stage/"native.log"
    ptr=None
    with log.open("w") as stream:
        proc=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-files"],
                              cwd=ROOT,env=env,stdout=stream,stderr=stream)
        try:
            for marker in ("client surface mapped 708x413","window motion settled kind=first-map"):
                startup_wait(proc,log,marker)
            ptr=Pointer();ptr.focus_outer()
            def event(cb,*markers):
                before=log.read_text()
                cb()
                for mark in markers: wait_log(proc,log,mark,before.count(mark)+1)
                return log.read_text()[len(before):]
            def menu(point,kind,offset,action,*marks):
                trace=event(lambda:rmb(ptr,point),TRACE+"open=true")
                assert TRACE+"kind="+kind in trace,trace
                x,y,*_ = panel_box(tuple(map(int,BOUNDS.findall(trace)[-1])))
                picture(f"menu-{kind}-{action}")
                event(lambda:ptr.click(x+48,y+offset),TRACE+"action="+action,*marks)
            def picture(name):
                if out:
                    time.sleep(.2)
                    snapshot_if_requested(out,name,read_screen(draw_mouse=False))

            # Also exercise the new single-entry tags and folder favorite
            # routes. Cancellation must not affect fixture files.
            menu((242,146),"folder",168,"tags","files tags open")
            picture("folder-tags-context")
            ptr.key("Escape")
            menu((242,146),"folder",190,"favorite","files favorites open")
            picture("folder-favorite-context")
            ptr.key("Escape")
            menu((350,146),"file",190,"tags","files tags open")
            picture("file-tags-context")
            ptr.key("Escape")

            # Search is a separate discoverable recursive workflow. Never
            # substitute the historical current-folder text filter.
            menu((733,310),"blank-grid",175,"recursive-search","files recursive search open")
            picture("recursive-context-open")
            keys(ptr,"needle")
            ptr.key("Return")
            wait_log(proc,log,"files recursive search results=1 partial=false")
            picture("recursive-context-result")
            ptr.key("Escape")

            event(lambda:chord(ptr,"2"),"view=list")
            ptr.click(380,152)
            ptr.hold_key("Control_L",1)
            try: event(lambda:ptr.click(380,177),"files selection count=2")
            finally:ptr.hold_key("Control_L",0)
            menu((380,152),"file",69,"batch-rename","files batch rename open")
            picture("batch-context-open")
            # Opening the dialog is intentionally non-mutating; Escape
            # must preserve all names/content/identity.
            ptr.key("Escape")
            assert snapshot()==baseline
        except Exception as exc:
            raise AssertionError(f"{exc}\n{log.read_text()}") from exc
        finally:
            if ptr:ptr.close()
            if proc.poll() is None:proc.terminate();proc.wait(timeout=5)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--theme",choices=("light","dark"),required=True)
    parser.add_argument("--out",type=Path)
    args=parser.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB")=="1"
    if args.out:args.out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-context-actions-") as tmp:
        exercise(Path(tmp),args.theme,args.out)
    print(f"PASS {args.theme}: tags/favorites context, recursive result, group rename modal, fixture unchanged")
