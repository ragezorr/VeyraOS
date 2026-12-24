#!/usr/bin/env python3
"""Exercise real yellow/green controls, Dock restore and retained state in Xvfb."""

import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_batch_copy_smoke import DESKTOP, exact_file, prepare_batch, row
from file_copy_progress_window_smoke import BATCH, BYTES, MAPPED, NAMES, PLACED, STOP, STOP_REQUEST, wait_fast
from file_menu_smoke import ROOT, prepare
from nested_smoke import Pointer, live
from notes_smoke import chord, keys, wait_text_files
from notification_banner_smoke import snapshot_if_requested
from notification_motion_smoke import FrameProbe, fast_click
from settings_smoke import read_screen

APPS = {
    "files": ("Files", (454, 635), (708, 413)),
    "notes": ("Notes", (500, 635), (475, 340)),
    "settings": ("Settings", (545, 635), (764, 590)),
}
CLOSE, MINIMIZE, MAXIMIZE = (19, 26), (42, 26), (65, 26)
ORIGIN, MOVED = (30, 34), (67, 57)
PARK = (981, 390)
BAR_HEIGHT = 25
DOCK_TOP = 609  # 1000×670, 57px settled tray plus 4px bottom inset.
DOCK_GAP = 6
NOTE = "retained"
STATE = re.compile(
    r"window state (minimized|restored|maximized|unmaximized) app=(\S+) "
    r"at=(-?\d+),(-?\d+) size=(\d+)x(\d+)"
)
MOTION = re.compile(
    r"window motion frame kind=(minimize|restore|resize) "
    r"x=(-?\d+) y=(-?\d+) w=(\d+) h=(\d+) alpha=([0-9.]+)"
)
THUMB = re.compile(
    r"window dock thumbnail app=(\S+) at=(-?\d+),(-?\d+) size=(\d+)x(\d+)"
)


def plus(first, second):
    return tuple(a + b for a, b in zip(first, second))


def wait_for(compositor, log, predicate, complaint, timeout=5.):
    start = time.monotonic()
    while time.monotonic() - start < timeout:
        live(compositor, log)
        if result := predicate():
            return result
        time.sleep(.01)
    raise AssertionError(f"{complaint}:\n{log.read_text()}")


def wait_first_frame(proc, log):
    # Warm-up can take >4s on cold software Mesa, especially at HiDPI.
    # Wait for the actual presented frame; leave action-frame timeouts alone.
    def ready():
        text = log.read_text()
        return text if "desktop frame ready 1000x670" in text else None
    return wait_for(proc, log, ready, "no presented first frame in the private window", timeout=30)


def red_lamp(probe, window, center=CLOSE):
    x, y = plus(window[:2], center)
    _, pixels = probe.read((x - 3, y - 3, 6, 6))
    colors = zip(pixels[0::4], pixels[1::4], pixels[2::4])
    return sum(r > 150 and r > g + 33 and r > b + 33 for b, g, r in colors) >= 10


def dock_restore_point(log, app_id, fallback):
    matches = [m for m in THUMB.finditer(log.read_text()) if m[1] == app_id]
    if matches:
        x, y, w, h = map(int, matches[-1].groups()[1:])
        return x + w // 2, y + h // 2
    return fallback


def drag(pointer):
    start = plus(ORIGIN, (120, 25))
    shift = tuple(b - a for a, b in zip(ORIGIN, MOVED))
    pointer.move(*start)
    pointer.hold_key("Alt_L", 1)
    try:
        pointer.button(1)
        pointer.move(*plus(start, shift))
        pointer.button(0)
    finally:
        pointer.hold_key("Alt_L", 0)


def exercise(stage, name, theme, reduced, out):
    app, dock_icon, size = APPS[name]
    app_id = f"local.veyra.{app}"
    env = prepare(stage, theme)
    env.update(VEYRA_WINDOW_MOTION_TRACE="1", VEYRA_NOTES_TRACE="1", VEYRA_SETTINGS_TRACE="1",
               VEYRA_SETTINGS_PAGE="appearance")
    if reduced:
        env["VEYRA_REDUCE_MOTION"] = "1"
    log = stage / "server.log"
    with log.open("w") as server:
        proc = subprocess.Popen(
            [ROOT / "target/debug/veyra-compositor", "--desktop"], cwd=ROOT, env=env,
            stdout=server, stderr=server, text=True,
        )
        pointer = None
        try:
            startup = wait_first_frame(proc, log)
            socket = Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$", startup, re.M)[1])
            assert socket.is_socket()
            pointer = Pointer()
            pointer.focus_outer()
            pointer.move(*PARK)
            probe = FrameProbe(pointer)
            normal = (*MOVED, *size)
            body = (*plus(MOVED, (150, 92)), 280, 95)
            exposed = (210, 280, 32, 22)
            wallpaper = probe.read(exposed)
            gap_probe = (490, DOCK_TOP - DOCK_GAP - 1, 20, DOCK_GAP + 1)
            gap_stride, gap_base = probe.read(gap_probe)
            top_probe = (490, BAR_HEIGHT - 1, 20, 2)
            top_stride, top_base = probe.read(top_probe)
            side_probes = ((0, 280, 1, 16), (999, 280, 1, 16))
            sides_base = tuple(probe.read(area) for area in side_probes)
            launch = f"dock launch {app_id} pid="
            pointer.click(*dock_icon)
            trace = wait_log(proc, log, f"client surface mapped {size[0]}x{size[1]}")
            pids = lambda text: re.findall(re.escape(launch) + r"(\d+)", text)
            assert len(pids(trace)) == 1, trace
            pid = int(pids(trace)[0])
            assert Path(f"/proc/{pid}").exists(), f"launch reported dead PID {pid}"
            wait_for(proc, log, lambda: red_lamp(probe, (*ORIGIN, *size)), "no active lamp")
            drag(pointer)
            wait_log(proc, log, f"interactive move finished {MOVED[0]},{MOVED[1]}")
            wait_for(proc, log, lambda: red_lamp(probe, normal), "drag rendered at wrong location")

            # Seed real app state to distinguish retained windows from relaunch.
            if name == "notes":
                pointer.click(*plus(MOVED, (200, 140)))
                chord(pointer, "a")
                keys(pointer, NOTE)
                assert not any(path.is_file() for path in (stage / "data").rglob("*"))
            elif name == "files":
                chord(pointer, "2")
                wait_log(proc, log, "view=list")
                pointer.click(*plus(MOVED, (280, 144)))
                wait_log(proc, log, "files selection count=1")
            elif name == "settings":
                pointer.key("1" if theme == "light" else "2")
                appearance = stage / "appearance"
                wait_for(proc, log, lambda: appearance.is_file() and
                         appearance.read_text().strip() == theme, "theme not persisted")
            pointer.move(*PARK)
            before_body = probe.read(body)
            if out:
                snapshot_if_requested(out, "before", read_screen(draw_mouse=False))

            def event(control, point, motion=None):
                offset = len(log.read_text())
                fast_click(pointer, point)
                match = wait_for(
                    proc, log,
                    lambda: next((m for m in STATE.finditer(log.read_text()[offset:])
                                  if m[1] == control and m[2] == app_id), None),
                    f"no native {control} state for {app_id}",
                )
                rect = tuple(map(int, match.groups()[2:]))
                if motion is not None and not reduced:
                    marker = f"window motion settled kind={motion}"
                    wait_for(proc, log, lambda: marker in log.read_text()[offset:],
                             f"no terminal {motion} motion")
                    frames = [tuple(map(int, frame[1:5]))
                              for frame in MOTION.findall(log.read_text()[offset:]) if frame[0] == motion]
                    assert len(set(frames)) >= 2, f"{motion} didn't present distinct interpolated bounds: {frames}"
                    widths = [frame[2] for frame in frames]
                    correct = sorted(widths, reverse=control in ("minimized", "unmaximized"))
                    assert widths == correct and widths[-1] != widths[0], (control, widths)
                    if control != "minimized":
                        # The final animation frame can be skipped by the
                        # refresh cadence; settled actual geometry is checked
                        # on the captured pixels below, not an exact frame tick.
                        distance = lambda frame: sum(abs(a - b) for a, b in zip(frame, rect))
                        assert distance(frames[-1]) < distance(frames[0]), (control, frames, rect)
                if reduced:
                    assert not MOTION.search(log.read_text()[offset:]), "reduced motion rendered animation"
                return rect

            zoom = event("maximized", plus(normal[:2], MAXIMIZE), "resize")
            assert zoom == (0, BAR_HEIGHT, 1000, DOCK_TOP - DOCK_GAP - BAR_HEIGHT), zoom
            pointer.move(*PARK)
            wait_for(proc, log, lambda: red_lamp(probe, zoom), "maximized geometry not drawn")

            def gap_is_clear():
                stride, painted = probe.read(gap_probe)
                return (stride == gap_stride and painted[:stride] != gap_base[:stride]
                        and painted[stride:] == gap_base[stride:])

            wait_for(proc, log, gap_is_clear, "maximized window did not leave six clear Dock rows")

            def filled_edges():
                stride, painted = probe.read(top_probe)
                return (stride == top_stride and painted[:stride] == top_base[:stride]
                        and painted[stride:] != top_base[stride:]
                        and all(probe.read(area) != before
                                for area, before in zip(side_probes, sides_base)))

            wait_for(proc, log, filled_edges, "top workspace row or outer side columns were not filled")
            if out:
                snapshot_if_requested(out, "maximized", read_screen(draw_mouse=False))

            minim = event("minimized", plus(zoom[:2], MINIMIZE), "minimize")
            assert minim == zoom, (minim, zoom)
            pointer.move(*PARK)
            wait_for(proc, log, lambda: probe.read(exposed) == wallpaper, "minimized window is still painted")
            # Provoke the former red close hit and a real keyboard event. A
            # hidden surface may remain mapped, but must not receive either.
            fast_click(pointer, plus(zoom[:2], CLOSE))
            if name == "notes":
                pointer.key("x")
                chord(pointer, "s")
                assert not any(path.is_file() for path in (stage / "data").rglob("*")), "hidden Notes handled Save"
            elif name == "files":
                chord(pointer, "1")
                assert "view=grid" not in log.read_text(), "hidden Files handled key"
            else:
                pointer.key("2" if theme == "light" else "1")
                assert appearance.read_text().strip() == theme, "hidden Settings handled key"
            assert Path(f"/proc/{pid}").exists(), "hidden red button received click"

            dock_point = dock_restore_point(log, app_id, dock_icon)
            if out:
                snapshot_if_requested(out, "minimized", read_screen(draw_mouse=False))
            restored = event("restored", dock_point, "restore")
            assert restored == zoom, (restored, zoom)
            pointer.move(*PARK)
            wait_for(proc, log, lambda: red_lamp(probe, zoom), "restored max geometry/focus not rendered")

            unzoom = event("unmaximized", plus(zoom[:2], MAXIMIZE), "resize")
            assert unzoom == normal, (unzoom, normal)
            pointer.move(*PARK)
            wait_for(proc, log, lambda: red_lamp(probe, normal), "normal geometry/focus not rendered")
            wait_for(proc, log, lambda: probe.read(body) == before_body, "window contents/selection changed")
            trace = log.read_text()
            assert pids(trace) == [str(pid)] and Path(f"/proc/{pid}").exists(), trace
            if out:
                snapshot_if_requested(out, "restored", read_screen(draw_mouse=False))

            # A Dock click must restore real input focus to the retained instance.
            if name == "notes":
                chord(pointer, "s")
                wait_text_files(stage / "data", NOTE)
            elif name == "files":
                chord(pointer, "1")
                wait_log(proc, log, "view=grid")
            else:
                other = "dark" if theme == "light" else "light"
                pointer.key("2" if other == "dark" else "1")
                wait_for(proc, log, lambda: appearance.read_text().strip() == other,
                         "restored Settings did not get keyboard focus")

            fast_click(pointer, plus(normal[:2], CLOSE))
            wait_log(proc, log, f"desktop child exit pid={pid} ")
            print(f"PASS {theme}/{name} motion={'reduced' if reduced else 'normal'}: "
                  f"{normal} -> {zoom} -> Dock -> {restored} -> {unzoom}; "
                  f"top and sides filled, {DOCK_GAP}px Dock gap, same pid={pid}, retained content and focus", flush=True)
            proc.terminate()
            assert proc.wait(timeout=5) == 0 and not socket.parent.exists()
        finally:
            if pointer:
                pointer.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)
            if out:
                (out / "server.log").write_text(log.read_text())


def fast_chord(pointer, key):
    for name, down in (("Control_L", 1), (key, 1), (key, 0), ("Control_L", 0)):
        code = pointer.lib.XKeysymToKeycode(
            pointer.d, pointer.lib.XStringToKeysym(name.encode())
        )
        assert code
        pointer.test.XTestFakeKeyEvent(pointer.d, code, down, 0)
    pointer.lib.XFlush(pointer.d)


def exercise_progress(stage, theme, out):
    """Owned real copy toplevel disappears with its parent, not with the worker."""
    fixture, env = prepare_batch(stage, theme)
    for name in NAMES[:2]:
        with (fixture / name).open("wb") as f:
            f.truncate(BYTES)
    expected = {name: exact_file(fixture / name) for name in NAMES}
    env.update(VEYRA_WINDOW_MOTION_TRACE="1", VEYRA_REDUCE_MOTION="1")
    log = stage / "server.log"
    with log.open("w") as server:
        proc = subprocess.Popen(
            [ROOT / "target/debug/veyra-compositor", "--desktop"], cwd=ROOT, env=env,
            stdout=server, stderr=server, text=True,
        )
        pointer = None
        try:
            startup = wait_first_frame(proc, log)
            socket = Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$", startup, re.M)[1])
            assert socket.is_socket()
            pointer = Pointer()
            pointer.focus_outer()
            pointer.move(*PARK)
            probe = FrameProbe(pointer)
            full_stride, wallpaper = probe.read((0, 0, 1000, 670))
            app_id = "local.veyra.Files"
            pointer.click(*APPS["files"][1])
            wait_log(proc, log, "client surface mapped 708x413")
            launch = re.compile(r"dock launch local\.veyra\.Files pid=(\d+)")
            assert len(launch.findall(log.read_text())) == 1
            chord(pointer, "2")
            wait_log(proc, log, "view=list")
            pointer.click(*row(4))
            wait_log(proc, log, "files selection count=1")
            pointer.hold_key("Shift_L", 1)
            try:
                pointer.click(*row(6))
            finally:
                pointer.hold_key("Shift_L", 0)
            wait_log(proc, log, "files selection count=3")
            chord(pointer, "c")
            wait_log(proc, log, "files clipboard status=batch-copied count=3")
            pointer.click(*DESKTOP)
            wait_log(proc, log, "nav depth=1")
            offset = len(log.read_text())
            copy_trace = lambda: log.read_text()[offset:]
            fast_chord(pointer, "v")

            def painted_child():
                trace = copy_trace()
                assert BATCH not in trace, "copy finished before visibility test"
                if MAPPED not in trace or not (placed := PLACED.search(trace)):
                    return None
                x, y = map(int, placed.groups()[:2])
                assert placed[3] == "true", "copy child stole keyboard focus from Files"
                return (x, y) if red_lamp(probe, (x, y), (16, 16)) else None

            x, y = wait_fast(painted_child, "actual painted copy child not seen")
            roi = (x + 8, y + 8, 24, 16)
            px, py, width, height = roi
            baseline = b"".join(
                wallpaper[line * full_stride + 4 * px:line * full_stride + 4 * (px + width)]
                for line in range(py, py + height)
            )
            assert probe.read(roi)[1] != baseline
            fast_click(pointer, plus(ORIGIN, MINIMIZE))

            def both_gone():
                trace = copy_trace()
                assert BATCH not in trace, "copy finished before both surfaces hid"
                if "window state minimized app=local.veyra.Files " in trace and probe.read(roi)[1] == baseline:
                    return not red_lamp(probe, ORIGIN)

            wait_fast(both_gone, "copy child visible or parent hit while Files minimized")
            # If accessories were omitted only from painting, a ghost hit could
            # still stop the queue. Exercise the old Stop coordinates for real.
            fast_click(pointer, (x + STOP[0], y + STOP[1]))
            status = wait_log(proc, log, BATCH + " copied=3 failed=0")
            assert STOP_REQUEST not in status and probe.read(roi)[1] == baseline
            assert set(path.name for path in (fixture / "Desktop").iterdir()) == set(NAMES)
            for name in NAMES:
                value = exact_file(fixture / "Desktop" / name)
                assert value[0] != expected[name][0]
                assert (value[2], value[-1]) == (expected[name][2], expected[name][-1])
                assert exact_file(fixture / name) == expected[name]
            dock_point = dock_restore_point(log, app_id, APPS["files"][1])
            fast_click(pointer, dock_point)
            status = wait_log(proc, log, "window state restored app=local.veyra.Files ")
            assert len(launch.findall(status)) == 1
            wait_for(proc, log, lambda: red_lamp(probe, ORIGIN),
                     "Files did not return with focus after copy completed")
            assert not red_lamp(probe, (x, y), (16, 16)), "completed copy child reappeared"
            print(f"PASS {theme}/files: real owned copy child hidden while worker active; "
                  "old Stop hit rejected, all three byte digests match, same Files PID", flush=True)
            proc.terminate()
            assert proc.wait(timeout=5) == 0 and not socket.parent.exists()
        finally:
            if pointer:
                pointer.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)
            if out:
                (out / "server.log").write_text(log.read_text())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--theme", choices=("light", "dark"), action="append")
    parser.add_argument("--app", choices=APPS, action="append")
    parser.add_argument("--motion", choices=("normal", "reduced"), action="append")
    parser.add_argument("--progress-child", action="store_true",
                        help="exercise parent minimization during an active owned copy window")
    args = parser.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "only under private 1000×670 Xvfb"
    if args.progress_child:
        for theme in args.theme or ("light", "dark"):
            out = args.out / "progress-child" / theme if args.out else None
            if out:
                out.mkdir(parents=True, exist_ok=False)
            with tempfile.TemporaryDirectory(prefix="veyra-window-child-", dir="/var/tmp") as stage:
                exercise_progress(Path(stage), theme, out)
        return
    for motion in args.motion or ("normal", "reduced"):
        for theme in args.theme or ("light", "dark"):
            for app in args.app or APPS:
                out = args.out / motion / theme / app if args.out else None
                if out:
                    out.mkdir(parents=True, exist_ok=False)
                with tempfile.TemporaryDirectory(prefix="veyra-window-state-") as stage:
                    exercise(Path(stage), app, theme, motion == "reduced", out)


if __name__ == "__main__":
    main()
