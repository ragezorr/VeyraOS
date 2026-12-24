#!/usr/bin/env python3
"""Real native Wi-Fi/Bluetooth + battery QA with private typed fixtures.

No real radio scan, power change, pairing, network connection, credentials,
UPower probe, or user state. Physical X11 pointer/keys reach actual Wayland
Settings buffers authorized by the private compositor-owned broker.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import socket
import subprocess
import tempfile
import time

from dock_stateful_live_smoke import native_run, safe_authentication
from dock_perf import TRACE
from file_menu_smoke import ROOT
from native_control_capture import stop
from notification_layout_live_smoke import compact_window
from settings_controls_live_smoke import Controls, AUTH_FD, kv, value, server_intents, SERVER_RESULT, IPC_REQ, unobscured
from settings_pages_live_smoke import Settings, profile_env, fast_text, box, center, RECT, BASE, SCROLL

RADIO_ROWS=re.compile(r"settings (?:radio|control|battery) row (?:kind|period)=([\w-]+)(?: index=(\d+))? rect="+RECT)
RADIO_STATE=re.compile(r"(?m)^settings (?:radio|network) snapshot (.*)")
RADIO_REQ=re.compile(r"(?m)^settings (?:radio|control) request .*kind=([\w-]+)")
RADIO_RESULT=re.compile(r"(?m)^settings (?:radio|control) result (.*)")
PAIR_PROMPT=re.compile(r"(?m)^control pairing prompt ready")
PAIR_REPLY=re.compile(r"(?m)^control ipc pair-reply accepted=true")
RADIO_SERVER_FIXTURE=re.compile(r"(?m)^control radio fixture readback (.*)")
BATTERY_TRACE=re.compile(r"(?m)^settings battery history (.*)")
RADIO_KINDS={"wifi-power","wifi-scan","wifi-join","wifi-disconnect",
             "bluetooth-power","bluetooth-scan","bluetooth-pair","bluetooth-connect","bluetooth-disconnect"}
FIELDS={"wifi":("wifi","wifi-enabled","wifi_enabled"),
        "current":("current","wifi-current","wifi_current","wifi-selected"),
        "wifi-count":("wifi-count","wifi_count","networks"),
        "bt":("bt","bluetooth","bluetooth-enabled","bt-enabled"),
        "bt-count":("bt-count","bluetooth-count","devices"),
        "paired":("bluetooth-paired","paired","bt-paired"),"connected":("bluetooth-connected","connected","bt-connected"),
        "prompt":("prompt","pairing-prompt"),"pending":("pending",)}
MODAL={"submit":("radio-submit","dialog-submit","radio-dialog-submit","confirm"),
       "cancel":("radio-cancel","dialog-cancel","radio-dialog-cancel","cancel"),
       "field":("radio-secret","secret-field","radio-secret-field","secret"),
       "day":("day","battery-day","battery-24h","battery-period-day","history-day"),
       "ten-days":("ten-days","battery-ten-days","battery-10d","battery-period-ten-days","history-ten-days")}
# These are specifically synthetic fixture strings, never any user's password.
WRONG="invalid-pass"
CORRECT="fixture-pass"
PAIR_COMPARE="246810"
PAIR_ENTER="135790"

def aliases(kind):
    return MODAL.get(kind,(kind,))
def pick(st,key):
    for a in FIELDS.get(key,(key,)):
        if a in st:return value(st[a])
    raise AssertionError(("missing app radio readback field",key,st))

def radio_intents(trace):
    return [k for k in server_intents(trace) if k in RADIO_KINDS]

def redact_check(trace):
    # Never log passwords or pairing code; ignore unrelated numeric timing.
    lines="\n".join(line for line in trace.splitlines() if not line.startswith("dock perf "))
    assert WRONG not in lines and CORRECT not in lines,"fixture password leaked into trace"
    for code in (PAIR_COMPARE,PAIR_ENTER):
        assert not re.search(r"(?<!\d)"+code+r"(?!\d)",lines),"synthetic pairing code leaked into trace"


class RadioSettings(Controls):
    def current_radio_rows(self):
        # The latest rendered layout's boundary (not stale past geometry).
        # Each native trace layout ends with settings scroll.
        txt=self.trace()
        ends=list(re.finditer(r"(?m)^settings scroll sidebar=.*$",txt))
        if not ends:return []
        start=ends[-2].end() if len(ends)>1 else 0
        return list(RADIO_ROWS.finditer(txt[start:ends[-1].end()]))
    def content_top(self):
        scroll=SCROLL.findall(self.trace())
        if scroll and float(scroll[-1][1])>0:
            side,content=self.scroll("content",-1,40)
            assert content==0,(side,content)
    def radio_state(self,after=0):
        reports=RADIO_STATE.findall(self.trace()[after:])
        return kv(reports[-1]) if reports else None
    def wait_radio(self,expect,after=0):
        def pred():
            st=self.radio_state(after)
            if st is None:return None
            return st if all(pick(st,k)==v for k,v in expect.items()) else None
        return self.wait(pred,"actual Settings radio readback absent for expected state "+str(expect))
    def rrect(self,kind,index=None,after=0,wait=False):
        def find():
            candidates=[m for m in RADIO_ROWS.finditer(self.trace()[after:])
                if m[1] in aliases(kind) and (index is None or m[2]==str(index))]
            return box(candidates[-1].groups()[2:]) if candidates else None
        r=self.wait(find,"actual radio/battery control bounds missing: "+str((kind,index))) if wait else find()
        assert r is not None,(kind,index)
        assert r[2]>0 and r[3]>0 and 0<=r[0]<self.size[0] and 0<=r[1]<self.size[1],(kind,r,self.size)
        return r
    def rclick(self,kind,index=None,after=0):
        self.fast_click(center(self.rrect(kind,index,after,wait=True)))
    def radio_no_write(self,at,*,settle=True):
        if settle:self.settle()
        assert not radio_intents(self.trace()[at:]) and not RADIO_REQ.search(self.trace()[at:]),(
            "unexpected radio action after cancel/read-only gesture",self.trace()[at:])
    def open_dialog(self,kind,index=None):
        at=len(self.trace())
        self.rclick(kind,index)
        self.rrect("cancel",after=at,wait=True)
        self.radio_no_write(at)
        return at
    def cancel_dialog(self,at,escape=False):
        if escape:self.t.ptr.key("Escape")
        else:self.rclick("cancel",after=at)
        self.radio_no_write(at)
    def worker_result(self,kind,after,confirmed=True):
        # Client stdout and compositor stderr share the fixture capture.
        # A concurrent line can split "control result kind=..." (observed
        # when actual Notes acquired focus during challenge). Require
        # actual worker result OR structured broker ACK for the exact
        # action, never infer success from optimistic state.
        def pred():
            trace=self.trace()[after:]
            for line in SERVER_RESULT.findall(trace):
                v=kv(line)
                if v.get("kind")==kind and value(v.get("confirmed"))==confirmed:return v
            for m in re.finditer(r"control ipc result seq=(\d+) kind=([\w-]+) status=(Confirmed|Failed|Rejected)",trace):
                if m[2]==kind and (m[3]=="Confirmed")==confirmed:
                    return {"kind":kind,"confirmed":confirmed,"sequence":m[1]}
            if re.search(r"(?m)^"+re.escape(kind)+r" confirmed="+("true" if confirmed else "false")+r"$",trace):
                return {"kind":kind,"confirmed":confirmed,"splitWorkerLine":True}
            return None
        return self.wait(pred,f"actual radio worker result/ACK missing: {kind} confirmed={confirmed}")
    def result(self,kind,at,confirmed):
        self.worker_result(kind,at,confirmed)
        self.settle()
        results=[kv(x) for x in RADIO_RESULT.findall(self.trace()[at:])]
        assert any(v.get("kind")==kind and v.get("status") in (("confirmed",) if confirmed else ("failed","rejected"))
                   for v in results),(kind,results)
        recent=self.trace()[at:]
        intents=radio_intents(recent)
        accepted=re.findall(r"control ipc request seq=\d+ kind=([\w-]+) accepted=true",recent)
        # Exactly one broker action and no other worker intent. A missing
        # plain text intent is acceptable only with structured accepted
        # request + concrete worker result + matching client ACK above.
        assert accepted==[kind] and intents in ([kind],[]),(kind,intents,accepted)
    def change_radio(self,kind,expect,index=None,*,confirm=False,confirmed=True):
        at=self.open_dialog(kind,index) if confirm else len(self.trace())
        if confirm:
            self.rclick("submit",after=at)
        else:self.rclick(kind,index)
        self.result(kind,at,confirmed)
        self.wait_radio(expect,at)
        self.settle()
        return at
    def type_secret(self,at,secret):
        field=self.rrect("field",after=at,wait=True)
        self.fast_click(center(field))
        fast_text(self.t.ptr,secret)
        self.settle(park=False)
        return field,self.raw(field)
    def pair_prompt(self,index):
        at=self.open_dialog("bluetooth-pair",index)
        self.rclick("submit",after=at)
        self.wait(lambda:PAIR_PROMPT.search(self.trace()[at:]),"real pairing prompt never reached broker")
        self.wait_radio({"prompt":"confirm-passkey" if index==2 else "enter-passkey"},at)
        self.wait(lambda:radio_intents(self.trace()[at:])==["bluetooth-pair"],"pairing did not request exactly once")
        # Actual later dialog action bounds, not the earlier preconfirmation.
        match=PAIR_PROMPT.search(self.trace()[at:]);prompt_at=at+match.end()
        self.rrect("cancel",after=prompt_at,wait=True)
        self.settle()
        return at,prompt_at
    def assert_radio_sync(self,wifi=None,bt=None):
        expected={"pending":False}
        if wifi is not None:expected["wifi"]=wifi
        if bt is not None:expected["bluetooth"]=bt
        self.cc_open(expected)
        at=len(self.trace())
        # Audio/network-only session radio commands belong to verified
        # Settings; the separately rendered CC radios remain read-only.
        self.fast_screen_click((720,62));self.fast_screen_click((720,131))
        self.radio_no_write(at)
        self.cc_close()


def network_env(stage,theme,*,profile="full",delay=250,fail="",unavailable="",stale="",start=None):
    env=profile_env(stage,theme,profile,start=start)
    env.update(VEYRA_SYSTEM_CONTROLS="fixture",VEYRA_SYSTEM_CONTROLS_FIXTURE_NETWORK="1",
               VEYRA_SYSTEM_CONTROLS_TRACE="1",VEYRA_SYSTEM_CONTROLS_FIXTURE_DELAY_MS=str(delay),
               VEYRA_REDUCE_MOTION="1",PIPEWIRE_REMOTE=str(stage/"no-pipewire"),
               PULSE_SERVER=f"unix:{stage/'no-pulse'}")
    if fail:env["VEYRA_SYSTEM_CONTROLS_FIXTURE_FAIL"]=fail
    if unavailable:env["VEYRA_SYSTEM_CONTROLS_FIXTURE_UNAVAILABLE"]=unavailable
    if stale:env["VEYRA_SYSTEM_CONTROLS_FIXTURE_STALE"]=stale
    # Fake private service addresses set by profile_env. No production
    # hardware backend can issue service writes even if env gate regresses.
    return env

def wifi(s):
    at=len(s.trace())
    s.page_to("wifi")
    initial=s.wait_radio({"wifi":True,"current":0},at)
    s.snapshot("wifi-connected")
    # Opening status page, idle reads, and cached lists never trigger scan.
    time.sleep(.7)
    assert not radio_intents(s.trace()[at:]),"opening page scanned/changed radio"
    s.assert_radio_sync(wifi=True)
    # Changing an active link raises explicit confirmation, then cancel.
    at=s.open_dialog("wifi-join",1)
    s.snapshot("wifi-change-confirm")
    # Modal click outside over actual native power switch must not route
    # into the underlying page or start another command.
    s.fast_click((715,91));s.radio_no_write(at)
    s.cancel_dialog(at)
    s.wait_radio({"wifi":True,"current":0})
    s.change_radio("wifi-join",{"wifi":True,"current":1},1,confirm=True)
    # Disable while connected also needs a genuine separate confirmation.
    at=s.open_dialog("wifi-power");s.snapshot("wifi-off-confirm");s.cancel_dialog(at,escape=True)
    s.wait_radio({"wifi":True,"current":1})
    s.change_radio("wifi-power",{"wifi":False,"current":None},confirm=True)
    s.snapshot("wifi-off")
    assert not any(m[1]=="wifi-scan" for m in s.current_radio_rows()),"scan remained actionable with radio off"
    s.assert_radio_sync(wifi=False)
    # No scan while off; actual latest emitted bounds determine it is absent.
    s.change_radio("wifi-power",{"wifi":True,"current":None})
    s.snapshot("wifi-on-disconnected")
    count=pick(s.wait_radio({"wifi":True}),"wifi-count")
    s.change_radio("wifi-scan",{"wifi":True,"current":None})
    scanned=s.wait_radio({"wifi":True})
    after_count=pick(scanned,"wifi-count")
    assert after_count==count+1,("explicit fixture scan must expose exactly one real synthetic discovered row",count,after_count)
    s.snapshot("wifi-after-scan")
    # Open network requires no passphrase; no active link after power on.
    s.change_radio("wifi-join",{"wifi":True,"current":1},1)
    # Enterprise is unsupported by scope, must offer no actionable join.
    current_rows=[m for m in RADIO_ROWS.finditer(s.trace()) if m[1]=="wifi-join" and m[2]=="3"]
    assert not current_rows,"unsupported enterprise row became joinable"
    # Two distinct equal-length secrets must rasterize to identical dots.
    # First type wrong value and cancel without issuing any request.
    assert len(WRONG)==len(CORRECT)
    at=s.open_dialog("wifi-join",2)
    field=s.rrect("field",after=at,wait=True)
    empty=s.raw(field)
    _,wrong_mask=s.type_secret(at,WRONG)
    assert wrong_mask!=empty,"password input did not become visible masked dots"
    s.snapshot("wifi-password-masked")
    s.cancel_dialog(at);s.wait_radio({"wifi":True,"current":1})
    # Reopen, enter different same-length correct secret; compare actual
    # field pixels before cancel. No typed value may leak to any trace.
    at=s.open_dialog("wifi-join",2)
    field2=s.rrect("field",after=at,wait=True)
    _,correct_mask=s.type_secret(at,CORRECT)
    assert wrong_mask==correct_mask,("same length secrets exposed distinguishable glyphs",field,field2)
    s.cancel_dialog(at);s.wait_radio({"current":1})
    # A real wrong credential reaches only the typed fixture adapter and
    # must fail without optimistic link change or persisting credentials.
    at=s.open_dialog("wifi-join",2)
    s.type_secret(at,WRONG);s.rclick("submit",after=at)
    s.result("wifi-join",at,False)
    s.wait_radio({"wifi":True,"current":1},at)
    s.snapshot("wifi-failed-credential")
    # Successful correct credential now changes active link on confirmation.
    at=s.open_dialog("wifi-join",2)
    s.type_secret(at,CORRECT);s.rclick("submit",after=at)
    s.result("wifi-join",at,True)
    s.wait_radio({"wifi":True,"current":2},at)
    s.snapshot("wifi-secure-connected")
    at=s.open_dialog("wifi-disconnect")
    s.snapshot("wifi-disconnect-confirm")
    s.cancel_dialog(at)
    s.wait_radio({"current":2})
    s.change_radio("wifi-disconnect",{"wifi":True,"current":None},confirm=True)
    s.snapshot("wifi-disconnected")
    # The explicitly unsaved fixture profile still asks for a new secret;
    # it must not reuse or persist the prior typed password.
    at=s.open_dialog("wifi-join",2)
    new_field=s.rrect("field",after=at,wait=True)
    assert s.raw(new_field)==empty,"previous fixture secret persisted in a new prompt"
    s.cancel_dialog(at)
    # Native compact power confirmation only; real app resized, not image.
    s.resize((380,300));s.snapshot("wifi-compact")
    at=s.open_dialog("wifi-power");s.snapshot("wifi-compact-confirm");s.cancel_dialog(at)
    s.resize(BASE);s.content_top()
    redact_check(s.trace())
    return {"noImplicitScan":True,"explicitScan":True,"initialRows":count,"scannedRows":after_count,
            "activeChangeAndPowerAndDisconnectConfirm":True,"cancelNoWrite":True,
            "unsupportedEnterpriseNoHit":True,"passwordEqualLengthIdenticalPixels":True,
            "wrongPasswordConfirmedFailureNoLinkChange":True,"correctPasswordConfirmedJoin":True,
            "noSecretLeak":True,"ccStatusAndReadOnly":True}

def bt(s):
    at=len(s.trace());s.page_to("bluetooth")
    s.wait_radio({"bt":True,"paired":2,"connected":1},at)
    s.snapshot("bt-connected")
    assert not radio_intents(s.trace()[at:]),"opening Bluetooth started discovery"
    at=s.open_dialog("bluetooth-power");s.snapshot("bt-off-confirm");s.cancel_dialog(at)
    s.wait_radio({"bt":True,"paired":2,"connected":1})
    s.change_radio("bluetooth-power",{"bt":False,"connected":0},confirm=True)
    s.snapshot("bt-off")
    assert not any(m[1]=="bluetooth-scan" for m in s.current_radio_rows()),"discovery remained actionable when powered off"
    s.assert_radio_sync(bt=False)
    s.change_radio("bluetooth-power",{"bt":True,"paired":2,"connected":0})
    count=pick(s.wait_radio({"bt":True}),"bt-count")
    s.change_radio("bluetooth-scan",{"bt":True,"paired":2,"connected":0})
    assert pick(s.wait_radio({"bt":True}),"bt-count")==count+1
    s.snapshot("bt-after-scan")
    # Already paired headphones connect only through explicit action.
    s.change_radio("bluetooth-connect",{"bt":True,"paired":2,"connected":1},1)
    at=s.open_dialog("bluetooth-disconnect",1)
    s.snapshot("bt-disconnect-confirm");s.cancel_dialog(at)
    s.wait_radio({"connected":1})
    s.change_radio("bluetooth-disconnect",{"paired":2,"connected":0},1,confirm=True)

    # Unpaired compare prompt: never auto-trust/auto-accept, and reject
    # leaves pair count and connection state unchanged.
    at,prompt=s.pair_prompt(2)
    s.wait_radio({"paired":2,"connected":0},at)
    s.snapshot("bt-compare-prompt")
    s.rclick("cancel",after=prompt)
    s.wait(lambda:"settings radio pair-reply accepted=false" in s.trace()[prompt:] and
           PAIR_REPLY.search(s.trace()[prompt:]),"explicit comparison rejection not received by broker")
    s.result("bluetooth-pair",at,False)
    s.wait_radio({"paired":2,"connected":0},at)

    # Focus another actual private app while challenge is waiting. This
    # invalidates its active owner interest; no auto paired/trusted device.
    at,prompt=s.pair_prompt(2)
    s.fast_screen_click((500,s.host_height-35))
    s.wait(lambda:re.search(r"dock launch local\.veyra\.Notes pid=(\d+)",s.trace()[at:]),
           "private Notes app did not open for pairing leave test")
    s.worker_result("bluetooth-pair",at,False)
    s.fast_screen_click((545,s.host_height-35))
    s.wait_radio({"bt":True,"paired":2,"connected":0},at)
    s.settle()

    finish=bt_after_leave(s)
    return {"explicitDiscoveryOnly":True,"powerAndDisconnectConfirmation":True,
            "connectPairedOnly":True,"comparisonRejectThenAccept":True,
            "pairCancelledOnActualFocusLeave":True,**finish}

def bt_after_leave(s):
    # Abort mid challenge by closing only this disposable Settings child.
    # Broker must cancel its exact pending pair on owned channel teardown,
    # not pair or trust the device after the owner disappeared.
    at,prompt=s.pair_prompt(2)
    pid=s.pid
    assert Path(f"/proc/{pid}/exe").resolve().name=="veyra-settings"
    environ=Path(f"/proc/{pid}/environ").read_bytes()
    assert str(s.t.catalog).encode() in environ
    os.kill(pid,signal.SIGKILL)
    s.wait(lambda:not Path(f"/proc/{pid}").exists() or
           f"desktop child exit pid={pid}" in s.trace()[at:],"fixture Settings child didn't close")
    s.worker_result("bluetooth-pair",at,False)
    s.settle()
    s.start()
    assert s.pid!=pid
    s.page_to("bluetooth")
    s.wait_radio({"bt":True,"paired":2,"connected":0})
    # Explicit compare acceptance is now the only way to add a pair record.
    at,prompt=s.pair_prompt(2)
    s.rclick("submit",after=prompt)
    s.wait(lambda:"settings radio pair-reply accepted=true" in s.trace()[prompt:] and
           PAIR_REPLY.search(s.trace()[prompt:]),"explicit comparison acceptance not received")
    s.result("bluetooth-pair",at,True)
    s.wait_radio({"paired":3,"connected":0},at)
    s.snapshot("bt-paired-device")
    # Optional fixture PairEnter device: actual masked numeric input.
    # Six digits are synthetic; never logged by broker or client.
    at,prompt=s.pair_prompt(3)
    f=s.rrect("field",after=prompt,wait=True)
    s.fast_click(center(f));fast_text(s.t.ptr,"123")
    s.settle(park=False)
    # No confirm hit while passkey length invalid; cancel this prompt.
    assert not any(m[1] in aliases("submit") for m in s.current_radio_rows()),"invalid short passkey exposed submit action"
    s.rclick("cancel",after=prompt)
    s.wait(lambda:PAIR_REPLY.search(s.trace()[prompt:]),"entry prompt cancel missing")
    s.result("bluetooth-pair",at,False)
    s.wait_radio({"paired":3},at)
    at,prompt=s.pair_prompt(3)
    s.type_secret(prompt,PAIR_ENTER)
    s.snapshot("bt-enter-passkey-masked")
    s.rclick("submit",after=prompt)
    s.result("bluetooth-pair",at,True)
    s.wait_radio({"paired":4,"connected":0},at)
    s.snapshot("bt-paired-both")
    s.assert_radio_sync(bt=True)
    s.resize((380,300));s.snapshot("bt-compact")
    at=s.open_dialog("bluetooth-power");s.snapshot("bt-compact-confirm");s.cancel_dialog(at)
    s.resize(BASE);s.content_top()
    redact_check(s.trace())
    return {"pairCancelledOnOwnedClientClose":True,"passkeyRestrictedMasked":True,
            "noAutoPairOrConnectOnReject":True,"noCodeLeak":True,"ccStatusAndReadOnly":True}

def chart_geometry(s):
    x,y,w,h=s.rrect("day")
    x2,y2,w2,h2=s.rrect("ten-days")
    # Native battery card segment bounds y=card.y+9, x=card.x+10,
    # each half width (card.w−20)/2. Chart starts card.y+111, h91.
    return x,y+102,x2+w2-x+20-52,91

def bar_bins(s,count,rate=False):
    x,y,w,h=chart_geometry(s)
    if rate:y+=163
    stride,pixels=s.raw((x,y,w,h))
    # All deterministic charge samples ≥30%, test inside actual bars near
    # baseline. Empty time intervals show only grid/card, no green bar.
    def green(xx,yy):
        b,g,r=pixels[yy*stride+xx*4:yy*stride+xx*4+3]
        return (b>r+45 and b>g+14 and b>150) if rate else (g>r+35 and g>b+35 and g>120)
    return [any(green(max(0,min(w-1,round((i+.5)*w/count)+dx)),h-12)
                for dx in (-1,0,1)) for i in range(count)]

def history_metadata(s,period,profile):
    status={"full":"Present","empty":"Empty","absent":"Absent","unavailable":"Unavailable"}[profile]
    span=86400 if period=="day" else 864000
    count=sum(i%11 not in (3,4) for i in range(96 if period=="day" else 40)) if profile=="full" else 0
    def ready():
        prior=BATTERY_TRACE.findall(s.trace())
        if not prior:return None
        v=kv(prior[-1])
        return v if v.get("period")==period and v.get("status")==status and value(v.get("samples"))==count else None
    v=s.wait(ready,"battery timestamped history metadata missing")
    start,end=int(v["start"]),int(v["end"])
    assert end-start==span and abs(time.time()-end)<180,(period,start,end,span)
    assert v.get("source")==("Fixture" if profile in ("full","empty") else "Unavailable"),v
    return {"start":start,"end":end,"samples":count,"status":status,"source":v["source"]}

def battery(s,profile="full"):
    s.page_to("battery")
    s.ready_data("battery")
    s.rrect("day",wait=True)
    day_meta=history_metadata(s,"day",profile)
    s.settle()
    s.snapshot("battery-24h")
    if profile=="full":
        bins=bar_bins(s,96)
        expected=[i%11 not in (3,4) for i in range(96)]
        assert bins==expected,("native 15min bins fabricated/omitted actual samples",
                               [i for i,(a,b) in enumerate(zip(bins,expected)) if a!=b])
        rate=bar_bins(s,96,rate=True)
        assert rate==expected,("native power chart filled missing intervals",
                               [i for i,(a,b) in enumerate(zip(rate,expected)) if a!=b])
    else:
        bins=bar_bins(s,96)
        assert not any(bins),("invented data for",profile)
    at=len(s.trace())
    s.rclick("ten-days")
    ten_meta=history_metadata(s,"ten-days",profile)
    assert ten_meta["end"]==day_meta["end"],"period switch fabricated new sample timestamps"
    s.settle()
    s.snapshot("battery-10d")
    ten=bar_bins(s,10)
    if profile=="full":
        assert all(ten),("real daily averages missing",ten)
        assert all(bar_bins(s,10,rate=True)),"real power daily averages missing"
    else:
        assert not any(ten),("invented 10 day values for",profile)
    assert not radio_intents(s.trace()[at:]),"history period attempted hardware setter"
    if profile=="full":
        # Resize actual app to compact and scroll content, then still
        # switch the same timestamped history period with no fake bars.
        s.resize((380,300));s.snapshot("battery-compact-top")
        s.scroll("content",1,6)
        s.snapshot("battery-compact-scrolled")
        s.resize(BASE)
        s.content_top()
        s.rclick("day")
        s.settle()
        assert bar_bins(s,96)==bins
    return {"profile":profile,"dayBins":sum(bins),"tenDayBins":sum(ten),
            "noFakeGaps":True,"periodNoWrite":True,"dayMetadata":day_meta,"tenDayMetadata":ten_meta}

def full(t):
    s=RadioSettings(t);s.start();unobscured(s)
    wifi_report=wifi(s)
    (s.t.output/"wifi-acceptance.json").write_text(json.dumps(wifi_report,ensure_ascii=False,indent=2)+"\n")
    print("PASS native Wi-Fi stage",flush=True)
    bt_report=bt(s)
    (s.t.output/"bt-acceptance.json").write_text(json.dumps(bt_report,ensure_ascii=False,indent=2)+"\n")
    print("PASS native Bluetooth stage",flush=True)
    # Reopened native app cascades. Use an actual Alt-drag up to keep the
    # entire 764×590 screenshot clear of the Dock. Never edit image pixels.
    if s.origin[1]>34:
        ox,oy=s.origin
        start=s.local((400,25));t.ptr.move(*start);t.ptr.hold_key("Alt_L",1)
        try:
            t.ptr.button(1);t.ptr.move(start[0],start[1]+34-oy);t.ptr.button(0)
        finally:t.ptr.hold_key("Alt_L",0)
        s.settle()
        s.origin=(ox,34)
        from window_state_smoke import red_lamp
        s.wait(lambda:red_lamp(t.probe,(*s.origin,*s.size)),"actual battery comparison window move absent")
    s.page_to("battery")
    battery_report=battery(s)
    s.close_app()
    trace=s.trace();probes=trace.count("control probe ");intents=len(radio_intents(trace));frames=len(TRACE.findall(trace))
    time.sleep(4.6)
    idle={"probes":s.trace().count("control probe ")-probes,"intents":len(radio_intents(s.trace()))-intents,
          "frames":len(TRACE.findall(s.trace()))-frames}
    assert idle["probes"]==idle["intents"]==0 and idle["frames"]<=1,idle
    redact_check(s.trace())
    return {"wifi":wifi_report,"bluetooth":bt_report,"battery":battery_report,
            "idleBothClosedNoRadioProbeOrWrite":idle,"captureHashes":s.capture_hashes}

def bt_finish(t):
    s=RadioSettings(t);s.start();unobscured(s);s.page_to("bluetooth")
    s.wait_radio({"bt":True,"paired":2,"connected":1})
    s.change_radio("bluetooth-disconnect",{"paired":2,"connected":0},0,confirm=True)
    report=bt_after_leave(s)
    report["captureHashes"]=s.capture_hashes
    s.close_app()
    redact_check(s.trace())
    return report

def stale(t):
    s=RadioSettings(t);s.start();unobscured(s);s.page_to("wifi")
    s.wait_radio({"wifi":True,"current":0})
    s.change_radio("wifi-join",{"wifi":True,"current":0},1,confirm=True,confirmed=False)
    s.snapshot("wifi-stale-key-rejected")
    # Fresh new key from authoritative snapshot is now actionable.
    s.change_radio("wifi-join",{"wifi":True,"current":1},1,confirm=True)
    s.page_to("bluetooth");s.wait_radio({"bt":True,"paired":2,"connected":1})
    s.change_radio("bluetooth-connect",{"bt":True,"paired":2,"connected":1},1,confirmed=False)
    s.snapshot("bt-stale-key-rejected")
    s.change_radio("bluetooth-connect",{"bt":True,"paired":2,"connected":2},1)
    return {"replacedAPKeyRejectedWithoutLinkChange":True,
            "replacedDeviceKeyRejectedWithoutConnectionChange":True,
            "freshAuthoritativeRowsAccepted":True}

def sparse(t,profile):
    # Battery fixture profiles are explicit and never record real history.
    # This path doesn't need the radio broker or a writable control.
    s=Settings(t);s.start(profile,default="battery");s.settle()
    # Use a RadioSettings adapter over same actual window for period bounds
    # and pixel chart assertions; no new process.
    a=RadioSettings(t);a.pid=s.pid;a.history=s.history;a.origin=s.origin
    unobscured(a)
    report=battery(a,profile)
    return report


def unavailable(t):
    s=RadioSettings(t);s.start();unobscured(s)
    for page,field in (("wifi","wifi"),("bluetooth","bt")):
        at=len(s.trace());s.page_to(page);s.wait_radio({field:None},at)
        s.snapshot(page+"-unavailable")
        assert not [m[1] for m in s.current_radio_rows() if m[1] in RADIO_KINDS],(
            "unavailable domain exposed actionable radio controls",page)
        before=s.raw((242,53,522,537));mark=len(s.trace())
        s.fast_click((715,91));s.radio_no_write(mark)
        assert s.raw((242,53,522,537))==before
    s.cc_open({"wifi":None,"bluetooth":None,"pending":False})
    at=len(s.trace());s.fast_screen_click((720,62));s.fast_screen_click((720,131))
    s.radio_no_write(at);s.cc_close()
    return {"unavailableRadioNoFakeStatusOrWritableHits":True,"ccUnavailableNoWrite":True,
            "captureHashes":s.capture_hashes}

def unauthorized(t,stage,env):
    wayland=Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$",t.trace(),re.M)[1]).resolve()
    assert wayland.is_socket() and wayland.is_relative_to(stage/"runtime")
    compact_window(t.ptr,1000,740);t.settle()
    results={}
    for mode in ("missing","wrong-creator"):
        bad={**env,"WAYLAND_DISPLAY":str(wayland),"VEYRA_SETTINGS_PAGE":"wifi"}
        bad.pop(AUTH_FD,None)
        inherited=();ours=peer=None
        if mode=="wrong-creator":
            ours,peer=socket.socketpair(socket.AF_UNIX,socket.SOCK_DGRAM)
            peer.setblocking(False);bad[AUTH_FD]=str(ours.fileno());inherited=(ours.fileno(),)
        app_log=t.output/(mode+"-direct.log");mark=len(t.trace())
        with app_log.open("w") as f:
            app=subprocess.Popen([ROOT/"target/debug/veyra-settings"],cwd=ROOT,env=bad,
                stdout=f,stderr=f,stdin=subprocess.DEVNULL,pass_fds=inherited)
        try:
            s=RadioSettings(t);s.host_height=740;s.pid=app.pid
            s.trace=lambda:t.trace()+app_log.read_text()
            s.wait(lambda:"ready=764x590" in app_log.read_text() and
                   "client surface mapped 764x590" in t.trace()[mark:],"standalone radio Settings not mapped")
            s.page("wifi");s.settle();s.locate_native_window()
            assert app.poll() is None
            if mode=="wrong-creator":assert "invalid inherited channel" in app_log.read_text()
            assert not [m[1] for m in RADIO_ROWS.finditer(app_log.read_text()) if m[1] in RADIO_KINDS]
            before=s.raw((242,53,522,537));server_at=len(t.trace());client_at=len(app_log.read_text())
            s.fast_click((715,91));s.fast_click((690,174));s.settle()
            assert not radio_intents(t.trace()[server_at:]) and not RADIO_REQ.search(app_log.read_text()[client_at:])
            assert s.raw((242,53,522,537))==before
            s.snapshot("wifi-unauthorized-"+mode)
            if peer:
                try:packet=peer.recv(8192)
                except BlockingIOError:pass
                else:raise AssertionError(("standalone radio sent packet to unrelated creator",len(packet)))
            results[mode]=True
        finally:
            stop(app)
            if ours:ours.close()
            if peer:peer.close()
            time.sleep(.22)
    return {"directNoDescriptorReadOnly":results["missing"],"wrongCreatorSocketDenied":results["wrong-creator"]}


def run_stage(theme,out,part,profile="full"):
    out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-radio-battery.",dir="/tmp") as td:
        stage=Path(td)
        env=network_env(stage,theme,profile=profile,
                        stale="wifi-join,bluetooth-connect" if part=="stale" else "",
                        unavailable="wifi,bluetooth" if part=="unavailable" else "",
                        start="battery" if part in ("sparse","battery-full") else None)
        with native_run(stage,env,out,"radio") as t:
            if part=="full":return full(t)
            if part=="bt-finish":return bt_finish(t)
            if part=="battery-full":return sparse(t,"full")
            if part=="stale":return stale(t)
            if part=="unavailable":return unavailable(t)
            if part=="unauthorized":return unauthorized(t,stage,env)
            if part=="sparse":return sparse(t,profile)
    raise AssertionError(part)

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--theme",required=True,choices=("light","dark"))
    p.add_argument("--out",required=True,type=Path)
    p.add_argument("--part",choices=("all","full","bt-finish","battery-full","stale","unavailable","unauthorized","sparse"),default="all")
    a=p.parse_args();safe_authentication();a.out.mkdir(parents=True,exist_ok=True)
    result={"theme":a.theme}
    for part in ("full","bt-finish","battery-full","stale","unavailable","unauthorized"):
        if a.part==part or (a.part=="all" and part not in ("bt-finish","battery-full")):
            result[part]=run_stage(a.theme,a.out/part,part)
            (a.out/part/"acceptance.json").write_text(json.dumps(result[part],ensure_ascii=False,indent=2)+"\n")
            print(f"PASS {a.theme}/{part}",flush=True)
    if a.part in ("all","sparse"):
        for profile in ("empty","absent","unavailable"):
            result[profile]=run_stage(a.theme,a.out/("battery-"+profile),"sparse",profile)
            (a.out/("battery-"+profile)/"acceptance.json").write_text(json.dumps(result[profile],ensure_ascii=False,indent=2)+"\n")
            print(f"PASS {a.theme}/{profile}",flush=True)
    (a.out/(a.part+"-acceptance.json")).write_text(json.dumps(result,ensure_ascii=False,indent=2)+"\n")
    print(json.dumps(result,ensure_ascii=False,indent=2),flush=True)

if __name__=="__main__":main()
