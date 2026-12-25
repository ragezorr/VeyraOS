//! Compositor authority for Settings and Control Center. The only client
//! channel is inherited by the allowlisted owned Settings child; no socket
//! path, compositor-global service, arbitrary command, or optimistic write.
use super::*;
use crate::{
    desktop_policy::ControlDelivery,
    system_controls::{BLUETOOTH, BRIGHTNESS, CONTROL_CENTER, SOUND, WIFI},
};
use veyra_ui::network_ipc::{RadioAction, RadioKind, RadioRequest};
use veyra_ui::system_control_ipc as ipc;

#[derive(Clone, Copy)]
pub(super) struct PendingControl {
    sequence: u64,
    intent: ControlIntent,
    client: Option<(u32, u64)>, // verified owned Settings PID and request sequence
    popup_session: Option<u64>, // presentation-only error lineage for local Control Center action
}

#[derive(Clone, Copy)]
pub(super) struct ActiveSlider {
    sequence: u64,
    kind: ipc::LevelKind,
    client: Option<(u32, u64)>,
    popup_session: Option<u64>,
    bounds: Option<ShellRect>,
    preview: u8,
    ending: bool,
    cancelled: bool,
}
impl ActiveSlider {
    fn shell_kind(self) -> Option<veyra_shell::ControlKind> {
        match self.kind {
            ipc::LevelKind::Brightness => Some(veyra_shell::ControlKind::Brightness),
            ipc::LevelKind::OutputVolume => Some(veyra_shell::ControlKind::Volume),
            ipc::LevelKind::InputVolume => None,
        }
    }
}
impl State {
    pub(crate) fn install_system_controls(&mut self, monitor: SystemControls) {
        self.system_controls = Some(monitor);
        if let Some(desktop) = &mut self.desktop {
            desktop.set_controls_available(true);
        }
    }

    fn settings_control_active(&self) -> bool {
        !self.workspace_modal()
            && self.desktop_active_app() == Some(DesktopApp::Settings)
            && self.focus.as_ref().is_some_and(|window| {
                self.tiles
                    .iter()
                    .any(|tile| tile.window == *window && self.tile_visible(tile))
            })
    }

    pub(crate) fn display_owner_active(&self,pid:u32)->bool{
        self.settings_control_pid()==Some(pid)
            &&self.settings_control_active()
            &&self.session_screen()==veyra_shell::SessionScreen::Desktop
            &&self.status_open().is_none()
            &&self.desktop.as_ref().is_some_and(|d|d.settings_control_interest()==ipc::Interest::Display)
    }
    pub(crate) fn take_display_request(&mut self)->Option<(u32,u64,veyra_ui::display_ipc::DisplayRequest)>{
        self.display_request.take()
    }
    pub(crate) fn publish_display(&mut self,display:veyra_ui::display_ipc::DisplayState,ack:Option<(u32,ipc::Ack)>){
        let ack=ack.filter(|(pid,_)|self.settings_control_pid()==Some(*pid)).map(|(_,a)|a);
        if self.control_ipc.display!=display||ack.is_some(){
            self.control_ipc.display=display;
            if let Some(ack)=ack {self.control_ipc.ack=Some(ack);}
            self.publish_control_snapshot(true);
        }
    }
    pub(crate) fn settings_control_pid(&self) -> Option<u32> {
        self.desktop.as_ref()?.settings_control_pid()
    }
    pub(crate) fn settings_control_watch(&self) -> std::io::Result<Option<std::os::fd::OwnedFd>> {
        self.desktop
            .as_ref()
            .map_or(Ok(None), Desktop::settings_control_watch)
    }

    fn update_control_interest(&mut self) {
        let mut interest = if self.status_open() == Some(StatusPopup::Control) {
            CONTROL_CENTER
        } else {
            0
        };
        if self.settings_control_active() {
            interest |= match self
                .desktop
                .as_ref()
                .map_or(ipc::Interest::None, Desktop::settings_control_interest)
            {
                ipc::Interest::Sound => SOUND,
                ipc::Interest::Display => BRIGHTNESS,
                ipc::Interest::Wifi => WIFI,
                ipc::Interest::Bluetooth => BLUETOOTH,
                ipc::Interest::None => 0,
            };
        }
        if interest != self.control_interest_mask {
            let added = interest & !self.control_interest_mask;
            self.control_interest_mask = interest;
            self.control_wait_mask = (self.control_wait_mask & interest) | added;
            if let Some(monitor) = &self.system_controls {
                let ticket = monitor.set_interest(interest);
                if self.control_wait_mask != 0 {
                    self.control_wait_ticket = ticket;
                }
            } else {
                self.control_wait_mask = 0;
            }
            self.sync_control_busy();
            self.publish_control_snapshot(true);
        }
    }

    fn sync_control_busy(&mut self) {
        let mut data = self.control_data;
        data.busy = self.control_pending.is_some()
            || self.control_slider.is_some()
            || self.control_wait_mask != 0;
        data.pending = self
            .control_pending
            .and_then(|pending| pending.intent.kind())
            .or_else(|| self.control_slider.and_then(ActiveSlider::shell_kind));
        data.adjusting = self
            .control_slider
            .filter(|s| s.client.is_none() && !s.cancelled)
            .and_then(|s| s.shell_kind().map(|kind| (kind, s.preview)));
        if self.control_slider.is_some() {
            data.failed = None;
        }

        self.control_ipc.busy = data.busy;
        self.control_ipc.pending = self
            .control_pending
            .and_then(|pending| pending.intent.action().map(|a| a.kind()))
            .or_else(|| self.control_slider.map(|s| s.kind.kind()));
        self.control_ipc.slider = self.control_slider.filter(|s| !s.cancelled).and_then(|s| {
            s.client
                .filter(|(pid, _)| self.settings_control_pid() == Some(*pid))
                .map(|(_, id)| ipc::SliderLease {
                    id,
                    kind: s.kind,
                    ending: s.ending,
                })
        });

        self.control_ipc.radio.pending =
            self.control_pending
                .and_then(|pending| match pending.intent {
                    ControlIntent::Radio(action) => Some(action.kind()),
                    _ => None,
                });
        if self.control_ipc.radio.pending != Some(RadioKind::BluetoothPair) {
            self.control_ipc.radio.prompt = None;
        }
        self.set_control_data(data);
    }

    fn publish_control_snapshot(&mut self, advance: bool) {
        if advance {
            self.control_ipc.generation = self.control_ipc.generation.saturating_add(1);
        }
        let delivery = self
            .desktop
            .as_mut()
            .map_or(ControlDelivery::NoPeer, |desktop| {
                desktop.send_settings_control(&self.control_ipc)
            });
        self.control_retry = match delivery {
            ControlDelivery::Sent | ControlDelivery::NoPeer => None,
            ControlDelivery::Retry => Some((Instant::now() + Duration::from_millis(40), 0)),
        };
    }

    pub(super) fn service_control_peer(&mut self) {
        let pid = self.settings_control_pid();
        if pid != self.control_peer_pid {
            self.display_request=None;
            self.control_ipc.radio.prompt = None;
            self.control_ipc.slider = None;
            self.control_pair_answered = None;
            self.control_peer_pid = pid;
            self.control_ipc.ack = None;
            self.control_retry = None;
            self.publish_control_snapshot(true);
        }
        self.update_control_interest();
        self.cancel_inactive_radio();
        self.cancel_inactive_slider();
        if let Some((deadline, attempt)) = self.control_retry
            && Instant::now() >= deadline
        {
            let delivery = self
                .desktop
                .as_mut()
                .map_or(ControlDelivery::NoPeer, |desktop| {
                    desktop.send_settings_control(&self.control_ipc)
                });
            self.control_retry = match delivery {
                ControlDelivery::Retry if attempt < 10 => {
                    Some((Instant::now() + Duration::from_millis(40), attempt + 1))
                }
                _ => None,
            };
        }
    }

    pub(crate) fn control_delivery_timeout(&self, now: Instant) -> Option<Duration> {
        self.control_retry
            .map(|(deadline, _)| deadline.saturating_duration_since(now))
    }

    pub(crate) fn drain_settings_controls(&mut self) {
        self.service_control_peer();
        let Some(pid) = self.settings_control_pid() else {
            return;
        };
        let requests = self
            .desktop
            .as_mut()
            .map_or_else(Vec::new, Desktop::settings_control_requests);
        for request in requests {
            match request.command {
                ipc::Command::Interest(interest) => {
                    if let Some(desktop) = &mut self.desktop {
                        desktop.set_settings_control_interest(interest);
                    }
                    self.update_control_interest();
                    self.cancel_inactive_radio();
                    self.cancel_inactive_slider();
                    // Initial subscription always gets the latest state, even
                    // if a read is not necessary or the window isn't mapped yet.
                    self.publish_control_snapshot(false);
                }
                ipc::Command::Refresh => {
                    if self.settings_control_active()
                        && self.control_pending.is_none()
                        && self.control_slider.is_none()
                    {
                        let wanted = match self
                            .desktop
                            .as_ref()
                            .map_or(ipc::Interest::None, Desktop::settings_control_interest)
                        {
                            ipc::Interest::Sound => SOUND,
                            ipc::Interest::Display => BRIGHTNESS,
                            ipc::Interest::Wifi => WIFI,
                            ipc::Interest::Bluetooth => BLUETOOTH,
                            ipc::Interest::None => 0,
                        };
                        if wanted != 0 && self.system_controls.is_some() {
                            self.control_wait_mask |= wanted;
                            if let Some(monitor) = &self.system_controls {
                                self.control_wait_ticket = monitor.refresh();
                            }
                            self.sync_control_busy();
                            self.publish_control_snapshot(true);
                        }
                    }
                }
                ipc::Command::Set(action) => {
                    let domain_ok = self.desktop.as_ref().is_some_and(|desktop| {
                        match (desktop.settings_control_interest(), action.kind()) {
                            (ipc::Interest::Display, ipc::Kind::Brightness) => true,
                            (ipc::Interest::Sound, kind) => kind != ipc::Kind::Brightness,
                            _ => false,
                        }
                    });
                    let presented = self
                        .desktop
                        .as_ref()
                        .and_then(Desktop::settings_control_generation);
                    let current = request.generation == self.control_ipc.generation
                        && presented == Some(request.generation);
                    let accepted = self.settings_control_active()
                        && self.status_open().is_none()
                        && domain_ok
                        && current
                        && !self.control_ipc.busy
                        && self.control_ipc.capabilities.allows(action.kind())
                        && action.available(&self.control_ipc.audio)
                        && self.submit_control(
                            ControlIntent::Audio(action),
                            Some((pid, request.sequence)),
                        );
                    if self.control_trace {
                        eprintln!(
                            "control ipc request seq={} kind={} accepted={accepted}",
                            request.sequence,
                            action.kind().name()
                        );
                    }
                    if !accepted {
                        self.control_ipc.ack = Some(ipc::Ack {
                            sequence: request.sequence,
                            status: ipc::AckStatus::Rejected,
                        });
                        if !self.control_ipc.busy {
                            self.control_ipc.failed = Some(action.kind());
                        }
                        self.publish_control_snapshot(true);
                    }
                }
                ipc::Command::Radio(radio) => {
                    let action = radio.action;
                    let current = request.generation == self.control_ipc.generation
                        && self
                            .desktop
                            .as_ref()
                            .and_then(Desktop::settings_control_generation)
                            == Some(request.generation);
                    let accepted = self.settings_radio_active(action, pid)
                        && current
                        && !self.control_ipc.busy
                        && radio.valid_for(&self.control_ipc.radio)
                        && self.submit_radio_control(radio, (pid, request.sequence));
                    if self.control_trace {
                        eprintln!(
                            "control ipc request seq={} kind={} accepted={accepted}",
                            request.sequence,
                            action.name()
                        );
                    }
                    if !accepted {
                        self.control_ipc.ack = Some(ipc::Ack {
                            sequence: request.sequence,
                            status: ipc::AckStatus::Rejected,
                        });
                        if !self.control_ipc.busy {
                            self.control_ipc.radio.failed = Some(action.kind());
                        }
                        self.publish_control_snapshot(true);
                    }
                }
                ipc::Command::SliderBegin { kind, value } => {
                    let current = request.generation == self.control_ipc.generation
                        && self
                            .desktop
                            .as_ref()
                            .and_then(Desktop::settings_control_generation)
                            == Some(request.generation);
                    let accepted = current
                        && self.settings_slider_active(kind, pid)
                        && self
                            .begin_slider(kind, value, Some((pid, request.sequence)), None)
                            .is_some();
                    if self.control_trace {
                        eprintln!(
                            "control ipc slider-begin seq={} kind={} accepted={accepted}",
                            request.sequence,
                            kind.name()
                        );
                    }
                    if !accepted {
                        self.control_ipc.ack = Some(ipc::Ack {
                            sequence: request.sequence,
                            status: ipc::AckStatus::Rejected,
                        });
                        if !self.control_ipc.busy {
                            self.control_ipc.failed = Some(kind.kind());
                        }
                        self.publish_control_snapshot(true);
                    }
                }
                ipc::Command::SliderUpdate { lease, value } => {
                    if let Some(s) = self
                        .control_slider
                        .filter(|s| s.client == Some((pid, lease)) && !s.cancelled && !s.ending)
                        && self.settings_slider_active(s.kind, pid)
                    {
                        self.update_slider(s.sequence, value, false);
                    }
                }
                ipc::Command::SliderEnd { lease, value } => {
                    if let Some(s) = self
                        .control_slider
                        .filter(|s| s.client == Some((pid, lease)) && !s.cancelled && !s.ending)
                        && self.settings_slider_active(s.kind, pid)
                    {
                        self.update_slider(s.sequence, value, true);
                    }
                }
                ipc::Command::SliderCancel { lease } => {
                    if self
                        .control_slider
                        .is_some_and(|s| s.client == Some((pid, lease)))
                    {
                        self.cancel_slider_active();
                    }
                }
                ipc::Command::Display(action)=>{
                    // The same authenticated Settings peer and exact presented
                    // generation are required as for real hardware controls.
                    let current=request.generation==self.control_ipc.generation
                        && self.desktop.as_ref().and_then(Desktop::settings_control_generation)==Some(request.generation);
                    let permitted=self.display_owner_active(pid)&&current&&!self.control_ipc.busy&&self.display_request.is_none();
                    if permitted {
                        self.display_request=Some((pid,request.sequence,action));
                    }else{
                        self.control_ipc.ack=Some(ipc::Ack{sequence:request.sequence,status:ipc::AckStatus::Rejected});
                        self.publish_control_snapshot(true);
                    }
                    if self.control_trace{eprintln!("display ipc request seq={} accepted={permitted}",request.sequence);}
                }
                ipc::Command::PairReply(reply) => {
                    // This is a response to the already-pending original
                    // action, not a second independent mutation. Only that
                    // exact child, active page and presented prompt may reply.
                    let token = reply.token;
                    let valid = self.control_pending.is_some_and(|pending| {
                        matches!(
                            pending.intent,
                            ControlIntent::Radio(RadioAction::Bluetooth(
                                veyra_ui::network_ipc::BluetoothAction::Pair(_)
                            ))
                        ) && pending.client.is_some_and(|(owner, _)| owner == pid)
                            && match pending.intent {
                                ControlIntent::Radio(action) => {
                                    self.settings_radio_active(action, pid)
                                }
                                _ => false,
                            }
                    }) && request.generation == self.control_ipc.generation
                        && self
                            .desktop
                            .as_ref()
                            .and_then(Desktop::settings_control_generation)
                            == Some(request.generation)
                        && self
                            .control_ipc
                            .radio
                            .prompt
                            .as_ref()
                            .is_some_and(|p| reply.valid_for(p))
                        && self.control_pair_answered != Some(token);
                    let accepted = valid
                        && self
                            .system_controls
                            .as_ref()
                            .is_some_and(|monitor| monitor.reply_pair(reply));
                    if self.control_trace {
                        eprintln!("control ipc pair-reply accepted={accepted}");
                    }
                    if accepted {
                        self.control_pair_answered = Some(token);
                        self.control_ipc.radio.prompt = None;
                        self.publish_control_snapshot(true);
                    } else if self
                        .control_ipc
                        .radio
                        .prompt
                        .as_ref()
                        .is_some_and(|p| p.token == token)
                        && self.control_pending.is_some_and(|pending| {
                            pending.client.is_some_and(|(owner, _)| owner == pid)
                        })
                    {
                        // The same owner attempted to answer the currently
                        // displayed prompt, but the generation or input no
                        // longer matches. Cancel rather than leave a hidden
                        // challenge waiting or treat stale consent as valid.
                        if let Some(monitor) = &self.system_controls {
                            monitor.cancel_radio();
                        }
                        self.control_pair_answered = Some(token);
                        self.control_ipc.radio.prompt = None;
                        self.publish_control_snapshot(true);
                    }
                }
            }
        }
        self.service_control_peer();
    }

    fn settings_slider_active(&self, kind: ipc::LevelKind, pid: u32) -> bool {
        self.settings_control_active()
            && self.status_open().is_none()
            && self.settings_control_pid() == Some(pid)
            && self.desktop.as_ref().is_some_and(|desktop| match kind {
                ipc::LevelKind::Brightness => {
                    desktop.settings_control_interest() == ipc::Interest::Display
                }
                _ => desktop.settings_control_interest() == ipc::Interest::Sound,
            })
    }
    pub(super) fn begin_slider(
        &mut self,
        kind: ipc::LevelKind,
        value: u8,
        client: Option<(u32, u64)>,
        bounds: Option<ShellRect>,
    ) -> Option<u64> {
        if self.control_pending.is_some()
            || self.control_slider.is_some()
            || self.control_wait_mask != 0
            || self.control_worker_revision == 0
            || !self.control_ipc.capabilities.allows(kind.kind())
            || !kind.action(value).available(&self.control_ipc.audio)
        {
            return None;
        }
        let monitor = self.system_controls.as_ref()?;
        let sequence = self.control_sequence.checked_add(1)?;
        if !monitor.begin_slider(sequence, self.control_worker_revision, kind, value) {
            return None;
        }
        self.control_sequence = sequence;
        self.control_slider = Some(ActiveSlider {
            sequence,
            kind,
            client,
            popup_session: client
                .is_none()
                .then_some(self.status_menu.control_popup_session),
            bounds,
            preview: kind.normalize(value),
            ending: false,
            cancelled: false,
        });
        self.control_ipc.failed = None;
        if client.is_some() {
            self.control_ipc.ack = None;
        }
        self.sync_control_busy();
        self.publish_control_snapshot(true);
        Some(sequence)
    }
    pub(super) fn cc_slider_active(&self, sequence: u64, bounds: ShellRect) -> bool {
        self.control_slider.is_some_and(|s| {
            s.sequence == sequence
                && s.client.is_none()
                && s.bounds == Some(bounds)
                && !s.ending
                && !s.cancelled
        })
    }
    pub(super) fn update_slider(&mut self, sequence: u64, value: u8, ending: bool) -> bool {
        let Some(s) = self
            .control_slider
            .as_mut()
            .filter(|s| s.sequence == sequence && !s.ending && !s.cancelled)
        else {
            return false;
        };
        let value = s.kind.normalize(value);
        if !ending && s.preview == value {
            return true;
        }
        let Some(monitor) = &self.system_controls else {
            return false;
        };
        if !monitor.update_slider(sequence, value, ending) {
            return false;
        }
        s.preview = value;
        s.ending = ending;
        self.sync_control_busy();
        if ending {
            self.publish_control_snapshot(true);
        }
        true
    }
    pub(super) fn cancel_slider_active(&mut self) {
        let Some(s) = self.control_slider.as_mut().filter(|s| !s.cancelled) else {
            return;
        };
        s.cancelled = true;
        if let Some(monitor) = &self.system_controls {
            monitor.cancel_slider(s.sequence);
        }
        if s.client.is_none() {
            self.status_menu.control_pressed = None;
        }
        self.sync_control_busy();
        self.publish_control_snapshot(true);
    }
    pub(super) fn cancel_inactive_slider(&mut self) {
        let cancel = self.control_slider.is_some_and(|s| {
            !s.cancelled
                && match s.client {
                    Some((pid, _)) => !self.settings_slider_active(s.kind, pid),
                    None => {
                        self.status_open() != Some(StatusPopup::Control)
                            || self.workspace_modal()
                            || s.bounds != self.control_bounds()
                    }
                }
        });
        if cancel {
            self.cancel_slider_active();
        }
    }
    fn settings_radio_active(&self, action: RadioAction, pid: u32) -> bool {
        self.settings_control_active()
            && self.status_open().is_none()
            && self.settings_control_pid() == Some(pid)
            && self.desktop.as_ref().is_some_and(|desktop| {
                matches!(
                    (desktop.settings_control_interest(), action),
                    (ipc::Interest::Wifi, RadioAction::Wifi(_))
                        | (ipc::Interest::Bluetooth, RadioAction::Bluetooth(_))
                )
            })
    }

    fn cancel_inactive_radio(&mut self) {
        let cancel = self
            .control_pending
            .is_some_and(|pending| match pending.intent {
                ControlIntent::Radio(action) => !pending
                    .client
                    .is_some_and(|(pid, _)| self.settings_radio_active(action, pid)),
                _ => false,
            });
        if cancel {
            if let Some(monitor) = &self.system_controls {
                monitor.cancel_radio();
            }
            if self.control_ipc.radio.prompt.take().is_some() {
                self.publish_control_snapshot(true);
            }
        }
    }

    fn submit_radio_control(&mut self, request: RadioRequest, client: (u32, u64)) -> bool {
        if self.control_pending.is_some()
            || self.control_slider.is_some()
            || self.control_wait_mask != 0
            || self.control_worker_revision == 0
        {
            return false;
        }
        let Some(monitor) = &self.system_controls else {
            return false;
        };
        let Some(sequence) = self.control_sequence.checked_add(1) else {
            return false;
        };
        let action = request.action;
        if !monitor.submit_radio(sequence, self.control_worker_revision, request) {
            return false;
        }
        self.control_sequence = sequence;
        self.control_pending = Some(PendingControl {
            sequence,
            intent: ControlIntent::Radio(action),
            client: Some(client),
            popup_session: None,
        });
        self.control_ipc.radio.failed = None;
        self.control_ipc.radio.prompt = None;
        self.control_pair_answered = None;
        self.control_ipc.ack = None;
        self.sync_control_busy();
        self.publish_control_snapshot(true);
        true
    }

    pub(super) fn submit_control(
        &mut self,
        intent: ControlIntent,
        client: Option<(u32, u64)>,
    ) -> bool {
        if self.control_pending.is_some()
            || self.control_slider.is_some()
            || self.control_wait_mask != 0
            || self.control_worker_revision == 0
        {
            return false;
        }
        let Some(monitor) = &self.system_controls else {
            return false;
        };
        let Some(sequence) = self.control_sequence.checked_add(1) else {
            return false;
        };
        if !monitor.submit(sequence, self.control_worker_revision, intent) {
            return false;
        }
        self.control_sequence = sequence;
        self.control_pending = Some(PendingControl {
            sequence,
            intent,
            client,
            popup_session: (client.is_none() && self.status_open() == Some(StatusPopup::Control))
                .then_some(self.status_menu.control_popup_session),
        });
        self.control_ipc.failed = None;
        if client.is_some() {
            self.control_ipc.ack = None;
        }
        let mut data = self.control_data;
        data.failed = None;
        self.set_control_data(data);
        self.sync_control_busy();
        self.publish_control_snapshot(true);
        true
    }

    pub(crate) fn refresh_system_controls(&mut self) -> bool {
        let Some(monitor) = &self.system_controls else {
            return false;
        };
        if !monitor.drain() {
            self.system_controls = None;
            if let Some(desktop) = &mut self.desktop {
                desktop.set_controls_available(false);
            }
            if let Some(pending) = self.control_pending.take() {
                self.record_control_popup_outcome(
                    pending.popup_session,
                    pending.intent.kind(),
                    true,
                );
                if let Some((pid, sequence)) = pending.client
                    && self.settings_control_pid() == Some(pid)
                {
                    self.control_ipc.ack = Some(ipc::Ack {
                        sequence,
                        status: ipc::AckStatus::Failed,
                    });
                }
                self.control_ipc.failed = pending.intent.action().map(|a| a.kind());
                self.control_ipc.radio.failed = match pending.intent {
                    ControlIntent::Radio(action) => Some(action.kind()),
                    _ => None,
                };
            }
            if let Some(s) = self.control_slider.take() {
                if !s.cancelled {
                    self.record_control_popup_outcome(s.popup_session, s.shell_kind(), true);
                }
                self.status_menu.control_pressed = None;
                self.control_ipc.failed = Some(s.kind.kind());
                if let Some((pid, sequence)) = s.client
                    && self.settings_control_pid() == Some(pid)
                {
                    self.control_ipc.ack = Some(ipc::Ack {
                        sequence,
                        status: ipc::AckStatus::Failed,
                    });
                }
            }
            self.control_ipc.radio.wifi = Default::default();
            self.control_ipc.radio.bluetooth = Default::default();
            self.control_ipc.radio.prompt = None;
            self.control_pair_answered = None;
            self.control_ipc.audio = Default::default();
            self.control_ipc.capabilities = Default::default();
            self.control_worker_revision = 0;
            self.control_wait_mask = 0;
            self.set_control_data(Default::default());
            self.sync_control_busy();
            self.publish_control_snapshot(true);
            return false;
        }
        let Some(snapshot) = monitor.snapshot() else {
            return true;
        };
        let changed = snapshot.revision != self.control_worker_revision;
        self.control_worker_revision = snapshot.revision;
        if snapshot.refresh_ticket >= self.control_wait_ticket {
            self.control_wait_mask &= !snapshot.read_mask;
        }
        self.control_ipc.audio = snapshot.audio;
        self.control_ipc.radio = snapshot.radio;
        let prompt_valid=self.control_ipc.radio.prompt.as_ref().is_some_and(|prompt|
            self.control_pair_answered!=Some(prompt.token)
            &&self.control_pending.is_some_and(|pending|
                matches!(pending.intent,ControlIntent::Radio(RadioAction::Bluetooth(veyra_ui::network_ipc::BluetoothAction::Pair(key))) if key==prompt.device)
                &&pending.client.is_some_and(|(pid,_)|match pending.intent{ControlIntent::Radio(action)=>self.settings_radio_active(action,pid),_=>false})));
        if !prompt_valid {
            self.control_ipc.radio.prompt = None;
        }
        self.control_ipc.capabilities = snapshot.capabilities;
        if let Some(pending) = self.control_pending
            && snapshot.completed >= pending.sequence
        {
            self.control_pending = None;
            self.record_control_popup_outcome(
                pending.popup_session,
                pending.intent.kind(),
                !snapshot.completed_ok,
            );
            self.control_pair_answered = None;
            self.control_ipc.radio.prompt = None;
            self.control_ipc.radio.failed = match pending.intent {
                ControlIntent::Radio(action) if !snapshot.completed_ok => Some(action.kind()),
                _ => None,
            };
            self.control_ipc.failed = (!snapshot.completed_ok)
                .then(|| pending.intent.action().map(|a| a.kind()))
                .flatten();
            if let Some((pid, sequence)) = pending.client
                && self.settings_control_pid() == Some(pid)
            {
                let status = if snapshot.completed_ok {
                    ipc::AckStatus::Confirmed
                } else {
                    ipc::AckStatus::Failed
                };
                self.control_ipc.ack = Some(ipc::Ack { sequence, status });
                if self.control_trace {
                    eprintln!(
                        "control ipc result seq={sequence} kind={} status={status:?}",
                        pending.intent.name()
                    );
                }
            }
        }
        if let Some(s) = self
            .control_slider
            .filter(|s| snapshot.completed >= s.sequence)
        {
            self.control_slider = None;
            if s.client.is_none() {
                self.status_menu.control_pressed = None;
            }
            let confirmed = snapshot.completed_ok && !s.cancelled;
            if !s.cancelled {
                self.record_control_popup_outcome(s.popup_session, s.shell_kind(), !confirmed);
            }
            self.control_ipc.failed = (!confirmed && !s.cancelled).then_some(s.kind.kind());
            if let Some((pid, sequence)) = s.client
                && self.settings_control_pid() == Some(pid)
            {
                let status = if confirmed {
                    ipc::AckStatus::Confirmed
                } else {
                    ipc::AckStatus::Failed
                };
                self.control_ipc.ack = Some(ipc::Ack { sequence, status });
                if self.control_trace {
                    eprintln!(
                        "control ipc slider-result seq={sequence} kind={} status={status:?}",
                        s.kind.name()
                    );
                }
            }
        }
        let mut data = snapshot.data;
        // Preserve the in-flight gesture preview separately from actual
        // readback, even as authoritative generations advance underneath it.
        data.busy = self.control_pending.is_some()
            || self.control_slider.is_some()
            || self.control_wait_mask != 0;
        data.pending = self
            .control_pending
            .and_then(|p| p.intent.kind())
            .or_else(|| self.control_slider.and_then(ActiveSlider::shell_kind));
        if self.control_pending.is_some() || self.control_slider.is_some() {
            data.failed = None;
        }
        data.adjusting = self
            .control_slider
            .filter(|s| s.client.is_none() && !s.cancelled)
            .and_then(|s| s.shell_kind().map(|kind| (kind, s.preview)));
        self.set_control_data(data);
        self.sync_control_busy();
        self.publish_control_snapshot(changed);
        true
    }
}
