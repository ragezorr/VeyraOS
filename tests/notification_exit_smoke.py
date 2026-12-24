#!/usr/bin/env python3
"""Real Xvfb Notification Center exit, re-entry, and pointer isolation."""
import os
from pathlib import Path
import re
import subprocess as p
import tempfile
import time

from desktop_smoke import NOTES, wait_log
from nested_smoke import Pointer, await_socket, live
from notification_banner_smoke import (
    BANNER, BANNER_DISMISS, BANNER_BODY, CARD_ROI, CENTER, BELOW_BANNER,
    FOOTER_BUTTON, PARK, changes, prepare, unchanged_desktop,
)
from notification_motion_smoke import CLOCK, FrameProbe, fast_click
from settings_smoke import read_screen

ROOT = Path(__file__).resolve().parents[1]
EXIT = "notification motion frame kind=center-exit"
SUBMIT = "dock perf interval_us="
NOTES_ORIGIN = (888, 154)
UNDER_CARD_CLOSE = (907, 180)
# Sample the green message badge below Notes' highest traffic-light ink.
CENTER_BADGE = (665, 188, 330, 7)


def frames(text, kind):
    pattern = rf"notification motion frame kind={re.escape(kind)} x=(-?\d+) blur=(\d+)"
    return [(int(x), int(a)) for x, a in re.findall(pattern, text)]


def save_exit_samples(dest, samples):
    if dest is None:
        return
    dest.mkdir(parents=True, exist_ok=False)
    for name, (stride, pixels) in samples.items():
        assert stride == 420 * 4
        p.run(["ffmpeg", "-nostdin", "-v", "error", "-f", "rawvideo",
               "-video_size", "420x420", "-pixel_format", "bgr0", "-i", "pipe:0",
               "-frames:v", "1", "-threads", "1", str(dest / (name + ".png"))],
              input=pixels, check=True, timeout=10)


def fast_key(ptr, name):
    code = ptr.lib.XKeysymToKeycode(ptr.d, ptr.lib.XStringToKeysym(name.encode()))
    assert code, name
    for pressed in (1, 0):
        ptr.test.XTestFakeKeyEvent(ptr.d, code, pressed, 0)
    ptr.lib.XFlush(ptr.d)


def wait_visual(predicate, error):
    end = time.monotonic() + 4.0
    while time.monotonic() < end:
        frame = read_screen(draw_mouse=False)
        if predicate(frame):
            return frame
    raise AssertionError(error)


def wait_count(proc, log, token, previous):
    return wait_log(proc, log, token, previous.count(token) + 1)


def ready_center(ptr, proc, log, clock):
    before = log.read_text()
    ptr.click(*clock)
    wait_count(proc, log, CENTER + "true", before)
    wait_count(proc, log, "notification motion frame kind=center x=0 blur=255", before)
    ptr.move(*PARK)


def measure_exit(ptr, probe, proc, log, baseline, dest):
    left = probe.left_green(CENTER_BADGE)
    assert left is not None, "could not find the initial green Notifications badge"
    prior = log.read_text()
    roi = (580, 35, 420, 420)
    samples = {"01-open": probe.read(roi)} if dest is not None else {}
    started = time.monotonic()
    fast_key(ptr, "Escape")
    offsets = []
    completed = None
    while time.monotonic() - started < .66:
        x = probe.left_green(CENTER_BADGE)
        if x is not None:
            offsets.append(x - left)
            if dest is not None and x - left >= 22 and "02-early" not in samples:
                samples["02-early"] = probe.read(roi)
            if dest is not None and x - left >= 125 and "03-late" not in samples:
                samples["03-late"] = probe.read(roi)
        else:
            offsets.append(None)
        ss = frames(log.read_text()[len(prior):], "center-exit")
        if completed is None and ss and ss[-1][0] >= 300 and ss[-1][1] == 0:
            completed = time.monotonic() - started
        time.sleep(.006)
    result = wait_count(proc, log, CENTER + "false", prior)
    submitted = frames(result[len(prior):], "center-exit")
    visible = [x for x in offsets if x is not None]
    assert len(submitted) >= 3 and submitted[-1][0] >= 300 and submitted[-1][1] == 0, submitted
    assert all(a[0] <= b[0] and a[1] >= b[1] for a,b in zip(submitted, submitted[1:])), submitted
    assert len(set(visible)) >= 3 and max(visible) >= 25, (visible, submitted)
    assert all(a <= b + 1 for a,b in zip(visible, visible[1:])), visible
    assert offsets[-1] is None, "badge remained visible after exit"
    assert completed is not None and .11 <= completed <= .60, (completed, submitted)
    wait_visual(lambda frame: unchanged_desktop(baseline, frame), "exit did not restore underlying app")
    n = log.read_text().count(SUBMIT)
    assert n > 0
    time.sleep(.15)
    assert log.read_text().count(SUBMIT) == n, "exit continued repainting after restoration"
    if dest is not None:
        samples["04-restored"] = probe.read(roi)
        save_exit_samples(dest, samples)
        (dest / "exit.log").write_text(log.read_text())
    print(f"center exit: actual badge offsets {list(dict.fromkeys(visible))}; "
          f"submitted {submitted}; {completed:.3f}s; restored, idle 0/150ms", flush=True)


def still_banner(ptr, proc, log, clock, baseline, check_timeout):
    ready_center(ptr, proc, log, clock)
    prior = log.read_text()
    ptr.click(*FOOTER_BUTTON)
    wait_count(proc, log, BANNER + "true", prior)
    wait_count(proc, log, "notification motion frame kind=banner x=0 blur=0", prior)
    wait_visual(
        lambda f: changes(baseline, f, CARD_ROI) > 800 and changes(baseline, f, BELOW_BANNER) == 0,
        "banner did not remain a local transition without Center backdrop",
    )
    if check_timeout:
        token = "desktop notification banner action timeout"
        until = time.monotonic() + 10
        while time.monotonic() < until:
            live(proc, log)
            if log.read_text().count(token) > prior.count(token):
                break
            time.sleep(.06)
        else:
            raise AssertionError("standalone banner no longer times out")
    else:
        ptr.move(*BANNER_BODY)
        wait_count(proc, log, "desktop notification banner hover=true", prior)
        ptr.click(*BANNER_DISMISS)
        wait_count(proc, log, "desktop notification banner action close", prior)
    wait_count(proc, log, BANNER + "false", prior)
    ptr.move(*PARK)
    wait_visual(lambda f: unchanged_desktop(baseline, f), "banner did not restore program")


def visible_exit_at(ptr, probe, proc, log, lower, upper):
    x0 = probe.left_green(CENTER_BADGE)
    assert x0 is not None, "missing settled badge before slow exit"
    prior = log.read_text()
    fast_key(ptr, "Escape")
    until = time.monotonic() + .88
    while time.monotonic() < until:
        live(proc, log)
        seen = probe.left_green(CENTER_BADGE)
        if seen is not None and lower <= seen - x0 <= upper:
            return prior, seen - x0
        time.sleep(.006)
    raise AssertionError("could not observe the moving Center at the requested offset")


def moving_close(ptr, probe, proc, log, clock, pid):
    ready_center(ptr, proc, log, clock)
    before, offset = visible_exit_at(ptr, probe, proc, log, 35, 155)
    reopening = log.read_text()
    fast_click(ptr, clock)
    revived = wait_count(proc, log, CENTER + "true", reopening)
    idle_token = "notification motion frame kind=center x=0 blur=255"
    revived = wait_count(proc, log, idle_token, reopening)
    opening = frames(revived[len(reopening):], "center")
    assert opening and opening[0][0] < 220, ("reopening restarted offscreen", opening)
    assert abs(opening[0][0] - offset) < 75, ("reopening jumped", offset, opening[0][0])
    assert opening[-1] == (0, 255), opening

    ptr.move(*PARK)
    before, click_offset = visible_exit_at(ptr, probe, proc, log, 42, 170)
    fast_click(ptr, UNDER_CARD_CLOSE)
    # Pointer lands inside the moving card and above the actual app close.
    # Closing chrome must not reactivate Center or pass the click to Notes.
    until = time.monotonic() + 1.35
    while time.monotonic() < until:
        live(proc, log)
        if (ss := frames(log.read_text()[len(before):], "center-exit")) and ss[-1][0] >= 300 and ss[-1][1] == 0:
            break
        time.sleep(.02)
    else:
        raise AssertionError("slow closing motion did not finish")
    note_exit = f"desktop child exit pid={pid} "
    trace = log.read_text()
    assert note_exit not in trace, "moving exit let a click close underlying Notes"
    assert trace.count(CENTER + "true") == before.count(CENTER + "true")
    ptr.click(*UNDER_CARD_CLOSE)
    wait_log(proc, log, note_exit)
    print(f"slow exit: clock reopened at measured dx={offset}, submitted dx={opening[0][0]}; "
          f"click at moving dx={click_offset} swallowed; same resting coordinate closed live Notes",
          flush=True)


def run_case(stage, theme, slow=False):
    dark = theme == "dark"
    env = prepare(stage, dark)
    # Force this test's underlying app to Notes in both themes, even though
    # banner smoke uses Files in light mode. All app data stays temporary.
    env.update(VEYRA_TEST_XVFB="1", VEYRA_NOTIFICATION_MOTION_TRACE="1", VEYRA_PERF_TRACE="1")
    if slow:
        env["VEYRA_NOTIFICATION_MOTION_TEST_SLOW"] = "1"
    log = stage / "exit.log"
    with log.open("w") as fp:
        proc = p.Popen([ROOT / "target/debug/veyra-compositor", "--desktop"], cwd=ROOT,
                       env=env, stdout=p.PIPE, stderr=fp, text=True)
        ptr = None
        try:
            socket = await_socket(proc)
            wait_log(proc, log, "desktop frame ready 1000x670")
            ptr = Pointer()
            ptr.focus_outer()
            ptr.click(*NOTES)
            trace = wait_log(proc, log, "client surface mapped 475x340")
            pid = int(re.findall(r"dock launch local\.veyra\.Notes pid=(\d+)", trace)[-1])
            dx, dy = NOTES_ORIGIN[0] - 30, NOTES_ORIGIN[1] - 34
            ptr.move(112, 62)
            ptr.hold_key("Alt_L", 1)
            ptr.button(1)
            for i in range(1, 6):
                ptr.move(112 + round(dx * i / 5), 62 + round(dy * i / 5))
            ptr.button(0)
            ptr.hold_key("Alt_L", 0)
            wait_log(proc, log, f"interactive move finished {NOTES_ORIGIN[0]},{NOTES_ORIGIN[1]}")
            ptr.move(*PARK)
            trace = wait_log(proc, log, "desktop notifications anchor")
            clock = tuple(map(int, CLOCK.findall(trace)[-1]))
            probe = FrameProbe(ptr)
            time.sleep(.25)
            baseline = read_screen(draw_mouse=False)
            if slow:
                moving_close(ptr, probe, proc, log, clock, pid)
            else:
                ready_center(ptr, proc, log, clock)
                evidence = os.environ.get("VEYRA_NOTIFICATION_EXIT_EVIDENCE")
                dest = Path(evidence) / theme if evidence else None
                measure_exit(ptr, probe, proc, log, baseline, dest)
                still_banner(ptr, proc, log, clock, baseline, check_timeout=not dark)
            proc.terminate()
            assert proc.wait(timeout=5) == 0
            assert not socket.parent.exists()
        except Exception as failure:
            raise AssertionError(f"{failure}\nNotification exit trace:\n{log.read_text()}") from failure
        finally:
            if ptr is not None:
                ptr.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)


def main():
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "run only in isolated Xvfb"
    assert (ROOT / "target/debug/veyra-compositor").is_file(), "build Veyra first"
    for theme, slow in (("light", False), ("dark", False), ("dark", True)):
        with tempfile.TemporaryDirectory(prefix=f"veyra-notification-exit-{theme}-") as t:
            run_case(Path(t), theme, slow)
        print(f"PASS: notification exit {theme}, slow hit-test={slow}", flush=True)


if __name__ == "__main__":
    main()
