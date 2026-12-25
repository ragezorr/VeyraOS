#!/usr/bin/env python3
"""Native Finder advanced filters in private Xvfb; all payloads disposable."""
import argparse
import datetime as dt
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_context_smoke import PARK, tree_snapshot
from file_menu_smoke import ROOT, prepare, wait_frame
from files_recursive_search_ui_smoke import open_search, FIND, REVEAL
from nested_smoke import Pointer
from notification_banner_smoke import changes, snapshot_if_requested
from settings_smoke import read_screen

FILTERS=(145,424)
MINIMUM=(315,184)
MAXIMUM=(220,113)
HIDDEN=(520,113)
AFTER=(220,151)
BEFORE=(520,151)
FIRST_RESULT=(300,228)

def type_text(ptr,text):
    for ch in text:
        ptr.key("minus" if ch=="-" else "space" if ch==" " else ch)

def replace(ptr,point,old,new):
    ptr.click(*point)
    for _ in old:ptr.key("BackSpace")
    type_text(ptr,new)

def fixture_file(path,mib,stamp):
    path.parent.mkdir(parents=True,exist_ok=True)
    with path.open("wb") as f:f.truncate(int(mib*1024*1024))
    seconds=dt.datetime.fromisoformat(stamp).replace(tzinfo=dt.timezone.utc).timestamp()
    os.utime(path,(seconds,seconds))

def exercise(stage,theme,out):
    env=prepare(stage,theme)
    env["VEYRA_WINDOW_MOTION_TRACE"]="1"
    root=stage/"fixture"
    for path in root.glob("*.txt"):path.unlink()
    (root/"Локальный пример").rmdir()
    scope=root/"scope"
    fixture_file(scope/"one"/"needle-mid.txt",1.5,"2026-01-12T00:00:00")
    fixture_file(scope/"one"/".needle-secret.txt",1.5,"2026-01-12T23:59:59")
    fixture_file(scope/"two"/"needle-large.txt",3,"2026-01-12T12:00:00")
    fixture_file(scope/"one"/"needle-old.txt",1.5,"2026-01-11T23:59:59")
    fixture_file(scope/"one"/"needle-future.txt",1.5,"2026-01-13T00:00:00")
    fixture_file(root/"needle-outside.txt",1.5,"2026-01-12T12:00:00")
    initial=tree_snapshot(root)
    log=stage/"native.log"
    with log.open("w") as stream:
        proc=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-files"],cwd=ROOT,env=env,stdout=stream,stderr=stream,text=True)
        ptr=None
        try:
            trace=wait_log(proc,log,"desktop frame ready 1000x670")
            socket=Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$",trace,re.M)[1])
            wait_log(proc,log,"client surface mapped 708x413")
            wait_log(proc,log,"window motion settled kind=first-map")
            ptr=Pointer();ptr.focus_outer()
            def event(callback,marker):
                previous=log.read_text().count(marker);callback()
                return wait_log(proc,log,marker,previous+1)
            def frame(label):
                ptr.move(*PARK);time.sleep(.15)
                result=read_screen(draw_mouse=False)
                snapshot_if_requested(out,label,result)
                return result
            ptr.click(242,146);ptr.click(242,146)
            wait_log(proc,log,"nav depth=1 entries=2 unavailable=false")
            event(lambda:open_search(ptr),"files recursive search open")
            type_text(ptr,"needle")
            replace(ptr,MINIMUM,"","1")
            event(lambda:ptr.click(*FIND),"files recursive search results=4 partial=false")
            basic=frame("basic-results")
            event(lambda:ptr.click(*FILTERS),"files recursive search filters open")
            advanced=wait_frame(lambda f:changes(f,basic,(100,90,675,350))>4000,"advanced panel not painted")
            snapshot_if_requested(out,"advanced-open",advanced)
            # Max < min is rejected without running query.
            replace(ptr,MAXIMUM,"","0")
            event(lambda:ptr.click(*FIND),"files recursive search filters invalid")
            frame("invalid-size")
            replace(ptr,MAXIMUM,"0","2")
            replace(ptr,AFTER,"","2026-02-30")
            replace(ptr,BEFORE,"","2026-01-12")
            event(lambda:ptr.click(*FIND),"files recursive search filters invalid")
            frame("invalid-date")
            replace(ptr,AFTER,"2026-02-30","2026-01-12")
            # Keyboard tab cycles and Space toggles hidden. Click focuses/toggles
            # once; Space toggles it back; a second Space includes hidden.
            ptr.click(*HIDDEN)
            ptr.key("space")
            ptr.key("space")
            frame("advanced-complete")
            event(lambda:ptr.click(*FIND),"files recursive search filters applied=true count=4")
            # Previous results are invalidated: the old reveal button does not navigate.
            offset=len(log.read_text());ptr.click(*REVEAL);time.sleep(.25)
            assert "files recursive search revealed" not in log.read_text()[offset:]
            event(lambda:ptr.click(*FIND),"files recursive search results=2 partial=false")
            frame("hidden-and-visible")
            # Verify preexisting typed values persist on re-opening. Esc cancels
            # changed advanced inputs; then apply hidden off and reveal exact one.
            event(lambda:ptr.click(*FILTERS),"files recursive search filters open")
            ptr.click(*HIDDEN)
            event(lambda:ptr.key("Escape"),"files recursive search filters applied=false count=4")
            event(lambda:ptr.click(*FIND),"files recursive search results=2 partial=false")
            event(lambda:ptr.click(*FILTERS),"files recursive search filters open")
            ptr.click(*HIDDEN)
            event(lambda:ptr.click(*FIND),"files recursive search filters applied=true count=3")
            event(lambda:ptr.click(*FIND),"files recursive search results=1 partial=false")
            frame("visible-only")
            ptr.click(*FIRST_RESULT)
            event(lambda:ptr.click(*REVEAL),"files recursive search revealed")
            assert "nav depth=2 entries=3 unavailable=false" in log.read_text()
            frame("revealed")
            # A second search reveals an exact hidden basename on explicit
            # request; other dot names remain excluded from the normal listing.
            event(lambda:open_search(ptr),"files recursive search open")
            type_text(ptr,"secret")
            event(lambda:ptr.click(*FILTERS),"files recursive search filters open")
            ptr.click(*HIDDEN)
            event(lambda:ptr.click(*FIND),"files recursive search filters applied=true count=1")
            event(lambda:ptr.click(*FIND),"files recursive search results=1 partial=false")
            ptr.click(*FIRST_RESULT)
            offset=len(log.read_text())
            event(lambda:ptr.click(*REVEAL),"files recursive search revealed")
            assert "files inline selected=0" in log.read_text()[offset:],"hidden hit not precisely selected"
            frame("hidden-revealed")
            assert tree_snapshot(root)==initial,"search changed fixture"
            proc.terminate();assert proc.wait(timeout=5)==0 and not socket.parent.exists()
        except Exception:
            print(log.read_text());raise
        finally:
            if ptr:ptr.close()
            if proc.poll() is None:proc.terminate();proc.wait(timeout=5)
            if out:(out/"native.log").write_text(log.read_text())

if __name__=="__main__":
    ap=argparse.ArgumentParser();ap.add_argument("--theme",choices=("light","dark"),required=True);ap.add_argument("--out",type=Path);args=ap.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB")=="1"
    if args.out:args.out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-advanced-search-ui-") as temp:exercise(Path(temp),args.theme,args.out)
    print(f"PASS advanced search {args.theme}: max/min MiB, inclusive UTC date boundaries, hidden toggle, validation, exact reveal, no mutation")
