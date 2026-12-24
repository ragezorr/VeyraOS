#!/usr/bin/env python3
"""Replay a five-window desktop in private Xvfb or verified headless Weston/Xwayland.
No host display, user files or host bus. GPU measurements require the hardware runner.

Run in sequence, once per scale (no competing benchmarks). Screen must be
at least 800*S by 500*S. Writes metrics only to the specified output directory.
"""
import argparse
import collections
import json
import math
import os
from pathlib import Path
import re
import statistics
import subprocess
import tempfile
import time

from dock_catalog_live_smoke import executable_name, fixtures
from dock_perf import TRACE, percentile
from headless_gpu_workload import validate as validate_headless_gpu
from dock_stateful_live_smoke import safe_authentication, file_bytes
from native_control_capture import stop, verify_root_geometry, wait_log
from nested_smoke import Pointer
from notification_layout_live_smoke import compact_window
from notification_motion_smoke import FrameProbe

ROOT = Path(__file__).resolve().parents[1]
WIDTH, HEIGHT = 800, 500
HZ = os.sysconf("SC_CLK_TCK")


def clock_ticks(pid):
    # The bracketed comm may contain spaces. utime/stime are fields 14, 15.
    rest = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return int(rest[11]) + int(rest[12])


def memory(pid):
    text = Path(f"/proc/{pid}/smaps_rollup").read_text()
    return {key + "_KiB": int(re.search(rf"^{key}:\s+(\d+) kB$", text, re.M)[1])
            for key in ("Rss", "Pss", "Private_Dirty")}


def sample_cpu(pids, visit):
    before = {n: clock_ticks(p) for n,p in pids.items()}
    start = time.monotonic()
    visit()
    duration = time.monotonic() - start
    vals = {n: round(100*(clock_ticks(p)-before[n])/HZ/duration,2) for n,p in pids.items()}
    return {"seconds":round(duration,3),"one_core_percent":vals,
            "sum_one_core_percent":round(sum(vals.values()),2)}


def stats(values):
    return {"n":len(values),"median":round(statistics.median(values),3),
            "p95_nearest_rank":round(percentile(values,.95),3),"max":round(max(values),3)}


def setup(stage, scale, theme, pack):
    env, _ = fixtures(stage, theme)
    env.pop("WAYLAND_SOCKET",None)
    env.pop("WAYLAND_DISPLAY",None)
    env.pop("VEYRA_REDUCE_MOTION",None)
    env.update(WINIT_X11_SCALE_FACTOR=str(scale), GALLIUM_DRIVER="llvmpipe",
               VEYRA_DOCK_TRACE="1",VEYRA_OVERVIEW_TRACE="1",VEYRA_PERF_TRACE="1",
               VEYRA_SETTINGS_DATA_FIXTURE="full",VEYRA_SETTINGS_PAGE="notifications",
               VEYRA_APP_ICON_TRACE="1",VEYRA_SYSTEM_CONTROLS="readonly",
               XDG_STATE_HOME=str(stage/"state"),XDG_CONFIG_DIRS=str(stage/"config"),
               XDG_DATA_DIRS="/usr/share",GIO_USE_VFS="local",
               PULSE_SERVER=f"unix:{stage}/no-pulse",PIPEWIRE_REMOTE="no-private-pipewire")
    if pack:
        env["VEYRA_COLLOID_ICON_THEME"] = str(pack)
    return env


def gpu_usage(pid):
    # Read only Veyra's own render-node FDs, never enumerate unrelated clients.
    records={}
    for fd in Path(f"/proc/{pid}/fd").iterdir():
        try:
            node=os.readlink(fd)
            if not node.startswith("/dev/dri/renderD"): continue
            text=Path(f"/proc/{pid}/fdinfo/{fd.name}").read_text()
        except (FileNotFoundError, PermissionError):continue
        driver=re.search(r"^drm-driver:\s+(\S+)",text,re.M)
        client=re.search(r"^drm-client-id:\s+(\d+)",text,re.M)
        if not driver or not client:continue
        records[client[1]]={"node":node,"driver":driver[1],"engine_ns":{k:int(v) for k,v in re.findall(r"^drm-engine-(\S+?):\s*(\d+) ns",text,re.M)}}
    return list(records.values())


def run(a):
    outer=validate_headless_gpu() if os.environ.get("VEYRA_HEADLESS_GPU_RUNTIME") else None
    if not outer:safe_authentication()
    if not a.bin_dir.is_dir() or not (a.bin_dir/"veyra-compositor").is_file():
        raise ValueError("missing compositor and companion binaries")
    a.out.mkdir(mode=0o700,parents=True,exist_ok=True)
    log=a.out/"render.log"
    with tempfile.TemporaryDirectory(prefix="veyra-dock-catalog.",dir="/tmp") as temp, log.open("w") as stream:
        stage=Path(temp)
        env=setup(stage,a.scale,a.theme,a.colloid)
        if a.system_items:
            # Test the shipping Dock rather than the historical coordinate/lifecycle fixture.
            env.pop("VEYRA_DOCK_SYSTEM_ITEMS", None)
            env.pop("VEYRA_NATIVE_LIFECYCLE", None)
            (stage/"fixture"/"Downloads").mkdir()
            (stage/"data"/"Trash"/"files").mkdir(parents=True, mode=0o700)
        if outer:
            for k in ("LIBGL_ALWAYS_SOFTWARE","GALLIUM_DRIVER"):env.pop(k,None)
        if a.damage_mode in ("on","off","auto"):env["VEYRA_PARTIAL_REDRAW"]=a.damage_mode
        if a.window_workload:
            env["VEYRA_WINDOW_MOTION_TRACE"]="1"
            # The QA-only geometry dump is not present in the previous build;
            # retain native settle events but exclude this asymmetric log cost.
            env["VEYRA_WINDOW_POSE_TRACE"]="0"
        if not a.unmanaged:
            priv=stage/"config/veyra";priv.mkdir(mode=0o700,exist_ok=True)
            pins=priv/"dock-pins";pins.write_bytes(file_bytes(("Cobalt","Amber")));pins.chmod(0o600)
        def trace(): return log.read_text(errors="replace")
        def wait(condition,why,timeout=20):
            end=time.monotonic()+timeout
            while time.monotonic()<end:
                if value:=condition(): return value
                if comp.poll() is not None: break
                time.sleep(.025)
            raise RuntimeError(why+"\n"+trace()[-1800:])
        children=[]
        pointer=None
        boot_start=time.monotonic()
        comp=subprocess.Popen([a.bin_dir/"veyra-compositor","--desktop"],cwd=ROOT,
                              env=env,stdin=subprocess.DEVNULL,stdout=stream,stderr=stream)
        try:
            text=wait_log(comp,log,"desktop frame ready",75)
            boot_ms=round((time.monotonic()-boot_start)*1000,1)
            assert f"desktop frame ready {1000*a.scale}x{670*a.scale}" in text
            sock=Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$",text,re.M)[1])
            assert sock.is_relative_to(stage/"runtime") and sock.is_socket()
            pointer=Pointer(); pointer.focus_outer()
            s=a.scale; compact_window(pointer,WIDTH*s,HEIGHT*s); time.sleep(1)
            verify_root_geometry(pointer,(WIDTH*s,HEIGHT*s))
            probe=FrameProbe(pointer)
            def move(x,y):
                pointer.test.XTestFakeMotionEvent(pointer.d,-1,round(x*s),round(y*s),0)
                pointer.lib.XFlush(pointer.d)
            pids={"compositor":comp.pid}
            mappings=[]
            cli_env={**env,"WAYLAND_DISPLAY":str(sock)}
            cli_env.pop("DISPLAY",None)
            if not a.unmanaged:
                wait(lambda:"dock pins restored=2 saved=2" in trace(),"two test pins not restored")
            # Use actual presented right item centers for the shipping Dock, or
            # retain the historical V41 three-icon coordinates in comparison mode.
            def system_centers():
                return {k:(int(x),int(y)) for k,x,y in re.findall(r"dock system item (Downloads|Trash) center=(-?\d+),(-?\d+)",trace())}
            launch_y=471
            launch_items=(("Files",361),("Notes",400),("Settings",439))
            if a.system_items:
                wait(lambda:len(system_centers())==2,"shipping system items missing")
                move(250,325);time.sleep(.65)
                d,t=system_centers()["Downloads"],system_centers()["Trash"]
                pitch=t[0]-d[0];assert pitch>0
                x0=d[0]-3*pitch-min(WIDTH//16,8)
                launch_items=tuple((key,x0+i*pitch) for i,key in enumerate(("Files","Notes","Settings")))
                launch_y=d[1]
            for key,x in launch_items:
                move(250,325);time.sleep(.65)
                offset=len(trace())
                pointer.click((x if a.unmanaged else x-39)*s,launch_y*s)
                pat=re.compile(rf"dock launch local\.veyra\.{key} pid=(\d+)")
                pids[key]=int(wait(lambda:pat.search(trace()[offset:]),key+" was not launched")[1])
                mapped=wait(lambda:re.search(r"client surface mapped (\d+x\d+)",trace()[offset:]),key+" not mapped")
                mappings.append((key,mapped[1]))
            for i in range(2):
                offset=len(trace()); exe=stage/executable_name(i)
                if a.unmanaged:
                    peer=subprocess.Popen([exe],cwd=stage,env=cli_env,stdin=subprocess.DEVNULL,stdout=stream,stderr=stream)
                    children.append(peer); pid=peer.pid
                else:
                    id=("Cobalt","Amber")[i]
                    move(250,325);time.sleep(.65)
                    pointer.click((439+39*i)*s,471*s)
                    wait(lambda:f"dock external launch id=org.veyra.qa.{id}" in trace()[offset:],"missing verified peer launch")
                    wait(lambda:f"dock external mapped id=org.veyra.qa.{id}" in trace()[offset:],"missing verified peer in Dock")
                    event_log=stage/(exe.name+".events")
                    pid=int(re.search(r"^start pid=(\d+)",event_log.read_text(),re.M)[1])
                mapped=wait(lambda:re.search(r"client surface mapped (\d+x\d+)",trace()[offset:]),"test peer not mapped")
                assert (stage/(exe.name+".events")).is_file() and os.path.samefile(f"/proc/{pid}/exe",exe)
                name="peer"+str(i+1);pids[name]=pid;mappings.append((name,mapped[1]))
            assert len(mappings)==5 and len(set(pids.values()))==6
            if a.window_workload:
                from window_workload_phases import run_phases
                return run_phases(a,stage,comp,pointer,probe,pids,mappings,trace,wait,move,outer,boot_ms)
            move(248,329);time.sleep(1.25)
            rows=[]
            sweep_center,sweep_radius,sweep_y=400,40,471
            if a.system_items:
                d,t=system_centers()["Downloads"],system_centers()["Trash"]
                # Sweep from Files to Trash with the same real coordinates in both builds.
                sweep_center=(launch_items[0][1]+t[0])/2
                sweep_radius=(t[0]-launch_items[0][1])/2
                sweep_y=d[1]
            def sweep(seconds):
                start=time.monotonic()
                while (t:=time.monotonic()-start)<seconds:
                    move(sweep_center+sweep_radius*math.sin(2*math.pi*t/.72),sweep_y)
                    time.sleep(.008)
            sweep(1.2);move(248,329);time.sleep(.95)
            off=len(trace());idle=sample_cpu(pids,lambda:time.sleep(a.idle))
            idle["frames"]=len(TRACE.findall(trace()[off:]))
            gpu0=gpu_usage(comp.pid)
            if outer and not gpu0: raise RuntimeError("Veyra itself did not own a hardware render-node fd; refusing to report GPU")
            mem0={name:memory(pid) for name,pid in pids.items()}
            rounds=[]
            damage_rows=[]
            for _ in range(a.rounds):
                off=len(trace());before_gpu=gpu_usage(comp.pid) if outer else []
                active=sample_cpu(pids,lambda:sweep(a.duration))
                after_gpu=gpu_usage(comp.pid) if outer else []
                if outer:
                    channels={k for g in before_gpu+after_gpu for k in g["engine_ns"]}
                    # Isolated compositor normally has one stable i915 DRM client.
                    assert {(x["driver"],x["node"]) for x in before_gpu}=={(x["driver"],x["node"]) for x in after_gpu} and len(before_gpu)==len(after_gpu)
                    active["compositor_drm_engine_ms"]={k:round((sum(g["engine_ns"].get(k,0) for g in after_gpu)-sum(g["engine_ns"].get(k,0) for g in before_gpu))/1e6,3) for k in channels}
                    assert all(val>=0 for val in active["compositor_drm_engine_ms"].values())
                active_log=trace()[off:]
                sample=[list(map(int,r)) for r in TRACE.findall(active_log)]
                for fields in re.findall(r"^desktop damage (.+)$",active_log,re.M):
                    damage_rows.append(dict(re.findall(r"(\w+)=([^\s]+)",fields)))
                # First interval straddles the idle/repositioning gap. Do not
                # censor any in-window slow outliers or rely on the animated flag.
                assert len(sample)>=8, "not enough submitted frames from motion in Dock"
                rows+=sample[1:]
                active["frames"]=len(sample)
                rounds.append(active)
                move(248,329);time.sleep(.85)
            gpu1=gpu_usage(comp.pid)
            mem1={name:memory(pid) for name,pid in pids.items()}
            # XTest Tab down to first observable center-patch change; includes compositor
            # work, driver/X11/readback & sampling delay. Not physical scanout latency.
            def wire_key(key,down):
                code=pointer.lib.XKeysymToKeycode(pointer.d,pointer.lib.XStringToKeysym(key.encode()))
                pointer.test.XTestFakeKeyEvent(pointer.d,code,down,0)
                pointer.lib.XFlush(pointer.d)
            lat=[]
            roi=(390*s,242*s,20*s,14*s)
            for _ in range(a.switches):
                wire_key("Alt_L",1);time.sleep(.09)
                baseline=probe.read(roi)[1];off=len(trace());start=time.monotonic()
                wire_key("Tab",1);wire_key("Tab",0)
                while probe.read(roi)[1]==baseline:
                    if time.monotonic()-start>6: raise RuntimeError("switcher pixels unchanged")
                    time.sleep(.002)
                lat.append(round((time.monotonic()-start)*1000,3))
                wait(lambda:"switcher open apps=5" in trace()[off:],"five-app switcher not opened")
                wire_key("Escape",1);wire_key("Escape",0);wire_key("Alt_L",0)
                wait(lambda:"switcher close" in trace()[off:],"switcher did not close")
                time.sleep(.24)
            assert all(Path(f"/proc/{pid}").is_dir() for pid in pids.values())
            cache=collections.Counter()
            for file in (stage/"cache").rglob("*"):
                if file.is_file():
                    cache[file.relative_to(stage/"cache").parts[0]]+=file.stat().st_size
            cold_frame=next(TRACE.finditer(text))
            measured={"scope":"Private Xvfb / driver forced to llvmpipe; debug build; no physical display or vsync assertion.",
              "binary":str(a.bin_dir/"veyra-compositor"),"binary_mtime_ns":(a.bin_dir/"veyra-compositor").stat().st_mtime_ns,
              "logical":[WIDTH,HEIGHT],"physical":[WIDTH*s,HEIGHT*s],"scale":s,"theme":a.theme,"mapped":mappings,"peers":"unmanaged" if a.unmanaged else "two-verified-pinned-dock-launches",
              "cold_private_profile_to_first_frame_ready_ms":boot_ms,
              "first_frame_initial_physical":[1000*s,670*s],
              "cold_initial_render_trace_us":dict(zip(("interval","update","draw","submit","animated"),map(int,cold_frame.groups()))),
              "tick_Hz":HZ,"idle":idle,"active_rounds":rounds,"submitted_active_timings_ms":{
                  k:stats([r[i]/1000 for r in rows]) for i,k in enumerate(("frame_interval","prepare","draw","submit"))},
              "active_intervals_above_25ms":sum(r[0]>25_000 for r in rows),"animated_flag_count":sum(r[4] for r in rows),
              "memory_before_sweeps":mem0,"memory_after_sweeps":mem1,"switcher_first_changed_pixel_ms":lat,
              "switcher_ms":stats(lat),"xdg_cache_regular_files":sum(p.is_file() for p in (stage/"cache").rglob("*")),
              "xdg_cache_bytes":sum(cache.values()),"xdg_cache_breakdown_bytes":dict(cache),
              "verified_colloid_natives":sorted(set(re.findall(r"native app icon app=(\w+) source=colloid",trace()))),
              "samples_note":"First interval in each sweep straddles parked idle and is excluded. All other submitted frames, including misses, are counted. Summed CPU excludes Xvfb and harness; 100% = one CPU core. RSS double-counts sharing, PSS apportions shared pages."}
            measured["damage_mode"]=a.damage_mode
            gl_lines=re.findall(r"^desktop perf gl_renderer=(.+)$",trace(),re.M)
            measured["compositor_gl_renderer"]=gl_lines[-1] if gl_lines else None
            measured["host_renderer"]="Mesa llvmpipe (forced)" if not outer else outer["renderer"]
            measured["gpu_client_start"],measured["gpu_client_end"]=gpu0,gpu1
            if outer: measured["scope"]="Private Xwayland/Weston headless on render-node, no physical monitor or KMS; debug binaries."
            output=sum(int(r["output_px"]) for r in damage_rows if "output_px" in r)
            if a.damage_mode in ("on","off","auto"):
                if not gl_lines or not damage_rows:
                    raise RuntimeError("missing owned GL renderer/damage instrumentation on tested candidate")
                sw=any(v in gl_lines[-1].lower() for v in ("llvmpipe","softpipe","software"))
                if bool(outer)==sw:
                    raise RuntimeError("compositor GL renderer does not match requested workload: "+gl_lines[-1])
                if a.damage_mode=="off" and any(r.get("path")!="full" or r.get("draw_px")!=r.get("output_px") or r.get("submit_px")!=r.get("output_px") for r in damage_rows):
                    raise RuntimeError("full comparison run drew or submitted partial damage")
                if abs(len(damage_rows)-sum(r["frames"] for r in rounds))>len(rounds):
                    raise RuntimeError("damage and submitted-frame sample counts diverged")
            for r in damage_rows:
                assert all(0<int(r[k])<=int(r["output_px"]) for k in ("draw_px","submit_px")),r
            measured["active_damage_trace"]={"n":len(damage_rows),"path":dict(collections.Counter(r.get("path","unknown") for r in damage_rows)),"fallback":dict(collections.Counter(r.get("fallback","unknown") for r in damage_rows)),"age":dict(collections.Counter(r.get("age","unknown") for r in damage_rows)),
                 "draw_fraction":round(sum(int(r.get("draw_px","0")) for r in damage_rows)/output,6) if output else None,
                 "submit_fraction":round(sum(int(r.get("submit_px","0")) for r in damage_rows)/output,6) if output else None}
            # Newer builds also prepare Monitor's native icon at startup,
            # even when the five-window fixture does not launch Monitor.
            if a.colloid and measured["verified_colloid_natives"] not in (
                ["files","notes","settings"], ["files","monitor","notes","settings"]
            ):
                raise RuntimeError("explicit Colloid pack not resolved")
            measured["shipping_system_items"]=a.system_items
            measured["sweep_geometry"]={"center":sweep_center,"radius":sweep_radius,"y":sweep_y}
            (a.out/"metrics.json").write_text(json.dumps(measured,indent=2)+"\n")
            print(json.dumps(measured,ensure_ascii=False),flush=True)
        finally:
            if pointer: pointer.close()
            for child in children: stop(child)
            stop(comp)


if __name__=="__main__":
    p=argparse.ArgumentParser()
    p.add_argument("--bin-dir",type=Path,required=True);p.add_argument("--out",type=Path,required=True)
    p.add_argument("--scale",type=int,choices=[1,2],required=True);p.add_argument("--colloid",type=Path)
    p.add_argument("--damage-mode",choices=("unset","on","off","auto"),default="unset")
    p.add_argument("--window-policy-retest",action="store_true",help="isolated live resize and real Scale restore (+minimize guard) workload; requires --window-workload")
    p.add_argument("--presented-motion-samples",action="store_true",help="extra observed cadence run using private Weston output capture, separate from throughput")
    p.add_argument("--window-workload",action="store_true",help="measure drag, live edge resize, real minimize/restore and Dock instead of Dock-only")
    p.add_argument("--unmanaged",action="store_true",help="use direct unregistered Wayland peers rather than launch via the two genuine private Dock entries")
    p.add_argument("--system-items",action="store_true",help="measure shipping right section as well as native app icons; requires unmanaged Dock sweep")
    p.add_argument("--theme",choices=["light","dark"],default="dark")
    p.add_argument("--idle",type=float,default=4);p.add_argument("--duration",type=float,default=2.4)
    p.add_argument("--rounds",type=int,default=3);p.add_argument("--switches",type=int,default=9)
    args=p.parse_args()
    if args.system_items and (not args.unmanaged or args.window_workload):
        p.error("system items requires unmanaged Dock-only workload")
    if args.presented_motion_samples and not args.window_workload:
        p.error("presented motion sampling requires --window-workload")
    if args.window_policy_retest and (not args.window_workload or args.scale!=2):
        p.error("window policy retest requires --window-workload and physical 2×")
    if args.idle<=0 or args.duration<=0 or args.rounds<1 or args.switches<1:
        p.error("durations and number of rounds must be positive")
    args.bin_dir=args.bin_dir.resolve();run(args)
