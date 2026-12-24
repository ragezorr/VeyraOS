#!/usr/bin/env python3
"""Actual native continuous slider acceptance (private fixture Xvfb only).

Synthetic broker only. Real high-rate XTest events, actual XGetImage pixels,
authoritative readback and lease traces, no host radio/audio/display writes.
"""
import argparse
import json
import os
from pathlib import Path
import re
import signal
import statistics
import tempfile
import time

from dock_perf import TRACE, percentile
from dock_stateful_live_smoke import native_run, safe_authentication
from notification_layout_live_smoke import compact_window
from settings_controls_live_smoke import (Controls, AUTH_FD, CLIENT_REQ, BASE,
    CC_VOL, CC_BRIGHT, CC_CLOSED, CC_OPEN, CC_ANCHOR, ROW, FIELDS, field, env_for, kind_matches,
    pointer_position, radio_no_write, server_intents, unobscured, value, kv)
from settings_pages_live_smoke import center, write_png, sha

LEASE_BEGIN=re.compile(r"control slider begin (.*)")
LEASE_STEP=re.compile(r"control slider step (.*)")
LEASE_END=re.compile(r"control slider end (.*)")
LEASE_CANCEL=re.compile(r"control slider cancel (.*)")


def steps(trace,kind):
    return [v for line in LEASE_STEP.findall(trace) if kind_matches((v:=kv(line)).get('kind'),kind)]

def step_values(trace,kind):
    return [value(v.get('value')) for v in steps(trace,kind)]

def fast_motion(p,pt):
    p.test.XTestFakeMotionEvent(p.d,-1,*pt,0)
    p.lib.XFlush(p.d)

def button(p,down):
    p.test.XTestFakeButtonEvent(p.d,1,down,0)
    p.lib.XFlush(p.d)

def press_key(p,key):
    code=p.lib.XKeysymToKeycode(p.d,p.lib.XStringToKeysym(key.encode()))
    assert code
    p.test.XTestFakeKeyEvent(p.d,code,1,0)
    p.test.XTestFakeKeyEvent(p.d,code,0,0)
    p.lib.XFlush(p.d)

def key_chord(p,modifier,key):
    mod=p.lib.XKeysymToKeycode(p.d,p.lib.XStringToKeysym(modifier.encode()))
    p.test.XTestFakeKeyEvent(p.d,mod,1,0);press_key(p,key)
    p.test.XTestFakeKeyEvent(p.d,mod,0,0);p.lib.XFlush(p.d)


class Drag(Controls):
    def rail(self,kind,surface):
        if surface=='settings':
            return self.track(kind), lambda n:self.local(self.rail_point(kind,n)), lambda:self.raw(self.track(kind))
        start,end,y=CC_VOL if kind=='volume' else CC_BRIGHT
        rect=(start,y-10,end-start,20)
        return rect,lambda n:self.screen((start+round((end-start)*n/100),y)),lambda:self.t.probe.read((*self.screen(rect[:2]),rect[2]*self.scale,rect[3]*self.scale))
    def knob_center(self,kind):
        r=self.track(kind);stride,pixels=self.raw(r);w=r[2]*self.scale;h=r[3]*self.scale
        y=h//2;matches=[]
        for x in range(w):
            b,g,red=pixels[y*stride+x*4:y*stride+x*4+3]
            if max(b,g,red)-min(b,g,red)<=2 and ((251<=red<=255) or (235<=red<=239)):
                matches.append(x)
        runs=[]
        for x in matches:
            if runs and x==runs[-1][-1]+1:runs[-1].append(x)
            else:runs.append([x])
        candidates=[v for v in runs if 12*self.scale<=len(v)<=22*self.scale]
        if len(candidates)==1:return (candidates[0][0]+candidates[0][-1]+1)/2/self.scale
        # Dark actual composited pill can have a slightly attenuated white
        # RGB while still being a distinct white island over dark card.
        base=[pixels[(h//2)*stride+x*4:(h//2)*stride+x*4+3] for x in range(w)]
        if any(max(pixels[i:i+3])<120 for i in range(0,len(pixels),4)):
            runs=[]
            for x,v in enumerate(base):
                if min(v)>=180 and max(v)-min(v)<=12:
                    if runs and x==runs[-1][-1]+1:runs[-1].append(x)
                    else:runs.append([x])
            candidates=[v for v in runs if 12*self.scale<=len(v)<=22*self.scale]
            if len(candidates)==1:return (candidates[0][0]+candidates[0][-1]+1)/2/self.scale
        return None
    def assert_pill(self,kind,n):
        expected=self.rail_point(kind,n)[0]-self.track(kind)[0]
        actual=self.wait(lambda:c if (c:=self.knob_center(kind)) is not None and abs(c-expected)<=2 else None,
                         f'actual white pill not at held/final pointer center {kind}={n}')
        return actual
    def capture(self,name,surface):
        if surface=='settings':self.snapshot(name)
        else:self.cc_capture(name)
    def readback(self,kind,target,after,surface,pending=None):
        if surface=='settings':
            expected={kind:target}
            if pending is not None:expected['pending']=pending
            return self.wait_state(expected,after)
        expected={kind:target}
        if pending is not None:expected['pending']=pending
        return self.cc_state(expected,after)
    def wait_lease(self,pattern,kind,after,description):
        return self.wait(lambda:next((v for line in pattern.findall(self.trace()[after:]) if kind_matches((v:=kv(line)).get('kind'),kind)),None),description)
    def frame_changed(self,reader,before,start,cap=1.6):
        while time.monotonic()-start<cap:
            if reader()!=before:return (time.monotonic()-start)*1000
            time.sleep(.006)
        raise AssertionError('captured slider emitted no visible preview frame')
    def no_other(self,kind,after):
        t=self.trace()[after:]
        assert all(kind_matches(k,kind) for k in server_intents(t)),t
        assert all(kind_matches(v.get('kind'),kind) for v in [kv(x) for x in LEASE_STEP.findall(t)]),t
    def gesture(self,kind,initial,intermediate,final,*,surface='settings',burst=True,capture=None):
        p=self.t.ptr
        rect,point,read=self.rail(kind,surface)
        fast_motion(p,point(initial));time.sleep(.06)
        at=len(self.trace());t0=time.monotonic()
        # A CC press can reveal the old-position pill; sample the distant
        # target's upper pill pixels to isolate actual new-position feedback.
        if surface=='cc':
            tx,ty=point(intermediate);roi=(tx-7*self.scale,ty-6*self.scale,14*self.scale,3*self.scale)
            preview_reader=lambda:self.t.probe.read(roi)
        else:preview_reader=read
        button(p,1)
        try:
            # Initial click grabs current thumb; then genuine held motion.
            time.sleep(.025);before=preview_reader()
            fast_motion(p,point(intermediate));moved=time.monotonic()
            preview=self.frame_changed(preview_reader,before,moved)
            # Authoritative readback must arrive WHILE left button remains
            # held (XTest release hasn't occurred), not merely local visual.
            self.readback(kind,intermediate,at,surface)
            if capture:self.capture(capture+'-held-confirmed',surface)
            if surface=='settings':self.assert_pill(kind,intermediate)
            intermediate_ms=(time.monotonic()-moved)*1000
            self.wait_lease(LEASE_BEGIN,kind,at,'missing actual lease begin')
            self.no_other(kind,at)
            count=0
            burst_trace=len(self.trace())
            if burst:
                # Over 100 motion events/s, enough to outrun a 350ms worker.
                # One latest slot, not an unbounded queue of every event.
                for i in range(81):
                    fast_motion(p,point(10+(i*19)%86));count+=1
                    time.sleep(.006)
            fast_motion(p,point(final));count+=1
            burst_frames=[int(r[0])/1000 for r in TRACE.findall(self.trace()[burst_trace:]) if 0<int(r[0])<100000]
            last_pt=point(final)
            assert pointer_position(p)==last_pt,('physical pointer jumped/clamped',last_pt,pointer_position(p))
            time.sleep(.025)
            # Capture actual local preview before final broker ACK.
            if capture:self.capture(capture+'-before-release',surface)
        finally:
            release=time.monotonic();button(p,0)
        self.readback(kind,final,at,surface,False if surface=='cc' else None)
        end=self.wait_lease(LEASE_END,kind,at,'missing actual lease completion')
        assert value(end.get('confirmed')) is True,end
        last_readback_ms=(time.monotonic()-release)*1000
        t_end=time.monotonic()
        time.sleep(.42)
        if capture:self.capture(capture+'-settled',surface)
        if surface=='settings':self.assert_pill(kind,final)
        self.no_other(kind,at)
        values=step_values(self.trace()[at:],kind)
        assert values and values[-1]==final and intermediate in values,(kind,values,intermediate,final)
        assert all(isinstance(v,int) and (5 if kind=='brightness' else 0)<=v<=100 for v in values),(kind,values)
        # Do NOT require 60FPS on software Xvfb. Assert worker coalescing
        # with very broad time-bound; also exact final arrives and stays.
        if burst:
            assert len(values)<=min(count//4+2, int((t_end-t0)/.040)+2), (count,values)
            assert len(values)<count//4,(count,values)
        assert pointer_position(p)==last_pt,('pointer jumped after final confirmation',last_pt,pointer_position(p))
        self.readback(kind,final,at,surface)
        rows=[tuple(map(int,r)) for r in TRACE.findall(self.trace()[at:])]
        intervals=[r[0]/1000 for r in rows if 0<r[0]<100000]
        measurement={'surface':surface,'kind':kind,'heldConfirmed':intermediate,
            'finalConfirmed':final,'previewMs':round(preview,2),'heldReadbackMs':round(intermediate_ms,2),
            'finalReleaseReadbackMs':round(last_readback_ms,2),'motions':count,'workerValues':values,
            'submittedFrames':len(rows),'burstFrameCount':len(burst_frames),'burstCadenceP95Ms':round(percentile(burst_frames,.95),2) if burst_frames else None,'submissionCadenceP50Ms':round(statistics.median(intervals),2) if intervals else None,
            'submissionCadenceP95Ms':round(percentile(intervals,.95),2) if intervals else None}
        with (self.t.output/'gesture-metrics.jsonl').open('a') as f:f.write(json.dumps(measurement)+'\n')
        return measurement
    def cancel(self,kind,initial,moved,latest,action,*,surface='settings',name='cancel'):
        p=self.t.ptr
        _,point,_=self.rail(kind,surface)
        fast_motion(p,point(initial));time.sleep(.04);at=len(self.trace())
        button(p,1)
        try:
            time.sleep(.03);fast_motion(p,point(moved))
            self.wait_lease(LEASE_BEGIN,kind,at,'cancel test did not acquire lease')
            # First confirmed hardware update is allowed; later queued must
            # be discarded on cancellation, not rolled back/committed late.
            self.readback(kind,moved,at,surface)
            fast_motion(p,point(latest));time.sleep(.02)
            action_mark=len(self.trace());action()
            self.wait_lease(LEASE_CANCEL,kind,at,'gesture cancellation not witnessed: '+name)
            stopped=len(self.trace())
            # Physical release after cancellation cannot resurrect old hit.
        finally:button(p,0)
        time.sleep(.85)
        # At most ONE in-flight update may still settle after cancel. No
        # further dispatch can occur. Source logs dispatch separately where
        # available, but fallback check final confirmed step count.
        tail=self.trace()[stopped:]
        assert len(steps(tail,kind))==0,(name,tail)
        assert len(steps(self.trace()[action_mark:],kind))<=1,(name,self.trace()[action_mark:])
        self.no_other(kind,at)
        return {'name':name,'confirmedSteps':step_values(self.trace()[at:],kind),'afterCancelSteps':step_values(tail,kind)}


def actual(t):
    s=Drag(t);s.start();unobscured(s);s.page_to('sound')
    s.wait_state({'volume':55,'input-volume':35,'output-mute':False,'input-mute':False,'output-device':101,'input-device':201})
    results=[];cancels=[]
    results.append(s.gesture('volume',55,25,50,capture='sound-live'))
    # True bidirectional authoritative synchronization (existing open Settings).
    s.cc_open({'volume':50,'pending':False});s.cc_capture('cc-sound-50')
    at=len(s.trace());results.append(s.gesture('volume',50,75,65,surface='cc',capture='cc-volume-live'))
    s.cc_close();s.wait_state({'volume':65,'output-mute':False},at);s.snapshot('sound-from-cc-65')
    # Global lease serializes a Settings release and an immediate CC click.
    # Use direct XTest without helper's 70ms per-motion delay to hit busy window.
    p=t.ptr;at=len(s.trace());_,point,_=s.rail('volume','settings')
    fast_motion(p,point(32));button(p,1);time.sleep(.03);button(p,0)
    s.wait_lease(LEASE_BEGIN,'volume',at,'global lease not acquired')
    anchor=tuple(map(int,CC_ANCHOR.findall(s.trace())[-1]));fast_motion(p,anchor);button(p,1);button(p,0)
    s.t.marker(CC_OPEN,at)
    # Snapshot busy must be actually observed at CC admission. The fixture
    # worker still owns prior lease or it was explicitly canceled on focus.
    # Opening CC may cancel the original Settings lease before drawing.
    # Such cancellation legitimately frees the worker; never require an
    # already-ended lease to keep subsequent explicit action disabled.
    start,end,y=CC_BRIGHT;fast_motion(p,(start+round((end-start)*.2),y));button(p,1);button(p,0)
    s.wait_lease(LEASE_END,'volume',at,'first global lease not resolved')
    time.sleep(.45)
    tail=s.trace()[at:]
    peer=next((m for m in LEASE_BEGIN.finditer(tail) if kind_matches(kv(m[1]).get('kind'),'brightness')),None)
    if peer:
        ended=next(m for m in LEASE_END.finditer(tail) if kind_matches(kv(m[1]).get('kind'),'volume'))
        assert ended.start()<peer.start(),('overlapping global slider leases',tail)
        s.wait_lease(LEASE_END,'brightness',at,'sequential CC lease did not end')
        s.cc_state({'brightness':20,'pending':False})
        s.cc_set('brightness',72,72)
    else:
        s.cc_state({'brightness':72,'pending':False});s.cc_close()
    s.page_to('sound')
    current=field(s.latest_state(),*FIELDS['volume'])
    if current!=65:s.change('volume',65,expected={'volume':65})
    # Actual released macOS 27 speaker gesture: zero selects mute; visible
    # positive level unmutes explicitly via the slider. Mic never auto-unmutes.
    s.change('output-mute',True)
    results.append(s.gesture('volume',65,35,50,burst=False,capture='sound-manual-mute-live'))
    s.wait_state({'volume':50,'output-mute':True,'input-mute':False})
    results.append(s.gesture('volume',50,20,0,burst=False,capture='sound-zero-live'))
    s.wait_state({'volume':0,'output-mute':True,'input-volume':35,'input-mute':False})
    results.append(s.gesture('volume',0,20,100,burst=False,capture='sound-positive-live'))
    s.wait_state({'volume':100,'output-mute':False,'input-volume':35,'input-mute':False})
    s.direction('input');s.change('input-mute',True)
    results.append(s.gesture('input-volume',35,70,50,capture='sound-input-live'))
    s.wait_state({'input-volume':50,'output-mute':False,'input-mute':True,'volume':100})
    s.change('input-mute',False);s.direction('output')
    mute_rect=s.control_rect('output-mute')
    cancels.append(s.cancel('volume',100,35,77,lambda:fast_motion(t.ptr,s.local(center(mute_rect))),name='settings-cross-row'))
    s.wait_state({'output-mute':False,'input-mute':False})
    current=field(s.latest_state(),*FIELDS['volume'])
    # Real nested host focus loss (private X11 root, never user display).
    # Workspace shortcuts are intentionally blocked during pointer grab.
    def private_blur():
        p=t.ptr;p.lib.XSetInputFocus(p.d,p.lib.XDefaultRootWindow(p.d),1,0);p.lib.XFlush(p.d)
    cancels.append(s.cancel('volume',current,42 if current!=42 else 60,82,private_blur,name='settings-focus-loss'))
    t.ptr.focus_outer();s.settle();s.page_to('display')
    results.append(s.gesture('brightness',72,25,50,capture='display-live'))
    s.cc_open({'brightness':50,'pending':False});s.cc_capture('cc-display-50')
    _,hover,_=s.rail('brightness','cc');hx,hy=hover(50);roi=(hx-11,hy-8,22,16)
    before=t.probe.read(roi);fast_motion(t.ptr,(hx,hy-20));tm=time.monotonic()
    hovered_ms=s.frame_changed(lambda:t.probe.read(roi),before,tm)
    time.sleep(.35);after=t.probe.read(roi);assert after!=before,'CC title hover did not show native pill'
    s.cc_capture('cc-display-50-hover');fast_motion(t.ptr,(920,570));time.sleep(.42)
    assert t.probe.read(roi)==before,'CC hover pill persists at idle'
    s.cc_capture('cc-display-50-idle-after')
    at=len(s.trace());results.append(s.gesture('brightness',50,75,5,surface='cc',capture='cc-brightness-live'))
    s.cc_close();s.wait_state({'brightness':5},at);s.snapshot('display-floor-5')
    return remaining(s,results,cancels,hovered_ms)


def remaining(s,results,cancels,hovered_ms,cross_verified=True):
    t=s.t
    # Real keyboard semantics: Tab to the slider, End/Home are exact endpoints.
    # The user still sees no mandatory extra visual focus outline.
    p=t.ptr;at=len(s.trace());s.fast_click(s.rail_point('brightness',5))
    s.wait_lease(LEASE_END,'brightness',at,'explicit slider focus lease not settled');s.settle(False)
    at=len(s.trace());p.hold_key('End',1)
    try:s.wait_state({'brightness':100},at)
    finally:p.hold_key('End',0)
    s.wait_lease(LEASE_END,'brightness',at,'keyboard End did not complete');s.settle(False)
    at=len(s.trace());p.hold_key('Home',1)
    try:s.wait_state({'brightness':5},at)
    finally:p.hold_key('Home',0)
    s.wait_lease(LEASE_END,'brightness',at,'keyboard Home did not complete');s.settle()
    # Explicit left endpoint is clamped to floor5; no extra writes needed
    # when the requested endpoint already equals the authoritative value.
    s.change('brightness',50);s.snapshot('display-50')
    # Page transition while left button held, pending value cannot write later.
    cancels.append(s.cancel('brightness',50,30,80,lambda:key_chord(t.ptr,'Alt_L','Left'),name='settings-page'))
    s.page('sound');s.page_to('display')
    current=field(s.latest_state(),*FIELDS['brightness'])
    s.cc_open({'brightness':current})
    # Closing with Escape while CC rail is held prevents stale final write.
    target=40 if current!=40 else 60
    cancels.append(s.cancel('brightness',current,target,90,lambda:press_key(t.ptr,'Escape'),surface='cc',name='cc-close'))
    s.wait(lambda:re.findall(r'desktop control menu open=(?:true|false)',s.trace())[-1]==CC_CLOSED,'CC not dismissed')
    # Output resize changes the presented hit geometry and invalidates lease.
    s.cc_open();current=field(s.latest_state(),*FIELDS['brightness'])
    target=45 if current!=45 else 65
    cancels.append(s.cancel('brightness',current,target,85,lambda:compact_window(t.ptr,900,690),surface='cc',name='cc-output-resize'))
    compact_window(t.ptr,1000,740);s.settle()
    if re.findall(r'desktop control menu open=(?:true|false)',s.trace())[-1]=='desktop control menu open=true':s.cc_close()
    s.page_to('sound')
    mic_level=field(s.latest_state(),*FIELDS['input-volume'])
    # An app termination during a held lease is performed on this verified
    # disposable private Settings PID only, never the user's actual session.
    def private_kill():
        pid=s.pid;proc=Path(f'/proc/{pid}')
        assert proc.joinpath('exe').resolve().name=='veyra-settings'
        assert str(t.catalog).encode() in proc.joinpath('environ').read_bytes()
        os.kill(pid,signal.SIGKILL)
    current=field(s.latest_state(),*FIELDS['volume'])
    cancels.append(s.cancel('volume',current,47 if current!=47 else 37,83,private_kill,name='settings-owner-disconnect'))
    old=s.pid;s.wait(lambda:not Path(f'/proc/{old}').exists() or f'desktop child exit pid={old}' in s.trace(),'private Settings owner not reaped')
    s.start();assert s.pid!=old;s.page_to('sound');s.wait_state({'output-mute':False,'input-volume':mic_level,'output-device':101,'input-device':201})
    radio_no_write(s)
    s.close_app();before=s.trace();time.sleep(4.6);after=s.trace()
    idle={'frames':len(TRACE.findall(after))-len(TRACE.findall(before)),
          'probes':after.count('control probe ')-before.count('control probe '),
          'steps':len(LEASE_STEP.findall(after))-len(LEASE_STEP.findall(before))}
    assert idle['probes']==idle['steps']==0 and idle['frames']<=1,idle
    return {'gestures':results,'ccTitleHoverFirstVisibleMs':round(hovered_ms,2),'ccHoverRestoresIdle':True,'crossSurfaceLeasesNeverOverlap':cross_verified if cross_verified else 'not-repeated-in-focused-replay','cancellations':cancels,'idleBothClosed':idle,'captureHashes':s.capture_hashes}


def focused(t,extra=False):
    s=Drag(t);s.start();unobscured(s);s.page_to('sound')
    results=[s.gesture('volume',55,25,50,capture='sound-live')];cancels=[]
    s.cc_open({'volume':50});s.cc_capture('cc-sound-50');s.cc_close()
    if extra:
        s.direction('input');s.change('input-mute',True)
        results.append(s.gesture('input-volume',35,70,50,capture='sound-input-live'))
        s.wait_state({'input-volume':50,'input-mute':True,'output-mute':False,'volume':50})
        s.change('input-mute',False);s.direction('output')
        mute_rect=s.control_rect('output-mute')
        cancels.append(s.cancel('volume',50,35,77,lambda:fast_motion(t.ptr,s.local(center(mute_rect))),name='settings-cross-row'))
        s.wait_state({'output-mute':False,'input-mute':False});current=field(s.latest_state(),*FIELDS['volume'])
        def private_blur():
            p=t.ptr;p.lib.XSetInputFocus(p.d,p.lib.XDefaultRootWindow(p.d),1,0);p.lib.XFlush(p.d)
        cancels.append(s.cancel('volume',current,42 if current!=42 else 60,82,private_blur,name='settings-focus-loss'))
        t.ptr.focus_outer();s.settle()
    s.page_to('display')
    results.append(s.gesture('brightness',72,25,50,capture='display-live'))
    s.cc_open({'brightness':50,'pending':False});s.cc_capture('cc-display-50')
    _,hover,_=s.rail('brightness','cc');hx,hy=hover(50);roi=(hx-11,hy-8,22,16)
    before=t.probe.read(roi);fast_motion(t.ptr,(hx,hy-20));tm=time.monotonic()
    hovered_ms=s.frame_changed(lambda:t.probe.read(roi),before,tm)
    time.sleep(.35);assert t.probe.read(roi)!=before
    s.cc_capture('cc-display-50-hover');fast_motion(t.ptr,(920,570));time.sleep(.42);assert t.probe.read(roi)==before
    at=len(s.trace());results.append(s.gesture('brightness',50,75,5,surface='cc',capture='cc-brightness-live'))
    s.cc_close();s.wait_state({'brightness':5},at);s.snapshot('display-floor-5')
    # In focused replay, preserve initial mic level (35; prior full verified 50).
    return remaining(s,results,cancels,hovered_ms,False)


def failure(t):
    s=Drag(t);s.start();s.page_to('sound');s.wait_state({'volume':55})
    p=t.ptr;_,point,_=s.rail('volume','settings');fast_motion(p,point(55));time.sleep(.04);at=len(s.trace())
    button(p,1)
    try:
        fast_motion(p,point(90));s.wait_lease(LEASE_BEGIN,'volume',at,'fault lease absent')
        # Failed backend must preserve confirmed value, stop future motion.
        s.wait(lambda:any(value(v.get('confirmed')) is False for v in (kv(m) for m in LEASE_END.findall(s.trace()[at:]))) or
               any(value(v.get('actual'))==55 for v in steps(s.trace()[at:],'volume')),'failed write not reported honestly')
        fast_motion(p,point(40));time.sleep(.25)
    finally:button(p,0)
    time.sleep(.6);s.wait_state({'volume':55,'output-mute':False},at);s.snapshot('sound-failed-live')
    s.no_other('volume',at)
    s.cc_open({'volume':55});s.cc_capture('cc-after-failed-live');s.cc_close()
    s.direction('input');s.change('input-volume',65,expected={'input-volume':65,'volume':55})
    s.close_app()
    return {'failedWriteConfirmedUnchanged':True,'availablePeerStillWorks':True,'captureHashes':s.capture_hashes}


def stale(t):
    s=Drag(t);s.start();s.page_to('sound');s.wait_state({'volume':55,'output-device':101})
    p=t.ptr;_,point,_=s.rail('volume','settings');fast_motion(p,point(55));time.sleep(.04);at=len(s.trace());button(p,1)
    try:
        fast_motion(p,point(25));s.wait_state({'volume':25},at)
        # Fixture replaces old physical default endpoint after first write.
        # Old lease cannot follow the changed default to QA Headphones.
        fast_motion(p,point(85));time.sleep(.2)
    finally:button(p,0)
    end=s.wait_lease(LEASE_END,'volume',at,'stale authority lease did not terminate')
    assert value(end.get('confirmed')) is False,end
    s.wait_state({'output-device':102,'volume':42},at);s.settle()
    assert step_values(s.trace()[at:],'volume')==[25],s.trace()[at:]
    s.snapshot('sound-stale-default');s.cc_open({'volume':42});s.cc_close()
    s.change('volume',60,expected={'volume':60,'output-device':102})
    s.close_app()
    return {'oldLeaseRejectedOnNewDefault':True,'newEndpointUnmodifiedUntilFreshGesture':True,'captureHashes':s.capture_hashes}

def main():
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--theme',choices=('light','dark'),required=True);p.add_argument('--out',required=True,type=Path);p.add_argument('--part',choices=('all','full','focused','fault','stale'),default='all');a=p.parse_args();safe_authentication();a.out.mkdir(parents=True,exist_ok=True);result={}
    for part in ('full','focused','fault','stale'):
        if a.part not in ('all',part) or part=='focused' and a.part=='all':continue
        out=a.out/part;out.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(prefix='veyra-live-drag.',dir='/tmp') as tmp:
            stage=Path(tmp);env=env_for(stage,a.theme,delay=350,fail='volume' if part=='fault' else '')
            if part=='stale':env['VEYRA_SYSTEM_CONTROLS_FIXTURE_SLIDER_STALE']='volume'
            with native_run(stage,env,out,'live-drag') as t:
                result[part]={'full':actual,'focused':lambda t:focused(t,a.theme=='dark'),'fault':failure,'stale':stale}[part](t)
        (out/'acceptance.json').write_text(json.dumps(result[part],indent=2,ensure_ascii=False)+'\n');print(f'PASS {a.theme}/{part}',flush=True)
    print(json.dumps(result,ensure_ascii=False,indent=2),flush=True)

if __name__=='__main__':main()
