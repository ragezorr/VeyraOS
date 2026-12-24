#!/usr/bin/env python3
"""Native Monitor pin is explicit, durable, and never a startup launch request."""
import os
import re
import tempfile
from pathlib import Path
from dock_stateful_live_smoke import safe_authentication, native_run, PIN_HEADER
from dock_catalog_live_smoke import PICK
from spotlight_live_smoke import setup, fast_click, fast_keys

APP = "local.veyra.Monitor"
POS = (568, 637)

def run(stage, theme, pack=None):
    env, _, _ = setup(stage, theme)
    env.update(VEYRA_DESKTOP_TRACE="1", VEYRA_NOTIFICATION_TRACE="1",
               VEYRA_REDUCE_MOTION="1", VEYRA_SYSTEM_CONTROLS="readonly")
    if pack is not None:
        env.update(VEYRA_COLLOID_ICON_THEME=str(pack.resolve(strict=True)), VEYRA_APP_ICON_TRACE="1")
    env.update(DBUS_SYSTEM_BUS_ADDRESS="unix:path="+str(stage/"absent-system-bus"),
               DBUS_SESSION_BUS_ADDRESS="unix:path="+str(stage/"absent-session-bus"))
    pins = stage / "config/veyra/dock-pins"
    expected = PIN_HEADER + APP + "\n"
    with native_run(stage, env, None, "pin") as t:
        assert not pins.exists()
        t.open()
        start = len(t.trace())
        fast_keys(t.ptr, "monitor")
        t.marker("native=1 apps=0 files=0", start)
        t.settle(park=False)
        fast_click(t.ptr, PICK)
        t.wait(lambda: pins.is_file() and pins.read_text()==expected, "pin did not persist")
        assert "dock launch "+APP not in t.trace()
        if pack: t.marker("app=monitor source=colloid key=utilities-system-monitor")
    with native_run(stage, env, None, "restore") as t:
        t.settle()
        assert "dock launch "+APP not in t.trace()
        box, rows = t.context_at(POS, APP)
        assert "open" in {entry[0] for entry in rows.values()}
        t.menu_action(box, rows, "open")
        t.marker("dock launch "+APP+" pid=")
        pid = int(re.search(r"dock launch local[.]veyra[.]Monitor pid=(\d+)", t.trace())[1])
        t.marker("client surface mapped 700x448")
        t.settle()
        box, rows = t.context_at(POS, APP)
        assert any(r[0]=="window" for r in rows.values())
        t.menu_action(box, rows, "close", "quit", "close-windows")
        t.wait(lambda:not Path("/proc/%d/exe"%pid).exists(), "Monitor not closed")
        t.settle()
        assert pins.read_text()==expected
        box, rows = t.context_at(POS, APP)
        assert "window" not in {entry[0] for entry in rows.values()}
        child, choices, anchor = t.submenu(box, rows)
        t.submenu_pointer_pick(box, child, choices, anchor, "unpin")
        t.wait(lambda: pins.read_text()==PIN_HEADER, "could not unpin stopped Monitor")
        assert t.trace().count("dock launch "+APP+" pid=")==1
        t.settle()
        box, rows = t.context_at((545,637),"local.veyra.Settings")
    print(theme+": Spotlight pin without launching -> restart pin -> Dock Open -> same owned window -> Quit leaves pin -> Options unpin",flush=True)

if __name__=="__main__":
    import argparse
    safe_authentication()
    assert not os.environ.get("WAYLAND_DISPLAY") and not os.environ.get("WAYLAND_SOCKET")
    parser=argparse.ArgumentParser()
    parser.add_argument("--pack",type=Path)
    args=parser.parse_args()
    for theme in ("light","dark"):
        with tempfile.TemporaryDirectory(prefix="veyra-monitor-pin-") as tmp:run(Path(tmp),theme,args.pack)
