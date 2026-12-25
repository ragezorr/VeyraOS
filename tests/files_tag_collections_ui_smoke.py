#!/usr/bin/env python3
"""Real multi-selection Finder tags and scrollable sidebar collections.
Only a temporary home/config inside dedicated isolated Xvfb."""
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
from file_context_smoke import BOUNDS, TRACE, panel_box, rmb
from nested_smoke import Pointer
from notes_smoke import chord
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen, pixel

COLORS = [(255,88,82),(255,155,58),(245,203,48),(79,194,93),(76,155,244),(177,114,224),(149,150,158)]
ALPHA, BETA, FOLDER, DEEP = (380,152), (380,177), (380,127), (380,127)

def exercise(stage, theme, out):
    env=prepare(stage,theme)
    env.update(VEYRA_WINDOW_MOTION_TRACE="1",XKB_DEFAULT_LAYOUT="us")
    root=stage/"home"/"fixture"
    (stage/"fixture").rename(root)
    for p in root.iterdir():
        if p.is_dir():p.rmdir()
        else:p.unlink()
    (root/"A").mkdir()
    (root/"A/deep.txt").write_bytes(b"nested original")
    (root/"alpha.txt").write_bytes(b"first original")
    (root/"beta.txt").write_bytes(b"second original")
    env["VEYRA_FILES_START_DIR"]=str(root)
    store=stage/"config/veyra-files/tags.v1"
    def snapshot(name):
        time.sleep(.22)
        image=read_screen(draw_mouse=False)
        if out:snapshot_if_requested(out,name,image)
        return image
    def records():
        lines=store.read_text().splitlines()
        assert lines[0]=="VEYRA-FILES-TAGS-1"
        return {tuple(parts[:3]):int(parts[3],16) for parts in (line.split() for line in lines[1:])}
    def file_state(p):
        stat=p.stat()
        return p.read_bytes(),stat.st_ino,stat.st_mode,stat.st_mtime_ns
    baseline={name:file_state(root/name) for name in ("alpha.txt","beta.txt","A/deep.txt")}
    log=stage/"native.log"
    ptr=None
    with log.open("w") as stream:
        proc=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-files"],cwd=ROOT,env=env,stdout=stream,stderr=stream)
        try:
            startup_wait(proc,log,"client surface mapped 708x413")
            startup_wait(proc,log,"window motion settled kind=first-map")
            ptr=Pointer();ptr.focus_outer()
            def event(cb,*markers):
                before=log.read_text()
                cb()
                for marker in markers:wait_log(proc,log,marker,before.count(marker)+1)
                return log.read_text()[len(before):]
            def menu_color(point,index,marker,label,mixed=None,kind="file"):
                trace=event(lambda:rmb(ptr,point),TRACE+"open=true")
                assert TRACE+"kind="+kind in trace,trace
                x,y,_,_=panel_box(tuple(map(int,BOUNDS.findall(trace)[-1])))
                cy=y+(167 if kind=="file" else 145)
                frame=snapshot(label)
                cx=x+22+23*index
                if mixed is not None:
                    assert pixel(frame,cx,cy)==((255,255,255) if mixed else COLORS[index]),(label,pixel(frame,cx,cy))
                modal_count=log.read_text().count("files tags open")
                event(lambda:ptr.click(cx,cy),marker)
                assert log.read_text().count("files tags open")==modal_count
            def wheel(down):
                ptr.move(80,390)
                for pressed in (1,0):
                    ptr.test.XTestFakeButtonEvent(ptr.d,5 if down else 4,pressed,0)
                    ptr.lib.XFlush(ptr.d)
                    time.sleep(.07)
                time.sleep(.2)
            def sidebar_color(index,label):
                color=COLORS[index]
                for attempt in range(20):
                    frame=read_screen(draw_mouse=False)
                    ys=[y for y in range(86,438) if pixel(frame,47,y)==color]
                    # At least a few exact raster pixels in the actual dot.
                    if len(ys)>=5:
                        snapshot(label)
                        return 75,ys[len(ys)//2]
                    wheel(attempt<10)
                raise AssertionError(f"sidebar tag {index} not reached by scrolling")
            def collection(index,count,label):
                point=sidebar_color(index,label+"-sidebar")
                event(lambda:ptr.click(*point),f"files tag collection open color={index}",
                    f"files tag collection ready color={index} count={count} partial=false")
                event(lambda:chord(ptr,"2"),"view=list")
                snapshot(label+"-inline")
            def reveal_result(point,expect="files collection action revealed"):
                trace=event(lambda:rmb(ptr,point),TRACE+"open=true")
                assert TRACE+"kind=collection" in trace,trace
                x,y,_,_=panel_box(tuple(map(int,BOUNDS.findall(trace)[-1])))
                event(lambda:ptr.click(x+48,y+69),TRACE+"action=collection-reveal",expect)
            def back(*markers):
                ptr.hold_key("Alt_L",1)
                try:event(lambda:ptr.key("Left"),*markers)
                finally:ptr.hold_key("Alt_L",0)
            event(lambda:chord(ptr,"2"),"view=list")
            ptr.click(*ALPHA)
            menu_color(ALPHA,0,"files tags set count=1","single-red",mixed=False)
            assert list(records().values())==[1]
            ptr.hold_key("Control_L",1)
            try:event(lambda:ptr.click(*BETA),"files selection count=2")
            finally:ptr.hold_key("Control_L",0)
            menu_color(ALPHA,0,"files tags set count=2","mixed-red",mixed=True)
            assert sorted(records().values())==[1,1]
            menu_color(ALPHA,0,"files tags remove count=2","all-red",mixed=False)
            assert records()=={}
            menu_color(ALPHA,4,"files tags set count=2","two-blue",mixed=False)
            assert sorted(records().values())==[16,16]

            # Tag an actual nested file, then use collection from root.
            ptr.click(714,350)
            trace=event(lambda:rmb(ptr,FOLDER),TRACE+"open=true")
            x,y,_,_=panel_box(tuple(map(int,BOUNDS.findall(trace)[-1])))
            event(lambda:ptr.click(x+48,y+16),"nav depth=1 entries=1 unavailable=false")
            event(lambda:chord(ptr,"2"),"view=list")
            menu_color(DEEP,0,"files tags set count=1","nested-red",mixed=False)
            assert sorted(records().values())==[1,16,16]
            ptr.hold_key("Alt_L",1)
            try:event(lambda:ptr.key("Left"),"nav depth=0 entries=3 unavailable=false")
            finally:ptr.hold_key("Alt_L",0)

            # Seventh color is initially below fold. A real wheel event
            # reveals its row. Empty collections take over the main pane, and
            # Back returns to the prior ordinary location (no modal Escape).
            collection(6,0,"gray-empty")
            back("nav depth=0 entries=3 unavailable=false")
            collection(4,2,"blue-two")
            # Context menu belongs to the actual main-pane result, not a card.
            reveal_result((380,152))
            snapshot("blue-revealed")
            # The resulting normal folder can go back into the collection and
            # recompute fresh; previously selected title remains navigable.
            back("files tag collection ready color=4 count=2 partial=false")

            collection(0,1,"red-nested")
            # The old path is replaced while results are shown. The exact
            # identity guard must refuse that row, never reveal replacement.
            (root/"A/deep.txt").rename(root/"A/moved.txt")
            (root/"A/deep.txt").write_bytes(b"new occupant")
            before=log.read_text()
            reveal_result((380,127),"files collection action refused")
            assert log.read_text().count("nav depth=1")==before.count("nav depth=1")
            snapshot("red-stale-refused")
            # Explicit refresh stays in the same inline location.
            event(lambda:ptr.key("F5"),"files tag collection ready color=0 count=1 partial=false")
            snapshot("red-moved-inline")
            reveal_result((380,127))
            snapshot("red-moved-revealed")
            # Back to the tag view; its bounded live update notices a rename
            # without another sidebar click, while ordinary folders do not
            # poll. No file is opened in a host app.
            back("files tag collection ready color=0 count=1 partial=false")
            (root/"A/moved.txt").rename(root/"A/final.txt")
            marker="files tag collection ready color=0 count=1 partial=false"
            old=log.read_text().count(marker)
            until=time.monotonic()+12
            while time.monotonic()<until and log.read_text().count(marker)<=old:
                time.sleep(.1)
            assert log.read_text().count(marker)>old,"background tag refresh did not publish changed result"
            snapshot("red-live-refresh")
            reveal_result((380,127))
            snapshot("red-live-revealed")

            # The same basename in two different parents must remain two
            # independent results. The first parent contains a replacement
            # plus the tagged original; the second parent has just one file,
            # so actual parent navigation counts distinguish the two.
            (root/"B").mkdir()
            (root/"B/final.txt").write_bytes(b"same basename, different parent")
            state_b=file_state(root/"B/final.txt")
            for _ in range(10):wheel(False)
            event(lambda:ptr.click(80,113),"nav depth=0 entries=4 unavailable=false")
            event(lambda:chord(ptr,"2"),"view=list")
            trace=event(lambda:rmb(ptr,(380,152)),TRACE+"open=true")
            assert TRACE+"kind=folder" in trace,trace
            x,y,_,_=panel_box(tuple(map(int,BOUNDS.findall(trace)[-1])))
            event(lambda:ptr.click(x+48,y+16),"nav depth=1 entries=1 unavailable=false")
            event(lambda:chord(ptr,"2"),"view=list")
            menu_color(DEEP,0,"files tags set count=1","duplicate-red",mixed=False)
            collection(0,2,"red-duplicate-basename")
            old_a=log.read_text().count("nav depth=1 entries=2 unavailable=false")
            reveal_result((380,127))
            assert log.read_text().count("nav depth=1 entries=2 unavailable=false")==old_a+1
            snapshot("duplicate-reveal-parent-a")
            back("files tag collection ready color=0 count=2 partial=false")
            event(lambda:chord(ptr,"2"),"view=list")
            old_b=log.read_text().count("nav depth=1 entries=1 unavailable=false")
            reveal_result((380,152))
            assert log.read_text().count("nav depth=1 entries=1 unavailable=false")==old_b+1
            snapshot("duplicate-reveal-parent-b")
            # A tagged directory is a first-class result too. Enter opens the
            # exact original directory directly, without an extra reveal card.
            for _ in range(10):wheel(False)
            event(lambda:ptr.click(80,113),"nav depth=0 entries=4 unavailable=false")
            event(lambda:chord(ptr,"2"),"view=list")
            menu_color((380,152),3,"files tags set count=1","folder-green",kind="folder")
            collection(3,1,"green-folder")
            ptr.click(380,127)
            event(lambda:ptr.key("Return"),"files collection action folder-open","nav depth=1 entries=1 unavailable=false")
            snapshot("green-folder-opened")
            assert file_state(root/"B/final.txt")==state_b
            assert file_state(root/"alpha.txt")==baseline["alpha.txt"]
            assert file_state(root/"beta.txt")==baseline["beta.txt"]
            assert file_state(root/"A/final.txt")==baseline["A/deep.txt"]
            assert (root/"A/deep.txt").read_bytes()==b"new occupant"
            assert sorted(records().values())==[1,1,8,16,16]
            print(f"PASS {theme}: multi tags, seventh sidebar row scroll, inline collections with Back, exact duplicate reveal, direct folder open, stale refusal, F5 and live refresh",flush=True)
        except Exception as exc:
            raise AssertionError(f"{exc}\n{log.read_text()}") from exc
        finally:
            if ptr:ptr.close()
            if proc.poll() is None:proc.terminate();assert proc.wait(timeout=5)==0
            if out:(out/"native.log").write_text(log.read_text())
if __name__=="__main__":
    assert os.environ.get("VEYRA_TEST_XVFB")=="1"
    assert re.fullmatch(r":(?:129|130|138|139)(?:\.0)?",os.environ.get("DISPLAY","")),"dedicated isolated display"
    p=argparse.ArgumentParser();p.add_argument("--theme",choices=["light","dark"],required=True);p.add_argument("--out",type=Path)
    args=p.parse_args()
    if args.out:args.out.mkdir(parents=True,exist_ok=False)
    with tempfile.TemporaryDirectory(prefix="veyra-tag-collections-") as tmp:
        exercise(Path(tmp),args.theme,args.out)
