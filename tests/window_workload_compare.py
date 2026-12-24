#!/usr/bin/env python3
"""Compare like-for-like real window runs. Does not claim physical scanout or FPS."""
import argparse
import json
from pathlib import Path

PHASES=("move","move_dock_overlap","resize","minimize","restore","dock_hover")

def compare(before,after):
    for key in ("logical","physical","scale","theme","mapped","renderer","backend","mode","profile"):
        if before[key]!=after[key]:
            raise ValueError("different "+key)
    if before["mode"]!="on" or len(before["mapped"])!=5:
        raise ValueError("requires the previous and new opt-in configuration and five mapped windows")
    if abs(before["idle"]["seconds"]-after["idle"]["seconds"])>.15:
        raise ValueError("different idle duration")
    if set(before["phase_results"])!=set(PHASES) or set(after["phase_results"])!=set(PHASES):
        raise ValueError("incomplete phase coverage")
    def phase(d,k):
        r=d['phase_results'][k];t=r["timings_ms"]
        if len(r["per_round"])!=d["profile"]["rounds"] or not sum(r["path"].values()):
            raise ValueError("missing active rounds/real trace")
        return {"frames":r["n"],"damage_rows":sum(r["path"].values()),"partial_count":r["path"].get("partial",0),
                "draw_pc":round(100*r["draw_fraction"],2),"interval_p50_ms":t["interval"]["median"],
                "interval_p95_ms":t["interval"]["p95_nearest_rank"],"prep_p50_ms":t["prepare"]["median"],
                "comp_CPU_ms_per_frame":r["sched_cpu_ms_per_frame"],"all_CPU_one_core_pc":r["all_6_cpu_one_core_percent"],
                "GPU_render_ms_per_frame":r["gpu_ms_per_frame"]}
    def latency(d,k):
        r=d["first_observed_pixel_ms"][k]
        if len(r["values"])!=d["profile"]["input_probes"]:
            raise ValueError("different latency sample count")
        if r["n"]!=len(r["values"]):return [None,None]
        return [r["median"],r["p95_nearest_rank"]]
    def ram(d):
        return {k:round(sum(r[k+"_KiB"] for r in d["heap_after"].values())/1024,1) for k in ("Pss","Rss","Private_Dirty")}
    return {"scale":before["scale"],"renderer":before["renderer"],"builds":[before["binary_hashes"],after["binary_hashes"]],
       "timings":{k:{"before":phase(before,k),"after":phase(after,k)} for k in PHASES},
       "first_changed_pixel_ms_p50_p95":{k:{"before":latency(before,k),"after":latency(after,k)}
           for k in ("move","resize","minimize","restore")},"idle":[before["idle"],after["idle"]],"aggregate_resident_MiB":[ram(before),ram(after)]}

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("before",type=Path);p.add_argument("after",type=Path);a=p.parse_args()
    try:print(json.dumps(compare(json.loads(a.before.read_text()),json.loads(a.after.read_text())),indent=2))
    except (KeyError,ValueError) as err:p.error(str(err))
