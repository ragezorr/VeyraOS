//! The nested Veyra demo session only. This is compositor-local presentation
//! and input isolation, not a password, a security boundary against the
//! host, or an operating-system suspend/logout/reboot service.
use super::*;
use std::collections::BTreeSet;
use veyra_shell::secure_power_menu::{self as secure_menu,Menu,Hit,Selection};
use veyra_shell::{PowerDialogButton, PowerDialogView, SessionAction, SessionScreen, SessionAuthMode, SessionAuthView, SessionAuthFeedback};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Press {
    Screen(SessionScreen),
    PasswordHelp(SessionScreen),
    Dialog(SessionAction, PowerDialogButton),
    SecureMenu(Menu,Hit),
}

pub(super) struct SessionGate {
    screen: SessionScreen,
    auth: crate::session_auth::Auth,
    auth_armed: bool,
    password_help_open:bool,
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
    native_black:bool,
    native_queued:Option<SessionAction>,
    native_pending:Option<(SessionAction,std::sync::mpsc::Receiver<bool>)>,
    native_notice:Option<&'static str>,
    secure_menu:Menu,
    menu_available:[bool;3],
    menu_focus:Option<Hit>,
    menu_key:Option<(u32,Menu,Hit)>,
    menu_check:Option<std::sync::mpsc::Receiver<[bool;3]>>,
    secure_end_origin:Option<SessionScreen>,
    sleep_return:SessionScreen,
    external_sleep_shared:Option<std::sync::Arc<crate::native_sleep::Shared>>,
    external_sleep_seen:u64,
    external_sleep_preparing:bool,
    external_sleep_black:Option<u64>,
    external_lock_after_end:Option<SessionScreen>,
}

impl Default for SessionGate {
    fn default() -> Self {
        Self {
            screen: SessionScreen::Desktop,
            auth: crate::session_auth::Auth::default(),
            auth_armed: false,
            password_help_open:false,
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
            native_black:false,native_queued:None,native_pending:None,native_notice:None,
            secure_menu:Menu::Closed,menu_available:[false;3],menu_focus:None,menu_key:None,menu_check:None,
            secure_end_origin:None,sleep_return:SessionScreen::Locked,
            external_sleep_shared:None,external_sleep_seen:0,external_sleep_preparing:false,
            external_sleep_black:None,external_lock_after_end:None,
        }
    }
}

fn secure_available(screen:SessionScreen,available:[bool;3])->[bool;3] {
    // Until unlocked, do not shut down running apps from the secure screen.
    // At pre-login there is no interactive user session to discard.
    match screen{SessionScreen::Login=>available,SessionScreen::Locked=>[available[0],false,false],_=>[false;3]}
}
fn sleep_return(screen:SessionScreen)->SessionScreen{if screen==SessionScreen::Login{SessionScreen::Login}else{SessionScreen::Locked}}
impl SessionGate {
    fn reset_menu(&mut self){
        self.secure_menu=Menu::Closed;self.menu_available=[false;3];self.menu_focus=None;self.menu_key=None;
        self.menu_check=None;
        if matches!(self.pressed,Some(Press::SecureMenu(..))){self.pressed=None;}
    }
    fn menu_accepts(&self)->bool{
        matches!(self.screen,SessionScreen::Login|SessionScreen::Locked)&&self.dialog.is_none()&&self.host_focused
            && !matches!(self.auth.view().feedback,SessionAuthFeedback::Verifying|SessionAuthFeedback::RateLimited)
            && self.native_pending.is_none()&&self.native_queued.is_none()
    }
    fn menu_allowed(&self)->[bool;3]{secure_available(self.screen,self.menu_available)}
    fn menu_key_edge(&mut self,code:u32,symbol:u32,press:bool,fresh:bool,plain:bool)->Option<Hit>{
        if !plain {self.menu_key=None;return None}
        if press{
            if !fresh{return None}
            self.menu_key=None;
            match symbol{
                keysyms::KEY_Tab|keysyms::KEY_ISO_Left_Tab|keysyms::KEY_Down|keysyms::KEY_Up|keysyms::KEY_Left|keysyms::KEY_Right=>{
                    self.menu_focus=match self.secure_menu{
                        Menu::List=>{let start=match self.menu_focus{Some(Hit::Row(i))=>i,_=>2};let delta=if symbol==keysyms::KEY_Up{2}else{1};(1..=3).map(|n|(start+n*delta)%3).find(|&i|self.menu_allowed()[i]).map(Hit::Row)},
                        Menu::Confirm(_)=>Some(if self.menu_focus==Some(Hit::Confirm){Hit::Cancel}else{Hit::Confirm}),
                        Menu::Failed=>Some(Hit::Cancel),_=>None,
                    };
                },
                keysyms::KEY_Return|keysyms::KEY_KP_Enter|keysyms::KEY_space if self.held_keys.len()==1&&self.held_buttons.is_empty()=>{
                    self.menu_key=self.menu_focus.map(|h|(code,self.secure_menu,h));
                },
                _=>{},
            }
        }else if self.menu_key.is_some_and(|(k,_,_)|k==code){
            let (_,menu,hit)=self.menu_key.take()?;
            if menu==self.secure_menu&&self.menu_focus==Some(hit)&&self.held_keys.is_empty()&&self.held_buttons.is_empty(){return Some(hit)}
        }
        None
    }
    fn blocked(&self) -> bool {
        self.screen != SessionScreen::Desktop || self.dialog.is_some() || self.resume_pending || self.external_sleep_preparing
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
    fn secure_menu_hit(&self)->Option<Hit>{
        if !self.session_gate.menu_accepts(){return None}
        secure_menu::hit(&self.dock_layout(),self.session_gate.secure_menu,(self.pointer_pos.x,self.pointer_pos.y))
    }
    pub(crate) fn secure_menu_view(&self)->Option<secure_menu::View>{
        if !matches!(self.session_gate.screen,SessionScreen::Login|SessionScreen::Locked){return None}
        let gate=&self.session_gate;let available=gate.menu_allowed();
        let hover=gate.menu_focus.or_else(||self.secure_menu_hit()).filter(|h|match h{
            Hit::Row(i)=>available.get(*i)==Some(&true),Hit::Dismiss=>false,_=>true,
        });
        Some(secure_menu::View{menu:gate.secure_menu,available,hover,preview:self.native_policy.is_none()})
    }
    pub(super) fn session_secure_pointer_moved(&mut self){
        if self.session_gate.menu_focus.take().is_some(){self.session_gate.menu_key=None;}
        if matches!(self.session_gate.screen,SessionScreen::Login|SessionScreen::Locked){self.dirty=true;}
    }
    fn close_secure_menu(&mut self){
        self.session_gate.reset_menu();
        self.session_gate.auth.reset_input();self.dirty=true;
    }
    fn open_secure_menu(&mut self){
        if !self.session_gate.menu_accepts(){return}
        let gate=&mut self.session_gate;gate.auth.clear_input();gate.auth_armed=false;
        gate.auth.field_focused=false;gate.primary_focused=false;gate.primary_key=None;gate.password_help_open=false;
        gate.pressed=None;gate.native_notice=None;
        gate.secure_menu=Menu::List;gate.menu_focus=None;gate.menu_key=None;
        if let Some(policy)=self.native_policy.clone(){
            gate.menu_available=[false;3];
            let(tx,rx)=std::sync::mpsc::sync_channel(1);
            if std::thread::Builder::new().name("veyra-power-capability".into()).spawn(move||{
                let _=tx.send(crate::native_session::power_availability(&policy));
            }).is_ok(){gate.menu_check=Some(rx);}
        }else{gate.menu_available=[true;3];}
        if self.banner_trace(){eprintln!("secure power menu open screen={:?}",self.session_gate.screen);}
        self.dirty=true;
    }
    fn activate_secure_menu(&mut self,hit:Hit,serial:Serial){
        if !self.session_gate.menu_accepts(){return}
        let menu=self.session_gate.secure_menu;
        match secure_menu::selection(menu,hit,self.session_gate.menu_allowed()){
            Selection::Open=>self.open_secure_menu(),
            Selection::Close=>self.close_secure_menu(),
            Selection::Ask(i)=>{self.session_gate.secure_menu=Menu::Confirm(i);self.session_gate.menu_focus=Some(Hit::Cancel);self.session_gate.menu_key=None;self.dirty=true;},
            Selection::Execute(i)=>{
                let Some(action)=secure_menu::ACTIONS.get(i).copied() else{return};
                let origin=self.session_gate.screen;
                self.close_secure_menu();
                if self.banner_trace(){eprintln!("secure power confirmed {action:?} screen={origin:?}");}
                if action==SessionAction::Sleep{
                    self.session_gate.sleep_return=sleep_return(origin);
                    self.session_mode(SessionScreen::Sleeping);
                    if self.native_policy.is_some(){self.session_gate.native_queued=Some(action);}
                    self.session_quiesce(serial);
                } else if self.native_policy.is_none(){
                    // The windowed login must never send a power request to
                    // the host. Match standalone greeter's demo confirmation.
                    self.session_gate.native_notice=Some("Демонстрация: системное действие не выполнялось");
                    self.dirty=true;
                }else if origin==SessionScreen::Login{
                    let request=if action==SessionAction::Restart{crate::session_end::Action::Restart}else{crate::session_end::Action::Shutdown};
                    self.session_gate.secure_end_origin=Some(origin);
                    self.session_gate.ending=Some(action);
                    self.session_mode(SessionScreen::Ending);
                    if let Err(error)=self.request_session_end(request){self.session_end_error(action,error);}
                }
            },
            Selection::Ignore=>{},
        }
    }
    pub(crate) fn session_cursor(&self)->winit::window::CursorIcon{
        use winit::window::CursorIcon;
        let gate=&self.session_gate;
        if gate.dialog.is_some()||!matches!(gate.screen,SessionScreen::Login|SessionScreen::Locked){return CursorIcon::Default}
        if let Some(h)=self.secure_menu_hit(){
            if match h{Hit::Row(i)=>gate.menu_allowed().get(i)==Some(&true),Hit::Dismiss=>false,_=>true}{
                return CursorIcon::Pointer;
            }
        }
        if gate.secure_menu!=Menu::Closed{return CursorIcon::Default}
        let l=self.dock_layout();
        if gate.auth.mode()==SessionAuthMode::Password&&gate.auth.can_edit()&&veyra_shell::session_password_field(&l,gate.screen)
            .is_some_and(|r|r.contains(self.pointer_pos.x,self.pointer_pos.y)){return CursorIcon::Text}
        let actionable=gate.auth.mode()==SessionAuthMode::Demo||gate.auth.can_submit()||veyra_shell::session_password_help_available(gate.auth.view());
        if actionable&&veyra_shell::session_submit_button(&l,gate.screen,gate.auth.mode())
            .is_some_and(|r|r.contains(self.pointer_pos.x,self.pointer_pos.y)){return CursorIcon::Pointer}
        CursorIcon::Default
    }
    pub(crate) fn session_password_help_open(&self)->bool{self.session_gate.password_help_open}
    pub(crate) fn session_caps_lock(&self)->bool {
        self.seat.get_keyboard().is_some_and(|k|k.modifier_state().caps_lock)
    }
    pub(crate) fn session_screen(&self) -> SessionScreen { self.session_gate.screen }
    pub(crate) fn session_auth_view(&self)->SessionAuthView { self.session_gate.auth.view() }
    pub(crate) fn session_auth_timeout(&self)->Option<Duration> {
        if self.session_gate.native_pending.is_some() || self.session_gate.native_queued.is_some() || self.session_gate.menu_check.is_some() {Some(Duration::from_millis(40))} else {self.session_gate.auth.timeout()}
    }
    pub(crate) fn native_power_notice(&self)->Option<&'static str>{self.session_gate.native_notice}
    pub(crate) fn native_secure_presented(&mut self){self.session_gate.native_black=true;}
    pub(crate) fn install_native_sleep(&mut self,shared:std::sync::Arc<crate::native_sleep::Shared>){
        if self.native_policy.is_some(){self.session_gate.external_sleep_shared=Some(shared);}
    }
    pub(crate) fn native_sleep_black_pending(&self)->bool{self.session_gate.external_sleep_black.is_some()}
    pub(crate) fn take_native_sleep_black(&mut self)->Option<u64>{self.session_gate.external_sleep_black.take()}
    // Called both by the wake event source and before every native input
    // dispatch, so already-published prepare events retire guest focus
    // regardless of the ordering of the ready file descriptors.
    fn observe_native_sleep(&mut self){
        use crate::native_sleep::Event;
        if self.native_policy.is_none(){return;}
        let Some((token,event))=self.session_gate.external_sleep_shared.as_ref().and_then(|state|state.observed())else{return};
        if self.session_gate.external_sleep_seen==token{return;}
        self.session_gate.external_sleep_seen=token;
        match event {
            Event::Prepare=>{
                let screen=self.session_gate.screen;
                if screen!=SessionScreen::Sleeping{
                    self.session_gate.sleep_return=sleep_return(self.session_gate.secure_end_origin.unwrap_or(screen));
                }
                let target=self.session_gate.sleep_return;
                self.session_gate.external_sleep_preparing=true;
                self.session_gate.external_sleep_black=Some(token);
                self.session_gate.dialog=None;
                // Never interrupt an in-flight graceful logout/shutdown
                // transaction. It already has a secure black scene; if
                // the action fails, recover to the lock UI, not Desktop.
                if screen==SessionScreen::Ending{self.session_gate.external_lock_after_end=Some(target);}
                else{self.session_mode(SessionScreen::Sleeping);}
                self.session_quiesce(SERIAL_COUNTER.next_serial());
            }
            Event::Resume=>self.finish_native_external_sleep(),
            Event::Unavailable if self.session_gate.external_sleep_preparing=>self.finish_native_external_sleep(),
            Event::Unavailable=>(),
        }
    }
    fn finish_native_external_sleep(&mut self){
        self.session_gate.external_sleep_preparing=false;
        self.session_gate.external_sleep_black=None;
        self.session_gate.dialog=None;
        let screen=self.session_gate.screen;
        if screen==SessionScreen::Ending{
            // A confirmed end retains its own state machine; refusal is
            // handled by session_end_error without revealing guests.
            self.session_gate.external_lock_after_end=Some(self.session_gate.external_lock_after_end
                .unwrap_or_else(||sleep_return(self.session_gate.secure_end_origin.unwrap_or(screen))));
        }else{
            let target=if screen==SessionScreen::Sleeping{self.session_gate.sleep_return}else{sleep_return(screen)};
            self.session_mode(target);
        }
        self.session_quiesce(SERIAL_COUNTER.next_serial());
    }
    pub(crate) fn native_force_lock(&mut self){
        if self.native_policy.is_none() || self.session_gate.external_sleep_preparing || self.session_end_pending() || self.native_power_busy() {return;}
        self.session_gate.dialog=None;
        let target=if self.session_gate.screen==SessionScreen::Login{SessionScreen::Login}else if self.session_gate.screen==SessionScreen::Sleeping{self.session_gate.sleep_return}else{SessionScreen::Locked};
        self.session_mode(target);
        self.session_quiesce(SERIAL_COUNTER.next_serial());
    }
    pub(crate) fn observe_native_resume(&mut self){
        self.observe_native_sleep();
        if self.native_policy.is_some() && crate::native_session::resumed(&mut self.native_resume_offset,crate::native_session::suspend_offset_ms()) {
            // Fallback for a lost signal or failed inhibitor. The native
            // seat and BOOTTIME observations remain independent.
            if self.session_gate.external_sleep_preparing{self.finish_native_external_sleep();}
            else{self.native_force_lock();}
        }
    }

    fn native_power_busy(&self)->bool{self.session_gate.native_pending.is_some()||self.session_gate.native_queued.is_some()}


    pub(super) fn initialize_session_auth(&mut self) {
        self.session_gate.auth=match self.native_policy.as_ref(){Some(policy)=>crate::session_auth::Auth::load_native(policy),None=>crate::session_auth::Auth::load()};
        if self.banner_trace() {
            eprintln!("session auth mode={:?}",self.session_gate.auth.mode());
        }
        if self.native_login_screen || (self.native_policy.is_none() && self.session_gate.auth.mode()!=SessionAuthMode::Demo) {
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
        if let Some(rect)=veyra_shell::session_submit_button(&self.dock_layout(),screen,self.session_gate.auth.mode()) {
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
        if gate.secure_menu!=Menu::Closed || gate.auth.mode()==SessionAuthMode::Unavailable
            || gate.auth.mode()==SessionAuthMode::Password && !gate.auth.can_submit() && !veyra_shell::session_password_help_available(gate.auth.view())
        {return (false,false,false);}
        let Some(rect)=veyra_shell::session_submit_button(&self.dock_layout(),gate.screen,gate.auth.mode()) else {
            return (false,false,false);
        };
        let hovered=gate.host_focused && rect.contains(self.pointer_pos.x,self.pointer_pos.y);
        let pressed=gate.host_focused && (gate.primary_key.is_some()
            || hovered && (gate.pressed==Some(Press::Screen(gate.screen))||gate.pressed==Some(Press::PasswordHelp(gate.screen))));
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
        if old!=screen {self.session_gate.native_black=false;}
        if screen==SessionScreen::Desktop {self.session_gate.native_notice=None;}

        self.session_gate.reset_menu();
        self.session_gate.pressed=None;
        self.session_gate.primary_focused=false;
        self.session_gate.primary_key=None;
        self.session_gate.auth_armed=false;
        self.session_gate.password_help_open=false;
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
            self.session_gate.reset_menu();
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
            SessionAction::Lock | SessionAction::Sleep if action==SessionAction::Lock || self.native_policy.is_none() => {
                self.session_gate.sleep_return=SessionScreen::Locked;
                self.session_mode(if action==SessionAction::Lock {SessionScreen::Locked} else {SessionScreen::Sleeping});
                self.session_quiesce(serial);
            }
            SessionAction::Logout | SessionAction::Restart | SessionAction::Shutdown | SessionAction::Sleep => {
                let dialog=PowerDialogView { action, native:self.native_policy.is_some(), focused:PowerDialogButton::Cancel, show_focus:false, error:None };
                self.session_gate.dialog=Some(dialog);
                self.session_quiesce(serial);
                if self.banner_trace() { eprintln!("session dialog open action={:?}",action); }
                if let Some(view)=self.session_gate.dialog.as_ref() { self.trace_dialog_buttons(view); }
            }
            _=>(),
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
        if let Some(target)=self.session_gate.external_lock_after_end.take(){
            self.session_gate.secure_end_origin=None;
            self.session_gate.sleep_return=target;
            self.session_mode(if self.session_gate.external_sleep_preparing{SessionScreen::Sleeping}else{target});
            self.session_gate.native_notice=Some(error);
            self.session_quiesce(SERIAL_COUNTER.next_serial());
            return;
        }
        // A refusal while pre-login must never reveal the desktop.
        if let Some(origin)=self.session_gate.secure_end_origin.take(){
            self.session_mode(origin);self.session_gate.secure_menu=Menu::Failed;
            self.session_gate.menu_focus=Some(Hit::Cancel);self.session_gate.native_notice=Some(error);
            if self.banner_trace(){eprintln!("secure power refused action={action:?} screen={origin:?}");}
            return
        }
        self.session_mode(SessionScreen::Desktop);
        self.session_gate.dialog=Some(PowerDialogView {
            action, native:self.native_policy.is_some(), focused:PowerDialogButton::Cancel, show_focus:false, error:Some(error),
        });
        if self.banner_trace() { eprintln!("session dialog refused action={:?}",action); }
        if let Some(view)=self.session_gate.dialog.as_ref() { self.trace_dialog_buttons(view); }
    }

    fn confirm_session_action(&mut self, action:SessionAction, _serial:Serial) {
        let Some(dialog)=self.session_gate.dialog.as_ref() else { return; };
        if dialog.action!=action || dialog.error.is_some() { return; }
        if action==SessionAction::Sleep && self.native_policy.is_some(){
            self.session_gate.dialog=None;
            self.session_gate.sleep_return=SessionScreen::Locked;
            self.session_mode(SessionScreen::Sleeping);
            self.session_gate.native_queued=Some(action);
            return;
        }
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
        let check=self.session_gate.menu_check.as_ref().and_then(|rx|match rx.try_recv(){Ok(a)=>Some(a),Err(std::sync::mpsc::TryRecvError::Disconnected)=>Some([false;3]),_=>None});
        if let Some(a)=check{
            self.session_gate.menu_check=None;
            if self.session_gate.secure_menu==Menu::List{self.session_gate.menu_available=a;self.dirty=true;}
        }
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
            let authorized=valid && armed && self.session_gate.host_focused && !self.session_gate.external_sleep_preparing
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
        if let Some(action)=self.take_native_session_end(){
            match action {
                crate::session_end::Action::Shutdown=>self.session_gate.native_queued=Some(SessionAction::Shutdown),
                crate::session_end::Action::Restart=>self.session_gate.native_queued=Some(SessionAction::Restart),
                crate::session_end::Action::Logout=>{
                    self.session_gate.ending=None;self.session_gate.prior_focus=None;
                    let ready=self.native_policy.as_ref().is_some_and(|p|p.password||crate::native_session::request_return_login(p).is_ok());
                    if ready{self.complete_native_logout();}else{self.session_end_error(SessionAction::Logout,"Не удалось подготовить безопасный экран входа. Сеанс сохранён.");}
                }
            }
        }
        if self.session_gate.native_black && let Some(action)=self.session_gate.native_queued.take() {
            if let Some(policy)=self.native_policy.clone(){
                let (tx,rx)=std::sync::mpsc::sync_channel(1);
                if std::thread::Builder::new().name("veyra-native-power".into()).spawn(move||{
                    let success=crate::native_session::power(&policy,action).is_ok();let _=tx.send(success);
                }).is_ok(){self.session_gate.native_pending=Some((action,rx));}
                else if action==SessionAction::Sleep {let target=self.session_gate.sleep_return;if !self.session_gate.external_sleep_preparing{self.session_mode(target);}self.session_gate.native_notice=Some("Сон недоступен");}
                else{self.session_end_error(action,"Системное действие недоступно.");}
            }
        }
        let result=self.session_gate.native_pending.as_ref().and_then(|(a,rx)|match rx.try_recv(){Ok(ok)=>Some((*a,ok)),Err(std::sync::mpsc::TryRecvError::Disconnected)=>Some((*a,false)),Err(_)=>None});
        if let Some((action,success))=result {
            self.session_gate.native_pending=None;self.session_gate.ending=None;
            eprintln!("native power action={action:?} accepted={success}");
            if action==SessionAction::Sleep {
                let target=self.session_gate.sleep_return;
                if !self.session_gate.external_sleep_preparing{self.session_mode(target);}
                if !success {self.session_gate.native_notice=Some("Не удалось подтвердить переход в сон");}
            } else if success {self.session_gate.secure_end_origin=None;self.running=false;}
            else {self.session_end_error(action,"Не удалось подтвердить системное действие. Сеанс сохранён.");}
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
        if !self.session_gate.host_focused || self.session_gate.secure_menu!=Menu::Closed || !matches!(self.session_gate.screen,SessionScreen::Locked|SessionScreen::Login) {return;}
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
            if gate.password_help_open{gate.password_help_open=false;self.dirty=true;}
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
        self.session_gate.primary_key=None;self.session_gate.menu_key=None;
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
            if self.session_gate.external_sleep_preparing{return true;}
            let waking=self.session_gate.screen==SessionScreen::Sleeping && fresh && self.session_gate.host_focused && !self.native_power_busy();
            if waking {
                let target=self.session_gate.sleep_return;self.session_mode(target);
            } else if self.session_gate.menu_accepts() && (self.session_gate.secure_menu!=Menu::Closed||fresh&&symbol==keysyms::KEY_F10&&!ctrl&&!alt&&!logo){
                if self.session_gate.secure_menu==Menu::Closed{self.open_secure_menu();}
                else if fresh&&symbol==keysyms::KEY_Escape{self.close_secure_menu();}
                else if let Some(hit)=self.session_gate.menu_key_edge(code,symbol,press,fresh,!ctrl&&!alt&&!logo&&!shift){self.activate_secure_menu(hit,serial);}
                self.dirty=true;return true;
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
            if !waking && self.session_gate.host_focused && self.session_gate.dialog.is_none() {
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
            if auth_before!=self.session_gate.auth.view() || symbol==keysyms::KEY_Caps_Lock {self.dirty=true;}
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
        if self.session_gate.external_sleep_preparing{return true;}
        if self.session_gate.screen==SessionScreen::Sleeping && fresh && self.session_gate.host_focused && !self.native_power_busy() {
            let target=self.session_gate.sleep_return;self.session_mode(target);
            return true; // the wake press cannot also select Unlock
        }
        let menu_hit=self.secure_menu_hit();
        if self.session_gate.secure_menu!=Menu::Closed||menu_hit.is_some()||matches!(self.session_gate.pressed,Some(Press::SecureMenu(..))){
            if code==0x110&&self.session_gate.host_focused{
                let target=menu_hit.map(|h|Press::SecureMenu(self.session_gate.secure_menu,h));
                if fresh{
                    self.session_gate.menu_focus=None;self.session_gate.menu_key=None;
                    self.session_gate.primary_key=None;self.session_gate.pressed=target;
                }else if !press&&self.session_gate.pressed.take().is_some_and(|p|Some(p)==target){
                    if let Some(Press::SecureMenu(_,h))=target{self.activate_secure_menu(h,serial);}
                }
                self.dirty=true;
            }
            return true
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
                let help=veyra_shell::session_password_help_available(self.session_gate.auth.view());
                veyra_shell::session_submit_button(&self.dock_layout(),screen,self.session_gate.auth.mode())
                    .filter(|rect| (enabled||help) && rect.contains(self.pointer_pos.x,self.pointer_pos.y))
                    .map(|_| if help{Press::PasswordHelp(screen)}else{Press::Screen(screen)})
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
                    Some(Press::PasswordHelp(_))=>{self.session_gate.password_help_open=!self.session_gate.password_help_open;self.dirty=true;},
                    Some(Press::Dialog(_,button))=>self.session_dialog_button(button,serial),
                    Some(Press::SecureMenu(..))=>(),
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
    fn external_prepare_retires_input_and_resume_never_unlocks(){
        use crate::native_sleep::{Shared,Event};
        let display=smithay::reexports::wayland_server::Display::<State>::new().unwrap();
        let mut state=State::new(&display.handle()).unwrap();
        state.native_policy=Some(crate::native_session::Policy{user:"fixture".into(),password:false,live:false});
        let shared=std::sync::Arc::new(Shared::default());
        state.install_native_sleep(shared.clone());
        let token=shared.fixture_event(Event::Prepare);
        state.observe_native_sleep();
        assert_eq!(state.session_screen(),SessionScreen::Sleeping);
        assert!(state.session_input_blocked());
        assert!(state.native_sleep_black_pending());
        let serial=SERIAL_COUNTER.next_serial();
        // Wake-like key/button edges before the verified false signal must
        // not authenticate or expose Desktop, even for passwordless mode.
        assert!(state.session_keyboard(36,keysyms::KEY_Return,None,input::KeyState::Pressed,false,false,false,false,serial));
        assert!(state.session_keyboard(36,keysyms::KEY_Return,None,input::KeyState::Released,false,false,false,false,serial));
        assert!(state.session_pointer_button(0x110,input::ButtonState::Pressed,serial));
        assert!(state.session_pointer_button(0x110,input::ButtonState::Released,serial));
        assert_eq!(state.session_screen(),SessionScreen::Sleeping);
        assert_eq!(state.take_native_sleep_black(),Some(token));
        state.observe_native_sleep();assert!(!state.native_sleep_black_pending());
        shared.fixture_event(Event::Resume);state.observe_native_sleep();
        assert_eq!(state.session_screen(),SessionScreen::Locked);
        assert!(state.session_input_blocked());
        // A false edge without a true edge is still a secure resume.
        state.session_mode(SessionScreen::Desktop);
        shared.fixture_event(Event::Resume);state.observe_native_sleep();
        assert_eq!(state.session_screen(),SessionScreen::Locked);
    }
    #[test]
    fn external_sleep_preserves_prelogin_and_ending_failure(){
        use crate::native_sleep::{Shared,Event};
        let display=smithay::reexports::wayland_server::Display::<State>::new().unwrap();
        let mut state=State::new(&display.handle()).unwrap();
        state.native_policy=Some(crate::native_session::Policy{user:"fixture".into(),password:false,live:false});
        let shared=std::sync::Arc::new(Shared::default());state.install_native_sleep(shared.clone());
        state.session_mode(SessionScreen::Login);
        shared.fixture_event(Event::Prepare);state.observe_native_sleep();
        assert_eq!(state.session_screen(),SessionScreen::Sleeping);
        shared.fixture_event(Event::Unavailable);state.observe_native_sleep();
        assert_eq!(state.session_screen(),SessionScreen::Login);
        // A graceful ending that's already waiting remains black.
        state.session_gate.secure_end_origin=Some(SessionScreen::Login);
        state.session_gate.ending=Some(SessionAction::Restart);
        state.session_mode(SessionScreen::Ending);
        shared.fixture_event(Event::Prepare);state.observe_native_sleep();
        assert_eq!(state.session_screen(),SessionScreen::Ending);
        state.session_end_error(SessionAction::Restart,"fixture refusal");
        assert_eq!(state.session_screen(),SessionScreen::Sleeping);
        shared.fixture_event(Event::Resume);state.observe_native_sleep();
        assert_eq!(state.session_screen(),SessionScreen::Login);
    }

    #[test]
    fn secure_power_requires_confirmation_and_preserves_screen(){
        assert_eq!(secure_available(SessionScreen::Login,[true;3]),[true;3]);
        assert_eq!(secure_available(SessionScreen::Locked,[true;3]),[true,false,false]);
        assert_eq!(sleep_return(SessionScreen::Login),SessionScreen::Login);
        assert_eq!(sleep_return(SessionScreen::Desktop),SessionScreen::Locked);
        let mut g=SessionGate::default();g.screen=SessionScreen::Login;g.secure_menu=Menu::Confirm(2);
        g.menu_available=[true;3];g.menu_focus=Some(Hit::Cancel);
        let event=|g:&mut SessionGate,code:u32,symbol:u32,press:bool|{
            let fresh=press&&!g.held_keys.contains(&code);
            if press{g.held_keys.insert(code);}else{g.held_keys.remove(&code);}
            g.menu_key_edge(code,symbol,press,fresh,true)
        };
        assert_eq!(event(&mut g,36,keysyms::KEY_Return,true),None);
        assert_eq!(event(&mut g,36,keysyms::KEY_Return,false),Some(Hit::Cancel));
        event(&mut g,23,keysyms::KEY_Tab,true);event(&mut g,23,keysyms::KEY_Tab,false);
        assert_eq!(g.menu_focus,Some(Hit::Confirm));
        assert_eq!(event(&mut g,36,keysyms::KEY_Return,true),None);
        assert_eq!(event(&mut g,36,keysyms::KEY_Return,true),None);
        assert_eq!(event(&mut g,36,keysyms::KEY_Return,false),Some(Hit::Confirm));
        assert_eq!(event(&mut g,36,keysyms::KEY_Return,true),None);
        g.reset_menu();assert_eq!(event(&mut g,36,keysyms::KEY_Return,false),None);
        assert_eq!(g.secure_menu,Menu::Closed);
    }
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
