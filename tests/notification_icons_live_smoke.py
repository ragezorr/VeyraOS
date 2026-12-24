#!/usr/bin/env python3
"""Real notification icon pixels via private D-Bus and Xvfb, never host apps."""

import argparse
from collections import Counter
from contextlib import ExitStack, contextmanager
import ctypes as c
import json
import os
from pathlib import Path
import re
import select
import shutil
import stat
import struct
import subprocess
import sys
import tempfile
import time
import zlib

from file_menu_smoke import ROOT, prepare
from nested_smoke import Pointer
from notification_banner_smoke import snapshot_if_requested
from notification_live_smoke import (
    ANCHOR, AVAILABLE, BANNER, BANNER_CENTER, CENTER, CENTER_PRESENT_ROI,
    Peer, compositor, gv_str, private_bus,
)
from notification_motion_smoke import FrameProbe, fast_click
from settings_smoke import read_screen
from window_state_smoke import wait_for

TITLE, BODY, APP = "Veyra QA icon", "Identical notification copy", "Veyra QA Icon Sender"
BANNER_ICON, CENTER_ICON = (665, 57, 28, 28), (665, 82, 28, 28)
PARK = (526, 474)
ID_A, ID_B = "org.veyra.QaIconA", "org.veyra.QaIconB"
ID_ABSOLUTE, ID_LINK, ID_OTHER = "org.veyra.QaIconAbsolute", "org.veyra.QaIconLink", "org.veyra.QaIconOther"
COLORS_A = ((241, 9, 131), (15, 216, 185), (158, 237, 17), (249, 101, 1))
COLORS_B = ((112, 16, 243), (254, 184, 11), (20, 207, 252), (209, 34, 19))
COLORS_TRAP = ((239, 53, 211), (122, 251, 91), (2, 49, 223), (236, 167, 216))


def encode_icon(colors):
    """Design a transparent 32px fixture with four distinguishable opaque interiors."""
    def chunk(name, payload):
        return struct.pack(">I", len(payload)) + name + payload + struct.pack(">I", zlib.crc32(name + payload))
    pixels = bytearray()
    for y in range(32):
        pixels.append(0)
        for x in range(32):
            opaque = 2 <= x < 30 and 2 <= y < 30
            pixels += bytes((*colors[(x >= 16) + 2 * (y >= 16)], 255)) if opaque else b"\0\0\0\0"
    header = struct.pack(">IIBBBBB", 32, 32, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b"")


def desktop(app, binary, icon):
    return f"[Desktop Entry]\nType=Application\nName={app}\nExec={binary}\nIcon={icon}\nTerminal=false\n"


def configure_fixture(fixture, stage):
    (fixture / "bin").mkdir(mode=0o700)
    applications = fixture / "applications"
    icon_dir = fixture / "icons/hicolor/32x32/apps"
    applications.mkdir(mode=0o700)
    icon_dir.mkdir(parents=True, mode=0o700)
    known_exe = fixture / "bin/qa-icon-sender"
    wrong_exe = fixture / "bin/qa-other-sender"
    original = Path(sys.executable).resolve(strict=True)
    for target in (known_exe, wrong_exe):
        shutil.copyfile(original, target)
        target.chmod(0o700)
    icon_a, icon_b = "veyra-qa-gem-a", "veyra-qa-gem-b"
    (icon_dir / f"{icon_a}.png").write_bytes(encode_icon(COLORS_A))
    (icon_dir / f"{icon_b}.png").write_bytes(encode_icon(COLORS_B))
    sentinel = stage / "outside-private-asset.png"
    sentinel.write_bytes(encode_icon(COLORS_TRAP))
    (icon_dir / "veyra-qa-link.png").symlink_to(sentinel)
    for app_id, exe, name in (
        (ID_A, known_exe, icon_a), (ID_B, known_exe, icon_b),
        (ID_ABSOLUTE, known_exe, str(sentinel)),
        (ID_LINK, known_exe, "veyra-qa-link"),
        (ID_OTHER, wrong_exe, icon_b),
    ):
        (applications / f"{app_id}.desktop").write_text(desktop(APP, exe, name))
    return known_exe, sentinel


@contextmanager
def inotify_file(path):
    lib = c.CDLL("libc.so.6", use_errno=True)
    lib.inotify_init1.argtypes = [c.c_int]
    lib.inotify_add_watch.argtypes = [c.c_int, c.c_char_p, c.c_uint32]
    fd = lib.inotify_init1(os.O_CLOEXEC | os.O_NONBLOCK)
    assert fd >= 0, c.get_errno()
    try:
        # IN_OPEN records opening the asset, independently of what is rendered.
        assert lib.inotify_add_watch(fd, os.fsencode(path), 0x20) >= 0, c.get_errno()
        def opens():
            try:
                return os.read(fd, 4096)
            except BlockingIOError:
                return b""
        yield opens
    finally:
        os.close(fd)


def send_request(peer, request):
    op = request.get("op")
    if op == "close":
        peer.close_notification(request["id"])
        return None
    if op == "signals":
        peer.pump()
        return peer.signals
    assert op == "notify", request
    desktop_id = request.get("desktop")
    extras = []
    if desktop_id is not None:
        extras.append(f"'desktop-entry': <{gv_str(desktop_id)}>")
    if "image_path" in request:
        extras.append(f"'image-path': <{gv_str(request['image_path'])}>")
    for key in ("resident", "transient"):
        if key in request:
            extras.append(f"'{key}': <{str(request[key]).lower()}>")
    hints = "{" + ", ".join(extras) + "}"
    return peer.notification(request.get("title", TITLE), request.get("body", BODY),
                             application=request.get("application", APP), replace=request.get("replace", 0),
                             icon=request.get("icon", ""), actions=request.get("actions", []),
                             timeout=request.get("timeout", 0), hints=hints)


def sender_child():
    address = os.environ["DBUS_SESSION_BUS_ADDRESS"]
    assert re.fullmatch(r"unix:path=/tmp/veyra-notify\.[A-Za-z0-9_]+/bus", address)
    path = Path(address.removeprefix("unix:path="))
    assert path.is_socket() and path.parent.stat().st_uid == os.geteuid()
    assert stat.S_IMODE(path.parent.stat().st_mode) == 0o700
    with Peer(address) as peer:
        print(json.dumps({"pid": os.getpid(), "unique": peer.unique}), flush=True)
        for raw in sys.stdin:
            res = send_request(peer, json.loads(raw))
            print(json.dumps({"id": res}), flush=True)


class Sender:
    def __init__(self, exe, env, stage):
        self.exe = exe
        self.log = (stage / "test-sender.log").open("w+")
        self.env = {k: v for k, v in env.items() if not k.startswith("PYTHON")}
        self.proc = subprocess.Popen(
            [str(exe), "-B", "-s", str(Path(__file__).resolve()), "--sender"],
            cwd=stage, env=self.env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=self.log, text=True,
        )
        try:
            info = self.read()
            assert info["pid"] == self.proc.pid and info["unique"].startswith(":")
            assert Path(f"/proc/{self.proc.pid}/exe").resolve(strict=True) == self.exe
        except BaseException:
            if self.proc.poll() is None:
                self.proc.terminate()
                self.proc.wait(timeout=4)
            self.log.close()
            raise

    def read(self):
        readable, _, _ = select.select([self.proc.stdout], [], [], 7)
        assert readable, "fixture sender did not answer"
        line = self.proc.stdout.readline()
        if not line:
            self.log.seek(0)
            raise RuntimeError(f"fixture sender exited: {self.log.read()}")
        return json.loads(line)

    def request(self, **request):
        self.proc.stdin.write(json.dumps(request, ensure_ascii=False) + "\n")
        self.proc.stdin.flush()
        return self.read()["id"]

    def __enter__(self):
        return self

    def __exit__(self, *_exc):
        if self.proc.poll() is None:
            self.proc.stdin.close()
            try:
                self.proc.wait(timeout=4)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=4)
        self.log.close()
        assert self.proc.returncode == 0, self.proc.returncode


def rgb_counts(probe, region, colors):
    _, packed = probe.read(region)
    freq = Counter(zip(packed[2::4], packed[1::4], packed[0::4]))
    return tuple(sum(n for rgb, n in freq.items() if all(abs(a-b) <= 1 for a,b in zip(rgb, expected)))
                 for expected in colors)


def icon_pixel_count(probe, region, colors):
    return min(rgb_counts(probe, region, colors))


def no_fixture_pixels(probe, region):
    return max(rgb_counts(probe, region, COLORS_A + COLORS_B + COLORS_TRAP)) == 0


def scenario(stage, theme, output):
    env = prepare(stage, theme)
    env.update(
        VEYRA_TEST_XVFB="1", VEYRA_REDUCE_MOTION="1", VEYRA_DESKTOP_TRACE="1",
        GIO_USE_VFS="local",
        XDG_DATA_DIRS=str(stage / "isolated-data"), XDG_CONFIG_DIRS=str(stage / "isolated-config"),
    )
    (stage / "isolated-data").mkdir()
    (stage / "isolated-config").mkdir()
    if output:
        output.mkdir(parents=True)
    try:
        with ExitStack() as stack:
            fixture = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="veyra-notify-icons.", dir="/tmp")))
            sender_exe, outside = configure_fixture(fixture, stage)
            env["VEYRA_NOTIFICATION_ICON_TEST_ROOT"] = str(fixture)
            outside_reads = stack.enter_context(inotify_file(outside))
            address, private_env = stack.enter_context(private_bus(stage, env))
            sender = stack.enter_context(Sender(sender_exe, private_env, stage))
            foreign = stack.enter_context(Peer(address))
            proc, log = stack.enter_context(compositor(stage, private_env))
            pointer = Pointer()
            stack.callback(pointer.close)
            pointer.focus_outer()
            pointer.move(*PARK)
            probe = FrameProbe(pointer)

            def trace():
                return log.read_text()

            def wait(condition, details):
                return wait_for(proc, log, condition, details, timeout=9)

            def mark(token, offset=0):
                wait(lambda: token in trace()[offset:], f"missing {token!r}")

            def snap(name):
                if output:
                    snapshot_if_requested(output, name, read_screen(draw_mouse=False))

            def request(**data):
                rs = sender.request(op="notify", **data)
                assert rs and rs > 0
                return rs

            def banner(**data):
                seen = len(trace())
                rs = request(**data)
                mark(f"{BANNER}id={rs}\n", seen)
                return rs

            def wait_icon(area, colors, complaint):
                # A 32×32 four-color PNG preserves at least 20 exact-source
                # 1× pixels per quadrant even with aspect-preserving filtering.
                wait(lambda: icon_pixel_count(probe, area, colors) >= 20, complaint)

            def popup_icon_open(action):
                seen = len(trace())
                action()
                mark(CENTER + "true", seen)
                wait(lambda: probe.read(CENTER_PRESENT_ROI) != closed_center,
                     "Center was not presented after its event")

            mark(AVAILABLE + "true")
            closed_center = probe.read(CENTER_PRESENT_ROI)
            initial_area = probe.read(BANNER_ICON)
            identity = banner(desktop=ID_A)
            wait(lambda: probe.read(BANNER_ICON) != initial_area, "positive banner never painted")
            snap("banner-positive-probe")
            print("fixture A initial color counts", rgb_counts(probe, BANNER_ICON, COLORS_A), flush=True)
            wait_icon(BANNER_ICON, COLORS_A, "attested local PNG did not render inside banner")
            pixels_a = rgb_counts(probe, BANNER_ICON, COLORS_A)
            snap("banner-known")

            assert banner(desktop=ID_B, replace=identity) == identity
            wait_icon(BANNER_ICON, COLORS_B, "same-ID replacement did not paint second local PNG")
            assert max(rgb_counts(probe, BANNER_ICON, COLORS_A)) == 0
            snap("banner-replaced")

            assert banner(desktop=ID_A, replace=identity, icon=str(outside),
                          image_path="https://example.invalid/veyra-notification-icon.png") == identity
            wait_icon(BANNER_ICON, COLORS_A, "untrusted request icon data overrode verified app identity")
            assert max(rgb_counts(probe, BANNER_ICON, COLORS_TRAP)) == 0

            popup_icon_open(lambda: fast_click(pointer, BANNER_CENTER))
            wait_icon(CENTER_ICON, COLORS_A, "attested notification lost its icon in Center")
            pointer.move(*PARK)
            snap("center-known")
            assert request(desktop=ID_B, replace=identity) == identity
            wait_icon(CENTER_ICON, COLORS_B, "same-ID replacement left stale icon inside Center")
            assert max(rgb_counts(probe, CENTER_ICON, COLORS_A)) == 0
            snap("center-replaced")

            # A different .desktop basename tied to a different executable
            # must not be picked by otherwise-valid fixture sender.
            assert request(desktop=ID_OTHER, replace=identity) == identity
            wait(lambda: no_fixture_pixels(probe, CENTER_ICON), "mismatched .desktop sender was trusted")
            fallback = probe.read(CENTER_ICON)
            snap("center-fallback")

            # Trusted metadata can only name an icon inside allowed roots.
            # Absolute icon metadata / symbolic link must not open even the
            # innocent canary beyond the trusted fixture root.
            for forge in (ID_ABSOLUTE, ID_LINK, "../org.veyra.QaIconA", "https://example.invalid/application.desktop"):
                assert request(desktop=ID_A, replace=identity) == identity
                wait_icon(CENTER_ICON, COLORS_A, "control positive failed before invalid path probe")
                assert request(desktop=forge, replace=identity, icon=str(outside),
                               image_path=str(outside)) == identity
                wait(lambda: probe.read(CENTER_ICON) == fallback and no_fixture_pixels(probe, CENTER_ICON),
                     f"untrusted {forge!r} leaked its icon instead of generic fallback")
                assert not outside_reads(), "caption/image candidate was opened outside the fixture root"

            # Known icon cannot be spoofed by a separate unvalidated actual
            # process, even with identical display string and desktop hint.
            sender.request(op="close", id=identity)
            closed_mark = len(trace())
            pointer.key("Escape")
            mark(CENTER + "false", closed_mark)
            wait(lambda: probe.read(BANNER_ICON) == initial_area, "prior icon not cleared")
            snippet_mark = len(trace())
            forged = send_request(foreign, {"op": "notify", "desktop": ID_A, "icon": str(outside),
                                            "image_path": "https://example.invalid/forged.png"})
            mark(f"{BANNER}id={forged}\n", snippet_mark)
            wait(lambda: probe.read(BANNER_ICON) != initial_area, "untrusted notification did not render")
            assert no_fixture_pixels(probe, BANNER_ICON), "untrusted sender borrowed another app icon"
            fallback_banner = probe.read(BANNER_ICON)
            snap("banner-fallback")
            foreign.close_notification(forged)
            wait(lambda: probe.read(BANNER_ICON) == initial_area, "close left untrusted icon displayed")

            cli_mark = len(trace())
            cli = subprocess.run(
                ["/usr/bin/notify-send", f"--app-name={APP}", "--expire-time=0", "--print-id",
                 f"--icon={outside}", f"--hint=string:desktop-entry:{ID_A}", TITLE, BODY],
                env=private_env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=6, check=True,
            )
            notify_id = int(cli.stdout.strip())
            mark(f"{BANNER}id={notify_id}\n", cli_mark)
            wait(lambda: probe.read(BANNER_ICON) == fallback_banner, "unrelated notify-send did not use generic icon")
            assert no_fixture_pixels(probe, BANNER_ICON)
            assert not outside_reads(), "file outside the verified local icon root was opened"
            for private in (str(sender_exe), str(outside), ID_A, APP, "example.invalid"):
                assert private not in trace(), "notification trace exposed fixture identity or private text"

            if output:
                (output / "sample.json").write_text(json.dumps({
                    "dpi_scale": 1, "window_size": [1000, 670], "theme": theme,
                    "icon_region_banner": BANNER_ICON, "icon_region_center": CENTER_ICON,
                    "opaque_rgb_counts_first_icon": pixels_a,
                    "canary_opens": 0,
                }, indent=2) + "\n")
    finally:
        if output:
            for name in ("native.log", "dbus.log", "test-sender.log"):
                if (stage / name).is_file():
                    (output / name).write_text((stage / name).read_text())


def main():
    if sys.argv[1:] == ["--sender"]:
        sender_child()
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--theme", action="append", choices=("light", "dark"))
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    auth = Path(os.environ.get("XAUTHORITY", ""))
    assert os.environ.get("VEYRA_TEST_XVFB") == "1" and (
        auth.is_file() and auth.parent.name.startswith("xvfb-run.")
    ), "run under an authenticated private Xvfb, never on the host desktop"
    assert (ROOT / "target/debug/veyra-compositor").is_file(), "build Veyra before testing"
    for theme in args.theme or ("light", "dark"):
        output = args.out / theme if args.out else None
        with tempfile.TemporaryDirectory(prefix="veyra-notify-icon-ui-") as stage:
            scenario(Path(stage), theme, output)
        print(f"PASS: {theme} 1×: attested PNG in banner and Center, same-ID replacement, "
              "generic fallback for unknown sender/path, no outside image opens", flush=True)


if __name__ == "__main__":
    main()
