#!/usr/bin/env python3
"""Compare private actual rendered captures; RGB identity is the acceptance gate."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import struct
import zlib

import numpy as np


def frame(root, meta, scene):
    w,h=meta["scenes"][scene]
    raw=zlib.decompress((root/(scene+".rgbz")).read_bytes())
    return np.frombuffer(raw,np.uint8).reshape(h,w,3)


def write_png(path,rgb):
    h,w=rgb.shape[:2]
    def chunk(n,b): return struct.pack(">I",len(b))+n+b+struct.pack(">I",zlib.crc32(n+b)&0xffffffff)
    body=b"".join(b"\x00"+r.tobytes() for r in rgb)
    path.write_bytes(b"\x89PNG\r\n\x1a\n"+chunk(b"IHDR",struct.pack(">IIBBBBB",w,h,8,2,0,0,0))+
        chunk(b"IDAT",zlib.compress(body,3))+chunk(b"IEND",b""))


def main():
    p=argparse.ArgumentParser();p.add_argument("reference",type=Path);p.add_argument("candidate",type=Path)
    p.add_argument("--out",required=True,type=Path);p.add_argument("--popup-reference",type=Path);p.add_argument("--popup-candidate",type=Path);p.add_argument("--allow-full-fallback",action="store_true");a=p.parse_args()
    a.out.mkdir(parents=True,exist_ok=True)
    rm,cm=(json.loads((r/"capture.json").read_text()) for r in (a.reference,a.candidate))
    assert rm["scale"]==cm["scale"] and rm["theme"]==cm["theme"] and rm["scenes"]==cm["scenes"]
    s=rm["scale"];special={}
    if a.popup_reference or a.popup_candidate:
        assert a.popup_reference and a.popup_candidate
        for main, supplemental, meta in ((a.reference,a.popup_reference,rm),(a.candidate,a.popup_candidate,cm)):
            sm=json.loads((supplemental/"capture.json").read_text())
            assert sm["theme"]==meta["theme"] and sm["scale"]==s and sm["mode"]==meta["mode"]
            # A separately repeated menu must begin with the same underlying
            # scene, not just a similar looking background.
            assert np.array_equal(frame(main,meta,"08-exit-on-overlap"),frame(supplemental,sm,"08-exit-on-overlap"))
            assert sm["popupInk"]["openTopRowChanged"]>=150*s*s
            for k in ("09-context","10-dismiss-context"):
                special[(main,k)]=supplemental
                meta["actions"][k]=sm["actions"][k]
            meta["popupInk"]=sm["popupInk"]
    def get(main,meta,k):return frame(special.get((main,k),main),meta,k)
    report={"scale":s,"theme":rm["theme"],"noAge":cm["noAge"],"compared":0,"rawDifferent":0,
            "differentOutsideTimeText":0,"changedDockPixels":0,"scenes":{},"checks":{}}
    for name in rm["scenes"]:
        ra,ca=get(a.reference,rm,name),get(a.candidate,cm,name)
        dif=np.any(ra!=ca,axis=2); h,w=dif.shape
        raw_count=int(dif.sum())
        # Screen data is otherwise deterministic: the only uncontrolled area is
        # the wall-clock's hour:minute text, not the date, toolbar or status icons.
        dif[3*s:22*s,w-60*s:w-9*s]=False
        count=int(dif.sum());dock_diff=int(dif[-170*s:].sum());peak=0
        if count:
            ys,xs=np.nonzero(dif)
            peak=int(np.max(np.abs(ra[dif].astype(np.int16)-ca[dif].astype(np.int16))))
            box=[int(xs.min()),int(ys.min()),int(xs.max())+1,int(ys.max())+1]
        else: box=None
        report["compared"]+=h*w-19*s*51*s
        report["rawDifferent"]+=raw_count;report["differentOutsideTimeText"]+=count
        report["changedDockPixels"]+=dock_diff
        report["scenes"][name]={"rawCount":raw_count,"changedOutsideTime":count,"dockPixels":dock_diff,"bbox":box,"peak":peak}
        if count and not (a.out/"difference.png").exists():
            display=np.zeros_like(ra);display[dif]=[255,62,17]
            write_png(a.out/"difference.png",display)
            write_png(a.out/"different-full.png",ra);write_png(a.out/"different-partial.png",ca)
        if name in ("05-window-under-dock","07-hover-stopped-files"):
            write_png(a.out/(name+"-full.png"),ra[-154*s:,int(w/2)-192*s:int(w/2)+192*s])
            write_png(a.out/(name+"-candidate.png"),ca[-154*s:,int(w/2)-192*s:int(w/2)+192*s])
    # Compare same-scene outcomes internally too, ensuring the scenario is not vacuous.
    roi=lambda x:x[-160*s:,max(0,x.shape[1]//2-220*s):min(x.shape[1],x.shape[1]//2+220*s)]
    def dd(first,second):
        aa,bb=(roi(get(a.candidate,cm,k)) for k in (first,second))
        return int(np.any(aa!=bb,axis=2).sum())
    traces=cm["actions"]
    for stage_name in ("01-hover-files","02-hover-settings","03-leave","05-window-under-dock",
                       "06-hover-running-notes","07-hover-stopped-files","09-context","10-dismiss-context",
                       "11-settings","12-live-theme-flipped","13-resize","15-new-hover-after-resize","16-clean-exit"):
        values=traces[stage_name]["damage"]
        report["checks"][stage_name]={"full":sum(v[0]=="full" for v in values),"partial":sum(v[0]=="partial" for v in values),
                            "area":sorted({int(v[3]) for v in values}),"fallbacks":sorted({v[1] for v in values if v[0]=="full"})}
    raw=(a.candidate/"render.log").read_text(errors="replace")
    report["allFull"]=len(re.findall(r"desktop damage path=full",raw))
    report["allPartial"]=len(re.findall(r"desktop damage path=partial",raw))
    report["noAgeFrames"]=raw.count("fallback=no-age")
    report["actualAgeValues"]=sorted(set(re.findall(r"desktop damage [^\n]*? age=(\S+)",raw)))
    report["hoverVisiblePixels"]=dd("00-rest","01-hover-files")
    report["labelAndGeometryChange"]=dd("01-hover-files","02-hover-settings")
    report["stableTrayAfterLeave"]=dd("00-rest","03-leave")
    report["sceneUnderDockChanged"]=dd("03-leave","05-window-under-dock")
    report["cleanOverlapAfterLeave"]=dd("05-window-under-dock","08-exit-on-overlap")
    report["cleanAfterResize"]=dd("14-original-size","16-clean-exit")
    report["actualPopupTopRowPixels"]=cm.get("popupInk",{}).get("openTopRowChanged",0)
    report["popupVisiblePixels"]=dd("08-exit-on-overlap","09-context")
    rp,cp=rm["poses"],cm["poses"];rk=set(rp)&set(cp)
    # Stronger than endpoints: only equal measured intermediate easing
    # samples from the same direction, excluding any ambiguous observation.
    counts=lambda k:tuple(map(int,re.findall(r"\d+",k.split("|")[1].split("/")[0])))
    def is_mid(k):
        v=counts(k)
        # Notes is the centre at x500. V41 maximum native growth is 580
        # milli-steps; exclude the last percent of approach, too.
        return 1 < max(v) < 575
    candidates=sorted(k for k in rk if is_mid(k) and rp[k]!="ambiguous" and cp[k]!="ambiguous")
    report["unambiguousIntermediatePoseMatches"]=sum(rp[k]==cp[k] for k in candidates)
    report["intermediateMismatches"]=[k for k in candidates if rp[k]!=cp[k]]
    report["intermediateMatchedPoses"]=[k for k in candidates if rp[k]==cp[k]][:20]
    report["ambiguousPoseObservations"]=[sum(v=="ambiguous" for v in x.values()) for x in (rp,cp)]
    (a.out/"result.json").write_text(json.dumps(report,indent=2)+"\n")
    print(json.dumps({k:report[k] for k in ("scale","theme","noAge","compared","differentOutsideTimeText","changedDockPixels","allFull","allPartial","noAgeFrames","actualAgeValues","hoverVisiblePixels","labelAndGeometryChange","sceneUnderDockChanged","stableTrayAfterLeave","cleanOverlapAfterLeave","cleanAfterResize","popupVisiblePixels","unambiguousIntermediatePoseMatches","intermediateMismatches")}),flush=True)
    assert report["differentOutsideTimeText"]==0 and not report["intermediateMismatches"],"see result.json"
    assert report["hoverVisiblePixels"]>300*s*s and report["labelAndGeometryChange"]>300*s*s
    assert report["sceneUnderDockChanged"]>1000*s*s and report["popupVisiblePixels"]>500*s*s
    assert report["stableTrayAfterLeave"]==report["cleanOverlapAfterLeave"]==report["cleanAfterResize"]==0
    assert report["actualPopupTopRowPixels"]>=150*s*s
    if cm["noAge"]:assert not report["allPartial"] and report["noAgeFrames"]>0
    elif not a.allow_full_fallback:assert report["allPartial"]>0,"no actual partial presentation"
    # A certified window-move may now update the old/new window bounds and
    # the dock's sampled backdrop without clearing the entire framebuffer.
    # The preceding strict pixel-identity and overlap scene checks prove the
    # resulting frame; retain the full-refresh requirement for other scenes.
    overlap = traces["05-window-under-dock"]["damage"]
    assert report["checks"]["05-window-under-dock"]["full"] > 0 or any(
        row[0] == "partial" and row[1] == "window-move" and 0 < int(row[3]) <= int(row[5])
        for row in overlap
    ), "window move never refreshed its certified damage"
    for k in ("09-context","12-live-theme-flipped","13-resize"):
        assert report["checks"][k]["full"]>0,"scene transition never refreshed fully: "+k


if __name__=="__main__": main()
