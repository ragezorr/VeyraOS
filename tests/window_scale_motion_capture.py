#!/usr/bin/env python3
"""Window motion with real Files on private authenticated Xvfb, 1000x500 @1x or @2x.
Dump actual output buffers (no resampling), numeric moving-content extents above the Dock,
and compositor target bounds separately. Never uses an existing GUI or user files.
"""
import argparse
import hashlib
import json
import os
import signal
from pathlib import Path
import re
import subprocess
import tempfile
import time

import numpy as np
from dock_stateful_live_smoke import safe_authentication
from file_menu_smoke import ROOT, prepare
from native_control_capture import verify_root_geometry, stop, wait_log
from nested_smoke import Pointer
from notification_motion_smoke import FrameProbe, fast_click

W, H = 1000, 500


def native(stage, scale, theme, out, reduced, expect_subpixel, interrupt, protocol):
    env = prepare(stage, theme)
    env.update(VEYRA_TEST_XVFB="1", WINIT_X11_SCALE_FACTOR=str(scale), VEYRA_CAPTURE_SIZE=f"{W}x{H}",
               VEYRA_WINDOW_MOTION_TRACE="1", VEYRA_DOCK_PERF_TRACE="0",
               DBUS_SESSION_BUS_ADDRESS="unix:path="+str(stage/"no-bus"),
               DBUS_SYSTEM_BUS_ADDRESS="unix:path="+str(stage/"no-system-bus"))
    if protocol:
        env["WAYLAND_DEBUG"] = "client"
    if reduced:
        env["VEYRA_REDUCE_MOTION"] = "1"
    log = out/"native.log"
    with log.open("w") as f:
        p = subprocess.Popen([ROOT/"target/debug/veyra-compositor", "--desktop"], env=env,
                             cwd=ROOT, stdout=f, stderr=f, stdin=subprocess.DEVNULL)
        ptr = None
        try:
            wait_log(p, log, f"desktop frame ready {W*scale}x{H*scale}")
            ptr = Pointer()
            ptr.focus_outer()
            verify_root_geometry(ptr, (W*scale, H*scale))
            probe = FrameProbe(ptr)
            get = lambda: probe.read((0, 0, W*scale, H*scale))[1]
            click = lambda x, y: fast_click(ptr, (int(x*scale), int(y*scale)))
            def png(name, frame):
                subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "rawvideo",
                                "-video_size", f"{W*scale}x{H*scale}", "-pixel_format", "bgr0",
                                "-i", "pipe:0", "-frames:v", "1", "-threads", "1", str(out/(name+".png"))],
                               input=frame, check=True, timeout=20)
            ptr.move(22, 10)
            time.sleep(.3)
            empty = get()
            # A cold Files launch now has its own short no-fade reveal. Capture
            # submitted intermediate frames without sampling or changing host windows.
            offset = len(log.read_text())
            click(454, 466)
            launch_samples = []
            last_count = 0
            deadline = time.monotonic() + 12
            while time.monotonic() < deadline and p.poll() is None:
                launch_trace = log.read_text()[offset:]
                launch_markers = re.findall(r"window motion frame kind=first-map [^\n]+", launch_trace)
                if len(launch_markers) > last_count:
                    last_count = len(launch_markers)
                    if len(launch_samples) < 8:
                        launch_samples.append(get())
                if "client surface mapped" in launch_trace and (reduced or "window motion settled kind=first-map" in launch_trace):
                    break
                time.sleep(.006)
            else:
                raise AssertionError("cold Files launch/settle not observed")
            if reduced:
                assert not launch_markers, launch_markers
            else:
                assert len(launch_markers) >= 2 and all("alpha=1.000" in line for line in launch_markers), launch_markers
            time.sleep(.4)
            base = get()
            # Actual client image, exclude top bar and Dock (which both change).
            outer = (slice(28*scale, 420*scale), slice(None), slice(0, 3))
            def sample(frame):
                return np.frombuffer(frame, np.uint8).reshape(H*scale,W*scale,4)[outer]
            bg = sample(empty)
            def extents(frame):
                arr = sample(frame)
                # Includes antialiased visible surface pixels, not nominal geometry.
                mask = ((arr.astype(np.int16)-bg).max(axis=2)>18) | ((bg.astype(np.int16)-arr).max(axis=2)>18)
                ys, xs = np.nonzero(mask)
                if xs.size < 16:
                    return None
                return [int(xs.min()), int(ys.min())+28*scale, int(xs.max())+1, int(ys.max())+28*scale+1]
            assert extents(base)
            if protocol:
                width,height=708*scale,413*scale
                assert re.search(rf"create_buffer\([^\n]*, {width}, {height}, {4*width},", log.read_text())
                assert f"set_buffer_scale({scale})" in log.read_text()
            png("normal", base)
            result = {"physical":[W*scale,H*scale], "scale":scale, "theme":theme, "reduced":reduced,
                      "normal_content_extent":extents(base), "fresh_map_motion_frames":len(launch_markers),
                      "fresh_map_sampled_extents":[extents(frame) for frame in launch_samples]}
            # A Dock launch bounce/tooltip can extend just into the bottom
            # of the sampling ROI. Require actual window-width content and
            # a top edge in the window region before exporting an in-flight
            # frame, never a desktop-only image mislabeled as a window.
            visible_launch = []
            for frame in launch_samples:
                rect = extents(frame)
                if rect and rect[2] - rect[0] > 500*scale and rect[1] < 100*scale and rect != extents(base):
                    visible_launch.append(frame)
            if visible_launch:
                png("first-map-in-flight", visible_launch[0])
            def moving(kind, point):
                offset = len(log.read_text())
                click(*point)
                wait_log(p, log, "window state "+("minimized" if kind == "minimize" else "restored")+" app=local.veyra.Files")
                start = time.monotonic()
                raw = []
                previous = None
                while time.monotonic()-start<.95:
                    frame = get()
                    # At 2x retain at most 18 unique buffers. Sample a sparse grid, not the pointer.
                    key = frame[0::1972]
                    if key != previous and len(raw)<18:
                        raw.append((round((time.monotonic()-start)*1000), frame))
                        previous = key
                    time.sleep(.007)
                if not reduced:
                    wait_log(p, log, "window motion settled kind="+kind)
                report = log.read_text()[offset:]
                markers = [line for line in report.splitlines() if "window motion frame kind="+kind in line]
                if reduced:
                    assert not markers, markers
                else:
                    assert len(markers)>=2, markers
                observed = [(ms, extents(frame)) for ms, frame in raw]
                middle = [(ms,frame) for (ms,frame),(_,rect) in zip(raw,observed) if rect and 20*scale < rect[2]-rect[0] < 700*scale]
                if not reduced:
                    assert middle, (kind,observed)
                    png(kind+"-in-flight", middle[len(middle)//2][1])
                physical = [list(map(int,m.groups())) for line in markers for m in
                            [re.search(r"physical=(-?\d+),(-?\d+),(\d+)x(\d+)",line)] if m]
                if expect_subpixel and scale==2 and not reduced:
                    assert any(any(v%2 for v in r) for r in physical), (kind,physical)
                result[kind]={"sampled_content_extents":observed,"target_physical_bounds":physical,
                              "compositor_frames":len(markers),"unique_partial_frames":len(middle)}
            moving("minimize",(72,60))
            # The Dock's structural animation shifts the thumbnail after
            # minimize has settled. Use the most recently presented slot.
            m = re.findall(r"window dock thumbnail app=local.veyra.Files at=(\d+),(\d+) size=(\d+)x(\d+)",log.read_text())
            assert m, log.read_text()
            x,y,w,h=map(int,m[-1])
            moving("restore",(x+w/2,y+h/2))
            time.sleep(.25)
            assert extents(get())==result["normal_content_extent"]
            offset=len(log.read_text())
            click(49,60)
            wait_log(p,log,"desktop child exit pid=")
            time.sleep(.3)
            end=get()
            assert extents(end) is None, extents(end)
            assert "window motion frame" not in log.read_text()[offset:]
            result["closed_content_extent"]=None
            result["close_motion_frames"]=0
            if interrupt:
                assert not reduced
                # Reach the app through its Dock slot, interrupt a real minimize
                # through the real thumbnail, and verify continuous reversal.
                def until(offset, predicate):
                    deadline=time.monotonic()+8
                    while time.monotonic()<deadline:
                        text=log.read_text()[offset:]
                        if predicate(text):
                            return text
                        assert p.poll() is None
                        time.sleep(.001)
                    raise AssertionError(log.read_text()[offset:])
                mark=len(log.read_text())
                click(454,466)
                trace=until(mark,lambda t:"client surface mapped" in t)
                pid=int(re.search(r"dock launch local\.veyra\.Files pid=(\d+)", trace)[1])
                procfd=os.pidfd_open(pid)
                try:
                    assert (ROOT/"target/debug/veyra-files").samefile(f"/proc/{pid}/exe")
                    assert ("XDG_RUNTIME_DIR="+str(stage/"runtime")).encode() in Path(f"/proc/{pid}/environ").read_bytes().split(b"\0")
                    time.sleep(.26)
                    actual=extents(get())
                    assert actual is not None
                    # On reopening, Veyra cascades the real window.
                    control=(actual[0]/scale+42,actual[1]/scale+26)
                    mark=len(log.read_text())
                    click(*control)
                    seen=until(mark,lambda t:t.count("window motion frame kind=minimize")>=2)
                    assert "settled kind=minimize" not in seen
                    click(x+w/2,y+h/2)
                    trace=until(mark,lambda t:"window motion settled kind=restore" in t)
                    assert "window motion settled kind=minimize" not in trace, trace
                    frames=re.findall(r"frame kind=(minimize|restore) .*?alpha=([.\d]+) physical=([-\d]+,[-\d]+,\d+x\d+)",trace)
                    first_restore=next(i for i,f in enumerate(frames) if f[0]=="restore")
                    last,first=frames[first_restore-1],frames[first_restore]
                    # A request can be dispatched between presents: its first
                    # visible pose may already have advanced part of one frame
                    # toward normal, but must never jump back to the Dock.
                    old_alpha,new_alpha=float(last[1]),float(first[1])
                    assert .42<old_alpha<1 and old_alpha<=new_alpha<1, (last,first)
                    assert new_alpha-old_alpha<=.30*(1.-old_alpha)+.002, (last,first)
                    old_bounds=[int(v) for v in re.findall(r"-?\d+", last[2])]
                    new_bounds=[int(v) for v in re.findall(r"-?\d+", first[2])]
                    normal=[actual[0],actual[1],708*scale,413*scale]
                    for old,new,finish in zip(old_bounds,new_bounds,normal):
                        assert abs(new-old)<=.30*abs(finish-old)+2, (last,first)
                        assert min(old,finish)-1<=new<=max(old,finish)+1, (last,first)
                    result["reversal_continuity"]={"last_minimize":[old_alpha,old_bounds],
                                                   "first_restore":[new_alpha,new_bounds]}
                    # The private fixture exits during flight. Do not signal a
                    # bare PID: the fd above identifies our own verified child.
                    mark=len(log.read_text())
                    click(*control)
                    until(mark,lambda t:"window motion frame kind=minimize" in t)
                    signal.pidfd_send_signal(procfd,signal.SIGKILL)
                    until(mark,lambda t:"desktop child exit pid="+str(pid)+" " in t)
                    time.sleep(.4)
                    assert extents(get()) is None
                    mark=len(log.read_text())
                    time.sleep(.25)
                    assert "window motion frame" not in log.read_text()[mark:]
                    result["exit_while_animating"]="no painted window or further motion frames"
                finally:
                    os.close(procfd)
            with Path(f"/proc/{p.pid}/exe").open("rb") as mapped_binary:
                result["compositor_sha256"]=hashlib.file_digest(mapped_binary,"sha256").hexdigest()
            (out/"summary.json").write_text(json.dumps(result,indent=2)+"\n")
            print("PASS native Files",scale,theme,"reduced" if reduced else "normal",flush=True)
        finally:
            if ptr: ptr.close()
            stop(p)


if __name__=="__main__":
    a=argparse.ArgumentParser(description=__doc__)
    a.add_argument("--out",type=Path,required=True)
    a.add_argument("--scale",type=int,choices=(1,2),required=True)
    a.add_argument("--theme",choices=("light","dark"),default="light")
    a.add_argument("--reduced",action="store_true")
    a.add_argument("--expect-subpixel",action="store_true")
    a.add_argument("--interrupt",action="store_true")
    a.add_argument("--protocol",action="store_true",help="also verify actual wl_shm buffer size in private fixture")
    args=a.parse_args();safe_authentication()
    args.out.mkdir(parents=True,exist_ok=False)
    with tempfile.TemporaryDirectory(prefix="veyra-win-scale-") as stage:
        native(Path(stage),args.scale,args.theme,args.out,args.reduced,args.expect_subpixel,args.interrupt,args.protocol)
