#!/usr/bin/env python3
"""Black-box Notification Center: private D-Bus + private Xvfb, no host session."""

import argparse
from contextlib import ExitStack, contextmanager
import ctypes as c
from html import escape as escape_xml
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import tempfile
import time

from desktop_smoke import wait_log
from file_menu_smoke import ROOT, prepare
from nested_smoke import Pointer, live
from notes_smoke import chord, keys
from notification_banner_smoke import snapshot_if_requested
from notification_motion_smoke import FrameProbe, fast_click
from settings_smoke import read_screen
from window_state_smoke import wait_for

BUS_NAME = "org.freedesktop.Notifications"
BUS_PATH = "/org/freedesktop/Notifications"
DBUS = "org.freedesktop.DBus"
DBUS_PATH = "/org/freedesktop/DBus"
ANCHOR = re.compile(r"desktop notifications anchor (\d+),(\d+)")
CONTROL_ANCHOR = re.compile(r"desktop control anchor (\d+),(\d+)")
CENTER = "desktop notifications menu open="
BANNER = "desktop notification banner "
MEDIA = "desktop notifications action "
HISTORY = re.compile(r"desktop notifications history count=(\d+) groups=(\d+) dnd=(true|false)")
AVAILABLE = "desktop notifications service available="
BANNER_ROI = (665, 55, 306, 39)
PANEL_ROI = (650, 40, 330, 265)
GROUP_ROI = (652, 70, 330, 65)
CENTER_PRESENT_ROI = (665, 209, 304, 48)
FAR_ROI = (280, 245, 280, 130)
PARK, DND, CLEAR = (534, 470), (941, 53), (970, 53)
FOLD, UNFOLD = (938, 86), (797, 102)
BANNER_CENTER, BANNER_DISMISS, BANNER_HOVER = (795, 73), (659, 49), (711, 71)
NOTES_DOCK = (500, 635)
NOTE = "notification keyboard focus"


class GError(c.Structure):
    _fields_ = [("domain", c.c_uint32), ("code", c.c_int), ("message", c.c_char_p)]


# Only the small public GIO C API used here; no third-party Python module
# or per-command process is required to keep the authenticated sender alive.
VOID, STR, UINT, INT = c.c_void_p, c.c_char_p, c.c_uint32, c.c_int
ERROR = c.POINTER(c.POINTER(GError))
CALLBACK = c.CFUNCTYPE(None, VOID, STR, STR, STR, STR, VOID, VOID)
GIO = c.CDLL("libgio-2.0.so.0")
GLIB = c.CDLL("libglib-2.0.so.0")
GOBJECT = c.CDLL("libgobject-2.0.so.0")


def bind(lib, name, result, *args):
    method = getattr(lib, name)
    method.restype, method.argtypes = result, args
    return method


conn_open = bind(GIO, "g_dbus_connection_new_for_address_sync", VOID, STR, UINT, VOID, VOID, ERROR)
conn_name = bind(GIO, "g_dbus_connection_get_unique_name", STR, VOID)
conn_call = bind(GIO, "g_dbus_connection_call_sync", VOID, VOID, STR, STR, STR, STR, VOID, VOID, UINT, INT,
                 VOID, ERROR)
conn_close = bind(GIO, "g_dbus_connection_close_sync", INT, VOID, VOID, ERROR)
subscribe = bind(GIO, "g_dbus_connection_signal_subscribe", UINT, VOID, STR, STR, STR, STR, STR, UINT,
                 CALLBACK, VOID, VOID)
unsubscribe = bind(GIO, "g_dbus_connection_signal_unsubscribe", None, VOID, UINT)
parse = bind(GLIB, "g_variant_parse", VOID, VOID, STR, VOID, VOID, ERROR)
variant_print = bind(GLIB, "g_variant_print", VOID, VOID, INT)
variant_unref = bind(GLIB, "g_variant_unref", None, VOID)
g_free = bind(GLIB, "g_free", None, VOID)
error_free = bind(GLIB, "g_error_free", None, c.POINTER(GError))
context_iteration = bind(GLIB, "g_main_context_iteration", INT, VOID, INT)
obj_unref = bind(GOBJECT, "g_object_unref", None, VOID)


def text_variant(variant):
    raw = variant_print(variant, True)
    try:
        return c.string_at(raw).decode()
    finally:
        g_free(raw)


def glib_result(value, error):
    if not value:
        msg = error.contents.message.decode() if error else "unknown GLib error"
        if error:
            error_free(error)
        raise RuntimeError(msg)
    assert not error
    return value


def uint_tuple(value):
    return tuple(map(int, re.findall(r"uint32 (\d+)", value)))


def gv_str(text):
    return json.dumps(text, ensure_ascii=False)


class Peer:
    def __init__(self, private_address):
        # Explicit named socket only: no session bus cache, autolaunch or fallback.
        error = c.POINTER(GError)()
        self.connection = glib_result(
            conn_open(private_address.encode(), 1 | 8, None, None, c.byref(error)), error,
        )
        self.unique = conn_name(self.connection).decode()
        self.signals = []

        @CALLBACK
        def on_signal(_conn, _sender, _path, _iface, name, payload, _data):
            self.signals.append((name.decode(), text_variant(payload)))

        self.callback = on_signal
        self.subscription = subscribe(self.connection, None, BUS_NAME.encode(), None, BUS_PATH.encode(),
                                      None, 0, self.callback, None, None)

    def pump(self):
        while context_iteration(None, False):
            pass

    def __enter__(self):
        return self

    def __exit__(self, *_exc):
        unsubscribe(self.connection, self.subscription)
        error = c.POINTER(GError)()
        glib_result(conn_close(self.connection, None, c.byref(error)), error)
        obj_unref(self.connection)
        self.pump()

    def call(self, method, params="()", *, address=BUS_NAME, path=BUS_PATH, iface=BUS_NAME):
        error = c.POINTER(GError)()
        value = glib_result(parse(None, params.encode(), None, None, c.byref(error)), error)
        try:
            # GVariant from parse has a strong full reference; call does
            # not take ownership unless the supplied ref is floating.
            reply = glib_result(conn_call(
                self.connection, address.encode(), path.encode(), iface.encode(), method.encode(),
                value, None, 1, 4500, None, c.byref(error),
            ), error)
            try:
                return text_variant(reply)
            finally:
                variant_unref(reply)
        finally:
            variant_unref(value)

    def bus(self, method, params="()"):
        return self.call(method, params, address=DBUS, path=DBUS_PATH, iface=DBUS)

    def has_name(self):
        return self.bus("NameHasOwner", f"({gv_str(BUS_NAME)},)") == "(true,)"

    def notification(self, title, body="", *, application="Veyra QA Source", replace=0,
                     timeout=0, icon="", actions=(), hints="{}"):
        a, i, t, b = map(gv_str, (application, icon, title, body))
        act = "[" + ", ".join(map(gv_str, actions)) + "]"
        result = self.call("Notify", f"({a}, uint32 {replace}, {i}, {t}, {b}, @as {act}, "
                           f"@a{{sv}} {hints}, int32 {timeout})")
        (notification_id,) = uint_tuple(result)
        assert notification_id > 0
        return notification_id

    def close_notification(self, notification_id):
        return self.call("CloseNotification", f"(uint32 {notification_id},)")

    def reasons(self):
        self.pump()
        return [uint_tuple(value) for kind, value in self.signals if kind == "NotificationClosed"]


@contextmanager
def private_bus(stage, shell_env):
    with tempfile.TemporaryDirectory(prefix="veyra-notify.", dir="/tmp") as name:
        bus_dir = Path(name)
        assert bus_dir.stat().st_mode & 0o777 == 0o700
        address = f"unix:path={bus_dir / 'bus'}"
        bus_env = {k: v for k, v in shell_env.items() if not k.startswith("DBUS_")}
        config = stage / "private-bus.conf"
        # No service activation directories or includes. Nothing in this
        # bus can launch installed desktop programs.
        config.write_text(f"""<!DOCTYPE busconfig PUBLIC
 "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type><listen>{escape_xml(address)}</listen><auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/><allow receive_sender="*" eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>""")
        with (stage / "dbus.log").open("w+") as log:
            daemon = subprocess.Popen(
                ["/usr/bin/dbus-daemon", "--nofork", "--nopidfile", f"--config-file={config}",
                 f"--address={address}"],
                cwd=stage, env=bus_env, stdin=subprocess.DEVNULL, stdout=log, stderr=log,
            )
            try:
                end = time.monotonic() + 5
                while not (bus_dir / "bus").is_socket():
                    if daemon.poll() is not None or time.monotonic() > end:
                        raise RuntimeError((stage / "dbus.log").read_text())
                    time.sleep(.01)
                yield address, {
                    **bus_env, "VEYRA_NOTIFICATIONS": "isolated", "VEYRA_NOTIFICATION_BUS_DIR": str(bus_dir),
                    "DBUS_SESSION_BUS_ADDRESS": address, "DBUS_SYSTEM_BUS_ADDRESS": f"unix:path={stage/'no-system'}",
                }
            finally:
                daemon.terminate()
                daemon.wait(timeout=5)


@contextmanager
def compositor(stage, env, label="native"):
    log = stage / f"{label}.log"
    with log.open("w") as output:
        proc = subprocess.Popen(
            [ROOT / "target/debug/veyra-compositor", "--desktop"], cwd=ROOT, env=env,
            stdout=output, stderr=output, text=True, stdin=subprocess.DEVNULL,
        )
        sock = None
        try:
            # Cold software-Mesa compilation can outlast wait_log's four
            # seconds. Wait for an actual presented frame, never a fixed nap.
            wait_for(proc, log, lambda: "desktop frame ready 1000x670" in log.read_text(),
                     "nested desktop did not present a first frame", timeout=30)
            startup = log.read_text()
            sock = Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$", startup, re.M)[1])
            assert sock.is_socket()
            yield proc, log
        finally:
            if proc.poll() is None:
                proc.terminate()
                assert proc.wait(timeout=5) == 0
            assert sock is None or not sock.parent.exists(), "private Wayland runtime was left behind"


def check_opt_in(stage, address, env):
    with Peer(address) as holder, Peer(address) as observer:
        assert not observer.has_name()
        # Permit replacement in the holder solely to test that Veyra never
        # requests it. The owner has no app methods and exists only on this bus.
        request_name = f"({gv_str(BUS_NAME)}, uint32 5)"
        assert holder.bus("RequestName", request_name) == "(uint32 1,)"
        with compositor(stage, env, "contended") as (proc, log):
            # A failed candidate may report its exact refusal through a
            # separate service trace. Owner and no queue are the invariant.
            wait_log(proc, log, "veyra notifications private bus unavailable")
            live(proc, log)
            owner_params = f"({gv_str(BUS_NAME)},)"
            assert observer.bus("GetNameOwner", owner_params) == f"('{holder.unique}',)", log.read_text()
            assert holder.bus("ReleaseName", owner_params) == "(uint32 1,)"
            time.sleep(.30)
            assert not observer.has_name(), "Veyra queued for the occupied name"
    env_default = {k: v for k, v in env.items() if k not in ("VEYRA_NOTIFICATIONS", "VEYRA_NOTIFICATION_BUS_DIR")}
    with Peer(address) as observer, compositor(stage, env_default, "default") as (proc, log):
        time.sleep(.30)
        live(proc, log)
        assert not observer.has_name(), "default Veyra runtime claimed the private notification name"


def scenario(stage, theme, output, *, guard):
    shell_env = prepare(stage, theme)
    shell_env.update(
        VEYRA_TEST_XVFB="1", VEYRA_REDUCE_MOTION="1", VEYRA_DESKTOP_TRACE="1",
        GIO_USE_VFS="local",
        XDG_DATA_DIRS=str(stage / "empty-data-dirs"), XDG_CONFIG_DIRS=str(stage / "empty-config-dirs"),
    )
    (stage / "empty-data-dirs").mkdir()
    (stage / "empty-config-dirs").mkdir()
    if output:
        output.mkdir(parents=True)
    try:
        with private_bus(stage, shell_env) as (address, env):
            if guard:
                check_opt_in(stage, address, env)
            with ExitStack() as stack:
                peer = stack.enter_context(Peer(address))
                other = stack.enter_context(Peer(address))
                proc, log = stack.enter_context(compositor(stage, env))
                pointer = Pointer()
                stack.callback(pointer.close)
                pointer.focus_outer()
                pointer.move(*PARK)
                probe = FrameProbe(pointer)

                def trace():
                    return log.read_text()

                def wait(predicate, description, timeout=8):
                    return wait_for(proc, log, predicate, description, timeout=timeout)

                def trace_after(token, mark=0):
                    return wait(lambda: token in trace()[mark:], f"missing {token!r}")

                def snap(name):
                    if output:
                        snapshot_if_requested(output, name, read_screen(draw_mouse=False))

                def panel(opened, func=None):
                    mark = len(trace())
                    if func is None:
                        anchor = tuple(map(int, ANCHOR.findall(trace())[-1]))
                        func = lambda: fast_click(pointer, anchor)
                    func()
                    trace_after(CENTER + str(opened).lower(), mark)
                    if opened:
                        wait(lambda: probe.read(CENTER_PRESENT_ROI) != baseline_center,
                             "Center was reported open but is not presented")

                def history(n, groups, dnd=False):
                    target = (str(n), str(groups), str(dnd).lower())
                    def observed():
                        hs = HISTORY.findall(trace())
                        return bool(hs and hs[-1] == target)
                    wait(observed, f"history did not become {target!r}")

                def action(where, name):
                    mark = len(trace())
                    pointer.click(*where)
                    trace_after(MEDIA + name, mark)

                def closed_reason(notification_id, reason, client=peer):
                    wait(lambda: (notification_id, reason) in client.reasons(),
                         f"no NotificationClosed({notification_id}, {reason})")

                def open_banner(notification_id, mark=0):
                    trace_after(f"{BANNER}id={notification_id}\n", mark)
                    wait(lambda: probe.read(BANNER_ROI) != baseline_banner,
                         f"real banner {notification_id} did not paint")

                trace_after(AVAILABLE + "true")
                assert peer.has_name()
                # Exercise busctl against a literal private address as a
                # distinct real client, never using --user or the host env.
                cli = subprocess.run([
                    "/usr/bin/busctl", f"--address={address}", "--no-pager", "--timeout=4",
                    "call", BUS_NAME, BUS_PATH, BUS_NAME, "GetCapabilities",
                ], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                    timeout=6, check=True).stdout.strip()
                capability_type, capability_count, *capabilities = shlex.split(cli)
                assert capability_type == "as" and int(capability_count) == len(capabilities)
                assert set(capabilities) == {"body", "actions"}, cli
                info = peer.call("GetServerInformation")
                assert "Veyra" in info and "1.2" in info, info
                try:
                    peer.call("Notify", "('incomplete fixture arguments',)")
                except RuntimeError as invalid:
                    assert "InvalidArgs" in str(invalid), invalid
                else:
                    raise AssertionError("malformed D-Bus Notify signature was accepted")

                baseline_banner = probe.read(BANNER_ROI)
                baseline_panel = probe.read(PANEL_ROI)
                baseline_center = probe.read(CENTER_PRESENT_ROI)
                distant = probe.read(FAR_ROI)
                snap("native-base")
                panel(True)
                wait(lambda: probe.read(PANEL_ROI) != baseline_panel, "empty Center did not paint")
                snap("native-empty")
                panel(False, lambda: pointer.key("Escape"))
                wait(lambda: probe.read(PANEL_ROI) == baseline_panel, "closed Center left material")

                # One benign text payload followed by the same text plus
                # ignored image/markup metadata. Compared frozen
                # pixels must be equal if image hints do not affect renderer.
                literal_title, literal_body = "Veyra QA literal", "Literal <b>QA</b> & plain text"
                scope = "Veyra QA Source"
                first_mark = len(trace())
                first = peer.notification(literal_title, literal_body, application=scope)
                history(1, 1)
                open_banner(first, first_mark)
                time.sleep(.13)
                literal_frame = probe.read(BANNER_ROI)
                replacement_mark = len(trace())
                replaced = peer.notification(
                    literal_title + "\u202e", literal_body.replace(" & ", "   \n& "),
                    application=scope, replace=first,
                    icon="https://example.invalid/veyra-qa-icon.png",
                    hints="{'image-path': <'https://example.invalid/ignored.png'>}",
                )
                assert replaced == first, "same-sender replacement changed identity"
                trace_after(f"{BANNER}id={first}\n", replacement_mark)
                time.sleep(.22)
                history(1, 1)
                assert probe.read(BANNER_ROI) == literal_frame, "ignored image metadata changed pixels"
                snap("native-literal-banner")
                pointer.move(*BANNER_CENTER)
                pointer.button(1)
                press_mark = len(trace())
                changed = peer.notification("Veyra QA changed", "QA updated on the same ID",
                                            application=scope, replace=first)
                assert changed == first
                trace_after(f"{BANNER}id={first}\n", press_mark)
                wait(lambda: probe.read(BANNER_ROI) != literal_frame, "replacement not visibly painted")
                pointer.button(0)
                assert CENTER + "true" not in trace()[press_mark:], "stale press opened Center"
                assert BANNER + "action open-center" not in trace()[press_mark:]
                history(1, 1)
                banner_click = len(trace())
                panel(True, lambda: fast_click(pointer, BANNER_CENTER))
                trace_after(BANNER + "action open-center", banner_click)
                history(1, 1)
                peer.pump()
                assert not peer.signals, "banner activated a client action or unexpectedly closed"

                # Other authenticated D-Bus sender cannot replace or close a
                # first sender's row, even if it claims the same app name.
                try:
                    other.close_notification(first)
                except RuntimeError as foreign_close:
                    assert "InvalidArgs" in str(foreign_close), foreign_close
                else:
                    raise AssertionError("foreign sender closed another client's notification")
                history(1, 1)
                assert not peer.reasons(), "unauthenticated close affected the first sender"
                foreign = other.notification("Veyra QA second sender", "Same app label",
                                             application=scope, replace=first)
                assert foreign != first
                history(2, 2)
                other.close_notification(foreign)
                closed_reason(foreign, 3, other)
                history(1, 1)
                assert not peer.reasons(), "directed event leaked to a different sender"

                second = peer.notification("Veyra QA second message", "Same authenticated group",
                                           application=scope)
                assert second not in (first, foreign)
                history(2, 1)
                pointer.move(*PARK)
                time.sleep(.15)
                grouped = probe.read(GROUP_ROI)
                snap("native-grouped")
                action(UNFOLD, "expand")
                wait(lambda: probe.read(GROUP_ROI) != grouped, "group did not visibly expand")
                snap("native-expanded")
                action(FOLD, "collapse")
                # Collapse starts over what is now the folded card, whose
                # new hover-dismiss button should not pollute the parked
                # comparison. Keep identical pixels as the actual check.
                pointer.move(*PARK)
                wait(lambda: probe.read(GROUP_ROI) == grouped, "group did not restore folded pixels")
                assert probe.read(FAR_ROI) == distant, "Center altered far desktop"

                # A genuine short-lived client may exit immediately; its
                # notification still enters Center. No CLI contact with host.
                send = subprocess.run(
                    ["/usr/bin/notify-send", "--app-name=Veyra QA CLI", "--expire-time=0", "--print-id",
                     "Veyra QA standalone client", "Normal freedesktop sender"],
                    env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=6, check=True,
                )
                cli_id = int(send.stdout.strip())
                assert cli_id not in (first, foreign, second)
                history(3, 2)

                peer.close_notification(first)
                closed_reason(first, 3)
                history(2, 2)
                action(DND, "dnd")
                history(2, 2, True)
                panel(False, lambda: pointer.key("Escape"))
                wait(lambda: probe.read(BANNER_ROI) == baseline_banner, "DND prep left a prior banner")
                zero = len(trace())
                suppressed = peer.notification("Veyra QA while muted", "Kept in the Center",
                                               application=scope)
                history(3, 2, True)
                time.sleep(.22)
                assert BANNER + "open=true" not in trace()[zero:]
                assert probe.read(BANNER_ROI) == baseline_banner, "DND drew a banner despite suppression"
                panel(True)
                snap("native-dnd")
                action(DND, "dnd")
                history(3, 2)
                action(CLEAR, "clear-all")
                history(0, 0)
                closed_reason(second, 2)
                closed_reason(suppressed, 2)
                assert peer.reasons().count((first, 3)) == 1
                snap("native-cleared")
                panel(False, lambda: pointer.key("Escape"))
                wait(lambda: probe.read(PANEL_ROI) == baseline_panel, "empty desktop not restored")

                # Incoming toast accepts pointer input without changing the
                # active native keyboard client. Verify real saved contents.
                focus_mark = len(trace())
                fast_click(pointer, NOTES_DOCK)
                trace_after("dock launch local.veyra.Notes pid=", focus_mark)
                trace_after("client surface mapped 475x340", focus_mark)
                pointer.click(225, 167)
                chord(pointer, "a")
                keys(pointer, NOTE)
                chord(pointer, "s")
                note = stage / "data" / "veyra" / "notes" / "note.txt"
                wait(lambda: note.is_file() and note.read_text() == NOTE, "Notes fixture not saved")
                initial_mtime = note.stat().st_mtime_ns

                # A different popup defers rather than loses notifications.
                # After it closes exactly the latest deferred toast appears.
                cpoint = tuple(map(int, CONTROL_ANCHOR.findall(trace())[-1]))
                control_mark = len(trace())
                fast_click(pointer, cpoint)
                trace_after("desktop control menu open=true", control_mark)
                earlier = peer.notification("Veyra QA deferred first")
                history(1, 1)
                newest = peer.notification("Veyra QA deferred second")
                history(2, 1)
                assert BANNER + "open=true" not in trace()[control_mark:]
                pointer.key("Escape")
                trace_after("desktop control menu open=false", control_mark)
                open_banner(newest, control_mark)
                assert f"{BANNER}id={earlier}\n" not in trace()[control_mark:]
                peer.close_notification(earlier)
                peer.close_notification(newest)
                closed_reason(earlier, 3)
                closed_reason(newest, 3)
                history(0, 0)
                wait(lambda: probe.read(BANNER_ROI) == baseline_banner,
                     "closing deferred notifications left a banner")
                assert note.stat().st_mtime_ns == initial_mtime

                m = len(trace())
                user_dismissed = peer.notification("Veyra QA focus probe", "Never steals keyboard")
                history(1, 1)
                open_banner(user_dismissed, m)
                keys(pointer, "x")
                chord(pointer, "s")
                wait(lambda: note.read_text() == NOTE + "x" and note.stat().st_mtime_ns != initial_mtime,
                     "incoming banner stole keyboard focus")
                pointer.move(*BANNER_HOVER)
                trace_after(BANNER + "hover=true", m)
                clicked = len(trace())
                fast_click(pointer, BANNER_DISMISS)
                trace_after(BANNER + "action close", clicked)
                closed_reason(user_dismissed, 2)
                history(0, 0)
                assert "desktop child exit" not in trace()[focus_mark:]
                assert trace().count("dock launch local.veyra.Notes pid=") == 1

                expired = peer.notification("Veyra QA expiry", "Protocol timeout fixture", timeout=420)
                closed_reason(expired, 1)
                history(1, 1)
                panel(True)
                action(CLEAR, "clear-all")
                history(0, 0)
                assert peer.reasons().count((expired, 1)) == 1
                if output:
                    panel(False, lambda: pointer.key("Escape"))
                    wait(lambda: probe.read(PANEL_ROI) == baseline_panel,
                         "V41 capture backdrop still had overlay pixels")
                    snap("native-v41-base")
                    panel(True)
                    # Real D-Bus payloads with the local V41's sample wording.
                    # Clock/relative times, generic sender icons and new
                    # controls intentionally remain live, not browser clones.
                    messages = (
                        ("Почта", "Недельная сводка", "Итоги недели от команды Astra."),
                        ("Сообщения", "Лена", "Скинула референсы для светлой темы."),
                        ("Сообщения", "Артём", "Новый вариант обоев лежит в общей папке."),
                        ("Сообщения", "Лена", "Добавила правки к макету."),
                    )
                    for app, title, body in messages:
                        peer.notification(title, body, application=app)
                    peer.notification("Разбор дизайна", "Сегодня, 16:30",
                                      application="Календарь", hints="{'urgency': <byte 0x02>}")
                    history(5, 3)
                    pointer.move(*PARK)
                    time.sleep(.22)
                    snap("native-v41-collapsed")
                    action((780, 179), "expand")
                    pointer.move(*PARK)
                    time.sleep(.22)
                    snap("native-v41-expanded")
                    panel(False, lambda: pointer.key("Escape"))
                    reference_event = len(trace())
                    banner_id = peer.notification("Демо AstraOS", "Так выглядит новое уведомление.",
                                                  application="Сообщения")
                    open_banner(banner_id, reference_event)
                    time.sleep(.16)
                    snap("native-v41-banner")
                assert not any(n == "ActionInvoked" for n, _ in peer.signals)
                for private in (literal_title, literal_body, scope, NOTE, "example.invalid"):
                    assert private not in trace(), "notification trace leaked raw synthetic text"
    finally:
        if output:
            for name in ("native.log", "dbus.log", "contended.log", "default.log"):
                original = stage / name
                if original.exists():
                    (output / name).write_text(original.read_text())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--theme", action="append", choices=("light", "dark"))
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    auth = Path(os.environ.get("XAUTHORITY", ""))
    assert os.environ.get("VEYRA_TEST_XVFB") == "1" and (
        auth.is_file() and auth.parent.name.startswith("xvfb-run.")
    ), "run under private authenticated xvfb-run, never on the host desktop"
    assert (ROOT / "target/debug/veyra-compositor").is_file(), "build Veyra before running"
    for i, theme in enumerate(args.theme or ("light", "dark")):
        output = args.out / theme if args.out else None
        with tempfile.TemporaryDirectory(prefix=f"veyra-notify-ui-{theme}-") as tmp:
            scenario(Path(tmp), theme, output, guard=i == 0)
        print(f"PASS: {theme}: scoped Notification Center, real D-Bus replacement/signals/expiry, "
              "same-sender grouping, DND, safe text and focus, no host notification bus", flush=True)


if __name__ == "__main__":
    main()
