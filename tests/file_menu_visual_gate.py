#!/usr/bin/env python3
"""Capture and compare Veyra's File menu with immutable V41 at equal scales."""
import argparse
import hashlib
import json
from pathlib import Path
import sys

from visual_gate import (MATRIX, SOURCE, abs_diff, clip_rect, rgba_free_rgb,
                         run, validate_scale, visual_composite)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--case", action="append")
    parser.add_argument("--native", type=Path, help="Reuse case/native folders from native_control_capture")
    args = parser.parse_args()
    cases = [(w, h, d, t) for w, h, d, t in MATRIX
             if not args.case or f"{w}x{h}-{d}x-{t}" in args.case]
    if not cases or (args.case and len(cases) != len(set(args.case))):
        parser.error("unknown case")
    args.out = args.out.resolve()
    args.out.mkdir(parents=True)
    report = {"v41_sha256": hashlib.sha256(SOURCE.read_bytes()).hexdigest(), "cases": []}
    for w, h, scale, theme in cases:
        case = f"{w}x{h}-{scale}x-{theme}"
        folder = args.out / case
        folder.mkdir()
        reference = folder / "reference"
        native = args.native.resolve() / case / "native" if args.native else folder / "native"
        flags = ("--width", str(w), "--height", str(h), "--scale", str(scale), "--theme", theme)
        if not args.native:
            run(sys.executable, "-B", "tests/native_control_capture.py", "--surface",
                "file-menu", *flags, "--file-rim-v41", "--out", str(native))
        run(sys.executable, "-B", "tests/v41_file_menu_capture.py", *flags,
            "--out", str(reference), "--backdrop", str(native / "native-base.png"))
        nm = json.loads((native / "native-metadata.json").read_text())
        rm = json.loads((reference / "reference.json").read_text())
        validate_scale(nm, scale)
        validate_scale(rm, scale)
        fw, fh = w * scale, h * scale
        assert (nm["physical_width"], nm["physical_height"], nm["theme"]) == (fw, fh, theme)
        assert rm["physical_size"] == [fw, fh] and rm["theme"] == theme

        def load(f):
            return rgba_free_rgb(f, fw, fh)

        base = load(native / "native-base.png")
        assert base == load(reference / "reference-base.png"), f"{case}: backgrounds differ"
        rect = rm["open"]["menu"]
        x, y, width, height = (rect[k] for k in ("x", "y", "width", "height"))

        def box(x0, y0, x1, y1):
            return clip_rect((x0 * scale, y0 * scale, x1 * scale, y1 * scale), fw, fh)

        crop = box(x - 24, 25, x + width + 24, y + height + 29)
        paint = box(x, y, x + width, y + height)
        limits = [box(0, 25, x-30, h), box(x+width+30, 25, w, h),
                  box(x-30, y+height+31, x+width+30, h)]
        scores = []
        for stage, original in (("open", "open"), ("hover", "hover-2")):
            a, b = load(native / f"native-{stage}.png"), load(reference / f"reference-{original}.png")
            assert all(abs_diff(a, base, fw, r)["different_pixels"] == 0 for r in limits)
            evidence = folder / stage
            evidence.mkdir()
            visual_composite(evidence, a, b, None, fw, crop, f"{theme.title()} {scale}x {stage}")
            # Inspect straight, text-free rim strips independently of Inter
            # rasterization. Their error is easy to miss in a full-menu mean.
            results = {
                "stage": stage,
                "whole_menu": abs_diff(a, b, fw, paint),
                "top_rim": abs_diff(a, b, fw, box(x+32, y-0.5, x+width-32, y+3.5)),
                "bottom_rim": abs_diff(
                    a, b, fw, box(x+32, y+height-2.5, x+width-32, y+height+2.5)),
                "text_free_upper_right": abs_diff(
                    a, b, fw, box(x+157, y+10, x+177, y+24)),
            }
            scores.append(results)
        report["cases"].append({"case": case, "matched_background": True, "metrics": scores})
        (args.out / "report.json").write_text(json.dumps(report, indent=2) + "\n")
        print(case, [(s["stage"], s["whole_menu"]["mean_absolute_rgb_error"],
                       s["text_free_upper_right"]["mean_absolute_rgb_error"])
                    for s in scores], flush=True)


if __name__ == "__main__":
    main()
