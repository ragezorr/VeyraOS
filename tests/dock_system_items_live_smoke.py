#!/usr/bin/env python3
"""Right-side Dock, true Files navigation and both thumbnail modes."""
import argparse,ctypes as C,json,os,re,subprocess,tempfile,time
from pathlib import Path
from dock_stateful_live_smoke import safe_authentication
from file_menu_smoke import prepare,ROOT
from native_control_capture import stop,verify_root_geometry,move_pointer,wait_log
from nested_smoke import Pointer
from notification_motion_smoke import FrameProbe
from notification_layout_live_smoke import compact_window
from window_state_smoke import wait_for

SYS=re.compile(r'dock system item (Downloads|Trash) center=(-?\d+),(-?\d+)')
THUMB=re.compile(r'window dock thumbnail app=local\.veyra\.Files at=(\d+),(\d+) size=(\d+)x(\d+)')
LAUNCH=re.compile(r'dock launch local\.veyra\.Files pid=(\d+)')

def run(a):
    safe_authentication()
    assert not os.environ.get('WAYLAND_DISPLAY') and not os.environ.get('WAYLAND_SOCKET')
    a.out.mkdir(parents=True,exist_ok=False)
    s=a.scale; w,h=(1000,670) if s==1 else (500,500)
    with tempfile.TemporaryDirectory(prefix='veyra-system-dock.') as td:
        stage=Path(td);env=prepare(stage,a.theme)
        # Real default: do not turn off system items or managed lifecycle.
        env.pop('VEYRA_DOCK_SYSTEM_ITEMS',None);env.pop('VEYRA_NATIVE_LIFECYCLE',None)
        env.update(VEYRA_TEST_XVFB='1', WINIT_X11_SCALE_FACTOR=str(s),VEYRA_REDUCE_MOTION='1',
                   VEYRA_WINDOW_MOTION_TRACE='1',VEYRA_SYSTEM_CONTROLS='readonly',
                   DBUS_SESSION_BUS_ADDRESS=f'unix:path={stage}/no-bus',
                   DBUS_SYSTEM_BUS_ADDRESS=f'unix:path={stage}/no-bus')
        if a.pack:env['VEYRA_COLLOID_ICON_THEME']=str(a.pack.resolve(strict=True))
        downloads=stage/'fixture'/'Downloads';downloads.mkdir()
        file=downloads/'Only in downloads.txt';file.write_text('Private disposable fixture.\n')
        log=a.out/'native.log'
        with log.open('w') as stream:
            proc=subprocess.Popen([ROOT/'target/debug/veyra-compositor','--desktop'],env=env,cwd=ROOT,stdout=stream,stderr=stream)
        ptr=None
        try:
            wait_log(proc,log,'desktop frame ready',timeout=35)
            ptr=Pointer();ptr.focus_outer();compact_window(ptr,w*s,h*s);time.sleep(.4)
            verify_root_geometry(ptr,(w*s,h*s))
            ptr.lib.XSync.argtypes=[C.c_void_p,C.c_int]
            probe=FrameProbe(ptr)
            def trace():return log.read_text(errors='replace')
            def wait(pred,why):return wait_for(proc,log,pred,why,timeout=10)
            def marker(x,mark=0):return wait(lambda:x in trace()[mark:],x)
            def move(x,y):move_pointer(ptr,round(x*s),round(y*s))
            def click(x,y):
                move(x,y)
                for down in (1,0):
                    ptr.test.XTestFakeButtonEvent(ptr.d,1,down,0);ptr.lib.XSync(ptr.d,0);time.sleep(.05)
            def park():move(w*.2,h*.65);time.sleep(.38)
            def centers():
                return {name:(int(x),int(y)) for name,x,y in SYS.findall(trace())}
            def open_downloads_through_stack(center,mark):
                click(*center)
                marker('dock downloads open=true status=Ready count=1',mark)
                footer=wait(lambda: re.findall(r'dock downloads cell index=12 center=(-?\d+),(-?\d+)',trace()[mark:]),'stack Open in Files footer')[-1]
                click(*map(int,footer));marker('dock system open Downloads',mark)
            def snap(name):
                # All pixels remain within the authenticated isolated display.
                width=w*s;height=110*s;stride,buf=probe.read((0,h*s-height,width,height))
                assert stride==width*4
                subprocess.run(['ffmpeg','-nostdin','-v','error','-y','-f','rawvideo','-pixel_format','bgr0','-video_size',f'{width}x{height}','-i','pipe:0','-frames:v','1','-threads','1',str(a.out/(name+'.png'))],input=buf,check=True,timeout=15)
            wait(lambda:len(centers())==2,'two real system targets');park()
            initial=centers();assert initial['Downloads'][0]<initial['Trash'][0]
            snap('01-system-dock')
            mark=len(trace());open_downloads_through_stack(initial['Downloads'],mark)
            marker('nav depth=1 entries=1 unavailable=false',mark)
            marker('client surface mapped',mark);park()
            pid=int(wait(lambda: LAUNCH.search(trace()[mark:]),'native Files launch')[1])
            assert (Path('/proc')/str(pid)/'exe').resolve().name=='veyra-files'
            mark=len(trace());click(*centers()['Trash']);marker('dock system open Trash',mark);marker('files trash open=true',mark);park()
            mark=len(trace());open_downloads_through_stack(centers()['Downloads'],mark);marker('nav depth=1 entries=1 unavailable=false',mark);park()
            assert len(LAUNCH.findall(trace()))==1
            # The right-side thumbnail must be clickable and restore the same Files.
            mark=len(trace());click(72,60);marker('window state minimized app=local.veyra.Files',mark);park()
            thumb=wait(lambda:THUMB.findall(trace()[mark:]),'painted thumbnail')[-1]
            x,y,tw,th=map(int,thumb)
            assert centers()['Downloads'][0]<x+tw/2<centers()['Trash'][0]
            snap('02-minimized-thumbnail')
            mark=len(trace());click(x+tw/2,y+th/2);marker('window state restored app=local.veyra.Files',mark);park()
            assert len(LAUNCH.findall(trace()))==1
            # Turn on minimize into icon through the same authenticated
            # persistent file used by Settings; UI separately tested.
            pref=stage/'config'/'veyra'/'dock-preferences'
            pref.parent.mkdir(mode=0o700,exist_ok=True)
            staged=pref.with_name('dock-preferences-qa.tmp')
            staged.write_text('VEYRA-DOCK-PREFERENCES-1\nsize=100\nmagnification=100\nauto-hide=0\nindicators=1\nminimize-into-app=1\n')
            staged.chmod(0o600);prefs_mark=len(trace());os.replace(staged,pref)
            marker('minimize-into-app=1',prefs_mark);time.sleep(.4)
            mark=len(trace());click(72,60);marker('window state minimized app=local.veyra.Files',mark);park()
            assert not THUMB.findall(trace()[mark:]),'thumbnail remained in minimize-into-app mode'
            snap('03-minimized-in-app')
            d,t=centers()['Downloads'],centers()['Trash'];pitch=t[0]-d[0]
            files_x=d[0]-3*pitch-min(w//16,8)
            mark=len(trace());click(files_x,d[1]);marker('window state restored app=local.veyra.Files',mark);park()
            assert len(LAUNCH.findall(trace()))==1 and (Path('/proc')/str(pid)/'exe').exists()
            assert file.read_text()=='Private disposable fixture.\n' and sorted(x.name for x in downloads.iterdir())==[file.name]
            snap('04-restored')
            result={'theme':a.theme,'scale':s,'downloadsOpened':True,'trashOpened':True,'thumbnailRestored':True,'minimizeIntoAppRestored':True,'samePid':pid,'fixtureUnchanged':True,'initialSystemCenters':initial}
            (a.out/'result.json').write_text(json.dumps(result,indent=2)+'\n')
            print(json.dumps(result),flush=True)
        finally:
            if ptr:ptr.close()
            stop(proc)

if __name__=='__main__':
    parser=argparse.ArgumentParser()
    parser.add_argument('--theme',choices=['light','dark'],required=True)
    parser.add_argument('--scale',type=int,choices=[1,2],required=True)
    parser.add_argument('--out',type=Path,required=True)
    parser.add_argument('--pack',type=Path)
    run(parser.parse_args())
