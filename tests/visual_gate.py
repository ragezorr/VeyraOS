#!/usr/bin/env python3
"""Capture real native Veyra and V41 frames; compare without resizing either input."""
from __future__ import annotations

import argparse
import hashlib
import json
import math
from pathlib import Path
import struct
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "design/reference/AstraOS_Desktop_Concept_v41.html"
MATRIX = [(1000, 670, scale, theme) for scale in (1, 2) for theme in ("light", "dark")]
MATRIX += [(390, 670, 1, theme) for theme in ("light", "dark")]


def run(*args, **kwargs):
    return subprocess.run(args, cwd=ROOT, check=True, **kwargs)


def png_dimensions(path: Path) -> tuple[int, int]:
    with path.open("rb") as png:
        header = png.read(24)
    if len(header) != 24 or header[:16] != b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR":
        raise ValueError(f"{path.name}: expected PNG")
    return struct.unpack(">II", header[16:24])


def rgba_free_rgb(path: Path, width: int, height: int) -> bytes:
    if png_dimensions(path) != (width, height):
        raise ValueError(f"{path.name}: {png_dimensions(path)} is not {width}×{height}")
    pixels = run("ffmpeg", "-nostdin", "-v", "error", "-i", str(path),
                 "-f", "rawvideo", "-pix_fmt", "rgb24", "-", stdout=subprocess.PIPE).stdout
    if len(pixels) != width * height * 3:
        raise ValueError(f"{path.name}: invalid pixel count")
    return pixels


def clip_rect(box, frame_w, frame_h):
    x0, y0, x1, y1 = box
    return max(0, math.floor(x0)), max(0, math.floor(y0)), min(frame_w, math.ceil(x1)), min(frame_h, math.ceil(y1))


def abs_diff(a: bytes, b: bytes, width: int, box) -> dict:
    x0, y0, x1, y1 = box
    if not (0 <= x0 < x1 <= width and 0 <= y0 < y1 <= len(a) // (width * 3)):
        raise ValueError(f"Invalid comparison ROI: {box}")
    histogram = [0] * 256
    different_pixels = 0
    for y in range(y0, y1):
        start, end = (y * width + x0) * 3, (y * width + x1) * 3
        for i in range(start, end, 3):
            d0 = abs(a[i] - b[i])
            d1 = abs(a[i + 1] - b[i + 1])
            d2 = abs(a[i + 2] - b[i + 2])
            histogram[d0] += 1
            histogram[d1] += 1
            histogram[d2] += 1
            different_pixels += int((d0 | d1 | d2) != 0)
    count = (x1 - x0) * (y1 - y0)
    limit = math.ceil(count * 3 * .95)
    seen = 0
    p95 = next((i for i,n in enumerate(histogram) if (seen := seen + n) >= limit), 0)
    return {
        "pixel_box": list(box),
        "pixels": count,
        "different_pixels": different_pixels,
        "mean_absolute_rgb_error": round(sum(i * n for i,n in enumerate(histogram)) / (3 * count), 4),
        "p95_absolute_channel_error": p95,
        "max_channel_error": max(i for i,n in enumerate(histogram) if n),
    }


def glyph_center(rgb, width, box, scale):
    """Contrast-mask centroid in CSS pixels, diagnostic rather than exact SDF."""
    x0,y0,x1,y1 = box
    samples = []
    for y in range(y0,y1):
        for x in range(x0,x1):
            i = (y * width + x) * 3
            r,g,b = rgb[i:i+3]
            samples.append(((x+.5)/scale,(y+.5)/scale,(54*r+183*g+19*b)/256.))
    values = sorted(v for _,_,v in samples)
    baseline = values[len(values)//5]
    peak = values[-1]
    if peak - baseline < 10.:
        raise ValueError("glyph contrast too low to estimate location")
    selected = [(x,y) for x,y,v in samples if v >= baseline + (peak - baseline) * .5]
    count = len(selected)
    return [sum(p[i] for p in selected)/count for i in (0,1)]


def glyph_drift(ref, native, width, box, scale):
    a = glyph_center(ref,width,box,scale)
    b = glyph_center(native,width,box,scale)
    return {
        "reference_css": [round(x,4) for x in a],
        "native_css": [round(x,4) for x in b],
        "delta_css": [round(y-x,4) for x,y in zip(a,b)],
        "distance_css": round(math.dist(a,b),4),
    }

def measure_many(a, b, w, boxes):
    stats = [abs_diff(a, b, w, box) for box in boxes]
    total = sum(s["pixels"] for s in stats)
    return {
        "mean_absolute_rgb_error": round(sum(s["pixels"] * s["mean_absolute_rgb_error"]
                                         for s in stats) / total, 4),
        "regions": stats,
    }


def export_rgb(path: Path, rgb: bytes, width: int, height: int):
    run("ffmpeg", "-nostdin", "-v", "error", "-f", "rawvideo", "-pix_fmt", "rgb24",
        "-video_size", f"{width}x{height}", "-i", "-", "-frames:v", "1",
        str(path), input=rgb)


def visual_composite(folder: Path, native, ref, baseline, w, bbox, case_label):
    x0, y0, x1, y1 = bbox
    pw, ph = x1 - x0, y1 - y0
    cols = [("V41", ref)]
    if baseline is not None:
        cols.append(("Before", baseline))
    cols.extend([("Veyra", native), ("Difference x8", None)])
    result = bytearray()
    for y in range(y0, y1):
        a, b = (y * w + x0) * 3, (y * w + x1) * 3
        for _, frame in cols:
            row = frame[a:b] if frame is not None else bytes(
                min(255, abs(v - n) * 8) for v,n in zip(ref[a:b], native[a:b])
            )
            result.extend(row)

    # Always keep native-sized columns, including on 2×; presentation labels only.
    export_rgb(folder / "comparison-unlabeled.png", result, pw * len(cols), ph)
    draw = [f"pad=iw:ih+30:0:30:color=0x191c24"]
    for i, (label, _) in enumerate(cols):
        draw.append(f"drawtext=text='{label} - {case_label}':fontcolor=white:"
                    f"fontsize=13:x={pw*i+9}:y=7")
    try:
        run("ffmpeg", "-nostdin", "-v", "error", "-i", str(folder/"comparison-unlabeled.png"),
            "-vf", ",".join(draw), "-frames:v", "1", str(folder/"comparison.png"),
            stderr=subprocess.PIPE)
    except subprocess.CalledProcessError:
        (folder/"comparison-unlabeled.png").rename(folder/"comparison.png")
    else:
        (folder/"comparison-unlabeled.png").unlink()
    return [label for label, _ in cols]


def get_rect(metadata, name, fallback):
    rects = metadata.get("rects") or metadata.get("panel", {}).get("rects") or {}
    v = metadata.get("panel") if name == "panel" else rects.get(name)
    if isinstance(v, dict) and all(k in v for k in ("x", "y", "width", "height")):
        return [v[k] for k in ("x", "y", "width", "height")]
    if isinstance(v, list) and len(v) == 4:
        return v
    return fallback


def validate_scale(metadata, expected):
    v = metadata.get("dpr", metadata.get("scale", metadata.get("device_pixel_ratio")))
    if isinstance(v, str):
        v = float(v)
    if not isinstance(v, (float,int)) or isinstance(v,bool) or v != expected:
        raise ValueError(f"Could not verify real render scale {expected}×: metadata reported {v!r}")


def capture_case(output, source, case, baseline_dir):
    width, height, scale, theme = case
    w, h = width * scale, height * scale
    case_id = f"{width}x{height}-{scale}x-{theme}"
    folder = output / case_id
    folder.mkdir()
    flags = ("--width", str(width), "--height", str(height), "--scale", str(scale),
             "--theme", theme, "--out", str(folder))
    print(f"[{case_id}] native {w}×{h}", flush=True)
    run(sys.executable, "-B", "tests/native_control_capture.py", *flags)
    print(f"[{case_id}] Chromium V41", flush=True)
    run(sys.executable, "-B", "tests/v41_reference_capture.py", *flags,
        "--source", str(source), "--backdrop", str(folder/"native-base.png"))
    ref_meta = json.loads((folder/"reference.json").read_text())
    native_meta = json.loads((folder/"native-metadata.json").read_text())
    validate_scale(ref_meta, scale)
    validate_scale(native_meta, scale)
    if ref_meta.get("logical_size") != [width,height] or ref_meta.get("physical_size") != [w,h]:
        raise ValueError(f"{case_id}: Chromium reported mismatched dimensions")
    if (native_meta.get("logical_width"), native_meta.get("logical_height"),
        native_meta.get("physical_width"), native_meta.get("physical_height")) != (width,height,w,h):
        raise ValueError(f"{case_id}: Veyra reported mismatched dimensions")
    if ref_meta.get("theme") != theme or native_meta.get("theme") != theme:
        raise ValueError(f"{case_id}: check reported a different theme")
    if not native_meta.get("gpu_active") or ref_meta.get("panel",{}).get("tiles") != 11:
        raise ValueError(f"{case_id}: expected working glass and all eleven tiles")
    native, ref, native_base, ref_base = [
        rgba_free_rgb(folder / x, w, h) for x in
        ["native-open.png", "reference-open.png", "native-base.png", "reference-base.png"]
    ]
    if width > 700:
        fallback = [width - 313, 33, 302, 415]
        fallback_sliders = [[width-313, y, 302, 65] for y in (309,383)]
    else:
        fallback = [width - 312, 33, 301, 371]
        fallback_sliders = [[width-311, y, 284, 57] for y in (282,346)]
    px, py, pw, ph = get_rect(ref_meta, "panel", fallback)

    def logical(x0,y0,x1,y1):
        return clip_rect([scale*x0, scale*y0, scale*x1, scale*y1], w, h)

    view = logical(px-10, py-5, px+pw+10, py+ph+10)
    halo = logical(px-19, max(26, py-19), px+pw+19, py+ph+19)
    back = abs_diff(native_base, ref_base, w, halo)
    if back["different_pixels"]:
        raise ValueError(f"{case_id}: base is not pixel-identical in panel region: {back}")
    outside = logical(px-60, py+20, px-16, py+ph-20)
    unchanged = abs_diff(native_base, native, w, outside)
    if unchanged["different_pixels"]:
        raise ValueError(f"{case_id}: popup affected an outside sample: {unchanged}")
    baseline = None
    if baseline_dir:
        before = baseline_dir / case_id
        before_base = rgba_free_rgb(before/"native-base.png", w, h)
        if abs_diff(native_base, before_base, w, view)["different_pixels"]:
            raise ValueError(f"{case_id}: before capture uses a different backdrop")
        baseline = rgba_free_rgb(before/"native-open.png", w, h)
    interiors, edges, shadows = [], [], []
    for i, name in enumerate(("display", "sound")):
        x,y,sw,sh = get_rect(ref_meta, name, fallback_sliders[i])
        for y0,y1 in [(.39,.51),(.72,.84)]:
            interiors.append(logical(x+sw*.38,y+sh*y0,x+sw*.86,y+sh*y1))
        edges.append(logical(x+sw*.30,y+sh-3,x+sw*.86,y+sh+3))
        shadows.append(logical(x+sw*.30,y+sh+3,x+sw*.86,y+sh+6))
    panels = {
        "entire_crop_includes_text_and_icons": abs_diff(ref, native, w, view),
        "slider_interior_excludes_text_and_track": measure_many(ref, native, w, interiors),
        "slider_lower_rims": measure_many(ref, native, w, edges),
        "slider_shadow_bands": measure_many(ref, native, w, shadows),
        "unchanged_background_outside_control": unchanged,
    }
    if width == 390:
        # Chromium clips the compact scrolling container at its bottom edge.
        # The last tile has 1px of inset; its shadow may occupy that last
        # inside row, but the first row outside must be the original scene.
        boundary = logical(px+12, py+ph, px+pw-19, py+ph+6)
        ref_clip = abs_diff(ref_base, ref, w, boundary)
        if ref_clip["different_pixels"]:
            raise ValueError(f"{case_id}: V41 compact clipping assumptions changed")
        native_clip = abs_diff(native_base, native, w, boundary)
        panels["compact_below_panel_unchanged"] = native_clip
        if native_clip["different_pixels"]:
            raise ValueError(f"{case_id}: native shadow escaped compact panel: {native_clip}")
    for name in ("windows", "mirror", "appearance", "keyboard"):
        icon_tile = get_rect(ref_meta, name, None)
        if icon_tile:
            x,y,iw,ih = icon_tile
            cx,cy=x+iw/2,y+ih/2
            box = logical(cx-12,cy-12,cx+12,cy+12)
            panels[f"icon_box_{name}"] = abs_diff(ref, native, w, box)
            panels[f"icon_box_{name}"]["centroid_50pct"] = glyph_drift(ref, native, w, box, scale)
            if baseline is not None:
                panels[f"before_icon_box_{name}"] = abs_diff(ref, baseline, w, box)
                panels[f"before_icon_box_{name}"]["centroid_50pct"] = glyph_drift(ref, baseline, w, box, scale)
    if baseline is not None:
        panels["before_slider_interior"] = measure_many(ref, baseline, w, interiors)
        panels["before_slider_lower_rims"] = measure_many(ref, baseline, w, edges)
    result = {
        "case": case_id, "logical": [width, height], "physical": [w,h], "scale": scale, "theme": theme,
        "matched_backdrop": back, "measurements": panels,
        "comparison_columns": visual_composite(folder, native, ref, baseline, w, view,
                                               f"{theme.title()} {scale}x"),
    }
    (folder/"comparison.json").write_text(json.dumps(result, indent=2)+"\n")
    print(f"[{case_id}] identical backdrop, interior={panels['slider_interior_excludes_text_and_track']['mean_absolute_rgb_error']:.3f}, "
          f"lower rim={panels['slider_lower_rims']['mean_absolute_rgb_error']:.3f}", flush=True)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", required=True, type=Path, help="new directory for complete evidence")
    parser.add_argument("--source", default=SOURCE, type=Path)
    parser.add_argument("--baseline", type=Path, help="previous visual-gate output with identical scenes")
    parser.add_argument("--case", action="append", help="e.g. 1000x670-2x-dark; repeat to select several")
    options = parser.parse_args()
    selected = set(options.case or [])
    matrix = [c for c in MATRIX if not selected or f"{c[0]}x{c[1]}-{c[2]}x-{c[3]}" in selected]
    if selected and len(matrix) != len(selected):
        parser.error("unknown --case; expected 1000x670-{1,2}x-{light,dark} or 390x670-1x-{light,dark}")
    if not options.source.is_file():
        parser.error("--source is not a file")
    out = options.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    source = options.source.resolve()
    digest = hashlib.sha256(source.read_bytes()).hexdigest()
    baseline = options.baseline.resolve() if options.baseline else None
    report = {"v41_sha256": digest, "cases": []}
    for case in matrix:
        try:
            report["cases"].append(capture_case(out, source, case, baseline))
        finally:
            (out/"report.json").write_text(json.dumps(report, indent=2)+"\n")
    print(f"Verified {len(report['cases'])} paired captures. Review images and RGB regions separately.")


if __name__ == "__main__":
    main()
