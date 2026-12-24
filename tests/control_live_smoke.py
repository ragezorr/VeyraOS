#!/usr/bin/env python3
"""Test real Control Center pointer routing using only a fake hardware worker."""

import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_menu_smoke import ROOT, prepare
from nested_smoke import Pointer
from notification_banner_smoke import snapshot_if_requested
from notification_motion_smoke import FrameProbe, fast_click
from settings_smoke import read_screen
from window_state_smoke import wait_for

CASES = ("live", "readonly", "unavailable", "error", "default")
MENU = "desktop control menu "
ANCHOR = re.compile(r"desktop control anchor (\d+),(\d+)")
INTENT = re.compile(r"control intent (\w+)\((true|false|\d+)\)")
STATE = re.compile(
    r"control state wifi=(Some\((?:true|false)\)|None) "
    r"bluetooth=(Some\((?:true|false)\)|None) "
    r"brightness=(Some\(\d+\)|None) volume=(Some\(\d+\)|None) "
    r"pending=(true|false) failed=(true|false) writable=(true|false)"
)
WIFI, BT = (720, 62), (720, 131)
RAIL_MIN, RAIL_MAX = 720, 953
DISPLAY_Y, VOLUME_Y = 350, 424
RADIO_ROI = {
    "wifi": (696, 46, 36, 35),
    "bluetooth": (696, 115, 36, 35),
}
SLIDER_ROI = {
    "brightness": (720, DISPLAY_Y - 5, 233, 11),
    "volume": (720, VOLUME_Y - 5, 233, 11),
}
PHOTO_ROI = (693, 49, 44, 30)
ALL_CONTROLS = (687, 33, 302, 415)
PARK = (651, 457)
INITIAL = (True, False, 72, 55)


def parse_value(text):
    if text == "None":
        return None
    if text.startswith("Some("):
        text = text[5:-1]
    if text in ("true", "false"):
        return text == "true"
    return int(text)


def parse_states(trace):
    return [tuple(map(parse_value, match)) for match in STATE.findall(trace)]


def parse_intents(trace):
    return [(kind.lower(), parse_value(value)) for kind, value in INTENT.findall(trace)]


def pct(x):
    return min(100, max(0, (100 * (x - RAIL_MIN) + (RAIL_MAX - RAIL_MIN) // 2)
                        // (RAIL_MAX - RAIL_MIN)))


def evidence(output, name):
    if output:
        snapshot_if_requested(output, name, read_screen(draw_mouse=False))


def exercise(stage, theme, case, output):
    env = prepare(stage, theme)
    # Private fixture/no host buses. These addresses must not resolve to any
    # live service, even if a future change accidentally probes in test mode.
    env.update(
        VEYRA_TEST_XVFB="1", VEYRA_REDUCE_MOTION="1",
        VEYRA_SYSTEM_CONTROLS_TRACE="1",
        DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={stage / 'no-system-bus'}",
        DBUS_SESSION_BUS_ADDRESS=f"unix:path={stage / 'no-session-bus'}",
        PIPEWIRE_REMOTE=str(stage / "no-pipewire"),
        PULSE_SERVER=f"unix:{stage / 'no-pulse'}",
    )
    if case != "default":
        env["VEYRA_SYSTEM_CONTROLS"] = "fixture"
        env["VEYRA_SYSTEM_CONTROLS_FIXTURE_DELAY_MS"] = "150"
    if case == "readonly":
        env["VEYRA_SYSTEM_CONTROLS_FIXTURE_READONLY"] = "1"
    elif case == "unavailable":
        env["VEYRA_SYSTEM_CONTROLS_FIXTURE_UNAVAILABLE"] = "wifi,brightness"
    elif case == "error":
        env["VEYRA_SYSTEM_CONTROLS_FIXTURE_FAIL"] = "wifi"
        env["VEYRA_SYSTEM_CONTROLS_FIXTURE_DELAY_MS"] = "700"

    log = stage / "native.log"
    with log.open("w") as out:
        proc = subprocess.Popen(
            [ROOT / "target/debug/veyra-compositor", "--desktop"], cwd=ROOT, env=env,
            stdout=out, stderr=out, text=True,
        )
        pointer = None
        try:
            startup = wait_log(proc, log, "desktop frame ready 1000x670")
            sock = Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$", startup, re.M)[1])
            assert sock.is_socket()
            pointer = Pointer()
            pointer.focus_outer()
            pointer.move(*PARK)
            probe = FrameProbe(pointer)

            def trace():
                return log.read_text()

            def wait(predicate, description):
                return wait_for(proc, log, predicate, description)

            closed = probe.read(PHOTO_ROI)
            evidence(output, "desktop-closed")

            def open_panel():
                coordinate = tuple(map(int, ANCHOR.findall(trace())[-1]))
                start = len(trace())
                fast_click(pointer, coordinate)
                wait(lambda: MENU + "open=true" in trace()[start:], "Control Center failed to open")
                wait(lambda: probe.read(PHOTO_ROI) != closed, "Control Center did not render")

            def close_panel():
                mark = len(trace())
                fast_click(pointer, PARK)
                wait(lambda: MENU + "open=false" in trace()[mark:], "outside click did not dismiss")
                wait(lambda: probe.read(PHOTO_ROI) == closed, "dismissed panel still rendered")

            def confirm(values, *, pending=False, failed=False, writable=True, offset=0):
                target = (*values, pending, failed, writable)
                wait(lambda: target in parse_states(trace()[offset:]), f"confirmed control state {target} absent")

            def no_intents_since(mark):
                assert not parse_intents(trace()[mark:]), trace()[mark:]

            def operation(before, after, kind, value, activate, *, failed=False):
                mark = len(trace())
                activate()
                confirm(before, pending=True, offset=mark)
                confirm(after, failed=failed, offset=mark)
                asserted = parse_intents(trace()[mark:])
                assert asserted == [(kind, value)], (asserted, trace()[mark:])

            open_panel()
            initial = INITIAL
            if case == "unavailable":
                initial = (None, False, None, 55)
            if case != "default":
                confirm(initial, writable=case != "readonly")
            # The worker trace precedes GPU submission. Capture settled
            # confirmed UI after parking the pointer outside the tiles.
            pointer.move(*PARK)
            evidence(output, "opened")

            if case in ("readonly", "default"):
                panel = probe.read(ALL_CONTROLS)
                mark = len(trace())
                for point in (WIFI, BT, (780, DISPLAY_Y), (890, VOLUME_Y)):
                    fast_click(pointer, point)
                    time.sleep(.1)
                pointer.move(*PARK)
                no_intents_since(mark)
                assert "control slider begin" not in trace()[mark:]
                assert probe.read(ALL_CONTROLS) == panel, "read-only controls changed visible state"
                expected_values = (None, None, None, None) if case == "default" else initial
                assert all(s == (*expected_values, False, False, False)
                           for s in parse_states(trace()[mark:]))
                close_panel()
                no_intents_since(mark)

            elif case == "unavailable":
                unavailable_wifi = probe.read(RADIO_ROI["wifi"])
                unavailable_display = probe.read(SLIDER_ROI["brightness"])
                mark = len(trace())
                for point in (WIFI, (800, DISPLAY_Y)):
                    fast_click(pointer, point)
                    time.sleep(.15)
                no_intents_since(mark)
                assert "control slider begin" not in trace()[mark:]
                assert probe.read(RADIO_ROI["wifi"]) == unavailable_wifi
                assert probe.read(SLIDER_ROI["brightness"]) == unavailable_display
                operation(initial, (None, True, None, 55), "bluetooth", True,
                          lambda: fast_click(pointer, BT))
                evidence(output, "available-peer-still-works")

            elif case == "error":
                radio_before = probe.read(RADIO_ROI["wifi"])
                details = (739, 42, 87, 38)
                tile_before = probe.read(details)
                mark = len(trace())
                fast_click(pointer, WIFI)
                confirm(initial, pending=True, offset=mark)
                pending_pixels = wait(
                    lambda: f if (f := probe.read(details)) != tile_before else None,
                    "pending write did not paint status near Wi-Fi",
                )
                assert parse_states(trace()[mark:])[-1][4], "animation outlasted fake pending state"
                # While the first command is in flight, one click on a
                # different control cannot queue a second machine mutation.
                fast_click(pointer, BT)
                evidence(output, "real-pending")
                confirm(initial, failed=True, offset=mark)
                wait(lambda: probe.read(details) not in (tile_before, pending_pixels),
                     "worker failure did not replace pending status near Wi-Fi")
                # Confirm the radio has not visually flipped to its requested OFF.
                assert probe.read(RADIO_ROI["wifi"]) == radio_before
                assert parse_intents(trace()[mark:]) == [("wifi", False)]
                evidence(output, "actual-worker-error")

            else:
                wifi_before = probe.read(RADIO_ROI["wifi"])
                bt_before = probe.read(RADIO_ROI["bluetooth"])
                mark = len(trace())
                pointer.move(*WIFI)
                pointer.button(1)
                try:
                    pointer.move(*BT)
                finally:
                    pointer.button(0)
                no_intents_since(mark)
                off = (False, False, 72, 55)
                both = (False, True, 72, 55)
                operation(initial, off, "wifi", False, lambda: fast_click(pointer, WIFI))
                wait(lambda: probe.read(RADIO_ROI["wifi"]) != wifi_before, "confirmed Wi-Fi OFF did not paint")
                operation(off, both, "bluetooth", True, lambda: fast_click(pointer, BT))
                wait(lambda: probe.read(RADIO_ROI["bluetooth"]) != bt_before, "confirmed Bluetooth ON did not paint")
                evidence(output, "radios-confirmed")

                def slider(before, kind, y, target_x):
                    i = 2 if kind == "brightness" else 3
                    final = pct(target_x)
                    next_values = list(before)
                    next_values[i] = final
                    rail = probe.read(SLIDER_ROI[kind])
                    mark = len(trace())
                    initial_x = RAIL_MIN + round((RAIL_MAX - RAIL_MIN) * before[i] / 100)
                    pointer.move(initial_x, y)
                    pointer.button(1)
                    intermediate = list(before)
                    intermediate[i] = max(5 if kind == "brightness" else 0, pct(762))
                    try:
                        pointer.move(762, y)
                        wait(lambda: probe.read(SLIDER_ROI[kind]) != rail,
                             f"{kind} did not paint local drag preview")
                        wait(lambda: any(s[:4] == tuple(intermediate) for s in parse_states(trace()[mark:])),
                             f"{kind} intermediate readback was not confirmed while held")
                        pointer.move(target_x, y)
                    finally:
                        pointer.button(0)
                    confirm(tuple(next_values), offset=mark)
                    wait(lambda: f"control slider end kind={kind} confirmed=true" in trace()[mark:],
                         f"{kind} final live lease not confirmed")
                    events = re.findall(r"control slider step kind=(\w+) value=(\d+) actual=(\d+)",trace()[mark:])
                    assert events and all(k == kind for k, _, _ in events) and int(events[-1][2]) == final, events
                    return tuple(next_values)

                bright = slider(both, "brightness", DISPLAY_Y, 885)
                adjusted = slider(bright, "volume", VOLUME_Y, 775)
                evidence(output, "sliders-confirmed")

                mark = len(trace())
                pointer.move(RAIL_MIN + round((RAIL_MAX - RAIL_MIN) * adjusted[2] / 100), DISPLAY_Y)
                pointer.button(1)
                try:
                    pointer.move(904, DISPLAY_Y)
                    pointer.key("Escape")
                finally:
                    pointer.button(0)
                wait(lambda: "control slider cancel kind=brightness" in trace()[mark:],
                     "closing CC with active lease did not cancel")
                no_intents_since(mark)
                if MENU + "open=false" not in trace()[mark:]:
                    close_panel()
                mark = len(trace())
                # A standalone wallpaper click while hidden cannot route a
                # new pointer event to the former slider.
                fast_click(pointer, (851, VOLUME_Y))
                time.sleep(.2)
                no_intents_since(mark)
                assert "control slider begin" not in trace()[mark:]
                assert parse_intents(trace()) == [("wifi", False), ("bluetooth", True)], parse_intents(trace())

            print(f"PASS {theme}/{case}: inputs gated, confirmed worker state and native pixels", flush=True)
            proc.terminate()
            assert proc.wait(timeout=5) == 0 and not sock.parent.exists()
        finally:
            if pointer:
                pointer.close()
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)
            if output:
                (output / "native.log").write_text(log.read_text())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--theme", choices=("light", "dark"), action="append")
    parser.add_argument("--case", choices=CASES, action="append")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    assert os.environ.get("VEYRA_TEST_XVFB") == "1" and os.environ.get("DISPLAY"), \
        "only run on a private 1000×670 Xvfb with a synthetic worker"
    for theme in args.theme or ("light", "dark"):
        for case in args.case or CASES:
            output = args.out / theme / case if args.out else None
            if output:
                output.mkdir(parents=True, exist_ok=False)
            with tempfile.TemporaryDirectory(prefix="veyra-control-live-") as directory:
                exercise(Path(directory), theme, case, output)


if __name__ == "__main__":
    main()
