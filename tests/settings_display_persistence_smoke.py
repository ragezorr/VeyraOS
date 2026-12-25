#!/usr/bin/env python3
"""Private Xvfb end-to-end save/restore using the production layout writer."""
import argparse
from pathlib import Path
import stat
import tempfile
import shutil

from dock_stateful_live_smoke import native_run,safe_authentication
from settings_radio_battery_live_smoke import network_env
from settings_pages_live_smoke import center
from settings_display_layout_live_smoke import ArrangementSettings,ACTION,parsed_action,ppm_size,PRIMARY

def exercise(out):
    out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-extended-fixture.",dir="/tmp") as td:
        stage=Path(td)
        env=network_env(stage,"light")
        env.update(VEYRA_EXTENDED_TEST="1",VEYRA_EXTENDED_TEST_DIR=str(stage),VEYRA_TEST_SAVE_LAYOUT="1")
        saved_file=stage/"config/veyra/display-layout"
        with native_run(stage,env,out,"save") as t:
            s=ArrangementSettings(t);s.start();s.home_origin=s.origin;s.page_to("display")
            initial=s.wait_layout(lambda l:l==s.arrangement)
            assert not saved_file.exists(),"initial defaults persisted without confirmation"
            s.select(2)
            kept=s.trial(lambda l:l[0]==1 and l[1] and l[2][2][:2]==(2,100))
            t.wait(lambda:saved_file.is_file(),"confirmed layout not persisted")
            assert kept!=initial
            assert stat.S_IMODE(saved_file.stat().st_mode)==0o600 and not saved_file.is_symlink()
            original=saved_file.read_bytes()
            # Explicit Revert must preserve the previous confirmed layout.
            s.trial(lambda l:l[0]==1 and l[1] and l[2][2][:2]==(2,125),decision="revert")
            assert saved_file.read_bytes()==original
            # A second trial is deliberately left pending when we close
            # this disposable process. It may never replace the saved bytes.
            pending,r=s.scrolled(ACTION,lambda l:l[0]==1 and not l[1],parsed_action)
            at=len(s.trace());s.fast_click(center(r))
            s.wait_display(lambda st:st["status"]=="Applied" and st["trial"]>0,at)
            s.install_layout(s.wait_layout(lambda l:l==pending,at))
            assert saved_file.read_bytes()==original
            shutil.copyfile(saved_file,out/"confirmed-layout")
        assert saved_file.read_bytes()==original
        # Fresh compositor instance with the same private config directory:
        # it must actually select the confirmed secondary mode, never the
        # unconfirmed mirror proposal or rejected scale.
        with native_run(stage,env,out,"restore") as t:
            t.wait(lambda:"independent=true output=2 size=1000x670" in t.trace(),
                   "new compositor did not restore the confirmed real scene")
            t.wait(lambda:ppm_size(stage/"secondary.ppm")==PRIMARY,
                   "restored physical secondary texture dimensions wrong")
            s=ArrangementSettings(t);s.install_layout(kept);s.start();s.home_origin=s.origin
            s.page_to("display")
            restored=s.wait_layout(lambda l:l==kept)
            assert restored!=pending and saved_file.read_bytes()==original
            s.snapshot("restored-settings")
            shutil.copyfile(stage/"secondary.ppm",out/"restored-secondary.ppm")
    print("PASS actual layout persistence: confirmed mode only, rejected+pending trial unchanged, fresh compositor restores exact layout and real secondary GL dimensions",flush=True)

if __name__=="__main__":
    safe_authentication()
    p=argparse.ArgumentParser();p.add_argument("--out",type=Path,required=True)
    exercise(p.parse_args().out)
