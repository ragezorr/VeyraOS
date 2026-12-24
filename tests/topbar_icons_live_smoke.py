#!/usr/bin/env python3
"""Actual status glyph / popup activation at true 1x and 2x in private Xvfb.
No host applications, user settings, or hardware controls are touched."""
import argparse,json,re,tempfile,time,os,hashlib
import numpy as np
from pathlib import Path
from dock_stateful_live_smoke import safe_authentication
from input_sources_live_smoke import InputSession,rgb,changed_pixels
from file_menu_smoke import ROOT

KINDS=('input source','battery','wifi','spotlight','control')

def run(a):
    a.reduced=True;a.xkb='us';a.case='core'
    with tempfile.TemporaryDirectory(prefix='veyra-dock-catalog.',dir='/tmp') as td:
        s=InputSession(a,Path(td),a.out)
        if a.wide:
            s.w,s.h=1000,670
            s.physical=(1000*a.scale,670*a.scale)
        try:
            s.start();s.snapshot_park('topbar-idle');now=rgb(s);data={}
            for kind in KINDS:
                rx=re.compile(rf'desktop {kind} anchor (\d+),(\d+)')
                m=s.wait(lambda:rx.findall(s.trace()),f'actual {kind} hit anchor')
                x,y=map(int,m[-1]);assert 0<=x<s.w and y==12,(kind,x,y,s.w)
                at=len(s.trace());s.click(x,y);s.marker(f'desktop {kind} menu open=true',at)
                time.sleep(.35);s.park();s.snapshot(kind.replace(' ','-')+'-open');opened=rgb(s)
                assert changed_pixels(now[25*a.scale:],opened[25*a.scale:])>200*a.scale*a.scale,(kind,'no popup on screen')
                k=a.scale; left=max(0,(x-29)*k); right=min(s.physical[0],(x+29)*k)
                # Compare each open state to its own just-closed frame. Exclude
                # clock and unrelated desktop, measure selected capsule by actual
                # changed RGB pixels, allowing AA rounding at each real scale.
                before=now[:25*k,left:right].astype(np.int16); after=opened[:25*k,left:right].astype(np.int16)
                delta=np.max(np.abs(after-before),axis=2); yy,xx=np.where(delta>=5)
                assert len(xx)>30*k*k,(kind,'no visible selected capsule')
                pill={'width':(int(xx.max())-int(xx.min())+1)/k,'height':(int(yy.max())-int(yy.min())+1)/k,'cx':(int(xx.max())+int(xx.min())+1+2*left)/(2*k),'cy':(int(yy.max())+int(yy.min())+1)/(2*k),'medianChanged':float(np.median(delta[delta>=5])),'measurementClipped':bool(xx.min()==0 or xx.max()==delta.shape[1]-1)}
                # GPU popup blur can also change background across the bar.
                # Report clipped ROI as inconclusive for exact capsule size.
                if not pill['measurementClipped']:
                    assert abs(pill['cx']-x)<=2.0 and abs(pill['cy']-12.5)<=1.5,(kind,pill,[x,y])
                at=len(s.trace());s.ptr.key('Escape');s.marker(f'desktop {kind} menu open=false',at)
                time.sleep(.25);s.park();now=rgb(s);data[kind]={'anchor':[x,y],'open_and_close':True,'pill':pill}
            assert len(set(tuple(v['anchor']) for v in data.values()))==len(KINDS)
            (a.out/'result.json').write_text(json.dumps({'theme':a.theme,'scale':a.scale,'candidate':hashlib.sha256(a.binary.read_bytes()).hexdigest(),'logicalSize':[s.w,s.h],'results':data},indent=2)+'\n')
        finally:s.end()
    print('PASS all five distinct status anchors',a.theme,a.scale,flush=True)

if __name__=='__main__':
    safe_authentication();assert not os.environ.get('WAYLAND_DISPLAY') and not os.environ.get('WAYLAND_SOCKET')
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--theme',required=True,choices=('light','dark'));p.add_argument('--scale',type=int,required=True,choices=(1,2));p.add_argument('--out',type=Path,required=True);p.add_argument('--binary',type=Path,default=ROOT/'target/debug/veyra-compositor');p.add_argument('--pack',type=Path);p.add_argument('--wide',action='store_true',help='1000 logical width; Xvfb wide 2× synthetic click may be clamped');run(p.parse_args())
