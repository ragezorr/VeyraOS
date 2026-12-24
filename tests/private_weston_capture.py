"""Capture the composed output of our own verified Intel headless Weston server.
Never connects to an inherited Wayland or real login socket. Stable-frame gate only.
"""
import os,subprocess,tempfile
from pathlib import Path
import numpy as np
from headless_gpu_workload import validate
class WestonOutput:
    def __init__(self,width,height):
        m=validate()
        if not m.get('output_witness'):raise RuntimeError('Private test Weston needs --witness for presented-output capture')
        self.d=Path(os.environ['VEYRA_HEADLESS_GPU_RUNTIME'])
        self.w,self.h=width,height
        weston=Path(os.readlink(f'/proc/{m["weston"]}/exe'))
        self.tool=weston.with_name('weston-screenshooter')
        self.env={'XDG_RUNTIME_DIR':str(self.d/'runtime'),'WAYLAND_DISPLAY':'wayland-gpu-test','PATH':'/usr/bin','LANG':'C','LD_LIBRARY_PATH':str(weston.parent.parent/'lib')}
    def read(self):
        with tempfile.TemporaryDirectory(prefix='presented.',dir=self.d) as temp:
            path=Path(temp)
            p=subprocess.run([self.tool,'--source-type=framebuffer'],env={**self.env,'HOME':temp},cwd=path,
                             stdin=subprocess.DEVNULL,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,timeout=5)
            images=list(path.glob('*.png'))
            if p.returncode or len(images)!=1:raise AssertionError('No real private output: '+p.stdout.decode(errors='replace')[-500:])
            rgb=subprocess.check_output(['ffmpeg','-nostdin','-loglevel','error','-i',images[0],'-pix_fmt','rgb24','-frames:v','1','-threads','1','-f','rawvideo','-'],timeout=6)
            return np.frombuffer(rgb,np.uint8).reshape(self.h,self.w,3)
