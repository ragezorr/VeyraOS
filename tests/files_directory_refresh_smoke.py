#!/usr/bin/env python3
"""Physical Wayland client listing updates on an isolated X display."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_menu_smoke import ROOT, prepare
from file_trash_smoke import startup_wait
from nested_smoke import Pointer
from notes_smoke import chord
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen

def exercise(stage, theme, out):
    env = prepare(stage, theme)
    env["VEYRA_WINDOW_MOTION_TRACE"] = "1"
    root = stage / "fixture"
    for e in root.iterdir():
        if e.is_dir():
            e.rmdir()
        else:
            e.unlink()
    for name in ("Alpha.txt", "Beta.txt", "Gamma.txt"):
        (root / name).write_text("fixture " + name)
    (root / "Sub").mkdir()
    log = stage / "native.log"
    with log.open("w") as stream:
        proc = subprocess.Popen(
            [ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
            cwd=ROOT, env=env, stdout=stream, stderr=stream,
        )
        ptr = None
        try:
            startup_wait(proc, log, "client surface mapped 708x413")
            startup_wait(proc, log, "window motion settled kind=first-map")
            ptr = Pointer()
            ptr.focus_outer()
            def event(cb, marker):
                count = log.read_text().count(marker)
                cb()
                return wait_log(proc, log, marker, count + 1)
            def state(count, selected):
                return f"files refresh entries={count} incomplete=false unavailable=false selection={selected}"
            def snap(name):
                if out:
                    time.sleep(.15)
                    snapshot_if_requested(out, name, read_screen(draw_mouse=False))
            event(lambda: chord(ptr, "2"), "view=list")
            # First row is Sub, second Alpha. A newly added earlier-sorting
            # filename changes row indexes but not Alpha's selected identity.
            event(lambda: ptr.click(370, 152), "selected=1")
            event(lambda: (root / "00-external.txt").write_text("outside Files"), state(5, 1))
            snap("external-add-selection-preserved")
            # Verify actual preview still belongs to Alpha after the reorder.
            event(lambda: ptr.key("space"), "quicklook=text")
            snap("selected-preview")
            # Another external insertion leaves the exact preview identity
            # alive through an index shift. Space still closes that preview.
            event(lambda: (root / "01-new.txt").write_text("another insertion"), state(6, 1))
            event(lambda: ptr.key("space"), "files preview closed")
            event(lambda: ptr.key("space"), "quicklook=text")
            # Replacement at the same filename must drop selection and close
            # an already-visible preview, never
            # bind the previous selection to a different inode.
            def replace():
                f = root / ".replacement"
                f.write_text("new inode")
                f.replace(root / "Alpha.txt")
            event(replace, state(6, 0))
            snap("replacement-deselected")
            # Closed preview leaves the regular file list interactive again.
            event(lambda: (root / "Beta.txt").rename(root / "Delta.txt"), state(6, 0))
            event(lambda: (root / "Gamma.txt").unlink(), state(5, 0))
            # Hidden transaction churn is not visible and must not emit
            # a changed listing or selection event.
            n = log.read_text().count("files refresh entries=")
            (root / ".hidden").write_text("not listed")
            time.sleep(.4)
            assert log.read_text().count("files refresh entries=") == n
            ptr.key("F5")
            time.sleep(.3)
            assert log.read_text().count("files refresh entries=") == n
            # Navigation installs a new watch; old directory writes don't
            # alter the new view and new directory writes do.
            ptr.click(370, 127)
            ptr.click(370, 127)
            wait_log(proc, log, "nav depth=1 entries=0 unavailable=false")
            (root / "Parent-only.txt").write_text("parent")
            event(lambda: (root / "Sub" / "Child.txt").write_text("child"), state(1, 0))
            event(lambda: (root / "Sub" / "Child.txt").unlink(), state(0, 0))
            snap("child-empty")
            # Invalidation after current directory is renamed away.
            event(lambda: (root / "Sub").rename(root / "RenamedSub"),
                  "files refresh entries=0 incomplete=false unavailable=true selection=0")
            snap("folder-unavailable")
            # Manual refresh recovers a path no longer watched after a
            # legitimate user restores the directory.
            (root / "RenamedSub").rename(root / "Sub")
            (root / "Sub" / "Returned.txt").write_text("restored directory")
            event(lambda: ptr.key("F5"), state(1, 0))
            snap("manual-recovery")
            proc.terminate()
            assert proc.wait(timeout=5) == 0
            print(f"PASS directory refresh {theme}: create/replace/rename/delete, selection, scope, invalidation", flush=True)
        except Exception as exc:
            raise AssertionError(f"{exc}\n{log.read_text()}") from exc
        finally:
            if ptr:
                ptr.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)
            if out:
                (out / "native.log").write_text(log.read_text())

if __name__ == "__main__":
    assert os.environ.get("VEYRA_TEST_XVFB") == "1"
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    for theme in ("light", "dark"):
        out = args.out / theme if args.out else None
        if out:
            out.mkdir(parents=True, exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-files-refresh-") as tmp:
            exercise(Path(tmp), theme, out)
