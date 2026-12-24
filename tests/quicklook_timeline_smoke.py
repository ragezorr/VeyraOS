#!/usr/bin/env python3
"""Actual duration/drag seek/adaptive fps and silent PCM control on private Xvfb."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile
import time

from file_menu_smoke import ROOT, prepare
from file_trash_smoke import startup_wait
from files_smoke import modified_tree
from nested_smoke import Pointer
from notification_banner_smoke import snapshot_if_requested
from quicklook_motion_smoke import wait_color, frame_color
from settings_smoke import read_screen

def write_clip(path):
    # Local synthetic colored video; audio track is literal digital silence.
    # Nothing musical or audible is generated, fetched or sent to host audio.
    colors=("red","lime","blue","magenta","yellow","cyan")
    args=["/usr/bin/ffmpeg","-nostdin","-hide_banner","-loglevel","error"]
    for color in colors:
        args += ["-f","lavfi","-i",f"color=c={color}:s=160x96:r=24:d=1"]
    args += ["-f","lavfi","-i","anullsrc=r=48000:cl=stereo"]
    joined="".join(f"[{i}:v]" for i in range(len(colors)))
    args += ["-filter_complex",f"{joined}concat=n=6:v=1:a=0[out]",
        "-map","[out]","-map","6:a","-t","6","-threads","1","-c:v","mpeg4","-q:v","3","-c:a","aac",str(path)]
    subprocess.run(args,check=True,timeout=20)

def exercise(stage,theme,out):
    env=prepare(stage,theme)
    env.update(VEYRA_TEST_XVFB="1",VEYRA_WINDOW_MOTION_TRACE="1",VEYRA_REDUCE_MOTION="0")
    fixture=stage/"fixture"
    for item in fixture.iterdir():
        if item.is_dir():item.rmdir()
        else:item.unlink()
    clip=fixture/"01-timeline.mp4";write_clip(clip)
    baseline=modified_tree(fixture)
    log=stage/"native.log"
    with log.open("w") as output:
        proc=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-files"],cwd=ROOT,env=env,stdout=output,stderr=output)
        ptr=None
        try:
            startup_wait(proc,log,"window motion settled kind=first-map")
            ptr=Pointer();ptr.focus_outer()
            def event(marker,callback):
                old=log.read_text().count(marker);callback();startup_wait(proc,log,marker,old+1)
            def snap(name,color=None):
                frame=wait_color(color) if color else read_screen(draw_mouse=False)
                if out is not None:snapshot_if_requested(out,name,frame)
                return frame
            ptr.click(242,146)
            event("files video info ms=0 duration_ms=Some(6000) fps=24 audio=true",lambda:ptr.key("space"))
            snap("timeline-initial","red")
            # Click exact midpoint in the real duration bar. It should seek to
            # 3 seconds rather than an old coarse step or invented duration.
            event("files video seek ms=3000",lambda:ptr.click(384,383))
            startup_wait(proc,log,"files video info ms=3000 duration_ms=Some(6000) fps=24 audio=true")
            snap("timeline-midpoint","magenta")
            # Drag the thumb back near 1.25s. A gesture may move the thumb
            # repeatedly but must commit exactly one bounded seek at release.
            before=log.read_text().count("files video seek ms=")
            ptr.move(384,383);ptr.test.XTestFakeButtonEvent(ptr.d,1,1,0);ptr.lib.XFlush(ptr.d)
            ptr.move(270,383);ptr.move(206,383);ptr.lib.XFlush(ptr.d);time.sleep(.15)
            assert log.read_text().count("files video seek ms=")==before
            ptr.test.XTestFakeButtonEvent(ptr.d,1,0,0);ptr.lib.XFlush(ptr.d)
            startup_wait(proc,log,"files video seek ms=",before+1)
            snap("dragged-timeline","green")
            assert log.read_text().count("files video seek ms=")==before+1
            # Actual 24fps adaptive segment and checked silent PCM. The private
            # test backend consumes validated PCM without connecting to host.
            event("files video playing ms=",lambda:ptr.key("k"))
            event_marker="files video audio pcm_bytes="
            startup_wait(proc,log,event_marker)
            startup_wait(proc,log,"frames=24 fps=24")
            snap("actual-playing","blue")
            event("files video paused",lambda:ptr.key("k"))
            time.sleep(.2);paused=frame_color(snap("paused"))
            time.sleep(.4);assert frame_color(read_screen(draw_mouse=False))==paused
            event("files video muted=true",lambda:ptr.click(595,406))
            pcm_count=log.read_text().count(event_marker)
            event("files video playing ms=",lambda:ptr.key("k"))
            time.sleep(1.0)
            assert log.read_text().count(event_marker)==pcm_count, "mute still requested PCM"
            event("files video muted=false",lambda:ptr.key("m"))
            startup_wait(proc,log,event_marker,pcm_count+1)
            # Stop playback before Home/End test; these operate on actual
            # duration boundaries, not the next coarse 5-second seek.
            event("files video paused",lambda:ptr.key("k"))
            event("files video seek ms=0",lambda:ptr.key("Home"))
            startup_wait(proc,log,"files video info ms=0 duration_ms=Some(6000) fps=24 audio=true",2)
            snap("home","red")
            event("files video seek ms=5958",lambda:ptr.key("End"))
            startup_wait(proc,log,"files video info ms=5958 duration_ms=Some(6000) fps=24 audio=true")
            snap("end","cyan")
            assert modified_tree(fixture)==baseline
            event("files preview closed",lambda:ptr.key("Escape"))
            time.sleep(.25);assert modified_tree(fixture)==baseline
            proc.terminate();assert proc.wait(timeout=8)==0
            print(f"PASS Quick Look timeline {theme}: real duration, click/drag exact seek, 24fps, bounded silent PCM, mute/pause, Home/End, unchanged fixture",flush=True)
        except Exception as failure:
            raise AssertionError(f"{failure}\\n{log.read_text()}") from failure
        finally:
            if ptr:ptr.close()
            if proc.poll() is None:proc.terminate();proc.wait(timeout=8)
            if out is not None:(out/"native.log").write_text(log.read_text())

def main():
    assert os.environ.get("VEYRA_TEST_XVFB")=="1","use isolated Xvfb"
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument("--out",type=Path);args=parser.parse_args()
    for theme in ("light","dark"):
        out=args.out/theme if args.out else None
        if out is not None:out.mkdir(parents=True,exist_ok=False)
        with tempfile.TemporaryDirectory(prefix=f"veyra-video-timeline-{theme}-") as temp:exercise(Path(temp),theme,out)

if __name__=="__main__":main()
