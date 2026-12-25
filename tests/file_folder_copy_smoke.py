#!/usr/bin/env python3
"""Native folder Copy/Paste in an isolated Xvfb Files window, both themes."""
import argparse
from hashlib import sha256
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import time

from desktop_smoke import wait_log
from file_context_smoke import BOUNDS, TRACE, panel_box, prepare_fixture, rmb, tree_snapshot
from file_copy_smoke import CLIP, MUT
from file_menu_smoke import ROOT, blue_count
from nested_smoke import Pointer
from notes_smoke import chord
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen

NAME = "Локальный пример"
FOLDER = (565, 146)
FIRST_ENTRY = (242, 146)
FIRST_FILE = (673, 146)
BLANK = (733, 310)
HOME = (80, 113)
DESKTOP = (80, 138)
DOCUMENTS = (80, 163)
DOWNLOADS = (80, 188)
COPY_Y = 91
PASTE_Y = 122
MOVE_Y = 144
SELECTION = "files selection count="
FOLDER_CLIP = "files clipboard kind=folder"


def contents(folder):
    """Compare exact raw relative paths, empty directories, type and file bytes."""
    return {
        os.fsencode(path.relative_to(folder)):
        ("dir", None) if path.is_dir() else ("file", sha256(path.read_bytes()).hexdigest())
        for path in folder.rglob("*")
    }


def signature(folder):
    """Fast publication observation, followed separately by byte-level comparison."""
    return {
        os.fsencode(path.relative_to(folder)): -1 if path.is_dir() else path.stat().st_size
        for path in folder.rglob("*")
    }


def no_stage_left(parent, expected):
    """Only the stable private owner namespace may remain after a transfer."""
    names = {entry.name for entry in parent.iterdir()}
    marker_dir = ".veyra-folder-recovery-native-v1"
    assert names - {marker_dir} == set(expected), names
    if marker_dir in names:
        namespace = parent / marker_dir
        assert namespace.is_dir() and not namespace.is_symlink()
        assert namespace.stat().st_mode & 0o777 == 0o700
        assert {entry.name for entry in namespace.iterdir()} == {"owner"}
        owner = namespace / "owner"
        assert owner.is_file() and not owner.is_symlink()
        assert owner.stat().st_mode & 0o777 == 0o600 and owner.stat().st_size > 0


def exercise(stage, theme, output):
    root, env = prepare_fixture(stage, theme)
    source = root / NAME
    (source / "Пустая папка").mkdir()
    deep = source / "С подпапкой" / "Глубже"
    deep.mkdir(parents=True)
    (deep / "файл — проверка.txt").write_bytes("Вложенные данные\n".encode())
    (deep / os.fsdecode(b"raw-\xff.bin")).write_bytes(b"plain binary fixture\0\x01")
    (source / ".скрытый.txt").write_bytes(b"hidden regular file in copied folder")
    (source / "z-observer.bin").write_bytes(b"safe folder copy publication fixture\0" * 262144)
    for name in ("Desktop", "Documents", "Downloads"):
        (root / name).mkdir()
    expected = contents(source)
    expected_sizes = signature(source)
    original = tree_snapshot(source)
    whole = tree_snapshot(root)
    env["XKB_DEFAULT_LAYOUT"] = "us"

    logfile = stage / "native.log"
    with logfile.open("w") as log:
        process = subprocess.Popen(
            [ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
            cwd=ROOT, stdout=log, stderr=log, env=env, text=True,
        )
        pointer = None
        try:
            wait_log(process, logfile, "desktop frame ready 1000x670")
            wait_log(process, logfile, "ready=708x413")
            pointer = Pointer()
            pointer.focus_outer()

            def event(action, *tokens):
                before = logfile.read_text()
                action()
                for token in tokens:
                    wait_log(process, logfile, token, before.count(token) + 1)
                return logfile.read_text()[len(before):]

            def quiet(action, *denied):
                before = logfile.read_text()
                action()
                time.sleep(.20)
                delta = logfile.read_text()[len(before):]
                assert not any(token in delta for token in denied), delta
                return delta

            def capture(name=None):
                # Do not park pointer outside Files while a context menu is open:
                # the normal leave handler would dismiss the modal before capture.
                time.sleep(.20)
                image = read_screen(draw_mouse=False)
                if name:
                    snapshot_if_requested(output, name, image)
                return image

            def open_context(point, kind, height):
                trace = event(lambda: rmb(pointer, point), TRACE + "kind=" + kind)
                box = panel_box(tuple(map(int, BOUNDS.findall(trace)[-1])))
                x, y, right, bottom = box
                assert (right - x, bottom - y) == (184, height), box
                assert 30 <= x < right <= 738 and 34 <= y < bottom <= 447, box
                return box

            def open_folder(point, depth):
                x, y, _, _ = open_context(point, "folder", 206)
                event(lambda: pointer.click(x+48, y+16), TRACE + "action=folder-open", f"nav depth={depth}")

            def open_blank():
                return open_context(BLANK, "blank-grid", 191)

            def close_context():
                event(lambda: pointer.key("Escape"), TRACE + "open=false")

            def nav(point, depth):
                event(lambda: pointer.click(*point), f"nav depth={depth}")

            def move_shortcut():
                pointer.hold_key("Shift_L", 1)
                try:
                    chord(pointer, "v")
                finally:
                    pointer.hold_key("Shift_L", 0)

            def assert_muted_hover(box, offset, base, name=None):
                x, y, right, _ = box
                quiet(lambda: pointer.move(x+48, y+offset), TRACE + "hover=3\n",
                      TRACE + "hover=4\n", TRACE + "hover=5\n")
                moved = capture(name)
                region = (x+9, y+offset-7, right-9, y+offset+7)
                assert blue_count(moved, region) - blue_count(base, region) < 45, region

            # Ctrl+C arms a real folder snapshot, without changing anything on disk.
            event(lambda: pointer.click(*FOLDER), SELECTION + "1")
            event(lambda: chord(pointer, "c"), CLIP + "copied", FOLDER_CLIP)
            assert tree_snapshot(root) == whole
            event(lambda: chord(pointer, "v"), MUT + "already-exists")
            assert tree_snapshot(root) == whole, "same-folder copy overwrote or staged data"

            # Source itself and a real nested descendant are both invalid targets.
            open_folder(FOLDER, 1)
            event(lambda: chord(pointer, "v"), MUT + "refused")
            open_folder(FIRST_ENTRY, 2)
            event(lambda: chord(pointer, "v"), MUT + "refused")
            assert tree_snapshot(root) == whole, "descendant copy left changes or staging"
            nav(HOME, 0)

            # Folder context Copy uses the same snapshot as the keyboard path.
            event(lambda: pointer.click(*FOLDER), SELECTION + "1")
            capture("folder-source-base")
            box = open_context(FOLDER, "folder", 206)
            x, y, right, _ = box
            idle = capture("folder-copy-idle")
            event(lambda: pointer.move(x+50, y+COPY_Y), TRACE + "hover=3")
            over = capture("folder-copy-hover")
            roi = (x+9, y+COPY_Y-7, right-9, y+COPY_Y+7)
            assert blue_count(over, roi) > blue_count(idle, roi) + 100
            event(lambda: pointer.click(x+50, y+COPY_Y), TRACE + "action=copy",
                  CLIP + "copied", FOLDER_CLIP)

            nav(DOCUMENTS, 1)
            # A folder clipboard must not permit the still file-only Move.
            quiet(move_shortcut, MUT + "pending", MUT + "moved", CLIP + "cleared")
            capture("folder-blank-base")
            box = open_blank()
            unsupported = capture("folder-clipboard-blank")
            assert_muted_hover(box, MOVE_Y, unsupported, "folder-move-muted-hover")
            quiet(lambda: pointer.click(box[0]+48, box[1]+MOVE_Y), TRACE + "action=move",
                  MUT + "pending", MUT + "moved")
            target = root / "Documents" / NAME
            assert not target.exists() and tree_snapshot(source) == original

            event(lambda: pointer.move(box[0]+48, box[1]+PASTE_Y), TRACE + "hover=4")
            capture("folder-paste-hover")
            quiet(lambda: pointer.button(1), TRACE + "action=paste", MUT + "pending")
            assert not target.exists(), "folder appeared before pointer release"

            first_seen = []
            stop = threading.Event()
            def observe_publication():
                while not stop.is_set():
                    if target.is_dir():
                        try:
                            first_seen.append(signature(target))
                        except OSError as error:
                            first_seen.append(error)
                        return
                    stop.wait(.0005)
            observer = threading.Thread(target=observe_publication)
            observer.start()
            try:
                event(lambda: pointer.button(0), TRACE + "action=paste", MUT + "pending",
                      MUT + "copied", CLIP + "selected")
                observer.join(timeout=1)
            finally:
                stop.set()
                observer.join(timeout=2)
            assert first_seen and first_seen[0] == expected_sizes, ("first final path observation", first_seen)
            assert contents(target) == expected
            assert tree_snapshot(source) == original
            no_stage_left(target.parent, {NAME})
            capture("folder-paste-complete")

            # Repeated Paste and externally occupied names never overwrite.
            (target / "destination-only.txt").write_bytes(b"do not overwrite this tree")
            dest_before = tree_snapshot(target)
            event(lambda: chord(pointer, "v"), MUT + "already-exists")
            assert tree_snapshot(target) == dest_before
            assert tree_snapshot(source) == original
            nav(DESKTOP, 1)

            def paste_then_home():
                # One real XTest event stream: enqueue Ctrl+V and immediately
                # navigate without helper sleeps so a responsive UI can handle
                # Home while the worker still owns the old directory snapshot.
                for name, down in (("Control_L", 1), ("v", 1), ("v", 0), ("Control_L", 0)):
                    keysym = pointer.lib.XStringToKeysym(name.encode())
                    keycode = pointer.lib.XKeysymToKeycode(pointer.d, keysym)
                    assert keycode
                    pointer.test.XTestFakeKeyEvent(pointer.d, keycode, down, 0)
                pointer.test.XTestFakeMotionEvent(pointer.d, -1, *HOME, 0)
                for down in (1, 0):
                    pointer.test.XTestFakeButtonEvent(pointer.d, 1, down, 0)
                pointer.lib.XFlush(pointer.d)

            move_away = event(paste_then_home, MUT + "pending", "nav depth=0", MUT + "copied")
            pending = move_away.index(MUT + "pending")
            home = move_away.index("nav depth=0")
            done = move_away.index(MUT + "copied")
            assert pending < home, move_away
            if home < done:
                assert CLIP + "selected" not in move_away, move_away
                print(f"{theme}: Files navigated Home while copy was pending; completion stayed in Desktop",
                      flush=True)
            assert contents(root / "Desktop" / NAME) == expected
            no_stage_left(root / "Desktop", {NAME})
            assert not (root / "Desktop" / NAME / NAME).exists()

            # These guards still matter with a real armed folder clipboard.
            nav(HOME, 0)
            event(lambda: pointer.click(*FOLDER), SELECTION + "1")
            pointer.hold_key("Control_L", 1)
            try:
                event(lambda: pointer.click(*FIRST_FILE), SELECTION + "2")
            finally:
                pointer.hold_key("Control_L", 0)
            quiet(lambda: chord(pointer, "c"), CLIP + "copied", MUT + "pending")
            quiet(lambda: chord(pointer, "v"), MUT + "pending", MUT + "copied")
            box = open_context(FOLDER, "folder", 206)
            muted = capture()
            assert_muted_hover(box, COPY_Y, muted, "folder-copy-group-muted")
            quiet(lambda: pointer.click(box[0]+48, box[1]+COPY_Y), TRACE + "action=copy",
                  CLIP + "copied")
            close_context()
            box = open_blank()
            muted = capture()
            assert_muted_hover(box, PASTE_Y, muted, "folder-paste-group-muted")
            quiet(lambda: pointer.click(box[0]+48, box[1]+PASTE_Y), TRACE + "action=paste",
                  MUT + "pending")
            close_context()
            assert tree_snapshot(source) == original

            # Reject a symlink nested inside the source; no staging leftovers.
            nav(DOWNLOADS, 1)
            (deep / "symbolic link.txt").symlink_to(root / "01 — Контрольный файл.txt")
            nav(HOME, 0)
            event(lambda: pointer.click(*FOLDER), SELECTION + "1")
            event(lambda: chord(pointer, "c"), CLIP + "copied", FOLDER_CLIP)
            nav(DOWNLOADS, 1)
            event(lambda: chord(pointer, "v"), MUT + "refused")
            no_stage_left(root / "Downloads", set())
            assert (deep / "symbolic link.txt").is_symlink()
            # Removing our intentionally introduced test link does not restore the
            # affected parent timestamps; all previously copied data must match.
            (deep / "symbolic link.txt").unlink(missing_ok=True)
            assert contents(source) == expected
            assert contents(root / "Desktop" / NAME) == expected
            assert tree_snapshot(target) == dest_before
            process.terminate()
            assert process.wait(timeout=5) == 0
        except Exception as failure:
            raise AssertionError(f"{failure}\n{logfile.read_text()}") from failure
        finally:
            if pointer:
                pointer.close()
            if process.poll() is None:
                process.terminate()
                process.wait(timeout=5)
            if output:
                (output / "native.log").write_text(logfile.read_text())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--theme", choices=("light", "dark"))
    args = parser.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "run only in private 1000×670 Xvfb"
    for theme in (args.theme,) if args.theme else ("light", "dark"):
        output = args.out / theme if args.out else None
        if output:
            output.mkdir(parents=True, exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-folder-copy-") as stage:
            exercise(Path(stage), theme, output)
        print(f"PASS Files folder Copy {theme}: native keyboard/RMB, recursive exact bytes, "
              "single publication, collision/descendant/link refused, group/Move blocked", flush=True)


if __name__ == "__main__":
    main()
