#!/usr/bin/env python3
"""Measure V41 window motion in an offline, temporary headless Chromium profile.
The actual V41 HTML stays byte-for-byte intact; freeze its own Web Animations API
timeline at known instants instead of measuring OS wall time via screenshots.
"""
import argparse
import base64
import hashlib
import json
from pathlib import Path
import tempfile

from v41_reference_capture import DevTools, SOURCE, png_size, wait_for

EXPECTED = "ed8efee0ffcf77a5606081e6cba37f6fc293312f50d58e106d8264c9915eae01"
W, H = 1000, 500


def run(dpr, theme, out):
    assert hashlib.sha256(SOURCE.read_bytes()).hexdigest() == EXPECTED
    out.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory(prefix="veyra-v41-motion-") as tmp, (out/"browser.log").open("w") as log:
        b = DevTools(Path(tmp)/"profile", log)
        try:
            tid = next(t["targetId"] for t in b.request("Target.getTargets")["targetInfos"] if t["type"]=="page")
            b.session = b.request("Target.attachToTarget", targetId=tid, flatten=True)["sessionId"]
            b.request("Network.enable")
            b.request("Network.setBlockedURLs",urls=["http://*", "https://*"])
            b.request("Emulation.setDeviceMetricsOverride",width=W,height=H,mobile=False,deviceScaleFactor=dpr)
            def reduced(value):
                b.request("Emulation.setEmulatedMedia",features=[{"name":"prefers-reduced-motion","value":"reduce" if value else "no-preference"}])
            reduced(False)
            b.request("Page.navigate",url=SOURCE.as_uri())
            wait_for(b,"document.readyState === 'complete' && !!document.querySelector('#files .min')","actual V41")
            b.evaluate("document.documentElement.dataset.theme="+json.dumps(theme))
            def snap(name):
                raw=base64.b64decode(b.request("Page.captureScreenshot",format="png",fromSurface=True)["data"])
                assert png_size(raw)==(W*dpr,H*dpr)
                (out/(name+".png")).write_bytes(raw)
            def dom(code):
                return b.evaluate("(()=>{const f=document.querySelector('#files');"+code+"})()")
            close="f.querySelector('.close').click();"
            open_files="document.querySelector('[data-app=files]').click();"
            state="return {hidden:f.hidden,state:f.dataset.windowState,count:f.getAnimations().length};"
            closed=dom(close+state);opened=dom(open_files+state)
            assert closed=={"hidden":True,"state":"closed","count":0}
            assert opened=={"hidden":False,"state":"normal","count":0}
            reference={"sha256":EXPECTED,"theme":theme,"dpr":dpr,"closed":closed,"opened":opened}
            for kind,click,span in [("minimize","f.querySelector('.min').click();",236),
                                    ("restore","document.querySelector('[data-app=min-files]').click();",211)]:
                data=dom(click+"window.__scaleProbe=f.getAnimations()[0];__scaleProbe.pause();"
                         "return {duration:__scaleProbe.effect.getTiming().duration,easing:__scaleProbe.effect.getTiming().easing};")
                assert data["duration"]==span and data["easing"].replace(" ","")=="cubic-bezier(0.26,0.76,0.24,1)"
                samples=[]
                for phase in [0,.125,.25,.5,.75,1]:
                    sample=dom(f"__scaleProbe.currentTime={span}*{phase};"
                               "const r=f.getBoundingClientRect();return {rect:[r.x,r.y,r.width,r.height],alpha:Number(getComputedStyle(f).opacity)};")
                    samples.append(sample)
                    if phase==.25: snap(kind+"-quarter")
                assert abs(samples[0]["alpha"]-(1 if kind=="minimize" else .42))<1e-5
                assert abs(samples[-1]["alpha"]-(.42 if kind=="minimize" else 1))<1e-5
                data["samples"]=samples
                reference[kind]=data
                dom("__scaleProbe.finish();return true;")
                wait_for(b,"document.querySelector('#files').dataset.windowState==="+repr("minimized" if kind=="minimize" else "normal"),"V41 endpoint")
            reduced(True)
            for name,command in [("minimized","f.querySelector('.min').click();"),("normal",open_files)]:
                s=dom(command+state)
                assert s["state"]==name and s["count"]==0
            reference["reducedMotion"]="immediate minimize and restore, zero animations"
            (out/"reference.json").write_text(json.dumps(reference,indent=2)+"\n")
            print("PASS V41 window motion",theme,dpr,flush=True)
        finally:
            b.close()


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__);p.add_argument("--out",type=Path,required=True)
    p.add_argument("--scale",type=int,choices=(1,2),required=True);p.add_argument("--theme",choices=("light","dark"),required=True)
    args=p.parse_args();run(args.scale,args.theme,args.out)
