#!/usr/bin/env python3
"""Actual private nested alert button geometry and focus/disabled acceptance."""
import argparse, hashlib, json, os, re, tempfile, time
from pathlib import Path
import numpy as np
from session_power_live_smoke import Session
from session_visual_material_smoke import rgb, changed_pixels
from dock_stateful_live_smoke import safe_authentication
from dock_partial_pixel_compare import write_png
from file_menu_smoke import ROOT

BUTTON=re.compile(r'session dialog button (Cancel|Confirm) center=(-?\d+),(-?\d+)(?: bounds=(-?\d+),(-?\d+),(\d+)x(\d+))?')

def points(s,mark):
    result={}
    for which,cx,cy,x,y,w,h in BUTTON.findall(s.trace()[mark:]):
        cx,cy=int(cx),int(cy)
        result[which]=((cx,cy),tuple(map(int,(x,y,w,h))) if w else (cx-58,cy-14,116,28))
    assert result.keys()=={'Cancel','Confirm'}, result
    assert result['Cancel'][1][1:]==result['Confirm'][1][1:],result
    return result

def capture(s,name):
    time.sleep(.4)
    im=rgb(s);write_png(s.out/(name+'.png'),im);return im

def delta_profile(focused,unfocused,rect,scale):
    # Equal actual fills are measured away from centered labels and rounded
    # corners. Focus delta uses all RGB channels; focus is intentionally
    # distinguishable, but may not enlarge the outer silhouette.
    x,y,w,h=rect;mid=x+w//2
    a=focused[(y-5)*scale:(y+h+5)*scale,(mid-25)*scale:(mid-15)*scale]
    b=unfocused[(y-5)*scale:(y+h+5)*scale,(mid-25)*scale:(mid-15)*scale]
    d=np.median(np.max(np.abs(a.astype(np.int16)-b.astype(np.int16)),axis=2),axis=1)
    visible=np.flatnonzero(d>5)
    outside=np.r_[d[:5*scale],d[(5+h)*scale:]]
    return {'focusChangedRowsLogical':visible.size/scale,
            'outsideFocusRowsLogical':int(np.sum(outside>5))/scale,
            'outsideMaxRGBDelta':float(outside.max()),
            'maxFocusRGBDelta':float(d.max())}

def fill_profile(unfocused,rect,scale):
    x,y,w,h=rect;mid=x+w//2
    patch=unfocused[(y-5)*scale:(y+h+5)*scale,(mid-29)*scale:(mid-20)*scale].astype(float)
    p=np.median(patch,axis=1)
    # Interpolate the local underlying panel gradient outside the control.
    top=np.median(p[:3*scale],axis=0);bottom=np.median(p[-3*scale:],axis=0)
    base=np.linspace(top,bottom,len(p))
    delta=np.max(np.abs(p-base),axis=1)
    center=np.median(delta[9*scale:(h+1)*scale])
    assert center>4,('control indistinguishable from panel',center)
    visible=np.flatnonzero(delta>center*.5)
    return {'fillHalfContrastHeightLogical':(visible[-1]-visible[0]+1)/scale,
            'fillRGBDelta':float(center)}

def exercise(s):
    mark=s.dialog('Restart');buttons=points(s,mark)
    s.park();default=capture(s,'dialog-default')
    s.ptr.key('Tab');confirm=capture(s,'confirm-focused')
    s.ptr.key('Tab');cancel=capture(s,'cancel-focused')
    cancel_again=capture(s,'cancel-focus-return')
    if not s.a.baseline:
        # The initial pointer-opened modal has no visible focus indicator.
        # Compare each pill to its unfocused state after explicit navigation.
        S=s.a.scale
        for name,(_,rect) in buttons.items():
            x,y,w,h=rect
            u=confirm if name=='Cancel' else cancel
            assert changed_pixels(default[y*S:(y+h)*S,x*S:(x+w)*S],
                                  u[y*S:(y+h)*S,x*S:(x+w)*S])==0,('default ring present',name)
        # A pointer click on the panel but outside the buttons clears the
        # keyboard indicator without closing, submitting, or altering either pill.
        x,y,w,h=buttons['Cancel'][1]
        s.click(x+w//2,y-90);s.park();pointer=capture(s,'dialog-pointer-return')
        for name,(_,rect) in buttons.items():
            x,y,w,h=rect
            assert changed_pixels(default[y*S:(y+h)*S,x*S:(x+w)*S],
                                  pointer[y*S:(y+h)*S,x*S:(x+w)*S])==0,('mouse ring remains',name)
    assert changed_pixels(cancel,confirm)>25*s.a.scale**2,'focus did not visibly move'
    # Repeated focus produces same actual button pixels, except negligible
    # backdrop noise outside the controls.
    data={}
    for name,(center,rect) in buttons.items():
        f,u=(cancel,confirm) if name=='Cancel' else (confirm,cancel)
        focused=delta_profile(f,u,rect,s.a.scale)
        fill=fill_profile(u,rect,s.a.scale)
        assert focused['maxFocusRGBDelta']>5,('focus invisible',name,focused)
        assert abs(fill['fillHalfContrastHeightLogical']-rect[3])<=1.5, (name,fill,rect)
        if not s.a.baseline:
            assert focused['outsideFocusRowsLogical']<=1,('focus ring changes outer height',name,focused)
        data[name]={**focused,**fill,'logicalRect':rect}
        if not s.a.baseline:
            data[name]['defaultHasNoFocusPixels']=True
            data[name]['pointerClearsFocusPixels']=True
    assert abs(data['Cancel']['fillHalfContrastHeightLogical']-data['Confirm']['fillHalfContrastHeightLogical'])<=1
    s.ptr.key('Escape');s.marker('session dialog cancel action=Restart',mark)
    # Real direct nested Restart refuses without supervisor: safe disabled
    # test; no host restart and no daemon/system calls.
    mark=s.dialog('Restart');s.dialog_click('Restart','confirm',mark)
    s.marker('session end refused reason=unsupervised',mark)
    s.marker('session dialog refused action=Restart',mark)
    disabled_buttons=points(s,mark);s.park()
    disabled=capture(s,'confirm-disabled')
    requests=s.trace().count('session end requested action=Restart')
    s.dialog_click('Restart','confirm',mark);s.ptr.key('Tab')
    disabled_after=capture(s,'confirm-disabled-after-hit')
    assert s.trace().count('session end requested action=Restart')==requests
    assert s.alive()
    for name,(center,rect) in disabled_buttons.items():
        x,y,w,h=rect;S=s.a.scale
        patch=disabled[y*S:(y+h)*S,x*S:(x+w)*S]
        later=disabled_after[y*S:(y+h)*S,x*S:(x+w)*S]
        if name=='Confirm':assert changed_pixels(patch,later)<=S*S*3,'disabled button became focused or changed after click'
        data[name]['disabledLogicalRect']=rect
        if name=='Confirm':
            fill=fill_profile(disabled,rect,S)
            assert abs(fill['fillHalfContrastHeightLogical']-rect[3])<=1.5,('disabled visible height',fill)
            data[name]['disabledFillHalfContrastHeightLogical']=fill['fillHalfContrastHeightLogical']
    s.ptr.key('Escape');s.marker('session dialog cancel action=Restart',mark)
    return data

def main():
    safe_authentication()
    assert not os.environ.get('WAYLAND_DISPLAY') and not os.environ.get('WAYLAND_SOCKET')
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--theme',choices=('light','dark'),required=True);p.add_argument('--scale',type=int,choices=(1,2),required=True)
    p.add_argument('--binary',type=Path,default=ROOT/'target/debug/veyra-compositor');p.add_argument('--out',type=Path,required=True)
    p.add_argument('--pack',type=Path);p.add_argument('--baseline',action='store_true')
    a=p.parse_args();a.case='buttons';a.reduced=True;a.xkb='us'
    with tempfile.TemporaryDirectory(prefix='veyra-dock-catalog.',dir='/tmp') as temp:
        s=Session(a,Path(temp),a.out)
        try:
            s.start();data=exercise(s)
        finally:s.end()
    (a.out/'result.json').write_text(json.dumps({'scope':'private nested only','theme':a.theme,'scale':a.scale,
        'binarySha256':hashlib.sha256(a.binary.read_bytes()).hexdigest(),'buttons':data},indent=2)+'\n')
    print('PASS button geometry/focus/disabled',a.theme,a.scale,flush=True)
if __name__=='__main__':main()
