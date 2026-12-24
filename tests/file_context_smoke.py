#!/usr/bin/env python3
"""Native Files context menus and bounded commands, real Files in private Xvfb."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import subprocess as p
import tempfile
import time

from desktop_smoke import wait_log
from file_menu_smoke import ROOT, blue_count, prepare, wait_frame
from files_smoke import assert_image_visible, fixture_png
from nested_smoke import Pointer
from notes_smoke import chord, keys
from notification_banner_smoke import changes, snapshot_if_requested
from settings_smoke import pixel, read_screen

TRACE = "files context menu "
OPEN = TRACE + "open=true"
CLOSE = TRACE + "open=false"
BOUNDS = re.compile(TRACE + r"bounds (\d+),(\d+) (\d+)x(\d+)")
ORIGIN = (30, 34)
WINDOW = (708, 413)
FOLDER = (242, 146)
FILE = (350, 146)
EDGE_FILE = (580, 389)
BLANK = (733, 310)
PARK = (826, 500)
CLOSE_FILES = (49, 60)
FAR = (807, 65, 983, 451)


def prepare_fixture(stage, theme):
    env = prepare(stage, theme)
    env["VEYRA_FILES_TRACE"] = "1"
    root = stage / "fixture"
    for entry in root.glob("*.txt"):
        entry.unlink()
    for number in range(1, 14):
        if number == 2:
            # A case-mixed filename found only after trimming the typed query.
            (root / "02 — Needle.PNG").write_bytes(fixture_png())
        elif number == 3:
            (root / "03 — Metadata.pdf").write_bytes(b"Metadata fixture, not a PDF decoder input.")
        else:
            (root / f"{number:02d} — Контрольный файл.txt").write_text(
                f"Example {number}: fixture only. No context command may modify it.\n")
    (root / "Локальный пример" / "Внутри.txt").write_text("Nested fixture.\n")
    return root, env


def tree_snapshot(root):
    return {
        str(path.relative_to(root)): (
            stat.st_mode, stat.st_size, stat.st_mtime_ns, stat.st_ctime_ns,
            sha256(path.read_bytes()).hexdigest() if path.is_file() else None,
        )
        for path in (root, *root.rglob("*"))
        for stat in (path.stat(),)
    }


def rmb(pointer, point):
    pointer.move(*point)
    for down in (1, 0):
        pointer.test.XTestFakeButtonEvent(pointer.d, 3, down, 0)
        pointer.lib.XFlush(pointer.d)
        time.sleep(.10)


def panel_box(bounds):
    x, y, w, h = bounds
    return (x + ORIGIN[0], y + ORIGIN[1], x + w + ORIGIN[0], y + h + ORIGIN[1])


def exercise(stage, theme, out):
    root, env = prepare_fixture(stage, theme)
    env["VEYRA_WINDOW_MOTION_TRACE"] = "1"
    env["VEYRA_REDUCE_MOTION"] = "0"
    initial_tree = tree_snapshot(root)
    log = stage / "native.log"
    with log.open("w") as output:
        proc = p.Popen([ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
                       cwd=ROOT, env=env, stdout=output, stderr=output, text=True)
        ptr = None
        try:
            trace = wait_log(proc, log, "desktop frame ready 1000x670")
            sock = Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$", trace, re.M)[1])
            wait_log(proc, log, "client surface mapped 708x413")
            trace = wait_log(proc, log, "ready=708x413")
            wait_log(proc, log, "window motion settled kind=first-map")
            pid = int(re.findall(r"dock launch local\.veyra\.Files pid=(\d+)", trace)[-1])
            child_exit = f"desktop child exit pid={pid} "
            ptr = Pointer()
            ptr.focus_outer()
            ptr.click(*FILE)
            wait_log(proc, log, "selected=1")
            ptr.move(*PARK)
            time.sleep(.25)
            baseline = read_screen(draw_mouse=False)
            snapshot_if_requested(out, "native-base", baseline)

            def event(callback, token):
                before = log.read_text().count(token)
                callback()
                return wait_log(proc, log, token, before + 1)

            def open_menu(point, kind="file"):
                previous = len(BOUNDS.findall(log.read_text()))
                event(lambda: rmb(ptr, point), TRACE + f"kind={kind}")
                trace_now = wait_log(proc, log, TRACE + "bounds ", previous + 1)
                bounds = tuple(map(int, BOUNDS.findall(trace_now)[-1]))
                x, y, w, h = bounds
                assert (w, h) == (184, 107 if kind == "folder" else 160 if kind.startswith("blank") else 151), bounds
                assert 0 <= x < WINDOW[0] and 0 <= y < WINDOW[1], bounds
                assert x + w <= WINDOW[0] and y + h <= WINDOW[1], (
                    "panel clipped by the Files viewport", bounds)
                return bounds

            def dismiss_escape():
                event(lambda: ptr.key("Escape"), CLOSE)

            def restore(frame):
                ptr.move(*PARK)
                return wait_frame(lambda current: changes(current, frame, (31, 35, 736, 445)) == 0,
                                  "dismiss changed Files contents, selection or visible overlay")

            def back():
                ptr.hold_key("Alt_L", 1)
                try:
                    ptr.key("Left")
                finally:
                    ptr.hold_key("Alt_L", 0)

            def properties(point, base, tag, kind="file"):
                expect = f"{kind}-properties"
                bounds = open_menu(point, kind)
                x, y = panel_box(bounds)[:2]
                event(lambda: ptr.click(x+45, y+(69 if kind == "folder" else 91)),
                      TRACE + f"action={expect}")
                time.sleep(.20)
                shown = wait_frame(lambda f: changes(f, base, (270, 180, 515, 285)) > 900,
                                   "properties action did not paint the existing details panel")
                snapshot_if_requested(out, f"native-{tag}-properties", shown)
                ptr.key("Escape")
                restore(base)

            def folder_menu(point, tag):
                event(lambda: ptr.click(*point), "selected=0")
                ptr.move(*PARK)
                time.sleep(.2)
                base = read_screen(draw_mouse=False)
                bounds = open_menu(point, "folder")
                box = panel_box(bounds)
                x, y = box[:2]
                opened = wait_frame(lambda f: changes(base, f, box) > 1300,
                                    "folder menu not visible")
                snapshot_if_requested(out, f"native-folder-{tag}-open", opened)
                for i, offset in enumerate((16, 47, 69)):
                    event(lambda: ptr.move(x + 45, y + offset), TRACE + f"hover={i}")
                    roi = (x+20, y+offset-5, x+150, y+offset+5)
                    hovered = wait_frame(lambda f: blue_count(f, roi) > blue_count(opened, roi) + 130,
                                         "folder row not highlighted")
                    snapshot_if_requested(out, f"native-folder-{tag}-hover-{i}", hovered)
                dismiss_escape()
                restore(base)
                properties(point, base, f"folder-{tag}", "folder")

                open_menu(point, "folder")
                event(lambda: ptr.click(x+45, y+16), TRACE + "action=folder-open")
                wait_log(proc, log, "nav depth=1 entries=1 unavailable=false")
                entered = wait_frame(lambda f: changes(f, base, (180, 125, 700, 355)) > 1800,
                                     "folder action did not visibly navigate")
                snapshot_if_requested(out, f"native-folder-{tag}-entered", entered)
                event(back, "nav depth=0 entries=14 unavailable=false")

            def quicklook(point, tag, outcome, immediately_close=False):
                b = open_menu(point)
                x, y = panel_box(b)[:2]
                result = f"quicklook={outcome}"
                before = log.read_text().count(result)
                event(lambda: ptr.click(x + 45, y + 39), TRACE + "action=file-quicklook")
                if not immediately_close:
                    wait_log(proc, log, result, before + 1)
                    if outcome == "image":
                        assert_image_visible()
                    time.sleep(.18)
                    snapshot_if_requested(out, f"native-quicklook-{tag}", read_screen(draw_mouse=False))
                ptr.key("Escape")

            def blank_menu(view, checked_row, base, selected_point):
                selected = log.read_text().count("selected=")
                bounds = open_menu(BLANK, f"blank-{view}")
                box = panel_box(bounds)
                x, y = box[:2]
                assert bounds[0] + bounds[2] == WINDOW[0] - 7
                opened = wait_frame(lambda f: changes(base, f, box) > 1800,
                                    "blank content menu not visible")
                assert log.read_text().count("selected=") == selected
                snapshot_if_requested(out, f"native-blank-{view}-open", opened)

                def glyph(row):
                    pixels = [pixel(opened, xx, yy)
                              for yy in range(y+41+row*22, y+52+row*22)
                              for xx in range(x+159, x+170)]
                    return sum((min(p) > 165 if theme == "dark" else max(p) < 150) for p in pixels)

                assert glyph(checked_row) > glyph(1-checked_row), (view, glyph(0), glyph(1))
                # Focus + real keystrokes filter the current directory, and
                # opening Search again preserves the typed filter.
                event(lambda: ptr.click(x+45, y+100), TRACE + "action=folder-search")
                keys(ptr, " needle ")
                ptr.move(*PARK)
                filtered = wait_frame(
                    lambda f: changes(f, base, (179, 125, 730, 385)) > 1800,
                    "keyboard search did not change Files entries")
                snapshot_if_requested(out, f"native-search-{view}", filtered)
                repeated = open_menu(BLANK, f"blank-{view}")
                xx, yy = panel_box(repeated)[:2]
                event(lambda: ptr.click(xx+45, yy+100), TRACE + "action=folder-search")
                restore(filtered)
                # The filtered visible row is 0 but model row 0 is a folder.
                # Seeing the fixture colour proves the captured model target.
                first = FOLDER if view == "grid" else (330, 126)
                quicklook(first, f"filtered-{view}", "image")
                ptr.key("Escape")  # first Escape closed Quick Look, second leaves search
                event(lambda: ptr.click(*selected_point), "selected=1")
                restore(base)
                open_menu(BLANK, f"blank-{view}")
                other = "list" if view == "grid" else "grid"
                event(lambda: ptr.click(x+45, y+47+(1-checked_row)*22),
                      TRACE + f"action=view-{other}")
                switched = wait_frame(lambda f: changes(f, base, (180, 125, 705, 380)) > 1800,
                                      "view action did not visibly switch Files")
                snapshot_if_requested(out, f"native-blank-{view}-switched", switched)
                bounds = open_menu(BLANK, f"blank-{other}")
                x, y = panel_box(bounds)[:2]
                event(lambda: ptr.click(x+45, y+47+checked_row*22),
                      TRACE + f"action=view-{view}")
                event(lambda: ptr.click(*selected_point), "selected=1")
                restore(base)

            # The client header, toolbar and sidebar cannot masquerade as blank contents.
            for point in [(86, 151), (290, 55), (445, 435)]:
                previous = log.read_text().count(OPEN)
                rmb(ptr, point)
                time.sleep(.16)
                assert log.read_text().count(OPEN) == previous, point
            restore(baseline)
            blank_menu("grid", 0, baseline, FILE)
            folder_menu(FOLDER, "grid")
            event(lambda: ptr.click(*FILE), "selected=1")
            # Successful navigation enables the Forward button after Back.
            ptr.move(*PARK)
            time.sleep(.22)
            baseline = read_screen(draw_mouse=False)

            first_bounds = open_menu(FILE)
            assert abs(first_bounds[0] + ORIGIN[0] - FILE[0]) <= 2
            assert abs(first_bounds[1] + ORIGIN[1] - FILE[1]) <= 2
            box = panel_box(first_bounds)
            x0, y0, x1, y1 = box
            # V41 file rows are 22px; the third follows a 9px separator band.
            item_points = [(x0 + 45, y0 + delta) for delta in (16, 39, 69, 91)]
            default = wait_frame(lambda f: changes(baseline, f, box) > 2000,
                                 "context bounds traced but no menu visible")
            assert changes(default, baseline, FAR) == 0
            snapshot_if_requested(out, "native-context-default", default)
            for index, (x, y) in enumerate(item_points):
                event(lambda: ptr.move(x, y), TRACE + f"hover={index}")
                roi = (x0 + 15, y - 5, min(x1 - 15, x0 + 153), y + 6)
                hovered = wait_frame(lambda f: blue_count(f, roi) - blue_count(default, roi) > 140,
                                     f"row {index}: missing blue hover highlight")
                for other, (_, other_y) in enumerate(item_points):
                    if other != index:
                        adjacent = (roi[0], other_y - 5, roi[2], other_y + 6)
                        assert changes(hovered, default, adjacent) == 0, (index, other, "hover leaked")
                assert changes(hovered, baseline, FAR) == 0
                snapshot_if_requested(out, f"native-context-hover-{index}", hovered)
            # Same-row release is required; dragging a press from Open to
            # Properties must not dismiss or invoke either row.
            open_before = log.read_text().count(CLOSE)
            mark = len(log.read_text())
            ptr.move(*item_points[0])
            ptr.button(1)
            ptr.move(*item_points[2])
            ptr.button(0)
            assert log.read_text().count(CLOSE) == open_before
            assert "action=" not in log.read_text()[mark:]
            # Clicking the dividing line consumes the input, but is not a
            # menu command and does not dismiss the card.
            divider = (x0 + 45, y0 + 53)
            closes = log.read_text().count(CLOSE)
            ptr.click(*divider)
            time.sleep(.18)
            assert log.read_text().count(CLOSE) == closes
            assert changes(read_screen(draw_mouse=False), baseline, box) > 2000
            dismiss_escape()
            restored = restore(baseline)
            snapshot_if_requested(out, "native-restored", restored)

            # Opening ordinary files is exercised only in file_open_smoke.py,
            # with a disposable XDG association and harmless handler.
            quicklook(FILE, "text-grid", "text")
            restore(baseline)
            quicklook((457, 146), "rapid-dismiss", "image", immediately_close=True)
            quicklook((565, 146), "metadata-grid", "metadata")
            event(lambda: ptr.click(*FILE), "selected=1")
            restore(baseline)
            properties(FILE, baseline, "file-grid")

            # A real right-edge+bottom cell exercises both placement clamps.
            edge_bounds = open_menu(EDGE_FILE)
            ex, ey, ew, eh = edge_bounds
            ax, ay = (EDGE_FILE[0] - ORIGIN[0], EDGE_FILE[1] - ORIGIN[1])
            assert ax + ew > WINDOW[0] and ay + eh > WINDOW[1], (EDGE_FILE, edge_bounds)
            assert ex + ew == WINDOW[0] - 7 and ey + eh == WINDOW[1] - 7, (
                "V41 edge clamp must preserve the 7px inset", edge_bounds)
            edgebox = panel_box(edge_bounds)
            # Avoid comparing the newly selected cell; the adjacent crop
            # proves an actual frame arrived, not only a placement trace.
            edge = wait_frame(lambda f: changes(baseline, f,
                                               (edgebox[0], edgebox[1], edgebox[2], edgebox[1]+25)) > 1300,
                              "edge-positioned context panel not visible")
            snapshot_if_requested(out, "native-context-edge", edge)
            dismiss_escape()

            chord(ptr, "2")
            wait_log(proc, log, "view=list")
            list_point = (330, 151)
            folder_menu((330, 126), "list")
            event(lambda: ptr.click(*list_point), "selected=1")
            ptr.move(*PARK)
            time.sleep(.22)
            list_base = read_screen(draw_mouse=False)
            blank_menu("list", 1, list_base, list_point)
            properties(list_point, list_base, "file-list")
            list_bounds = open_menu(list_point)
            list_box = panel_box(list_bounds)
            listed = wait_frame(lambda f: changes(f, list_base, list_box) > 2000,
                                "real list row opened by trace but no rendered menu")
            snapshot_if_requested(out, "native-list-context", listed)

            # A real client close button is a strong no-action oracle.
            event(lambda: ptr.click(*CLOSE_FILES), CLOSE)
            time.sleep(.20)
            assert child_exit not in log.read_text(), "first outside click went through into Files close"
            event(lambda: ptr.click(*CLOSE_FILES), child_exit)
            assert proc.poll() is None
            assert tree_snapshot(root) == initial_tree, "context interaction modified the actual fixture"
            proc.terminate()
            assert proc.wait(timeout=5) == 0
            assert not sock.parent.exists()
            if out is not None:
                (out / "native-metadata.json").write_text(json.dumps({
                    "theme": theme, "logical_size": [1000, 670], "physical_size": [1000, 670], "dpr": 1,
                    "files_window_origin": ORIGIN, "files_window_size": WINDOW,
                    "grid_file_pointer": FILE, "regular_bounds_app_local": first_bounds,
                    "edge_file_pointer": EDGE_FILE, "edge_bounds_app_local": edge_bounds,
                    "list_bounds_app_local": list_bounds,
                }, indent=2) + "\n")
        except Exception as failure:
            raise AssertionError(f"{failure}\nNative file-context trace:\n{log.read_text()}") from failure
        finally:
            if ptr is not None:
                ptr.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)
            if out is not None:
                (out / "native.log").write_text(log.read_text())


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--theme", choices=("light", "dark"), action="append")
    ap.add_argument("--out", type=Path, help="new destination for native 1× captures")
    args = ap.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "run only in isolated Xvfb"
    assert (ROOT / "target/debug/veyra-compositor").is_file(), "build Veyra first"
    out = args.out.resolve() if args.out else None
    if out is not None:
        out.mkdir(parents=True, exist_ok=False)
    for theme in args.theme or ("light", "dark"):
        dest = out / theme if out is not None else None
        if dest is not None:
            dest.mkdir()
        with tempfile.TemporaryDirectory(prefix=f"veyra-file-context-{theme}-") as stage:
            exercise(Path(stage), theme, dest)
        print(f"PASS: file context {theme}: real file, all four file hover rows, enabled commands, filtered text/image/metadata Quick Look, "
              "folder and blank menus in both views, checked row, edge clamp, Escape/outside, no mutation", flush=True)


if __name__ == "__main__":
    main()
