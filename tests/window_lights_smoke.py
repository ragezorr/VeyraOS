#!/usr/bin/env python3
"""Real shared titlebar controls in Files, Settings and Notes in private Xvfb."""
import argparse
import os
from pathlib import Path
import subprocess as p
import tempfile

from desktop_smoke import wait_log
from file_menu_smoke import ROOT, prepare, wait_frame
from nested_smoke import Pointer, await_socket, wait_mapped
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import pixel, read_screen

APPS = ("files", "settings", "notes")
CENTERS = ((49, 60), (69, 60), (89, 60))
PARK = (966, 647)


def sample(frame, centers=CENTERS):
    return tuple(
        tuple(pixel(frame, xx, yy) for yy in range(y - 4, y + 4) for xx in range(x - 4, x + 4))
        for x, y in centers
    )


def glyph_changes(idle, hovered):
    # Keep outside-edge material changes from standing in for any vector glyph.
    return tuple(
        sum(sum(a) - sum(b) > 45 for a, b in zip(before, after))
        for before, after in zip(idle, hovered)
    )


def chroma(crop):
    return max(max(c) - min(c) for c in crop)


def exercise(stage, app, theme, out, baseline):
    env = prepare(stage, theme)
    log, protocol = stage / "server.log", stage / "clients.log"
    bin_dir = ROOT / "target/debug"
    clients = []
    ptr = None
    with log.open("w") as server, protocol.open("w") as clientout:
        compositor = p.Popen([bin_dir / "veyra-compositor"], cwd=ROOT, env=env, stdout=p.PIPE,
                              stderr=server, text=True)
        try:
            socket = await_socket(compositor)
            inner = {**env, "WAYLAND_DISPLAY": str(socket), "WAYLAND_DEBUG": "client"}
            inner.pop("DISPLAY", None)

            def launch(name):
                child = p.Popen([bin_dir / f"veyra-{name}"], cwd=ROOT, env=inner,
                                stdout=clientout, stderr=clientout)
                clients.append(child)
                wait_mapped(compositor, log, len(clients))
                return child

            primary = launch(app)
            ptr = Pointer()
            ptr.focus_outer()
            ptr.click(220, 100)
            ptr.move(*PARK)
            idle = wait_frame(lambda f: all(chroma(c) > 40 for c in sample(f)),
                              "active lights not colored")
            snapshot_if_requested(out, "active", idle)
            idle_pixels = sample(idle)
            ptr.move(*CENTERS[0])
            hovered = wait_frame(lambda f: (any if baseline else all)(
                d >= 4 for d in glyph_changes(idle_pixels, sample(f))),
                "expected traffic-light group glyphs did not paint")
            snapshot_if_requested(out, "hover", hovered)
            if not baseline:
                ptr.move(59, 60)  # gap between first two circles, inside group.
                wait_frame(lambda f: all(d >= 4 for d in glyph_changes(idle_pixels, sample(f))),
                           "glyphs disappeared in the hover-group gap")
            ptr.move(*PARK)
            wait_frame(lambda f: sample(f) == idle_pixels, "glyphs remained after hover exit")
            launch("notes" if app != "notes" else "settings")
            ptr.click(230, 118)
            ptr.move(*PARK)
            if baseline:
                inactive = read_screen(draw_mouse=False)
            else:
                inactive = wait_frame(lambda f: all(chroma(c) <= 22 for c in sample(f)),
                                      "rear window lights did not neutralize")
            snapshot_if_requested(out, "inactive", inactive)
            ptr.move(*CENTERS[0])
            if not baseline:
                rear_hover = wait_frame(lambda f: all(chroma(c) > 40 for c in sample(f))
                                        and all(d >= 4 for d in glyph_changes(idle_pixels, sample(f))),
                                        "rear window hover did not reveal all glyphs")
                snapshot_if_requested(out, "inactive-hover", rear_hover)
            ptr.click(200, 61)  # raise without hitting a control.
            wait_frame(lambda f: sample(f) == idle_pixels, "window lights did not reactivate")
            if not baseline:
                ptr.click(*CENTERS[1])
                wait_log(primary, protocol, ".set_minimized()")
                ptr.click(*CENTERS[2])
                wait_log(primary, protocol, ".set_maximized()")
                # Standalone mode has no Dock, so minimize has no restore
                # route. Maximize fills the whole window from (0, 0).
                max_centers = ((19, 26), (42, 26), (65, 26))
                ptr.move(*PARK)
                wait_frame(lambda f: all(chroma(c) > 40 for c in sample(f, max_centers)),
                           "standalone maximized lights not visible")
                ptr.click(*max_centers[2])
                wait_log(primary, protocol, ".unset_maximized()")
                ptr.move(*PARK)
                wait_frame(lambda f: sample(f) == idle_pixels, "restored lights not visible")
            ptr.click(*CENTERS[0])
            assert primary.wait(timeout=4) == 0
            print(f"PASS {theme} {app}: idle, hover, leave, activation, close"
                  + ("" if baseline else ", minimize dispatch, maximize and restore"), flush=True)
        finally:
            if ptr:
                ptr.close()
            for proc in (*clients, compositor):
                if proc.poll() is None:
                    proc.terminate()
                proc.wait(timeout=5)
            if out:
                (out / "server.log").write_text(log.read_text())
                (out / "clients.log").write_text(protocol.read_text())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--theme", choices=("light", "dark"), action="append")
    parser.add_argument("--app", choices=APPS, action="append")
    parser.add_argument("--baseline", action="store_true",
                        help="capture the original single-glyph behavior before rebuilding")
    args = parser.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "only under private 1000×670 Xvfb"
    for theme in args.theme or ("light", "dark"):
        for app in args.app or APPS:
            output = args.out / theme / app if args.out else None
            if output:
                output.mkdir(parents=True, exist_ok=False)
            with tempfile.TemporaryDirectory(prefix="veyra-window-lights-") as stage:
                exercise(Path(stage), app, theme, output, args.baseline)


if __name__ == "__main__":
    main()
