#!/usr/bin/env python3
"""Compare local V41 and native notification states at identical sizes and DPR."""
from __future__ import annotations
import argparse
import hashlib
import json
from pathlib import Path
import sys

from visual_gate import (MATRIX, SOURCE, abs_diff, clip_rect, rgba_free_rgb, run,
                         validate_scale, visual_composite)


def box_of(meta):
    return tuple(meta[k] for k in ("x", "y", "width", "height"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--case", action="append")
    cfg = parser.parse_args()
    names = set(cfg.case or [])
    matrix = [(w,h,d,t) for w,h,d,t in MATRIX if not names or f"{w}x{h}-{d}x-{t}" in names]
    if not matrix or (names and len(matrix) != len(names)):
        parser.error("unknown scenario")
    out = cfg.out.resolve()
    out.mkdir(parents=True)
    report = {"v41_sha256": hashlib.sha256(SOURCE.read_bytes()).hexdigest(), "cases": []}
    for w,h,d,t in matrix:
        width,height = w*d,h*d
        label = f"{w}x{h}-{d}x-{t}"
        folder = out / label
        folder.mkdir()
        flags = ("--width",str(w),"--height",str(h),"--scale",str(d),"--theme",t,"--out",str(folder))
        run(sys.executable,"-B","tests/native_control_capture.py","--surface","notifications",*flags)
        run(sys.executable,"-B","tests/v41_notifications_capture.py",*flags,
            "--backdrop",str(folder/"native-base.png"))
        reference = json.loads((folder/"reference.json").read_text())
        native = json.loads((folder/"native-metadata.json").read_text())
        validate_scale(native,d)
        validate_scale(reference,d)
        if (native["logical_width"],native["logical_height"],native["physical_width"],
                native["physical_height"],native["theme"]) != (w,h,width,height,t):
            raise ValueError(f"{label}: native capture size or theme differs")
        if (reference["logical_size"],reference["physical_size"],reference["theme"]) != (
                [w,h],[width,height],t):
            raise ValueError(f"{label}: reference capture size or theme differs")
        def load(name):
            return rgba_free_rgb(folder / (name+".png"),width,height)
        def logical(x0,y0,x1,y1):
            return clip_rect((x0*d,y0*d,x1*d,y1*d),width,height)
        base = load("native-base")
        if base != load("reference-base"):
            raise ValueError(f"{label}: compared scenes have different backdrops")
        left = w - (406 if w > 560 else min(412,w*.94))
        outside = logical(0,26,max(1,left-2),h)
        result = {}
        for state in ("collapsed","expanded","cleared"):
            n,r = load(f"native-{state}"),load(f"reference-{state}")
            protected = abs_diff(base,n,width,outside)
            if protected["different_pixels"]:
                raise ValueError(f"{label}/{state}: changed pixels outside the right region: {protected}")
            x,y,pw,ph = box_of(reference[state]["rects"]["panel"])
            crop = logical(x-17,y-8,x+pw+11,y+ph+14)
            stats = abs_diff(r,n,width,crop)
            target = folder / state
            target.mkdir()
            visual_composite(target,n,r,None,width,crop,f"{t.title()} {d}x {state.title()}")
            result[state] = {"panel":stats,"unaffected_desktop":protected}
        report["cases"].append({"case":label,"matched_background":True,"states":result})
        (out / "report.json").write_text(json.dumps(report,indent=2)+"\n")
        print(f"{label}: three paired frames; outside region unchanged",flush=True)


if __name__ == "__main__":
    main()
