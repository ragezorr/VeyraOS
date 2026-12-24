#!/usr/bin/env python3
"""Private actual launch/removal under a stationary pointer at 1× or true 2×."""
import argparse
import re
import subprocess
import tempfile
import time
from pathlib import Path
from dock_catalog_live_smoke import fixtures, executable_name, ROOT
from dock_stateful_live_smoke import safe_authentication
from native_control_capture import stop, verify_root_geometry, move_pointer
from nested_smoke import Pointer
from notification_layout_live_smoke import compact_window
from notification_motion_smoke import FrameProbe
from spotlight_live_smoke import ANCHOR, OPEN, CLOSED, QUERY, SEARCH, fast_keys

FRAME=re.compile(r'^desktop damage .*? pose=\[([^\]]+)\]/\[([^\]]+)\] label=(\S+)',re.M)
def frames(s):
    return [(tuple(map(int,a.split(','))),tuple(map(int,b.split(','))),l) for a,b,l in FRAME.findall(s)]
def run(theme,reduced,observe,width,scale):
    # Keep Xvfb's absolute-input range within 1000 physical px at 2×.
    height=500 if scale==2 else 670
    with tempfile.TemporaryDirectory(prefix='veyra-dock-catalog.',dir='/tmp') as d:
        stage=Path(d);env,_=fixtures(stage,theme);log=stage/'capture.log'
        env.update(VEYRA_PERF_TRACE='1', VEYRA_TEST_XVFB='1', VEYRA_REDUCE_MOTION=str(int(reduced)),WINIT_X11_SCALE_FACTOR=str(scale))
        with log.open('w') as out:
            proc=subprocess.Popen([ROOT/'target/debug/veyra-compositor','--desktop'],env=env,stdout=out,stderr=out)
        ptr=None
        try:
            def trace():return log.read_text(errors='replace')
            def wait(pred,why):
                end=time.monotonic()+15
                while time.monotonic()<end and proc.poll() is None:
                    res=pred(trace())
                    if res:return res
                    time.sleep(.025)
                raise AssertionError(why+': '+trace()[-1700:])
            wait(lambda s:'desktop frame ready' in s,'first frame')
            ptr=Pointer();ptr.focus_outer();compact_window(ptr,width*scale,height*scale);time.sleep(.4)
            verify_root_geometry(ptr,(width*scale,height*scale))
            def move(x,y):move_pointer(ptr,round(x*scale),round(y*scale))
            def click(x,y):move(x,y);ptr.button(True);ptr.button(False)
            probe=FrameProbe(ptr)
            # The check reads actual physical texels, including the glass halo.
            roi=(0,(height-110)*scale,width*scale,110*scale)
            wait(lambda s:f'output_px={width*height*scale*scale} ' in s,'actual submitted physical framebuffer size')
            move(100,300);time.sleep(.45);empty=probe.read(roi)
            y=height-(31 if width>430 else 23)
            if reduced:
                move(width/2,y);time.sleep(.42)
                recent=frames(trace())
                assert recent and 'Native(Notes)' in recent[-1][2],recent[-1:]
                leak=any(any(a) or any(b) for a,b,_ in recent)
                print(f'{theme} {width}px @{scale}× reduced: Notes tooltip, any scale growth={leak}',flush=True)
                if not observe:assert not leak,'reduced motion still magnifies the Dock'
                return
            anchor=tuple(map(int,ANCHOR.findall(trace())[-1]));start=len(trace());click(*anchor)
            wait(lambda s:OPEN in s[start:],'open native Spotlight')
            fast_keys(ptr,'cobalt');wait(lambda s:QUERY+'6\n' in s[start:] and
                any(tuple(map(int,r[1:]))==(0,1,0) for r in SEARCH.findall(s[start:])),'actual launch row')
            fast_keys(ptr,['Return'])
            wait(lambda s:CLOSED in s[start:] and re.search(r'dock external slot id=\S*Cobalt',s[start:]),'temporary Cobalt slot')
            events=stage/(executable_name(0)+'.events')
            wait(lambda _:events.is_file() and 'focused pid=' in events.read_text(),'verified focused child')
            time.sleep(.4)
            print("actual external position:", re.findall(r"dock external slot [^\n]+",trace())[-1], "anchor",anchor,"hover",(width/2,y),"scale",scale, flush=True)
            move(width/2,y);time.sleep(.45)
            before=frames(trace())[-1][0];assert max(before)>400,(before,frames(trace())[-8:])
            prior_widths = re.findall(r'dock tray presented width16=(\d+) x16=', trace())
            end=len(trace());ptr.key('Escape')
            wait(lambda _:'exit pid=' in events.read_text(),'real unpinned client exited')
            time.sleep(.5);during=frames(trace()[end:]);assert during
            lowest=min(max(p) for p,_,_ in during)
            print(f'{theme} {width}px @{scale}×: peak native growth before={max(before)}/1000; minimum during exit={lowest}/1000',flush=True)
            post_widths = re.findall(r'dock tray presented width16=(\d+) x16=', trace()[end:])
            if prior_widths and post_widths:
                widths = [int(prior_widths[-1])] + list(map(int, post_widths))
                unique = [n / 16 for i,n in enumerate(widths) if not i or n != widths[i-1]]
                print(f'{theme} @{scale}× submitted tray widths (logical px): {unique}',flush=True)
            if not observe:assert lowest>=max(before)*.85,'surviving native magnification collapsed on unrelated exit'
            move(100,300);time.sleep(.35)
            wait(lambda _:probe.read(roi)==empty,'actual final physical Dock not byte-identical')
        finally:
            if ptr:ptr.close()
            stop(proc)
if __name__=='__main__':
    safe_authentication();ap=argparse.ArgumentParser()
    ap.add_argument('--observe',action='store_true');ap.add_argument('--theme',choices=['light','dark'],default='light')
    ap.add_argument('--width',type=int,choices=[390,500,1000],default=1000);ap.add_argument('--scale',type=int,choices=[1,2],default=1)
    a=ap.parse_args()
    for reduced in (False,True):run(a.theme,reduced,a.observe,a.width,a.scale)
