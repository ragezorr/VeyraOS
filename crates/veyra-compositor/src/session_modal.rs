//! The nested Veyra demo session only. This is compositor-local presentation
//! and input isolation, not a password, a security boundary against the
//! host, or an operating-system suspend/logout/reboot service.
use super::*;
use std::collections::BTreeSet;
use veyra_shell::{PowerDialogButton, PowerDialogView, SessionAction, SessionScreen, SessionAuthMode, SessionAuthView, SessionAuthFeedback};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Press {
    Screen(SessionScreen),
    Dialog(SessionAction, PowerDialogButton),
}

pub(super) struct SessionGate {
    screen: SessionScreen,
    auth: crate::session_auth::Auth,
    auth_armed: bool,
    deferred_files: bool,
    dialog: Option<PowerDialogView>,
    ending: Option<SessionAction>,
    prior_focus: Option<Window>,
    pressed: Option<Press>,
    primary_focused: bool,
    primary_key: Option<u32>,
    held_keys: BTreeSet<u32>,
    held_buttons: BTreeSet<u32>,
    blocked_keys: BTreeSet<u32>,
    blocked_buttons: BTreeSet<u32>,
    resume_pending: bool,
    host_focused: bool,
}

impl Default for SessionGate {
    fn default() -> Self {
        Self {
            screen: SessionScreen::Desktop,
            auth: crate::session_auth::Auth::default(),
            auth_armed: false,
            deferred_files: false,
            dialog: None,
            ending: None,
            prior_focus: None,
            pressed: None,
            primary_focused: false,
            primary_key: None,
            held_keys: BTreeSet::new(),
            held_buttons: BTreeSet::new(),
            blocked_keys: BTreeSet::new(),
            blocked_buttons: BTreeSet::new(),
            resume_pending: false,
            host_focused: true,
        }
    }
}

impl SessionGate {
    fn blocked(&self) -> bool {
        self.screen != SessionScreen::Desktop || self.dialog.is_some() || self.resume_pending
    }
    fn ready_to_resume(&self) -> bool {
        self.host_focused
            && self.held_keys.is_disjoint(&self.blocked_keys)
            && self.held_buttons.is_disjoint(&self.blocked_buttons)
    }
    fn capture_pressed(&mut self) {
        self.blocked_keys.extend(self.held_keys.iter().copied());
        self.blocked_buttons.extend(self.held_buttons.iter().copied());
    }

    /// Tab explicitly focuses the single demo action. A *new*, plain
    /// activation press arms it; only the corresponding release commits.
    /// No wake key, repeated key, shortcut, Escape or held key can unlock.
    fn primary_keyboard(
        &mut self,code:u32,symbol:u32,press:bool,fresh:bool,
        ctrl:bool,alt:bool,shift:bool,logo:bool,
    )->bool {
        if !matches!(self.screen,SessionScreen::Locked|SessionScreen::Login) { return false; }
        if press {
            if !fresh { return false; }
            let plain=!ctrl && !alt && !logo;
            if plain && matches!(symbol,keysyms::KEY_Tab|keysyms::KEY_ISO_Left_Tab)
                && self.held_buttons.is_empty()
                && self.held_keys.iter().all(|&key| key==code || matches!(key,50|62))
            {
                self.primary_focused=true;
                self.primary_key=None;
            } else if plain && !shift && self.primary_focused && self.held_keys.len()==1
                && self.held_buttons.is_empty()
                && matches!(symbol,keysyms::KEY_Return|keysyms::KEY_KP_Enter|keysyms::KEY_space)
            {
                self.primary_key=Some(code);
            } else {
                self.primary_key=None;
                if symbol==keysyms::KEY_Escape { self.primary_focused=false; }
            }
            return false;
        }
        if self.primary_key==Some(code) {
            self.primary_key=None;
            return self.primary_focused && !ctrl && !alt && !shift && !logo
                && self.held_keys.is_empty() && self.held_buttons.is_empty();
        }
        false
    }
}

impl State {
    pub(crate) fn session_screen(&self) -> SessionScreen { self.session_gate.screen }
    pub(crate) fn session_auth_view(&self)->SessionAuthView { self.session_gate.auth.view() }
    pub(crate) fn session_auth_timeout(&self)->Option<Duration> { self.session_gate.auth.timeout() }

    pub(super) fn initialize_session_auth(&mut self) {
        self.session_gate.auth=crate::session_auth::Auth::load();
        if self.banner_trace() {
            eprintln!("session auth mode={:?}",self.session_gate.auth.mode());
        }
        if self.session_gate.auth.mode()!=SessionAuthMode::Demo {
            self.session_mode(SessionScreen::Login);
        }
    }

    // The optional launcher request --open-files is deferred until actual
    // Veyra authorization and release of intercepted keyboard/button edges.
    pub(super) fn defer_session_files(&mut self) {
        self.session_gate.deferred_files=true;
    }

    pub(super) fn trace_session_geometry(&self) {
        if !self.banner_trace() { return; }
        let screen=self.session_gate.screen;
        if let Some(rect)=veyra_shell::session_primary_button(&self.dock_layout(),screen) {
            eprintln!("session primary button center={},{} bounds={},{},{}x{}",
                rect.x+rect.width as i32/2,rect.y+rect.height as i32/2,
                rect.x,rect.y,rect.width,rect.height);
        }
        if self.session_gate.auth.mode()==SessionAuthMode::Password
            && let Some(rect)=veyra_shell::session_password_field(&self.dock_layout(),screen)
        {
            eprintln!("session password field center={},{} bounds={},{},{}x{}",
                rect.x+rect.width as i32/2,rect.y+rect.height as i32/2,
                rect.x,rect.y,rect.width,rect.height);
        }
    }
    /// Logical feedback only, independent of framebuffer scaling.
    pub(crate) fn session_primary_feedback(&self) -> (bool,bool,bool) {
        let gate=&self.session_gate;
        if gate.auth.mode()==SessionAuthMode::Unavailable
            || gate.auth.mode()==SessionAuthMode::Password && !gate.auth.can_submit()
        {return (false,false,false);}
        let Some(rect)=veyra_shell::session_primary_button(&self.dock_layout(),gate.screen) else {
            return (false,false,false);
        };
        let hovered=gate.host_focused && rect.contains(self.pointer_pos.x,self.pointer_pos.y);
        let pressed=gate.host_focused && (gate.primary_key.is_some()
            || hovered && gate.pressed==Some(Press::Screen(gate.screen)));
        (hovered,pressed,gate.host_focused && gate.primary_focused)
    }

    pub(super) fn session_feedback_changed(&mut self, before:(bool,bool,bool)) {
        let after=self.session_primary_feedback();
        if before!=after {
            self.dirty=true;
            if self.banner_trace() {
                eprintln!("session primary feedback hovered={} pressed={} focused={}",
                    u8::from(after.0),u8::from(after.1),u8::from(after.2));
            }
        }
    }
    pub(crate) fn power_dialog_view(&self) -> Option<&PowerDialogView> {
        self.session_gate.dialog.as_ref()
    }

    pub(super) fn session_input_blocked(&self) -> bool { self.session_gate.blocked() }

    fn session_mode(&mut self, screen: SessionScreen) {
        let old=std::mem::replace(&mut self.session_gate.screen,screen);
        self.session_gate.pressed=None;
        self.session_gate.primary_focused=false;
        self.session_gate.primary_key=None;
        self.session_gate.auth_armed=false;
        self.session_gate.auth.reset_input();
        self.dirty=true;
        if old!=screen && self.banner_trace() {
            eprintln!("session screen {:?}->{:?}",old,screen);
            self.trace_session_geometry();
        }
    }

    fn trace_dialog_buttons(&self, dialog:&PowerDialogView) {
        if self.banner_trace() {
            for button in [PowerDialogButton::Cancel, PowerDialogButton::Confirm] {
                if let Some(rect)=veyra_shell::power_dialog_button_bounds(&self.dock_layout(),dialog,button) {
                    eprintln!("session dialog button {:?} center={},{}",button,
                        rect.x+rect.width as i32/2,rect.y+rect.height as i32/2);
                }
            }
        }
    }

    /// Retire guest focus, grabs and pending shell actions before painting a
    /// modal. Keep input codes so surviving release edges never reach guests.
    fn session_quiesce(&mut self, serial: Serial) {
        self.cancel_files_dnd(serial,0);
        self.session_gate.capture_pressed();
        self.session_gate.prior_focus=self.focus.clone().or(self.session_gate.prior_focus.take());
        self.quiesce_client_focus();
        // Explicitly cancel protocol pointer/keyboard grabs, including
        // implicit mouse and DND grabs not owned by XDG popup runtime.
        if let Some(pointer)=self.seat.get_pointer() {
            if pointer.is_grabbed() { pointer.unset_grab(self, serial, 0); }
        }
        if let Some(keyboard)=self.seat.get_keyboard() {
            if keyboard.is_grabbed() { keyboard.unset_grab(self); }
            keyboard.set_focus(self,None,serial);
        }
        self.clear_input_source_forwarded(serial);
        smithay::wayland::selection::data_device::set_data_device_focus(
            &self.display_handle,&self.seat,None,
        );
        self.window_transitions.clear();
        let roots=self.tiles.iter().filter_map(|tile| tile.window.toplevel().map(|top| top.wl_surface().clone()))
            .collect::<Vec<_>>();
        for root in roots { self.dismiss_root_popups(&root); }
        self.clear_xdg_input();
        self.hide_notification_banner(None);
        self.refresh_pointer_focus(serial,0);
        self.dirty=true;
    }

    fn session_resume(&mut self, serial:Serial) {
        if self.session_gate.screen!=SessionScreen::Desktop || self.session_gate.dialog.is_some() {
            return;
        }
        if !self.session_gate.ready_to_resume() {
            self.session_gate.resume_pending=true;
            return;
        }
        self.session_gate.resume_pending=false;
        let preferred=self.session_gate.prior_focus.take();
        let candidate=self.space_focus_target(preferred.as_ref());
        self.change_focus(candidate,serial);
        self.refresh_pointer_focus(serial,0);
        self.dirty=true;
        if std::mem::take(&mut self.session_gate.deferred_files) {
            if self.open_files().is_err() && self.banner_trace() {
                eprintln!("session deferred Files launch unavailable");
            }
        }
    }

    pub(super) fn session_host_focus(&mut self,focused:bool,serial:Serial) {
        let before=self.session_primary_feedback();
        self.session_gate.host_focused=focused;
        if !focused {
            // The host can consume subsequent releases while focus is away.
            // Keep suppressed identities, but do not wait forever for them.
            self.session_gate.held_keys.clear();
            self.session_gate.held_buttons.clear();
            self.session_gate.pressed=None;
            self.session_gate.primary_focused=false;
            self.session_gate.primary_key=None;
            if let Some(dialog)=self.session_gate.dialog.as_mut() {
                dialog.show_focus=false;
            }
            self.session_gate.auth.clear_input();
            self.session_gate.auth_armed=false;
            self.dirty=true;
        } else if self.session_gate.resume_pending {
            self.session_resume(serial);
        }
        self.session_feedback_changed(before);
    }

    pub(crate) fn request_session_action(&mut self,action:SessionAction,serial:Serial) {
        if self.session_input_blocked() { return; }
        match action {
            SessionAction::Lock | SessionAction::Sleep => {
                self.session_mode(if action==SessionAction::Lock {SessionScreen::Locked} else {SessionScreen::Sleeping});
                self.session_quiesce(serial);
            }
            SessionAction::Logout | SessionAction::Restart | SessionAction::Shutdown => {
                let dialog=PowerDialogView { action, focused:PowerDialogButton::Cancel, show_focus:false, error:None };
                self.session_gate.dialog=Some(dialog);
                self.session_quiesce(serial);
                if self.banner_trace() { eprintln!("session dialog open action={:?}",action); }
                if let Some(view)=self.session_gate.dialog.as_ref() { self.trace_dialog_buttons(view); }
            }
        }
    }

    fn cancel_session_dialog(&mut self,serial:Serial) {
        if let Some(dialog)=self.session_gate.dialog.take() {
            if self.banner_trace() { eprintln!("session dialog cancel action={:?}",dialog.action); }
            self.session_gate.pressed=None;
            self.session_resume(serial);
            self.dirty=true;
        }
    }

    fn session_end_error(&mut self,action:SessionAction,error:&'static str) {
        self.session_gate.ending=None;
        self.session_mode(SessionScreen::Desktop);
        self.session_gate.dialog=Some(PowerDialogView {
            action, focused:PowerDialogButton::Cancel, show_focus:false, error:Some(error),
        });
        if self.banner_trace() { eprintln!("session dialog refused action={:?}",action); }
        if let Some(view)=self.session_gate.dialog.as_ref() { self.trace_dialog_buttons(view); }
    }

    fn confirm_session_action(&mut self, action:SessionAction, _serial:Serial) {
        let Some(dialog)=self.session_gate.dialog.as_ref() else { return; };
        if dialog.action!=action || dialog.error.is_some() { return; }
        let request=match action {
            SessionAction::Logout => crate::session_end::Action::Logout,
            SessionAction::Restart => crate::session_end::Action::Restart,
            SessionAction::Shutdown => crate::session_end::Action::Shutdown,
            _ => return,
        };
        self.session_gate.dialog=None;
        self.session_gate.ending=Some(action);
        if self.banner_trace() { eprintln!("session dialog confirm action={:?}",action); }
        self.session_mode(SessionScreen::Ending);
        if let Err(error)=self.request_session_end(request) { self.session_end_error(action,error); }
    }

    pub(super) fn session_screen_tick(&mut self) {
        if self.session_input_blocked() {
            let serial=SERIAL_COUNTER.next_serial();
            // Fail closed if an asynchronous client callback or a newly
            // created protocol grab tried to re-establish guest focus.
            if let Some(keyboard)=self.seat.get_keyboard() {
                if keyboard.is_grabbed() { keyboard.unset_grab(self); }
                if keyboard.current_focus().is_some() {
                    keyboard.set_focus(self,None,serial);
                }
            }
            if let Some(pointer)=self.seat.get_pointer()
                && (pointer.is_grabbed() || pointer.current_focus().is_some())
            {
                self.refresh_pointer_focus(serial,0);
            }
            self.window_transitions.clear();
        }
        if let Some(action)=self.session_gate.ending
            && let Some(error)=self.take_session_end_failure()
        {
            self.session_end_error(action,error);
        }
        let auth_before=self.session_gate.auth.view();
        if let Some(valid)=self.session_gate.auth.tick() {
            let armed=std::mem::take(&mut self.session_gate.auth_armed);
            let authorized=valid && armed && self.session_gate.host_focused
                && matches!(self.session_gate.screen,SessionScreen::Locked|SessionScreen::Login);
            if self.banner_trace() {
                eprintln!("session auth result={}", if authorized {"verified"} else if valid {"discarded"} else if self.session_gate.auth.mode()==SessionAuthMode::Unavailable {"unavailable"} else {"invalid"});
            }
            if authorized {
                self.session_mode(SessionScreen::Desktop);
                self.session_resume(SERIAL_COUNTER.next_serial());
            }
            self.dirty=true;
        }
        let auth_after=self.session_gate.auth.view();
        if auth_before!=auth_after {
            if auth_before.feedback==SessionAuthFeedback::RateLimited && auth_after.feedback==SessionAuthFeedback::Ready && self.banner_trace() {
                eprintln!("session auth retry-ready");
            }
            self.dirty=true;
        }
        if self.take_session_end_logout() {
            self.session_gate.ending=None;
            self.session_gate.prior_focus=None;
            // No clipboard data is deleted. Selection focus remains None
            // until explicit login; any already-issued transfers are outside
            // the scope of this nested presentation/input gate.
            self.session_mode(SessionScreen::Login);
        }
    }

    fn session_primary(&mut self,serial:Serial) {
        if !self.session_gate.host_focused || !matches!(self.session_gate.screen,SessionScreen::Locked|SessionScreen::Login) {return;}
        match self.session_gate.auth.mode() {
            SessionAuthMode::Demo=>{
                self.session_mode(SessionScreen::Desktop);
                self.session_resume(serial);
            }
            SessionAuthMode::Password=>{
                self.session_gate.primary_key=None;
                if self.session_gate.auth.submit() {
                    self.session_gate.auth_armed=true;
                    if self.banner_trace() {eprintln!("session auth submitted");}
                }
                self.dirty=true;
            }
            SessionAuthMode::Unavailable=>(),
        }
    }

    fn session_dialog_button(&mut self,button:PowerDialogButton,serial:Serial) {
        match button {
            PowerDialogButton::Cancel => self.cancel_session_dialog(serial),
            PowerDialogButton::Confirm => {
                if let Some(dialog)=self.session_gate.dialog.as_ref() {
                    self.confirm_session_action(dialog.action,serial);
                }
            }
        }
    }

    fn session_password_keyboard(
        &mut self,code:u32,symbol:u32,character:Option<char>,press:bool,fresh:bool,
        ctrl:bool,alt:bool,shift:bool,logo:bool,serial:Serial,
    ) {
        let gate=&mut self.session_gate;
        if !gate.host_focused || gate.auth.mode()!=SessionAuthMode::Password
            || !matches!(gate.screen,SessionScreen::Locked|SessionScreen::Login) {return;}
        if !gate.auth.can_edit() {
            gate.primary_key=None;
            return;
        }
        if press {
            if !fresh {return;}
            let plain=!ctrl&&!alt&&!logo;
            if plain && matches!(symbol,keysyms::KEY_Tab|keysyms::KEY_ISO_Left_Tab)
                && gate.held_buttons.is_empty()
                && gate.held_keys.iter().all(|&key|key==code||matches!(key,50|62))
            {
                gate.auth.field_focused=!gate.auth.field_focused || !gate.auth.can_submit();
                gate.primary_focused=!gate.auth.field_focused;
                gate.primary_key=None;
            } else if plain && !shift && gate.held_keys.len()==1 && gate.held_buttons.is_empty()
                && (matches!(symbol,keysyms::KEY_Return|keysyms::KEY_KP_Enter)
                    || !gate.auth.field_focused && gate.primary_focused && symbol==keysyms::KEY_space)
                && (gate.auth.field_focused || gate.primary_focused) && gate.auth.can_submit()
            {
                gate.primary_key=Some(code);
            } else {
                gate.primary_key=None;
                if symbol==keysyms::KEY_Escape {
                    gate.auth.clear_input();
                    gate.auth.field_focused=true;
                    gate.primary_focused=false;
                } else if plain && gate.auth.field_focused {
                    if symbol==keysyms::KEY_BackSpace {
                        gate.auth.backspace();
                    } else if let Some(ch)=character {
                        // Space is a password character in the input field.
                        gate.auth.char(ch);
                    }
                }
            }
        } else if gate.primary_key==Some(code) {
            gate.primary_key=None;
            if !ctrl && !alt && !shift && !logo && gate.held_keys.is_empty()
                && gate.held_buttons.is_empty() && gate.auth.can_submit()
            {
                self.session_primary(serial);
            }
        }
    }

    /// A compositor-owned language shortcut is still a physical edge for
    /// release balancing, but it is never a password character or unlock.
    pub(super) fn session_note_input_source_edge(&mut self,code:u32,edge:input::KeyState) {
        if edge==input::KeyState::Pressed {
            self.session_gate.held_keys.insert(code);
            if self.session_input_blocked() {self.session_gate.blocked_keys.insert(code);}
        } else {
            self.session_gate.held_keys.remove(&code);
            self.session_gate.blocked_keys.remove(&code);
        }
        self.session_gate.primary_key=None;
    }

    pub(super) fn session_resume_after_input_source(&mut self,serial:Serial) {
        if self.session_gate.resume_pending {self.session_resume(serial);}
    }

    pub(super) fn session_keyboard(
        &mut self, code:u32, symbol:u32, character:Option<char>, edge:input::KeyState,
        ctrl:bool, alt:bool, shift:bool, logo:bool, serial:Serial,
    ) -> bool {
        let press=edge==input::KeyState::Pressed;
        let fresh=press && !self.session_gate.held_keys.contains(&code)
            && (!self.session_input_blocked() || !self.session_gate.blocked_keys.contains(&code));
        if press { self.session_gate.held_keys.insert(code); }
        else { self.session_gate.held_keys.remove(&code); }
        if self.session_input_blocked() {
            let before=self.session_primary_feedback();
            let auth_before=self.session_gate.auth.view();
            if press { self.session_gate.blocked_keys.insert(code); }
            else { self.session_gate.blocked_keys.remove(&code); }
            let waking=self.session_gate.screen==SessionScreen::Sleeping && fresh && self.session_gate.host_focused;
            if waking {
                self.session_mode(SessionScreen::Locked);
            } else if self.session_gate.dialog.is_some() && fresh {
                match symbol {
                    keysyms::KEY_Escape => self.cancel_session_dialog(serial),
                    keysyms::KEY_Tab|keysyms::KEY_ISO_Left_Tab|keysyms::KEY_Left|keysyms::KEY_Right => {
                        if let Some(dialog)=self.session_gate.dialog.as_mut() {
                            if dialog.error.is_none() {
                                dialog.focused=match dialog.focused {
                                    PowerDialogButton::Cancel=>PowerDialogButton::Confirm,
                                    PowerDialogButton::Confirm=>PowerDialogButton::Cancel,
                                };
                            }
                            dialog.show_focus=true;
                            self.dirty=true;
                        }
                    }
                    keysyms::KEY_Return|keysyms::KEY_KP_Enter|keysyms::KEY_space => {
                        if let Some(dialog)=self.session_gate.dialog.as_ref() {
                            self.session_dialog_button(dialog.focused,serial);
                        }
                    }
                    _=>(),
                }
            }
            if !waking && self.session_gate.host_focused {
                match self.session_gate.auth.mode() {
                    SessionAuthMode::Demo=>{
                        if self.session_gate.primary_keyboard(code,symbol,press,fresh,ctrl,alt,shift,logo) {
                            self.session_primary(serial);
                        }
                    }
                    SessionAuthMode::Password=>self.session_password_keyboard(
                        code,symbol,character,press,fresh,ctrl,alt,shift,logo,serial,
                    ),
                    SessionAuthMode::Unavailable=>(),
                }
            }
            if auth_before!=self.session_gate.auth.view() {self.dirty=true;}
            if self.session_gate.resume_pending && !press { self.session_resume(serial); }
            self.session_feedback_changed(before);
            return true;
        }
        if !press && self.session_gate.blocked_keys.remove(&code) { return true; }
        if press { self.session_gate.blocked_keys.remove(&code); }
        let physical_shift=shift || self.session_gate.held_keys.contains(&50) || self.session_gate.held_keys.contains(&62);
        // XKB raw codes are physical, independent of EN/RU/UA group.
        if fresh && logo && !alt {
            let action=match (code,ctrl,physical_shift) {
                (24,true,false)|(46,false,false)=>Some(SessionAction::Lock),
                (24,false,true)=>Some(SessionAction::Logout),
                _=>None,
            };
            if let Some(action)=action {
                self.request_session_action(action,serial);
                return true;
            }
        }
        false
    }

    pub(super) fn session_pointer_button(
        &mut self, code:u32, edge:input::ButtonState, serial:Serial,
    )->bool {
        let press=edge==input::ButtonState::Pressed;
        let fresh=press && !self.session_gate.held_buttons.contains(&code)
            && (!self.session_input_blocked() || !self.session_gate.blocked_buttons.contains(&code));
        if press { self.session_gate.held_buttons.insert(code); }
        else { self.session_gate.held_buttons.remove(&code); }
        if !self.session_input_blocked() {
            if !press && self.session_gate.blocked_buttons.remove(&code) { return true; }
            if press { self.session_gate.blocked_buttons.remove(&code); }
            return false;
        }
        let before=self.session_primary_feedback();
        let auth_before=self.session_gate.auth.view();
        if press { self.session_gate.blocked_buttons.insert(code); }
        else { self.session_gate.blocked_buttons.remove(&code); }
        if self.session_gate.screen==SessionScreen::Sleeping && fresh && self.session_gate.host_focused {
            self.session_mode(SessionScreen::Locked);
            return true; // the wake press cannot also select Unlock
        }
        if fresh {
            self.session_gate.primary_focused=false;
            self.session_gate.primary_key=None;
            if let Some(dialog)=self.session_gate.dialog.as_mut()
                && dialog.show_focus
            {
                dialog.show_focus=false;
                self.dirty=true;
            }
        }
        if code==0x110 && self.session_gate.host_focused {
            if fresh && self.session_gate.auth.mode()==SessionAuthMode::Password
                && let Some(field)=veyra_shell::session_password_field(&self.dock_layout(),self.session_gate.screen)
                && field.contains(self.pointer_pos.x,self.pointer_pos.y)
            {
                self.session_gate.auth.field_focused=true;
                self.session_gate.primary_focused=false;
                self.session_gate.pressed=None;
                self.dirty|=auth_before!=self.session_gate.auth.view();
                return true;
            }
            let target=if let Some(dialog)=self.session_gate.dialog.as_ref() {
                veyra_shell::power_dialog_hit(
                    &self.dock_layout(),dialog,self.pointer_pos.x,self.pointer_pos.y,
                ).filter(|button| dialog.error.is_none() || *button==PowerDialogButton::Cancel)
                    .map(|button| Press::Dialog(dialog.action,button))
            } else {
                let screen=self.session_gate.screen;
                let enabled=match self.session_gate.auth.mode() {
                    SessionAuthMode::Demo=>true,
                    SessionAuthMode::Password=>self.session_gate.auth.can_submit(),
                    SessionAuthMode::Unavailable=>false,
                };
                veyra_shell::session_primary_button(&self.dock_layout(),screen)
                    .filter(|rect| enabled && rect.contains(self.pointer_pos.x,self.pointer_pos.y))
                    .map(|_| Press::Screen(screen))
            };
            if fresh {
                self.session_gate.pressed=target;
                if let Some(Press::Dialog(_,button))=target
                    && let Some(dialog)=self.session_gate.dialog.as_mut()
                {
                    dialog.focused=button;
                    self.dirty=true;
                }
            } else if !press && self.session_gate.pressed.take().is_some_and(|p| Some(p)==target) {
                match target {
                    Some(Press::Screen(_))=>self.session_primary(serial),
                    Some(Press::Dialog(_,button))=>self.session_dialog_button(button,serial),
                    None=>(),
                }
            }
        }
        if self.session_gate.resume_pending && !press { self.session_resume(serial); }
        self.session_feedback_changed(before);
        if auth_before!=self.session_gate.auth.view() {self.dirty=true;}
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deliberate_tab_and_fresh_activation_pair_required_for_demo_primary() {
        let mut gate=SessionGate::default();
        gate.screen=SessionScreen::Locked;
        // Simulate physical key tracking as the input filter does.
        let event=|gate:&mut SessionGate,code:u32,symbol:u32,press:bool| {
            let fresh=press && !gate.held_keys.contains(&code);
            if press { gate.held_keys.insert(code); }
            else { gate.held_keys.remove(&code); }
            gate.primary_keyboard(code,symbol,press,fresh,false,false,false,false)
        };
        assert!(!event(&mut gate,36,keysyms::KEY_Return,true));
        assert!(!event(&mut gate,36,keysyms::KEY_Return,false));
        assert!(!gate.primary_focused);
        assert!(!event(&mut gate,23,keysyms::KEY_Tab,true));
        assert!(gate.primary_focused);
        // An activation chord while Tab remains held is ineligible.
        assert!(!event(&mut gate,36,keysyms::KEY_Return,true));
        assert!(!event(&mut gate,23,keysyms::KEY_Tab,false));
        assert!(!event(&mut gate,36,keysyms::KEY_Return,false));
        // Explicit fresh press followed by repeat stays armed, does not
        // commit until the matching release.
        assert!(!event(&mut gate,65,keysyms::KEY_space,true));
        assert_eq!(gate.primary_key,Some(65));
        assert!(!event(&mut gate,65,keysyms::KEY_space,true));
        assert_eq!(gate.primary_key,Some(65));
        assert!(event(&mut gate,65,keysyms::KEY_space,false));
        assert_eq!(gate.primary_key,None);
        // Escape only removes the deliberate focus, never unlocks.
        assert!(!event(&mut gate,9,keysyms::KEY_Escape,true));
        assert!(!event(&mut gate,9,keysyms::KEY_Escape,false));
        assert!(!gate.primary_focused);
        assert!(!event(&mut gate,36,keysyms::KEY_Return,true));
        assert!(!event(&mut gate,36,keysyms::KEY_Return,false));
        gate.screen=SessionScreen::Sleeping;
        assert!(!event(&mut gate,23,keysyms::KEY_Tab,true));
        assert!(!gate.primary_focused);
        assert!(!event(&mut gate,23,keysyms::KEY_Tab,false));
    }

    #[test]
    fn modal_release_pairs_and_host_blur_are_latched() {
        let mut gate=SessionGate::default();
        gate.held_keys.extend([24,37,133]);
        gate.held_buttons.insert(0x110);
        gate.capture_pressed();
        gate.screen=SessionScreen::Locked;
        assert!(gate.blocked());
        assert!(!gate.ready_to_resume());
        gate.held_keys.clear();
        assert!(!gate.ready_to_resume());
        gate.held_buttons.clear();
        assert!(gate.ready_to_resume());
        assert!(gate.blocked_keys.contains(&24));
        assert!(gate.blocked_buttons.contains(&0x110));
        gate.screen=SessionScreen::Desktop;
        gate.resume_pending=true;
        assert!(gate.blocked());
        gate.resume_pending=false;
        assert!(!gate.blocked());
    }
}
