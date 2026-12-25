//! Real wl_data_device drag/drop between authenticated Veyra Files windows.
//! An offered MIME is never authority. A session-only MAC binds the original
//! observed source snapshot; receiver binds a fresh visible target snapshot.
use super::*;
use file_operations::{Directory, DropDestination, DropFavorite, DropRequest, LEASE_MIME, Source};
use smithay_client_toolkit::data_device_manager::{
    WritePipe, data_offer::DragOffer, data_source::DragSource,
};
use std::{
    collections::VecDeque,
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        unix::net::UnixStream,
    },
    sync::mpsc,
    thread,
    time::Duration,
};
use wayland_client::protocol::{
    wl_data_device::WlDataDevice, wl_data_device_manager::DndAction, wl_data_source::WlDataSource,
};

const KEY_ENV: &str = "VEYRA_FILES_DND_KEY_FD";

pub(super) fn inherited_key(conn: &Connection) -> Option<[u8; 32]> {
    if !wayland_clipboard::nested_parent(conn, true) {
        return None;
    }
    let fd = std::env::var(KEY_ENV)
        .ok()?
        .parse::<RawFd>()
        .ok()
        .filter(|fd| *fd >= 3)?;
    let mut kind = 0i32;
    let mut len = std::mem::size_of::<i32>() as libc::socklen_t;
    let mut peer = std::mem::MaybeUninit::<libc::sockaddr_storage>::zeroed();
    let mut peer_len = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
    let ok = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_TYPE,
            (&mut kind as *mut i32).cast(),
            &mut len,
        ) == 0
            && kind == libc::SOCK_STREAM
            && libc::getpeername(fd, peer.as_mut_ptr().cast(), &mut peer_len) == 0
            && peer.assume_init().ss_family as i32 == libc::AF_UNIX
    };
    if !ok {
        return None;
    }
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
        return None;
    }
    let mut stream = unsafe { UnixStream::from_raw_fd(fd) };
    stream
        .set_read_timeout(Some(Duration::from_millis(200)))
        .ok()?;
    let mut key = [0u8; 32];
    stream.read_exact(&mut key).ok()?;
    let mut eof = [0u8; 1];
    if stream.read(&mut eof).ok()? != 0 {
        return None;
    }
    Some(key)
}

struct Owner {
    source: DragSource,
    bytes: Vec<u8>,
    from: Directory,
    dropped: bool,
    sent: bool,
}
#[derive(Clone, Debug, PartialEq)]
struct Target {
    at: (f64, f64),
    destination: DropDestination,
    hit: Option<Hit>,
    copy: bool,
    directory: Directory,
}
struct Pending {
    offer: DragOffer,
    target: Target,
    epoch: u64,
    wake: UnixStream,
    result: mpsc::Receiver<Option<Vec<u8>>>,
}

pub(super) struct Session {
    key: Option<[u8; 32]>,
    qh: QueueHandle<App>,
    owner: Option<Owner>,
    hover: Option<Target>,
    pending: Option<Pending>,
    inflight: Option<DragOffer>,
    seen: VecDeque<[u8; 16]>,
}
impl Session {
    pub(super) fn new(key: Option<[u8; 32]>, qh: QueueHandle<App>) -> Self {
        Self {
            key,
            qh,
            owner: None,
            hover: None,
            pending: None,
            inflight: None,
            seen: VecDeque::new(),
        }
    }
    pub(super) fn enabled(&self) -> bool {
        self.key.is_some()
    }
    pub(super) fn busy(&self) -> bool {
        self.owner.is_some() || self.pending.is_some() || self.inflight.is_some()
    }
    pub(super) fn fd(&self) -> RawFd {
        self.pending.as_ref().map_or(-1, |p| p.wake.as_raw_fd())
    }
    pub(super) fn hover_hit(&self) -> Option<Hit> {
        self.hover.as_ref()?.hit
    }
    pub(super) fn footer(&self) -> Option<view::FooterStatus<'static>> {
        let target = self.hover.as_ref()?;
        Some(view::FooterStatus {
            text: if target.copy {
                "Отпустите для копирования"
            } else {
                "Отпустите для перемещения"
            },
            warn: false,
        })
    }
}
impl App {
    pub(super) fn start_wayland_drag(
        &mut self,
        from: Directory,
        sources: Vec<Source>,
        serial: u32,
    ) -> bool {
        let Some(key) = self.wayland_drag.key.as_ref() else {
            return false;
        };
        if self.wayland_drag.busy() {
            return false;
        }
        let Some((manager, device)) = self
            .system_clip
            .manager
            .as_ref()
            .zip(self.system_clip.device.as_ref())
        else {
            return false;
        };
        let copy = self.alt;
        let Some(bytes) = file_operations::seal_drag(&from, &sources, copy, key) else {
            return false;
        };
        let action = if copy {
            DndAction::Copy
        } else {
            DndAction::Move
        };
        let source =
            manager.create_drag_and_drop_source(&self.wayland_drag.qh, [LEASE_MIME], action);
        source.start_drag(device, self.window.wl_surface(), None, serial);
        self.wayland_drag.owner = Some(Owner {
            source,
            bytes,
            from,
            dropped: false,
            sent: false,
        });
        self.dirty = true;
        if self.trace {
            println!("files cross drag start count={} copy={copy}", sources.len());
        }
        true
    }

    fn protocol_offer(&self, device: &WlDataDevice) -> Option<DragOffer> {
        self.system_clip
            .device
            .as_ref()
            .filter(|d| d.inner() == device)?
            .data()
            .drag_offer()
    }
    fn cross_target(&self, point: (f64, f64), copy: bool) -> Option<Target> {
        if self.browser.in_trash()
            || self.preview.is_some()
            || self.more_open
            || self.context.is_some()
            || self.inline_name.is_some()
            || self.mutation_pending.is_some()
            || self.copy_group.is_some()
            || self.wayland_drag.inflight.is_some()
            || self.mutation_worker.is_none()
            || self.exit
            || self.lifecycle.is_closed()
        {
            return None;
        }
        let directory = self.browser.operation_dir.clone()?;
        let layout = self.layout();
        let hit = layout.hit(point);
        let destination = match hit {
            Some(Hit::Entry(i)) => {
                let index = *self.visible().get(i)?;
                let child = self
                    .browser
                    .entries
                    .get(index)?
                    .source
                    .clone()
                    .filter(Source::can_copy_folder)?;
                DropDestination::ObservedChild {
                    parent: directory.clone(),
                    child,
                }
            }
            Some(Hit::Sidebar(side)) => {
                let favorite = match side {
                    Sidebar::Home => DropFavorite::Home,
                    Sidebar::Desktop => DropFavorite::Desktop,
                    Sidebar::Documents => DropFavorite::Documents,
                    Sidebar::Downloads => DropFavorite::Downloads,
                    Sidebar::Trash | Sidebar::Locations => return None,
                };
                DropDestination::ObservedFavorite {
                    parent: directory.clone(),
                    favorite,
                }
            }
            None if layout.contains_contents(point) => DropDestination::Observed(directory.clone()),
            _ => return None,
        };
        Some(Target {
            at: point,
            destination,
            hit,
            copy,
            directory,
        })
    }
    fn clear_cross_hover(&mut self) {
        if self.wayland_drag.hover.take().is_some() {
            self.set_hover(None);
            self.dirty = true;
        }
    }
    pub(super) fn wayland_drag_motion(&mut self, device: &WlDataDevice, x: f64, y: f64) {
        let Some(offer) = self.protocol_offer(device) else {
            return;
        };
        self.update_cross_offer(&offer, (x, y));
    }
    pub(super) fn update_cross_offer(&mut self, offer: &DragOffer, point: (f64, f64)) {
        if offer.dropped || offer.left {
            return;
        }
        let action = offer.source_actions;
        let copy = action == DndAction::Copy;
        let target = if self.wayland_drag.enabled()
            && &offer.surface == self.window.wl_surface()
            && self.wayland_drag.pending.is_none()
            && (copy || action == DndAction::Move)
            && offer.with_mime_types(|types| types.iter().any(|m| m == LEASE_MIME))
        {
            self.cross_target(point, copy)
        } else {
            None
        };
        // Every accepted offer names only the private lease type. No URI,
        // external text or generic MIME becomes a file mutation.
        offer.accept_mime_type(
            offer.serial,
            target.as_ref().map(|_| LEASE_MIME.to_string()),
        );
        offer.set_actions(
            if target.is_some() {
                action
            } else {
                DndAction::empty()
            },
            if target.is_some() {
                action
            } else {
                DndAction::empty()
            },
        );
        self.set_hover(target.as_ref().and_then(|target| target.hit));
        self.wayland_drag.hover = target;
        self.dirty = true;
    }
    pub(super) fn wayland_drag_leave(&mut self) {
        self.clear_cross_hover();
    }
    pub(super) fn wayland_drag_drop(&mut self, device: &WlDataDevice) {
        let Some(offer) = self.protocol_offer(device) else {
            return;
        };
        let previous = self.wayland_drag.hover.take();
        self.set_hover(None);
        self.dirty = true;
        let Some(target) =
            previous.filter(|t| self.cross_target((offer.x, offer.y), t.copy).as_ref() == Some(t))
        else {
            // A negotiated drop on a disappearing target is read-only and
            // rejected. Finish protocol, not a filesystem operation.
            if offer.dropped && matches!(offer.selected_action, DndAction::Copy | DndAction::Move) {
                offer.finish();
            }
            return;
        };
        let action = if target.copy {
            DndAction::Copy
        } else {
            DndAction::Move
        };
        if !offer.dropped || offer.selected_action != action || self.wayland_drag.pending.is_some()
        {
            if offer.dropped && matches!(offer.selected_action, DndAction::Copy | DndAction::Move) {
                offer.finish();
            }
            return;
        }
        if let Ok(pipe) = offer.receive(LEASE_MIME.into()) {
            if let Ok((wake, mut signal)) = UnixStream::pair() {
                let (tx, result) = mpsc::sync_channel(1);
                if thread::Builder::new()
                    .name("veyra-dnd-read".into())
                    .spawn(move || {
                        let _ = tx.send(wayland_clipboard::read_offer(pipe).ok());
                        let _ = signal.write_all(&[1]);
                    })
                    .is_ok()
                {
                    self.wayland_drag.pending = Some(Pending {
                        offer,
                        target,
                        epoch: self.menu_context_epoch,
                        wake,
                        result,
                    });
                    return;
                }
            }
        }
        offer.finish();
    }
    pub(super) fn consume_wayland_drag(&mut self) {
        let Some(pending) = self.wayland_drag.pending.take() else {
            return;
        };
        let lease =
            pending.result.try_recv().ok().flatten().and_then(|bytes| {
                file_operations::open_drag(&bytes, self.wayland_drag.key.as_ref()?)
            });
        let target = &pending.target;
        let valid = self.menu_context_epoch == pending.epoch
            && self.cross_target(target.at, target.copy).as_ref() == Some(target);
        let Some(lease) = lease.filter(|l| {
            valid && l.copy == target.copy && !self.wayland_drag.seen.contains(&l.nonce)
        }) else {
            pending.offer.finish();
            self.set_mutation_notice("drop-rejected", "Перетаскивание отменено", true);
            return;
        };
        self.wayland_drag.seen.push_back(lease.nonce);
        if self.wayland_drag.seen.len() > 128 {
            self.wayland_drag.seen.pop_front();
        }
        let request = DropRequest {
            from: lease.from,
            sources: lease.sources,
            destination: pending.target.destination,
            copy: lease.copy,
        };
        if self
            .request_mutation_step(
                Operation::DropFiles(Box::new(request.clone())),
                MutationIntent::Drop(Box::new(request)),
            )
            .is_ok()
        {
            self.wayland_drag.inflight = Some(pending.offer);
            self.set_mutation_notice("pending", "Выполняется…", false);
            if self.trace {
                println!("files cross drag accepted");
            }
        } else {
            pending.offer.finish();
        }
    }
    pub(super) fn finish_cross_mutation(&mut self) {
        if let Some(offer) = self.wayland_drag.inflight.take() {
            offer.finish();
            if self.trace {
                println!("files cross drag finished");
            }
        }
    }
    pub(super) fn protocol_source_dropped(&mut self, source: &WlDataSource) {
        if let Some(owner) = self
            .wayland_drag
            .owner
            .as_mut()
            .filter(|o| o.source.inner() == source)
        {
            owner.dropped = true;
        }
    }
    pub(super) fn protocol_source_send(
        &mut self,
        source: &WlDataSource,
        mime: &str,
        pipe: WritePipe,
    ) -> Option<WritePipe> {
        let Some(owner) = self
            .wayland_drag
            .owner
            .as_mut()
            .filter(|o| o.source.inner() == source)
        else {
            return Some(pipe);
        };
        // Only after a compositor drop event, and one transfer per lease.
        if owner.dropped && !owner.sent && mime == LEASE_MIME {
            owner.sent = true;
            let bytes = owner.bytes.clone();
            let _ = thread::Builder::new()
                .name("veyra-dnd-send".into())
                .spawn(move || {
                    let _ = wayland_clipboard::write_offer(pipe, &bytes);
                });
        }
        None
    }
    pub(super) fn protocol_source_finished(&mut self, source: &WlDataSource, finished: bool) {
        if self
            .wayland_drag
            .owner
            .as_ref()
            .is_none_or(|owner| owner.source.inner() != source)
        {
            return;
        }
        if let Some(owner) = self.wayland_drag.owner.take() {
            // Never delete at the source merely because Wayland says Move.
            // The target's worker performed the verified transaction. Refresh
            // the listing from disk, including partial or refused outcomes.
            if finished && self.browser.operation_dir.as_ref() == Some(&owner.from) {
                self.browser.refresh_after_drag();
                self.reset_transfer_view();
                self.reconcile_selection();
                self.set_scroll(self.scroll);
                if self.trace {
                    println!("files cross drag source refreshed");
                }
            }
        }
        self.dirty = true;
    }
    pub(super) fn cancel_protocol_drag(&mut self) {
        if self
            .wayland_drag
            .owner
            .as_ref()
            .is_some_and(|owner| !owner.dropped)
        {
            self.wayland_drag.owner = None;
        }
        if let Some(pending) = self.wayland_drag.pending.take() {
            pending.offer.finish();
        }
        self.clear_cross_hover();
        self.dirty = true;
    }
}
