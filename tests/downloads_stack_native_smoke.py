#!/usr/bin/env python3
"""Actual Downloads grid: missing/empty, safe chosen file, stale refusal, footer.
Private disposable Xvfb, XDG and synthetic MIME handler only.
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
SYS=re.compile(r'dock system item Downloads center=(-?\d+),(-?\d+)')
CELL=re.compile(r'dock downloads cell index=(\d+) center=(-?\d+),(-?\d+)')
GRID=re.compile(r'dock downloads open=true status=(\w+) count=(\d+) x=(-?\d+) y=(-?\d+) w=(\d+) h=(\d+)')

def run(a):
    safe_authentication()
    assert not os.environ.get('WAYLAND_DISPLAY') and not os.environ.get('WAYLAND_SOCKET')
    a.out.mkdir(parents=True,exist_ok=False)
    s=a.scale; w,h=(1000,670) if s==1 else (500,500)
    with tempfile.TemporaryDirectory(prefix='veyra-download-stack-') as tmp:
        stage=Path(tmp); env=prepare(stage,a.theme)
        env.pop('VEYRA_DOCK_SYSTEM_ITEMS',None);env.pop('VEYRA_NATIVE_LIFECYCLE',None)
        env.update(VEYRA_TEST_XVFB='1',WINIT_X11_SCALE_FACTOR=str(s),VEYRA_REDUCE_MOTION='1',VEYRA_SYSTEM_CONTROLS='readonly',VEYRA_PERF_TRACE='1',DBUS_SYSTEM_BUS_ADDRESS=f'unix:path={stage}/no-system-bus',DBUS_SESSION_BUS_ADDRESS=f'unix:path={stage}/no-session-bus')
        if a.pack:env['VEYRA_COLLOID_ICON_THEME']=str(a.pack.resolve(strict=True))
        downloads=stage/'fixture'/'Downloads'; chosen=downloads/'QA open this.txt'; record=stage/'opened.jsonl'
        for name in ['only-data','only-config']:(stage/name).mkdir(mode=0o700)
        env.update(XDG_DATA_DIRS=str(stage/'only-data'),XDG_CONFIG_DIRS=str(stage/'only-config'),GIO_USE_VFS='local')
        apps=stage/'data'/'applications';apps.mkdir()
        script=stage/'handler.py'
        script.write_text('import sys,json\nfrom pathlib import Path\nfrom urllib.parse import urlparse,unquote\nu=urlparse(sys.argv[1])\np=Path(unquote(u.path) if u.scheme else sys.argv[1])\n'+f'assert str(p)=={str(chosen)!r}\nwith Path({str(record)!r}).open("a") as f: f.write(json.dumps(p.name)+"\\n")\n')
        (apps/'veyra-qa.desktop').write_text(f'[Desktop Entry]\nType=Application\nName=Fixture open observer\nExec=/usr/bin/python3 {script} %f\nMimeType=text/plain;\nTerminal=false\n')
        (apps/'mimeinfo.cache').write_text('[MIME Cache]\ntext/plain=veyra-qa.desktop;\n')
        (stage/'config'/'mimeapps.list').write_text('[Default Applications]\ntext/plain=veyra-qa.desktop;\n')
        log=a.out/'native.log'
        with log.open('w') as stream:
            proc=subprocess.Popen([ROOT/'target/debug/veyra-compositor','--desktop'],env=env,cwd=ROOT,stdout=stream,stderr=stream)
        ptr=None
        try:
            wait_log(proc,log,'desktop frame ready',timeout=35)
            ptr=Pointer();ptr.focus_outer();compact_window(ptr,w*s,h*s);time.sleep(.4);verify_root_geometry(ptr,(w*s,h*s))
            ptr.lib.XSync.argtypes=[C.c_void_p,C.c_int];probe=FrameProbe(ptr)
            def trace():return log.read_text(errors='replace')
            def wait(pred,why):return wait_for(proc,log,pred,why,timeout=12)
            def marker(x,mark=0):return wait(lambda:x in trace()[mark:],x)
            def move(x,y):move_pointer(ptr,round(x*s),round(y*s))
            def click(x,y):
                move(x,y)
                for down in (1,0):ptr.test.XTestFakeButtonEvent(ptr.d,1,down,0);ptr.lib.XSync(ptr.d,0);time.sleep(.05)
            def close():
                mark=len(trace());ptr.key('Escape');marker('dock downloads open=false',mark);time.sleep(.2)
            def stack(status,count):
                mark=len(trace());click(*map(int,SYS.findall(trace())[-1]));marker(f'dock downloads open=true status={status} count={count}',mark);time.sleep(.25);return mark
            def snap(name,mark):
                _,_,x,y,bw,bh=GRID.findall(trace()[mark:])[-1];x,y,bw,bh=map(int,(x,y,bw,bh));x=max(0,x-16);y=max(0,y-16);bw=min(w-x,bw+32);bh=min(h-y,bh+44)
                stride,buf=probe.read((x*s,y*s,bw*s,bh*s));assert stride==bw*s*4
                subprocess.run(['ffmpeg','-nostdin','-v','error','-y','-f','rawvideo','-pixel_format','bgr0','-video_size',f'{bw*s}x{bh*s}','-i','pipe:0','-frames:v','1','-threads','1',str(a.out/(name+'.png'))],input=buf,check=True,timeout=15)
            def cell(i,mark):return [(int(x),int(y)) for n,x,y in CELL.findall(trace()[mark:]) if int(n)==i][-1]
            wait(lambda:SYS.search(trace()),'system Downloads target')
            m=stack('Missing',0);snap('missing',m);close()
            downloads.mkdir();m=stack('Ready',0);snap('empty',m);close()
            (downloads/'Older folder').mkdir();(downloads/'QA old.txt').write_text('fixture only');chosen.write_text('approved fixture');os.utime(chosen,ns=(time.time_ns()+1_000_000_000,time.time_ns()+1_000_000_000))
            (downloads/'outside link').symlink_to('/etc/passwd');os.mkfifo(downloads/'pipe');(downloads/'.hidden').write_text('hidden fixture')
            m=stack('Ready',3);snap('grid',m)
            # CPU quiescence: after settling, no render stream for the open grid.
            frames=trace().count('dock perf interval_us=');time.sleep(.8);assert trace().count('dock perf interval_us=')-frames<=2
            ptr.key('Down');ptr.key('Return');marker('dock downloads file-open success=1',m);marker('dock downloads open=false',m)
            wait(lambda:record.is_file() and json.loads(record.read_text().splitlines()[0])==chosen.name,'exact fixture file reached private handler')
            m=stack('Ready',3);chosen.write_text('changed after captured snapshot');click(*cell(0,m));marker('dock downloads file-open success=0',m);marker('status=OpenFailed',m);snap('stale-refused',m);assert len(record.read_text().splitlines())==1
            close();m=stack('Ready',3);click(*cell(12,m));marker('dock system open Downloads',m);marker('client surface mapped',m)
            assert chosen.read_text()=='changed after captured snapshot';assert len(record.read_text().splitlines())==1
            (a.out/'result.json').write_text(json.dumps(dict(theme=a.theme,scale=s,missing=True,empty=True,exactFile=True,staleRefused=True,footer=True,quietIdle=True),indent=2)+'\n')
            print('PASS Downloads native stack, safe exact file and stale refusal, footer, quiet idle',a.theme,s,flush=True)
        finally:
            if ptr:ptr.close()
            stop(proc)
if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--theme',choices=('light','dark'),required=True);p.add_argument('--scale',type=int,choices=(1,2),required=True);p.add_argument('--out',type=Path,required=True);p.add_argument('--pack',type=Path);run(p.parse_args())
