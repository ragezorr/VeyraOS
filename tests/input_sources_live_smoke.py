#!/usr/bin/env python3
"""Private nested Input Sources QA with a real Wayland xkbcommon peer.

The guest decodes protocol keymap and modifiers and actual physical key
events. No host layout/config changes, no real password or host bus.
All data is disposable in owner-only private Xvfb profile.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import secrets
import subprocess
import tempfile
import time
import numpy as np
from dock_catalog_live_smoke import executable_name,color_bbox
from dock_stateful_live_smoke import safe_authentication
from file_menu_smoke import ROOT
from session_power_live_smoke import Session, chord, CLIENT_EVENT, endpoint, FOREIGN_RGB, DOCK_NOTES
from session_visual_material_smoke import rgb,changed_pixels
from notification_layout_live_smoke import wheel
from session_auth_live_smoke import AuthSession,setup,SUB,RES
from spotlight_live_smoke import fast_keys

MAGIC='VEYRA-INPUT-SOURCES-1'
KEYTEXT=re.compile(r'qa keytext code=(\d+) group=(\d+) utf32=([0-9a-f]+)')
TRIGGER=re.compile(r'desktop input source anchor (-?\d+),(-?\d+)')
MENU_ROW=re.compile(r'desktop input source row action=([^ ]+) center=(-?\d+),(-?\d+) bounds=(-?\d+),(-?\d+),(\d+)x(\d+)(?: active=(\d))?')
SETTINGS_PAGE=re.compile(r'settings page=([\w-]+) back=(\d+) forward=(\d+)')
SETTINGS_CTL=re.compile(r'settings keyboard control action=([\w-]+) rect=(-?\d+(?:\.\d+)?),(-?\d+(?:\.\d+)?) (\d+(?:\.\d+)?)x(\d+(?:\.\d+)?)')
DOCK_SETTINGS=re.compile(r'local\.veyra\.Settings:(-?\d+),(-?\d+)')
LABELS={'us':'Us','ru':'Ru','ua':'Ua'}
CODES={'us':0x73,'ru':0x44b,'ua':0x456}

def private_write(s,content):
    p=Path(s.env['XDG_CONFIG_HOME'])/'veyra/input-sources'
    assert p.is_relative_to(s.stage/'config')
    p.parent.mkdir(mode=0o700,parents=True,exist_ok=True)
    assert not p.is_symlink()
    if p.exists():assert p.is_file() and p.stat().st_nlink==1
    fd,tmp=tempfile.mkstemp(prefix='.qa-input-',dir=p.parent)
    try:
        with os.fdopen(fd,'wb') as f:f.write(content);f.flush();os.fsync(f.fileno())
        os.replace(tmp,p)
    finally:
        if os.path.exists(tmp):os.unlink(tmp)
    assert p.stat().st_mode&0o777==0o600
    return p

def encode(sources,show=True,alt_shift=False):
    return (f'{MAGIC}\nsources={",".join(sources)}\nshow-indicator={int(show)}\nalt-shift={int(alt_shift)}\n').encode()

def compile_xkb_peer(stage):
    """Derive disposable actual guest from existing opaque fixture; augment
    keymap, modifiers and key listeners, not product code or existing fixture."""
    source=(ROOT/'tests/dock_catalog_test_client.c').read_text()
    def replace(old,new):
        nonlocal source
        assert source.count(old)==1,old
        source=source.replace(old,new)
    replace('#include <wayland-client.h>', '#include <wayland-client.h>\n#include <xkbcommon/xkbcommon.h>')
    replace('static struct wl_keyboard *keyboard;', '''static struct wl_keyboard *keyboard;
static struct xkb_context *qa_context;
static struct xkb_keymap *qa_keymap;
static struct xkb_state *qa_state;''')
    replace('''static void keymap(void *u, struct wl_keyboard *k, uint32_t format, int32_t fd, uint32_t size)
{
    close(fd);
}''','''static void keymap(void *u, struct wl_keyboard *k, uint32_t format, int32_t fd, uint32_t size)
{
    if (format != WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1 || !size || size > (4u<<20)) { fprintf(logfile,"qa keymap invalid format=%u size=%u\\n",format,size); fflush(logfile); close(fd); exit(9); }
    char *data=mmap(NULL,size,PROT_READ,MAP_PRIVATE,fd,0);
    if(data==MAP_FAILED) { fprintf(logfile,"qa keymap mmap errno=%d size=%u\\n",errno,size);fflush(logfile);close(fd);exit(9); }
    close(fd);
    // Some senders count the trailing NUL, others send exact text length.
    // Copy into an explicitly terminated bounded buffer for xkbcommon.
    char *text=malloc((size_t)size+1);
    if(!text) exit(9);
    memcpy(text,data,size);text[size]='\\0';
    fprintf(logfile,"qa keymap mapped bytes=%u terminal_nul=%d\\n",size,data[size-1]=='\\0');fflush(logfile);
    munmap(data,size);
    if(!qa_context) qa_context=xkb_context_new(XKB_CONTEXT_NO_FLAGS);
    if(!qa_context) exit(9);
    struct xkb_keymap *km=xkb_keymap_new_from_string(qa_context,text,XKB_KEYMAP_FORMAT_TEXT_V1,XKB_KEYMAP_COMPILE_NO_FLAGS);
    free(text);
    if(!km) {note("qa xkb parse failed");exit(9);}
    if(qa_state)xkb_state_unref(qa_state);
    if(qa_keymap)xkb_keymap_unref(qa_keymap);
    qa_keymap=km;qa_state=xkb_state_new(km);
    if(!qa_state) exit(9);
    fprintf(logfile,"qa keymap groups=%u\\n",xkb_keymap_num_layouts(km));
    fflush(logfile);
}''')
    replace('''    if (state != WL_KEYBOARD_KEY_STATE_PRESSED)
        return;''','''    if (state != WL_KEYBOARD_KEY_STATE_PRESSED)
        return;
    if(qa_state) {
        uint32_t group=xkb_state_serialize_layout(qa_state,XKB_STATE_LAYOUT_EFFECTIVE);
        uint32_t utf=xkb_state_key_get_utf32(qa_state,code+8);
        fprintf(logfile,"qa keytext code=%u group=%u utf32=%x\\n",code,group,utf);
        fflush(logfile);
    }''')
    replace('''static void mods(void *u, struct wl_keyboard *k, uint32_t serial, uint32_t d, uint32_t l, uint32_t s, uint32_t g)
{
}''','''static void mods(void *u, struct wl_keyboard *k, uint32_t serial, uint32_t d, uint32_t l, uint32_t s, uint32_t g)
{
    if(qa_state)xkb_state_update_mask(qa_state,d,l,s,0,0,g);
    fprintf(logfile,"qa modifiers group=%u\\n",g);
    fflush(logfile);
}''')
    gen=stage/'generated';path=gen/'qa-input-peer.c';path.write_text(source)
    libs=shlex.split(subprocess.check_output(['pkg-config','--cflags','--libs','wayland-client','gio-2.0','xkbcommon'],text=True,timeout=8))
    exe=stage/executable_name(0)
    subprocess.run(['cc','-std=c11','-Wall','-Wextra','-Wno-unused-parameter','-Werror','-I',gen,path,gen/'xdg-shell-protocol.c','-o',exe,*libs],check=True,timeout=15)
    return exe

def launch_xkb_peer(s):
    exe=compile_xkb_peer(s.stage);events=exe.with_name(exe.name+'.events')
    env={k:v for k,v in s.env.items() if k not in ('DISPLAY','WAYLAND_SOCKET')}
    env['WAYLAND_DISPLAY']=str(s.sock)
    with (s.out/'guest.stderr').open('w') as err:
        proc=subprocess.Popen([str(exe)],cwd=s.stage,env=env,stdin=subprocess.DEVNULL,stdout=err,stderr=err)
    s.children.append(proc);s.peer_events=events
    def ready():
        assert proc.poll() is None,('real xkb peer exited',proc.returncode,events.read_text() if events.exists() else '')
        return events.exists() and 'window-ready id=1' in events.read_text()
    s.wait(ready,'real xkb peer mapped')
    box=s.wait(lambda:color_bbox(s.probe,(0,0,*s.physical),FOREIGN_RGB),'actual opaque xkb peer pixels')
    x=(box[0]+box[2])/2/s.a.scale;y=(box[1]+box[3])/2/s.a.scale
    s.click(x,y);s.ptr.key('F8')
    s.wait(lambda:proc.poll() is None and 'received-f8' in events.read_text(),'real xkb peer click and keyboard focus')
    return proc,events,(x,y)

class InputSession(Session):
    def __init__(self,a,stage,out):
        super().__init__(a,stage,out)
        self.env.update(VEYRA_SETTINGS_TRACE='1',VEYRA_INPUT_SOURCE_TRACE='1',
                        VEYRA_INPUT_SOURCES_TRACE='1',VEYRA_DESKTOP_TRACE='1')
        self.sources_path=private_write(self,encode(['us','ru','ua']))
    def peer(self):
        return launch_xkb_peer(self)
    def state_trace(self):
        return self.trace()
    def trigger(self,mark=0):
        points=self.wait(lambda:TRIGGER.findall(self.trace()[mark:]),'actual input source indicator trigger')
        return tuple(map(int,points[-1]))
    def open_menu(self):
        mark=len(self.trace());self.click(*self.trigger())
        self.marker('desktop input source menu open=true',mark)
        time.sleep(.3)
        return mark
    def menu_rows(self,mark):
        def collect():
            rows={action:tuple(map(int,(cx,cy,x,y,w,h))) for action,cx,cy,x,y,w,h,_ in MENU_ROW.findall(self.trace()[mark:])}
            return rows if 'Settings' in rows and any(a.startswith('Select(') for a in rows) else None
        return self.wait(collect,'actual input source menu row geometry')
    def active_row(self,mark,layout):
        rows=MENU_ROW.findall(self.trace()[mark:]);latest={r[0]:r[-1] for r in rows}
        assert [name for name,active in latest.items() if active=='1']==[f'Select({LABELS[layout]})'],latest
    def menu_select(self,layout):
        m=self.open_menu();rows=self.menu_rows(m)
        requested=f'Select({LABELS[layout]})';assert requested in rows,rows
        self.click(*rows[requested][:2]);self.marker('desktop input source menu open=false',m)
        time.sleep(.25)
    def snapshot_park(self,name):
        self.park();self.snapshot(name)
    def key_for(self,events,layout):
        at=len(events.read_text());self.ptr.key('s')
        def pred():
            vals=KEYTEXT.findall(events.read_text()[at:])
            return next(((int(code),int(group),int(utf,16)) for code,group,utf in vals if code=='31'),None)
        result=self.wait(pred,'actual Wayland physical S received by guest')
        assert result[2]==CODES[layout],('actual decoded key mismatch',layout,result)
        return {'evdev':result[0],'group':result[1],'utf32':f'U+{result[2]:04X}'}
    def shortcut(self,events,keys):
        before=len(events.read_text());chord(self.ptr,keys);time.sleep(.15)
        # Modifier edges themselves may be delivered before the final
        # physical chord; the shortcut's Space must never leak to guest.
        assert not re.search(r'window-key .*code=57 ',events.read_text()[before:]),'input switch Space leaked to guest'
    def restart(self,name):
        self.end()
        self.proc=None;self.children=[];self.sock=None
        self.out=self.out.parent/name;self.out.mkdir(parents=True,exist_ok=False)
        self.log=self.out/'native.log'
        self.start()

def core(s):
    peer,events,point=s.peer();get=lambda:events.read_text()
    s.wait(lambda:'qa keymap groups=3' in get(),'real guest received three-group keymap')
    result={}
    result['us']=s.key_for(events,'us')
    s.snapshot_park('topbar-us');top_us=rgb(s)
    s.shortcut(events,['Control_L','Alt_L','space']);result['ru']=s.key_for(events,'ru')
    s.snapshot_park('topbar-ru');top_ru=rgb(s)
    s.shortcut(events,['Control_L','space']);assert s.key_for(events,'us')==result['us']
    s.shortcut(events,['Control_L','space']);assert s.key_for(events,'ru')==result['ru']
    s.shortcut(events,['Control_L','Alt_L','space']);result['ua']=s.key_for(events,'ua')
    assert [result[x]['group'] for x in ('us','ru','ua')]==[0,1,2]
    s.snapshot_park('topbar-ua');top_ua=rgb(s)
    ax,ay=s.trigger();S=s.a.scale
    def icon(im):return im[max(0,ay-10)*S:(ay+10)*S,(ax-14)*S:(ax+14)*S]
    assert changed_pixels(icon(top_us),icon(top_ru))>=4*S*S and changed_pixels(icon(top_ru),icon(top_ua))>=4*S*S,'actual topbar glyph did not change with decoded source'
    m=s.open_menu();rows=s.menu_rows(m);s.active_row(m,'ua');s.park();s.snapshot('menu-ua');menu_ua=rgb(s)
    s.click(*rows['Select(Us)'][:2]);s.marker('desktop input source menu open=false',m)
    s.key_for(events,'us')
    m=s.open_menu();rows=s.menu_rows(m);s.active_row(m,'us');s.park();s.snapshot('menu-us');menu_us=rgb(s)
    # The selected mark must actually repaint both old and new selected rows.
    for selected in ('Select(Us)','Select(Ua)'):
        _,_,x,y,w,h=rows[selected]
        # Native mark lies x+7..16, center ±4; compare its exact
        # independent pixel patch, not the entire row or label.
        y0=(y+h//2-6)*S;y1=(y+h//2+6)*S;x0=(x+5)*S;x1=(x+19)*S
        a=menu_ua[y0:y1,x0:x1];b=menu_us[y0:y1,x0:x1]
        assert changed_pixels(a,b)>=4*S*S,'actual selected checkmark did not repaint'
    s.click(*rows['Select(Ua)'][:2]);s.marker('desktop input source menu open=false',m)
    s.key_for(events,'ua')
    # Actual keyboard menu navigation and guest input gate; Esc should
    # dismiss without delivering Esc (which would exit our disposable peer).
    m=s.open_menu();s.menu_rows(m);s.park();at=len(get())
    s.ptr.key('Down');s.ptr.key('Return');s.marker('desktop input source menu open=false',m)
    assert not re.search(r'window-key .*code=(108|28) ',get()[at:])
    s.key_for(events,'us')
    m=s.open_menu();s.menu_rows(m);at=len(get());s.ptr.key('Escape')
    s.marker('desktop input source menu open=false',m)
    assert peer.poll() is None and not re.search(r'window-key .*code=1 ',get()[at:])
    s.key_for(events,'us')
    # Held non-modifier may not silently change keymap mid-gesture:
    # the switch is deferred until *all* physical keys are released.
    s.ptr.hold_key('a',1);at=len(s.trace())
    s.shortcut(events,['Control_L','Alt_L','space'])
    assert 'input source active id=ru' not in s.trace()[at:],'group switched while a physical key held'
    s.ptr.hold_key('a',0)
    s.marker('input source active id=ru',at);s.key_for(events,'ru')
    s.shortcut(events,['Control_L','Alt_L','space']);s.key_for(events,'ua')
    # Physical Super+L must remain independent of active Cyrillic layout.
    mark=len(s.trace());chord(s.ptr,['Super_L','l']);s.screen('Desktop','Locked',mark)
    s.no_client_pixels(s.frame());events_before=CLIENT_EVENT.findall(get())
    s.ptr.key('s');s.ptr.key('F8');assert CLIENT_EVENT.findall(get())==events_before
    s.primary(mark);s.screen('Locked','Desktop',mark);s.key_for(events,'ua')
    # Invalid external file must be left byte-for-byte intact and last valid
    # live keymap retained. The fixture only owns its disposable profile.
    bad=b'VEYRA-INPUT-SOURCES-1\nsources=us,us,unknown\nshow-indicator=1\nalt-shift=0\n'
    private_write(s,bad);time.sleep(1.5)
    assert s.sources_path.read_bytes()==bad
    s.key_for(events,'ua')
    m=len(s.trace());at=len(get());private_write(s,encode(['us','ru']))
    s.marker('input sources applied layouts=us,ru active=us',m)
    s.wait(lambda:'qa keymap groups=2' in get()[at:],'actual guest received valid changed keymap after refusal')
    s.key_for(events,'us')
    m=len(s.trace());at=len(get());private_write(s,encode(['us','ru','ua']))
    s.marker('input sources applied layouts=us,ru,ua',m)
    s.wait(lambda:'qa keymap groups=3' in get()[at:],'actual guest received restored valid keymap')
    s.key_for(events,'us')
    assert peer.poll() is None
    # An actual shipped native SCTK client must process the received
    # multi-layout keymap as well, not only our instrumented guest. Notes
    # stores only synthetic text in the private XDG data root.
    coords=s.wait(lambda:DOCK_NOTES.findall(s.trace()),'actual Notes Dock position')
    m=len(s.trace());s.click(*map(int,coords[-1]));s.marker('dock launch local.veyra.Notes pid=',m)
    s.marker('client surface mapped',m);time.sleep(.3)
    chord(s.ptr,['Control_L','a']);s.ptr.key('s')
    chord(s.ptr,['Control_L','Alt_L','space']);s.ptr.key('s')
    chord(s.ptr,['Control_L','Alt_L','space']);s.ptr.key('s')
    chord(s.ptr,['Control_L','Alt_L','space']);chord(s.ptr,['Control_L','s'])
    s.wait(lambda:s.note.is_file() and s.note.read_text()=='sыі','actual native Notes saved mixed-script text')
    s.snapshot_park('native-notes-mixed')
    return {'actualGuestDecoded':result,'nativeNotesMixedScriptSaved':True,'previousShortcut':True,'nextShortcut':True,
            'spaceIntercepted':True,'menuKeyboardAndEscape':True,'deferredUntilAllKeysReleased':True,'menuSelection':True,'activeCheckTraceAndActualRowRepaint':True,'actualIndicatorGlyphChange':True,'physicalLockInUA':True,
            'lockInputIsolated':True,'layoutRetainedAfterUnlock':True,'invalidFilePreservesLiveKeymap':True,'validFileChangeRealKeymapRebuild':True}

class NativeSettings:
    def __init__(self,s):
        self.s=s;self.origin=None;self.pid=None;self.page_mark=0
    def locate(self):
        # First Settings toplevel in its own private profile. Read actual
        # red/amber/green window controls; no guessed client origin.
        S=self.s.a.scale
        def find():
            im=rgb(self.s);roi=im[25*S:110*S,:140*S].astype(np.int16)
            r,g,b=roi[:,:,0],roi[:,:,1],roi[:,:,2]
            yy,xx=np.where((r>200)&(g<160)&(b>80)&(r>g+65))
            if not len(xx) or len(xx)>500*S*S:return None
            if max(xx)-min(xx)>20*S or max(yy)-min(yy)>20*S:return None
            cx=(min(xx)+max(xx)+1)/(2*S);cy=(min(yy)+max(yy)+1)/(2*S)+25
            ox,oy=round(cx-19),round(cy-26)
            if not 0<=ox<=70 or not 15<=oy<=80:return None
            for dx,test in ((42,lambda r,g,b:(r>160)&(g>115)&(g>b+25)),
                            (65,lambda r,g,b:(g>130)&(g>r+15)&(g>b+15))):
                p=im[(oy+23)*S:(oy+29)*S,(ox+dx-3)*S:(ox+dx+3)*S].astype(np.int16)
                if int(test(p[:,:,0],p[:,:,1],p[:,:,2]).sum())<9*S*S:return None
            return ox,oy
        self.origin=self.s.wait(find,'actual native Settings traffic-light geometry')
    def start(self,baseline=False):
        if baseline:
            self.page_mark=len(self.s.trace())
            coords=self.s.wait(lambda:DOCK_SETTINGS.findall(self.s.trace()),'actual Settings dock point')
            self.s.click(*map(int,coords[-1]))
        else:
            self.page_mark=self.s.open_menu()
            row=self.s.menu_rows(self.page_mark)['Settings']
            self.s.click(*row[:2]);self.s.marker('desktop input source menu open=false',self.page_mark)
        self.pid=int(self.s.wait(lambda:re.search(r'dock launch local\.veyra\.Settings pid=(\d+)',self.s.trace()[self.page_mark:]),'actual native Settings launched')[1])
        assert Path(f'/proc/{self.pid}/exe').resolve().name=='veyra-settings'
        self.page('general' if baseline else 'keyboard',self.page_mark)
        time.sleep(.4)
        if baseline:return
        self.locate()
        if self.s.w<764 or self.s.h<590:
            # Existing normal placement may exceed the nested output. Record
            # that real first-map limitation, then use the actual green
            # window control to request a compact work-area configuration.
            self.snap('settings-initial-oversize')
            mark=len(self.s.trace());ox,oy=self.origin
            self.s.click(ox+65,oy+26)
            self.s.marker('window state maximized app=local.veyra.Settings',mark)
            time.sleep(.45);self.locate()
    def page(self,name,mark=0):
        self.s.wait(lambda:any(p==name for p,_,_ in SETTINGS_PAGE.findall(self.s.trace()[mark:])),f'native Settings route {name} not selected')
        self.page_mark=mark
        time.sleep(.25)
    def current_controls(self):
        # Trace is emitted as one layout block ending in settings scroll.
        # Older rows may now be disabled or clipped; never resurrect their
        # stale hit rectangles after scrolling or mutations.
        log=self.s.trace()
        ends=list(re.finditer(r'^settings scroll sidebar=.*$',log,re.M))
        latest=log[ends[-2].end() if len(ends)>1 else 0:ends[-1].end()] if ends else log
        return {label:tuple(round(float(n)) for n in nums)
                for label,*nums in SETTINGS_CTL.findall(latest)}
    def rect(self,action,mark=None,wait=True):
        def find():
            v=self.current_controls().get(action)
            if v is None:return None
            x,y,w,h=v;ox,oy=self.origin
            return v if w>5 and h>5 and 0<=ox+x+w/2<self.s.w and 0<=oy+y+h/2<self.s.h else None
        if found:=find():return found
        if not wait:return None
        # In compact mode controls may be stacked below the viewport;
        # scroll the real content pane, not the sidebar.
        for direction in (5,4):
            for _ in range(7):
                self.s.move(self.s.w*.78,self.s.h*.65)
                wheel(self.s.ptr,direction,3);time.sleep(.20)
                if found:=find():return found
        return self.s.wait(find,'actual visible keyboard control '+action,timeout=3)
    def click_rect(self,rect):
        x,y,w,h=rect;ox,oy=self.origin;self.s.click(ox+x+w/2,oy+y+h/2)
    def click(self,action,mark=None):
        at=len(self.s.trace());self.click_rect(self.rect(action,mark));time.sleep(.26);return at
    def stored(self,sources,show=True,alt=False):
        expected=encode(sources,show,alt)
        self.s.wait(lambda:self.s.sources_path.exists() and self.s.sources_path.read_bytes()==expected,
                    'persisted native preferences expected '+expected.decode().replace('\n',' '))
        assert self.s.sources_path.stat().st_mode&0o777==0o600
    def snap(self,name):
        self.s.park();self.s.snapshot(name)

def baseline(s):
    s.snapshot_park('before-topbar')
    w=NativeSettings(s);w.start(baseline=True);w.snap('before-settings')
    assert 'settings page=keyboard' not in s.trace()
    return {'actualOldTopbar':True,'actualOldSettings':True}

def settings(s):
    w=NativeSettings(s);w.start();w.snap('settings-keyboard')
    m=w.click('edit');w.page('input-sources',m);w.snap('settings-input-sources')
    # Native controls update actual persisted ordered configuration.
    w.click('select-ru')
    w.click('up-ru');w.stored(['ru','us','ua'])
    w.click('select-ua');w.click('remove-ua');w.stored(['ru','us'])
    m=w.click('add-menu');w.click('choose-de',m);w.snap('settings-add-source')
    w.click('add-de',m);w.stored(['ru','us','de'])
    w.snap('settings-reordered')
    m=w.click('add-menu');w.click('choose-fr',m);w.click('add-fr',m);w.stored(['ru','us','de','fr'])
    # At capacity the add-menu action is not emitted/hit; plus is visibly
    # disabled. A click at the first toolbar slot may not rewrite state.
    assert w.rect('add-menu',wait=False) is None
    rx,ry,rw,rh=w.rect('remove-fr');inode=s.sources_path.stat().st_ino
    w.click_rect((rx-rw-5,ry,rw,rh));w.stored(['ru','us','de','fr'])
    assert s.sources_path.stat().st_ino==inode
    w.snap('settings-max-sources')
    w.click('remove-fr');w.stored(['ru','us','de'])
    m=w.click('indicator');w.stored(['ru','us','de'],False);s.marker('desktop input source anchor hidden',m)
    w.click('alt-shift');w.stored(['ru','us','de'],False,True)
    w.snap('settings-hidden-indicator')
    # Check the independent visibility rule: show preference true, but
    # only one source remains, so the actual indicator must disappear.
    m=w.click('indicator');w.stored(['ru','us','de'],True,True);s.trigger(m)
    w.click('select-de');w.click('remove-de');w.stored(['ru','us'],True,True)
    w.click('select-us');minus=w.rect('remove-us');m=len(s.trace());w.click_rect(minus);w.stored(['ru'],True,True)
    s.marker('desktop input source anchor hidden',m)
    w.snap('settings-single-source')
    assert w.rect('remove-ru',wait=False) is None,'last remove exposed as enabled control'
    ax,ay,aw,ah=w.rect('add-menu');last=(ax+aw+5,ay,aw,ah)
    inode=s.sources_path.stat().st_ino;w.click_rect(last);time.sleep(.3)
    w.stored(['ru'],True,True)
    assert s.sources_path.stat().st_ino==inode,'disabled last remove unexpectedly rewrote file'
    # Re-add US and UA, retaining user-defined RU-first order; preference
    # controls and runtime indicator must be consistent across restart.
    for source,ordered in [('us',['ru','us']),('ua',['ru','us','ua'])]:
        m=w.click('add-menu');w.click('choose-'+source,m);at=w.click('add-'+source,m);w.stored(ordered,True,True)
        if source=='us':s.trigger(at)
    w.snap('settings-final-sources')
    old=s.pid;old_app=w.pid;s.restart('restart-'+s.a.theme+str(s.a.scale))
    assert old!=s.pid and not endpoint(old)
    s.wait(lambda:not endpoint(old_app),'old native Settings exited with previous private session')
    assert s.sources_path.read_bytes()==encode(['ru','us','ua'],True,True)
    peer,events,point=s.peer();decoded=s.key_for(events,'ru')
    assert decoded['group']==0,'restart did not use first ordered source'
    s.shortcut(events,['Control_L','Alt_L','space']);s.key_for(events,'us')
    # Optional Alt+Shift is a complete real physical combination and
    # must cycle to UA in the persisted new ordering.
    chord(s.ptr,['Alt_L','Shift_L']);s.key_for(events,'ua')
    m=s.open_menu();rows=s.menu_rows(m);s.park();s.snapshot('restart-menu')
    assert list(x for x in rows if x.startswith('Select('))==['Select(Ru)','Select(Us)','Select(Ua)'],rows
    return {'nativeSettingsDeepLink':True,'addRemoveReorder':True,'lastRemovalNoop':True,'maxAddNoop':True,
            'indicatorTogglePersisted':True,'singleSourceAutoHidden':True,'optionalAltShiftPersisted':True,'orderedRestart':True,
            'actualGuestAfterRestart':decoded,'actualAltShiftNext':True}

def auth_layouts(a):
    # Random synthetic mixed-script password, generated only in memory.
    # A true verifier built from Unicode is used; actual physical keys
    # must decode correctly under runtime groups or entry cannot succeed.
    physical=[('s'+''.join(secrets.choice('sfda') for _ in range(4))) for _ in range(3)]
    maps=[dict(zip('sfda','sfda')),dict(zip('sfda','ыавф')),dict(zip('sfda','іавф'))]
    secret=''.join(''.join(m[ch] for ch in chunk) for m,chunk in zip(maps,physical))
    with tempfile.TemporaryDirectory(prefix='veyra-dock-catalog.',dir='/tmp') as temp:
        s=AuthSession(a,Path(temp),a.out)
        s.env.update(VEYRA_INPUT_SOURCE_TRACE='1',VEYRA_INPUT_SOURCES_TRACE='1',VEYRA_DESKTOP_TRACE='1')
        source_path=private_write(s,encode(['us','ru','ua']))
        verifier,payload=setup(s,secret)
        def switch(layout):
            mark=len(s.trace());chord(s.ptr,['Control_L','Alt_L','space'])
            s.marker(f'input source active id={layout}',mark)
        def type_mixed():
            fast_keys(s.ptr,physical[0]);switch('ru')
            fast_keys(s.ptr,physical[1]);switch('ua')
            fast_keys(s.ptr,physical[2]);time.sleep(.2)
        try:
            s.start();s.marker('session auth mode=Password')
            s.field();type_mixed();s.snapshot('mixed-source-login-mask')
            mark=len(s.trace());s.ptr.key('Return');s.marker(SUB,mark)
            s.marker(RES+'verified',mark,timeout=20);s.screen('Login','Desktop',mark)
            peer,events,point=launch_xkb_peer(s)
            actual=events.read_text();assert 'qa keymap groups=3' in actual
            mark=len(s.trace());chord(s.ptr,['Super_L','l']);s.screen('Desktop','Locked',mark)
            s.no_client_pixels(s.frame());before=CLIENT_EVENT.findall(events.read_text())
            switch('us');s.field(mark);type_mixed();s.snapshot('mixed-source-locked-mask')
            submit_mark=len(s.trace());s.ptr.key('Return');s.marker(SUB,submit_mark)
            s.marker(RES+'verified',submit_mark,timeout=20);s.screen('Locked','Desktop',submit_mark)
            assert CLIENT_EVENT.findall(events.read_text())==before,'mixed-script auth leaked input into actual guest'
            after=len(events.read_text());s.ptr.key('s')
            s.wait(lambda:('qa keytext code=31 group=2 utf32=456' in events.read_text()[after:]),'UA source retained after mixed-script auth')
            assert secret not in s.trace() and secret not in events.read_text()
            assert verifier.read_bytes()==payload and source_path.read_bytes()==encode(['us','ru','ua'])
            return {'mixedUnicodeLoginAndLock':True,'sourceSwitchWhileSecure':True,'actualGuestRetainsUA':True,
                    'noCredentialLeak':True,'physicalSuperLInUA':True}
        finally:
            if hasattr(s,'peer_events') and s.peer_events.exists():shutil.copyfile(s.peer_events,s.out/'guest.events')
            s.end()

def main():
    safe_authentication()
    assert not os.environ.get('WAYLAND_DISPLAY') and not os.environ.get('WAYLAND_SOCKET')
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--theme',choices=('light','dark'),required=True);p.add_argument('--scale',type=int,choices=(1,2),required=True)
    p.add_argument('--binary',type=Path,default=ROOT/'target/debug/veyra-compositor');p.add_argument('--out',type=Path,required=True)
    p.add_argument('--pack',type=Path);p.add_argument('--case',choices=('core','settings','baseline','auth'),default='core')
    args=p.parse_args();args.reduced=True;args.xkb='us'
    if args.case=='auth':
        result=auth_layouts(args)
    else:
        with tempfile.TemporaryDirectory(prefix='veyra-dock-catalog.',dir='/tmp') as temp:
            s=InputSession(args,Path(temp),args.out)
            try:
                s.start()
                result={'core':core,'settings':settings,'baseline':baseline}[args.case](s)
            finally:
                if hasattr(s,'peer_events') and s.peer_events.exists():shutil.copyfile(s.peer_events,s.out/'guest.events')
                s.end()
    (args.out/'result.json').write_text(json.dumps({'theme':args.theme,'scale':args.scale,'scope':'private nested only',
        'binarySha256':hashlib.sha256(args.binary.read_bytes()).hexdigest(),'checks':result},indent=2)+'\n')
    print('PASS Input Sources',args.theme,args.scale,args.case,flush=True)
if __name__=='__main__':main()
