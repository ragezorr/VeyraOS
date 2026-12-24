//! Authoritative local XKB groups. No host keyboard configuration is touched.
//! All group/keymap changes are committed after the last physical key release.
//! Alt+Shift optionally defers its second modifier so the switch chord does
//! not reach a guest; a third key cancels and replays regular modifiers.
use super::*;
use smithay::input::keyboard::{KeyboardHandle, Layout as XkbLayout, XkbConfig};
use std::collections::BTreeSet;
use veyra_ui::input_sources::{Preferences, Source};

const SPACE:u32=65;
const LALT:u32=64;
const RALT:u32=108;
const LSHIFT:u32=50;
const RSHIFT:u32=62;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct AltShift {
    first:u32,
    second:u32,
    first_forwarded:bool,
    first_released:bool,
    second_released:bool,
}
impl AltShift {
    fn one_alt_one_shift(a:u32,b:u32)->bool {
        (matches!(a,LALT|RALT)&&matches!(b,LSHIFT|RSHIFT))
            || (matches!(b,LALT|RALT)&&matches!(a,LSHIFT|RSHIFT))
    }
}

pub(super) struct Runtime {
    prefs:Preferences,
    active:Source,
    previous:Source,
    verified:bool,
    legacy_fixture:bool,
    pending_prefs:Option<Preferences>,
    pending_source:Option<Source>,
    suppressed:BTreeSet<u32>,
    blurred:BTreeSet<u32>,
    forwarded:BTreeSet<u32>,
    alt_shift:Option<AltShift>,
}

impl Default for Runtime {
    fn default()->Self {
        Self {
            prefs:Preferences::default(),active:Source::Us,previous:Source::Ru,
            verified:false,legacy_fixture:false,pending_prefs:None,pending_source:None,
            suppressed:BTreeSet::new(),blurred:BTreeSet::new(),forwarded:BTreeSet::new(),alt_shift:None,
        }
    }
}
impl Runtime {
    fn next(&self)->Source {
        let list=&self.prefs.sources;
        let pos=list.iter().position(|source|*source==self.active).unwrap_or(0);
        list.get((pos+1)%list.len().max(1)).copied().unwrap_or(self.active)
    }
    fn last(&self)->Source {
        if self.previous!=self.active && self.prefs.sources.contains(&self.previous) {self.previous}
        else {self.next()}
    }
    fn fallback_previous(&self)->Source {self.next()}
}

fn explicit_fixture_preferences()->Option<Preferences> {
    if !cfg!(debug_assertions) || std::env::var("VEYRA_TEST_XVFB").as_deref()!=Ok("1") {
        return None;
    }
    let layouts=std::env::var("XKB_DEFAULT_LAYOUT").ok()?;
    let sources=layouts.split(',').map(Source::from_id).collect::<Option<Vec<_>>>()?;
    let prefs=Preferences {
        sources,show_indicator:true,
        alt_shift:std::env::var("XKB_DEFAULT_OPTIONS").unwrap_or_default()
            .split(',').any(|option|option=="grp:alt_shift_toggle"),
    };
    prefs.valid().then_some(prefs)
}

impl State {
    pub(crate) fn input_sources_preferences(&self)->&Preferences {
        &self.input_sources.prefs
    }
    pub(crate) fn active_input_source(&self)->Source {
        self.input_sources.active
    }
    pub(crate) fn input_sources_available(&self)->bool {
        self.input_sources.verified
    }

    pub(super) fn initialize_input_sources(&mut self) {
        let mut prefs=Preferences::default();
        if let Some(explicit)=explicit_fixture_preferences() {
            self.input_sources.legacy_fixture=true;
            prefs=explicit;
        }
        self.input_sources.active=prefs.sources[0];
        self.input_sources.previous=prefs.sources.get(1).copied().unwrap_or(prefs.sources[0]);
        self.input_sources.pending_prefs=Some(prefs);
        self.apply_pending_input_sources(SERIAL_COUNTER.next_serial(),0);
    }

    pub(crate) fn initialize_input_sources_from_store(&mut self,prefs:Preferences,explicit_file:bool) {
        if self.input_sources.legacy_fixture && !explicit_file {return;}
        if !prefs.valid() {return;}
        self.input_sources.legacy_fixture=false;
        self.input_sources.pending_source=Some(prefs.sources[0]);
        self.input_sources.pending_prefs=Some(prefs);
        self.apply_pending_input_sources(SERIAL_COUNTER.next_serial(),0);
    }

    /// Settings file load has no authority over host settings. Legacy
    /// Xvfb fixtures with a deliberate explicit XKB layout retain it until
    /// they actually create a private Veyra preference file.
    pub(crate) fn input_sources_from_store(&mut self,prefs:Preferences,explicit_file:bool) {
        if self.input_sources.legacy_fixture && !explicit_file {return;}
        self.input_sources.legacy_fixture=false;
        self.set_input_sources_preferences(prefs);
    }

    pub(crate) fn set_input_sources_preferences(&mut self,prefs:Preferences) {
        if !prefs.valid() {return;}
        if self.input_sources.verified && prefs==self.input_sources.prefs {
            self.input_sources.pending_prefs=None;
            return;
        }
        self.input_sources.pending_prefs=Some(prefs);
        self.apply_pending_input_sources(SERIAL_COUNTER.next_serial(),0);
    }

    pub(crate) fn select_input_source(&mut self,source:Source)->bool {
        let runtime=&mut self.input_sources;
        if !runtime.verified || !runtime.prefs.sources.contains(&source) {return false;}
        runtime.pending_source=Some(source);
        self.apply_pending_input_sources(SERIAL_COUNTER.next_serial(),0);
        true
    }

    fn trace_actual_source(&self) {
        if self.banner_trace() {
            let runtime=&self.input_sources;
            let group=runtime.prefs.sources.iter().position(|source|*source==runtime.active).unwrap_or(0);
            eprintln!("input source active id={} group={} previous={}",
                runtime.active.id(),group,runtime.previous.id());
        }
    }

    fn query_group(&mut self,keyboard:&KeyboardHandle<Self>)->(usize,usize) {
        keyboard.with_xkb_state(self,|context| {
            let xkb=context.xkb().lock().unwrap();
            let count=xkb.layouts().count();
            (xkb.active_layout().0 as usize,count)
        })
    }

    fn apply_pending_input_sources(&mut self,serial:Serial,time:u32) {
        let Some(keyboard)=self.seat.get_keyboard() else {return;};
        if !keyboard.pressed_keys().is_empty() {return;}
        // Finish a consumed optional Alt+Shift chord before the new group.
        // If the first modifier reached the guest, give it the corresponding
        // release with actual zeroed modifier state. The second never did.
        if let Some(chord)=self.input_sources.alt_shift.take() {
            if chord.first_forwarded && chord.first_released {
                keyboard.input_forward(self,input::Keycode::new(chord.first),
                    input::KeyState::Released,serial,time,true);
                self.input_sources.forwarded.remove(&chord.first);
            }
            self.input_sources.pending_source=Some(self.input_sources.next());
        }
        if let Some(prefs)=self.input_sources.pending_prefs.take() {
            let rebuild=!self.input_sources.verified || prefs.sources!=self.input_sources.prefs.sources;
            if rebuild {
                let layout=prefs.xkb_layouts();
                let variant=",".repeat(prefs.sources.len().saturating_sub(1));
                let config=XkbConfig {rules:"evdev",model:"pc105",layout:&layout,
                    variant:&variant,options:Some(String::new())};
                // This is outside input_intercept and only while no key is held.
                if keyboard.set_xkb_config(self,config).is_err() {
                    if self.banner_trace(){eprintln!("input sources keymap refused");}
                    return;
                }
                let prior=self.input_sources.active;
                let desired=if prefs.sources.contains(&prior) {prior} else {prefs.sources[0]};
                let index=prefs.sources.iter().position(|source|*source==desired).unwrap_or(0);
                keyboard.with_xkb_state(self,|mut context|context.set_layout(XkbLayout(index as u32)));
                let (actual,count)=self.query_group(&keyboard);
                if count!=prefs.sources.len() || actual>=prefs.sources.len() {
                    self.input_sources.verified=false;
                    if self.banner_trace(){eprintln!("input sources keymap group mismatch");}
                    self.dirty=true;
                    return;
                }
                let active=prefs.sources[actual];
                self.input_sources.prefs=prefs;
                self.input_sources.active=active;
                self.input_sources.verified=true;
                if active!=prior && self.input_sources.prefs.sources.contains(&prior) {
                    self.input_sources.previous=prior;
                } else if !self.input_sources.prefs.sources.contains(&self.input_sources.previous)
                    || self.input_sources.previous==active {
                    self.input_sources.previous=self.input_sources.fallback_previous();
                }
                if self.banner_trace() {
                    eprintln!("input sources applied layouts={} active={}",
                        layout,self.input_sources.active.id());
                }
                self.trace_actual_source();
            } else {
                self.input_sources.prefs=prefs;
            }
            self.dirty=true;
        }
        if let Some(target)=self.input_sources.pending_source.take()
            && self.input_sources.verified
            && let Some(index)=self.input_sources.prefs.sources.iter().position(|s|*s==target)
        {
            let prior=self.input_sources.active;
            keyboard.with_xkb_state(self,|mut context|context.set_layout(XkbLayout(index as u32)));
            let (actual,count)=self.query_group(&keyboard);
            if count==self.input_sources.prefs.sources.len()
                && let Some(&active)=self.input_sources.prefs.sources.get(actual)
            {
                if active!=prior {
                    self.input_sources.previous=prior;
                    self.input_sources.active=active;
                    self.trace_actual_source();
                    self.dirty=true;
                }
            } else {
                self.input_sources.verified=false;
                self.dirty=true;
            }
        }
    }

    /// Additional key cancels an unfinished Alt+Shift gesture and restores
    /// ordinary modifier semantics before handling the third key, including
    /// Alt+Shift+Tab reverse switcher. No keymap update occurs here.
    pub(super) fn input_sources_before_key(
        &mut self,keyboard:&KeyboardHandle<Self>,code:u32,edge:input::KeyState,serial:Serial,time:u32,
    ) {
        if edge!=input::KeyState::Pressed {return;}
        let Some(chord)=self.input_sources.alt_shift else {return;};
        if (code==chord.first&&!chord.first_released)||(code==chord.second&&!chord.second_released) {return;}
        self.input_sources.alt_shift=None;
        if chord.first_forwarded && chord.first_released {
            keyboard.input_forward(self,input::Keycode::new(chord.first),input::KeyState::Released,serial,time,true);
            self.input_sources.forwarded.remove(&chord.first);
        }
        // During a secure screen no client receives this replay. Its input
        // gate already tracked the physically held second modifier.
        if !chord.second_released && !self.session_input_blocked() {
            keyboard.input_forward(self,input::Keycode::new(chord.second),input::KeyState::Pressed,serial,time,true);
            self.input_sources.forwarded.insert(chord.second);
        }
    }

    /// Synchronous keyboard filter. Only records intent; never modifies
    /// XKB state from inside Smithay's callback.
    pub(super) fn input_sources_key(
        &mut self,code:u32,edge:input::KeyState,ctrl:bool,alt:bool,shift:bool,logo:bool,serial:Serial,
    )->bool {
        // Winit can deliver a release after host focus has returned even
        // though blur already retired the physical/forwarded key. It must
        // not become an unmatched guest key (or a switch-chord release).
        if edge==input::KeyState::Released && self.input_sources.blurred.remove(&code) {
            self.session_note_input_source_edge(code,edge);
            return true;
        }
        if edge==input::KeyState::Pressed {self.input_sources.blurred.remove(&code);}
        let allowed=self.input_sources.verified && self.input_sources.prefs.sources.len()>1
            && matches!(self.session_screen(),veyra_shell::SessionScreen::Desktop|veyra_shell::SessionScreen::Locked|veyra_shell::SessionScreen::Login)
            && self.power_dialog_view().is_none();
        if let Some(chord)=self.input_sources.alt_shift.as_mut()
            && (code==chord.first || code==chord.second)
        {
            if edge==input::KeyState::Released {
                if code==chord.first {chord.first_released=true;} else {chord.second_released=true;}
            }
            self.session_note_input_source_edge(code,edge);
            return true;
        }
        if edge==input::KeyState::Released && self.input_sources.suppressed.remove(&code) {
            self.session_note_input_source_edge(code,edge);
            return true;
        }
        if !allowed || edge!=input::KeyState::Pressed {return false;}
        if code==SPACE && ctrl && !shift && !logo {
            self.input_sources.pending_source=Some(if alt {self.input_sources.next()} else {self.input_sources.last()});
            self.input_sources.suppressed.insert(code);
            self.session_note_input_source_edge(code,edge);
            return true;
        }
        if self.input_sources.prefs.alt_shift && !ctrl && !logo && alt && shift
            && let Some(keyboard)=self.seat.get_keyboard()
        {
            let held=keyboard.pressed_keys();
            if held.len()==2
                && let Some(other)=held.iter().map(|k|k.raw()).find(|&k|k!=code)
                && AltShift::one_alt_one_shift(other,code)
            {
                self.input_sources.alt_shift=Some(AltShift{
                    first:other,second:code,
                    first_forwarded:self.input_sources.forwarded.contains(&other),
                    first_released:false,second_released:false,
                });
                self.session_note_input_source_edge(code,edge);
                return true;
            }
        }
        let _=serial;
        false
    }

    pub(super) fn input_sources_after_key(
        &mut self,code:u32,edge:input::KeyState,forwarded:bool,serial:Serial,time:u32,
    ) {
        match edge {
            input::KeyState::Pressed if forwarded=>{self.input_sources.forwarded.insert(code);}
            input::KeyState::Released=>{self.input_sources.forwarded.remove(&code);}
            _=>(),
        }
        self.apply_pending_input_sources(serial,time);
        self.session_resume_after_input_source(serial);
    }

    /// Called only after keyboard focus was explicitly revoked by a
    /// session modal. Remove prior guest key pairs without changing actual
    /// XKB physical state; their real releases remain locally intercepted.
    pub(super) fn clear_input_source_forwarded(&mut self,serial:Serial) {
        if let Some(keyboard)=self.seat.get_keyboard() {
            if keyboard.current_focus().is_none() {
                let keys=std::mem::take(&mut self.input_sources.forwarded);
                for code in keys {
                    keyboard.input_forward(self,input::Keycode::new(code),
                        input::KeyState::Released,serial,0,true);
                }
            }
        }
    }

    /// Winit may consume a physical release on host focus loss. Reset all
    /// internal and forwarded keys with guest focus already None, rather
    /// than keep a pending layout forever or report stuck modifiers.
    pub(super) fn input_sources_host_blur(&mut self,serial:Serial) {
        let cancelled=self.input_sources.alt_shift.take();
        self.input_sources.pending_source=None;
        self.input_sources.suppressed.clear();
        if let Some(keyboard)=self.seat.get_keyboard() {
            keyboard.set_focus(self,None,serial);
            if let Some(chord)=cancelled
                && chord.first_forwarded && chord.first_released
            {
                keyboard.input_forward(self,input::Keycode::new(chord.first),
                    input::KeyState::Released,serial,0,true);
            }
            let held=keyboard.pressed_keys();
            self.input_sources.blurred.extend(held.iter().map(|code|code.raw()));
            for code in held {
                self.input_sources.forwarded.remove(&code.raw());
                keyboard.input::<(),_>(self,code,input::KeyState::Released,serial,0,|_,_,_|FilterResult::Intercept(()));
                keyboard.input_forward(self,code,input::KeyState::Released,serial,0,true);
            }
            let stale=std::mem::take(&mut self.input_sources.forwarded);
            for code in stale {
                keyboard.input_forward(self,input::Keycode::new(code),input::KeyState::Released,serial,0,true);
            }
        }
        self.apply_pending_input_sources(serial,0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn previous_next_and_physical_alt_shift() {
        let mut runtime=Runtime::default();
        assert_eq!(runtime.next(),Source::Ru);
        assert_eq!(runtime.last(),Source::Ru);
        runtime.previous=Source::Us;runtime.active=Source::Ru;
        assert_eq!(runtime.next(),Source::Ua);
        assert_eq!(runtime.last(),Source::Us);
        assert!(AltShift::one_alt_one_shift(LALT,RSHIFT));
        assert!(!AltShift::one_alt_one_shift(LALT,RALT));
    }
}
