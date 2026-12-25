#!/usr/bin/env python3
"""Folder Trash/Restore and explicit confirmed-only purge; private HOME/XDG + isolated Xvfb."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time
from urllib.parse import quote_from_bytes

from desktop_smoke import wait_log
from file_context_smoke import BOUNDS, TRACE, panel_box, rmb
from file_menu_smoke import ROOT
from file_trash_smoke import (
    COUNT, FOLDER, FOLDER_NAME, HOME, LIST, MUT, OTHER, TRASH_FIRST,
    exact_file, setup, startup_wait, tmp_entries,
)
from nested_smoke import Pointer

TRASH = (80, 241)  # fixed group below Favorites; fixture has no native Locations
CONFIRM_OPEN = "files trash empty confirm"
CONFIRM_BUTTON = (623, 413)  # right button of the 708x413 workflow Card

def exercise(stage, theme, confirm_trace, confirm_button, context=False):
    env, fixture, link, trash = setup(stage, theme)
    env["VEYRA_WINDOW_MOTION_TRACE"] = "1"
    folder = fixture / FOLDER_NAME
    nested = folder / "nested"
    nested.mkdir()
    # Real non-UTF8 Unix name, full bytes and inode preserved.
    raw = b"raw-\xff.txt"
    child = nested / os.fsdecode(raw)
    child.write_bytes(b"folder payload with exact raw child")
    expect = exact_file(child)
    folder_inode = folder.lstat().st_ino
    untouched = exact_file(fixture / OTHER)
    files, info = trash / "files", trash / "info"
    logfile = stage / "native.log"
    proc = None
    pointer = None
    with logfile.open("w") as log:
        try:
            proc = subprocess.Popen([ROOT/"target/debug/veyra-compositor", "--desktop", "--open-files"],
                                    cwd=ROOT, env=env, stdout=log, stderr=log, text=True)
            for token in ("VEYRA_WAYLAND_DISPLAY=", "desktop frame ready 1000x670",
                          "ready=708x413", "client surface mapped 708x413",
                          "window motion settled kind=first-map"):
                startup_wait(proc, logfile, token)
            sock = Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$", logfile.read_text(), re.M)[1])
            assert sock.is_socket()
            pointer = Pointer()
            pointer.focus_outer()

            def event(action, *markers):
                before = logfile.read_text()
                action()
                for mark in markers:
                    wait_log(proc, logfile, mark, before.count(mark)+1)
                return logfile.read_text()[len(before):]

            def context_action(point, kind, offset, action_trace, *markers):
                delta=event(lambda: rmb(pointer, point), TRACE+"open=true")
                assert TRACE+"kind="+kind in delta, delta
                box=panel_box(tuple(map(int, BOUNDS.findall(delta)[-1])))
                return event(lambda:pointer.click(box[0]+48,box[1]+offset),
                             TRACE+"action="+action_trace,*markers)

            def discard_folder():
                if context:
                    context_action(FOLDER,"folder",113,"trash",MUT+"trashed")
                else:
                    event(lambda:pointer.key("Delete"),MUT+"trashed")

            def open_confirmation():
                if context:
                    context_action((733,310),"trash-blank-grid",100,"empty-trash",confirm_trace)
                else:
                    event(keys,confirm_trace)

            def keys():
                pointer.hold_key("Control_L", 1)
                pointer.hold_key("Shift_L", 1)
                try:
                    pointer.key("Delete")
                finally:
                    pointer.hold_key("Shift_L", 0)
                    pointer.hold_key("Control_L", 0)

            def trashed():
                assert not folder.exists()
                records = [p for p in info.iterdir() if p.suffix == ".trashinfo"]
                verified = [p for p in records if b"X-Veyra-Kind=directory" in p.read_bytes()]
                assert len(verified) == 1, records
                record = verified[0]
                saved = files / record.name.removesuffix(".trashinfo")
                assert saved.is_dir() and not saved.is_symlink()
                assert saved.lstat().st_ino == folder_inode
                assert exact_file(saved / "nested" / os.fsdecode(raw)) == expect
                return saved, record

            event(lambda: pointer.click(*FOLDER), COUNT+"1")
            discard_folder()
            saved, record = trashed()
            event(lambda: pointer.click(*TRASH), LIST+"1")
            delta = event(lambda: rmb(pointer, TRASH_FIRST), TRACE+"open=true")
            assert TRACE+"kind=trash" in delta, delta
            box = panel_box(tuple(map(int, BOUNDS.findall(delta)[-1])))
            event(lambda: pointer.click(box[0]+48, box[1]+16), TRACE+"action=restore", MUT+"restored")
            assert folder.lstat().st_ino == folder_inode and exact_file(child) == expect
            assert not saved.exists() and not record.exists()
            assert not tmp_entries(files) and not tmp_entries(info)

            event(lambda: pointer.click(*HOME), "nav depth=0 entries=3 unavailable=false")
            event(lambda: pointer.click(*FOLDER), COUNT+"1")
            discard_folder()
            saved, record = trashed()
            # Standard foreign record must be displayed as unavailable and never
            # become authorized merely because Empty Trash is used.
            foreign = files / "foreign-fixture"
            finfo = info / "foreign-fixture.trashinfo"
            foreign.write_bytes(b"unknown foreign trash data")
            finfo.write_text("[Trash Info]\nPath="+quote_from_bytes(os.fsencode(fixture/"never-created"))+
                             "\nDeletionDate=2026-01-20T12:20:00\n")
            foreign_before = exact_file(foreign), exact_file(finfo)
            event(lambda: pointer.click(*TRASH), LIST+"1 unavailable=1")

            open_confirmation()
            event(lambda: pointer.key("Escape"))
            assert trashed() == (saved, record)
            assert exact_file(foreign) == foreign_before[0]
            assert exact_file(finfo) == foreign_before[1]
            # Add another unknown entry while confirmation is already shown;
            # this is outside the concrete snapshot given to the worker.
            open_confirmation()
            late = files / "new-unknown-after-confirm"
            late.write_bytes(b"created after explicit confirmation opened")
            late_before = exact_file(late)
            event(lambda: pointer.click(*confirm_button),
                  "files trash empty removed=1 requested=1 outcome=Trashed",
                  LIST+"0")
            assert not saved.exists() and not record.exists()
            assert not folder.exists()
            assert set(tmp_entries(files)) == {foreign, late}
            assert set(tmp_entries(info)) == {finfo}
            assert (exact_file(foreign), exact_file(finfo)) == foreign_before
            assert exact_file(late) == late_before
            assert exact_file(fixture/OTHER) == untouched and link.is_symlink()
        except Exception as exc:
            raise AssertionError(f"{exc}\n{logfile.read_text()}") from exc
        finally:
            if pointer:
                pointer.close()
            if proc and proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)

if __name__ == "__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--theme",choices=("light","dark"), default="light")
    parser.add_argument("--context",action="store_true",help="Use real RMB commands rather than previous keyboard path")
    parser.add_argument("--confirm-trace",default=CONFIRM_OPEN)
    parser.add_argument("--confirm-button", nargs=2, type=int, default=CONFIRM_BUTTON)
    args=parser.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB")=="1","isolated Xvfb only"
    with tempfile.TemporaryDirectory(prefix="veyra-folder-empty-") as stage:
        exercise(Path(stage),args.theme,args.confirm_trace,args.confirm_button,args.context)
    print("PASS native folder raw names, restore, cancel Empty, confirmed-only removal, foreign/new records intact")
