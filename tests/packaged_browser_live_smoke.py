"""Opt-in real packaged browser launch on a private Xvfb in an offline transient unit.

systemd-run --user --wait --pipe -p 'RestrictAddressFamilies=AF_UNIX AF_NETLINK' -p RuntimeMaxSec=90 \
  xvfb-run -a -s '-screen 0 1000x1000x24 -nolisten tcp' python3 /absolute/path/to/this.py firefox
Run firefox and google-chrome separately. This never connects a normal session or profile.
"""
import errno
import os
from pathlib import Path
import re
import signal
import socket
import subprocess
import sys
import tempfile
import time

from file_menu_smoke import ROOT, prepare
from nested_smoke import Pointer
from notification_motion_smoke import fast_click
from spotlight_live_smoke import ANCHOR, OPEN, QUERY, SEARCH, fast_keys


def guard():
    if (not os.environ.get("INVOCATION_ID") or not re.fullmatch(r":\d+",os.environ.get("DISPLAY",""))
        or not Path(os.environ.get("XAUTHORITY","/")).parent.name.startswith("xvfb-run.")):
        raise SystemExit("requires a fresh xvfb-run in a dedicated transient service")
    for af in (socket.AF_INET,socket.AF_INET6,socket.AF_PACKET):
        try:
            s=socket.socket(af,socket.SOCK_STREAM if af!=socket.AF_PACKET else socket.SOCK_DGRAM)
        except OSError as error:
            if error.errno not in (errno.EAFNOSUPPORT,errno.EPERM,errno.EACCES): raise
        else:
            s.close()
            raise SystemExit("network not isolated; refusing to start a browser")


def exercise(stage, app, cold_dock=False):
    query={"google-chrome":"chrome","firefox":"firefox"}[app]
    env=prepare(stage,"light")
    keep={"PATH","DISPLAY","XAUTHORITY","HOME","XDG_CONFIG_HOME","XDG_RUNTIME_DIR","XDG_DATA_HOME",
          "XDG_CACHE_HOME","LIBGL_ALWAYS_SOFTWARE","WINIT_UNIX_BACKEND","WINIT_X11_SCALE_FACTOR",
          "VEYRA_SESSION_THEME_FILE","VEYRA_SYSTEM_THEME","VEYRA_FILES_START_DIR","VEYRA_DESKTOP_TRACE"}
    env={k:v for k,v in env.items() if k in keep}
    env.update(PATH="/usr/bin",LANG="C.UTF-8",DBUS_SESSION_BUS_ADDRESS="unix:path=/dev/null",
               DBUS_SYSTEM_BUS_ADDRESS="unix:path=/dev/null",VEYRA_SPOTLIGHT_TRACE="1",
               XDG_STATE_HOME=str(stage/"state"), XDG_CURRENT_DESKTOP="Veyra",VEYRA_REDUCE_MOTION="1")
    log=stage/"trace"
    with log.open("w") as out:
        child=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop"],env=env,
                               stdout=out,stderr=out,start_new_session=True,cwd=stage)
        ptr=None
        def until(test, message, seconds=12):
            end=time.monotonic()+seconds
            while time.monotonic()<end and child.poll() is None:
                trace=log.read_text()
                if test(trace):return trace
                time.sleep(.06)
            raise AssertionError(message+"\n"+log.read_text()[-3500:])
        try:
            until(lambda t: "desktop frame ready 1000x670" in t and ANCHOR.search(t),"desktop did not initialize",18)
            ptr=Pointer(); ptr.focus_outer()
            def search():
                offset=len(log.read_text())
                fast_click(ptr,tuple(map(int,ANCHOR.findall(log.read_text())[-1])))
                until(lambda t: OPEN in t[offset:],"Spotlight did not open")
                fast_keys(ptr,query)
                until(lambda t: f"{QUERY}{len(query)}\n" in t[offset:] and
                      any(int(row[2])>=1 for row in SEARCH.findall(t[offset:])),"missing result")
                time.sleep(.45)
            slot=re.compile(rf"dock external slot id={re.escape(app)} index=\d+ center=(\d+),(\d+)")
            def select():
                search()
                fast_keys(ptr,["Return"])
            if cold_dock:
                search()
                fast_click(ptr,(697,150))  # first result's pin action at the reference size
                trace=until(lambda t:f"dock external pin id={app}\n" in t and slot.search(t),"pin not saved")
                assert not (stage/"data/veyra/browser-profiles").exists(),"pinning created a profile"
                if trace.rfind(OPEN)>trace.rfind("desktop spotlight menu open=false"):
                    fast_keys(ptr,["Escape"])
                time.sleep(.4)
                fast_click(ptr,tuple(map(int,slot.findall(log.read_text())[-1])))
            else:
                select()
            # An exec() alone is not a pass: a real, attributed Wayland surface is required.
            trace=until(lambda t: f"dock external mapped id={app}\n" in t,"no verified browser surface",30)
            assert "client surface mapped " in trace
            profile=stage/"data/veyra/browser-profiles"/app
            assert profile.is_dir() and (profile.stat().st_mode&0o777)==0o700
            trace=until(lambda t:slot.search(t),"missing Dock slot")
            before=len(trace)
            fast_click(ptr,tuple(map(int,slot.findall(trace)[-1])))
            until(lambda t:f"dock external focus id={app}\n" in t[before:],"Dock did not focus mapped browser")
            before=len(log.read_text())
            select()
            until(lambda t: f"dock external focus id={app}\n" in t[before:],"repeat selection did not focus")
            assert log.read_text().count(f"dock external launch id={app}\n")==1
            print(f"{app} ({'Dock' if cold_dock else 'Spotlight'} cold start): real native surface mapped, Dock click and repeat Spotlight selection focused without relaunch, fresh private profile (offline)",flush=True)
        finally:
            if ptr: ptr.close()
            # Only the process group created for this run; owning transient unit
            # also reaps remaining browser helper processes on service exit.
            try: os.killpg(child.pid,signal.SIGTERM)
            except ProcessLookupError: pass
            child.wait(timeout=8)
            time.sleep(.8)


if __name__=="__main__":
    if len(sys.argv) not in (2,3) or sys.argv[1] not in ("firefox","google-chrome") or sys.argv[2:] not in ([],["--via-dock"]):
        raise SystemExit("pass firefox or google-chrome")
    guard()
    with tempfile.TemporaryDirectory(prefix="veyra-real-browser.") as base:
        exercise(Path(base),sys.argv[1],bool(sys.argv[2:]))
