#!/usr/bin/env python3
"""Native Finder search: actual displayed animation, reversal, quiescence."""
import argparse
import ctypes as C
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_menu_smoke import ROOT, prepare
from file_trash_smoke import startup_wait
from nested_smoke import Pointer
from notification_banner_smoke import snapshot_if_requested

MOTION = re.compile(r"files toolbar search motion progress=(\d+) width=(\d+)")

class XImage(C.Structure):
    _fields_ = [("width", C.c_int), ("height", C.c_int), ("xoffset", C.c_int),
               ("format", C.c_int), ("data", C.c_void_p), ("byte_order", C.c_int),
               ("bitmap_unit", C.c_int), ("bitmap_bit_order", C.c_int),
               ("bitmap_pad", C.c_int), ("depth", C.c_int),
               ("bytes_per_line", C.c_int), ("bits_per_pixel", C.c_int),
               ("red_mask", C.c_ulong), ("green_mask", C.c_ulong), ("blue_mask", C.c_ulong)]

def capture(ptr):
    x = ptr.lib
    x.XGetImage.argtypes = [C.c_void_p, C.c_ulong, C.c_int, C.c_int,
                            C.c_uint, C.c_uint, C.c_ulong, C.c_int]
    x.XGetImage.restype = C.POINTER(XImage)
    x.XDestroyImage.argtypes = [C.POINTER(XImage)]
    root = x.XDefaultRootWindow(ptr.d)
    image = x.XGetImage(ptr.d, root, 0, 0, 1000, 670, 0xffffffff, 2)
    assert image
    try:
        im = image.contents
        assert (im.bits_per_pixel, im.byte_order, im.bytes_per_line) == (32, 0, 4000)
        assert (im.red_mask, im.green_mask, im.blue_mask) == (0xff0000, 0xff00, 0xff)
        raw = C.string_at(im.data, 4000 * 670)
        rgb = bytearray(1000*670*3)
        rgb[0::3], rgb[1::3], rgb[2::3] = raw[2::4], raw[1::4], raw[0::4]
        return bytes(rgb)
    finally:
        x.XDestroyImage(image)

def crop(frame, rect):
    x,y,w,h=rect
    return b"".join(frame[(j*1000+x)*3:(j*1000+x+w)*3] for j in range(y,y+h))

def key(ptr, *names):
    codes = [ptr.lib.XKeysymToKeycode(ptr.d,ptr.lib.XStringToKeysym(n.encode())) for n in names]
    assert all(codes)
    for code in codes:
        ptr.test.XTestFakeKeyEvent(ptr.d,code,1,0)
    for code in reversed(codes):
        ptr.test.XTestFakeKeyEvent(ptr.d,code,0,0)
    ptr.lib.XFlush(ptr.d)

def run(stage, theme, out, reduced):
    env=prepare(stage,theme)
    env.update(VEYRA_WINDOW_MOTION_TRACE="1",XKB_DEFAULT_LAYOUT="us",VEYRA_REDUCE_MOTION="1" if reduced else "0")
    root=stage/"home"/"fixture"
    (stage/"fixture").rename(root)
    env["VEYRA_FILES_START_DIR"]=str(root)
    (root/"Alpha.txt").write_text("alpha")
    (root/"Beta.txt").write_text("beta")
    log=stage/"native.log"
    with log.open("w") as stream:
        proc=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-files"],cwd=ROOT,env=env,stdout=stream,stderr=stream)
        ptr=None
        try:
            startup_wait(proc,log,"client surface mapped 708x413")
            if not reduced: startup_wait(proc,log,"window motion settled kind=first-map")
            ptr=Pointer();ptr.focus_outer();ptr.move(830,530)
            def samples():
                return [(int(p),int(w)) for p,w in MOTION.findall(log.read_text())]
            def collect(action, rect, prefix):
                before=len(samples()); seed=capture(ptr); action()
                frames=[seed]
                until=time.monotonic()+.38
                while time.monotonic()<until:
                    frames.append(capture(ptr));time.sleep(.012)
                final=capture(ptr);frames.append(final)
                rows=samples()[before:]
                distinct=[]
                last=None
                for frame in frames:
                    region=crop(frame,rect)
                    if region!=last:
                        distinct.append(frame);last=region
                if out:
                    snapshot_if_requested(out,prefix+"-start",distinct[0])
                    if len(distinct)>2:
                        snapshot_if_requested(out,prefix+"-middle",distinct[len(distinct)//2])
                    snapshot_if_requested(out,prefix+"-end",distinct[-1])
                return rows,distinct,seed,final
            def scenario(rect,width):
                rows,frames,closed,opened=collect(lambda:key(ptr,"Control_L","f"),rect,f"{width}-open")
                assert rows and rows[-1]==(1024,width),rows
                if reduced:
                    assert rows==[(1024,width)],rows
                else:
                    assert len({p for p,w in rows if 0<p<1024 and w==width})>=3,rows
                    assert len(frames)>=3, "No actual intermediate displayed frame captured"
                assert crop(closed,rect)!=crop(opened,rect)
                # Actual query filters real file objects immediately during
                # the open state; Escape restores body and geometry.
                key(ptr,"z");time.sleep(.20)
                filtered=capture(ptr)
                body=(200,110,500,230)
                assert crop(filtered,body)!=crop(opened,body)
                rows,frames,_,dismissed=collect(lambda:key(ptr,"Escape"),rect,f"{width}-close")
                assert rows and rows[-1]==(0,width),rows
                if reduced: assert rows==[(0,width)],rows
                else: assert len({p for p,w in rows if 0<p<1024 and w==width})>=3,rows
                assert crop(dismissed,rect)==crop(closed,rect),"Closed toolbar no longer matches initial pixels"
                n=len(samples());time.sleep(.45);assert len(samples())==n,"Idle animation still generates frames"
            scenario((180,41,550,40),708)
            if not reduced:
                # Interrupt and reverse before full expansion; double Esc
                # during dismissal must not close Files.
                n=len(samples());key(ptr,"Control_L","f");time.sleep(.065);key(ptr,"Escape");time.sleep(.025);key(ptr,"Escape")
                time.sleep(.035);key(ptr,"Control_L","f");time.sleep(.38)
                assert proc.poll() is None and samples()[-1]==(1024,708),samples()[n:]
                key(ptr,"Escape");time.sleep(.35);assert samples()[-1]==(0,708)
                # Wider layout retains Sort/Tag rather than moving these into overflow.
                marker="window state maximized app=local.veyra.Files"
                ptr.click(95,60);wait_log(proc,log,marker)
                wait_log(proc,log,"window motion settled kind=resize")
                x,y,w,h=map(int,re.findall(r"window state maximized app=local.veyra.Files at=(-?\d+),(-?\d+) size=(\d+)x(\d+)",log.read_text())[-1])
                ptr.move(500,560);time.sleep(.12)
                scenario((x+w-530,y+7,520,40),w)
            assert proc.poll() is None
            print(f"PASS native search motion {theme} reduced={reduced}: rendered intermediate frames, search/filter, collapse, no idle frames",flush=True)
        except Exception as e:
            raise AssertionError(f"{e}\n{log.read_text()}") from e
        finally:
            if ptr:ptr.close()
            if proc.poll() is None:proc.terminate();proc.wait(timeout=5)
            if out:(out/"native.log").write_text(log.read_text())

if __name__=="__main__":
    assert os.environ.get("VEYRA_TEST_XVFB")=="1"
    ap=argparse.ArgumentParser();ap.add_argument("--out",type=Path,required=True);args=ap.parse_args()
    for theme,reduced in [("light",False),("dark",False),("light",True)]:
        out=args.out/(theme+("-reduced" if reduced else ""));out.mkdir(parents=True,exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-search-motion-") as tmp:
            run(Path(tmp),theme,out,reduced)
