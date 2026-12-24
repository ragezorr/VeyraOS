#!/usr/bin/env python3
"""Private dark Dock test over an actual bright external Wayland window."""
import argparse
import json
import os
import subprocess
import tempfile
import time
from pathlib import Path
import numpy as np

from dock_stateful_live_smoke import safe_authentication
from dock_catalog_live_smoke import fixtures, LiveDock, NORMAL_ROW
from native_control_capture import stop, verify_root_geometry, wait_log, move_pointer
from nested_smoke import Pointer
from notification_motion_smoke import fast_click
from dock_partial_pixel_compare import write_png

def run(args):
    safe_authentication()
    args.out.mkdir(parents=True, exist_ok=False)
    binary = args.binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='veyra-dock-catalog.', dir='/tmp') as td:
        stage = Path(td)
        env, _ = fixtures(stage, 'dark')
        env.update(VEYRA_REDUCE_MOTION='1', VEYRA_SYSTEM_CONTROLS='readonly',
                   VEYRA_DESKTOP_TRACE='1', VEYRA_PERF_TRACE='1',
                   DBUS_SYSTEM_BUS_ADDRESS=f'unix:path={stage}/no-bus',
                   DBUS_SESSION_BUS_ADDRESS=f'unix:path={stage}/no-bus')
        if args.pack:
            env['VEYRA_COLLOID_ICON_THEME']=str(args.pack.resolve(strict=True))
        log = args.out/'native.log'
        with log.open('w') as f:
            proc = subprocess.Popen([binary,'--desktop'], env=env, cwd=binary.parent, stdout=f,stderr=f)
        ptr=None
        try:
            wait_log(proc,log,'desktop frame ready 1000x670',timeout=35)
            ptr=Pointer();ptr.focus_outer();verify_root_geometry(ptr,(1000,670))
            t=LiveDock(proc,log,ptr,stage,None)
            t.search('Pearl')
            offset=len(t.trace());fast_click(ptr,NORMAL_ROW)
            t.marker('dock external mapped id=org.veyra.qa.Pearl',offset)
            t.settle()
            def frame():
                stride,buf=t.probe.read((0,0,1000,670))
                return np.frombuffer(buf,np.uint8).reshape(670,stride//4,4)[:,:1000,2::-1].copy()
            a=frame()
            ys,xs=np.where(np.all(a[:480]==[241,235,217],axis=2))
            assert xs.size>6000, 'bright private Wayland client not visible'
            x0,y0=int(xs.min()),int(ys.min())
            # Move the actual client into the Dock from an interior pixel.
            start=(x0+60,y0+40)
            move_pointer(ptr,*start);ptr.hold_key('Alt_L',1);ptr.button(1)
            offset=len(t.trace())
            move_pointer(ptr,410,560);ptr.button(0);ptr.hold_key('Alt_L',0)
            t.marker('interactive move finished',offset)
            move_pointer(ptr,300,300);time.sleep(.5)
            a=frame()
            # Pearl must actually cover the local region above the glass.
            backdrop=a[580:596,497:504].reshape(-1,3)
            assert np.all(np.median(backdrop,axis=0)==[241,235,217]),np.median(backdrop,axis=0)
            # x=500 is the gap between two of the four Dock icons.
            through=a[626:633,497:502].reshape(-1,3)
            # Exclude artwork if an icon encroaches on a test pixel.
            source=np.median(backdrop,axis=0).astype(int)
            transmitted=np.median(through,axis=0).astype(int)
            write_png(args.out/'bright-under-dock.png',a[510:670,292:708])
            result=dict(source=source.tolist(),through=transmitted.tolist(),luma_ratio=round(float(transmitted.mean()/source.mean()),4))
            # The solid Pearl field ends before the navy client border at y640;
            # this interior sample must remain a genuinely bright field.
            assert 0.6 <= result['luma_ratio'] <= 1.05, result
            if args.expected_ratio:
                lo,hi=args.expected_ratio
                assert lo <= result['luma_ratio'] <= hi, result
            (args.out/'result.json').write_text(json.dumps(result,indent=2))
            print(json.dumps(result),flush=True)
        finally:
            if ptr:ptr.close()
            stop(proc)

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary',type=Path,required=True)
    p.add_argument('--out',type=Path,required=True)
    p.add_argument('--pack',type=Path)
    p.add_argument('--expected-ratio',type=float,nargs=2)
    run(p.parse_args())
