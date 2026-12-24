//! Explicitly opted-in, read-only, finite Colloid artwork pack.
//!
//! No desktop theme search, symlink traversal, runtime SVG, arbitrary path
//! hints, or system glyph replacement. The pack producer exports bounded
//! sRGB RGBA PNGs from pinned upstream artwork; the consumer only reads fixed
//! category/key combinations. Hits and misses remain cached for the process.
use crate::{Box2, Pixmap};
use std::{
    ffi::{CString, OsStr},
    fs::{File, Metadata},
    io::Read,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Component, Path},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};
use tiny_skia::{FilterQuality, PixmapPaint, Transform};

pub const DIR_ENV: &str = "VEYRA_COLLOID_ICON_THEME";
const FILE_MAX_SIDE: u32 = 256;
const APP_MAX_SIDE: u32 = 320;
const PNG_MAX_BYTES: usize = 2 * 1024 * 1024;
// Independent process lifetime bound includes full decoded RGBA + file-art
// mipmaps, both themes; never allocate/cache by arbitrary user filename.
const CACHE_MAX_BYTES: usize = 24 * 1024 * 1024;
const PLACES_KEYS: &[&str] = &[
    "folder",
    "folder-home",
    "folder-desktop",
    "folder-documents",
    "folder-download",
    "folder-pictures",
    "folder-music",
    "folder-videos",
    "folder-publicshare",
    "folder-templates",
    "trash",
    "trash-full",
];
const MIME_KEYS: &[&str] = &[
    "application-octet-stream",
    "text-x-generic",
    "text-x-script",
    "image-x-generic",
    "application-pdf",
    "application-x-archive",
    "package-x-generic",
    "audio-x-generic",
    "video-x-generic",
    "x-office-document",
    "x-office-spreadsheet",
    "x-office-presentation",
    "application-x-executable",
    "application-x-desktop",
    "font-x-generic",
    "application-x-cd-image",
];
// Exact verified desktop Icon tokens for the approved finite pack. Do NOT
// accept an AppId/display name or use a caller-controlled string as a path.
// Private Colloid app art is preferred for matched identities and built-in
// application roles. qv4l2/qvidcap are deliberately not mapped to
// Colloid's unrelated mpv lookalike aliases.
const APP_KEYS: &[&str] = &[
    "antigravity",
    "antigravity-ide",
    "blender",
    "firefox",
    "firefox-beta",
    "firefox-nightly",
    "firefox-developer-icon",
    "google-chrome",
    "chatgpt",
    "hwloc",
    "pinentry",
    "file-manager",
    "notes",
    "terminal",
    "systemsettings",
    "utilities-system-monitor",
];
fn canonical_app_key(name: &str) -> Option<&'static str> {
    // The pinned exported pack's approved alias groups are byte-identical
    // (SHA-256 verified). Distinct browser editions and Antigravity IDE
    // keep their own actual artwork, and no unrelated aliases are accepted.
    let key = match name {
        "Blender" | "org.blender.Blender" | "org.blender.BlenderLTS" => "blender",
        "mozilla-firefox" | "org.mozilla.Firefox" | "firefox-esr" => "firefox",
        "org.mozilla.FirefoxBeta" => "firefox-beta",
        "org.mozilla.FirefoxNightly" => "firefox-nightly",
        "org.mozilla.FirefoxDeveloperEdition" => "firefox-developer-icon",
        "chrome" | "com.google.Chrome" | "googlechrome" => "google-chrome",
        "system-settings" => "systemsettings",
        _ => name,
    };
    APP_KEYS.iter().copied().find(|&allowed| allowed == key)
}

/// Open a path component-by-component through stable directory fds. No
/// intermediate/final symlink, no parent traversal. Only the chosen final
/// root must be owned and private (ancestors such as /home may be shared).
fn absolute_directory(path: &Path, private: bool) -> Option<File> {
    let bytes = path.as_os_str().as_bytes();
    if !path.is_absolute()
        || bytes.len() > 4096
        || bytes.split(|&c| c == b'/').any(|c| c == b"." || c == b"..")
    {
        return None;
    }
    let mut parts = path.components();
    if parts.next() != Some(Component::RootDir) {
        return None;
    }
    // SAFETY: fixed root, valid flags, returned fd owned exactly once.
    let fd = unsafe {
        libc::open(
            c"/".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        return None;
    }
    // SAFETY: successful open returned a new owned fd.
    let mut dir = unsafe { File::from_raw_fd(fd) };
    let mut n = 0;
    for part in parts {
        let Component::Normal(name) = part else {
            return None;
        };
        n += 1;
        if n > 64 {
            return None;
        }
        dir = open_directory(&dir, name)?;
    }
    let meta = dir.metadata().ok()?;
    (n > 0 && owned_directory(&meta, private)).then_some(dir)
}
fn open_directory(parent: &File, name: &OsStr) -> Option<File> {
    let name = CString::new(name.as_bytes()).ok()?;
    // SAFETY: parent fd owned, fixed NUL terminated single component.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        return None;
    }
    // SAFETY: successful openat returned owned directory fd.
    Some(unsafe { File::from_raw_fd(fd) })
}
fn owned_directory(meta: &Metadata, private: bool) -> bool {
    let mode = if private { 0o077 } else { 0o022 };
    meta.is_dir() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & mode == 0
}
fn private_child(parent: &File, name: &'static str) -> Option<File> {
    let child = open_directory(parent, OsStr::new(name))?;
    owned_directory(&child.metadata().ok()?, true).then_some(child)
}
fn same_file(a: &Metadata, b: &Metadata) -> bool {
    b.is_file()
        && a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.uid() == b.uid()
        && a.mode() == b.mode()
        && a.nlink() == b.nlink()
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}
fn read_regular(parent: &File, name: &str, max_bytes: usize, private: bool) -> Option<Vec<u8>> {
    // Single filename only, no traversal/absolute paths, even if future
    // callers are changed. Asset names are separately fixed allowlisted.
    if name.is_empty() || name.len() > 128 || name.contains('/') || name == "." || name == ".." {
        return None;
    }
    let name = CString::new(name).ok()?;
    let mut before = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: live parent fd, fixed single NUL name, writable stat buffer.
    if unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            before.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return None;
    }
    // SAFETY: successful fstatat initialized the buffer.
    let old = unsafe { before.assume_init() };
    let disallowed = if private { 0o077 } else { 0o022 };
    if old.st_mode & libc::S_IFMT != libc::S_IFREG
        || old.st_uid != unsafe { libc::geteuid() }
        || old.st_mode & disallowed != 0
        || old.st_size <= 0
        || old.st_size as u64 > max_bytes as u64
        || (private && old.st_nlink != 1)
    {
        return None;
    }
    // SAFETY: single allowlisted filename under a stable directory fd.
    // O_NONBLOCK prevents blocking if a malicious replacement is a FIFO.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return None;
    }
    // SAFETY: newly owned fd.
    let file = unsafe { File::from_raw_fd(fd) };
    let m = file.metadata().ok()?;
    if !m.is_file()
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & disallowed != 0
        || m.len() == 0
        || m.len() > max_bytes as u64
        || m.dev() != old.st_dev
        || m.ino() != old.st_ino
        || m.len() != old.st_size as u64
        || (private && m.nlink() != 1)
    {
        return None;
    }
    let mut data = Vec::with_capacity(m.len() as usize);
    (&file)
        .take(max_bytes as u64 + 1)
        .read_to_end(&mut data)
        .ok()?;
    (data.len() == m.len() as usize && same_file(&m, &file.metadata().ok()?)).then_some(data)
}

/// Read *only* the bounded, owned XDG role config from a stable config dir.
/// No general user file/content lookup is performed by file-art classification.
pub(crate) fn read_user_dirs_config(path: &Path) -> Option<Vec<u8>> {
    let directory = absolute_directory(path, false)?;
    read_regular(&directory, "user-dirs.dirs", 16 * 1024, false)
}

fn png_dimensions(bytes: &[u8], max_side: u32) -> Option<(u32, u32)> {
    const HEADER: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR";
    if bytes.len() > PNG_MAX_BYTES || !bytes.starts_with(HEADER) {
        return None;
    }
    let w = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
    let h = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
    if !(1..=max_side).contains(&w)
        || !(1..=max_side).contains(&h)
        || bytes.get(24..29)? != [8, 6, 0, 0, 0] && bytes.get(24..29)? != [8, 6, 0, 0, 1]
    {
        return None;
    }
    // Refuse animation, arbitrary color transforms/profiles and unbounded
    // decoding before tiny-skia sees the raster. Only static standard sRGB
    // straight RGBA, converted by decoder to premultiplied RGBA.
    let mut pos = 8usize;
    let mut saw_idat = false;
    while pos < bytes.len() {
        let len =
            u32::from_be_bytes(bytes.get(pos..pos.checked_add(4)?)?.try_into().ok()?) as usize;
        let kind = bytes.get(pos + 4..pos + 8)?;
        let end = pos.checked_add(12)?.checked_add(len)?;
        if end > bytes.len() || matches!(kind, b"acTL" | b"fcTL" | b"fdAT") {
            return None;
        }
        let payload = &bytes[pos + 8..end - 4];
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
            b"IDAT" => saw_idat = true,
            b"IEND" => return (saw_idat && len == 0 && end == bytes.len()).then_some((w, h)),
            _ => {}
        }
        pos = end;
    }
    None
}
fn decode(bytes: &[u8], max_side: u32) -> Option<Pixmap> {
    let size = png_dimensions(bytes, max_side)?;
    let p = Pixmap::decode_png(bytes).ok()?;
    if (p.width(), p.height()) != size
        || !p.data().chunks_exact(4).any(|s| s[3] > 0)
        || p.data()
            .chunks_exact(4)
            .any(|s| s[..3].iter().any(|&v| v > s[3]))
    {
        return None;
    }
    Some(p)
}
fn half_area(source: &Pixmap) -> Option<Pixmap> {
    let (w, h) = (source.width(), source.height());
    if w < 2 || h < 2 || w % 2 != 0 || h % 2 != 0 {
        return None;
    }
    let (nw, nh) = (w / 2, h / 2);
    let mut dst = Pixmap::new(nw, nh)?;
    let src = source.data();
    let stride = w as usize * 4;
    for y in 0..nh as usize {
        for x in 0..nw as usize {
            let i = y * 2 * stride + x * 8;
            let j = (y * nw as usize + x) * 4;
            for c in 0..4 {
                let sum = u16::from(src[i + c])
                    + u16::from(src[i + 4 + c])
                    + u16::from(src[i + stride + c])
                    + u16::from(src[i + stride + 4 + c]);
                dst.data_mut()[j + c] = ((sum + 2) / 4) as u8;
            }
        }
    }
    Some(dst)
}

#[derive(Debug)]
struct Artwork {
    original: Arc<Pixmap>,
    mips: Vec<Pixmap>,
    bytes: usize,
}
impl Artwork {
    fn new(original: Pixmap, file_art: bool) -> Self {
        let mut bytes = original.data().len();
        let mut mips = Vec::new();
        if file_art {
            // Whole transparent canvas, exact premultiplied 2x2 area mips.
            // Files grid/list and Spotlight have different physical sizes.
            let mut cur = &original;
            while cur.width().max(cur.height()) > 16 {
                let Some(next) = half_area(cur) else {
                    break;
                };
                bytes += next.data().len();
                mips.push(next);
                cur = mips.last().unwrap();
            }
        }
        Self {
            original: Arc::new(original),
            mips,
            bytes,
        }
    }
    fn paint(&self, target: &mut Pixmap, bounds: Box2, scale: u32) -> bool {
        if !(1..=4).contains(&scale)
            || ![bounds.x, bounds.y, bounds.w, bounds.h]
                .into_iter()
                .all(f32::is_finite)
            || bounds.w <= 0.
            || bounds.h <= 0.
            || bounds.w > 2048.
            || bounds.h > 2048.
        {
            return false;
        }
        let s = scale as f32;
        let (w, h) = (bounds.w * s, bounds.h * s);
        let f = (w / self.original.width() as f32).min(h / self.original.height() as f32);
        let desired = self.original.width().max(self.original.height()) as f32 * f;
        let mut raster = self.original.as_ref();
        for mip in &self.mips {
            if mip.width().max(mip.height()) as f32 >= desired {
                raster = mip;
            } else {
                break;
            }
        }
        let (rw, rh) = (raster.width() as f32, raster.height() as f32);
        let k = (w / rw).min(h / rh);
        let left = bounds.x * s + (w - rw * k) * 0.5;
        let top = bounds.y * s + (h - rh * k) * 0.5;
        if ![k, left, top].into_iter().all(f32::is_finite) {
            return false;
        }
        target.draw_pixmap(
            0,
            0,
            raster.as_ref(),
            &PixmapPaint {
                quality: FilterQuality::Bilinear,
                ..PixmapPaint::default()
            },
            Transform::from_row(k, 0., 0., k, left, top),
            None,
        );
        true
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Category {
    Places,
    Mimetypes,
    Apps,
}
struct Family {
    dir: Option<File>,
    dark_dir: Option<File>,
    keys: &'static [&'static str],
    light: Vec<OnceLock<Option<Arc<Artwork>>>>,
    dark: Vec<OnceLock<Option<Arc<Artwork>>>>,
    file_art: bool,
}
impl Family {
    fn new(
        root: &File,
        dir: &'static str,
        dark_dir: &'static str,
        keys: &'static [&'static str],
        file_art: bool,
    ) -> Self {
        Self {
            dir: private_child(root, dir),
            dark_dir: private_child(root, dark_dir),
            keys,
            light: (0..keys.len()).map(|_| OnceLock::new()).collect(),
            dark: (0..keys.len()).map(|_| OnceLock::new()).collect(),
            file_art,
        }
    }
    fn one(&self, index: usize, dark: bool, budget: &AtomicUsize) -> Option<Arc<Artwork>> {
        let (dir, cell) = if dark {
            (self.dark_dir.as_ref()?, self.dark.get(index)?)
        } else {
            (self.dir.as_ref()?, self.light.get(index)?)
        };
        cell.get_or_init(|| {
            let name = self.keys.get(index)?;
            let filename = format!("{name}.png"); // only compile-time fixed keys
            let bytes = read_regular(dir, &filename, PNG_MAX_BYTES, true)?;
            let image = decode(
                &bytes,
                if self.file_art {
                    FILE_MAX_SIDE
                } else {
                    APP_MAX_SIDE
                },
            )?;
            let art = Artwork::new(image, self.file_art);
            // Bound retained decoded raster bytes even if every optional
            // dark variant exists. Cache a miss instead of repeated IO.
            let mut used = budget.load(Ordering::Relaxed);
            loop {
                let next = used
                    .checked_add(art.bytes)
                    .filter(|&v| v <= CACHE_MAX_BYTES)?;
                match budget.compare_exchange_weak(used, next, Ordering::Relaxed, Ordering::Relaxed)
                {
                    Ok(_) => break,
                    Err(observed) => used = observed,
                }
            }
            Some(Arc::new(art))
        })
        .clone()
    }
    fn icon(&self, key: &str, dark: bool, budget: &AtomicUsize) -> Option<Arc<Artwork>> {
        let i = self.keys.iter().position(|&v| v == key)?;
        if dark && let Some(art) = self.one(i, true, budget) {
            return Some(art);
        }
        self.one(i, false, budget)
    }
    fn preload(&self, budget: &AtomicUsize) {
        for i in 0..self.keys.len() {
            let _ = self.one(i, false, budget);
            if self.dark_dir.is_some() {
                let _ = self.one(i, true, budget);
            }
        }
    }
}
struct Pack {
    places: Family,
    mimetypes: Family,
    apps: Family,
    budget: AtomicUsize,
}
impl Pack {
    fn open_in(path: &Path) -> Option<Self> {
        let root = absolute_directory(path, true)?;
        let places = Family::new(&root, "places", "places-dark", PLACES_KEYS, true);
        let mimetypes = Family::new(&root, "mimetypes", "mimetypes-dark", MIME_KEYS, true);
        let apps = Family::new(&root, "apps", "apps-dark", APP_KEYS, false);
        if places.dir.is_none()
            && places.dark_dir.is_none()
            && mimetypes.dir.is_none()
            && mimetypes.dark_dir.is_none()
            && apps.dir.is_none()
            && apps.dark_dir.is_none()
        {
            return None;
        }
        Some(Self {
            places,
            mimetypes,
            apps,
            budget: AtomicUsize::new(0),
        })
    }
    fn family(&self, category: Category) -> &Family {
        match category {
            Category::Places => &self.places,
            Category::Mimetypes => &self.mimetypes,
            Category::Apps => &self.apps,
        }
    }
    fn icon(&self, category: Category, key: &str, dark: bool) -> Option<Arc<Artwork>> {
        self.family(category).icon(key, dark, &self.budget)
    }
}
fn pack() -> Option<&'static Pack> {
    static CACHE: OnceLock<Option<Pack>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let root = std::env::var_os(DIR_ENV)?;
            Pack::open_in(Path::new(&root))
        })
        .as_ref()
}
/// Explicit opt-in and safely opened pack. Absent env keeps every previous
/// visual path; no system/theme discovery as a fallback.
pub fn enabled() -> bool {
    pack().is_some()
}
/// Call once before serving Files/Spotlight frames; finite file-art assets
/// and exact known folder roles prepared. Apps are fetched by the resolver
/// worker only as authenticated identities are needed.
pub fn preload_file_art() {
    let Some(pack) = pack() else {
        return;
    };
    crate::file_art::preload_roles();
    pack.places.preload(&pack.budget);
    pack.mimetypes.preload(&pack.budget);
}
pub fn preload() {
    preload_file_art();
    if enabled() {
        crate::local_app_icons::preload_native_icons();
    }
}
/// Authenticated app resolver must already have matched the real desktop
/// identity. An opaque application-provided string is not authorization.
/// No arbitrary path/name fallback, and no recolor of an app's source logo.
pub fn app_icon(key: &str) -> Option<Arc<Pixmap>> {
    let key = canonical_app_key(key)?;
    Some(pack()?.icon(Category::Apps, key, false)?.original.clone())
}
pub(crate) fn paint(
    category: Category,
    key: &str,
    dark: bool,
    target: &mut Pixmap,
    bounds: Box2,
    scale: u32,
) -> bool {
    let Some(art) = pack().and_then(|p| p.icon(category, key, dark)) else {
        return false;
    };
    art.paint(target, bounds, scale)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };
    fn private_dir(path: &Path) {
        fs::create_dir_all(path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fn save(path: &Path, rgba: [u8; 4]) {
        let mut p = Pixmap::new(256, 128).unwrap();
        for y in 32..96 {
            for x in 32..224 {
                let i = (y * 256 + x) * 4;
                p.data_mut()[i..i + 4].copy_from_slice(&rgba);
            }
        }
        p.save_png(path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    #[test]
    fn pack_fixed_names_cache_hits_misses_and_dark_fallback() {
        let tmp = tempfile::tempdir().unwrap();
        private_dir(tmp.path());
        private_dir(&tmp.path().join("places"));
        private_dir(&tmp.path().join("places-dark"));
        let folder = tmp.path().join("places/folder.png");
        save(&folder, [50, 100, 200, 255]);
        let pack = Pack::open_in(tmp.path()).unwrap();
        let a = pack.icon(Category::Places, "folder", false).unwrap();
        assert_eq!(a.original.pixel(100, 64).unwrap().blue(), 200);
        assert!(Arc::ptr_eq(
            &a,
            &pack.icon(Category::Places, "folder", true).unwrap()
        ));
        assert!(pack.icon(Category::Places, "../folder", false).is_none());
        assert!(pack.icon(Category::Places, "unknown.svg", false).is_none());
        assert!(pack.icon(Category::Places, "folder-music", false).is_none());
        save(&tmp.path().join("places/folder-music.png"), [1, 2, 3, 255]);
        assert!(pack.icon(Category::Places, "folder-music", false).is_none()); // cached miss
        save(&folder, [200, 4, 5, 255]);
        assert!(Arc::ptr_eq(
            &a,
            &pack.icon(Category::Places, "folder", false).unwrap()
        )); // immutable generation
    }
    #[test]
    fn refuse_links_nonprivate_and_wrong_asset_keys() {
        let tmp = tempfile::tempdir().unwrap();
        private_dir(tmp.path());
        private_dir(&tmp.path().join("places"));
        let safe = tmp.path().join("source.png");
        save(&safe, [20, 40, 60, 255]);
        symlink(&safe, tmp.path().join("places/folder.png")).unwrap();
        fs::hard_link(&safe, tmp.path().join("places/folder-music.png")).unwrap();
        let public = tmp.path().join("places/folder-desktop.png");
        save(&public, [20, 40, 60, 255]);
        fs::set_permissions(&public, fs::Permissions::from_mode(0o644)).unwrap();
        let pack = Pack::open_in(tmp.path()).unwrap();
        for key in [
            "folder",
            "folder-music",
            "folder-desktop",
            "places/folder",
            "/tmp/folder",
        ] {
            assert!(pack.icon(Category::Places, key, false).is_none());
        }
        let link = tmp.path().join("link");
        symlink(tmp.path(), &link).unwrap();
        assert!(Pack::open_in(&link).is_none());
        assert!(Pack::open_in(&tmp.path().join("places/..")).is_none());
        assert!(canonical_app_key("../firefox").is_none());
        assert_eq!(canonical_app_key("org.mozilla.Firefox"), Some("firefox"));
        assert!(canonical_app_key("org.mozilla.firefox").is_none());
        assert!(canonical_app_key("qv4l2").is_none());
    }
    #[test]
    fn file_art_keeps_aspect_and_alpha_at_native_scales() {
        let tmp = tempfile::tempdir().unwrap();
        private_dir(tmp.path());
        private_dir(&tmp.path().join("places"));
        save(&tmp.path().join("places/folder.png"), [40, 90, 180, 255]);
        let pack = Pack::open_in(tmp.path()).unwrap();
        let art = pack.icon(Category::Places, "folder", false).unwrap();
        for scale in [1, 2] {
            let mut out = Pixmap::new(100 * scale, 100 * scale).unwrap();
            assert!(art.paint(&mut out, Box2::at(10., 10., 80., 80.), scale));
            let mut lo = (u32::MAX, u32::MAX);
            let mut hi = (0, 0);
            for y in 0..out.height() {
                for x in 0..out.width() {
                    let p = out.pixel(x, y).unwrap();
                    if p.alpha() > 128 {
                        lo = (lo.0.min(x), lo.1.min(y));
                        hi = (hi.0.max(x + 1), hi.1.max(y + 1));
                    }
                }
            }
            // Source visible aspect192:64=3:1, square target cannot stretch it.
            assert!(((hi.0 - lo.0) as f32 / (hi.1 - lo.1) as f32 - 3.).abs() < 0.16);
            assert_eq!(out.pixel(50 * scale, 50 * scale).unwrap().blue(), 180);
            assert_eq!(out.pixel(5 * scale, 5 * scale).unwrap().alpha(), 0);
            assert!(
                out.data()
                    .chunks_exact(4)
                    .all(|p| p[..3].iter().all(|&c| c <= p[3]))
            );
        }
    }
    #[test]
    fn bundled_core_pack_is_decodable_with_private_runtime_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/colloid-core");
        let root = temp.path().join("core");
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        for family in ["apps", "places", "places-dark", "mimetypes"] {
            let dir = root.join(family);
            std::fs::create_dir(&dir).unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
            for f in std::fs::read_dir(src.join(family)).unwrap() {
                let f=f.unwrap();
                let dst=dir.join(f.file_name());
                std::fs::copy(f.path(),&dst).unwrap();
                std::fs::set_permissions(dst,std::fs::Permissions::from_mode(0o600)).unwrap();
            }
        }
        let pack=Pack::open_in(&root).unwrap();
        for (category, keys) in [
            (Category::Apps, &["file-manager","notes","terminal","systemsettings"][..]),
            (Category::Places, PLACES_KEYS),
            (Category::Mimetypes, MIME_KEYS),
        ] {
            for key in keys {
                assert!(pack.icon(category,key,false).is_some(),"Missing approved core asset {key}");
            }
        }
        assert!(pack.icon(Category::Places,"trash",true).is_some());
        assert!(pack.icon(Category::Places,"trash-full",true).is_some());
        assert!(pack.icon(Category::Apps,"firefox",false).is_none());
    }
    #[test]
    #[ignore = "explicit opted-in private pack validation"]
    fn probe_explicit_colloid_pack() {
        let root = std::env::var_os(DIR_ENV).expect("explicit private pack");
        let pack = Pack::open_in(Path::new(&root)).unwrap();
        for (category, keys) in [
            (Category::Places, PLACES_KEYS),
            (Category::Mimetypes, MIME_KEYS),
            (Category::Apps, APP_KEYS),
        ] {
            for &key in keys {
                assert!(
                    pack.icon(category, key, false).is_some(),
                    "required asset {key}"
                );
            }
        }
        let f = pack
            .icon(Category::Apps, canonical_app_key("firefox").unwrap(), false)
            .unwrap();
        let alias = pack
            .icon(
                Category::Apps,
                canonical_app_key("org.mozilla.Firefox").unwrap(),
                false,
            )
            .unwrap();
        assert!(Arc::ptr_eq(&f, &alias));
        pack.places.preload(&pack.budget);
        pack.mimetypes.preload(&pack.budget);
        println!(
            "bounded decoded pack bytes {}",
            pack.budget.load(Ordering::Relaxed)
        );
    }

    #[test]
    fn invalid_png_dimensions_and_metadata_rejected() {
        let p = Pixmap::new(8, 8).unwrap().encode_png().unwrap();
        let mut bad = p.clone();
        bad[16..20].copy_from_slice(&1024u32.to_be_bytes());
        assert!(png_dimensions(&bad, FILE_MAX_SIDE).is_none());
        let mut trailing = p;
        trailing.push(0);
        assert!(png_dimensions(&trailing, FILE_MAX_SIDE).is_none());
    }
}
