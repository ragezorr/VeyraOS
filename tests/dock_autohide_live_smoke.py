#!/usr/bin/env python3
"""Actual bottom-edge Dock auto-hide, Preferences watcher and no hidden hit.
Only a private authenticated Xvfb; does not change installed settings.
"""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import tempfile
import time
from dock_stateful_live_smoke import safe_authentication
from file_menu_smoke import prepare
from native_control_capture import verify_root_geometry
from nested_smoke import Pointer
from notification_live_smoke import compositor, wait_for
from notification_motion_smoke import FrameProbe, fast_click

TRACE = re.compile(r'dock visibility offset=(\d+) tray_y=(-?\d+) hidden=(\d)')


def write_preferences(stage, hidden):
    directory=stage/'config'/'veyra'
    directory.mkdir(mode=0o700,exist_ok=True)
    target=directory/'dock-preferences'
    temporary=directory/'dock-preferences-test.tmp'
    temporary.write_text('VEYRA-DOCK-PREFERENCES-1\nsize=100\nmagnification=100\n'
                         f'auto-hide={int(hidden)}\nindicators=1\nminimize-into-app=0\n')
    temporary.chmod(0o600)
    os.replace(temporary,target)


def main(a):
    safe_authentication()
    a.out.mkdir(parents=True,exist_ok=False)
    with tempfile.TemporaryDirectory(prefix='veyra-autohide-') as tmp:
        stage=Path(tmp)
        env=prepare(stage,a.theme)
        env.update(VEYRA_TEST_XVFB='1',VEYRA_DOCK_VISIBILITY_TRACE='1',VEYRA_PERF_TRACE='1',
                   VEYRA_REDUCE_MOTION=str(int(a.reduced)),
                   DBUS_SESSION_BUS_ADDRESS='unix:path='+str(stage/'no-bus'),
                   DBUS_SYSTEM_BUS_ADDRESS='unix:path='+str(stage/'no-system-bus'))
        # Keep fixed historical Files coordinates; the autohide algorithm does
        # not depend on the system slot section or on app lifecycle policy.
        with compositor(stage,env) as (proc,log):
            ptr=Pointer()
            try:
                ptr.focus_outer()
                verify_root_geometry(ptr,(1000,670))
                probe=FrameProbe(ptr)
                trace=lambda:log.read_text()
                def wait(pred,label): return wait_for(proc,log,pred,label,timeout=8)
                def states(mark): return [tuple(map(int,m)) for m in TRACE.findall(trace()[mark:])]
                def settled(mark,hidden):
                    return wait(lambda: states(mark) and (states(mark)[-1][2]==1 if hidden else states(mark)[-1][0]==0),
                                f'no settled hidden={hidden}')
                def bottom(): return probe.read((300,550,400,120))[1]
                ptr.move(850,300);time.sleep(.3)
                initial=bottom()
                mark=len(trace());write_preferences(stage,True);settled(mark,True)
                hide=states(mark);time.sleep(.25);hidden=bottom()
                assert hidden!=initial,'Dock never changed bottom framebuffer'
                if a.reduced: assert len(hide)==1, hide
                else: assert len(hide)>=2 and any(x[2]==0 for x in hide), hide
                mark=len(trace());time.sleep(.45)
                assert not states(mark),'idle hidden Dock kept generating visibility frames'
                assert bottom()==hidden,'hidden Dock still changed bottom pixels'
                # Clicking the old Files position when Dock is out of sight
                # must not launch or focus a hidden app.
                mark=len(trace());fast_click(ptr,(455,635));time.sleep(.23)
                assert 'dock launch local.veyra.Files' not in trace()[mark:]
                assert not states(mark),'old invisible icon became a reveal area'
                mark=len(trace());ptr.move(500,669);settled(mark,False)
                reveal=states(mark);time.sleep(.2)
                if a.reduced: assert len(reveal)==1,reveal
                else: assert len(reveal)>=2,reveal
                assert bottom()!=hidden
                # Open a real icon menu and move to the opposite upper side.
                # The active context keeps Dock visible even off the tray.
                ptr.move(455,635)
                for down in (1,0):
                    ptr.test.XTestFakeButtonEvent(ptr.d,3,down,0);ptr.lib.XFlush(ptr.d);time.sleep(.08)
                wait(lambda:'dock menu open=true id=local.veyra.Files' in trace(),'real Files menu never opened')
                mark=len(trace());ptr.move(850,300);time.sleep(.3)
                assert not states(mark),'open Dock menu failed to hold reveal'
                ptr.key('Escape');settled(mark,True)
                mark=len(trace());write_preferences(stage,False);settled(mark,False)
                ptr.move(850,300);time.sleep(.3)
                assert bottom()!=hidden,'disabling preference did not restore visible Dock'
                (a.out/'result.json').write_text(json.dumps({'hide':hide,'reveal':reveal,'reduced':a.reduced,'theme':a.theme},indent=2)+'\n')
                print('PASS live auto-hide',a.theme,a.reduced)
            finally:
                ptr.close();shutil.copyfile(log,a.out/'native.log')


if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--theme',choices=('light','dark'),required=True)
    p.add_argument('--out',type=Path,required=True)
    p.add_argument('--reduced',action='store_true')
    main(p.parse_args())
