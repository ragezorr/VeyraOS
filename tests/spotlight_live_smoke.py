#!/usr/bin/env python3
"""Native Spotlight search and activation. Use private Xvfb and temporary fixtures only."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_menu_smoke import ROOT, prepare
from nested_smoke import Pointer
from notes_smoke import chord, keys
from notification_banner_smoke import snapshot_if_requested
from notification_motion_smoke import FrameProbe, fast_click
from settings_smoke import read_screen
from spotlight_smoke import switch_layout
from window_state_smoke import wait_for

ANCHOR = re.compile(r"desktop spotlight anchor (\d+),(\d+)")
QUERY = "desktop spotlight preview query_chars="
SEARCH = re.compile(r"spotlight results generation=(\d+) native=(\d+) apps=(\d+) files=(\d+)")
ACTIVATE = re.compile(r"spotlight activate (native|application|file|folder)\b")
CLOSED = "desktop spotlight menu open=false"
OPEN = "desktop spotlight menu open=true"
PARK, CLOSE, ROW = (831, 420), (714, 85), (430, 149)
FORM_ROI, ROW_ROI, FAR_ROI = (270, 60, 450, 45), (340, 155, 330, 10), (510, 420, 290, 70)
OUTSIDE_DOCK = (500, 637)  # Notes in the standard three-app Dock.
APPS_TEST_NAME, FILE_NAME, FOLDER_NAME = "Qaviolet", "QaAmber.txt", "QaCobalt"
NOTE_SENTINEL = "spotlight retained note"


def fast_keys(pointer, sequence):
    """Send real XTest events in one batch to race query replacement and Enter."""
    for key in sequence:
        code = pointer.lib.XKeysymToKeycode(pointer.d, pointer.lib.XStringToKeysym(key.encode()))
        assert code, key
        for down in (1, 0):
            pointer.test.XTestFakeKeyEvent(pointer.d, code, down, 0)
    pointer.lib.XFlush(pointer.d)


def mean_rgb_difference(left, right):
    a, b = left[1], right[1]
    return sum(abs(x - y) for i, (x, y) in enumerate(zip(a, b)) if i % 4 < 3) / (len(a) * .75)


def descriptor(name, exec_line, extra=""):
    return (
        "[Desktop Entry]\nType=Application\n"
        f"Name={name}\nExec={exec_line}\n{extra}"
    )


def setup(stage, theme):
    env = prepare(stage, theme)
    fixture = stage / "fixture"
    active_files = [fixture / FILE_NAME, fixture / FOLDER_NAME]
    active_files[0].write_text("private synthetic fixture only\n")
    active_files[1].mkdir()
    (active_files[1] / "inside.txt").write_text("private synthetic fixture only\n")
    external_root = stage / "outside"
    external_root.mkdir()
    outside = external_root / "QaOutside.txt"
    outside.write_text("must not be in the result list\n")
    (fixture / "QaLink.txt").symlink_to(outside)
    (fixture / "QaDirectoryLink").symlink_to(external_root, target_is_directory=True)
    (fixture / ".QaHidden.txt").write_text("hidden by name\n")
    hidden_folder = fixture / ".hidden"
    hidden_folder.mkdir()
    (hidden_folder / "QaHiddenBranch.txt").write_text("hidden by ancestor\n")
    executable = fixture / "QaExecutable.txt"
    executable.write_text("inert synthetic text; not a program\n")
    executable.chmod(0o700)
    (fixture / "QaLauncher.desktop").write_text(descriptor("Unlisted", "/usr/bin/true"))
    os.mkfifo(fixture / "QaPipe")

    app_catalogue = stage / "spotlight-apps"
    app_catalogue.mkdir(mode=0o700)
    entries = {
        "qa-violet.desktop": (APPS_TEST_NAME, ""),
        "qa-nodisplay.desktop": ("QaNoDisplay", "NoDisplay=true\n"),
        "qa-hidden.desktop": ("QaHiddenApp", "Hidden=true\n"),
        "qa-other.desktop": ("QaOtherDesktop", "OnlyShowIn=UnrelatedDesktop;\n"),
        "qa-missing.desktop": ("QaMissingExec", "TryExec=/nonexistent-veyra-test\n"),
    }
    for filename, (name, extra) in entries.items():
        entry = app_catalogue / filename
        entry.write_text(descriptor(name, "/usr/bin/true", extra))
        entry.chmod(0o600)
    outside_entry = external_root / "qa-linked.desktop"
    outside_entry.write_text(descriptor("QaLinkedApp", "/usr/bin/true"))
    (app_catalogue / "qa-linked.desktop").symlink_to(outside_entry)

    # The only test MIME handler in the private XDG environment writes a
    # marker when it receives one of the explicit disposable paths. It never
    # reads/open files, modifies the source, or spawns any program.
    data_dirs, config_dirs = stage / "data-dirs", stage / "config-dirs"
    data_dirs.mkdir(mode=0o700)
    config_dirs.mkdir(mode=0o700)
    applications = stage / "data" / "applications"
    applications.mkdir()
    marker = stage / "mime-opened.jsonl"
    handler = stage / "capture_open.py"
    handler.write_text(
        "import json, sys\n"
        "from pathlib import Path\n"
        "from urllib.parse import urlparse, unquote\n"
        "assert len(sys.argv) == 2\n"
        "u = urlparse(sys.argv[1])\n"
        "assert not u.scheme or u.scheme == 'file'\n"
        "p = Path(unquote(u.path) if u.scheme else sys.argv[1])\n"
        f"assert str(p) in {list(map(str, active_files))!r}, p\n"
        f"with Path({str(marker)!r}).open('a') as out:\n"
        "    out.write(json.dumps(p.name) + '\\n')\n"
    )
    (applications / "veyra-qa-handler.desktop").write_text(
        descriptor("Fixture-only open recorder", f"/usr/bin/python3 {handler} %f",
                   "MimeType=text/plain;inode/directory;\nTerminal=false\n"),
    )
    (applications / "mimeinfo.cache").write_text(
        "[MIME Cache]\ntext/plain=veyra-qa-handler.desktop;\n"
        "inode/directory=veyra-qa-handler.desktop;\n",
    )
    (stage / "config" / "mimeapps.list").write_text(
        "[Default Applications]\ntext/plain=veyra-qa-handler.desktop;\n"
        "inode/directory=veyra-qa-handler.desktop;\n",
    )
    env.update(
        VEYRA_TEST_XVFB="1", VEYRA_SPOTLIGHT_TRACE="1", VEYRA_REDUCE_MOTION="1",
        VEYRA_SPOTLIGHT_TEST_APPS=str(app_catalogue),
        XDG_DATA_DIRS=str(data_dirs), XDG_CONFIG_DIRS=str(config_dirs),
        XKB_DEFAULT_LAYOUT="us,ru", XKB_DEFAULT_OPTIONS="grp:alt_shift_toggle",
        XKB_DEFAULT_VARIANT="", GIO_USE_VFS="local",
        DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={stage / 'no-system-bus'}",
        DBUS_SESSION_BUS_ADDRESS=f"unix:path={stage / 'no-session-bus'}",
    )
    return env, active_files, marker


def scenario(stage, theme, evidence):
    env, active_files, mime_marker = setup(stage, theme)
    log = stage / "native.log"
    with log.open("w") as output:
        proc = subprocess.Popen(
            [ROOT / "target/debug/veyra-compositor", "--desktop"], cwd=ROOT, env=env,
            stdout=output, stderr=output, text=True,
        )
        pointer = None
        try:
            wait_log(proc, log, "desktop frame ready 1000x670")
            wait_log(proc, log, "desktop spotlight anchor")
            pointer = Pointer()
            pointer.focus_outer()
            probe = FrameProbe(pointer)

            def trace():
                return log.read_text()

            def wait(condition, complaint):
                return wait_for(proc, log, condition, complaint, timeout=9)

            def trace_after(marker, offset):
                return wait(lambda: marker in trace()[offset:], f"missing {marker!r}")

            def picture(name):
                if evidence:
                    snapshot_if_requested(evidence, name, read_screen(draw_mouse=False))

            def show():
                mark = len(trace())
                anchor = tuple(map(int, ANCHOR.findall(trace())[-1]))
                fast_click(pointer, anchor)
                trace_after(OPEN, mark)

            def dismiss(func):
                mark = len(trace())
                func()
                trace_after(CLOSED, mark)
                assert not ACTIVATE.search(trace()[mark:]), trace()[mark:]

            def stats(offset):
                return [tuple(map(int, result)) for result in SEARCH.findall(trace()[offset:])]

            def latest(offset, counts):
                # Do not let an older matching prefix satisfy the expectation:
                # wait for the last logged worker generation to settle.
                wait(lambda: stats(offset) and stats(offset)[-1][1:] == counts,
                     f"no latest search result with native/apps/files={counts}")
                time.sleep(.19)
                results = stats(offset)
                assert results[-1][1:] == counts, (counts, results, trace()[offset:])
                assert all(a[0] < b[0] for a, b in zip(results, results[1:])), results
                return results[-1][0]

            def search(text, counts):
                mark = len(trace())
                fast_keys(pointer, text)
                trace_after(f"{QUERY}{len(text)}\n", mark)
                return latest(mark, counts)

            def no_result(text):
                show()
                search(text, (0, 0, 0))
                mark = len(trace())
                fast_keys(pointer, ["Return"])
                time.sleep(.07)
                assert not ACTIVATE.search(trace()[mark:]) and CLOSED not in trace()[mark:]
                dismiss(lambda: fast_keys(pointer, ["Escape"]))

            def activate(method, kind, *, worker=False):
                mark = len(trace())
                method()
                trace_after(f"spotlight activate {kind}", mark)
                if worker:
                    trace_after("spotlight open success", mark)
                trace_after(CLOSED, mark)
                assert ACTIVATE.findall(trace()[mark:]) == [kind], trace()[mark:]

            pointer.move(*PARK)
            closed_form, closed_row, distant = (probe.read(r) for r in (FORM_ROI, ROW_ROI, FAR_ROI))
            picture("native-base")
            show()
            wait(lambda: probe.read(FORM_ROI) != closed_form, "empty Spotlight did not draw")
            assert mean_rgb_difference(probe.read(ROW_ROI), closed_row) < 6, "empty Spotlight drew a stale result plate"
            picture("native-empty")
            switch_layout(pointer)
            search("afq", (1, 0, 0))  # физические afq → «фай», the exact V41 capture query.
            wait(lambda: mean_rgb_difference(probe.read(ROW_ROI), closed_row) > 10, "native row did not paint")
            assert probe.read(FAR_ROI) == distant, "Spotlight altered distant background"
            picture("native-populated")
            dismiss(lambda: fast_keys(pointer, ["Escape"]))
            switch_layout(pointer)
            wait(lambda: probe.read(FORM_ROI) == closed_form and probe.read(ROW_ROI) == closed_row,
                 "closed Spotlight left glass visible")

            # A blank form click isn't an action; paired presses on the badge
            # dismiss; an outside Dock click closes but must not launch Notes.
            show()
            mark = len(trace())
            fast_click(pointer, (420, 83))
            time.sleep(.07)
            assert CLOSED not in trace()[mark:] and not ACTIVATE.search(trace()[mark:])
            dismiss(lambda: fast_click(pointer, CLOSE))
            show()
            mark = len(trace())
            dismiss(lambda: fast_click(pointer, OUTSIDE_DOCK))
            assert "dock launch" not in trace()[mark:] and "dock focus" not in trace()[mark:]

            # Same-batch replacement and Enter must not launch the previous
            # confirmed external row, even before the new no-match worker result.
            show()
            old = search("qaviolet", (0, 1, 0))
            mark = len(trace())
            fast_keys(pointer, ["BackSpace"] * len("qaviolet") + list("qazmissing") + ["Return"])
            assert latest(mark, (0, 0, 0)) > old
            assert not ACTIVATE.search(trace()[mark:]) and CLOSED not in trace()[mark:]
            dismiss(lambda: fast_keys(pointer, ["Escape"]))
            show()
            search("qaviolet", (0, 1, 0))
            activate(lambda: fast_click(pointer, ROW), "application", worker=True)

            # Negatives each go through the actual UI. Executable data, hidden
            # files and directories, symlinks, outside root, FIFO, no-display
            # desktop files and broken TryExec must never become launchable rows.
            for q in (
                "qaoutside", "qalink", "qadirectorylink", "qahidden",
                "qaexecutable", "qalauncher", "qapipe", "qanodisplay",
                "qaotherdesktop", "qamissingexec", "qalinkedapp",
            ):
                no_result(q)

            # A returned row cannot open a replacement inode, even at the
            # same path. Re-run the search explicitly for the new contents.
            show()
            search("qaamber", (0, 0, 1))
            original = stage / "outside" / "previous-inode.txt"
            active_files[0].rename(original)
            active_files[0].write_text("private synthetic fixture only\n")
            mark = len(trace())
            fast_keys(pointer, ["Return"])
            trace_after("spotlight activate file", mark)
            trace_after("spotlight open failed", mark)
            assert not mime_marker.exists(), "stale row invoked the MIME handler"
            if CLOSED not in trace()[mark:]:
                dismiss(lambda: fast_keys(pointer, ["Escape"]))

            # Both file and directory go through an isolated local MIME handler.
            assert not mime_marker.exists(), "non-user input launched MIME handler"
            show()
            search("qaamber", (0, 0, 1))
            activate(lambda: fast_keys(pointer, ["Return"]), "file", worker=True)
            wait(lambda: mime_marker.exists() and len(mime_marker.read_text().splitlines()) == 1,
                 "GIO did not call the isolated fixture file handler")
            show()
            search("qacobalt", (0, 0, 1))
            activate(lambda: fast_click(pointer, ROW), "folder", worker=True)
            wait(lambda: len(mime_marker.read_text().splitlines()) == 2,
                 "GIO did not call the isolated fixture folder handler")
            assert [json.loads(x) for x in mime_marker.read_text().splitlines()] == [
                target.name for target in active_files
            ]
            assert active_files[0].read_text() == "private synthetic fixture only\n"

            # Activate a real native app from navigation. The dock launch log
            # proves we exercised the actual application, not merely its card.
            show()
            search("notes", (1, 0, 0))
            mark = len(trace())
            activate(lambda: fast_keys(pointer, ["Return"]), "native")
            trace_after("dock launch local.veyra.Notes pid=", mark)
            trace_after("client surface mapped 475x340", mark)
            pointer.click(225, 167)
            chord(pointer, "a")  # Replace Notes’ built-in sample text.
            keys(pointer, NOTE_SENTINEL)
            chord(pointer, "s")
            note = stage / "data" / "veyra" / "notes" / "note.txt"
            wait(lambda: note.is_file() and note.read_text() == NOTE_SENTINEL,
                 "isolated Notes fixture was not saved")
            first_mtime = note.stat().st_mtime_ns
            show()
            search("qazempty", (0, 0, 0))
            chord(pointer, "s")
            dismiss(lambda: fast_keys(pointer, ["Escape"]))
            assert note.stat().st_mtime_ns == first_mtime, "Spotlight leaked Ctrl+S to Notes"
            keys(pointer, "x")
            chord(pointer, "s")
            wait(lambda: note.read_text() == NOTE_SENTINEL + "x", "focus did not return to Notes")
            assert trace().count("dock launch local.veyra.Notes pid=") == 1
            assert ACTIVATE.findall(trace()) == ["application", "file", "file", "folder", "native"]
            for private in ("qaviolet", "qazmissing", FILE_NAME, FOLDER_NAME, NOTE_SENTINEL):
                assert private not in trace(), "Spotlight trace leaked fixture text/path"

            sock = Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$", trace(), re.M)[1])
            proc.terminate()
            assert proc.wait(timeout=5) == 0
            assert not sock.parent.exists(), "Wayland runtime directory was not cleaned"
        finally:
            if pointer is not None:
                pointer.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)
            if evidence:
                (evidence / "native.log").write_text(log.read_text())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--theme", action="append", choices=("light", "dark"))
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    auth = Path(os.environ.get("XAUTHORITY", ""))
    assert os.environ.get("VEYRA_TEST_XVFB") == "1" and (
        auth.is_file() and auth.parent.name.startswith("xvfb-run.")
    ), "run under a private authenticated xvfb-run, never on the host desktop"
    assert (ROOT / "target/debug/veyra-compositor").is_file(), "build Veyra before running"
    for theme in args.theme or ("light", "dark"):
        out = args.out / theme if args.out else None
        if out:
            out.mkdir(parents=True)
        with tempfile.TemporaryDirectory(prefix=f"veyra-spotlight-live-{theme}-") as temp:
            scenario(Path(temp), theme, out)
        print(f"PASS: {theme}: last-generation search, safe file/app filters, mapped Notes, "
              "explicit benign desktop and independent MIME fixture activations, dismissals and focus",
              flush=True)


if __name__ == "__main__":
    main()
