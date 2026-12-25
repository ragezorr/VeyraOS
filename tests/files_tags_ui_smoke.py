#!/usr/bin/env python3
"""Actual scoped Finder colored tags, persistence, replacement and paint in Xvfb."""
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
from file_context_smoke import rmb, BOUNDS, panel_box, TRACE
from nested_smoke import Pointer
from notes_smoke import chord
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen, pixel

ASSIGN, REMOVE = (479, 413), (623, 413)
FOLDER, FIRST, SECOND, LAST = (380, 127), (380, 152), (380, 177), (380, 202)
RED, GREEN, BLUE = (255, 88, 82), (79, 194, 93), (76, 155, 244)

def exercise(stage, theme, out):
    env = prepare(stage, theme)
    env.update(VEYRA_WINDOW_MOTION_TRACE="1", XKB_DEFAULT_LAYOUT="us")
    root = stage / "home" / "fixture"
    (stage / "fixture").rename(root)
    env["VEYRA_FILES_START_DIR"] = str(root)
    for item in root.iterdir():
        if item.is_dir(): item.rmdir()
        else: item.unlink()
    (root / "Folder").mkdir()
    (root / "Folder" / "child.txt").write_bytes(b"folder child untouched")
    (root / "alpha.txt").write_bytes(b"original contents\x00")
    (root / "beta.txt").write_bytes(b"unrelated")
    store = stage / "config/veyra-files/tags.v1"

    def file_state():
        return {str(f.relative_to(root)): (f.read_bytes(), f.stat().st_ino, f.stat().st_mode & 0o7777,
                 f.stat().st_mtime_ns, f.stat().st_ctime_ns)
                for f in root.rglob("*") if f.is_file()}

    def records():
        data=store.read_text().splitlines()
        assert data[0]=="VEYRA-FILES-TAGS-1"
        assert store.stat().st_mode & 0o7777==0o600
        return {tuple(parts[:3]): int(parts[3],16) for parts in (line.split() for line in data[1:])}

    def start(log):
        s=log.open("w")
        p=subprocess.Popen([ROOT / "target/debug/veyra-compositor","--desktop","--open-files"],
            cwd=ROOT, stdout=s, stderr=s, env=env)
        startup_wait(p,log,"client surface mapped 708x413")
        startup_wait(p,log,"window motion settled kind=first-map")
        pointer=Pointer()
        pointer.focus_outer()
        return s,p,pointer

    def tags():
        ptr.hold_key("Control_L",1)
        ptr.hold_key("Shift_L",1)
        try: ptr.key("g")
        finally:
            ptr.hold_key("Shift_L",0)
            ptr.hold_key("Control_L",0)

    def event(action,marker):
        old=log.read_text().count(marker)
        action()
        return wait_log(proc,log,marker,old+1)

    def select(point):
        ptr.click(714,350)
        event(lambda:ptr.click(*point),"files selection count=1")

    def choose(index, button, marker):
        event(tags,"files tags open")
        for _ in range(index): ptr.key("Down")
        event(lambda:ptr.click(*button),marker)

    def inline(point,index,marker,folder=False,label=None):
        trace=event(lambda:rmb(ptr,point),TRACE+"open=true")
        x,y,_,_=panel_box(tuple(map(int,BOUNDS.findall(trace)[-1])))
        # Seven 23px targets, with centers 22.5+23*i from the actual menu origin.
        cy=y+(145 if folder else 167)
        colors=[RED,(255,155,58),(245,203,48),GREEN,BLUE,(177,114,224),(149,150,158)]
        frame=snapshot(label or "inline-palette")
        for i,color in enumerate(colors):
            assert pixel(frame,x+22+23*i,cy)==color,(i,pixel(frame,x+22+23*i,cy),color)
        modal_count=log.read_text().count("files tags open")
        event(lambda:ptr.click(x+22+23*index,cy),marker)
        assert log.read_text().count("files tags open")==modal_count,"direct color opened a card"

    def snapshot(name):
        time.sleep(.25)
        image=read_screen(draw_mouse=False)
        if out: snapshot_if_requested(out,name,image)
        return image

    def dot(image, color, row_y):
        # Pane only; window controls/sidebar colors cannot satisfy this.
        return sum(pixel(image,x,y)==color for x in range(186,735)
                   for y in range(row_y-10,row_y+11))

    before=file_state()
    log=stage/"native.log"
    stream=proc=ptr=None
    try:
        stream,proc,ptr=start(log)
        event(lambda:chord(ptr,"2"),"view=list")
        select(FIRST)
        inline(FIRST,0,"files tags set",label="file-inline-red")
        assert list(records().values())==[1]
        inline(FIRST,4,"files tags set",label="file-inline-blue")
        assert list(records().values())==[17]
        # Paint without selection highlight to ensure exact color sampling.
        ptr.click(714,350)
        frame=snapshot("two-tags")
        assert dot(frame,RED,FIRST[1])>=8, "missing red dot in tagged row"
        assert dot(frame,BLUE,FIRST[1])>=8, "missing blue dot in tagged row"
        assert dot(frame,RED,SECOND[1])==0, "unrelated row inherits tag"
        select(FOLDER)
        inline(FOLDER,3,"files tags set",folder=True,label="folder-inline-green")
        assert sorted(records().values())==[8,17]
        assert file_state()==before, "tag assignment modified actual file data or stat"
        folder_inode=(root/"Folder").stat().st_ino
        old_key=next(k for k,v in records().items() if v==17)
        ptr.close();ptr=None
        proc.terminate();assert proc.wait(timeout=5)==0;proc=None
        stream.close();stream=None
        # Rename original inode while Files is closed; a fresh occupant of
        # its old path must not inherit any label even after restart.
        (root/"alpha.txt").rename(root/"z-renamed.txt")
        (root/"alpha.txt").write_bytes(b"new occupant")
        assert (root/"z-renamed.txt").stat().st_ino==before["alpha.txt"][1]
        assert (root/"alpha.txt").stat().st_ino!=before["alpha.txt"][1]
        log=stage/"restart.log"
        stream,proc,ptr=start(log)
        frame=snapshot("restart-rename-and-replacement")
        assert dot(frame,RED,FIRST[1])==0
        assert dot(frame,BLUE,FIRST[1])==0
        assert dot(frame,RED,LAST[1])>=8
        assert dot(frame,BLUE,LAST[1])>=8
        assert dot(frame,GREEN,FOLDER[1])>=8
        # Removing red from a replacement is an idempotent no-op; the
        # original object's identity remains in the store unchanged.
        select(FIRST)
        unchanged=records()
        choose(0,REMOVE,"files tags remove")
        assert records()==unchanged
        select(LAST)
        inline(LAST,0,"files tags remove",label="inline-remove-red")
        assert records()[old_key]==16
        inline(LAST,4,"files tags remove",label="inline-remove-blue")
        assert old_key not in records()
        assert sorted(records().values())==[8]
        ptr.click(714,350)
        frame=snapshot("tags-removed")
        assert dot(frame,RED,LAST[1])==0
        assert dot(frame,BLUE,LAST[1])==0
        assert dot(frame,GREEN,FOLDER[1])>=8
        assert (root/"Folder").stat().st_ino==folder_inode
        assert (root/"Folder/child.txt").read_bytes()==b"folder child untouched"
        assert (root/"alpha.txt").read_bytes()==b"new occupant"
        assert (root/"z-renamed.txt").read_bytes()==before["alpha.txt"][0]
        assert (root/"beta.txt").read_bytes()==before["beta.txt"][0]
        print(f"PASS Files tags {theme}: real colors, private store, multi-color, folder, restart/rename identity, replacement and removal",flush=True)
    except Exception as exc:
        raise AssertionError(f"{exc}\n{log.read_text()}") from exc
    finally:
        if ptr:ptr.close()
        if proc and proc.poll() is None:proc.terminate();assert proc.wait(timeout=5)==0
        if stream:stream.close()
        if out:
            for name in ("native.log","restart.log"):
                if (stage/name).exists():(out/name).write_text((stage/name).read_text())

if __name__=="__main__":
    assert os.environ.get("VEYRA_TEST_XVFB")=="1"
    assert re.fullmatch(r":(?:121|122)(?:\.0)?",os.environ.get("DISPLAY","")), "dedicated virtual display only"
    p=argparse.ArgumentParser()
    p.add_argument("--out",type=Path)
    p.add_argument("--theme",choices=["light","dark","both"],default="both")
    args=p.parse_args()
    for theme in (("light","dark") if args.theme=="both" else (args.theme,)):
        out=args.out/theme if args.out else None
        if out:out.mkdir(parents=True,exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-tags-ui-") as tmp:
            exercise(Path(tmp),theme,out)
