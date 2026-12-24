#!/usr/bin/env python3
"""Independent native Settings pages/input/worker QA, private Xvfb only.

Native Rust client and its real Wayland buffers are used. All demonstrated
hardware and radio names are typed synthetic fixtures guarded by the app's
private-debug gate. No host settings, network scan, device or audio mutation.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

from dock_perf import TRACE
from dock_stateful_live_smoke import native_run, safe_authentication
from file_menu_smoke import prepare
from notification_layout_live_smoke import compact_window, wheel
from notification_motion_smoke import fast_click
from notes_smoke import chord
from window_edge_resize_smoke import RESIZE, drag
from window_state_smoke import red_lamp

PAGES=("wifi","bluetooth","general","appearance","display","sound","battery","notifications")
DOMAINS={"wifi":"wifi","bluetooth":"bluetooth","general":"about","display":"display",
         "sound":"sound","battery":"battery"}
ORG=(30,34)
BASE=(764,590)
PARK=(920,570)
RECT=r"(-?\d+(?:\.\d+)?),(-?\d+(?:\.\d+)?) (\d+(?:\.\d+)?)x(\d+(?:\.\d+)?)"
PAGE=re.compile(r"settings page=(\w+) back=(\d+) forward=(\d+)")
ROWS=re.compile(r"settings row page=(\w+) rect="+RECT)
SEARCH=re.compile(r"settings search results=(\d+)")
SCROLL=re.compile(r"settings scroll sidebar=(\d+(?:\.\d+)?) content=(\d+(?:\.\d+)?)")
REQUEST=re.compile(r"settings probe request domain=(\w+) generation=(\d+)")
WORKER=re.compile(r"settings probe worker domain=(\w+) generation=(\d+) worker=true")
COMPLETE=re.compile(r"settings probe complete domain=(\w+) generation=(\d+) applied=(true|false)")
SOURCE=re.compile(r"settings data source=(\w+)")
SEARCH_RECT=re.compile(r"settings search rect="+RECT)
BACK_RECT=re.compile(r"settings history back="+RECT)
FORWARD_RECT=re.compile(r"settings history forward="+RECT)
HISTORY_RECT=re.compile(r"settings history back="+RECT+r" forward="+RECT)
LINK_RECT=re.compile(r"settings link page=(\w+) rect="+RECT)


def box(g):
    return tuple(round(float(v)) for v in g)


def center(r):
    x,y,w,h=r
    return x+w//2,y+h//2


def write_png(path,raw,wh):
    stride,pixels=raw
    w,h=wh
    assert stride==w*4,(stride,wh)
    subprocess.run(["ffmpeg","-nostdin","-v","error","-y","-f","rawvideo",
                    "-video_size",f"{w}x{h}","-pixel_format","bgr0",
                    "-i","pipe:0","-frames:v","1","-threads","1",str(path)],
                   input=pixels,check=True,timeout=10)


def fast_text(ptr,text):
    for ch in text:
        if ch.isupper():
            ptr.hold_key("Shift_L",1)
            ptr.key(ch.lower())
            ptr.hold_key("Shift_L",0)
        else:
            ptr.key({" ":"space","-":"minus","\n":"Return"}.get(ch,ch))


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


class Settings:
    def __init__(self,t):
        self.t=t
        self.origin=ORG
        self.size=BASE
        self.pid=None
        self.history=None
        self.visible_rows={}
        self.capture_hashes={}
    def trace(self):
        return self.t.trace()
    def wait(self,pred,complaint):
        return self.t.wait(pred,complaint)
    def settle(self,park=True):
        if park:
            self.t.ptr.move(*PARK)
        self.t.settle(park=False)
    def local(self,point):
        return self.origin[0]+point[0],self.origin[1]+point[1]
    def click(self,point):
        self.t.ptr.click(*self.local(point))
    def fast_click(self,point):
        fast_click(self.t.ptr,self.local(point))
    def raw(self,rect=None):
        if rect is None:
            rect=(0,0,*self.size)
        return self.t.probe.read((*self.local(rect[:2]),*rect[2:]))
    def snapshot(self,name):
        if self.t.output:
            path=self.t.output/f"{name}.png"
            write_png(path,self.raw(),self.size)
            self.capture_hashes[name]=sha(path)
    def outside(self):
        return self.t.probe.read((890,85,95,435))
    def layout(self):
        """Observed visible sidebar rows. Use trace geometry first; test
        layout hit coordinates by real pointer input, not app internals."""
        latest={}
        for m in ROWS.finditer(self.trace()):
            latest[m[1]]=box(m.groups()[1:])
        assert latest,"Settings did not emit actual visible sidebar geometry"
        self.visible_rows=latest
        return latest
    def row(self,page,after=None):
        matches=[m for m in ROWS.finditer(self.trace()[after or 0:]) if m[1]==page]
        assert matches,f"no actual row geometry for {page}"
        r=box(matches[-1].groups()[1:])
        x,y,w,h=r
        assert 0<=x and 0<=y and x+w<=self.size[0] and y+h<=self.size[1] and w>0 and h>0,(page,r,self.size)
        return r
    def latest_page(self):
        matches=PAGE.findall(self.trace())
        return (matches[-1][0],int(matches[-1][1]),int(matches[-1][2])) if matches else None
    def page(self,name,after=0,back=None,forward=None):
        def hit():
            matches=PAGE.findall(self.trace()[after:])
            if not matches:
                return None
            p,b,f=matches[-1]
            return (p,int(b),int(f)) if p==name and (back is None or int(b)==back) and (
                forward is None or int(f)==forward) else None
        self.history=self.wait(hit,f"real settings page {name} not selected")
        return self.history
    def source(self,name):
        report=self.wait(lambda:SOURCE.search(self.trace()),"typed Settings fixture source missing")
        assert report[1]==name,(report.group(0),name)
    def start(self,source,default="general"):
        at=len(self.trace())
        self.t.ptr.click(545,635)
        started=self.wait(lambda:re.search(r"dock launch local\.veyra\.Settings pid=(\d+)",self.trace()[at:]),
                          "real native Settings did not launch")
        self.pid=int(started[1])
        self.t.marker("client surface mapped 764x590",at)
        self.t.marker("ready=764x590",at)
        self.source(source)
        self.page(default,at,0,0)
        self.wait(lambda:red_lamp(self.t.probe,(*self.origin,*self.size)),"native Settings window not drawn")
        self.settle()
        assert Path(f"/proc/{self.pid}/exe").resolve().name=="veyra-settings"
        self.layout()
        if default in DOMAINS:
            self.ready_data(default,at)
    def ready_data(self,page,after=0):
        if page not in DOMAINS:
            return None
        domain=DOMAINS[page]
        def done():
            requests=[int(g) for d,g in REQUEST.findall(self.trace()[after:]) if d==domain]
            finished=[int(g) for d,g,a in COMPLETE.findall(self.trace()[after:]) if d==domain and a=="true"]
            if finished and (not requests or requests[-1] in finished):
                return finished[-1]
            return None
        # A domain snapshot may be reused on immediate navigation.
        # If route generates no new request, only an already observed domain
        # completion is acceptable, never count a phantom/undelivered state.
        if any(d==domain and a=="true" for d,g,a in COMPLETE.findall(self.trace())) and not any(
                d==domain for d,g in REQUEST.findall(self.trace()[after:])):
            return None
        generation=self.wait(done,f"{page}: typed data worker did not apply")
        assert (domain,str(generation)) in WORKER.findall(self.trace()),(domain,generation)
        self.settle()
        return generation
    def navigate(self,name,*,snap=None,back=None,forward=None):
        before=self.raw((int(self.size[0]*.32),53,int(self.size[0]*.68)-1,self.size[1]-53)) if self.size[0]>=620 else None
        old=self.history
        at=len(self.trace())
        self.click(center(self.row(name)))
        if old and old[0]==name:
            # Redundant click does not push a duplicate history node.
            self.settle()
            assert self.latest_page()==old,(name,old,self.latest_page())
        else:
            self.page(name,at,back,forward)
        self.ready_data(name,at)
        self.settle()
        if old and old[0]!=name and before is not None:
            assert self.raw((int(self.size[0]*.32),53,int(self.size[0]*.68)-1,self.size[1]-53))!=before,(
                "page route changed but actual native content did not paint",name,old)
        if snap:
            self.snapshot(snap)
    def search_rect(self):
        m=list(SEARCH_RECT.finditer(self.trace()))
        if m:
            return box(m[-1].groups())
        # Explicit V41 shell bounds at 764x590. Compact tests require the
        # actual renderer trace, not a guessed location.
        assert self.size==BASE,"compact search geometry trace required"
        return (11,53,219,28)
    def history_rect(self,forward):
        m=list(HISTORY_RECT.finditer(self.trace()))
        if m:
            return box(m[-1].groups()[4:8] if forward else m[-1].groups()[:4])
        matches=list((FORWARD_RECT if forward else BACK_RECT).finditer(self.trace()))
        if matches:
            return box(matches[-1].groups())
        assert self.size==BASE
        return (281 if forward else 254,13,27,29)
    def history_click(self,is_forward,page,back,forward):
        at=len(self.trace())
        self.click(center(self.history_rect(is_forward)))
        self.page(page,at,back,forward)
        self.ready_data(page,at)
        self.settle()
    def query(self,text,expected,*,clear=True):
        at=len(self.trace())
        self.click(center(self.search_rect()))
        if clear:
            chord(self.t.ptr,"a")
            self.t.ptr.key("BackSpace")
        fast_text(self.t.ptr,text)
        match=self.wait(lambda:(m if (m:=SEARCH.findall(self.trace()[at:])) and int(m[-1])==expected else None),
                        f"actual search results not {expected} for fixture query")
        self.settle(park=False)
        # Searching/filtering does not request a hardware/network probe.
        assert not REQUEST.search(self.trace()[at:]),"editing search started a system probe"
        return at
    def clear_search(self,expected=10,escape=False):
        at=len(self.trace())
        self.click(center(self.search_rect()))
        if escape:
            self.t.ptr.key("Escape")
        else:
            chord(self.t.ptr,"a")
            self.t.ptr.key("BackSpace")
        self.wait(lambda:(m if (m:=SEARCH.findall(self.trace()[at:])) and int(m[-1])==expected else None),
                  "actual search clear failed")
        self.settle()
    def scroll(self,side,delta,ticks=3):
        at=len(self.trace())
        if side=="sidebar":
            local=(self.size[0]//2,75) if self.size[0]<520 else (100,self.size[1]-35)
        else:
            local=(self.size[0]-65,self.size[1]-28)
        self.t.ptr.move(*self.local(local))
        wheel(self.t.ptr,5 if delta>0 else 4,ticks)
        result=self.wait(lambda:SCROLL.findall(self.trace()[at:]) or None,"actual Settings scroll trace absent")
        self.settle()
        return tuple(float(v) for v in result[-1])
    def resize(self,target):
        at=len(self.trace())
        x,y=self.origin
        w,h=self.size
        tw,th=target
        start=(x+w-2,y+h-2)
        end=(x+tw-2,y+th-2)
        through=((start[0]+end[0])//2,(start[1]+end[1])//2)
        drag(self.t.ptr,start,through,end)
        match=self.wait(lambda:next((m for m in RESIZE.finditer(self.trace()[at:]) if (
                        m[1]=="local.veyra.Settings" and m[6]=="false")),None),
                        "actual Settings edge resize didn't commit")
        xx,yy,ww,hh=map(int,match.groups()[1:5])
        assert (xx,yy,ww,hh)==(x,y,*target),match.group(0)
        self.size=target
        self.origin=(xx,yy)
        self.settle()
        self.wait(lambda:red_lamp(self.t.probe,(*self.origin,*self.size)),"resized native controls not drawn")
        assert Path(f"/proc/{self.pid}/exe").exists()
    def idle(self,seconds=.8):
        self.settle()
        trace=self.trace()
        frame_count=len(TRACE.findall(trace))
        requests=len(REQUEST.findall(trace))
        body=self.raw()
        time.sleep(seconds)
        after=self.trace()
        additional_frames=len(TRACE.findall(after))-frame_count
        additional_probes=len(REQUEST.findall(after))-requests
        assert additional_probes==0,"static page scheduled unnecessary probes"
        assert self.raw()==body,"static Settings frame changed on idle"
        # Minute clock rollover or topbar system status may independently
        # submit one desktop frame; no continuous Settings redraw loop.
        assert additional_frames<=1,("unnecessary idle frames",additional_frames)
        return {"additionalDesktopFrames":additional_frames,"additionalSystemProbes":additional_probes}
    def read_only(self,name,point=None):
        """No appearance writes or page changes from clicking a read-only control."""
        assert self.history[0]==name
        assert name in DOMAINS and name!="general"
        self.settle()
        # Compare only the actual value/content pane: a genuine search-field
        # focus/caret dismissal must not be confused with a changed system
        # value. Normal-width page body starts after the V41 31.5% sidebar.
        left=round(self.size[0]*.315) if self.size[0]>=620 else 0
        top=53 if self.size[0]>=620 else 140
        body=(left,top,self.size[0]-left,self.size[1]-top)
        before=self.raw(body)
        cfg=self.t.catalog/"appearance"
        theme=cfg.read_bytes()
        at=len(self.trace())
        if point is None:
            point=(self.size[0]-45,87)
        self.click(point)
        self.t.ptr.move(*self.local((self.size[0]-75,88)))
        self.t.ptr.button(1)
        self.t.ptr.move(*self.local((self.size[0]-135,88)))
        self.t.ptr.button(0)
        self.t.ptr.key("2")
        self.settle()
        assert self.latest_page()==self.history and cfg.read_bytes()==theme,(
            "read-only controls acted like writable theme or navigation controls",name)
        assert not PAGE.search(self.trace()[at:]),"read-only control navigated"
        assert not REQUEST.search(self.trace()[at:]),"read-only click initiated unexpected probe"
        assert self.raw(body)==before,("click/drag altered rendered read-only values",name)
        assert not re.search(r"(?m)^theme=|^settings write",self.trace()[at:]),self.trace()[at:]
        return True


def profile_env(stage,theme,profile,*,delay=0,start=None,gate=True):
    env=prepare(stage,theme)
    env.update(VEYRA_SETTINGS_TRACE="1",VEYRA_PERF_TRACE="1",
               VEYRA_SETTINGS_DATA_FIXTURE=profile,
               DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={stage/'no-system-bus'}",
               DBUS_SESSION_BUS_ADDRESS=f"unix:path={stage/'no-session-bus'}",
               XKB_DEFAULT_LAYOUT="us",XKB_DEFAULT_VARIANT="")
    if gate:
        env["VEYRA_TEST_XVFB"]="1"
    else:
        env.pop("VEYRA_TEST_XVFB",None)
    if start:
        env["VEYRA_SETTINGS_PAGE"]=start
    if delay:
        env["VEYRA_SETTINGS_DATA_FIXTURE_DELAY_MS"]=str(delay)
    return env


def full(t,theme):
    s=Settings(t)
    s.start("full")
    # Raise the actual window 9px, so its 590px crop cannot include the
    # physical Dock glass/icons at the bottom of the 670px output.
    # This is a real Alt-drag of the toplevel, not manipulation of pixels.
    start=s.local((400,25))
    t.ptr.move(*start)
    t.ptr.hold_key("Alt_L",1)
    try:
        t.ptr.button(1)
        t.ptr.move(start[0],start[1]-9)
        t.ptr.button(0)
    finally:
        t.ptr.hold_key("Alt_L",0)
    s.settle()
    moved=(ORG[0],ORG[1]-9)
    s.wait(lambda:red_lamp(t.probe,(*moved,*BASE)) and not red_lamp(t.probe,(*ORG,*BASE)),
           "native Settings move did not expose unobscured screenshot")
    s.origin=moved
    s.snapshot("general")
    baseline_sidebar={page:s.row(page) for page in PAGES}
    history0=s.history
    assert history0==("general",0,0),history0
    # Disabled initial history Back is a true no-op.
    at=len(s.trace())
    s.click(center(s.history_rect(False)))
    s.settle()
    assert s.latest_page()==history0 and not PAGE.search(s.trace()[at:])

    # Actual press on one row and release on a different one must not
    # switch either page. Row selection occurs only on matching release.
    at=len(s.trace())
    t.ptr.move(*s.local(center(baseline_sidebar["wifi"])))
    t.ptr.button(1)
    t.ptr.move(*s.local(center(baseline_sidebar["bluetooth"])))
    t.ptr.button(0)
    s.settle()
    assert s.latest_page()==history0 and not PAGE.search(s.trace()[at:])

    # Search filters actual visible rows, not just drawn text.
    at=len(s.trace())
    chord(s.t.ptr,"f")
    fast_text(s.t.ptr,"wlan")
    s.wait(lambda:(m if (m:=SEARCH.findall(s.trace()[at:])) and int(m[-1])==1 else None),
           "Ctrl+F did not truly focus editable search")
    assert not REQUEST.search(s.trace()[at:]),"query alone probed hardware"
    s.query("Wi-Fi",1)
    s.snapshot("search-one")
    at=len(s.trace())
    s.click(center(baseline_sidebar["notifications"]))
    s.settle()
    assert s.latest_page()==history0 and not PAGE.search(s.trace()[at:]),"hidden nav row received click"
    s.query("zzqxx",0)
    s.snapshot("search-zero")
    at=len(s.trace())
    s.click(center(baseline_sidebar["wifi"]))
    s.settle()
    assert s.latest_page()==history0 and not PAGE.search(s.trace()[at:]),"empty search hit hidden page"
    s.clear_search(escape=True)
    s.query("Wi-Fi",1)
    at=len(s.trace())
    t.ptr.key("Return")
    s.page("wifi",at,1,0)
    s.ready_data("wifi",at)
    # Search UI may retain query like V41; clear explicitly so full row
    # list is visible during all page captures.
    if SEARCH.findall(s.trace())[-1]!="10":
        s.clear_search()
    s.snapshot("wifi")
    assert s.read_only("wifi")
    idle_wifi=s.idle()
    s.navigate("bluetooth",snap="bluetooth",back=2,forward=0)
    assert s.read_only("bluetooth")
    s.navigate("display",snap="display",back=3,forward=0)
    assert s.read_only("display",point=(s.size[0]-155,87))
    s.history_click(False,"bluetooth",2,1)
    at=len(s.trace())
    t.ptr.hold_key("Alt_L",1)
    try:
        t.ptr.key("Right")
    finally:
        t.ptr.hold_key("Alt_L",0)
    s.page("display",at,3,0)
    s.ready_data("display",at)
    s.settle()
    at=len(s.trace())
    t.ptr.hold_key("Alt_L",1)
    try:
        t.ptr.key("Left")
    finally:
        t.ptr.hold_key("Alt_L",0)
    s.page("bluetooth",at,2,1)
    s.ready_data("bluetooth",at)
    s.settle()
    # Branching navigation discards former forward target.
    s.navigate("sound",snap="sound",back=3,forward=0)
    assert s.read_only("sound",point=(s.size[0]-155,87))
    at=len(s.trace())
    s.click(center(s.history_rect(True)))
    s.settle()
    assert s.latest_page()==("sound",3,0) and not PAGE.search(s.trace()[at:])
    s.navigate("battery",snap="battery")
    assert s.read_only("battery")
    # Actual refresh button is a getter only: one additional typed probe,
    # same page, unchanged final rendered values and private appearance file.
    # Battery history now occupies the original refresh coordinates.
    # Scroll to the actual visible getter geometry; no guessed clicks.
    at=len(s.trace())
    s.scroll("content",1,40)
    refresh=s.wait(lambda:next((m for m in re.finditer(r"settings refresh rect="+RECT,s.trace()[at:]) if float(m[4])>=24),None),
                   "actual refresh button is not visible at bottom")
    hit=box(refresh.groups())
    before=s.raw((242,53,522,537))
    theme_bytes=(t.catalog/"appearance").read_bytes()
    at=len(s.trace())
    s.click(center(hit))
    generation=s.ready_data("battery",at)
    assert generation is not None
    s.settle()
    assert REQUEST.findall(s.trace()[at:])==[("battery",str(generation))]
    assert s.latest_page()==s.history and (t.catalog/"appearance").read_bytes()==theme_bytes
    assert s.raw((242,53,522,537))==before,"explicit refresh changed stable fixture values"
    s.navigate("general")
    s.snapshot("general-return")

    # The General page's actual visual links route to the same native pages.
    # Use trace geometry when renderer supplies it (not invented coordinates).
    links=list(LINK_RECT.finditer(s.trace()))
    if any(m[1]=="appearance" for m in links):
        hit=box([m for m in links if m[1]=="appearance"][-1].groups()[1:])
        at=len(s.trace())
        s.click(center(hit))
        s.page("appearance",at)
        s.settle()
    else:
        # V41-aligned General body starts at y=66, 139px hero +
        # 74px first group + 12px gap +15px section +5px gap.
        # First actual link spans y=312..350 within the content pane.
        at=len(s.trace())
        s.click((450,331))
        s.page("appearance",at)
        s.settle()
    s.snapshot("appearance")
    saved=t.catalog/"appearance"
    expected="dark" if theme=="light" else "light"
    at=len(s.trace())
    s.t.ptr.key("2" if expected=="dark" else "1")
    s.t.marker("theme="+expected,at)
    s.wait(lambda:saved.read_text().strip()==expected,"approved theme action didn't persist privately")
    at=len(s.trace())
    s.t.ptr.key("1" if theme=="light" else "2")
    s.t.marker("theme="+theme,at)
    s.wait(lambda:saved.read_text().strip()==theme,"restore fixture theme")
    s.settle()
    assert s.history[0]=="appearance"
    s.navigate("notifications",snap="notifications")
    # Notifications remains the real existing page/trace, not a new fake
    # placeholder. The dedicated old private D-Bus regression covers writes.
    assert "notifications=overview" in s.trace()
    assert s.idle()["additionalSystemProbes"]==0
    # Same-height compact reference: native minimum width is 380, while
    # V41 dialog on its 390px viewport is 374×576. Preserve real pixels.
    s.resize((380,576))
    for term,page in (("Wi-Fi","wifi"),("general","general")):
        s.query(term,1)
        at=len(s.trace())
        t.ptr.key("Return")
        s.page(page,at)
        s.ready_data(page,at)
        if SEARCH.findall(s.trace())[-1]!="10":
            s.clear_search()
        s.snapshot("compact-reference-"+page)
    s.resize(BASE)
    assert Path(f"/proc/{s.pid}").exists()
    return {"fullFixtureAllNativePages":True,"searchHiddenEmptyAndKeyboard":True,
            "navigationHistoryAndBranch":True,"crossRowReleaseNoMisroute":True,
            "readOnlyControlsDoNotWrite":True,"explicitRefreshOneGetter":True,
            "appearanceThemePrivateWrites":True,
            "notificationsExistingOverview":True,"idleWifi":idle_wifi,
            "nativeWindow":list(s.size),"samePid":s.pid,"captureHashes":s.capture_hashes}


def long_profile(t,theme):
    s=Settings(t)
    s.start("long",default="wifi")
    s.snapshot("long-wifi-top")
    outside=s.outside()
    # Scroll content only; fixed header and sidebar must remain pixel-exact.
    fixed=s.raw((0,0,BASE[0],53))
    before=s.raw((242,74,BASE[0]-242,BASE[1]-74))
    side,content=s.scroll("content",1,12)
    assert content>0 and side==0,(side,content)
    assert s.raw((0,0,BASE[0],53))==fixed,"scroll repainted fixed header incorrectly"
    assert s.raw((242,74,BASE[0]-242,BASE[1]-74))!=before,"long list did not visibly scroll"
    assert s.outside()==outside,"overflow escaped native window"
    s.snapshot("long-wifi-scrolled")
    side,content=s.scroll("content",-1,40)
    assert content==0,"return to top failed"
    s.navigate("bluetooth",snap="long-bluetooth")

    # Resize the actual xdg toplevel down to its advertised native limit,
    # not a cropped preview of a larger window.
    s.resize((380,300))
    def clean_nav_gap():
        # Actual full two-row nav ends at logical y88, page header at
        # y97. No cropped third-row colored icons/pills may leak into the gap.
        _,px=s.raw((2,89,376,7))
        colors=zip(px[0::4],px[1::4],px[2::4])
        count=sum((g>r+23 and g>b+23) or (r>g+30 and r>b+30) or
                  (b>r+35 and b>g+35) for b,g,r in colors)
        assert count==0,("compact nav painted clipped colored sliver",count)
    clean_nav_gap()
    s.snapshot("compact-long-bluetooth")
    # Compact contains real scrollable sidebar and a separate page body.
    side,content=s.scroll("sidebar",1,8)
    assert side==26,("compact sidebar did not expose exactly two complete later rows",side)
    clean_nav_gap()
    for page in ("battery","notifications"):
        row=s.row(page)
        assert row[3]==24 and row[1]+row[3]<=88,(page,row)
    s.snapshot("compact-sidebar-scrolled")
    s.query("Wi-Fi",1)
    at=len(s.trace())
    t.ptr.key("Return")
    s.page("wifi",at)
    s.ready_data("wifi",at)
    if SEARCH.findall(s.trace())[-1]!="10":
        s.clear_search()
    s.snapshot("compact-wifi-top")
    side,content=s.scroll("content",1,10)
    assert content>0,"compact content did not scroll"
    s.snapshot("compact-wifi-scrolled")
    s.resize(BASE)
    s.snapshot("long-wifi-restored")
    assert Path(f"/proc/{s.pid}/exe").resolve().name=="veyra-settings"
    return {"longRealContentScroll":True,"fixedHeaderAndNoOverflow":True,
            "compactActualWindow380x300":True,"separateSidebarAndContentScroll":True,
            "compactCleanTwoRowClipAndCompleteFinalRows":True,
            "compactKeyboardSearchNavigation":True,"restoredSamePid":True}


def sparse(t,profile):
    s=Settings(t)
    s.start(profile,default="wifi")
    s.snapshot(f"{profile}-wifi")
    assert s.read_only("wifi")
    for page in ("bluetooth","general","display","sound","battery"):
        s.navigate(page,snap=f"{profile}-{page}")
        if page!="general":
            assert s.read_only(page)
    return {"source":profile,"allSparsePagesActual":True,"snapshotHashes":s.capture_hashes,"idle":s.idle()}


def delayed(t):
    s=Settings(t)
    s.start("full",default="appearance")
    old=s.history
    at=len(s.trace())
    # Fast physical clicks avoid deliberate Python sleeps; the private
    # worker delay is 500ms. Observe actual UI switch while this worker
    # still runs, then reject its stale generation.
    s.fast_click(center(s.row("wifi")))
    s.page("wifi",at)
    worker=s.wait(lambda:WORKER.search(s.trace()[at:]),"delayed actual worker start absent")
    assert worker[1]=="wifi",worker.group(0)
    generation=worker[2]
    assert not any(g==generation for d,g,a in COMPLETE.findall(s.trace()[at:])),(
        "fixture delay completed before responsive-navigation test")
    back_at=len(s.trace())
    s.fast_click(center(s.row("appearance")))
    s.page("appearance",back_at)
    s.wait(lambda:(m if (m:=COMPLETE.search(s.trace()[at:])) and m[2]==generation else None),
           "stale worker result never drained")
    result=[(d,g,a) for d,g,a in COMPLETE.findall(s.trace()[at:]) if g==generation][-1]
    assert result==("wifi",generation,"false"),result
    assert s.history[0]=="appearance"
    s.snapshot("worker-cancelled-appearance")
    # The actual request was dispatched by worker, the UI switched while
    # it was sleeping, and stale data did not repaint another section.
    return {"workerOffMainThread":True,"uiNavigatedBeforeWorkerCompleted":True,
            "staleGenerationDiscarded":True,"idleAfterCancel":s.idle()}


def gate_denied(t):
    s=Settings(t)
    s.start("unavailable",default="wifi")
    s.snapshot("fixture-gate-denied")
    # No fixture when test marker absent. App fails closed (unavailable),
    # and does not fall back to actual host radio/device data.
    assert SOURCE.findall(s.trace())==["unavailable"],s.trace()
    return {"ungatedFixtureRejected":True,"noHostFallback":True}



def visual(t,theme):
    """Actual matching reference-scale crops, with larger host output to
    prevent even the compositor Dock penumbra entering the Settings crop.
    No change to the native window size or the screenshot pixels."""
    s=Settings(t)
    s.start("full")
    compact_window(t.ptr,1000,740)
    # Confirm actual physical pixels are drawn beyond the old 670px output.
    s.settle()
    def extended():
        try:
            stride,pixels=t.probe.read((0,690,25,10))
            return len(set(pixels[0::4]))>1 and stride==100
        except Exception:
            return False
    s.wait(extended,"actual outer 1000x740 desktop not drawn")
    s.snapshot("general")
    for page in ("wifi","bluetooth","appearance","display","sound","battery","notifications"):
        s.navigate(page,snap=page)
    s.resize((380,576))
    for term,page in (("Wi-Fi","wifi"),("general","general")):
        s.query(term,1)
        at=len(s.trace())
        t.ptr.key("Return")
        s.page(page,at)
        s.ready_data(page,at)
        if SEARCH.findall(s.trace())[-1]!="10":
            s.clear_search()
        s.snapshot("compact-reference-"+page)
    return {"actualExtendedOutput":True,"captureHashes":s.capture_hashes}


def run_stage(theme,output,profile,func,*,delay=0,start=None,gate=True):
    output.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-settings-qa.",dir="/tmp") as work:
        stage=Path(work)
        env=profile_env(stage,theme,profile,delay=delay,start=start,gate=gate)
        with native_run(stage,env,output,"settings") as t:
            return func(t)


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--theme",required=True,choices=("light","dark"))
    p.add_argument("--out",required=True,type=Path)
    p.add_argument("--part",choices=("all","full","long","sparse","delayed","gate","visual"),default="all")
    a=p.parse_args()
    safe_authentication()
    a.out.mkdir(parents=True,exist_ok=True)
    report={"theme":a.theme}
    if a.part=="visual":
        report["visual"]=run_stage(a.theme,a.out/"visual","full",lambda t:visual(t,a.theme))
    if a.part in ("all","full"):
        report["full"]=run_stage(a.theme,a.out/"full","full",lambda t:full(t,a.theme))
    if a.part in ("all","long"):
        report["long"]=run_stage(a.theme,a.out/"long","long",lambda t:long_profile(t,a.theme),start="wifi")
    if a.part in ("all","sparse"):
        for profile in ("empty","absent","unavailable"):
            report[profile]=run_stage(a.theme,a.out/profile,profile,lambda t,p=profile:sparse(t,p),start="wifi")
        # Sparse states must render *different* actual pages; avoid fake
        # connected labels or one hardcoded unavailable view for all.
        for page in DOMAINS:
            hashes={report[p]["snapshotHashes"].get(f"{p}-{page}") for p in ("empty","absent","unavailable")}
            if page in ("wifi","bluetooth"):
                assert len(hashes)==3,("empty, no-adapter and unavailable visual states conflated",page,hashes)
    if a.part in ("all","delayed"):
        report["delayed"]=run_stage(a.theme,a.out/"delayed","full",delayed,delay=500,start="appearance")
    if a.part in ("all","gate"):
        report["gate"]=run_stage(a.theme,a.out/"gate","full",gate_denied,start="wifi",gate=False)
    (a.out/("visual-acceptance.json" if a.part=="visual" else "acceptance.json")).write_text(json.dumps(report,ensure_ascii=False,indent=2)+"\n")
    print(json.dumps(report,ensure_ascii=False,indent=2))
    print(f"PASS {a.theme}: isolated native Settings pages, navigation, typed data and workers")

if __name__=="__main__":main()
