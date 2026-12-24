#!/usr/bin/env python3
"""Reopen the same hidden copy via the real Window menu, in both themes."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile

from desktop_smoke import wait_log
from file_copy_progress_window_smoke import (
    BATCH, BYTES, CLOSE, HIDDEN, MAPPED, NAMES, OPEN, PLACED, STOPPED,
    encode_frame, syntax_of_progress_surface, wait_fast,
)
from file_batch_copy_smoke import DESKTOP, DOCUMENTS, HOME, ROOT, exact_file, prepare_batch, row
from nested_smoke import Pointer
from notes_smoke import chord
from notification_motion_smoke import FrameProbe, fast_click

MENU = "desktop window menu "
RESTORED = "files copy progress restored group="
BYTES_RE = re.compile(r"files copy progress bytes=(\d+) total=(\d+)")
ANCHOR = re.compile(MENU + r"anchor (\d+),(\d+)")
CONFLICT = "files batch conflict open=true"
SIZE = (1000, 670)


def exercise(stage, theme, output):
    root, env = prepare_batch(stage, theme)
    for name in NAMES[:2]:
        with (root / name).open("wb") as file:
            file.truncate(BYTES)
    expected = {name: exact_file(root / name) for name in NAMES}
    occupant_path = root / "Documents" / NAMES[-1]
    occupant = exact_file(occupant_path)
    env["WAYLAND_DEBUG"] = "client"
    log = stage / "native.log"
    with log.open("w") as stream:
        process = subprocess.Popen(
            [ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
            cwd=ROOT, env=env, stdout=stream, stderr=stream, text=True,
        )
        pointer = None
        try:
            wait_log(process, log, "client surface mapped 708x413")
            text = wait_log(process, log, MENU + "anchor", 2)
            ax, ay = tuple(map(int, ANCHOR.findall(text)[-1]))
            # Window menu begins at y=25.5. Two 23px rows and a 9px separator
            # follow the 5px inset; the new entry's center is at y=98.
            trigger = ax, ay
            action_row = ax + 17, 98
            pointer = Pointer()
            pointer.focus_outer()
            frame = FrameProbe(pointer)

            def painted_progress(x, y):
                # Confirm this is the composited copy window, not merely a logged
                # client attach before the renderer has drawn the next frame.
                shot = frame.read((0, 0, *SIZE)) if output else None
                if shot:
                    stride, pixels = shot
                    blue = (pixels[((y + 54) * stride + px * 4):][:3]
                            for px in range(x + 68, x + 112))
                else:
                    _, pixels = frame.read((x + 68, y + 54, 44, 1))
                    blue = (pixels[px:px+3] for px in range(0, len(pixels), 4))
                if sum((b >= 145 and b - r >= 60 and g - r >= 28) for b, g, r in blue) < 40:
                    return None
                return shot or True

            def current():
                return log.read_text()

            def event(action, marker):
                before = current()
                action()
                return wait_log(process, log, marker, before.count(marker) + 1)[len(before):]

            def fast_action(action, marker):
                before = len(current())
                action()
                return wait_fast(
                    lambda: (delta if marker in (delta := current()[before:]) else None),
                    f"expected {marker!r}",
                )

            def paste():
                for name, down in (("Control_L", 1), ("v", 1), ("v", 0), ("Control_L", 0)):
                    code = pointer.lib.XKeysymToKeycode(
                        pointer.d, pointer.lib.XStringToKeysym(name.encode())
                    )
                    pointer.test.XTestFakeKeyEvent(pointer.d, code, down, 0)
                pointer.lib.XFlush(pointer.d)

            def hide_progress():
                start = len(current())
                paste()
                ready = wait_fast(
                    lambda: (
                        delta if MAPPED in (delta := current()[start:])
                        and PLACED.search(delta) and "client surface mapped 405x84" in delta
                        else None
                    ),
                    "copy progress never reached first real Wayland frame",
                )
                assert BATCH not in ready, ready
                x, y, focus = PLACED.findall(ready)[0]
                assert focus == "true"
                fast_action(
                    lambda: fast_click(pointer, (int(x) + CLOSE[0], int(y) + CLOSE[1])),
                    HIDDEN,
                )
                return start

            def open_window_menu():
                fast_action(lambda: fast_click(pointer, trigger), MENU + "open=true")

            def absent():
                start = len(current())
                open_window_menu()
                pointer.move(*action_row)
                fast_action(lambda: fast_click(pointer, action_row), MENU + "open=false")
                delta = current()[start:]
                assert MENU + "hover=3" not in delta, delta
                assert "action=show-copy-progress" not in delta and OPEN not in delta, delta

            def matches_copy(path, name):
                value = exact_file(path)
                return (value[0] != expected[name][0]
                        and (value[2], value[-1]) == (expected[name][2], expected[name][-1]))

            absent()
            event(lambda: chord(pointer, "2"), "view=list")
            event(lambda: pointer.click(*row(4)), "files selection count=1")
            pointer.hold_key("Shift_L", 1)
            try:
                event(lambda: pointer.click(*row(6)), "files selection count=3")
            finally:
                pointer.hold_key("Shift_L", 0)
            event(lambda: chord(pointer, "c"), "files clipboard status=batch-copied count=3")
            event(lambda: pointer.click(*DESKTOP), "nav depth=1")

            start = hide_progress()
            already = current()[start:]
            before_hide, _ = already.split(HIDDEN, 1)
            known = [int(value) for value, _ in BYTES_RE.findall(before_hide)]
            floor = max(known, default=0)
            open_window_menu()
            # Demonstrate actual worker progress while the child is gone.
            def advanced_while_hidden():
                delta = current()[start:].split(HIDDEN, 1)[1]
                assert BATCH not in delta, "copy finished before the menu could be exercised"
                return any(int(value) > floor for value, _ in BYTES_RE.findall(delta))

            wait_fast(advanced_while_hidden, "worker advanced no bytes while progress was hidden")
            offset = len(current())
            pointer.test.XTestFakeMotionEvent(pointer.d, -1, *action_row, 0)
            pointer.lib.XFlush(pointer.d)
            wait_fast(lambda: MENU + "hover=3" in current()[offset:], "missing live row hover")
            menu_frame = frame.read((0, 0, *SIZE)) if output else None
            reopened = fast_action(lambda: fast_click(pointer, action_row), RESTORED)
            assert MENU + "action=show-copy-progress sent=true" in reopened, reopened
            match = re.search(RESTORED + r"(\d+) bytes=(\d+)", reopened)
            assert match and int(match[2]) > floor, reopened
            print(f"{theme}: reopened batch {match[1]} at {int(match[2]):,} bytes "
                  f"(last observed before hiding {floor:,})", flush=True)
            # The configure/attach may have happened just after the action.
            wait_fast(
                lambda: (tail if current()[start:].count(MAPPED) == 2
                         and len(PLACED.findall(tail := current()[offset:])) >= 1 else None),
                "no second real progress surface after reopen",
            )
            new_x, new_y, _ = PLACED.findall(current()[offset:])[-1]
            restored_frame = wait_fast(
                lambda: painted_progress(int(new_x), int(new_y)),
                "the reopened child never composited its nonzero blue progress track",
            )
            done = wait_log(process, log, BATCH + " copied=3 failed=0")
            first_group = done[start:]
            identity = syntax_of_progress_surface(done, first_group)
            assert first_group.count(OPEN) == 2 and first_group.count(RESTORED) == 1, first_group
            assert len(PLACED.findall(first_group)) == 2, first_group
            assert (new_x, new_y) == PLACED.findall(first_group)[0][:2]
            assert all(matches_copy(root / "Desktop" / name, name) for name in NAMES)
            absent()
            if output:
                encode_frame(output, "window-menu-copy-live", menu_frame)
                encode_frame(output, "copy-progress-reopened", restored_frame)
            print(f"{theme}: second XDG surface {identity[2]} maps to Files parent {identity[1]}", flush=True)

            # Hiding does not bury conflicts. The native dialog is still actionable
            # through Escape, and the transfer cannot be reopened over it.
            event(lambda: pointer.click(*HOME), "nav depth=0")
            event(lambda: pointer.click(*DOCUMENTS), "nav depth=1")
            second = hide_progress()
            wait_log(process, log, CONFLICT)
            absent()
            cancelled = event(lambda: pointer.key("Escape"), STOPPED)
            assert "files batch conflict choice=stop" in cancelled, cancelled
            latter = current()[second:]
            assert latter.count(OPEN) == 1 and RESTORED not in latter, latter
            assert exact_file(occupant_path) == occupant
            assert all(matches_copy(root / "Documents" / name, name) for name in NAMES[:2])
            assert expected == {name: exact_file(root / name) for name in NAMES}
            print(f"{theme}: hidden copy conflict stayed reachable, Escape stopped, occupant untouched", flush=True)
            process.terminate()
            assert process.wait(timeout=5) == 0
        except Exception as error:
            if output:
                (output / "failure.log").write_text(log.read_text())
            raise AssertionError(f"{error}\n{log.read_text()[-10000:]}") from error
        finally:
            if pointer:
                pointer.close()
            if process.poll() is None:
                process.terminate()
                process.wait(timeout=5)
            if output:
                (output / "native.log").write_text(log.read_text())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--theme", choices=("light", "dark"))
    parser.add_argument("--tmp-root", type=Path, default=Path("/var/tmp"))
    args = parser.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "only on private 1000×670 Xvfb"
    for theme in (args.theme,) if args.theme else ("light", "dark"):
        output = args.out / theme if args.out else None
        if output:
            output.mkdir(parents=True, exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-reopen-copy-", dir=args.tmp_root) as stage:
            exercise(Path(stage), theme, output)
        print("PASS reopen same active native copy", theme, flush=True)


if __name__ == "__main__":
    main()
