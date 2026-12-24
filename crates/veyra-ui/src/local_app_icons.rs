//! Native app artwork: optional private themes, with the licensed Monitor role
//! fallback only when Colloid is explicitly selected.
//! Never consult a system icon theme, download a file, modify a user path,
//! or execute SVG/helper code. Without explicit opt-in, the built-in artwork
//! remains exactly as before. File contents are loaded once per process.
use crate::{Box2, Pixmap};
use std::{
    collections::VecDeque,
    ffi::CString,
    fs::File,
    io::Read,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};
use tiny_skia::{FilterQuality, PixmapPaint, Transform};

pub const DIR_ENV: &str = "VEYRA_LOCAL_APP_ICONS";
pub const TRACE_ENV: &str = "VEYRA_APP_ICON_TRACE";
const MAX_FILE: usize = 8 * 1024 * 1024;
const MAX_PNG_SIDE: u32 = 1024;
const SOURCE_SIDE: u32 = 512;
// At most six 512² premultiplied sources with their halved mip levels
// (8 MiB total), plus 2 MiB exact-size native rasters per process.
// No unbounded animation-size cache.
const RASTER_CACHE_BYTES: usize = 2 * 1024 * 1024;
const RASTER_CACHE_ENTRIES: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
pub enum NativeAppIcon {
    Files = 0,
    Notes = 1,
    Settings = 2,
    Monitor = 3,
}
impl NativeAppIcon {
    const ALL: [Self; 4] = [Self::Files, Self::Notes, Self::Settings, Self::Monitor];
    fn name(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Notes => "notes",
            Self::Settings => "settings",
            Self::Monitor => "monitor",
        }
    }
    // Explicit semantic roles of Veyra's own applications only. Never infer
    // another program's identity from an app title or from its surface.
    fn colloid_key(self) -> &'static str {
        match self {
            Self::Files => "file-manager",
            Self::Notes => "notes",
            Self::Settings => "systemsettings",
            Self::Monitor => "utilities-system-monitor",
        }
    }
    fn filename(self, dark: bool) -> &'static str {
        match (self, dark) {
            (Self::Files, false) => "files.png",
            (Self::Files, true) => "files-dark.png",
            (Self::Notes, false) => "notes.png",
            (Self::Notes, true) => "notes-dark.png",
            (Self::Settings, false) => "settings.png",
            (Self::Settings, true) => "settings-dark.png",
            (Self::Monitor, false) => "monitor.png",
            (Self::Monitor, true) => "monitor-dark.png",
        }
    }
    fn index(self, dark: bool) -> usize {
        self as usize * 2 + usize::from(dark)
    }
}

// Walk components via stable directory descriptors. Never follow an
// intermediate or final symlink, including a replacement after validation.
fn private_directory(path: &Path) -> Option<File> {
    if !path.is_absolute() || path.as_os_str().as_bytes().len() > 4096 {
        return None;
    }
    let mut components = path.components();
    if components.next() != Some(Component::RootDir) {
        return None;
    }
    // SAFETY: constant NUL-terminated root; the returned FD is owned exactly once.
    let raw = unsafe {
        libc::open(
            c"/".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if raw < 0 {
        return None;
    }
    let mut directory = unsafe { File::from_raw_fd(raw) };
    let mut count = 0;
    for component in components {
        let Component::Normal(name) = component else {
            return None;
        };
        count += 1;
        if count > 64 {
            return None;
        }
        let name = CString::new(name.as_bytes()).ok()?;
        // SAFETY: valid owned parent FD and NUL-terminated fixed path component.
        let raw = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if raw < 0 {
            return None;
        }
        directory = unsafe { File::from_raw_fd(raw) };
    }
    let meta = directory.metadata().ok()?;
    // A directory with uid-only permissions is explicit local artwork,
    // not a shared host/global icon theme. Parents may be normal /home or /tmp.
    (count > 0
        && meta.is_dir()
        && meta.uid() == unsafe { libc::geteuid() }
        && meta.mode() & 0o077 == 0)
        .then_some(directory)
}
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    b.is_file()
        && a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.uid() == b.uid()
        && a.mode() == b.mode()
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}
fn open_file(dir: &File, name: &str) -> Option<(File, std::fs::Metadata)> {
    let name = CString::new(name).ok()?;
    let mut before = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: valid owned dir FD, fixed NUL name, writable stat buffer.
    if unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            name.as_ptr(),
            before.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return None;
    }
    // SAFETY: fstatat succeeded and initialized the full stat.
    let before = unsafe { before.assume_init() };
    if before.st_mode & libc::S_IFMT != libc::S_IFREG
        || before.st_uid != unsafe { libc::geteuid() }
        || before.st_mode & 0o022 != 0
        || before.st_size <= 0
        || before.st_size as u64 > MAX_FILE as u64
    {
        return None;
    }
    // SAFETY: valid owned directory FD, constant filename. No symlinks;
    // nonblocking open avoids hanging on a substituted FIFO/special file.
    let raw = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
        )
    };
    if raw < 0 {
        return None;
    }
    let file = unsafe { File::from_raw_fd(raw) };
    let meta = file.metadata().ok()?;
    if !meta.is_file()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o022 != 0
        || meta.len() == 0
        || meta.len() > MAX_FILE as u64
        || meta.dev() != before.st_dev
        || meta.ino() != before.st_ino
        || meta.len() != before.st_size as u64
    {
        return None;
    }
    Some((file, meta))
}
fn read_open_file(file: &File, meta: &std::fs::Metadata) -> Option<Vec<u8>> {
    let mut data = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_FILE as u64 + 1).read_to_end(&mut data).ok()?;
    (data.len() <= MAX_FILE
        && data.len() as u64 == meta.len()
        && same_file(meta, &file.metadata().ok()?))
    .then_some(data)
}
fn read_file(dir: &File, name: &str) -> Option<Vec<u8>> {
    let (file, metadata) = open_file(dir, name)?;
    read_open_file(&file, &metadata)
}

/// Opaque identity for one privately opened local artwork file. Kept in the
/// compositor's background resolver so source replacements and deletions
/// invalidate a cached raster, even within its ordinary cache TTL.
pub struct ExternalIconStamp(std::fs::Metadata);

impl PartialEq for ExternalIconStamp {
    fn eq(&self, other: &Self) -> bool {
        same_file(&self.0, &other.0)
    }
}
impl Eq for ExternalIconStamp {}

/// Fixed optional local file for a *previously authenticated* Blender
/// application. The caller must verify the trusted installed desktop ID and
/// executable before consulting this file. Never use app-provided path hints.
pub struct LocalBlenderIcon {
    file: File,
    pub stamp: ExternalIconStamp,
}

impl LocalBlenderIcon {
    pub fn open() -> Option<Self> {
        let directory = std::env::var_os(DIR_ENV)?;
        Self::open_in(Path::new(&directory))
    }

    fn open_in(path: &Path) -> Option<Self> {
        let directory = private_directory(path)?;
        let (file, metadata) = open_file(&directory, "blender.png")?;
        Some(Self {
            file,
            stamp: ExternalIconStamp(metadata),
        })
    }

    /// Preserve the complete authored sRGB canvas including shadow/alpha;
    /// prefilter the original premultiplied image before native-size fitting.
    pub fn raster(&self, side: u32) -> Option<Pixmap> {
        if !(1..=320).contains(&side) {
            return None;
        }
        let (mut image, _) = decode(&read_open_file(&self.file, &self.stamp.0)?)?;
        while image.width() >= side * 2 {
            let Some(half) = half_area(&image) else { break };
            image = half;
        }
        if image.width() == side && image.height() == side {
            Some(image)
        } else {
            fit_into_square(&image, side)
        }
    }
}
fn image_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    const HEADER: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR";
    if data.len() > MAX_FILE || !data.starts_with(HEADER) {
        return None;
    }
    let w = u32::from_be_bytes(data.get(16..20)?.try_into().ok()?);
    let h = u32::from_be_bytes(data.get(20..24)?.try_into().ok()?);
    if !(1..=MAX_PNG_SIDE).contains(&w)
        || !(1..=MAX_PNG_SIDE).contains(&h)
        || data.get(24..29)? != [8, 6, 0, 0, 0] && data.get(24..29)? != [8, 6, 0, 0, 1]
    {
        return None;
    }
    // Static PNG only. Bounded scan of chunk lengths before decode; reject
    // APNG or trailing non-image bytes. The decoder checks the actual raster.
    let mut pos = 8usize;
    while pos < data.len() {
        let len = u32::from_be_bytes(data.get(pos..pos.checked_add(4)?)?.try_into().ok()?) as usize;
        let kind = data.get(pos + 4..pos + 8)?;
        let end = pos.checked_add(12)?.checked_add(len)?;
        if end > data.len() || matches!(kind, b"acTL" | b"fcTL" | b"fdAT") {
            return None;
        }
        let payload = &data[pos + 8..end - 4];
        // Rendering operates in sRGB. Accept explicit standard sRGB metadata
        // or untagged conventional PNG. A different transfer/primaries or
        // unknown compressed ICC profile is not color-managed by tiny-skia;
        // reject it rather than silently repaint an incorrect source.
        // Authentic P3 exports can be prepared offline with their real ICC.
        match kind {
            b"iCCP" | b"mDCV" | b"cLLI" => return None,
            b"cICP" if payload != [1, 13, 0, 1] => return None,
            b"sRGB" if payload.len() != 1 || payload[0] > 3 => return None,
            b"gAMA" if payload != 45455u32.to_be_bytes() => return None,
            b"cHRM" => {
                let expected = [31270u32, 32900, 64000, 33000, 30000, 60000, 15000, 6000];
                if payload.len() != 32
                    || payload
                        .chunks_exact(4)
                        .zip(expected)
                        .any(|(a, b)| a != b.to_be_bytes())
                {
                    return None;
                }
            }
            _ => {}
        }
        if kind == b"IEND" {
            return (len == 0 && end == data.len()).then_some((w, h));
        }
        pos = end;
    }
    None
}
fn normalize_premultiplied(image: &mut Pixmap) {
    for px in image.data_mut().chunks_exact_mut(4) {
        let alpha = px[3];
        for channel in &mut px[..3] {
            *channel = (*channel).min(alpha);
        }
    }
}
// Premultiplied 2×2 area averaging, not a single bicubic point sample
// from a huge source to a tiny Dock glyph. Preserve subpixel-alpha thin
// strokes and the true transparent canvas while building immutable mips.
fn half_area(image: &Pixmap) -> Option<Pixmap> {
    let w = image.width();
    let h = image.height();
    if w < 2 || w != h || w % 2 != 0 {
        return None;
    }
    let side = w / 2;
    let mut target = Pixmap::new(side, side)?;
    let source = image.data();
    let dest = target.data_mut();
    for y in 0..side as usize {
        for x in 0..side as usize {
            let i = (y * 2 * w as usize + x * 2) * 4;
            let j = (y * side as usize + x) * 4;
            for c in 0..4 {
                let total = u16::from(source[i + c])
                    + u16::from(source[i + c + 4])
                    + u16::from(source[i + c + w as usize * 4])
                    + u16::from(source[i + c + w as usize * 4 + 4]);
                dest[j + c] = ((total + 2) / 4) as u8;
            }
        }
    }
    Some(target)
}
fn source_mips(source: &Arc<Pixmap>) -> Vec<Arc<Pixmap>> {
    let mut current = source.clone();
    let mut out = Vec::new();
    while current.width() > 8 {
        let side = current.width() / 2;
        let Some(next) = half_area(&current).or_else(|| fit_into_square(&current, side)) else {
            break;
        };
        let next = Arc::new(next);
        out.push(next.clone());
        current = next;
    }
    out
}
fn fit_into_square(image: &Pixmap, side: u32) -> Option<Pixmap> {
    let w = image.width() as f32;
    let h = image.height() as f32;
    let sidef = side as f32;
    let k = sidef / w.max(h);
    let mut target = Pixmap::new(side, side)?;
    target.draw_pixmap(
        0,
        0,
        image.as_ref(),
        &PixmapPaint {
            quality: FilterQuality::Bicubic,
            ..Default::default()
        },
        Transform::from_row(k, 0., 0., k, (sidef - w * k) / 2., (sidef - h * k) / 2.),
        None,
    );
    // Bicubic can overshoot by rounding at alpha edges. Never retain an
    // invalid premultiplied pixel or recolor/crop an authored transparent gutter.
    normalize_premultiplied(&mut target);
    Some(target)
}
fn decode(data: &[u8]) -> Option<(Pixmap, (u32, u32))> {
    let dims = image_dimensions(data)?;
    let image = Pixmap::decode_png(data).ok()?;
    if (image.width(), image.height()) != dims {
        return None;
    }
    // An opaque screenshot or fully transparent broken image is not app
    // artwork. Real transparent icon canvases must have both visible pixels
    // and some transparent/partial coverage.
    let mut visible = false;
    let mut transparency = false;
    for px in image.data().chunks_exact(4) {
        visible |= px[3] > 0;
        transparency |= px[3] < 255;
        if px[..3].iter().any(|&v| v > px[3]) {
            return None;
        }
    }
    if !visible || !transparency {
        return None;
    }
    let side = dims.0.max(dims.1).min(SOURCE_SIDE);
    let image = if dims.0 == side && dims.1 == side {
        image
    } else if dims.0 == side * 2 && dims.1 == side * 2 {
        half_area(&image)?
    } else {
        fit_into_square(&image, side)?
    };
    Some((image, dims))
}
#[derive(Default)]
struct RasterCache {
    entries: VecDeque<((usize, u32), Arc<Pixmap>)>,
    bytes: usize,
}
impl RasterCache {
    fn get(&mut self, key: (usize, u32), source: &Arc<Pixmap>) -> Option<Arc<Pixmap>> {
        if source.width() == key.1 && source.height() == key.1 {
            return Some(source.clone());
        }
        if let Some(index) = self
            .entries
            .iter()
            .position(|(candidate, _)| *candidate == key)
        {
            let entry = self.entries.remove(index)?;
            let art = entry.1.clone();
            self.entries.push_back(entry);
            return Some(art);
        }
        let needed = (key.1 as usize)
            .checked_mul(key.1 as usize)?
            .checked_mul(4)?;
        if needed > RASTER_CACHE_BYTES {
            return None;
        }
        let art = Arc::new(fit_into_square(source, key.1)?);
        while self.bytes + needed > RASTER_CACHE_BYTES || self.entries.len() >= RASTER_CACHE_ENTRIES
        {
            let (_, old) = self.entries.pop_front()?;
            self.bytes -= old.data().len();
        }
        self.bytes += needed;
        self.entries.push_back((key, art.clone()));
        Some(art)
    }
}
struct LocalIcons {
    images: [Option<Arc<Pixmap>>; 8],
    mips: [Vec<Arc<Pixmap>>; 8],
    cache: Mutex<RasterCache>,
}
impl Default for LocalIcons {
    fn default() -> Self {
        Self {
            images: std::array::from_fn(|_| None),
            mips: std::array::from_fn(|_| Vec::new()),
            cache: Mutex::new(RasterCache::default()),
        }
    }
}
impl LocalIcons {
    #[cfg(test)]
    fn load(path: &Path, trace: bool) -> Self {
        Self::load_preferred(Some(path), trace, |_| None)
    }
    fn load_preferred(
        path: Option<&Path>,
        trace: bool,
        mut preferred: impl FnMut(NativeAppIcon) -> Option<Arc<Pixmap>>,
    ) -> Self {
        let mut theme = Self::default();
        let dir = path.and_then(private_directory);
        for app in NativeAppIcon::ALL {
            if let Some(image) = preferred(app) {
                // The one authored Colloid appearance applies to both system
                // themes. An old dark-only override must not eclipse it.
                if trace {
                    eprintln!(
                        "veyra native app icon app={} source=colloid key={} canvas={}x{}",
                        app.name(),
                        app.colloid_key(),
                        image.width(),
                        image.height()
                    );
                }
                let index = app.index(false);
                theme.mips[index] = source_mips(&image);
                theme.images[index] = Some(image);
                continue;
            }
            let Some(dir) = dir.as_ref() else { continue };
            for dark in [false, true] {
                if let Some((image, dims)) =
                    read_file(dir, app.filename(dark)).and_then(|d| decode(&d))
                {
                    if trace {
                        eprintln!(
                            "veyra local app icon loaded app={} variant={} source={}x{} cached={}x{}",
                            app.name(),
                            if dark { "dark" } else { "base" },
                            dims.0,
                            dims.1,
                            image.width(),
                            image.height()
                        );
                    }
                    let index = app.index(dark);
                    let image = Arc::new(image);
                    theme.mips[index] = source_mips(&image);
                    theme.images[index] = Some(image);
                }
            }
        }
        theme
    }
    fn selected(&self, app: NativeAppIcon, dark: bool) -> Option<(usize, &Arc<Pixmap>)> {
        let requested = app.index(dark);
        let index = if self.images[requested].is_some() {
            requested
        } else {
            app.index(false)
        };
        // Light never borrows a dark-only variant. Dark falls back to
        // the supplied original base artwork, not a recolored invention.
        self.images[index].as_ref().map(|image| (index, image))
    }
    fn paint(
        &self,
        pix: &mut Pixmap,
        app: NativeAppIcon,
        dark: bool,
        rect: Box2,
        scale: u32,
    ) -> bool {
        if ![rect.x, rect.y, rect.w, rect.h]
            .iter()
            .all(|v| v.is_finite())
            || rect.w <= 0.
            || rect.h <= 0.
            || !(1..=4).contains(&scale)
        {
            return false;
        }
        let Some((index, source)) = self.selected(app, dark) else {
            return false;
        };
        // The caller's **full artwork canvas**, including natural gutter,
        // is centered/aspect-fit. Never trim to the alpha bounding box.
        let side = rect.w.min(rect.h) * scale as f32;
        if !(1. ..=1024.).contains(&side) {
            return false;
        }
        let cached_side = (side.round() as u32).clamp(1, SOURCE_SIDE);
        let art = if side <= SOURCE_SIDE as f32 {
            // Choose the nearest immutable mip no smaller than the exact
            // target; remaining bicubic reduction is at most about 2×.
            let chosen = self.mips[index]
                .iter()
                .take_while(|mip| mip.width() >= cached_side)
                .last()
                .unwrap_or(source);
            self.cache
                .lock()
                .ok()
                .and_then(|mut cache| cache.get((index, cached_side), chosen))
                .unwrap_or_else(|| chosen.clone())
        } else {
            source.clone()
        };
        let factor = side / art.width() as f32;
        let x = (rect.x + (rect.w - rect.w.min(rect.h)) * 0.5) * scale as f32;
        let y = (rect.y + (rect.h - rect.w.min(rect.h)) * 0.5) * scale as f32;
        pix.draw_pixmap(
            0,
            0,
            art.as_ref().as_ref(),
            &PixmapPaint {
                quality: FilterQuality::Bilinear,
                ..Default::default()
            },
            Transform::from_row(factor, 0., 0., factor, x, y),
            None,
        );
        true
    }
}
static THEME: OnceLock<LocalIcons> = OnceLock::new();
fn theme() -> &'static LocalIcons {
    THEME.get_or_init(|| {
        let local = std::env::var_os(DIR_ENV).map(PathBuf::from);
        LocalIcons::load_preferred(
            local.as_deref(),
            std::env::var(TRACE_ENV).as_deref() == Ok("1"),
            |app| {
                let source = crate::colloid_icons::app_icon(app.colloid_key()).or_else(|| {
                    // Older verified Colloid packs predate Monitor. Use the exact
                    // pinned upstream role, not artwork reported by a window.
                    if app != NativeAppIcon::Monitor || !crate::colloid_icons::enabled() {
                        return None;
                    }
                    Pixmap::decode_png(include_bytes!("../assets/monitor-colloid/utilities-system-monitor.png")).ok().map(Arc::new)
                })?;
                // Same bounded source-to-canvas algorithm as external authored
                // Colloid icons. Do not redraw or add a plate to theme artwork.
                Some(Arc::new(
                    crate::external_app_icons::normalize_authored_theme_icon(&source, 320)?,
                ))
            },
        )
    })
}
pub(crate) fn preload_native_icons() {
    let _ = theme();
}
/// Paint the explicitly selected Colloid app artwork, the local original,
/// or return false for the native vector. No filesystem IO after startup.
pub fn paint_local_app_icon(
    pix: &mut Pixmap,
    app: NativeAppIcon,
    dark: bool,
    rect: Box2,
    scale: u32,
) -> bool {
    theme().paint(pix, app, dark, rect, scale)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::{
            fs::{PermissionsExt, symlink},
            net::UnixListener,
        },
    };
    use tiny_skia::{Color, Paint, Rect, Transform};
    fn png(color: Color, w: u32, h: u32) -> Vec<u8> {
        let mut p = Pixmap::new(w, h).unwrap();
        let mut paint = Paint::default();
        paint.set_color(color);
        p.fill_rect(
            Rect::from_xywh(
                w as f32 * 0.2,
                h as f32 * 0.2,
                w as f32 * 0.6,
                h as f32 * 0.6,
            )
            .unwrap(),
            &paint,
            Transform::identity(),
            None,
        );
        p.encode_png().unwrap()
    }
    fn private() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        dir
    }
    #[test]
    #[ignore = "explicit read-only probe of user-authorized local icon directory"]
    fn explicit_local_pack_all_three_native_apps() {
        let path = PathBuf::from(std::env::var_os(DIR_ENV).expect("explicit local pack directory"));
        let theme = LocalIcons::load(&path, true);
        for app in [NativeAppIcon::Files, NativeAppIcon::Notes, NativeAppIcon::Settings] {
            let (_, source) = theme
                .selected(app, false)
                .expect("each native source is present and validated");
            assert!(source.width() <= SOURCE_SIDE && source.height() == source.width());
            for scale in [1u32, 2, 3] {
                let mut target = Pixmap::new(116 * scale, 116 * scale).unwrap();
                assert!(theme.paint(&mut target, app, false, Box2::at(6., 6., 104., 104.), scale));
                assert!(target.data().chunks_exact(4).any(|px| px[3] > 128));
                assert!(
                    target
                        .data()
                        .chunks_exact(4)
                        .all(|px| px[..3].iter().all(|&v| v <= px[3]))
                );
            }
        }
        let retained: usize = theme
            .images
            .iter()
            .flatten()
            .map(|p| p.data().len())
            .sum::<usize>()
            + theme
                .mips
                .iter()
                .flatten()
                .map(|p| p.data().len())
                .sum::<usize>();
        assert!(retained <= 8 * 1024 * 1024);
        assert!(theme.cache.lock().unwrap().bytes <= RASTER_CACHE_BYTES);
        eprintln!(
            "local icon pack read-only: all three base sources accepted, 1x/2x/3x premultiplied render passed, retained_bytes={retained}"
        );
    }
    #[test]
    fn explicit_bounded_load_and_dark_variant_fallback() {
        let d = private();
        let files = png(Color::from_rgba8(220, 15, 30, 255), 256, 256);
        let dark = png(Color::from_rgba8(10, 20, 230, 255), 256, 256);
        fs::write(d.path().join("files.png"), &files).unwrap();
        fs::write(d.path().join("files-dark.png"), &dark).unwrap();
        fs::write(d.path().join("notes.png"), &files).unwrap();
        fs::write(d.path().join("settings-dark.png"), &dark).unwrap();
        let theme = LocalIcons::load(d.path(), false);
        let (base, a) = theme.selected(NativeAppIcon::Files, false).unwrap();
        let (alt, b) = theme.selected(NativeAppIcon::Files, true).unwrap();
        assert_ne!(base, alt);
        assert_ne!(a.data(), b.data());
        assert_eq!(
            theme.selected(NativeAppIcon::Notes, true).unwrap().0,
            NativeAppIcon::Notes.index(false)
        );
        assert!(theme.selected(NativeAppIcon::Settings, false).is_none());
        assert!(theme.selected(NativeAppIcon::Settings, true).is_some());
        // Editing the explicit local file after load never changes the
        // process snapshot or causes a new read during painting.
        fs::remove_file(d.path().join("files.png")).unwrap();
        let mut p = Pixmap::new(64, 64).unwrap();
        assert!(theme.paint(
            &mut p,
            NativeAppIcon::Files,
            false,
            Box2::at(0., 0., 48., 48.),
            1
        ));
        assert!(p.pixel(24, 24).unwrap().red() > 150);
    }
    #[test]
    fn themed_native_app_wins_in_both_appearances_and_missing_keeps_original() {
        let d = private();
        let red = png(Color::from_rgba8(245, 40, 25, 255), 64, 64);
        let blue = png(Color::from_rgba8(20, 50, 240, 255), 64, 64);
        fs::write(d.path().join("files.png"), &red).unwrap();
        fs::write(d.path().join("files-dark.png"), &blue).unwrap();
        fs::write(d.path().join("notes.png"), &red).unwrap();
        let green = Arc::new(
            Pixmap::decode_png(&png(Color::from_rgba8(30, 220, 80, 255), 64, 64)).unwrap(),
        );
        let mut keys = vec![];
        let theme = LocalIcons::load_preferred(Some(d.path()), false, |app| {
            keys.push(app.colloid_key());
            (app == NativeAppIcon::Files).then(|| green.clone())
        });
        assert_eq!(keys, ["file-manager", "notes", "systemsettings", "utilities-system-monitor"]);
        for dark in [false, true] {
            assert!(Arc::ptr_eq(
                theme.selected(NativeAppIcon::Files, dark).unwrap().1,
                &green
            ));
            assert_eq!(
                theme
                    .selected(NativeAppIcon::Notes, dark)
                    .unwrap()
                    .1
                    .pixel(32, 32)
                    .unwrap()
                    .red(),
                245
            );
            assert!(theme.selected(NativeAppIcon::Settings, dark).is_none());
        }
        let no_local = LocalIcons::load_preferred(None, false, |_| Some(green.clone()));
        assert!(
            NativeAppIcon::ALL
                .into_iter()
                .all(|a| no_local.selected(a, true).is_some())
        );
    }
    #[test]
    fn invalid_missing_symlink_socket_and_public_dir_fail_closed() {
        let d = private();
        let other = private();
        let bytes = png(Color::from_rgba8(150, 50, 10, 255), 64, 64);
        fs::write(other.path().join("real.png"), bytes).unwrap();
        symlink(other.path().join("real.png"), d.path().join("files.png")).unwrap();
        fs::write(d.path().join("notes.png"), b"not png").unwrap();
        let _socket = UnixListener::bind(d.path().join("settings.png")).unwrap();
        let theme = LocalIcons::load(d.path(), false);
        assert!(theme.images.iter().all(Option::is_none));
        let indirect = d.path().join("link");
        symlink(other.path(), &indirect).unwrap();
        assert!(private_directory(&indirect).is_none());
        assert!(private_directory(Path::new("relative")).is_none());
        fs::set_permissions(other.path(), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(private_directory(other.path()).is_none());
        assert!(
            LocalIcons::load(Path::new("/nonexistent/veyra/test"), false)
                .images
                .iter()
                .all(Option::is_none)
        );
    }
    #[test]
    fn external_override_is_fixed_private_and_revision_bound() {
        let directory = private();
        let name = directory.path().join("blender.png");
        assert!(LocalBlenderIcon::open_in(directory.path()).is_none());
        let art = png(Color::from_rgba8(240, 80, 25, 255), 128, 128);
        std::fs::write(&name, art).unwrap();
        let first = LocalBlenderIcon::open_in(directory.path()).unwrap();
        let image = first.raster(128).unwrap();
        assert_eq!(image.width(), 128);
        let same = LocalBlenderIcon::open_in(directory.path()).unwrap();
        assert!(same.stamp == first.stamp);
        // Atomic replacement is a new identity; a previously opened
        // descriptor never switches to another file's pixels.
        let replacement = directory.path().join("replace.png");
        std::fs::write(
            &replacement,
            png(Color::from_rgba8(20, 96, 188, 255), 128, 128),
        )
        .unwrap();
        std::fs::rename(&replacement, &name).unwrap();
        let second = LocalBlenderIcon::open_in(directory.path()).unwrap();
        assert!(first.stamp != second.stamp);
        assert_ne!(second.raster(128).unwrap(), image);
        std::fs::remove_file(&name).unwrap();
        std::os::unix::fs::symlink(&replacement, &name).unwrap();
        assert!(LocalBlenderIcon::open_in(directory.path()).is_none());
    }

    #[test]
    fn png_preflight_rejects_oversized_dimensions_invalid_and_no_transparency() {
        let bytes = png(Color::from_rgba8(80, 100, 140, 255), 64, 64);
        let mut huge = bytes.clone();
        huge[16..20].copy_from_slice(&2048u32.to_be_bytes());
        assert!(decode(&huge).is_none());
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert!(decode(&trailing).is_none());
        let mut opaque = Pixmap::new(32, 32).unwrap();
        opaque.fill(Color::from_rgba8(5, 6, 7, 255));
        assert!(decode(&opaque.encode_png().unwrap()).is_none());
        assert!(decode(&[0u8; 16]).is_none());
        assert!(decode(&bytes).is_some());
    }
    #[test]
    fn srgb_tagged_or_untagged_accepted_display_p3_and_unknown_icc_rejected() {
        fn tag(bytes: &[u8], kind: [u8; 4], payload: &[u8]) -> Vec<u8> {
            let mut chunk = Vec::new();
            chunk.extend_from_slice(&(payload.len() as u32).to_be_bytes());
            chunk.extend_from_slice(&kind);
            chunk.extend_from_slice(payload);
            let mut crc = 0xffff_ffffu32;
            for &b in &chunk[4..] {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    crc = if crc & 1 != 0 {
                        0xedb8_8320 ^ (crc >> 1)
                    } else {
                        crc >> 1
                    };
                }
            }
            chunk.extend_from_slice(&(!crc).to_be_bytes());
            let mut data = bytes[..33].to_vec();
            data.extend_from_slice(&chunk);
            data.extend_from_slice(&bytes[33..]);
            data
        }
        let bytes = png(Color::from_rgba8(80, 100, 140, 255), 64, 64);
        assert!(decode(&bytes).is_some());
        assert!(decode(&tag(&bytes, *b"sRGB", &[0])).is_some());
        assert!(decode(&tag(&bytes, *b"cICP", &[1, 13, 0, 1])).is_some());
        assert!(decode(&tag(&bytes, *b"cICP", &[12, 13, 0, 1])).is_none());
        assert!(decode(&tag(&bytes, *b"iCCP", b"Unknown\0\0broken")).is_none());
    }
    #[test]
    fn half_area_mips_preserve_fine_checkerboard_and_alpha() {
        let mut source = Pixmap::new(64, 64).unwrap();
        for y in 0..64usize {
            for x in 0..64usize {
                let i = (y * 64 + x) * 4;
                let v = if (x + y) % 2 == 0 { 220 } else { 0 };
                source.data_mut()[i..i + 4].copy_from_slice(&[v, v, v, 220]);
            }
        }
        let h = half_area(&source).unwrap();
        assert!(h.data().chunks_exact(4).all(|p| p == [110, 110, 110, 220]));
        let mips = source_mips(&Arc::new(source));
        assert_eq!(mips.last().unwrap().width(), 8);
        assert!(
            mips.last()
                .unwrap()
                .data()
                .chunks_exact(4)
                .all(|p| p == [110, 110, 110, 220])
        );
    }
    #[test]
    fn native_one_two_x_keep_true_aspect_gutter_and_premultiplication() {
        let d = private();
        fs::write(
            d.path().join("files.png"),
            png(Color::from_rgba8(180, 80, 40, 220), 320, 160),
        )
        .unwrap();
        let theme = LocalIcons::load(d.path(), false);
        for scale in [1, 2] {
            let mut p = Pixmap::new(80 * scale, 80 * scale).unwrap();
            assert!(theme.paint(
                &mut p,
                NativeAppIcon::Files,
                false,
                Box2::at(8., 8., 48., 48.),
                scale
            ));
            assert_eq!(p.pixel(8 * scale, 8 * scale).unwrap().alpha(), 0);
            let center = p.pixel(32 * scale, 32 * scale).unwrap();
            assert!(center.alpha() > 190);
            assert_eq!(p.pixel(32 * scale, 15 * scale).unwrap().alpha(), 0); // aspect-fit vertical gutter
            assert!(
                p.data()
                    .chunks_exact(4)
                    .all(|c| c[..3].iter().all(|v| *v <= c[3]))
            );
        }
        for size in 8..=180 {
            let mut dest = Pixmap::new(200, 200).unwrap();
            assert!(theme.paint(
                &mut dest,
                NativeAppIcon::Files,
                false,
                Box2::at(0., 0., size as f32, size as f32),
                1
            ));
        }
        let cache = theme.cache.lock().unwrap();
        assert!(cache.entries.len() <= RASTER_CACHE_ENTRIES && cache.bytes <= RASTER_CACHE_BYTES);
    }
}
