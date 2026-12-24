#!/usr/bin/env python3
"""Actual native visual-only 2× screenshots, no broker or host power/network.
Fallback for Xvfb pointer cap above y=1023: real direct private Wayland Settings
surface with actual readonly fixture; deterministic native CC visual capture.
No claim of authorized audio/brightness interactions at 2×.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time
from dock_stateful_live_smoke import StatefulDock,safe_authentication
from native_control_capture import ROOT,wait_log,verify_root_geometry,move_pointer,stop
from nested_smoke import Pointer
from notification_motion_smoke import FrameProbe
from settings_pages_live_smoke import profile_env,write_png,PAGES
from visual_polish_live_smoke import Polish


def run(theme,out):
    out.mkdir(parents=True,exist_ok=True);result={}
    with tempfile.TemporaryDirectory(prefix='veyra-polish-native2.',dir='/tmp') as td:
        stage=Path(td);env=profile_env(stage,theme,'full',start='general')
        env.update(WINIT_X11_SCALE_FACTOR='2',VEYRA_CAPTURE_SIZE='1000x740')
        log=out/'compositor.log';alog=out/'settings.log';proc=app=p=None
        with log.open('w') as f,alog.open('w') as af:
            try:
                proc=subprocess.Popen([ROOT/'target/debug/veyra-compositor','--desktop'],cwd=ROOT,env=env,stdout=f,stderr=f,stdin=subprocess.DEVNULL)
                data=wait_log(proc,log,'desktop frame ready 2000x1480',timeout=25)
                sock=Path(re.search(r'^VEYRA_WAYLAND_DISPLAY=(.+)$',data,re.M)[1]);assert sock.is_socket() and sock.is_relative_to(stage/'runtime')
                p=Pointer();p.focus_outer();verify_root_geometry(p,(2000,1480));t=StatefulDock(proc,log,p,stage,out)
                aenv={**env,'WAYLAND_DISPLAY':str(sock),'WAYLAND_DEBUG':'client'}
                aenv.pop('VEYRA_SYSTEM_CONTROL_FD',None)
                app=subprocess.Popen([ROOT/'target/debug/veyra-settings'],cwd=ROOT,env=aenv,stdout=af,stderr=af,stdin=subprocess.DEVNULL)
                wait_log(app,alog,'ready=764x590',timeout=15);wait_log(proc,log,'client surface mapped 764x590')
                s=Polish(t,scale=2);s.pid=app.pid;s.host_height=740;s.origin=(30,34)
                s.trace=lambda:t.trace()+alog.read_text()
                s.page('general',0,0);s.wait(lambda:re.search(r'create_buffer\([^\n]*, 1528, 1180, 6112,',s.trace()) and 'set_buffer_scale(2)' in s.trace(),'actual physical 2× Settings buffer absent');s.settle()
                _,px=s.raw((13,20,12,12));assert sum(r>150 and r>g+33 and r>b+33 for b,g,r in zip(px[0::4],px[1::4],px[2::4]))>30,'wrong actual origin'
                sidebar=s.sidebar_icons();pages={}
                for page in PAGES:
                    at=len(s.trace());s.page_to(page)
                    if page in ('wifi','bluetooth','general','display','sound','battery'):s.ready_data(page,at)
                    s.snapshot(page+'-2x');pages[page]=s.capture_hashes[page+'-2x']
                result['settings']={'nativeReadonlyFixture':True,'actualLogicalWindow':[764,590],'physicalBuffer':[1528,1180],'pages':pages,'sidebarIcons':sidebar}
            finally:
                if p:p.close()
                if app:stop(app)
                if proc:stop(proc)
    with tempfile.TemporaryDirectory(prefix='veyra-polish-cc2.',dir='/tmp') as td:
        stage=Path(td);env=profile_env(stage,theme,'full');env.update(WINIT_X11_SCALE_FACTOR='2',VEYRA_CAPTURE_SIZE='1000x740',VEYRA_CAPTURE_OPEN='1')
        log=out/'cc.log';proc=p=None
        with log.open('w') as f:
            try:
                proc=subprocess.Popen([ROOT/'target/debug/veyra-compositor','--desktop'],cwd=ROOT,env=env,stdout=f,stderr=f,stdin=subprocess.DEVNULL);wait_log(proc,log,'desktop frame ready 2000x1480',timeout=25);p=Pointer();p.focus_outer();verify_root_geometry(p,(2000,1480));move_pointer(p,40,700);time.sleep(.4)
                t=StatefulDock(proc,log,p,stage,out);s=Polish(t,scale=2);s.host_height=740;s.cc_capture('cc-all-tiles-2x');icons=s.cc_icons();result['cc']={'nativeVisualFixture':True,'physicalOutput':[2000,1480],'icons':icons}
            finally:
                if p:p.close()
                if proc:stop(proc)
    (out/'acceptance.json').write_text(json.dumps(result,ensure_ascii=False,indent=2)+'\n');print('PASS actual native visual-only 2x '+theme,flush=True)

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--theme',choices=('light','dark'),required=True);p.add_argument('--out',type=Path,required=True);a=p.parse_args();safe_authentication();run(a.theme,a.out)
