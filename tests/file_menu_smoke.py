#!/usr/bin/env python3
"""Native 1× menu-bar «Файл» smoke with real Files and isolated Xvfb."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess as p
import tempfile
import time

from desktop_smoke import wait_log
from nested_smoke import Pointer
from notes_smoke import keys
from notification_banner_smoke import changes, snapshot_if_requested, unchanged_desktop
from settings_smoke import read_screen, pixel

ROOT = Path(__file__).resolve().parents[1]
ANCHOR = re.compile(r"desktop file menu anchor (\d+),(\d+)")
MENU = "desktop file menu open="
HOVER = "desktop file menu hover="
PARK = (530, 521)
FILES_CLOSE = (49, 60)  # shared Files traffic light at (19,26) from client origin (30,34)
FAR = (454, 36, 733, 178)
HOVER_ROWS = [(0, 42), (1, 65), (4, 119), (5, 142)]
RENAME_Y = 97
DEFAULT = "папка без названия"
DISPATCH = "desktop file menu action="


def wait_frame(predicate, complaint):
    # The trace is emitted before the corresponding GPU submission.
    time.sleep(0.20)
    deadline = time.monotonic() + 4
    while time.monotonic() < deadline:
        frame = read_screen(draw_mouse=False)
        if predicate(frame):
            return frame
    raise AssertionError(complaint)


def blue_count(frame, box):
    x0, y0, x1, y1 = box
    return sum(
        b >= 150 and b - r >= 55 and g - r >= 20
        for r, g, b in (pixel(frame, x, y)
                        for y in range(y0, y1) for x in range(x0, x1))
    )


def prepare(stage, theme):
    for name in ("runtime", "home", "config", "data", "cache", "fixture"):
        (stage / name).mkdir(mode=0o700)
    (stage / "appearance").write_text(theme + "\n")
    (stage / "fixture/Локальный пример").mkdir()
    for i in range(12):
        (stage / "fixture" / f"{i+1:02d} — Элемент проверки.txt").write_text("Disposable visual fixture\n")
    env = {k: v for k, v in os.environ.items() if not k.startswith(("VEYRA_", "WAYLAND_"))}
    env.update(
        HOME=str(stage / "home"), XDG_RUNTIME_DIR=str(stage / "runtime"),
        XDG_CONFIG_HOME=str(stage / "config"), XDG_DATA_HOME=str(stage / "data"),
        XDG_CACHE_HOME=str(stage / "cache"), LIBGL_ALWAYS_SOFTWARE="1",
        WINIT_UNIX_BACKEND="x11", WINIT_X11_SCALE_FACTOR="1",
        VEYRA_SESSION_THEME_FILE=str(stage / "appearance"), VEYRA_SYSTEM_THEME=theme,
        VEYRA_FILES_START_DIR=str(stage / "fixture"), VEYRA_DESKTOP_TRACE="1",
        VEYRA_FILES_TRACE="1",
        # This historical fixture asserts the old three-icon coordinates
        # and close-as-exit contract; new Dock acceptance explicitly
        # removes these opt-outs, exercising the real default.
        VEYRA_DOCK_SYSTEM_ITEMS="0", VEYRA_NATIVE_LIFECYCLE="legacy",
    )
    return env


def exercise(stage, theme, out):
    log = stage / "native.log"
    with log.open("w") as output:
        proc = p.Popen([ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
                       cwd=ROOT, env=prepare(stage, theme), stdout=output, stderr=output, text=True)
        ptr = None
        try:
            trace = wait_log(proc, log, "VEYRA_WAYLAND_DISPLAY=")
            sock = Path(re.search(r"VEYRA_WAYLAND_DISPLAY=(.+)", trace)[1])
            assert sock.is_socket()
            wait_log(proc, log, "desktop frame ready 1000x670")
            trace = wait_log(proc, log, "client surface mapped 708x413")
            pid = int(re.findall(r"dock launch local\.veyra\.Files pid=(\d+)", trace)[-1])
            child_exit = f"desktop child exit pid={pid} "
            ptr = Pointer()
            ptr.focus_outer()
            # Initial Desktop and then the active Files client have distinct
            # title widths. Wait for the second anchor before taking baseline.
            trace = wait_log(proc, log, "desktop file menu anchor", 2)
            ax, ay = tuple(map(int, ANCHOR.findall(trace)[-1]))
            row_x = ax + 48
            body = (ax - 9, 31, ax + 120, 153)
            if out is not None:
                (out / "native-metadata.json").write_text(json.dumps({
                    "theme": theme, "logical_size": [1000, 670], "physical_size": [1000, 670],
                    "dpr": 1, "file_anchor": [ax, ay],
                    "hover_points": [[row_x, y] for _, y in HOVER_ROWS],
                }, indent=2) + "\n")
            row_boxes = [((row_x - 23), y - 6, (row_x + 85), y + 7) for _, y in HOVER_ROWS]
            ptr.move(*PARK)
            time.sleep(.27)
            base = read_screen(draw_mouse=False)
            snapshot_if_requested(out, "native-base", base)

            def click(point, token=None):
                old = log.read_text()
                ptr.click(*point)
                if token:
                    return wait_log(proc, log, token, old.count(token) + 1)
                return log.read_text()

            def open_menu():
                click((ax, ay), MENU + "true")
                return wait_frame(
                    lambda f: changes(base, f, body) > 1000,
                    "native File menu did not paint",
                )

            def restore(label):
                ptr.move(*PARK)
                return wait_frame(lambda f: unchanged_desktop(base, f), label)

            # The neighboring controls now intentionally open their own
            # menus; switching and blank-bar behavior live in app_menu_smoke.
            default = open_menu()
            assert changes(base, default, FAR) == 0, "menu changed the far desktop"
            assert HOVER not in log.read_text(), "default state unexpectedly hovered"
            snapshot_if_requested(out, "native-default", default)

            for j, ((index, y), box) in enumerate(zip(HOVER_ROWS, row_boxes)):
                marker = HOVER + str(index)
                before = log.read_text().count(marker)
                ptr.move(row_x, y)
                wait_log(proc, log, marker, before + 1)
                hovered = wait_frame(
                    lambda f: blue_count(f, box) - blue_count(default, box) > 250,
                    f"row {index} hover did not show a blue fill",
                )
                for k, other in enumerate(row_boxes):
                    if k != j:
                        assert blue_count(hovered, other) <= blue_count(default, other) + 25, (
                            "hover smear across menu items", index, j,
                        )
                assert changes(hovered, default, FAR) == 0
                snapshot_if_requested(out, f"native-hover-{index}", hovered)

            before = log.read_text().count(HOVER + "none")
            ptr.move(*PARK)
            wait_log(proc, log, HOVER + "none", before + 1)
            wait_frame(
                lambda f: changes(f, default, body) == 0,
                "leaving rows did not restore default frame",
            )
            before = log.read_text().count(MENU + "false")
            ptr.key("Escape")
            wait_log(proc, log, MENU + "false", before + 1)
            restore("Escape did not restore the actual Files background")

            open_menu()
            click((row_x, HOVER_ROWS[1][1]), MENU + "false")
            restore("visual-only row click changed Files rather than simply closing the menu")
            assert child_exit not in log.read_text()
            open_menu()
            click((ax, ay), MENU + "false")
            restore("second File click did not restore the desktop")
            open_menu()
            trace = click(FILES_CLOSE, MENU + "false")
            assert child_exit not in trace, "menu dismiss clicked through into Files close"
            restored = restore("outside dismissal did not restore the underlying program")
            assert child_exit not in log.read_text(), "outside click closed actual Files"
            snapshot_if_requested(out, "native-restored", restored)
            # Unselected Rename is visually disabled, stays unhovered and cannot
            # dispatch. Press/release is consumed by the still-open menu.
            default = open_menu()
            mark = (row_x - 23, RENAME_Y - 6, row_x + 85, RENAME_Y + 7)
            ptr.move(row_x, RENAME_Y)
            check = wait_frame(lambda f: changes(f, default, body) == 0,
                               "disabled Rename changed pixels on hover")
            assert blue_count(check, mark) <= blue_count(default, mark)
            click((row_x, RENAME_Y))
            assert DISPATCH not in log.read_text()
            before = log.read_text().count(MENU + "false")
            ptr.key("Escape")
            wait_log(proc, log, MENU + "false", before + 1)

            folder = stage / "fixture" / DEFAULT
            open_menu()
            click((row_x, HOVER_ROWS[0][1]), DISPATCH + "new-folder sent=true")
            wait_log(proc, log, "files inline edit=created")
            assert folder.is_dir()
            ptr.key("Escape")
            wait_log(proc, log, "files inline edit=canceled")
            assert folder.is_dir()
            click((ax, ay), MENU + "true")
            click((row_x, RENAME_Y), DISPATCH + "rename sent=true")
            wait_log(proc, log, "files inline edit=rename")
            keys(ptr, "menurenamed")
            ptr.key("Return")
            wait_log(proc, log, "files mutation status=renamed")
            assert not folder.exists()
            assert (folder.parent / "menurenamed").is_dir()

            # Prove the protected coordinate really belongs to a live Files
            # close button, not to a harmless wallpaper or inert row.
            click(FILES_CLOSE, child_exit)
            trace = log.read_text()
            if len(ANCHOR.findall(trace)) < 3:
                trace = wait_log(proc, log, "desktop file menu anchor", 3)
            desktop_x, desktop_y = tuple(map(int, ANCHOR.findall(trace)[-1]))
            before = trace.count(DISPATCH)
            click((desktop_x, desktop_y), MENU + "true")
            click((desktop_x + 48, 42), MENU + "false")
            assert log.read_text().count(DISPATCH) == before, "inactive menu dispatched a Files action"

            proc.terminate()
            assert proc.wait(timeout=5) == 0
            assert not sock.parent.exists()
        except Exception as failure:
            raise AssertionError(f"{failure}\nNative File menu trace:\n{log.read_text()}") from failure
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
        with tempfile.TemporaryDirectory(prefix=f"veyra-file-menu-{theme}-") as d:
            exercise(Path(d), theme, out)
        print(f"PASS: File menu {theme}: native hover/disabled, create and rename, inactive, Escape and safe outside click",
              flush=True)


if __name__ == "__main__":
    main()
