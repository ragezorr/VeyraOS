#!/usr/bin/env python3
"""Real Wayland clients + distinct secondary GPU framebuffer, private Xvfb only.

Software fixture, never native KMS/monitor changes, credentials, live ISO or disks.
Tests a true wl_output per display, pointer-driven window crossing the seam,
per-head maximize/restore, and unplug/reconnect with client membership and pixels.
"""
import argparse
from contextlib import contextmanager
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import tempfile
import time

from dock_stateful_live_smoke import native_run, safe_authentication
from file_menu_smoke import ROOT, prepare
from dock_catalog_live_smoke import xdg_protocol
from window_decoration_live_smoke import exact_bounds

INK = (163, 43, 231)
PRIMARY = (1000, 670)
SECONDARY = (800, 600)
COLOR = bytes(INK)

# A small real Wayland client. Registry/global removal and surface membership
# are measured from protocol callbacks, not compositor instrumentation.
CLIENT = r'''
#define _GNU_SOURCE
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <linux/input-event-codes.h>
#include <sys/mman.h>
#include <unistd.h>
#include <wayland-client.h>
#include "xdg-shell-client-protocol.h"

static struct wl_compositor *compositor;
static struct wl_shm *shm;
static struct xdg_wm_base *wm;
static struct xdg_toplevel *top;
static struct wl_surface *surface;
static struct wl_buffer *buffer;
static int width=320,height=200,bw=0,bh=0;
static bool maximize=false;

struct output_info { uint32_t global; struct wl_output *output; };
static struct output_info outputs[16];
static unsigned count=0;
static uint32_t id(struct wl_output *out) {
    for(unsigned i=0;i<count;i++)if(outputs[i].output==out)return outputs[i].global;
    return 0;
}
static void geometry(void*u,struct wl_output*o,int32_t x,int32_t y,int32_t pw,int32_t ph,int32_t sub,const char*make,const char*model,int32_t transform){
    printf("geometry %u %d %d\n",id(o),x,y);
}
static void mode(void*u,struct wl_output*o,uint32_t flags,int32_t w,int32_t h,int32_t hz){
    if(flags&WL_OUTPUT_MODE_CURRENT)printf("mode %u %d %d %d\n",id(o),w,h,hz);
}
static void done(void*u,struct wl_output*o){}
static void scale(void*u,struct wl_output*o,int32_t factor){}
static void name(void*u,struct wl_output*o,const char*n){printf("name %u %s\n",id(o),n);}
static void description(void*u,struct wl_output*o,const char*d){}
static const struct wl_output_listener output_listener={.geometry=geometry,.mode=mode,.done=done,.scale=scale,.name=name,.description=description};
static void enter(void*u,struct wl_surface*s,struct wl_output*o){printf("enter %u\n",id(o));}
static void leave(void*u,struct wl_surface*s,struct wl_output*o){printf("leave %u\n",id(o));}
static const struct wl_surface_listener surface_listener={.enter=enter,.leave=leave};

static void ping(void*u,struct xdg_wm_base*w,uint32_t serial){xdg_wm_base_pong(w,serial);}
static const struct xdg_wm_base_listener wm_listener={.ping=ping};
static void keymap(void*u,struct wl_keyboard*k,uint32_t fmt,int32_t fd,uint32_t size){close(fd);}
static void key_enter(void*u,struct wl_keyboard*k,uint32_t serial,struct wl_surface*s,struct wl_array*keys){puts("focused");}
static void key_leave(void*u,struct wl_keyboard*k,uint32_t serial,struct wl_surface*s){}
static void key(void*u,struct wl_keyboard*k,uint32_t serial,uint32_t tm,uint32_t code,uint32_t state){
    if(code==KEY_F6&&state==WL_KEYBOARD_KEY_STATE_PRESSED){
        maximize=!maximize;
        if(maximize)xdg_toplevel_set_maximized(top);else xdg_toplevel_unset_maximized(top);
    }
}
static void mods(void*u,struct wl_keyboard*k,uint32_t serial,uint32_t d,uint32_t l,uint32_t lock,uint32_t g){}
static const struct wl_keyboard_listener keyboard_listener={.keymap=keymap,.enter=key_enter,.leave=key_leave,.key=key,.modifiers=mods};
static void seat_caps(void*u,struct wl_seat*s,uint32_t caps){
    if(caps&WL_SEAT_CAPABILITY_KEYBOARD){
        struct wl_keyboard*k=wl_seat_get_keyboard(s);
        wl_keyboard_add_listener(k,&keyboard_listener,NULL);
    }
}
static const struct wl_seat_listener seat_listener={.capabilities=seat_caps};

static void global(void*u,struct wl_registry*r,uint32_t n,const char*iface,uint32_t v){
    if(!strcmp(iface,wl_compositor_interface.name))compositor=wl_registry_bind(r,n,&wl_compositor_interface,1);
    else if(!strcmp(iface,wl_shm_interface.name))shm=wl_registry_bind(r,n,&wl_shm_interface,1);
    else if(!strcmp(iface,xdg_wm_base_interface.name)){
        wm=wl_registry_bind(r,n,&xdg_wm_base_interface,1);xdg_wm_base_add_listener(wm,&wm_listener,NULL);
    }else if(!strcmp(iface,wl_output_interface.name)){
        if(count>=16)exit(3);
        outputs[count].global=n;outputs[count].output=wl_registry_bind(r,n,&wl_output_interface,v>4?4:v);
        wl_output_add_listener(outputs[count].output,&output_listener,NULL);count++;
        printf("global %u\n",n);
    }else if(!strcmp(iface,wl_seat_interface.name)){
        struct wl_seat*seat=wl_registry_bind(r,n,&wl_seat_interface,1);wl_seat_add_listener(seat,&seat_listener,NULL);
    }
}
static void remove_global(void*u,struct wl_registry*r,uint32_t n){printf("remove %u\n",n);}
static const struct wl_registry_listener reg_listener={.global=global,.global_remove=remove_global};
static void configure(void*u,struct xdg_surface*xdg,uint32_t serial){
    xdg_surface_ack_configure(xdg,serial);
    if(!buffer||width!=bw||height!=bh){
        if(buffer)wl_buffer_destroy(buffer);
        int stride=width*4;size_t bytes=(size_t)height*stride;
        int fd=memfd_create("veyra-extended-color",MFD_CLOEXEC);
        if(fd<0||ftruncate(fd,bytes))exit(4);
        uint32_t *pix=mmap(NULL,bytes,PROT_READ|PROT_WRITE,MAP_SHARED,fd,0);
        if(pix==MAP_FAILED)exit(5);
        for(int y=0;y<height;y++)for(int x=0;x<width;x++)
            pix[(size_t)y*width+x]=(x>=7&&x<16&&y>=5&&y<14)?0xfff5e658:0xffa32be7;
        struct wl_shm_pool*pool=wl_shm_create_pool(shm,fd,bytes);
        buffer=wl_shm_pool_create_buffer(pool,0,width,height,stride,WL_SHM_FORMAT_ARGB8888);
        wl_shm_pool_destroy(pool);munmap(pix,bytes);close(fd);bw=width;bh=height;
    }
    xdg_surface_set_window_geometry(xdg,0,0,width,height);
    wl_surface_attach(surface,buffer,0,0);wl_surface_damage(surface,0,0,width,height);wl_surface_commit(surface);
    printf("commit %d %d\n",width,height);
}
static const struct xdg_surface_listener xdg_listener={.configure=configure};
static void top_configure(void*u,struct xdg_toplevel*t,int32_t w,int32_t h,struct wl_array*states){
    width=w>0?w:320;height=h>0?h:200;
    if(width>4096||height>4096)exit(6);
}
static void close_top(void*u,struct xdg_toplevel*t){exit(0);}
static const struct xdg_toplevel_listener top_listener={.configure=top_configure,.close=close_top};
int main(void){
    setvbuf(stdout,NULL,_IOLBF,0);
    struct wl_display*d=wl_display_connect(NULL);if(!d)return 1;
    struct wl_registry*r=wl_display_get_registry(d);wl_registry_add_listener(r,&reg_listener,NULL);
    wl_display_roundtrip(d);wl_display_roundtrip(d);
    if(!compositor||!shm||!wm)return 2;
    surface=wl_compositor_create_surface(compositor);wl_surface_add_listener(surface,&surface_listener,NULL);
    struct xdg_surface*xdg=xdg_wm_base_get_xdg_surface(wm,surface);xdg_surface_add_listener(xdg,&xdg_listener,NULL);
    top=xdg_surface_get_toplevel(xdg);xdg_toplevel_add_listener(top,&top_listener,NULL);
    xdg_toplevel_set_title(top,"Extended QA");xdg_toplevel_set_app_id(top,"local.veyra.qa.extended");
    wl_surface_commit(surface);
    while(wl_display_dispatch(d)>=0){}
    return 0;
}
'''


@contextmanager
def peer(stage, env, trace):
    src=stage/"client.c"
    exe=stage/"client"
    header=stage/"xdg-shell-client-protocol.h"
    code=stage/"xdg-shell-protocol.c"
    src.write_text(CLIENT)
    for kind,output in (("client-header",header),("private-code",code)):
        subprocess.run(["wayland-scanner",kind,xdg_protocol(),output],check=True,timeout=10)
    flags=shlex.split(subprocess.check_output(["pkg-config","--cflags","--libs","wayland-client"],text=True,timeout=8))
    subprocess.run(["cc","-std=c11","-Wall","-Wextra","-Werror","-Wno-unused-parameter",
                    "-I",stage,src,code,"-o",exe,*flags],check=True,timeout=15)
    sock=re.search(r"^VEYRA_WAYLAND_DISPLAY=(.+)$",trace,re.M)[1]
    cenv={**env,"WAYLAND_DISPLAY":sock}
    for k in ("DISPLAY","XAUTHORITY","WAYLAND_SOCKET","LD_PRELOAD","LD_LIBRARY_PATH"):
        cenv.pop(k,None)
    log=stage/"client.events"
    with log.open("w") as output:
        child=subprocess.Popen([exe],env=cenv,stdout=output,stderr=output)
        try:
            yield child,log
        finally:
            if child.poll() is None:child.terminate()
            child.wait(timeout=5)


def secondary_frame(path):
    try:
        data=path.read_bytes()
    except FileNotFoundError:
        return None
    header=b"P6\n800 600\n255\n"
    assert data.startswith(header) and len(data)==len(header)+800*600*3
    return data[len(header):]


def bounds(rgb,size=SECONDARY):
    if rgb is None:return None
    w,h=size
    hits=[]
    for y in range(h):
        row=rgb[y*w*3:(y+1)*w*3]
        left=row.find(COLOR)
        while left>=0 and left%3:left=row.find(COLOR,left+1)
        right=row.rfind(COLOR)
        while right>=0 and right%3:right=row.rfind(COLOR,0,right+2)
        if left>=0 and right-left>=25*3:hits.append((left//3,y,right//3+1))
    if len(hits)<13:return None
    return min(x for x,_,_ in hits),hits[0][1],max(x for _,_,x in hits),hits[-1][1]+1


def primary_bounds(t):
    return exact_bounds(t.probe,(0,0,*PRIMARY),INK)


def point(global_x,y,connected=True):
    # In the private fixture, physical pointer X is transformed by the
    # compositor's genuine absolute input path to the full logical desktop.
    return round(global_x*1000/(1800 if connected else 1000)),round(y)


def capture(t,stage,out,name):
    t.snapshot(name+"-primary")
    shutil.copyfile(stage/"secondary.ppm",out/(name+"-secondary.ppm"))


def exercise(theme,out):
    out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="veyra-extended-fixture.",dir="/tmp") as td:
        stage=Path(td)
        env=prepare(stage,theme)
        env.update(VEYRA_TEST_XVFB="1",VEYRA_SYSTEM_CONTROLS="fixture",
                   VEYRA_EXTENDED_TEST="1",VEYRA_EXTENDED_TEST_DIR=str(stage),
                   VEYRA_REDUCE_MOTION="1",VEYRA_SESSION_RENDER_TRACE="1",DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={stage/'no-system'}",
                   DBUS_SESSION_BUS_ADDRESS=f"unix:path={stage/'no-session'}")
        second=stage/"secondary.ppm"
        with native_run(stage,env,out,"extended") as t:
            t.wait(lambda:secondary_frame(second),"secondary GPU target did not present")
            assert bounds(secondary_frame(second)) is None
            t.ptr.move(*point(100,100))
            with peer(stage,env,t.trace()) as (child,log):
                def text():
                    assert child.poll() is None, log.read_text()
                    return log.read_text()
                def output(name):
                    m=re.findall(r"^name (\d+) "+re.escape(name)+r"$",text(),re.M)
                    return int(m[-1]) if m else None
                primary=t.wait(lambda:output("VEYRA-DISPLAY-1"),"primary wl_output absent")
                secondary=t.wait(lambda:output("VEYRA-DISPLAY-2"),"secondary wl_output absent")
                assert primary!=secondary
                t.wait(lambda:f"geometry {secondary} 1000 0" in text() and f"mode {secondary} 800 600 60000" in text(),"secondary protocol geometry wrong")
                t.wait(lambda:f"enter {primary}" in text(),"client did not enter primary")
                initial=t.wait(lambda:primary_bounds(t),"real primary client pixels absent")
                assert (initial[2]-initial[0],initial[3]-initial[1])==(320,200),initial
                assert bounds(secondary_frame(second)) is None
                capture(t,stage,out,"initial")
                # Genuine X11 pointer/button input: normal compositor move
                # grab, not a private placement setter.
                x,y=initial[0]+120,initial[1]+100
                t.ptr.move(*point(x,y));t.ptr.hold_key("Alt_L",1)
                t.ptr.button(1)
                for gx in (500,800,1050,1200,1370):
                    t.ptr.move(*point(gx,y+50))
                t.ptr.button(0);t.ptr.hold_key("Alt_L",0)
                moved=t.wait(lambda:r if (r:=bounds(secondary_frame(second))) and r[2]-r[0]==320 and r[3]-r[1]==200 else None,
                             "full real window did not cross to independent secondary target")
                t.wait(lambda:primary_bounds(t) is None,"primary still contains moved client")
                t.wait(lambda:f"enter {secondary}" in text() and f"leave {primary}" in text(),"real wl_surface enter/leave did not follow window")
                capture(t,stage,out,"moved")
                # Color sentinel in the client's upper-left corner verifies
                # framebuffer orientation, not just dimensions.
                rgb=secondary_frame(second)
                mark=((moved[1]+5)*800+moved[0]+7)*3
                assert rgb[mark:mark+3]==bytes((245,230,88))
                # Lock while the client is visible on the secondary. There
                # must be a fresh safe mirror frame, not retained guest pixels.
                before=len(t.trace())
                t.ptr.hold_key("Control_L",1);t.ptr.hold_key("Super_L",1)
                t.ptr.key("q")
                t.ptr.hold_key("Super_L",0);t.ptr.hold_key("Control_L",0)
                t.marker("session screen Desktop->Locked",before)
                t.wait(lambda:"independent=false" in t.trace()[before:] and
                    secondary_frame(second) is not None and bounds(secondary_frame(second)) is None,
                    "locked secondary retained the independent client scene")
                t.wait(lambda:primary_bounds(t) is None,"primary leaked client on lock")
                capture(t,stage,out,"locked")
                # Isolated passwordless demo only (no real authentication).
                before=len(t.trace());t.ptr.key("Tab");t.ptr.key("Return")
                t.marker("session screen Locked->Desktop",before)
                t.wait(lambda:bounds(secondary_frame(second))==moved,
                       "unlock did not restore independent window on secondary")
                assert primary_bounds(t) is None
                capture(t,stage,out,"unlocked")
                # Maximize on the actual second output using protocol request.
                t.ptr.click(*point(1000+moved[0]+140,moved[1]+100))
                at=len(text());t.ptr.key("F6")
                t.wait(lambda:"commit 800 600" in text()[at:],"secondary maximize negotiated non-local dimensions")
                t.wait(lambda:bounds(secondary_frame(second))==(0,0,800,600),"maximized client did not independently fill secondary")
                assert primary_bounds(t) is None
                capture(t,stage,out,"maximized")
                at=len(text());t.ptr.key("F6")
                t.wait(lambda:"commit 320 200" in text()[at:],"unmaximize did not restore client size")
                t.wait(lambda:bounds(secondary_frame(second))==moved,"unmaximize did not restore secondary placement")
                # Test marker simulates disconnected connector only in this
                # backend; real Wayland registry/focus/window state responds.
                (stage/"disconnect").touch(mode=0o600)
                t.ptr.move(200,300)
                t.wait(lambda:not second.exists(),"removed secondary retained a stale captured client")
                t.wait(lambda:f"remove {secondary}" in text() and f"leave {secondary}" in text(),"removed output did not retire protocol membership")
                rehomed=t.wait(lambda:primary_bounds(t),"window stranded after simulated unplug")
                assert rehomed[2]-rehomed[0]==320 and rehomed[3]-rehomed[1]==200,rehomed
                t.snapshot("unplugged-primary")
                (stage/"disconnect").unlink()
                t.ptr.move(201,301)
                reconnected=t.wait(lambda:o if (o:=output("VEYRA-DISPLAY-2")) and o!=secondary else None,"new wl_output global not advertised after reconnect")
                assert reconnected not in (primary,secondary)
                t.wait(lambda:secondary_frame(second),"restored secondary GPU scene absent")
                assert bounds(secondary_frame(second)) is None
                capture(t,stage,out,"reconnected")
                shutil.copyfile(log,out/"client.events")
    print(f"PASS software extended desktop {theme}: actual wl_output globals/enter/leave, separate pixel scenes, drag, lock/unlock, maximize, unplug/rehome/reconnect",flush=True)


if __name__=="__main__":
    safe_authentication()
    p=argparse.ArgumentParser()
    p.add_argument("--out",type=Path,required=True)
    p.add_argument("--theme",choices=("light","dark"),default="light")
    a=p.parse_args()
    exercise(a.theme,a.out/a.theme)
