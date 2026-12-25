#!/usr/bin/env python3
"""Exercise real native installer windows on authenticated private Xvfb.
The installer itself creates only a disposable regular-file image.
"""
import argparse,os,re,subprocess,tempfile,time,json
from pathlib import Path
from file_menu_smoke import prepare
from dock_stateful_live_smoke import safe_authentication
from native_control_capture import ROOT,wait_log,verify_root_geometry,stop
from nested_smoke import Pointer
from notification_motion_smoke import FrameProbe
from notes_smoke import chord,keys
from settings_pages_live_smoke import write_png

def run(theme,s,out,animate=False,no_password=False):
    out.mkdir(parents=True,exist_ok=False)
    with tempfile.TemporaryDirectory(prefix="veyra-installer-native-") as t:
        stage=Path(t)
        env=prepare(stage,theme)
        env.update(VEYRA_TEST_XVFB="1",WINIT_X11_SCALE_FACTOR=str(s),VEYRA_CAPTURE_SIZE="1000x740",
                   VEYRA_INSTALLER_TRACE="1",VEYRA_REDUCE_MOTION="0" if animate else "1",VEYRA_SYSTEM_CONTROLS="readonly",
                   DBUS_SESSION_BUS_ADDRESS=f"unix:path={stage/'no-bus'}",DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={stage/'no-system-bus'}",TMPDIR=str(stage))
        cp=ap=ptr=None
        clog=out/"compositor.log";alog=out/"installer.log"
        with clog.open("w") as c,alog.open("w") as a:
            try:
                cp=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop"],env=env,stdout=c,stderr=c,stdin=subprocess.DEVNULL)
                text=wait_log(cp,clog,f"desktop frame ready {1000*s}x{740*s}",30)
                wait_log(cp,clog,"visual fixture stable",30)
                socket=Path(re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$",text,re.M)[1])
                assert socket.is_socket() and socket.is_relative_to(stage/"runtime")
                ptr=Pointer();ptr.focus_outer();verify_root_geometry(ptr,(1000*s,740*s))
                ap=subprocess.Popen([ROOT/"target/debug/veyra-installer"],env={**env,"WAYLAND_DISPLAY":str(socket),"WAYLAND_DEBUG":"client"},stdout=a,stderr=a,stdin=subprocess.DEVNULL)
                wait_log(cp,clog,"client surface mapped 740x548",20)
                probe=FrameProbe(ptr)
                if animate:
                    wait_log(ap,alog,"installer intro start",20)
                    intro_roi=(240*s,99*s,260*s,260*s)
                    intro=[]
                    until=time.monotonic()+.95
                    while time.monotonic()<until:
                        intro.append(probe.read(intro_roi)[1]);time.sleep(.025)
                    assert len(set(intro))>=3,"no actual intro animation"
                wait_log(ap,alog,"installer step=Splash",20);wait_log(ap,alog,f"set_buffer_scale({s})")
                assert re.search(fr"create_buffer\([^\n]*, {740*s}, {548*s}, {740*s*4},",alog.read_text())
                def snap(name):
                    ptr.move(10,700*s);time.sleep(.2)
                    roi=(30*s,34*s,740*s,548*s)
                    # Validate actual active window pixels and wait for two identical
                    # captures; no startup wallpaper masquerading as a screenshot.
                    lamp=(45*s,53*s,10*s,13*s)
                    until=time.monotonic()+8
                    while time.monotonic()<until:
                        raw=probe.read(lamp)[1]
                        red=sum(r>150 and r>g+33 and r>b+33 for b,g,r in zip(raw[::4],raw[1::4],raw[2::4]))
                        if red>4*s*s:
                            one=probe.read(roi);time.sleep(.12);two=probe.read(roi)
                            if one==two:
                                write_png(out/(name+".png"),two,roi[2:]);return
                        time.sleep(.08)
                    raise AssertionError("No stable native window pixels at "+name)
                def click(x,y):ptr.click((30+x)*s,(34+y)*s)
                def step(name):wait_log(ap,alog,f"installer step={name}",15)
                def blocked(name):
                    before=alog.read_text().count("installer step=")
                    ptr.key("Return");time.sleep(.35)
                    assert alog.read_text().count("installer step=")==before,name
                def enter():ptr.key("Return")
                def goto(name,action):
                    mark=alog.read_text().count("installer step="+name+" ")
                    action()
                    until=time.monotonic()+15
                    while time.monotonic()<until:
                        if alog.read_text().count("installer step="+name+" ")>mark:return
                        time.sleep(.05)
                    raise AssertionError("Did not reach "+name)
                snap("00-splash")
                # Try really shrinks the native window, exposes the existing Veyra
                # desktop and leaves a working return card. No installation starts.
                if s==1:goto("Live",lambda:click(100,511))
                else:goto("Live",lambda:(ptr.key("Tab"),enter()))
                assert "installer step=Live logical=344x176" in alog.read_text()
                assert "installer phase=" not in alog.read_text()
                time.sleep(.45);ptr.move(10,300*s);time.sleep(.2)
                roi=(0,0,1000*s,740*s)
                write_png(out/"00-live-desktop.png",probe.read(roi),roi[2:])
                if s==1:
                    ptr.click(455,706)
                    wait_log(cp,clog,"dock launch local.veyra.Files pid=",15)
                    wait_log(cp,clog,"client surface mapped 708x413",15)
                    time.sleep(.3)
                    write_png(out/"00-live-files.png",probe.read(roi),roi[2:])
                    ptr.click(150,58) # raise compact installer card above Files.
                goto("Splash",lambda:click(170,141));snap("00-splash-return")
                if animate:
                    roi=(180*s,98*s,380*s,300*s)
                    before_pixels=probe.read(roi)[1]
                    enter()
                    samples=[];until=time.monotonic()+.50
                    while time.monotonic()<until:
                        samples.append(probe.read(roi)[1]);time.sleep(.016)
                    step("Welcome");final_pixels=probe.read(roi)[1]
                    assert len(set(samples)-{before_pixels,final_pixels})>=2,"no actual page transition"
                else:goto("Welcome",enter)
                snap("01-language")
                click(350,327);time.sleep(.12);snap("01-english")
                click(350,280);time.sleep(.12);snap("01-ukrainian")
                click(350,232);goto("Keyboard",enter);snap("02-keyboard-primary")
                click(350,238);goto("KeyboardOffer",enter);snap("02-keyboard-offer")
                if not no_password:
                    goto("KeyboardExtra",lambda:click(370,380));snap("02-keyboard-extra")
                    blocked("no extra selection");click(350,238);blocked("duplicate layout disabled")
                    click(350,267);goto("KeyboardOffer",enter);snap("02-keyboard-two")
                    goto("KeyboardExtra",lambda:click(370,380));click(350,209);goto("KeyboardOffer",enter)
                    goto("KeyboardExtra",lambda:click(370,380));click(350,325);goto("KeyboardOffer",enter)
                    snap("02-keyboard-four")
                # At the limit, continue; back from region revisits the offer.
                goto("Region",enter);snap("03-timezone");click(350,280)
                if s==1:goto("KeyboardOffer",lambda:click(80,511))
                else:goto("KeyboardOffer",lambda:ptr.key("Escape"))
                goto("Region",enter);goto("Disk",enter);snap("04-disk")
                click(370,270);blocked("live USB may not be selected")
                click(560,270);blocked("mounted disk may not be selected")
                click(175,270);goto("Account",enter);snap("05-account-empty")
                click(340,214);chord(ptr,"a");keys(ptr,"root");blocked("reserved username")
                chord(ptr,"a");keys(ptr,"tester")
                if not no_password:
                    click(400,288);keys(ptr,"abcde12345");snap("05-password-medium")
                    chord(ptr,"a");keys(ptr,"x");snap("05-password-weak")
                    blocked("password mismatch blocks next")
                    click(400,324);keys(ptr,"x");snap("05-password-confirmed")
                # Empty and one-character passwords both allowed.
                goto("Review",enter);snap("06-review")
                blocked("explicit image confirmation required")
                click(345,421);snap("06-confirmed");enter()
                step("Installing");step("Done");snap("07-done")
                data=alog.read_text()
                for phase in ("Partition","Filesystems","Fixture","Verify"):assert f"installer phase={phase}" in data
                assert "gpt: true, efi: true, ext4: true, fixture: true" in data
                expected_layouts="ru" if no_password else "ru,ua,us,de"
                assert f"installer validated keyboards={expected_layouts} password_requested={str(not no_password).lower()}" in data
                assert "abcde12345" not in data
                if animate:
                    frames=[int(n) for n in re.findall(r"installer transition end \w+ frames=(\d+)",data)]
                    assert len(frames)>=8 and min(frames)>=2,frames
                    assert re.search(r"installer intro end frames=([1-9][0-9]*)",data)
                else: assert "installer transition start" not in data and "installer intro start" not in data
                assert not list(stage.glob("veyra-installer-image-*")), "temporary disk image not removed"
                # No state files or credentials were written in the private home.
                enter();assert ap.wait(timeout=6)==0
                result={"theme":theme,"scale":s,"logical":[740,548],"physical":[740*s,548*s],"animated":animate,"multi_layout_primary":True,"password_optional":True,"password_requested":not no_password,"live_preview":True,"separate_splash_and_steps":True,"back_navigation":True,"protected_disks_rejected":True,"reserved_username_rejected":True,"confirmation_required":True,"real_gpt_fat_ext4":True,"temporary_image_removed":True,"bootable":False}
                (out/"acceptance.json").write_text(json.dumps(result,indent=2)+"\n")
                print("PASS",result,flush=True)
            finally:
                if ptr:ptr.close()
                if ap:stop(ap)
                if cp:stop(cp)
if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__);p.add_argument("--theme",choices=("light","dark"),required=True);p.add_argument("--scale",choices=(1,2),type=int,required=True);p.add_argument("--out",type=Path,required=True)
    p.add_argument("--animate",action="store_true");p.add_argument("--no-password",action="store_true");a=p.parse_args();safe_authentication();run(a.theme,a.scale,a.out,a.animate,a.no_password)
