#!/usr/bin/env python3
"""Supplemental genuine SSD/CSD preview geometry probe, private Xvfb only."""
import argparse
import json
from pathlib import Path
import shutil
import tempfile

from dock_stateful_live_smoke import safe_authentication
from nested_smoke import Pointer
from notification_live_smoke import compositor
from window_decoration_live_smoke import (
    CLIENT,CSD_HEAD,HEADER,SERVER,Decorations,active_rgb,chrome_colors,exact_bounds,
    prepare_fixture,
)
from window_overview_live_smoke import close_overview, overview, check_renderer, xywh_center

def scenario(t,env):
    pid=t.start_ssd()
    original=t.visible(SERVER)
    assert (original[2]-original[0],original[3]-original[1])==(316,210)
    _,mission=overview(t,"mission-control",None,snapshot="overview-negotiated-ssd")
    assert len(mission)==1,mission
    box=next(iter(mission.values()))["preview"]
    x,y,w,h=box
    assert abs(h-w*240/316)<2,(box,original)
    body=exact_bounds(t.probe,tuple(box),SERVER)
    assert body and abs(body[1]-y-w*HEADER/316)<=2,(body,box)
    # The actual negotiated 30px server chrome must have the same active
    # traffic lights. At the fixture's 1:1 preview dimensions use pixel
    # exact same control sampling as the pre-existing SSD live smoke.
    assert w==316 and h==240,(box,original)
    assert active_rgb(chrome_colors(t.probe,body)),("real SSD controls absent from preview",body,box)
    before=len(t.events_text())
    close_overview(t,lambda:t.ptr.click(*xywh_center(box)),selected=True)
    t.ptr.key("F8")
    t.case_trace(f"received-f8 pid={pid}",before)
    t.ensure_no_input(t.events_text()[:before].count("content-button "))
    # Real outer keyboard focus loss cancels modal instead of leaving
    # captured input/stale selection armed on returning to the nested UI.
    _,focused=overview(t,"mission-control",None)
    def lose_focus():
        t.ptr.lib.XSetInputFocus(t.ptr.d,t.ptr.lib.XDefaultRootWindow(t.ptr.d),1,0)
        t.ptr.lib.XFlush(t.ptr.d)
    close_overview(t,lose_focus)
    t.ptr.focus_outer()
    at=len(t.events_text())
    t.ptr.key("F8")
    t.case_trace(f"received-f8 pid={pid}",at)
    with t.peer(env,"client") as (csd,path):
        t.case_trace("decoration mode=1",path=path)
        _,combined=overview(t,"mission-control",None,snapshot="overview-ssd-and-csd")
        assert len(combined)==2
        seen={}
        for entry in combined.values():
            box=tuple(entry["preview"])
            x,y,w,h=box
            server=exact_bounds(t.probe,box,SERVER)
            client=exact_bounds(t.probe,box,CLIENT)
            assert bool(server)!=bool(client),(server,client,box)
            if server:
                assert abs(h-w*240/316)<2 and abs(server[1]-y-w*30/316)<=2,(server,box)
                seen["ssd"]=box
            else:
                assert abs(h-w*210/316)<2 and abs(client[1]-y-w*28/316)<=2,(client,box)
                # Client owns that titlebar; no second server decoration.
                head=t.probe.read((x+w//2,y+max(1,round(10*w/316)),1,1))[1][:3]
                assert head==bytes(reversed(CSD_HEAD)),(head,box)
                seen["csd"]=box
        assert set(seen)=={"ssd","csd"},seen
        before=len(t.events_text(path))
        close_overview(t,lambda:t.ptr.click(*xywh_center(seen["csd"])),selected=True)
        t.ptr.key("F8")
        t.case_trace(f"received-f8 pid={csd.pid}",before,path)
        assert "content-button" not in t.events_text(path)[before:]
    check_renderer(t)
    return {"negotiatedSSD":True,"headerLogicalPx":30,"singlePreview":box,
            "realCSDNoDuplicateTitlebar":True,"activatedRealPeer":True,
            "hostFocusLossCancelsModal":True}

def main():
    cli=argparse.ArgumentParser()
    cli.add_argument("--theme",choices=("light","dark"),required=True)
    cli.add_argument("--out",type=Path,required=True)
    a=cli.parse_args()
    safe_authentication()
    a.out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-dock-catalog.",dir="/tmp") as tmp:
        stage=Path(tmp)
        env=prepare_fixture(stage,a.theme)
        env.pop("VEYRA_REDUCE_MOTION",None)
        with compositor(stage,env,"overview-ssd") as (proc,log):
            pointer=Pointer()
            try:
                pointer.focus_outer()
                t=Decorations(proc,log,pointer,stage,a.out)
                report=scenario(t,env)
            finally:
                pointer.close()
                shutil.copyfile(log,a.out/"overview-ssd.log")
                for event in stage.glob("*.events"):
                    shutil.copyfile(event,a.out/event.name)
    (a.out/"acceptance.json").write_text(json.dumps(report,indent=2)+"\n")
    print(a.theme,report)

if __name__=="__main__": main()
