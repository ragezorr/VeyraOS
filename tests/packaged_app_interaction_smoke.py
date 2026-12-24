"""Manual/automated interaction probe for real, local programs. Run in guarded Xvfb only.

Use the offline transient service and user-profile discipline of packaged_browser_live_smoke.
All UI input is injected into its fresh private Xvfb, never the user's display.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import tempfile
import time

from file_menu_smoke import ROOT, prepare
from nested_smoke import Pointer
from notes_smoke import chord
from notification_motion_smoke import fast_click
from packaged_browser_live_smoke import guard
from notification_layout_live_smoke import compact_window
from spotlight_live_smoke import ANCHOR, OPEN, QUERY, SEARCH, fast_keys

NAMES = {"firefox": "firefox", "google-chrome":"chrome", "blender":"blender"}
EXE = ROOT / "target/debug/veyra-compositor"


def verify_report(app, report):
    """Catch the real regression: a highlighted menu button is not an opened menu."""
    main=report[0]
    active_dialog=None
    for i,row in enumerate(report[1:],1):
        role=row["name"].split("-",1)[-1]
        if role=="menu":
            if app in ("firefox","google-chrome"):
                assert row["xdg_get_popup"]>report[i-1]["xdg_get_popup"], "no native menu surface"
            assert row["changed_pixels_gt24"]>4000, "only button tint, no materially painted native menu"
        elif role=="dialog":
            assert len(row["surface_sizes"])>len(main["surface_sizes"]), "no committed new toplevel"
            assert row["keyboard_enters"]>main["keyboard_enters"], "no keyboard enter on dialog"
            active_dialog=row
        elif active_dialog is not None and role in ("open","dismiss","recover"):
            assert row["keyboard_enters"]>active_dialog["keyboard_enters"], "no keyboard return after dialog"
            assert row["changed_pixels_gt24"]>4000, "dialog did not visually dismiss"
            active_dialog=None


def run(app, output, actions, expected, viewport):
    guard()
    if viewport not in ("1000x670", "1440x1080"):
        raise RuntimeError("only bounded 1x QA viewports supported")
    width,height=map(int,viewport.split("x"))
    sha = hashlib.sha256(EXE.read_bytes()).hexdigest()
    if not sha.startswith(expected):
        raise RuntimeError("not the specified compositor build")
    with tempfile.TemporaryDirectory(prefix="veyra-child-app.") as stage_name:
        stage = Path(stage_name)
        env = prepare(stage, "light")
        keep = {"PATH","DISPLAY","XAUTHORITY","HOME","XDG_CONFIG_HOME","XDG_RUNTIME_DIR","XDG_DATA_HOME",
                "XDG_CACHE_HOME","LIBGL_ALWAYS_SOFTWARE","WINIT_UNIX_BACKEND","WINIT_X11_SCALE_FACTOR",
                "VEYRA_SESSION_THEME_FILE","VEYRA_SYSTEM_THEME","VEYRA_FILES_START_DIR","VEYRA_DESKTOP_TRACE"}
        env = {k:v for k,v in env.items() if k in keep}
        env.update(PATH="/usr/bin",LANG="C.UTF-8",DBUS_SESSION_BUS_ADDRESS="unix:path=/dev/null",
                   DBUS_SYSTEM_BUS_ADDRESS="unix:path=/dev/null",VEYRA_SPOTLIGHT_TRACE="1",
                   XDG_STATE_HOME=str(stage/"state"), XDG_CURRENT_DESKTOP="Veyra",VEYRA_REDUCE_MOTION="1",
                   LP_NUM_THREADS="3", OMP_NUM_THREADS="3", WAYLAND_DEBUG="server")
        (stage/"home/veyra-example.txt").write_text("Veyra offline keyboard test.\n")
        if app=="firefox":
            # Fix only the initial page in the disposable test profile. Do not
            # disable any browser, toolkit or network sandbox.
            profile=stage/"data/veyra/browser-profiles/firefox"
            for p in [profile.parent.parent,profile.parent,profile]:
                p.mkdir(mode=0o700)
            (profile/"user.js").write_text(
                'user_pref("browser.aboutwelcome.enabled",false);\n'
                'user_pref("startup.homepage_welcome_url","");\n'
                'user_pref("browser.startup.homepage","about:blank");\n'
                'user_pref("browser.shell.checkDefaultBrowser",false);\n'
            )
        log=stage/"server.log"
        ptr=None
        rows=[]
        with log.open("w") as stream:
            child=subprocess.Popen([EXE,"--desktop"],env=env,stdout=stream,stderr=stream,
                                   start_new_session=True,cwd=stage/"home")
            def trace():
                return log.read_text(errors="replace")
            def until(test,msg,limit=35):
                end=time.monotonic()+limit
                while time.monotonic()<end and child.poll() is None:
                    if test(trace()): return
                    time.sleep(.1)
                raise AssertionError(msg+"; "+str([s for s in trace().splitlines() if
                  s.startswith(("client surface mapped","dock external","spotlight activate","spotlight open"))][-12:]))
            def snap(name):
                data = subprocess.check_output(["ffmpeg","-nostdin","-v","error","-f","x11grab",
                        "-draw_mouse","0","-video_size",viewport,"-i",os.environ["DISPLAY"],
                        "-frames:v","1","-f","rawvideo","-pix_fmt","rgb24","-threads:v","1","pipe:1"],
                        timeout=10)
                assert len(data)==width*height*3
                filename=output/(name+'.png')
                subprocess.run(["ffmpeg","-v","error","-y","-f","rawvideo","-pix_fmt","rgb24",
                                "-s",viewport,"-i","pipe:0","-frames:v","1","-threads:v","1",filename],
                               input=data,check=True,timeout=10)
                text=trace()
                # Capture the popup before a later client can recycle the same numeric IDs.
                if "menu" in name:
                    obj=dict(re.findall(r"get_xdg_surface(?:, )?\(.*?(\d+), (\d+)\)",text))
                    pids={obj[k] for k in re.findall(r"xdg_surface@(\d+)\.get_popup",text) if k in obj}
                    safe=[l.split("[rs]")[-1].strip() for l in text.splitlines() if
                        any(re.search(rf"wl_surface@{pid}\.(?:attach|commit|frame|set_buffer_scale|damage|destroy)(?:, )?\(",l) for pid in pids)
                        or re.search(r"(?:xdg_surface|xdg_popup|xdg_wm_base)[@#]\d+\.(?:get_xdg_surface|get_popup|configure|ack_configure|grab|popup_done)(?:, )?\(",l)]
                    (output/"menu-protocol.txt").write_text("\n".join(safe[-150:])+"\n")
                row={"name":name,"surface_sizes":re.findall(r"client surface mapped (\d+x\d+)",text),
                     "xdg_get_popup":len(re.findall(r"\.get_popup(?:, )?\(",text)),"xdg_popup_done":len(re.findall(r"\.popup_done(?:, )?\(",text)),
                     "xdg_popup_destroy":len(re.findall(r"xdg_popup[#@]\d+\.destroy(?:, )?\(",text)),
                     "xdg_set_parent":len(re.findall(r"xdg_toplevel[#@]\d+\.set_parent(?:, )?\(",text)),
                     "keyboard_enters":len(re.findall(r"wl_keyboard[#@]\d+\.enter\(",text))}
                if rows:
                    prev=rows[-1]
                    row["changed_pixels_gt24"]=sum(max(abs(a-b) for a,b in zip(data[i:i+3],prev[i:i+3]))>24
                                                   for i in range(0,len(data),3))
                rows[:]=[data]
                return row
            report=[]
            try:
                until(lambda t:"desktop frame ready" in t and ANCHOR.search(t),"no desktop",20)
                ptr=Pointer();ptr.focus_outer()
                if viewport != "1000x670":
                    offset=len(trace())
                    compact_window(ptr,width,height)
                    until(lambda t: ANCHOR.search(t[offset:]),"new size did not update Top Bar")
                fast_click(ptr,tuple(map(int,ANCHOR.findall(trace())[-1])))
                until(lambda t:OPEN in t,"no spotlight")
                q=NAMES[app]; fast_keys(ptr,q)
                until(lambda t:f"{QUERY}{len(q)}\n" in t and
                      any(int(r[2])>0 for r in SEARCH.findall(t)),"no installed app")
                time.sleep(.4);fast_keys(ptr,["Return"])
                until(lambda t:f"dock external mapped id={app}\n" in t,"native surface not bound",45)
                time.sleep(1.1)
                def action(s):
                    if s.startswith("click:"):
                        fast_click(ptr,tuple(map(int,s[6:].split(","))))
                    elif s.startswith("move:"):
                        ptr.move(*map(int,s[5:].split(",")))
                    elif s.startswith("ctrl:"):chord(ptr,s[5:])
                    elif s.startswith("alt:"):
                        ptr.hold_key("Alt_L",1)
                        try: ptr.key(s[4:])
                        finally: ptr.hold_key("Alt_L",0)
                    elif s.startswith("type:"):
                        fast_keys(ptr,s[5:])
                    elif s.startswith("wait:"):
                        time.sleep(float(s[5:]))
                    else: ptr.key(s)
                if app == "blender":
                    # Rendering the dark surface commits before startup setup
                    # and the actual viewport are painted on software Mesa.
                    time.sleep(7)
                report.append(snap("00-window"))
                for i, group in enumerate(actions,start=1):
                    label, commands=group.split("=",1)
                    assert re.fullmatch("[a-z0-9-]+",label)
                    for cmd in commands.split(";"): action(cmd)
                    time.sleep(.6)
                    report.append(snap(f"{i:02d}-{label}"))
                (output/"observations.json").write_text(json.dumps({"app":app,"sha":sha,"viewport":viewport,"states":report},indent=2))
                # Record geometry/protocol messages only. No text content, file paths, titles or buffers.
                # Keep lifecycle messages around only the concrete popup roots.
                xdg_to_wl=dict(re.findall(r"get_xdg_surface(?:, )?\(.*?(\d+), (\d+)\)",trace()))
                popups=re.findall(r"xdg_surface@(\d+)\.get_popup",trace())
                pids={xdg_to_wl[p] for p in popups if p in xdg_to_wl}
                popup_lines=[l.split("[rs]")[-1].strip() for l in trace().splitlines() if
                    any(re.search(rf"wl_surface@{pid}\.(?:attach|commit|set_buffer_scale|damage|set_buffer_transform)(?:, )?\(",l) for pid in pids)]
                (output/"popup-buffers.txt").write_text("\n".join(popup_lines[:120])+"\n")
                geometry=[line.split("[rs]")[-1].strip() for line in trace().splitlines()
                    if re.search(r"(?:xdg_toplevel|xdg_surface|xdg_popup)[@#]\d+\.(?:set_parent|set_min_size|set_max_size|set_window_geometry|configure_bounds|configure|get_popup|destroy|grab|popup_done)(?:, )?\(",line)]
                (output/"fit.txt").write_text("\n".join(x for x in trace().splitlines() if x.startswith("window external fit"))+"\n")
                (output/"geometry.txt").write_text("\n".join(geometry)+"\n")
                verify_report(app,report)
                print(json.dumps({"app":app,"states":report},separators=(",",":")),flush=True)
            finally:
                if ptr: ptr.close()
                try:os.killpg(child.pid,signal.SIGTERM)
                except ProcessLookupError: pass
                child.wait(timeout=8)
                time.sleep(.6)


if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("app",choices=tuple(NAMES))
    parser.add_argument("output",type=Path)
    parser.add_argument("--sha",required=True)
    parser.add_argument("--viewport",default="1000x670",choices=("1000x670","1440x1080"))
    parser.add_argument("actions",nargs="*")
    args=parser.parse_intermixed_args()
    if (not args.output.is_absolute() or args.output.is_symlink() or not args.output.is_dir()
        or args.output.stat().st_uid!=os.getuid() or args.output.stat().st_mode&0o077):
        raise SystemExit("output must be an existing private owned directory")
    run(args.app,args.output,args.actions,args.sha,args.viewport)
