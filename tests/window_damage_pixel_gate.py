#!/usr/bin/env python3
"""Private native frame gate for moving windows, CPU caches and Scale presentation.

Stable snapshots include the whole output. Animated samples are keyed by post-submit
physical coordinates, exact f32 opacity bits, dock pose and direction, never wall time.
"""
import argparse,ctypes as C,hashlib,json,os,re,subprocess,tempfile,time,zlib,signal
from pathlib import Path
import numpy as np
from dock_partial_pixel_gate import DAMAGE
from dock_stateful_live_smoke import safe_authentication
from native_control_capture import move_pointer,stop,verify_root_geometry
from nested_smoke import Pointer
from notification_layout_live_smoke import compact_window
from notification_motion_smoke import FrameProbe
from window_decoration_live_smoke import HEADER_TRACE,prepare_fixture
from window_state_smoke import dock_restore_point

def run(a):
    if os.environ.get('VEYRA_HEADLESS_GPU_RUNTIME'):
        from headless_gpu_workload import validate
        validate()
    else:safe_authentication()
    s=a.scale;w,h=(1000,670) if s==1 else (500,500);W,H=w*s,h*s
    q=a.out;q.mkdir(parents=True,exist_ok=True)
    assert not (q/'result.json').exists(),'Use a fresh capture directory so a failed run cannot reuse stale results'
    with tempfile.TemporaryDirectory(prefix='veyra-dock-catalog.',dir='/tmp') as tmp:
        st=Path(tmp);env=prepare_fixture(st,a.theme,popup=a.xdg_popup);exe=a.binary.resolve(strict=True)
        env.update(VEYRA_CAPTURE_SIZE=f'{w}x{h}',WINIT_X11_SCALE_FACTOR=str(s),
                   VEYRA_PERF_TRACE='1',VEYRA_WINDOW_MOTION_TRACE='1',VEYRA_WINDOW_ARRANGE_TRACE='1',
                   VEYRA_DOCK_TRACE='1',VEYRA_NOTES_TRACE='1',VEYRA_TEST_WINDOW_POSE_STEPS='4',
                   VEYRA_SYSTEM_CONTROLS='readonly',VEYRA_PARTIAL_REDRAW=a.mode,GIO_USE_VFS='local')
        if a.reduced:env['VEYRA_REDUCE_MOTION']='1'
        else:env.pop('VEYRA_REDUCE_MOTION',None)
        if a.no_age:env['VEYRA_TEST_NO_BUFFER_AGE']='1'
        if os.environ.get('VEYRA_HEADLESS_GPU_RUNTIME'):
            env.pop('LIBGL_ALWAYS_SOFTWARE',None);env.pop('GALLIUM_DRIVER',None)
        if s==2:env['WAYLAND_DEBUG']='client'
        if a.colloid:
            env['VEYRA_COLLOID_ICON_THEME']=str(a.colloid);env['VEYRA_APP_ICON_TRACE']='1'
        seq={};poses={};post_samples={};raw={};sampled={};pose_trace={};frozen=set();log=q/'render.log'
        proc=ptr=peer=None;trace=lambda:log.read_text(errors='replace')
        def wait(fn,why,timeout=13):
            end=time.monotonic()+timeout
            while time.monotonic()<end:
                found=fn()
                if found:return found
                if proc.poll() is not None:break
                time.sleep(.015)
            raise AssertionError(why+'; trace:\n'+trace()[-1800:])
        def mark(txt,start=0,timeout=13):return wait(lambda:txt in trace()[start:],txt,timeout)
        def write(filename='result.json'):
            (q/filename).write_text(json.dumps(dict(scale=s,theme=a.theme,width=W,height=H,mode=a.mode,
                reduced=a.reduced,no_age=a.no_age,binary=str(exe),scenes=seq,motion={k:sorted(v) for k,v in poses.items()},post_samples=post_samples,
                strict_motion={k:sorted(v) for k,v in sampled.items()},pose_trace=pose_trace,static_clients=a.static_clients,freeze_restore=a.freeze_restore_clients,presentation='Weston framebuffer' if a.presented else 'XGetImage'),indent=2))
        try:
            with log.open('w') as f:
                proc=subprocess.Popen([exe,'--desktop'],env=env,stdin=subprocess.DEVNULL,stdout=f,stderr=f)
            mark(f'desktop frame ready {W}x{H}',timeout=35)
            ptr=Pointer();ptr.focus_outer();ptr.lib.XSync.argtypes=[C.c_void_p,C.c_int]
            compact_window(ptr,W,H);time.sleep(.25);verify_root_geometry(ptr,(W,H));fb=FrameProbe(ptr)
            park=(3,h-105);notes=(w//2,h-(35 if w>900 else 28))
            def move(x,y):move_pointer(ptr,int(x*s),int(y*s))
            def button(n,d):ptr.test.XTestFakeButtonEvent(ptr.d,n,d,0);ptr.lib.XSync(ptr.d,0)
            def click(x,y,n=1):
                move(x,y);button(n,1);time.sleep(.025);button(n,0)
            weston_out=None
            if a.presented:
                from private_weston_capture import WestonOutput
                weston_out=WestonOutput(W,H)
            def frame():
                if weston_out:return weston_out.read()
                stride,b=fb.read((0,0,W,H));return np.frombuffer(b,np.uint8).reshape(H,stride//4,4)[:,:W,:3][:,:,::-1].copy()
            def shot(k,action=None,settle=.15):
                at=len(trace());action and action();time.sleep(settle)
                prev=frame()
                def stationary():
                    nonlocal prev
                    time.sleep(.055);current=frame();ret=np.array_equal(prev,current);prev=current;return ret
                wait(stationary,'frame not stationary '+k,3)
                (q/(k+'.rgbz')).write_bytes(zlib.compress(prev.tobytes(),1))
                lines=DAMAGE.findall(trace()[at:]);seq[k]=dict(frames=[list(r[:6]) for r in lines],checksum=hashlib.sha256(prev).hexdigest())
            click(notes[0]-(45 if w>900 else 35),notes[1]);mark('client surface mapped 708x413',timeout=20)
            shot('00-files',lambda:move(*park),.5)
            def start_notes():
                at=len(trace());click(*notes);mark('dock launch local.veyra.Notes pid=',at);mark('client surface mapped 475x340',at);move(*park)
            shot('01-notes-over-files',start_notes,.5)
            x,y=72,72;ww,hh=475,340
            def drag_begin(anchor,alt=True):
                move(*anchor)
                if alt:ptr.hold_key('Alt_L',1)
                button(1,1);time.sleep(.045)
            def drag_end(alt=True):
                button(1,0)
                if alt:ptr.hold_key('Alt_L',0)
                move(*park)
            # Hold one real pointer grab throughout several controlled physical positions.
            ox,oy=45,35
            drag_begin((x+ox,y+oy))
            top=h-(61 if w>900 else 49)
            route=[('02-drag-start',6,60),('03-drag-overlap',58,92),('04-halo-8',24,top-340-8),
                   ('05-cross-dock',24,top-340+3),('06-behind-dock',w//2-10,h-167),('07-drag-back',6,55)]
            for k,tx,ty in route:
                shot(k,lambda A=tx,B=ty:move(A+ox,B+oy));x,y=tx,ty
            shot('08-grab-release',drag_end)
            # Explicit left- and right-edge configure handshake; unrelated client remains mapped.
            def resize(direction,delta):
                nonlocal x,ww
                bx=x+1 if direction=='left' else x+ww-2
                at=len(trace());move(bx,y+115);button(1,1);time.sleep(.09)
                move(bx+delta,y+115);time.sleep(.15);button(1,0)
                nx=x+delta if direction=='left' else x
                nw=ww-delta if direction=='left' else ww+delta
                wanted=f'window resize committed app=local.veyra.Notes at={nx},{y} size={nw}x{hh}'
                mark(wanted,at);x,ww=nx,nw;move(*park)
            if a.policy_probe:
                assert s==2 and W*H==1_000_000
                # 335x340 is just above the OLD resize ceiling on this real 2x
                # million-pixel output. The two following handshakes still pass
                # the app's minimum 280px client width.
                shot('08b-policy-setup',lambda:resize('right',-140))
            shot('09-resize-left',lambda:resize('left',23))
            shot('10-resize-right',lambda:resize('right',-27))
            if a.policy_probe:
                # Distinct work-area test: 285x340 produces <40% Restore pixels.
                # Widen only after testing the narrower resize threshold, to
                # sample the new 42-52% Restore band with the real 2x output.
                shot('10b-restore-band-setup',lambda:resize('right',60))
            def content():
                at=len(trace());click(x+135,y+125);ptr.hold_key('Control_L',1);ptr.key('a');ptr.hold_key('Control_L',0)
                for ch in 'Typography AV fi 0123':ptr.key('space' if ch==' ' else ch)
                move(*park)
            shot('11-client-content',content,.28)
            assert not np.array_equal(np.frombuffer(zlib.decompress((q/('10b-restore-band-setup.rgbz' if a.policy_probe else '10-resize-right.rgbz')).read_bytes()),np.uint8),
                                      np.frombuffer(zlib.decompress((q/'11-client-content.rgbz').read_bytes()),np.uint8))
            # An opaque end-user-facing popup. Request, then wait for actual post-submit and capture.
            def open_menu():
                move(*notes);time.sleep(.47);at=len(trace());button(3,1);time.sleep(.035);button(3,0)
                mark('dock menu open=true',at);start=trace().find('dock menu open=true',at);mark('dock perf interval_us=',start)
            def close_menu():
                at=len(trace());ptr.key('Escape');mark('dock menu open=false',at);move(*park)
            shot('12-popup',open_menu,.2);shot('13-popup-dismiss',close_menu,.35)
            # Capture mutually stable real post-submit observations. No sleeps stand in for matching pose.
            def motion_warp(pt):
                if not a.policy_probe:move(*pt);return
                # Real ordered X11 pointer input; no waiting on the target and
                # no arbitrary .08s pause during a 211ms animation. The Dock
                # can stay in its neutral pose for the independent pixel test.
                warp=ptr.lib.XWarpPointer
                warp.argtypes=[C.c_void_p,C.c_ulong,C.c_ulong,C.c_int,C.c_int,C.c_uint,C.c_uint,C.c_int,C.c_int]
                warp(ptr.d,0,ptr.lib.XDefaultRootWindow(ptr.d),0,0,0,0,int(pt[0]*s),int(pt[1]*s));ptr.lib.XSync(ptr.d,0)
            def button_click_now(pt):
                motion_warp(pt);button(1,1);button(1,0)
            def visual_pose(fields):
                # Diagnostic fields (e.g. timing, mode or paint cost) may differ
                # by design. Compare the two independently recorded true poses.
                dock=re.search(r'pose=\[[^]]*\]/\[[^]]*\] label=\S+',fields)
                ws=re.search(r'window_pose=\S+',fields)
                return dock[0]+' '+ws[0] if dock and ws else ''
            def motion(kind,point,reverse=False):
                at=len(trace());button_click_now(point);start=time.monotonic();last=None;last_count=0
                # Park immediately after click so the rack's own magnification is not accidentally compared.
                if not reverse:motion_warp(park)
                while time.monotonic()-start<.65:
                    text=trace();rows=DAMAGE.findall(text[at:])
                    if rows and len(rows)!=last_count:
                        last_count=len(rows);last=rows[-1];pose=visual_pose(last[-1])
                        vals=re.findall(r'window motion frame kind=(\w+) [^\n]*?alpha=(\S+) physical=([^\n ]+)',text[at:])
                        if weston_out is None and vals and 'window_pose=' in pose:
                            # Labels/icons in the top bar and Dock may depend on the endpoint's focus;
                            # identify them separately. Store full-screen digest and centre area.
                            before=len(rows);rgb=frame()
                            current=DAMAGE.findall(trace()[at:])
                            equiv=bool(frozen and a.freeze_restore_clients and current and all(visual_pose(row[-1])==pose for row in current[before-1:]))
                            if (len(current)==before and current[-1]==last) or equiv:
                                key=kind+'|'+pose;digest=hashlib.sha256(rgb.tobytes()).hexdigest()
                                poses.setdefault(key,set()).add(digest)
                                candidate=re.search(r'candidate_kind=(\S+) candidate_px=(\d+)',last[-1])
                                vote=dict(path=last[0],reason=last[1],age=last[2],draw=int(last[3]),candidate=candidate[1] if candidate else None,area=int(candidate[2]) if candidate else 0)
                                recorded=pose_trace.setdefault(key,{}).setdefault(digest,[])
                                if vote not in recorded:recorded.append(vote)
                                if a.motion_raw and len(raw)<80:raw.setdefault(digest,rgb.tobytes())
                                # A second submitted frame with the exact pose avoids calling
                                # the first asynchronous X Present a stable capture. Tracking
                                # repeated + exact keys is independent from the damage mode.
                                if before>=2 and visual_pose(rows[-2][-1])==pose:
                                    sampled.setdefault(key,set()).add(digest)
                    if reverse and time.monotonic()-start>.072:
                        ret=dock_restore_point(log,'local.veyra.Notes',notes)
                        button_click_now(ret);motion_warp(park);reverse=False
                    time.sleep(.002)
                # Full/partial counts refer to submitted workload frames, not synthetic timers.
                records=DAMAGE.findall(trace()[at:]);rec=post_samples.setdefault(kind,dict(frames=[],real_frames=0))
                rec['frames'].extend(list(z[:6]) for z in records);rec['real_frames']+=len(re.findall('window motion frame',trace()[at:]))
            mini=(x+42,y+26)
            def freeze_source_buffers():
                # Suspend only two verified disposable child processes of *this* compositor.
                # No change to screens/user apps: HOME, runtime and display are private.
                for app in ('Files','Notes'):
                    pid=int(re.search(r'dock launch local.veyra.'+app+r' pid=(\d+)',trace())[1])
                    assert Path(f'/proc/{pid}/status').read_text().split('PPid:')[1].split()[0]==str(proc.pid)
                    assert Path(f'/proc/{pid}/exe').resolve()==exe.with_name('veyra-'+app.lower())
                    frozen.add(pid);os.kill(pid,signal.SIGSTOP)
            def thaw_source_buffers():
                for pid in frozen:os.kill(pid,signal.SIGCONT)
                frozen.clear()
            if a.static_clients:freeze_source_buffers()
            motion('minimize',mini);shot('14-minimized')
            target=dock_restore_point(log,'local.veyra.Notes',notes)
            if a.freeze_restore_clients:freeze_source_buffers()
            motion('restore',target)
            if a.freeze_restore_clients:
                thaw_source_buffers()
                time.sleep(.3)
            shot('15-restored')
            if a.policy_probe and a.freeze_restore_clients and not weston_out:
                for _repeat in range(2):
                    motion('minimize',mini);time.sleep(.14)
                    target=dock_restore_point(log,'local.veyra.Notes',notes);freeze_source_buffers();motion('restore',target);thaw_source_buffers();time.sleep(.2)
            if not a.reduced:
                motion('reversal',mini,True);shot('16-reversed')
            for pid in frozen:os.kill(pid,signal.SIGCONT)
            frozen.clear()
            if a.motion_raw:
                for digest,buf in raw.items():(q/('motion-'+digest+'.rgbz')).write_bytes(zlib.compress(buf,1))
                raw.clear();write("motion-only.json")
            # Real server-decorated third-party fixture; header and Wayland content must move together.
            socket=re.search(r'^VEYRA_WAYLAND_DISPLAY=(.+)$',trace(),re.M)[1]
            pe={**env,'WAYLAND_DISPLAY':socket}
            for fld in ('DISPLAY','XAUTHORITY','WAYLAND_SOCKET','LD_PRELOAD','LD_LIBRARY_PATH'):pe.pop(fld,None)
            def ssd():
                nonlocal peer
                at=len(trace());peer=subprocess.Popen([st/'decoration-peer','server'],env=pe,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
                wait(lambda:HEADER_TRACE.search(trace()[at:]),'SSD header bounds');move(*park)
            shot('17-ssd',ssd,.4)
            sx,sy,sw,sh=map(int,HEADER_TRACE.findall(trace())[-1]);assert sh==30
            def ssd_move():
                drag_begin((sx+110,sy+14),False);move(sx+140,sy+69);drag_end(False)
            shot('18-ssd-move',ssd_move)
            # The header texture is cached; a successful move need not log a new upload.
            color=(49,125,135)
            pixels=frame()
            ys,xs=np.where(np.all(pixels==color,axis=2))
            assert (int(xs.min()),int(ys.min()))==((sx+30)*s,(sy+sh+55)*s),(sx,sy,sh,int(xs.min()),int(ys.min()))
            assert not np.array_equal(pixels[(sy+sh+55)*s-1,(sx+30+120)*s],color)
            if a.xdg_popup:
                def toggle(opened):
                    note='popup-buffer-committed' if opened else 'popup-destroyed'
                    ev=st/'decoration-peer-server.events';offset=len(ev.read_text())
                    ptr.key('F7');wait(lambda:note in ev.read_text()[offset:],note)
                shot('18a-client-popup',lambda:toggle(True))
                f=frame();ink=np.all(f==[235,37,142],axis=2);ys,xs=np.where(ink)
                assert len(xs)==96*54*s*s and int(xs.max()-xs.min()+1)==96*s
                shot('18b-client-popup-leave',lambda:toggle(False))
                assert not np.any(np.all(frame()==[235,37,142],axis=2))
            def quit_ssd():
                at=len(trace());ptr.key('Escape');peer.wait(timeout=6);move(*park)
            shot('19-ssd-close',quit_ssd)
            note_pid=re.search(r'dock launch local.veyra.Notes pid=(\d+)',trace())[1]
            def close_note():
                at=len(trace());click(x+19,y+26);move(*park);mark(f'desktop child exit pid={note_pid}',at)
            shot('20-note-close',close_note,.35)
            assert s!=2 or 'set_buffer_scale(2)' in trace(),'not a true client 2x buffer'
            if a.reduced:assert not any(v['real_frames'] for v in post_samples.values())
            else:assert all(v['real_frames']>=2 for v in post_samples.values()),post_samples
            poses={k:sorted(v) for k,v in poses.items()};sampled={k:sorted(v) for k,v in sampled.items()};write()
        finally:
            for pid in frozen:
                try:os.kill(pid,signal.SIGCONT)
                except ProcessLookupError:pass
            if ptr:ptr.close()
            if peer and peer.poll() is None:peer.terminate();peer.wait(timeout=4)
            if proc:stop(proc)

if __name__=='__main__':
    p=argparse.ArgumentParser();p.add_argument('--binary',type=Path,required=True);p.add_argument('--out',type=Path,required=True)
    p.add_argument('--scale',type=int,choices=(1,2),required=True);p.add_argument('--theme',choices=('light','dark'),required=True)
    p.add_argument('--mode',choices=('off','on','auto'),required=True);p.add_argument('--reduced',action='store_true');p.add_argument('--no-age',action='store_true');p.add_argument('--colloid',type=Path)
    p.add_argument('--xdg-popup',action='store_true');p.add_argument('--policy-probe',action='store_true');p.add_argument('--presented',action='store_true');p.add_argument('--freeze-restore-clients',action='store_true');p.add_argument('--motion-raw',action='store_true');p.add_argument('--static-clients',action='store_true')
    run(p.parse_args())
