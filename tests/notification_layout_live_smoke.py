#!/usr/bin/env python3
"""Live layout acceptance: private D-Bus, synthetic fixtures, real Xvfb pixels."""

import argparse
from contextlib import ExitStack
import ctypes as c
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

from file_menu_smoke import ROOT, prepare
from nested_smoke import Pointer
from notes_smoke import chord, keys
from notification_banner_smoke import snapshot_if_requested
from notification_icons_live_smoke import configure_fixture, Sender
from notification_live_smoke import (
    ANCHOR, AVAILABLE, BANNER, CENTER, HISTORY, MEDIA, Peer, compositor, private_bus,
)
from notification_motion_smoke import FrameProbe, fast_click
from settings_smoke import read_screen
from window_state_smoke import wait_for

PARK = (528, 469)
CENTER_PRESENT = (665, 210, 304, 48)
CARD = (652, 70, 330, 67)
CARD_HEADER = (812, 77, 118, 20)
CARD_TITLE = (704, 75, 109, 22)
CARD_COPY = (704, 98, 247, 31)
BANNER_COPY = (703, 71, 257, 22)
BANNER_HEADER = (704, 48, 257, 23)
RELATIVE_TIME = (935, 73, 39, 17)
MAIN_CARD = (780, 108)
CLEAR_CARD = (659, 77)
OPEN_DETAIL = (970, 87)
BACK_DETAIL = (664, 55)
CLEAR_GROUP = (872, 86)
COLLAPSE_GROUP = (938, 86)
CLEAR_ALL = (970, 53)
SOURCE = "Fixture QA Atlas"
SUBMISSION = "Claimed Different Sender"
CANONICAL_ID = "org.veyra.QaCanonical"
FOCUS_NOTE = "notification layout retained focus"
TEXT_TITLE = "Практическая проверка"
TEXT_BODY = "Текст уведомления не содержит имени источника."
LONG_TITLE = "Уточнение планировки рабочего стола и Центра уведомлений с очень длинным заголовком"
LONG_BODY = (
    "Первая часть длинного уведомления показывает читаемый перенос текста. "
    "Вторая часть доступна в подробностях, не перекрывая время и элементы управления. "
    "Третья часть содержит дополнительные сведения для проверки прокрутки. "
    "Четвёртая часть проверяет свежий отрисованный кадр и полную модель текста. "
    "Последняя часть не должна исчезать при компактном размере окна. "
    "Здесь заканчивается тестовый текст."
)


def compact_window(pointer, width=390, height=670):
    """Resize the actual nested X11 window, not the screenshot or test fixture definition."""
    focus = c.c_ulong()
    revert = c.c_int()
    pointer.lib.XGetInputFocus.argtypes = [c.c_void_p, c.POINTER(c.c_ulong), c.POINTER(c.c_int)]
    pointer.lib.XResizeWindow.argtypes = [c.c_void_p, c.c_ulong, c.c_uint, c.c_uint]
    pointer.lib.XGetInputFocus(pointer.d, c.byref(focus), c.byref(revert))
    assert focus.value > 1
    pointer.lib.XResizeWindow(pointer.d, focus, width, height)
    pointer.lib.XFlush(pointer.d)


def wheel(p, button, ticks=1):
    for _ in range(ticks):
        p.test.XTestFakeButtonEvent(p.d, button, 1, 0)
        p.test.XTestFakeButtonEvent(p.d, button, 0, 0)
    p.lib.XFlush(p.d)


def native_capture(out, name, width=1000):
    if not out:
        return
    frame = read_screen(draw_mouse=False)
    if width == 1000:
        snapshot_if_requested(out, name, frame)
        return
    # Capture the resized window from physical framebuffer x=0..width;
    # no raster resampling or scaling.
    rows = b"".join(frame[3000*y:3000*y+3*width] for y in range(670))
    subprocess.run([
        "ffmpeg", "-nostdin", "-v", "error", "-f", "rawvideo", "-video_size", f"{width}x670",
        "-pixel_format", "rgb24", "-i", "pipe:0", "-frames:v", "1", "-threads", "1",
        str(out / f"{name}.png"),
    ], input=rows, check=True, timeout=10)


class LayoutTest:
    def __init__(self, proc, log, ptr, output):
        self.proc, self.log, self.pointer, self.out = proc, log, ptr, output
        ptr.focus_outer()
        ptr.move(*PARK)
        self.pixels = FrameProbe(ptr)
        self.closed = self.pixels.read(CENTER_PRESENT)
        self.closed_banner = self.pixels.read(BANNER_HEADER)
        self.width = 1000

    def trace(self):
        return self.log.read_text()

    def wait(self, condition, complaint, timeout=8):
        return wait_for(self.proc, self.log, condition, complaint, timeout=timeout)

    def marker(self, token, after=0):
        self.wait(lambda: token in self.trace()[after:], f"missing {token!r}")

    def latest_anchor(self):
        return tuple(map(int, ANCHOR.findall(self.trace())[-1]))

    def panel(self, opened, click=None):
        mark = len(self.trace())
        if click is None:
            if opened:
                fast_click(self.pointer, self.latest_anchor())
            else:
                self.pointer.key("Escape")
        else:
            click()
        self.marker(CENTER + str(opened).lower(), mark)
        if self.width == 1000:
            self.wait(lambda: (self.pixels.read(CENTER_PRESENT) != self.closed) == opened,
                      "Center did not paint or restore its previous backdrop")
        self.settle()

    def action(self, xy, name):
        mark = len(self.trace())
        self.pointer.click(*xy)
        self.marker(MEDIA + name, mark)
        self.settle()

    def history(self, count, groups, dnd=False):
        target = (str(count), str(groups), str(dnd).lower())
        self.wait(lambda: bool(HISTORY.findall(self.trace())) and HISTORY.findall(self.trace())[-1] == target,
                  f"live history did not become {target!r}")
        self.settle()

    def reason(self, peer, nid, reason):
        self.wait(lambda: (nid, reason) in peer.reasons(), f"notification {nid} lacked reason {reason}")

    def banner(self, ident, after=0):
        self.marker(f"{BANNER}id={ident}\n", after)
        if self.width == 1000:
            self.wait(lambda: self.pixels.read(BANNER_HEADER) != self.closed_banner,
                      "real banner was logged but did not paint")
        self.settle()

    def snap(self, name):
        native_capture(self.out, name, self.width)

    def settle(self):
        time.sleep(.18)


def canonical_and_source(t, peer, sender):
    assert t.width == 1000
    # Generic icon in both cases. The first source is resolved from trusted
    # .desktop Name= despite a different notification-supplied app label;
    # the second source is the identical expected label from an unverified peer.
    mark = len(t.trace())
    verified = sender.request(op="notify", desktop=CANONICAL_ID, application=SUBMISSION,
                              title=TEXT_TITLE, body=TEXT_BODY)
    t.banner(verified, mark)
    known_banner_header = t.pixels.read(BANNER_HEADER)
    known_banner_body = t.pixels.read(BANNER_COPY)
    t.snap("canonical-banner")
    t.panel(True)
    t.history(1, 1)
    known_header = t.pixels.read(CARD_HEADER)
    known_body = t.pixels.read(CARD_COPY)
    known_title = t.pixels.read(CARD_TITLE)
    t.snap("canonical-card")
    sender.request(op="close", id=verified)
    t.history(0, 0)
    t.panel(False)

    mark = len(t.trace())
    unknown = peer.notification(TEXT_TITLE, TEXT_BODY, application=SOURCE)
    t.banner(unknown, mark)
    t.snap("unverified-matching-source-banner")
    assert t.pixels.read(BANNER_HEADER) == known_banner_header, "trusted desktop Name not selected in banner"
    assert t.pixels.read(BANNER_COPY) == known_banner_body
    t.panel(True)
    t.history(1, 1)
    assert t.pixels.read(CARD_HEADER) == known_header, "trusted desktop Name not selected in Center"
    assert t.pixels.read(CARD_COPY) == known_body
    assert peer.notification(TEXT_TITLE, TEXT_BODY, application=SUBMISSION, replace=unknown) == unknown
    t.wait(lambda: t.pixels.read(CARD_HEADER) != known_header,
           "fallback real source did not appear in its separate metadata row")
    assert t.pixels.read(CARD_COPY) == known_body and t.pixels.read(CARD_TITLE) == known_title, (
        "changing source altered ordinary title/body pixels"
    )
    t.snap("submitted-source-card")
    t.panel(False)

    mark = len(t.trace())
    assert peer.notification(TEXT_TITLE, TEXT_BODY, application=SUBMISSION, replace=unknown) == unknown
    t.banner(unknown, mark)
    assert t.pixels.read(BANNER_HEADER) != known_banner_header, "unknown sender fallback source was not visible"
    assert t.pixels.read(BANNER_COPY) == known_banner_body, "source duplicated into banner body"
    t.snap("submitted-source-banner")
    peer.close_notification(unknown)
    t.reason(peer, unknown, 3)
    t.history(0, 0)


def grouped_detail_focus(t, peer):
    t.panel(True)
    unrelated = peer.notification("Отдельное уведомление", "Не очищается вместе с чужой группой.", application="QA Почта")
    first = peer.notification("Короткий текст", "Уведомление в группе.", application="QA Сообщения")
    second = peer.notification(LONG_TITLE, LONG_BODY, application="QA Сообщения")
    t.history(3, 2)
    collapsed = t.pixels.read(CARD)
    t.snap("group-collapsed")
    t.action(MAIN_CARD, "expand")
    assert t.pixels.read(CARD) != collapsed
    t.snap("group-expanded")
    t.action(COLLAPSE_GROUP, "collapse")
    t.pointer.move(*PARK)
    t.wait(lambda: t.pixels.read(CARD) == collapsed, "group did not fold back to the same pixels")
    t.action(MAIN_CARD, "expand")
    t.action(CLEAR_GROUP, "clear-group")
    t.reason(peer, first, 2)
    t.reason(peer, second, 2)
    assert not any(nid == unrelated for nid,_ in peer.reasons()), "group clear touched another source"
    t.history(1, 1)
    t.snap("group-cleared-only")
    t.action(CLEAR_ALL, "clear-all")
    t.reason(peer, unrelated, 2)
    t.history(0, 0)

    long = peer.notification(LONG_TITLE, LONG_BODY, application=SOURCE)
    t.history(1, 1)
    before = t.pixels.read(CARD)
    t.snap("long-card")
    t.action(OPEN_DETAIL, "detail-open")
    assert t.pixels.read(CARD) != before, "detail action did not render a reading view"
    t.snap("long-detail")
    t.action(BACK_DETAIL, "detail-close")
    t.pointer.move(*PARK)
    t.wait(lambda: t.pixels.read(CARD) == before, "detail back did not restore card layout")
    t.pointer.move(706, 89)
    t.settle()
    hover_icon = (649, 67, 22, 22)
    hovered = t.pixels.read(hover_icon)
    t.pointer.move(*PARK)
    t.wait(lambda: t.pixels.read(hover_icon) != hovered, "card hover did not reveal a dismiss button")
    t.pointer.move(706, 89)
    t.snap("hover-dismiss")
    t.action(CLEAR_CARD, "dismiss")
    t.reason(peer, long, 2)
    t.history(0, 0)
    t.panel(False)

    opening = len(t.trace())
    fast_click(t.pointer, (500,635))
    t.marker("dock launch local.veyra.Notes pid=", opening)
    t.marker("client surface mapped 475x340", opening)
    t.pointer.click(225,167)
    chord(t.pointer,"a")
    keys(t.pointer, FOCUS_NOTE)
    chord(t.pointer, "s")
    return opening


def compact_and_focus(t, peer, stage, notes_start):
    note = stage / "data" / "veyra" / "notes" / "note.txt"
    t.wait(lambda: note.is_file() and note.read_text() == FOCUS_NOTE, "Notes fixture not saved")
    mark = len(t.trace())
    nid = peer.notification("Фоновое сообщение", "Проверка ввода в Заметках.", application=SOURCE)
    t.banner(nid, mark)
    keys(t.pointer, "x")
    chord(t.pointer, "s")
    t.wait(lambda: note.read_text() == FOCUS_NOTE + "x", "real notification stole keyboard focus")
    peer.close_notification(nid)
    t.reason(peer, nid, 3)
    t.history(0, 0)
    assert "desktop child exit" not in t.trace()[notes_start:]
    # The focus check is complete. Close only the temporary Notes client
    # before the visual layout specimen so the native sample is comparable
    # without another application's title underneath the translucent header.
    done=len(t.trace())
    t.pointer.click(49,60)
    t.marker("desktop child exit pid=", done)
    assert note.read_text() == FOCUS_NOTE + "x"

    compact_window(t.pointer)
    t.wait(lambda: t.latest_anchor()[0] < 390, "actual host window did not resize to 390px")
    t.width = 390
    t.pointer.move(85, 575)
    t.panel(True)
    compact = peer.notification(LONG_TITLE, LONG_BODY, application=SOURCE)
    t.history(1, 1)
    t.snap("compact-long-card")
    # 390 logical px uses right inset 6 versus 12 on the desktop. Geometry
    # for the card's right-aligned detail button follows right edge, not
    # assumptions from a rescaled screenshot.
    compact_card = (52,70,325,69)
    folded = t.pixels.read(compact_card)
    t.action((366,87), "detail-open")
    assert t.pixels.read(compact_card) != folded, "compact detail was clipped or never drawn"
    t.snap("compact-long-detail")
    t.action((60,55), "detail-close")
    t.pointer.move(63,88)
    t.snap("compact-dismiss-hover")
    t.action((55,77), "dismiss")
    t.reason(peer, compact, 2)
    t.history(0, 0)
    t.panel(False)


def reference_capture(t, peer):
    if not t.out:
        return
    assert t.width==1000
    t.pointer.move(*PARK)
    t.snap("native-v41-base")
    t.panel(True)
    for app, title, body in (
        ("Почта", "Недельная сводка", "Итоги недели от команды Astra."),
        ("Сообщения", "Лена", "Скинула референсы для светлой темы."),
        ("Сообщения", "Артём", "Новый вариант обоев лежит в общей папке."),
        ("Сообщения", "Лена", "Добавила правки к макету."),
    ):
        peer.notification(title, body, application=app)
    peer.notification("Разбор дизайна", "Сегодня, 16:30",
                      application="Календарь", hints="{'urgency': <byte 0x02>}")
    t.history(5, 3)
    t.snap("native-v41-collapsed")
    t.action((780,179), "expand")
    t.pointer.move(*PARK)
    t.snap("native-v41-expanded")
    t.panel(False)
    mark=len(t.trace())
    b=peer.notification("Демо AstraOS", "Так выглядит новое уведомление.", application="Сообщения")
    t.banner(b,mark)
    t.snap("native-v41-banner")
    t.panel(True)
    t.action((970,133), "clear-all")
    t.history(0,0)
    t.panel(False)


def check_relative_live(t, peer):
    started = time.monotonic()
    peer.notification("Метки времени", "Одна запись остаётся неподвижной.", application=SOURCE)
    t.history(1, 1)
    t.panel(True)
    t.snap("relative-fresh")
    initial = t.pixels.read(RELATIVE_TIME)
    copy = t.pixels.read(CARD_COPY)
    offset = len(t.trace())
    t.wait(lambda: "desktop notifications relative labels updated" in t.trace()[offset:]
           and t.pixels.read(RELATIVE_TIME) != initial,
           "elapsed-minute label did not update in presented pixels", timeout=64)
    elapsed = time.monotonic() - started
    assert 58 < elapsed < 65, f"age changed at wrong monotonic offset: {elapsed:.2f}s"
    assert t.pixels.read(CARD_COPY) == copy, "minute label update disturbed card copy"
    t.snap("relative-one-minute")
    print(f"Elapsed labels visibly updated after {elapsed:.2f}s on real private session", flush=True)


def scenario(stage, theme, output, relative_only):
    shell_env = prepare(stage,theme)
    shell_env.update(
        VEYRA_TEST_XVFB="1", VEYRA_REDUCE_MOTION="1", VEYRA_DESKTOP_TRACE="1",
        GIO_USE_VFS="local",
        XDG_DATA_DIRS=str(stage / "no-shared-apps"),
        XDG_CONFIG_DIRS=str(stage / "no-shared-config"),
    )
    if output:
        output.mkdir(parents=True)
    try:
        with ExitStack() as stack:
            if not relative_only:
                fixture = Path(stack.enter_context(
                    tempfile.TemporaryDirectory(prefix="veyra-notify-icons.",dir="/tmp"),
                ))
                sender_exe, _ = configure_fixture(fixture, stage)
                (fixture/"applications"/f"{CANONICAL_ID}.desktop").write_text(
                    f"[Desktop Entry]\nType=Application\nName={SOURCE}\nExec={sender_exe}\nTerminal=false\n",
                )
                shell_env["VEYRA_NOTIFICATION_ICON_TEST_ROOT"] = str(fixture)
            address, env = stack.enter_context(private_bus(stage,shell_env))
            peer = stack.enter_context(Peer(address))
            if not relative_only:
                sender = stack.enter_context(Sender(sender_exe,env,stage))
            proc, log = stack.enter_context(compositor(stage,env))
            pointer = Pointer()
            stack.callback(pointer.close)
            t=LayoutTest(proc,log,pointer,output)
            t.marker(AVAILABLE+"true")
            if relative_only:
                check_relative_live(t,peer)
            else:
                canonical_and_source(t,peer,sender)
                reference_capture(t,peer)
                notes_start=grouped_detail_focus(t,peer)
                compact_and_focus(t,peer,stage,notes_start)
            for payload in (SOURCE, SUBMISSION, LONG_TITLE, TEXT_BODY, FOCUS_NOTE):
                assert payload not in t.trace(), "user-facing source or body leaked to diagnostic log"
    finally:
        if output:
            for name in ("native.log","dbus.log","test-sender.log"):
                if (stage/name).is_file():
                    (output/name).write_text((stage/name).read_text())


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--theme",action="append",choices=("light","dark"))
    parser.add_argument("--out",type=Path)
    parser.add_argument("--relative-only",action="store_true",help="wait for one real monotonic minute")
    args=parser.parse_args()
    auth=Path(os.environ.get("XAUTHORITY",""))
    assert os.environ.get("VEYRA_TEST_XVFB")=="1" and (
        auth.is_file() and auth.parent.name.startswith("xvfb-run.")
    ), "run only in a private, authenticated Xvfb"
    for theme in args.theme or ("light","dark"):
        output=args.out/theme if args.out else None
        with tempfile.TemporaryDirectory(prefix="veyra-notify-layout-") as temp:
            scenario(Path(temp),theme,output,args.relative_only)
        label="real relative minute transition" if args.relative_only else (
            "canonical source, no body duplication, group/dismiss/detail, compact wrap and Notes focus"
        )
        print(f"PASS: {theme}: {label}",flush=True)


if __name__=="__main__":
    main()
