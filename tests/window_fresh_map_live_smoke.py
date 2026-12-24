#!/usr/bin/env python3
"""Real native Files/Notes and negotiated external SSD fresh-map smoke in private Xvfb.
The old Files-only trace is now first-map. Check cold maps and warm focus,
full geometry and no fade, reduced motion, and real external header/body join.
"""
import argparse
import json
from pathlib import Path
import re
import shutil
import tempfile
import time
from dock_stateful_live_smoke import safe_authentication
from native_control_capture import verify_root_geometry
from nested_smoke import Pointer
from notification_live_smoke import compositor
from notification_motion_smoke import fast_click
from spotlight_live_smoke import fast_keys, QUERY, CLOSED
from window_decoration_live_smoke import (
    Decorations, prepare_fixture, SERVER, HEADER, HEADER_TRACE,
    active_rgb, chrome_colors,
)

FRAME = re.compile(r'window motion frame kind=first-map x=(-?\d+) y=(-?\d+) w=(\d+) h=(\d+) alpha=([.\d]+) physical=(-?\d+),(-?\d+),(\d+)x(\d+)')
SETTLE = 'window motion settled kind=first-map'


def check_reveal(t, offset, reduced):
    t.marker('client surface mapped', offset)
    if not reduced:
        t.marker(SETTLE, offset)
    t.parked()
    trace = t.trace()[offset:]
    markers = FRAME.findall(trace)
    if reduced:
        assert not markers, trace
        return []
    assert trace.count(SETTLE) == 1, trace
    assert len(markers) >= 2 and all(float(m[4]) == 1 for m in markers), markers
    poses = [tuple(map(int, m[5:])) for m in markers]
    assert all(b[2] >= a[2] and b[3] >= a[3] for a,b in zip(poses,poses[1:])), poses
    cx,cy = 2*poses[0][0]+poses[0][2],2*poses[0][1]+poses[0][3]
    assert all(abs(2*x+w-cx)<=3 and abs(2*y+h-cy)<=3 for x,y,w,h in poses), poses
    assert poses[-1][2] > poses[0][2], poses
    return poses


def main(args):
    safe_authentication()
    args.out.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory(prefix='veyra-dock-catalog.', dir='/tmp') as tmp:
        stage = Path(tmp)
        env = prepare_fixture(stage, args.theme)
        env['VEYRA_REDUCE_MOTION'] = str(int(args.reduced))
        with compositor(stage, env) as (proc,log):
            ptr = Pointer()
            try:
                ptr.focus_outer()
                verify_root_geometry(ptr,(1000,670))
                t = Decorations(proc,log,ptr,stage,args.out)
                result = {}
                for app,pos in [('Files',(455,635)),('Notes',(500,635)),('Settings',(545,635))]:
                    offset=len(t.trace())
                    fast_click(ptr,pos)
                    t.marker(f'dock launch local.veyra.{app} pid=',offset)
                    result[app]=check_reveal(t,offset,args.reduced)
                    offset=len(t.trace())
                    fast_click(ptr,pos)
                    t.marker(f'dock focus local.veyra.{app}',offset)
                    t.parked()
                    assert not FRAME.findall(t.trace()[offset:]), 'warm focus launched a reveal'
                # Monitor appears dynamically in the Dock after a genuine
                # native Spotlight launch; it must use the same reveal.
                t.open()
                offset=len(t.trace())
                fast_keys(ptr,'monitor')
                t.wait(lambda: QUERY+'7\n' in t.trace()[offset:] and
                       re.search(r'native=1 apps=0 files=0',t.trace()[offset:]), 'native Monitor result')
                time.sleep(.15)
                offset=len(t.trace())
                fast_keys(ptr,['Return'])
                t.marker(CLOSED,offset)
                result['Monitor']=check_reveal(t,offset,args.reduced)
                # Actual managed client negotiates server-side decoration, not a mock.
                t.search('DecorQA')
                offset=len(t.trace())
                fast_click(ptr,(414,150))
                t.marker('dock external mapped id=org.veyra.qa.ServerDecor',offset)
                t.case_trace('decoration mode=2')
                result['ExternalSSD']=check_reveal(t,offset,args.reduced)
                body=t.visible(SERVER)
                width,height=body[2]-body[0],body[3]-body[1]
                assert (width,height)==(316,210),body
                header=(body[0],body[1]-HEADER,width,HEADER)
                assert header in [tuple(map(int,v)) for v in HEADER_TRACE.findall(t.trace()[offset:])]
                assert active_rgb(chrome_colors(t.probe,body)), 'actual SSD controls not joined to client'
                if result['ExternalSSD']:
                    first = result['ExternalSSD'][0]
                    assert abs(first[3] - round((height+HEADER)*931/951))<=2, (first,body)
                t.snapshot('settled-native-and-external')
                # Closing the genuine SSD via its red lamp must work after settlement.
                offset=len(t.trace())
                fast_click(ptr,(body[0]+19,body[1]-HEADER+15))
                t.marker('window decoration action close',offset)
                t.wait(lambda:t.pixels_in(SERVER) is None,'closed SSD left ghost pixels')
                (args.out/'result.json').write_text(json.dumps(result,indent=2)+'\n')
                print('PASS actual Files, Notes, Settings, Monitor, SSD fresh-map + warm focus + close',args.theme,args.reduced)
            finally:
                ptr.close()
                shutil.copyfile(log,args.out/'native.log')


if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--out',type=Path,required=True)
    p.add_argument('--theme',choices=('light','dark'),required=True)
    p.add_argument('--reduced',action='store_true')
    main(p.parse_args())
