//! Optional first-page PDF and representative video frame for the visible grid;
//! also shared by the bounded, position-selectable Quick Look renderer.
//! No shell, URI, metadata-provided argument, host display/session or parent
//! directory goes to the renderer. No helper or no isolation => ordinary icon.
#[path = "development_pdf_pack.rs"]
mod pdf_pack;

use std::{
    ffi::OsStr,
    fs::File,
    io::{Read, Seek},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::{fs::FileExt, process::CommandExt},
    },
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use tiny_skia::Pixmap;

const SIDE: u32 = 256;
pub(crate) const PREVIEW_SIDE: u32 = 1024;
pub(crate) const PDF_MAX_PAGE: u32 = 512;
pub(crate) const VIDEO_MAX_SECOND: u32 = 86400;
pub(crate) const VIDEO_MAX_MS: u32 = VIDEO_MAX_SECOND * 1000;
pub(crate) const VIDEO_STEP: u32 = 5;
pub(crate) const MOTION_SIDE: u32 = 480;
pub(crate) const MOTION_FPS: u32 = 8;
pub(crate) const MAX_MOTION_FPS: u32 = 24;
pub(crate) const MOTION_FRAMES: usize = 24;
pub(crate) const AUDIO_RATE: u32 = 48_000;
pub(crate) const AUDIO_STRIDE: usize = 4; // little-endian signed 16-bit stereo PCM
pub(crate) fn segment_seconds(fps: u32) -> u32 {
    if fps <= 8 { 2 } else { 1 }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct VideoInfo {
    pub duration_ms: Option<u32>,
    pub fps: u32,
    pub audio: bool,
}
impl Default for VideoInfo {
    fn default() -> Self {
        Self {
            duration_ms: None,
            fps: MOTION_FPS,
            audio: false,
        }
    }
}
const WALL: Duration = Duration::from_millis(2400);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    Pdf,
    Mp4,
    Matroska,
}
impl Kind {
    pub(crate) fn from_name(name: &OsStr) -> Option<Self> {
        let ext = Path::new(name).extension()?.to_str()?;
        if ext.eq_ignore_ascii_case("pdf") {
            Some(Self::Pdf)
        } else if ["mp4", "mov", "m4v"]
            .iter()
            .any(|s| ext.eq_ignore_ascii_case(s))
        {
            Some(Self::Mp4)
        } else if ["mkv", "webm"].iter().any(|s| ext.eq_ignore_ascii_case(s)) {
            Some(Self::Matroska)
        } else {
            None
        }
    }
    pub(crate) fn byte_cap(self) -> u64 {
        match self {
            Self::Pdf => 32 << 20,
            Self::Mp4 | Self::Matroska => 256 << 20,
        }
    }
    fn accepts(self, header: &[u8]) -> bool {
        match self {
            Self::Pdf => header.starts_with(b"%PDF-"),
            Self::Mp4 => header.get(4..8) == Some(b"ftyp"),
            Self::Matroska => header.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]),
        }
    }
}

pub(super) fn render(
    kind: Kind,
    file: File,
    w: u32,
    h: u32,
    cancel: Option<RawFd>,
) -> Option<Pixmap> {
    render_inner(kind, file, w, h, SIDE, None, None, cancel)?.pop()
}

/// One actual PDF page or frame at a fixed video seek position. The numeric
/// position is supplied by native controls only, never parsed from a filename,
/// document metadata or command string. The shared sandbox is unchanged.
pub(crate) fn render_position(
    kind: Kind,
    file: File,
    position: u32,
    side: u32,
    cancel: Option<RawFd>,
) -> Option<Pixmap> {
    match kind {
        Kind::Pdf if !(1..=PDF_MAX_PAGE).contains(&position) => return None,
        Kind::Mp4 | Kind::Matroska if position > VIDEO_MAX_SECOND => return None,
        _ => {}
    }
    let position = if kind == Kind::Pdf {
        position
    } else {
        position.checked_mul(1000)?
    };
    render_inner(
        kind,
        file,
        side,
        side,
        PREVIEW_SIDE,
        Some(position),
        None,
        cancel,
    )?
    .pop()
}

/// Decode one bounded, silent CFR segment. Each actual frame comes from the
/// same self-contained local container. The caller schedules it separately;
/// this helper never keeps a decoder alive between segment requests.
pub(crate) fn render_motion_at(
    kind: Kind,
    file: File,
    position_ms: u32,
    fps: u32,
    cancel: Option<RawFd>,
) -> Option<Vec<Pixmap>> {
    if kind == Kind::Pdf || position_ms > VIDEO_MAX_MS || !(1..=MAX_MOTION_FPS).contains(&fps) {
        return None;
    }
    render_inner(
        kind,
        file,
        MOTION_SIDE,
        MOTION_SIDE,
        MOTION_SIDE,
        Some(position_ms),
        Some(fps),
        cancel,
    )
}
pub(crate) fn render_video_position_ms(
    kind: Kind,
    file: File,
    position_ms: u32,
    side: u32,
    cancel: Option<RawFd>,
) -> Option<Pixmap> {
    if kind == Kind::Pdf || position_ms > VIDEO_MAX_MS {
        return None;
    }
    render_inner(
        kind,
        file,
        side,
        side,
        PREVIEW_SIDE,
        Some(position_ms),
        None,
        cancel,
    )?
    .pop()
}
fn seconds_arg(ms: u32) -> String {
    format!("{}.{:03}", ms / 1000, ms % 1000)
}

fn render_inner(
    kind: Kind,
    file: File,
    w: u32,
    h: u32,
    side_cap: u32,
    position: Option<u32>,
    motion_fps: Option<u32>,
    cancel: Option<RawFd>,
) -> Option<Vec<Pixmap>> {
    if !(1..=side_cap).contains(&w) || !(1..=side_cap).contains(&h) {
        return None;
    }
    // Bound both frame count and per-frame dimensions; motion never exceeds
    // 24 frames * (480*480*3 + 1024), regardless of source fps/duration.
    let frame_cap = motion_fps.map_or(1, |fps| (fps * segment_seconds(fps)) as usize);
    if frame_cap > MOTION_FRAMES {
        return None;
    }
    let max_output = (u64::from(side_cap) * u64::from(side_cap) * 3 + 1024) * frame_cap as u64;
    valid_input(kind, &file)?;
    let program = if kind == Kind::Pdf {
        "/usr/bin/pdftoppm"
    } else {
        "/usr/bin/ffmpeg"
    };
    let (mut cmd, staged) = sandbox_command(kind, file, program)?;
    match kind {
        Kind::Pdf => {
            // P6 ppm on stdout by omitting the output prefix. The single
            // requested page is rendered at native aspect/rotation.
            let page = position.unwrap_or(1).to_string();
            cmd.arg("-q")
                .arg("-f")
                .arg(&page)
                .arg("-l")
                .arg(&page)
                .args(["-singlefile", "-scale-to"])
                .arg(w.max(h).to_string())
                .arg("/input");
        }
        Kind::Mp4 | Kind::Matroska => {
            // Demux only known self-contained local containers, never probe
            // playlists, attached pictures, URLs, subtitles or filters from
            // input. Resize before selecting from the first 12 decoded frames.
            cmd.args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-nostdin",
                "-cpucount",
                "1",
                "-max_alloc",
                "67108864",
                "-protocol_whitelist",
                "file",
                "-probesize",
                "1048576",
                "-analyzeduration",
                "1000000",
                "-threads",
                "1",
                "-max_pixels",
                "16777216",
                "-codec_whitelist",
                CODECS,
                "-f",
                if kind == Kind::Mp4 { "mov" } else { "matroska" },
            ]);
            if kind == Kind::Mp4 {
                cmd.args(["-enable_drefs", "0", "-use_absolute_path", "0"]);
            }
            // Seek as an input option so bounded local clips do not require
            // decoding every frame between zero and the chosen time. FFmpeg
            // still performs its default accurate seek for transcoding.
            if let Some(second) = position {
                cmd.arg("-ss").arg(seconds_arg(second));
            }
            cmd.args(["-i", "/input", "-map", "0:V:0", "-an", "-sn", "-dn"]);
            if let Some(fps) = motion_fps {
                cmd.arg("-t").arg(segment_seconds(fps).to_string());
            }
            cmd.arg("-frames:v").arg(frame_cap.to_string())
                .args(["-filter_threads", "1", "-vf"])
            .arg(if let Some(fps) = motion_fps {
                // Select actual decoded frames on a bounded cadence after
                // accurate input seek. No interpolation/synthetic content.
                format!("fps={fps}:start_time=0,scale={w}:{h}:force_original_aspect_ratio=decrease:reset_sar=1")
            } else if position.is_some() {
                format!("scale={w}:{h}:force_original_aspect_ratio=decrease:reset_sar=1")
            } else {
                format!(
                    "scale={w}:{h}:force_original_aspect_ratio=decrease:reset_sar=1,thumbnail=12"
                )
            })
            .args([
                "-threads:v",
                "1",
                "-pix_fmt",
                "rgb24",
                "-c:v",
                "ppm",
                "-f",
                "image2pipe",
                "pipe:1",
            ]);
        }
    }
    let bytes = run_bounded(cmd, staged, max_output, cancel)?;
    ppm_frames(&bytes, side_cap, frame_cap)
}

const CODECS: &str = "h264,hevc,vp8,vp9,av1,libdav1d,mpeg4,mjpeg,ffv1,aac,ac3,eac3,mp3,opus,vorbis,flac,pcm_s16le,pcm_s24le,pcm_s32le,pcm_f32le";
fn video_input_args(cmd: &mut Command, kind: Kind) {
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-cpucount",
        "1",
        "-max_alloc",
        "67108864",
        "-protocol_whitelist",
        "file",
        "-probesize",
        "1048576",
        "-analyzeduration",
        "1000000",
        "-codec_whitelist",
        CODECS,
        "-f",
        if kind == Kind::Mp4 { "mov" } else { "matroska" },
    ]);
    if kind == Kind::Mp4 {
        cmd.args(["-enable_drefs", "0", "-use_absolute_path", "0"]);
    }
}

// A bounded subset of container metadata only. Never parse tags, filenames,
// external URLs or other arbitrary strings; missing/invalid values are unknown.
fn parse_video_info(data: &[u8]) -> VideoInfo {
    let mut info = VideoInfo::default();
    let Ok(text) = std::str::from_utf8(data) else {
        return info;
    };
    let mut seen_video = false;
    for line in text.lines().take(128) {
        let value = |key: &str| line.split('|').find_map(|part| part.strip_prefix(key));
        match value("codec_type=") {
            Some("audio") => info.audio = true,
            Some("video") if !seen_video && !line.contains("attached_pic=1") => {
                seen_video = true;
                if let Some((n, d)) = value("avg_frame_rate=").and_then(|rate| rate.split_once('/'))
                {
                    if let (Ok(n), Ok(d)) = (n.parse::<u32>(), d.parse::<u32>()) {
                        if d > 0 && n > 0 {
                            let rate = ((n as f64) / (d as f64)).round();
                            if rate.is_finite() {
                                info.fps = (rate as u32).clamp(1, MAX_MOTION_FPS);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        if let Some(seconds) = value("duration=").and_then(|n| n.parse::<f64>().ok()) {
            let ms = (seconds * 1000.).round();
            if ms.is_finite() && (1.0..=f64::from(VIDEO_MAX_MS)).contains(&ms) {
                info.duration_ms = Some(ms as u32);
            }
        }
    }
    info
}
pub(crate) fn probe_video(kind: Kind, file: File, cancel: Option<RawFd>) -> Option<VideoInfo> {
    if kind == Kind::Pdf {
        return None;
    }
    let (mut cmd, staged) = sandbox_command(kind, file, "/usr/bin/ffprobe")?;
    video_input_args(&mut cmd, kind);
    cmd.args([
        "-show_entries",
        "format=duration:stream=codec_type,avg_frame_rate:stream_disposition=attached_pic",
        "-of",
        "compact=p=0:nk=0",
        "/input",
    ]);
    let bytes = run_bounded(cmd, staged, 16 * 1024, cancel)?;
    Some(parse_video_info(&bytes))
}

// PCM is decoded only for an explicitly requested audible motion segment.
// Demux/codec/protocol restrictions are identical to the image renderer; the
// only output is bounded s16le stereo samples from this one authorized inode.
pub(crate) fn render_audio(
    kind: Kind,
    file: File,
    position_ms: u32,
    duration_ms: u32,
    cancel: Option<RawFd>,
) -> Option<Vec<u8>> {
    if kind == Kind::Pdf || position_ms > VIDEO_MAX_MS || !(1..=2000).contains(&duration_ms) {
        return None;
    }
    let frames = u64::from(AUDIO_RATE) * u64::from(duration_ms) / 1000;
    let max = frames * AUDIO_STRIDE as u64;
    let (mut cmd, staged) = sandbox_command(kind, file, "/usr/bin/ffmpeg")?;
    video_input_args(&mut cmd, kind);
    cmd.args(["-nostdin", "-threads", "1", "-ss"])
        .arg(seconds_arg(position_ms))
        .args(["-i", "/input", "-map", "0:a:0", "-vn", "-sn", "-dn", "-t"])
        .arg(seconds_arg(duration_ms))
        .args([
            "-filter_threads",
            "1",
            "-af",
            "aresample=48000:async=1:first_pts=0",
            "-ac",
            "2",
            "-ar",
            "48000",
            "-c:a",
            "pcm_s16le",
            "-f",
            "s16le",
            "pipe:1",
        ]);
    let bytes = run_bounded(cmd, staged, max, cancel)?;
    (bytes.len() % AUDIO_STRIDE == 0 && !bytes.is_empty()).then_some(bytes)
}

fn valid_input(kind: Kind, file: &File) -> Option<()> {
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > kind.byte_cap() {
        return None;
    }
    let mut header = [0; 12];
    let n = file.read_at(&mut header, 0).ok()?;
    kind.accepts(&header[..n]).then_some(())
}

fn sandbox_command(kind: Kind, file: File, program: &str) -> Option<(Command, Option<[File; 3]>)> {
    valid_input(kind, &file)?;
    let mut cmd = Command::new("/usr/bin/bwrap");
    cmd.env_clear().args([
        "--unshare-all",
        "--unshare-user",
        "--unshare-net",
        "--disable-userns",
        "--die-with-parent",
        "--new-session",
        "--cap-drop",
        "ALL",
        "--clearenv",
        "--setenv",
        "LC_ALL",
        "C",
        "--setenv",
        "OPENBLAS_NUM_THREADS",
        "1",
        "--ro-bind",
        "/usr/lib",
        "/usr/lib",
        "--symlink",
        "usr/lib",
        "/lib",
        "--ro-bind-try",
        "/lib64",
        "/lib64",
        "--ro-bind-fd",
        "0",
        "/input",
    ]);
    let staged = if Path::new(program).is_file() {
        cmd.args(["--ro-bind", program, "/renderer"]);
        None
    } else if kind == Kind::Pdf {
        Some(pdf_pack::mount(&mut cmd)?)
    } else {
        return None;
    };
    if kind == Kind::Pdf {
        // Only distro fonts, font configuration and optional CMaps. No home,
        // sibling documents, user keyrings, host sockets or writable cache.
        for path in [
            "/etc/fonts",
            "/usr/share/fontconfig",
            "/usr/share/fonts",
            "/usr/share/poppler",
            "/var/cache/fontconfig",
        ] {
            cmd.args(["--ro-bind-try", path, path]);
        }
    }
    cmd.args(["--chdir", "/", "--remount-ro", "/", "--", "/renderer"]);
    cmd.stdin(Stdio::from(file));
    Some((cmd, staged))
}

fn run_bounded(
    mut cmd: Command,
    staged: Option<[File; 3]>,
    max_output: u64,
    cancel: Option<RawFd>,
) -> Option<Vec<u8>> {
    // An unnamed RAM file with an enforced output limit: the decoder cannot
    // wedge Files on a full pipe or make the parent buffer unbounded output.
    // SAFETY: NUL-terminated literal and documented flags, checked return.
    let raw = unsafe {
        libc::memfd_create(
            c"veyra-miniature".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        )
    };
    if raw < 0 {
        return None;
    }
    // SAFETY: unique descriptor just returned by memfd_create.
    let mut output = unsafe { File::from_raw_fd(raw) };
    output.set_len(max_output).ok()?;
    // A fixed-size stdout stays bounded even while bubblewrap copies the
    // larger verified runtime libraries. Actual output length is its shared
    // open-file-description cursor after child exit, never the reserved size.
    // SAFETY: our exclusively owned sealable memory file.
    if unsafe {
        libc::fcntl(
            output.as_raw_fd(),
            libc::F_ADD_SEALS,
            libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL,
        )
    } < 0
    {
        return None;
    }
    cmd.stdout(Stdio::from(output.try_clone().ok()?))
        .stderr(Stdio::null());
    cmd.process_group(0);
    // SAFETY: pre_exec uses only async-signal-safe setrlimit, with fixed
    // resource/limit values, before executing the sandbox supervisor.
    unsafe {
        cmd.pre_exec(move || {
            for (resource, cap) in [
                (libc::RLIMIT_CORE, 0),
                (libc::RLIMIT_CPU, 2),
                (libc::RLIMIT_AS, 1024 << 20),
                (
                    libc::RLIMIT_FSIZE,
                    if max_output > (5 << 20) {
                        max_output
                    } else {
                        5 << 20
                    },
                ),
            ] {
                let l = libc::rlimit {
                    rlim_cur: cap,
                    rlim_max: cap,
                };
                if libc::setrlimit(resource, &l) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn().ok()?;
    drop(staged);
    if !finish(&mut child, WALL, cancel) {
        return None;
    }
    let n = output.stream_position().ok()?;
    if n == 0 || n > max_output {
        return None;
    }
    output.rewind().ok()?;
    let mut bytes = Vec::with_capacity(n as usize);
    output.take(n).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

pub(super) fn finish(child: &mut Child, wall: Duration, cancel: Option<RawFd>) -> bool {
    let pid = child.id() as i32;
    // SAFETY: a pidfd for our own still-unreaped direct child; no lookup/signals
    // involving unrelated applications. Polling sleeps until exit or deadline.
    let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) } as i32;
    if raw >= 0 {
        // SAFETY: owned unique descriptor returned by pidfd_open.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let end = Instant::now() + wall;
        loop {
            let timeout = end.saturating_duration_since(Instant::now()).as_millis() as i32;
            if timeout <= 0 {
                break;
            }
            let mut polls = [
                libc::pollfd {
                    fd: fd.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: cancel.unwrap_or(-1),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            // SAFETY: two initialized pollfds; optional cancellation is an
            // owned parent-side socket alive for the lifetime of this call.
            let ret = unsafe { libc::poll(polls.as_mut_ptr(), 2, timeout) };
            if ret > 0 && polls[1].revents != 0 {
                break;
            }
            if ret > 0 && polls[0].revents & libc::POLLIN != 0 {
                return child.wait().is_ok_and(|s| s.success());
            }
            if ret >= 0 || std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted
            {
                break;
            }
        }
    }
    // The child is deliberately not reaped until after group cancellation:
    // its PID cannot be reused. Bubblewrap also terminates its PID namespace.
    // SAFETY: child was spawned as a new process group and is still ours.
    unsafe { libc::kill(-pid, libc::SIGKILL) };
    let _ = child.kill();
    let _ = child.wait();
    false
}

// The fixed renderers produce P6 without comments. Parse a complete sequence;
// partial or surplus bytes, inconsistent dimensions and over-cap frames are
// refused as a whole. Each payload length is computed from the checked header,
// never by searching the binary pixel bytes for another magic number.
#[cfg(test)]
fn ppm(data: &[u8]) -> Option<Pixmap> {
    ppm_with_cap(data, SIDE)
}
#[cfg(test)]
fn ppm_with_cap(data: &[u8], side_cap: u32) -> Option<Pixmap> {
    ppm_frames(data, side_cap, 1)?.pop()
}
fn ppm_frames(data: &[u8], side_cap: u32, frame_cap: usize) -> Option<Vec<Pixmap>> {
    if data.is_empty() || !(1..=MOTION_FRAMES).contains(&frame_cap) {
        return None;
    }
    let mut remaining = data;
    let mut frames: Vec<Pixmap> = Vec::with_capacity(frame_cap);
    while !remaining.is_empty() {
        if frames.len() == frame_cap {
            return None;
        }
        let (image, consumed) = ppm_prefix(remaining, side_cap)?;
        if frames
            .first()
            .is_some_and(|first| first.width() != image.width() || first.height() != image.height())
        {
            return None;
        }
        frames.push(image);
        remaining = &remaining[consumed..];
    }
    Some(frames)
}
fn ppm_prefix(data: &[u8], side_cap: u32) -> Option<(Pixmap, usize)> {
    // No leading whitespace, comments or variable-length headers from the
    // fixed helpers. Reject malformed input before allocating pixel storage.
    if !data.starts_with(b"P6") {
        return None;
    }
    let mut pos = 0;
    let mut token = || {
        while data.get(pos)?.is_ascii_whitespace() {
            pos += 1;
            if pos > 64 {
                return None;
            }
        }
        let start = pos;
        while !data.get(pos)?.is_ascii_whitespace() {
            pos += 1;
            if pos - start > 5 || pos > 64 {
                return None;
            }
        }
        std::str::from_utf8(data.get(start..pos)?).ok()
    };
    if token()? != "P6" {
        return None;
    }
    let w: u32 = token()?.parse().ok()?;
    let h: u32 = token()?.parse().ok()?;
    if token()? != "255" || !(1..=side_cap).contains(&w) || !(1..=side_cap).contains(&h) {
        return None;
    }
    let count = (w as usize).checked_mul(h as usize)?.checked_mul(3)?;
    let end = (pos + 1).checked_add(count)?;
    let rgb = data.get(pos + 1..end)?;
    let mut img = Pixmap::new(w, h)?;
    for (o, i) in img.data_mut().chunks_exact_mut(4).zip(rgb.chunks_exact(3)) {
        o.copy_from_slice(&[i[0], i[1], i[2], 255]);
    }
    Some((img, end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn larger_preview_raster_is_bounded_independently_of_thumbnail() {
        let mut data = b"P6\n257 1\n255\n".to_vec();
        data.extend_from_slice(&vec![90; 257 * 3]);
        assert!(ppm(&data).is_none());
        let raster = ppm_with_cap(&data, PREVIEW_SIDE).unwrap();
        assert_eq!((raster.width(), raster.height()), (257, 1));
        assert!(render_position(Kind::Pdf, tempfile::tempfile().unwrap(), 0, 64, None).is_none());
        assert!(
            render_position(
                Kind::Pdf,
                tempfile::tempfile().unwrap(),
                PDF_MAX_PAGE + 1,
                64,
                None
            )
            .is_none()
        );
        assert!(
            render_position(
                Kind::Mp4,
                tempfile::tempfile().unwrap(),
                VIDEO_MAX_SECOND + 1,
                64,
                None
            )
            .is_none()
        );
    }

    #[test]
    fn segment_parser_enforces_boundaries_count_and_geometry() {
        let frame = b"P6\n1 1\n255\n\x20\x80\xfe";
        let two = [frame.as_slice(), frame.as_slice()].concat();
        assert_eq!(ppm_frames(&two, MOTION_SIDE, 2).unwrap().len(), 2);
        assert!(ppm_frames(&two, MOTION_SIDE, 1).is_none());
        assert!(ppm_frames(&two[..two.len() - 1], MOTION_SIDE, 2).is_none());
        let oversize = b"P6\n481 1\n255\nABC";
        assert!(ppm_frames(oversize, MOTION_SIDE, MOTION_FRAMES).is_none());
        let inconsistent = [frame.as_slice(), b"P6\n2 1\n255\nABCDEF"].concat();
        assert!(ppm_frames(&inconsistent, MOTION_SIDE, 2).is_none());
        let too_many = frame.repeat(MOTION_FRAMES + 1);
        assert!(ppm_frames(&too_many, MOTION_SIDE, MOTION_FRAMES).is_none());
    }

    #[test]
    fn metadata_is_bounded_and_does_not_invent_duration() {
        let info = parse_video_info(b"codec_type=video|avg_frame_rate=30000/1001|disposition:attached_pic=0\ncodec_type=audio|avg_frame_rate=0/0\nduration=12.875000\n");
        assert_eq!(
            info,
            VideoInfo {
                duration_ms: Some(12875),
                fps: 24,
                audio: true
            }
        );
        assert_eq!(
            parse_video_info(b"duration=999999999999.0\ncodec_type=video|avg_frame_rate=1/0"),
            VideoInfo::default()
        );
        assert_eq!(parse_video_info(b"codec_type=video|avg_frame_rate=40/1|disposition:attached_pic=1\ncodec_type=video|avg_frame_rate=6/1").fps,6);
    }

    #[test]
    fn allowlist_metadata_and_raster_limits() {
        for (name, kind) in [
            ("1.PdF", Kind::Pdf),
            ("2.m4v", Kind::Mp4),
            ("3.WEBM", Kind::Matroska),
        ] {
            assert_eq!(Kind::from_name(OsStr::new(name)), Some(kind));
            assert!(kind.byte_cap() <= 256 << 20);
        }
        for name in ["playlist.m3u8", "picture.svg", "clip.mp4.sh"] {
            assert_eq!(Kind::from_name(OsStr::new(name)), None);
        }
        let mut ppm_bytes = b"P6\n2 1\n255\n".to_vec();
        ppm_bytes.extend_from_slice(&[10, 32, 35, 0, 4, 255]); // payload whitespace is a real channel
        assert_eq!(
            ppm(&ppm_bytes).unwrap().data(),
            &[10, 32, 35, 255, 0, 4, 255, 255]
        );
        ppm_bytes.push(0);
        assert!(ppm(&ppm_bytes).is_none());
        for invalid in [
            b"P6\n99999 2\n255\n".as_slice(),
            b"P6\n1 1\n255\nX",
            b"P3\n1 1\n255\n123",
        ] {
            assert!(ppm(invalid).is_none());
        }
        for kind in [Kind::Pdf, Kind::Mp4, Kind::Matroska] {
            let mut file = tempfile::tempfile().unwrap();
            file.write_all(b"not a supported media container").unwrap();
            assert!(render(kind, file, 64, 60, None).is_none());
        }
    }
}
