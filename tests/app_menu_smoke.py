#!/usr/bin/env python3
"""Native 1× left menu-bar smoke with a real, isolated Veyra Files window."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess as p
import tempfile
import time

from desktop_smoke import wait_log
from file_menu_smoke import ROOT, blue_count, prepare, wait_frame
from nested_smoke import Pointer, await_socket
from notification_banner_smoke import changes, snapshot_if_requested, unchanged_desktop
from settings_smoke import read_screen

MENUS = ("system", "app", "file", "view", "go", "window", "help")
ANCHOR = re.compile(r"desktop (system|app|file|view|go|window|help) menu anchor (\d+),(\d+)")
RIGHT_OPEN = re.compile(r"desktop (?:wifi|battery|spotlight|control|control center|notifications) menu open=true")
PARK = (547, 510)
CLOSE_FILES = (49, 60)
FAR = (850, 29, 999, 450)


def marker(kind, suffix):
    return f"desktop {kind} menu {suffix}"


def pressed_pixels(frame, base, box):
    # A popup casts a small *darkening* shadow into the bottom of the
    # adjacent triggers. The pressed pill is the much stronger brightening.
    x0, y0, x1, y1 = box
    return sum(max(frame[i + c] - base[i + c] for c in range(3)) >= 8
               for y in range(y0, y1)
               for i in range((y * 1000 + x0) * 3, (y * 1000 + x1) * 3, 3))


def exercise(stage, theme, out):
    log = stage / "native.log"
    with log.open("w") as output:
        proc = p.Popen([ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
                       cwd=ROOT, env=prepare(stage, theme), stdout=p.PIPE, stderr=output, text=True)
        ptr = None
        try:
            sock = await_socket(proc)
            wait_log(proc, log, "desktop frame ready 1000x670")
            trace = wait_log(proc, log, "client surface mapped 708x413")
            pid = int(re.findall(r"dock launch local\.veyra\.Files pid=(\d+)", trace)[-1])
            child_exit = f"desktop child exit pid={pid} "
            ptr = Pointer()
            ptr.focus_outer()
            for menu in MENUS:
                wait_log(proc, log, marker(menu, "anchor"))
            ptr.move(*PARK)
            time.sleep(.3)
            points = {name: (int(x), int(y)) for name, x, y in ANCHOR.findall(log.read_text())}
            assert list(sorted(points, key=lambda name: points[name][0])) == list(MENUS), points
            base = read_screen(draw_mouse=False)
            snapshot_if_requested(out, "native-base", base)

            def move(point, token=None):
                prev = log.read_text()
                ptr.move(*point)
                if token:
                    wait_log(proc, log, token, prev.count(token) + 1)

            def click(point, *tokens):
                prev = log.read_text()
                ptr.click(*point)
                for token in tokens:
                    wait_log(proc, log, token, prev.count(token) + 1)

            def escape(kind):
                token = marker(kind, "open=false")
                count = log.read_text().count(token)
                ptr.key("Escape")
                wait_log(proc, log, token, count + 1)

            def menu_box(kind):
                x, _ = points[kind]
                return max(0, x - 86), 29, min(830, x + 260), 370

            def trigger_box(kind):
                x, y = points[kind]
                return max(0, x - 9), max(0, y - 8), x + 10, min(25, y + 9)

            def open_menu(kind):
                click(points[kind], marker(kind, "open=true"))
                frame = wait_frame(lambda current: changes(base, current, menu_box(kind)) > 1000,
                                   f"{kind}: menu failed to paint after real click")
                assert changes(frame, base, FAR) == 0, f"{kind}: changed far desktop"
                assert pressed_pixels(frame, base, trigger_box(kind)) > 10, f"{kind}: no pressed pill"
                for other in MENUS:
                    if other == kind:
                        continue
                    changed = pressed_pixels(frame, base, trigger_box(other))
                    if changed:
                        snapshot_if_requested(out, f"native-{kind}-unexpected-pill", frame)
                        raise AssertionError((kind, other, changed, "another trigger changed pixels"))
                return frame

            def restored(kind):
                # A consumed click still moves the cursor: park it to avoid
                # counting the real Files close button's hover as click-through.
                ptr.move(*PARK)
                frame = wait_frame(lambda curr: unchanged_desktop(base, curr)
                                   and changes(base, curr, trigger_box(kind)) == 0,
                                   f"{kind}: closing did not clear surface and pressed pill")
                assert child_exit not in log.read_text(), "menu input closed actual Files"
                return frame

            for kind in MENUS:
                ax, ay = points[kind]
                pill = trigger_box(kind)
                move((ax, ay))
                time.sleep(.14)
                hovered_trigger = read_screen(draw_mouse=False)
                assert changes(base, hovered_trigger, pill) == 0, f"{kind}: idle hover painted a pill"
                opened = open_menu(kind)
                snapshot_if_requested(out, f"native-{kind}-default", opened)

                point = (ax + 24, 42)
                token = marker(kind, "hover=0")
                move(point, token)
                hover_box = (max(0, ax + 12), 35, ax + 80, 49)
                hovered = wait_frame(lambda curr: blue_count(curr, hover_box)
                                     - blue_count(opened, hover_box) > 140,
                                     f"{kind}: hovered first row did not paint")
                assert pressed_pixels(hovered, base, pill) > 10, f"{kind}: hover cleared the pressed trigger"
                assert changes(base, hovered, FAR) == 0
                snapshot_if_requested(out, f"native-{kind}-hover", hovered)
                if kind == "view":
                    selected = (ax + 24, 65)
                    move(selected, marker(kind, "hover=1"))
                    selected_box = (ax + 12, 59, ax + 80, 72)
                    highlighted = wait_frame(lambda curr: blue_count(curr, selected_box)
                                             - blue_count(opened, selected_box) > 140,
                                             "view: current checked view did not respond to hover")
                    snapshot_if_requested(out, "native-view-hover-selected", highlighted)
                    move((ax + 24, 80), marker(kind, "hover=none"))
                    wait_frame(lambda curr: changes(curr, opened, menu_box(kind)) == 0,
                               "view: gap over the separator behaved like a clickable row")

                # Each kind must close on Escape and clear its row/trigger.
                escape(kind)
                restored(kind)
                open_menu(kind)
                click(PARK, marker(kind, "open=false"))
                restored(kind)

            # Click transfer stays on the menu system, not the nested app.
            open_menu("file")
            view_open = marker("view", "open=true")
            previous_view = log.read_text().count(view_open)
            move(points["view"])
            time.sleep(.18)
            assert log.read_text().count(view_open) == previous_view, "pointer-only transfer is not V41 behaviour"
            click(points["view"], marker("file", "open=false"), view_open)
            view = wait_frame(lambda curr: changes(curr, base, menu_box("view")) > 1000
                              and pressed_pixels(curr, base, trigger_box("view")) > 10
                              and pressed_pixels(curr, base, trigger_box("file")) == 0,
                              "File → View did not replace both panel and pressed trigger")
            snapshot_if_requested(out, "native-view-switch", view)
            click(points["view"], marker("view", "open=false"))
            restored("view")
            open_menu("view")
            click((points["view"][0] + 24, 42), marker("view", "open=false"))
            restored("view")
            open_menu("view")
            click(CLOSE_FILES, marker("view", "open=false"))
            final = restored("view")
            snapshot_if_requested(out, "native-restored", final)
            assert RIGHT_OPEN.search(log.read_text()) is None, "left triggers opened a right status popup"
            # The first outside click was consumed; this second deliberate
            # click proves the protected coordinate closes a real Files app.
            click(CLOSE_FILES, child_exit)
            assert proc.poll() is None, "closing client also closed the compositor"

            if out is not None:
                (out / "native-metadata.json").write_text(json.dumps(
                    {"theme": theme, "logical_size": [1000, 670], "physical_size": [1000, 670],
                     "dpr": 1, "anchors": points, "hover_y": 42,
                     "backdrop": "live native Files with temporary fixture"}, indent=2) + "\n")
            proc.terminate()
            assert proc.wait(timeout=5) == 0
            assert not sock.parent.exists()
        except Exception as failure:
            raise AssertionError(f"{failure}\nNative left-menu trace:\n{log.read_text()}") from failure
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
    parser.add_argument("--out", type=Path, help="new directory for native 1× captures")
    parser.add_argument("--theme", choices=("light", "dark"), action="append")
    args = parser.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "run only in isolated Xvfb"
    assert (ROOT / "target/debug/veyra-compositor").is_file(), "build Veyra first"
    dest = args.out.resolve() if args.out else None
    if dest is not None:
        dest.mkdir(parents=True, exist_ok=False)
    for theme in args.theme or ("light", "dark"):
        out = dest / theme if dest is not None else None
        if out is not None:
            out.mkdir()
        with tempfile.TemporaryDirectory(prefix=f"veyra-app-menu-{theme}-") as d:
            exercise(Path(d), theme, out)
        print(f"PASS: left menu bar {theme}: seven live triggers, pressed-only pill, "
              "row hovers, switching and safe outside click", flush=True)


if __name__ == "__main__":
    main()
