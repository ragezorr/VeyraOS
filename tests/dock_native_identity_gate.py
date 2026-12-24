#!/usr/bin/env python3
"""Visible native Dock regression. Authenticated Xvfb, test data, crops only."""
import argparse,ctypes,hashlib,json,os,re,subprocess,tempfile,time
from pathlib import Path
import numpy as np
from spotlight_live_smoke import setup,fast_keys,ANCHOR,QUERY,OPEN,CLOSED
from dock_stateful_live_smoke import safe_authentication,MENU_BOUNDS,MENU_ROW
from nested_smoke import Pointer
from native_control_capture import stop,move_pointer,verify_root_geometry
from notification_layout_live_smoke import compact_window
from notification_motion_smoke import FrameProbe

def main(a):
    safe_authentication()
    assert not os.environ.get('WAYLAND_DISPLAY') and not os.environ.get('WAYLAND_SOCKET')
    a.out.mkdir(parents=True,exist_ok=True)
    s=a.scale; w,h=(1000,670) if s==1 else (500,500); binary=a.binary.resolve(strict=True)
    sha=hashlib.sha256(binary.read_bytes()).hexdigest()
    result={'sha':sha,'scale':s,'theme':a.theme,'mode':a.mode}
    with tempfile.TemporaryDirectory(prefix='veyra-native-dock-') as td:
        stage=Path(td); env,_,_=setup(stage,a.theme)
        env.update(WINIT_X11_SCALE_FACTOR=str(s),VEYRA_PERF_TRACE='1',VEYRA_REDUCE_MOTION='0',
                   VEYRA_SYSTEM_CONTROLS='readonly',VEYRA_MONITOR_QA_TRACE='1',VEYRA_WINDOW_MOTION_TRACE='1')
        env['VEYRA_PARTIAL_REDRAW']=a.mode
        if a.pack is not None:env['VEYRA_COLLOID_ICON_THEME']=str(a.pack.resolve(strict=True))
        if s==2:env['WAYLAND_DEBUG']='client'
        log=stage/'desk.log'
        with log.open('w') as stream:
            proc=subprocess.Popen([binary,'--desktop'],cwd=binary.parent,env=env,stdout=stream,stderr=stream)
        p=None
        try:
            tr=lambda:log.read_text(errors='replace')
            def wait(pred,label,timeout=8):
                until=time.monotonic()+timeout
                while time.monotonic()<until and proc.poll() is None:
                    v=pred()
                    if v:return v
                    time.sleep(.025)
                raise AssertionError(label+'; '+str([q for q in tr().splitlines() if q.startswith(('dock ','window state','desktop spotlight','spotlight ','client surface'))][-18:]))
            def marker(text,n=0):return wait(lambda:text in tr()[n:],text)
            wait(lambda:'desktop frame ready' in tr(),'startup',35)
            p=Pointer();p.focus_outer();p.lib.XSync.argtypes=[ctypes.c_void_p,ctypes.c_int]
            compact_window(p,w*s,h*s);time.sleep(.4);verify_root_geometry(p,(w*s,h*s));f=FrameProbe(p)
            def move(x,y):move_pointer(p,round(s*x),round(s*y))
            def btn(which=1):
                for down in (1,0):
                    p.test.XTestFakeButtonEvent(p.d,which,down,0);p.lib.XSync(p.d,0);time.sleep(.04)
            def click(x,y,which=1):move(x,y);btn(which)
            def park():move(w*.72,h*.72)
            def frame(rect):
                x,y,ww,hh=rect
                stride,buf=f.read((x*s,y*s,ww*s,hh*s))
                return np.frombuffer(buf,np.uint8).reshape(hh*s,stride//4,4)[:,:ww*s,2::-1].copy()
            pitch=45 if w==1000 else 35
            dock_y=h-(35 if w==1000 else 27); centers=[w//2-pitch,w//2,w//2+pitch]
            band=(w//2-182,h-89,365,88)
            def snap(name,profile=False):
                # Xvfb's compact physical input range limits this public 2x fixture.
                # Expand only while acquiring settled (unhovered) Dock pixels, with
                # real buffers, same logical width, no client rows behind the Dock.
                expose=s==2 and not profile
                if expose:compact_window(p,w*s,670*s);time.sleep(.34)
                time.sleep(.36);im=frame((band[0],670-89,band[2],band[3]) if expose else band);subprocess.run(['ffmpeg','-v','error','-y','-f','rawvideo','-pix_fmt','rgb24','-s',f'{im.shape[1]}x{im.shape[0]}','-i','pipe:0','-frames:v','1','-threads','1',str(a.out/(name+'.png'))],input=im.tobytes(),check=True)
                if expose:compact_window(p,w*s,h*s);time.sleep(.36)
                return im
            def menu(x,y=None):
                if y is None:y=dock_y
                n=len(tr());click(x,y,3)
                m=wait(lambda:MENU_BOUNDS.search(tr()[n:]),'Dock menu at '+str(x),3)
                time.sleep(.12)
                entries=MENU_ROW.findall(tr()[n:])
                return (m[1],{r[1]:(int(r[2]),int(r[3])) for r in entries if r[2]})
            def dismiss():p.key('Escape');park();time.sleep(.22)
            def menu_identity(xs):
                observed=[]
                for x in xs:
                    ident,_=menu(x);observed.append(ident);dismiss()
                return observed
            def dotdiff(left,right):
                return int(np.any(left!=right,axis=2).sum())
            park();rest=snap('01-initial')
            init=menu_identity(centers)
            assert init==['local.veyra.'+n for n in ('Files','Notes','Settings')],init
            result['initialMenuIds']=init
            wait(lambda:ANCHOR.search(tr()),"Spotlight anchor");anchor=tuple(map(int,ANCHOR.findall(tr())[-1]))
            n=len(tr());click(*anchor);marker(OPEN,n);fast_keys(p,'monitor')
            wait(lambda:QUERY+'7\n' in tr()[n:] and re.search(r'native=1 apps=0 files=0',tr()[n:]),'monitor search');time.sleep(.15)
            n=len(tr());fast_keys(p,['Return']);marker(CLOSED,n);marker('client surface mapped',n)
            pid=int(wait(lambda:re.search(r'(?:spotlight monitor launch|dock launch local\.veyra\.Monitor) pid=(\d+)',tr()[n:]),'monitor launched')[1])
            assert os.path.samefile('/proc/%d/exe'%pid,binary.parent/'veyra-monitor')
            marker('monitor sample:',n);park();mon=snap('02-monitor')
            diff=dotdiff(rest,mon);result['monitorMapChangedDockPixels']=diff
            if s==2:marker('set_buffer_scale(2)',n)
            if a.baseline:
                assert diff==0, ('unexpected visible changed Dock',diff)
                assert menu_identity(centers)==init
                click(49,60);wait(lambda:not Path('/proc/%d/exe'%pid).exists(),'close Monitor');park();snap('03-monitor-closed')
            else:
                assert diff>160*s*s,diff
                candidate=[round(w/2+(i-1.5)*pitch) for i in range(4)]
                ids=menu_identity(candidate);result['runningMenuIds']=ids
                assert ids==init+['local.veyra.Monitor'],ids
                park();without_hover=snap('02-monitor-rest-compact',True);n=len(tr());move(candidate[-1],dock_y);hover=snap('03-monitor-hover',True)
                assert dotdiff(hover,without_hover)>80*s*s and 'label=' in tr()[n:]
                ident,rows=menu(candidate[-1]);result['monitorMenuRows']=sorted(rows);assert ident==ids[-1] and 'window' in rows
                click(*rows['window']);marker('dock menu open=false');park()
                n=len(tr());click(72,60);marker('window state minimized app=local.veyra.Monitor',n);park();snap('04-minimized')
                m=re.search(r'window state minimized app=local\.veyra\.Monitor[^\n]+',tr()[n:])
                # Center of fourth icon, before the extra thumbnail to the right.
                n=len(tr());click(w//2+round(.84*pitch),dock_y);marker('window state restored app=local.veyra.Monitor',n);park()
                assert os.path.samefile('/proc/%d/exe'%pid,binary.parent/'veyra-monitor')
                snap('05-restored')
                ident,rows=menu(candidate[-1]);quit_point=next((rows[k] for k in ('quit','close','close-windows','close-app','quit-app') if k in rows),None)
                assert quit_point,(ident,rows)
                click(*quit_point);wait(lambda:not Path('/proc/%d/exe'%pid).exists(),'close Monitor using real context menu');park()
                end=snap('06-monitor-closed');assert dotdiff(rest,end)==0,(dotdiff(rest,end),result)
            def activation_sample():
                # A real click from an already settled hover. Only the blue
                # interior of the icon is tracked, not its tooltip/glass, shadow or dot.
                move(centers[0],dock_y);time.sleep(.6)
                epoch=time.monotonic()
                def sample():
                    region=(centers[0]-pitch, dock_y-90, 2*pitch-1, 114)
                    arr=frame(region).astype(np.int16)
                    mask=(arr[:,:,2]-arr[:,:,0]>75)&(arr[:,:,1]-arr[:,:,0]>20)
                    yy,xx=np.nonzero(mask)
                    assert len(yy)>25*s*s,(len(yy),region)
                    return [round((time.monotonic()-epoch)*1000,1),int(yy.min()),int(yy.max()),int(len(yy))]
                rows=[sample()]
                for down in (1,0):
                    p.test.XTestFakeButtonEvent(p.d,1,down,0);p.lib.XSync(p.d,0)
                while time.monotonic()-epoch<.85:
                    rows.append(sample());time.sleep(.008)
                return {'samples':rows,'topExcursionPhysical':int(rows[0][1]-min(r[1] for r in rows)),
                    'bottomExcursionPhysical':int(rows[0][2]-min(r[2] for r in rows))}
            n=len(tr());result['coldArtwork']=activation_sample();marker('dock launch local.veyra.Files pid=',n);marker('client surface mapped',n);park();files=snap('07-files-open')
            result['filesOpenChangedDockPixels']=dotdiff(rest,files);assert result['filesOpenChangedDockPixels']>0
            assert menu_identity(centers)==init
            n=len(tr());result['warmArtwork']=activation_sample();marker('dock focus local.veyra.Files',n)
            assert tr().count('dock launch local.veyra.Files pid=')==1
            result['filesActivation']='same PID'; result['readback']='authenticated software Xvfb'
            result['launchAndState']=[l for l in tr().splitlines() if l.startswith(('window state ','spotlight monitor launch','dock launch local.veyra.','dock focus local.veyra.'))]
            result['damagePaths']={k:tr().count('desktop damage path='+k) for k in ('full','partial')}
            result['steps']='PASS'
        finally:
            if p:p.close()
            stop(proc)
            (a.out/'result.json').write_text(json.dumps(result,indent=2))
    print(json.dumps(result),flush=True)
if __name__=='__main__':
    ap=argparse.ArgumentParser();ap.add_argument('--binary',type=Path,required=True);ap.add_argument('--out',type=Path,required=True);ap.add_argument('--baseline',action='store_true')
    ap.add_argument('--theme',choices=('light','dark'),required=True);ap.add_argument('--scale',type=int,choices=(1,2),required=True);ap.add_argument('--mode',choices=('on','off','auto'),required=True)
    ap.add_argument('--pack',type=Path,help='explicit approved local icon pack')
    main(ap.parse_args())
