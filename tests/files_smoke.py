#!/usr/bin/env python3
"""Exercise the native Files window with only a disposable read-only fixture."""
import os
from pathlib import Path
import re
import struct
import subprocess
import tempfile
import zlib

from desktop_smoke import wait_log
from nested_smoke import Pointer
from notes_smoke import chord
from settings_smoke import read_screen, pixel

FILES = (454, 635)
IMAGE_INK = (212, 41, 119)
JPEG_INK = (24, 183, 127)


def fixture_png(color=IMAGE_INK):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", 160, 84, 8, 2, 0, 0, 0)
    row = b"\x00" + bytes(color) * 160
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(row * 84))
        + chunk(b"IEND", b"")
    )


def assert_image_visible(color=IMAGE_INK, tolerance=0):
    for _ in range(8):
        screen = read_screen()
        if any(
            max(abs(a - b) for a, b in zip(pixel(screen, x, y), color)) <= tolerance
            for x in range(190, 610, 9) for y in range(90, 385, 9)
        ):
            return
    raise AssertionError("Quick Look reported an image but did not render the fixture pixels")


def modified_tree(root):
    return {str(p.relative_to(root)): (p.stat().st_size, p.stat().st_mtime_ns)
            for p in root.rglob("*") if not p.is_symlink()}


def alt(pointer, key):
    pointer.hold_key("Alt_L", 1)
    try:
        pointer.key(key)
    finally:
        pointer.hold_key("Alt_L", 0)


def main():
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "use an isolated Xvfb display"
    exe = Path("target/debug/veyra-compositor").resolve()
    with tempfile.TemporaryDirectory(prefix="veyra-files-test-") as directory:
        stage = Path(directory)
        for name in ("runtime", "config", "data", "home"):
            (stage / name).mkdir(mode=0o700)
        home = stage / "Projects"
        home.mkdir()
        project = home / "Veyra"
        project.mkdir()
        (project / "План.txt").write_text("Only a test fixture.")
        for i in range(37):
            (home / f"Материал {i:02}.md").write_text(f"Fixture {i}")
        (home / "00-preview.png").write_bytes(fixture_png())
        (home / "04-photo.jpg").write_bytes(subprocess.check_output(
            ["ffmpeg", "-v", "error", "-f", "image2pipe", "-c:v", "png", "-i", "pipe:0",
             "-frames:v", "1", "-threads:v", "1", "-f", "image2pipe", "-c:v", "mjpeg", "pipe:1"],
            input=fixture_png(JPEG_INK), timeout=5,
        ))
        (home / "01-readme.txt").write_text("Проверка предпросмотра\nRead as plain text only.\n")
        for name in ("02-document.pdf", "03-archive.zip"):
            (home / name).write_bytes(b"Only metadata is supported for this fixture")
        (home / ".hidden").write_text("must not be listed")
        (home / "shortcut").symlink_to(stage, target_is_directory=True)
        baseline = modified_tree(home)
        appearance = stage / "appearance"
        appearance.write_text("light\n")
        env = {
            **os.environ,
            "VEYRA_DESKTOP_TRACE": "1", "VEYRA_FILES_TRACE": "1",
            "VEYRA_WINDOW_MOTION_TRACE": "1", "VEYRA_REDUCE_MOTION": "0",
            "VEYRA_FILES_START_DIR": str(home),
            "VEYRA_SESSION_THEME_FILE": str(appearance), "VEYRA_SYSTEM_THEME": "light",
            "HOME": str(stage / "home"), "XDG_RUNTIME_DIR": str(stage / "runtime"), "XDG_CONFIG_HOME": str(stage / "config"),
            "XDG_DATA_HOME": str(stage / "data"), "LIBGL_ALWAYS_SOFTWARE": "1",
        }
        for key in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET", "VEYRA_DOCK_LEGACY_TWO"):
            env.pop(key, None)
        log = stage / "compositor.log"
        pointer = None
        with log.open("w") as output:
            compositor = subprocess.Popen(
                [exe, "--desktop"], env=env, stdout=output, stderr=output,
            )
            try:
                status = wait_log(compositor, log, "desktop frame ready 1000x670")
                socket = Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$", status, re.M)[1])
                pointer = Pointer()
                pointer.focus_outer()
                order = wait_log(compositor, log, "dock native order local.veyra.Files:")
                files_center = tuple(map(int, re.findall(r"local\.veyra\.Files:(\d+),(\d+)", order)[-1]))
                pointer.click(*files_center)
                wait_log(compositor, log, "dock launch local.veyra.Files pid=")
                wait_log(compositor, log, "client surface mapped 708x413")
                wait_log(compositor, log, "ready=708x413")
                # The cold launch reveal now occupies the first presented
                # frames; wait for its actual final geometry before input.
                wait_log(compositor, log, "window motion settled kind=first-map")

                # Finder opens with a double-click; Return edits the name.
                pointer.move(242, 146)
                for down in (1, 0, 1, 0):
                    pointer.test.XTestFakeButtonEvent(pointer.d, 1, down, 0)
                pointer.lib.XFlush(pointer.d)
                wait_log(compositor, log, "nav depth=1 entries=1 unavailable=false")
                alt(pointer, "Left")
                wait_log(compositor, log, "nav depth=0 entries=43 unavailable=false")
                alt(pointer, "Right")
                wait_log(compositor, log, "nav depth=1 entries=1 unavailable=false", count=2)
                alt(pointer, "Left")
                wait_log(compositor, log, "nav depth=0 entries=43 unavailable=false", count=2)

                chord(pointer, "2")
                wait_log(compositor, log, "view=list")
                pointer.key("Down")  # select first row before scrolling through the toolbar
                pointer.key("Page_Down")
                wait_log(compositor, log, "scroll=160")
                chord(pointer, "1")
                wait_log(compositor, log, "view=grid")

                # View changes now retain the selected first row (the
                # folder). One Right selects the next, the PNG fixture.
                # Selection alone must not try to load it.
                pointer.key("Right")
                assert "quicklook=" not in log.read_text()
                pointer.key("space")
                wait_log(compositor, log, "quicklook=image")
                assert_image_visible()
                pointer.key("Escape")
                pointer.click(591, 61)
                wait_log(compositor, log, "quicklook=image", count=2)
                pointer.key("Escape")
                pointer.key("Right")
                pointer.key("space")
                wait_log(compositor, log, "quicklook=text")
                pointer.key("Escape")
                pointer.key("Right")
                pointer.key("space")
                wait_log(compositor, log, "quicklook=metadata")
                pointer.key("Escape")
                pointer.key("Right")
                pointer.key("Right")
                pointer.key("space")
                wait_log(compositor, log, "quicklook=image", count=3)
                assert_image_visible(JPEG_INK, 5)
                pointer.key("Escape")
                pointer.click(663, 61)
                wait_log(compositor, log, "more=true")
                pointer.click(590, 122)
                wait_log(compositor, log, "details=metadata")
                pointer.key("Escape")
                pointer.click(663, 61)
                wait_log(compositor, log, "more=true", count=2)
                pointer.click(590, 152)
                wait_log(compositor, log, "search=active")
                pointer.key("Escape")

                light = pixel(read_screen(), 700, 438)
                temporary = stage / "appearance-next"
                temporary.write_text("dark\n")
                temporary.replace(appearance)
                wait_log(compositor, log, "theme=dark")
                for _ in range(12):
                    dark = pixel(read_screen(), 700, 438)
                    if sum(light) - sum(dark) > 240:
                        break
                else:
                    raise AssertionError(f"Files did not repaint on theme change: {light=} {dark=}")

                center = tuple(map(int, re.findall(r"local\.veyra\.Files:(\d+),(\d+)", log.read_text())[-1]))
                pointer.click(*center)
                status = wait_log(compositor, log, "dock focus local.veyra.Files")
                assert status.count("dock launch local.veyra.Files pid=") == 1
                assert modified_tree(home) == baseline, "real file tree was modified"
                compositor.terminate()
                assert compositor.wait(timeout=5) == 0
                assert not socket.parent.exists()
                print("PASS: Files from the Dock, folder navigation/history, view/scroll, Quick Look PNG/JPEG/text and PDF metadata, toolbar details/search, live theme, window reuse, no writes")
            finally:
                if pointer is not None:
                    pointer.close()
                if compositor.poll() is None:
                    compositor.terminate()
                    compositor.wait(timeout=5)


if __name__ == "__main__":
    main()
