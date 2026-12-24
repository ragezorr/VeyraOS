"""Five real mapped clients, Notes front. Measure Veyra; never use a host window.
Called only by the authenticated display gate in desktop_workload_perf.
"""
from collections import Counter, defaultdict
import hashlib
import json
import math
import os
from pathlib import Path
import re
import time
from desktop_workload_perf import TRACE, stats, gpu_usage, sample_cpu, memory
from window_state_smoke import THUMB


def executable_hash(pid, expected):
    with Path(f"/proc/{pid}/exe").open("rb") as f:
        assert os.fstat(f.fileno()).st_ino == expected.stat().st_ino
        return hashlib.file_digest(f, "sha256").hexdigest()


def scheduler_ns(pid):
    # Include the compositor's driver workers. All samples are this exact PID.
    records = {}
    for path in Path(f"/proc/{pid}/task").glob("*/schedstat"):
        try:
            records[path.parent.name] = int(path.read_text().split()[0])
        except FileNotFoundError:
            continue
    return records


def run_phases(a,stage,comp,pointer,probe,pids,mappings,trace,wait,move,outer,boot_ms):
    s=a.scale
    narrow=a.window_policy_retest
    def pressure():
        p={}
        for metric in ("cpu","memory","io"):
            source=Path("/proc/pressure")/metric
            if source.is_file():
                p[metric]={r.split()[0]:int(r.rsplit("total=",1)[1]) for r in source.read_text().splitlines()}
        return {"monotonic_ns":time.monotonic_ns(),"total_stall_us":p}
    env_start=pressure() if narrow else None
    hashes = {name:executable_hash(pid,a.bin_dir/("veyra-"+name.lower()))
              for name,pid in pids.items() if not name.startswith("peer")}
    renderer=re.search(r"^desktop perf gl_renderer=(.+)$",trace(),re.M)[1]
    assert (("llvmpipe" in renderer.lower()) != bool(outer)), renderer
    drm_identity=[{"driver":g["driver"],"node":g["node"]} for g in gpu_usage(comp.pid)] if outer else []
    if outer:
        assert drm_identity and all(g["driver"]=="i915" for g in drm_identity)
    if a.colloid:
        assert {i for i in re.findall(r"native app icon app=(\w+) source=colloid",trace())}in ({"notes","files","settings"},{"notes","files","settings","monitor"})
    def btn(d):
        pointer.test.XTestFakeButtonEvent(pointer.d,1,d,0);pointer.lib.XFlush(pointer.d)
    def key(k,d):
        code=pointer.lib.XKeysymToKeycode(pointer.d,pointer.lib.XStringToKeysym(k.encode()))
        assert code;pointer.test.XTestFakeKeyEvent(pointer.d,code,d,0);pointer.lib.XFlush(pointer.d)
    def click(x,y):
        move(x,y);time.sleep(.04);btn(1);time.sleep(.04);btn(0)
    def park():
        move(780,135)
        time.sleep(.55)
    # Put Files under Notes, after mapping all other four clients. Real Dock reuse.
    for name,x in (("Files",361),("Notes",400)):
        park();off=len(trace());click(x if a.unmanaged else x-39,471)
        wait(lambda:("dock focus local.veyra."+name) in trace()[off:],"could not focus "+name)
    park()
    def pix(roi):return probe.read(tuple(q*s for q in roi))[1]
    real_output=None; probe_widths=[];read_times=[]
    def until_pixels(roi,action):
        if real_output:
            region=tuple(v*s for v in roi)
            for _ in range(3):
                real_output.capture("B",region)
                if not real_output.capture("P",region):break
            else:raise RuntimeError("unstable pre-input real output; not a latency sample")
            start=time.monotonic_ns();last=0.0;action()
            while time.monotonic_ns()-start<2e9:
                pre=(time.monotonic_ns()-start)/1e6
                changed=real_output.capture("P",region);post=(time.monotonic_ns()-start)/1e6
                read_times.append(round(post-pre,3))
                if changed:
                    probe_widths.append(round(post-last,3))
                    return round(post,3)
                # An unchanged image was acquired at some instant after this
                # request and before completion; its request time is a safe
                # lower bound. No assertion about when photons would arrive.
                last=pre
            return None

        old=pix(roi);start=time.monotonic_ns();action()
        while pix(roi)==old:
            if time.monotonic_ns()-start>2e9:
                return None  # never substitute configure/command time for visible latency
            time.sleep(.0017)
        return round((time.monotonic_ns()-start)/1e6,3)
    def red():
        data=pix((88,95,6,6))
        return sum(r>150 and r>g+33 and r>b+33 for b,g,r in zip(data[::4],data[1::4],data[2::4]))>5*s*s
    wait(red,"native Notes active controls not at expected (72,72)")
    # Fixed path and event count, with absolute deadlines (not frame-driven).
    # End at exact start; identical geometry at every iteration.
    events=max(40,round(a.duration*100))
    def path(root,amp):
        start=time.monotonic()
        for n in range(1,events+1):
            t=n/events
            v=(1-math.cos(2*math.pi*2*t))*.5
            move(root[0]+amp[0]*v,root[1]+amp[1]*v)
            delta=start+t*a.duration-time.monotonic()
            if delta>0:time.sleep(delta)
        move(*root)
    def drm():
        return {k:sum(d["engine_ns"].get(k,0) for d in gpu_usage(comp.pid)) for k in ("render",)} if outer else {}
    outcomes=defaultdict(list); latencies=defaultdict(list)
    def timed(name,exercise):
        off=len(trace());tg=drm();sc=scheduler_ns(comp.pid)
        active=sample_cpu(pids,exercise)
        end=scheduler_ns(comp.pid);gf=drm()
        st=(sum(end[t]-n for t,n in sc.items() if t in end)+sum(n for t,n in end.items() if t not in sc))/1e6
        assert st>=0
        logs=trace()[off:]
        samples=[list(map(int,item)) for item in TRACE.findall(logs)]
        damages=[dict(re.findall(r"(\w+)=([^\s]+)",line)) for line in re.findall(r"^desktop damage (.+)$",logs,re.M)]
        assert len(samples)>=2 and abs(len(damages)-len(samples))<=1,(name,logs[-2200:])
        g=(gf["render"]-tg["render"])/1e6 if outer else None
        metrics={"time":active,"frames":len(samples),"samples":samples,"damage":damages,"sched_cpu_ms":round(st,3),"gpu_render_ms":None if g is None else round(g,3)}
        outcomes[name].append(metrics)
    def wait_finish(mark,target):
        wait(lambda:target in trace()[mark:],"missing "+target)
    def exercise_grab(kind,origin,amp):
        move(*origin);time.sleep(.07)
        if kind.startswith("move"):key("Alt_L",1);time.sleep(.04)
        btn(1);time.sleep(.07);start=len(trace())
        try:
            timed(kind,lambda:path(origin,amp))
        finally:
            btn(0)
            if kind.startswith("move"):key("Alt_L",0)
        wait_finish(start,"interactive move finished 72,72" if kind.startswith("move") else "window resize committed app=local.veyra.Notes at=72,72 size=475x340 active=false")
        park()
    def prep_click(x,y):move(x,y);time.sleep(.22)
    def motion(action,target):
        marker=len(trace())
        btn(1);time.sleep(.012);btn(0)
        wait_finish(marker,"window motion settled kind="+action)
        # Last rendered position has a trace and validated real state transition.
        wait_finish(marker,"window state "+target+" app=local.veyra.Notes")
        time.sleep(.012)
    def thumbnail():
        records=[m for m in THUMB.finditer(trace()) if m[1]=="local.veyra.Notes"]
        assert records
        x,y,w,h=map(int,records[-1].groups()[1:]);return (x+w//2,y+h//2)
    def minimize_restore(timed_way=True):
        for k,point,st in (("minimize",lambda:(114,98),"minimized"),("restore",thumbnail,"restored")):
            prep_click(*point())
            if timed_way:timed(k,lambda:motion(k,st))
            else:motion(k,st)
            park()
        wait(red,"restored window not active")
    # Single UI-state warmup unrelated to measured timing. Each profile has
    # individually verified independent input/move/restore.
    minimize_restore(False)
    before={n:memory(pid) for n,pid in pids.items()}
    idleoff=len(trace());idle=sample_cpu(pids,lambda:time.sleep(a.idle));idle["frames"]=len(TRACE.findall(trace()[idleoff:]))
    for i in range(a.rounds):
        if not narrow:
            exercise_grab("move",(240,150),(68,10))
            exercise_grab("move_dock_overlap",(240,150),(48,72))
        exercise_grab("resize",(545,212),(64,0))
        minimize_restore()
        if not narrow:
            move(400,471);time.sleep(.35)
            timed("dock_hover",lambda:path((365,471),(72,0)))
            park()
    # Measure latency in independent phases to keep GPU/readback serialization
    # and readback CPU out of throughput timings. Probe *content*, not cursor.
    if narrow and outer and not outer.get("output_witness"):
        raise RuntimeError("focused latency test requires --presented-probes")
    if outer and outer.get("output_witness"):
        from private_presented_probe import PresentedProbe
        real_output=PresentedProbe(800*s,500*s)
    observed_motion = {}
    if a.presented_motion_samples:
        if not real_output: raise RuntimeError("observed cadence requires private Weston capture")
        import threading
        # Separate the readback load from the throughput phases. Compare
        # consecutive output captures, not each capture to a fixed pre-move
        # image. The chosen region contains the native Notes edge, not Dock.
        for kind, origin, amp, roi in (
            ("move", (240,150), (68,10), (70,73,85,130)),
            ("resize", (545,212), (64,0), (536,80,85,310)),
        ):
            move(*origin);time.sleep(.07)
            if kind=="move":key("Alt_L",1);time.sleep(.04)
            btn(1);time.sleep(.07)
            rect=tuple(v*s for v in roi)
            real_output.capture("B",rect)
            samples=[];err=[]
            def drive():
                try:path(origin,amp)
                except BaseException as e:err.append(e)
            at=len(trace());t0=time.monotonic()
            worker=threading.Thread(target=drive)
            worker.start()
            try:
                while worker.is_alive():
                    changed=real_output.capture("C",rect)
                    samples.append((round((time.monotonic()-t0)*1000,3),changed))
            finally:
                worker.join()
                btn(0)
                if kind=="move":key("Alt_L",0)
            if err:raise err[0]
            wait_finish(at,"interactive move finished 72,72" if kind=="move" else "size=475x340 active=false")
            park()
            changed_at=[t for t,changed in samples if changed]
            assert len(changed_at)>=10,(kind,samples)
            observed_motion[kind]={
                "samples":len(samples),"changed":len(changed_at),
                "repeat":len(samples)-len(changed_at),
                "observed_change_intervals_ms":stats([b-a for a,b in zip(changed_at,changed_at[1:])]),
                "capture_intervals_ms":stats([b[0]-a[0] for a,b in zip(samples,samples[1:])]),
                "samples_raw":samples,
            }
    for i in range(a.switches):
        for kind,origin,delta,rect in (
            ("move",(240,150),(28,6),(88,95,6,6)),
            ("resize",(545,212),(42,0),((536,68,34,350) if real_output or s==2 else (553,180,6,8)))):
            if narrow and kind=="move":continue
            move(*origin);time.sleep(.045)
            if kind=="move":key("Alt_L",1);time.sleep(.03)
            btn(1);time.sleep(.05);at=len(trace())
            try:
                latencies[kind].append(until_pixels(rect,lambda:move(origin[0]+delta[0],origin[1]+delta[1])))
                move(*origin);time.sleep(.10)
            finally:
                btn(0)
                if kind=="move":key("Alt_L",0)
            wait_finish(at,"interactive move finished 72,72" if kind=="move" else "size=475x340 active=false")
            park()
        for k,point,st in (("minimize",lambda:(114,98),"minimized"),("restore",thumbnail,"restored")):
            prep_click(*point());at=len(trace())
            # Immediately sample while animation runs. Probe wider spatial
            # region for first arriving texture on restore, not last frame.
            # In the focused retest the restore probe is on the incoming window
            # path, well above and to the left of the thumbnail and its tooltip.
            # It does not time the disappearing Dock tile itself.
            rect=(87,95,8,8) if k=="minimize" else ((350,350,72,32) if real_output or narrow else (405,415,56,30))
            latencies[k].append(until_pixels(rect,lambda:(btn(1),btn(0))))
            wait_finish(at,"window motion settled kind="+k);wait_finish(at,"window state "+st+" app=local.veyra.Notes")
            park()
    if real_output:real_output.close()
    results={}
    for name,rr in outcomes.items():
        fields=("interval","prepare","draw","submit")
        rr_samples=[r for row in rr for r in row["samples"][1:]]
        total=sum(x["frames"] for x in rr);sec=sum(x["time"]["seconds"] for x in rr)
        ds=[x for r in rr for x in r["damage"]]; denom=sum(int(x["output_px"]) for x in ds)
        if a.damage_mode=="off" and any(d["path"]!="full" or d["draw_px"]!=d["output_px"] or d["submit_px"]!=d["output_px"] for d in ds):
            raise RuntimeError("off mode submitted a non-full frame")
        results[name]={"n":total,"timings_ms":{k:stats([r[i]/1000 for r in rr_samples]) for i,k in enumerate(fields)},
             "sched_cpu_ms_per_frame":round(sum(r["sched_cpu_ms"] for r in rr)/total,4),
             "compositor_cpu_one_core_percent":round(sum(r["time"]["one_core_percent"]["compositor"]*r["time"]["seconds"] for r in rr)/sec,2),
             "all_6_cpu_one_core_percent":round(sum(r["time"]["sum_one_core_percent"]*r["time"]["seconds"] for r in rr)/sec,2),
             "gpu_ms_per_frame":round(sum(r["gpu_render_ms"] for r in rr)/total,4) if outer else None,
             "draw_fraction":round(sum(int(d["draw_px"]) for d in ds)/denom,5),
             "path":dict(Counter(d["path"] for d in ds)),"fallback":dict(Counter(d["fallback"] for d in ds)),
             "per_round":[{"frames":r["frames"],"seconds":r["time"]["seconds"],"cpu_per_process":r["time"]["one_core_percent"],"sched_cpu_ms":r["sched_cpu_ms"],"gpu_render_ms":r["gpu_render_ms"]} for r in rr]}
        if narrow:
            results[name]["interval_us_raw"]=[r[0] for r in rr_samples]
            results[name]["prepare_us_raw"]=[r[1] for r in rr_samples]
        # Keep candidate vs actual sizes separate: the denominator for adaptive
        # policy decisions excludes scenes that the renderer cannot certify.
        opt={key:dict(Counter(d[key] for d in ds if key in d)) for key in
             ("mode","policy","candidate_scope","candidate_kind")}
        vals=[int(d["candidate_px"])/int(d["output_px"]) for d in ds if d.get("candidate_scope") in ("certified","lower") and d.get("candidate_px","").isdigit()]
        results[name]["decision_trace"]={k:v for k,v in opt.items() if v}
        if vals:results[name]["candidate_fraction"] = stats(vals)
        if a.damage_mode=="auto":
            if not ds or any(d.get("mode")!="auto" for d in ds):
                raise RuntimeError("requested adaptive path did not report itself")
            for d in ds:
                if d["path"]=="partial":
                    assert d["policy"]=="accept" and d["candidate_scope"]=="certified",d
                if d["policy"] in ("area","complex","age"):
                    assert d["path"]=="full" and d["draw_px"]==d["output_px"] and d["submit_px"]==d["output_px"] and d["fallback"].startswith("auto-"),d
        if ds and all(d.get("plan_us","").isdigit() for d in ds):
            results[name]["plan_us"] = stats([int(d["plan_us"]) for d in ds])
            results[name]["candidate_scope_fractions"] = {
                scope:stats([int(d["candidate_px"])/int(d["output_px"]) for d in ds if d.get("candidate_scope")==scope])
                for scope in ("certified","lower") if any(d.get("candidate_scope")==scope for d in ds)}
            results[name]["candidate_path_decisions"] = dict(Counter(
                f"{d['candidate_kind']}/{d['candidate_scope']}/{d['policy']}/{d['path']}" for d in ds))
    assert len(mappings)==5 and all(Path(f"/proc/{p}").exists() for p in pids.values())
    def latency_record(values):
        ok=[v for v in values if v is not None]
        result=stats(ok) if ok else {"n":0,"median":None,"p95_nearest_rank":None,"max":None}
        return {"values":values,"verified_all":len(ok)==len(values),**result}
    data={"binary_hashes":hashes,"renderer":renderer,"drm_identity":drm_identity,"backend":"Intel i915 headless" if outer else "Xvfb software",
          "physical":[800*s,500*s],"logical":[800,500],"scale":s,"theme":a.theme,"mapped":mappings,
          "private_profile_boot_to_first_frame_ready_ms":boot_ms,"idle":idle,"mode":a.damage_mode,"phase_results":results,"heap_before":before,"heap_after":{n:memory(p) for n,p in pids.items()},
          "first_observed_pixel_ms":{k:latency_record(v) for k,v in latencies.items()},
          "profile":{"scenario":"resize-restore" if narrow else "full","events_per_sweep":events,"sweep_seconds":a.duration,"rounds":a.rounds,"input_probes":a.switches}}
    if observed_motion:
        data["observed_motion"]=observed_motion
    if real_output:
        data["latency_observer"]="private-weston-framebuffer-upper-bound"
        data["capture_read_ms"]=stats(read_times) if read_times else {}
        data["latency_bracket_width_ms"]=stats(probe_widths) if probe_widths else {}
    if narrow:
        data["latency_observer"]="private-weston-framebuffer-upper-bound" if real_output else "X root readback"
        data["capture_read_ms"]=stats(read_times) if read_times else {}
        data["latency_bracket_width_ms"]=stats(probe_widths) if probe_widths else {}
        end=pressure();elapsed=(end["monotonic_ns"]-env_start["monotonic_ns"])/1000
        data["host_pressure_pct"]={k:{q:round((raw-env_start["total_stall_us"][k][q])*100/elapsed,3) for q,raw in v.items()} for k,v in end["total_stall_us"].items() if k in env_start["total_stall_us"]}
    (a.out/"windows.json").write_text(json.dumps(data,indent=2)+"\n");print(json.dumps(data),flush=True)
