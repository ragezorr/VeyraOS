#!/usr/bin/env python3
"""Capture a standalone Veyra banner and V41 on identical desktop pixels and DPR."""
import argparse
import hashlib
import json
from pathlib import Path
import sys

from visual_gate import (MATRIX, SOURCE, abs_diff, clip_rect, rgba_free_rgb, run,
                         validate_scale, visual_composite)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--case", action="append")
    cfg = parser.parse_args()
    selected = set(cfg.case or [])
    cases = [(w,h,d,t) for w,h,d,t in MATRIX if not selected or f"{w}x{h}-{d}x-{t}" in selected]
    if not cases or (selected and len(cases) != len(selected)):
        parser.error("unknown scenario")
    out = cfg.out.resolve()
    out.mkdir(parents=True)
    report = {"v41_sha256":hashlib.sha256(SOURCE.read_bytes()).hexdigest(),"cases":[]}
    for w,h,d,t in cases:
        label = f"{w}x{h}-{d}x-{t}"
        folder = out/label
        folder.mkdir()
        flags = ("--width",str(w),"--height",str(h),"--scale",str(d),"--theme",t,"--out",str(folder))
        run(sys.executable,"-B","tests/native_control_capture.py","--surface","banner",*flags)
        run(sys.executable,"-B","tests/v41_notifications_capture.py",*flags,
            "--backdrop",str(folder/"native-base.png"))
        meta=json.loads((folder/"reference.json").read_text())
        native_meta=json.loads((folder/"native-metadata.json").read_text())
        validate_scale(meta,d)
        validate_scale(native_meta,d)
        if (native_meta["logical_width"],native_meta["logical_height"],native_meta["theme"]) != (w,h,t):
            raise RuntimeError(f"{label}: native geometry differs")
        if (meta["logical_size"],meta["physical_size"],meta["theme"]) != ([w,h],[w*d,h*d],t):
            raise RuntimeError(f"{label}: reference geometry differs")
        def load(name):
            return rgba_free_rgb(folder/(name+".png"),w*d,h*d)
        base=load("native-base")
        if base != load("reference-base"):
            raise RuntimeError(f"{label}: different background below banner")
        native,ref=load("native-banner"),load("reference-banner")
        r=meta["banner"]["banner_card"]["rect"]
        x,y,bw,bh=(r[k] for k in ("x","y","width","height"))
        if meta["banner"]["region"]["backdrop_filter"] != "none":
            raise RuntimeError(f"{label}: V41 banner should not have regional backdrop")
        crop=clip_rect(((x-16)*d,(y-16)*d,(x+bw+16)*d,(y+bh+18)*d),w*d,h*d)
        outside = [abs_diff(base,native,w*d,(0,0,w*d,crop[1])),
                   abs_diff(base,native,w*d,(0,crop[3],w*d,h*d)),
                   abs_diff(base,native,w*d,(0,crop[1],crop[0],crop[3]))]
        if any(m["different_pixels"] for m in outside):
            raise RuntimeError(f"{label}: banner changed desktop beyond its local glass")
        score=abs_diff(ref,native,w*d,crop)
        visual_composite(folder,native,ref,None,w*d,crop,f"{t.title()} {d}x Banner")
        report["cases"].append({"case":label,"matched_background":True,"outside":outside,"visual_difference":score})
        (out/"report.json").write_text(json.dumps(report,indent=2)+"\n")
        print(f"{label}: banner glass local; background outside unchanged",flush=True)


if __name__ == "__main__":
    main()
