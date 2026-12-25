#!/usr/bin/env python3
"""Inline saved search collections in private Xvfb; no personal source data."""
import argparse
import os
import re
import subprocess
import tempfile
import time
from pathlib import Path
from desktop_smoke import wait_log
from file_menu_smoke import ROOT, prepare
from files_recursive_search_ui_smoke import open_search, FIND
from files_advanced_search_ui_smoke import type_text, replace, fixture_file, FILTERS, MINIMUM, MAXIMUM, AFTER, BEFORE, HIDDEN
from file_trash_smoke import startup_wait
from nested_smoke import Pointer
from notes_smoke import chord
from file_context_smoke import rmb, panel_box
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen

MANAGER_OPEN=(335,424)
MANAGER_EDIT=(479,424)
MANAGER_DELETE=(623,424)
FILTER_SAVE=FILTERS
QUERY_NAME=(310,113)

def smart(ptr):
    ptr.hold_key("Control_L",1);ptr.hold_key("Shift_L",1)
    try:ptr.key("s")
    finally:ptr.hold_key("Shift_L",0);ptr.hold_key("Control_L",0)

def wheel(ptr,down):
    ptr.move(84,350)
    for _ in range(25):
        for press in (1,0):
            ptr.test.XTestFakeButtonEvent(ptr.d,5 if down else 4,press,0)
            ptr.lib.XFlush(ptr.d)
        time.sleep(.03)
    time.sleep(.15)

def exercise(stage,theme,out,sidebar=False):
    env=prepare(stage,theme);env["VEYRA_WINDOW_MOTION_TRACE"]="1"
    home=stage/"fixture";(home/"Локальный пример").rmdir()
    for f in home.glob("*.txt"):f.unlink()
    scope=home/"scope"
    fixture_file(scope/"needle-one.txt",1.5,"2026-01-12T09:00:00")
    fixture_file(scope/"needle-too-big.txt",3,"2026-01-12T09:00:00")
    fixture_file(scope/"different.txt",1.5,"2026-01-12T09:00:00")
    fixture_file(home/"needle-outside.txt",1.5,"2026-01-12T09:00:00")
    fixture_file(scope/".needle-hidden.txt",1.5,"2026-01-12T09:00:00")
    store=stage/"config/veyra-files/smart-folders.v1"
    def payloads():
        return {str(f.relative_to(home)):(f.read_bytes(),f.stat().st_ino,f.stat().st_mtime_ns)
                for f in home.rglob("*") if f.is_file()}
    baseline=payloads();log=stage/"native.log";stream=proc=ptr=None
    def start():
        nonlocal stream,proc,ptr
        stream=log.open("w")
        proc=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-files"],
            cwd=ROOT,stdout=stream,stderr=stream,env=env)
        startup_wait(proc,log,"client surface mapped 708x413")
        startup_wait(proc,log,"window motion settled kind=first-map")
        ptr=Pointer();ptr.focus_outer()
    def stop():
        nonlocal stream,proc,ptr
        if ptr:ptr.close();ptr=None
        if proc and proc.poll() is None:proc.terminate();assert proc.wait(timeout=5)==0
        proc=None
        if stream:stream.close();stream=None
    def event(action,*markers):
        previous=log.read_text()
        action()
        for m in markers:wait_log(proc,log,m,previous.count(m)+1)
        return log.read_text()[len(previous):]
    def back():
        ptr.hold_key("Alt_L",1)
        try:ptr.key("Left")
        finally:ptr.hold_key("Alt_L",0)
    def forward():
        ptr.hold_key("Alt_L",1)
        try:ptr.key("Right")
        finally:ptr.hold_key("Alt_L",0)
    def wait_long(marker,count,seconds=12):
        until=time.monotonic()+seconds
        while time.monotonic()<until:
            assert proc.poll() is None
            text=log.read_text()
            if text.count(marker)>=count:return text
            time.sleep(.05)
        raise AssertionError(f"did not see live result {marker!r}:\n{log.read_text()}")
    def reveal_menu(point):
        trace=event(lambda:rmb(ptr,point),"files context menu kind=collection","files context menu open=true")
        m=re.search(r"files context menu bounds (\d+),(\d+) (\d+)x(\d+)",trace)
        assert m,trace
        x,y,w,h=panel_box(tuple(map(int,m.groups())))
        return (x+50,y+69)
    def snap(name):
        if out:
            time.sleep(.2)
            snapshot_if_requested(out,name,read_screen(draw_mouse=False))
    try:
        start()
        event(lambda:(ptr.click(242,146),ptr.click(242,146)),"nav depth=1")
        event(lambda:open_search(ptr),"files recursive search open")
        type_text(ptr,"needle")
        replace(ptr,MINIMUM,"","1")
        event(lambda:ptr.click(*FILTERS),"files recursive search filters open")
        replace(ptr,MAXIMUM,"","2")
        replace(ptr,AFTER,"","2026-01-12")
        replace(ptr,BEFORE,"","2026-01-12")
        ptr.click(*HIDDEN)
        snap("filters")
        event(lambda:ptr.click(*FILTER_SAVE),"files smart save open")
        type_text(ptr,"needles")
        snap("named-query")
        event(lambda:ptr.key("Return"),"files smart saved","files smart manager open")
        assert store.is_file() and store.stat().st_mode&0o777==0o600
        assert store.read_bytes().startswith(b"VEYRA-SMART-1\0")
        snap("manager")
        trace=event(lambda:ptr.click(*MANAGER_OPEN),"files smart open","files smart collection results=2 partial=false")
        assert "files recursive search results=" not in trace,trace
        snap("inline-two-results")
        assert payloads()==baseline
        event(lambda:chord(ptr,"2"),"view=list")
        # A result is not a real directory mutation target. Hold the read-only
        # context menu while replacing the originally observed file. The
        # collection must refuse stale reveal (not open replacement by name).
        point=reveal_menu((330,152))
        original=scope/"needle-one.txt"
        (scope/"needle-one.txt").rename(scope/"unmatched-original.txt")
        fixture_file(original,1.5,"2026-01-12T09:00:00")
        trace=event(lambda:ptr.click(*point),"files collection action refused")
        assert "files collection action revealed" not in trace,trace
        snap("inline-stale-refused")
        # A new file appears without reopening/navigating/typing or F5.
        marker="files smart collection results=3 partial=false"
        old_count=log.read_text().count(marker)
        fixture_file(scope/"needle-new.txt",1.5,"2026-01-12T09:00:00")
        with_new=payloads()
        wait_long(marker,old_count+1)
        snap("inline-live-three")
        event(lambda:chord(ptr,"a"),"files selection count=3")
        chord(ptr,"x");ptr.key("Delete");ptr.key("F2")
        time.sleep(.2)
        assert payloads()==with_new
        # Restore a single row, reveal its exact original home and then use
        # real history back/forward, which runs the saved query afresh.
        ptr.click(650,280)
        point=reveal_menu((330,127))
        event(lambda:ptr.click(*point),"files collection action revealed")
        event(back,"files smart collection results=3 partial=false")
        event(back,"nav depth=1")
        event(forward,"files smart collection results=3 partial=false")
        snap("inline-history-forward")
        stop()
        log=stage/"restart.log";start()
        if sidebar:
            snap("sidebar-persisted")
            event(lambda:ptr.click(80,213),"files smart open","files smart collection results=3 partial=false")
        else:
            event(lambda:smart(ptr),"files smart manager open")
            event(lambda:ptr.click(*MANAGER_OPEN),"files smart open","files smart collection results=3 partial=false")
        snap("restarted-fresh-three")
        # Duplicate the virtual location into another tab, then navigate it
        # away. Returning to tab 1 must restore the collection and not reuse
        # the ordinary directory's listing.
        event(lambda:chord(ptr,"t"),"files tab active=2 total=2","files smart collection results=3 partial=false")
        event(lambda:ptr.click(80,112),"nav depth=0")
        event(lambda:chord(ptr,"Tab"),"files tab active=1 total=2","files smart collection results=3 partial=false")
        event(lambda:chord(ptr,"Tab"),"files tab active=2 total=2")
        event(lambda:chord(ptr,"w"),"files tab active=1 total=1","files smart collection results=3 partial=false")
        snap("inline-tab-restored")
        event(lambda:smart(ptr),"files smart manager open")
        event(lambda:ptr.click(*MANAGER_EDIT),"files smart edit")
        replace(ptr,QUERY_NAME,"needle","different")
        event(lambda:smart(ptr),"files smart save open")
        event(lambda:ptr.key("Return"),"files smart saved","files smart manager open")
        event(lambda:ptr.click(*MANAGER_OPEN),"files smart open","files smart collection results=1 partial=false")
        snap("edited-fresh-one")
        assert payloads()==with_new
        # Leave the scope before replacing its directory with a different inode.
        event(lambda:ptr.click(80,112),"nav depth=0")
        old=home/"former-scope";scope.rename(old);scope.mkdir()
        fixture_file(scope/"different.txt",1.5,"2026-01-12T09:00:00")
        after_replacement=payloads()
        event(lambda:smart(ptr),"files smart manager open")
        trace=event(lambda:ptr.click(*MANAGER_OPEN),"files smart refused")
        assert "nav depth=1" not in trace and "files smart collection results=" not in trace
        snap("stale-refused")
        event(lambda:ptr.click(*MANAGER_DELETE),"files smart removed","files smart manager open")
        snap("removed-query")
        assert payloads()==after_replacement
        print(f"PASS Smart folders {theme}: inline fresh query, stale row refusal, auto-updated results, history, tabs, restart, edit, stale scope refusal, delete query only",flush=True)
    except Exception as exc:
        raise AssertionError(f"{exc}\n{log.read_text()}") from exc
    finally:
        stop()
        if out:
            for name in ("native.log","restart.log"):
                if (stage/name).exists(): (out/name).write_text((stage/name).read_text())

if __name__=="__main__":
    assert os.environ.get("VEYRA_TEST_XVFB")=="1"
    assert re.fullmatch(r":(?:140|141)(?:\.0)?",os.environ.get("DISPLAY","")), "dedicated virtual display only"
    ap=argparse.ArgumentParser();ap.add_argument("--out",type=Path);ap.add_argument("--theme",choices=["light","dark","both"],default="both");ap.add_argument("--sidebar",action="store_true");args=ap.parse_args()
    for theme in ("light","dark") if args.theme=="both" else (args.theme,):
        out=args.out/theme if args.out else None
        if out:out.mkdir(parents=True,exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-smart-folders-") as tmp:exercise(Path(tmp),theme,out,args.sidebar)
