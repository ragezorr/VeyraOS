#!/usr/bin/env python3
"""Real installed text application chooser, private per-MIME default and restart.

Run only under isolated Xvfb; every document and app config resides in a
temporary fixture. This specific verification requires installed Kate/KWrite.
"""
import argparse
import os
from pathlib import Path
import re
import signal
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_menu_smoke import ROOT, prepare
from file_context_smoke import rmb, BOUNDS, panel_box, TRACE, tree_snapshot
from file_trash_smoke import startup_wait
from nested_smoke import Pointer
from notification_banner_smoke import snapshot_if_requested
from settings_smoke import read_screen

OPEN = "files open status="
CHOICES = "files open-with choices="
ALPHA = "-Alpha пробел.txt"
BETA = "02 – Beta.txt"

def exercise(stage, theme, out):
    root=stage/"fixture"
    env=prepare(stage,theme)
    # No direct contact with the user's desktop D-Bus.
    env.update(DBUS_SESSION_BUS_ADDRESS="unix:path=/dev/null",DBUS_SYSTEM_BUS_ADDRESS="unix:path=/dev/null",
               VEYRA_WINDOW_MOTION_TRACE="1",XKB_DEFAULT_LAYOUT="us")
    for p in root.iterdir():
        if p.is_dir():p.rmdir()
        else:p.unlink()
    (root/ALPHA).write_text("Open with test A. Never edit.\n")
    (root/BETA).write_text("Open with test B. Never edit.\n")
    before=tree_snapshot(root)
    native_associations=stage/"config/mimeapps.list"
    native_associations.write_text("[Default Applications]\ntext/plain=does-not-exist.desktop;\n")
    native_initial=native_associations.read_bytes()
    store=stage/"config/veyra-files/open-with.v1"
    proc=ptr=stream=None
    known_children={}
    log=stage/"first.log"
    def start():
        nonlocal proc,ptr,stream
        stream=log.open("w")
        proc=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-files"],cwd=ROOT,
                              env=env,stdout=stream,stderr=stream)
        startup_wait(proc,log,"client surface mapped 708x413")
        startup_wait(proc,log,"window motion settled kind=first-map")
        ptr=Pointer();ptr.focus_outer()
    def filespid():
        return int(re.findall(r"dock launch local\.veyra\.Files pid=(\d+)",log.read_text())[-1])
    def event(cb,*marks):
        before=log.read_text();cb()
        for m in marks:wait_log(proc,log,m,before.count(m)+1)
        return log.read_text()[len(before):]
    def open_with(point):
        text=event(lambda:rmb(ptr,point),TRACE+"open=true")
        assert TRACE+"kind=file" in text,text
        x,y,*_=panel_box(tuple(map(int,BOUNDS.findall(text)[-1])))
        snap(f"{log.stem}-context")
        text=event(lambda:ptr.click(x+55,y+212), TRACE+"action=open-with",CHOICES)
        assert int(re.findall(CHOICES+r"(\d+)",text)[-1])>=2,text
        snap(f"{log.stem}-chooser")
    def snap(label):
        if out:
            time.sleep(.25)
            snapshot_if_requested(out,label,read_screen(draw_mouse=False))
    def own_child(app,path):
        """Find only an exact direct child of the fixture Files process."""
        ppid=filespid();deadline=time.monotonic()+8
        while time.monotonic()<deadline:
            for task in Path(f"/proc/{ppid}/task").glob("*/children"):
                try:pids=task.read_text().split()
                except OSError:continue
                for value in pids:
                    pid=int(value);base=Path(f"/proc/{pid}")
                    try:
                        executable=Path(os.readlink(base/"exe"))
                        cmd= (base/"cmdline").read_bytes().split(b"\0")
                        starttime=(base/"stat").read_bytes().rsplit(b")",1)[1].split()[19]
                    except OSError:continue
                    if executable.name==app and os.fsencode(path) in cmd:
                        known_children[pid]=(starttime,os.fsencode(path))
                        return pid
            time.sleep(.08)
        raise AssertionError(f"no actual fixture child {app} for {path}")
    def finish_child(pid):
        info=known_children.get(pid)
        if not info:return
        base=Path(f"/proc/{pid}")
        try:
            now=(base/"stat").read_bytes().rsplit(b")",1)[1].split()[19]
            args=(base/"cmdline").read_bytes().split(b"\0")
        except OSError:
            known_children.pop(pid,None);return
        if now==info[0] and info[1] in args:
            os.kill(pid,signal.SIGTERM)
            deadline=time.monotonic()+4
            while base.exists() and time.monotonic()<deadline:time.sleep(.05)
        known_children.pop(pid,None)
    def stop():
        nonlocal proc,ptr,stream
        for pid in tuple(known_children):finish_child(pid)
        if ptr:ptr.close();ptr=None
        if proc and proc.poll() is None:proc.terminate();assert proc.wait(timeout=5)==0
        proc=None
        if stream:stream.close();stream=None
    def twice(pt):
        ptr.move(*pt)
        for down in (1,0,1,0):ptr.test.XTestFakeButtonEvent(ptr.d,1,down,0)
        ptr.lib.XFlush(ptr.d)
    try:
        start()
        # First and second chooser rows are actual installed Kate and KWrite.
        open_with((242,146))
        mapped=log.read_text().count("client surface mapped")
        event(lambda:ptr.click(380,112)) # select Kate explicitly
        event(lambda:ptr.click(479,413),"files open-with choice default=false",OPEN+"opened")
        child=own_child("kate",root/ALPHA)
        wait_log(proc,log,"client surface mapped",mapped+1)
        snap("kate-mapped")
        assert not store.exists(),"one-time open wrote a persistent default"
        finish_child(child);stop()
        log=stage/"second.log";start()
        open_with((242,146))
        mapped=log.read_text().count("client surface mapped")
        event(lambda:ptr.click(380,145)) # select KWrite explicitly
        event(lambda:ptr.click(623,413),"files open-with choice default=true",OPEN+"opened")
        child=own_child("kwrite",root/ALPHA)
        wait_log(proc,log,"client surface mapped",mapped+1)
        assert store.read_text()=="VEYRA-FILES-HANDLERS-1\ntext/plain KWrite\n"
        assert store.stat().st_mode&0o7777==0o600
        snap("kwrite-mapped")
        finish_child(child);stop()
        log=stage/"restart.log";start()
        mapped=log.read_text().count("client surface mapped")
        event(lambda:twice((350,146)),OPEN+"opened")
        child=own_child("kwrite",root/BETA)
        wait_log(proc,log,"client surface mapped",mapped+1)
        snap("default-after-restart")
        finish_child(child)
        assert native_associations.read_bytes()==native_initial,"host-style MIME file was modified"
        assert tree_snapshot(root)==before,"document fixture changed"
        print(f"PASS Open With {theme}: actual Kate/KWrite surfaces, exact argv, one-time choice, private per-MIME default after restart, unchanged documents and MIME associations",flush=True)
    except Exception as exc:
        raise AssertionError(f"{exc}\n{log.read_text()}") from exc
    finally:
        stop()
        if out:
            for name in ("first.log","second.log","restart.log"):
                if (stage/name).exists():(out/name).write_text((stage/name).read_text())

if __name__=="__main__":
    p=argparse.ArgumentParser()
    p.add_argument("--theme",choices=("light","dark","both"),default="both")
    p.add_argument("--out",type=Path)
    args=p.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB")=="1"
    assert re.fullmatch(r":(?:129|130)(?:\.0)?",os.environ.get("DISPLAY","")), "dedicated isolated Xvfb only"
    for theme in ("light","dark") if args.theme=="both" else (args.theme,):
        out=args.out/theme if args.out else None
        if out:out.mkdir(parents=True,exist_ok=False)
        with tempfile.TemporaryDirectory(prefix="veyra-open-with-") as d:exercise(Path(d),theme,out)
