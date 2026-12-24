#!/usr/bin/env python3
"""Real GTK/Files clipboard over Veyra's own nested seat; synthetic files only."""
import os, re, shlex, signal, subprocess as sp, tempfile, time
from pathlib import Path
from desktop_smoke import wait_log
from nested_smoke import Pointer
from notes_smoke import chord
from file_menu_smoke import ROOT,prepare


def wait(pred,label):
    deadline=time.monotonic()+20
    while time.monotonic()<deadline:
        if pred(): return
        time.sleep(.06)
    raise RuntimeError("timeout: "+label)

def run(stage):
    env=prepare(stage,"light")
    env.update(VEYRA_REDUCE_MOTION="1", DBUS_SESSION_BUS_ADDRESS="unix:path="+str(stage/"absent-bus"), NO_AT_BRIDGE="1", GSETTINGS_BACKEND="memory")
    fix=stage/"fixture"
    for child in fix.iterdir():
        if child.is_file():child.unlink()
        else:child.rmdir()
    for name in ("Desktop","Documents","Downloads"): (fix/name).mkdir()
    name="Исходник теста.txt"; src=fix/name; src.write_bytes(b"private fixture")
    peer_source=fix/"Desktop"/"GTK источник.txt";peer_source.write_bytes(b"GTK fixture")
    peer=stage/"gtk-peer";data=stage/"peer-payload";received=stage/"peer-received"
    flags=shlex.split(sp.check_output(["pkg-config","--cflags","--libs","gtk+-3.0"],text=True))
    sp.run(["cc","-o",str(peer),str(ROOT/"tests/file_clipboard_gtk_peer.c"),*flags],check=True)
    log=stage/"nested.log";peerlog=stage/"peer.log"
    clients=[];ptr=None
    try:
        with log.open("w") as f:
            desktop=sp.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-files"],env=env,stdout=f,stderr=f)
        clients.append(desktop)
        wait(lambda:"ready=708x413" in log.read_text(),"nested Files startup");assert "files system-clipboard scoped=true" in log.read_text()
        ptr=Pointer();ptr.focus_outer();chord(ptr,"2")
        ptr.click(300,34+81+3*25+12);chord(ptr,"c")
        wait_log(desktop,log,"system-clipboard published=copy")
        wayland=next(l.partition("=")[2] for l in log.read_text().splitlines() if l.startswith("VEYRA_WAYLAND_DISPLAY="))
        assert Path(wayland).is_relative_to(stage/"runtime") and Path(wayland).is_socket()
        nested=dict(env, WAYLAND_DISPLAY=wayland,GDK_BACKEND="wayland",VEYRA_TEST_XVFB="1")
        nested.pop("DISPLAY",None)
        with peerlog.open("w") as f:
            gui=sp.Popen([peer,data,received],env=nested,stdout=f,stderr=f)
        clients.append(gui)
        wait(lambda:"mapped" in peerlog.read_text(),"GTK map")
        wait_log(desktop,log,"client surface mapped",2);time.sleep(.25)
        ptr.key("F6");wait(received.exists,"external receives")
        assert received.read_bytes().splitlines()==[b"copy",src.as_uri().encode()]
        received.unlink();ptr.key("F5");wait(received.exists,"standard URI list")
        assert received.read_bytes()==src.as_uri().encode()+b"\r\n"
        data.write_text("cut\n"+peer_source.as_uri()+"\n");ptr.key("F7")
        wait(lambda:"exported" in peerlog.read_text(),"peer offer");wait_log(desktop,log,"system-clipboard owner=cancelled")
        # Click the native Files window outside the small peer, then Documents.
        ptr.click(700,400);ptr.click(80,34+79+2*25);wait_log(desktop,log,"nav depth=1")
        chord(ptr,"v");dest=fix/"Documents"/peer_source.name
        wait(dest.exists,"external paste");assert peer_source.read_bytes()==dest.read_bytes()==b"GTK fixture"
        wait_log(desktop,log,"system-clipboard imported=copy")
        # Unrelated text/cleared selection must never resurrect our earlier file.
        ptr.click(80,34+79+3*25);time.sleep(.15)
        ptr.hold_key("Alt_L",1);ptr.key("Tab");ptr.hold_key("Alt_L",0);time.sleep(.25)
        ptr.key("F9");wait(lambda:"text" in peerlog.read_text(),"nonfile selection")
        ptr.click(700,400);chord(ptr,"v");time.sleep(.25);assert not list((fix/"Downloads").iterdir())
        ptr.hold_key("Alt_L",1);ptr.key("Tab");ptr.hold_key("Alt_L",0);time.sleep(.2)
        ptr.key("F8");wait(lambda:"cleared" in peerlog.read_text(),"selection clear")
        ptr.click(700,400);chord(ptr,"v");time.sleep(.25);assert not list((fix/"Downloads").iterdir())
        # A trusted local cut stays intact until local paste, then moves only once.
        ptr.click(80,34+79);time.sleep(.15);ptr.click(300,34+81+3*25+12);chord(ptr,"x")
        wait_log(desktop,log,"system-clipboard published=cut");assert src.exists()
        ptr.click(80,34+79+3*25);chord(ptr,"v");moved=fix/"Downloads"/name
        wait(moved.exists,"local cut/paste");assert not src.exists() and moved.read_bytes()==b"private fixture"
        # Reproduce the asynchronous partial-Move race without a product test hook.
        # Pause ONLY the synthetic Files child via a pinned pidfd. Queue the paste,
        # then leave focus before that client can dispatch the worker completion.
        first=fix/"Desktop"/"00-a";rest=fix/"Desktop"/"01-b"
        first.write_bytes(b"first");rest.write_bytes(b"must not move from stale cut")
        occupied=fix/"Documents"/rest.name;occupied.write_bytes(b"keep existing")
        ptr.click(80,34+79+25);time.sleep(.2)
        ptr.click(300,34+81+12);ptr.hold_key("Control_L",1)
        try:ptr.click(300,34+81+25+12)
        finally:ptr.hold_key("Control_L",0)
        wait(lambda:"files selection count=2" in log.read_text(),"two selected items")
        publications=log.read_text().count("system-clipboard published=cut");chord(ptr,"x")
        wait(lambda:log.read_text().count("system-clipboard published=cut")>publications,"batch cut")
        ptr.click(80,34+79+2*25);time.sleep(.25)
        child=int(re.search(r"dock launch local\.veyra\.Files pid=(\d+)",log.read_text()).group(1))
        pfd=os.pidfd_open(child)
        try:
            assert Path(f"/proc/{child}/exe").resolve()==(ROOT/"target/debug/veyra-files").resolve()
            assert Path(f"/proc/{child}/status").read_text().split("PPid:")[1].split()[0]==str(desktop.pid)
            signal.pidfd_send_signal(pfd,signal.SIGSTOP)
            try:
                chord(ptr,"v");ptr.hold_key("Alt_L",1);ptr.key("Tab");ptr.hold_key("Alt_L",0)
                time.sleep(.15)
            finally:signal.pidfd_send_signal(pfd,signal.SIGCONT)
        finally:os.close(pfd)
        wait(lambda:"files batch move confirmed=1 total=2" in log.read_text(),"partial move")
        wait(lambda:"remainder=discarded focused=false serial=false" in log.read_text(),"lost focus and serial before completion")
        assert not first.exists() and (fix/"Documents"/first.name).read_bytes()==b"first"
        assert rest.exists() and occupied.read_bytes()==b"keep existing"
        # The stale tail must not be restored by either a text or an empty offer.
        prev=peerlog.read_text().count("text");ptr.key("F9");wait(lambda:peerlog.read_text().count("text")>prev,"replacement text")
        ptr.click(700,400);ptr.click(80,34+79+3*25);chord(ptr,"v");time.sleep(.2)
        assert rest.exists() and not (fix/"Downloads"/rest.name).exists()
        ptr.hold_key("Alt_L",1);ptr.key("Tab");ptr.hold_key("Alt_L",0);time.sleep(.15)
        prev=peerlog.read_text().count("cleared");ptr.key("F8");wait(lambda:peerlog.read_text().count("cleared")>prev,"replacement empty")
        ptr.click(700,400);chord(ptr,"v");time.sleep(.2)
        assert rest.exists() and not (fix/"Downloads"/rest.name).exists()
        # A standalone Files client on the same socket is not a compositor child
        # and must not automatically join a system clipboard.
        with (stage/"standalone.log").open("w") as f:
            solo=sp.Popen([ROOT/"target/debug/veyra-files"],env=nested,stdout=f,stderr=f)
        clients.append(solo);wait_log(solo,stage/"standalone.log","system-clipboard scoped=false")
        print("PASS: Files→GTK, GTK cut→copy, both MIME types, ownership/text replacement + clear, local cut, partial move + lost focus/serial + foreign text/empty, standalone isolation")
    except Exception as e:
        raise AssertionError(str(e)+"\n"+(log.read_text() if log.exists() else "")+"\n"+(peerlog.read_text() if peerlog.exists() else "")) from e
    finally:
        if ptr:ptr.close()
        for child in reversed(clients):
            if child.poll() is None:child.terminate()
            try:child.wait(timeout=3)
            except sp.TimeoutExpired:child.kill();child.wait()

if __name__=="__main__":
    assert os.environ.get("VEYRA_TEST_XVFB")=="1" and not os.environ.get("WAYLAND_DISPLAY") and not os.environ.get("WAYLAND_SOCKET"),"private Xvfb only"
    with tempfile.TemporaryDirectory(prefix="veyra-clipboard-test-") as d:run(Path(d))
