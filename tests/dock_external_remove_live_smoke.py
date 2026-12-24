#!/usr/bin/env python3
"""Actual drag-out of an external registered app alias; no launch or deletion."""
import argparse,os,tempfile,time,json
from pathlib import Path
from dock_catalog_live_smoke import fixtures
from dock_stateful_live_smoke import native_run,safe_authentication

def main(a):
    safe_authentication()
    assert not os.environ.get('WAYLAND_DISPLAY') and not os.environ.get('WAYLAND_SOCKET')
    a.out.mkdir(parents=True,exist_ok=False)
    with tempfile.TemporaryDirectory(prefix='veyra-dock-catalog.') as d:
        stage=Path(d);env,_=fixtures(stage,a.theme)
        env.update(VEYRA_TEST_XVFB='1',VEYRA_SYSTEM_CONTROLS='readonly',
                   VEYRA_REDUCE_MOTION='1',DBUS_SESSION_BUS_ADDRESS=f'unix:path={stage}/no-bus',
                   DBUS_SYSTEM_BUS_ADDRESS=f'unix:path={stage}/no-bus')
        if a.pack:env['VEYRA_COLLOID_ICON_THEME']=str(a.pack.resolve(strict=True))
        with native_run(stage,env,a.out,'external-drag') as t:
            t.toggle('pin','Cobalt');t.toggle('pin','Amber');t.expect_order(['Cobalt','Amber']);t.saved(('Cobalt','Amber'))
            initial=t.pin_path.read_bytes();before=t.starts()
            def remove(cancel):
                mark=len(t.trace());x,y=t.coord('Cobalt');t.ptr.move(x,y);t.ptr.button(1);t.ptr.move(x,y-170)
                t.marker('dock drag remove-hint=true',mark);time.sleep(.2)
                if cancel:t.ptr.key('Escape')
                t.ptr.button(0);t.settle()
                t.marker('dock drag cancel' if cancel else 'dock drag remove',mark)
            remove(True);t.expect_order(['Cobalt','Amber']);assert t.pin_path.read_bytes()==initial
            remove(False);t.expect_order(['Amber']);t.saved(('Amber',));assert t.starts()==before
            t.snapshot('external-removed')
        with native_run(stage,env,a.out,'external-restart') as t:
            t.expect_order(['Amber']);t.saved(('Amber',));assert not t.starts()
    (a.out/'result.json').write_text(json.dumps({'theme':a.theme,'externalDragRemove':True,'cancel':True,'persisted':True,'noLaunch':True},indent=2)+'\n')
    print('PASS external drag-out, Escape, persistence and no launch')
if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--theme',choices=('light','dark'),required=True);p.add_argument('--out',type=Path,required=True);p.add_argument('--pack',type=Path);main(p.parse_args())
