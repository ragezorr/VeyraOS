#!/usr/bin/env python3
"""Native multi-file Clipboard Copy/Paste in private Xvfb and a temporary HOME."""
import argparse
from hashlib import sha256
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

from file_trash_smoke import startup_wait
from desktop_smoke import wait_log
from file_context_smoke import BOUNDS, TRACE, panel_box, rmb
from file_menu_smoke import ROOT, blue_count, prepare
from nested_smoke import Pointer
from notes_smoke import chord, keys
from notification_banner_smoke import changes, snapshot_if_requested
from notification_motion_smoke import FrameProbe
from settings_smoke import read_screen

NAME_A = "01 — QA batch Альфа 100%.txt"
NAME_B = "03 — QA batch КОЛЛИЗИЯ.txt"
RAW = os.fsdecode(b"06 - QA batch raw-\xff.txt")
NAMES = (NAME_A, NAME_B, RAW)
EXCLUDED = ("02 — Не выбрано.txt", "04 — Одиночный контроль.txt", "05 — Не выбрано.txt")
OCCUPANT = b"disposable pre-existing target; must not overwrite"
COUNT = "files selection count="
CLIP = "files clipboard status="
MUT = "files mutation status="
BATCH = "files batch copy "
REPORT = "files batch report open="
PROGRESS = "files batch progress "
CONFLICT = "files batch conflict "
STOPPED = "files batch stopped=true"
HOME, DESKTOP, DOCUMENTS, DOWNLOADS = ((80, y) for y in (113, 138, 163, 188))
SEARCH = (584, 62)
BLANK = (731, 390)
OLD_REPORT_POINT = (680, 437)
COPY_Y, PASTE_Y, MOVE_Y, TRASH_Y = (113, 122, 144, 135)
# Native global centers (708×413 Files canvas at (30,34)).
STOP_BUTTON, SKIP_BUTTON, KEEP_BUTTON = (437, 271), (531, 271), (343, 271)


def row(index):
    return 330, 126 + 25 * index


def exact_file(path):
    stat = path.lstat()
    assert not path.is_symlink() and path.is_file()
    return stat.st_ino, stat.st_mode, stat.st_size, stat.st_mtime_ns, stat.st_ctime_ns, sha256(
        path.read_bytes()
    ).hexdigest()


def prepare_batch(stage, theme):
    env = prepare(stage, theme)
    home = Path(env["HOME"])
    fixture = home / "fixture"
    (stage / "fixture").rename(fixture)
    for entry in fixture.glob("*.txt"):
        entry.unlink()
    for name in ("Desktop", "Documents", "Downloads"):
        (fixture / name).mkdir()
    # The larger fixture keeps a real worker busy long enough to observe
    # navigation without adding a special delay to production.
    (fixture / NAME_A).write_bytes("Выбранная Альфа\n".encode() * 520000)
    (fixture / NAME_B).write_bytes("Второй выбранный файл\n".encode() * 380000)
    (fixture / RAW).write_bytes(b"raw-name fixture bytes\n")
    for name in EXCLUDED:
        (fixture / name).write_text("not part of the filtered selection\n")
    (fixture / "Локальный пример" / "child.txt").write_text("ordinary folder fixture\n")
    xdg = fixture / ".data"
    xdg.mkdir(mode=0o700)
    (fixture / "Documents" / NAME_B).write_bytes(OCCUPANT)
    (fixture / "Documents" / "00 — Существующий 1.txt").write_bytes(b"unrelated 1")
    (fixture / "Documents" / "00 — Существующий 2.txt").write_bytes(b"unrelated 2")
    env.update(VEYRA_FILES_START_DIR=str(fixture), XDG_DATA_HOME=str(xdg), XKB_DEFAULT_LAYOUT="us")
    return fixture, env


def exercise(stage, theme, output):
    fixture, env = prepare_batch(stage, theme)
    documents = fixture / "Documents"
    desktop = fixture / "Desktop"
    downloads = fixture / "Downloads"
    originals = {name: exact_file(fixture / name) for name in NAMES + EXCLUDED}
    prior_doc = {path.name: exact_file(path) for path in documents.iterdir()}
    logfile = stage / "native.log"
    with logfile.open("w") as log:
        process = subprocess.Popen(
            [ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
            cwd=ROOT, env=env, stdout=log, stderr=log, text=True,
        )
        pointer = None
        try:
            startup = startup_wait(process, logfile, "desktop frame ready 1000x670")
            sock = Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$", startup, re.M)[1])
            startup_wait(process, logfile, "ready=708x413")
            startup_wait(process, logfile, "client surface mapped 708x413")
            pointer = Pointer()
            pointer.focus_outer()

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
                time.sleep(.20)
                image = read_screen(draw_mouse=False)
                if label:
                    snapshot_if_requested(output, label, image)
                return image

            def menu(at, kind, height):
                delta = event(lambda: rmb(pointer, at), TRACE + "kind=" + kind, TRACE + "open=true")
                box = panel_box(tuple(map(int, BOUNDS.findall(delta)[-1])))
                x, y, right, bottom = box
                assert (right-x, bottom-y) == (184, height), (kind, box)
                assert 30 <= x < right <= 738 and 34 <= y < bottom <= 447, box
                return box

            def blank():
                return menu(BLANK, "blank-list", 191)

            def point(box, y):
                return box[0]+48, box[1]+y

            def close_menu():
                event(lambda: pointer.key("Escape"), TRACE + "open=false")

            def nav(where, depth):
                event(lambda: pointer.click(*where), f"nav depth={depth}")

            def modified(at, key, count):
                pointer.hold_key(key, 1)
                try:
                    event(lambda: pointer.click(*at), COUNT + str(count))
                finally:
                    pointer.hold_key(key, 0)

            def move_key():
                pointer.hold_key("Shift_L", 1)
                try:
                    chord(pointer, "v")
                finally:
                    pointer.hold_key("Shift_L", 0)

            def muted(box, offset, base, forbidden, frame=None):
                quiet(lambda: pointer.move(*point(box, offset)), forbidden)
                image = grab(frame)
                x, y, r, _ = box
                roi = (x+9, y+offset-7, r-9, y+offset+7)
                assert blue_count(image, roi)-blue_count(base, roi)<45, roi

            def pending_conflict(action, completed, total):
                delta = event(action, CONFLICT + "open=true")
                assert re.search(
                    rf"{CONFLICT}open=true step=\d+ completed={completed} total={total}(?:\n|$)",
                    delta,
                ), delta
                return delta

            def explicit_choice(label, button, *tokens):
                delta = event(lambda: pointer.click(*button), CONFLICT + "choice=" + label, *tokens)
                assert delta.count(CONFLICT + "choice=") == 1, delta
                return delta

            def source_untouched():
                assert originals == {name: exact_file(fixture / name) for name in originals}

            def check_output(parent, names):
                for name in names:
                    actual = exact_file(parent / name)
                    assert actual[-1] == originals[name][-1] and actual[2] == originals[name][2]
                    assert actual[0] != originals[name][0], name

            event(lambda: chord(pointer, "2"), "view=list")
            event(lambda: pointer.click(*SEARCH), "search=active")
            keys(pointer, "qa batch")
            event(lambda: pointer.click(*row(0)), COUNT + "1")
            modified(row(2), "Shift_L", 3)
            selected = grab("batch-filter-selected")
            for index in range(4):
                y = row(index)[1]
                b = blue_count(selected, (500, y-6, 680, y+6))
                assert (b>150) == (index<3), (index,b)

            # Real group context exposes Copy and Trash for eligible files. Text
            # shortcuts still belong to Search until Escape; RMB addresses
            # the selected raw IDs without re-resolving unfiltered indexes.
            quiet(lambda: chord(pointer, "c"), CLIP + "batch-copied")
            copy_box = menu(row(0), "file", 228)
            idle = grab("batch-context-idle")
            event(lambda: pointer.move(*point(copy_box, TRASH_Y)), TRACE + "hover=5")
            event(lambda: pointer.move(*point(copy_box, COPY_Y)), TRACE + "hover=4")
            hot = grab("batch-copy-hover")
            x, y, r, _ = copy_box
            roi = (x+9, y+COPY_Y-7, r-9, y+COPY_Y+7)
            assert blue_count(hot, roi) > blue_count(idle, roi)+100
            event(lambda: pointer.click(*point(copy_box, COPY_Y)), TRACE + "action=copy",
                  CLIP + "batch-copied count=3")
            pointer.key("Escape")
            event(lambda: chord(pointer, "c"), CLIP + "batch-copied count=3")
            source_untouched()

            # Mixed file/directory selection cannot replace the previous batch.
            event(lambda: pointer.click(*row(0)), COUNT + "1")
            modified(row(4), "Control_L", 2)
            quiet(lambda: chord(pointer, "c"), CLIP + "batch-copied", MUT + "pending")
            quiet(lambda: chord(pointer, "x"), CLIP + "cleared", MUT + "pending")
            mixed = menu(row(4), "file", 228)
            inactive = grab("batch-mixed-copy-muted")
            muted(mixed, COPY_Y, inactive, TRACE + "hover=4")
            quiet(lambda: pointer.click(*point(mixed, COPY_Y)), TRACE + "action=copy", MUT + "pending")
            close_menu()

            nav(DOCUMENTS, 1)
            event(lambda: pointer.click(*row(0)), COUNT + "1")
            modified(row(1), "Super_L", 2)
            quiet(lambda: chord(pointer, "v"), MUT + "pending", BATCH)
            quiet(move_key, MUT + "pending", MUT + "moved", CLIP + "cleared")
            event(lambda: pointer.click(*BLANK), COUNT + "0")
            paste = blank()
            base = grab("batch-clipboard-blank")
            event(lambda: pointer.move(*point(paste, MOVE_Y)), TRACE + "hover=5")
            event(lambda: pointer.move(*point(paste, PASTE_Y)), TRACE + "hover=4")
            grab("batch-paste-hover")
            quiet(lambda: pointer.button(1), TRACE + "action=paste", MUT + "pending")
            assert {path.name for path in documents.iterdir()} == set(prior_doc)
            progress = pending_conflict(
                lambda: event(lambda: pointer.button(0), TRACE + "action=paste", MUT + "pending"),
                1, 3,
            )
            assert PROGRESS + "completed=1 total=3" in progress, progress
            check_output(documents, (NAME_A,))
            assert not (documents / RAW).exists(), "later item started before explicit conflict choice"
            assert {path.name for path in documents.iterdir()} == set(prior_doc) | {NAME_A}
            assert prior_doc == {name: exact_file(documents / name) for name in prior_doc}
            paused = grab("batch-conflict-after-first")
            quiet(lambda: pointer.click(*HOME), "nav depth=0", CONFLICT + "choice=")
            quiet(lambda: pointer.click(49, 60), "desktop child exit", CONFLICT + "choice=")
            assert process.poll() is None
            pointer.move(*SKIP_BUTTON)
            quiet(lambda: pointer.button(1), CONFLICT + "choice=", BATCH)
            quiet(lambda: pointer.move(*KEEP_BUTTON), CONFLICT + "choice=", BATCH)
            quiet(lambda: pointer.button(0), CONFLICT + "choice=", BATCH)
            assert not (documents / RAW).exists()
            assert changes(paused, grab(), (180, 105, 595, 260)) < 300
            explicit_choice("skip", SKIP_BUTTON, BATCH + "total=3 copied=2 failed=0", "files batch skipped=1 completed=3 total=3")
            check_output(documents, (NAME_A, RAW))
            assert {path.name for path in documents.iterdir()} == set(prior_doc) | {NAME_A,RAW}
            assert prior_doc == {name: exact_file(documents / name) for name in prior_doc}
            source_untouched()
            grab("batch-partial")
            # The previous persistent report isn't part of the live sheet.
            quiet(lambda: pointer.click(*OLD_REPORT_POINT), REPORT + "true", MUT + "pending")

            # Copy all three through the normal keyboard command, then depart
            # immediately while the worker owns the exact original target.
            nav(DESKTOP, 1)
            def paste_then_home():
                for name, down in (("Control_L",1), ("v",1), ("v",0), ("Control_L",0)):
                    key = pointer.lib.XKeysymToKeycode(pointer.d, pointer.lib.XStringToKeysym(name.encode()))
                    pointer.test.XTestFakeKeyEvent(pointer.d, key, down, 0)
                pointer.test.XTestFakeMotionEvent(pointer.d,-1,*HOME,0)
                for down in (1,0):
                    pointer.test.XTestFakeButtonEvent(pointer.d,1,down,0)
                pointer.lib.XFlush(pointer.d)
                if output:
                    # Optional real frame evidence, not simulated timing or
                    # an ffmpeg startup between readbacks.
                    probe = FrameProbe(pointer)
                    deadline = time.monotonic() + .30
                    progress_colors = {b"\xe3\x82\x30", b"\xff\xa9\x68"}
                    while time.monotonic() < deadline:
                        stride, frame = probe.read((0, 0, 1000, 670))
                        samples = (
                            frame[y*stride + x*4:y*stride + x*4 + 3]
                            for y in range(147, 152) for x in range(420, 714)
                        )
                        if sum(pixel in progress_colors for pixel in samples) > 80:
                            assert stride == 4000
                            subprocess.run([
                                "ffmpeg", "-nostdin", "-v", "error",
                                "-f", "rawvideo", "-video_size", "1000x670",
                                "-pixel_format", "bgr0", "-i", "pipe:0", "-frames:v", "1",
                                "-threads", "1", str(output / "batch-progress-while-copying.png"),
                            ], input=frame, check=True, timeout=5)
                            break
                        time.sleep(.006)

            move_away = event(paste_then_home, MUT + "pending", "nav depth=0", BATCH + "total=3 copied=3 failed=0")
            start = move_away.index(MUT + "pending")
            home = move_away.index("nav depth=0")
            done = move_away.index(BATCH + "total=3 copied=3 failed=0")
            assert start < home, move_away
            if home < done:
                assert CLIP + "selected" not in move_away
                print(f"{theme}: Home navigation during actual batch worker; target stayed Desktop", flush=True)
            assert {path.name for path in desktop.iterdir()} == set(NAMES)
            check_output(desktop, NAMES)
            source_untouched()

            # Keep Both must choose an unoccupied suffix even if a competing
            # claimant appeared after the conflict prompt, and preserve both
            # an existing invalid UTF-8 basename and the first fallback.
            (documents / NAME_A).unlink()
            (documents / RAW).unlink()
            (documents / RAW).write_bytes(b"raw-name occupant, not the source")
            raw_occupant = exact_file(documents / RAW)
            nav(DOCUMENTS, 1)
            pending_conflict(lambda: chord(pointer, "v"), 1, 3)
            pending_conflict(lambda: explicit_choice("skip", SKIP_BUTTON), 2, 3)
            first_fallback = RAW.removesuffix(".txt") + " copy.txt"
            final_fallback = RAW.removesuffix(".txt") + " copy 2.txt"
            (documents / first_fallback).write_bytes(b"competing first fallback")
            fallback_occupant = exact_file(documents / first_fallback)
            grab("batch-keep-both-conflict")
            explicit_choice("keep-both", KEEP_BUTTON, BATCH + "total=3 copied=2 failed=0", "files batch skipped=1 completed=3 total=3")
            assert exact_file(documents / RAW) == raw_occupant
            assert exact_file(documents / first_fallback) == fallback_occupant
            assert {path.name for path in documents.iterdir()} == (
                set(prior_doc) | {NAME_A, RAW, first_fallback, final_fallback}
            )
            assert exact_file(documents / final_fallback)[-1] == originals[RAW][-1]
            assert (documents / final_fallback).read_bytes() == (fixture / RAW).read_bytes()
            assert prior_doc == {name: exact_file(documents / name) for name in prior_doc}
            source_untouched()
            grab("batch-keep-both-result")

            for name in (NAME_A, RAW, first_fallback, final_fallback):
                (documents / name).unlink()  # only this test's own synthetic outputs
            for via_escape in (False, True):
                pending_conflict(lambda: chord(pointer, "v"), 1, 3)
                check_output(documents, (NAME_A,))
                assert not (documents / RAW).exists()
                completed_before_stop = exact_file(documents / NAME_A)
                if via_escape:
                    event(lambda: pointer.key("Escape"), CONFLICT + "choice=stop",
                          STOPPED + " completed=1 total=3")
                else:
                    explicit_choice("stop", STOP_BUTTON, STOPPED + " completed=1 total=3")
                assert exact_file(documents / NAME_A) == completed_before_stop
                assert not (documents / RAW).exists()
                assert {path.name for path in documents.iterdir()} == set(prior_doc) | {NAME_A}
                assert prior_doc == {name: exact_file(documents / name) for name in prior_doc}
                source_untouched()
                grab("batch-escape-result" if via_escape else "batch-stop-result")
                (documents / NAME_A).unlink()

            # Ctrl+C with one file still arms the ordinary one-file clipboard.
            nav(HOME, 0)
            event(lambda: pointer.click(*row(7)), COUNT + "1")
            event(lambda: chord(pointer, "c"), CLIP + "copied")
            nav(DOWNLOADS, 1)
            event(lambda: chord(pointer, "v"), MUT + "copied")
            check_output(downloads, (EXCLUDED[1],))
            assert {path.name for path in downloads.iterdir()} == {EXCLUDED[1]}
            source_untouched()
            assert not (fixture / ".data" / "Trash").exists()

            # Each of eight real conflicts must receive a separate explicit
            # decision; the final prompt names an invalid-UTF-8 fixture file.
            overflow = [f"{idx:02} — report overflow причина {idx}.txt" for idx in range(7,14)]
            overflow.append(os.fsdecode(b"14 - report overflow raw-\xfd.txt"))
            for name in overflow:
                (fixture / name).write_bytes(b"small independent report fixture")
                (downloads / name).write_bytes(OCCUPANT)
            overflow_targets = {name: exact_file(downloads / name) for name in overflow}
            nav(HOME, 0)
            event(lambda: pointer.click(*SEARCH), "search=active")
            keys(pointer, "report overflow")
            event(lambda: pointer.click(*row(0)), COUNT + "1")
            modified(row(len(overflow)-1), "Shift_L", len(overflow))
            copy_box = menu(row(0), "file", 228)
            event(lambda: pointer.click(*point(copy_box, COPY_Y)), CLIP + "batch-copied count=8")
            pointer.key("Escape")
            nav(DOWNLOADS, 1)
            multi_delta = pending_conflict(lambda: chord(pointer, "v"), 0, len(overflow))
            for completed in range(1, len(overflow)):
                multi_delta += pending_conflict(
                    lambda: explicit_choice("skip", SKIP_BUTTON), completed, len(overflow)
                )
            grab("batch-conflict-eighth-raw")
            multi_delta += explicit_choice("skip", SKIP_BUTTON, BATCH + "total=8 copied=0 failed=0", "files batch skipped=8 completed=8 total=8")
            assert multi_delta.count(CONFLICT + "open=true") == len(overflow)
            assert multi_delta.count(CONFLICT + "choice=skip") == len(overflow)
            assert overflow_targets == {name: exact_file(downloads / name) for name in overflow}
            assert {path.name for path in downloads.iterdir()} == {EXCLUDED[1], *overflow}
            grab("batch-eight-skipped")
            quiet(lambda: pointer.click(*OLD_REPORT_POINT), REPORT + "true", MUT + "pending")
            process.terminate()
            assert process.wait(timeout=5) == 0 and not sock.parent.exists()
        except Exception as error:
            raise AssertionError(f"{error}\n{logfile.read_text()}") from error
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
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "run only in isolated 1000×670 Xvfb"
    for theme in (args.theme,) if args.theme else ("light","dark"):
        output = args.out / theme if args.out else None
        if output:
            output.mkdir(parents=True, exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-batch-copy-") as stage:
            exercise(Path(stage), theme, output)
        print(f"PASS native batch Copy {theme}: real filtered selection, raw names, mixed guard, "
              "live Skip/Keep Both/Stop/Escape, no overwrite, and background navigation", flush=True)


if __name__ == "__main__":
    main()
