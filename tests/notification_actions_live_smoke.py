#!/usr/bin/env python3
"""Private D-Bus + native Xvfb action, preference and Dock badge acceptance."""

import argparse
from contextlib import ExitStack
from pathlib import Path
import json
import os
import re
import shutil
import subprocess
import tempfile
import time

from file_menu_smoke import ROOT, prepare
from nested_smoke import Pointer
from notification_banner_smoke import snapshot_if_requested
from notification_icons_live_smoke import Sender, configure_fixture, desktop
from notification_layout_live_smoke import LayoutTest
from notification_live_smoke import AVAILABLE, BANNER, CENTER, MEDIA, Peer, compositor, private_bus, uint_tuple
from notification_motion_smoke import fast_click
from settings_smoke import read_screen

VERIFIED_NOTES = "local.veyra.Notes"
APP = "Veyra QA Notification Source"
TITLE = "Заявка на подтверждение"
COPY = "Уведомление с командами."
DEFAULT_BANNER = (795, 72)
BANNER_HOVER = (810, 89)
CENTER_CARD = (789, 97)
CENTER_HOVER = (810, 108)
FULL_TRAY = (663, 103, 302, 31)
CENTER_TRAY = (663, 125, 302, 34)
BANNER_NAMED_LEFT = (792, 116)
BANNER_NAMED_RIGHT = (912, 116)
CENTER_NAMED_LEFT = (792, 138)
CENTER_NAMED_RIGHT = (912, 138)
PARK = (527, 470)
CLEAR = (970, 53)
NOTES_DOCK = (500, 635)
SETTINGS_DOCK = (545, 635)
ACTION = re.compile(r"^\(uint32 (\d+), ['\"]([A-Za-z0-9_.:/-]+)['\"]\)$")


class ActionsLayout(LayoutTest):
    # Settings sits at x30..794. These real paint probes stay to its right
    # so closing an overlay restores a comparable backdrop even while
    # the Settings window and its preferences are changing underneath.
    RIGHT_CENTER=(816,210,157,39)
    RIGHT_BANNER=(816,52,151,40)

    def __init__(self, proc, log, ptr, output):
        super().__init__(proc,log,ptr,output)
        self.closed_right=self.pixels.read(self.RIGHT_CENTER)
        self.closed_toast=self.pixels.read(self.RIGHT_BANNER)

    def panel(self, opened, click=None):
        mark=len(self.trace())
        if click is None:
            if opened:
                fast_click(self.pointer,self.latest_anchor())
            else:
                self.pointer.key("Escape")
        else:
            click()
        self.marker(CENTER+str(opened).lower(),mark)
        self.wait(lambda:(self.pixels.read(self.RIGHT_CENTER)!=self.closed_right)==opened,
                  "right-side Center pixels did not settle")
        self.settle()

    def banner(self,ident,after=0):
        self.marker(f"{BANNER}id={ident}\n",after)
        self.wait(lambda:self.pixels.read(self.RIGHT_BANNER)!=self.closed_toast,
                  "actual banner pixels absent on the right")
        self.settle()

def dedicated_sender(root, stage):
    configure_fixture(root, stage)  # creates safe fixture ancestry and a known PNG
    executable = root/"bin/veyra-notes"
    shutil.copyfile(Path(__import__("sys").executable).resolve(strict=True), executable)
    executable.chmod(0o700)
    (root/"applications"/f"{VERIFIED_NOTES}.desktop").write_text(
        desktop("Заметки QA", executable, "veyra-qa-gem-a"),
    )
    return executable


def signals(peer):
    if isinstance(peer, Peer):
        peer.pump()
        return peer.signals
    return peer.request(op="signals")


def received_actions(peer):
    rows = []
    for name, body in signals(peer):
        if name == "ActionInvoked":
            parsed = ACTION.fullmatch(body)
            assert parsed is not None, body
            rows.append((int(parsed[1]), parsed[2]))
    return rows


def received_close(peer):
    return [uint_tuple(body) for name,body in signals(peer) if name=="NotificationClosed"]


def notify(peer, *, title=TITLE, body=COPY, scope=APP, actions=(), replace=0, timeout=0,
           verified=False, resident=False):
    if isinstance(peer, Peer):
        result=peer.notification(title, body, application=scope, replace=replace,
                                 timeout=timeout, actions=actions,
                                 hints="{'resident': <true>}" if resident else "{}")
    else:
        result=peer.request(op="notify", title=title, body=body, application=scope, replace=replace,
                            actions=actions, timeout=timeout, resident=resident,
                            **({"desktop":VERIFIED_NOTES} if verified else {}))
    assert isinstance(result,int) and result > 0
    return result


def close_peer(peer, ident):
    if isinstance(peer, Peer):
        peer.close_notification(ident)
    else:
        peer.request(op="close", id=ident)


def require_action(t, peer, ident, key):
    t.wait(lambda: (ident,key) in received_actions(peer),
           f"no unicast ActionInvoked({ident}, {key!r})")


def require_closed(t, peer, ident, reason):
    t.wait(lambda: (ident,reason) in received_close(peer),
           f"no NotificationClosed({ident},{reason})")


def wait_banner(t, peer, **args):
    mark=len(t.trace())
    ident=notify(peer,**args)
    t.banner(ident,mark)
    return ident


def hover_tray(t, target, roi):
    t.pointer.move(*PARK)
    t.settle()
    unhovered=t.pixels.read(roi)
    t.pointer.move(*target)
    t.wait(lambda: t.pixels.read(roi)!=unhovered,"action tray never appeared during actual hover")
    t.settle()


def action_protocol(t, first, second):
    p=t.pointer

    # Default on a real attached peer, no handler on the observer. The
    # visible text is not a command; opaque client key is returned only
    # to the original authenticated D-Bus sender.
    primary=wait_banner(t,first,actions=("default",""))
    fast_click(p,DEFAULT_BANNER)
    require_action(t,first,primary,"default")
    assert (primary,"default") not in received_actions(second)
    require_closed(t,first,primary,2)
    own = signals(first)
    invoked = next(i for i, (name, body) in enumerate(own)
                   if name=="ActionInvoked" and ACTION.fullmatch(body).groups()==(str(primary),"default"))
    closed = next(i for i, (name, body) in enumerate(own)
                  if name=="NotificationClosed" and uint_tuple(body)==(primary,2))
    assert closed>invoked, "ordinary action must invoke before the dismiss signal"
    t.history(0,0)

    # Named button pills exist only for offered action keys. Two exact
    # keys work by pointer and target only their own original sender.
    age=wait_banner(t,first,actions=("review-next","Посмотреть","send-later","Позже"), resident=True)
    hover_tray(t,BANNER_HOVER,FULL_TRAY)
    t.snap("banner-named-actions")
    fast_click(p,BANNER_NAMED_LEFT)
    require_action(t,first,age,"review-next")
    assert not received_actions(second)
    # Reading the notification in Center exposes the second valid action.
    # The visible action remains independent of the center's grouped rows.
    t.panel(True)
    hover_tray(t,CENTER_HOVER,CENTER_TRAY)
    t.snap("center-named-actions")
    fast_click(p,CENTER_NAMED_RIGHT)
    require_action(t,first,age,"send-later")
    assert not received_actions(second)
    close_peer(first,age)
    require_closed(t,first,age,3)
    t.history(0,0)
    details=notify(first,title="Действие в подробностях",body="Короткая строка.",
                   actions=("open-detail","Проверить"))
    t.history(1,1)
    t.action((970,87),"detail-open")
    t.snap("detail-named-action")
    fast_click(p,(912,157))
    require_action(t,first,details,"open-detail")
    require_closed(t,first,details,2)
    assert not received_actions(second)
    t.history(0,0)
    t.panel(False)

    # Same-ID replacement while a named button is physically held must
    # cancel the stale hit even if the new button paints in the same slot.
    staged=wait_banner(t,first,actions=("old-key","До замены", "second-old","Не нажимать"))
    hover_tray(t,BANNER_HOVER,FULL_TRAY)
    start=received_actions(first)
    p.move(*BANNER_NAMED_LEFT)
    p.button(1)
    new_id=wait_banner(t,first,replace=staged,actions=("new-key","После замены","second-new","Позже"))
    assert new_id==staged
    p.button(0)
    t.settle()
    assert received_actions(first)==start, "stale press invoked old or new replacement key"
    hover_tray(t,BANNER_HOVER,FULL_TRAY)
    fast_click(p,BANNER_NAMED_LEFT)
    require_action(t,first,staged,"new-key")
    assert (staged,"old-key") not in received_actions(first)
    require_closed(t,first,staged,2)
    t.history(0,0)

    # Holding default over a record removed by its actual owner or by
    # normal protocol expiry must not invoke stale callbacks on release.
    for case, duration, reason in (("closed",0,3),("expired",1900,1)):
        pending=wait_banner(t,first,title=f"Veyra action {case}", actions=("default",""),timeout=duration)
        original=received_actions(first)
        p.move(*DEFAULT_BANNER)
        p.button(1)
        if case=="closed":
            close_peer(first,pending)
        require_closed(t,first,pending,reason)
        p.button(0)
        t.settle()
        assert received_actions(first)==original, f"{case} notification emitted a stale ActionInvoked"
        t.history(0 if case=="closed" else 1,0 if case=="closed" else 1)
        if case=="expired":
            # Ordinary expiry retires the wire ID but retains Center history.
            t.panel(True)
            t.action(CLEAR,"clear-all")
            t.history(0,0)
            t.panel(False)
            assert received_close(first).count((pending,1))==1

    # Foreign replace must produce its own ID. The same-looking peer is
    # allowed its *own* advertised default, never the original's callback.
    old=wait_banner(t,first,actions=("default",""))
    first_baseline=received_actions(first)
    new=wait_banner(t,second,replace=old,actions=("default",""))
    assert new!=old
    fast_click(p,DEFAULT_BANNER)
    require_action(t,second,new,"default")
    assert received_actions(first)==first_baseline
    assert (old,"default") not in received_actions(second)
    require_closed(t,second,new,2)
    close_peer(first,old)
    require_closed(t,first,old,3)
    t.history(0,0)

    # No advertisement, no synthetic action. The existing banner-body
    # behavior opens Center, unlike a callback-supplying notification.
    neutral=wait_banner(t,second,title="No callback requested", actions=())
    p.move(*PARK)
    t.settle()
    no_tray=t.pixels.read(FULL_TRAY)
    p.move(*BANNER_HOVER)
    t.settle()
    assert t.pixels.read(FULL_TRAY)==no_tray, "no-action notification drew a fake tray"
    prev=received_actions(second)
    t.panel(True,lambda:fast_click(p,DEFAULT_BANNER))
    assert received_actions(second)==prev
    close_peer(second,neutral)
    require_closed(t,second,neutral,3)
    t.history(0,0)
    t.panel(False)



BADGE_NOTES = (500, 607, 33, 38)
OTHER_DOCK = ((427,609,40,43),(540,609,39,43))


def badge_red(t, roi):
    _, px=t.pixels.read(roi)
    return sum(r>=202 and g<=92 and b<=100 and r>=g+115 and r>=b+105
               for r,g,b in zip(px[2::4],px[1::4],px[0::4]))


def badge_acceptance(t, verified, outsider):
    t.pointer.move(*PARK)
    t.settle()
    original=t.pixels.read(BADGE_NOTES)
    unaffected=[t.pixels.read(r) for r in OTHER_DOCK]
    assert badge_red(t,BADGE_NOTES)<10, "spurious Notes count before any notification"

    first=wait_banner(t,verified,title="Первое подтверждённое",verified=True)
    t.history(1,1)
    expected_badge(t,1)
    t.wait(lambda:badge_red(t,BADGE_NOTES)>28,"verified Notes notification produced no badge")
    one=t.pixels.read(BADGE_NOTES)
    t.snap("dock-badge-one")

    # Same label, explicitly claiming the reserved metadata ID from the
    # wrong real process. The source's ordinary history must still work,
    # but its claim cannot grant it a Dock badge or another app's identity.
    foreign=outsider.notification("Поддельное имя", "Нет привязки к Dock.",application="Заметки QA",
                                  hints="{'desktop-entry': <'local.veyra.Notes'>}")
    t.history(2,2)
    assert t.pixels.read(BADGE_NOTES)==one,"unverified app inflated Notes badge"

    second=wait_banner(t,verified,title="Второе подтверждённое",verified=True)
    t.history(3,2)
    t.wait(lambda: t.pixels.read(BADGE_NOTES)!=one and badge_red(t,BADGE_NOTES)>28,
           "second verified notification did not change the count pixels")
    expected_badge(t,2)
    t.snap("dock-badge-two")
    for roi,baseline in zip(OTHER_DOCK,unaffected):
        assert t.pixels.read(roi)==baseline,"unrelated Dock icon changed when Notes badge incremented"

    close_peer(verified,second)
    require_closed(t,verified,second,3)
    t.history(2,2)
    expected_badge(t,1)
    t.wait(lambda:t.pixels.read(BADGE_NOTES)==one,"verified Notes badge did not return to one")
    t.panel(True)
    expected_badge(t,0)
    t.wait(lambda:t.pixels.read(BADGE_NOTES)==original,"opening Center did not mark Notes history seen")
    t.panel(False)
    assert wait_banner(t,verified,title="Заменено уже прочитанное",replace=first,verified=True)==first
    assert t.pixels.read(BADGE_NOTES)==original,"same-ID replacement incorrectly became unread again"
    close_peer(verified,first)
    require_closed(t,verified,first,3)
    t.history(1,1)
    t.wait(lambda:t.pixels.read(BADGE_NOTES)==original,"badge remained after verified Notes entries cleared")
    t.snap("dock-badge-zero")
    close_peer(outsider,foreign)
    require_closed(t,outsider,foreign,3)
    t.history(0,0)



BADGE_TRACE = re.compile(r"desktop notification badges files=(\d+) settings=(\d+) notes=(\d+)")
PREF_CHANGED = "desktop notification preferences updated"


def expected_badge(t,count):
    t.wait(lambda: bool(BADGE_TRACE.findall(t.trace()))
           and BADGE_TRACE.findall(t.trace())[-1]==("0","0",str(count)),
           f"Dock badge count did not become exactly Notes={count} / others=0")


def private_prefs(t):
    wt=re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$", t.trace(),re.M)
    assert wt, t.trace()
    session=Path(wt[1]).parent.resolve(strict=True)
    assert session.stat().st_uid==os.geteuid() and session.stat().st_mode & 0o777==0o700
    return session


def prefs_values(session):
    path=session/"preferences"
    if not path.is_file():
        return True,55
    header, previews, *rows=path.read_text().splitlines()
    assert header=="VEYRA-NOTIFICATION-PREFS-1"
    assert previews in {"previews=0","previews=1"}
    policies={row.split("\t")[0]:int(row.split("\t")[1]) for row in rows}
    assert set(policies)<= {VERIFIED_NOTES}, "unverified source identity entered Settings prefs"
    return previews=="previews=1", policies.get(VERIFIED_NOTES,55)


def settings_acceptance(t, verified, observer):
    session=private_prefs(t)
    raw_sources=(session/"sources").read_text().splitlines()
    assert raw_sources==[
        "VEYRA-NOTIFICATION-SOURCES-1",
        f"{VERIFIED_NOTES}\t1\tЗаметки QA",
    ], "spoofed notification entered the verified source list"

    def click(x,y):
        # First managed window starts at (30,34); use actual mouse input
        # on the native Settings client's title/sidebar/content.
        t.pointer.click(30+x,34+y)

    def open_app():
        mark=len(t.trace())
        click(475,331)
        t.marker("notifications=app",mark)
        t.settle()

    def settings_action(x,y,token,expect,choice=None):
        mark=len(t.trace())
        click(x,y)
        if choice is not None:
            click(700,choice)
        t.marker("notification-policy="+token,mark)
        t.wait(lambda:prefs_values(session)==expect,
               f"Settings did not persist {token!r} as {expect!r}")
        t.marker(PREF_CHANGED,mark)
        t.settle()

    def no_banner_sound_from(mark):
        t.settle()
        after=t.trace()[mark:]
        assert BANNER+"open=true" not in after, "policy-suppressed notification painted a banner"
        assert SOUND_MARK not in after, "policy-suppressed notification requested sound"

    mark=len(t.trace())
    fast_click(t.pointer,SETTINGS_DOCK)
    t.marker("dock launch local.veyra.Settings",mark)
    t.marker("client surface mapped 764x590",mark)
    row=t.wait(lambda:re.search(
        r"settings row page=notifications rect=(-?\d+),(-?\d+) (\d+)x(\d+)",t.trace()[mark:]),
        "Native Settings Notifications sidebar row not presented")
    x,y,w,h=map(int,row.groups())
    mark=len(t.trace())
    click(x+w//2,y+h//2)
    t.marker("notifications=overview",mark)
    t.settle()
    t.snap("settings-notification-sources")
    open_app()
    t.snap("settings-verified-app")

    # Turning off this actual application's notifications does not spoof
    # or alter any other source. Blocked requests still get a valid D-Bus
    # id and an explicit undefined-close signal, without a toast or sound.
    settings_action(700,90,"allow:0",(True,54))
    t.snap("settings-blocked")
    mark=len(t.trace())
    blocked=notify(verified,title="Блокируемый пример",verified=True)
    require_closed(t,verified,blocked,4)
    no_banner_sound_from(mark)
    t.history(0,0)

    settings_action(700,90,"allow:1",(True,55))
    settings_action(700,372,"sound:1",(True,119))
    t.snap("settings-sound-enabled")
    mark=len(t.trace())
    audible=wait_banner(t,verified,title="Новое разрешённое уведомление",verified=True)
    t.marker(SOUND_MARK,mark)
    assert t.trace()[mark:].count(SOUND_MARK)==1
    same_mark=len(t.trace())
    assert wait_banner(t,verified,replace=audible,title="Та же доставка обновлена",verified=True)==audible
    assert SOUND_MARK not in t.trace()[same_mark:], "same-ID replacement requested a second sound"

    # Center-only mode suppresses the current toast and subsequent sound
    # while keeping confirmed history. The desktop checkbox is not fake.
    policy_mark=len(t.trace())
    settings_action(430,184,"desktop:0",(True,117))
    t.marker(BANNER+"open=false",policy_mark)
    close_peer(verified,audible)
    require_closed(t,verified,audible,3)
    t.history(0,0)
    mark=len(t.trace())
    center_only=notify(verified,title="Только центр уведомлений",verified=True)
    t.history(1,1)
    no_banner_sound_from(mark)
    t.snap("settings-center-only")
    close_peer(verified,center_only)
    require_closed(t,verified,center_only,3)
    t.history(0,0)

    settings_action(430,184,"desktop:1",(True,119))

    # DND is tested with *sound enabled* so the silence check would fail if
    # notification eligibility wasn't honored on the actual delivery path.
    t.panel(True)
    t.action((941,53),"dnd")
    t.history(0,0,True)
    t.panel(False)
    mark=len(t.trace())
    muted=notify(verified,title="Тихое входящее",verified=True)
    t.history(1,1,True)
    no_banner_sound_from(mark)
    t.panel(True)
    t.action((941,53),"dnd")
    t.history(1,1)
    t.panel(False)
    close_peer(verified,muted)
    require_closed(t,verified,muted,3)
    t.history(0,0)

    # Group preference is live and changes previously delivered rows, not
    # just the Settings caption. Default grouping restores a single group.
    settings_action(700,420,"group:0",(True,103),choice=480)
    g1=wait_banner(t,verified,title="Первая отдельная карточка",verified=True)
    g2=wait_banner(t,verified,title="Вторая отдельная карточка",verified=True)
    t.history(2,2)
    settings_action(700,420,"group:1",(True,119),choice=453)
    t.history(2,1)
    t.panel(True)
    t.snap("settings-result-regrouped")
    t.panel(False)
    for g in (g1,g2):
        close_peer(verified,g)
        require_closed(t,verified,g,3)
    t.history(0,0)

    settings_action(700,335,"badge:0",(True,87))
    zero_mark=len(t.trace())
    no_badge=wait_banner(t,verified,title="Разрешено без счётчика",verified=True)
    t.history(1,1)
    assert "notes=1" not in t.trace()[zero_mark:], "off badge switch still incremented the Dock"
    assert badge_red(t,BADGE_NOTES)<10
    close_peer(verified,no_badge)
    require_closed(t,verified,no_badge,3)
    t.history(0,0)

    # Global previews hide two very different titles/bodies into identical
    # safe pixels. The sender/action identity remains untouched underneath.
    before=len(t.trace())
    click(262,26)
    t.marker("notifications=overview",before)
    settings_action(700,233,"previews:0",(False,87),choice=294)
    hidden=wait_banner(t,verified,title="Секретный демонстрационный заголовок",
                       body="Одна тестовая конфиденциальная фраза.",verified=True)
    masked=t.pixels.read((692,48,276,45))
    assert wait_banner(t,verified,replace=hidden,title="Другая тестовая строка",
                       body="Другая длина сообщения для сравнения.",verified=True)==hidden
    assert t.pixels.read((692,48,276,45))==masked, "disabled previews exposed incoming contents"
    t.snap("settings-hidden-preview")
    close_peer(verified,hidden)
    require_closed(t,verified,hidden,3)
    t.history(0,0)
    settings_action(700,233,"previews:1",(True,87),choice=267)



def scenario(stage, theme, output, part):
    shell_env=prepare(stage, theme)
    shell_env.update(
        VEYRA_TEST_XVFB="1", VEYRA_REDUCE_MOTION="1", VEYRA_DESKTOP_TRACE="1",
        VEYRA_SETTINGS_TRACE="1", GIO_USE_VFS="local",
        XDG_DATA_DIRS=str(stage/"isolated-data"), XDG_CONFIG_DIRS=str(stage/"isolated-config"),
    )
    if output:
        output.mkdir(parents=True)
    try:
        with ExitStack() as stack:
            exe=None
            if part in ("all","badge","preferences"):
                root=Path(stack.enter_context(
                    tempfile.TemporaryDirectory(prefix="veyra-notify-icons.",dir="/tmp"),
                ))
                exe=dedicated_sender(root,stage)
                shell_env["VEYRA_NOTIFICATION_ICON_TEST_ROOT"]=str(root)
            address,env=stack.enter_context(private_bus(stage,shell_env))
            first=stack.enter_context(Peer(address))
            second=stack.enter_context(Peer(address))
            verified=stack.enter_context(Sender(exe,env,stage)) if exe else None
            proc,log=stack.enter_context(compositor(stage,env))
            pointer=Pointer()
            stack.callback(pointer.close)
            t=ActionsLayout(proc,log,pointer,output)
            t.marker(AVAILABLE+"true")
            caps=first.call("GetCapabilities")
            assert "'body'" in caps and "'actions'" in caps and "'body-markup'" not in caps, caps
            if part in ("all","actions"):
                action_protocol(t,first,second)
            if part in ("all","badge","preferences"):
                badge_acceptance(t,verified,first)
            assert SOUND_MARK not in t.trace(), "default off policy requested a fake audible sound"
            if part in ("all","preferences"):
                settings_acceptance(t,verified,first)
            if output:
                (output/"action-signals.json").write_text(json.dumps({
                    "first_peer":signals(first),"second_peer":signals(second),
                    "verified_peer":signals(verified) if verified else [],
                    "theme":theme,"scale":1,
                },indent=2,ensure_ascii=False)+"\n")
    finally:
        if output:
            for name in ("native.log","dbus.log","test-sender.log"):
                if (stage/name).exists():
                    (output/name).write_text((stage/name).read_text())


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--theme",action="append",choices=("light","dark"))
    parser.add_argument("--out",type=Path)
    parser.add_argument("--part",choices=("all","actions","badge","preferences"),default="all")
    args=parser.parse_args()
    auth=Path(os.environ.get("XAUTHORITY",""))
    assert os.environ.get("VEYRA_TEST_XVFB")=="1" and (
        auth.is_file() and auth.parent.name.startswith("xvfb-run.")
    ), "run only in authentic private xvfb-run"
    for theme in args.theme or ("light","dark"):
        e=args.out/theme if args.out else None
        with tempfile.TemporaryDirectory(prefix="veyra-notify-actions-") as name:
            scenario(Path(name),theme,e,args.part)
        print(f"PASS: {theme}: private notification {args.part}",flush=True)


SOUND_MARK="desktop notification sound requested"


if __name__=="__main__":
    main()
