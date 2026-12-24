#!/usr/bin/env python3
"""Three actual Veyra restarts, in a private Xvfb + private XDG profile only."""
import os
import re
import stat
import time
import tempfile
import subprocess
from contextlib import contextmanager
from pathlib import Path
from dock_stateful_live_smoke import safe_authentication
from file_menu_smoke import ROOT, prepare
from nested_smoke import Pointer
from native_control_capture import stop
from window_spaces_live_smoke import parsed_strip
from notification_layout_live_smoke import compact_window

def run(stage):
    env = prepare(stage, 'light')
    data = stage / 'state'
    data.mkdir(mode=0o700)
    env.update(XDG_STATE_HOME=str(data), VEYRA_TEST_XVFB='1', VEYRA_REDUCE_MOTION='1')
    saved = data / 'veyra' / 'session-layout-v1'
    @contextmanager
    def launch(n, args=()):
        log = stage / f'{n}.log'
        with log.open('w') as out:
            proc=subprocess.Popen([ROOT/'target/debug/veyra-compositor','--desktop',*args],env=env,stdout=out,stderr=out)
        ptr=None
        def await_(pred,what):
            until=time.monotonic()+10
            while time.monotonic()<until and proc.poll() is None:
                text=log.read_text(errors='replace')
                obj=pred(text)
                if obj: return obj
                time.sleep(.035)
            raise AssertionError(what+'; '+log.read_text(errors='replace')[-3500:])
        try:
            await_(lambda s:'desktop frame ready 1000x670' in s,'first frame')
            ptr=Pointer(); ptr.focus_outer()
            yield ptr,await_
        finally:
            if ptr:ptr.close()
            stop(proc)
        assert proc.returncode==0, (n,proc.returncode)
    def state(text):
        geom=re.search(r'^app files (\d+) (-?\d+) (-?\d+) (\d+) (\d+)$',text,re.M)
        assert geom and text.count('\napp ')==1, text
        return tuple(map(int,geom.groups()))
    def center(r):
        x,y,w,h=r;return x+w//2,y+h//2
    def expanded(ptr, wait):
        ptr.key('F3');wait(lambda s:parsed_strip(s),'actual Mission Control')
        ptr.move(500,18)
        return wait(lambda s:(r if (r:=parsed_strip(s)) and r['expanded'] else None),'presented expanded strip')
    # Real Files, real motion, real creation and activation of a second Space.
    with launch(1,('--open-files',)) as (p,wait):
        wait(lambda s:'client surface mapped 708x413' in s,'trusted Files')
        p.move(330,230);p.hold_key('Alt_L',1)
        try:
            p.button(1);p.move(415,287);p.button(0)
        finally:p.hold_key('Alt_L',0)
        m=wait(lambda s:re.search(r'interactive move finished (-?\d+),(-?\d+)',s),'drag')
        pos=tuple(map(int,m.groups()))
        strip=expanded(p,wait);p.click(*center(strip['plus']))
        strip=wait(lambda s:(r if (r:=parsed_strip(s)) and 2 in r['cards'] and r['expanded'] else None),'Space 2 added')
        p.click(*center(strip['cards'][2]['thumbnail']))
        wait(lambda s:'space switch from=1 to=2' in s,'switch to empty Space')
    first=saved.read_bytes()
    assert stat.S_IMODE(saved.stat().st_mode)==0o600
    assert b'spaces 2 2 1 2\n' in first and state(first.decode())==(1,*pos,708,413),first
    # --open-files doesn't switch away from the remembered empty desktop.
    with launch(2,('--open-files',)) as (p,wait):
        wait(lambda s:re.search(r'space window mapped surface=\S+ desk=1 accessory=false',s),'Files restored on saved desk')
        strip=expanded(p,wait);assert strip['current']==2 and set(strip['cards'])=={1,2}
    assert saved.read_bytes()==first, 'unchanged stable metadata should survive restart'
    # With no --open-files, no app is respawned. Explicit Dock activates its saved desk.
    with launch(3) as (p,wait):
        p.move(300,330);time.sleep(.25)
        assert 'dock launch ' not in (stage/'3.log').read_text()
        p.click(454,635)
        wait(lambda s:'space switch from=2 to=1' in s,'explicit Files followed to Space 1')
        time.sleep(.4)
        p.move(pos[0]+240,pos[1]+116);p.hold_key('Alt_L',1)
        try:
            p.button(1);p.move(pos[0]+253,pos[1]+131);p.button(0)
        finally:p.hold_key('Alt_L',0)
        m=wait(lambda s:re.search(r'interactive move finished (-?\d+),(-?\d+)',s),'restored real geometry')
        pos2=tuple(map(int,m.groups()));assert pos2==(pos[0]+13,pos[1]+15), (pos,pos2)
    assert state(saved.read_text())==(1,*pos2,708,413)
    # Downsized actual host. No app opened until after resize; late client configure is mandatory.
    with launch(4) as (p,wait):
        compact_window(p,500,430);time.sleep(.35);p.click(204,398)
        wait(lambda s:'dock launch local.veyra.Files' in s,'compact Dock')
        wait(lambda s:'client surface mapped 708x413' in s,'compact Files')
        wait(lambda s:re.search(r'window state .*size=500x\d+|window state .*500x\d+',s) or 'files layout 500x' in s or re.search(r'window normal .*500x\d+',s),'clamped client acknowledgement')
    _,x,y,w,h=state(saved.read_text())
    assert x==0 and y==25 and w==500 and 280<=h<=350,(x,y,w,h)
    # Corrupt data is left byte-for-byte untouched instead of silently reset.
    bad=b'unknown future version\n';saved.write_bytes(bad);old=saved.stat().st_ino
    with launch(5,('--open-files',)) as (_,wait):
        wait(lambda s:'Session layout unavailable' in s and 'client surface mapped 708x413' in s,'corrupt fallback')
    assert saved.read_bytes()==bad and saved.stat().st_ino==old
    print('PASS: actual native Files + Spaces 1/2 persisted; no automatic launch; explicit Dock follows, restored drag delta exact, resized work area clamps, unknown version untouched')
if __name__=='__main__':
    safe_authentication()
    with tempfile.TemporaryDirectory(prefix='veyra-session-layout.') as scratch:run(Path(scratch))
