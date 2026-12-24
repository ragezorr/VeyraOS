#!/usr/bin/env python3
"""Real clipped Dock GL copy/draw + partial-damage acceptance in isolated Xvfb.
Both DPRs and appearances use their own compositor runs and temporary config.
The trace comes from a successful shader draw, not an intended pose.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time
from dock_stateful_live_smoke import safe_authentication
from file_menu_smoke import ROOT, prepare
from native_control_capture import move_pointer, stop, verify_root_geometry
from nested_smoke import Pointer
from notification_layout_live_smoke import compact_window
from notification_motion_smoke import FrameProbe
from dock_autohide_live_smoke import write_preferences, TRACE

GLASS = re.compile(
    r'dock glass clipped draw scale=([.\d]+) dark=([01]) '
    r'dst=(\d+),(\d+),(\d+)x(\d+) copy=(\d+),(\d+),(\d+)x(\d+) '
    r'tray_origin_y=(-[.\d]+) tray_height=([.\d]+)'
)


def main(a):
    safe_authentication()
    a.out.mkdir(parents=True,exist_ok=False)
    logical_w,logical_h=(1000,670) if a.scale==1 else (500,500)
    w,h=logical_w*a.scale,logical_h*a.scale
    with tempfile.TemporaryDirectory(prefix='veyra-glass-clip-') as tmp:
        stage=Path(tmp)
        env=prepare(stage,a.theme)
        if a.shipping:
            env.pop('VEYRA_DOCK_SYSTEM_ITEMS',None);env.pop('VEYRA_NATIVE_LIFECYCLE',None)
        if a.pack: env['VEYRA_COLLOID_ICON_THEME']=str(a.pack.resolve(strict=True))
        env.update(VEYRA_TEST_XVFB='1',VEYRA_DOCK_GLASS_CLIP_TRACE='1',
                   VEYRA_DOCK_VISIBILITY_TRACE='1',VEYRA_PERF_TRACE='1',
                   VEYRA_PARTIAL_REDRAW=a.partial,WINIT_X11_SCALE_FACTOR=str(a.scale),
                   VEYRA_REDUCE_MOTION=str(int(a.reduced)),
                   DBUS_SESSION_BUS_ADDRESS='unix:path='+str(stage/'no-bus'),
                   DBUS_SYSTEM_BUS_ADDRESS='unix:path='+str(stage/'no-system-bus'))
        log=a.out/'native.log'
        binary=a.binary.resolve(strict=True)
        with log.open('w') as stream:
            proc=subprocess.Popen([binary,'--desktop'],cwd=ROOT,env=env,stdout=stream,stderr=stream,stdin=subprocess.DEVNULL)
        ptr=None
        try:
            read=lambda:log.read_text(errors='replace')
            def wait(pred,label,timeout=8):
                end=time.monotonic()+timeout
                while time.monotonic()<end and proc.poll() is None:
                    val=pred()
                    if val:return val
                    time.sleep(.008)
                raise AssertionError(label+'; '+read()[-2200:])
            wait(lambda:'desktop frame ready' in read(),'initial frame',35)
            ptr=Pointer();ptr.focus_outer()
            compact_window(ptr,w,h);time.sleep(.35)
            verify_root_geometry(ptr,(w,h))
            probe=FrameProbe(ptr)
            move=lambda x,y:move_pointer(ptr,round(x*a.scale),round(y*a.scale))
            roi=(0,h-120*a.scale,w,120*a.scale)
            def pixels():
                stride,data=probe.read(roi)
                assert stride==w*4,(stride,w)
                return data
            def save(name,data):
                subprocess.run(['ffmpeg','-nostdin','-v','error','-y','-f','rawvideo',
                                '-video_size',f'{w}x{roi[3]}','-pixel_format','bgr0','-i','pipe:0',
                                '-frames:v','1','-threads','1',str(a.out/(name+'.png'))],input=data,check=True)
            move(logical_w*.8,logical_h*.4);time.sleep(.3)
            shown=pixels();save('shown',shown)
            def collect(mark,hide):
                frames=[];previous=None;end=time.monotonic()+8
                while time.monotonic()<end and proc.poll() is None:
                    image=pixels()
                    if image!=previous and len(frames)<32:
                        frames.append(image);previous=image
                    states=TRACE.findall(read()[mark:])
                    if states and (states[-1][2]=='1' if hide else states[-1][0]=='0'):
                        return frames,read()[mark:]
                    time.sleep(.005)
                raise AssertionError('visibility never settled; '+read()[-2200:])
            mark=len(read());write_preferences(stage,True)
            hide_frames,hide_trace=collect(mark,True);time.sleep(.16)
            hidden=pixels();save('hidden',hidden);assert hidden!=shown
            mark_idle=len(read());time.sleep(.45)
            assert not GLASS.findall(read()[mark_idle:]), 'hidden Dock still copied framebuffer'
            assert pixels()==hidden,'hidden output visibly changed'
            mark=len(read());move(logical_w/2,logical_h-1)
            reveal_frames,reveal_trace=collect(mark,False);time.sleep(.25)
            assert pixels()!=hidden,'reveal left framebuffer hidden'
            report={}
            for label,frames,trace in [('hide',hide_frames,hide_trace),('show',reveal_frames,reveal_trace)]:
                matches=GLASS.findall(trace)
                if a.reduced:
                    assert not matches, 'reduced-motion produced partial glass draw'
                else:
                    assert len(matches)>=2,(label,trace)
                    assert 'Dock glass unavailable during composition' not in trace,trace
                    origins=set()
                    for m in matches:
                        scale=float(m[0]);dark=int(m[1]);x,y,dw,dh,cx,cy,cw,ch=map(int,m[2:10]);origin,height=map(float,m[10:12]);origins.add(origin)
                        assert scale==a.scale and dark==int(a.theme=='dark'),m
                        assert 0<=x<w and 0<=y<h and x+dw<=w and y+dh==h,m
                        assert 0<=cx<w and cy==0 and cx+cw<=w and 0<ch<=min(h,512),m
                        assert cw<=1024 and dh<=ch and -height<origin<0,m
                    assert len(origins)>=2,matches
                    # The live buffer is sampled independently of trace. A
                    # partial frame must differ from both terminal states.
                    middle=[f for f in frames if f!=shown and f!=hidden]
                    assert middle,(label,'no distinct intermediate output')
                    for i,f in enumerate(middle[:5]):save(f'{label}-intermediate-{i}',f)
                report[label]={'gpu_clipped_draws':len(matches),'trace_rows':matches,'readback_poses':len(frames),
                               'partial_damage_frames':trace.count('desktop damage path=partial')}
            (a.out/'result.json').write_text(json.dumps(report,indent=2)+'\n')
            print('PASS clipped GPU Dock',a.theme,a.scale,a.reduced,a.partial)
        finally:
            if ptr:ptr.close()
            stop(proc)


if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--theme',choices=('light','dark'),required=True)
    p.add_argument('--scale',choices=(1,2),type=int,required=True)
    p.add_argument('--out',type=Path,required=True)
    p.add_argument('--binary',type=Path,default=ROOT/'target/debug/veyra-compositor')
    p.add_argument('--partial',choices=('on','off','auto'),default='on')
    p.add_argument('--reduced',action='store_true')
    p.add_argument('--shipping',action='store_true')
    p.add_argument('--pack',type=Path)
    main(p.parse_args())
