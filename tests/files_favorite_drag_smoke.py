#!/usr/bin/env python3
"""Real nested Files sidebar pin/reorder, persistence, cancel and no file mutation."""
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
from settings_smoke import read_screen, pixel

ROW = 24
COL = 83
LINE = (43,117,239)

def exercise(stage, theme, out, top):
    env = prepare(stage, theme)
    env.update(VEYRA_WINDOW_MOTION_TRACE="1", VEYRA_REDUCE_MOTION="0", XKB_DEFAULT_LAYOUT="us")
    root = stage/"fixture"
    for p in root.iterdir():
        if p.is_dir(): p.rmdir()
        else:p.unlink()
    for name in "ABCDEFGH":
        folder=root/name
        folder.mkdir()
        (folder/"child.txt").write_bytes((name+" unchanged").encode())
    (root/"Z.txt").write_bytes(b"ordinary file should not become a pin")
    state=lambda:{str(p.relative_to(root)):(p.stat().st_ino,p.stat().st_mtime_ns,p.stat().st_mode,p.read_bytes() if p.is_file() else None)
                       for p in root.rglob("*")}
    old=state()
    store=stage/"config/veyra-files/favorites.v1"
    stream=proc=ptr=None
    log=stage/"native.log"

    def start():
        nonlocal stream,proc,ptr
        stream=log.open("w")
        proc=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-files"],
            cwd=ROOT,env=env,stdout=stream,stderr=stream)
        for mark in ("desktop frame ready 1000x670","client surface mapped 708x413","ready=708x413","window motion settled kind=first-map"):
            startup_wait(proc,log,mark)
        ptr=Pointer();ptr.focus_outer()

    def stop():
        nonlocal stream,proc,ptr
        if ptr:ptr.close();ptr=None
        if proc:
            if proc.poll() is None:proc.terminate();assert proc.wait(timeout=5)==0
            proc=None
        if stream:stream.close();stream=None

    def event(action,*marks):
        before=log.read_text()
        action()
        for mark in marks:wait_log(proc,log,mark,before.count(mark)+1)

    def records():
        assert store.stat().st_mode&0o7777==0o600
        lines=store.read_text().splitlines()
        assert lines[0]=="VEYRA-FILES-FAVORITES-1"
        return [os.fsdecode(bytes.fromhex(v.split()[0])) for v in lines[2:]]

    def snap(label, line_y=None):
        time.sleep(.25)
        frame=read_screen(draw_mouse=False)
        if line_y is not None:
            assert any(sum(pixel(frame,x,y)==LINE for x in range(45,165))>=75
                       for y in range(line_y-3,line_y+4)), f"no insertion line near {line_y}"
        if out:snapshot_if_requested(out,label,frame)

    def drag(start_at,target,mark,shot=None,line_y=None):
        ptr.move(*start_at);ptr.button(1)
        ptr.move(start_at[0]+12,start_at[1]+1)
        ptr.move(*target)
        if shot:snap(shot,line_y)
        if mark:event(lambda:ptr.button(0),mark)
        else:ptr.button(0);time.sleep(.15)

    try:
        start();event(lambda:chord(ptr,"2"),"view=list")
        # top is the first bookmark row center in global X11 coordinates.
        # Drop into the top half or just above/below a pin to target exact gaps.
        drag((380,152),(COL,top-11),"files favorite drag-pin outcome=Ok(())",
            "pin-b-gesture",top-13)
        assert records()==["B"]
        drag((380,127),(COL,top-6),"files favorite drag-pin outcome=Ok(())",
            "pin-a-before-b",top-13)
        assert records()==["A","B"]
        drag((380,177),(COL,top+2*ROW-11),"files favorite drag-pin outcome=Ok(())",
            "pin-c-after-b",top+2*ROW-13)
        assert records()==["A","B","C"]
        # Sidebar row reorder in each direction, no underlying folder move.
        nav_before=log.read_text().count("nav depth=1")
        drag((COL,top+2*ROW),(COL,top-6),"files favorite drag-reorder outcome=Ok(())",
            "reorder-c-to-first",top-13)
        assert records()==["C","A","B"]
        drag((COL,top),(COL,top+3*ROW-11),"files favorite drag-reorder outcome=Ok(())",
            "reorder-c-to-last",top+3*ROW-13)
        assert records()==["A","B","C"]
        # Dragging an already-pinned folder from content reorders, no duplicate.
        drag((380,152),(COL,top-6),"files favorite drag-pin outcome=Ok(())",
            "existing-b-to-first",top-13)
        assert records()==["B","A","C"]
        before=store.read_bytes()
        # A canceled reorder neither opens the row nor changes the store.
        ptr.move(COL,top);ptr.button(1);ptr.move(COL+12,top+1);ptr.move(COL,top+3*ROW-11)
        snap("cancel-reorder-line",top+3*ROW-13)
        event(lambda:ptr.key("Escape"),"files favorite drag cancelled")
        ptr.button(0)
        assert store.read_bytes()==before
        # Sidebar drag into content is cancelled; regular file dropped onto the
        # bookmark area cannot be pinned or moved.
        drag((COL,top),(380,327),None)
        drag((380,327),(COL,top),None)
        assert store.read_bytes()==before
        assert log.read_text().count("nav depth=1")==nav_before
        assert "files drag result" not in log.read_text()
        assert state()==old
        snap("reordered-sidebar")

        # More pins than fit the sidebar: wheel during a real held drag,
        # ensure each scrolled gap is absolute and never a hidden row target.
        offset=0.0
        def wheel_down():
            for down in (1,0):ptr.test.XTestFakeButtonEvent(ptr.d,5,down,0)
            ptr.lib.XFlush(ptr.d);time.sleep(.17)
        def scroll_drag_to(gap):
            nonlocal offset
            # Favorites now comes before Locations, so eight pins often
            # fit; deliberately exercise wheel during the held gesture.
            if gap>=6 and offset==0.:
                ptr.move(COL,395)
                event(wheel_down,"files favorite drag scroll offset=")
                offset=float(re.findall(r"files favorite drag scroll offset=([0-9.]+)",log.read_text())[-1])
            while top+gap*ROW-11-offset>405:
                ptr.move(COL,395)
                event(wheel_down,"files favorite drag scroll offset=")
                offset=float(re.findall(r"files favorite drag scroll offset=([0-9.]+)",log.read_text())[-1])
            ptr.move(COL,round(top+gap*ROW-11-offset))
        for index in range(3,8):
            start_at=(380,127+25*index)
            ptr.move(*start_at);ptr.button(1);ptr.move(start_at[0]+12,start_at[1]+1)
            scroll_drag_to(index)
            snap(f"long-sidebar-pin-{index}",round(top+index*ROW-offset-13))
            event(lambda:ptr.button(0),"files favorite drag-pin outcome=Ok(())")
        assert records()==["B","A","C","D","E","F","G","H"]
        assert offset>0
        # Return to the first bookmark with ordinary wheel-up while idle.
        ptr.move(COL,180)
        for _ in range(16):
            for down in (1,0):ptr.test.XTestFakeButtonEvent(ptr.d,4,down,0)
            ptr.lib.XFlush(ptr.d);time.sleep(.045)
        offset=0.
        ptr.move(COL,top);ptr.button(1);ptr.move(COL+12,top+1)
        scroll_drag_to(8)
        snap("first-to-last-scrolled",round(top+8*ROW-offset-13))
        event(lambda:ptr.button(0),"files favorite drag-reorder outcome=Ok(())")
        assert records()==["A","C","D","E","F","G","H","B"]
        assert state()==old
        stop()
        # Actual restart, not only serialized order: first row opens A.
        log=stage/"restart.log";start()
        assert records()==["A","C","D","E","F","G","H","B"]
        event(lambda:ptr.click(COL,top),"files favorite open","nav depth=1 entries=1 unavailable=false")
        snap("restarted-first-a")
        assert state()==old
        print(f"PASS favorite DnD {theme}: pin at gaps, reorder both directions, duplicate move, cancel, scroll eight pins, restart, no source mutation",flush=True)
    except Exception as e:
        raise AssertionError(f"{e}\n{log.read_text()}") from e
    finally:
        stop()
        if out:
            for file in ("native.log","restart.log"):
                if (stage/file).exists():(out/file).write_text((stage/file).read_text())

if __name__=="__main__":
    assert os.environ.get("VEYRA_TEST_XVFB")=="1"
    assert os.environ.get("DISPLAY","").split(".")[0] in (":125",":126")
    p=argparse.ArgumentParser()
    p.add_argument("--theme",choices=["light","dark","both"],default="both")
    p.add_argument("--out",type=Path)
    p.add_argument("--sidebar-y",type=int,default=213)
    args=p.parse_args()
    for theme in ("light","dark") if args.theme=="both" else (args.theme,):
        out=args.out/theme if args.out else None
        if out:out.mkdir(parents=True,exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-favorite-drag-",dir="/tmp") as tmp:
            exercise(Path(tmp),theme,out,args.sidebar_y)
