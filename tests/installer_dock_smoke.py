#!/usr/bin/env python3
"""Actual private nested session: authentic installer Dock registration,
unbound same-binary peer, minimize/restore, Live, close, Spotlight reopening."""
import argparse,json,os,re,subprocess,tempfile,time
from pathlib import Path
from file_menu_smoke import prepare
from dock_stateful_live_smoke import safe_authentication
from native_control_capture import ROOT,wait_log,stop,verify_root_geometry
from nested_smoke import Pointer
from notification_motion_smoke import FrameProbe
from settings_pages_live_smoke import write_png
from notes_smoke import keys

ID="local.veyra.Installer"
def run(theme,out):
    out.mkdir(parents=True,exist_ok=False)
    with tempfile.TemporaryDirectory(prefix="veyra-installer-dock-") as td:
        stage=Path(td);env=prepare(stage,theme)
        env.pop("VEYRA_DOCK_SYSTEM_ITEMS",None)
        env.pop("VEYRA_NATIVE_LIFECYCLE",None)
        env.update(VEYRA_TEST_XVFB="1",VEYRA_CAPTURE_SIZE="1000x740",
            WINIT_X11_SCALE_FACTOR="1",VEYRA_REDUCE_MOTION="1",VEYRA_SYSTEM_CONTROLS="readonly",
            TMPDIR=str(stage),DBUS_SESSION_BUS_ADDRESS=f"unix:path={stage/'no-bus'}",DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={stage/'no-system-bus'}")
        cp=rogue=ptr=None;log=out/"compositor.log";rlog=out/"rogue.log"
        with log.open("w") as l,rlog.open("w") as r:
            try:
                cp=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop","--open-installer"],env=env,stdout=l,stderr=l,stdin=subprocess.DEVNULL)
                txt=wait_log(cp,log,"desktop frame ready 1000x740",30)
                sock=Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$",txt,re.M)[1])
                assert sock.is_socket() and sock.is_relative_to(stage/"runtime")
                wait_log(cp,log,"dock external mapped id="+ID,20)
                wait_log(cp,log,"installer step=Splash",20)
                pid=int(re.findall(r"installer registered pid=(\d+)",log.read_text())[-1])
                assert Path(f"/proc/{pid}/exe").resolve()==(ROOT/"target/debug/veyra-installer").resolve()
                ptr=Pointer();ptr.focus_outer();verify_root_geometry(ptr,(1000,740));probe=FrameProbe(ptr)
                def wait(pred,label,timeout=12):
                    deadline=time.monotonic()+timeout
                    while time.monotonic()<deadline:
                        if pred():return
                        assert cp.poll() is None,log.read_text()
                        time.sleep(.07)
                    raise AssertionError(label+"\n"+log.read_text()[-3000:])
                def step(name):
                    wait(lambda:f"installer step={name} " in log.read_text(),"missing step "+name)
                def dock():
                    entries=re.findall(fr"dock external slot id={re.escape(ID)} index=\d+ center=(\d+),(\d+)",log.read_text())
                    assert entries,log.read_text();return tuple(map(int,entries[-1]))
                def snap(name):
                    ptr.move(12,400);time.sleep(.35)
                    roi=(0,0,1000,740);write_png(out/(name+".png"),probe.read(roi),roi[2:])
                def focus_dock():
                    mark=log.read_text().count("dock external focus id="+ID)
                    ptr.click(*dock())
                    wait(lambda:log.read_text().count("dock external focus id="+ID)>mark,"Dock failed to focus trusted installer")
                snap("01-registered-splash")
                # A peer running the identical ELF and advertising the same ID
                # is NOT descended from the registered launch generation.
                rogue=subprocess.Popen([ROOT/"target/debug/veyra-installer"],env={**env,"WAYLAND_DISPLAY":str(sock),"VEYRA_INSTALLER_TRACE":"1"},stdout=r,stderr=r,stdin=subprocess.DEVNULL)
                wait_log(rogue,rlog,"installer step=Splash",15)
                assert log.read_text().count("installer registered pid=")==1
                time.sleep(.2);focus_dock();ptr.key("Return");step("Welcome")
                assert "installer step=Welcome" not in rlog.read_text()
                stop(rogue);rogue=None
                # Real minimize via the installer chrome, then restore same PID.
                ptr.click(72,60);wait_log(cp,log,"window state minimized app=external",15)
                snap("02-minimized-dock")
                focus_dock();snap("03-restored")
                assert Path(f"/proc/{pid}/exe").exists()
                ptr.key("Escape")
                wait(lambda:log.read_text().count("installer step=Splash ")>=2,"back to splash")
                ptr.click(100,545);step("Live")
                snap("04-live-installer-dock")
                assert "installer phase=" not in log.read_text()
                focus_dock()
                ptr.click(200,175)
                wait(lambda:log.read_text().count("installer step=Splash ")>=3,"return from Live")
                ptr.click(49,60)
                wait(lambda:not Path(f"/proc/{pid}").exists(),"installer process did not exit")
                wait_log(cp,log,"dock external unmapped id="+ID,15)
                time.sleep(.45)
                # Latest emitted layout revision no longer includes the app.
                last=log.read_text().rsplit("dock native order ",1)[-1]
                assert f"dock external slot id={ID}" not in last,last
                snap("05-closed-dock")
                anchor=re.findall(r"desktop spotlight anchor (\d+),(\d+)",log.read_text())[-1]
                ptr.click(*map(int,anchor));wait_log(cp,log,"desktop spotlight menu open=true",15)
                keys(ptr,"installer");time.sleep(.65)
                wait(lambda:re.search(r"spotlight results generation=\d+ native=\d+ apps=[1-9]",log.read_text())is not None,"installer absent from Spotlight")
                ptr.key("Return")
                wait(lambda:log.read_text().count("installer registered pid=")==2,"installer did not reopen")
                new=int(re.findall(r"installer registered pid=(\d+)",log.read_text())[-1])
                assert new!=pid
                wait(lambda:log.read_text().count("dock external mapped id="+ID)>=2,"reopened window not registered")
                snap("06-reopened")
                (out/"acceptance.json").write_text(json.dumps({"theme":theme,"verified_pid":pid,"reopened_pid":new,"unbound_same_binary_rejected":True,"same_pid_restore":True,"live_preserves_dock":True,"closed_icon_removed":True,"spotlight_reopened":True},indent=2))
                print("PASS registered Installer, spoof rejected, same-PID restore, Live, close/reactivate")
            finally:
                if ptr:ptr.close()
                if rogue:stop(rogue)
                if cp:stop(cp)
if __name__=="__main__":
    p=argparse.ArgumentParser();p.add_argument("--theme",choices=("light","dark"),required=True);p.add_argument("--out",required=True,type=Path);a=p.parse_args();safe_authentication();run(a.theme,a.out)
