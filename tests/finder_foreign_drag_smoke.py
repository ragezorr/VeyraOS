#!/usr/bin/env python3
"""A forged private MIME/URI from GTK never reaches a native Files mutation."""
import os,shlex,subprocess as sp,tempfile,time
from pathlib import Path
from desktop_smoke import wait_log
from file_menu_smoke import ROOT,prepare
from file_trash_smoke import startup_wait
from nested_smoke import Pointer
from files_smoke import modified_tree
def run(stage):
    env=prepare(stage,"light")
    env.update(VEYRA_REDUCE_MOTION="1",DBUS_SESSION_BUS_ADDRESS="unix:path="+str(stage/"absent-bus"),NO_AT_BRIDGE="1",GSETTINGS_BACKEND="memory")
    root=stage/"fixture"
    for p in root.glob("*.txt"):p.unlink()
    (root/"Локальный пример").rmdir()
    (root/"Documents").mkdir();(root/"01.txt").write_bytes(b"immutable fixture")
    baseline=modified_tree(root)
    peer=stage/"gtk-drag-peer"
    flags=shlex.split(sp.check_output(["pkg-config","--cflags","--libs","gtk+-3.0"],text=True))
    sp.run(["cc","-o",str(peer),str(ROOT/"tests/file_cross_drag_gtk_peer.c"),*flags],check=True)
    log=stage/"server.log";peerlog=stage/"peer.log";ptr=None;desktop=None;gui=None
    try:
        with log.open("w") as stream:
            desktop=sp.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-files"],env=env,stdout=stream,stderr=stream)
        startup_wait(desktop,log,"ready=708x413")
        socket=next(l.partition("=")[2] for l in log.read_text().splitlines() if l.startswith("VEYRA_WAYLAND_DISPLAY="))
        assert Path(socket).is_relative_to(stage/"runtime")
        nested=dict(env,WAYLAND_DISPLAY=socket,GDK_BACKEND="wayland",VEYRA_TEST_XVFB="1");nested.pop("DISPLAY",None)
        with peerlog.open("w") as stream:gui=sp.Popen([peer],env=nested,stdout=stream,stderr=stream)
        startup_wait(desktop,log,"client surface mapped",2)
        ptr=Pointer();ptr.focus_outer();time.sleep(.25)
        ptr.move(182,142);ptr.button(1)
        ptr.move(217,158);wait_log(desktop,log,"desktop files dnd started native=false")
        ptr.move(600,360);time.sleep(.15);ptr.button(0)
        wait_log(desktop,log,"desktop files dnd ended validated=false")
        assert "foreign drag begin" in peerlog.read_text()
        assert "foreign data requested" not in peerlog.read_text()
        assert "files cross drag accepted" not in log.read_text()
        assert modified_tree(root)==baseline
        # Move the foreign window to the right so it is exposed behind Files.
        ptr.move(182,112);ptr.hold_key("Alt_L",1);ptr.button(1);ptr.move(830,112);ptr.button(0);ptr.hold_key("Alt_L",0)
        wait_log(desktop,log,"interactive move finished")
        # Files is raised, then its real file is dragged to the exposed peer.
        ptr.click(220,300)
        ptr.move(350,146);ptr.button(1);ptr.move(336,160)
        wait_log(desktop,log,"files drag start count=1")
        ptr.move(750,140);wait_log(desktop,log,"files cross drag start")
        ptr.move(850,140);time.sleep(.2);ptr.button(0)
        wait_log(desktop,log,"desktop files dnd ended validated=false",2)
        assert "foreign received data" not in peerlog.read_text()
        assert "files cross drag accepted" not in log.read_text()
        assert modified_tree(root)==baseline
        print("PASS foreign GTK fake lease/URI and native drag to foreign destination both refused, no transfer/no mutation")
    except Exception as e:raise AssertionError(f"{e}\n{log.read_text()}\n{peerlog.read_text()}") from e
    finally:
        if ptr:ptr.close()
        if gui and gui.poll() is None:gui.terminate();gui.wait(timeout=5)
        if desktop and desktop.poll() is None:desktop.terminate();desktop.wait(timeout=10)
if __name__=="__main__":
    assert os.environ.get("VEYRA_TEST_XVFB")=="1"
    with tempfile.TemporaryDirectory(prefix="veyra-foreign-dnd-") as t:run(Path(t))
