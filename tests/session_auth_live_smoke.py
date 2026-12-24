#!/usr/bin/env python3
"""Real Veyra-only auth in private Xvfb and synthetic XDG profile.

Never uses a host password/account or logs fixture plaintext. Random ASCII
secrets exist only in the process and local key injection while the nested app
holds keyboard focus. Test hashes are written exclusively inside private temp
roots and removed afterward. No actual host authentication/power operation.
"""
import argparse, hashlib, json, os, re, secrets, tempfile, time
import numpy as np
from pathlib import Path
from session_power_live_smoke import Session, CLIENT_EVENT, chord, SOCKET
from nested_smoke import Pointer
from native_control_capture import verify_root_geometry
from notification_layout_live_smoke import compact_window
from notification_motion_smoke import FrameProbe
from dock_stateful_live_smoke import safe_authentication
from spotlight_live_smoke import fast_keys
from session_visual_material_smoke import rgb, changed_pixels
from file_menu_smoke import ROOT

MAGIC=b'VEYRA-SCRYPT-v1\n'
SCHEME={'n':131072,'r':8,'p':1,'maxmem':192*1024*1024,'dklen':32}
SUB='session auth submitted'
RES='session auth result='

class AuthSession(Session):
    def attach_desktop(self):
        self.marker('session secure frame screen=Login',timeout=35)
        def socket():
            m=SOCKET.findall(self.stdout.read_text(errors='replace'))
            path=Path(m[-1]) if m else None
            return path if path and path.is_socket() else None
        self.sock=self.wait(socket,'private auth Wayland socket')
        assert self.sock.is_relative_to(self.stage/'runtime')
        self.ptr=Pointer();self.ptr.focus_outer();compact_window(self.ptr,*self.physical)
        time.sleep(.35);verify_root_geometry(self.ptr,self.physical)
        self.probe=FrameProbe(self.ptr)
        self.marker(f'session secure frame screen=Login size={self.physical[0]}x{self.physical[1]}',timeout=20)
    def field(self,mark=0):
        points=self.wait(lambda:re.findall(r'session password field center=(-?\d+),(-?\d+)',self.trace()[mark:]),'actual password field bounds')
        self.click(*map(int,points[-1]))

def setup(s,secret,malformed=False):
    path=Path(s.env['XDG_CONFIG_HOME'])/'veyra/auth/password.v1'
    assert path.is_relative_to(s.stage) and not path.exists()
    path.parent.mkdir(mode=0o700,parents=True)
    salt=secrets.token_bytes(16)
    payload=MAGIC+salt+hashlib.scrypt(secret.encode(),salt=salt,**SCHEME)
    fd=os.open(path,os.O_WRONLY|os.O_CREAT|os.O_EXCL,0o600)
    with os.fdopen(fd,'wb') as stream:stream.write(payload[:-1] if malformed else payload)
    assert path.stat().st_mode&0o777==0o600 and path.parent.stat().st_mode&0o777==0o700
    return path,payload

def type_secret(s,value):
    fast_keys(s.ptr,value);time.sleep(.12)

def check_blocked(s,mark,screen):
    assert f'session screen {screen}->Desktop' not in s.trace()[mark:],'auth bypass'
    assert s.alive()
    s.no_client_pixels(s.frame())

def submit(s,mark,result):
    s.ptr.key('Return')
    s.marker(SUB,mark)
    s.marker(RES+result,mark,timeout=20)

def auth_case(s,secret):
    # First startup must be Login, not a visible unverified desktop.
    s.marker('session auth mode=Password')
    s.marker('session secure frame screen=Login',timeout=15)
    assert 'session screen Login->Desktop' not in s.trace()
    s.snapshot('login-initial')
    mark=len(s.trace())
    # No demo empty Enter, Tab+Space, lock hotkey, or Escape bypass.
    s.ptr.key('Escape');chord(s.ptr,['Control_L','Super_L','q'])
    s.ptr.key('F8');s.ptr.key('Return');s.ptr.key('Tab');s.ptr.key('space');s.ptr.key('Escape');check_blocked(s,mark,'Login');s.field()
    # An incorrect password is actually checked and rejected.
    wrong=''.join(secrets.choice('abcdefghijklmnopqrstuvwxyz') for _ in range(len(secret)))
    assert wrong!=secret
    # Distinct same-length credentials must look the same in the password
    # control; neither may be rasterized as actual cleartext. Use a stable
    # central field inset, excluding borders/cursor and any focus decoration.
    def field_pixels():
        _,_,x,y,w,h=map(int,re.findall(r'session password field center=(-?\d+),(-?\d+) bounds=(-?\d+),(-?\d+),(\d+)x(\d+)',s.trace())[-1])
        S=s.a.scale
        return rgb(s)[(y+4)*S:(y+h-4)*S,(x+8)*S:(x+w-8)*S]
    type_secret(s,wrong);time.sleep(.25);masked1=field_pixels()
    s.ptr.key('Escape');type_secret(s,secret);time.sleep(.25);masked2=field_pixels()
    # Caret may blink, but 16 distinct characters cannot leave different
    # glyph patterns. A narrow insertion caret is allowed.
    assert changed_pixels(masked1,masked2)<=40*s.a.scale**2,'same-length password rendered distinguishable plaintext'
    s.ptr.key('Escape');type_secret(s,wrong);time.sleep(.25);s.snapshot('login-masked-input')
    attempt=len(s.trace());submit(s,attempt,'invalid')
    # Pending/backoff rejects a full new correct credential and fresh
    # repeated Enter, not just empty submissions. Attempt immediately after
    # rejection so the first one-second cooldown has not expired.
    count=s.trace().count(SUB)
    type_secret(s,secret)
    s.ptr.key('Return');s.ptr.key('Return')
    assert s.trace().count(SUB)==count,'retry accepted during backoff'
    s.snapshot('login-invalid');check_blocked(s,mark,'Login')
    s.marker('session auth retry-ready',attempt,timeout=10)
    s.field();type_secret(s,wrong)
    attempt=len(s.trace());submit(s,attempt,'invalid')
    rejected=time.monotonic()
    time.sleep(1.1);assert 'session auth retry-ready' not in s.trace()[attempt:],'second retry backoff did not grow'
    s.marker('session auth retry-ready',attempt,timeout=10)
    assert time.monotonic()-rejected>=1.6,'second backoff too short'
    # Losing real outer-window focus during async verification must
    # invalidate the authorization handoff even if the hash is correct.
    s.field();type_secret(s,secret)
    attempt=len(s.trace());fast_keys(s.ptr,['Return']);s.marker(SUB,attempt)
    assert RES+'verified' not in s.trace()[attempt:],'verification finished before focus-loss injection'
    s.ptr.lib.XSetInputFocus(s.ptr.d,s.ptr.lib.XDefaultRootWindow(s.ptr.d),1,0)
    s.ptr.lib.XFlush(s.ptr.d)
    s.marker(RES+'discarded',attempt,timeout=20)
    check_blocked(s,attempt,'Login')
    s.ptr.focus_outer();time.sleep(.15)
    # After wrong password (or invalidated authorization) the field is
    # cleared; correct password plus typo/backspace should authenticate.
    s.field();type_secret(s,secret+'x');s.ptr.key('BackSpace')
    attempt=len(s.trace());submit(s,attempt,'verified')
    s.screen('Login','Desktop',attempt)
    # Lock a real Wayland peer while key down. No release, text, pointer,
    # clipboard shortcut or app switcher goes to the guest while locked.
    peer,events,point=s.launch_foreign()
    mark=len(s.trace());s.ptr.hold_key('b',1)
    chord(s.ptr,['Control_L','Super_L','q']);s.screen('Desktop','Locked',mark)
    s.wait(lambda:'window-unfocused' in events.read_text(),'real guest focus revoked')
    get=lambda:events.read_text();ev=CLIENT_EVENT.findall(get())
    s.ptr.hold_key('b',0);s.ptr.key('Escape');s.ptr.key('F8')
    chord(s.ptr,['Control_L','c']);chord(s.ptr,['Control_L','v']);chord(s.ptr,['Alt_L','Tab'])
    s.click(*point);check_blocked(s,mark,'Locked')
    # Escape clears any field focus/partial string safely; exact traced
    # field hit (if available) is preferred to assumed pixel positions.
    s.ptr.key('Escape');s.field(mark)
    type_secret(s,secret)
    s.snapshot('locked-masked-input')
    # Pointer explicit submit uses the same auth gate; not demo bypass.
    attempt=len(s.trace());s.primary(mark)
    s.marker(SUB,attempt);s.marker(RES+'verified',attempt,timeout=20)
    s.screen('Locked','Desktop',attempt)
    assert CLIENT_EVENT.findall(get())==ev,'locked password or input leaked into peer'
    before=get().count('received-f8');s.ptr.key('F8')
    s.wait(lambda:get().count('received-f8')>before,'prior guest focus restored without click')
    assert peer.poll() is None
    # Sleep wake key must not count as password character or submit.
    mark=s.action('Sleep');s.screen('Desktop','Sleeping',mark)
    ev=CLIENT_EVENT.findall(get());wake=len(s.trace());s.ptr.key('Return')
    s.screen('Sleeping','Locked',wake);check_blocked(s,wake,'Locked')
    assert SUB not in s.trace()[wake:] and CLIENT_EVENT.findall(get())==ev
    s.field(wake);type_secret(s,secret);attempt=len(s.trace());submit(s,attempt,'verified')
    s.screen('Locked','Desktop',attempt)
    assert secret not in get() and wrong not in get()
    # Logout must return to password Login same PID, not demo entry.
    from native_control_capture import stop
    stop(peer);mark=s.dialog('Logout');s.dialog_click('Logout','confirm',mark)
    s.marker('session end completed action=Logout',mark,timeout=20)
    s.screen('Ending','Login',mark);check_blocked(s,mark,'Login')
    s.field(mark);type_secret(s,secret);attempt=len(s.trace());submit(s,attempt,'verified')
    s.screen('Login','Desktop',attempt)
    assert secret not in s.trace() and wrong not in s.trace(),'plaintext fixture in compositor logs'
    return {'startupRequiresAuth':True,'invalidRejected':True,'retryRateLimited':True,'secondBackoffGrows':True,'focusLossInvalidatesVerification':True,'sameLengthMaskPixels':True,'correctAfterBackspace':True,'sleepWakeRequiresAuth':True,
            'lockInputIsolated':True,'authPointerSubmit':True,'focusRestored':True,'logoutRequiresAuth':True,'noFixturePlaintextInPeerOrTrace':True}

def malformed_case(s,secret):
    s.marker('session auth mode=Unavailable');s.marker('session secure frame screen=Login',timeout=15)
    mark=len(s.trace());type_secret(s,secret);s.ptr.key('Return')
    s.ptr.key('Escape');s.ptr.key('Tab');s.ptr.key('Return')
    if re.search(r'session primary button center=',s.trace()):s.primary(0)
    time.sleep(.25);check_blocked(s,mark,'Login')
    assert RES+'verified' not in s.trace()
    s.snapshot('auth-unavailable')
    return {'malformedFailClosed':True,'cannotEnterDemo':True}

def main():
    safe_authentication()
    assert not os.environ.get('WAYLAND_DISPLAY') and not os.environ.get('WAYLAND_SOCKET')
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--theme',choices=('light','dark'),required=True);p.add_argument('--scale',type=int,choices=(1,2),required=True)
    p.add_argument('--binary',type=Path,default=ROOT/'target/debug/veyra-compositor');p.add_argument('--out',type=Path,required=True)
    p.add_argument('--pack',type=Path);p.add_argument('--malformed',action='store_true')
    a=p.parse_args();a.case='auth';a.reduced=True;a.xkb='us'
    secret=''.join(secrets.choice('abcdefghijklmnopqrstuvwxyz') for _ in range(16))
    with tempfile.TemporaryDirectory(prefix='veyra-dock-catalog.',dir='/tmp') as temp:
        s=AuthSession(a,Path(temp),a.out)
        path,payload=setup(s,secret,a.malformed)
        try:
            s.start()
            result=malformed_case(s,secret) if a.malformed else auth_case(s,secret)
            assert path.read_bytes()==(payload[:-1] if a.malformed else payload),'auth verifier unexpectedly modified'
            assert secret.encode() not in path.read_bytes()
        finally:s.end()
        assert secret not in s.trace() and payload.hex() not in s.trace(),'auth material logged'
    (a.out/'result.json').write_text(json.dumps({'scope':'private Veyra auth only','theme':a.theme,'scale':a.scale,
        'binarySha256':hashlib.sha256(a.binary.read_bytes()).hexdigest(),'checks':result},indent=2)+'\n')
    print('PASS Veyra-only auth',a.theme,a.scale,'malformed' if a.malformed else 'valid',flush=True)

if __name__=='__main__':main()
