//! In-memory, visible-item-only image, PDF and video thumbnails. Decode happens on one
//! bounded worker, never on the frame/render path. Requests are keyed by
//! the Files listing's exact observed Directory + Source (not display text)
//! and the physical icon box. No disk cache or file contents in telemetry.
#[path = "media_thumbnail.rs"]
pub(super) mod media;

use crate::{
    file_operations::{Directory, Source, read_thumbnail_bytes, verify_thumbnail_source},
    preview::{IMAGE_CAP, decode_preview_image, supported_preview_image},
};
use std::{
    collections::VecDeque,
    io::{self, Read, Write},
    os::fd::{AsRawFd, RawFd},
    os::unix::net::UnixStream,
    sync::{Arc, Condvar, Mutex},
};
use tiny_skia::Pixmap;

const MAX_SIDE: u32 = 256;
const MAX_VISIBLE: usize = 32;
const MAX_CACHE: usize = 64;
const CACHE_BYTES: usize = 4 * 1024 * 1024;
// Reserving the full destination box for each visible request bounds the
// result mailbox independently of aspect ratio, hence cache + mailbox
// contain at most 8 MiB of resized pixels. One source decode in flight:
// up to 8 MiB/2048² on the PNG/JPEG path; optional media has its own
// fd, bounded process, cancellation and RSS-independent address-space limit.
const VISIBLE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Request {
    directory: Directory,
    source: Source,
    width: u32,
    height: u32,
}

impl Request {
    /// Width and height are actual physical icon-box pixels (not logical
    /// size). An unsupported or unobserved/special/oversize file has no
    /// request and uses the ordinary truthful file-type icon.
    pub fn new(directory: &Directory, source: &Source, width: u32, height: u32) -> Option<Self> {
        (source.can_copy_file()
            && (if supported_preview_image(source.key()) {
                source.size() <= IMAGE_CAP as u64
            } else {
                media::Kind::from_name(source.key())
                    .is_some_and(|kind| source.size() > 0 && source.size() <= kind.byte_cap())
            })
            && (1..=MAX_SIDE).contains(&width)
            && (1..=MAX_SIDE).contains(&height))
        .then(|| Self {
            directory: directory.clone(),
            source: source.clone(),
            width,
            height,
        })
    }

    fn reserved_bytes(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }
}

struct Completion {
    generation: u64,
    request: Request,
    image: Option<Pixmap>,
}

#[derive(Default)]
struct Mail {
    generation: u64,
    jobs: VecDeque<Request>,
    results: VecDeque<Completion>,
    stop: bool,
}

struct Cached {
    request: Request,
    // Negative result is kept as a fingerprint-specific fallback; corrupt
    // or unsupported images are not retried on every render.
    image: Option<Pixmap>,
}

impl Cached {
    fn bytes(&self) -> usize {
        self.image.as_ref().map_or(0, |image| image.data().len())
    }
}

pub struct Worker {
    shared: Arc<(Mutex<Mail>, Condvar)>,
    door: UnixStream,
    cancel: UnixStream,
    generation: u64,
    visible: Vec<Request>,
    // Old observed keys can be reused after scrolling back; a changed
    // Directory/Source/physical size cannot match an old cached object.
    cache: VecDeque<Cached>,
    cache_bytes: usize,
}

impl Worker {
    pub fn start() -> io::Result<Self> {
        Self::start_decoder(|request, cancel| load_inner(request, Some(cancel)))
    }

    #[cfg(test)]
    fn start_with(
        decode: impl Fn(&Request) -> Option<Pixmap> + Send + 'static,
    ) -> io::Result<Self> {
        Self::start_decoder(move |request, _| decode(request))
    }

    fn start_decoder(
        decode: impl Fn(&Request, RawFd) -> Option<Pixmap> + Send + 'static,
    ) -> io::Result<Self> {
        let (cancel, mut cancellation) = UnixStream::pair()?;
        cancel.set_nonblocking(true)?;
        cancellation.set_nonblocking(true)?;
        let (door, mut bell) = UnixStream::pair()?;
        door.set_nonblocking(true)?;
        bell.set_nonblocking(true)?;
        let shared = Arc::new((Mutex::new(Mail::default()), Condvar::new()));
        let remote = shared.clone();
        std::thread::Builder::new()
            .name("veyra-thumbnails".into())
            .spawn(move || {
                let (mutex, notify) = &*remote;
                loop {
                    let (generation, request) = {
                        let mut mail = mutex.lock().unwrap();
                        while !mail.stop && mail.jobs.is_empty() {
                            // No idle timer, filesystem scan or polling.
                            mail = notify.wait(mail).unwrap();
                        }
                        if mail.stop {
                            break;
                        }
                        // Drain old change notifications while the same mutex
                        // excludes a new generation. A change after unlocking
                        // interrupts the running media helper, even on shutdown.
                        let mut buf = [0; 128];
                        while cancellation.read(&mut buf).is_ok_and(|n| n > 0) {}
                        let generation = mail.generation;
                        let request = mail.jobs.pop_front().unwrap();
                        (generation, request)
                    };

                    let image = decode(&request, cancellation.as_raw_fd()).filter(|image| {
                        image.width() <= request.width && image.height() <= request.height
                    });
                    let mut mail = mutex.lock().unwrap();
                    if mail.stop {
                        break;
                    }
                    if generation != mail.generation {
                        // Scrolled away, changed directory/size, or changed
                        // fingerprint while decode was in flight.
                        continue;
                    }
                    // Each current-generation request is queued at most once.
                    // The visible reservation already bounds all these results.
                    mail.results.push_back(Completion {
                        generation,
                        request,
                        image,
                    });
                    // A full nonblocking socket already has a pending wake.
                    let _ = bell.write(&[1]);
                }
            })?;
        Ok(Self {
            shared,
            door,
            cancel,
            generation: 0,
            visible: Vec::new(),
            cache: VecDeque::new(),
            cache_bytes: 0,
        })
    }

    pub fn fd(&self) -> RawFd {
        self.door.as_raw_fd()
    }

    /// Replace the actual visible icon set. Caller provides only intersecting
    /// rendered items, in stable layout order. The worker additionally
    /// enforces a count and pixel-byte budget and de-duplicates exact keys.
    /// Repeated identical frames do not change generation, wake the worker,
    /// enqueue I/O, or reset completed/failed results.
    pub fn set_visible(&mut self, requests: Vec<Request>) -> bool {
        let mut visible = Vec::with_capacity(MAX_VISIBLE);
        let mut reserved = 0usize;
        for request in requests {
            if visible.len() == MAX_VISIBLE {
                break;
            }
            let bytes = request.reserved_bytes();
            if visible.contains(&request) || reserved + bytes > VISIBLE_BYTES {
                continue;
            }
            reserved += bytes;
            visible.push(request);
        }
        if self.visible == visible {
            return false;
        }
        self.visible = visible;
        self.generation = self.generation.wrapping_add(1);

        // Bring reused entries to the back (most recent). No per-frame I/O
        // or decoding just to refresh recency.
        let mut jobs = VecDeque::new();
        for request in &self.visible {
            if let Some(index) = self
                .cache
                .iter()
                .position(|cached| cached.request == *request)
            {
                let cached = self.cache.remove(index).unwrap();
                self.cache.push_back(cached);
            } else {
                jobs.push_back(request.clone());
            }
        }
        let (mutex, notify) = &*self.shared;
        let mut mail = mutex.lock().unwrap();
        mail.generation = self.generation;
        mail.jobs = jobs;
        mail.results.clear();
        let _ = self.cancel.write(&[1]);
        notify.notify_one();
        true
    }

    pub fn requested_count(&self) -> usize {
        self.visible.len()
    }

    pub fn ready_count(&self) -> usize {
        self.visible
            .iter()
            .filter(|request| self.image(request).is_some())
            .count()
    }

    pub fn image(&self, request: &Request) -> Option<&Pixmap> {
        if !self.visible.contains(request) {
            return None;
        }
        self.cache
            .iter()
            .find(|cached| cached.request == *request)
            .and_then(|cached| cached.image.as_ref())
    }

    /// Handle a readability event. Only a completion for the current visible
    /// generation and exact request can update the cache. Return true when a
    /// visible real thumbnail was added; failed decode keeps fallback with no
    /// unnecessary redraw. This function never reads image files.
    pub fn take(&mut self) -> bool {
        let mut buf = [0; 64];
        while self.door.read(&mut buf).is_ok_and(|n| n > 0) {}
        let results = {
            let mut mail = self.shared.0.lock().unwrap();
            std::mem::take(&mut mail.results)
        };
        let mut changed = false;
        for result in results {
            if result.generation != self.generation || !self.visible.contains(&result.request) {
                continue;
            }
            let image_present = result.image.is_some();
            let cached = Cached {
                request: result.request,
                image: result.image,
            };
            if self.remember(cached) {
                changed |= image_present;
            }
        }
        changed
    }

    fn remember(&mut self, cached: Cached) -> bool {
        let bytes = cached.bytes();
        if bytes > CACHE_BYTES {
            return false;
        }
        if let Some(index) = self
            .cache
            .iter()
            .position(|old| old.request == cached.request)
        {
            let old = self.cache.remove(index).unwrap();
            self.cache_bytes -= old.bytes();
        }
        // Keep current visible results pinned. Together they fit because we
        // reserved their full box sizes and bounded their count in set_visible.
        while self.cache.len() >= MAX_CACHE || self.cache_bytes + bytes > CACHE_BYTES {
            let Some(index) = self
                .cache
                .iter()
                .position(|old| !self.visible.contains(&old.request))
            else {
                return false;
            };
            let old = self.cache.remove(index).unwrap();
            self.cache_bytes -= old.bytes();
        }
        self.cache_bytes += bytes;
        self.cache.push_back(cached);
        true
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let mut mail = self.shared.0.lock().unwrap();
        mail.stop = true;
        mail.jobs.clear();
        mail.results.clear();
        let _ = self.cancel.write(&[1]);
        self.shared.1.notify_one();
    }
}

#[cfg(test)]
fn load(request: &Request) -> Option<Pixmap> {
    load_inner(request, None)
}

fn load_inner(request: &Request, cancel: Option<RawFd>) -> Option<Pixmap> {
    let thumbnail = if let Some(kind) = media::Kind::from_name(request.source.key()) {
        let file = crate::file_operations::open_thumbnail_input(
            &request.directory,
            &request.source,
            kind.byte_cap(),
        )
        .ok()?;
        let image = media::render(kind, file, request.width, request.height, cancel)?;
        if image.width() <= request.width && image.height() <= request.height {
            image
        } else {
            fit(&image, request.width, request.height)?
        }
    } else {
        let data = read_thumbnail_bytes(&request.directory, &request.source, IMAGE_CAP).ok()?;
        let image = decode_preview_image(request.source.key(), &data)?;
        drop(data);
        fit(&image, request.width, request.height)?
    };
    if thumbnail.data().chunks_exact(4).all(|pixel| pixel[3] == 0) {
        // Preserve real transparency, but a fully transparent thumbnail
        // would make the actual visible file icon disappear.
        return None;
    }
    // A replaced/renamed or modified source cannot publish a thumbnail
    // after the bounded decode. Revalidation reads metadata, not pixels.
    verify_thumbnail_source(&request.directory, &request.source).ok()?;
    Some(thumbnail)
}

/// Exact aspect-fit in a physical box, with area-filtered premultiplied RGBA.
/// Integer overlap weights preserve thin edges and transparency even when
/// downsampling a 2048-pixel source to a small native icon. Only the output
/// pixmap is allocated; no second full-sized pixel buffer.
fn fit(source: &Pixmap, max_w: u32, max_h: u32) -> Option<Pixmap> {
    let sw = source.width();
    let sh = source.height();
    let (w, h) = if max_w * sh <= max_h * sw {
        (max_w, ((max_w * sh + sw / 2) / sw).clamp(1, max_h))
    } else {
        (((max_h * sw + sh / 2) / sh).clamp(1, max_w), max_h)
    };
    let mut target = Pixmap::new(w, h)?;
    // Source-space coordinates are integer numerators divided by target
    // width/height. Each output pixel covers exactly sw*sh weight units.
    let total = u64::from(sw) * u64::from(sh);
    let input = source.data();
    let dst = target.data_mut();
    for y in 0..h {
        let top = y * sh;
        let bottom = (y + 1) * sh;
        for x in 0..w {
            let left = x * sw;
            let right = (x + 1) * sw;
            let mut sums = [0u64; 4];
            for sy in top / h..bottom.div_ceil(h) {
                let wy = (bottom.min((sy + 1) * h) - top.max(sy * h)) as u64;
                for sx in left / w..right.div_ceil(w) {
                    let wx = (right.min((sx + 1) * w) - left.max(sx * w)) as u64;
                    let weight = wx * wy;
                    let off = ((sy * sw + sx) * 4) as usize;
                    for channel in 0..4 {
                        sums[channel] += u64::from(input[off + channel]) * weight;
                    }
                }
            }
            let off = ((y * w + x) * 4) as usize;
            for channel in 0..4 {
                dst[off + channel] = ((sums[channel] + total / 2) / total) as u8;
            }
        }
    }
    Some(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        ffi::{CString, OsStr},
        fs,
        os::unix::ffi::OsStrExt,
        path::Path,
        sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc,
        },
        time::{Duration, Instant},
    };

    // Real 8×4 RGB JPEG of an orange rectangle, encoded once as fixture.
    // The test suite needs no external encoder or system image viewer.
    const JPEG: &[u8] = &[
        0xff, 0xd8, 0xff, 0xfe, 0x00, 0x10, 0x4c, 0x61, 0x76, 0x63, 0x36, 0x33, 0x2e, 0x32, 0x34,
        0x2e, 0x31, 0x30, 0x30, 0x00, 0xff, 0xdb, 0x00, 0x43, 0x00, 0x08, 0x04, 0x04, 0x04, 0x04,
        0x04, 0x05, 0x05, 0x05, 0x05, 0x05, 0x05, 0x06, 0x06, 0x06, 0x06, 0x06, 0x06, 0x06, 0x06,
        0x06, 0x06, 0x06, 0x06, 0x06, 0x07, 0x07, 0x07, 0x08, 0x08, 0x08, 0x07, 0x07, 0x07, 0x06,
        0x06, 0x07, 0x07, 0x08, 0x08, 0x08, 0x08, 0x09, 0x09, 0x09, 0x08, 0x08, 0x08, 0x08, 0x09,
        0x09, 0x0a, 0x0a, 0x0a, 0x0c, 0x0c, 0x0b, 0x0b, 0x0e, 0x0e, 0x0e, 0x11, 0x11, 0x14, 0xff,
        0xc4, 0x00, 0x4d, 0x00, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x05, 0x01, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x07, 0x10, 0x01, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x11, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0xff, 0xc0, 0x00, 0x11, 0x08, 0x00, 0x04, 0x00, 0x08, 0x03, 0x01, 0x12,
        0x00, 0x02, 0x12, 0x00, 0x03, 0x12, 0x00, 0xff, 0xda, 0x00, 0x0c, 0x03, 0x01, 0x00, 0x02,
        0x11, 0x03, 0x11, 0x00, 0x3f, 0x00, 0x8c, 0x25, 0x06, 0x98, 0x3f, 0xff, 0xd9,
    ];

    fn file_request(
        directory: &Directory,
        path: &Path,
        name: &str,
        w: u32,
        h: u32,
    ) -> Option<Request> {
        let meta = fs::symlink_metadata(path.join(name)).unwrap();
        let source = Source::in_directory(directory, name.into(), &meta).ok()?;
        Request::new(directory, &source, w, h)
    }

    fn save_png(path: &Path, w: u32, h: u32, transparent: bool) {
        let mut pix = Pixmap::new(w, h).unwrap();
        if !transparent {
            for (i, p) in pix.data_mut().chunks_exact_mut(4).enumerate() {
                // Already premultiplied; this tests that the worker never
                // invents an opaque background or destroys transparent edges.
                let left = i % (w as usize) < (w / 2) as usize;
                p.copy_from_slice(if left {
                    &[120, 12, 0, 128]
                } else {
                    &[0, 32, 236, 255]
                });
            }
        }
        fs::write(path, pix.encode_png().unwrap()).unwrap();
    }

    fn fixture_set(n: usize) -> (tempfile::TempDir, Directory, Vec<String>) {
        let temp = tempfile::tempdir().unwrap();
        let dir = Directory::inspect(temp.path().into(), vec![]).unwrap();
        let names = (0..n)
            .map(|i| {
                let name = format!("fixture-{i}.png");
                save_png(&temp.path().join(&name), 8, 4, false);
                name
            })
            .collect();
        (temp, dir, names)
    }

    fn readiness(worker: &Worker, timeout_ms: i32) -> bool {
        let mut poll = libc::pollfd {
            fd: worker.fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one owned, initialized pollfd; no file data is read here.
        let result = unsafe { libc::poll(&mut poll, 1, timeout_ms) };
        result > 0 && poll.revents & libc::POLLIN != 0
    }

    fn wait_cached(worker: &mut Worker, expected: usize) {
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            if readiness(worker, 50) {
                worker.take();
            }
            let done = worker
                .visible
                .iter()
                .filter(|request| worker.cache.iter().any(|c| &c.request == *request))
                .count();
            if done == expected {
                break;
            }
            assert!(Instant::now() < deadline, "thumbnail worker timed out");
        }
        worker.take();
    }

    #[test]
    fn actual_png_and_jpeg_preserve_aspect_alpha_and_native_scale() {
        let temp = tempfile::tempdir().unwrap();
        let dir = Directory::inspect(temp.path().into(), vec![]).unwrap();
        save_png(&temp.path().join("wide.PNG"), 64, 32, false);
        save_png(&temp.path().join("tall.png"), 32, 64, false);
        fs::write(temp.path().join("wide.jpeg"), JPEG).unwrap();
        for (name, dimensions) in [
            ("wide.PNG", (64, 32)),
            ("tall.png", (30, 60)),
            ("wide.jpeg", (64, 32)),
        ] {
            let req = file_request(&dir, temp.path(), name, 64, 60).unwrap();
            let image = load(&req).expect("actual supported image");
            assert_eq!((image.width(), image.height()), dimensions);
            let left = &image.data()[0..4];
            assert!(left[0] > left[2]);
            if name == "wide.PNG" {
                assert_eq!(left[3], 128);
                assert_eq!(
                    &image.data()[(image.width() as usize - 1) * 4..image.width() as usize * 4],
                    &[0, 32, 236, 255]
                );
                let retina = file_request(&dir, temp.path(), name, 128, 120).unwrap();
                let image = load(&retina).unwrap();
                assert_eq!((image.width(), image.height()), (128, 64));
                assert_eq!(image.data()[3], 128);
            } else if name == "wide.jpeg" {
                assert_eq!(left[3], 255);
            }
            assert!(
                image
                    .data()
                    .chunks_exact(4)
                    .all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3])
            );
        }
        // A 2:1 downsample straddling alpha edges averages premultiplied RGB,
        // not independently averaged straight RGB (which produces halos).
        let mut px = Pixmap::new(2, 1).unwrap();
        px.data_mut()
            .copy_from_slice(&[100, 0, 0, 128, 0, 0, 200, 255]);
        let thumb = fit(&px, 1, 1).unwrap();
        assert_eq!(thumb.data(), &[50, 0, 100, 192]);
    }

    #[test]
    fn corrupt_unsupported_oversize_and_empty_alpha_fall_back() {
        let temp = tempfile::tempdir().unwrap();
        let dir = Directory::inspect(temp.path().into(), vec![]).unwrap();
        for name in ["broken.png", "broken.jpg", "not-an-image.pdf", "fake.svg"] {
            fs::write(temp.path().join(name), b"not image").unwrap();
        }
        for name in ["broken.png", "broken.jpg", "not-an-image.pdf"] {
            assert!(load(&file_request(&dir, temp.path(), name, 70, 60).unwrap()).is_none());
        }
        assert!(file_request(&dir, temp.path(), "fake.svg", 70, 60).is_none());
        save_png(&temp.path().join("invisible.png"), 16, 16, true);
        let request = file_request(&dir, temp.path(), "invisible.png", 64, 60).unwrap();
        assert!(load(&request).is_none());
        save_png(&temp.path().join("huge-dimension.png"), 2049, 1, false);
        assert!(
            load(&file_request(&dir, temp.path(), "huge-dimension.png", 64, 60).unwrap()).is_none()
        );
        let oversized = fs::File::create(temp.path().join("huge-bytes.png")).unwrap();
        oversized.set_len(IMAGE_CAP as u64 + 1).unwrap();
        assert!(file_request(&dir, temp.path(), "huge-bytes.png", 64, 60).is_none());
        assert!(file_request(&dir, temp.path(), "broken.png", 0, 60).is_none());
        assert!(file_request(&dir, temp.path(), "broken.png", 257, 60).is_none());
    }

    #[test]
    fn exact_listing_fingerprint_rejects_replacements_links_and_special_files() {
        let temp = tempfile::tempdir().unwrap();
        let sub = temp.path().join("shown");
        fs::create_dir(&sub).unwrap();
        save_png(&sub.join("shown.png"), 16, 8, false);
        save_png(&temp.path().join("other.png"), 8, 16, false);
        let dir = Directory::inspect(temp.path().into(), vec!["shown".into()]).unwrap();
        let original = file_request(&dir, &sub, "shown.png", 64, 60).unwrap();
        assert!(load(&original).is_some());
        fs::rename(sub.join("shown.png"), sub.join("old.png")).unwrap();
        fs::copy(temp.path().join("other.png"), sub.join("shown.png")).unwrap();
        assert!(load(&original).is_none());
        let replaced = file_request(&dir, &sub, "shown.png", 64, 60).unwrap();
        assert_ne!(replaced, original);
        assert_eq!(load(&replaced).unwrap().height(), 60);
        fs::remove_file(sub.join("shown.png")).unwrap();
        std::os::unix::fs::symlink(temp.path().join("other.png"), sub.join("shown.png")).unwrap();
        assert!(load(&replaced).is_none());
        assert!(file_request(&dir, &sub, "shown.png", 64, 60).is_none());
        fs::remove_file(sub.join("shown.png")).unwrap();
        let fifo = CString::new(sub.join("shown.png").as_os_str().as_bytes()).unwrap();
        // SAFETY: test-only fixture inside temporary directory.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert!(load(&replaced).is_none());
        assert!(file_request(&dir, &sub, "shown.png", 64, 60).is_none());
        fs::remove_file(sub.join("shown.png")).unwrap();
        save_png(&sub.join("shown.png"), 16, 8, false);
        let fresh = file_request(&dir, &sub, "shown.png", 64, 60).unwrap();
        fs::rename(&sub, temp.path().join("old_dir")).unwrap();
        fs::create_dir(&sub).unwrap();
        save_png(&sub.join("shown.png"), 16, 8, false);
        assert!(load(&fresh).is_none());
    }

    #[test]
    fn stale_generation_discards_inflight_result_and_idle_does_not_poll() {
        let (temp, dir, names) = fixture_set(2);
        let a = file_request(&dir, temp.path(), &names[0], 70, 60).unwrap();
        let b = file_request(&dir, temp.path(), &names[1], 70, 60).unwrap();
        let (start_send, start_recv) = mpsc::channel();
        let (release_send, release_recv) = mpsc::channel();
        let count = Arc::new(AtomicUsize::new(0));
        let worker_count = count.clone();
        let first = a.clone();
        let mut worker = Worker::start_with(move |request| {
            worker_count.fetch_add(1, Ordering::SeqCst);
            if request == &first {
                start_send.send(()).unwrap();
                release_recv.recv_timeout(Duration::from_secs(3)).unwrap();
            }
            Pixmap::new(2, 1)
        })
        .unwrap();
        assert!(worker.set_visible(vec![a.clone()]));
        start_recv.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(worker.set_visible(vec![b.clone()]));
        release_send.send(()).unwrap();
        wait_cached(&mut worker, 1);
        assert!(worker.image(&a).is_none());
        assert!(worker.cache.iter().all(|entry| entry.request != a));
        assert!(worker.image(&b).is_some());
        assert_eq!(count.load(Ordering::SeqCst), 2);
        assert!(!worker.set_visible(vec![b.clone()]));
        assert!(!readiness(&worker, 50));
        assert_eq!(count.load(Ordering::SeqCst), 2);
        assert!(worker.set_visible(vec![]));
        assert!(worker.image(&b).is_none());
        assert!(worker.set_visible(vec![b.clone()]));
        assert!(worker.image(&b).is_some(), "exact key cached on revisiting");
        assert!(!readiness(&worker, 50));
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn stale_process_is_reaped_on_scroll_and_drop_without_waiting_for_deadline() {
        use std::{os::unix::process::CommandExt, process::Command};
        let (temp, dir, names) = fixture_set(2);
        let a = file_request(&dir, temp.path(), &names[0], 70, 60).unwrap();
        let b = file_request(&dir, temp.path(), &names[1], 70, 60).unwrap();
        let (started, start) = mpsc::channel();
        let (finished, stop) = mpsc::channel();
        let mut worker = Worker::start_decoder(move |_, cancel| {
            let mut child = Command::new("/usr/bin/sleep")
                .arg("10")
                .process_group(0)
                .spawn()
                .unwrap();
            started.send(()).unwrap();
            assert!(!media::finish(
                &mut child,
                Duration::from_secs(8),
                Some(cancel)
            ));
            assert!(child.try_wait().unwrap().is_some());
            finished.send(()).unwrap();
            None
        })
        .unwrap();
        worker.set_visible(vec![a]);
        start.recv_timeout(Duration::from_secs(2)).unwrap();
        worker.set_visible(vec![b]);
        stop.recv_timeout(Duration::from_secs(1))
            .expect("old helper reaped promptly on scroll");
        start.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(worker);
        stop.recv_timeout(Duration::from_secs(1))
            .expect("current helper reaped promptly on exit");
    }

    #[test]
    fn failures_are_cached_and_visible_budget_is_bounded() {
        let (temp, dir, names) = fixture_set(96);
        let count = Arc::new(AtomicUsize::new(0));
        let worker_count = count.clone();
        let mut worker = Worker::start_with(move |_request| {
            worker_count.fetch_add(1, Ordering::SeqCst);
            None
        })
        .unwrap();
        let requests: Vec<_> = names
            .iter()
            .map(|name| file_request(&dir, temp.path(), name, 48, 42).unwrap())
            .collect();
        for wave in requests.chunks(32) {
            assert!(worker.set_visible(wave.to_vec()));
            wait_cached(&mut worker, 32);
            assert_eq!(worker.requested_count(), 32);
            assert_eq!(worker.ready_count(), 0);
            assert!(worker.cache.len() <= MAX_CACHE);
            assert_eq!(worker.cache_bytes, 0);
        }
        assert_eq!(count.load(Ordering::SeqCst), 96);
        let last = requests.last().unwrap().clone();
        assert!(worker.set_visible(vec![last.clone(), last.clone()]));
        assert_eq!(worker.requested_count(), 1);
        assert!(worker.image(&last).is_none());
        assert!(
            !readiness(&worker, 50),
            "cached unchanged failure does not re-decode"
        );
        assert_eq!(count.load(Ordering::SeqCst), 96);

        // Full-box reservation also limits high-DPI visible work regardless
        // of the source image's actual aspect or decoder result size.
        let big: Vec<_> = names
            .iter()
            .map(|name| file_request(&dir, temp.path(), name, 256, 256).unwrap())
            .collect();
        assert!(worker.set_visible(big));
        assert_eq!(worker.requested_count(), 16);
        wait_cached(&mut worker, 16);
        assert_eq!(count.load(Ordering::SeqCst), 112);
        assert!(worker.cache.len() <= MAX_CACHE);
    }

    #[test]
    fn pixel_cache_byte_cap_evicts_only_nonvisible_and_keeps_current_results() {
        let (temp, dir, names) = fixture_set(48);
        let mut worker =
            Worker::start_with(|request| Pixmap::new(request.width, request.height)).unwrap();
        let requests: Vec<_> = names
            .iter()
            .map(|name| file_request(&dir, temp.path(), name, 256, 256).unwrap())
            .collect();
        for wave in requests.chunks(16) {
            assert!(worker.set_visible(wave.to_vec()));
            wait_cached(&mut worker, 16);
            assert_eq!(worker.cache_bytes, CACHE_BYTES);
            assert_eq!(worker.ready_count(), 16);
            assert!(worker.cache.len() <= MAX_CACHE);
            assert!(wave.iter().all(|request| worker.image(request).is_some()));
        }
        assert!(worker.image(&requests[0]).is_none());
        assert!(
            worker
                .cache
                .iter()
                .all(|cached| cached.request.source.key() != OsStr::new(&names[0]))
        );
    }
}
