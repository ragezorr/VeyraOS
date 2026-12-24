#!/usr/bin/env python3
"""Native Settings/Control Center visual-polish acceptance; private fixtures.

Real X11 motion and Wayland frames, at native 1× and physical 2× if possible.
No real system control commands: fixture-only broker, isolated sockets/config.
Ordinary slider titles/footer remain pixel-identical while proposal changes,
actual worker confirms intermediate/last values, error/absence remain visible.
"""
import argparse
from collections import Counter
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

from dock_perf import TRACE
from dock_stateful_live_smoke import StatefulDock,native_run,safe_authentication
from native_control_capture import ROOT,move_pointer,verify_root_geometry,wait_log,stop
from nested_smoke import Pointer
from settings_controls_live_smoke import Controls,env_for,unobscured,CC_ANCHOR,CC_OPEN,CC_CLOSED,CC_VOL,CC_BRIGHT,FIELDS,field,kv,pointer_position,server_intents
from settings_live_drag_smoke import Drag,button,fast_motion,LEASE_BEGIN,LEASE_STEP,LEASE_END,step_values
from settings_pages_live_smoke import BASE,PAGES,center,write_png,sha
from settings_radio_battery_live_smoke import RadioSettings,network_env

# New released-reference 1000×740 panel fixed logical geometry; source trace for slider
# hit geometry lives in Settings. These are CC title-only regions on the
# right, deliberately clear of every endpoint glyph, rail and border.
CC_TITLE={'brightness':(840,345,131,19),'volume':(840,421,131,19)}
OLD_CC_TITLE={'brightness':(840,315,131,23),'volume':(840,389,131,23)}
CC_SPAN={'brightness':(730.,947.5,379),'volume':(730.,947.5,455)}
CC_ICON={
 'wifi':(715,55,20,20),'bluetooth':(714,130,22,22),'nearby':(714,206,22,22),
 'previous':(867,135,19,19),'play':(906,134,20,20),'next':(947,135,19,19),
 'windows':(867,206,22,22),'mirror':(940,203,28,28),'appearance':(713,281,24,24),'input-source':(788,280,26,26),
 'focus':(867,281,23,23),'brightness-low':(710,372,14,14),'brightness-high':(954,370,18,18),
 'volume-low':(708,446,18,18),'volume-high':(953,445,20,20),
}
OLD=Path('/tmp/veyra-live-sliders-final.p1XPft')


def rgb_count(raw,threshold=180):
    _,b=raw
    return sum(min(b[i:i+3])>=threshold for i in range(0,len(b),4))

def distinct(raw):
    _,b=raw;return len({b[i:i+3] for i in range(0,len(b),4)})

def decode_png_roi(path,roi):
    x,y,w,h=roi
    raw=subprocess.check_output(['ffmpeg','-v','error','-i',str(path),'-vf',f'crop={w}:{h}:{x}:{y}','-f','rawvideo','-pix_fmt','bgr0','-frames:v','1','-threads','1','-'],timeout=10)
    return (w*4,raw)


class Polish(Drag):
    def point(self,p,local=True):
        if self.scale==1:return super().point(p,local)
        pt=self.local(p) if local else self.screen(p)
        move_pointer(self.t.ptr,*pt)
        assert pointer_position(self.t.ptr)==pt,('2× physical pointer clamp',pt,pointer_position(self.t.ptr))
    def rail(self,kind,surface):
        if surface=='settings':return super().rail(kind,surface)
        start,end,y=CC_SPAN[kind]
        rect=(round(start),y-10,round(end-start),20)
        return rect,lambda n:self.screen((round(start+(end-start)*n/100),y)),lambda:self.screen_raw(rect)
    def screen_raw(self,rect):
        return self.t.probe.read((*self.screen(rect[:2]),rect[2]*self.scale,rect[3]*self.scale))
    def icon_capture(self,name,rect,*,screen=False):
        data=self.screen_raw(rect) if screen else self.raw(rect)
        path=self.t.output/(name+'.png')
        write_png(path,data,tuple(v*self.scale for v in rect[2:]))
        # Distinguish actual vector coverage from a flat missing icon.
        # Do not require identical language, theme accent or background pixels.
        colors=distinct(data)
        assert colors>=5,(name,'missing/flat actual glyph',colors,rect)
        return {'crop':rect,'scale':self.scale,'physical':[rect[2]*self.scale,rect[3]*self.scale],
                'distinctRGB':colors,'sha256':sha(path)}
    def sidebar_icons(self):
        result={}
        for name in PAGES:
            x,y,w,h=self.row(name)
            icon=(x+6,y+(h-19)//2,19,19)
            result[name]=self.icon_capture('sidebar-'+name,icon)
        return result
    def cc_icons(self):
        return {k:self.icon_capture('cc-icon-'+k,r,screen=True) for k,r in CC_ICON.items()}
    def topbar_icons(self):
        self.settle();result={}
        for kind in ('wifi','battery','spotlight','control'):
            coords=re.findall(r'desktop '+kind+r' anchor (\d+),(\d+)',self.trace())
            if not coords:
                result[kind]={'available':False,'reason':'not mapped in isolated fixture'};continue
            x,y=map(int,coords[-1]);rect=(x-12,max(0,y-11),24,22)
            result[kind]=self.icon_capture('topbar-'+kind,rect,screen=True)
        # Open actual Wi-Fi popup with private fake system bus. Capture
        # glyph only (no connection names, no user system identifiers).
        coords=re.findall(r'desktop wifi anchor (\d+),(\d+)',self.trace())
        if coords:
            at=len(self.trace());self.fast_screen_click(tuple(map(int,coords[-1])))
            self.t.marker('desktop wifi menu open=true',at);self.settle()
            self.t.ptr.key('Escape');self.t.marker('desktop wifi menu open=false',at);self.settle()
        return result
    def move_window(self,target):
        # Actual Alt-drag native window: reposition underlying surface to
        # match reference's approximately half-width white/dark backdrop.
        p=self.t.ptr;old=self.origin;delta=(target[0]-old[0],target[1]-old[1]);start=(old[0]+400,old[1]+25)
        p.move(*start);p.hold_key('Alt_L',1);p.button(1)
        try:p.move(start[0]+delta[0],start[1]+delta[1])
        finally:p.button(0);p.hold_key('Alt_L',0)
        self.origin=target;self.settle()
        px=self.raw((15,22,8,8))[1]
        assert sum(r>150 and r>g+33 and r>b+33 for b,g,r in zip(px[0::4],px[1::4],px[2::4]))>=10,('actual native window did not move',target)
    def material_sample(self):
        self.page_to('sound');self.move_window((74,49))
        # Match original Sound relative x72,y27; this is flat and
        # intentionally avoids the prior Display ROI 7px from its rim.
        interior=(765,440,24,8);gap=(765,404,24,5);rim_near=(722,393,12,5)
        luminance=lambda raw:round(sum((.2126*r+.7152*g+.0722*b) for b,g,r in zip(raw[1][0::4],raw[1][1::4],raw[1][2::4]))/(len(raw[1])//4),2)
        before_i=self.screen_raw(interior);before_g=self.screen_raw(gap);before_r=self.screen_raw(rim_near)
        self.cc_capture('cc-backdrop-before');self.cc_open();self.cc_capture('cc-over-window')
        after_i=self.screen_raw(interior);after_g=self.screen_raw(gap);after_r=self.screen_raw(rim_near)
        self.cc_close();self.move_window((30,34))
        assert before_i!=after_i,'glass tile did not respond to real app backdrop'
        return {'interiorBefore':luminance(before_i),'interiorAfter':luminance(after_i),
                'interiorROI':interior,'gapROI':gap,'gapBefore':luminance(before_g),'gapAfter':luminance(after_g),'gapExactPixels':before_g==after_g,
                'interiorGapRatio':round(luminance(after_i)/max(1,luminance(after_g)),4),'rimNearROI':rim_near,'rimNearBefore':luminance(before_r),'rimNearAfter':luminance(after_r),
                'nativeUnderlyingWindowOrigin':[74,49],'referenceApplicationLuminanceAbout176':'context, not exact same window'}
    def footer_without_rail(self,kind):
        # Everything from below the hardware control through bottom; excludes
        # actual track, its shadow, and the mute checkbox at far right.
        r=self.track(kind);top=r[1]+26
        return (244,top,390,self.size[1]-top-8)
    def silent_settings_drag(self,kind,initial,mid,final,label):
        self.page_to('sound' if kind=='volume' else 'display');self.wait_state({kind:initial});self.settle()
        track=self.track(kind);footer=self.footer_without_rail(kind);old=self.raw(footer)
        # Also capture a band covering entire title+body except the live
        # slider row; this catches newly inserted value labels/overlays.
        prior=self.raw((244,54,510,track[1]-54-10))
        self.snapshot(label+'-idle');at=len(self.trace());p=self.t.ptr
        pt=lambda n:self.local(self.rail_point(kind,n))
        self.point(self.rail_point(kind,initial));button(p,1)
        try:
            self.wait_lease(LEASE_BEGIN,kind,at,'Settings lease not begun')
            old_rail=self.raw(track);fast_motion(p,pt(mid));begin=time.monotonic()
            latency=self.frame_changed(lambda:self.raw(track),old_rail,begin)
            self.snapshot(label+'-held-pending')
            # Real captured first preview should still have held original
            # authoritative fixture before deliberately delayed worker.
            assert field(self.latest_state(),*FIELDS[kind]) in (initial,mid)
            assert self.raw(footer)==old,('ordinary Settings footer changed during held pending',kind)
            # Device list could become readonly while leased but its visual
            # structure must not move; rail's coordinate is stable.
            assert self.track(kind)==track,('Settings rail jumped on pending',kind)
            self.wait_state({kind:mid},at);self.snapshot(label+'-held-confirmed')
            assert self.raw(footer)==old,('ordinary Settings footer changed during held confirmed',kind)
            # Control labels at the top of existing static page stay unchanged.
            assert self.raw((244,54,510,track[1]-54-10))==prior,('ordinary upper page changed while held',kind)
            fast_motion(p,pt(final));time.sleep(.04)
        finally:button(p,0)
        self.wait_state({kind:final},at);end=self.wait_lease(LEASE_END,kind,at,'Settings latest release not acknowledged');assert end.get('confirmed')=='true'
        self.settle();self.snapshot(label+'-settled')
        assert self.raw(footer)==old,('ordinary Settings footer changed after release',kind)
        assert self.track(kind)==track
        vals=step_values(self.trace()[at:],kind);assert mid in vals and vals[-1]==final,(kind,vals)
        assert not [k for k in server_intents(self.trace()[at:]) if k not in (kind,'output-volume')]
        return {'kind':kind,'actualSteps':vals,'heldReadback':mid,'finalReadback':final,
                'firstTargetPixelMs':round(latency,2),'footerExactlyUnchanged':True,'trackStable':True}
    def silent_cc_drag(self,kind,initial,mid,final,label,theme):
        self.cc_open({kind:initial,'pending':False});self.settle()
        title=CC_TITLE[kind];old=self.screen_raw(title)
        old_fixture=(OLD/theme/'focused/cc-display-50.png')
        old_count=rgb_count(decode_png_roi(old_fixture,OLD_CC_TITLE[kind]));new_count=rgb_count(old)
        # Earlier native binary painted right-side actual percentage. New
        # ordinary tile has no bright text strokes in that exact area.
        assert old_count>=15 and new_count<=max(5,old_count//4),(kind,theme,old_count,new_count)
        self.cc_capture(label+'-idle')
        _,point,read=self.rail(kind,'cc');p=self.t.ptr
        fast_motion(p,point(initial));time.sleep(.35);hover=self.screen_raw(title)
        self.cc_capture(label+'-hover')
        assert hover==old,('hover changed ordinary CC title',kind)
        at=len(self.trace());button(p,1)
        try:
            self.wait_lease(LEASE_BEGIN,kind,at,'CC lease not begun')
            tx,ty=point(mid);target=(tx-7,ty-6,14,3)
            old_target=self.t.probe.read(target);fast_motion(p,point(mid));started=time.monotonic()
            latency=self.frame_changed(lambda:self.t.probe.read(target),old_target,started)
            self.cc_capture(label+'-held-pending')
            assert self.screen_raw(title)==old,('ordinary CC title painted pending/percent',kind)
            self.cc_state({kind:mid,'pending':True},at)
            self.cc_capture(label+'-held-confirmed')
            assert self.screen_raw(title)==old,('ordinary CC title painted held confirmation',kind)
            fast_motion(p,point(final));time.sleep(.04)
        finally:button(p,0)
        self.cc_state({kind:final,'pending':False},at);res=self.wait_lease(LEASE_END,kind,at,'CC final lease not confirmed');assert res.get('confirmed')=='true'
        self.settle();self.cc_capture(label+'-settled')
        assert self.screen_raw(title)==old,('ordinary CC title painted settled percentage',kind)
        vals=step_values(self.trace()[at:],kind);assert mid in vals and vals[-1]==final,(kind,vals)
        self.cc_close();self.wait_state({kind:final},at)
        return {'kind':kind,'actualSteps':vals,'titleOldWhitePixels':old_count,'titleNewWhitePixels':new_count,
                'titlePixelsIdenticalAllStates':True,'heldReadback':mid,'finalReadback':final,
                'firstTargetPixelMs':round(latency,2)}


def capture_pages(s):
    captured={}
    for page in PAGES:
        at=len(s.trace());s.page_to(page)
        if page in ('general','battery'):
            s.ready_data(page,at)
        if page=='sound':s.wait_state({'volume':55,'input-volume':35})
        if page=='display':s.wait_state({'brightness':72})
        s.settle();s.snapshot(page)
        assert s.latest_page()[0]==page
        assert not server_intents(s.trace()[at:]) and not LEASE_BEGIN.search(s.trace()[at:]),('navigation sent setter',page)
        captured[page]=s.capture_hashes[page]
    return captured


def normal(t,theme):
    s=Polish(t);s.start();unobscured(s);s.ready_data('general');s.snapshot('general')
    sidebar=s.sidebar_icons();topbar=s.topbar_icons();pages=capture_pages(s)
    gestures=[s.silent_settings_drag('volume',55,25,50,'settings-sound'),
              s.silent_cc_drag('volume',50,75,65,'cc-sound',theme)]
    s.page_to('sound');s.wait_state({'volume':65});s.direction('input');s.snapshot('sound-input')
    # Verify actual input device selected independently and unaffected by output.
    s.wait_state({'input-volume':35,'input-mute':False});s.direction('output')
    gestures.extend([s.silent_settings_drag('brightness',72,25,50,'settings-display'),
                     s.silent_cc_drag('brightness',50,75,60,'cc-display',theme)])
    s.cc_open({'brightness':60,'volume':65});s.cc_capture('cc-all-tiles');cc_icons=s.cc_icons();s.cc_close()
    material=s.material_sample()
    # Actual compact minimum native window and all visible sidebar icons.
    s.resize((380,576));s.page_to('display');s.snapshot('compact-display')
    s.page_to('sound');s.snapshot('compact-sound');s.resize(BASE)
    # No synthetic background writes while both surfaces are closed.
    s.close_app();before=s.trace();time.sleep(4.6);after=s.trace()
    idle={'frames':len(TRACE.findall(after))-len(TRACE.findall(before)),
          'probes':after.count('control probe ')-before.count('control probe '),
          'steps':len(LEASE_STEP.findall(after))-len(LEASE_STEP.findall(before))}
    assert idle['probes']==idle['steps']==0 and idle['frames']<=1,idle
    return {'nativeAllPages':pages,'sidebarIcons':sidebar,'topbarIcons':topbar,'ccIcons':cc_icons,'materialRealBackdrop':material,'liveGestureVisualSilence':gestures,'idleBothClosed':idle,'captureHashes':s.capture_hashes}


def material_only(t,theme):
    # Targeted frozen rebuild replay when only CC light material changes.
    s=Polish(t);s.start();unobscured(s);s.page_to('sound');s.wait_state({'volume':55})
    gestures=[s.silent_cc_drag('volume',55,25,50,'cc-sound',theme)]
    s.page_to('display');s.wait_state({'brightness':72})
    gestures.append(s.silent_cc_drag('brightness',72,75,50,'cc-display',theme))
    s.cc_open({'brightness':50,'volume':50,'pending':False});s.cc_capture('cc-all-tiles');icons=s.cc_icons();s.cc_close()
    material=s.material_sample();s.close_app()
    return {'targetedMaterialReplay':material,'ordinaryVisualSilence':gestures,'ccIcons':icons,'captureHashes':s.capture_hashes}

def exceptions(t,theme):
    s=Polish(t);s.start();unobscured(s);s.page_to('sound');s.wait_state({'volume':55})
    footer=s.footer_without_rail('volume');before=s.raw(footer);s.snapshot('settings-sound-before-error')
    at=len(s.trace());s.fast_click(s.rail_point('volume',80));end=s.wait_lease(LEASE_END,'volume',at,'fixture failure missing');assert end.get('confirmed')=='false'
    s.wait_state({'volume':55,'output-mute':False},at);s.settle();s.snapshot('settings-sound-failed');assert s.raw(footer)!=before,'Settings failure indication disappeared'
    s.cc_open({'volume':55,'pending':False});title=CC_TITLE['volume'];before_count=rgb_count(s.screen_raw(title))
    mark=len(s.trace());p=t.ptr;start,endx,y=CC_SPAN['volume'];fast_motion(p,(round(endx-8),y));button(p,1);button(p,0)
    res=s.wait_lease(LEASE_END,'volume',mark,'CC fixture failure missing');assert res.get('confirmed')=='false';s.cc_state({'volume':55,'pending':False},mark);s.settle();s.cc_capture('cc-sound-failed')
    failed_count=rgb_count(s.screen_raw(title));assert failed_count>=15,('CC exceptional label missing',before_count,failed_count)
    s.cc_capture('cc-brightness-unavailable');absent_count=rgb_count(s.screen_raw(CC_TITLE['brightness']));assert absent_count>=15,('CC unavailable label missing',absent_count)
    mark=len(s.trace());s.fast_screen_click((850,379));time.sleep(.12);assert not LEASE_BEGIN.search(s.trace()[mark:])
    s.cc_close();s.cc_open({'volume':55,'pending':False});s.cc_capture('cc-sound-error-session-cleared')
    assert rgb_count(s.screen_raw(CC_TITLE['volume']))<=max(5,failed_count//4),'old CC failure leaked into new session'
    s.cc_close();s.page_to('display');s.wait_state({'brightness':None});s.snapshot('settings-display-unavailable')
    # Unavailable control cannot expose a writable rail. Last actual bound
    # trace may belong to previous page, so look only after actual navigation.
    s.page_to('sound');mark=len(s.trace());s.page_to('display')
    assert not re.search(r'settings control row kind=brightness rect=',s.trace()[mark:])
    s.close_app();return {'actualFailureRetained':True,'actualUnavailableLabel':True,'noUnavailableWrite':True,
                          'ccFailureWhitePixels':failed_count,'ccUnavailableWhitePixels':absent_count,'captureHashes':s.capture_hashes}


def network(t,theme):
    s=RadioSettings(t);s.start();unobscured(s);s.page_to('wifi')
    s.wait_radio({'wifi-enabled':True,'wifi-current':0})
    s.snapshot('wifi-authorized')
    # Actual current verified synthetic SSID appears in CC; disconnecting
    # removes it after typed readback. No network names from host and none
    # should be printed in diagnostic trace, even fixture QA Home.
    s.cc_open({'wifi':True,'pending':False});s.cc_capture('cc-network-authorized')
    label_roi=(750,64,76,18);connected=t.probe.read(label_roi);s.cc_close()
    s.page_to('wifi');at=s.open_dialog('wifi-disconnect');s.snapshot('wifi-disconnect-confirm')
    s.cancel_dialog(at);s.wait_radio({'wifi':True,'current':0})
    s.change_radio('wifi-disconnect',{'wifi':True,'current':None},confirm=True)
    s.cc_open({'wifi':True,'pending':False});s.cc_capture('cc-network-disconnected')
    assert t.probe.read(label_roi)!=connected,'stale verified Wi-Fi network label remained after disconnect'
    s.cc_close();s.page_to('bluetooth');s.wait_radio({'bluetooth-enabled':True,'bluetooth-paired':2,'bluetooth-connected':1});s.snapshot('bluetooth-authorized')
    at=s.open_dialog('bluetooth-power');s.snapshot('bluetooth-power-confirm');s.cancel_dialog(at)
    s.page_to('battery');s.ready_data('battery');s.snapshot('battery-history')
    assert 'QA Home' not in s.trace(),'verified network name leaked into diagnostic trace'
    s.close_app();return {'actualFixtureNetworkPagesCaptured':True,'disconnectClearsCCVerifiedName':True,'confirmedModalsNoClickthrough':True,'captureHashes':s.capture_hashes}


def hidpi(theme,out):
    """True 2× owned Settings child launched from Dock with physical warp.
    The entire 2000×1480 root is actual 1000×740 logical output (not image resize).
    """
    out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='veyra-polish2x.',dir='/tmp') as work:
        stage=Path(work);env=env_for(stage,theme,delay=150);env.update(WINIT_X11_SCALE_FACTOR='2',WAYLAND_DEBUG='client')
        log=out/'visual-polish.log';proc=p=None
        with log.open('w') as f:
            try:
                proc=subprocess.Popen([ROOT/'target/debug/veyra-compositor','--desktop'],cwd=ROOT,env=env,stdout=f,stderr=f,stdin=subprocess.DEVNULL)
                wait_log(proc,log,'desktop frame ready 2000x1340',timeout=25)
                p=Pointer();p.focus_outer();verify_root_geometry(p,(2000,1340));t=StatefulDock(proc,log,p,stage,out)
                s=Polish(t,scale=2);s.host_height=670;s.start();unobscured(s);verify_root_geometry(p,(2000,1480));s.origin=(30,34)
                # Ensure authentic scale 2 mapped toplevel before crop.
                s.wait(lambda:re.search(r'create_buffer\([^\n]*, 1528, 1180, 6112,',s.trace()) and 'set_buffer_scale(2)' in s.trace(), 'no actual 1528×1180 Wayland buffer')
                raw=s.raw((13,20,12,12));_,px=raw
                assert sum(r>150 and r>g+33 and r>b+33 for b,g,r in zip(px[0::4],px[1::4],px[2::4]))>30,'true 2× native lamps not at normal origin'
                s.snapshot('general-2x');sidebar=s.sidebar_icons();topbar=s.topbar_icons()
                for page in ('wifi','bluetooth','appearance','sound','display'):
                    s.page_to(page)
                    if page=='sound':s.wait_state({'volume':55});s.change('volume',50,expected={'volume':50})
                    if page=='display':s.wait_state({'brightness':72});s.change('brightness',50,expected={'brightness':50})
                    s.snapshot(page+'-2x')
                s.cc_open({'brightness':50,'volume':50});s.cc_capture('cc-all-tiles-2x');cc=s.cc_icons();s.cc_close();s.close_app()
                return {'logicalWindow':[764,590],'physicalBuffer':[1528,1180],'physicalOutput':[2000,1480],
                        'authenticScale2':True,'sidebarIcons':sidebar,'topbarIcons':topbar,'ccIcons':cc,'captureHashes':s.capture_hashes}
            finally:
                if p:p.close()
                if proc:stop(proc)


def main():
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--theme',choices=('light','dark'),required=True);p.add_argument('--part',choices=('all','normal','exceptions','network','hidpi','material'),default='all');p.add_argument('--out',type=Path,required=True);a=p.parse_args();safe_authentication();a.out.mkdir(parents=True,exist_ok=True)
    result={}
    if a.part=='hidpi':
        result['hidpi']=hidpi(a.theme,a.out/'hidpi');(a.out/'hidpi'/'acceptance.json').write_text(json.dumps(result['hidpi'],ensure_ascii=False,indent=2)+'\n');print('PASS '+a.theme+'/hidpi',flush=True);return
    for part in ('normal','exceptions','network','material'):
        if a.part not in ('all',part) or part=='material' and a.part=='all':continue
        out=a.out/part;out.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(prefix='veyra-polish.',dir='/tmp') as work:
            stage=Path(work)
            env=network_env(stage,a.theme) if part=='network' else env_for(stage,a.theme,delay=700,fail='volume' if part=='exceptions' else '',unavailable='brightness' if part=='exceptions' else '')
            with native_run(stage,env,out,'visual-polish') as t:
                result[part]={'normal':normal,'exceptions':exceptions,'network':network,'material':material_only}[part](t,a.theme)
        (out/'acceptance.json').write_text(json.dumps(result[part],ensure_ascii=False,indent=2)+'\n');print('PASS '+a.theme+'/'+part,flush=True)
    print(json.dumps(result,ensure_ascii=False,indent=2),flush=True)

if __name__=='__main__':main()
