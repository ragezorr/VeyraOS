#!/usr/bin/env python3
"""Audit same-build auto/on/off. Never compare modes from different GPUs or builds."""
import argparse
import json
from pathlib import Path
from window_workload_compare import PHASES

MODES=("off","on","auto")
IDENTICAL=("binary_hashes","renderer","drm_identity","theme","logical","physical","mapped",
           "backend","profile","scale")

def compare(readings):
    if len(readings)!=3:
        raise ValueError("require exactly three runs")
    vals={r["mode"]:r for r in readings}
    if set(vals)!=set(MODES):
        raise ValueError("require off/on/auto")
    for r in vals.values():
        for key in IDENTICAL:
            if r[key]!=vals["auto"][key]:raise ValueError("mismatch in "+key)
        if len(r["mapped"])!=5 or set(r["phase_results"])!=set(PHASES):
            raise ValueError("incomplete five-window workload")
        if abs(r["idle"]["seconds"]-vals["auto"]["idle"]["seconds"])>.15:
            raise ValueError("different idle sample duration")
    periodic={}
    for phase in PHASES:
        by={}
        for m in MODES:
            x=vals[m]["phase_results"][phase];dec=x.get("decision_trace",{})
            pp=x["path"]; n=sum(pp.values())
            if not dec or set(dec["mode"])!={m} or not n:
                raise ValueError(f"{m}/{phase} missing mode proof")
            if len(x["per_round"])!=vals[m]["profile"]["rounds"]:
                raise ValueError("incomplete rounds")
            if m=="off" and (pp.get("partial",0) or abs(x["draw_fraction"]-1)>1e-6):
                raise ValueError("off drew partial")
            by[m]={"partial":pp.get("partial",0),"traced":n,"submitted":x["n"],
                   "draw_pc":100*x["draw_fraction"],"prep":x["timings_ms"]["prepare"]["median"],
                   "cpu":x["sched_cpu_ms_per_frame"],"all_cpu_one_core_pc":x["all_6_cpu_one_core_percent"],
                   "gpu":x["gpu_ms_per_frame"],"frame_p50":x["timings_ms"]["interval"]["median"],
                   "frame_p95":x["timings_ms"]["interval"]["p95_nearest_rank"],
                   "plan_p50_us":x["plan_us"]["median"],"plan_p95_us":x["plan_us"]["p95_nearest_rank"],
                   "policy":dec["policy"],"reason":x["fallback"],"candidate_to_path":x["candidate_path_decisions"]}
        periodic[phase]=by
    latency={}
    for k in ("move","resize","minimize","restore"):
        latency[k]={}
        for m,r in vals.items():
            data=r["first_observed_pixel_ms"][k]
            if len(data["values"])!=r["profile"]["input_probes"]:raise ValueError("unequal input sample count")
            latency[k][m]=[data["median"],data["p95_nearest_rank"]] if data["n"]==len(data["values"]) else [None,None]
    return {"scale":vals["auto"]["scale"],"renderer":vals["auto"]["renderer"],
            "sha":vals["auto"]["binary_hashes"],"phases":periodic,"latency":latency,
            "idle":{m:[r["idle"]["frames"],r["idle"]["sum_one_core_percent"]] for m,r in vals.items()},
            "memory_PSS_MiB":{m:sum(x["Pss_KiB"] for x in r["heap_after"].values())/1024 for m,r in vals.items()}}
if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument("runs",nargs=3,type=Path)
    opts=parser.parse_args()
    try: print(json.dumps(compare([json.loads(p.read_text()) for p in opts.runs]),indent=2))
    except (ValueError,KeyError) as e:parser.error(str(e))
