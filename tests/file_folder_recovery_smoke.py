#!/usr/bin/env python3
"""Native Files recovery after a verified disposable folder-copy child dies."""
import argparse
from hashlib import sha256
import os
from pathlib import Path
import re
import signal
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_context_smoke import BOUNDS, TRACE, panel_box, rmb
from file_menu_smoke import ROOT, prepare
from nested_smoke import Pointer
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen

TEST_CASE = "file_operations::native_folder_crash::crash_child"
TEST_ROOT = "VEYRA_TEST_NATIVE_FOLDER_CRASH_ROOT"
NAMESPACE = ".veyra-folder-recovery-native-v1"
BARRIER = "native-crash-ready"
TX = re.compile(r"tx-[0-9a-f]{32}\Z")
RECOVERY = "files folder recovery "
START = RECOVERY + "started"
RESULT = re.compile(RECOVERY + r"removed=(\d+) busy=(true|false)")
PAYLOAD = b"recovery owns only its own disposable crash stage\0\xff"
HOME = (80, 113)
TARGET = (350, 146)
ORDINARY = (350, 146)


def snapshot(path):
    """Compare names/type/inode/mode/mutating timestamps and immutable bytes."""
    entries = [path, *(path.rglob("*") if path.is_dir() and not path.is_symlink() else ())]
    return {
        str(entry.relative_to(path)): (
            state.st_ino, state.st_mode, state.st_size, state.st_mtime_ns, state.st_ctime_ns,
            str(entry.readlink()) if entry.is_symlink()
            else sha256(entry.read_bytes()).hexdigest() if entry.is_file()
            else None,
        )
        for entry in entries
        for state in (entry.lstat(),)
    }


def changes_between(logfile, previous):
    return logfile.read_text()[previous:]


def until(predicate, complaint, timeout=8):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        result = predicate()
        if result:
            return result
        time.sleep(.035)
    raise AssertionError(complaint)


def exercise(stage, theme, output, test_worker):
    env = prepare(stage, theme)
    root = stage / "fixture"
    # Use only known entries in the harness-owned fixture created above.
    for path in root.iterdir():
        if path.is_dir():
            path.rmdir()
        else:
            path.unlink()
    source = root / "source" / "folder"
    nested = source / "nested" / "file"
    nested.parent.mkdir(parents=True)
    nested.write_bytes(PAYLOAD)
    target = root / "target"
    target.mkdir()
    namespace = target / NAMESPACE
    original = snapshot(source)

    children = []
    process = None
    pointer = None
    logfile = stage / "native.log"
    crashlog = stage / "crash-workers.log"
    with logfile.open("w") as native_log, crashlog.open("w") as worker_log:
        try:
            def spawn_staged_worker():
                before = set(namespace.iterdir()) if namespace.exists() else set()
                case_env = {**env, TEST_ROOT: str(root)}
                child = subprocess.Popen(
                    [str(test_worker), "--exact", TEST_CASE, "--ignored"],
                    cwd=ROOT, env=case_env, stdin=subprocess.DEVNULL, stdout=worker_log,
                    stderr=worker_log, text=True,
                )
                children.append(child)

                def ready_stage():
                    assert child.poll() is None, crashlog.read_text()
                    if not (root / BARRIER).is_file():
                        return None
                    if (root / BARRIER).read_text() != str(child.pid):
                        return None
                    new = set(namespace.iterdir()) - before
                    found = [transaction for transaction in new if TX.fullmatch(transaction.name)]
                    assert len(found) == 1, found
                    transaction = found[0]
                    assert transaction.is_dir() and not transaction.is_symlink()
                    assert (transaction / "tree" / "nested" / "file").read_bytes() == PAYLOAD
                    return transaction

                transaction = until(ready_stage, "disposable crash child did not reach real staging")
                assert os.path.samefile(f"/proc/{child.pid}/exe", test_worker)
                assert TEST_CASE.encode() in Path(f"/proc/{child.pid}/cmdline").read_bytes()
                assert not (target / "folder").exists()
                return child, transaction

            def crash(child):
                # Only the verified synthetic test worker owned by this exact
                # Popen. Never signal a PID from barrier or fixture data.
                assert child in children and child.poll() is None
                assert os.path.samefile(f"/proc/{child.pid}/exe", test_worker)
                child.kill()
                assert child.wait(timeout=5) == -signal.SIGKILL

            doomed, stale = spawn_staged_worker()
            crash(doomed)
            assert stale.exists()
            # The namespace lock is shared by a destination; a second new
            # transaction may start only after the first worker dies.
            live, active = spawn_staged_worker()
            (root / BARRIER).unlink()  # test-only readiness file, not a Files item
            assert doomed.pid != live.pid and stale != active
            assert stale.exists() and active.exists() and not (target / "folder").exists()
            active_snapshot = snapshot(active)
            stale_snapshot = snapshot(stale)
            owner = namespace / "owner"

            legacy = target / ".veyra-folder-copy-legacy-unmarked"
            legacy.mkdir()
            (legacy / "legacy bytes").write_bytes(b"unknown legacy folder")
            prefixed = target / ".veyra-folder-recovery-user-folder"
            prefixed.mkdir()
            (prefixed / "keep").write_bytes(b"unrelated prefix")
            fake = namespace / ("tx-" + "a" * 32)
            assert fake not in (active, stale) and not fake.exists()
            (fake / "tree").mkdir(parents=True)
            (fake / "tree" / "keep").write_bytes(b"valid-looking path with no authority")
            outside = stage / "outside-fixture-target"
            outside.mkdir()
            (outside / "keep").write_bytes(b"must not follow synthetic outside link")
            alias = namespace / ("tx-" + "b" * 32)
            alias.symlink_to(outside, target_is_directory=True)
            ready = target / "completed"
            ready.mkdir()
            (ready / "already fully published.txt").write_bytes(b"prior ready output")
            ordinary = target / "ordinary.txt"
            ordinary.write_bytes(b"ordinary user-like test content")
            protected = {path: snapshot(path)
                         for path in (source, owner, legacy, prefixed, fake, alias, outside, ready, ordinary)}

            process = subprocess.Popen(
                [ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
                cwd=ROOT, env=env, stdout=native_log, stderr=native_log, text=True,
            )
            boot = wait_log(process, logfile, "desktop frame ready 1000x670")
            sock = Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$", boot, re.M)[1])
            wait_log(process, logfile, "ready=708x413")
            wait_log(process, logfile, "client surface mapped 708x413")
            wait_log(process, logfile, START)
            wait_log(process, logfile, "removed=0")
            assert stale.exists(), "authorized root scan must not sweep child destinations recursively"
            pointer = Pointer()
            pointer.focus_outer()

            def event(action, *tokens):
                previous = logfile.read_text()
                action()
                for token in tokens:
                    wait_log(process, logfile, token, previous.count(token)+1)
                return changes_between(logfile, len(previous))

            def capture(name):
                if output:
                    time.sleep(.20)
                    snapshot_if_requested(output, name, read_screen(draw_mouse=False))

            def open_target(expected, *, busy):
                opened = event(lambda: rmb(pointer, TARGET), TRACE + "kind=folder")
                x, y, _, _ = panel_box(tuple(map(int, BOUNDS.findall(opened)[-1])))
                observed = event(
                    lambda: pointer.click(x+40, y+16),
                    "nav depth=1 entries=2 unavailable=false", START,
                    RECOVERY + f"removed={expected} busy={str(busy).lower()}",
                )
                assert (str(expected), str(busy).lower()) in RESULT.findall(observed), observed

            open_target(0, busy=True)
            assert snapshot(stale) == stale_snapshot
            assert snapshot(active) == active_snapshot and live.poll() is None
            assert set(namespace.iterdir()) == {owner, stale, active, fake, alias}
            event(lambda: pointer.click(*ORDINARY), "selected=1")
            capture("destination-busy-selectable")

            # Reopening the same destination after the second verified test
            # worker's death now finds two dead stages and no active writer.
            event(lambda: pointer.click(*HOME), "nav depth=0 entries=2 unavailable=false")
            crash(live)
            changed_worker, changed_stage = spawn_staged_worker()
            (root / BARRIER).unlink()
            crash(changed_worker)
            changed_file = changed_stage / "tree" / "nested" / "file"
            changed_inode = changed_file.stat().st_ino
            changed_file.write_bytes(b"fixture data modified in the same inode after the crash")
            assert changed_file.stat().st_ino == changed_inode
            protected[changed_stage] = snapshot(changed_stage)
            open_target(2, busy=False)
            assert not stale.exists() and not active.exists()
            assert not (target / "folder").exists()
            assert protected == {path: snapshot(path) for path in protected}
            assert snapshot(source) == original
            assert set(namespace.iterdir()) == {owner, fake, alias, changed_stage}
            capture("destination-recovered")

            # A further reopen is idempotent; Files still takes ordinary input.
            event(lambda: pointer.click(*ORDINARY), "selected=1")
            event(lambda: pointer.click(*HOME), "nav depth=0 entries=2 unavailable=false")
            open_target(0, busy=False)
            event(lambda: pointer.click(*ORDINARY), "selected=1")
            capture("destination-reopened-selectable")
            assert protected == {path: snapshot(path) for path in protected}
            assert set(namespace.iterdir()) == {owner, fake, alias, changed_stage}
            assert logfile.read_text().count(RECOVERY + "removed=2 ") == 1
            assert RECOVERY + "error=" not in logfile.read_text()

            pointer.close()
            pointer = None
            process.terminate()
            assert process.wait(timeout=5) == 0 and not sock.parent.exists()

            # A new Files client started directly at the authorized destination
            # also cleans a fresh orphan on boot without a navigation gesture.
            restart_worker, restart_stage = spawn_staged_worker()
            (root / BARRIER).unlink()
            crash(restart_worker)
            previous = logfile.read_text()
            process = subprocess.Popen(
                [ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
                cwd=ROOT, env={**env, "VEYRA_FILES_START_DIR": str(target)},
                stdout=native_log, stderr=native_log, text=True,
            )
            for token in ("ready=708x413", "client surface mapped 708x413", START,
                          RECOVERY + "removed=1 busy=false"):
                wait_log(process, logfile, token, previous.count(token)+1)
            restart_log = changes_between(logfile, len(previous))
            assert "nav depth=" not in restart_log
            assert not restart_stage.exists()
            assert protected == {path: snapshot(path) for path in protected}
            assert not (target / "folder").exists()
            assert set(namespace.iterdir()) == {owner, fake, alias, changed_stage}
            restart_sock = Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$", restart_log, re.M)[1])
            pointer = Pointer()
            pointer.focus_outer()
            event(lambda: pointer.click(*ORDINARY), "selected=1")
            capture("destination-restarted-selectable")
            process.terminate()
            assert process.wait(timeout=5) == 0 and not restart_sock.parent.exists()
        except Exception as failure:
            raise AssertionError(
                f"{failure}\n-- compositor --\n{logfile.read_text()}"
                f"\n-- crash workers --\n{crashlog.read_text()}"
            ) from failure
        finally:
            if pointer:
                pointer.close()
            if process and process.poll() is None:
                process.terminate()
                process.wait(timeout=5)
            for child in children:
                if child.poll() is None:
                    child.kill()  # direct disposable Popen handle again
                    child.wait(timeout=5)
            if output:
                (output / "native.log").write_text(logfile.read_text())
                (output / "crash-workers.log").write_text(crashlog.read_text())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--crash-worker", type=Path, required=True,
                        help="current veyra-files Rust test executable from cargo test --no-run")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--theme", choices=("light", "dark"))
    args = parser.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "run only in private 1000×670 Xvfb"
    binary = args.crash_worker.resolve(strict=True)
    # Cargo may use debug/deps or its newer per-unit debug/build directory.
    target = (ROOT / "target").resolve()
    assert binary.is_relative_to(target) and binary.name.startswith("veyra_files-")
    assert binary.is_file() and os.access(binary, os.X_OK)
    registered = subprocess.check_output([binary, "--list"], text=True, timeout=5)
    assert TEST_CASE + ": test" in registered, "not the dedicated Veyra Rust test binary"
    for theme in (args.theme,) if args.theme else ("light", "dark"):
        output = args.out / theme if args.out else None
        if output:
            output.mkdir(parents=True, exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-folder-recovery-") as temp:
            exercise(Path(temp), theme, output, binary)
        print(f"PASS native folder recovery {theme}: real dead stage only; "
              "active/changed/legacy/unknown/link/source/destination intact; reopen and startup", flush=True)


if __name__ == "__main__":
    main()
