#!/usr/bin/env python3
"""Regression: returning from Spotlight chooses the last visible verified document.

Test uses a private authenticated X server, fixture Wayland clients with
disjoint input logs and no live host bus. No installed program is launched.
"""
import argparse
import json
from pathlib import Path
import re
import tempfile

from dock_catalog_live_smoke import NORMAL_ROW, ROGUE, executable_name, fixtures
from dock_stateful_live_smoke import KNOWN, native_run, safe_authentication
from notification_motion_smoke import fast_click

APP = "Cobalt"


def verify(t, env):
    exe = executable_name(KNOWN[APP])
    t.search(APP)
    start = len(t.trace())
    fast_click(t.ptr, NORMAL_ROW)
    t.action("launch", APP, start)
    pid = t.window_event(exe, "window-ready", 1)
    t.action("mapped", APP, start)
    assert Path(f"/proc/{pid}/exe").resolve() == t.catalog / exe
    t.ptr.key("F7")
    assert t.window_event(exe, "window-ready", 2) == pid
    assert t.window_event(exe, "window-focused", 2) == pid

    def switch_from_peer(peer, expected):
        # Focus the *other* same-app-ID client using the real desktop pixels.
        def visible_peer_point():
            # A partly covered icon can leave two disjoint colour islands;
            # a point within its bounding box may belong to the cover.
            roi = (0, 25, 445, 260)
            stride, pixels = t.probe.read(roi)
            ink = bytes((41, 80, 207))
            for y in range(1, roi[3] - 1):
                for x in range(1, roi[2] - 1, 3):
                    at = y * stride + 4 * x
                    if pixels[at:at+3] == ink and pixels[at+4:at+7] == ink:
                        return (x + roi[0], y + roi[1])
            return None
        hit = t.wait(visible_peer_point, "peer missing from desktop")
        t.ptr.click(*hit)
        peer_mark = len(t.events(ROGUE))
        t.ptr.key("F8")
        assert t.window_event(ROGUE, "window-f8", 1, peer_mark) == peer.pid
        t.search(APP)
        after, verify_after = len(t.trace()), len(t.events(exe))
        fast_click(t.ptr, NORMAL_ROW)
        t.marker("spotlight activate application", after)
        t.action("focus", APP, after)
        t.marker("desktop spotlight menu open=false", after)
        peer_after = len(t.events(ROGUE))
        t.ptr.key("F8")
        got = t.wait(lambda: re.search(r"^window-f8 id=([12]) pid=(\d+)$",
                                      t.events(exe)[verify_after:], re.M),
                     "Spotlight did not deliver input to a managed document")
        t.settle()
        t.snapshot(f"spotlight-return-expected-{expected}-received-{got[1]}")
        assert (int(got[1]), int(got[2])) == (expected, pid), (tuple(got.groups()), expected, pid)
        assert "window-f8" not in t.events(ROGUE)[peer_after:]
        assert t.events(exe).count("start pid=") == 1
        assert ("launch", "org.veyra.qa.Cobalt") not in t.actions(after)
        return int(got[1])

    selected = []
    with t.unbound_peer(env) as peer:
        assert t.window_event(ROGUE, "window-ready", 1) == peer.pid
        selected.append(switch_from_peer(peer, 2))
        t.ptr.key("F11")
        assert t.window_event(exe, "window-minimize-request", 2) == pid
        t.wait(lambda: not t.window_color((162, 87, 220)), "minimized document remains visible")
        selected.append(switch_from_peer(peer, 1))
        assert t.window_color((38, 119, 191)) and not t.window_color((162, 87, 220))
        assert peer.poll() is None
        t.snapshot("spotlight-returns-only-visible-document")
    t.ptr.key("Escape")
    assert t.event(exe, "exit") == pid
    return {"spotlightReturnedToWindows": selected, "processCount": 1,
            "separatelyMinimizedStayedHidden": True, "sameAppIdUnboundPeerUnchanged": True}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--theme", required=True, choices=("light", "dark"))
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    safe_authentication()
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-dock-catalog.", dir="/tmp") as root:
        stage = Path(root)
        env, _ = fixtures(stage, args.theme)
        with native_run(stage, env, args.out, "spotlight-mru") as t:
            result = verify(t, env)
    (args.out / "acceptance.json").write_text(json.dumps(result, indent=2)+"\n")
    print(f"PASS {args.theme}: {result}", flush=True)


if __name__ == "__main__":
    main()
