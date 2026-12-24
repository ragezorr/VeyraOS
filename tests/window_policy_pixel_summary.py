#!/usr/bin/env python3
"""Summarise real post-submit policy choices, exact matched poses and stable pixels."""
import argparse,collections,json,re
from pathlib import Path

DAMAGE=re.compile(r'desktop damage path=(\S+) fallback=(\S+) .*?candidate_kind=(\S+) candidate_px=(\d+)')
def main():
    ap=argparse.ArgumentParser();ap.add_argument('full',type=Path);ap.add_argument('auto',type=Path);a=ap.parse_args()
    f,c=(json.loads((d/'result.json').read_text()) for d in (a.full,a.auto))
    assert (f['scale'],f['width'],f['height'])==(c['scale'],c['width'],c['height'])==(2,1000,1000)
    assert set(f['scenes'])==set(c['scenes']) and f['mode']=='off' and c['mode']=='auto'
    stable={k:f['scenes'][k]['checksum']==c['scenes'][k]['checksum'] for k in c['scenes']}
    counts=collections.Counter();areas=collections.defaultdict(set)
    for path,why,kind,n in DAMAGE.findall((a.auto/'render.log').read_text(errors='replace')):
        n=int(n)
        if kind not in ('window-resize','window-restore'):continue
        lo,hi=(400000,480000) if kind=='window-resize' else (420000,520000)
        if lo<n<=hi:
            k=kind+':'+path;counts[k]+=1;areas[k].add(n)
    good=[];bad=[];ambiguous=[]
    for k, hashes in c['pose_trace'].items():
        if not k.startswith('restore|') or not any(int(h,16) not in (0,0x3f800000,0x3ed70a3d) for h in re.findall(r'@([\da-f]{8})',k)):continue
        for digest, votes in hashes.items():
            eligible=[v for v in votes if v['path']=='partial' and v['candidate']=='window-restore' and 420000<v['area']<=520000]
            if not eligible or k not in f['motion']:continue
            row={'pose':k,'sha':digest,'area':sorted(set(v['area'] for v in eligible))}
            fs,cs=f['motion'][k],c['motion'][k]
            (ambiguous if len(fs)!=1 or len(cs)!=1 else good if fs==cs else bad).append(row)
    print(json.dumps({'presentation':c['presentation'],'stable':stable,'stable_pixels':len(stable)*1000000,'first_band_submissions':counts,'band_areas':{k:sorted(v) for k,v in areas.items()},'widened_restore_exact':good,'widened_restore_mismatch':bad,'widened_restore_ambiguous':ambiguous},indent=2));assert all(stable.values()) and not bad
if __name__=='__main__':main()
