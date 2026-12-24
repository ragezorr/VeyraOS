#!/usr/bin/env python3
"""Focused startup shader warm verification using three actual native Rust apps."""
import argparse
import json
from pathlib import Path
import re
import tempfile

from dock_perf import TRACE
from dock_stateful_live_smoke import native_run,safe_authentication
from file_menu_smoke import prepare
from window_overview_live_smoke import (
    OPEN,SWITCH_OPEN,PARK,check_renderer,close_overview,hover_preview,
    idle_frames,overview,resize_reference,switcher_close,switcher_open,
)


def timing(t,regex):
    opened=regex.search(t.trace())
    match=TRACE.search(t.trace()[opened.end():])
    assert match is not None, t.trace()
    interval,prepare,draw,submit,animated=map(int,match.groups())
    return {"prepare_ms":prepare/1000,"draw_ms":draw/1000,"submit_ms":submit/1000}


def scenario(t):
    # No modal opened by warmup itself; the first presented desktop should
    # be a stable clean frame, after the shader warm draw/clear.
    assert not OPEN.search(t.trace()) and not SWITCH_OPEN.search(t.trace()),t.trace()
    t.snapshot("startup-clean")
    assert idle_frames(t)==0
    for label,x in (("Files",454),("Notes",500),("Settings",545)):
        start=len(t.trace())
        t.ptr.click(x,635)
        t.marker(f"dock launch local.veyra.{label} pid=",start)
        t.marker("client surface mapped",start)
        t.settle()
    resize_reference(t)
    t.ptr.move(*PARK)
    t.settle(park=False)
    t.snapshot("native-apps-desktop")
    roi=(0,25,t.width,t.height-95)
    before=t.probe.read(roi)
    _,mission=overview(t,"mission-control",None,snapshot="native-apps-mission")
    assert len(mission)==3,mission
    overview_draw=timing(t,OPEN)
    mission_idle=idle_frames(t)
    hover_preview(t,mission,next(iter(mission)),"native-apps-mission-hover")
    close_overview(t,lambda:t.ptr.key("Escape"))
    t.ptr.move(*PARK)
    t.wait(lambda:t.probe.read(roi)==before,"modal close failed to return actual desktop pixels")
    t.snapshot("native-apps-mission-closed")
    _,selected=switcher_open(t,3,snapshot="native-apps-switcher",verify_icons=False)
    try:
        switcher_time=timing(t,SWITCH_OPEN)
        switcher_idle=idle_frames(t)
        switcher_close(t,selected,cancel=True)
    finally:
        t.ptr.hold_key("Alt_L",0)
    t.ptr.move(*PARK)
    t.wait(lambda:t.probe.read(roi)==before,"switcher Escape failed to restore exact desktop pixels")
    t.snapshot("native-apps-switcher-closed")
    desktop_idle=idle_frames(t)
    assert mission_idle==switcher_idle==desktop_idle==0,(mission_idle,switcher_idle,desktop_idle)
    check_renderer(t)
    lines=t.trace().splitlines()
    warm=[line for line in lines if "warm" in line.lower() and ("overview" in line.lower() or "switcher" in line.lower())]
    for pattern in (r"desktop app-switcher warm prepare_us=\d+ pending=true",
                    r"desktop app-switcher warm draw_us=\d+ gpu=true",
                    r"desktop overview warm prepare_us=\d+ pending=true textures=3",
                    r"desktop overview warm draw_us=\d+ draws=5"):
        assert sum(bool(re.fullmatch(pattern,line)) for line in warm)==1,(pattern,warm)
    for error in ("Overview synthetic warm texture unavailable","Overview shape warm-up unavailable",
                  "Overview clip warm-up unavailable","Overview Spaces warm-up unavailable"):
        assert error not in t.trace(),error
    return {"viewport":[1280,720],"startupWarm":warm,"firstMission":overview_draw,
            "firstSwitcher":switcher_time,"missionIdleFrames":mission_idle,
            "switcherIdleFrames":switcher_idle,"desktopIdleFrames":desktop_idle,
            "closedRestoresExactDesktopPixels":True,
            "threeActualNativeRustClients":True}

def main():
    p=argparse.ArgumentParser()
    p.add_argument("--theme",required=True,choices=("light","dark"))
    p.add_argument("--out",required=True,type=Path)
    a=p.parse_args()
    safe_authentication()
    a.out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-dock-catalog.",dir="/tmp") as work:
        stage=Path(work)
        env=prepare(stage,a.theme)
        env.update(VEYRA_TEST_XVFB="1",VEYRA_PERF_TRACE="1",VEYRA_SETTINGS_PAGE="appearance",
                   VEYRA_OVERVIEW_TRACE="1",XKB_DEFAULT_LAYOUT="us",
                   DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={stage/'no-system-bus'}",
                   DBUS_SESSION_BUS_ADDRESS=f"unix:path={stage/'no-session-bus'}")
        with native_run(stage,env,a.out,"warm-native") as t:
            result=scenario(t)
    result["theme"]=a.theme
    (a.out/"acceptance.json").write_text(json.dumps(result,ensure_ascii=False,indent=2)+"\n")
    print(json.dumps(result,ensure_ascii=False,indent=2))

if __name__=="__main__": main()
