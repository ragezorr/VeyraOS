//! Session-local file copy/paste. Never opens a second display, selects primary
//! text, bridges X11, or reads an offer before a deliberate paste.
use super::{
    App, BatchClipboard, ClipboardEntry, FilesClipboard,
    file_operations::{self, Directory, Source},
};
use smithay_client_toolkit::data_device_manager::{
    DataDeviceManagerState, ReadPipe, WritePipe,
    data_device::{DataDevice, DataDeviceHandler},
    data_offer::{DataOfferHandler, DragOffer},
    data_source::{CopyPasteSource, DataSourceHandler},
};
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, RawFd},
        unix::{
            ffi::{OsStrExt, OsStringExt},
            net::UnixStream,
        },
    },
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, QueueHandle,
    protocol::{
        wl_data_device::WlDataDevice, wl_data_device_manager::DndAction,
        wl_data_source::WlDataSource, wl_surface::WlSurface,
    },
};

const URI: &str = "text/uri-list";
const GNOME: &str = "x-special/gnome-copied-files";
const LIMIT: usize = 64 * 1024;
const DEADLINE: Duration = Duration::from_secs(2);

fn uris(paths: impl Iterator<Item = PathBuf>, cut: bool) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut lines = Vec::new();
    for path in paths {
        if !path.is_absolute() || lines.len() >= 64 {
            return None;
        }
        let mut line = String::from("file://");
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        for &b in path.as_os_str().as_bytes() {
            if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
                line.push(b as char);
            } else {
                line.push('%');
                line.push(HEX[(b >> 4) as usize] as char);
                line.push(HEX[(b & 15) as usize] as char);
            }
        }
        lines.push(line);
    }
    if lines.is_empty() {
        return None;
    }
    let payload = lines.join("\r\n") + "\r\n";
    let prefixed = format!("{}\n{}", if cut { "cut" } else { "copy" }, lines.join("\n"));
    (payload.len() <= LIMIT && prefixed.len() <= LIMIT)
        .then(|| (payload.into_bytes(), prefixed.into_bytes()))
}
fn parse_uri(uri: &[u8]) -> Option<PathBuf> {
    let rest = uri
        .strip_prefix(b"file:///")
        .or_else(|| uri.strip_prefix(b"file://localhost/"))?;
    let mut path = PathBuf::from("/");
    for raw in rest.split(|c| *c == b'/') {
        if raw.is_empty() {
            return None;
        }
        let mut part = Vec::new();
        let mut i = 0;
        while i < raw.len() {
            let b = raw[i];
            i += 1;
            let byte = if b == b'%' {
                let hex = raw.get(i..i + 2)?;
                i += 2;
                let high = (hex[0] as char).to_digit(16)?;
                let low = (hex[1] as char).to_digit(16)?;
                ((high << 4) | low) as u8
            } else {
                if !b.is_ascii_graphic() || matches!(b, b'?' | b'#') {
                    return None;
                }
                b
            };
            if byte == 0 || byte == b'/' {
                return None;
            }
            part.push(byte);
        }
        if part == b"." || part == b".." || part.len() > 255 {
            return None;
        }
        path.push(OsString::from_vec(part));
    }
    Some(path)
}
fn parse(mime: &str, data: &[u8]) -> Option<Vec<PathBuf>> {
    if data.len() > LIMIT {
        return None;
    }
    let mut lines = data
        .split(|v| *v == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l));
    if mime == GNOME {
        if !matches!(lines.next()?, b"copy" | b"cut") {
            return None;
        }
    } else if mime != URI {
        return None;
    }
    let mut paths = Vec::new();
    for line in lines.filter(|s| !s.is_empty() && !s.starts_with(b"#")) {
        if paths.len() >= 64 {
            return None;
        }
        paths.push(parse_uri(line)?);
    }
    (!paths.is_empty()).then_some(paths)
}

fn nonblock(fd: BorrowedFd<'_>) -> io::Result<()> {
    let fd = fd.as_raw_fd();
    // SAFETY: live borrowed descriptor; F_GETFL reads flags, F_SETFL updates them.
    unsafe {
        let old = libc::fcntl(fd, libc::F_GETFL);
        if old < 0 || libc::fcntl(fd, libc::F_SETFL, old | libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
fn ready(fd: RawFd, events: i16, end: Instant) -> io::Result<()> {
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let mut item = libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        // SAFETY: one initialized pollfd valid for the duration of the call.
        let rc = unsafe { libc::poll(&mut item, 1, (left.as_millis() as i32).max(1)) };
        if rc > 0 {
            return Ok(());
        }
        if rc < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return Err(io::Error::last_os_error());
        }
    }
}
pub(super) fn read_offer(mut pipe: ReadPipe) -> io::Result<Vec<u8>> {
    nonblock(pipe.as_fd())?;
    let end = Instant::now() + DEADLINE;
    let mut result = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        ready(pipe.as_fd().as_raw_fd(), libc::POLLIN, end)?;
        match pipe.read(&mut buf) {
            Ok(0) => return Ok(result),
            Ok(n) if result.len() + n <= LIMIT => result.extend_from_slice(&buf[..n]),
            Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) => {}
            Err(e) => return Err(e),
        }
    }
}
pub(super) fn write_offer(mut pipe: WritePipe, mut bytes: &[u8]) -> io::Result<()> {
    // Accept only the receiving client's transfer pipe/socket, never a file or
    // device descriptor chosen by an untrusted receiver.
    let fd = pipe.as_fd().as_raw_fd();
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fstat initializes the supplied object on success.
    if unsafe { libc::fstat(fd, st.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if !matches!(
        unsafe { st.assume_init() }.st_mode & libc::S_IFMT,
        libc::S_IFIFO | libc::S_IFSOCK
    ) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    nonblock(pipe.as_fd())?;
    let end = Instant::now() + DEADLINE;
    while !bytes.is_empty() {
        ready(fd, libc::POLLOUT, end)?;
        match pipe.write(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
/// Only Files launched by the compositor talks to its clipboard. No ambient
/// host socket: the connected Wayland peer must also be this child's parent.
pub(super) fn nested_parent(conn: &Connection, menu: bool) -> bool {
    if !menu {
        return false;
    }
    let mut cred = std::mem::MaybeUninit::<libc::ucred>::uninit();
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: SO_PEERCRED initializes exactly one ucred on a Linux Unix socket.
    unsafe {
        libc::getsockopt(
            conn.as_fd().as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            cred.as_mut_ptr().cast(),
            &mut len,
        ) == 0
            && len as usize == std::mem::size_of::<libc::ucred>()
            && cred.assume_init().pid == libc::getppid()
    }
}

type Records = (Directory, Vec<Source>);
struct Pending {
    epoch: u64,
    selection: u64,
    destination: Directory,
    wake: UnixStream,
    result: mpsc::Receiver<Option<Records>>,
}
struct Owner {
    marker: String,
    source: CopyPasteSource,
    uris: Arc<Vec<u8>>,
    gnome: Arc<Vec<u8>>,
}
pub(super) struct Session {
    nested: bool,
    next_marker: u64,
    marker_seed: std::hash::RandomState,
    pub manager: Option<DataDeviceManagerState>,
    pub device: Option<DataDevice>,
    qh: QueueHandle<App>,
    owner: Option<Owner>,
    pub serial: Option<u32>,
    revision: u64,
    pending: Option<Pending>,
    writers: Arc<AtomicUsize>,
    readers: Arc<AtomicUsize>,
}
struct Slot(Arc<AtomicUsize>);
impl Slot {
    fn acquire(count: &Arc<AtomicUsize>, limit: usize) -> Option<Self> {
        let mut n = count.load(Ordering::Acquire);
        loop {
            if n >= limit {
                return None;
            }
            match count.compare_exchange_weak(n, n + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => break,
                Err(actual) => n = actual,
            }
        }
        Some(Self(count.clone()))
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}
impl Session {
    pub(super) fn pending_read(&self) -> bool { self.pending.is_some() }

    pub fn new(
        nested: bool,
        manager: Option<DataDeviceManagerState>,
        qh: QueueHandle<App>,
    ) -> Self {
        Self {
            nested,
            next_marker: 0,
            marker_seed: std::hash::RandomState::new(),
            manager,
            qh,
            device: None,
            owner: None,
            serial: None,
            revision: 0,
            pending: None,
            writers: Arc::new(AtomicUsize::new(0)),
            readers: Arc::new(AtomicUsize::new(0)),
        }
    }
    fn mime(&self) -> Option<&'static str> {
        self.device
            .as_ref()?
            .data()
            .selection_offer()?
            .with_mime_types(|offers| {
                [URI, GNOME]
                    .into_iter()
                    .find(|m| offers.iter().any(|s| s == m))
            })
    }
    /// Wayland returns an anonymous offer to the focused client, not its source
    /// object. Require *both* our live source (cancelled on replacement) and a
    /// match in the server-issued current offer. The public MIME tag by itself
    /// grants no authority and is never used to identify an external sender.
    fn owns_selection(&self) -> bool {
        let Some(owner) = self.owner.as_ref() else {
            return false;
        };
        self.device
            .as_ref()
            .and_then(|d| d.data().selection_offer())
            .is_some_and(|offer| offer.with_mime_types(|m| m.iter().any(|v| v == &owner.marker)))
    }
    pub(super) fn local_permitted(&self) -> bool {
        !self.nested || self.owns_selection()
    }
    pub fn has_offer(&self) -> bool {
        self.owner.is_none() && self.mime().is_some()
    }
    pub fn fd(&self) -> RawFd {
        self.pending.as_ref().map_or(-1, |p| p.wake.as_raw_fd())
    }
    pub fn lose_seat(&mut self) {
        self.device = None;
        self.owner = None;
        self.serial = None;
        self.pending = None;
    }
    fn publish(&mut self, clips: &FilesClipboard, cut: bool) -> bool {
        let (Some(manager), Some(device), Some(serial)) =
            (&self.manager, &self.device, self.serial)
        else {
            return false;
        };
        let paths = match clips {
            FilesClipboard::Single(e) => e.directory.clipboard_path(&e.source).map(|v| vec![v]),
            FilesClipboard::Batch(b) => b
                .sources
                .iter()
                .map(|s| b.directory.clipboard_path(s))
                .collect(),
        };
        let Some((plain, gnome)) = paths.and_then(|p| uris(p.into_iter(), cut)) else {
            return false;
        };
        use std::hash::BuildHasher;
        let Some(sequence) = self.next_marker.checked_add(1) else {
            return false;
        };
        self.next_marker = sequence;
        let marker = format!(
            "application/x-veyra-file-offer-{:016x}",
            self.marker_seed.hash_one(sequence)
        );
        let source = manager.create_copy_paste_source(&self.qh, [URI, GNOME, marker.as_str()]);
        source.set_selection(device, serial);
        self.pending = None;
        self.owner = Some(Owner {
            marker,
            source,
            uris: Arc::new(plain),
            gnome: Arc::new(gnome),
        });
        true
    }
    fn request(&mut self, epoch: u64, destination: Directory, root: &Path) -> bool {
        if self.pending.is_some() {
            return false;
        }
        let Some(slot) = Slot::acquire(&self.readers, 1) else {
            return false;
        };
        let Some(mime) = self.mime() else {
            return false;
        };
        let Some(offer) = self
            .device
            .as_ref()
            .and_then(|d| d.data().selection_offer())
        else {
            return false;
        };
        let Ok(pipe) = offer.receive(mime.into()) else {
            return false;
        };
        let Ok((wake, mut signal)) = UnixStream::pair() else {
            return false;
        };
        let (tx, rx) = mpsc::sync_channel(1);
        let root = root.to_path_buf();
        if thread::Builder::new()
            .name("veyra-file-offer".into())
            .spawn(move || {
                let _slot = slot;
                let result = read_offer(pipe)
                    .ok()
                    .and_then(|v| parse(mime, &v))
                    .and_then(|paths| file_operations::clipboard_sources(&root, &paths).ok());
                let _ = tx.send(result);
                let _ = signal.write(&[1]);
            })
            .is_err()
        {
            return false;
        }
        self.pending = Some(Pending {
            epoch,
            selection: self.revision,
            destination,
            wake,
            result: rx,
        });
        true
    }
}

impl App {
    pub(super) fn clear_owned_file_offer(&mut self) {
        // Only a completed local move can explicitly clear our seat selection.
        // A cancellation callback must never clear the incoming owner's offer.
        if self.focused
            && self.system_clip.owns_selection()
            && let (Some(device), Some(serial)) =
                (&self.system_clip.device, self.system_clip.serial)
        {
            device.unset_selection(serial);
        }
        self.system_clip.owner = None;
        self.local_cut = false;
        self.cross_clipboard = None;
    }
    /// A completed subset of our own local move may leave a remainder. Do not
    /// take another owner's selection or publish from an unfocused surface.
    pub(super) fn refresh_remaining_file_offer(&mut self) {
        self.cross_clipboard = None;
        if !self.system_clip.nested {
            return;
        }
        let kept = self.focused
            && self.system_clip.serial.is_some()
            && self.system_clip.owns_selection()
            && self
                .clipboard
                .as_ref()
                .is_some_and(|c| self.system_clip.publish(c, self.local_cut));
        if !kept {
            // Keep the unprocessed files on disk, but never resurrect their
            // old selection. Another owner may now hold text or nothing.
            self.system_clip.owner = None;
            self.local_cut = false;
            self.clipboard = None;
            self.cross_clipboard = None;
            if self.trace {
                println!(
                    "files system-clipboard remainder=discarded focused={} serial={}",
                    self.focused,
                    self.system_clip.serial.is_some()
                );
            }
        }
    }
    pub(super) fn finish_clipboard_read(&mut self) {
        let Some(p) = &self.system_clip.pending else {
            return;
        };
        let result = match p.result.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => None,
        };
        let p = self.system_clip.pending.take().expect("pending clipboard");

        if !self.focused
            || self.menu_context_epoch != p.epoch
            || self.system_clip.revision != p.selection
            || self.browser.operation_dir.as_ref() != Some(&p.destination)
            || self.copy_group.is_some()
            || self.mutation_pending.is_some()
            || self.browser.in_trash()
        {
            return;
        }
        let Some((dir, mut sources)) = result else {
            self.set_mutation_notice("clipboard-refused", "Не удалось вставить эти файлы", true);
            return;
        };
        let clip = if sources.len() == 1 {
            FilesClipboard::Single(ClipboardEntry {
                directory: dir,
                source: sources.pop().unwrap(),
                generation: self.clipboard_generation,
            })
        } else {
            FilesClipboard::Batch(BatchClipboard {
                directory: dir,
                sources,
            })
        };
        // Use normal no-overwrite, conflict and identity checks; never interpret another client's cut hint as permission to rename/delete.
        let previous = self.clipboard.replace(clip);
        self.transfer_entry(false);
        self.clipboard = previous;
        if self.trace {
            println!("files system-clipboard imported=copy");
        }
    }
    pub(super) fn paste_intent(&mut self, moving: bool) {
        if self.try_cross_copy(moving) { return; }
        if self.system_clip.has_offer() {
            if moving
                || !self.focused
                || self.selection_is_multiple()
                || self.browser.in_trash()
                || self.copy_group.is_some()
                || self.mutation_pending.is_some()
            {
                return;
            }
            if let (Some(dst), Some(root)) =
                (self.browser.operation_dir.clone(), self.browser.root_path())
            {
                if !self.system_clip.request(self.menu_context_epoch, dst, root) {
                    self.set_mutation_notice("clipboard-refused", "Вставка недоступна", true);
                }
            }
        } else if self.focused && self.system_clip.local_permitted() {
            self.transfer_entry(moving || self.local_cut);
        }
    }
    pub(super) fn publish_files(&mut self, clip: FilesClipboard, cut: bool) -> bool {
        let shared = self.system_clip.nested;
        if shared && !self.system_clip.publish(&clip, cut) {
            // A failed new offer never clobbers the previous local or shared selection.
            self.set_mutation_notice("clipboard-refused", "Системный буфер недоступен", true);
            return false;
        }
        self.local_cut = cut;
        self.remember_cross_clipboard(&clip, cut);
        self.clipboard = Some(clip);
        if shared && self.trace {
            println!(
                "files system-clipboard published={}",
                if cut { "cut" } else { "copy" }
            );
        }
        true
    }
}

impl DataDeviceHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        device: &WlDataDevice,
        x: f64,
        y: f64,
        _: &WlSurface,
    ) {
        self.wayland_drag_motion(device,x,y);
    }
    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, device: &WlDataDevice, x: f64, y: f64) {self.wayland_drag_motion(device,x,y);}
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {self.wayland_drag_leave();}
    fn drop_performed(&mut self, _: &Connection, _: &QueueHandle<Self>, device: &WlDataDevice) {self.wayland_drag_drop(device);}
    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, dev: &WlDataDevice) {
        if self
            .system_clip
            .device
            .as_ref()
            .is_some_and(|d| d.inner() == dev)
        {
            self.system_clip.revision = self.system_clip.revision.wrapping_add(1);
            self.dirty = true;
        }
    }
}
impl DataOfferHandler for App {
    fn source_actions(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        offer: &mut DragOffer,
        _: DndAction,
    ) {self.update_cross_offer(offer,(offer.x,offer.y));}
    fn selected_action(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }
}
impl DataSourceHandler for App {
    fn accept_mime(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlDataSource,
        _: Option<String>,
    ) {
    }
    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        source: &WlDataSource,
        mime: String,
        fd: WritePipe,
    ) {
        let Some(fd)=self.protocol_source_send(source,&mime,fd)else{return;};
        let Some(owner) = self
            .system_clip
            .owner
            .as_ref()
            .filter(|o| o.source.inner() == source)
        else {
            return;
        };
        let bytes = match mime.as_str() {
            URI => owner.uris.clone(),
            GNOME => owner.gnome.clone(),
            _ => return,
        };
        let Some(slot) = Slot::acquire(&self.system_clip.writers, 2) else {
            return;
        };
        let _ = thread::Builder::new()
            .name("veyra-file-send".into())
            .spawn(move || {
                let _slot = slot;
                let _ = write_offer(fd, &bytes);
            });
    }
    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {
        self.protocol_source_finished(source,false);
        if self
            .system_clip
            .owner
            .as_ref()
            .is_some_and(|o| o.source.inner() == source)
        {
            self.system_clip.owner = None;
            self.local_cut = false;
            self.clipboard = None;
            self.cross_clipboard = None;
            self.dirty = true;
            if self.trace {
                println!("files system-clipboard owner=cancelled");
            }
        }
    }
    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {self.protocol_source_dropped(source);}
    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {self.protocol_source_finished(source,true);}
    fn action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource, _: DndAction) {}
}
smithay_client_toolkit::delegate_data_device!(App);

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn two_mimes_roundtrip_raw_filename_bytes_without_interpreting_cut() {
        let a = PathBuf::from(OsString::from_vec(b"/fixture/sp ace%#?\xff\n".to_vec()));
        let b = PathBuf::from("/fixture/Кириллица");
        for cut in [false, true] {
            let (plain, g) = uris([a.clone(), b.clone()].into_iter(), cut).unwrap();
            assert!(plain.ends_with(b"\r\n"));
            assert_eq!(parse(URI, &plain), Some(vec![a.clone(), b.clone()]));
            assert_eq!(parse(GNOME, &g), parse(URI, &plain));
        }
        assert_eq!(
            parse(URI, b"#comment\r\nfile://localhost/a\n"),
            Some(vec![PathBuf::from("/a")])
        );
    }
    #[test]
    fn reject_remote_relative_ambiguous_giant_and_mixed_offers() {
        for value in [
            "https://example.org/f",
            "file://other/abc",
            "file:relative",
            "file:///a/../b",
            "file:///a/%2E",
            "file:///a/%2Fabc",
            "file:///a/%00",
            "file:///a%",
            "file:///a?b",
            "file:///a#b",
            "file:////remote/x",
            "file:///ok\nfile://other/no",
        ] {
            assert!(parse(URI, value.as_bytes()).is_none(), "{value}");
        }
        assert!(parse(URI, &vec![b'a'; LIMIT + 1]).is_none());
        assert!(parse(URI, "file:///a\n".repeat(65).as_bytes()).is_none());
    }
    #[test]
    fn external_sources_scoped_revalidated_and_no_symlink_or_special() {
        use std::{fs, os::unix::fs::symlink};
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        let a = root.join("a");
        fs::write(&a, b"a").unwrap();
        let outside = temp.path().join("other");
        fs::write(&outside, b"o").unwrap();
        let link = root.join("link");
        symlink(&outside, &link).unwrap();
        assert!(file_operations::clipboard_sources(&root, std::slice::from_ref(&a)).is_ok());
        assert!(file_operations::clipboard_sources(&root, &[a.clone(), a]).is_err());
        assert!(file_operations::clipboard_sources(&root, &[link]).is_err());
        assert!(file_operations::clipboard_sources(&root, &[outside]).is_err());
    }
}
