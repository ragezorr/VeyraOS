#!/usr/bin/env python3
"""Print comparable private desktop runs; reject mixed scale/layout/scene results."""
import argparse
import json
from pathlib import Path
import statistics


def compare(before, after):
    equal = (
        "logical", "physical", "scale", "theme", "peers", "mapped",
        "tick_Hz", "verified_colloid_natives", "scope",
    )
    for key in equal:
        if before[key] != after[key]:
            raise ValueError(f"refusing to compare different {key!r}")
    if abs(before["idle"]["seconds"] - after["idle"]["seconds"]) > 0.2:
        raise ValueError("different idle sample duration")
    a, b = before["active_rounds"], after["active_rounds"]
    if len(a) != len(b) or any(abs(x["seconds"]-y["seconds"]) > 0.2 for x,y in zip(a,b)):
        raise ValueError("different input workload duration or rounds")
    if len(before["switcher_first_changed_pixel_ms"]) != len(after["switcher_first_changed_pixel_ms"]):
        raise ValueError("different number of switcher measurements")

    def row(m):
        times=m["submitted_active_timings_ms"]
        phases=m["active_rounds"]
        resident=m["memory_after_sweeps"]
        def memory(which):
            return round(sum(p[which+"_KiB"] for p in resident.values())/1024,1)
        return {
            "submitted_intervals_n":times["frame_interval"]["n"],
            "frame_ms_median":times["frame_interval"]["median"],
            "frame_ms_p95":times["frame_interval"]["p95_nearest_rank"],
            "intervals_over_25ms":m["active_intervals_above_25ms"],
            "idle_frames":m["idle"]["frames"],
            "idle_CPU_1core_pct":m["idle"]["sum_one_core_percent"],
            "active_CPU_1core_pct_median":round(statistics.median(x["sum_one_core_percent"] for x in phases),1),
            "PSS_MiB":memory("Pss"), "RSS_MiB":memory("Rss"),
            "private_dirty_MiB":memory("Private_Dirty"),
            "alt_tab_first_changed_ms_median":m["switcher_ms"]["median"],
            "alt_tab_first_changed_ms_p95":m["switcher_ms"]["p95_nearest_rank"],
            "cache_bytes":m["xdg_cache_bytes"],
        }
    return {"scale":before["scale"],"before":row(before),"after":row(after)}


if __name__ == "__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("before",type=Path)
    p.add_argument("after",type=Path)
    opts=p.parse_args()
    try:
        print(json.dumps(compare(json.loads(opts.before.read_text()),json.loads(opts.after.read_text())),indent=2))
    except (ValueError, KeyError) as err:
        p.error(str(err))
