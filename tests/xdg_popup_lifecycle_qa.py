#!/usr/bin/env python3
"""Independent private real xdg-shell popup lifecycle gate; never touches the host session."""
import argparse,ctypes as C,hashlib,json,os,re,shlex,subprocess,tempfile,time
from pathlib import Path
import numpy as np
from dock_stateful_live_smoke import safe_authentication
from native_control_capture import move_pointer,stop,verify_root_geometry
from nested_smoke import Pointer
from notification_layout_live_smoke import compact_window
from notification_motion_smoke import FrameProbe
from window_decoration_live_smoke import HEADER_TRACE,prepare_fixture
from dock_partial_pixel_compare import write_png
COLORS=[(235,37,142),(39,172,52),(49,125,135)]
def run(a):
    hw=bool(os.environ.get('VEYRA_HEADLESS_GPU_RUNTIME'))
    if hw:
        from headless_gpu_workload import validate
        validate()
    else:safe_authentication()
    w,h,s=500,500,a.scale;W,H=w*s,h*s;q=a.out;q.mkdir(parents=True,exist_ok=True)
    assert not (q/'result.json').exists();t0=time.monotonic()
    log=q/'render.log';elog=q/'peer-events.log'
    binary=a.binary.resolve(strict=True)
    result={'sha256':hashlib.sha256(binary.read_bytes()).hexdigest(),'scale':s,'theme':a.theme,'mode':a.mode,'frames':{},'events':{},'sections':{},'failures':[]}
    def report(): (q/'result.json').write_text(json.dumps(result,indent=2)+'\n')
    with tempfile.TemporaryDirectory(prefix='veyra-dock-catalog.',dir='/tmp') as tmp:
        st=Path(tmp);en=prepare_fixture(st,a.theme,popup=True);en.update(VEYRA_CAPTURE_SIZE=f'{w}x{h}',WINIT_X11_SCALE_FACTOR=str(s),VEYRA_PERF_TRACE='1',
            VEYRA_SYSTEM_CONTROLS='readonly',VEYRA_REDUCE_MOTION='1',VEYRA_PARTIAL_REDRAW=a.mode)
        if hw:en.pop('LIBGL_ALWAYS_SOFTWARE',None);en.pop('GALLIUM_DRIVER',None)
        if a.frame_callbacks:en['VEYRA_QA_POPUP_FRAMES']='1'
        compositor=peer=ptr=None;peers=[];events=st/'decoration-peer-server.events';selected={}
        txt=lambda f:f.read_text(errors='replace') if f.is_file() else ''
        def wait(fn,msg,duration=3):
            end=time.monotonic()+duration
            while time.monotonic()<end:
                val=fn()
                if val:return val
                if compositor.poll() is not None:break
                time.sleep(.014)
            raise AssertionError(msg+'; '+txt(events)[-270:])
        pw=None
        try:
            with log.open('w') as f:compositor=subprocess.Popen([binary,'--desktop'],env=en,stdin=subprocess.DEVNULL,stdout=f,stderr=f)
            wait(lambda:f'desktop frame ready {W}x{H}' in txt(log),'first compositor frame',45)
            ptr=Pointer();ptr.focus_outer();ptr.lib.XSync.argtypes=[C.c_void_p,C.c_int]
            compact_window(ptr,W,H);time.sleep(.15);verify_root_geometry(ptr,(W,H));fb=FrameProbe(ptr)
            # In rooted accelerated Xwayland the root pixmap need not be the
            # presenting client's actual front pixmap. Inspect both separately.
            root_fb=fb
            pw=None
            if hw:
                focused=C.c_ulong();revert=C.c_int();ptr.lib.XGetInputFocus.argtypes=[C.c_void_p,C.POINTER(C.c_ulong),C.POINTER(C.c_int)]
                ptr.lib.XGetInputFocus(ptr.d,C.byref(focused),C.byref(revert));title=C.c_char_p()
                assert ptr.lib.XFetchName(ptr.d,focused,C.byref(title)) and title.value.startswith(b'Veyra')
                ptr.lib.XFree(title)
                fb=FrameProbe(ptr);fb.root=focused.value;result['intel_readback']='direct Veyra X11 window'
                if a.witness:
                    from headless_gpu_workload import validate
                    assert validate()['output_witness']
                    mon=st/'xcb-present-events'
                    subprocess.run(['cc','-std=c11','-Wall','-Wextra','-Werror',Path(__file__).resolve().with_name('intel_present_witness.c'),'-o',mon,'-lxcb','-lxcb-present'],check=True,timeout=10)
                    with (q/'x-present.log').open('w') as xn:pw=subprocess.Popen([mon,str(focused.value)],stdout=xn,stderr=xn,stdin=subprocess.DEVNULL)
                    wait(lambda:'ready' in txt(q/'x-present.log'),'X Present monitor ready')
            pen={**en,'WAYLAND_DISPLAY':re.search(r'^VEYRA_WAYLAND_DISPLAY=(.+)$',txt(log),re.M)[1]}
            for k in ('DISPLAY','WAYLAND_SOCKET','XAUTHORITY','LD_LIBRARY_PATH','LD_PRELOAD'):pen.pop(k,None)
            weston_out=None
            if a.presented:
                from private_weston_capture import WestonOutput
                weston_out=WestonOutput(W,H);result['intel_readback']='authoritative private Weston framebuffer (not XGetImage)'
            def frame():
                if weston_out:return weston_out.read()
                stride,data=fb.read((0,0,W,H));return np.frombuffer(data,np.uint8).reshape(H,stride//4,4)[:,:W,:3][:,:,::-1].copy()
            def sample(name,store=True):
                rgb=frame();sides=[];counts=[]
                for c in COLORS:
                    yy,xx=np.where(np.all(rgb==c,axis=2));counts.append(len(xx));sides.append([int(min(xx)),int(min(yy)),int(max(xx)+1),int(max(yy)+1)] if len(xx) else None)
                out={'ink':counts,'bounds':sides,'hash':hashlib.sha256(rgb).hexdigest()}
                if store:
                    if hw:
                        stride,buf=root_fb.read((0,0,W,H));rr=np.frombuffer(buf,np.uint8).reshape(H,stride//4,4)[:,:W,:3][:,:,::-1]
                        out['root_vs_weston_pixels' if weston_out else 'root_vs_window_pixels']=int(np.any(rr!=rgb,axis=2).sum())
                    result['frames'][name]=out;selected[name]=rgb
                return out
            def output_witness(name):
                # A parent capture may itself request a parent repaint. Record X and
                # completed Present serials before and after; never drive guest input.
                from headless_gpu_workload import validate
                m=validate();assert m['output_witness']
                priv=Path(os.environ['VEYRA_HEADLESS_GPU_RUNTIME']);wx=Path(os.readlink(f'/proc/{m["weston"]}/exe')); tool=wx.with_name('weston-screenshooter')
                sec=priv/('capture-'+name);sec.mkdir(mode=0o700)
                ee={'XDG_RUNTIME_DIR':str(priv/'runtime'),'WAYLAND_DISPLAY':'wayland-gpu-test','HOME':str(sec),'PATH':'/usr/bin','LANG':'C','LD_LIBRARY_PATH':str(wx.parent.parent/'lib')}
                def serials():return txt(q/'x-present.log').splitlines()[-4:]
                f=frame();before=sample(name+'-X-before',False);ts=time.monotonic()
                e={'x_before':before,'start_monotonic':ts,'serial_before':serials(),'submitted_before':txt(log).count('desktop damage path=')}
                p=subprocess.run([tool,'--verbose','--source-type=framebuffer'],env=ee,cwd=sec,stdin=subprocess.DEVNULL,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,timeout=6)
                e['weston_status']=p.returncode;e['capture_message']=p.stdout.decode(errors='replace')[-300:]
                after=frame();e['after_monotonic']=time.monotonic();e['x_changed_during_capture']=int(np.any(f!=after,axis=2).sum());e['x_after']=sample(name+'-X-after',False)
                imgs=list(sec.glob('*.png'))
                if p.returncode==0 and len(imgs)==1:
                    convert=subprocess.check_output(['ffmpeg','-nostdin','-loglevel','error','-i',imgs[0],'-pix_fmt','rgb24','-frames:v','1','-threads','1','-f','rawvideo','-'],timeout=6)
                    ww=np.frombuffer(convert,np.uint8).reshape(H,W,3);e['weston_ink']=[int(np.all(ww==c,axis=2).sum()) for c in COLORS]
                    e['weston_vs_x_before']=int(np.any(ww!=f,axis=2).sum());e['weston_vs_x_after']=int(np.any(ww!=after,axis=2).sum())
                    (q/('W-'+name+'.png')).write_bytes(imgs[0].read_bytes());write_png(q/('X-'+name+'.png'),f)
                e['serial_after']=serials();e['submitted_after']=txt(log).count('desktop damage path=')
                result.setdefault('witness',{})[name]=e
            def start():
                nonlocal peer
                before=len(txt(events));peers.append(subprocess.Popen([st/'decoration-peer','server'],env=pen,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL));peer=peers[-1]
                wait(lambda:'commit mode=2' in txt(events)[before:],'valid SSD mapping')
                wait(lambda:sample('unused',False)['ink'][2]>0,'real parent pixels')
            def key(k,expect=''):
                off=len(txt(events));ptr.key(k)
                if expect:wait(lambda:expect in txt(events)[off:],expect)
            def click(x,y,b=1):
                move_pointer(ptr,x,y);ptr.test.XTestFakeButtonEvent(ptr.d,b,1,0);ptr.lib.XSync(ptr.d,0);time.sleep(.025);ptr.test.XTestFakeButtonEvent(ptr.d,b,0,0);ptr.lib.XSync(ptr.d,0)
            def click_role(pt,i,b=1):
                of=len(txt(events));click(*pt,b);needle=f'hit-role={i} state=1 button={272 if b==1 else 273}'
                wait(lambda:needle in txt(events)[of:],needle);result['events'][needle]=True
            def state(name,test,allowed=1.4):
                # The probe reads the private output and sends no input; never cause a repaint just to pass.
                start=time.monotonic()
                try:wait(lambda:test(sample(name,False)),name,allowed)
                except AssertionError:
                    if a.real_sequence and a.witness:output_witness(name)
                    raise
                finally:sample(name)
                result['frames'][name]['observed_ms']=round((time.monotonic()-start)*1000,1)
                return result['frames'][name]
            z=lambda r:r['ink'][0]==r['ink'][1]==0
            root=lambda r:r['ink'][0]==96*54*s*s
            leaf=lambda r:r['ink'][1]==55*31*s*s
            def root_open(name):
                key('F7','sync-popup-map');return state(name,root)
            def event_action(fn,expected):
                off=len(txt(events));fn();wait(lambda:expected in txt(events)[off:],expected)
            def apart(a,b,roi):
                x1,y1,x2,y2=roi;return int(np.any(selected[a][y1:y2,x1:x2]!=selected[b][y1:y2,x1:x2],axis=2).sum())
            def stop_peer():
                if peer and peer.poll() is None:peer.terminate();peer.wait(timeout=3)
                wait(lambda:sample('unused',False)['ink'][2]==0,'parent teardown',2)
            def simple():
                start();sample('parent')
                ref=root_open('open');x1,y1,x2,y2=ref['bounds'][0];roi=(x1,y1,x2,y2)
                key('F7','sync-popup-destroy')
                if a.baseline:
                    time.sleep(.35);sample('destroy_350ms');time.sleep(.55);sample('destroy_900ms')
                    result['unchanged_after_destroy']=apart('open','destroy_900ms',roi)
                    write_png(q/'opened.png',selected['open'][y1-12*s:y2+12*s,x1-12*s:x2+12*s])
                    write_png(q/'after-destroy.png',selected['destroy_900ms'][y1-12*s:y2+12*s,x1-12*s:x2+12*s])
                    assert result['frames']['destroy_900ms']['ink'][0]==96*54*s*s,'old ghost did not reproduce'
                    return
                state('destroyed',z);result['restored_backdrop_diff']=apart('parent','destroyed',roi);assert result['restored_backdrop_diff']==0
                for k in ('open','destroyed'):
                    write_png(q/(k+'.png'),selected[k][max(0,y1-12*s):y2+12*s,max(0,x1-12*s):x2+12*s])
            def non_grab():
                start();sample('nongrab-parent');ref=root_open('reopened');x1,y1,_,_=ref['bounds'][0]
                click_role((x1+10*s,y1+10*s),0)
                key('F8');time.sleep(.04);result['events']['key_non_grab']=re.findall(r'key-role=(-?\d+)',txt(events))[-1:]
                checkpoint=len(txt(events));key('r','repositioned-token=73')
                moved=state('repositioned',lambda f:root(f) and f['bounds'][0][0]!=x1)
                wait(lambda:'sync-popup-map' in txt(events)[checkpoint:],'committed repositioned geometry')
                time.sleep(.09)
                seg=txt(events)[checkpoint:]
                assert seg.count('repositioned-token=73')==1 and seg.count('popup-buffer-committed')==1,seg
                result['events']['reposition_token_and_configures']=[73,seg.count('popup-buffer-committed')]
                rroi=tuple(ref['bounds'][0]);result['events']['reposition_old_pixels_changed']=apart('nongrab-parent','repositioned',rroi)
                assert result['events']['reposition_old_pixels_changed']==0
                key('F4','sync-nested-map');child=state('nested',leaf);xi,yi,xe,ye=child['bounds'][1]
                click_role((xe-6*s,ye-6*s),1)
                key('F4','sync-nested-destroy');state('child-close',lambda f:root(f) and f['ink'][1]==0)
                key('F4','sync-nested-map');state('nested-before-unmap',leaf)
                key('F5','sync-popup-unmap');state('null-buffer-unmap',z)
                # The protocol may already have dismissed the popup on null unmap;
                # use a distinct live client for parent lifetime scenarios below.
            def grabs():
                start();original=sample('grab-parent');rx,ry,_,_=original['bounds'][2]
                click_role((rx+19*s,ry+45*s),-1)
                def open_grab():click_role((rx+19*s,ry+45*s),-1,3)
                event_action(open_grab,'popup-grab-request')
                grabbed=state('grab',root);xg,yg,_,_=grabbed['bounds'][0]
                click_role((xg+15*s,yg+15*s),0)
                key('F8');time.sleep(.035);result['events']['key_grab']=re.findall(r'key-role=(-?\d+)',txt(events))[-1:]
                assert result['events']['key_grab']==['0'],'grabbed popup did not receive focused keyboard probe'
                event_action(lambda:click_role((xg+15*s,yg+15*s),0,3),'nested-grab-request');gc=state('nested-grab',leaf)
                click_role((gc['bounds'][1][2]-4*s,gc['bounds'][1][3]-4*s),1)
                event_action(lambda:click(3*s,95*s),'popup-done');state('outside-dismiss',z)
                click_role((rx+15*s,ry+38*s),-1)
                key('F8');time.sleep(.035);assert re.findall(r'key-role=(-?\d+)',txt(events))[-1:]==['-1'],'keyboard did not return to ordinary toplevel'
            def teardown(k,marker,name):
                start();root_open('before-'+name);key(k,marker)
                state(name,lambda f:z(f) and f['ink'][2]==0);assert peer.poll() is None,'parent process should still be connected'
            def exit_parent():
                start();root_open('before-client-exit');peer.terminate();peer.wait(timeout=3)
                state('sender-exit',lambda f:z(f) and f['ink'][2]==0)
            def presentation_probe():
                result['cycles']=[]
                # A second client on the same GPU backend was the original trigger.
                for cycle in range(3):
                    start();time.sleep(.12);instance='c'+str(cycle+1)+'-';probe={}
                    for tag,expected in [('map',True),('destroy',False)]:
                        serials0=txt(q/'x-present.log').count(' complete ');p0=txt(log).count('desktop damage path=')
                        t=time.monotonic();key('F7','sync-popup-map' if expected else 'sync-popup-destroy');sam=[]
                        for ms in (70,230,900,1600):
                            time.sleep(max(0,t+ms/1000-time.monotonic()))
                            r=sample('event',False);sam.append({'ms':round(1000*(time.monotonic()-t),1),'ink':r['ink'],'bounds':r['bounds'],'present_since':txt(q/'x-present.log').count(' complete ')-serials0,'submitted_since':txt(log).count('desktop damage path=')-p0})
                        label=instance+tag
                        observed=(sam[-1]['ink'][0]>=96*54*s*s-12) if expected else sam[-1]['ink'][0]==0
                        if not observed or cycle==0:output_witness(label)
                        probe[tag]={'expected_visible':expected,'matches_at_1600ms':observed,'samples':sam}
                    result['cycles'].append(probe);report()
                    peer.terminate();peer.wait(timeout=3);time.sleep(.35)
            def callback_test():
                start();sample('pre-callback-parent');off=len(txt(events))
                key('F7','sync-root-transparent');wait(lambda:'root-frame-done' in txt(events)[off:],'root frame callback',2)
                first=state('after-root-callback',root)
                key('F4','sync-nested-transparent');wait(lambda:'nested-frame-done' in txt(events)[off:],'nested frame callback',2)
                state('after-nested-callback',leaf)
                time.sleep(.35);prev=txt(log).count('desktop damage path=');time.sleep(.4)
                assert txt(log).count('desktop damage path=')==prev,'popup drives idle frames without new request'
                ev=txt(events)[off:]
                for role in ('root','nested'):
                    assert ev.count(role+'-frame-request')==ev.count(role+'-frame-done')==1,ev
                    result['events'][role+'_frame_requested_and_completed']=1
                key('F4','sync-nested-destroy');state('nested-after-callback-closed',lambda x:root(x) and x['ink'][1]==0)
                key('F7','sync-popup-destroy');state('callbacks-closed',z)
                result['events']['callbacks_closed_backdrop_diff']=apart('pre-callback-parent','callbacks-closed',tuple(first['bounds'][0]))
                assert result['events']['callbacks_closed_backdrop_diff']==0
            def toolkit():
                nonlocal peer
                src=Path(__file__).resolve().with_name('xdg_popup_qt_fixture.cpp')
                args=shlex.split(subprocess.check_output(['pkg-config','--cflags','--libs','Qt6Widgets'],text=True))
                exe=st/'qt-fixture';subprocess.run(['c++','-fPIC',src,'-o',exe,*args],check=True,timeout=25)
                stdout=q/'qt.events';debug=q/'wayland-qt.log'
                with stdout.open('w') as fo,debug.open('w') as fe:
                    peers.append(subprocess.Popen([exe],env={**pen,'QT_QPA_PLATFORM':'wayland','WAYLAND_DEBUG':'client','QT_STYLE_OVERRIDE':'Fusion','QT_QPA_PLATFORMTHEME':''},stdin=subprocess.DEVNULL,stdout=fo,stderr=fe))
                peer=peers[-1]
                def ink(color):
                    yy,xx=np.where(np.all(frame()==color,axis=2))
                    return (int(xx.min()),int(yy.min()),int(xx.max()+1),int(yy.max()+1),len(xx)) if len(xx) else None
                bg=(35,86,139);yellow=(240,189,49)
                bx,by,ex,ey,_=wait(lambda:ink(bg),'Qt Wayland parent',8)
                click(bx+30*s,by+50*s,3);wait(lambda:'menu-open' in txt(stdout),'QMenu requested')
                label=wait(lambda:ink(yellow),'actual QMenu mapped',3);qx,qy,ex,ey,count=label
                assert '.get_popup(' in txt(debug),'Qt fallback window is not a real xdg_popup'
                result['events']['QMenu physical bounds']=label[:4];result['events']['QMenu visible pixels']=count
                write_png(q/'QMenu-open.png',frame())
                click(qx+(ex-qx)//2,qy+(ey-qy)//4)
                wait(lambda:'action-selected' in txt(stdout) and 'menu-hidden' in txt(stdout),'real QAction activation')
                wait(lambda:ink(yellow) is None,'QMenu ghost')
                write_png(q/'QMenu-dismissed.png',frame());result['events']['QMenu dismissed pixels']=0
                assert peer.poll() is None
            ops=[('destroy',simple)]
            if not a.baseline:
                ops += [('nongrab',non_grab),('grab',grabs),
                        ('parent-unmap',lambda:teardown('F9','sync-parent-unmap','parent-unmapped')),
                        ('parent-close',lambda:teardown('F10','sync-parent-close','closed-parent')),
                        ('client-exit',exit_parent)]
            if a.witness and not a.real_sequence and not a.presented:ops=[('present diagnostic',presentation_probe)]
            if a.frame_callbacks:ops=[('frame callbacks',callback_test)]
            if a.qt_only:ops=[('Qt6 QMenu',toolkit)]
            if a.section:ops=[v for v in ops if v[0]==a.section];assert ops
            for name,fn in ops:
                try:fn();result['sections'][name]='pass'
                except Exception as exc:
                    result['sections'][name]='fail';result['failures'].append(name+': '+str(exc))
                finally:stop_peer()
            if result['failures']:raise AssertionError('; '.join(result['failures']))
        except Exception as ex:
            if not result['failures']:result['failures'].append(str(ex))
            raise
        finally:
            if pw and pw.poll() is None:pw.terminate();pw.wait(timeout=3)
            if ptr:ptr.close()
            for p in peers:
                if p.poll() is None:p.terminate();p.wait(timeout=4)
            if compositor:stop(compositor)
            elog.write_text(txt(events));result['elapsed']=round(time.monotonic()-t0,2);report()
if __name__=='__main__':
    p=argparse.ArgumentParser();p.add_argument('--binary',required=True,type=Path);p.add_argument('--out',required=True,type=Path);p.add_argument('--theme',required=True,choices=['dark','light'])
    p.add_argument('--scale',required=True,type=int,choices=[1,2]);p.add_argument('--mode',required=True,choices=['off','on','auto']);p.add_argument('--presented',action='store_true');p.add_argument('--witness',action='store_true');p.add_argument('--real-sequence',action='store_true');p.add_argument('--frame-callbacks',action='store_true');p.add_argument('--baseline',action='store_true');p.add_argument('--qt-only',action='store_true');p.add_argument('--section',choices=['destroy','nongrab','grab','parent-unmap','parent-close','client-exit']);run(p.parse_args())
