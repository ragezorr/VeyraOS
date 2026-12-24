#!/usr/bin/env python3
"""Real nested Files grid, actual pixel colors from synthetic PDF/video only.
With distro Poppler present: PDF page 1 (not page 2) must render. Without
Poppler: take a second run with invalid PDF in the same slot; artwork is
pixel-identical and only video counts as ready. Never reads user documents.
"""
import argparse
import os
import re
import subprocess
import tempfile
import time
from pathlib import Path
import numpy as np
from dock_stateful_live_smoke import safe_authentication
from file_menu_smoke import ROOT
from nested_smoke import Pointer
from notification_motion_smoke import FrameProbe

PDF_INK = (226, 55, 143)
VIDEO_INK = (25, 194, 105)


def wait_log(proc,log,marker):
    end=time.monotonic()+20
    while time.monotonic()<end and proc.poll() is None:
        text=log.read_text(errors="replace")
        if marker in text: return text
        time.sleep(.08)
    raise AssertionError(f"No {marker!r}, tail: {log.read_text(errors='replace')[-2200:]}")


def pdf():
    # Two conventional, fully rendered pages. The second is deliberately blue.
    streams = [f"q {r/255:.6f} {g/255:.6f} {b/255:.6f} rg 0 0 90 150 re f Q\n".encode()
               for r, g, b in (PDF_INK,(0, 0, 255))]
    # A little graphic report: chart bars and three short title rules; first
    # page remains visibly different from an invented generic PDF badge.
    streams[0] += (b"q 1 .96 .91 rg 12 115 59 5 re 12 106 39 3 re 12 99 46 3 re f "
                   b".41 .06 .21 rg 12 20 66 3 re f .99 .76 .22 rg 14 23 10 32 re "
                   b"29 23 10 47 re 44 23 10 39 re 59 23 10 58 re f Q\n")
    obj = [b"<< /Type /Catalog /Pages 2 0 R >>", b"<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>"]
    for i,s in enumerate(streams):
        obj += [f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 90 150] /Resources << >> /Contents {4+i*2} 0 R >>".encode(),
                f"<< /Length {len(s)} >>\nstream\n".encode() + s + b"endstream"]
    raw = bytearray(b"%PDF-1.4\n")
    offsets = [0]
    for i, body in enumerate(obj,1):
        offsets.append(len(raw))
        raw += f"{i} 0 obj\n".encode() + body + b"\nendobj\n"
    at=len(raw)
    raw += f"xref\n0 {len(offsets)}\n0000000000 65535 f \n".encode()
    for offset in offsets[1:]:
        raw += f"{offset:010} 00000 n \n".encode()
    raw += f"trailer\n<< /Size {len(offsets)} /Root 1 0 R >>\nstartxref\n{at}\n%%EOF\n".encode()
    return bytes(raw)


def video(dest):
    # The first frame is red, while the representative frame is green.
    # A synthetic landscape with two hills and a sun. The flat test color
    # survives at the corners, making the aspect/geometry check exact.
    frame=np.empty((80,160,3),dtype=np.uint8);frame[:]=VIDEO_INK
    yy,xx=np.mgrid[:80,:160]
    frame[((xx-118)**2+(yy-18)**2)<80]=(255,224,94)
    frame[(yy>63-.52*np.maximum(0,56-np.abs(xx-62)))&(yy<66)&(xx>5)&(xx<155)]=(21,87,100)
    frame[(yy>68-.8*np.maximum(0,30-np.abs(xx-111)))&(yy<71)&(xx>23)&(xx<155)]=(9,64,76)
    raw = bytes([200, 33, 23])*160*80 + frame.tobytes()*11
    encoders={".mkv":["-c:v","ffv1"],".webm":["-c:v","libvpx-vp9","-lossless","1"],".mp4":["-c:v","libx264","-crf","0"],".mov":["-c:v","libx264","-crf","0"]}
    subprocess.run(["/usr/bin/ffmpeg","-v","error","-f","rawvideo","-pix_fmt","rgb24","-s","160x80",
                    "-r","12","-i","pipe:0",*encoders[dest.suffix],"-threads:v","1", str(dest)],
                   input=raw, timeout=6, check=True)


def run(stage, theme, scale, pack, authentic, pdf_present):
    for name in ["fixture","home","runtime","config","data","state","cache"]:
        (stage/name).mkdir(mode=0o700)
    (stage/"appearance").write_text(theme+"\n")
    root=stage/"fixture"
    (root/"01-page.pdf").write_bytes(pdf() if authentic else b"not a PDF")
    suffix={("light",1):"mkv",("light",2):"mp4",("dark",1):"webm",("dark",2):"mov"}[(theme,scale)]
    video(root/f"02-clip.{suffix}")
    (root/"03-broken.mp4").write_bytes(b"not a movie")
    (root/"04-symlink.pdf").symlink_to(root/"01-page.pdf")
    baseline={p.name:(p.lstat().st_ino,p.lstat().st_size,p.lstat().st_mtime_ns) for p in root.iterdir()}
    env={k:v for k,v in os.environ.items() if k in ("DISPLAY","XAUTHORITY","LANG","PATH","XKB_CONFIG_ROOT")}
    env.update(HOME=str(stage/"home"),XDG_RUNTIME_DIR=str(stage/"runtime"),XDG_CONFIG_HOME=str(stage/"config"),
               XDG_STATE_HOME=str(stage/"state"), XDG_DATA_HOME=str(stage/"data"),XDG_CACHE_HOME=str(stage/"cache"),
               XDG_CONFIG_DIRS=str(stage/"config"), GIO_USE_VFS="local", WINIT_UNIX_BACKEND="x11",
               LIBGL_ALWAYS_SOFTWARE="1",WINIT_X11_SCALE_FACTOR=str(scale),VEYRA_SESSION_THEME_FILE=str(stage/"appearance"),
               VEYRA_COLLOID_ICON_THEME=str(pack),VEYRA_FILES_START_DIR=str(root),VEYRA_SYSTEM_THEME=theme,
               VEYRA_SYSTEM_CONTROLS="readonly",VEYRA_DESKTOP_TRACE="1",VEYRA_FILES_TRACE="1",WAYLAND_DEBUG="client")
    log = stage/"smoke.log"
    ptr=None
    with log.open("w") as out:
        proc=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-files"],cwd=ROOT,
                              stdin=subprocess.DEVNULL,env=env,stdout=out,stderr=out)
        try:
            wait_log(proc,log,"client surface mapped 708x413")
            wait_log(proc,log,"desktop frame ready %dx%d"%(1000*scale,670*scale))
            trace=wait_log(proc,log,"files thumbnails requested=3 ready="+str(1+int(authentic and pdf_present)))
            trace=wait_log(proc,log,f", {708*scale}, {413*scale}, {708*scale*4},")
            assert re.search(r"create_buffer\([^\n]*, "+str(708*scale)+", "+str(413*scale)+",", trace), "wrong client physical buffer"
            ptr=Pointer()
            ptr.focus_outer()
            probe=FrameProbe(ptr)
            region=(160*scale,100*scale,540*scale,100*scale)
            def snapshot():
                stride,data=probe.read(region)
                return np.frombuffer(data,np.uint8).reshape(region[3],stride//4,4)[:,:region[2],:3][:,:,::-1].copy()
            def mask(frame,ink):
                return np.max(np.abs(frame.astype(np.int16)-np.array(ink)),axis=2)<=3
            deadline=time.monotonic()+4
            while True:
                raw=snapshot()
                v=mask(raw,VIDEO_INK)
                if v.sum()>600*scale*scale: break
                assert time.monotonic()<deadline,"real representative video pixels absent"
                time.sleep(.05)
            ys,xs=np.where(v)
            assert 1.8<=(xs.max()-xs.min()+1)/(ys.max()-ys.min()+1)<=2.15, "video aspect ratio changed"
            pdf_mask=mask(raw,PDF_INK)
            if authentic and pdf_present:
                assert pdf_mask.sum()>600*scale*scale,"not page 1"
                ys,xs=np.where(pdf_mask)
                assert .52<=(xs.max()-xs.min()+1)/(ys.max()-ys.min()+1)<=.70, "PDF aspect ratio changed"
            else:
                assert pdf_mask.sum()<20*scale*scale,"unexpected PDF contents"
            assert baseline=={p.name:(p.lstat().st_ino,p.lstat().st_size,p.lstat().st_mtime_ns) for p in root.iterdir()}
            # Same slot in both launches. Exclude toolbar/filename/time.
            return raw[:63*scale,:119*scale].copy()
        finally:
            if ptr: ptr.close()
            proc.terminate()
            try: proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                proc.kill();proc.wait()


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pack",type=Path,required=True); parser.add_argument("--theme",choices=("light","dark"),required=True)
    parser.add_argument("--scale",type=int,choices=(1,2),required=True)
    parser.add_argument("--expect-pdf",choices=("page","icon"),help="explicit reference for missing/mismatched backend")
    args=parser.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB")=="1"
    safe_authentication()
    assert args.pack.is_dir()
    packdir=ROOT/"target/veyra-tools/arch-poppler-26.12.0-1-x86_64"
    present=(Path("/usr/bin/pdftoppm").is_file() or
             all((packdir/n).is_file() for n in ("pdftoppm","libpoppler.so.167","libgpgmepp.so.7")))
    if args.expect_pdf: present=args.expect_pdf=="page"
    with tempfile.TemporaryDirectory(prefix="veyra-media-check.") as temp:
        p=Path(temp)
        (p/"normal").mkdir()
        left=run(p/"normal",args.theme,args.scale,args.pack.resolve(),True,present)
        if not present:
            (p/"fallback").mkdir()
            right=run(p/"fallback",args.theme,args.scale,args.pack.resolve(),False,present)
            assert np.array_equal(left,right), "missing PDF backend changed default artwork"
    print(f"PASS {args.theme} {args.scale}x video representative frame, PDF " +
          ("actual first page" if present else "pixel-identical type fallback"),flush=True)


if __name__=="__main__":
    main()
