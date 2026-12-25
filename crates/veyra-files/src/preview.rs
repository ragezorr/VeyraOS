pub(crate) use crate::thumbnails::media::{
    AUDIO_RATE, AUDIO_STRIDE, MAX_MOTION_FPS, PDF_MAX_PAGE, VIDEO_MAX_MS, VIDEO_STEP, VideoInfo,
};
use crate::{
    file_operations::{Directory, Source, open_thumbnail_input, verify_thumbnail_source},
    thumbnails::media::{self, Kind, PREVIEW_SIDE, segment_seconds},
};
use std::{
    ffi::{CString, OsString},
    fs::File,
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, net::UnixStream},
    },
    path::{Component, Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
};
pub enum PreviewContent {
    Loading,
    Image(tiny_skia::Pixmap),
    Pdf {
        image: tiny_skia::Pixmap,
        page: u32,
        has_next: bool,
    },
    Video {
        image: tiny_skia::Pixmap,
        second: u32,
        position_ms: u32,
        info: VideoInfo,
        has_next: bool,
        motion: Option<VideoMotion>,
    },
    Text(Vec<String>),
    Archive(crate::zip_archive::Listed),
    UnsupportedArchive,
    Metadata,
    Unavailable,
}
/// A checked bounded local video segment. Frame n is start_ms + n/fps.
/// PCM (if explicitly requested) is from the same observed source and time
/// interval, 48kHz stereo s16le; no decoder or audio access remains live.
pub struct VideoMotion {
    pub frames: Vec<tiny_skia::Pixmap>,
    pub start_ms: u32,
    pub next_ms: Option<u32>,
    pub fps: u32,
    pub pcm: Vec<u8>,
}
impl PreviewContent {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Loading => "loading",
            Self::Image(_) => "image",
            Self::Pdf { .. } => "pdf",
            Self::Video { .. } => "video",
            Self::Text(_) => "text",
            Self::Archive(_) => "archive",
            Self::UnsupportedArchive => "unsupported-zip",
            Self::Metadata => "metadata",
            Self::Unavailable => "unavailable",
        }
    }
}
pub(crate) const IMAGE_CAP: usize = 8 * 1024 * 1024;
const TEXT_CAP: usize = 16 * 1024;
type Observed = (Directory, Source);
struct Job {
    token: u64,
    root: PathBuf,
    path: Vec<OsString>,
    observed: Option<Observed>,
    storage: Option<(crate::storage::Volume, Vec<OsString>)>,
    position: Option<u32>,
    motion: bool,
    info: Option<VideoInfo>,
    audible: bool,
}
#[derive(Default)]
struct Mail {
    job: Option<Job>,
    result: Option<(u64, PreviewContent)>,
    revision: u64,
    stop: bool,
}
pub struct Worker {
    shared: Arc<(Mutex<Mail>, Condvar)>,
    door: UnixStream,
    cancel: UnixStream,
}
impl Worker {
    pub fn start() -> io::Result<Self> {
        let (door, mut bell) = UnixStream::pair()?;
        door.set_nonblocking(true)?;
        bell.set_nonblocking(true)?;
        let (cancel, mut cancelled) = UnixStream::pair()?;
        cancel.set_nonblocking(true)?;
        cancelled.set_nonblocking(true)?;
        let shared = Arc::new((Mutex::new(Mail::default()), Condvar::new()));
        let remote = shared.clone();
        std::thread::Builder::new()
            .name("veyra-quicklook".into())
            .spawn(move || {
                loop {
                    let (lock, signal) = &*remote;
                    let mut m = lock.lock().unwrap();
                    while m.job.is_none() && !m.stop {
                        m = signal.wait(m).unwrap();
                    }
                    if m.stop {
                        break;
                    }
                    let job = m.job.take().unwrap();
                    let revision = m.revision;
                    // Drain previous wakeups while holding the same lock used
                    // by request/cancel. Any subsequent byte signals a newer
                    // revision and immediately interrupts an external decoder.
                    let mut buf = [0u8; 64];
                    while cancelled.read(&mut buf).is_ok_and(|n| n > 0) {}
                    drop(m);
                    let result = if let Some((volume, parts)) = &job.storage {
                        job.observed.as_ref().map_or(PreviewContent::Unavailable, |(dir, src)| {
                            load_storage(volume, parts, dir, src)
                        })
                    } else if job.path.last().is_some_and(|p| {
                        Path::new(p)
                            .extension()
                            .is_some_and(|s| s.eq_ignore_ascii_case("zip"))
                    }) {
                        job.observed
                            .as_ref()
                            .and_then(|(directory, source)| {
                                crate::file_operations::read_thumbnail_bytes(
                                    directory,
                                    source,
                                    crate::zip_archive::INPUT_CAP,
                                )
                                .ok()
                            })
                            .and_then(|bytes| crate::zip_archive::Archive::parse(bytes).ok())
                            .map_or(PreviewContent::UnsupportedArchive, |a| {
                                PreviewContent::Archive(a.listing())
                            })
                    } else if let Some(kind) = job.path.last().and_then(|p| Kind::from_name(p)) {
                        job.observed
                            .as_ref()
                            .and_then(|(directory, source)| {
                                // A render may only use the exact observed
                                // raw name associated with this job.
                                if job.path.last().map(OsString::as_os_str) != Some(source.key()) {
                                    return None;
                                }
                                if job.motion {
                                    load_motion(
                                        directory,
                                        source,
                                        kind,
                                        job.position?,
                                        job.info.unwrap_or_default(),
                                        job.audible,
                                        Some(cancelled.as_raw_fd()),
                                    )
                                } else {
                                    load_media(
                                        directory,
                                        source,
                                        kind,
                                        job.position,
                                        job.info,
                                        Some(cancelled.as_raw_fd()),
                                    )
                                }
                            })
                            .unwrap_or(PreviewContent::Metadata)
                    } else {
                        load(&job.root, &job.path)
                    };
                    let mut m = lock.lock().unwrap();
                    if m.stop {
                        break;
                    }
                    // Cancelling without a subsequent request also invalidates
                    // a result that was in flight at the time of cancellation.
                    if m.revision == revision {
                        m.result = Some((job.token, result));
                        let _ = bell.write(&[1]);
                    }
                }
            })?;
        Ok(Self {
            shared,
            door,
            cancel,
        })
    }
    pub fn fd(&self) -> i32 {
        self.door.as_raw_fd()
    }
    pub fn request(
        &self,
        token: u64,
        root: PathBuf,
        path: Vec<OsString>,
        observed_source: Option<Observed>,
    ) {
        self.submit(Job {
            token,
            root,
            path,
            observed: observed_source,
            storage: None,
            position: None,
            motion: false,
            info: None,
            audible: false,
        });
    }
    pub fn request_storage(&self, token: u64, volume: crate::storage::Volume, parts: Vec<OsString>,
                           directory: Directory, source: Source) {
        self.submit(Job {
            token, root: PathBuf::new(), path: vec![source.key().to_os_string()],
            observed: Some((directory, source)), storage: Some((volume, parts)),
            position: None, motion: false, info: None, audible: false,
        });
    }
    pub fn request_media(&self, token: u64, directory: Directory, source: Source, position: u32) {
        // Accept only the observed source's exact filename. The standalone
        // media render path never resolves or opens a name supplied by UI.
        let path = vec![source.key().to_os_string()];
        self.submit(Job {
            token,
            root: PathBuf::new(),
            path,
            observed: Some((directory, source)),
            storage: None,
            position: Some(position),
            motion: false,
            info: None,
            audible: false,
        });
    }
    pub fn request_video_seek(
        &self,
        token: u64,
        directory: Directory,
        source: Source,
        position_ms: u32,
        info: VideoInfo,
    ) {
        self.request_video(token, directory, source, position_ms, info, false, false);
    }
    pub fn request_motion_at(
        &self,
        token: u64,
        directory: Directory,
        source: Source,
        position_ms: u32,
        info: VideoInfo,
        audible: bool,
    ) {
        self.request_video(token, directory, source, position_ms, info, true, audible);
    }
    fn request_video(
        &self,
        token: u64,
        directory: Directory,
        source: Source,
        position_ms: u32,
        info: VideoInfo,
        motion: bool,
        audible: bool,
    ) {
        let path = vec![source.key().to_os_string()];
        self.submit(Job {
            token,
            root: PathBuf::new(),
            path,
            observed: Some((directory, source)),
            storage: None,
            position: Some(position_ms),
            motion,
            info: Some(info),
            audible,
        });
    }
    fn wake_cancel(&self) {
        // Nonblocking. A full socket already has pending cancellation bytes.
        let _ = (&self.cancel).write(&[1]);
    }
    fn submit(&self, job: Job) {
        let mut m = self.shared.0.lock().unwrap();
        m.revision = m.revision.wrapping_add(1);
        m.job = Some(job);
        m.result = None;
        self.wake_cancel();
        self.shared.1.notify_one();
    }
    pub fn cancel_pending(&self) {
        let mut m = self.shared.0.lock().unwrap();
        m.revision = m.revision.wrapping_add(1);
        m.job = None;
        m.result = None;
        self.wake_cancel();
    }
    pub fn take(&mut self) -> Option<(u64, PreviewContent)> {
        let mut b = [0; 32];
        while self.door.read(&mut b).is_ok_and(|n| n > 0) {}
        self.shared.0.lock().unwrap().result.take()
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        let mut m = self.shared.0.lock().unwrap();
        m.stop = true;
        m.job = None;
        m.result = None;
        self.wake_cancel();
        self.shared.1.notify_one();
    }
}

fn load_media(
    directory: &Directory,
    source: &Source,
    kind: Kind,
    position: Option<u32>,
    info: Option<VideoInfo>,
    cancel: Option<i32>,
) -> Option<PreviewContent> {
    if Kind::from_name(source.key()) != Some(kind) {
        return None;
    }
    let input = open_thumbnail_input(directory, source, kind.byte_cap()).ok()?;
    if kind == Kind::Pdf {
        let page = position.unwrap_or(1);
        let image = media::render_position(kind, input, page, PREVIEW_SIDE, cancel)?;
        verify_thumbnail_source(directory, source).ok()?;
        let has_next = page < PDF_MAX_PAGE
            && open_thumbnail_input(directory, source, kind.byte_cap())
                .ok()
                .and_then(|file| media::render_position(kind, file, page + 1, 32, cancel))
                .is_some();
        verify_thumbnail_source(directory, source).ok()?;
        return Some(PreviewContent::Pdf {
            image,
            page,
            has_next,
        });
    }
    // Generic initial/legacy request is in seconds; explicit slider/motion
    // calls include the already-observed metadata and millisecond position.
    let position_ms = if info.is_some() {
        position.unwrap_or(0)
    } else {
        position.unwrap_or(0).checked_mul(1000)?
    };
    let image = media::render_video_position_ms(kind, input, position_ms, PREVIEW_SIDE, cancel)?;
    verify_thumbnail_source(directory, source).ok()?;
    let info = info.unwrap_or_else(|| {
        open_thumbnail_input(directory, source, kind.byte_cap())
            .ok()
            .and_then(|file| media::probe_video(kind, file, cancel))
            .unwrap_or_default()
    });
    let has_next = next_seek(directory, source, kind, position_ms, info, cancel);
    verify_thumbnail_source(directory, source).ok()?;
    Some(PreviewContent::Video {
        image,
        second: position_ms / 1000,
        position_ms,
        info,
        has_next,
        motion: None,
    })
}

fn next_seek(
    directory: &Directory,
    source: &Source,
    kind: Kind,
    position_ms: u32,
    info: VideoInfo,
    cancel: Option<i32>,
) -> bool {
    let Some(next) = position_ms
        .checked_add(VIDEO_STEP * 1000)
        .filter(|n| *n <= VIDEO_MAX_MS)
    else {
        return false;
    };
    if let Some(duration) = info.duration_ms {
        return next < duration;
    }
    open_thumbnail_input(directory, source, kind.byte_cap())
        .ok()
        .and_then(|file| media::render_video_position_ms(kind, file, next, 32, cancel))
        .is_some()
}

fn load_motion(
    directory: &Directory,
    source: &Source,
    kind: Kind,
    position_ms: u32,
    info: VideoInfo,
    audible: bool,
    cancel: Option<i32>,
) -> Option<PreviewContent> {
    if kind == Kind::Pdf
        || Kind::from_name(source.key()) != Some(kind)
        || position_ms > VIDEO_MAX_MS
    {
        return None;
    }
    let fps = info.fps.clamp(1, MAX_MOTION_FPS);
    let segment_ms = segment_seconds(fps) * 1000;
    let input = open_thumbnail_input(directory, source, kind.byte_cap()).ok()?;
    let frames = media::render_motion_at(kind, input, position_ms, fps, cancel)?;
    verify_thumbnail_source(directory, source).ok()?;
    let first = frames.first()?.clone();
    let expected = (fps * segment_seconds(fps)) as usize;
    let next_ms = if frames.len() == expected {
        position_ms
            .checked_add(segment_ms)
            .filter(|p| *p <= VIDEO_MAX_MS)
            .filter(|p| info.duration_ms.is_none_or(|duration| *p < duration))
            .filter(|p| {
                open_thumbnail_input(directory, source, kind.byte_cap())
                    .ok()
                    .and_then(|f| media::render_video_position_ms(kind, f, *p, 32, cancel))
                    .is_some()
            })
    } else {
        None
    };
    let has_next = next_seek(directory, source, kind, position_ms, info, cancel);
    // The decoder cannot access the host audio service. Only checked, sized
    // actual PCM from this same inode goes to presentation, if Play is audible.
    let audio_ms = ((frames.len() as u32) * 1000 / fps).min(segment_ms);
    let pcm = if audible && info.audio && audio_ms > 0 {
        open_thumbnail_input(directory, source, kind.byte_cap())
            .ok()
            .and_then(|f| media::render_audio(kind, f, position_ms, audio_ms, cancel))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    verify_thumbnail_source(directory, source).ok()?;
    Some(PreviewContent::Video {
        image: first,
        second: position_ms / 1000,
        position_ms,
        info,
        has_next,
        motion: Some(VideoMotion {
            frames,
            start_ms: position_ms,
            next_ms,
            fps,
            pcm,
        }),
    })
}

fn child(parent: &File, name: &std::ffi::OsStr, flags: i32) -> io::Result<File> {
    let name = CString::new(name.as_bytes())?;
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}
fn open(root: &Path, parts: &[OsString]) -> io::Result<File> {
    let bad = || io::Error::other("invalid preview path");
    if !root.is_absolute() {
        return Err(bad());
    }
    let mut dir = File::open("/")?;
    for part in root.components().skip(1) {
        let Component::Normal(name) = part else {
            return Err(bad());
        };
        dir = child(&dir, name, libc::O_RDONLY | libc::O_DIRECTORY)?;
    }
    let (leaf, parents) = parts.split_last().ok_or_else(bad)?;
    for part in parents {
        let mut c = Path::new(part).components();
        let Some(Component::Normal(name)) = c.next() else {
            return Err(bad());
        };
        if c.next().is_some() || name != part {
            return Err(bad());
        }
        dir = child(&dir, name, libc::O_RDONLY | libc::O_DIRECTORY)?;
    }
    let mut c = Path::new(leaf).components();
    let Some(Component::Normal(name)) = c.next() else {
        return Err(bad());
    };
    if c.next().is_some() || name != leaf {
        return Err(bad());
    }
    // O_PATH checks the inode type without opening a FIFO or device for I/O;
    // /proc/self/fd pins exactly the checked inode rather than re-resolving a name.
    let pin = child(&dir, name, libc::O_PATH)?;
    if !pin.metadata()?.is_file() {
        return Err(bad());
    }
    File::open(format!("/proc/self/fd/{}", pin.as_raw_fd()))
}
fn load(root: &Path, parts: &[OsString]) -> PreviewContent {
    let ext = parts
        .last()
        .and_then(|p| Path::new(p).extension())
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let image = matches!(ext.as_str(), "png" | "jpg" | "jpeg");
    if !image
        && !matches!(
            ext.as_str(),
            "txt" | "md" | "csv" | "tsv" | "log" | "json" | "toml" | "yaml" | "yml" | "ini" | "rs"
        )
    {
        return PreviewContent::Metadata;
    }
    let Ok(file) = open(root, parts) else {
        return PreviewContent::Unavailable;
    };
    let mut data = Vec::new();
    let max = if image { IMAGE_CAP } else { TEXT_CAP };
    if file.take((max + 1) as u64).read_to_end(&mut data).is_err() {
        return PreviewContent::Unavailable;
    }
    decode_simple(parts.last().map(OsString::as_os_str), data, image, max)
}

fn load_storage(
    volume: &crate::storage::Volume, parts: &[OsString], directory: &Directory, source: &Source,
) -> PreviewContent {
    let image = supported_preview_image(source.key());
    let ext = Path::new(source.key()).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if !image && !matches!(ext.as_str(), "txt" | "md" | "csv" | "tsv" | "log" | "json" | "toml" | "yaml" | "yml" | "ini" | "rs") {
        return PreviewContent::Metadata;
    }
    // Both before and after the exact source-stamp read, prove the same
    // unique mount incarnation and checked descendant directory still exists.
    if volume.pin_regular_file(parts, source.key()).is_err() { return PreviewContent::Unavailable; }
    let max = if image { IMAGE_CAP } else { TEXT_CAP };
    let Ok(data) = crate::file_operations::read_thumbnail_bytes(directory, source, max) else {
        return PreviewContent::Unavailable;
    };
    if volume.pin_regular_file(parts, source.key()).is_err() { return PreviewContent::Unavailable; }
    decode_simple(Some(source.key()), data, image, max)
}

fn decode_simple(name: Option<&std::ffi::OsStr>, mut data: Vec<u8>, image: bool, max: usize) -> PreviewContent {
    if image {
        name.and_then(|name| decode_preview_image(name, &data))
            .map_or(PreviewContent::Unavailable, PreviewContent::Image)
    } else {
        let truncated = data.len() > max;
        data.truncate(max);
        let text = match std::str::from_utf8(&data) {
            Ok(t) => t,
            Err(e) if truncated && e.error_len().is_none() => {
                std::str::from_utf8(&data[..e.valid_up_to()]).unwrap_or_default()
            }
            _ => return PreviewContent::Unavailable,
        };
        if text.contains('\0') {
            return PreviewContent::Unavailable;
        }
        let mut lines: Vec<_> = text
            .lines()
            .take(40)
            .map(|l| {
                l.chars()
                    .take(240)
                    .map(|c| {
                        if c == '\t' {
                            ' '
                        } else if c.is_control() {
                            '�'
                        } else {
                            c
                        }
                    })
                    .collect()
            })
            .collect();
        if truncated || text.lines().nth(40).is_some() {
            lines.push("…".into());
        }
        PreviewContent::Text(lines)
    }
}

/// The same bounded formats and decode guards for Quick Look and grid
/// thumbnails. The caller is responsible for reading an authorized regular
/// file safely; this function never opens paths or invokes external decoders.
pub(crate) fn supported_preview_image(name: &std::ffi::OsStr) -> bool {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("png")
                || ext.eq_ignore_ascii_case("jpg")
                || ext.eq_ignore_ascii_case("jpeg")
        })
}

pub(crate) fn decode_preview_image(
    name: &std::ffi::OsStr,
    data: &[u8],
) -> Option<tiny_skia::Pixmap> {
    if !supported_preview_image(name) || data.len() > IMAGE_CAP {
        return None;
    }
    let ext = Path::new(name).extension()?.to_str()?;
    if ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg") {
        return decode_jpeg(data);
    }
    if data.len() < 24 || &data[..8] != b"\x89PNG\r\n\x1a\n" || &data[12..16] != b"IHDR" {
        return None;
    }
    let dim = |i: usize| u32::from_be_bytes(data[i..i + 4].try_into().unwrap());
    if !(1..=2048).contains(&dim(16)) || !(1..=2048).contains(&dim(20)) {
        return None;
    }
    tiny_skia::Pixmap::decode_png(data).ok()
}

fn decode_jpeg(data: &[u8]) -> Option<tiny_skia::Pixmap> {
    use jpeg_decoder::PixelFormat;
    let mut decode = jpeg_decoder::Decoder::new(std::io::Cursor::new(data));
    decode.set_max_decoding_buffer_size(2048 * 2048 * 4);
    decode.read_info().ok()?;
    let info = decode.info()?;
    let (w, h) = (u32::from(info.width), u32::from(info.height));
    if !(1..=2048).contains(&w) || !(1..=2048).contains(&h) {
        return None;
    }
    let stride = match info.pixel_format {
        PixelFormat::L8 => 1,
        PixelFormat::RGB24 => 3,
        _ => return None,
    };
    let pixels = decode.decode().ok()?;
    if pixels.len() != w as usize * h as usize * stride {
        return None;
    }
    let mut result = tiny_skia::Pixmap::new(w, h)?;
    for (dst, src) in result
        .data_mut()
        .chunks_exact_mut(4)
        .zip(pixels.chunks_exact(stride))
    {
        let (r, g, b) = if stride == 1 {
            (src[0], src[0], src[0])
        } else {
            (src[0], src[1], src[2])
        };
        dst.copy_from_slice(&[r, g, b, 255]);
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounds_formats_and_directory_links() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let fixture = |name: &str| -> Vec<OsString> { vec![name.into()] };
        std::fs::write(root.join("literal.txt"), "<script>alert(1)</script>")?;
        match load(root, &fixture("literal.txt")) {
            PreviewContent::Text(lines) => assert_eq!(lines, ["<script>alert(1)</script>"]),
            _ => panic!("Expected literal plain text"),
        }
        std::fs::write(root.join("broken.png"), b"broken")?;
        assert!(matches!(
            load(root, &fixture("broken.png")),
            PreviewContent::Unavailable
        ));
        let dim = tiny_skia::Pixmap::new(3, 2).unwrap();
        std::fs::write(root.join("small.png"), dim.encode_png().unwrap())?;
        assert!(
            matches!(load(root,&fixture("small.png")),PreviewContent::Image(px) if px.width()==3 && px.height()==2)
        );
        assert!(matches!(
            load(root, &fixture("file.pdf")),
            PreviewContent::Metadata
        ));
        std::os::unix::fs::symlink(root.join("literal.txt"), root.join("link.txt"))?;
        assert!(matches!(
            load(root, &fixture("link.txt")),
            PreviewContent::Unavailable
        ));
        let fifo = CString::new(root.join("queue.txt").as_os_str().as_bytes())?;
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert!(matches!(
            load(root, &fixture("queue.txt")),
            PreviewContent::Unavailable
        ));
        std::os::unix::fs::symlink(root, root.join("link"))?;
        assert!(matches!(
            load(root, &["link".into(), "literal.txt".into()]),
            PreviewContent::Unavailable
        ));
        Ok(())
    }
}
