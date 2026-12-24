#!/usr/bin/env python3
"""Real Settings page -> private per-user persistence -> compositor wake.
Only use authenticated private Xvfb, never production files or host hardware.
"""
import argparse
import os
from pathlib import Path
import re
import tempfile
from dock_stateful_live_smoke import native_run, safe_authentication
from settings_pages_live_smoke import profile_env, Settings, RECT, box, center
from spotlight_live_smoke import fast_keys

ROW = re.compile(r"settings dock row field=([\w-]+) rect=" + RECT)
PREF = "VEYRA-DOCK-PREFERENCES-1\n"
FIELDS = ("size", "magnification", "auto-hide", "indicators", "minimize-into-app")

def prefs_file(stage):
    return stage / "config/veyra/dock-preferences"

def saved(stage, expected):
    path = prefs_file(stage)
    return path.is_file() and path.read_text() == PREF + ''.join(f'{k}={v}\n' for k,v in zip(FIELDS,expected))

def marker(v):
    return "dock preferences " + ' '.join(f'{k}={x}' for k,x in zip(FIELDS,v))

def run(stage, env, output):
    with native_run(stage, env, output, "dock-prefs") as t:
        s = Settings(t)
        t.open()
        fast_keys(t.ptr,"settings")
        t.marker("native=1 apps=0 files=0")
        t.ptr.key("Return")
        t.marker("dock launch local.veyra.Settings pid=")
        t.marker("client surface mapped 764x590")
        s.page("dock")
        t.marker("settings dock row field=minimize-into-app")
        s.settle()
        s.snapshot("dock-prefs-default")
        values = [100,100,0,1,0]
        def change(field, value, how):
            before=len(t.trace())
            rows={m[1]:box(m.groups()[1:]) for m in ROW.finditer(t.trace())}
            x,y,w,h=rows[field]
            s.click((x+1 if how=="left" else x+w-1 if how=="right" else x+w//2,y+h//2))
            values[FIELDS.index(field)] = value
            t.marker(f"settings dock preference {field}={value}",before)
            t.wait(lambda:saved(stage,values),f"atomic preference {field} did not persist")
            t.marker(marker(values),before)
            s.settle()
        change("size",130,"right")
        change("magnification",0,"left")
        change("indicators",0,"middle")
        change("minimize-into-app",1,"middle")
        # Verify real keyboard navigation: Tab backwards from the focused
        # minimize switch to indicators, then Space restores its state.
        before=len(t.trace()); t.ptr.hold_key("Shift_L",1); t.ptr.key("Tab"); t.ptr.hold_key("Shift_L",0); t.ptr.key("space")
        values[3]=1
        t.marker(marker(values),before)
        t.wait(lambda:saved(stage,values),"keyboard toggle did not persist")
        change("indicators",0,"middle")
        before_hide=t.probe.read((0,630,1000,40))[1]
        change("auto-hide",1,"middle")
        t.ptr.move(920,570); t.settle(park=False)
        hidden=t.probe.read((0,630,1000,40))[1]
        assert hidden!=before_hide,"autohide did not change real presented Dock pixels"
        t.ptr.move(500,669); t.settle(park=False)
        shown=t.probe.read((0,630,1000,40))[1]
        assert shown!=hidden,"bottom edge did not reveal hidden Dock"
        s.snapshot("dock-prefs-edited")
        assert prefs_file(stage).stat().st_mode & 0o777 == 0o600
    # Restart compositor alone: persisted preferences are loaded before frame.
    with native_run(stage,env,output,"dock-prefs-restart") as t:
        t.marker(marker(values))
        assert saved(stage,values)
    print("PASS native Dock settings: all five controls, keyboard toggle, real edge reveal, private atomic persistence and restart",flush=True)

if __name__=="__main__":
    safe_authentication()
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--theme",choices=("light","dark"),default="light")
    p.add_argument("--out",type=Path)
    a=p.parse_args()
    if a.out:a.out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-dock-prefs-smoke-") as tmp:
        stage=Path(tmp)
        env=profile_env(stage,a.theme,"full",start="dock")
        env.pop("VEYRA_DOCK_SYSTEM_ITEMS",None)
        env.pop("VEYRA_NATIVE_LIFECYCLE",None)
        env.update(VEYRA_SYSTEM_CONTROLS="readonly",VEYRA_REDUCE_MOTION="1")
        run(stage,env,a.out)
