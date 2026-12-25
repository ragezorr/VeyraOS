#!/usr/bin/env python3
"""Real Settings arrangement transactions over the private two-screen GPU backend.

No physical display access. A synthetic second screen's framebuffer is actually
rendered at selected resolution; a physical X11 mouse drives the native UI.
"""
import argparse
import re
import tempfile
import time
from pathlib import Path
import shutil

from dock_stateful_live_smoke import native_run,safe_authentication
from settings_display_live_smoke import DisplaySettings
from settings_radio_battery_live_smoke import network_env
from settings_pages_live_smoke import RECT,SCROLL,box,center
from notification_layout_live_smoke import wheel

SNAP=re.compile(r"settings layout snapshot primary=(\d+) extended=(true|false) placements=([^\n]+)")
ACTION=re.compile(r"settings display row kind=display-layout primary=(\d+) extended=(true|false) placements=(.*?) rect="+RECT)
PLACEMENT=re.compile(r"output: (\d+), mode: (\d+), scale_percent: (\d+) \}, x: (-?\d+), y: (-?\d+)")
MONITOR=re.compile(r"settings display monitor id=(\d+) rect="+RECT)
SELECT=re.compile(r"settings display select id=(\d+) rect="+RECT)
TRIAL=re.compile(r"settings display row kind=(display-keep|display-revert) rect="+RECT)
PRIMARY=(1000,670)

def parsed_snapshot(match):
    return int(match[1]),match[2]=="true",{row[0]:row[1:] for row in (tuple(map(int,p.split(":"))) for p in match[3].split(","))}

def parsed_action(match):
    raw=match[3]
    if raw.startswith("["):
        rows=(tuple(map(int,p.groups())) for p in PLACEMENT.finditer(raw))
    else:
        rows=(tuple(map(int,p.split(":"))) for p in raw.split(","))
    return int(match[1]),match[2]=="true",{row[0]:row[1:] for row in rows}

def clone_layout(layout,*,primary=None,extended=None,head=None,config=None):
    p,e,heads=layout
    out=heads.copy()
    if head is not None:out[head]=config
    return primary if primary is not None else p,extended if extended is not None else e,out

def dimensions(head,mode,scale):
    w,h=PRIMARY if head==1 or mode==2 else (800,600)
    return (w*100+scale//2)//scale,(h*100+scale//2)//scale

class ArrangementSettings(DisplaySettings):
    def __init__(self,t):
        super().__init__(t);self.arrangement=(1,True,{1:(1,100,0,0),2:(1,100,1000,0)})
        self.home_origin=None
    def mapped(self,x,y):
        primary,extended,heads=self.arrangement
        rects=[]
        for head,(mode,scale,ox,oy) in heads.items():
            if extended or head==primary:
                w,h=dimensions(head,mode,scale);rects.append((ox,oy,ox+w,oy+h))
        left=min(r[0] for r in rects);top=min(r[1] for r in rects)
        width=max(r[2] for r in rects)-left;height=max(r[3] for r in rects)-top
        return round((x-left)*1000/width),round((y-top)*670/height)
    def point(self,p,local=True):
        x,y=self.local(p) if local else p
        self.t.ptr.move(*self.mapped(x,y))
    def settle(self,park=True):
        time.sleep(.24)
    def scroll(self,side,delta,ticks=3):
        at=len(self.trace())
        local=(100,450) if side=="sidebar" else (self.size[0]-65,450)
        self.point(local)
        wheel(self.t.ptr,5 if delta>0 else 4,ticks)
        result=self.wait(lambda:SCROLL.findall(self.trace()[at:]) or None,"actual Settings scroll absent")
        self.settle();return tuple(map(float,result[-1]))
    def latest_section(self):
        txt=self.trace();ends=list(re.finditer(r"(?m)^settings scroll sidebar=.*$",txt))
        if not ends:return ""
        start=ends[-2].end() if len(ends)>1 else 0
        return txt[start:ends[-1].end()]
    def wait_layout(self,predicate,after=0):
        def read():
            matches=list(SNAP.finditer(self.trace()[after:]))
            if not matches:return None
            l=parsed_snapshot(matches[-1])
            return l if predicate(l) else None
        return self.wait(read,"requested authoritative layout snapshot missing")
    def install_layout(self,layout):
        self.arrangement=layout
        if self.home_origin is not None:
            # Settings stays on head 1 while both heads are independent. When
            # mirrored with head 1 as primary it stays in the same local work
            # area. This test changes only head 2 scale and returns primary 1
            # after the trial, so head 1 local geometry is stable.
            _,_,heads=layout;_,_,x,y=heads[1]
            self.origin=(self.home_origin[0]+x,self.home_origin[1]+y)
    def scrolled(self,pattern,predicate,parse=lambda m:m):
        self.content_top()
        for _ in range(20):
            self.settle()
            for m in pattern.finditer(self.latest_section()):
                candidate=parse(m)
                r=box(m.groups()[-4:]);cx,cy=center(r)
                # Don't click clipped rows or through the overlapping primary
                # Dock at the bottom of the 670px test framebuffer.
                if r[2]>=35 and r[3]>=15 and 55<=cy and cy+self.home_origin[1]<590 and predicate(candidate):
                    return candidate,r
            old=SCROLL.findall(self.trace())
            before=float(old[-1][1]) if old else 0.
            _,after=self.scroll("content",1,3)
            if before==after:break
        raise AssertionError("visible action not reachable: "+str(pattern.pattern))
    def select(self,head):
        _,r=self.scrolled(SELECT,lambda m:int(m[1])==head)
        self.fast_click(center(r));self.settle()
    def trial(self,predicate,decision="keep",*,timeout=False):
        requested,r=self.scrolled(ACTION,predicate,parsed_action)
        assert requested!=self.arrangement
        old=self.arrangement
        at=len(self.trace());self.fast_click(center(r))
        self.wait_display(lambda st:st["status"]=="Applied" and st["trial"]>0,at)
        applied=self.wait_layout(lambda l:l==requested,at);self.install_layout(applied)
        self.settle()
        if timeout:
            deadline=time.monotonic()+20
            while time.monotonic()<deadline:
                st=self.state_display()
                if st and st["status"]=="Reverted" and st["trial"]==0:break
                time.sleep(.15)
            else:raise AssertionError("layout timer did not restore old layout")
            restored=self.wait_layout(lambda l:l==old,at)
            self.install_layout(restored);return restored
        before=len(self.trace())
        _,r=self.scrolled(TRIAL,lambda m:m[1]=="display-"+decision)
        self.fast_click(center(r))
        status="Confirmed" if decision=="keep" else "Reverted"
        self.wait_display(lambda st:st["status"]==status and st["trial"]==0,before)
        expected=requested if decision=="keep" else old
        self.install_layout(self.wait_layout(lambda l:l==expected,before))
        return self.arrangement
    def drag_below(self):
        self.content_top();self.settle()
        rows={int(m[1]):box(m.groups()[-4:]) for m in MONITOR.finditer(self.latest_section())}
        assert {1,2}.issubset(rows),rows
        r=rows[2];scale=rows[1][2]/1000.
        start=center(r)
        end=(start[0]-round(1000*scale),start[1]+round(670*scale))
        old=self.arrangement
        at=len(self.trace())
        self.point(start);self.t.ptr.button(1)
        self.point(((start[0]+end[0])//2,(start[1]+end[1])//2))
        self.point(end);self.t.ptr.button(0)
        self.wait_display(lambda st:st["status"]=="Applied" and st["trial"]>0,at)
        arranged=self.wait_layout(lambda l:l[0]==1 and l[1] and l[2][2][3]==670,at)
        assert arranged[2][2][2]!=1000,arranged
        self.install_layout(arranged)
        before=len(self.trace());_,r=self.scrolled(TRIAL,lambda m:m[1]=="display-revert")
        self.fast_click(center(r))
        self.wait_display(lambda st:st["status"]=="Reverted",before)
        self.install_layout(self.wait_layout(lambda l:l==old,before))

def ppm_size(path):
    try:
        data=path.read_bytes()
    except FileNotFoundError:
        return None
    magic,size,maxval,rgba=data.split(b"\n",3)
    dims=tuple(map(int,size.split()))
    assert magic==b"P6" and maxval==b"255" and len(rgba)==dims[0]*dims[1]*3
    return dims

def exercise(theme,out):
    out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-extended-fixture.",dir="/tmp") as td:
        stage=Path(td)
        env=network_env(stage,theme)
        env.update(VEYRA_EXTENDED_TEST="1",VEYRA_EXTENDED_TEST_DIR=str(stage))
        with native_run(stage,env,out,"arrangement") as t:
            s=ArrangementSettings(t);s.start();s.home_origin=s.origin
            s.page_to("display")
            initial=s.wait_layout(lambda l:l==s.arrangement)
            s.wait_display(lambda st:st["writable"] and st["extended"] and st["heads"]==2)
            s.snapshot("initial")
            # Real secondary scale in the compositor; explicit rollback.
            s.select(2)
            s.trial(lambda l:l[0]==1 and l[1] and l[2][2][:2]==(1,125),decision="revert")
            assert s.arrangement==initial
            # New secondary mode actually re-allocates the reported GL target.
            changed=s.trial(lambda l:l[0]==1 and l[1] and l[2][2][:2]==(2,100))
            t.wait(lambda:ppm_size(stage/"secondary.ppm")==PRIMARY,"new secondary physical framebuffer size absent")
            shutil.copyfile(stage/"secondary.ppm",out/"mode-2-secondary.ppm")
            # A true mirror policy changes the logical topology and the
            # synthetic backend presents the actual primary mirror.
            at=len(t.trace())
            s.trial(lambda l:l[0]==1 and not l[1],decision="revert")
            assert "independent=false" in t.trace()[at:]
            assert s.arrangement==changed
            s.drag_below()
            assert s.arrangement==changed
            # Head 2 now has an actual same-size mode, allowing real primary
            # transfer without pretending to resize the Winit framebuffer.
            s.select(2)
            s.trial(lambda l:l[0]==2 and l[1],decision="revert")
            assert s.arrangement==changed
            # Full layout timeout, not just a primary config field.
            s.trial(lambda l:l[0]==1 and l[1] and l[2][2][:2]==(2,125),timeout=True)
            assert s.arrangement==changed
            s.snapshot("final")
    print(f"PASS real Settings layout {theme}: secondary scale rollback, mode kept, mirror rollback, arrangement drag, primary rollback, timeout",flush=True)

if __name__=="__main__":
    safe_authentication()
    p=argparse.ArgumentParser();p.add_argument("--out",type=Path,required=True)
    p.add_argument("--theme",choices=("light","dark"),default="light");a=p.parse_args()
    exercise(a.theme,a.out/a.theme)
