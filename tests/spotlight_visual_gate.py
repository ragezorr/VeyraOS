#!/usr/bin/env python3
"""Measure empty/search-result native Spotlight against the unchanged local V41."""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import sys

from visual_gate import (MATRIX, SOURCE, abs_diff, clip_rect, rgba_free_rgb, run,
                         validate_scale, visual_composite)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--source", type=Path, default=SOURCE)
    parser.add_argument("--case", action="append", help="e.g. 1000x670-2x-dark; repeatable")
    parser.add_argument("--baseline", type=Path, help="previous Spotlight evidence with matched backdrop")
    parser.add_argument("--compact-only-change", action="store_true",
                        help="requires identical wide native renders and unchanged compact empty render")
    cfg = parser.parse_args()
    options = set(cfg.case or [])
    matrix = [(w,h,s,t) for w,h,s,t in MATRIX if not options or f"{w}x{h}-{s}x-{t}" in options]
    if not matrix or (options and len(matrix) != len(options)):
        parser.error("unknown scenario")
    source = cfg.source.resolve()
    baseline = cfg.baseline.resolve() if cfg.baseline else None
    if cfg.compact_only_change and baseline is None:
        parser.error("--compact-only-change requires --baseline")
    out = cfg.out.resolve()
    out.mkdir(parents=True)
    report = {"v41_sha256": hashlib.sha256(source.read_bytes()).hexdigest(), "query": "фай", "cases": []}
    for width,height,scale,theme in matrix:
        w,h = width*scale,height*scale
        case = f"{width}x{height}-{scale}x-{theme}"
        print(f"[{case}] native + reference Spotlight", flush=True)
        folder = out/case
        folder.mkdir()
        flags = ("--width",str(width),"--height",str(height),"--scale",str(scale),
                 "--theme",theme,"--out",str(folder))
        run(sys.executable, "-B", "tests/native_control_capture.py", "--surface", "spotlight", *flags)
        run(sys.executable, "-B", "tests/v41_spotlight_capture.py", *flags,
            "--source",str(source),"--backdrop",str(folder/"native-base.png"))
        native_meta=json.loads((folder/"native-metadata.json").read_text())
        ref_meta=json.loads((folder/"reference.json").read_text())
        validate_scale(native_meta,scale)
        validate_scale(ref_meta,scale)
        if (native_meta["logical_width"],native_meta["logical_height"],
            native_meta["physical_width"],native_meta["physical_height"],native_meta["theme"]) != (
                width,height,w,h,theme):
            raise ValueError(f"{case}: invalid native geometry")
        if ref_meta["logical_size"] != [width,height] or ref_meta["physical_size"] != [w,h] or ref_meta["theme"] != theme:
            raise ValueError(f"{case}: invalid reference geometry")
        native_base,ref_base = [rgba_free_rgb(folder/f"{k}-base.png",w,h)
                                for k in ("native","reference")]
        def logical(x0,y0,x1,y1):
            return clip_rect((x0*scale,y0*scale,x1*scale,y1*scale),w,h)
        panels = ref_meta["populated"]["rects"]
        shell = panels["panel"]
        x,y,pw,ph = (shell[k] for k in ("x","y","width","height"))
        box = logical(x-23,y-14,x+pw+23,y+ph+33)
        halo = logical(x-38,max(26,y-38),x+pw+38,y+ph+40)
        back = abs_diff(native_base,ref_base,w,halo)
        if back["different_pixels"]:
            raise ValueError(f"{case}: test backdrops differ: {back}")
        old = baseline/case if baseline else None
        if old:
            old_base = rgba_free_rgb(old/"native-base.png",w,h)
            if abs_diff(native_base,old_base,w,halo)["different_pixels"]:
                raise ValueError(f"{case}: previous capture uses a different backdrop")
        state_measurements = {}
        for state in ("empty","populated"):
            native,ref = [rgba_free_rgb(folder/f"{k}-{state}.png",w,h)
                          for k in ("native","reference")]
            before = rgba_free_rgb(old/f"native-{state}.png",w,h) if old else None
            if cfg.compact_only_change and before is not None and (width > 480 or state=="empty"):
                if before != native:
                    raise ValueError(f"{case}/{state}: this patch changed a protected frame")
            child=folder/state
            child.mkdir()
            form=ref_meta[state]["rects"]["form"]
            fx,fy,fw,fh=(form[k] for k in ("x","y","width","height"))
            # This high interior strip avoids text, logos and the Esc badge.
            form_roi = logical(fx+fw*.25,fy+7,fx+fw*.75,fy+13)
            outside = logical(x+70,y+ph+48,x+pw-70,y+ph+57)
            protected=abs_diff(native_base,native,w,outside)
            if protected["different_pixels"]:
                raise ValueError(f"{case}/{state}: Spotlight altered distant pixels")
            meas={"form_glass":abs_diff(ref,native,w,form_roi),
                  "whole_crop_including_text_and_icons":abs_diff(ref,native,w,box),
                  "unchanged_outside":protected}
            if state=="populated":
                rv=panels["results"]
                rx,ry,rw,rh=(rv[k] for k in ("x","y","width","height"))
                row=ref_meta[state]["rows"][0]["row"]
                sx,sy,sw,sh=(row[k] for k in ("x","y","width","height"))
                px0,px1=rx+rw*.4,rx+rw*.65
                rois={
                    "result_glass": logical(px0,ry+rh-6,px1,ry+rh-2),
                    "result_outer_lower_rim": logical(px0,ry+rh-2,px1,ry+rh+1),
                    "selected_row_lower_edge": logical(sx+sw*.4,sy+sh-1,sx+sw*.65,sy+sh+1),
                }
                for key,roi in rois.items():
                    meas[key]=abs_diff(ref,native,w,roi)
                    if before is not None:
                        meas[f"before_{key}"]=abs_diff(ref,before,w,roi)
            meas["comparison_columns"]=visual_composite(child,native,ref,before,w,box,
                                                       f"{theme.title()} {scale}x {state.title()}")
            state_measurements[state]=meas
        report["cases"].append({"case":case,"matched_backdrop":back,
                                "physical":[w,h],"logical":[width,height],
                                "scale":scale,"theme":theme,"states":state_measurements})
        (out/"report.json").write_text(json.dumps(report,indent=2)+"\n")
        print(f"[{case}] empty + populated captured; same background, distant area preserved",flush=True)
    print(f"Verified {len(report['cases'])*2} paired renderings; interpret visual differences separately.")


if __name__ == "__main__":
    main()
