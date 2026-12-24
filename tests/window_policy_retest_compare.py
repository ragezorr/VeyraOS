#!/usr/bin/env python3
"""Pooled qualified 2× resize/restore results. Do not average per-run percentiles."""
from collections import Counter
import argparse
import json
from pathlib import Path
import math
import statistics

PHASES=("resize","restore","minimize")
MODES=("on","auto","off")

def dist(values):
    if not values:return {"n":0,"p50":None,"p95":None}
    xs=sorted(values);return {"n":len(xs),"p50":round(statistics.median(xs),3),
                              "p95":round(xs[max(0,math.ceil(.95*len(xs))-1)],3)}
def share_weighted(proc,per):
    n=sum(r["frames"] for r in per)
    return sum(r[proc] for r in per)/n
def compare(base,new):
    allruns=[base,*new]
    if not new or base["mode"]!="auto":raise ValueError("missing incumbent auto")
    ref=new[0]
    if {v['mode'] for v in new}!=set(MODES):raise ValueError("need all three modes")
    counts=Counter(v["mode"] for v in new)
    if len(set(counts.values()))!=1:raise ValueError("unbalanced mode repeat counts")
    for run in allruns:
        for k in ("logical","physical","scale","theme","renderer","drm_identity","mapped","backend","profile","latency_observer"):
            if run[k]!=ref[k]:raise ValueError("mismatch in "+k)
        if run["latency_observer"]!="private-weston-framebuffer-upper-bound":raise ValueError("not actual output")
        if run["physical"]!=[1600,1000] or len(run["mapped"])!=5 or run["profile"]["scenario"]!="resize-restore":
            raise ValueError("not targeted physical 2x test")
        if run is not base and run["binary_hashes"]!=ref["binary_hashes"]:
            raise ValueError("compared candidate builds must have identical SHA")
        if abs(run["idle"]["seconds"]-ref["idle"]["seconds"])>.15:raise ValueError("different idle duration")
        if set(run["phase_results"])!=set(PHASES):raise ValueError("incomplete phases")
        for k in PHASES:
            r=run["phase_results"][k];m=run['mode']
            if r["decision_trace"]["mode"].keys()!={m}:raise ValueError("unproven selected mode")
            if len(r["per_round"])!=run['profile']['rounds']:raise ValueError("unequal number of active rounds")
            if m=="off" and (r["path"].get("partial",0) or r["draw_fraction"]!=1):raise ValueError("full control not full rendering")
            if len(r["interval_us_raw"])!=len(r["prepare_us_raw"]) or len(r["interval_us_raw"])<3:raise ValueError("missing interval trace")
    if {k:v for k,v in ref["binary_hashes"].items() if k!="compositor"}!={k:v for k,v in base["binary_hashes"].items() if k!="compositor"}:
        raise ValueError("previous-vs-new comparison requires identical current clients")
    if ref["binary_hashes"]["compositor"]==base["binary_hashes"]["compositor"]:
        raise ValueError("previous and candidate compositor identical")
    groups={"baseline_auto":[base], **{m:[r for r in new if r["mode"]==m] for m in MODES}}
    report={}
    for k in PHASES:
        def metrics(rr):
            phases=[r["phase_results"][k] for r in rr];nr=len(rr)
            per=[v for r in phases for v in r["per_round"]]
            g=share_weighted("gpu_render_ms",per);c=share_weighted("sched_cpu_ms",per)
            frame=dist([v/1000 for r in phases for v in r["interval_us_raw"]]);prep=dist([v/1000 for r in phases for v in r["prepare_us_raw"]])
            vals=[v for sample in rr for v in sample["first_observed_pixel_ms"][k]["values"]]
            assert len(vals)==nr*ref['profile']['input_probes']
            lat=dist(vals) if None not in vals else {"p50":None,"p95":None,"n":sum(x is not None for x in vals)}
            paths=Counter();dec=Counter();kinds=Counter()
            for r in phases:
                paths.update(r["path"]);dec.update(r['decision_trace']['policy']);kinds.update(r['candidate_path_decisions'])
            return {"n":sum(v["frames"] for v in per),"partial":paths["partial"],"damage_rows":sum(paths.values()),
                    "draw_pc":round(sum(r["draw_fraction"]*sum(r["path"].values()) for r in phases)*100/sum(paths.values()),2),
                    "gpu_ms":round(g,4),"cpu_ms":round(c,4),"frame_ms":frame,"prep_ms":prep,"first_visible_ms":lat,
                    "probes_attempted":len(vals),"policy":dict(dec),"decision_counts":dict(kinds),
                    "individual_repeats":[{"frames":r["n"],"gpu":r["gpu_ms_per_frame"],"cpu":r["sched_cpu_ms_per_frame"],"first_visible":rr[i]["first_observed_pixel_ms"][k]["median"]} for i,r in enumerate(phases)]}
        report[k]={name:metrics(rr) for name,rr in groups.items()}
    return {"actual_capture_ms":{name:[r["capture_read_ms"] for r in rr] for name,rr in groups.items()},
            "latency_bracket_width_ms":{name:[r["latency_bracket_width_ms"] for r in rr] for name,rr in groups.items()},
            "host_pressure_pct":{name:[r.get("host_pressure_pct") for r in rr] for name,rr in groups.items()},
            "incumbent_sha":base["binary_hashes"],"candidate_sha":ref["binary_hashes"],"renderer":ref["renderer"],"profile":ref["profile"],"mode_repeats":dict(counts),"phases":report,
            "idle":{name:[(r["idle"]["frames"],r["idle"]["sum_one_core_percent"]) for r in rr] for name,rr in groups.items()},
            "pss_MiB":{name:[round(sum(x["Pss_KiB"] for x in r["heap_after"].values())/1024,1) for r in rr] for name,rr in groups.items()}}
if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__);p.add_argument("baseline",type=Path);p.add_argument("runs",nargs="+",type=Path);a=p.parse_args()
    try:print(json.dumps(compare(json.loads(a.baseline.read_text()),[json.loads(v.read_text()) for v in a.runs]),indent=2))
    except (ValueError,KeyError) as e:p.error(str(e))
