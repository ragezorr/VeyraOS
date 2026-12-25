#!/usr/bin/env python3
"""Private synthetic Wi-Fi fixture: remembering a new network must be explicit.
No real radios, connections, secrets or system profile mutations."""
import argparse
import tempfile
from pathlib import Path
from dock_stateful_live_smoke import native_run, safe_authentication
from settings_radio_battery_live_smoke import (
    RadioSettings, network_env, radio_intents, RADIO_KINDS, redact_check,
    CORRECT, unobscured)
from settings_pages_live_smoke import fast_text

def scenario(theme, output, permitted):
    output.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-wifi-remember.",dir="/tmp") as td:
        stage=Path(td)
        env=network_env(stage,theme)
        if permitted:env["VEYRA_SYSTEM_CONTROLS_FIXTURE_REMEMBER"]="1"
        with native_run(stage,env,output,"remember") as t:
            s=RadioSettings(t);s.start();unobscured(s)
            s.page_to("wifi");s.wait_radio({"wifi":True,"current":0})
            at=s.open_dialog("wifi-join",1)
            if not permitted:
                assert not any(m[1]=="remember-network" for m in s.current_radio_rows())
                s.cancel_dialog(at)
                s.close_app()
                return
            s.rrect("remember-network",after=at,wait=True)
            s.snapshot("remember-default-off")
            # Merely presenting the choice never saves a profile. Default
            # off submits the ordinary ephemeral join.
            s.rclick("submit",after=at);s.result("wifi-join",at,True)
            s.wait_radio({"wifi":True,"current":1},at)
            at=s.open_dialog("wifi-join",2)
            s.rrect("remember-network",after=at,wait=True)
            fast_text(t.ptr,CORRECT);s.settle()
            checkbox=s.rrect("remember-network",after=at)
            unchecked=s.raw(checkbox)
            s.rclick("remember-network",after=at)
            s.radio_no_write(at)
            s.wait(lambda:s.raw(checkbox)!=unchecked,"actual checkbox did not repaint")
            s.snapshot("remember-selected")
            s.rclick("submit",after=at);s.result("wifi-remember-join",at,True)
            s.wait_radio({"wifi":True,"current":2},at)
            s.change_radio("wifi-disconnect",{"wifi":True,"current":None},confirm=True)
            s.change_radio("wifi-join",{"wifi":True,"current":2},2)
            s.snapshot("reconnected-remembered")
            s.close_app();redact_check(s.trace())

if __name__=="__main__":
    p=argparse.ArgumentParser()
    p.add_argument("--out",type=Path,required=True)
    a=p.parse_args();safe_authentication();RADIO_KINDS.add("wifi-remember-join")
    for theme in ("light","dark"):
        for permitted in (True,False):
            scenario(theme,a.out/theme/("installed" if permitted else "ordinary"),permitted)
            print(f"PASS {theme} remember_allowed={permitted}",flush=True)
