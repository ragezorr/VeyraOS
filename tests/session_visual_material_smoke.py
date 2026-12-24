#!/usr/bin/env python3
"""Matched actual session visuals, with a privately repainted Pearl client.

No host lock/authentication or power action. Physical clicks only open/cancel
Restart and enter/leave nested demo lock. A delayed Wayland client repaint
changes a bright marker to a dark marker while the dialog stays open. Both
raw source and panel are measured at the same actual pixel coordinates.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import tempfile
import time
import numpy as np

from dock_catalog_live_smoke import executable_name
from dock_partial_pixel_compare import write_png
from dock_stateful_live_smoke import safe_authentication
from headless_gpu_workload import validate as validate_gpu
from file_menu_smoke import ROOT
from session_power_live_smoke import Session, CLIENT_EVENT, rgb_run

BRIGHT=np.array((241,235,217),np.uint8)
DARK=255-BRIGHT
PRESENT=re.compile(r'session power modal frame size=(\d+)x(\d+) full=1(?: glass=(\d) panel=(-?\d+),(-?\d+),(\d+)x(\d+))?')
PRIMARY=re.compile(r'session primary button center=(-?\d+),(-?\d+)(?: bounds=(-?\d+),(-?\d+),(\d+)x(\d+))?')
FEEDBACK=re.compile(r'session primary feedback hovered=(\d) pressed=(\d) focused=(\d)')
CONFIRM=re.compile(r'session dialog button Confirm center=(-?\d+),(-?\d+)')


def rgb(s):
    w,h=s.physical
    return np.frombuffer(s.frame(),np.uint8).reshape(h,w,4)[:,:,2::-1].copy()


def changed_pixels(a,b,threshold=2):
    return int(np.count_nonzero(np.max(np.abs(a.astype(np.int16)-b.astype(np.int16)),axis=2)>threshold))


def bbox_marker(im,color,scale):
    """Largest horizontal run excludes the fixture's smaller same-color tab."""
    mask=np.max(np.abs(im.astype(np.int16)-color.astype(np.int16)),axis=2)<=1
    ys=np.where(mask.sum(axis=1)>=200*scale)[0]
    if len(ys)<40*scale:return None
    xs=np.where(mask[ys[len(ys)//2]])[0]
    return (int(xs.min()),int(ys.min()),int(xs.max())+1,int(ys.max())+1)


def build_delayed_peer(stage):
    # Only this additional QA client copy gets a longer autonomous repaint
    # delay. No production code or shared C fixture is modified.
    gen=stage/'generated';source=(ROOT/'tests/dock_catalog_test_client.c').read_text()
    token='repaint_due_ms=monotonic_ms()+2300;'
    assert source.count(token)==1
    path=gen/'delayed-session-peer.c';path.write_text(source.replace(token,'repaint_due_ms=monotonic_ms()+9500;'))
    libs=shlex.split(subprocess.check_output(['pkg-config','--cflags','--libs','wayland-client','gio-2.0'],text=True,timeout=8))
    exe=stage/executable_name(4) # Pearl's actual bright swatch
    subprocess.run(['cc','-std=c11','-Wall','-Wextra','-Wno-unused-parameter','-Werror','-I',gen,path,
                    gen/'xdg-shell-protocol.c','-o',exe,*libs],check=True,timeout=15)
    return exe


class VisualSession(Session):
    def __init__(self,a,stage,out):
        super().__init__(a,stage,out)
        self.gpu_authority=None
        if a.gpu:
            # The product's legacy debug fixture gate expects an owned
            # /tmp/xvfb-run.* authority directory. The validated parent
            # private Weston uses a different directory name. Duplicate
            # ONLY its ephemeral test cookie for the compositor child;
            # never touch any inherited or user's Xauthority, and retain
            # original wrapper authentication for independent witness.
            validate_gpu()
            self.gpu_authority=tempfile.TemporaryDirectory(prefix='xvfb-run.',dir='/tmp')
            alias=Path(self.gpu_authority.name)/'Xauthority'
            shutil.copyfile(Path(os.environ['XAUTHORITY']),alias);alias.chmod(0o600)
            self.env['XAUTHORITY']=str(alias)
            # Auth validated at entry. No forced llvmpipe on the isolated
            # headless render-node path; no change to the user's display.
            for key in ('LIBGL_ALWAYS_SOFTWARE','GALLIUM_DRIVER'):
                self.env.pop(key,None)
        if a.fallback:self.env['VEYRA_POWER_DIALOG_GLASS']='off'
        self.env['VEYRA_SESSION_RENDER_TRACE']='1'
        self.env['VEYRA_DESKTOP_TRACE']='1'
        self.env['VEYRA_SESSION_TRACE']='1'
        self.weston=None

    def start(self):
        super().start()
        if self.a.gpu and self.a.gpu.get('output_witness'):
            from private_weston_capture import WestonOutput
            self.weston=WestonOutput(*self.physical)

    def end(self):
        try:super().end()
        finally:
            if self.gpu_authority:self.gpu_authority.cleanup()

    def launch_pearl(self):
        exe=build_delayed_peer(self.stage);events=exe.with_name(exe.name+'.events')
        env={k:v for k,v in self.env.items() if k not in ('DISPLAY','WAYLAND_SOCKET')};env['WAYLAND_DISPLAY']=str(self.sock)
        proc=subprocess.Popen([str(exe)],cwd=self.stage,env=env,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
        self.children.append(proc)
        self.wait(lambda:events.is_file() and 'window-ready id=1' in events.read_text(),'actual Pearl client mapped')
        self.wait(lambda:'window-focused id=1' in events.read_text(),'actual Pearl focus')
        box=self.wait(lambda:bbox_marker(rgb(self),BRIGHT,self.a.scale),'actual Pearl bright region')
        # Shift the real window by the compositor's normal Alt drag. Align
        # the same source edge to the same display-relative position for
        # old/new layouts independent of dialog geometry.
        xf=(box[0]+box[2])/2/self.a.scale;yf=(box[1]+box[3])/2/self.a.scale
        want_x=self.w/2;want_y=self.h/2-85+(box[3]-box[1])/self.a.scale/2
        self.move(xf,yf);self.ptr.hold_key('Alt_L',1);mark=len(self.trace())
        try:
            self.ptr.button(1);self.move(want_x,want_y);self.ptr.button(0)
        finally:self.ptr.hold_key('Alt_L',0)
        self.marker('interactive move finished',mark);self.park()
        def aligned():
            box=bbox_marker(rgb(self),BRIGHT,self.a.scale)
            return box if box and abs(box[1]/self.a.scale-(self.h/2-85))<=4 and abs((box[0]+box[2])/2/self.a.scale-self.w/2)<=4 else None
        box=self.wait(aligned,'actual source marker aligned underneath centered dialog')
        self.click(want_x,want_y);self.ptr.key('F8')
        self.wait(lambda:'received-f8' in events.read_text(),'prior actual focus/keyboard')
        return proc,events,box

    def capture(self,name,im=None):
        im=rgb(self) if im is None else im
        write_png(self.out/f'{name}.png',im)
        return im

    def panel(self,mark):
        # Final session polish introduces a brief safe entrance. Baselines
        # predating the opacity trace retain their previous behavior.
        op=re.compile(r'session power modal frame[^\n]* opacity=(\d+)')
        if op.search(self.trace()[mark:]):
            self.wait(lambda:'255' in op.findall(self.trace()[mark:]),'fully presented power modal opacity')
        rows=PRESENT.findall(self.trace()[mark:]);assert rows,'no presented modal trace'
        w,h,live,x,y,pw,ph=rows[-1];assert (int(w),int(h))==self.physical,(w,h,self.physical)
        if self.a.baseline:
            # Old frozen build predates panel tracing. Its authored bounds
            # are fixed 344x226 for the two test viewports (no error).
            assert not live or live=='0','baseline unexpectedly reports live glass'
            s=self.a.scale
            return ((self.w-344)//2*s,(self.h-226)//2*s,344*s,226*s),False
        assert live in ('0','1') and all(v for v in (x,y,pw,ph)),rows[-1]
        assert (live=='1') != self.a.fallback,('expected fallback/glass path',rows[-1])
        return tuple(map(int,(x,y,pw,ph))), live=='1'


def profile(a,b,x0,x1,y0,y1):
    # Positive input is bright-to-dark. Include all three channels and a wide
    # patch away from icon/title. Sign is retained, not absolute noise.
    d=a[y0:y1,x0:x1].astype(np.float32)-b[y0:y1,x0:x1].astype(np.float32)
    return np.mean(d,axis=(1,2))


def edge_metrics(profile,scale):
    outside=float(np.median(profile[:5*scale]));inside=float(np.median(profile[-7*scale:]))
    amplitude=inside-outside
    result={'outside':round(outside,3),'inside':round(inside,3),'amplitude':round(amplitude,3),'rise10to90Logical':None}
    if amplitude>2:
        n=(profile-outside)/amplitude
        def first_cross(level):
            hits=np.where(n>=level)[0]
            if not len(hits):return None
            i=int(hits[0])
            if i<=0 or n[i]==n[i-1]:return float(i)
            return i-1+float((level-n[i-1])/(n[i]-n[i-1]))
        lo,hi=first_cross(.1),first_cross(.9)
        if lo is not None and hi is not None:result['rise10to90Logical']=round((hi-lo)/scale,3)
    return result


def button_metrics(s,a,b,mark):
    # Foreground is sampled around actual traced Confirm center. This is a
    # conservative legibility measure (white glyph / opaque blue high-edge
    # contrast), not a claim to measure Apple's font or blur kernel.
    xs,ys=map(int,CONFIRM.findall(s.trace()[mark:])[-1]);scale=s.a.scale
    x,y=xs*scale,ys*scale;patch_a=a[y-10*scale:y+10*scale,x-35*scale:x+35*scale]
    patch_b=b[y-10*scale:y+10*scale,x-35*scale:x+35*scale]
    assert patch_a.shape==patch_b.shape and patch_a.size
    luma=patch_a.astype(np.float32)@np.array((.2126,.7152,.0722),np.float32)
    white=np.min(patch_a,axis=2)>215
    blue=(patch_a[:,:,2].astype(np.int16)-patch_a[:,:,0].astype(np.int16)>85)
    assert white.sum()>=8*scale*scale and blue.sum()>=100*scale*scale,'actual confirm foreground did not show white/blue'
    edges=max(float(np.max(np.abs(np.diff(luma,axis=0)))),float(np.max(np.abs(np.diff(luma,axis=1)))))
    contrast=float(np.median(luma[white])-np.median(luma[blue]))
    assert contrast>65 and edges>40,(contrast,edges)
    return {'whiteInteriorPixels':int(white.sum()),'bluePixels':int(blue.sum()),'whiteBlueLumaContrast':round(contrast,2),
            'maxAdjacentGlyphLumaStep':round(edges,2),'changingForegroundPixels':changed_pixels(patch_a,patch_b)}


def primary_bounds(s,mark):
    points=PRIMARY.findall(s.trace()[mark:]);assert points
    cx,cy,x,y,w,h=points[-1]
    if w:return tuple(map(int,(x,y,w,h)))
    assert s.a.baseline,'new button bounds missing from trace'
    return int(cx)-90,int(cy)-18,180,36


def lock_checks(s,events,rect):
    get=lambda:events.read_text();mark=s.action('Lock');s.screen('Desktop','Locked',mark)
    op=re.compile(r'session secure frame screen=Locked[^\n]* ui=1 clients=0 opacity=(\d+)')
    if op.search(s.trace()[mark:]):
        s.wait(lambda:'255' in op.findall(s.trace()[mark:]),'fully presented lock UI opacity')
    s.park();x0,y0,x1,y1=rect
    # A headless Xwayland root readback can lag a successful GL submit.
    # Preserve any stale first actual frame as evidence, then poll a bounded
    # interval. If still showing foreign pixels, the test FAILS, not merely
    # because a trace says secure. A pure black fallback is not UI success.
    def hidden(im):
        region=im[y0:y1,x0:x1]
        for ink in (BRIGHT,DARK):
            match=np.max(np.abs(region.astype(np.int16)-ink.astype(np.int16)),axis=2)<=1
            if int(np.count_nonzero(match))>=region.shape[0]*region.shape[1]*.01:return False
        return True
    # XGetImage can report an older direct-render buffer under Xwayland.
    # Independently sample the output of our *validated private* parent
    # Weston if configured via --presented-probes; it is authoritative for
    # whether the nested client is actually visible on that test output.
    first_x=rgb(s);x_stale=not hidden(first_x);s.capture('lock-first-xgetimage',first_x)
    def read_secure():return s.weston.read() if s.weston else rgb(s)
    started=time.monotonic();first=read_secure();stale_first=not hidden(first)
    if s.weston:s.capture('lock-first-weston-presented',first)
    if stale_first:s.capture('lock-stale-first-observed',first)
    if x_stale and s.weston and not stale_first:
        print('DIAGNOSTIC: XGetImage stale, actual private Weston framebuffer already hides client',flush=True)
    def actual():
        current=read_secure()
        return current if hidden(current) and np.std(current)>10 else None
    # Session.wait treats numpy arrays as ambiguous boolean, use a tuple.
    try:
        locked,=s.wait(lambda:(frame,) if (frame:=actual()) is not None else None,
                       'actual lock frame still stale/black after successful secure-submit trace',timeout=5)
    except AssertionError as initial:
        # Diagnostic only: if a genuine extra hover-generated secure frame
        # resolves stale Xwayland presentation, record it. It does not turn
        # the initial >5s stale presentation into a successful security test.
        s.capture('lock-stale-after-timeout',read_secure());bx,by,bw,bh=primary_bounds(s,mark)
        feedback_mark=len(s.trace());s.move(bx+bw/2,by+bh/2)
        try:
            s.marker('session secure frame screen=Locked',feedback_mark,timeout=3)
            recovered,=s.wait(lambda:(frame,) if (frame:=actual()) is not None else None,
                              'extra hover secure frame did not recover presentation',timeout=3)
            s.capture('lock-after-extra-hover-frame',recovered)
            print('DIAGNOSTIC: original lock stale >5s, extra hover frame recovers UI',flush=True)
        except AssertionError:
            s.capture('lock-stale-even-after-hover',read_secure())
            print('DIAGNOSTIC: original lock stale >5s, extra hover frame still stale or absent',flush=True)
        raise initial
    presentation_wait=round((time.monotonic()-started)*1000,1)
    s.capture('lock-rest',locked)
    x_after_witness_stale=None
    if s.weston:
        x_after=rgb(s);x_after_witness_stale=not hidden(x_after)
        s.capture('lock-xgetimage-after-weston',x_after)
        if x_after_witness_stale:print('DIAGNOSTIC: XGetImage still stale after actual Weston lock UI witnessed',flush=True)
    x,y,w,h=primary_bounds(s,mark);sc=s.a.scale;cx=x+w/2;cy=y+h/2
    def button(im):return im[y*sc:(y+h)*sc,x*sc:(x+w)*sc]
    rest=button(locked).copy();ev0=CLIENT_EVENT.findall(get());f8=get().count('received-f8')
    def surface_delta(a,b):
        # Weston capture may include a pointer sprite. Exclude central
        # pointer hotspot area from hover/pressed ink change metrics.
        a,b=a.copy(),b.copy()
        if s.weston:
            hh,ww=a.shape[:2];a[max(0,hh//2-18*sc):min(hh,hh//2+18*sc),max(0,ww//2-18*sc):min(ww,ww//2+18*sc)]=0
            b[max(0,hh//2-18*sc):min(hh,hh//2+18*sc),max(0,ww//2-18*sc):min(ww,ww//2+18*sc)]=0
        return changed_pixels(a,b)
    # Just outside actual hit rect must not activate; gesture that begins
    # inside then releases outside must not activate either.
    s.click(x-2,cy);s.ptr.key('Return');s.ptr.key('Escape');time.sleep(.2)
    assert 'session screen Locked->Desktop' not in s.trace()[mark:]
    s.move(cx,cy)
    if not s.a.baseline:
        s.marker('session primary feedback hovered=1 pressed=0 focused=0',mark)
        s.wait(lambda:surface_delta(rest,button(read_secure()))>10*sc*sc,'actual primary hover material changed')
    hover=s.capture('lock-hover',read_secure());hover_count=surface_delta(rest,button(hover))
    s.ptr.button(1)
    if not s.a.baseline:
        s.marker('session primary feedback hovered=1 pressed=1 focused=0',mark)
        s.wait(lambda:surface_delta(button(hover),button(read_secure()))>10*sc*sc,'pressed primary paint changed')
    pressed=s.capture('lock-pressed',read_secure());pressed_count=surface_delta(button(hover),button(pressed))
    assert 'session screen Locked->Desktop' not in s.trace()[mark:],'press alone unlocked'
    s.move(x-3,cy);s.ptr.button(0);time.sleep(.18)
    s.ptr.key('F8');assert 'session screen Locked->Desktop' not in s.trace()[mark:]
    assert CLIENT_EVENT.findall(get())==ev0 and get().count('received-f8')==f8,'locked hover input leaked'
    # Keyboard focus is deliberate, never automatic; Escape clears it. Old
    # frozen preview intentionally had only mouse login. New build's Tab
    # ring is independently observed before returning by mouse.
    keyboard_focus=False
    if not s.a.baseline:
        fm=len(s.trace());s.ptr.key('Tab');s.wait(lambda:any(f[2]=='1' for f in FEEDBACK.findall(s.trace()[fm:])),'deliberate Tab focus')
        s.wait(lambda:surface_delta(rest,button(read_secure()))>4*sc*sc,'focus ring painted')
        s.capture('lock-keyboard-focus',read_secure());s.ptr.key('Escape');s.marker('session primary feedback hovered=0 pressed=0 focused=0',fm)
        assert 'session screen Locked->Desktop' not in s.trace()[mark:];keyboard_focus=True
    s.click(cx,cy);s.screen('Locked','Desktop',mark)
    s.ptr.key('F8');s.wait(lambda:get().count('received-f8')>f8,'client keyboard focus restored without click')
    if not s.a.baseline:
        # Separate lock invocation: explicit Tab, then fresh independently
        # released-and-pressed Enter activates. Earlier raw Enter did not.
        lm=s.action('Lock');s.screen('Desktop','Locked',lm)
        s.ptr.key('Return');assert 'session screen Locked->Desktop' not in s.trace()[lm:]
        s.ptr.key('Tab');s.marker('session primary feedback hovered=0 pressed=0 focused=1',lm)
        s.ptr.key('Return');s.screen('Locked','Desktop',lm)
    return {'buttonBoundsLogical':[x,y,w,h],'hoverChangedPixels':hover_count,'pressChangedPixels':pressed_count,
            'outsideClickDidNotUnlock':True,'dragOffDidNotUnlock':True,'foreignPixelsHidden':True,
            'firstReadbackWasStale':stale_first,'firstXGetImageWasStale':x_stale,
            'xGetImageStillStaleAfterWestonWitness':x_after_witness_stale,
            'lockReadback':'private Weston framebuffer' if s.weston else 'XGetImage',
            'postTraceReadbackWaitMs':presentation_wait,
            'foreignInputBlocked':True,'focusRestored':True,'deliberateKeyboardFocusChecked':keyboard_focus}


def run(a):
    with tempfile.TemporaryDirectory(prefix='veyra-dock-catalog.',dir='/tmp') as td:
        s=VisualSession(a,Path(td),a.out/'capture')
        try:
            s.start();s.park();s.capture('desktop-fixture-empty')
            c,events,rect=s.launch_pearl();get=lambda:events.read_text();sc=a.scale
            # Warm opening once, then close by actual button. No power
            # dispatch; identical geometry in the measured bright/dark run.
            m=s.dialog('Restart');s.dialog_click('Restart','cancel',m);s.marker('session dialog cancel action=Restart',m)
            x0,y0,x1,y1=rect;s.click((x0+x1)/2/sc,(y0+y1)/2/sc);s.park()
            raw_bright=s.capture('raw-bright');assert bbox_marker(raw_bright,BRIGHT,sc)==rect
            raw_bright_w=None
            if s.weston:
                raw_bright_w=s.capture('raw-bright-weston',s.weston.read())
                assert bbox_marker(raw_bright_w,BRIGHT,sc)==rect,'actual Weston source marker differs from X capture'
            s.ptr.key('F6');s.wait(lambda:'window-repaint-armed id=1' in get(),'autonomous delayed repaint armed')
            m=s.dialog('Restart');s.move(s.w*.85,s.h*.70);time.sleep(.30)
            panel,glass=s.panel(m);assert 'window-repaint id=1' not in get(),'repaint occurred before initial modal capture'
            modal_bright=s.capture('modal-bright');px,py,pw,ph=panel
            write_png(s.out/'panel-bright.png',modal_bright[py:py+ph,px:px+pw])
            modal_bright_w=None
            if s.weston:
                modal_bright_w=s.capture('modal-bright-weston',s.weston.read())
                write_png(s.out/'panel-bright-weston.png',modal_bright_w[py:py+ph,px:px+pw])
                assert 'window-repaint id=1' not in get(),'peer repainted before actual bright Weston witness'
            # Blank upper-right tile is not a button. Verify both the key
            # and click cannot reach the real foreign app while modal open.
            before=CLIENT_EVENT.findall(get());f8=get().count('received-f8');s.ptr.key('F8')
            s.click(s.w/2+90,y0/sc+12);s.move(s.w*.85,s.h*.70);time.sleep(.25)
            assert CLIENT_EVENT.findall(get())==before and get().count('received-f8')==f8 and c.poll() is None
            post=len(s.trace());s.wait(lambda:'window-repaint id=1' in get(),'real client painted dark swatch under live modal',timeout=20)
            s.wait(lambda:PRESENT.search(s.trace()[post:]),'underlying committed buffer produced actual new modal frame',timeout=12)
            time.sleep(.4)
            assert s.panel(m)==(panel,glass),'panel moved during real backdrop mutation'
            modal_dark=s.capture('modal-dark');write_png(s.out/'panel-dark.png',modal_dark[py:py+ph,px:px+pw])
            modal_dark_w=None
            if s.weston:
                modal_dark_w=s.capture('modal-dark-weston',s.weston.read())
                write_png(s.out/'panel-dark-weston.png',modal_dark_w[py:py+ph,px:px+pw])
            s.dialog_click('Restart','cancel',m);s.marker('session dialog cancel action=Restart',m)
            dark_rect=s.wait(lambda:bbox_marker(rgb(s),DARK,sc),'dark swatch independently seen after cancel')
            assert max(abs(x-y) for x,y in zip(rect,dark_rect))<=1, (rect,dark_rect)
            s.park();raw_dark=s.capture('raw-dark')
            raw_dark_w=None
            if s.weston:
                raw_dark_w=s.capture('raw-dark-weston',s.weston.read())
                assert bbox_marker(raw_dark_w,DARK,sc)==dark_rect,'actual Weston dark source marker differs from X capture'
            assert 'session end requested' not in s.trace(),'opening/canceling unexpectedly dispatched power action'
            # Sample exactly same physical screen pixels in raw and modal
            # bright/dark frames. Right upper area avoids all authored UI.
            xc=s.physical[0]//2;xmid0=xc+70*sc;xmid1=xc+103*sc
            ymin=y0-18*sc;ymax=y0+32*sc
            assert px+8*sc<=xmid0<xmid1<=px+pw-8*sc and py+7*sc<=ymin<ymax<=py+ph-50*sc,(panel,rect)
            raw_prof=profile(raw_bright,raw_dark,xmid0,xmid1,ymin,ymax)
            modal_prof=profile(modal_bright,modal_dark,xmid0,xmid1,ymin,ymax)
            raw=edge_metrics(raw_prof,sc);material=edge_metrics(modal_prof,sc)
            assert raw['amplitude']>160 and raw['rise10to90Logical'] is not None and raw['rise10to90Logical']<=2,raw
            if glass:
                assert material['amplitude']>5,material
                assert material['rise10to90Logical'] is not None and material['rise10to90Logical']>=3.0,material
                assert material['amplitude']<raw['amplitude']*.8,'panel exposes too much raw swatch'
            else:
                assert abs(material['amplitude'])<=2 and float(np.max(np.abs(modal_prof)))<=3,'opaque material changed with hidden client repaint'
            fg=button_metrics(s,modal_bright,modal_dark,m)
            presented_material=None
            if s.weston:
                rw=edge_metrics(profile(raw_bright_w,raw_dark_w,xmid0,xmid1,ymin,ymax),sc)
                mw=edge_metrics(profile(modal_bright_w,modal_dark_w,xmid0,xmid1,ymin,ymax),sc)
                assert rw['amplitude']>160 and rw['rise10to90Logical'] is not None and rw['rise10to90Logical']<=2,rw
                if glass:
                    assert mw['amplitude']>5 and mw['rise10to90Logical'] is not None and mw['rise10to90Logical']>=3.0,mw
                else:assert abs(mw['amplitude'])<=2,mw
                presented_material={'readback':'private Weston framebuffer','rawEdge':rw,'modalEdge':mw,
                                    'foreground':button_metrics(s,modal_bright_w,modal_dark_w,m)}
            lock=lock_checks(s,events,dark_rect)
            shutil.copyfile(events,s.out/'pearl.events')
            h=hashlib.sha256()
            with a.binary.open('rb') as f:
                while block:=f.read(4*1024*1024):h.update(block)
            info={'mode':'baseline' if a.baseline else 'fallback' if a.fallback else 'glass','theme':a.theme,'scale':sc,'reduced':a.reduced,
                  'binarySha256':h.hexdigest(),'physical':list(s.physical),'logical':[s.w,s.h],
                  'renderer':a.gpu or 'private Xvfb software GLES', 'actualGlassPath':glass,'panelPhysical':list(panel),'markerPhysical':list(rect),
                  'samplePhysical':[xmid0,ymin,xmid1-xmid0,ymax-ymin],'rawEdge':raw,'modalEdge':material,
                  'rawProfile':np.round(raw_prof,3).tolist(),'modalProfile':np.round(modal_prof,3).tolist(),
                  'foreground':fg,'presentedMaterial':presented_material,'lock':lock, 'modalBlockedKeyAndPointer':True,'cancelRestoredRealFrame':True,'noPowerDispatch':True}
            (a.out/'result.json').write_text(json.dumps(info,indent=2)+'\n')
            print('PASS session visual material',info['mode'],a.theme,sc,'raw',raw,'modal',material,'foreground',fg,flush=True)
        finally:s.end()


def main():
    assert not os.environ.get('WAYLAND_DISPLAY') and not os.environ.get('WAYLAND_SOCKET'),'unset inherited Wayland session'
    gpu=validate_gpu() if os.environ.get('VEYRA_HEADLESS_GPU_RUNTIME') else None
    if not gpu:safe_authentication()
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--theme',choices=('light','dark'),required=True);p.add_argument('--scale',choices=(1,2),type=int,required=True)
    p.add_argument('--out',type=Path,required=True);p.add_argument('--binary',type=Path,default=ROOT/'target/debug/veyra-compositor')
    p.add_argument('--pack',type=Path);p.add_argument('--reduced',action='store_true')
    mode=p.add_mutually_exclusive_group();mode.add_argument('--baseline',action='store_true');mode.add_argument('--fallback',action='store_true')
    a=p.parse_args();a.gpu=gpu;a.xkb='us';a.case='visual-material';a.binary=a.binary.resolve(strict=True)
    a.out.mkdir(parents=True,exist_ok=bool(gpu));run(a)

if __name__=='__main__':main()
