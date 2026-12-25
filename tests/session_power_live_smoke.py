#!/usr/bin/env python3
"""Private Xvfb acceptance of Veyra's nested-only session UI.

A real opaque Wayland fixture logs keyboard/pointer events and can repaint
while locked. A real Notes window tests graceful data preservation. All
files, bus addresses, sockets, launcher and clients belong to disposable QA
processes. No actual host lock, sleep, reboot, login or shutdown is requested.
Run after the integrated build; not a production security claim.
"""
import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time

from dock_catalog_live_smoke import fixtures, executable_name, color_bbox
from dock_stateful_live_smoke import safe_authentication
from file_menu_smoke import ROOT
from native_control_capture import move_pointer, stop, verify_root_geometry
from nested_smoke import Pointer
from notification_layout_live_smoke import compact_window
from notification_motion_smoke import FrameProbe
from spotlight_live_smoke import fast_keys
from window_state_smoke import fast_chord

NOTE = 'sessionqaunsavednote'
FOREIGN_RGB = (38,119,191)
REPAINT_RGB = tuple(255-x for x in FOREIGN_RGB)
MENU_ROWS = {'Sleep':5, 'Restart':6, 'Shutdown':7, 'Lock':9, 'Logout':10}
ROW_HEIGHTS = [23,9,23,23,9,23,23,23,9,23,23]
SOCKET = re.compile(r'^VEYRA_WAYLAND_DISPLAY=(.+)$', re.M)
ANCHOR = re.compile(r'desktop system menu anchor (-?\d+),(-?\d+)')
DOCK_NOTES = re.compile(r'local\.veyra\.Notes:(-?\d+),(-?\d+)')
CLIENT_EVENT = re.compile(r'^window-(?:key|button) .+$',re.M)


def endpoint(pid):
    return Path(f'/proc/{pid}/exe').exists()


def child_ids(pid):
    try:
        return [int(s) for s in Path(f'/proc/{pid}/task/{pid}/children').read_text().split()]
    except (FileNotFoundError,ProcessLookupError):
        return []


def chord(ptr, keys):
    # Press the physical layout-independent combination. No host keyboard
    # injected: ptr belongs to the authenticated isolated Xvfb.
    for name in keys[:-1]:ptr.hold_key(name,1)
    try:ptr.key(keys[-1])
    finally:
        for name in reversed(keys[:-1]):ptr.hold_key(name,0)


def rgb_run(data,width,height,rgb,n=48):
    """Detect a real horizontal run of opaque fixture color, not random wallpaper texels."""
    bgr=bytes(reversed(rgb))
    # The fourth channel of XImage XRGB may be either 0 or 255. Match RGB
    # at exact pixel stride, independent of its unused high byte.
    needle=bgr+b'\0'
    needle_alt=bgr+b'\xff'
    for row in range(height):
        line=data[row*width*4:(row+1)*width*4]
        if needle*n in line or needle_alt*n in line:return True
    return False

def rgb_run_center(data,width,height,rgb,n=48):
    """Click inside a measured contiguous opaque marker, not the bounding
    box of unrelated nearby blue wallpaper pixels. Require exact BGR."""
    import numpy as np
    a=np.frombuffer(data,dtype=np.uint8).reshape(height,width,4)
    bgr=np.array(tuple(reversed(rgb)),dtype=np.uint8)
    mask=np.all(a[:,:,:3]==bgr,axis=2)
    runs=[]
    for y,row in enumerate(mask):
        edges=np.flatnonzero(np.diff(np.pad(row.astype(np.int8),(1,1))))
        for x1,x2 in zip(edges[::2],edges[1::2]):
            if x2-x1>=n:runs.append((int(x2-x1),int((x1+x2)//2),y))
    if not runs:return None
    longest=max(r[0] for r in runs);good=[r for r in runs if r[0]>=longest-2]
    _,x,y=good[len(good)//2]
    return x,y


class Session:
    def __init__(self,a,stage,out,supervised=False):
        self.a,self.stage,self.out=a,stage,out
        self.supervised=supervised
        self.w,self.h=(1000,670) if a.scale==1 else (500,500)
        self.physical=(self.w*a.scale,self.h*a.scale)
        self.env,_=fixtures(stage,a.theme)
        self.env.pop('VEYRA_DOCK_SYSTEM_ITEMS',None)
        self.env.pop('VEYRA_NATIVE_LIFECYCLE',None)
        self.env.update(VEYRA_TEST_XVFB='1',WINIT_X11_SCALE_FACTOR=str(a.scale),
                        VEYRA_SYSTEM_CONTROLS='readonly',VEYRA_REDUCE_MOTION=str(int(a.reduced)),
                        VEYRA_PARTIAL_REDRAW='on',VEYRA_PERF_TRACE='1',VEYRA_NOTES_TRACE='1',
                        VEYRA_SESSION_TRACE='1',VEYRA_SESSION_RENDER_TRACE='1',TMPDIR=str(stage),
                        XKB_DEFAULT_LAYOUT=a.xkb,
                        DBUS_SESSION_BUS_ADDRESS=f'unix:path={stage}/no-session-bus',
                        DBUS_SYSTEM_BUS_ADDRESS=f'unix:path={stage}/no-system-bus')
        if a.pack:self.env['VEYRA_COLLOID_ICON_THEME']=str(a.pack.resolve(strict=True))
        self.note=Path(self.env['XDG_DATA_HOME'])/'veyra/notes/note.txt'
        self.binary=a.binary.resolve(strict=True)
        self.log=out/'native.log'
        self.children=[]
        self.ptr=None;self.proc=None;self.launcher=None;self.sock=None
        self.out.mkdir(parents=True,exist_ok=False)

    def trace(self):
        try:return self.log.read_text(errors='replace')
        except FileNotFoundError:return ''

    def wait(self,predicate,label,timeout=12,allow_exit=False):
        end=time.monotonic()+timeout
        while time.monotonic()<end:
            result=predicate()
            if result:return result
            if not allow_exit and not self.alive():break
            time.sleep(.025)
        raise AssertionError(label+'; trace tail:\n'+self.trace()[-6400:])

    def marker(self,token,after=0,**kw):
        return self.wait(lambda:token in self.trace()[after:],token,**kw)

    def alive(self):
        return self.launcher.poll() is None if self.supervised else self.proc.poll() is None

    def actual_child(self):
        for pid in child_ids(self.launcher.pid):
            try:
                if Path(f'/proc/{pid}/exe').resolve(strict=True)==self.binary:return pid
            except (FileNotFoundError,ProcessLookupError):pass
        return None

    def bind_launcher_child(self,exclude=None):
        def found():
            pid=self.actual_child()
            if pid is None or pid==exclude:return None
            try:
                log=Path(os.readlink(f'/proc/{pid}/fd/2'))
                stdout=Path(os.readlink(f'/proc/{pid}/fd/1'))
            except (FileNotFoundError,ProcessLookupError):return None
            # Both redirected descriptors must be paths in our private stage.
            if not log.is_relative_to(self.stage) or not stdout.is_relative_to(self.stage):return None
            if not log.is_file() or not stdout.is_file():return None
            return pid,log,stdout
        self.pid,self.log,self.stdout=self.wait(found,'launcher child with private logs',timeout=20)

    def start(self):
        if self.supervised:
            assert self.binary==ROOT/'target/debug/veyra-compositor', 'launcher uses the project binary only'
            with (self.out/'launcher.log').open('w') as stream:
                self.launcher=subprocess.Popen(['bash',str(ROOT/'scripts/demo-nested.sh'),'--desktop'],cwd=ROOT,env=self.env,stdin=subprocess.DEVNULL,stdout=stream,stderr=stream)
            self.bind_launcher_child()
        else:
            with self.log.open('w') as stream:
                self.proc=subprocess.Popen([self.binary,'--desktop'],cwd=ROOT,env=self.env,stdin=subprocess.DEVNULL,stdout=stream,stderr=stream)
            self.pid=self.proc.pid;self.stdout=self.log
        self.attach_desktop()

    def attach_desktop(self):
        self.marker('desktop frame ready',timeout=35)
        def socket():
            try:
                m=SOCKET.findall(self.stdout.read_text(errors='replace'))
                path=Path(m[-1]) if m else None
                if path and path.is_socket():return path
            except FileNotFoundError:pass
        self.sock=self.wait(socket,'private Wayland socket')
        assert self.sock.is_relative_to(self.stage/'runtime'),self.sock
        if self.ptr:self.ptr.close()
        self.ptr=Pointer();self.ptr.focus_outer();compact_window(self.ptr,*self.physical);time.sleep(.35)
        verify_root_geometry(self.ptr,self.physical)
        self.probe=FrameProbe(self.ptr)
        if self.supervised:shutil.copyfile(self.log,self.out/f'initial-{self.pid}.log')

    def pos(self,x,y):return round(x*self.a.scale),round(y*self.a.scale)
    def move(self,x,y):move_pointer(self.ptr,*self.pos(x,y))
    def click(self,x,y):self.move(x,y);self.ptr.button(1);self.ptr.button(0)
    def park(self):self.move(self.w*.82,self.h*.72);time.sleep(.20)
    def frame(self):
        stride,data=self.probe.read((0,0,*self.physical))
        assert stride==self.physical[0]*4
        return data

    def snapshot(self,name,data=None):
        data=self.frame() if data is None else data
        w,h=self.physical
        assert len(data)==w*h*4
        subprocess.run(['ffmpeg','-nostdin','-v','error','-y','-f','rawvideo','-pixel_format','bgr0',
                        '-video_size',f'{w}x{h}','-i','pipe:0','-frames:v','1','-threads','1',str(self.out/f'{name}.png')],
                       input=data,check=True,timeout=10)
        return hashlib.sha256(data).hexdigest()

    def no_client_pixels(self,frame):
        # Verify the independently measured, unique opaque rectangle from
        # the foreign client and the independently armed repaint are absent.
        w,h=self.physical
        assert not rgb_run(frame,w,h,FOREIGN_RGB),'original foreign client still visible'
        assert not rgb_run(frame,w,h,REPAINT_RGB),'repaint leaked through locked scene'

    def action(self,name):
        mark=len(self.trace())
        ax,ay=map(int,ANCHOR.findall(self.trace())[-1]);self.click(ax,ay)
        self.marker('desktop system menu open=true',mark)
        if self.a.case=='save-failed' and not (self.out/'system-menu.png').exists():
            time.sleep(.30);self.snapshot('system-menu')
        # System row model is zero-based including separators. Prefer a
        # presented-layout trace when available; fallback is audited model
        # (item=23, separator=9, top=25.5, inset=5) for both QA viewports.
        pattern=rf'session menu row action={name} center=(-?\d+),(-?\d+)'
        centers=re.findall(pattern,self.trace()[mark:])
        if centers: x,y=map(int,centers[-1])
        else:
            idx=MENU_ROWS[name];x,y=ax+24,42+sum(ROW_HEIGHTS[:idx])
        self.click(x,y)
        return mark

    def screen(self,old,new,mark=0):
        self.marker(f'session screen {old}->{new}',mark)
        if new in ('Locked','Login','Sleeping'):
            black=f'session secure black submitted screen={new}'
            self.marker(black,mark)
            w,h=self.physical;ui=int(new!='Sleeping')
            shown=f'session secure frame screen={new} size={w}x{h} ui={ui} clients=0'
            self.marker(shown,mark)
            trace=self.trace()[mark:]
            assert trace.index(black)<trace.index(shown),'secure UI did not submit black first'
        time.sleep(.30)

    def primary(self,mark):
        rx=re.compile(r'session primary button center=(-?\d+),(-?\d+)')
        points=self.wait(lambda:rx.findall(self.trace()[mark:]),'primary button shown')
        x,y=map(int,points[-1]);assert 0<=x<self.w and 0<=y<self.h
        self.click(x,y)

    def dialog(self,action):
        mark=self.action(action);self.marker(f'session dialog open action={action}',mark)
        w,h=self.physical;self.marker(f'session power modal frame size={w}x{h} full=1',mark)
        time.sleep(.25)
        self.snapshot(f'dialog-{action.lower()}-{mark}')
        return mark

    def dialog_click(self,action,which,mark):
        # Renderer supplies the real button centers as trace; wait until
        # presented geometry is known, never infer a destructive hit point.
        names='confirm|Confirm' if which=='confirm' else 'cancel|Cancel'
        rx=re.compile(rf'session dialog (?:button )?(?:kind=)?(?:{names})[^\n]*?center=(-?\d+),(-?\d+)')
        points=self.wait(lambda:rx.findall(self.trace()[mark:]),f'{action} {which} rendered button')
        x,y=map(int,points[-1]);assert 0<=x<self.w and 0<=y<self.h
        self.click(x,y)

    def launch_foreign(self):
        executable=self.stage/executable_name(0);events=executable.with_name(executable.name+'.events')
        env={k:v for k,v in self.env.items() if k not in ('DISPLAY','WAYLAND_SOCKET')}
        env['WAYLAND_DISPLAY']=str(self.sock)
        proc=subprocess.Popen([str(executable)],cwd=self.stage,env=env,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
        self.children.append(proc)
        self.wait(lambda:events.is_file() and 'window-ready id=1' in events.read_text(),'real opaque Wayland client ready')
        self.wait(lambda:'focused' in events.read_text(),'foreign client focused')
        # Discover actual marker center in physical framebuffer, including
        # a resized output and native client decorations.
        point=self.wait(lambda:rgb_run_center(self.frame(),*self.physical,FOREIGN_RGB),'foreign window painted with contiguous marker')
        x,y=point[0]/self.a.scale,point[1]/self.a.scale
        self.click(x,y);self.ptr.key('F8')
        self.wait(lambda:'received-f8' in events.read_text(),'unlocked real client received key')
        assert 'window-button' in events.read_text(),'unlocked client received pointer click'
        return proc,events,(x,y)

    def launch_note(self):
        mark=len(self.trace());pts=DOCK_NOTES.findall(self.trace());assert pts,'Notes Dock trace missing'
        x,y=map(int,pts[-1]);self.click(x,y)
        self.marker('dock launch local.veyra.Notes pid=',mark)
        self.marker('client surface mapped',mark)
        pid=int(re.search(r'dock launch local\.veyra\.Notes pid=(\d+)',self.trace()[mark:])[1]);assert endpoint(pid)
        time.sleep(.35);fast_chord(self.ptr,'a');fast_keys(self.ptr,NOTE);time.sleep(.12)
        assert not self.note.exists(),'test Notes unexpectedly wrote unsaved text early'
        return pid

    def end(self):
        # Kill only Popen handles created by this harness, never any PID
        # found in an unrelated display or process table.
        if self.ptr:self.ptr.close();self.ptr=None
        for child in self.children:stop(child)
        if self.supervised:
            if self.log!=self.out/'native.log' and self.log.is_file():shutil.copyfile(self.log,self.out/'last-child.log')
            if self.launcher:stop(self.launcher)
        elif self.proc:stop(self.proc)


@contextmanager
def session(a,name,supervised=False):
    # Prefix intentionally matches the upstream synthetic-catalog authority
    # guard; fixture directory is private and a direct child of /tmp.
    with tempfile.TemporaryDirectory(prefix='veyra-dock-catalog.',dir='/tmp') as tmp:
        s=Session(a,Path(tmp),a.out/name,supervised=supervised)
        try:s.start();yield s
        finally:s.end()


def input_case(a):
    with session(a,'input') as s:
        c,events,point=s.launch_foreign()
        get=lambda:events.read_text()
        before=s.frame();assert rgb_run(before,*s.physical,FOREIGN_RGB),'pre-lock marker was not measured'
        s.snapshot('desktop-foreign',before)
        # Arm the client's independently delayed repaint. Then hold a key
        # before transition and verify post-lock release cannot be delivered.
        s.ptr.key('F6');s.wait(lambda:'window-repaint-armed' in get(),'foreign repaint armed')
        s.ptr.hold_key('b',1);mark=len(s.trace())
        chord(s.ptr,['Control_L','Super_L','q']);s.screen('Desktop','Locked',mark)
        s.wait(lambda:'window-unfocused' in get(),'actual keyboard focus removed')
        s.park();ev0=CLIENT_EVENT.findall(get());f8=get().count('received-f8')
        s.ptr.hold_key('b',0);s.ptr.key('F8');s.click(*point);s.ptr.key('Escape');fast_chord(s.ptr,'c');fast_chord(s.ptr,'v')
        chord(s.ptr,['Alt_L','Tab']);chord(s.ptr,['Control_L','Super_L','q'])
        s.wait(lambda:'window-repaint id=1' in get(),'actual client repainted while locked')
        s.park();time.sleep(.25)
        locked=s.frame();s.no_client_pixels(locked);s.snapshot('locked',locked)
        assert len(set(locked[::4]))>16,'lock failed to paint its own presentation (black fallback only)'
        assert c.poll() is None and CLIENT_EVENT.findall(get())==ev0 and get().count('received-f8')==f8, 'locked input leaked to Wayland peer'
        # Escape, Alt+Tab, extra lock chord cannot leave the lock scene.
        assert 'session screen Locked->Desktop' not in s.trace()[mark:]
        assert 'desktop app-switcher open' not in s.trace()[mark:]
        idle_mark=len(s.trace());time.sleep(.6)
        assert s.trace()[idle_mark:].count('dock perf interval_us=')<=2 and s.trace()[idle_mark:].count('session secure frame')<=1,'idle lock generated render loop'
        s.primary(mark);s.screen('Locked','Desktop',mark)
        s.wait(lambda:color_bbox(s.probe,(0,0,*s.physical),REPAINT_RGB),'actual repainted client returns after explicit unlock')
        # No focus click: the pre-lock Wayland focus must return on its own.
        s.ptr.key('F8');s.wait(lambda:get().count('received-f8')>f8,'post-unlock focus/keyboard restored')
        s.snapshot('unlocked-repainted')
        # Also exercise the actual visible System menu lock entry, not just
        # the physical keyboard hotkey.
        mark=s.action('Lock');s.screen('Desktop','Locked',mark);s.snapshot('menu-locked')
        s.primary(mark);s.screen('Locked','Desktop',mark)
        mark=s.action('Sleep');s.screen('Desktop','Sleeping',mark)
        # Do not inject pointer motion after the sleep transition; the
        # wake test specifically measures just the F8 key consumed by UI.
        black=s.frame();assert not any(black[i] or black[i+1] or black[i+2] for i in range(0,len(black),4)), 'sleep output is not fully black'
        s.snapshot('sleep-black',black)
        ev0=CLIENT_EVENT.findall(get());wake_mark=len(s.trace());s.ptr.key('F8');s.screen('Sleeping','Locked',wake_mark)
        s.no_client_pixels(s.frame());assert CLIENT_EVENT.findall(get())==ev0,'wake key leaked into client'
        assert 'session screen Locked->Desktop' not in s.trace()[wake_mark:]
        s.snapshot('wake-locked');s.primary(wake_mark);s.screen('Locked','Desktop',wake_mark)
        s.ptr.key('F8');s.wait(lambda:get().count('received-f8')>f8+1,'post-wake focus restored')
        shutil.copyfile(events,s.out/'foreign.events')
        return {'actualForeignClient':True,'clientPixelsHidden':True,'repaintHeld':True,
                'lockedKeyButtonBlocked':True,'heldKeyReleaseBlocked':True,'focusRestored':True,
                'sleepBlack':True,'wakeKeyConsumed':True,'visibleMenuLock':True,
                'secureBlackBeforeUi':True,'clipboardShortcutsBlocked':True,'sameForeignPid':c.pid}


def logout_case(a):
    with session(a,'logout') as s:
        note=s.launch_note();pid=s.pid
        # Explicit cancel via Esc and buttons; no power dispatch on opening.
        mark=s.dialog('Logout');s.ptr.key('Escape');s.marker('session dialog cancel action=Logout',mark)
        assert s.alive() and endpoint(note) and not s.note.exists()
        mark=s.dialog('Logout');s.dialog_click('Logout','cancel',mark);s.marker('session dialog cancel action=Logout',mark)
        assert endpoint(note) and not s.note.exists()
        # A foreign client prevents graceful session ending. Even if an
        # actual client refuses close, we never signal it from product UI.
        c,events,point=s.launch_foreign();mark=s.dialog('Logout');s.dialog_click('Logout','confirm',mark)
        s.marker('session end refused reason=foreign-client',mark)
        assert s.alive() and endpoint(note) and c.poll() is None and not s.note.exists(),'foreign refusal harmed unsaved native Notes'
        # The QA harness owns c and may stop its own disposable fixture.
        stop(c);s.wait(lambda:not endpoint(c.pid),'foreign fixture gone')
        # Dismiss refusal if it is presented as modal, then request again.
        s.ptr.key('Escape');time.sleep(.3)
        mark=s.dialog('Logout');s.dialog_click('Logout','confirm',mark)
        s.marker('session end completed action=Logout',mark,timeout=20)
        s.screen('Ending','Login',mark)
        assert s.alive() and s.pid==pid and not endpoint(note)
        assert s.note.read_text()==NOTE,'graceful logout lost pending native Notes text'
        s.snapshot('logged-out-login');s.primary(mark);s.screen('Login','Desktop',mark)
        assert s.alive() and s.pid==pid
        return {'cancelEscape':True,'cancelButton':True,'foreignRefusalPreservedApps':True,
                'logoutSavedNotes':True,'ownedNoteReaped':True,'loginSameCompositorPid':pid}


def shutdown_case(a):
    with session(a,'shutdown') as s:
        note=s.launch_note();sock=s.sock;mark=s.dialog('Shutdown');s.dialog_click('Shutdown','confirm',mark)
        s.marker('session end completed action=Shutdown',mark,timeout=25,allow_exit=True)
        assert s.proc.wait(timeout=20)==0
        assert not endpoint(note) and not sock.exists() and s.note.read_text()==NOTE
        return {'nestedExitZero':True,'socketRemoved':True,'nativeNoteReapedAndSaved':True}




def menu_only_case(a):
    with session(a,'menu-only') as s:
        s.park();ax,ay=map(int,ANCHOR.findall(s.trace())[-1])
        # Measure actual menu body, not the top trigger/hover state. System
        # menu has 284-logical width, 221-logical height on test viewports.
        x,y,w,h=ax+12,40,190,170
        roi=(x*a.scale,y*a.scale,w*a.scale,h*a.scale)
        stride,base=s.probe.read(roi);assert stride==roi[2]*4
        count=roi[2]*roi[3]
        def changed(buf):
            return sum(max(abs(buf[i+c]-base[i+c]) for c in range(3))>6
                       for i in range(0,len(buf),4))
        s.snapshot('desktop-before-menu')
        mark=len(s.trace());s.click(ax,ay);s.marker('desktop system menu open=true',mark)
        dif=s.wait(lambda: (n if (n:=changed(s.probe.read(roi)[1]))>count*.35 else 0),
                   'actual system menu raster changed body pixels',timeout=12)
        time.sleep(.15);stride,present=s.probe.read(roi)
        assert changed(present)>count*.35,'menu disappeared before capture'
        s.snapshot('system-menu')
        assert 'desktop system menu open=false' not in s.trace()[mark:]
        s.ptr.key('Escape');s.marker('desktop system menu open=false',mark)
        s.wait(lambda:changed(s.probe.read(roi)[1])<count*.01,'body restored after Escape')
        return {'menuOpenedAndActuallyPresented':True,'bodyChangedPixels':dif,
                'bodyTotalPixels':count,'escapeRestoredDesktop':True}


def save_failed_case(a):
    """A real EISDIR save failure must abort the multi-app commit, no force quit."""
    with session(a,'save-failed') as s:
        note=s.launch_note()
        # A second *owned* client presents a ready response to the prepare
        # stage; it too must remain alive when Notes cannot prepare.
        points=re.findall(r'local\.veyra\.Files:(-?\d+),(-?\d+)',s.trace());assert points
        mark=len(s.trace());s.click(*map(int,points[-1]))
        s.marker('dock launch local.veyra.Files pid=',mark);s.marker('client surface mapped',mark)
        files=int(re.search(r'dock launch local\.veyra\.Files pid=(\d+)',s.trace()[mark:])[1]);assert endpoint(files)
        assert s.note.is_relative_to(s.stage/'data') and not s.note.exists() and not s.note.is_symlink()
        # Force a harmless, deterministic atomic rename failure. This is a
        # brand-new empty directory exclusively under the synthetic data root,
        # NOT a modification to anyone's actual note or permissions.
        s.note.parent.mkdir(mode=0o700,parents=True,exist_ok=True);s.note.mkdir(mode=0o700)
        fixture_inode=s.note.stat().st_ino
        mark=s.dialog('Shutdown');s.dialog_click('Shutdown','confirm',mark)
        s.marker('session end refused reason=save-failed',mark,timeout=20)
        s.marker('session dialog refused action=Shutdown',mark)
        assert s.alive() and endpoint(note) and endpoint(files),'save failure closed a prepared/unsaved child'
        assert 'session end commit action=Shutdown' not in s.trace()[mark:],'prepare failure sent commit'
        assert s.note.is_dir() and s.note.stat().st_ino==fixture_inode and not list(s.note.iterdir())
        time.sleep(.25);s.snapshot('save-failure-refused')
        # Confirm on the explicit error dialog is disabled and cannot retry.
        requests=s.trace().count('session end requested action=Shutdown')
        s.dialog_click('Shutdown','confirm',mark);time.sleep(.3)
        assert s.trace().count('session end requested action=Shutdown')==requests
        assert endpoint(note) and endpoint(files)
        s.ptr.key('Escape');s.marker('session dialog cancel action=Shutdown',mark)
        # Remove ONLY the empty test directory just created, then normal
        # user confirmation must save the same retained text and reap peers.
        assert s.note.is_dir() and s.note.stat().st_ino==fixture_inode;s.note.rmdir()
        mark=s.dialog('Shutdown');s.dialog_click('Shutdown','confirm',mark)
        s.marker('session end completed action=Shutdown',mark,timeout=25,allow_exit=True)
        assert s.proc.wait(timeout=20)==0 and not endpoint(note) and not endpoint(files)
        assert s.note.read_text()==NOTE
        return {'saveFailureRefused':True,'noCommitDuringFailure':True,'bothOwnedChildrenPreserved':True,
                'errorConfirmDisabled':True,'retrySavedExactRetainedText':True,'gracefulRetryReapedBothChildren':True}


def restart_case(a):
    # First show the fail-closed direct unsupervised case, then exercise
    # the actual shipping launcher, not a simulated restart in test code.
    with session(a,'restart-unsupervised') as s:
        mark=s.dialog('Restart');s.dialog_click('Restart','confirm',mark)
        s.marker('session end refused reason=unsupervised',mark)
        assert s.alive()
    with session(a,'restart-launcher',supervised=True) as s:
        note=s.launch_note();old=s.pid;sock=s.sock;mark=s.dialog('Restart');s.dialog_click('Restart','confirm',mark)
        launcher_log=s.out/'launcher.log'
        s.wait(lambda:'Veyra nested restart requested' in launcher_log.read_text(),'real wrapper received dedicated restart result',timeout=40)
        s.wait(lambda:not endpoint(old),'old nested compositor exited',timeout=20)
        assert not sock.exists() and not endpoint(note) and s.note.read_text()==NOTE
        s.bind_launcher_child(exclude=old);s.attach_desktop()
        assert s.pid!=old and s.sock!=sock and s.sock.is_socket()
        s.snapshot('restarted-desktop');new=s.pid;new_sock=s.sock
        mark=s.dialog('Shutdown');s.dialog_click('Shutdown','confirm',mark)
        assert s.launcher.wait(timeout=25)==0
        assert not endpoint(new) and not new_sock.exists()
        return {'directRestartRefused':True,'actualLauncherRestart':True,'oldPid':old,'newPid':new,
                'oldAndNewSocketRemoved':True,'savedNotes':True,'launcherExitedZeroOnShutdown':True}


def main():
    safe_authentication()
    assert not os.environ.get('WAYLAND_DISPLAY') and not os.environ.get('WAYLAND_SOCKET'),'unset any inherited Wayland session'
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--theme',choices=('light','dark'),required=True)
    p.add_argument('--scale',type=int,choices=(1,2),required=True)
    p.add_argument('--out',type=Path,required=True)
    p.add_argument('--case',choices=('input','logout','shutdown','restart','save-failed','menu-only','all'),default='all')
    p.add_argument('--binary',type=Path,default=ROOT/'target/debug/veyra-compositor')
    p.add_argument('--pack',type=Path);p.add_argument('--reduced',action='store_true')
    p.add_argument('--xkb',choices=('us','ru','ua'),default='us',help='physical lock chord independently of guest layout; input case only for non-US')
    a=p.parse_args();assert a.xkb=='us' or a.case=='input','text saving expects US guest layout; use input-only for physical chord variants'
    a.out.mkdir(parents=True,exist_ok=False)
    cases={'input':input_case,'logout':logout_case,'shutdown':shutdown_case,'restart':restart_case}
    result={'theme':a.theme,'scale':a.scale,'reduced':a.reduced,'xkb':a.xkb,'scope':'private nested only','checks':{}}
    for name in cases if a.case=='all' else [a.case]:
        print(f'Running session QA {name}',flush=True)
        selected={'save-failed':save_failed_case,'menu-only':menu_only_case}.get(name) or cases[name]
        result['checks'][name]=selected(a)
        (a.out/'result.json').write_text(json.dumps(result,indent=2)+'\n')
    print('PASS nested session QA',a.theme,a.scale,a.case,flush=True)

if __name__=='__main__':main()
