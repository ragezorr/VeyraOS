#!/usr/bin/env python3
"""Actual Finder overlay scrollbar, clipped rows and collapsible groups.

Private temporary home/config and an explicitly isolated Xvfb display only.
"""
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
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen, pixel

X0, Y0, W, H, RAIL = 30, 34, 708, 413, 148
RED = (255, 88, 82)

def exercise(stage, theme, out):
    env=prepare(stage, theme)
    env.update(VEYRA_WINDOW_MOTION_TRACE="1", XKB_DEFAULT_LAYOUT="us")
    root=stage/"fixture"
    (root/"sidebar-fixture.txt").write_bytes(b"sidebar test fixture")
    before={str(p.relative_to(root)):p.read_bytes() for p in root.rglob("*") if p.is_file()}
    log=stage/"native.log"
    ptr=None
    with log.open("w") as stream:
        proc=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-files"],
                              cwd=ROOT, env=env, stdout=stream, stderr=stream)
        try:
            startup_wait(proc,log,"client surface mapped 708x413")
            startup_wait(proc,log,"window motion settled kind=first-map")
            ptr=Pointer();ptr.focus_outer()

            def event(fn, marker):
                count=log.read_text().count(marker)+1
                fn()
                wait_log(proc,log,marker,count)

            def frame(label, delay=.15):
                if delay:time.sleep(delay)
                img=read_screen(draw_mouse=False)
                if out:snapshot_if_requested(out,label,img)
                return img

            indicator=(198,200,204) if theme=="light" else (88,91,100)
            def indicator_pixels(img):
                return sum(pixel(img,x,y)==indicator
                           for x in range(X0+RAIL-5,X0+RAIL-2)
                           for y in range(Y0+49,Y0+H-5))

            def wheel(down):
                ptr.move(80,390)
                for pressed in (1,0):
                    ptr.test.XTestFakeButtonEvent(ptr.d,5 if down else 4,pressed,0)
                    ptr.lib.XFlush(ptr.d)
                    time.sleep(.04)

            def red_rows(img):
                return [y for y in range(Y0+48,Y0+H-4) if pixel(img,X0+17,y)==RED]

            idle=frame("01-idle-no-scrollbar",.25)
            assert indicator_pixels(idle)<5,("idle scrollbar remained",indicator_pixels(idle))
            before_red=red_rows(idle)
            assert before_red,"missing initially visible tag row"
            hide_before=log.read_text().count("files sidebar indicator hidden")
            alpha_before=log.read_text().count("files sidebar indicator alpha=")
            wheel(True)
            scrolling=frame("02-overlay-scrollbar",.08)
            assert indicator_pixels(scrolling)>20,("missing overlay scrollbar",indicator_pixels(scrolling))
            assert red_rows(scrolling)!=before_red,"wheel did not move the tag row"
            # Capture a true alpha-composited intermediate pixel, not just
            # an internal timer marker. The thumb covers this middle point
            # throughout the tiny scroll range of this empty Favorites layout.
            sample=(X0+RAIL-4,Y0+180)
            background=pixel(idle,*sample)
            opaque=pixel(scrolling,*sample)
            assert background!=opaque,("invalid thumb sample",background,opaque)
            channel=next(i for i,(a,b) in enumerate(zip(background,opaque)) if a!=b)
            intermediate=None
            deadline=time.monotonic()+1.25
            while time.monotonic()<deadline:
                candidate=read_screen(draw_mouse=False)
                value=pixel(candidate,*sample)[channel]
                if min(background[channel],opaque[channel])<value<max(background[channel],opaque[channel]):
                    intermediate=candidate
                    break
                time.sleep(.012)
            assert intermediate is not None,"no intermediate fade pixel observed"
            if out:snapshot_if_requested(out,"02b-intermediate-fade",intermediate)
            wait_log(proc,log,"files sidebar indicator hidden",hide_before+1)
            assert log.read_text().count("files sidebar indicator alpha=")-alpha_before>=3,"missing multiple fade steps"
            after=frame("03-hidden-after-scroll")
            assert indicator_pixels(after)<5,("scrollbar did not hide",indicator_pixels(after))
            assert red_rows(after)==red_rows(scrolling),"hiding changed sidebar offset"
            quiet=log.read_text().count("files sidebar indicator alpha=")
            time.sleep(.3)
            assert log.read_text().count("files sidebar indicator alpha=")==quiet,"idle fade continued producing events"
            # Fixed titlebar and bottom frame do not acquire tag pixels.
            for img in (idle,scrolling,after):
                assert all(pixel(img,X0+17,y)!=RED for y in range(Y0+41,Y0+53))
                assert all(pixel(img,X0+17,y)!=RED for y in range(Y0+H-4,Y0+H))
            for _ in range(4):wheel(False)
            time.sleep(1.1)

            # Header hit uses exact geometry. Collapsing built-in sections
            # changes the sidebar layout but not the files in view.
            event(lambda:ptr.click(85,Y0+56),"files sidebar section=Favorites collapsed=true")
            frame("04-favorites-collapsed")
            event(lambda:ptr.click(85,Y0+56),"files sidebar section=Favorites collapsed=false")
            frame("05-favorites-expanded")

            # No extra manager rows: Favorites is followed by Locations,
            # then Tags. Locate the red dot rather than rely on coordinates.
            img=frame("06-tags-before-collapse")
            red=red_rows(img);assert red
            tag_top=round(sum(red)/len(red))-11 # first row center -> top
            header_y=tag_top-10
            event(lambda:ptr.click(85,header_y),"files sidebar section=Tags collapsed=true")
            collapsed=frame("07-tags-collapsed")
            assert not red_rows(collapsed),"collapsed tag still rendered"
            event(lambda:ptr.click(85,header_y),"files sidebar section=Tags collapsed=false")
            expanded=frame("08-tags-expanded")
            assert red_rows(expanded),"tag section did not expand"
            after_files={str(p.relative_to(root)):p.read_bytes() for p in root.rglob("*") if p.is_file()}
            assert before==after_files,"sidebar interactions changed files"
            print(f"Finder sidebar {theme}: overlay actual fade pixels, wheel, collapses, clipping, idle quiescence, unchanged payload")

        finally:
            if ptr:ptr.close()
            if proc.poll() is None:proc.terminate();assert proc.wait(timeout=5)==0
    if out:
        (out/"native.log").write_text(log.read_text())

def main():
    p=argparse.ArgumentParser();p.add_argument("--theme",choices=("light","dark"),required=True)
    p.add_argument("--out",type=Path)
    args=p.parse_args()
    assert os.environ.get("DISPLAY","") in {":136",":137"}, "run only in assigned isolated displays"
    if args.out:args.out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-sidebar-smoke-") as tmp:
        exercise(Path(tmp),args.theme,args.out)

if __name__=="__main__":main()
