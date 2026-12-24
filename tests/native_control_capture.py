#!/usr/bin/env python3
"""Capture Veyra's real 1×/2× Control Center pixels on a private Xvfb."""
import argparse
import ctypes as C
import json
import os
from pathlib import Path
import re
import secrets
import select
import struct
import subprocess as sp
import tempfile
import time

from nested_smoke import Pointer, await_socket

ROOT = Path(__file__).resolve().parent.parent
GEOMETRY = re.compile(
    r"visual capture logical=(\d+)x(\d+) physical=(\d+)x(\d+) scale=(\d+(?:\.\d+)?) theme=(light|dark)"
)


def png_size(path):
    with path.open("rb") as f:
        header = f.read(24)
    if header[:8] != b"\x89PNG\r\n\x1a\n" or header[12:16] != b"IHDR":
        raise RuntimeError(f"Invalid PNG: {path}")
    return struct.unpack(">2I", header[16:24])


def wait_log(proc, log, needle, timeout=20):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        contents = log.read_text()
        if needle in contents:
            return contents
        if proc.poll() is not None:
            raise RuntimeError(f"Veyra exited with code {proc.returncode}:\n{contents}")
        time.sleep(0.04)
    raise RuntimeError(f"Timed out waiting for {needle!r}:\n{log.read_text()}")


def stop(proc):
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=6)
        except sp.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=3)


def snapshot(env, dims, path):
    w, h = dims
    sp.run([
        "ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin", "-y",
        "-f", "x11grab", "-draw_mouse", "0", "-framerate", "15",
        "-video_size", f"{w}x{h}", "-i", env["DISPLAY"],
        "-frames:v", "1", "-threads", "1", "-update", "1", str(path),
    ], env=env, check=True, timeout=15)
    if png_size(path) != dims:
        raise RuntimeError(f"{path} is not the actual physical framebuffer size {dims}")


def verify_root_geometry(pointer, physical):
    tree, parent = C.c_ulong(), C.c_ulong()
    children, count = C.POINTER(C.c_ulong)(), C.c_uint()
    root = pointer.lib.XDefaultRootWindow(pointer.d)
    pointer.lib.XQueryTree(pointer.d, root, C.byref(tree), C.byref(parent),
                           C.byref(children), C.byref(count))
    query = pointer.lib.XGetGeometry
    query.argtypes = [C.c_void_p, C.c_ulong, C.POINTER(C.c_ulong),
                      C.POINTER(C.c_int), C.POINTER(C.c_int)] + [C.POINTER(C.c_uint)] * 4
    geometry = None
    try:
        for i in range(count.value):
            name = C.c_char_p()
            if not pointer.lib.XFetchName(pointer.d, children[i], C.byref(name)):
                continue
            try:
                if not name.value or not name.value.startswith(b"Veyra"):
                    continue
                x, y = C.c_int(), C.c_int()
                w, h, border, depth = [C.c_uint() for _ in range(4)]
                if query(pointer.d, children[i], C.byref(tree), C.byref(x), C.byref(y),
                         C.byref(w), C.byref(h), C.byref(border), C.byref(depth)):
                    geometry = (x.value, y.value, w.value, h.value, border.value)
            finally:
                pointer.lib.XFree(name)
    finally:
        if children:
            pointer.lib.XFree(children)
    expected = (0, 0, *physical, 0)
    if geometry != expected:
        raise RuntimeError(f"Capture requires a full-size root-positioned Veyra window; actual {geometry}, expected {expected}")


def move_pointer(pointer, x, y):
    # Core warp addresses the full root window; XTest fake absolute motion
    # can clamp to a smaller synthetic-device range on wide Xvfb screens.
    warp = pointer.lib.XWarpPointer
    warp.argtypes = [C.c_void_p, C.c_ulong, C.c_ulong, C.c_int, C.c_int,
                     C.c_uint, C.c_uint, C.c_int, C.c_int]
    root = pointer.lib.XDefaultRootWindow(pointer.d)
    warp(pointer.d, 0, root, 0, 0, 0, 0, x, y)
    pointer.lib.XFlush(pointer.d)
    time.sleep(.08)


def run(args):
    logical = (args.width, args.height)
    physical = tuple(side * args.scale for side in logical)
    if min(logical) < 320 or max(physical) > 2048:
        raise ValueError("Require logical axes >=320px and physical axes <=2048px to avoid Veyra's deliberate raster-scale cap")
    args.out.mkdir(parents=True, exist_ok=True)
    binary = ROOT / "target/debug/veyra-compositor"
    if not binary.is_file():
        raise RuntimeError("Build target/debug/veyra-compositor first with cargo build --locked --offline")
    with tempfile.TemporaryDirectory(prefix="veyra-visual-native-") as td:
        stage = Path(td)
        for name in ("runtime", "home", "config", "data", "cache"):
            (stage / name).mkdir(mode=0o700)
        (stage / "appearance").write_text(args.theme + "\n")
        # The sandbox controls its own authenticated local server; never touch
        # DISPLAY, XAUTHORITY, or a Wayland socket inherited from the host.
        env = {**os.environ}
        for key in tuple(env):
            if key.startswith(("WAYLAND_", "VEYRA_")) or key in {
                "DISPLAY", "XAUTHORITY", "WINIT_HIDPI_FACTOR", "WINIT_X11_SCALE_FACTOR",
            }:
                env.pop(key)
        auth = stage / "Xauthority"
        auth.touch(mode=0o600)
        cookie = secrets.token_hex(16)
        # The initial record is read by Xvfb before it chooses a display. After
        # displayfd returns, add the same authorization under the selected name.
        sp.run(["xauth", "-q", "-f", str(auth), "add", ":0", "MIT-MAGIC-COOKIE-1", cookie],
               check=True, timeout=5, env=env)
        r, w = os.pipe()
        display_log = args.out / "native-xvfb.log"
        with display_log.open("w") as xlog:
            try:
                xvfb = sp.Popen([
                    "Xvfb", "-displayfd", str(w), "-screen", "0", f"{physical[0]}x{physical[1]}x24",
                    "-nolisten", "tcp", "-auth", str(auth), "-noreset",
                ], env=env, stderr=xlog, stdout=xlog, pass_fds=(w,))
            except BaseException:
                os.close(r)
                raise
            finally:
                os.close(w)
            try:
                try:
                    if not select.select([r], [], [], 8)[0]:
                        raise RuntimeError(f"Private Xvfb not ready; see {display_log}")
                    chosen = os.read(r, 32).decode().strip()
                    if not chosen.isascii() or not chosen.isdecimal():
                        raise RuntimeError(f"Invalid private Xvfb display number; see {display_log}")
                finally:
                    os.close(r)
                display = ":" + chosen
                sp.run(["xauth", "-q", "-f", str(auth), "add", display, "MIT-MAGIC-COOKIE-1", cookie],
                       check=True, timeout=5, env=env)
                env.update({
                    "DISPLAY": display, "XAUTHORITY": str(auth), "HOME": str(stage / "home"),
                    "XDG_RUNTIME_DIR": str(stage / "runtime"), "XDG_CONFIG_HOME": str(stage / "config"),
                    "XDG_DATA_HOME": str(stage / "data"), "XDG_CACHE_HOME": str(stage / "cache"),
                    "WINIT_X11_SCALE_FACTOR": str(args.scale), "LIBGL_ALWAYS_SOFTWARE": "1",
                    "VEYRA_TEST_XVFB": "1", "VEYRA_CAPTURE_SIZE": f"{logical[0]}x{logical[1]}",
                    "VEYRA_SESSION_THEME_FILE": str(stage / "appearance"), "VEYRA_DESKTOP_TRACE": "1",
                })
                if getattr(args, "file_rim_v41", False):
                    env["VEYRA_FILE_MENU_RIM_V41"] = "1"
                capture_on_display(args, env, binary, logical, physical)
            finally:
                stop(xvfb)


def capture_on_display(args, env, binary, logical, physical, stage=None):
    # Some wide Xvfb windows clamp the pointer at x=1279. The 2× capture
    # therefore uses deterministic fixture opening, not synthetic hit claims.
    if args.surface == "spotlight" and stage is None:
        capture_on_display(args, env, binary, logical, physical, "base")
        capture_on_display(args, {**env, "VEYRA_CAPTURE_OPEN": "spotlight-empty"}, binary, logical, physical, "empty")
        capture_on_display(args, {**env, "VEYRA_CAPTURE_OPEN": "spotlight-filled"}, binary, logical, physical, "populated")
        return
    if args.surface == "notifications" and stage is None:
        capture_on_display(args, env, binary, logical, physical, "base")
        for name, fixture in (("collapsed", "default"), ("expanded", "expanded"), ("cleared", "cleared")):
            capture_on_display(args, {**env, "VEYRA_CAPTURE_OPEN": f"notifications-{fixture}"},
                               binary, logical, physical, name)
        return
    if args.surface == "banner" and stage is None:
        capture_on_display(args, env, binary, logical, physical, "base")
        capture_on_display(args, {**env, "VEYRA_CAPTURE_OPEN": "notification-banner"},
                           binary, logical, physical, "banner")
        return
    if args.surface == "file-menu" and stage is None:
        for stage_name, fixture in (("base", "file-menu-base"), ("open", "file-menu"),
                                    ("hover", "file-menu-hover")):
            capture_on_display(args, {**env, "VEYRA_CAPTURE_OPEN": fixture}, binary,
                               logical, physical, stage_name)
        return
    if args.surface.startswith("app-menu-") and stage is None:
        for stage_name, fixture in (
            ("base", "app-menu-base"), ("open", args.surface), ("hover", args.surface + "-hover"),
        ):
            capture_on_display(args, {**env, "VEYRA_CAPTURE_OPEN": fixture}, binary,
                               logical, physical, stage_name)
        return
    trace_surface = (args.surface.removeprefix("app-menu-") + " menu"
                     if args.surface.startswith("app-menu-")
                     else {"banner": "notification banner", "file-menu": "file menu"}.get(args.surface, args.surface))
    anchor_surface = "notifications" if args.surface == "banner" else trace_surface
    if args.scale == 2 and stage is None:
        capture_on_display(args, env, binary, logical, physical, "base")
        capture_on_display(args, {**env, "VEYRA_CAPTURE_OPEN": "1"}, binary, logical, physical, "open")
        return
    logfile = args.out / (f"native-{stage}.log" if stage else "native.log")
    with logfile.open("w") as err:
        proc = sp.Popen([str(binary), "--desktop"], cwd=ROOT, env=env,
                        text=True, stdout=sp.PIPE, stderr=err)
        pointer = None
        try:
            sock = await_socket(proc)
            trace = wait_log(proc, logfile, "visual capture logical=")
            match = GEOMETRY.search(trace)
            if match is None:
                raise RuntimeError(f"Malformed capture trace:\n{trace}")
            lw, lh, pw, ph, scale, theme = match.groups()
            actual = ((int(lw), int(lh)), (int(pw), int(ph)), float(scale), theme)
            expected = (logical, physical, float(args.scale), args.theme)
            if actual != expected:
                raise RuntimeError(f"Actual render geometry {actual} differs from requested {expected}; refusing to resize")
            trace = wait_log(proc, logfile, f"desktop {anchor_surface} anchor")
            match = re.search(rf"desktop {anchor_surface} anchor (\d+),(\d+)", trace)
            if match is None:
                raise RuntimeError(f"No reachable {args.surface} trigger")
            x, y = map(int, match.groups())
            # Pointer helper's XOpenDisplay(None) uses this process environment.
            # Limit the change to our helper and restore it immediately.
            for_display = {key: os.environ.get(key) for key in ("DISPLAY", "XAUTHORITY")}
            try:
                for key in for_display:
                    os.environ[key] = env[key]
                pointer = Pointer()
            finally:
                for key, value in for_display.items():
                    if value is None:
                        os.environ.pop(key, None)
                    else:
                        os.environ[key] = value
            verify_root_geometry(pointer, physical)
            wait_log(proc, logfile, "visual fixture stable")
            pointer.focus_outer()
            move_pointer(pointer, 5 * args.scale, 5 * args.scale)
            time.sleep(.18)
            base = args.out / "native-base.png"
            opened = args.out / (f"native-{stage}.png" if stage else "native-open.png")
            if stage in (None, "base"):
                snapshot(env, physical, base)
            if stage is None:
                move_pointer(pointer, x * args.scale, y * args.scale)
                pointer.button(1)
                pointer.button(0)
                wait_log(proc, logfile, "desktop control menu open=true")
            elif stage != "base":
                wait_log(proc, logfile, f"visual fixture {trace_surface} forced open")
            if stage != "base":
                wait_log(proc, logfile, f"desktop {trace_surface} glass gpu active")
                move_pointer(pointer, 5 * args.scale, 5 * args.scale)
                time.sleep(.18)
                snapshot(env, physical, opened)
                if base.read_bytes() == opened.read_bytes():
                    raise RuntimeError("Panel opened but captured frame did not change")
            if stage is None:
                pointer.key("Escape")
                wait_log(proc, logfile, "desktop control menu open=false")
        finally:
            if pointer is not None:
                pointer.close()
            stop(proc)
        if sock.exists():
            raise RuntimeError("Fixture compositor did not clean up its isolated socket")
    if stage in ("base", "empty", "collapsed", "expanded"):
        return
    metadata = {
        "opening_method": ("debug fixture (fixed search sample)" if args.surface == "spotlight"
                           else "debug fixture (fixed notification history)" if args.surface == "notifications"
                           else "debug fixture (isolated demo banner)" if args.surface == "banner"
                           else "debug fixture (Files title and fixed hover state)" if args.surface == "file-menu"
                           else "debug fixture (Xvfb pointer constraint at 2x)" if stage
                           else "real X11 input click + Escape"),
        "logical_width": actual[0][0], "logical_height": actual[0][1],
        "physical_width": actual[1][0], "physical_height": actual[1][1],
        "scale": args.scale, "theme": theme, "gpu_active": True,
        "fixture": "software EGL; frozen clock; 74% fixture battery; no host power or network reads",
        f"{args.surface}_anchor_logical": [x, y],
    }
    (args.out / "native-metadata.json").write_text(json.dumps(metadata, indent=2) + "\n")
    print(json.dumps(metadata))


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--surface", choices=["control", "spotlight", "notifications", "banner", "file-menu"]
                     + ["app-menu-" + m for m in ("system", "app", "file", "view", "go", "window", "help")],
                     default="control")
    cli.add_argument("--file-rim-v41", action="store_true",
                     help="capture the original V41 File rim for A/B comparison")
    cli.add_argument("--theme", choices=["light", "dark"], required=True)
    cli.add_argument("--width", type=int, required=True)
    cli.add_argument("--height", type=int, required=True)
    cli.add_argument("--scale", type=int, choices=[1, 2], required=True)
    cli.add_argument("--out", type=Path, required=True)
    args = cli.parse_args()
    if args.file_rim_v41 and args.surface != "file-menu" and not args.surface.startswith("app-menu-"):
        cli.error("--file-rim-v41 requires a left top-bar menu")
    run(args)


if __name__ == "__main__":
    main()
