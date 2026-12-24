#!/usr/bin/env python3
"""Strict full-output comparison. Render-time position or alpha approximations never qualify."""
import argparse,json,re,zlib
from pathlib import Path
from collections import Counter
import numpy as np
from dock_partial_pixel_compare import write_png

def read(q,j,k):
    return np.frombuffer(zlib.decompress((q/(k+'.rgbz')).read_bytes()),np.uint8).reshape(j['height'],j['width'],3)
def stats(frames):
    by=Counter(r[1] for r in frames)
    return dict(by), sum(z[0]=='partial' for z in frames)
def main(a):
    md=[json.loads((p/'result.json').read_text()) for p in (a.ref,a.cand)]
    r,c=md
    assert all(r[k]==c[k] for k in ('width','height','scale','theme','reduced')) and set(r['scenes'])==set(c['scenes'])
    a.out.mkdir(exist_ok=True,parents=True);s=c['scale'];data={'compared':0,'changed':0,'scenes':{},'motion':{},'paths':{},'bothBuffersAmbiguous':[]}
    total=0
    for k in r['scenes']:
        x,y=read(a.ref,r,k),read(a.cand,c,k);mask=np.any(x!=y,axis=2);changed=int(mask.sum());data['changed']+=changed;data['compared']+=int(mask.size)
        summary={'changed':changed}
        if changed:
            yy,xx=np.nonzero(mask)
            summary.update(bbox=[int(xx.min()),int(yy.min()),int(xx.max())+1,int(yy.max())+1],
                           peak=int(np.max(np.abs(x[mask].astype(np.int16)-y[mask].astype(np.int16)))))
            if not (a.out/'first-difference.png').exists():
                color=np.zeros_like(x);color[mask]=[255,38,7];write_png(a.out/'first-difference.png',color)
                write_png(a.out/('full-'+k+'.png'),x);write_png(a.out/('candidate-'+k+'.png'),y)
        data['scenes'][k]=summary
        kinds,n=stats(c['scenes'][k]['frames']);data['paths'][k]=kinds;total+=n
    assert r.get('static_clients',False)==c.get('static_clients',False)
    keys=set(c['motion'])&set(r['motion']);match=bad=0
    diagnostics=[]
    key_digests='strict_motion' if a.repeated else 'motion'
    keys=set(c.get(key_digests,{}))&set(r.get(key_digests,{}))
    for kind,entry in c['post_samples'].items():
        ct,np_=stats(entry['frames']);raw=0;good=0;mismatches=[];ambiguous=[]
        for k in sorted(keys):
            if not k.startswith(kind+'|'):continue
            # alpha != 1 and != MINI_ALPHA(0.42), so stable background/dock and settled endpoints cannot count.
            alphas=re.findall(r'@([0-9a-f]{8})',k)
            if not any(int(z,16)not in (0x3f800000,0x3ed70a3d,0) for z in alphas):continue
            raw+=1
            if len(r[key_digests][k])!=1 or len(c[key_digests][k])!=1:
                ambiguous.append(k);continue
            if r[key_digests][k]!=c[key_digests][k]:
                mismatches.append(k)
                p=[d/('motion-'+meta[key_digests][k][0]+'.rgbz') for d,meta in ((a.ref,r),(a.cand,c))]
                if all(v.is_file() for v in p):
                    ar=[np.frombuffer(zlib.decompress(v.read_bytes()),np.uint8).reshape(r['height'],r['width'],3) for v in p]
                    delta=np.any(ar[0]!=ar[1],axis=2);yy,xx=np.where(delta)
                    ident='bad-%02d'%(len(diagnostics)+1)
                    dd={'name':ident,'key':k,'pixels':len(xx),'bbox':[int(xx.min()),int(yy.min()),int(xx.max())+1,int(yy.max())+1]}
                    diag=np.zeros_like(ar[0]);diag[delta]=[255,38,7]
                    for nm,buf in [('full',ar[0]),('candidate',ar[1]),('delta',diag)]:write_png(a.out/(ident+'-'+nm+'.png'),buf)
                    diagnostics.append(dd)
            else:good+=1
        data['motion'][kind]={'intermediateMatches':good,'intermediateMismatches':mismatches,'ambiguous':ambiguous,
                'pathCounts':ct,'submittedPartial':np_,'actualMotionFrames':entry['real_frames']}
        match+=good;bad+=len(mismatches);total+=np_
    data['diagnostic']=diagnostics;data['repeatedExactPostSubmit']=a.repeated;data['intermediateExactMatches']=match;data['intermediateMismatches']=bad;data['actionPartialFrames']=total
    (a.out/'comparison.json').write_text(json.dumps(data,indent=2)+'\n')
    print(json.dumps({k:data[k] for k in ('compared','changed','actionPartialFrames','intermediateExactMatches','intermediateMismatches')}),flush=True)
    assert not data['changed'] and not bad,'Inspect comparison.json and the original frames'

if __name__=='__main__':
    p=argparse.ArgumentParser();p.add_argument('ref',type=Path);p.add_argument('cand',type=Path);p.add_argument('--out',required=True,type=Path);p.add_argument('--repeated',action='store_true',help='Require two sequential submissions of the identical exact pose before readback');main(p.parse_args())
