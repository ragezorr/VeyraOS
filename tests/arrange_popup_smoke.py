#!/usr/bin/env python3
"""Exercise the actual owned window's green-button popover in isolated Xvfb."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_menu_smoke import ROOT, prepare
from nested_smoke import Pointer, live
from notification_banner_smoke import snapshot_if_requested
from notification_motion_smoke import FrameProbe, fast_click
from settings_smoke import read_screen
from window_state_smoke import red_lamp, wait_for

POPUP = re.compile(r"window arrange popup x=(-?\d+) y=(-?\d+) w=(\d+) h=(\d+)")
GREEN = (65, 26)
PARK = (910, 383)


def exercise(stage, theme, out):
    env = prepare(stage, theme)
    env.update(VEYRA_WINDOW_ARRANGE_TRACE="1", VEYRA_REDUCE_MOTION="1")
    log = stage / "server.log"
    with log.open("w") as server:
        proc = subprocess.Popen([ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
                                cwd=ROOT, env=env, stdout=server, stderr=server, text=True)
        ptr = None
        try:
            wait_log(proc, log, "client surface mapped 708x413")
            ptr = Pointer()
            ptr.focus_outer()
            probe = FrameProbe(ptr)

            def hover(origin):
                ptr.move(*PARK)
                time.sleep(.16)
                start = len(log.read_text())
                green = (origin[0] + GREEN[0], origin[1] + GREEN[1])
                ptr.move(*green)
                time.sleep(.14)
                assert not POPUP.search(log.read_text()[start:]), "menu opened instantly"
                match = wait_for(proc, log, lambda: POPUP.search(log.read_text()[start:]),
                                 "anchored popover did not open")
                x, y, w, h = map(int, match.groups())
                assert (x, y, w, h) == (green[0] - 27, green[1] + 20, 144, 155)
                return x, y, w, h

            origin = (30, 34)
            area = (68, 80, 144, 155)
            ptr.move(*PARK)
            wait_for(proc, log, lambda: red_lamp(probe, (*origin, 708, 413)), "window did not paint")
            baseline = probe.read(area)
            x, y, *_ = hover(origin)
            wait_for(proc, log, lambda: probe.read(area) != baseline, "no rendered popover")
            ptr.move(x + 42, y + 51)
            time.sleep(.04)
            if out:
                snapshot_if_requested(out, "arrange-hover", read_screen(draw_mouse=False))
            ptr.key("Escape")
            ptr.move(*PARK)
            wait_for(proc, log, lambda: probe.read(area) == baseline, "Escape did not dismiss overlay")
            assert "window arrange pick=" not in log.read_text()

            hover(origin)
            # One packed motion/press outside over the actual red button.
            fast_click(ptr, (49, 60))
            ptr.move(*PARK)
            wait_for(proc, log, lambda: probe.read(area) == baseline, "outside click did not dismiss")
            assert len(re.findall("dock launch local.veyra.Files pid=", log.read_text())) == 1

            before = log.read_text()
            for cell, dx, dy, expected in [
                ("Left", 42, 51, ("tiled-left", 0, 25, 500, 578)),
                ("Right", 101, 51, ("tiled-right", 500, 25, 500, 578)),
                ("Fill", 42, 130, ("maximized", 0, 25, 1000, 578)),
                ("Restore", 101, 130, ("unmaximized", 30, 34, 708, 413)),
            ]:
                x, y, *_ = hover(origin)
                ptr.move(x + dx, y + dy)
                ptr.click(x + dx, y + dy)
                mode, ox, oy, w, h = expected
                pick = f"window arrange pick={cell} applied=true"
                state = f"window state {mode} app=local.veyra.Files at={ox},{oy} size={w}x{h}"
                wait_log(proc, log, pick, before.count(pick) + 1)
                wait_log(proc, log, state, before.count(state) + 1)
                origin = (ox, oy)
                before = log.read_text()

            hover(origin)
            # The actual green control retains its immediate maximize behavior
            # even while its popover is open.
            ptr.click(origin[0] + GREEN[0], origin[1] + GREEN[1])
            state = "window state maximized app=local.veyra.Files at=0,25 size=1000x578"
            wait_log(proc, log, state, before.count(state) + 1)
            assert len(re.findall("dock launch local.veyra.Files pid=", log.read_text())) == 1
            print(f"PASS {theme}: painted green popover, anchor/dwell, Escape/outside without click-through, all real arrangements and original green click")
        finally:
            if ptr:
                ptr.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)
            if out:
                (out / "server.log").write_text(log.read_text())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--theme", action="append", choices=("light", "dark"))
    args = parser.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB") == "1"
    for theme in args.theme or ("light", "dark"):
        out = args.out / theme if args.out else None
        if out:
            out.mkdir(parents=True)
        with tempfile.TemporaryDirectory(prefix="veyra-green-popup-") as stage:
            exercise(Path(stage), theme, out)


if __name__ == "__main__":
    main()
