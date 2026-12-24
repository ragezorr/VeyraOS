#!/usr/bin/env python3
"""Real native PDF pages and silent video seeking on isolated Xvfb fixture files."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile
import time

from file_menu_smoke import ROOT, prepare
from file_trash_smoke import startup_wait
from files_smoke import modified_tree
from nested_smoke import Pointer
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen, pixel


def write_pdf(path):
    # Minimal local PDF containing two distinct solid-color vector pages.
    # This is test data, not a downloaded/protected document.
    red = b"1 0 0 rg 0 0 360 240 re f"
    blue = b"0 0 1 rg 0 0 360 240 re f"
    objs = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 360 240] /Contents 5 0 R >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 360 240] /Contents 6 0 R >>",
        b"<< /Length %d >>\nstream\n" % len(red) + red + b"\nendstream",
        b"<< /Length %d >>\nstream\n" % len(blue) + blue + b"\nendstream",
    ]
    out = bytearray(b"%PDF-1.4\n")
    offsets = [0]
    for i, obj in enumerate(objs, 1):
        offsets.append(len(out))
        out.extend(str(i).encode() + b" 0 obj\n" + obj + b"\nendobj\n")
    xref = len(out)
    out.extend(b"xref\n0 %d\n0000000000 65535 f \n" % len(offsets))
    for offset in offsets[1:]:
        out.extend(b"%010d 00000 n \n" % offset)
    out.extend(b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" %
               (len(offsets), xref))
    path.write_bytes(out)


def write_video(path):
    # Deliberately silent synthetic colored test frames; no audio or fetched assets.
    subprocess.run([
        "/usr/bin/ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error",
        "-f", "lavfi", "-i", "color=c=red:s=160x96:r=4:d=4",
        "-f", "lavfi", "-i", "color=c=lime:s=160x96:r=4:d=4",
        "-filter_complex", "[0:v][1:v]concat=n=2:v=1:a=0[out]",
        "-map", "[out]", "-an", "-threads", "1", "-c:v", "mpeg4",
        "-q:v", "3", str(path),
    ], check=True, timeout=20)


def color_count(frame, color):
    def selected(rgb):
        r, g, b = rgb
        if color == "red":
            return r >= 180 and g < 75 and b < 75
        if color == "blue":
            return b >= 180 and r < 75 and g < 75
        return g >= 180 and r < 75 and b < 75
    return sum(selected(pixel(frame, x, y))
               for y in range(135, 355, 8) for x in range(125, 630, 8))


def wait_pixels(color):
    # The native Quick Look card may be different sizes depending on mode;
    # demand many actual saturated document pixels rather than a status trace.
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        screen = read_screen(draw_mouse=False)
        if color_count(screen, color) > 60:
            return screen
        time.sleep(.12)
    raise AssertionError(f"Quick Look did not show actual {color} fixture pixels")


def exercise(stage, theme, out):
    env = prepare(stage, theme)
    env.update(VEYRA_WINDOW_MOTION_TRACE="1", VEYRA_REDUCE_MOTION="0")
    fixture = stage / "fixture"
    for entry in fixture.iterdir():
        if entry.is_dir():
            entry.rmdir()
        else:
            entry.unlink()
    pdf = fixture / "01-pages.pdf"
    clip = fixture / "02-silent.mp4"
    write_pdf(pdf)
    write_video(clip)
    baseline = modified_tree(fixture)
    log = stage / "native.log"
    with log.open("w") as output:
        proc = subprocess.Popen([ROOT / "target/debug/veyra-compositor", "--desktop", "--open-files"],
                                cwd=ROOT, env=env, stdout=output, stderr=output)
        ptr = None
        try:
            startup_wait(proc, log, "window motion settled kind=first-map")
            ptr = Pointer()
            ptr.focus_outer()

            def preview(marker, key=None, click=None):
                count = log.read_text().count(marker)
                if click is not None:
                    ptr.click(*click)
                else:
                    ptr.key(key or "space")
                # Media has two independently bounded decoder calls (up to
                # 2.4 s each). Existing 4 s UI helper is intentionally not used.
                startup_wait(proc, log, marker, count + 1)

            def snap(name, color):
                frame = wait_pixels(color)
                if out is not None:
                    snapshot_if_requested(out, name, frame)

            ptr.click(242, 146)
            preview("files quicklook pdf page=1 next=true")
            snap("pdf-first", "red")
            preview("files quicklook pdf page=2 next=false", click=(682, 406))
            snap("pdf-second", "blue")
            before = log.read_text().count("quicklook=pdf")
            ptr.key("Page_Down")
            time.sleep(.35)
            assert log.read_text().count("quicklook=pdf") == before, "last-page control is not bounded"
            preview("files quicklook pdf page=1 next=true", "Page_Up")
            snap("pdf-back", "red")
            ptr.key("space")
            ptr.click(350, 146)
            preview("files quicklook video second=0 next=true")
            snap("video-start", "red")
            preview("files quicklook video second=5 next=false", "Page_Down")
            snap("video-seek", "green")
            before = log.read_text().count("quicklook=video")
            ptr.key("Page_Down")
            time.sleep(.35)
            assert log.read_text().count("quicklook=video") == before, "last video seek is not bounded"
            preview("files quicklook video second=0 next=true", click=(653, 406))
            snap("video-back", "red")
            ptr.key("space")
            assert modified_tree(fixture) == baseline, "preview mutated test content"

            # Reopen a page and then replace the observed file inode. The
            # navigation worker must refuse stale sources, never decode the replacement.
            ptr.click(242, 146)
            preview("quicklook=pdf")
            new = fixture / ".new.pdf"
            write_pdf(new)
            os.replace(new, pdf)
            preview("quicklook=metadata", "Page_Down")
            ptr.key("Escape")
            proc.terminate()
            assert proc.wait(timeout=8) == 0
            print(f"PASS Quick Look media {theme}: actual PDF pages, silent seek frames, bounds, untouched files, stale inode rejected", flush=True)
        except Exception as failure:
            raise AssertionError(f"{failure}\n{log.read_text()}") from failure
        finally:
            if ptr:
                ptr.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=8)
            if out is not None:
                (out / "native.log").write_text(log.read_text())


def main():
    assert os.environ.get("VEYRA_TEST_XVFB") == "1", "use private Xvfb"
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    for theme in ("light", "dark"):
        out = args.out / theme if args.out else None
        if out:
            out.mkdir(parents=True, exist_ok=False)
        with tempfile.TemporaryDirectory(prefix=f"veyra-quicklook-media-{theme}-") as temp:
            exercise(Path(temp), theme, out)


if __name__ == "__main__":
    main()
