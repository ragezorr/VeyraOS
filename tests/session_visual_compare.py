#!/usr/bin/env python3
"""Summarize already-captured session visuals; no app, input or display access."""
import argparse,json,subprocess
from pathlib import Path
import numpy as np


def read_image(p):
    w,h=map(int,subprocess.check_output(['ffprobe','-v','error','-select_streams','v:0','-show_entries','stream=width,height','-of','csv=s=x:p=0',p],text=True).strip().split('x'))
    raw=subprocess.check_output(['ffmpeg','-v','error','-i',p,'-f','rawvideo','-pix_fmt','rgb24','-frames:v','1','-threads','1','-'])
    return np.frombuffer(raw,np.uint8).reshape(h,w,3).astype(np.float32)


def clock(root):
    # Fit the common desktop→lock wallpaper tone on the unobscured side
    # regions, per channel. Segment time only in normalized central ROI.
    # Different displayed times or font rasterization can slightly change
    # extent; report actual observed frames, not exact Apple equivalence.
    a=read_image(root/'desktop-fixture-empty.png');b=read_image(root/'lock-rest.png');h,w=b.shape[:2]
    mask=np.zeros((h,w),bool)
    mask[int(.05*h):int(.30*h),int(.04*w):int(.26*w)]=True
    mask[int(.05*h):int(.30*h),int(.74*w):int(.96*w)]=True
    av=a[mask];bv=b[mask];pred=np.zeros_like(a)
    for c in range(3):
        k,t=np.linalg.lstsq(np.vstack([av[:,c],np.ones(av.shape[0])]).T,bv[:,c],rcond=None)[0]
        pred[:,:,c]=a[:,:,c]*k+t
    diff=np.max(np.abs(b-pred),axis=2);side=float(np.quantile(diff[mask],.99))
    y0=int(.13*h);x0=int(.25*w);roi=diff[y0:int(.285*h),x0:int(.75*w)]
    threshold=max(20,2.2*side);ys,xs=np.where(roi>threshold);assert xs.size>100
    box=[int(xs.min()+x0),int(ys.min()+y0),int(xs.max()+x0)+1,int(ys.max()+y0)+1]
    return {'physicalBboxX0Y0X1Y1':box,'heightFraction':round((box[3]-box[1])/h,4),
            'sideFitResidualP99':round(side,2),'threshold':round(threshold,2)}


def read(root,name):return json.loads((root/name/'result.json').read_text())


def main():
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--root',type=Path,required=True);p.add_argument('--out',type=Path,required=True);a=p.parse_args()
    r={'method':'Actual physical frames; clock segments from per-channel affine desktop-to-lock wallpaper fit on side regions, normalized center time ROI; backdrop profile from same screen coordinates before/after controlled real client repaint.','comparisons':{}}
    for suffix in ('light1','dark2'):
        old_name=f'baseline-{suffix}';new_name=f'visual-{suffix}';old=read(a.root,old_name);new=read(a.root,new_name)
        for k in ('theme','scale','physical','logical','markerPhysical','samplePhysical','rawProfile'):
            assert old[k]==new[k],(suffix,k,old[k],new[k])
        r['comparisons'][suffix]={'matchedSource':True,'physical':new['physical'],'scale':new['scale'],
            'oldPanel':old['panelPhysical'],'newPanel':new['panelPhysical'],'marker':new['markerPhysical'],'sample':new['samplePhysical'],
            'rawEdge':new['rawEdge'],'oldOpaqueEdge':old['modalEdge'],'newBackdropEdge':new['modalEdge'],
            'responseFractionOfRaw':round(new['modalEdge']['amplitude']/new['rawEdge']['amplitude'],4),
            'oldForeground':old['foreground'],'newForeground':new['foreground'],
            'oldClock':clock(a.root/old_name/'capture'),'newClock':clock(a.root/new_name/'capture'),'lockHit':new['lock']}
    f=a.root/'fallback-light1/result.json'
    if f.exists():
        d=json.loads(f.read_text());r['fallback']={'actualGlassPath':d['actualGlassPath'],'modalEdge':d['modalEdge'],'foreground':d['foreground'],'lock':d['lock']}
    a.out.write_text(json.dumps(r,indent=2)+'\n');print(json.dumps(r,indent=2))

if __name__=='__main__':main()
