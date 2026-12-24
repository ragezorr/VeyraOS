#!/usr/bin/env python3
"""Actual nested pixels after closing a restored Files window, normal/reduced motion."""
import argparse
import json
from pathlib import Path
import re
import tempfile
import time

from dock_stateful_live_smoke import safe_authentication
from file_menu_smoke import prepare
from nested_smoke import Pointer
from notification_live_smoke import compositor
from notification_motion_smoke import FrameProbe, fast_click
from window_state_smoke import APPS, CLOSE, MINIMIZE, ORIGIN, PARK, dock_restore_point, plus, red_lamp, wait_for

# All probe rectangles are far from top-bar clock and outside the pointer.
BODY = (18, 30, 742, 460)
DOCK = (385, 594, 230, 75)


def run(stage, theme, reduced):
    env = prepare(stage, theme)
    env.update(VEYRA_WINDOW_MOTION_TRACE="1", VEYRA_SYSTEM_CONTROLS="readonly",
               GIO_USE_VFS="local", XDG_CONFIG_DIRS=str(stage/"config"),
               DBUS_SESSION_BUS_ADDRESS="unix:path="+str(stage/"no-session-bus"),
               DBUS_SYSTEM_BUS_ADDRESS="unix:path="+str(stage/"no-system-bus"))
    if reduced:
        env["VEYRA_REDUCE_MOTION"] = "1"
    app, icon, size = APPS["files"]
    ident = "local.veyra."+app
    with compositor(stage, env) as (proc, log):
        ptr = Pointer()
        try:
            trace = log.read_text
            ptr.focus_outer()
            ptr.move(*PARK)
            probe = FrameProbe(ptr)
            time.sleep(.6)
            base = {r:probe.read(r) for r in (BODY, DOCK)}
            after=len(trace())
            fast_click(ptr, icon)
            pid = int(wait_for(proc, log, lambda:re.search(r"dock launch local.veyra.Files pid=(\d+)", trace()[after:]),
                               "Dock did not start Files")[1])
            wait_for(proc, log, lambda:red_lamp(probe, (*ORIGIN,*size)), "no rendered window")
            ptr.move(*PARK)
            time.sleep(.33)
            def is_motion(s):
                return bool(re.search(r"window motion (?:frame|settled)", s))
            assert not is_motion(trace()[after:]),"unrequested animation on first presentation"
            open_body = probe.read(BODY)
            assert open_body != base[BODY]
            after=len(trace())
            fast_click(ptr, plus(ORIGIN, MINIMIZE))
            ptr.move(*PARK)
            wait_for(proc, log, lambda: probe.read(BODY)==base[BODY], "wallpaper did not return on minimize")
            time.sleep(.32)
            during = trace()[after:]
            assert is_motion(during) == (not reduced), "wrong minimize animation policy"
            assert probe.read(DOCK) != base[DOCK], "minimized thumbnail was not presented"
            after=len(trace())
            fast_click(ptr,dock_restore_point(log,ident,icon))
            ptr.move(*PARK)
            wait_for(proc, log, lambda: red_lamp(probe, (*ORIGIN,*size)), "window failed to restore")
            time.sleep(.35)
            assert is_motion(trace()[after:]) == (not reduced), "wrong restore animation policy"
            after=len(trace())
            fast_click(ptr, plus(ORIGIN, CLOSE))
            ptr.move(*PARK)
            wait_for(proc, log, lambda:f"desktop child exit pid={pid} " in trace()[after:], "client failed to exit")
            wait_for(proc, log, lambda:all(probe.read(r)==base[r] for r in (BODY,DOCK)),
                     "stray window/thumbnail pixels after closing")
            time.sleep(.32)
            assert not is_motion(trace()[after:]), "close animation was introduced"
            assert all(probe.read(r)==base[r] for r in (BODY,DOCK))
            return {"theme":theme, "reducedMotion":reduced, "openCloseAnimation":False,
                    "minimizeRestoreAnimation":not reduced, "samePid":pid,
                    "unchangedPixelsAfterClose":sum(r[2]*r[3] for r in (BODY,DOCK))}
        finally:
            ptr.close()


def main():
    p=argparse.ArgumentParser()
    p.add_argument("--theme", required=True, choices=("light","dark"))
    p.add_argument("--motion", required=True, choices=("normal","reduced"))
    args=p.parse_args()
    safe_authentication()
    with tempfile.TemporaryDirectory(prefix="veyra-qa-ghost-") as stage:
        data=run(Path(stage),args.theme,args.motion=="reduced")
    print(json.dumps(data), flush=True)


if __name__=="__main__":
    main()
