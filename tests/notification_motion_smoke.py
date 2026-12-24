#!/usr/bin/env python3
"""Sample native Xvfb frames of Veyra notification entrances and moving hits."""
import ctypes as c
import os
from pathlib import Path
import re
import subprocess as p
import tempfile
import time

from desktop_smoke import NOTES, wait_log
from nested_smoke import Pointer, await_socket, live
from notification_banner_smoke import BANNER, CENTER, FOOTER_BUTTON, PARK, prepare

ROOT = Path(__file__).resolve().parents[1]
MOTION = re.compile(r"notification motion frame kind=(center|banner) x=(-?\d+) blur=(\d+)")
CLOCK = re.compile(r"desktop notifications anchor (\d+),(\d+)")
CENTER_TOKEN = (663, 169, 332, 23)
BANNER_TOKEN = (663, 64, 65, 18)
BANNER_REST_X = 665
MOVING_ONLY_HIT = (986, 73)  # settled card ends at x=982
MOVING_DISMISS = (676, 49)  # outside settled ×, over real Notes close
NOTES_ORIGIN = (657, 25)
SHOT_ROI = {"center": (580, 35, 420, 418), "banner": (638, 35, 362, 75)}
STEADY_ROI = {"center": (580, 35, 420, 245), "banner": SHOT_ROI["banner"]}
TIMEOUT = "desktop notification banner action timeout"
OPEN_FROM_BANNER = "desktop notification banner action open-center"
HOVER_ENTERED = "desktop notification banner hover=true"


class XImage(c.Structure):
    # Linux XImage prefix, sufficient to read the Xvfb ZPixmap rows.
    _fields_ = [
        ("width", c.c_int), ("height", c.c_int), ("xoffset", c.c_int), ("format", c.c_int),
        ("data", c.c_void_p), ("byte_order", c.c_int), ("bitmap_unit", c.c_int),
        ("bitmap_bit_order", c.c_int), ("bitmap_pad", c.c_int), ("depth", c.c_int),
        ("bytes_per_line", c.c_int), ("bits_per_pixel", c.c_int),
        ("red_mask", c.c_ulong), ("green_mask", c.c_ulong), ("blue_mask", c.c_ulong),
    ]


class FrameProbe:
    """Small synchronous XGetImage readback, no FFmpeg process per sample."""

    def __init__(self, pointer):
        self.pointer = pointer
        self.lib = pointer.lib
        self.root = self.lib.XDefaultRootWindow(pointer.d)
        self.lib.XGetImage.argtypes = [
            c.c_void_p, c.c_ulong, c.c_int, c.c_int, c.c_uint, c.c_uint, c.c_ulong, c.c_int,
        ]
        self.lib.XGetImage.restype = c.POINTER(XImage)
        self.lib.XDestroyImage.argtypes = [c.POINTER(XImage)]
        self.lib.XDestroyImage.restype = c.c_int

    def read(self, roi):
        x, y, w, h = roi
        image = self.lib.XGetImage(
            self.pointer.d, self.root, x, y, w, h, c.c_ulong(-1).value, 2,
        )
        assert image, f"XGetImage could not read {roi}"
        try:
            info = image.contents
            assert (info.width, info.height, info.bits_per_pixel, info.byte_order) == (w, h, 32, 0)
            assert (info.red_mask, info.green_mask, info.blue_mask) == (0xFF0000, 0x00FF00, 0x0000FF)
            stride = info.bytes_per_line
            return stride, c.string_at(info.data, stride * h)
        finally:
            self.lib.XDestroyImage(image)

    def left_green(self, roi):
        x, _, w, h = roi
        row_stride, pixels = self.read(roi)
        count_by_x = [0] * w
        for row in range(h):
            for px in range(w):
                j = row * row_stride + 4 * px
                b, g, r = pixels[j:j + 3]
                if g >= 92 and g - r >= 25 and g - b >= 18:
                    count_by_x[px] += 1
        return next((x + i for i, n in enumerate(count_by_x) if n >= 4), None)


def dump_frames(kind, saved):
    dest = os.environ.get("VEYRA_MOTION_EVIDENCE")
    if not dest:
        return
    _, _, w, h = SHOT_ROI[kind]
    for name, (stride, pixels) in saved.items():
        assert stride == w * 4
        p.run([
            "ffmpeg", "-nostdin", "-v", "error", "-f", "rawvideo",
            "-video_size", f"{w}x{h}", "-pixel_format", "bgr0", "-i", "pipe:0",
            "-frames:v", "1", "-threads", "1", str(Path(dest) / f"{kind}-{name}.png"),
        ], input=pixels, check=True, timeout=10)


def fast_click(ptr, point=None):
    if point is not None:
        ptr.test.XTestFakeMotionEvent(ptr.d, -1, *point, 0)
    ptr.test.XTestFakeButtonEvent(ptr.d, 1, 1, 0)
    ptr.test.XTestFakeButtonEvent(ptr.d, 1, 0, 0)
    ptr.lib.XFlush(ptr.d)


def frames(trace, kind):
    return [(int(x), int(blur)) for k, x, blur in MOTION.findall(trace) if k == kind]


def measure_entrance(ptr, probe, proc, log, point, kind, roi, expect_open):
    ptr.move(*point)
    initial = log.read_text()
    assert probe.left_green(roi) is None, f"{kind}: green target was already visible"
    t0 = time.monotonic()
    fast_click(ptr)
    samples = []
    saves = {}
    capture = bool(os.environ.get("VEYRA_MOTION_EVIDENCE"))
    while time.monotonic() - t0 < .69:
        now = time.monotonic() - t0
        left = probe.left_green(roi)
        if left is not None:
            samples.append((now, left))
            if capture:
                if "first-visible" not in saves:
                    saves["first-visible"] = probe.read(SHOT_ROI[kind])
                elif "mid" not in saves and 0 < left - 665 < (samples[0][1] - 665) * 0.67:
                    saves["mid"] = probe.read(SHOT_ROI[kind])
        time.sleep(.007)
    trace = wait_log(proc, log, expect_open, initial.count(expect_open) + 1)[len(initial):]
    submitted = frames(trace, kind)
    px = [x for _, x in samples]
    span = 5 if kind == "center" else 2
    assert len(submitted) >= 3, (kind, "too few submitted frames", submitted)
    assert submitted[0][0] > span and submitted[-1][0] == 0, (kind, "did not reach rest", submitted)
    assert all(a[0] >= b[0] for a, b in zip(submitted, submitted[1:])), (kind, "nonmonotonic draw", submitted)
    assert len(set(px)) >= 3 and max(px) - px[-1] > span, (kind, "no real moving frames", px)
    assert all(a + 1 >= b for a, b in zip(px, px[1:])), (kind, "nonmonotonic framebuffer", px)
    assert len(px) >= 5 and len(set(px[-5:])) == 1, (kind, "framebuffer did not settle", px)
    if kind == "center":
        alpha = [b for _, b in submitted]
        assert alpha[0] < alpha[-1] == 255 and all(a <= b for a, b in zip(alpha, alpha[1:])), submitted
    else:
        assert all(blur == 0 for _, blur in submitted), ("banner unexpectedly faded regional blur", submitted)
    stable = probe.read(STEADY_ROI[kind])
    submits = log.read_text().count("dock perf interval_us=")
    assert submits > 0, "missing actual frame submit trace"
    time.sleep(.15)
    assert probe.read(STEADY_ROI[kind]) == stable, (kind, "settled pixels changed")
    assert log.read_text().count("dock perf interval_us=") == submits, (
        kind, "compositor submitted frames while settled and idle"
    )
    if capture:
        saves["settled"] = probe.read(SHOT_ROI[kind])
        dump_frames(kind, saves)
    print(f"{kind}: submitted forward offsets {[x for x, _ in submitted]}; "
          f"visible positions {list(dict.fromkeys(px))}; idle submits 0/150ms", flush=True)
    return t0


def production(ptr, probe, proc, log, clock):
    measure_entrance(ptr, probe, proc, log, clock, "center", CENTER_TOKEN, CENTER + "true")
    before = log.read_text()
    started = measure_entrance(
        ptr, probe, proc, log, FOOTER_BUTTON, "banner", BANNER_TOKEN, BANNER + "true",
    )
    assert probe.left_green(BANNER_TOKEN) == BANNER_REST_X, "banner final icon shifted"
    assert HOVER_ENTERED not in log.read_text()[len(before):], "pointer unexpectedly hovered banner"
    deadline = started + 11.0
    while time.monotonic() < deadline:
        live(proc, log)
        if log.read_text().count(TIMEOUT) > before.count(TIMEOUT):
            break
        time.sleep(.04)
    else:
        raise AssertionError("unhovered animated banner never expired")
    elapsed = time.monotonic() - started
    assert 8.28 <= elapsed <= 10.8, f"normal Xvfb expiry wrong: {elapsed:.2f}s"
    wait_log(proc, log, BANNER + "false", before.count(BANNER + "false") + 1)
    print(f"banner: timeout at {elapsed:.3f}s from activation during production animation", flush=True)


def slow_moving_hit(ptr, probe, proc, log, clock, note_pid):
    def wait_center_settle(before):
        wait_log(proc, log, CENTER + "true", before.count(CENTER + "true") + 1)
        token = "notification motion frame kind=center x=0 blur=255"
        wait_log(proc, log, token, before.count(token) + 1)

    def hit_at_visual_offset(target, minimum):
        ptr.move(*FOOTER_BUTTON)
        before = log.read_text()
        fast_click(ptr)
        deadline = time.monotonic() + .85
        while time.monotonic() < deadline:
            x = probe.left_green(BANNER_TOKEN)
            if x is not None and x - BANNER_REST_X >= minimum:
                fast_click(ptr, target)
                return before, x - BANNER_REST_X
            time.sleep(.006)
        raise AssertionError("missed visible moving-only card hit; expected isolated slow fixture")

    start = log.read_text()
    ptr.click(*clock)
    wait_center_settle(start)
    before, body_dx = hit_at_visual_offset(MOVING_ONLY_HIT, 8)
    wait_log(proc, log, OPEN_FROM_BANNER, before.count(OPEN_FROM_BANNER) + 1)
    wait_log(proc, log, BANNER + "false", before.count(BANNER + "false") + 1)
    wait_center_settle(before)

    before, dismiss_dx = hit_at_visual_offset(MOVING_DISMISS, 11)
    close = "desktop notification banner action close"
    trace = wait_log(proc, log, close, before.count(close) + 1)
    wait_log(proc, log, BANNER + "false", before.count(BANNER + "false") + 1)
    note_exit = f"desktop child exit pid={note_pid} "
    assert note_exit not in trace, "moving × click reached the real underlying Notes window"
    assert (log.read_text().count(CENTER + "true") == before.count(CENTER + "true")), (
        "moving × was misinterpreted as a body click"
    )
    # It is genuinely a live close control under the translated ×.
    ptr.click(*MOVING_DISMISS)
    wait_log(proc, log, note_exit)
    print(f"banner: moving-only body x={MOVING_ONLY_HIT[0]} accepted at dx={body_dx}, "
          f"translated × accepted at dx={dismiss_dx}; no click-through to live Notes", flush=True)


def warm_layers(ptr, proc, log, clock):
    # Mesa software runs can compile a shader on the first draw. Warm both
    # paths so that the production assertion measures presentation frames.
    ptr.click(*clock)
    wait_log(proc, log, CENTER + "true")
    wait_log(proc, log, "notification motion frame kind=center x=0 blur=255")
    ptr.click(*FOOTER_BUTTON)
    wait_log(proc, log, "notification motion frame kind=banner x=0 blur=0")
    ptr.move(711, 71)
    wait_log(proc, log, HOVER_ENTERED)
    ptr.click(659, 49)
    wait_log(proc, log, BANNER + "false")


def run_case(stage, slow):
    env = prepare(stage, True)
    env.update(VEYRA_TEST_XVFB="1", VEYRA_NOTIFICATION_MOTION_TRACE="1", VEYRA_PERF_TRACE="1")
    if slow:
        env["VEYRA_NOTIFICATION_MOTION_TEST_SLOW"] = "1"
    log = stage / "motion.log"
    with log.open("w") as out:
        proc = p.Popen(
            [ROOT / "target/debug/veyra-compositor", "--desktop"], cwd=ROOT,
            env=env, stdout=p.PIPE, stderr=out, text=True,
        )
        ptr = None
        try:
            socket = await_socket(proc)
            wait_log(proc, log, "desktop frame ready 1000x670")
            ptr = Pointer()
            ptr.focus_outer()
            ptr.click(*NOTES)
            trace = wait_log(proc, log, "client surface mapped 475x340")
            pid = int(re.findall(r"dock launch local\.veyra\.Notes pid=(\d+)", trace)[-1])
            dx, dy = (NOTES_ORIGIN[0] - 30, NOTES_ORIGIN[1] - 34)
            ptr.move(112, 62)
            ptr.hold_key("Alt_L", 1)
            ptr.button(1)
            for step in range(1, 6):
                ptr.move(112 + round(dx * step / 5), 62 + round(dy * step / 5))
            ptr.button(0)
            ptr.hold_key("Alt_L", 0)
            wait_log(proc, log, f"interactive move finished {NOTES_ORIGIN[0]},{NOTES_ORIGIN[1]}")
            ptr.move(*PARK)
            trace = wait_log(proc, log, "desktop notifications anchor")
            clock = tuple(map(int, CLOCK.findall(trace)[-1]))
            probe = FrameProbe(ptr)
            warm_layers(ptr, proc, log, clock)
            if slow:
                slow_moving_hit(ptr, probe, proc, log, clock, pid)
            else:
                production(ptr, probe, proc, log, clock)
            proc.terminate()
            assert proc.wait(timeout=5) == 0
            assert not socket.parent.exists()
        except Exception as failure:
            raise AssertionError(f"{failure}\nMotion trace:\n{log.read_text()}") from failure
        finally:
            if ptr is not None:
                ptr.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)


def main():
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "run only in isolated Xvfb"
    assert (ROOT / "target/debug/veyra-compositor").is_file(), "build Veyra first"
    for slow in (False, True):
        with tempfile.TemporaryDirectory(prefix="veyra-notification-motion-") as folder:
            run_case(Path(folder), slow)
    print("PASS: native Notification Center and banner motion, unchanged expiry, moving hit isolation")


if __name__ == "__main__":
    main()
