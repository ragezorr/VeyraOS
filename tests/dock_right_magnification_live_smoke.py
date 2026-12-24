#!/usr/bin/env python3
"""Real right-rack hover, tooltip, hit, preview and quiescence at 1x/2x.
Execute only in authenticated private Xvfb; disposable Files home and data.
"""
import argparse, ctypes as C, json, os, re, subprocess, tempfile, time
from pathlib import Path
from dock_stateful_live_smoke import safe_authentication
from file_menu_smoke import prepare, ROOT
from native_control_capture import stop, verify_root_geometry, move_pointer, wait_log
from nested_smoke import Pointer
from notification_motion_smoke import FrameProbe
from notification_layout_live_smoke import compact_window
from window_state_smoke import wait_for
from dock_system_items_live_smoke import SYS, THUMB, LAUNCH

POSE = re.compile(r'^desktop damage .*?label=(\S+).*?right_pose=\[([^\]]+)\]', re.M)
TRAY = re.compile(r'dock tray presented width16=(\d+) x16=(-?\d+)')

def run(a):
    safe_authentication()
    assert not os.environ.get('WAYLAND_DISPLAY') and not os.environ.get('WAYLAND_SOCKET')
    a.out.mkdir(parents=True, exist_ok=False)
    s = a.scale
    # Use the same 1000 logical width at both scales if the private Xvfb
    # root has room; a scale2 capture still reads actual physical pixels.
    w, h = (1000, 670) if s == 1 else (500, 500)
    with tempfile.TemporaryDirectory(prefix='veyra-right-magnification.') as td:
        stage = Path(td)
        env = prepare(stage, a.theme)
        env.pop('VEYRA_DOCK_SYSTEM_ITEMS', None)
        env.pop('VEYRA_NATIVE_LIFECYCLE', None)
        env.update(VEYRA_TEST_XVFB='1', WINIT_X11_SCALE_FACTOR=str(s),
                   VEYRA_REDUCE_MOTION=str(int(a.reduced)),
                   VEYRA_WINDOW_MOTION_TRACE='1', VEYRA_PERF_TRACE='1',
                   VEYRA_SYSTEM_CONTROLS='readonly',
                   DBUS_SESSION_BUS_ADDRESS=f'unix:path={stage}/no-bus',
                   DBUS_SYSTEM_BUS_ADDRESS=f'unix:path={stage}/no-bus')
        if a.pack:
            env['VEYRA_COLLOID_ICON_THEME'] = str(a.pack.resolve(strict=True))
        downloads = stage/'fixture'/'Downloads'
        downloads.mkdir()
        fixture = downloads/'Only in downloads.txt'
        fixture.write_text('Disposable right-rack fixture.\n')
        log = a.out/'native.log'
        with log.open('w') as stream:
            proc = subprocess.Popen([ROOT/'target/debug/veyra-compositor', '--desktop'],
                                    env=env, cwd=ROOT, stdout=stream, stderr=stream)
        ptr = None
        try:
            wait_log(proc, log, 'desktop frame ready', timeout=35)
            ptr = Pointer()
            ptr.focus_outer()
            compact_window(ptr, w*s, h*s)
            verify_root_geometry(ptr, (w*s, h*s))
            ptr.lib.XSync.argtypes = [C.c_void_p, C.c_int]
            probe = FrameProbe(ptr)
            def trace():
                return log.read_text(errors='replace')
            def wait(pred, why):
                return wait_for(proc, log, pred, why, timeout=10)
            def marker(x, mark=0):
                return wait(lambda: x in trace()[mark:], x)
            def move(x,y):
                move_pointer(ptr, round(x*s), round(y*s))
            def click(x,y):
                move(x,y)
                for down in (1,0):
                    ptr.test.XTestFakeButtonEvent(ptr.d, 1, down, 0)
                    ptr.lib.XSync(ptr.d, 0)
                    time.sleep(.05)
            def park():
                move(w*.15, h*.65)
                time.sleep(.45)
            def centers():
                return {name:(int(x),int(y)) for name,x,y in SYS.findall(trace())}
            def poses(mark=0):
                return [(label,tuple(map(int, steps.split(',')))) for label,steps in POSE.findall(trace()[mark:])]
            def last_width():
                return int(TRAY.findall(trace())[-1][0])
            def snapshot(name):
                width=w*s
                height=135*s
                stride,buf=probe.read((0,h*s-height,width,height))
                assert stride==width*4
                subprocess.run(['ffmpeg','-nostdin','-v','error','-y','-f','rawvideo',
                    '-pixel_format','bgr0','-video_size',f'{width}x{height}','-i','pipe:0',
                    '-frames:v','1','-threads','1',str(a.out/(name+'.png'))],
                    input=buf,check=True,timeout=15)
                return buf
            def assert_idle():
                # One possible clock update is allowed. A stuck hover loop
                # would continuously submit frames within this short period.
                before=len(trace())
                time.sleep(.35)
                assert len(poses(before)) <= 1, 'idle right-rack keeps submitting frames'
            def hover(name,point,key,expected_label):
                park()
                before_width=last_width()
                rest=snapshot(name+'-rest')
                mark=len(trace())
                move(*point)
                wait(lambda: any(label==expected_label for label,_ in poses(mark)),
                     'actual presented right tooltip '+expected_label)
                time.sleep(.25)
                frames=poses(mark)
                assert frames and all(len(p)==6 for _,p in frames)
                last=frames[-1][1]
                if a.reduced:
                    assert not any(last), ('reduced right rack grew',last)
                    assert last_width()==before_width
                else:
                    assert last[key]>80, (name,'no meaningful right growth',last)
                    assert last_width()>before_width, (name,'tray did not expand')
                    assert any(0 < p[key] < last[key] for _,p in frames), ('no intermediate frame',name,frames)
                shown=snapshot(name+'-hover')
                assert shown!=rest, 'right tooltip/pose did not change physical pixels'
                assert_idle()
                return {'growth':last[key], 'trayGrowth16':last_width()-before_width, 'label':expected_label}
            wait(lambda: len(centers())==2 and bool(poses()),'two system targets and presented right pose')
            park()
            results={}
            results['downloads']=hover('01-downloads',centers()['Downloads'],4,'Some(System(Downloads))')
            mark=len(trace())
            click(*centers()['Downloads'])
            # Downloads opens its real fixed right-shelf popup, not a fake
            # launch or a click on the neighboring Trash target.
            marker(a.downloads_popup_marker,mark)
            ptr.key('Escape')
            marker('dock downloads open=false',mark)
            park()
            results['trash']=hover('02-trash',centers()['Trash'],5,'Some(System(Trash))')
            mark=len(trace())
            click(*centers()['Trash'])
            marker('dock system open Trash',mark)
            marker('files trash open=true',mark)
            marker('client surface mapped',mark)
            pid=int(wait(lambda:LAUNCH.search(trace()[mark:]),'real Files child')[1])
            park()
            mark=len(trace())
            click(72,60)
            marker('window state minimized app=local.veyra.Files',mark)
            park()
            thumb=wait(lambda: THUMB.findall(trace()[mark:]),'real retained Files thumbnail')[-1]
            x,y,tw,th=map(int,thumb)
            results['thumbnail']=hover('03-thumbnail',(x+tw/2,y+th/2),2,'Some(Thumbnail(Files))')
            if not a.reduced:
                grown=tuple(map(int,THUMB.findall(trace())[-1]))
                assert grown[2]>tw and grown[3]>th, ('thumbnail did not actually enlarge',thumb,grown)
            else:
                grown=tuple(map(int,THUMB.findall(trace())[-1]))
                assert grown[2:]==(tw,th)
            mark=len(trace())
            click(grown[0]+grown[2]/2,grown[1]+grown[3]/2)
            marker('window state restored app=local.veyra.Files',mark)
            park()
            assert len(LAUNCH.findall(trace()))==1, 'thumbnail activation duplicated Files'
            assert (Path('/proc')/str(pid)/'exe').resolve().name=='veyra-files'
            assert fixture.read_text()=='Disposable right-rack fixture.\n'
            assert_idle()
            result={'theme':a.theme,'scale':s,'reduced':a.reduced,'items':results,
                    'thumbnailRestoreSamePid':pid,'fixtureUnchanged':True}
            (a.out/'result.json').write_text(json.dumps(result,indent=2)+'\n')
            print(json.dumps(result),flush=True)
        finally:
            if ptr:ptr.close()
            stop(proc)

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--theme',choices=['light','dark'],required=True)
    p.add_argument('--scale',type=int,choices=[1,2],required=True)
    p.add_argument('--out',type=Path,required=True)
    p.add_argument('--pack',type=Path)
    p.add_argument('--reduced',action='store_true')
    p.add_argument('--downloads-popup-marker',default='dock downloads open=true')
    run(p.parse_args())
