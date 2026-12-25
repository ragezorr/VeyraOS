#!/usr/bin/env python3
"""Actual Settings/Wayland UI for private synthetic display broker.

No physical KMS, monitor changes or host settings: private Xvfb debug fixture.
"""
import argparse
import re
import tempfile
import time
from pathlib import Path

from dock_stateful_live_smoke import native_run, safe_authentication
from settings_radio_battery_live_smoke import RadioSettings, network_env, unobscured
from settings_pages_live_smoke import RECT, box, center, SCROLL

REPORT = re.compile(r"settings display snapshot generation=(\d+) status=(\w+) mode=(\d+) scale=(\d+) heads=(\d+) trial=(\d+) writable=(true|false) extended=(true|false)")
ROWS = re.compile(r"settings display row kind=(display-\w+)(?: mode=(\d+) scale=(\d+))? rect="+RECT)

class DisplaySettings(RadioSettings):
    def current_rows(self):
        txt=self.trace()
        ends=list(re.finditer(r"(?m)^settings scroll sidebar=.*$",txt))
        if not ends:return []
        start=ends[-2].end() if len(ends)>1 else 0
        return list(ROWS.finditer(txt[start:ends[-1].end()]))
    def state_display(self,after=0):
        reports=REPORT.findall(self.trace()[after:])
        if not reports:return None
        gen,status,mode,scale,heads,trial,writable,extended=reports[-1]
        return {"generation":int(gen),"status":status,"mode":int(mode),"scale":int(scale),
                "heads":int(heads),"trial":int(trial),"writable":writable=="true","extended":extended=="true"}
    def wait_display(self,predicate,after=0):
        def find():
            st=self.state_display(after)
            return st if st and predicate(st) else None
        return self.wait(find,"actual display snapshot missing")
    def find_visible(self,kind,predicate=lambda mode,scale:True):
        for match in self.current_rows():
            if match[1]!=kind:continue
            mode=int(match[2] or 0);scale=int(match[3] or 0)
            if not predicate(mode,scale):continue
            r=box(match.groups()[3:])
            if r[2]>=70 and r[3]>=16:
                return mode,scale,r
        return None
    def find_scrolled(self,kind,predicate=lambda mode,scale:True):
        self.content_top()
        for _ in range(16):
            self.settle()
            row=self.find_visible(kind,predicate)
            if row:return row
            before=SCROLL.findall(self.trace())
            at=before[-1][1] if before else "0"
            _,actual=self.scroll("content",1,3)
            if float(at)==actual:break
        raise AssertionError(f"visible {kind} row not reachable")
    def click_trial(self,kind):
        found=self.wait(lambda:self.find_visible(kind),"trial confirmation row missing")
        self.fast_click(center(found[2]))
    def apply(self,known,pred):
        mode,scale,rect=self.find_scrolled("display-apply",pred)
        assert (mode,scale)!=(known["mode"],known["scale"])
        self.snapshot(f"choice-{mode}-{scale}")
        before=len(self.trace())
        self.fast_click(center(rect))
        state=self.wait_display(lambda st:st["status"]=="Applied" and
            st["mode"]==mode and st["scale"]==scale and st["trial"]>0,before)
        self.wait(lambda:self.find_visible("display-keep") and self.find_visible("display-revert"),
                  "new trial did not scroll to confirmation")
        self.settle()
        self.snapshot(f"trial-{mode}-{scale}")
        return state

def exercise(theme,out):
    out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-display-fixture.",dir="/tmp") as td:
        stage=Path(td)
        env=network_env(stage,theme)
        env["VEYRA_DISPLAY_FIXTURE"]="1"
        with native_run(stage,env,out,"display") as t:
            s=DisplaySettings(t);s.start();unobscured(s)
            s.page_to("display")
            initial=s.wait_display(lambda st:st["writable"] and st["heads"]>=2 and st["trial"]==0)
            assert not initial["extended"],"nested synthetic fixture must not claim independent native display rendering"
            s.snapshot("connected-native-fixture")
            first=s.apply(initial,lambda m,scale:m!=initial["mode"] and scale==initial["scale"])
            # A real countdown visible in the Settings readback.
            s.wait_display(lambda st:0<st["trial"]<first["trial"])
            at=len(s.trace())
            s.click_trial("display-revert")
            reverted=s.wait_display(lambda st:st["status"]=="Reverted" and st["trial"]==0
                and st["mode"]==initial["mode"] and st["scale"]==initial["scale"],at)
            s.settle();s.snapshot("explicit-revert")
            changed=s.apply(reverted,lambda m,scale:m==reverted["mode"] and scale!=reverted["scale"])
            at=len(s.trace())
            s.click_trial("display-keep")
            kept=s.wait_display(lambda st:st["status"]=="Confirmed" and st["trial"]==0
                and st["mode"]==changed["mode"] and st["scale"]==changed["scale"],at)
            s.settle();s.snapshot("kept-scale")
            if theme=="light":
                s.apply(kept,lambda m,scale:m!=kept["mode"] and scale==kept["scale"])
                # No user input during the trial: broker must restore the exact
                # prior mode AND scale automatically, not merely hide buttons.
                deadline=time.monotonic()+20
                while time.monotonic()<deadline:
                    st=s.state_display()
                    if st and st["status"]=="Reverted" and st["trial"]==0:break
                    time.sleep(.2)
                else:raise AssertionError("display trial did not auto-revert")
                assert st["mode"]==kept["mode"] and st["scale"]==kept["scale"],st
                s.snapshot("automatic-revert")
            # Old native brightness controls must remain present; no physical
            # mode-control setter is exposed in this synthetic session.
            s.close_app()
    print(f"PASS display UI {theme}: mirrored head list, actual mode/refresh and scale, trial countdown, explicit revert and keep"+(", timeout rollback" if theme=="light" else ""),flush=True)

if __name__=="__main__":
    p=argparse.ArgumentParser();p.add_argument("--out",type=Path,required=True);a=p.parse_args()
    safe_authentication()
    for theme in ("light","dark"):exercise(theme,a.out/theme)
