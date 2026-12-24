#!/usr/bin/env python3
"""Private Xvfb only: real Spotlight search, one live monitor, refocus, close."""
import os,re,subprocess,tempfile,time
from pathlib import Path
from spotlight_live_smoke import ROOT,setup,fast_keys,fast_click,ANCHOR,OPEN,CLOSED,QUERY
from dock_stateful_live_smoke import safe_authentication
from native_control_capture import stop
from nested_smoke import Pointer
from settings_smoke import read_screen, pixel

def run(stage,theme,boards=None):
    env,_,_=setup(stage,theme);env.update(VEYRA_DESKTOP_TRACE="1",VEYRA_MONITOR_QA_TRACE="1",VEYRA_SYSTEM_CONTROLS="readonly",VEYRA_REDUCE_MOTION="1")
    log=stage/"monitor-spotlight.log"
    with log.open("w") as out:
        comp=subprocess.Popen([ROOT/"target/debug/veyra-compositor","--desktop"],env=env,stdout=out,stderr=out)
    ptr=None
    try:
        text=lambda:log.read_text(errors="replace")
        def wait(fn,label):
            until=time.monotonic()+12
            while time.monotonic()<until and comp.poll() is None:
                x=fn()
                if x:return x
                time.sleep(.02)
            raise AssertionError(label+"; "+text()[-1400:])
        wait(lambda:"desktop frame ready 1000x670" in text(),"frame");ptr=Pointer();ptr.focus_outer()
        def activate():
            m=len(text());anchor=tuple(map(int,ANCHOR.findall(text())[-1]));fast_click(ptr,anchor)
            wait(lambda:OPEN in text()[m:],"menu open");fast_keys(ptr,"monitor")
            wait(lambda:QUERY+"7\n" in text()[m:] and re.search(r"native=1 apps=0 files=0",text()[m:]),"native monitor row")
            time.sleep(.15);m=len(text());fast_keys(ptr,["Return"]);wait(lambda:"spotlight activate monitor" in text()[m:] and CLOSED in text()[m:],"native activation")
        activate()
        pid=int(wait(lambda:re.search(r"dock launch local.veyra.Monitor pid=(\d+)",text()),"owned child")[1])
        assert os.path.samefile(f"/proc/{pid}/exe",ROOT/"target/debug/veyra-monitor")
        wait(lambda:"client surface mapped 700x448" in text() and "monitor sample: cpu=true ram=true" in text(),"visible window and second live sample")
        # Inspect only the three graph cells, never store process names or raw screen images.
        wait(lambda:re.search(r"monitor sample: [^\n]*history=[3-9]\b",text()),"bounded real history")
        expected_gpu="gpu=true" in [line for line in text().splitlines() if "monitor sample:" in line][-1]
        def graph_cells():
            frame=read_screen(draw_mouse=False)
            marks=[]
            for left,right in [(54,258),(278,482),(506,710)]:
                inks=sum(1 for x in range(left,right) for y in range(443,465)
                         if (lambda rgb: rgb[2]-rgb[0]>60 and rgb[1]-rgb[0]>38)(pixel(frame,x,y)))
                marks.append(inks)
            return marks if marks[0]>0 and marks[1]>0 and (marks[2]>0)==expected_gpu else None
        observed=wait(graph_cells,"real CPU/RAM marks and honestly empty unknown GPU")
        if boards is not None:
            wait(lambda:re.search(r"monitor sample: [^\n]*history=(?:[7-9]|\d{2})\b",text()),"six observed intervals")
            rgba=read_screen(draw_mouse=False)
            boards[theme]=b"".join(rgba[(y*1000+30)*3:(y*1000+730)*3] for y in range(405,482))
        print(f"{theme}: footer aggregate graph ink pixels CPU/RAM/GPU={observed}; measured GPU available={expected_gpu}")
        activate();wait(lambda:"dock focus local.veyra.Monitor" in text(),"refocus");assert text().count("dock launch local.veyra.Monitor pid=")==1
        # Shared client chrome: first window is at (30,34), traffic-light center (19,26).
        def child_has_exited():
            try:
                state=Path(f"/proc/{pid}/stat").read_text().rsplit(")",1)[-1].split()[0]
            except FileNotFoundError:
                return True
            return state=="Z"
        # Input return is asynchronous. Some quiet sessions reap the already
        # exited child on the next compositor wake; test the process, not logging.
        time.sleep(.15);fast_click(ptr,(49,60))
        wait(child_has_exited,"red close")
        n=text().count("monitor sample:");time.sleep(2.15);assert text().count("monitor sample:")==n
        print(f"{theme}: real Spotlight launch + repeated activation focused same PID + aggregate counters + close + no further samples")
    finally:
        if ptr:ptr.close()
        stop(comp)
if __name__=="__main__":
    safe_authentication()
    import argparse
    parser=argparse.ArgumentParser()
    parser.add_argument("--footer-board",type=Path,help="export only the cropped aggregate footer, never process rows")
    dest=parser.parse_args().footer_board
    boards={} if dest else None
    for theme in ("light","dark"):
        with tempfile.TemporaryDirectory(prefix="veyra-monitor-spotlight.") as stage:run(Path(stage),theme,boards)
    if dest:
        w,h=748,288
        board=bytearray(bytes.fromhex("e9e9ed")*(w*h))
        for i,theme in enumerate(("light","dark")):
            rows=boards[theme]
            for y in range(77):
                a=((64+107*i+y)*w+24)*3
                board[a:a+700*3]=rows[y*700*3:(y+1)*700*3]
        labels=[(10,20,"Veyra  ·  Монитор системы"),(42,13,"Светлая тема"),(149,13,"Тёмная тема"),
                (264,13,"Реальные кадры, масштаб 1×. Только агрегаты, без списка процессов.")]
        filters=",".join(f"drawtext=font=Sans:fontcolor=0x34363a:fontsize={size}:x=24:y={y}:text='{label}'" for y,size,label in labels)
        result=subprocess.check_output(["ffmpeg","-v","error","-f","rawvideo","-pixel_format","rgb24","-video_size",f"{w}x{h}","-i","pipe:0",
               "-vf",filters,"-frames:v","1","-threads","1","-vcodec","png","-f","image2pipe","pipe:1"],input=board)
        with dest.open("xb") as f:f.write(result)
        dest.chmod(0o600)
