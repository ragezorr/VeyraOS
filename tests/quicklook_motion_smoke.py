#!/usr/bin/env python3
"""Native silent video Quick Look playback/pause/EOF/cancel in authenticated Xvfb."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile
import time

from file_menu_smoke import ROOT, prepare
from file_trash_smoke import startup_wait
from files_smoke import modified_tree
from nested_smoke import Pointer
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen, pixel


def write_motion_clip(path):
    # Synthetic silent frames. Each second changes its real content, and the
    # final half second tests a partial final segment without fabricated frames.
    args = ["/usr/bin/ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error"]
    colors = [("red", 1), ("blue", 1), ("lime", 1), ("yellow", 1),
              ("magenta", 1), ("cyan", .5)]
    for color, duration in colors:
        args += ["-f", "lavfi", "-i", f"color=c={color}:s=160x96:r=8:d={duration}"]
    joined = "".join(f"[{i}:v]" for i in range(len(colors)))
    args += [
        "-filter_complex", f"{joined}concat=n={len(colors)}:v=1:a=0[out]",
        "-map", "[out]", "-an", "-threads", "1", "-c:v", "mpeg4", "-q:v", "3", str(path),
    ]
    subprocess.run(args, check=True, timeout=20)


def matches(rgb, color):
    channels = dict(red=(1,0,0), blue=(0,0,1), green=(0,1,0),
                    yellow=(1,1,0), magenta=(1,0,1), cyan=(0,1,1))[color]
    return all(val > 180 if high else val < 80 for val, high in zip(rgb, channels))


def frame_color(frame):
    return tuple(pixel(frame, 384, 245))[:3]


def wait_color(color, timeout=8):
    deadline = time.monotonic() + timeout
    latest = None
    while time.monotonic() < deadline:
        frame = read_screen(draw_mouse=False)
        latest = frame_color(frame)
        if matches(latest, color):
            return frame
        time.sleep(.04)
    raise AssertionError(f"expected actual {color} video frame, saw {latest}")


def exercise(stage, theme, out):
    env = prepare(stage, theme)
    env.update(VEYRA_WINDOW_MOTION_TRACE="1", VEYRA_REDUCE_MOTION="0")
    fixture = stage / "fixture"
    for entry in fixture.iterdir():
        if entry.is_dir():
            entry.rmdir()
        else:
            entry.unlink()
    clip = fixture / "01-motion.mp4"
    write_motion_clip(clip)
    baseline = modified_tree(fixture)
    log = stage / "native.log"
    with log.open("w") as output:
        proc = subprocess.Popen([ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
                                cwd=ROOT, env=env, stdout=output, stderr=output)
        ptr = None
        try:
            startup_wait(proc, log, "window motion settled kind=first-map")
            ptr = Pointer()
            ptr.focus_outer()

            def event(marker, callback):
                old = log.read_text().count(marker)
                callback()
                startup_wait(proc, log, marker, old + 1)

            def snap(name, color=None):
                frame = wait_color(color) if color else read_screen(draw_mouse=False)
                if out is not None:
                    snapshot_if_requested(out, name, frame)
                return frame

            ptr.click(242, 146)
            event("files quicklook video second=0", lambda: ptr.key("space"))
            snap("initial", "red")
            event("files video playing second=0", lambda: ptr.key("k"))
            startup_wait(proc, log, "files video segment second=0 frames=16 fps=8")
            snap("actual-blue-in-segment", "blue")
            event("files video paused", lambda: ptr.key("k"))
            time.sleep(.20)
            frozen = frame_color(snap("paused"))
            marker_count = log.read_text().count("files video frame second=")
            time.sleep(.65)
            assert frame_color(read_screen(draw_mouse=False)) == frozen, "pause did not freeze actual frame"
            assert log.read_text().count("files video frame second=") == marker_count
            event("files video playing second=", lambda: ptr.click(625, 406))
            # The paused preview resumes from its displayed whole-second
            # position. Observe real pixels from later segment(s), not just logs.
            snap("after-resume-green", "green")
            snap("third-second-yellow", "yellow")
            snap("final-cyan", "cyan")
            startup_wait(proc, log, "files video ended")
            time.sleep(.20)
            assert matches(frame_color(read_screen(draw_mouse=False)), "cyan"), "EOF did not retain last real frame"
            trace = log.read_text()
            assert "fps=8" in trace
            assert trace.count("files video segment second=") >= 3
            assert "files video unavailable" not in trace
            assert modified_tree(fixture) == baseline
            # Restart from EOF using Play, then close while a segment is in
            # progress. Generation/cancel should prevent the panel or frame
            # stream from returning after Escape.
            event("files video playing second=0", lambda: ptr.click(625, 406))
            event("files preview closed", lambda: ptr.key("Escape"))
            count = log.read_text().count("files video frame second=")
            time.sleep(.50)
            assert log.read_text().count("files video frame second=") == count
            assert not matches(frame_color(read_screen(draw_mouse=False)), "cyan")
            assert modified_tree(fixture) == baseline
            proc.terminate()
            assert proc.wait(timeout=8) == 0
            print(f"PASS Quick Look motion {theme}: actual changing frames across bounded segments, keyboard and pointer play/pause, EOF, Escape cancellation, no mutation", flush=True)
        except Exception as failure:
            raise AssertionError(f"{failure}\n{log.read_text()}") from failure
        finally:
            if ptr:
                ptr.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=8)
            if out is not None:
                (out / "native.log").write_text(log.read_text())


def main():
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "use private Xvfb"
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    for theme in ("light", "dark"):
        out = args.out / theme if args.out else None
        if out is not None:
            out.mkdir(parents=True, exist_ok=False)
        with tempfile.TemporaryDirectory(prefix=f"veyra-quicklook-motion-{theme}-") as temp:
            exercise(Path(temp), theme, out)


if __name__ == "__main__":
    main()
