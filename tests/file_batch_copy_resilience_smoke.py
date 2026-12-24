#!/usr/bin/env python3
"""Cross-check copy invisibility, responsive navigation, conflicts and I/O failures."""
import argparse
from hashlib import file_digest
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_batch_copy_smoke import DOCUMENTS, DOWNLOADS, HOME, ROOT, row
from file_copy_progress_window_smoke import CLOSE, HIDDEN, MAPPED, OPEN, PLACED, wait_fast
from file_menu_smoke import prepare
from nested_smoke import Pointer
from notes_smoke import chord, keys
from notification_motion_smoke import FrameProbe, fast_click

SEARCH = (584, 62)
NAMES = tuple(f"Audit transfer {i:02}.txt" for i in range(1, 6))
OCCUPANT = b"unchanged synthetic destination"
CONFLICT = "files batch conflict open=true"
STOPPED = "files batch stopped=true completed=2 total=5"
LARGE_SIZE = 122 * 1024**2


def select_batch(pointer, event):
    event(lambda: pointer.click(*SEARCH), "search=active")
    keys(pointer, "audit transfer")
    event(lambda: pointer.click(*row(0)), "files selection count=1")
    pointer.hold_key("Shift_L", 1)
    try:
        event(lambda: pointer.click(*row(4)), "files selection count=5")
    finally:
        pointer.hold_key("Shift_L", 0)
    pointer.key("Escape")
    event(lambda: chord(pointer, "c"), "files clipboard status=batch-copied count=5")


def exact_file(path):
    st = path.lstat()
    assert not path.is_symlink() and path.is_file()
    with path.open("rb") as stream:
        digest = file_digest(stream, "sha256").hexdigest()
    return st.st_ino, st.st_mode, st.st_size, st.st_mtime_ns, st.st_ctime_ns, digest


def assert_copies(directory, original, names):
    for name in names:
        inode, _, size, _, _, digest = exact_file(directory / name)
        assert (size, digest) == (original[name][2], original[name][-1]), name
        assert inode != original[name][0], name


def exercise(stage, theme, output):
    env = prepare(stage, theme)
    fixture = Path(env["VEYRA_FILES_START_DIR"])
    documents, downloads = fixture / "Documents", fixture / "Downloads"
    documents.mkdir()
    downloads.mkdir()
    for index, name in enumerate(NAMES):
        with (fixture / name).open("wb") as stream:
            stream.write(f"independent fixture item {index}\n".encode())
            if index < 2:
                # Two ordinary disk-backed copies (244 MiB aggregate); the
                # running window must be observable without fake delays.
                stream.truncate(LARGE_SIZE)
    original = {name: exact_file(fixture / name) for name in NAMES}
    (documents / NAMES[2]).write_bytes(OCCUPANT)
    occupant = exact_file(documents / NAMES[2])
    log = stage / "native.log"
    pointer = None
    with log.open("w") as stream:
        process = subprocess.Popen(
            [ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
            cwd=ROOT, env=env, stdout=stream, stderr=stream,
        )
        try:
            wait_log(process, log, "client surface mapped 708x413")
            pointer = Pointer()
            pointer.focus_outer()
            probe = FrameProbe(pointer)

            def event(action, *tokens):
                old = log.read_text()
                action()
                for token in tokens:
                    wait_log(process, log, token, old.count(token) + 1)
                return log.read_text()[len(old):]

            event(lambda: chord(pointer, "2"), "view=list")
            select_batch(pointer, event)
            event(lambda: pointer.click(*DOCUMENTS), "nav depth=1")
            at = len(log.read_text())
            chord(pointer, "v")

            def shown_close_button():
                new = log.read_text()[at:]
                if CONFLICT in new:
                    raise AssertionError("copy reached the conflict before progress could be hidden")
                placement = PLACED.findall(new)
                if MAPPED not in new or not placement:
                    return None
                x, y = map(int, placement[-1][:2])
                close = (x + CLOSE[0], y + CLOSE[1])
                _, pixels = probe.read((close[0] - 2, close[1] - 2, 5, 5))
                red = sum(r >= 135 and r - g >= 60 and r - b >= 60
                          for b, g, r in (pixels[i:i+3] for i in range(0, len(pixels), 4)))
                return close if red >= 10 else None

            close = wait_fast(shown_close_button, "no visible red × in native progress window")
            fast_click(pointer, close)
            wait_fast(lambda: HIDDEN in log.read_text()[at:], "progress child did not hide")
            start_nav = time.monotonic()
            fast_click(pointer, HOME)
            wait_fast(
                lambda: "nav depth=0" in log.read_text()[at:],
                "Files did not respond to navigation during copy", limit=1.0,
            )
            nav_ms = (time.monotonic() - start_nav) * 1000
            wait_log(process, log, CONFLICT)
            hidden = log.read_text()[at:]
            assert hidden.index(HIDDEN) < hidden.index("nav depth=0") < hidden.index(CONFLICT), hidden
            assert re.search(
                rf"{CONFLICT} step=\d+ completed=2 total=5(?:\n|$)", hidden,
            ), hidden
            assert hidden.count(OPEN) == 1 and STOPPED not in hidden, hidden
            # Conflicts are still actionable after hiding its child and
            # changing the current view: Escape stops, not silently skips.
            assert set(p.name for p in documents.iterdir()) == set(NAMES[:3])
            assert exact_file(documents / NAMES[2]) == occupant
            assert_copies(documents, original, NAMES[:2])
            event(lambda: pointer.key("Escape"), "files batch conflict choice=stop", STOPPED)
            assert set(p.name for p in documents.iterdir()) == set(NAMES[:3])
            assert exact_file(documents / NAMES[2]) == occupant
            assert original == {name: exact_file(fixture / name) for name in NAMES}
            print(f"{theme}: Home navigation accepted in {nav_ms:.1f} ms before hidden "
                  "copy's conflict; Escape stopped queued work", flush=True)

            # Retain the copy batch captured before changing fixtures. One
            # same-size source changes and another is removed; neither can
            # be published. Earlier and later valid files still succeed.
            (fixture / NAMES[2]).write_bytes(b"!" * original[NAMES[2]][2])
            (fixture / NAMES[3]).unlink()
            modified = exact_file(fixture / NAMES[2])
            event(lambda: pointer.click(*DOWNLOADS), "nav depth=1")
            failure = event(
                lambda: chord(pointer, "v"),
                "files batch copy total=5 copied=3 failed=2",
                "files batch skipped=0 completed=5 total=5",
            )
            assert CONFLICT not in failure and "files batch stopped=true" not in failure, failure

            def warning_footer():
                # The real Files footer reports failed sources, rather than
                # leaving a silent partial copy in the destination.
                _, pixels = probe.read((192, 429, 524, 15))
                warm = sum(r - g >= 35 and r - b >= 35
                           for b, g, r in (pixels[i:i+3] for i in range(0, len(pixels), 4)))
                return warm > 35

            wait_fast(warning_footer, "failed copy did not paint a warning in the Files footer")
            successful = NAMES[0], NAMES[1], NAMES[4]
            assert set(p.name for p in downloads.iterdir()) == set(successful)
            assert_copies(downloads, original, successful)
            assert all(exact_file(fixture / name) == original[name] for name in successful)
            assert exact_file(fixture / NAMES[2]) == modified
            assert not (fixture / NAMES[3]).exists()
            assert exact_file(documents / NAMES[2]) == occupant
            print(f"{theme}: 2 stale sources refused, 3 valid sources copied; "
                  "no overwrite, leaks or retries", flush=True)
            process.terminate()
            assert process.wait(timeout=5) == 0
        except Exception as exc:
            raise AssertionError(f"{exc}\n{log.read_text()}") from exc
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
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "only under private 1000×670 Xvfb"
    for theme in (args.theme,) if args.theme else ("light", "dark"):
        output = args.out / theme if args.out else None
        if output:
            output.mkdir(parents=True, exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-copy-resilience-", dir=args.tmp_root) as stage:
            exercise(Path(stage), theme, output)
        print("PASS batch copy resilience", theme, flush=True)


if __name__ == "__main__":
    main()
