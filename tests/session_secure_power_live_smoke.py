#!/usr/bin/env python3
"""Real shared pre-login/locked menu on authenticated private Xvfb only.
No host credentials, power calls, block devices, or ISO operations.
"""
import argparse,json,os,subprocess,tempfile,time
from pathlib import Path
from session_power_live_smoke import Session,chord,CLIENT_EVENT
from session_auth_live_smoke import AuthSession,setup,type_secret,submit
from dock_stateful_live_smoke import safe_authentication
from native_control_capture import stop
from file_menu_smoke import ROOT
class LoginSession(AuthSession):
    def start(self):
        with self.log.open('w') as stream:
            self.proc=subprocess.Popen([self.binary,'--desktop','--login-screen'],cwd=ROOT,env=self.env,stdin=subprocess.DEVNULL,stdout=stream,stderr=stream)
            self.pid=self.proc.pid;self.stdout=self.log
        self.attach_desktop()
def key(s,key):
    s.ptr.key(key);time.sleep(.10)
def open_menu(s,screen):
    m=len(s.trace());key(s,'F10')
    s.marker(f'secure power menu open screen={screen}',m);s.marker('secure power view List',m)
    return m
def choose(s,i):
    # First Down selects the first available action, subsequent downs cycle.
    for _ in range(i+1):key(s,'Down')
    mark=len(s.trace());key(s,'Return')
    s.marker(f'secure power view Confirm({i})',mark)
    return mark
def cancel(s):
    # Explicit confirmation defaults to Cancel, and Enter release cancels.
    mark=len(s.trace());key(s,'Return');s.marker('secure power view Closed',mark)
    assert 'secure power confirmed' not in s.trace()[mark:]
def wake(s,screen):
    mark=len(s.trace());key(s,'Return');s.screen('Sleeping',screen,mark)
    assert f'session screen {screen}->Desktop' not in s.trace()[mark:]
def sleep(s,screen):
    open_menu(s,screen);choose(s,0);key(s,'Tab')
    mark=len(s.trace());key(s,'Return');s.marker(f'secure power confirmed Sleep screen={screen}',mark)
    s.screen(screen,'Sleeping',mark);wake(s,screen)
def login(s,screen,secret):
    mark=len(s.trace())
    if secret:
        s.field();type_secret(s,secret);submit(s,mark,'verified')
    else:
        key(s,'Tab');key(s,'Return')
    s.screen(screen,'Desktop',mark)
def exercise(s,secret):
    s.marker('session auth mode='+('Password' if secret else 'Demo'))
    s.snapshot('login-initial')
    mark=open_menu(s,'Login');s.marker('available=[true, true, true] screen=Login',mark)
    choose(s,2);s.snapshot('login-confirm-shutdown');cancel(s)
    # An outside click/escape or canceled confirmation must never unlock.
    assert 'session screen Login->Desktop' not in s.trace()
    open_menu(s,'Login');choose(s,2);key(s,'Tab')
    mark=len(s.trace());key(s,'Return')
    s.marker('secure power confirmed Shutdown screen=Login',mark);s.marker('secure power view Closed',mark)
    assert s.alive() and 'session screen Login->Desktop' not in s.trace()
    sleep(s,'Login')
    login(s,'Login',secret)
    s.marker('desktop frame ready',timeout=35);time.sleep(.65)
    peer,events,point=s.launch_foreign()
    mark=len(s.trace());chord(s.ptr,['Control_L','Super_L','q']);s.screen('Desktop','Locked',mark)
    s.wait(lambda:'window-unfocused' in events.read_text(),'foreign client isolated')
    before=CLIENT_EVENT.findall(events.read_text())
    mark=open_menu(s,'Locked');s.marker('available=[true, false, false] screen=Locked',mark)
    s.snapshot('locked-menu')
    # Shutdown and restart visibly disabled; click on disabled row cannot
    # arm a confirmation or send anything to the guest.
    s.click(s.w-110,29+6+2*33+15);time.sleep(.25)
    assert 'secure power view Confirm(2)' not in s.trace()[mark:]
    assert 'secure power confirmed' not in s.trace()[mark:]
    key(s,'Escape')
    sleep(s,'Locked');s.no_client_pixels(s.frame())
    assert before==CLIENT_EVENT.findall(events.read_text())
    login(s,'Locked',secret)
    stop(peer)
    # Real session end/return to Login in both authentication modes.
    mark=s.dialog('Logout');s.dialog_click('Logout','confirm',mark)
    s.marker('session end completed action=Logout',mark,timeout=25)
    s.screen('Ending','Login',mark)
    assert 'session screen Login->Desktop' not in s.trace()[mark:]
    login(s,'Login',secret)
    return {'menuShared':True,'cancelDefault':True,'previewShutdownNoHostAction':True,'preloginSleepReturnsLogin':True,
            'lockDisallowsDataLoss':True,'lockedSleepReturnsLocked':True,'guestInputIsolated':True,'logoutAndReentry':True}
def main():
    safe_authentication()
    assert not os.environ.get('WAYLAND_DISPLAY') and not os.environ.get('WAYLAND_SOCKET')
    p=argparse.ArgumentParser();p.add_argument('--theme',choices=('dark','light'),required=True)
    p.add_argument('--scale',type=int,choices=(1,2),required=True);p.add_argument('--out',type=Path,required=True)
    p.add_argument('--password',action='store_true');p.add_argument('--binary',type=Path,default=ROOT/'target/debug/veyra-compositor')
    p.add_argument('--pack',type=Path);a=p.parse_args();a.case='secure-power';a.reduced=True;a.xkb='us'
    secret='veyrafixtureonly' if a.password else None
    with tempfile.TemporaryDirectory(prefix='veyra-dock-catalog.',dir='/tmp') as stage:
        s=LoginSession(a,Path(stage),a.out)
        if secret:setup(s,secret)
        try:s.start();result=exercise(s,secret)
        finally:
            s.end()
            for events in Path(stage).glob('*.events'):
                (a.out/events.name).write_bytes(events.read_bytes())
    (a.out/'result.json').write_text(json.dumps({'auth':'password' if secret else 'passwordless','theme':a.theme,'scale':a.scale,'checks':result},indent=2)+'\n')
    print('PASS secure power/login/lock/logout',a.theme,a.scale,'password' if secret else 'passwordless')
if __name__=='__main__':main()
