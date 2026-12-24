#!/usr/bin/env python3
"""Veyra app catalogue -> Spotlight pin -> real Wayland app -> Dock acceptance.

Run only via private authenticated xvfb-run. All installed metadata, icon files,
launches and protocol peers are synthetic and live under a mode-0700 temp root.
No actual host application, notification, X11/Wayland session or file is used.
"""
import argparse
from contextlib import contextmanager, nullcontext
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import struct
import subprocess
import tempfile
import time
import zlib

from file_menu_smoke import ROOT, prepare
from nested_smoke import Pointer
from notification_layout_live_smoke import compact_window, native_capture
from notification_live_smoke import AVAILABLE, CENTER, compositor, private_bus
from notification_motion_smoke import FrameProbe, fast_click
from spotlight_live_smoke import ANCHOR, CLOSED, OPEN, QUERY, SEARCH, descriptor, fast_keys
from window_state_smoke import wait_for

APPS = (
    ("Cobalt", (19, 209, 175)),
    ("Amber", (229, 134, 17)),
    ("Jade", (66, 197, 48)),
    ("Rose", (237, 44, 153)),
    ("Pearl", (249, 242, 210)),
)
ROGUE = "veyra-dock-test-peer"
PARK = (371, 500)
DOCK_BASE = (280, 598, 440, 71)
PICK = (697, 150)
NORMAL_ROW = (415, 149)
ID_PREFIX = "org.veyra.qa."
TRACE_ACTION = re.compile(r"dock external (pin|unpin|launch|focus|mapped|unmapped) id=([^\s]+)")
NOTIFICATION_ANCHOR = re.compile(r"desktop notifications anchor (\d+),(\d+)")
WAYLAND = re.compile(r"^VEYRA_WAYLAND_DISPLAY=(.+)$", re.M)


def executable_name(index):
    return "veyra-dock-test-client" + (f"-{index+1}" if index else "")


def png(path, color):
    def chunk(kind, data):
        part = kind + data
        return struct.pack(">I", len(data)) + part + struct.pack(">I", zlib.crc32(part)&0xffffffff)
    side = 32
    scanlines = bytearray()
    for y in range(side):
        scanlines.append(0)
        for x in range(side):
            inside = 3 <= x < 29 and 3 <= y < 29
            pale = 9 <= x < 23 and 9 <= y < 23 and abs(x-y) <= 2
            rgb = (244,249,251) if pale else color
            scanlines.extend((*rgb, 255 if inside else 0))
    path.write_bytes(
        b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", side, side, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(scanlines, 9)) + chunk(b"IEND", b"")
    )


def xdg_protocol():
    possible = (
        Path("/usr/share/wayland-protocols/stable/xdg-shell/xdg-shell.xml"),
        Path("/usr/share/qt6/wayland/protocols/xdg-shell/xdg-shell.xml"),
    )
    for path in possible:
        if path.is_file():
            return path
    raise RuntimeError("Install the xdg-shell protocol XML (wayland-protocols development package)")


def fixtures(stage, theme, *, launcher_handoff=False):
    env = prepare(stage, theme)
    catalog = stage  # fixture must be a private direct child of /tmp
    iconroot = catalog/"pixmaps"
    iconroot.mkdir(mode=0o700)
    generated = stage/"generated"
    generated.mkdir(mode=0o700)
    protocol = xdg_protocol()
    header = generated/"xdg-shell-client-protocol.h"
    source = generated/"xdg-shell-protocol.c"
    for mode, path in (("client-header",header),("private-code",source)):
        subprocess.run(["wayland-scanner",mode,protocol,path],check=True,timeout=10)
    lib = shlex.split(subprocess.check_output(
        ["pkg-config","--cflags","--libs","wayland-client","gio-2.0"],text=True,timeout=8,
    ))
    built = generated/"qa-app"
    subprocess.run(
        ["cc",*(["-DVEYRA_QA_LAUNCHER_HANDOFF"] if launcher_handoff else []),
         "-std=c11","-Wall","-Wextra","-Wno-unused-parameter","-Werror",
         "-I",generated,ROOT/"tests/dock_catalog_test_client.c",source,"-o",built,*lib],
        check=True,timeout=15,
    )
    for i,(name,color) in enumerate(APPS):
        exe = catalog/executable_name(i)
        shutil.copyfile(built,exe)
        exe.chmod(0o700)
        icon = f"veyra-qa-{name.lower()}"
        png(iconroot/f"{icon}.png",color)
        desktop = catalog/f"{ID_PREFIX}{name}.desktop"
        desktop.write_text(descriptor(f"CatalogQA {name}",exe,f"Icon={icon}\n"))
        desktop.chmod(0o600)
    shutil.copyfile(built,catalog/ROGUE)
    (catalog/ROGUE).chmod(0o700)
    unavailable = catalog/f"{ID_PREFIX}Legacy.desktop"
    unavailable.write_text(descriptor("CatalogQA Legacy", "/usr/bin/true", "Terminal=true\n"))
    unavailable.chmod(0o600)
    undisplayed = catalog/f"{ID_PREFIX}Undisplayed.desktop"
    undisplayed.write_text(descriptor("CatalogQA Undisplayed", "/usr/bin/true", "NoDisplay=true\n"))
    undisplayed.chmod(0o600)
    env.update(
        VEYRA_TEST_XVFB="1", VEYRA_SPOTLIGHT_TRACE="1", VEYRA_DOCK_TRACE="1",
        VEYRA_SPOTLIGHT_TEST_APPS=str(catalog), VEYRA_DOCK_TEST_CLIENT="1",
        VEYRA_REDUCE_MOTION="1", XKB_DEFAULT_LAYOUT="us", XKB_DEFAULT_VARIANT="",
        DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={stage/'no-system-bus'}",
        DBUS_SESSION_BUS_ADDRESS=f"unix:path={stage/'no-session-bus'}",
    )
    return env,catalog


def color_bbox(probe, roi, rgb, tolerance=5):
    x,y,w,h = roi
    stride, data = probe.read(roi)
    pattern = tuple(reversed(rgb))
    matched = []
    for yy in range(h):
        for xx in range(w):
            i = yy*stride+4*xx
            b,g,r = data[i:i+3]
            if all(abs(p-q)<=tolerance for p,q in zip((b,g,r),pattern)):
                matched.append((x+xx,y+yy))
    if len(matched)<20:
        return None
    xs,ys=zip(*matched)
    return min(xs),min(ys),max(xs)+1,max(ys)+1


def center(rect):
    return (rect[0]+rect[2])//2,(rect[1]+rect[3])//2


class LiveDock:
    def __init__(self, proc, log, ptr, catalog, output):
        self.proc,self.log,self.ptr = proc,log,ptr
        self.catalog,self.output = catalog,output
        self.probe = FrameProbe(ptr)
        self.width = 1000

    def snapshot(self,name):
        native_capture(self.output,name,self.width)

    def trace(self):
        return self.log.read_text()

    def wait(self, predicate, problem):
        return wait_for(self.proc,self.log,predicate,problem,timeout=8)

    def marker(self,line,after=0):
        return self.wait(lambda:line in self.trace()[after:],f"no present trace {line!r}")

    def actions(self,after=0):
        return [(a,b.removesuffix(".desktop")) for a,b in TRACE_ACTION.findall(self.trace()[after:])]

    def action(self,verb,app,after=0):
        return self.wait(lambda:(verb,ID_PREFIX+app) in self.actions(after),
                         f"no measured Dock {verb} for {app}")

    def settle(self,park=True):
        if park:
            self.ptr.move(*PARK)
        time.sleep(.37)

    def open(self):
        offset=len(self.trace())
        position=tuple(map(int,ANCHOR.findall(self.trace())[-1]))
        fast_click(self.ptr,position)
        self.marker(OPEN,offset)

    def close(self):
        offset=len(self.trace())
        self.ptr.key("Escape")
        self.marker(CLOSED,offset)
        self.settle()

    def query(self,name,expected=1):
        offset=len(self.trace())
        fast_keys(self.ptr,name.lower())
        self.marker(f"{QUERY}{len(name)}\n",offset)
        def latest():
            matches = SEARCH.findall(self.trace()[offset:])
            return bool(matches and tuple(map(int,matches[-1][1:]))==(0,expected,0))
        self.wait(latest, f"latest application catalogue count was not {expected} for {name}")
        self.settle(park=False)

    def search(self,name,expected=1):
        self.open()
        self.query(name,expected)

    def selection_stays_open(self,after):
        return OPEN in self.trace() and CLOSED not in self.trace()[after:]

    def toggle(self,verb,name,first=False,positive=True):
        self.search(name)
        if first:
            p=self.wait(lambda:color_bbox(self.probe,(263,130,94,39),APPS[0][1]),
                        "trusted Cobalt icon not visible in real Spotlight result")
            assert p[0]>263 and p[2]<354,p
            self.snapshot("spotlight-catalogue")
        offset=len(self.trace())
        fast_click(self.ptr,PICK)
        if positive:
            self.action(verb,name,offset)
        self.settle(park=False)
        if first:
            self.snapshot("spotlight-catalogue-pinned")
        if not positive:
            assert not self.actions(offset), (verb,name,self.actions(offset))
        if self.selection_stays_open(offset):
            self.close()
        else:
            self.settle()

    def dock_rect(self,i,wait=True):
        width=self.width
        probe=(0,605,width,49)
        condition=lambda:color_bbox(self.probe,probe,APPS[i][1])
        return self.wait(condition,f"{APPS[i][0]} icon missing from physical Dock") if wait else condition()

    def live_notification(self, client, before, pid, expect_badge):
        offset=len(self.trace())
        self.ptr.key("F9")
        assert self.event(client,"notification-sent",before)==pid
        self.marker("desktop notification banner id=",offset)
        ink=self.dock_rect(0)
        badge_roi=(ink[2]-9,max(0,ink[1]-13),27,28)

        def red_pixels():
            _,data=self.probe.read(badge_roi)
            return sum(r>216 and 43<=g<=98 and b<97 for b,g,r in
                       zip(data[0::4],data[1::4],data[2::4]))

        self.settle()
        if expect_badge:
            self.wait(lambda:red_pixels()>=30,"verified external fixture notification did not add a badge")
            self.snapshot("dock-verified-notification-badge")
        else:
            assert red_pixels()==0,"notification from same declared ID but wrong executable added badge"
            self.snapshot("dock-unverified-no-badge")
        # Opening the actual center marks delivery seen; no simulated click
        # or direct edit of preferences state.
        center_at=NOTIFICATION_ANCHOR.findall(self.trace())[-1]
        start=len(self.trace())
        self.ptr.click(*map(int,center_at))
        self.marker(CENTER+"true",start)
        self.wait(lambda:red_pixels()==0,"reading Notification Center did not clear badge")
        start=len(self.trace())
        self.ptr.key("Escape")
        self.marker(CENTER+"false",start)
        self.settle()

    def file(self,name):
        return self.catalog/f"{name}.events"

    def events(self,name):
        path = self.file(name)
        return path.read_text() if path.is_file() else ""

    def event(self,name,verb,after=0):
        result=self.wait(lambda:re.search(fr"^{verb} pid=(\d+)$",self.events(name)[after:],re.M),
                         f"no Wayland fixture {verb} from {name}")
        return int(result[1])

    @contextmanager
    def unbound_peer(self,env,binary=ROGUE):
        socket=WAYLAND.search(self.trace())[1]
        peer_env={**env,"WAYLAND_DISPLAY":socket}
        for key in ("DISPLAY","XAUTHORITY","WAYLAND_SOCKET","LD_PRELOAD","LD_LIBRARY_PATH"):
            peer_env.pop(key,None)
        before=len(self.events(binary))
        p=subprocess.Popen([self.catalog/binary],env=peer_env,stdin=subprocess.DEVNULL,
                           stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
        try:
            assert self.event(binary,"ready",before)==p.pid
            yield p
        finally:
            if p.poll() is None:
                p.terminate()
            p.wait(timeout=5)


def acceptance(t,env,notifications):
    t.marker("desktop spotlight anchor")
    if notifications:
        t.marker(AVAILABLE+"true")
    t.settle()
    legacy=t.probe.read(DOCK_BASE)
    t.snapshot("veyra-native-empty")

    # Real hidden metadata is absent. A named but unsupported Terminal entry
    # belongs in the catalogue, never in the explicit eligible pin control.
    t.search("Undisplayed",0)
    t.close()
    t.toggle("pin","Legacy",positive=False)

    # Press a valid pin, change the search using real keys, and only then
    # release. The old presented hit must never pin the replacement row.
    t.search("Cobalt")
    t.ptr.move(*PICK)
    t.ptr.button(1)
    offset=len(t.trace())
    fast_keys(t.ptr,["BackSpace"]*len("Cobalt"))
    t.query("Amber")
    t.ptr.button(0)
    t.settle(park=False)
    assert not t.actions(offset),t.trace()[offset:]
    t.close()

    t.toggle("pin","Cobalt",first=True)
    first_box=t.dock_rect(0)
    x,_=center(first_box)
    dot=(x-5,first_box[3]+2,10,11)
    stopped=t.probe.read(dot)
    t.snapshot("dock-pinned-stopped")

    # The identical legitimate file launched by this independent test driver
    # (not the compositor broker) is also not a verified Dock process.
    true_exe=executable_name(0)
    with t.unbound_peer(env,true_exe) as untracked:
        t.settle()
        assert t.probe.read(dot)==stopped
        assert ("mapped",ID_PREFIX+"Cobalt") not in t.actions()
        assert t.event(true_exe,"focused")==untracked.pid
        t.ptr.key("Escape")
        assert t.event(true_exe,"exit")==untracked.pid
        assert untracked.wait(timeout=5)==0
    managed_history=len(t.events(true_exe))
    t.settle()

    # Actual nested Wayland protocol peer advertises the same conventional
    # xdg_toplevel app_id. No forged running dot/association: a managed,
    # authorized executable still must be launched by the actual Dock click.
    with t.unbound_peer(env) as rogue:
        offset=len(t.trace())
        t.settle()
        original_mapped=t.actions()
        assert ("mapped",ID_PREFIX+"Cobalt") not in original_mapped,original_mapped
        assert t.probe.read(dot)==stopped,"unrelated app_id changed stopped Dock pixels"
        t.ptr.key("F8")
        assert t.event(ROGUE,"received-f8")==rogue.pid
        if notifications:
            t.live_notification(ROGUE,len(t.events(ROGUE)),rogue.pid,False)
            assert t.probe.read(dot)==stopped
        t.ptr.click(*center(first_box))
        t.action("launch","Cobalt",offset)
        true_pid=t.event(true_exe,"start",managed_history)
        assert true_pid!=rogue.pid
        assert Path(f"/proc/{true_pid}/exe").resolve()==t.catalog/true_exe
        t.action("mapped","Cobalt",offset)
        t.event(true_exe,"focused",managed_history)
        t.settle()
        t.wait(lambda:t.probe.read(dot)!=stopped,"running dot not seen in actual pixels")
        t.snapshot("dock-pinned-running")
        if notifications:
            t.live_notification(true_exe,len(t.events(true_exe)),true_pid,True)

        # Move focus to the genuine competing window and send real keyboard
        # data. Clicking existing managed icon returns to same original PID,
        # without spawning a duplicate or focusing the lookalike.
        orange=t.wait(lambda:color_bbox(t.probe,(30,28,371,250),(207,80,41),tolerance=1),
                       "competing Wayland peer not visible alongside genuine client")
        # Ink begins with a narrow left mark above the main slab. The
        # visible left marker cannot be obscured by a newer staggered tile.
        t.ptr.click(orange[0]+4,orange[1]+14)
        before=len(t.events(ROGUE))
        t.ptr.key("F8")
        assert t.event(ROGUE,"received-f8",before)==rogue.pid
        genuine_before=len(t.events(true_exe))
        open_before=len(t.trace())
        t.ptr.click(*center(t.dock_rect(0)))
        t.action("focus","Cobalt",open_before)
        t.ptr.key("F8")
        assert t.event(true_exe,"received-f8",genuine_before)==true_pid
        assert t.events(true_exe)[managed_history:].count("start pid=")==1,t.events(true_exe)

        # A same-app-id impostor must not keep this pinned app running when
        # the verified real client exits on its own focused Escape.
        offset=len(t.trace())
        t.ptr.key("Escape")
        assert t.event(true_exe,"exit",managed_history)==true_pid
        t.action("unmapped","Cobalt",offset)
        t.settle()
        t.wait(lambda:t.probe.read(dot)==stopped,"stopped app retained active dot for unrelated peer")
        assert rogue.poll() is None

    t.toggle("pin","Amber")
    t.toggle("pin","Jade")
    t.toggle("pin","Rose")
    t.toggle("pin","Pearl",positive=False)
    assert None is t.dock_rect(4,wait=False)
    wides=[t.dock_rect(i) for i in range(4)]
    assert all(a[2]<b[0] for a,b in zip(wides,wides[1:])),wides
    t.snapshot("dock-four-pins")
    before=len(t.trace())
    compact_window(t.ptr)
    t.wait(lambda: int(ANCHOR.findall(t.trace()[before:])[-1][0]) < 390
           if ANCHOR.findall(t.trace()[before:]) else False, "actual compact host window did not resize")
    t.width=390
    t.settle()
    narrow=[t.dock_rect(i) for i in range(4)]
    assert all(5 < x1 < x2 < 385 and 25 <= y1 < y2 < 666 for x1,y1,x2,y2 in narrow),narrow
    assert all(a[2]<b[0] for a,b in zip(narrow,narrow[1:])),narrow
    assert min(b[2]-b[0] for b in narrow)>=15,narrow
    t.snapshot("dock-four-pins-compact")
    compact_start=len(t.trace())
    t.ptr.click(*center(narrow[3]))
    t.action("launch","Rose",compact_start)
    t.action("mapped","Rose",compact_start)
    rose=t.event(executable_name(3),"start")
    note_start=len(t.events(executable_name(3)))
    t.ptr.key("F8")
    assert t.event(executable_name(3),"received-f8",note_start)==rose
    t.ptr.key("Escape")
    assert t.event(executable_name(3),"exit")==rose
    t.action("unmapped","Rose",compact_start)
    t.settle()
    before=len(t.trace())
    compact_window(t.ptr,1000)
    t.wait(lambda: int(ANCHOR.findall(t.trace()[before:])[-1][0]) > 390
           if ANCHOR.findall(t.trace()[before:]) else False, "host window did not grow back")
    t.width=1000
    t.settle()

    for name,_ in reversed(APPS[:4]):
        t.toggle("unpin",name)
    t.wait(lambda:t.probe.read(DOCK_BASE)==legacy, "zero-slot Dock did not return byte-for-byte to native pixels")
    t.snapshot("veyra-native-restored")

    # Direct real launch from the row (not the pin button) temporarily adds
    # the correctly verified running app. Without a pin, it disappears at exit.
    t.search("Cobalt")
    offset=len(t.trace())
    history=len(t.events(true_exe))
    t.ptr.click(*NORMAL_ROW)
    t.marker(CLOSED,offset)
    t.action("launch","Cobalt",offset)
    t.action("mapped","Cobalt",offset)
    restarted=t.event(true_exe,"start",history)
    assert restarted!=true_pid
    assert t.event(true_exe,"focused",history)==restarted
    t.settle()
    t.dock_rect(0)
    close_at=len(t.trace())
    t.ptr.key("Escape")
    assert t.event(true_exe,"exit",history)==restarted
    t.action("unmapped","Cobalt",close_at)
    t.settle()
    t.wait(lambda:t.probe.read(DOCK_BASE)==legacy, "unpinned stopped app retained a Dock slot")
    # Between genuine pointer press and release, make the exact displayed
    # disposable desktop metadata stale. Revalidation must refuse all starts.
    t.search("Pearl")
    p=t.catalog/f"{ID_PREFIX}Pearl.desktop"
    t.ptr.move(*NORMAL_ROW)
    t.ptr.button(1)
    stale_at=len(t.trace())
    p.write_text(p.read_text().replace("CatalogQA Pearl","CatalogQA Pearl revised"))
    t.ptr.button(0)
    t.marker("spotlight open failed",stale_at)
    t.settle(park=False)
    assert not t.events(executable_name(4)), "stale catalogue metadata spawned the selected file"
    assert not t.actions(stale_at),t.trace()[stale_at:]
    t.close()
    return {"nativeDockPixelExactAfterUnpin":True, "runtimeVerifiedExternalNotificationBadge":notifications,
            "wide":wides, "compact":narrow,
            "fixtureProcesses":{"authorized":true_pid, "matchingClaimOnly":rogue.pid, "matchingExecutableNotLaunched":untracked.pid},
            "trace":dict((a,sum(k==a for k,n in t.actions())) for a in
                         ("pin","unpin","launch","focus","mapped","unmapped"))}



def check_removed_pin(t):
    """Force a real 30-second catalogue expiry, no testing clock override."""
    t.marker("desktop spotlight anchor")
    t.settle()
    baseline=t.probe.read(DOCK_BASE)
    t.toggle("pin","Jade")
    unk=t.dock_rect(2)
    (t.catalog/f"{ID_PREFIX}Jade.desktop").unlink()
    offset=len(t.trace())
    t.ptr.click(*center(unk))
    t.marker(f"dock external launch-failed id={ID_PREFIX}Jade",offset)
    assert not t.actions(offset) and not t.events(executable_name(2))
    t.settle(park=False)
    t.snapshot("dock-catalog-entry-removed")
    time.sleep(30.1)
    # The worker now sees that no installed entry remains. It's the retained
    # pinned record, not a new launcher, that supplies the explicit action.
    t.search("Jade")
    t.snapshot("spotlight-retained-unpin")
    offset=len(t.trace())
    t.ptr.click(*PICK)
    t.action("unpin","Jade",offset)
    t.close()
    t.search("Jade",0)
    t.close()
    assert not t.events(executable_name(2))
    assert t.probe.read(DOCK_BASE)==baseline
    return {"fileTrulyRemoved":True, "retainedUnpinAfterCatalogRefresh":True,
            "nativeDockPixelExactAfterUnpin":True}


def check_updated_pin(t):
    """A previously closed app can adopt refreshed trusted metadata in place."""
    t.marker("desktop spotlight anchor")
    t.settle()
    baseline=t.probe.read(DOCK_BASE)
    t.toggle("pin","Cobalt")
    exe=executable_name(0)
    offset=len(t.trace())
    t.ptr.click(*center(t.dock_rect(0)))
    t.action("mapped","Cobalt",offset)
    first=t.event(exe,"start")
    assert t.event(exe,"focused")==first
    t.ptr.key("Escape")
    assert t.event(exe,"exit")==first
    t.action("unmapped","Cobalt",offset)
    t.settle()
    assert t.dock_rect(0,wait=False) is not None

    # The pinned desktop identity is unchanged; only the verified installed
    # metadata's generation changes. Wait for the real catalogue TTL.
    entry=t.catalog/f"{ID_PREFIX}Cobalt.desktop"
    entry.write_text(entry.read_text().replace("CatalogQA Cobalt","CatalogQA Cobalt revised"))
    time.sleep(30.1)
    history=len(t.events(exe))
    t.search("revised")
    offset=len(t.trace())
    t.ptr.click(*NORMAL_ROW)
    t.marker(CLOSED,offset)
    second=t.event(exe,"start",history)
    assert second!=first
    t.action("mapped","Cobalt",offset)
    t.settle()
    second_history=len(t.events(exe))
    t.ptr.click(*center(t.dock_rect(0)))
    t.action("focus","Cobalt",offset)
    t.ptr.key("F8")
    assert t.event(exe,"received-f8",second_history)==second
    assert t.events(exe)[history:].count("start pid=")==1
    t.ptr.key("Escape")
    assert t.event(exe,"exit",history)==second
    t.action("unmapped","Cobalt",offset)
    t.settle()
    assert t.dock_rect(0,wait=False) is not None, "pin was lost while adopting new metadata"
    t.toggle("unpin","Cobalt")
    assert t.probe.read(DOCK_BASE)==baseline
    return {"updatedPinnedMetadata":True,"sameIdentityNoDuplicate":True,
            "firstPid":first,"secondPid":second,
            "nativeDockPixelExactAfterUnpin":True}


def main():
    cli=argparse.ArgumentParser()
    cli.add_argument("--theme",choices=("light","dark"),required=True)
    cli.add_argument("--out",type=Path)
    cli.add_argument("--without-notify",action="store_true",
                     help="skip badge/membership checks if only the catalogue path is under test")
    mode=cli.add_mutually_exclusive_group()
    mode.add_argument("--removed-pin-only",action="store_true",help="native stale-pin recovery after real catalogue expiry")
    mode.add_argument("--updated-pin-only",action="store_true",help="relaunch a retired pinned app after real catalogue expiry")
    args=cli.parse_args()
    auth=Path(os.environ.get("XAUTHORITY","/missing"))
    assert (os.environ.get("VEYRA_TEST_XVFB")=="1" and os.environ.get("DISPLAY","").startswith(":")
            and auth.is_file() and auth.parent.name.startswith("xvfb-run.")), "use authenticated private xvfb-run"
    if args.out:
        args.out.mkdir(exist_ok=True,parents=True)
    with tempfile.TemporaryDirectory(prefix="veyra-dock-catalog.",dir="/tmp") as tmp:
        stage=Path(tmp)
        env,catalog=fixtures(stage,args.theme)
        session = nullcontext((None,env)) if args.without_notify else private_bus(stage,env)
        with session as (_,run_env), compositor(stage,run_env) as (proc,log):
            pointer=Pointer()
            try:
                pointer.focus_outer()
                test=LiveDock(proc,log,pointer,catalog,args.out)
                report=(check_removed_pin(test) if args.removed_pin_only
                        else check_updated_pin(test) if args.updated_pin_only
                        else acceptance(test,run_env,not args.without_notify))
            finally:
                pointer.close()
                if args.out:
                    shutil.copyfile(log,args.out/"native.log")
                    for event in sorted(catalog.glob("*.events")):
                        shutil.copyfile(event,args.out/event.name)
        print(json.dumps(report,ensure_ascii=False))
        if args.out:
            (args.out/"acceptance.json").write_text(json.dumps(report,indent=2)+"\n")
    report_name=("removed catalogue entry can be explicitly unpinned after refresh"
                 if args.removed_pin_only else "updated pinned entry relaunches without duplicate"
                 if args.updated_pin_only else "actual catalogue, pin/unpin, PID-bound Dock, running dot and 390px geometry")
    print(f"PASS {args.theme}: {report_name}")


if __name__=="__main__":
    main()
