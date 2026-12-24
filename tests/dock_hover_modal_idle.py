#!/usr/bin/env python3
"""Authenticated private Xvfb: real tooltip -> Dock menu idle -> Escape/leave.
Sample the compositor event thread (not all Mesa workers) and its delivered
frames. Zero rendered frames alone cannot detect a continuously waking loop.
"""
import argparse, hashlib, json, os, re, subprocess, tempfile, time
import numpy as np
from pathlib import Path

from dock_stateful_live_smoke import safe_authentication, button
from nested_smoke import Pointer
from notification_motion_smoke import FrameProbe

ROOT=Path(__file__).resolve().parents[1]
MARK="dock perf interval_us="

def wait(proc,log,marker):
    end=time.monotonic()+12
    while time.monotonic()<end and proc.poll() is None:
        if marker in log.read_text(errors="replace"): return
        time.sleep(.04)
    raise AssertionError("not observed: "+marker)

def sample(proc,log):
    sched=Path(f"/proc/{proc.pid}/task/{proc.pid}/schedstat")
    status=Path(f"/proc/{proc.pid}/task/{proc.pid}/stat")
    baseline=int(sched.read_text().split()[0])
    frames=log.read_text().count(MARK)
    start=time.monotonic()
    sleeping=0
    for _ in range(40):
        time.sleep(.025)
        sleeping+=status.read_text().rsplit(")",1)[1].split()[0]=="S"
    return dict(mainCpuMs=round((int(sched.read_text().split()[0])-baseline)/1e6,2),
                wallMs=round((time.monotonic()-start)*1000),sleepSamples=sleeping,
                samples=40,frames=log.read_text().count(MARK)-frames)

def run(a):
    safe_authentication()
    exe=a.binary.resolve()
    with tempfile.TemporaryDirectory(prefix="veyra-dock-tooltip-idle.") as tmp:
        stage=Path(tmp)
        for name in ("home","runtime","config","data","cache","state"): (stage/name).mkdir(mode=0o700)
        env={k:v for k,v in os.environ.items() if k in ("PATH","LANG","DISPLAY","XAUTHORITY","XKB_CONFIG_ROOT")}
        env.update(HOME=str(stage/"home"),XDG_RUNTIME_DIR=str(stage/"runtime"),XDG_CONFIG_HOME=str(stage/"config"),
                   XDG_DATA_HOME=str(stage/"data"),XDG_CACHE_HOME=str(stage/"cache"),XDG_STATE_HOME=str(stage/"state"),
                   WINIT_UNIX_BACKEND="x11",WINIT_X11_SCALE_FACTOR="1", LIBGL_ALWAYS_SOFTWARE="1",
                   VEYRA_SESSION_THEME_FILE=str(stage/"theme"), VEYRA_SYSTEM_THEME=a.theme, VEYRA_DESKTOP_TRACE="1",
                   VEYRA_PERF_TRACE="1",VEYRA_SYSTEM_CONTROLS="readonly",PULSE_SERVER="unix:"+str(stage/"no-pulse"))
        (stage/"theme").write_text(a.theme+"\n")
        log=stage/"compositor.log"
        with log.open("w") as f:
            proc=subprocess.Popen([exe,"--desktop"],env=env,cwd=ROOT,stdin=subprocess.DEVNULL,stdout=f,stderr=f)
            p=None
            try:
                wait(proc,log,"desktop frame ready 1000x670")
                assert Path(re.search("^VEYRA_WAYLAND_DISPLAY=(.+)$",log.read_text(),re.M)[1]).is_relative_to(stage/"runtime")
                p=Pointer();p.focus_outer();p.move(310,420);time.sleep(.35)
                probe=FrameProbe(p); roi=(430,502,140,65)
                resting=probe.read(roi)[1]
                p.move(500,635)
                intermediates=[]
                until=time.monotonic()+.42
                while time.monotonic()<until:
                    intermediates.append(probe.read(roi)[1]);time.sleep(.006)
                time.sleep(.09)
                hovered=probe.read(roi)[1]
                changed=sum(a!=b for a,b in zip(resting,hovered))
                assert changed>450, ("no real tooltip over hovered icon",changed)
                # Flat inside pixels of the settled capsule, not the edge or
                # glyphs moving across the sampled point. Intermediate intensity
                # on this plateau proves opacity was actually presented.
                to_rgb=lambda raw: np.frombuffer(raw,dtype=np.uint8).reshape(roi[3],roi[2],4)[:,:,:3].astype(np.int16)
                before=to_rgb(resting); final=to_rgb(hovered); difference=(final-before).astype(np.int32)
                weight=(difference*difference).sum(axis=2)
                mask=weight>600
                inner=np.zeros_like(mask)
                inside=inner[2:-2,2:-2]
                inside[:]=mask[2:-2,2:-2]
                for dx,dy in ((2,0),(-2,0),(0,2),(0,-2)):
                    inside &= np.roll(mask,(dy,dx),axis=(0,1))[2:-2,2:-2]
                assert inner.sum()>100
                norm=weight[inner].sum()
                samples=[float(((to_rgb(raw)-before)[inner]*difference[inner]).sum()/norm) for raw in intermediates]
                intermediate=sorted(set(round(v,2) for v in samples if .02<v<.985))
                idle=sample(proc,log)
                button(p,3,1);button(p,3,0)
                wait(proc,log,"dock menu open=true")
                time.sleep(.42)
                menu=sample(proc,log)
                # A real minute-clock/status repaint, especially on llvmpipe,
                # is not an idle interval. Prefer an actual no-frame sample.
                if menu["frames"]: menu=sample(proc,log)
                p.key("Escape");wait(proc,log,"dock menu open=false");p.move(310,420);time.sleep(.50)
                after=sample(proc,log)
                assert probe.read(roi)[1]==resting,"stale hover label after leaving"
                result={"binarySha256":hashlib.file_digest(exe.open("rb"),"sha256").hexdigest(),
                        "theme":a.theme,"changedTooltipBytes":changed,"presentedIntermediateOpacity":intermediate,
                        "settledHover":idle,"settledMenu":menu,"afterEscapeAndLeave":after}
                print(json.dumps(result),flush=True)
                if a.out:
                    a.out.parent.mkdir(parents=True,exist_ok=True); a.out.write_text(json.dumps(result,indent=2)+"\n")
                if not a.record:
                    assert intermediate, "no partially blended tooltip in actual presentation"
                    for value in (idle,menu,after):
                        assert value["mainCpuMs"] < 60 and value["sleepSamples"]>=34 and value["frames"]<=2, value
            finally:
                if p:p.close()
                proc.terminate()
                try:proc.wait(timeout=4)
                except subprocess.TimeoutExpired:proc.kill();proc.wait()
if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary",type=Path,default=ROOT/"target/debug/veyra-compositor")
    parser.add_argument("--theme",choices=("light","dark"),default="light");parser.add_argument("--out",type=Path)
    parser.add_argument("--record",action="store_true",help="measure a known-bad baseline without requiring idle")
    run(parser.parse_args())
