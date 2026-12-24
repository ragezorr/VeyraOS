#!/usr/bin/env python3
"""Actual GPU/native status glyph screenshots using capture-only synthetic data.
No real power/network monitors or broker; this is visual evidence only.
Render true physical 1× or 2× output under authenticated private Xvfb.
"""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile
import time
import re
from dock_stateful_live_smoke import safe_authentication
from native_control_capture import ROOT,wait_log,verify_root_geometry,move_pointer,stop
from nested_smoke import Pointer
from notification_motion_smoke import FrameProbe
from settings_pages_live_smoke import profile_env,write_png,sha


def run(theme,scale,out):
    out.mkdir(parents=True,exist_ok=True);report={}
    for mode in ('battery','battery-charging','wifi'):
        with tempfile.TemporaryDirectory(prefix='veyra-polish-status.',dir='/tmp') as td:
            stage=Path(td);env=profile_env(stage,theme,'full')
            env.update(WINIT_X11_SCALE_FACTOR=str(scale),VEYRA_CAPTURE_SIZE='1000x740',VEYRA_CAPTURE_OPEN=mode)
            path=out/(mode+'.log');proc=p=None
            with path.open('w') as f:
                try:
                    proc=subprocess.Popen([ROOT/'target/debug/veyra-compositor','--desktop'],cwd=ROOT,env=env,stdout=f,stderr=f,stdin=subprocess.DEVNULL)
                    wait_log(proc,path,f'desktop frame ready {1000*scale}x{740*scale}',timeout=25)
                    trace=wait_log(proc,path,'visual capture logical=')
                    assert f'physical={1000*scale}x{740*scale}' in trace or f'desktop frame ready {1000*scale}x{740*scale}' in trace
                    p=Pointer();p.focus_outer();verify_root_geometry(p,(1000*scale,740*scale));move_pointer(p,30*scale,540*scale);time.sleep(.45)
                    probe=FrameProbe(p)
                    def capture(name,r):
                        xx,yy,ww,hh=r;raw=probe.read((xx*scale,yy*scale,ww*scale,hh*scale));target=out/(name+'.png')
                        write_png(target,raw,(ww*scale,hh*scale));return sha(target)
                    popup=(742,27,252,93) if mode=='wifi' else (710,27,284,86)
                    hashes={'popup':capture(mode+'-popup',popup),'topbar':capture(mode+'-topbar',(690,0,310,25))}
                    if mode=='wifi':hashes['glyph']=capture(mode+'-glyph',(754,91,22,22))
                    else:hashes['glyph']=capture(mode+'-glyph',(927,38,30,20))
                    # Capture mode is explicitly synthetic 74% or QA Network.
                    # No claim of host battery state/current network.
                    report[mode]={'synthetic':True,'logicalCard':popup,'physicalScale':scale,'captureHashes':hashes}
                finally:
                    if p:p.close()
                    if proc:stop(proc)
    (out/'acceptance.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n');print('PASS synthetic status glyph '+theme+' '+str(scale)+'x',flush=True)

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--theme',choices=('light','dark'),required=True);p.add_argument('--scale',choices=(1,2),type=int,required=True);p.add_argument('--out',type=Path,required=True);a=p.parse_args();safe_authentication();run(a.theme,a.scale,a.out)
