#!/usr/bin/env python3
"""Diskless, unprivileged two-head virtio GPU gate; never opens host DRM/KVM."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess
import tempfile
import time

REPO = Path(__file__).resolve().parents[1]
CONNECTOR = re.compile(r"^VEYRA_VM_CONNECTOR=(/sys/class/drm/(card\d+)-[^ ]+/status) status=connected$", re.M)
FLIP = re.compile(r"^native DRM frame presented crtc=(.+?) sequence=\d+$", re.M)

def evidence(log):
    connectors = set(CONNECTOR.findall(log))
    flips = set(FLIP.findall(log))
    return len(connectors) == 2 and len({card for _, card in connectors}) == 1 and len(flips) == 2

def command(qemu, kernel, initrd, out, qmp):
    return [qemu, "-machine", "q35,accel=tcg", "-cpu", "max", "-smp", "2", "-m", "3072",
            "-no-reboot", "-nodefaults", "-display", "none", "-nic", "none",
            "-device", "virtio-vga,id=veyra-gpu,max_outputs=2",
            "-device", "virtio-keyboard-pci", "-device", "virtio-mouse-pci",
            "-kernel", str(kernel), "-initrd", str(initrd),
            "-append", "console=ttyS0 console=tty1 rdinit=/init loglevel=4 video=Virtual-1:1280x800e video=Virtual-2:1024x768e",
            "-serial", f"file:{out/'serial.log'}", "-qmp", f"unix:{qmp},server=on,wait=off"]

def request(io, name, args=None):
    io.write(json.dumps({"execute": name, "arguments": args or {}}).encode()+b"\n")
    while True:
        line = io.readline()
        if not line:
            raise RuntimeError("QMP closed")
        reply = json.loads(line)
        if "error" in reply:
            raise RuntimeError(reply["error"])
        if "return" in reply:
            return reply["return"]

def screenshot_valid(path):
    # QEMU emits binary PPM. Require a real nonuniform image, not merely a file.
    with path.open("rb") as f:
        if f.readline().strip() != b"P6":
            return False
        w,h = map(int, f.readline().split())
        if f.readline().strip() != b"255" or not (320<=w<=4096 and 240<=h<=2160):
            return False
        rgb=f.read()
        return len(rgb)==w*h*3 and len(set(rgb))>16

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kernel", type=Path, required=True)
    parser.add_argument("--initrd", type=Path, required=True, help="Build with --two-head")
    parser.add_argument("--out", type=Path, required=True, help="Fresh directory under target/")
    parser.add_argument("--timeout", type=int, default=180)
    parser.add_argument("--plan", action="store_true", help="Print command, without starting QEMU")
    args=parser.parse_args()
    out=args.out.resolve()
    if os.geteuid()==0 or not out.is_relative_to(REPO/"target") or out==REPO/"target" or out.exists():
        parser.error("Use nonroot and a fresh output directory under target/")
    if not args.kernel.is_file() or not args.initrd.is_file() or not 15<=args.timeout<=600:
        parser.error("Require existing kernel/initrd and timeout 15..600 seconds")
    qemu=shutil.which("qemu-system-x86_64")
    if args.plan:
        print(json.dumps(command(qemu or "qemu-system-x86_64", args.kernel.resolve(), args.initrd.resolve(), out, Path("/tmp/veyra-vm/qmp.sock")),indent=2))
        return
    if not qemu:
        parser.error("QEMU unavailable; no test was run")
    out.mkdir(parents=True,exist_ok=False)
    # Unique socket outside the often long repository path; no host devices
    # attached, no disk, no network, no graphical host display.
    with tempfile.TemporaryDirectory(prefix="veyra-vm-") as d:
        qmp=Path(d)/"qmp.sock"
        with (out/"qemu.log").open("wb") as trace:
            proc=subprocess.Popen(command(qemu,args.kernel.resolve(),args.initrd.resolve(),out,qmp),stdout=trace,stderr=trace)
            end=time.monotonic()+args.timeout
            try:
                while time.monotonic()<end:
                    if proc.poll() is not None:
                        raise RuntimeError("Guest exited before proof")
                    serial=out/"serial.log"
                    log=serial.read_text(errors="replace") if serial.exists() else ""
                    if qmp.exists() and evidence(log):
                        break
                    time.sleep(.5)
                else:
                    raise RuntimeError("No two same-GPU connected heads and two CRTC flips; VM gate failed")
                with socket.socket(socket.AF_UNIX) as sock:
                    sock.settimeout(15)
                    sock.connect(str(qmp))
                    with sock.makefile("rwb",buffering=0) as io:
                        if "QMP" not in json.loads(io.readline()):
                            raise RuntimeError("Invalid QMP greeting")
                        request(io,"qmp_capabilities")
                        for head in range(2):
                            p=out/f"head-{head}.ppm"
                            request(io,"screendump",{"filename":str(p),"device":"veyra-gpu","head":head})
                            if not screenshot_valid(p):
                                raise RuntimeError(f"No meaningful image for head {head}")
                print("PASS: two connected guest heads, two CRTC page flips, two nonuniform QMP screenshots")
            finally:
                proc.terminate()
                try: proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()

if __name__=="__main__":
    main()
