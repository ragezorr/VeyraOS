#!/usr/bin/env python3
"""Native single regular-file Trash/Restore, in private HOME/XDG and Xvfb."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time
from urllib.parse import quote_from_bytes, unquote_to_bytes

from desktop_smoke import wait_log
from file_context_smoke import BOUNDS, TRACE, panel_box, rmb
from file_menu_smoke import ROOT, blue_count, prepare
from nested_smoke import Pointer
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen

NAME = "01 — Отчёт 100% №1.txt"
OTHER = "02 — Контроль.txt"
FOLDER_NAME = "Локальный пример"
PAYLOAD = "Данные одноразового файла корзины\n".encode()
OTHER_DATA = b"another fixture; never selected for trash"
OCCUPIED = b"replacement file occupying original path; never overwrite"
HOME = (80, 113)
TRASH = (80, 241)
FOLDER = (242, 146)
FIRST = (350, 146)
SECOND = (457, 146)
TRASH_FIRST = (242, 146)
BLANK = (733, 310)
TRASH_Y, RESTORE_Y = 135, 16
MUT = "files mutation status="
LIST = "files trash listed="
COUNT = "files selection count="


def startup_wait(proc, logfile, token, count=1):
    # Cold shader/font warm-up can exceed the 4 s interactive deadline on a
    # software renderer, especially when another independent fixture is active.
    deadline = time.monotonic() + 25
    while time.monotonic() < deadline and proc.poll() is None:
        text = logfile.read_text()
        if text.count(token) >= count:
            return text
        time.sleep(.05)
    raise AssertionError(f"missing startup marker {token}: {logfile.read_text()}")


def exact_file(path):
    state = path.lstat()
    assert not path.is_symlink() and path.is_file()
    return state.st_dev, state.st_ino, path.read_bytes()


def tmp_entries(path):
    return set(path.iterdir()) if path.is_dir() else set()


def setup(stage, theme):
    env = prepare(stage, theme)
    home = Path(env["HOME"])
    assert home == stage / "home" and home.stat().st_mode & 0o777 == 0o700
    fixture = home / "fixture"
    (stage / "fixture").rename(fixture)
    for file in fixture.glob("*.txt"):
        file.unlink()
    (fixture / NAME).write_bytes(PAYLOAD)
    (fixture / OTHER).write_bytes(OTHER_DATA)
    (fixture / FOLDER_NAME / "child.txt").write_bytes(b"folder is not in this slice")
    link = fixture / "00 — Ссылка.txt"
    link.symlink_to(fixture / OTHER)
    xdg = fixture / ".data"
    xdg.mkdir(mode=0o700, parents=True)
    env.update(VEYRA_FILES_START_DIR=str(fixture), XDG_DATA_HOME=str(xdg), XKB_DEFAULT_LAYOUT="us")
    return env, fixture, link, xdg / "Trash"


def exercise(stage, theme, output):
    env, fixture, link, trash = setup(stage, theme)
    env["VEYRA_WINDOW_MOTION_TRACE"] = "1"
    original = fixture / NAME
    expected = exact_file(original)
    other = exact_file(fixture / OTHER)
    folder_child = exact_file(fixture / FOLDER_NAME / "child.txt")
    link_stat = link.lstat()
    info_dir, files_dir = trash / "info", trash / "files"
    logfile = stage / "native.log"
    process = None
    pointer = None
    with logfile.open("w") as log:
        try:
            def start():
                nonlocal process, pointer
                before = logfile.read_text()
                process = subprocess.Popen(
                    [ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
                    cwd=ROOT, env=env, stdout=log, stderr=log, text=True,
                )
                for token in ("VEYRA_WAYLAND_DISPLAY=", "desktop frame ready 1000x670",
                              "ready=708x413", "client surface mapped 708x413",
                              "window motion settled kind=first-map"):
                    startup_wait(process, logfile, token, before.count(token)+1)
                startup = logfile.read_text()[len(before):]
                sock = Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$", startup, re.M)[1])
                pointer = Pointer()
                pointer.focus_outer()
                return sock

            def stop(sock):
                nonlocal process, pointer
                pointer.close()
                pointer = None
                process.terminate()
                assert process.wait(timeout=5) == 0 and not sock.parent.exists()
                process = None

            def event(action, *tokens):
                before = logfile.read_text()
                action()
                for token in tokens:
                    wait_log(process, logfile, token, before.count(token)+1)
                return logfile.read_text()[len(before):]

            def quiet(action, *deny):
                before = logfile.read_text()
                action()
                time.sleep(.20)
                delta = logfile.read_text()[len(before):]
                assert not any(value in delta for value in deny), delta
                return delta

            def grab(label=None):
                # Keep the pointer within Files during an in-window modal menu.
                time.sleep(.20)
                image = read_screen(draw_mouse=False)
                if label:
                    snapshot_if_requested(output, label, image)
                return image

            def menu(point, kind, height):
                delta = event(lambda: rmb(pointer, point), TRACE + "open=true")
                assert TRACE + "kind=" + kind in delta, delta
                box = panel_box(tuple(map(int, BOUNDS.findall(delta)[-1])))
                x, y, right, bottom = box
                assert right-x == 184 and bottom-y == height, (kind, box, delta)
                assert 30 <= x < right <= 738 and 34 <= y < bottom <= 447, box
                return box

            def close_menu():
                event(lambda: pointer.key("Escape"), TRACE + "open=false")

            def action_point(bounds, y_offset):
                return bounds[0]+48, bounds[1]+y_offset

            def no_trash_changed():
                assert not tmp_entries(files_dir)
                assert not [path for path in tmp_entries(info_dir) if path.suffix == ".trashinfo"]

            def unchanged_other_data():
                assert exact_file(fixture / OTHER) == other
                assert exact_file(fixture / FOLDER_NAME / "child.txt") == folder_child
                assert link.is_symlink() and link.readlink() == fixture / OTHER
                assert link.lstat().st_ino == link_stat.st_ino

            def item_kept():
                info = [path for path in tmp_entries(info_dir) if path.suffix == ".trashinfo"]
                assert len(info) == 1 and info[0].is_file() and not info[0].is_symlink(), info
                entries = info[0].read_bytes().splitlines()
                assert entries[0] == b"[Trash Info]"
                raw_path = [line.partition(b"=")[2] for line in entries if line.startswith(b"Path=")]
                assert len(raw_path) == 1
                assert unquote_to_bytes(raw_path[0]) == os.fsencode(original)
                assert any(line.startswith(b"DeletionDate=") for line in entries)
                payload = files_dir / info[0].name.removesuffix(".trashinfo")
                assert exact_file(payload) == expected
                return payload, info[0]

            def enter_trash(count):
                event(lambda: pointer.click(*TRASH), LIST + str(count))

            def safe_trash_blank(exercise_modes=False):
                blank = menu(BLANK, "trash-blank-grid", 116)
                if exercise_modes:
                    grab("trash-empty-context")
                    for index, offset in enumerate((16, 38, 69)):
                        event(lambda: pointer.move(*action_point(blank, offset)), TRACE + f"hover={index}")
                    # Empty Trash is genuinely disabled when no records exist.
                    quiet(lambda: pointer.click(*action_point(blank, 100)), "files trash empty confirm", TRACE+"action=empty-trash", MUT)
                    event(lambda: pointer.click(*action_point(blank, 38)), "view=list")
                    list_blank = menu(BLANK, "trash-blank-list", 116)
                    event(lambda: pointer.click(*action_point(list_blank, 16)), "view=grid")
                    search_blank = menu(BLANK, "trash-blank-grid", 116)
                    event(lambda: pointer.click(*action_point(search_blank, 69)), "search=active")
                    pointer.key("Escape")
                else:
                    close_menu()
                quiet(lambda: pointer.key("Delete"), TRACE + "open=true", TRACE + "action=", MUT)

            sock = start()
            enter_trash(0)
            grab("trash-empty")
            safe_trash_blank(exercise_modes=True)
            no_trash_changed()
            # Inventory proves the symlink was not considered a regular visible file.
            event(lambda: pointer.click(*HOME), "nav depth=0 entries=3 unavailable=false")
            assert exact_file(original) == expected
            folder_menu = menu(FOLDER, "folder", 206)
            # Folder Trash is now actionable. Verify the real target hover,
            # but do not mutate this older single-file fixture.
            event(lambda: pointer.move(*action_point(folder_menu, 113)), TRACE + "hover=4")
            assert exact_file(fixture / FOLDER_NAME / "child.txt") == folder_child
            # Escape without selecting the action.
            if logfile.read_text().rfind(TRACE + "open=true") > logfile.read_text().rfind(TRACE + "open=false"):
                close_menu()
            blank_menu = menu(BLANK, "blank-grid", 191)
            # This is Move here, not deletion; the empty clipboard is not actionable.
            quiet(lambda: pointer.click(*action_point(blank_menu, 144)), TRACE + "action=", MUT)
            close_menu()

            event(lambda: pointer.click(*FIRST), COUNT + "1")
            pointer.hold_key("Control_L", 1)
            try:
                event(lambda: pointer.click(*SECOND), COUNT + "2")
            finally:
                pointer.hold_key("Control_L", 0)
            group = menu(FIRST, "file", 228)
            grab("trash-group-enabled")
            group_point = action_point(group, TRASH_Y)
            event(lambda: pointer.move(*group_point), TRACE + "hover=5")
            # No mutation on hover or Esc, only a released command acts.
            close_menu()
            assert exact_file(original) == expected
            unchanged_other_data()
            no_trash_changed()
            group = menu(FIRST, "file", 228)
            event(lambda: pointer.click(*action_point(group, TRASH_Y)), "files batch trash confirmed=2 total=2 outcome=Trashed")
            assert not original.exists() and not (fixture / OTHER).exists()
            enter_trash(2)
            event(lambda: pointer.click(*TRASH_FIRST), COUNT + "1")
            pointer.hold_key("Control_L", 1)
            try:
                event(lambda: pointer.click(*FIRST), COUNT + "2")
            finally:
                pointer.hold_key("Control_L", 0)
            group = menu(TRASH_FIRST, "trash", 32)
            grab("restore-group-enabled")
            event(lambda: pointer.click(*action_point(group, RESTORE_Y)), "files batch restore confirmed=2 total=2 outcome=Restored")
            assert exact_file(original) == expected
            unchanged_other_data()
            no_trash_changed()
            event(lambda: pointer.click(*HOME), "nav depth=0 entries=3 unavailable=false")
            event(lambda: pointer.click(*FIRST), COUNT + "1")
            pointer.hold_key("Control_L", 1)
            try:
                event(lambda: pointer.click(*SECOND), COUNT + "2")
            finally:
                pointer.hold_key("Control_L", 0)
            group = menu(FIRST, "file", 228)
            event(lambda: pointer.click(*action_point(group, TRASH_Y)), "files batch trash confirmed=2 total=2 outcome=Trashed")
            enter_trash(2)
            event(lambda: pointer.click(*TRASH_FIRST), COUNT + "1")
            pointer.hold_key("Control_L", 1)
            try:
                event(lambda: pointer.click(*FIRST), COUNT + "2")
            finally:
                pointer.hold_key("Control_L", 0)
            group = menu(TRASH_FIRST, "trash", 32)
            # Conflict on the second item: first is committed, second and its provenance stay in Trash.
            (fixture / OTHER).write_bytes(OCCUPIED)
            event(lambda: pointer.click(*action_point(group, RESTORE_Y)), "files batch restore confirmed=1 total=2 outcome=AlreadyExists")
            assert exact_file(original) == expected and (fixture / OTHER).read_bytes() == OCCUPIED
            assert len(tmp_entries(files_dir)) == len(tmp_entries(info_dir)) == 1
            (fixture / OTHER).unlink()  # exclusively the synthetic collision above
            restore = menu(TRASH_FIRST, "trash", 32)
            event(lambda: pointer.click(*action_point(restore, RESTORE_Y)), MUT + "restored")
            unchanged_other_data()
            no_trash_changed()
            event(lambda: pointer.click(*HOME), "nav depth=0 entries=3 unavailable=false")

            # Single-file command is modal: Escape and outside never delete.
            event(lambda: pointer.click(*FIRST), COUNT + "1")
            item = menu(FIRST, "file", 228)
            grab("trash-command-idle")
            event(lambda: pointer.move(*action_point(item, TRASH_Y)), TRACE + "hover=5")
            grab("trash-command-hover")
            close_menu()
            assert exact_file(original) == expected
            item = menu(FIRST, "file", 228)
            quiet(lambda: pointer.click(49, 60), TRACE + "action=trash", MUT)
            assert process.poll() is None and exact_file(original) == expected
            item = menu(FIRST, "file", 228)
            pointer.move(*action_point(item, TRASH_Y))
            quiet(lambda: pointer.button(1), TRACE + "action=trash", MUT)
            assert exact_file(original) == expected
            event(lambda: pointer.button(0), TRACE + "action=trash", MUT + "trashed")
            assert not original.exists()
            payload, info = item_kept()
            info_bytes = info.read_bytes()
            unchanged_other_data()
            enter_trash(1)
            grab("trash-with-file")
            safe_trash_blank()
            stop(sock)

            # Fresh compositor/Files launch using the same disposable HOME/XDG.
            # Original inode and persisted metadata must survive the restart.
            sock = start()
            assert not original.exists()
            assert item_kept() == (payload, info) and info.read_bytes() == info_bytes
            enter_trash(1)
            grab("trash-after-restart")
            original.write_bytes(OCCUPIED)
            occupant = exact_file(original)
            assert occupant[:2] != expected[:2]
            restore = menu(TRASH_FIRST, "trash", 32)
            grab("trash-restore-idle")
            point = action_point(restore, RESTORE_Y)
            event(lambda: pointer.move(*point), TRACE + "hover=0")
            grab("trash-restore-hover")
            event(lambda: pointer.click(*point), TRACE + "action=restore", MUT + "already-exists")
            assert exact_file(original) == occupant
            assert item_kept() == (payload, info) and info.read_bytes() == info_bytes
            grab("trash-restore-collision")
            original.unlink()  # only our own collision fixture
            restore = menu(TRASH_FIRST, "trash", 32)
            event(lambda: pointer.click(*action_point(restore, RESTORE_Y)),
                  TRACE + "action=restore", MUT + "restored")
            assert exact_file(original) == expected
            assert not payload.exists() and not info.exists()
            unchanged_other_data()
            grab("trash-after-restore")
            safe_trash_blank()
            no_trash_changed()
            event(lambda: pointer.click(*HOME), "nav depth=0 entries=3 unavailable=false")
            grab("restored-original-folder")

            # A valid standard-looking pair made by someone else is not
            # authorized for restoration by this Veyra slice.
            foreign_name = "foreign-document.txt"
            foreign_payload = files_dir / foreign_name
            foreign_info = info_dir / (foreign_name + ".trashinfo")
            foreign_original = fixture / "never-created.txt"
            foreign_payload.write_bytes(b"ordinary foreign Trash fixture")
            foreign_info.write_text(
                "[Trash Info]\nPath="
                + quote_from_bytes(os.fsencode(foreign_original))
                + "\nDeletionDate=2026-01-20T12:20:00\n"
            )
            foreign_before = exact_file(foreign_payload), exact_file(foreign_info)
            event(lambda: pointer.click(*TRASH), LIST + "0 unavailable=1")
            grab("trash-unverified-not-actionable")
            safe_trash_blank()
            assert (exact_file(foreign_payload), exact_file(foreign_info)) == foreign_before
            assert not foreign_original.exists()
            stop(sock)
        except Exception as error:
            raise AssertionError(f"{error}\n{logfile.read_text()}") from error
        finally:
            if pointer:
                pointer.close()
            if process and process.poll() is None:
                process.terminate()
                process.wait(timeout=5)
            if output:
                (output / "native.log").write_text(logfile.read_text())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--theme", choices=("light", "dark"))
    args = parser.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "run only in isolated 1000×670 Xvfb"
    for theme in (args.theme,) if args.theme else ("light", "dark"):
        output = args.out / theme if args.out else None
        if output:
            output.mkdir(parents=True, exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-private-trash-") as stage:
            exercise(Path(stage), theme, output)
        print(f"PASS native single and grouped Trash/Restore {theme}: inode, encoded original path, "
              "restart, no overwrite, group restore conflict and exact prior contents; folder/link/empty guards", flush=True)


if __name__ == "__main__":
    main()
