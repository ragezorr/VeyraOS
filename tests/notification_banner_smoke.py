#!/usr/bin/env python3
"""Native isolated Xvfb smoke for Notification Center's transient demo banner."""
import argparse
import os
from pathlib import Path
import re
import subprocess as p
import tempfile
import time

from desktop_smoke import NOTES, wait_log
from nested_smoke import Pointer, await_socket, live
from settings_smoke import read_screen

ROOT = Path(__file__).resolve().parents[1]
CLOCK_ANCHOR = r"desktop notifications anchor (\d+),(\d+)"
CENTER = "desktop notifications menu open="
BANNER = "desktop notification banner open="
HOVER = "desktop notification banner hover="
ACTION = "desktop notification banner action "
DEMO = "desktop notifications action demo"
FOOTER_BUTTON = (817, 460)  # V41 1000×670 default/history footer
BANNER_DISMISS = (659, 49)  # V41 hover-only x=649..669, y=39..59
BANNER_BODY = (795, 73)
HOVER_ENTER = (711, 71)
PARK = (480, 523)
CARD_ROI = (664, 55, 965, 93)
DISMISS_ROI = (648, 38, 671, 62)
HISTORY_ROI = (659, 153, 977, 217)
PRIORITY_ROI = (665, 46, 965, 104)
# Card and shadow are close to the top; this area is affected by the
# regional pass when Center is visible, not by a standalone banner.
BELOW_BANNER = (608, 133, 998, 419)
FAR_ROI = (258, 124, 578, 422)


def changes(a, b, box):
    x0, y0, x1, y1 = box
    return sum(a[i:i + 3] != b[i:i + 3] for y in range(y0, y1)
               for i in range((y * 1000 + x0) * 3, (y * 1000 + x1) * 3, 3))


def snapshot_if_requested(out, name, frame):
    if out is None:
        return
    p.run([
        "ffmpeg", "-nostdin", "-v", "error", "-f", "rawvideo",
        "-video_size", "1000x670", "-pixel_format", "rgb24", "-i", "pipe:0",
        "-frames:v", "1", "-threads", "1", str(out / f"{name}.png"),
    ], input=frame, check=True, timeout=10)


def wait_frame(predicate, complaint):
    # Input trace precedes software GL presentation / short enter animation.
    time.sleep(0.25)
    end = time.monotonic() + 5.0
    while True:
        frame = read_screen(draw_mouse=False)
        if predicate(frame):
            return frame
        if time.monotonic() > end:
            raise AssertionError(complaint)


def unchanged_desktop(baseline, frame):
    # No wall-clock or anchor icon sensitivity.
    return baseline[25 * 3000:] == frame[25 * 3000:]


def prepare(stage, dark):
    for name in ("runtime", "home", "config", "data", "cache", "fixture"):
        (stage / name).mkdir(mode=0o700)
    appearance = stage / "appearance"
    theme = "dark" if dark else "light"
    appearance.write_text(theme + "\n")
    if dark:
        store = stage / "data/veyra/notes"
        store.mkdir(parents=True)
        (store / "note.txt").write_text("Real nested Notes surface\nOnly isolated test data.\n")
    else:
        for number in range(10):
            (stage / "fixture" / f"{number + 1:02d} — Документ проверки.txt").write_text(
                "Visual-only fixture\n"
            )
    env = {k: v for k, v in os.environ.items()
           if not k.startswith(("WAYLAND_", "VEYRA_"))}
    env.update(
        HOME=str(stage / "home"), XDG_RUNTIME_DIR=str(stage / "runtime"),
        XDG_CONFIG_HOME=str(stage / "config"), XDG_DATA_HOME=str(stage / "data"),
        XDG_CACHE_HOME=str(stage / "cache"), LIBGL_ALWAYS_SOFTWARE="1",
        WINIT_UNIX_BACKEND="x11", WINIT_X11_SCALE_FACTOR="1",
        VEYRA_SESSION_THEME_FILE=str(appearance), VEYRA_SYSTEM_THEME=theme,
        VEYRA_DOCK_LEGACY_TWO="1", VEYRA_DESKTOP_TRACE="1",
        VEYRA_NOTIFICATION_DEMO="1", VEYRA_TEST_XVFB="1",
        VEYRA_FILES_START_DIR=str(stage / "fixture"),
    )
    return env


def exercise(stage, dark, out):
    log = stage / "native.log"
    args = [ROOT / "target/debug/veyra-compositor", "--desktop"]
    if not dark:
        args.append("--open-files")
    with log.open("w") as fw:
        proc = p.Popen(args, cwd=ROOT, env=prepare(stage, dark), stdout=p.PIPE, stderr=fw, text=True)
        ptr = None
        try:
            sock = await_socket(proc)
            wait_log(proc, log, "desktop frame ready 1000x670")
            ptr = Pointer()
            ptr.focus_outer()
            note_pid = None
            if dark:
                ptr.click(*NOTES)
                trace = wait_log(proc, log, "dock launch local.veyra.Notes pid=")
                note_pid = int(re.findall(r"dock launch local\.veyra\.Notes pid=(\d+)", trace)[-1])
            surface = "475x340" if dark else "708x413"
            wait_log(proc, log, "client surface mapped " + surface)
            # Notes traffic-light close lies directly below banner dismiss.
            # Other fixture spans the card's lower half with a genuine Files edge.
            px, py = (640, 25) if dark else (288, 66)
            dx, dy = px - 30, py - 34
            ptr.move(112, 62)
            ptr.hold_key("Alt_L", 1)
            ptr.button(1)
            for i in range(1, 6):
                ptr.move(112 + round(dx * i / 5), 62 + round(dy * i / 5))
            ptr.button(0)
            ptr.hold_key("Alt_L", 0)
            wait_log(proc, log, f"interactive move finished {px},{py}")
            ptr.move(*PARK)
            time.sleep(0.3)
            baseline = read_screen(draw_mouse=False)
            snapshot_if_requested(out, "native-base", baseline)

            def trace_click(point, *markers):
                prev = log.read_text()
                ptr.click(*point)
                for token in markers:
                    wait_log(proc, log, token, prev.count(token) + 1)

            def click_clock(*markers):
                trace = wait_log(proc, log, "desktop notifications anchor")
                assert (anchors := re.findall(CLOCK_ANCHOR, trace)), trace
                trace_click(tuple(map(int, anchors[-1])), *markers)

            def show_banner():
                trace_click(FOOTER_BUTTON, DEMO, CENTER + "false", BANNER + "true")
                return wait_frame(
                    lambda frame: changes(baseline, frame, CARD_ROI) > 800
                    and changes(baseline, frame, BELOW_BANNER) == 0,
                    "banner did not draw locally or left Center's broad blur behind",
                )

            def hover_banner():
                n = log.read_text().count(HOVER + "true")
                ptr.move(*HOVER_ENTER)
                wait_log(proc, log, HOVER + "true", n + 1)

            click_clock(CENTER + "true")
            ptr.move(*PARK)
            center_default = wait_frame(
                lambda frame: changes(baseline, frame, PRIORITY_ROI) > 800,
                "real clock click did not paint Center",
            )
            banner = show_banner()
            assert changes(baseline, banner, FAR_ROI) == 0, "banner blurred distant scene"
            snapshot_if_requested(out, "native-banner", banner)
            hover_banner()
            hovered = wait_frame(
                lambda frame: changes(banner, frame, DISMISS_ROI) > 40,
                "hover did not reveal banner dismiss button",
            )
            snapshot_if_requested(out, "native-banner-hover", hovered)

            if dark:
                assert note_pid is not None
                note_exit = f"desktop child exit pid={note_pid} "
                prev = log.read_text()
                trace_click(BANNER_DISMISS, ACTION + "close", BANNER + "false")
                ptr.move(*PARK)
                dismissed = wait_frame(
                    lambda frame: unchanged_desktop(baseline, frame),
                    "dismiss did not restore Notes pixels",
                )
                assert note_exit not in log.read_text(), "dismiss click leaked into Notes traffic light"
                assert log.read_text().count(CENTER + "true") == prev.count(CENTER + "true")
                snapshot_if_requested(out, "native-dismissed", dismissed)
                # Same coordinate is genuinely a live app close, rather than
                # showing no leak only because an inert surface was underneath.
                trace_click(BANNER_DISMISS, note_exit)
            else:
                old = log.read_text()
                until = time.monotonic() + 8.75
                while time.monotonic() < until:
                    live(proc, log)
                    trace = log.read_text()
                    assert trace.count(BANNER + "false") == old.count(BANNER + "false"), (
                        "banner expired while hovered"
                    )
                    time.sleep(.1)
                unhover = time.monotonic()
                ptr.move(*PARK)
                wait_log(proc, log, HOVER + "false", old.count(HOVER + "false") + 1)
                # Leaving hover must re-arm the full interval, not expire immediately.
                deadline = unhover + 12.0
                while time.monotonic() < deadline:
                    live(proc, log)
                    status = log.read_text()
                    if status.count(ACTION + "timeout") > old.count(ACTION + "timeout"):
                        break
                    time.sleep(.06)
                else:
                    raise AssertionError("banner did not expire after hover left")
                elapsed = time.monotonic() - unhover
                assert 8.2 <= elapsed <= 12.0, f"wrong hover exit timeout: {elapsed:.2f}s"
                wait_log(proc, log, BANNER + "false", old.count(BANNER + "false") + 1)
                expired = wait_frame(lambda frame: unchanged_desktop(baseline, frame),
                                     "timeout did not restore actual Files pixels")
                snapshot_if_requested(out, "native-expired", expired)

                click_clock(CENTER + "true")
                ptr.move(*PARK)
                history = wait_frame(
                    lambda frame: changes(center_default, frame, HISTORY_ROI) > 150
                    and changes(baseline, frame, PRIORITY_ROI) > 800,
                    "demo notification missing from Center after timeout",
                )
                show_banner()
                trace_click(BANNER_BODY, ACTION + "open-center", BANNER + "false", CENTER + "true")
                ptr.move(*PARK)
                opened = wait_frame(
                    lambda frame: changes(history, frame, HISTORY_ROI) < 200
                    and changes(baseline, frame, BELOW_BANNER) > 1000,
                    "banner body did not reopen Center or repeated demo duplicated history",
                )
                snapshot_if_requested(out, "native-center-opened-from-banner", opened)
                n = log.read_text().count(CENTER + "false")
                ptr.key("Escape")
                wait_log(proc, log, CENTER + "false", n + 1)
                wait_frame(lambda frame: unchanged_desktop(baseline, frame),
                           "Center Escape did not restore actual Files pixels")

            proc.terminate()
            assert proc.wait(timeout=5) == 0
            assert not sock.parent.exists()
        except Exception as failure:
            raise AssertionError(f"{failure}\nNative trace:\n{log.read_text()}") from failure
        finally:
            if ptr is not None:
                ptr.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)
            if out is not None:
                (out / "native.log").write_text(log.read_text())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, help="optional new directory for PNG evidence and logs")
    parser.add_argument("--theme", choices=("light", "dark"), action="append")
    args = parser.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "run only in isolated Xvfb"
    assert (ROOT / "target/debug/veyra-compositor").is_file(), "build Veyra first"
    destination = args.out.resolve() if args.out else None
    if destination:
        destination.mkdir(parents=True, exist_ok=False)
    for theme in args.theme or ("light", "dark"):
        case = destination / theme if destination else None
        if case:
            case.mkdir()
        with tempfile.TemporaryDirectory(prefix=f"veyra-banner-{theme}-") as folder:
            exercise(Path(folder), theme == "dark", case)
        print(f"PASS: notification banner {theme} on a real app window", flush=True)


if __name__ == "__main__":
    main()
