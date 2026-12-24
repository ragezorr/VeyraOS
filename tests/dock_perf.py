#!/usr/bin/env python3
"""Measure submitted-frame timing during isolated, repeated Dock hover sweeps."""

import math
import os
from pathlib import Path
import re
import statistics
import subprocess as p
import tempfile
import time

from desktop_smoke import wait_log
from nested_smoke import Pointer, await_socket

TRACE = re.compile(
    r"dock perf interval_us=(\d+) update_us=(\d+) draw_us=(\d+) submit_us=(\d+) animated=(\d)"
)


def percentile(xs, proportion):
    return sorted(xs)[max(0, math.ceil(len(xs) * proportion) - 1)]


def main():
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "run only in Xvfb"
    exe = Path(os.environ.get("VEYRA_PERF_BINARY", "target/debug/veyra-compositor")).resolve()
    with tempfile.TemporaryDirectory(prefix="veyra-dock-perf-") as tmp:
        stage=Path(tmp)
        runtime=stage/"runtime"
        config=stage/"config"
        runtime.mkdir(mode=0o700)
        config.mkdir(mode=0o700)
        env = {
            **os.environ, "XDG_RUNTIME_DIR": str(runtime), "XDG_CONFIG_HOME": str(config), "XDG_DATA_HOME": tmp,
            "LIBGL_ALWAYS_SOFTWARE": "1", "VEYRA_DOCK_LEGACY_TWO": "1", "VEYRA_DESKTOP_TRACE": "1", "VEYRA_PERF_TRACE": "1",
        }
        env.pop("WAYLAND_DISPLAY", None)
        env.pop("WAYLAND_SOCKET", None)
        log = Path(tmp) / "compositor.log"
        with log.open("w") as out:
            proc = p.Popen([exe, "--desktop"], env=env, text=True, stdout=p.PIPE, stderr=out)
            pointer = None
            try:
                socket = await_socket(proc)
                wait_log(proc, log, "desktop frame ready 1000x670")
                pointer = Pointer()
                pointer.focus_outer()
                start = time.monotonic()
                while (elapsed := time.monotonic() - start) < 3.2:
                    x = round(500 + 29 * math.sin(2 * math.pi * elapsed / .7))
                    pointer.test.XTestFakeMotionEvent(pointer.d, -1, x, 635, 0)
                    pointer.lib.XFlush(pointer.d)
                    time.sleep(.006)
                pointer.move(310, 420)
                time.sleep(.55)
                idle_before = len(TRACE.findall(log.read_text()))
                time.sleep(.5)
                idle_frames = len(TRACE.findall(log.read_text())) - idle_before
                rows = [tuple(map(int, row)) for row in TRACE.findall(log.read_text())]
                rows = [row for row in rows if row[4] and row[0] < 100_000 and row[0] > 0]
                assert len(rows) >= 12, "not enough animated frames"
                for label, i in [("cadence", 0), ("prepare", 1), ("draw", 2), ("submit", 3)]:
                    values = [row[i] for row in rows]
                    print(f"{label}_ms p50={statistics.median(values)/1000:.2f} p95={percentile(values, .95)/1000:.2f}")
                print(f"animated_frames={len(rows)} frames_above_25ms={sum(row[0]>25000 for row in rows)} idle_frames={idle_frames}")
                proc.terminate()
                assert proc.wait(timeout=5) == 0
                assert not socket.parent.exists()
            finally:
                if pointer is not None:
                    pointer.close()
                if proc.poll() is None:
                    proc.terminate()
                    proc.wait(timeout=5)


if __name__ == "__main__":
    main()
