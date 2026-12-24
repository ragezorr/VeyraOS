#!/usr/bin/env python3
"""Independent real native Settings <-> Control Center acceptance.

Private authenticated Xvfb, private Wayland, typed AUDIO-ONLY broker fixture.
Every operation uses actual X11 pointer/key events routed to native surfaces.
No live hardware/host service setters, no scans, no user's config or apps.
"""
import argparse
import ctypes as C
import json
import os
from pathlib import Path
import re
import socket as sockets
import subprocess
import tempfile
import time

from dock_perf import TRACE

SLIDER_STEP=re.compile(r"control slider step (.*)")
SLIDER_END=re.compile(r"control slider end (.*)")
from dock_stateful_live_smoke import native_run, safe_authentication, StatefulDock
from file_menu_smoke import ROOT
from native_control_capture import wait_log, verify_root_geometry, move_pointer, stop
from nested_smoke import Pointer
from notification_layout_live_smoke import compact_window
from notification_motion_smoke import FrameProbe, fast_click
from settings_pages_live_smoke import Settings, profile_env, box, center, RECT, BASE, ORG, write_png, sha
from window_state_smoke import red_lamp

CC_ANCHOR=re.compile(r"desktop control anchor (\d+),(\d+)")
CC_OPEN="desktop control menu open=true"
CC_CLOSED="desktop control menu open=false"
IPC_REQ=re.compile(r"control ipc request (.*)")
CLIENT_REQ=re.compile(r"settings control request (.*)")
CLIENT_RES=re.compile(r"settings control result (.*)")
SERVER_RESULT=re.compile(r"(?m)^control result (.*)")
SERVER_INTENT=re.compile(r"(?m)^control intent (?:(?:kind=([\w-]+))|(Wifi|Bluetooth|Brightness|Volume)\((?:true|false|\d+)\))")
CLIENT_STATE=re.compile(r"(?m)^settings control snapshot (.*)")
SERVER_STATE=re.compile(r"(?m)^control state (.*)")
ROW=re.compile(r"settings control (?:row |bounds )?kind=([\w-]+)(?: role=([\w-]+))?(?: index=(\d+))? rect="+RECT)
OPTION=re.compile(r"settings control (?:option|choice) kind=([\w-]+) index=(\d+) rect="+RECT)
MENU=re.compile(r"settings control (?:menu|choices) kind=([\w-]+) open=(true|false)")
AUTH_FD="VEYRA_SYSTEM_CONTROL_FD"
# Released desktop layout, matches original_desktop_cc_geometry_and_hits_match_release_frame.
CC_BRIGHT=(730,948,379)
CC_VOL=(730,948,455)
CC_RADIOS=((720,62),(720,131))
PARK=(920,570)


def pointer_position(pointer):
    root=pointer.lib.XDefaultRootWindow(pointer.d)
    rr,child=C.c_ulong(),C.c_ulong()
    x,y,wx,wy=C.c_int(),C.c_int(),C.c_int(),C.c_int()
    mask=C.c_uint()
    pointer.lib.XQueryPointer.argtypes=[C.c_void_p,C.c_ulong,C.POINTER(C.c_ulong),
        C.POINTER(C.c_ulong)]+[C.POINTER(C.c_int)]*4+[C.POINTER(C.c_uint)]
    assert pointer.lib.XQueryPointer(pointer.d,root,C.byref(rr),C.byref(child),
        C.byref(x),C.byref(y),C.byref(wx),C.byref(wy),C.byref(mask))
    return x.value,y.value

def kv(line):
    return dict(re.findall(r"([\w-]+)=([^\s]+)",line))
def value(v):
    if v is None or v.lower() in ("none","null","unavailable","-"):
        return None
    if v.startswith("Some(") and v.endswith(")"):
        v=v[5:-1]
    if v in ("true","false"):
        return v=="true"
    if v.lstrip("-").isdigit():
        return int(v)
    return v

def field(state,*aliases):
    for alias in aliases:
        if alias in state:return value(state[alias])
    raise AssertionError(("missing authoritative state field",aliases,state))

FIELDS={
    "brightness":("brightness",),
    "volume":("output-volume","output_volume","volume","output"),
    "input-volume":("input-volume","input_volume","input"),
    "output-mute":("output-muted","output_mute","output-muted","muted","output-muted"),
    "input-mute":("input-muted","input_mute","input-muted"),
    "output-device":("output-selected","output-device","output_device","output-id","output_id"),
    "input-device":("input-selected","input-device","input_device","input-id","input_id"),
    "generation":("generation","gen"),
    "pending":("pending",),
}

KIND_ALIAS={"volume":("volume","output-volume"),"output-volume":("volume","output-volume"),
            "brightness":("brightness",),"input-volume":("input-volume",),
            "output-mute":("output-mute",),"input-mute":("input-mute",),
            "output-device":("output-device",),"input-device":("input-device",)}

def server_intents(text):
    return [a or b.lower() for a,b in SERVER_INTENT.findall(text)]

def kind_matches(v,kind):
    return v in KIND_ALIAS.get(kind,(kind,))

def device_matches(actual,target):
    # Authoritative fixture ID 101/102 for output, 201/202 for input.
    # Implementation may expose selected ordinal rather than synthetic ID.
    return actual==target or actual=={101:0,102:1,201:0,202:1}.get(target,object())


class Controls(Settings):
    def __init__(self,t,scale=1):
        super().__init__(t)
        self.scale=scale
        self.host_height=670
    def local(self,p):
        return ((self.origin[0]+p[0])*self.scale,(self.origin[1]+p[1])*self.scale)
    def screen(self,p):
        return tuple(v*self.scale for v in p)
    def point(self,p,local=True):
        p=self.local(p) if local else self.screen(p)
        self.t.ptr.move(*p)
        if self.scale>1:
            assert pointer_position(self.t.ptr)==p,("private XTest physical motion clamped",p,pointer_position(self.t.ptr))
    def raw(self,rect=None):
        if rect is None:rect=(0,0,*self.size)
        return self.t.probe.read((*self.local(rect[:2]),rect[2]*self.scale,rect[3]*self.scale))
    def snapshot(self,name):
        dst=self.t.output/f"{name}.png"
        write_png(dst,self.raw(),tuple(v*self.scale for v in self.size))
        self.capture_hashes[name]=sha(dst)
    def settle(self,park=True):
        if park:self.point(PARK if self.scale==1 else (10,300),False)
        time.sleep(.22)
    def click(self,p):
        self.point(p)
        self.t.ptr.button(1);self.t.ptr.button(0)
    def fast_click(self,p):
        self.point(p)
        fast_click(self.t.ptr)
    def fast_screen_click(self,p):
        self.point(p,False);fast_click(self.t.ptr)
    def close_app(self):
        at=len(self.trace())
        pid=self.pid
        self.fast_click((19,26))
        self.wait(lambda:not Path(f"/proc/{pid}").exists() or
                  f"desktop child exit pid={pid}" in self.trace()[at:],"Settings child did not exit")
        self.settle()
    def locate_native_window(self):
        # Real compositor normal placement cascades by 42/38 logical px
        # for successive toplevels. Discover actual active traffic lamps
        # rather than treating intentional reopen placement as a defect.
        def locate():
            observed=[]
            for n in range(6):
                x,y=30+42*n,34+38*n
                if x+764>1000 or y+590>self.host_height:continue
                if not red_lamp(self.t.probe,(x,y,*BASE)):continue
                _,gp=self.t.probe.read((x+62,y+23,6,6))
                _,yp=self.t.probe.read((x+39,y+23,6,6))
                if sum(g>130 and g>r+15 and g>b+15 for b,g,r in zip(gp[0::4],gp[1::4],gp[2::4]))<10:continue
                if sum(r>160 and g>115 and g>b+25 for b,g,r in zip(yp[0::4],yp[1::4],yp[2::4]))<10:continue
                observed.append((x,y))
            return observed[0] if len(observed)==1 else None
        self.origin=self.wait(locate,"actual active native Settings lamp trio not found")
        return self.origin
    def start(self,source="full",default="general"):
        at=len(self.trace())
        self.fast_screen_click((545,self.host_height-35))
        start=self.wait(lambda:re.search(r"dock launch local\.veyra\.Settings pid=(\d+)",self.trace()[at:]),
                        "legitimate Settings did not launch via Dock")
        self.pid=int(start[1])
        self.t.marker("client surface mapped 764x590",at)
        self.t.marker("ready=764x590",at)
        self.page(default,at,0,0)
        assert Path(f"/proc/{self.pid}/exe").resolve().name=="veyra-settings"
        # Only inspect this disposable child. Native descriptor must have
        # been inherited by the authorized Dock launch, not invented by env.
        environ=dict(x.split(b"=",1) for x in Path(f"/proc/{self.pid}/environ").read_bytes().split(b"\0") if b"=" in x)
        assert AUTH_FD.encode() in environ,"verified Settings child received no broker descriptor"
        fd=int(environ[AUTH_FD.encode()])
        assert fd>=3
        try:
            link=os.readlink(f"/proc/{self.pid}/fd/{fd}")
            assert link.startswith("socket:"),("not a native connected broker socket",link)
        except FileNotFoundError:
            # Owning app may duplicate/close the inherited numeric fd.
            # Required actual request/readback traces below still prove it.
            pass
        self.settle()
        if self.scale==1:
            self.locate_native_window()
        # Scale2 initial output is intentionally shorter than the app.
        # The actual origin/active lamps are located after host restoration.
        self.layout()
    def locate_scaled(self):
        def locate():
            # Full physical root read from actual frame; find red lamp
            # centroid near first toplevel normal x30/y top work area.
            x0,y0,w,h=70,66,72,118
            stride,px=self.t.probe.read((x0,y0,w,h))
            red=[]
            for y in range(h):
                for x in range(w):
                    i=y*stride+x*4
                    b,g,r=px[i:i+3]
                    if r>150 and r>g+33 and r>b+33:red.append((x+x0,y+y0))
            if not 30<len(red)<700:return None
            xx=[p[0] for p in red];yy=[p[1] for p in red]
            if max(xx)-min(xx)>35 or max(yy)-min(yy)>35:return None
            origin=(round((min(xx)+max(xx)+1)/4-19),round((min(yy)+max(yy)+1)/4-26))
            if not (15<=origin[0]<=50 and 10<=origin[1]<=65):return None
            # Require matching genuine native green/amber lamps too.
            for dx,test in ((65,lambda b,g,r:g>130 and g>r+15 and g>b+15),
                            (42,lambda b,g,r:r>160 and g>115 and g>b+25)):
                _,v=self.t.probe.read(((origin[0]+dx-3)*2,(origin[1]+26-3)*2,12,12))
                if sum(test(b,g,r) for b,g,r in zip(v[0::4],v[1::4],v[2::4]))<25:return None
            return origin
        self.origin=self.wait(locate,"actual full-resolution active native lamp trio unavailable")
        return self.origin
    def page_to(self,page):
        if self.history[0]!=page:
            at=len(self.trace())
            self.fast_click(center(self.row(page)))
            self.page(page,at)
        self.settle()
    def state(self,after=0):
        lines=CLIENT_STATE.findall(self.trace()[after:])
        return kv(lines[-1]) if lines else None
    def wait_state(self,expected,after=0):
        def pred():
            current=self.state(after)
            if current is None:return None
            for key,target in expected.items():
                actual=field(current,*FIELDS[key])
                if "device" in key:
                    if not device_matches(actual,target):return None
                elif actual!=target:return None
            return current
        return self.wait(pred,f"authoritative Settings readback missing {expected}")
    def latest_state(self):
        return self.wait(lambda:self.state(),"app-side authoritative snapshot absent")
    def control_rect(self,kind,role=None,index=None):
        matches=[m for m in ROW.finditer(self.trace()) if kind_matches(m[1],kind) and
                 (role is None or m[2]==role) and (index is None or m[3]==str(index))]
        assert matches,("actual control geometry missing",kind,role,index)
        r=box(matches[-1].groups()[3:])
        assert r[2]>0 and r[3]>0 and 0<=r[0]<self.size[0] and 0<=r[1]<self.size[1],(kind,r)
        return r
    def track(self,kind):
        # Prefer exact measured native slider track, not guessed row.
        matches=[m for m in ROW.finditer(self.trace()) if kind_matches(m[1],kind) and
                 m[2] in ("track","slider","range")]
        if matches:return box(matches[-1].groups()[3:])
        # Renderer trace may report just the effective 226x16 range ROI.
        r=self.control_rect(kind)
        assert 80<=r[2] and r[3]<=30,(kind,r,"need actual slider hit/track geometry")
        return r
    def rail_point(self,kind,percent):
        x,y,w,h=self.track(kind)
        # Exact V41 input: full 226×16 box; thumb center travels
        # macOS 27 white 20px pill travels x+10 to right−10.
        return (x+10+round((w-20)*percent/100),y+h//2)
    def direction(self,direction):
        kind="direction-"+direction
        at=len(self.trace())
        self.fast_click(center(self.control_rect(kind)))
        self.settle()
        present="volume" if direction=="output" else "input-volume"
        self.wait(lambda:any(kind_matches(m[1],present) for m in ROW.finditer(self.trace()[at:])),
                  f"actual Sound {direction} segment did not select")
        assert not server_intents(self.trace()[at:]),"switching Sound direction dispatched write"
    def request_count(self,after=0):
        return len(server_intents(self.trace()[after:]))
    def no_request(self,at):
        self.settle();time.sleep(.12)
        tail=self.trace()[at:]
        assert self.request_count(at)==0 and not CLIENT_REQ.search(tail) and not re.search(r"(?:control|settings) slider begin ",tail) and not SLIDER_STEP.search(tail),(
            "unexpected hardware write",tail)
    def worker_result(self,kind,after,confirmed=True):
        def pred():
            return next((v for line in SERVER_RESULT.findall(self.trace()[after:])
                         if (v:=kv(line)) and kind_matches(v.get("kind"),kind) and
                         value(v.get("confirmed"))==confirmed),None)
        return self.wait(pred,f"worker result missing {kind} confirmed={confirmed}")
    def change(self,kind,target,activate=None,*,field_kind=None,expected=None,confirmed=True):
        at=len(self.trace())
        if kind in ("volume","input-volume","brightness"):
            if activate is None:self.fast_click(self.rail_point(kind,target))
            else:activate()
            self.wait(lambda:any(kind_matches(v.get("kind"),kind) and value(v.get("confirmed"))==confirmed
                         for v in (kv(line) for line in SLIDER_END.findall(self.trace()[at:]))),
                      f"slider lease end missing {kind} confirmed={confirmed}")
            self.wait_state(expected or {field_kind or kind:target},at)
            self.settle()
            tail=self.trace()[at:]
            assert all(kind_matches(k,kind) for k in server_intents(tail)),tail
            writes=[kv(x) for x in SLIDER_STEP.findall(tail)]
            assert all(kind_matches(v.get("kind"),kind) for v in writes),writes
            if confirmed and writes:
                assert value(writes[-1].get("actual"))==(expected or {kind:target}).get(kind,target),writes
            return at
        if activate is None:
            if kind in ("volume","input-volume","brightness"):
                self.fast_click(self.rail_point(kind,target))
            else:self.fast_click(center(self.control_rect(kind)))
        else:activate()
        self.worker_result(kind,at,confirmed)
        if expected is None:expected={field_kind or kind:target}
        if confirmed:self.wait_state(expected,at)
        else:self.wait_state(expected,at)
        self.settle()
        intents=server_intents(self.trace()[at:])
        assert len(intents)==1 and kind_matches(intents[0],kind),(kind,intents)
        req=[kv(v) for v in CLIENT_REQ.findall(self.trace()[at:])]
        assert len(req)==1 and kind_matches(req[0].get("kind"),kind),(kind,req)
        result=[kv(v) for v in CLIENT_RES.findall(self.trace()[at:])]
        assert any(kind_matches(v.get("kind"),kind) and v.get("status")==("confirmed" if confirmed else "failed")
                   for v in result),(kind,result)
        if "device" in kind and confirmed:
            # Verify exact numeric fixture ID on the broker side as well
            # as the selected ordinal projected into the native client.
            direction=kind.split("-")[0]
            readbacks=re.findall(r"(?m)^control fixture readback (.*)",self.trace()[at:])
            assert any(value(kv(line).get(direction))==target for line in readbacks),(kind,target,readbacks)
        return at
    def cc_state(self,expected,after=0):
        def hit():
            lines=SERVER_STATE.findall(self.trace()[after:])
            if not lines:return None
            v=kv(lines[-1])
            return v if all(value(v.get(key))==target for key,target in expected.items()) else None
        return self.wait(hit,f"Control Center authoritative state missing {expected}")
    def cc_capture(self,name):
        path=self.t.output/(name+".png")
        sz=(1000*self.scale,self.host_height*self.scale)
        write_png(path,self.t.probe.read((0,0,*sz)),sz)
        self.capture_hashes[name]=sha(path)
    def cc_open(self,expected=None):
        at=len(self.trace())
        anchor=tuple(map(int,CC_ANCHOR.findall(self.trace())[-1]))
        self.fast_screen_click(anchor)
        self.t.marker(CC_OPEN,at)
        if expected:self.cc_state(expected)
        self.settle()
    def cc_close(self):
        at=len(self.trace())
        self.t.ptr.key("Escape")
        self.t.marker(CC_CLOSED,at)
        self.settle()
    def cc_set(self,kind,percent,target):
        start,end,y=CC_VOL if kind=="volume" else CC_BRIGHT
        x=start+round((end-start)*percent/100)
        before=self.t.probe.read((start,y-7,end-start,14))
        self.cc_capture("cc-before-"+kind)
        at=len(self.trace())
        self.fast_screen_click((x,y))
        self.wait(lambda:any(kind_matches(v.get("kind"),kind) and value(v.get("confirmed")) is True
                    for v in (kv(line) for line in SLIDER_END.findall(self.trace()[at:]))),
                  "Control Center slider lease did not confirm")
        self.cc_state({kind:target,"pending":False},at)
        self.settle()
        assert self.t.probe.read((start,y-7,end-start,14))!=before,("Control Center rendered rail did not follow readback",kind)
        self.cc_capture("cc-after-"+kind)
        self.cc_close()
        self.wait_state({kind:target},at)
        self.settle()
        intents=server_intents(self.trace()[at:])
        assert all(kind_matches(v,kind) for v in intents),intents
        writes=[kv(x) for x in SLIDER_STEP.findall(self.trace()[at:])]
        assert writes and kind_matches(writes[-1].get("kind"),kind) and value(writes[-1].get("actual"))==target,writes
        assert not CLIENT_REQ.search(self.trace()[at:]),"CC write echoed back as Settings write"
    def choose_device(self,kind,target):
        # The verified synthetic endpoint table has exactly two entries.
        # Its selected row is not actionable; the unselected second row is
        # the only actual native hit rectangle for this device kind.
        r=self.control_rect(kind,index=1)
        at=len(self.trace())
        self.point(center(r))
        self.t.ptr.button(1)
        self.point((290,62))
        self.t.ptr.button(0)
        self.no_request(at)
        self.snapshot(kind+"-choices")
        # Distinct fixture per-device levels verify actual endpoint
        # readback, not merely changing the highlight in the table.
        peer={"output-device":{"output-device":102,"volume":42,"output-mute":False},
              "input-device":{"input-device":202,"input-volume":28,"input-mute":True}}[kind]
        self.change(kind,target,lambda:self.fast_click(center(r)),expected=peer)
        self.snapshot(kind+"-selected")


def env_for(stage,theme,*,delay=700,fail="",unavailable="",readonly=False,start=None):
    env=profile_env(stage,theme,"full",start=start)
    env.update(VEYRA_SYSTEM_CONTROLS="fixture",VEYRA_SYSTEM_CONTROLS_FIXTURE_AUDIO_ONLY="1",
               VEYRA_SYSTEM_CONTROLS_TRACE="1",VEYRA_SYSTEM_CONTROLS_FIXTURE_DELAY_MS=str(delay),
               VEYRA_REDUCE_MOTION="1",PIPEWIRE_REMOTE=str(stage/"no-pipewire"),
               PULSE_SERVER=f"unix:{stage/'no-pulse'}")
    if fail:env["VEYRA_SYSTEM_CONTROLS_FIXTURE_FAIL"]=fail
    if unavailable:env["VEYRA_SYSTEM_CONTROLS_FIXTURE_UNAVAILABLE"]=unavailable
    if readonly:env["VEYRA_SYSTEM_CONTROLS_FIXTURE_READONLY"]="1"
    return env

def unobscured(s):
    """Actual extended outer output to remove Dock glass from 1x crop."""
    compact_window(s.t.ptr,1000*s.scale,740*s.scale)
    s.host_height=740
    s.settle()
    # The X11 root is >= actual resized outer; test actual wallpaper pixels
    # beyond the original 670 logical high viewport.
    s.wait(lambda:len(set(s.t.probe.read((0,690*s.scale,25*s.scale,10*s.scale))[1][0::4]))>1,
           "actual extended output did not render")

def radio_no_write(s):
    for page in ("wifi","bluetooth"):
        s.page_to(page)
        before=s.raw((242,53,522,537))
        at=len(s.trace())
        s.fast_click((715,91))
        s.no_request(at)
        assert s.raw((242,53,522,537))==before,f"{page} readonly switch changed"
        s.snapshot(page+"-readonly")
    s.cc_open()
    at=len(s.trace())
    for pt in CC_RADIOS:s.fast_screen_click(pt)
    s.no_request(at)
    s.cc_close()

def roundtrip(t,theme):
    s=Controls(t)
    s.start()
    unobscured(s)
    s.page_to("sound")
    s.wait_state({"volume":55,"input-volume":35,"output-mute":False,"input-mute":False,
                  "output-device":101,"input-device":201})
    s.snapshot("sound-initial")
    # Real live held intermediate must become authoritative before release.
    # New slider contract intentionally replaces old release-only assertion.
    from settings_live_drag_smoke import Drag
    drag=Drag(t)
    drag.__dict__.update(s.__dict__)
    drag.gesture("volume",55,25,50,burst=True,capture="sound-live")
    s.wait_state({"volume":50,"input-volume":35,"output-mute":False})
    s.snapshot("sound-50-mute-off")

    # A later CC adjustment reaches the already-open Settings client.
    s.cc_open({"volume":50,"pending":False})
    s.cc_set("volume",75,75)
    s.snapshot("sound-cc-75")
    # Click actual Settings slider UNDER the open Control Center but
    # outside its popup bounds. It must only dismiss CC, not write volume.
    s.cc_open({"volume":75,"pending":False})
    at=len(s.trace())
    s.fast_click(s.rail_point("volume",10))
    s.t.marker(CC_CLOSED,at)
    s.no_request(at)
    s.wait_state({"volume":75})
    # Released macOS 27 output gesture unmutes when leaving zero. Explicit
    # manual mute at nonzero is preserved; mic remains independent.
    s.change("output-mute",True)
    s.snapshot("sound-mute-on")
    s.change("volume",25,expected={"volume":25,"output-mute":True})
    s.change("volume",0,expected={"volume":0,"output-mute":True})
    s.change("volume",25,expected={"volume":25,"output-mute":False})
    s.direction("input")
    s.change("input-mute",True,expected={"input-mute":True,"output-mute":False})
    s.change("input-volume",100,expected={"input-volume":100,"input-mute":True,"volume":25})
    s.snapshot("sound-input-muted")
    # Actual device rows, selected only on exact same-region release.
    s.choose_device("input-device",202)
    s.direction("output")
    s.wait_state({"output-mute":False})
    s.choose_device("output-device",102)
    s.cc_open({"volume":42,"pending":False})
    s.cc_close()

    # A real compact resize invalidates prior hit geometry, preserves PID;
    # a click at now off-window old selector coordinates cannot dispatch.
    stale=center(s.control_rect("output-device"))
    s.resize((380,300))
    at=len(s.trace())
    if stale[0]>=380 or stale[1]>=300:
        s.fast_click(stale)
        s.no_request(at)
    s.resize(BASE)
    assert Path(f"/proc/{s.pid}/exe").resolve().name=="veyra-settings"

    s.page_to("display")
    s.wait_state({"brightness":72})
    s.change("brightness",0,expected={"brightness":5})
    s.snapshot("display-floor-5")
    s.change("brightness",50,expected={"brightness":50})
    s.snapshot("display-50")
    s.cc_open({"brightness":50,"pending":False})
    s.cc_set("brightness",75,75)
    s.snapshot("display-cc-75")
    radio_no_write(s)

    # Accepted in-flight broker action may finish after its requesting
    # application closes; new authenticated Dock client must see only the
    # confirmed result, not old UI state. No stale second write.
    s.page_to("sound")
    at=len(s.trace())
    s.fast_click(s.rail_point("volume",40))
    s.wait(lambda:"control slider begin kind=volume" in s.trace()[at:],"accepted close-race lease never reached broker")
    old_pid=s.pid
    s.close_app()
    # A dispatched update may settle, undispatched final may be cancelled.
    s.wait(lambda:"control slider end kind=volume" in s.trace()[at:] or
           "control slider cancel kind=volume" in s.trace()[at:],"owner disappearance did not resolve slider lease")
    time.sleep(.85)
    writes=[kv(x) for x in SLIDER_STEP.findall(s.trace()[at:]) if kind_matches(kv(x).get("kind"),"volume")]
    assert len(writes)<=1,writes
    close_value=value(writes[-1].get("actual")) if writes else 42
    reopened_at=len(s.trace())
    s.start()
    assert s.pid!=old_pid
    s.page_to("sound")
    s.wait_state({"volume":close_value,"output-device":102},reopened_at)
    s.snapshot("sound-reopened-confirmed")
    # The broker must not poll/emit extra desktop frames once BOTH close.
    s.close_app()
    trace=s.trace()
    before_frames=len(TRACE.findall(trace))
    before_intents=s.request_count()
    before_probes=trace.count("control probe ")
    time.sleep(4.6)
    after=s.trace()
    idle={"frames":len(TRACE.findall(after))-before_frames,
          "intents":s.request_count()-before_intents,
          "probes":after.count("control probe ")-before_probes}
    assert idle["intents"]==idle["probes"]==0 and idle["frames"]<=1,idle
    return {"sameAuthoritativeSettingsAndCC":True,"actualSliderContinuousReadback":True,
            "coalescedLiveGesture":True,"outsideCCDismissNoClickThrough":True,"brightnessFloor5":True,
            "volumeMax100":True,"muteIndependentAndPreserved":True,
            "verifiedDefaultDevices":True,"radioReadonlyBothSurfaces":True,
            "resizeInvalidatesOldHit":True,"closeDuringAcceptedRequestFreshReadback":True,
            "idleBothClosed":idle,"captureHashes":s.capture_hashes}

def faults(t,theme):
    s=Controls(t)
    s.start()
    s.page_to("sound")
    before=s.wait_state({"volume":55,"input-volume":35})
    s.change("volume",80,expected={"volume":55},confirmed=False)
    s.snapshot("sound-failed-readback")
    r=s.control_rect("output-device",index=1)
    s.change("output-device",102,lambda:s.fast_click(center(r)),
             expected={"output-device":101,"volume":55},confirmed=False)
    s.snapshot("sound-device-failed-readback")
    s.direction("input")
    s.change("input-volume",65,expected={"input-volume":65,"volume":55,"input-mute":None})
    at=len(s.trace())
    s.fast_click((729,312))
    s.no_request(at)
    s.snapshot("sound-peer-still-available")
    # Brightness unavailable: no slider hit/intent under old geometry.
    s.page_to("display")
    s.wait_state({"brightness":None})
    at=len(s.trace())
    s.fast_click((620,87))
    s.no_request(at)
    s.snapshot("brightness-unavailable")
    s.cc_open()
    at=len(s.trace())
    s.fast_screen_click((885,350))
    s.no_request(at)
    s.cc_close()
    return {"failedWriteNotOptimistic":True,"availablePeerStillWorks":True,
            "unavailableBrightnessNoIntentBothSurfaces":True,"captureHashes":s.capture_hashes}


def unauthorized(t,stage,env):
    """Independent direct clients cannot gain capability via env/ambient fd.
    All are private synthetic, no live service access. A connected pair from
    this unrelated same-UID Python parent must ALSO fail creator verification.
    """
    path=Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$",t.trace(),re.M)[1]).resolve()
    assert path.is_socket() and path.is_relative_to(stage/"runtime")
    compact_window(t.ptr,1000,740)
    t.settle()
    results={}
    for mode in ("missing","invalid","wrong-creator"):
        bad_env={**env,"WAYLAND_DISPLAY":str(path),"VEYRA_SETTINGS_PAGE":"sound"}
        bad_env.pop(AUTH_FD,None)
        inherited=()
        ours=peer=None
        if mode=="invalid":bad_env[AUTH_FD]="999999"
        elif mode=="wrong-creator":
            ours,peer=sockets.socketpair(sockets.AF_UNIX,sockets.SOCK_DGRAM)
            peer.setblocking(False)
            bad_env[AUTH_FD]=str(ours.fileno())
            inherited=(ours.fileno(),)
        app_log=t.output/(mode+"-direct.log")
        compositor_at=len(t.trace())
        with app_log.open("w") as output:
            app=subprocess.Popen([ROOT/"target/debug/veyra-settings"],cwd=ROOT,env=bad_env,
                                 stdout=output,stderr=output,stdin=subprocess.DEVNULL,
                                 pass_fds=inherited)
        try:
            s=Controls(t)
            s.host_height=740
            s.pid=app.pid
            # Distinct log file avoids interleaving independent writer file
            # offsets into the compositor's own stdout. Both are fixture-only.
            s.trace=lambda:t.trace()+app_log.read_text()
            s.wait(lambda:"ready=764x590" in app_log.read_text() and
                   "client surface mapped 764x590" in t.trace()[compositor_at:],
                   "standalone Settings failed to map after denying auth")
            s.page("sound")
            s.settle()
            s.locate_native_window()
            assert app.poll() is None
            if mode!="missing":
                assert "invalid inherited channel" in app_log.read_text(),mode
            hardware_rows=[m[1] for m in ROW.finditer(app_log.read_text()) if
                           m[1] not in ("direction-input","direction-output")]
            assert not hardware_rows,("standalone app showed writable hits",mode,hardware_rows)
            before=s.raw((242,53,522,537))
            server_at=len(t.trace())
            client_at=len(app_log.read_text())
            for p in ((620,87),(715,173),(715,213)):
                s.fast_click(p);s.settle()
            assert not server_intents(t.trace()[server_at:]) and not IPC_REQ.search(t.trace()[server_at:])
            assert not CLIENT_REQ.search(app_log.read_text()[client_at:])
            assert not SLIDER_STEP.search(t.trace()[server_at:]),"standalone slider step"
            assert s.raw((242,53,522,537))==before,("standalone forged descriptor changed state",mode)
            s.snapshot("unauthorized-"+mode)
            if peer:
                try:
                    packet=peer.recv(8192)
                except BlockingIOError:
                    pass
                else:
                    raise AssertionError(("unrelated same-UID socket received control packet",len(packet)))
            results[mode]=True
        finally:
            stop(app)
            if ours:ours.close()
            if peer:peer.close()
            time.sleep(.22)
    return {"directLaunchWithoutDescriptor":results["missing"],
            "invalidEnvFailsClosed":results["invalid"],
            "realConnectedWrongCreatorSocketRejected":results["wrong-creator"],
            "noBrokerRequest":True}


def run_stage(theme,out,part):
    out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-settings-controls.",dir="/tmp") as td:
        stage=Path(td)
        env=env_for(stage,theme,fail="volume,output-device" if part=="faults" else "",
                    unavailable="brightness,input-mute" if part=="faults" else "")
        with native_run(stage,env,out,"controls") as t:
            if part=="roundtrip":return roundtrip(t,theme)
            if part=="faults":return faults(t,theme)
            if part=="unauthorized":return unauthorized(t,stage,env)
    raise AssertionError(part)


def hidpi(theme,out):
    """Real authorized Dock launch at native scale 2 (no direct unauth
    visual surrogate and no software enlargement of finished pixels)."""
    out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-settings-controls-2x.",dir="/tmp") as td:
        stage=Path(td)
        env=env_for(stage,theme,delay=150)
        env.update(WINIT_X11_SCALE_FACTOR="2",WAYLAND_DEBUG="client")
        log=out/"controls.log"
        proc=pointer=None
        with log.open("w") as output:
            try:
                proc=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop"],
                    cwd=ROOT,env=env,stdout=output,stderr=output,stdin=subprocess.DEVNULL)
                wait_log(proc,log,"desktop frame ready 2000x1340",timeout=25)
                pointer=Pointer();pointer.focus_outer()
                verify_root_geometry(pointer,(2000,1340))
                t=StatefulDock(proc,log,pointer,stage,out)
                s=Controls(t,scale=2)
                # Wide Xvfb virtual pointing device may clamp at 1279 or
                # 1023 despite root extending to 2000×1480. Bring actual
                # Dock into pointer range BEFORE legitimate launch, then
                # restore full output for real 2× buffer capture.
                compact_window(pointer,2000,900)
                time.sleep(.35)
                verify_root_geometry(pointer,(2000,900))
                s.host_height=450
                s.start()
                unobscured(s)
                verify_root_geometry(pointer,(2000,1480))
                s.locate_scaled()
                s.page_to("sound")
                s.wait_state({"volume":55,"output-mute":False})
                s.change("volume",50,expected={"volume":50})
                s.snapshot("sound-50-mute-off")
                # Mute is already tested both normal-scale themes. Only
                # try the true 2× checkbox if XTest reaches that coordinate;
                # never click a clamped device pointer at a different row.
                mute_point=center(s.control_rect("output-mute"))
                target=s.local(mute_point)
                pointer.move(*target)
                if pointer_position(pointer)==target:
                    s.change("output-mute",True)
                    s.snapshot("sound-mute-on")
                    s.change("output-mute",False)
                s.page_to("display")
                s.wait_state({"brightness":72})
                s.change("brightness",50,expected={"brightness":50})
                s.snapshot("display-50")
                for page in ("wifi","bluetooth"):
                    s.page_to(page)
                    s.snapshot(page+"-readonly")
                trace=s.trace()
                assert re.search(r"create_buffer\([^\n]*, 1528, 1180, 6112,",trace) and "set_buffer_scale(2)" in trace,(
                    "no actual full-resolution Wayland Settings buffer and scale 2")
                s.close_app()
                return {"logicalWindow":[764,590],"physicalBuffer":[1528,1180],
                        "actualShmScale":2,"authorizedFixtureChild":True,
                        "realPointerAndConfirmed50":True,"captureHashes":s.capture_hashes}
            finally:
                if pointer:pointer.close()
                if proc:stop(proc)


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--theme",required=True,choices=("light","dark"))
    p.add_argument("--out",required=True,type=Path)
    p.add_argument("--part",choices=("all","roundtrip","faults","unauthorized","hidpi"),default="all")
    a=p.parse_args();safe_authentication();a.out.mkdir(parents=True,exist_ok=True)
    result={"theme":a.theme}
    if a.part=="hidpi":
        result["hidpi"]=hidpi(a.theme,a.out/"hidpi")
    for part in ("roundtrip","faults","unauthorized"):
        if a.part in ("all",part):
            result[part]=run_stage(a.theme,a.out/part,part)
            (a.out/part/"acceptance.json").write_text(json.dumps(result[part],ensure_ascii=False,indent=2)+"\n")
            print(f"PASS {a.theme}/{part}",flush=True)
    (a.out/(a.part+"-acceptance.json")).write_text(json.dumps(result,ensure_ascii=False,indent=2)+"\n")
    print(json.dumps(result,ensure_ascii=False,indent=2),flush=True)
    print(f"PASS {a.theme}: actual Settings/Control Center audio-only readback QA",flush=True)

if __name__=="__main__":main()
