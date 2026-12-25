#!/usr/bin/env python3
"""Actual favorites menu, shortcut, restart and stale identity checks in private Xvfb."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_context_smoke import BOUNDS, TRACE, panel_box, rmb
from file_menu_smoke import ROOT, prepare
from file_trash_smoke import startup_wait
from nested_smoke import Pointer
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen


def exercise(stage, theme, output, sidebar_y, pin_button_x, unpin_button_x):
    env = prepare(stage, theme)
    env.update(VEYRA_WINDOW_MOTION_TRACE="1", VEYRA_REDUCE_MOTION="0")
    fixture = stage / "fixture"
    for item in fixture.iterdir():
        if item.is_dir():
            item.rmdir()
        else:
            item.unlink()
    folder = fixture / "A"
    folder.mkdir()
    child = folder / "original.txt"
    child.write_bytes(b"pin does not modify original folder or contents")
    (fixture / "Z.txt").write_bytes(b"untouched second fixture")
    identity = (folder.stat().st_ino, child.stat().st_ino, child.read_bytes())
    store = stage / "config/veyra-files/favorites.v1"
    stream = proc = ptr = None
    log = stage / "native.log"

    def start():
        nonlocal stream, proc, ptr
        stream = log.open("w")
        proc = subprocess.Popen(
            [ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
            cwd=ROOT, env=env, stdout=stream, stderr=stream, text=True,
        )
        for marker in ("desktop frame ready 1000x670", "client surface mapped 708x413",
                       "ready=708x413", "window motion settled kind=first-map"):
            startup_wait(proc, log, marker)
        ptr = Pointer()
        ptr.focus_outer()

    def stop():
        nonlocal stream, proc, ptr
        if ptr:
            ptr.close(); ptr = None
        if proc:
            if proc.poll() is None:
                proc.terminate()
                assert proc.wait(timeout=5) == 0
            proc = None
        if stream:
            stream.close(); stream = None

    def event(action, *markers):
        before = log.read_text()
        action()
        for marker in markers:
            wait_log(proc, log, marker, before.count(marker)+1)
        return log.read_text()[len(before):]

    def snap(label):
        if output:
            time.sleep(.2)
            snapshot_if_requested(output, label, read_screen(draw_mouse=False))

    def manage():
        ptr.hold_key("Control_L", 1)
        ptr.hold_key("Shift_L", 1)
        try:
            ptr.key("b")
        finally:
            ptr.hold_key("Shift_L", 0)
            ptr.hold_key("Control_L", 0)

    def same_payload(path):
        return path.stat().st_ino, (path / "original.txt").stat().st_ino, (path / "original.txt").read_bytes()

    try:
        start()
        # Folder grid's first cell is the selected scoped fixture A.
        opened = event(lambda: rmb(ptr, (242,146)), TRACE+"open=true")
        assert TRACE+"kind=folder" in opened, opened
        x, y, _, _ = panel_box(tuple(map(int, BOUNDS.findall(opened)[-1])))
        snap("favorite-context")
        event(lambda: ptr.click(x+60, y+190), "files favorites open")
        snap("favorite-modal")
        event(lambda: ptr.click(pin_button_x, 413), "files favorite pin")
        assert store.is_file() and store.stat().st_mode & 0o777 == 0o600
        assert store.read_text().startswith("VEYRA-FILES-FAVORITES-1\n")
        assert same_payload(folder) == identity
        snap("favorite-sidebar")
        event(lambda: ptr.click(83, sidebar_y), "files favorite open", "nav depth=1 entries=1 unavailable=false")
        snap("favorite-opened")
        assert same_payload(folder) == identity
        stop()
        # The actual restarted app must display the persisted shortcut without
        # any re-pin or mock state.
        log = stage / "restart.log"
        start()
        event(lambda: ptr.click(83, sidebar_y), "files favorite open", "nav depth=1 entries=1 unavailable=false")
        snap("favorite-restarted")
        event(lambda: ptr.click(80,112), "nav depth=0 entries=2 unavailable=false")
        # Same raw path, different real directory. The old bookmark must not
        # expose it or claim it is the previously pinned folder.
        old = fixture / "old-A"
        folder.rename(old)
        folder.mkdir()
        (folder / "replacement.txt").write_bytes(b"new identity")
        before = log.read_text().count("nav depth=1")
        event(lambda: ptr.click(83, sidebar_y), "files favorite refused")
        assert log.read_text().count("nav depth=1") == before
        snap("favorite-stale-refused")
        event(manage, "files favorites open")
        snap("favorite-stale-record")
        event(lambda: ptr.click(unpin_button_x,413), "files favorite unpin")
        assert len(store.read_text().splitlines()) == 2
        assert same_payload(old) == identity
        assert (folder / "replacement.txt").read_bytes() == b"new identity"
        assert (fixture / "Z.txt").read_bytes() == b"untouched second fixture"
        snap("favorite-unpinned")
        print(f"PASS favorites {theme}: context pin, sidebar open, restart persistence, stale refusal, explicit removal, no folder mutation", flush=True)
    except Exception as exc:
        raise AssertionError(f"{exc}\n{log.read_text()}") from exc
    finally:
        stop()
        if output:
            for filename in ("native.log","restart.log"):
                src=stage/filename
                if src.is_file():
                    (output/filename).write_text(src.read_text())


if __name__ == "__main__":
    assert os.environ.get("VEYRA_TEST_XVFB") == "1"
    parser=argparse.ArgumentParser()
    parser.add_argument("--out",type=Path)
    parser.add_argument("--sidebar-y",type=int,default=213)
    parser.add_argument("--pin-button-x",type=int,default=335)
    parser.add_argument("--unpin-button-x",type=int,default=623)
    parser.add_argument("--theme",choices=("light","dark","both"),default="both")
    args=parser.parse_args()
    for theme in ("light","dark") if args.theme=="both" else (args.theme,):
        out=args.out/theme if args.out else None
        if out:
            out.mkdir(parents=True,exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-favorites-ui-") as tmp:
            exercise(Path(tmp),theme,out,args.sidebar_y,args.pin_button_x,args.unpin_button_x)
