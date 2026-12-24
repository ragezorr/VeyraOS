#!/usr/bin/env python3
"""Capture real nested Files/Notes under Notification Center in isolated Xvfb."""
import argparse
import json
import math
import os
from pathlib import Path
import re
import subprocess as p
import time

ROOT = Path(__file__).resolve().parents[1]
from desktop_smoke import NOTES, wait_log
from nested_smoke import Pointer, await_socket
from native_control_capture import snapshot

APP_EDGE = {
    "files-light": ("row", 90, range(904, 964), 83, 102),
    "notes-dark": ("row", 102, range(907, 961), 96, 106),
    "files-gutter": ("column", 625, range(180, 280), 618, 632),
}
ROI = {
    "files-light": {"card": (901, 76, 961, 105), "gap": (830, 113, 965, 123)},
    "notes-dark": {"card": (675, 171, 955, 210), "gap": (655, 217, 980, 226)},
    "files-gutter": {"card": (665, 174, 965, 210), "gutter": (607, 162, 642, 280)},
}
FAR = (458, 125, 570, 445)
POS = {"files-light": (288, 90), "notes-dark": (510, 102), "files-gutter": (625, 42)}


def rgb(path):
    buf = p.check_output([
        "ffmpeg", "-v", "error", "-i", str(path),
        "-f", "rawvideo", "-pix_fmt", "rgb24", "-",
    ], timeout=10)
    assert len(buf) == 1000 * 670 * 3
    return buf


def px(buf, x, y):
    i = (y * 1000 + x) * 3
    return buf[i:i + 3]


def ylum(buf, x, y):
    return sum(a * b for a, b in zip(px(buf, x, y), (.2126, .7152, .0722)))


def stats(case, stage):
    base, opened, restored = [rgb(stage / file) for file in
                              ("native-base.png", "native-open.png", "native-restored.png")]
    result = {}
    for name, bounds in {**ROI[case], "far": FAR}.items():
        x0, y0, x1, y1 = bounds
        raw = [abs(a - b) for y in range(y0, y1) for x in range(x0, x1)
               for a, b in zip(px(base, x, y), px(opened, x, y))]
        result[name] = {
            "box": bounds, "RGB_MAE": round(sum(raw) / len(raw), 3),
            "changed_pixels": sum(any(raw[i:i + 3]) for i in range(0, len(raw), 3)),
            "max_abs_channel_error": max(raw),
        }
    orient, line, along, lo, hi = APP_EDGE[case]
    gradients = []
    for frame in (base, opened):
        steps = []
        for a in along:
            for i in range(lo, hi):
                step = (ylum(frame, i + 1, a) - ylum(frame, i, a)) if orient == "column" else (
                    ylum(frame, a, i + 1) - ylum(frame, a, i))
                steps.append(abs(step))
        gradients.append({
            "peak": round(max(steps), 2),
            "rms": round(math.sqrt(sum(x * x for x in steps) / len(steps)), 2),
        })
    result["app_edge_y709"] = {
        "axis": orient, "line": line, "baseline": gradients[0], "open": gradients[1],
    }
    result["restored_exact_below_menu"] = base[25 * 3000:] == restored[25 * 3000:]
    assert result["far"]["changed_pixels"] == 0, result
    assert result["restored_exact_below_menu"], result
    assert gradients[1]["peak"] < gradients[0]["peak"], result
    return result


def capture(case, stage):
    stage.mkdir(parents=True, exist_ok=False)
    note = case == "notes-dark"
    theme = "dark" if note else "light"
    for k in ("runtime", "home", "cache", "config", "data", "fixture"):
        (stage / k).mkdir(mode=0o700)
    app_theme = stage / "appearance"
    app_theme.write_text(theme + "\n")
    if note:
        store = stage / "data/veyra/notes"
        store.mkdir(parents=True)
        (store / "note.txt").write_text("".join(
            f"veyra blur sample {n}; sharp text in real notes\n" for n in range(8)
        ))
    else:
        for k in range(14):
            (stage / "fixture" / f"{k+1:02d} — Документ проверки.txt").write_text("Visual fixture only\n")
        (stage / "fixture/Визуальный стенд").mkdir()

    env = {k: v for k, v in os.environ.items() if not k.startswith(("VEYRA_", "WAYLAND_"))}
    env.update(
        HOME=str(stage / "home"), XDG_RUNTIME_DIR=str(stage / "runtime"),
        XDG_CACHE_HOME=str(stage / "cache"), XDG_CONFIG_HOME=str(stage / "config"),
        XDG_DATA_HOME=str(stage / "data"), LIBGL_ALWAYS_SOFTWARE="1",
        WINIT_UNIX_BACKEND="x11", WINIT_X11_SCALE_FACTOR="1",
        VEYRA_SESSION_THEME_FILE=str(app_theme), VEYRA_SYSTEM_THEME=theme,
        VEYRA_DOCK_LEGACY_TWO="1", VEYRA_DESKTOP_TRACE="1",
        VEYRA_NOTIFICATION_DEMO="1", VEYRA_TEST_XVFB="1",
        VEYRA_FILES_START_DIR=str(stage / "fixture"),
    )
    log = stage / "native.log"
    args = [ROOT / "target/debug/veyra-compositor", "--desktop"]
    if not note:
        args.append("--open-files")
    with log.open("w") as l:
        proc = p.Popen(args, cwd=ROOT, env=env, stdout=p.PIPE, stderr=l, text=True)
        pointer = None
        try:
            await_socket(proc)
            wait_log(proc, log, "desktop frame ready 1000x670")
            pointer = Pointer()
            pointer.focus_outer()
            if note:
                pointer.click(*NOTES)
            surface = "475x340" if note else "708x413"
            wait_log(proc, log, "client surface mapped " + surface)
            # Deterministic real client placement using native compositor Alt+drag.
            dest_x, dest_y = POS[case]
            dx, dy = dest_x - 30, dest_y - 34
            ix, iy = 112, 62
            pointer.move(ix, iy)
            pointer.hold_key("Alt_L", 1)
            pointer.button(1)
            for i in range(1, 6):
                pointer.move(ix + round(dx * i / 5), iy + round(dy * i / 5))
            pointer.button(0)
            pointer.hold_key("Alt_L", 0)
            wait_log(proc, log, f"interactive move finished {dest_x},{dest_y}")
            pointer.move(490, 530)
            time.sleep(.4)
            snapshot(env, (1000, 670), stage / "native-base.png")
            txt = wait_log(proc, log, "desktop notifications anchor")
            anchor = tuple(map(int, re.findall(r"desktop notifications anchor (\d+),(\d+)", txt)[-1]))
            pointer.click(*anchor)
            wait_log(proc, log, "desktop notifications regional gaussian gpu active")
            wait_log(proc, log, "desktop notifications glass gpu active")
            pointer.move(490, 530)
            time.sleep(.5)
            snapshot(env, (1000, 670), stage / "native-open.png")
            pointer.key("Escape")
            wait_log(proc, log, "desktop notifications menu open=false")
            time.sleep(.45)
            snapshot(env, (1000, 670), stage / "native-restored.png")
        finally:
            if pointer:
                pointer.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)
    result = {"case": case, "theme": theme, "origin": POS[case], "surface": surface,
              "measurements": stats(case, stage)}
    (stage / "metrics.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result), flush=True)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--out", type=Path, required=True, help="new directory")
    ap.add_argument("--case", choices=tuple(POS), action="append",
                    help="repeat to choose cases; default all three")
    args = ap.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "run only on isolated Xvfb"
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    for case in args.case or POS:
        capture(case, out / case)


if __name__ == "__main__":
    main()
