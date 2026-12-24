#!/usr/bin/env python3
"""Synthetic actual copy and distinct XDG progress toplevel in nested Xvfb."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_batch_copy_smoke import DESKTOP, DOWNLOADS, HOME, ROOT, exact_file, prepare_batch, row
from nested_smoke import Pointer
from notes_smoke import chord
from notification_motion_smoke import FrameProbe, fast_click

TITLE = "Копирование"
APP_ID = "local.veyra.Files.Progress"
WINDOW = (405, 84)
CLOSE = (16, 16)
STOP = (386, 56)
OPEN = "files copy progress window open=true"
MAPPED = "files copy progress window mapped 405x84"
PLACED = re.compile(r"files progress mapped (\d+),(\d+) keyboard-owner=(true|false)")
HIDDEN = "files copy progress window open=false reason=hidden"
STOP_REQUEST = "files copy progress stop=true"
BATCH = "files batch copy total=3"
STOPPED = "files batch stopped=true"
MUT_PENDING = "files mutation status=pending"
NAMES = ("01 — QA batch Альфа 100%.txt", "02 — Не выбрано.txt", "03 — QA batch КОЛЛИЗИЯ.txt")
BYTES = 120 * 1024 * 1024


def encode_frame(output, label, frame, wh=(1000, 670)):
    if output:
        stride, data = frame
        w, h = wh
        assert stride == w * 4
        subprocess.run([
            "ffmpeg", "-nostdin", "-v", "error", "-f", "rawvideo", "-video_size",
            f"{w}x{h}", "-pixel_format", "bgr0", "-i", "pipe:0", "-frames:v", "1",
            "-threads", "1", str(output / (label+".png")),
        ], input=data, check=True, timeout=5)


def wait_fast(predicate, diagnostic, limit=5.0):
    timeout = time.monotonic() + limit
    while time.monotonic() < timeout:
        found = predicate()
        if found:
            return found
        time.sleep(.004)
    raise AssertionError(diagnostic)


def syntax_of_progress_surface(full, new):
    title = re.findall(
        rf'xdg_toplevel[#@](\d+)\.set_title\((?:Some\()?"{TITLE}"\)', new,
    )
    app_id = re.findall(
        rf'xdg_toplevel[#@](\d+)\.set_app_id\((?:Some\()?"{re.escape(APP_ID)}"\)', new,
    )
    assert title and app_id and title[-1] == app_id[-1], (title, app_id)
    child = title[-1]
    parent = re.findall(rf"xdg_toplevel[#@]{child}\.set_parent\(xdg_toplevel[#@](\d+)\)", new)
    assert parent and parent[-1] != child, (child, parent)
    assert re.search(rf'xdg_toplevel[#@]{parent[-1]}\.set_app_id\((?:Some\()?"local\.veyra\.Files"\)', full)
    xdg = re.findall(rf"xdg_surface[#@](\d+)\.get_toplevel\((?:new id )?xdg_toplevel[#@]{child}\)", new)
    assert xdg, child
    surface = re.findall(
        rf"\.get_xdg_surface\((?:new id )?xdg_surface[#@]{xdg[-1]}, wl_surface[#@](\d+)\)",
        new,
    )
    assert surface, xdg
    assert re.search(rf"wl_surface[#@]{surface[-1]}\.attach\(wl_buffer[#@]\d+", new)
    return child, parent[-1], surface[-1]


def exercise(stage, theme, output, origin):
    root, env = prepare_batch(stage, theme)
    # Ordinary worker I/O on proven disposable inputs, not timing injection.
    for name in NAMES[:2]:
        with (root / name).open("wb") as f:
            f.truncate(BYTES)
    expected = {name: exact_file(root / name) for name in NAMES}
    # Only protocol between nested Veyra and private synthetic clients is traced.
    env["WAYLAND_DEBUG"] = "client"
    log = stage / "native.log"
    with log.open("w") as stream:
        process = subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-files"],
                                   cwd=ROOT, env=env, stdout=stream, stderr=stream, text=True)
        pointer = None
        try:
            wait_log(process, log, "client surface mapped 708x413")
            pointer = Pointer()
            pointer.focus_outer()
            probe = FrameProbe(pointer)
            x,y = origin
            w,h = WINDOW

            def event(action, *markers):
                before = log.read_text()
                action()
                for marker in markers:
                    wait_log(process, log, marker, before.count(marker)+1)
                return log.read_text()[len(before):]

            def real_keys(ch, first):
                for key, down in ((first,1),(ch,1),(ch,0),(first,0)):
                    code = pointer.lib.XKeysymToKeycode(pointer.d, pointer.lib.XStringToKeysym(key.encode()))
                    pointer.test.XTestFakeKeyEvent(pointer.d, code, down, 0)
                pointer.lib.XFlush(pointer.d)

            def persisted(names, destination):
                assert {entry.name for entry in destination.iterdir()} == set(names)
                for name in names:
                    actual = exact_file(destination / name)
                    assert actual[0] != expected[name][0]
                    assert actual[2] == expected[name][2] and actual[-1] == expected[name][-1]
                assert {name: exact_file(root/name) for name in NAMES} == expected

            def real_window_action(which, target, before_title):
                offset = len(log.read_text())
                baseline = probe.read((x,y,w,h))
                real_keys("v", "Control_L")
                def once_mapped():
                    content = log.read_text()[offset:]
                    placement = PLACED.findall(content)
                    if OPEN not in content or MAPPED not in content or not placement:
                        return None
                    px, py, parent_focus = placement[-1]
                    assert (int(px), int(py), parent_focus) == (x, y, "true"), content
                    assert "client surface mapped 405x84" in content
                    if "files batch copy total=" in content:
                        return None
                    observed = [int(value) for value in re.findall(r"files batch progress completed=(\d+) total=3", content)]
                    completed = observed[-1] if observed else 0
                    if completed > 1 or (target / NAMES[completed]).exists():
                        return None
                    current = probe.read((x,y,w,h))
                    if current == baseline:
                        return None
                    stride, pixels = current
                    gray = {b"\xd9\xd6\xd4", b"\x36\x37\x3a", b"\x59\x53\x51"}
                    colors = [
                        pixels[ybar*stride + xbar*4:ybar*stride + xbar*4+3]
                        for ybar in range(50,58) for xbar in range(66,368)
                    ]
                    blue_count = sum(b>=145 and b-r>=60 and g-r>=28 for b,g,r in colors)
                    if blue_count + sum(pixel in gray for pixel in colors) < 200:
                        return None
                    if which == "hide" and blue_count<100:
                        return None
                    return completed, probe.read((0,0,1000,670))
                count, frame = wait_fast(once_mapped, "progress surface was not mapped while a real item was active")
                local = CLOSE if which == "hide" else STOP
                fast_click(pointer, (x+local[0], y+local[1]))
                result_token = HIDDEN if which == "hide" else STOPPED
                wait_log(process, log, result_token, before_title.count(result_token)+1)
                wait_log(process, log, BATCH, before_title.count(BATCH)+1)
                new = log.read_text()[offset:]
                identity = syntax_of_progress_surface(log.read_text(), new)
                assert "files batch conflict open=true" not in new
                samples = [
                    tuple(map(int, values))
                    for values in re.findall(
                        r"files copy progress bytes=(\d+) total=(\d+) file_bytes=(\d+) file_total=(\d+)",
                        new,
                    )
                ]
                target_total = BYTES*2 + expected[NAMES[2]][2]
                assert samples, new
                if which == "hide":
                    # A fast file can finish inside a 50 ms coalescing
                    # interval. A genuine intermediate group amount suffices.
                    assert any(0 < done < total for done, total, _, _ in samples), samples
                assert all(total == target_total and 0<=done<=total and 0<=fb<=ft
                           for done,total,fb,ft in samples), samples
                assert [item[0] for item in samples] == sorted(item[0] for item in samples)
                encode_frame(output, "progress-before-"+which, frame)
                if which == "hide":
                    assert STOPPED not in new and STOP_REQUEST not in new
                    assert new.count(OPEN) == 1, "hidden child unexpectedly reopened"
                    assert BATCH + " copied=3 failed=0" in new, new
                    persisted(NAMES, target)
                else:
                    assert new.count(STOP_REQUEST) == 1 and HIDDEN not in new
                    completed = re.findall(r"files batch stopped=true completed=(\d+) total=3", new)
                    assert completed and int(completed[-1]) in (count,count+1), new
                    persisted(NAMES[:int(completed[-1])], target)
                print(f"{theme}: actual progress XDG toplevel={identity[0]} "
                      f"parent={identity[1]} wl_surface={identity[2]} "
                      f"{which} clicked before item {count+1} publication", flush=True)

            event(lambda: chord(pointer,"2"), "view=list")
            event(lambda: pointer.click(*row(4)), "files selection count=1")
            pointer.hold_key("Shift_L",1)
            try:
                event(lambda: pointer.click(*row(6)), "files selection count=3")
            finally: pointer.hold_key("Shift_L",0)
            event(lambda: chord(pointer,"c"), "files clipboard status=batch-copied count=3")
            event(lambda: pointer.click(*DESKTOP), "nav depth=1")
            real_window_action("hide", root/"Desktop", log.read_text())
            event(lambda: pointer.click(*HOME), "nav depth=0")
            event(lambda: pointer.click(*DOWNLOADS), "nav depth=1")
            real_window_action("stop", root/"Downloads", log.read_text())
            process.terminate()
            assert process.wait(timeout=5)==0
        except Exception as error:
            # The full protocol log is diagnostic output only, not a public artifact.
            raise AssertionError(f"{error}\n{log.read_text()[-12000:]}") from error
        finally:
            if pointer: pointer.close()
            if process.poll() is None:process.terminate();process.wait(timeout=5)
            if output:(output/"native.log").write_text(log.read_text())


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    parser.add_argument("--theme",choices=("light","dark"))
    # A disk-backed private fixture makes the real running window observable
    # on fast machines; tmpfs may complete before xdg_configure/first buffer.
    parser.add_argument("--tmp-root",type=Path,default=Path("/var/tmp"))
    parser.add_argument("--origin",nargs=2,type=int,default=(323,92),
                        metavar=("X","Y"),help="native global progress toplevel origin at DPR1")
    args=parser.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB")=="1", "only on private 1000×670 Xvfb"
    assert 0<=args.origin[0]<=1000-WINDOW[0] and 0<=args.origin[1]<=670-WINDOW[1]
    for theme in (args.theme,) if args.theme else ("light","dark"):
        output=args.out/theme if args.out else None
        if output:output.mkdir(parents=True,exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-detached-copy-", dir=args.tmp_root) as stage:
            exercise(Path(stage),theme,output,args.origin)
        print("PASS native separate progress window",theme,flush=True)
if __name__=="__main__":main()
