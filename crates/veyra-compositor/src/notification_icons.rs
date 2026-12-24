//! Bounded installed application artwork. Used only on background workers.
use crate::spotlight_apps::AppEntry;
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, Metadata, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use resvg::usvg;
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};
use veyra_shell::{App, NotificationIcon};
use veyra_ui::{
    external_app_icons::{normalize_authored_theme_icon, normalize_external_icon},
    local_app_icons::{ExternalIconStamp, LocalBlenderIcon, TRACE_ENV},
};

pub(crate) fn installer_icon()->Option<NotificationIcon>{
    let p=veyra_ui::installer_art::dock_tile(NotificationIcon::MAX_APP_SIDE)?;
    NotificationIcon::from_app_canvas_rgba8(p.width(),p.take())
}
const MAX_TOKEN: usize = 96;
const MAX_DESKTOP: usize = 96 * 1024;
const MAX_PNG: usize = 1024 * 1024;
const MAX_PNG_SIDE: u32 = 512;
const MAX_SVG: usize = 256 * 1024;
const SIDE: u32 = NotificationIcon::MAX_APP_SIDE; // Native 2x Switcher canvas.
const NOTICE_SIDE: u32 = NotificationIcon::MAX_SIDE;
const LEGACY_SIDE: u32 = 56;
const CACHE_SIZE: usize = 48;
const CACHE_BYTES: usize = 4 * 1024 * 1024;
const CACHE_AGE: Duration = Duration::from_secs(30);

struct Layout {
    boundary: PathBuf,
    uid: u32,
    desktops: Vec<PathBuf>,
    bin: Vec<PathBuf>,
    absolute_exec: Vec<PathBuf>,
    hicolor: PathBuf,
    pixmaps: PathBuf,
    #[cfg(debug_assertions)]
    dock_fixture: bool,
}

impl Layout {
    fn system() -> Self {
        Self {
            boundary: PathBuf::from("/"),
            uid: 0,
            desktops: ["/usr/local/share/applications", "/usr/share/applications"]
                .map(PathBuf::from)
                .into(),
            bin: ["/usr/local/bin", "/usr/bin"].map(PathBuf::from).into(),
            absolute_exec: ["/usr/local/bin", "/usr/bin", "/usr/lib", "/opt"]
                .map(PathBuf::from)
                .into(),
            hicolor: PathBuf::from("/usr/share/icons/hicolor"),
            pixmaps: PathBuf::from("/usr/share/pixmaps"),
            #[cfg(debug_assertions)]
            dock_fixture: false,
        }
    }

    fn owned(&self, meta: &Metadata) -> bool {
        meta.uid() == self.uid && meta.mode() & 0o022 == 0
    }

    fn directory(&self, path: &Path) -> bool {
        let Ok(relative) = path.strip_prefix(&self.boundary) else {
            return false;
        };
        if relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
        {
            return false;
        }
        for item in path.ancestors() {
            if !fs::symlink_metadata(item).is_ok_and(|meta| meta.is_dir() && self.owned(&meta)) {
                return false;
            }
            if item == self.boundary {
                return true;
            }
        }
        false
    }

    fn read(&self, path: &Path, max: usize) -> Option<Vec<u8>> {
        if !self.directory(path.parent()?) {
            return None;
        }
        let meta = fs::symlink_metadata(path).ok()?;
        if !meta.is_file() || !self.owned(&meta) || meta.len() > max as u64 {
            return None;
        }
        // Refuse symlinks and do not block if a special file replaces the path.
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .ok()?;
        let before = file.metadata().ok()?;
        if !self.owned(&before) || !unchanged(&meta, &before) {
            return None;
        }
        let mut data = Vec::with_capacity(usize::try_from(before.len()).ok()?);
        (&file).take(max as u64 + 1).read_to_end(&mut data).ok()?;
        (data.len() <= max
            && data.len() as u64 == before.len()
            && unchanged(&before, &file.metadata().ok()?))
        .then_some(data)
    }

    fn executable(&self, path: &Path) -> bool {
        #[cfg(debug_assertions)]
        if self.dock_fixture {
            return crate::spotlight_apps::dock_fixture_executable(&self.boundary, path);
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return false;
        };
        if !path.is_absolute()
            || !self.absolute_exec.iter().any(|dir| path.starts_with(dir))
            || !path.parent().is_some_and(|p| self.directory(p))
            || token(name).is_none()
            || generic_launcher(name)
        {
            return false;
        }
        fs::symlink_metadata(path).is_ok_and(|meta| {
            meta.is_file()
                && self.owned(&meta)
                && meta.mode() & 0o111 != 0
                && meta.mode() & 0o6000 == 0
        })
    }
}

fn unchanged(before: &Metadata, after: &Metadata) -> bool {
    after.is_file()
        && before.dev() == after.dev()
        && before.ino() == after.ino()
        && before.len() == after.len()
        && before.mode() == after.mode()
        && before.uid() == after.uid()
        && before.mtime() == after.mtime()
        && before.mtime_nsec() == after.mtime_nsec()
        && before.ctime() == after.ctime()
        && before.ctime_nsec() == after.ctime_nsec()
}

pub(crate) struct VerifiedApplication {
    pub(crate) desktop_id: String,
    pub(crate) dock_app: Option<App>,
    pub(crate) name: Option<String>,
    pub(crate) icon: Option<NotificationIcon>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum ArtworkStyle {
    Canonical,
    NativeRaw,
}

enum IconKey {
    System {
        path: PathBuf,
        meta: Metadata,
        style: ArtworkStyle,
    },
    // Immutable shared source art is its session cache identity, so exact
    // aliases of one canonical source do not multiply normalized rasters.
    Colloid(Arc<Pixmap>),
}
impl IconKey {
    fn same_slot(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::System {
                    path: a, style: s, ..
                },
                Self::System {
                    path: b, style: t, ..
                },
            ) => a == b && s == t,
            (Self::Colloid(a), Self::Colloid(b)) => Arc::ptr_eq(a, b) || a == b,
            _ => false,
        }
    }
}
impl PartialEq for IconKey {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::System { meta: a, .. }, Self::System { meta: b, .. }) => {
                self.same_slot(other) && unchanged(a, b)
            }
            (Self::Colloid(_), Self::Colloid(_)) => self.same_slot(other),
            _ => false,
        }
    }
}

type CacheEntry = (IconKey, Instant, Option<NotificationIcon>);

pub(crate) struct Resolver {
    layout: Layout,
    cache: VecDeque<CacheEntry>,
    local_blender: Option<(ExternalIconStamp, Option<NotificationIcon>)>,
    canonical_side: u32,
}

impl Resolver {
    pub(crate) fn new() -> Self {
        Self {
            layout: Layout::system(),
            cache: VecDeque::new(),
            local_blender: None,
            canonical_side: SIDE,
        }
    }

    /// Notification history only needs a 28px rendered icon; do not retain
    /// hundreds of unique large Switcher rasters in that separate worker.
    /// The source and canonical template are identical at the smaller tier.
    pub(crate) fn notification_resolution(mut self) -> Self {
        self.canonical_side = NOTICE_SIDE;
        self.cache.clear();
        self.local_blender = None;
        self
    }

    /// Search may show a trusted installed application's own icon without
    /// asserting that any notification or client came from that application.
    /// Use the checked entry capability, never a supplied icon name or path.
    pub(crate) fn catalog_icon(&mut self, entry: &AppEntry) -> Option<NotificationIcon> {
        if entry.is_bundled_installer(){entry.revalidate().ok()?;return installer_icon();}
        let name = entry.icon_candidate()?;
        self.icon(token(&name)?, ArtworkStyle::Canonical, |_| {
            entry.verified_blender()
        })
    }

    fn blender_override(&mut self) -> Option<NotificationIcon> {
        let Some(source) = LocalBlenderIcon::open() else {
            self.local_blender = None;
            return None;
        };
        if let Some((stamp, image)) = &self.local_blender
            && *stamp == source.stamp
        {
            return image.clone();
        }
        let side = self.canonical_side;
        let icon = source
            .raster(side)
            .and_then(|image| NotificationIcon::from_app_canvas_rgba8(side, image.take()));
        if icon.is_some()
            && std::env::var_os(TRACE_ENV).as_deref() == Some(std::ffi::OsStr::new("1"))
        {
            eprintln!("external icon app=blender source=local canvas={side}x{side}");
        }
        self.local_blender = Some((source.stamp, icon.clone()));
        icon
    }

    /// Hints find candidate metadata, not identity. Use the installed entry's
    /// Name= and Icon= only when its direct Exec= matches the actual D-Bus sender.
    pub(crate) fn resolve(
        &mut self,
        app_icon: &str,
        desktop_entry: Option<&str>,
        sender_exe: Option<&Path>,
    ) -> Option<VerifiedApplication> {
        let sender = sender_exe.filter(|exe| self.layout.executable(exe))?;
        let sender_name = sender.file_name()?.to_str()?;
        let hint = desktop_entry
            .map(|v| v.strip_suffix(".desktop").unwrap_or(v))
            .and_then(token);
        let app_icon = token(app_icon);
        let ids = if desktop_entry.is_some() {
            // Explicit stale or mismatching application claims get the bell.
            [Some(hint?), None]
        } else {
            [Some(app_icon?), token(sender_name)]
        };
        for (i, id) in ids.into_iter().enumerate() {
            let Some(id) = id else { continue };
            if ids[..i].contains(&Some(id)) {
                continue;
            }
            for dir in &self.layout.desktops {
                let path = dir.join(format!("{id}.desktop"));
                let Some(data) = self.layout.read(&path, MAX_DESKTOP) else {
                    continue;
                };
                let Ok(text) = std::str::from_utf8(&data) else {
                    continue;
                };
                // The first trusted entry owns this ID, as in the
                // catalogue. A different Exec (or a suppressed entry) cannot
                // borrow a canonical ID reserved by the higher-priority root.
                let Some(metadata) = desktop_metadata(text) else {
                    break;
                };
                if self.matches_exec(metadata.exec, sender) {
                    let dock_app = self.dock_app(id, sender);
                    let style = if dock_app.is_some() {
                        ArtworkStyle::NativeRaw
                    } else {
                        ArtworkStyle::Canonical
                    };
                    let icon = metadata.icon.and_then(|icon| {
                        self.icon(icon, style, |resolver| {
                            resolver.verified_blender_source(id, &path, sender)
                        })
                    });
                    return Some(VerifiedApplication {
                        desktop_id: id.to_owned(),
                        dock_app,
                        name: metadata.name.and_then(desktop_name),
                        icon,
                    });
                }
                break;
            }
        }
        None
    }

    fn verified_blender_source(&self, id: &str, desktop: &Path, sender: &Path) -> bool {
        if self.layout.boundary != Path::new("/")
            || self.layout.uid != 0
            || id != "blender"
            || desktop != Path::new("/usr/share/applications/blender.desktop")
            || sender != Path::new("/usr/bin/blender")
            || !self.layout.executable(sender)
        {
            return false;
        }
        // The verified sender already matched exact trusted direct Exec=.
        // Refuse a wrapper/script even at that canonical executable path.
        let Ok(file) = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(sender)
        else {
            return false;
        };
        let Some(meta) = file.metadata().ok() else {
            return false;
        };
        let mut magic = [0; 4];
        meta.is_file()
            && self.layout.owned(&meta)
            && fs::symlink_metadata(sender).is_ok_and(|current| unchanged(&meta, &current))
            && (&file).read_exact(&mut magic).is_ok()
            && magic == *b"\x7fELF"
    }

    fn dock_app(&self, desktop_id: &str, verified_sender: &Path) -> Option<App> {
        // An unrelated trusted application must not acquire the badge of a
        // pinned Veyra app merely by adopting one of its desktop names.
        App::ALL.into_iter().find(|app| {
            desktop_id == app.app_id()
                && self
                    .layout
                    .bin
                    .iter()
                    .any(|dir| verified_sender == dir.join(app.binary()))
        })
    }

    fn matches_exec(&self, exec: &str, sender: &Path) -> bool {
        let mut words = exec.split_ascii_whitespace();
        let Some(program) = words.next() else {
            return false;
        };
        // Drop shell/wrapper/argument-based identities. For now only direct
        // executables with freedesktop field codes (or no arguments) qualify.
        if !words.all(|word| matches!(word, "%f" | "%F" | "%u" | "%U" | "%i" | "%c" | "%k")) {
            return false;
        }
        let path = Path::new(program);
        if path.is_absolute() {
            return path == sender
                && !program.bytes().any(|b| b.is_ascii_control())
                && !program
                    .split('/')
                    .skip(1)
                    .any(|p| p.is_empty() || p == "." || p == "..");
        }
        let Some(program) = token(program) else {
            return false;
        };
        self.layout
            .bin
            .iter()
            .map(|dir| dir.join(program))
            .find(|candidate| self.layout.executable(candidate))
            .is_some_and(|candidate| candidate == sender)
    }

    fn cached(&mut self, key: &IconKey) -> Option<Option<NotificationIcon>> {
        let index = self.cache.iter().position(|(known, _, _)| known == key)?;
        let cached = self.cache.remove(index)?;
        let icon = cached.2.clone();
        self.cache.push_back(cached);
        Some(icon)
    }

    fn remember(&mut self, key: IconKey, now: Instant, icon: Option<NotificationIcon>) {
        self.cache.retain(|(known, _, _)| !known.same_slot(&key));
        let bytes = icon.as_ref().map_or(0, NotificationIcon::raster_bytes);
        let mut used: usize = self
            .cache
            .iter()
            .map(|(_, _, art)| art.as_ref().map_or(0, NotificationIcon::raster_bytes))
            .sum();
        while self.cache.len() >= CACHE_SIZE || used.saturating_add(bytes) > CACHE_BYTES {
            let Some((_, _, old)) = self.cache.pop_front() else {
                break;
            };
            used = used.saturating_sub(old.as_ref().map_or(0, NotificationIcon::raster_bytes));
        }
        if bytes <= CACHE_BYTES {
            self.cache.push_back((key, now, icon));
        }
    }

    fn canonical(&self, source: &Pixmap) -> Option<NotificationIcon> {
        let side = self.canonical_side;
        let image = normalize_external_icon(source, side)?;
        NotificationIcon::from_app_canvas_rgba8(side, image.take())
    }

    fn themed_canvas(&self, source: &Pixmap) -> Option<NotificationIcon> {
        let side = self.canonical_side;
        let image = normalize_authored_theme_icon(source, side)?;
        NotificationIcon::from_app_canvas_rgba8(side, image.take())
    }

    fn icon(
        &mut self,
        name: &str,
        style: ArtworkStyle,
        verified_blender: impl FnOnce(&Self) -> bool,
    ) -> Option<NotificationIcon> {
        let now = Instant::now();
        self.cache.retain(|(key, inserted, _)| {
            matches!(key, IconKey::Colloid(_)) || now.duration_since(*inserted) <= CACHE_AGE
        });
        if style == ArtworkStyle::Canonical
            && let Some(source) = veyra_ui::colloid_icons::app_icon(name)
        {
            let key = IconKey::Colloid(source.clone());
            if let Some(icon) = self.cached(&key) {
                if icon.is_some() {
                    return icon;
                }
            } else {
                let icon = self.themed_canvas(&source);
                if icon.is_some()
                    && std::env::var_os(TRACE_ENV).as_deref() == Some(std::ffi::OsStr::new("1"))
                {
                    let side = self.canonical_side;
                    // The loader only supplies its declared exact public icon tokens.
                    eprintln!("external icon name={name} source=colloid canvas={side}x{side}");
                }
                self.remember(key, now, icon.clone());
                if icon.is_some() {
                    return icon;
                }
            }
        }

        // The explicitly selected theme is authoritative. The exact verified
        // official Blender override is only used if themed art is unavailable.
        if style == ArtworkStyle::Canonical
            && name == "blender"
            && verified_blender(self)
            && let Some(icon) = self.blender_override()
        {
            return Some(icon);
        }

        let png = format!("{name}.png");
        let svg = format!("{name}.svg");
        let sized = |size| {
            self.layout
                .hicolor
                .join(format!("{size}x{size}/apps"))
                .join(&png)
        };
        let mut paths = Vec::with_capacity(20);
        if style == ArtworkStyle::NativeRaw {
            paths.extend([sized(56), sized(64)]);
        }
        paths.push(self.layout.hicolor.join("scalable/apps").join(&svg));
        if style == ArtworkStyle::NativeRaw {
            paths.extend(
                [48, 72, 96, 128, 40, 32, 24, 22, 16, 192, 256, 512]
                    .into_iter()
                    .map(sized),
            );
        } else if self.canonical_side > NOTICE_SIDE {
            paths.extend(
                [
                    320, 512, 256, 192, 128, 96, 72, 64, 56, 48, 40, 32, 24, 22, 16,
                ]
                .into_iter()
                .map(sized),
            );
        } else {
            paths.extend(
                [128, 96, 192, 256, 512, 72, 64, 56, 48, 40, 32, 24, 22, 16]
                    .into_iter()
                    .map(sized),
            );
        }
        paths.push(self.layout.pixmaps.join(png));
        paths.push(self.layout.pixmaps.join(svg));

        for path in paths {
            let is_svg = path.extension().is_some_and(|ext| ext == "svg");
            let max = if is_svg { MAX_SVG } else { MAX_PNG };
            if !path.parent().is_some_and(|p| self.layout.directory(p)) {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_file() || !self.layout.owned(&meta) || meta.len() > max as u64 {
                continue;
            }
            let key = IconKey::System {
                path: path.clone(),
                meta: meta.clone(),
                style,
            };
            if let Some(icon) = self.cached(&key) {
                if icon.is_some() {
                    return icon;
                }
                continue;
            }
            let icon = self
                .layout
                .read(&path, max)
                .filter(|_| fs::symlink_metadata(&path).is_ok_and(|after| unchanged(&meta, &after)))
                .and_then(|data| {
                    if is_svg {
                        decode_svg(
                            &data,
                            if style == ArtworkStyle::NativeRaw {
                                LEGACY_SIDE
                            } else {
                                self.canonical_side
                            },
                        )
                    } else {
                        decode_png(&data)
                    }
                })
                .and_then(|source| match style {
                    ArtworkStyle::Canonical => self.canonical(&source),
                    ArtworkStyle::NativeRaw => {
                        let image =
                            if source.width() == LEGACY_SIDE && source.height() == LEGACY_SIDE {
                                source
                            } else {
                                fit_pixmap(&source, LEGACY_SIDE)?
                            };
                        NotificationIcon::from_premultiplied_rgba8(
                            image.width(),
                            image.height(),
                            image.take(),
                        )
                    }
                });
            self.remember(key, now, icon.clone());
            if icon.is_some() {
                return icon;
            }
        }
        None
    }

    /// Caller has already authenticated the isolated notification demo bus.
    #[cfg(debug_assertions)]
    pub(crate) fn test_xvfb() -> Option<Self> {
        if std::env::var("VEYRA_TEST_XVFB").as_deref() != Ok("1")
            || std::env::var_os("WAYLAND_DISPLAY").is_some()
            || std::env::var_os("WAYLAND_SOCKET").is_some()
        {
            return None;
        }
        let display = std::env::var("DISPLAY").ok()?;
        let display = display.strip_prefix(':')?;
        let (number, screen) = display.split_once('.').unwrap_or((display, "0"));
        if [number, screen]
            .into_iter()
            .any(|n| n.is_empty() || n.len() > 6 || !n.bytes().all(|b| b.is_ascii_digit()))
        {
            return None;
        }
        let original = std::env::var_os("VEYRA_NOTIFICATION_ICON_TEST_ROOT");
        let dock = (std::env::var("VEYRA_DOCK_TEST_CLIENT").as_deref() == Ok("1"))
            .then(|| std::env::var_os("VEYRA_SPOTLIGHT_TEST_APPS"))
            .flatten();
        match (original, dock) {
            (Some(root), None) => {
                let root = PathBuf::from(root);
                if root.parent()? != Path::new("/tmp")
                    || !root
                        .file_name()?
                        .to_str()?
                        .starts_with("veyra-notify-icons.")
                {
                    return None;
                }
                Self::fixture(&root)
            }
            (None, Some(root)) => Self::dock_catalog_fixture(Path::new(&root)),
            _ => None,
        }
    }

    /// This fixture layout is shared only by the debug Xvfb catalogue worker
    /// and the already-attested private notification bus. It never reads a
    /// host application's metadata or artwork.
    #[cfg(debug_assertions)]
    pub(crate) fn dock_catalog_fixture(root: &Path) -> Option<Self> {
        if !crate::spotlight_apps::dock_fixture_root(root) {
            return None;
        }
        let mut resolver = Self::fixture(root)?;
        resolver.layout.desktops = vec![root.to_owned()];
        resolver.layout.bin = vec![root.to_owned()];
        resolver.layout.absolute_exec = vec![root.to_owned()];
        resolver.layout.dock_fixture = true;
        Some(resolver)
    }

    #[cfg(any(test, debug_assertions))]
    fn fixture(root: &Path) -> Option<Self> {
        // SAFETY: geteuid has no inputs or memory effects.
        let uid = unsafe { libc::geteuid() };
        let safe = root.is_absolute()
            && root.canonicalize().ok().as_deref() == Some(root)
            && fs::symlink_metadata(root)
                .is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o077 == 0);
        safe.then(|| Self {
            layout: Layout {
                boundary: root.to_owned(),
                uid,
                desktops: vec![root.join("applications")],
                bin: vec![root.join("bin")],
                absolute_exec: vec![root.join("bin")],
                hicolor: root.join("icons/hicolor"),
                pixmaps: root.join("pixmaps"),
                #[cfg(debug_assertions)]
                dock_fixture: false,
            },
            cache: VecDeque::new(),
            local_blender: None,
            canonical_side: SIDE,
        })
    }
}

fn token(text: &str) -> Option<&str> {
    (!text.is_empty()
        && text.len() <= MAX_TOKEN
        && !text.starts_with('.')
        && !text.contains("..")
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b)))
    .then_some(text)
}

fn generic_launcher(name: &str) -> bool {
    name.starts_with("python")
        || name.starts_with("electron")
        || matches!(
            name,
            "bash"
                | "busybox"
                | "dash"
                | "env"
                | "fish"
                | "flatpak"
                | "busctl"
                | "gdbus"
                | "gjs"
                | "java"
                | "ksh"
                | "lua"
                | "mono"
                | "node"
                | "nodejs"
                | "notify-send"
                | "perl"
                | "php"
                | "ruby"
                | "sh"
                | "snap"
                | "wine"
                | "wine64"
                | "zsh"
        )
}

struct DesktopMetadata<'a> {
    exec: &'a str,
    name: Option<&'a str>,
    icon: Option<&'a str>,
}

fn desktop_metadata(text: &str) -> Option<DesktopMetadata<'_>> {
    let mut active = false;
    let (mut kind, mut exec, mut icon, mut name) = (None, None, None, None);
    let (mut ambiguous_icon, mut ambiguous_name) = (false, false);
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            if active {
                break;
            }
            active = line == "[Desktop Entry]";
        } else if active {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key {
                "Type" if kind.replace(value).is_some() => return None,
                "Exec" if exec.replace(value).is_some() => return None,
                "Hidden" if value != "false" => return None,
                "Icon" => ambiguous_icon |= icon.replace(value).is_some(),
                "Name" => ambiguous_name |= name.replace(value).is_some(),
                _ => {}
            }
        }
    }
    if kind? != "Application" {
        return None;
    }
    Some(DesktopMetadata {
        exec: exec?,
        name: (!ambiguous_name).then_some(name).flatten(),
        icon: (!ambiguous_icon).then_some(icon).flatten().and_then(token),
    })
}

fn desktop_name(value: &str) -> Option<String> {
    // Use the base Name (a stable app name), not GenericName, actions, or
    // hints from the notification payload. Do not let labels add lines or
    // alter bidirectional layout. Validate the entire bounded field.
    if value.len() > 1024 {
        return None;
    }
    let mut name = String::new();
    let mut chars = value.chars();
    let mut pending_space = false;
    let mut visible = 0;
    while let Some(ch) = chars.next() {
        let ch = if ch == '\\' {
            match chars.next()? {
                's' => ' ',
                '\\' => '\\',
                _ => return None,
            }
        } else {
            ch
        };
        if ch.is_control()
            || matches!(
                ch,
                '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}' | '\u{feff}'
            )
        {
            return None;
        }
        if ch.is_whitespace() {
            pending_space = visible != 0;
            continue;
        }
        if pending_space && visible < 48 {
            name.push(' ');
            visible += 1;
        }
        if visible < 48 {
            name.push(ch);
            visible += 1;
        }
        pending_space = false;
    }
    if name.ends_with(' ') {
        name.pop();
    }
    (!name.is_empty()).then_some(name)
}

fn fit(width: f32, height: f32, side: u32) -> Transform {
    let side = side as f32;
    let factor = side / width.max(height);
    Transform::from_row(
        factor,
        0.0,
        0.0,
        factor,
        (side - width * factor) / 2.0,
        (side - height * factor) / 2.0,
    )
}

fn decode_png(data: &[u8]) -> Option<Pixmap> {
    const HEADER: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR";
    if data.len() > MAX_PNG || !data.starts_with(HEADER) {
        return None;
    }
    let width = u32::from_be_bytes(data.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(data.get(20..24)?.try_into().ok()?);
    if !(1..=MAX_PNG_SIDE).contains(&width) || !(1..=MAX_PNG_SIDE).contains(&height) {
        return None;
    }
    let source = Pixmap::decode_png(data).ok()?;
    (source.width() == width
        && source.height() == height
        && source.data().chunks_exact(4).any(|p| p[3] != 0))
    .then_some(source)
}

fn fit_pixmap(source: &Pixmap, side: u32) -> Option<Pixmap> {
    let mut target = Pixmap::new(side, side)?;
    let factor = side as f32 / source.width().max(source.height()) as f32;
    target.draw_pixmap(
        0,
        0,
        source.as_ref(),
        &PixmapPaint {
            quality: FilterQuality::Bicubic,
            ..PixmapPaint::default()
        },
        Transform::from_row(
            factor,
            0.,
            0.,
            factor,
            (side as f32 - source.width() as f32 * factor) / 2.,
            (side as f32 - source.height() as f32 * factor) / 2.,
        ),
        None,
    );
    for pixel in target.data_mut().chunks_exact_mut(4) {
        let alpha = pixel[3];
        for channel in &mut pixel[..3] {
            *channel = (*channel).min(alpha);
        }
    }
    Some(target)
}

fn local_fragment(reference: &str) -> Option<&str> {
    let id = reference.strip_prefix('#')?;
    (!id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+:-".contains(&b)))
    .then_some(id)
}

fn safe_css(value: &str) -> bool {
    let value = value.to_ascii_lowercase();
    // The rasterizer's image resolvers are disabled independently of this check.
    !value.contains("@import")
        && value.match_indices("url(").all(|(index, _)| {
            value[index + 4..].split_once(')').is_some_and(|(body, _)| {
                local_fragment(body.trim().trim_matches(['\'', '"'])).is_some()
            })
        })
}

fn decode_svg(data: &[u8], side: u32) -> Option<Pixmap> {
    if data.len() > MAX_SVG {
        return None;
    }
    // No compressed SVG, DTD, external resources or system font access.
    let text = std::str::from_utf8(data).ok()?;
    let doc = roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
        },
    )
    .ok()?;
    let mut expansion = 0;
    let mut ids = BTreeMap::new();
    let mut uses = Vec::new();
    for node in doc.descendants() {
        if node.is_pi() {
            return None;
        }
        if !node.is_element() {
            continue;
        }
        if node.ancestors().nth(33).is_some() {
            return None;
        }
        match node.tag_name().name() {
            "image" | "foreignObject" | "script" | "feImage" => return None,
            "style" if !node.text().is_none_or(safe_css) => return None,
            "use" => uses.push(node),
            _ => (),
        }
        if node
            .attribute("id")
            .is_some_and(|id| ids.insert(id, node).is_some())
        {
            return None;
        }
        for attr in node.attributes() {
            if ((attr.name() == "href" || attr.name() == "src")
                && local_fragment(attr.value()).is_none())
                || !safe_css(attr.value())
            {
                return None;
            }
        }
    }
    for node in uses {
        let href = node.attributes().find(|attr| attr.name() == "href")?;
        let target = ids.get(local_fragment(href.value())?)?;
        for child in target.descendants() {
            if child.has_tag_name("use") {
                return None;
            }
            expansion += 1;
            if expansion > 8192 {
                return None;
            }
        }
    }
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_xmltree(&doc, &options).ok()?;
    let width = tree.size().width();
    let height = tree.size().height();
    if !(0.01..=16_384.0).contains(&width) || !(0.01..=16_384.0).contains(&height) {
        return None;
    }
    let mut pixmap = Pixmap::new(side, side)?;
    resvg::render(&tree, fit(width, height, side), &mut pixmap.as_mut());
    pixmap
        .data()
        .chunks_exact(4)
        .any(|p| p[3] != 0)
        .then_some(pixmap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use tiny_skia::Color;

    struct Fixture {
        _temp: tempfile::TempDir,
        resolver: Resolver,
        sender: PathBuf,
        desktop: PathBuf,
        png: PathBuf,
        svg: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path();
            fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
            for name in [
                "applications",
                "bin",
                "icons/hicolor/32x32/apps",
                "icons/hicolor/scalable/apps",
            ] {
                fs::create_dir_all(root.join(name)).unwrap();
            }
            let sender = root.join("bin/direct");
            fs::write(&sender, b"test identity; not executed").unwrap();
            fs::set_permissions(&sender, fs::Permissions::from_mode(0o700)).unwrap();
            let desktop = root.join("applications/direct.desktop");
            fs::write(
                &desktop,
                b"[Desktop Entry]\nType=Application\nName=Installed Fixture\nExec=direct %U\nIcon=local-art\n",
            )
            .unwrap();
            Self {
                resolver: Resolver::fixture(root).unwrap(),
                sender,
                desktop,
                png: root.join("icons/hicolor/32x32/apps/local-art.png"),
                svg: root.join("icons/hicolor/scalable/apps/local-art.svg"),
                _temp: temp,
            }
        }

        fn resolve(&mut self, app_icon: &str, entry: Option<&str>) -> Option<NotificationIcon> {
            self.source(app_icon, entry)?.icon
        }

        fn source(&mut self, app_icon: &str, entry: Option<&str>) -> Option<VerifiedApplication> {
            self.resolver.resolve(app_icon, entry, Some(&self.sender))
        }
    }

    fn sample_png() -> Vec<u8> {
        let mut art = Pixmap::new(16, 8).unwrap();
        art.fill(Color::from_rgba8(240, 40, 18, 170));
        art.encode_png().unwrap()
    }

    #[test]
    fn png_is_fitted_and_premultiplied() {
        let raster = fit_pixmap(&decode_png(&sample_png()).unwrap(), LEGACY_SIDE).unwrap();
        assert_eq!(
            (raster.width(), raster.height()),
            (LEGACY_SIDE, LEGACY_SIDE)
        );
        assert_eq!(raster.pixel(28, 0).unwrap().alpha(), 0);
        let middle = raster.pixel(28, 28).unwrap();
        assert_eq!(middle.alpha(), 170);
        assert!(middle.red() > middle.green() && middle.red() <= middle.alpha());

        let mut fixture = Fixture::new();
        fs::write(&fixture.png, sample_png()).unwrap();
        assert!(fixture.resolve("direct", None).is_some());
        assert!(
            fixture
                .resolve("/tmp/other.png", Some("direct.desktop"))
                .is_some()
        );
        assert!(fixture.resolve("", Some("direct")).is_some());
        assert!(fixture.resolve("", None).is_none());
        assert!(fixture.resolver.resolve("direct", None, None).is_none());
        assert!(fixture.resolve("direct", Some("missing.desktop")).is_none());
    }

    #[test]
    fn bicubic_fit_preserves_premultiplication_across_saturated_edges() {
        let mut source = Pixmap::new(32, 32).unwrap();
        let colors = [[245, 35, 7], [255, 97, 0], [10, 190, 248], [82, 225, 47]];
        for y in 2..30 {
            for x in 2..30 {
                let [r, g, b] = colors[usize::from(x >= 16) + 2 * usize::from(y >= 16)];
                let offset = (y * 32 + x) * 4;
                source.data_mut()[offset..offset + 4].copy_from_slice(&[r, g, b, 255]);
            }
        }
        let resized = fit_pixmap(
            &decode_png(&source.encode_png().unwrap()).unwrap(),
            LEGACY_SIDE,
        )
        .unwrap();
        assert_eq!(resized.pixel(0, 0).unwrap().alpha(), 0);
        assert_eq!(resized.pixel(42, 14).unwrap().red(), 255);
        assert!(
            NotificationIcon::from_premultiplied_rgba8(LEGACY_SIDE, LEGACY_SIDE, resized.take())
                .is_some()
        );
    }

    #[test]
    fn invalid_claim_or_asset_cannot_provide_an_icon() {
        let mut fixture = Fixture::new();
        fs::write(&fixture.png, sample_png()).unwrap();
        for claim in [
            "../direct",
            "/tmp/direct.desktop",
            "file:///tmp/direct",
            "https://example.com/direct",
            "data:image/png,no",
            ".direct",
            "x/y",
            "name\0suffix",
        ] {
            assert!(fixture.resolve(claim, Some(claim)).is_none());
            assert!(fixture.resolve(claim, None).is_none());
        }
        let invalid_entries = [
            "[Desktop Entry]\nType=Application\nExec=wrong %U\nIcon=local-art\n",
            "[Desktop Entry]\nType=Application\nExec=direct --unverified-mode\nIcon=local-art\n",
            "[Desktop Entry]\nType=Application\nExec=direct\nIcon=/tmp/local-art.png\n",
            "[Desktop Entry]\nType=Application\nExec=direct\nIcon=local-art\nIcon=other\n",
            "[Desktop Entry]\nType=Application\nExec=direct\n[Desktop Action Extra]\nIcon=local-art\n",
        ];
        for text in invalid_entries {
            fs::write(&fixture.desktop, text).unwrap();
            assert!(fixture.resolve("direct", Some("direct")).is_none());
        }
    }

    #[test]
    fn app_name_comes_from_verified_desktop_even_without_artwork() {
        let mut fixture = Fixture::new();
        let app = fixture.source("untrusted-icon", Some("direct")).unwrap();
        assert_eq!(app.name.as_deref(), Some("Installed Fixture"));
        assert!(app.icon.is_none());
        assert!(fixture.source("direct", Some("missing")).is_none());

        let original = fs::read_to_string(&fixture.desktop).unwrap();
        for bad_name in ["Fake\\nLine", "Bidi\u{202e}Override", "Fake\u{2028}Line"] {
            fs::write(
                &fixture.desktop,
                original.replace("Installed Fixture", bad_name),
            )
            .unwrap();
            let app = fixture.source("", Some("direct")).unwrap();
            assert!(app.name.is_none());
        }

        fs::write(
            &fixture.desktop,
            original.replace(
                "Name=Installed Fixture",
                "Name=Installed Fixture\nName=Ambiguous",
            ),
        )
        .unwrap();
        assert!(fixture.source("", Some("direct")).unwrap().name.is_none());
        assert_eq!(
            desktop_name("  Системное\\s  приложение  ").as_deref(),
            Some("Системное приложение")
        );
        assert_eq!(desktop_name(&"Ж".repeat(60)).unwrap().chars().count(), 48);
    }

    #[test]
    fn higher_priority_application_owns_its_exact_id_even_on_exec_mismatch() {
        let mut fixture = Fixture::new();
        let higher = fixture._temp.path().join("local-applications");
        fs::create_dir(&higher).unwrap();
        fixture.resolver.layout.desktops.insert(0, higher.clone());
        let path = higher.join("direct.desktop");
        for entry in [
            "[Desktop Entry]\nType=Application\nName=Alias\nExec=some-other-app\n",
            "[Desktop Entry]\nHidden=true\n",
        ] {
            fs::write(&path, entry).unwrap();
            assert!(fixture.source("", Some("direct")).is_none());
        }
        fs::remove_file(path).unwrap();
        assert_eq!(
            fixture.source("", Some("direct")).unwrap().desktop_id,
            "direct"
        );
    }

    #[test]
    fn dock_identity_requires_exact_reserved_id_and_native_executable() {
        let mut fixture = Fixture::new();
        let root = fixture._temp.path();
        let notes = root.join("bin/veyra-notes");
        let notes_entry = root.join("applications/local.veyra.Notes.desktop");
        fs::write(&notes, b"exact identity; not executed").unwrap();
        fs::set_permissions(&notes, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(
            &notes_entry,
            "[Desktop Entry]\nType=Application\nName=Not a matching name\nExec=veyra-notes\n",
        )
        .unwrap();
        let app = fixture
            .resolver
            .resolve("", Some("local.veyra.Notes.desktop"), Some(&notes))
            .unwrap();
        assert_eq!(app.desktop_id, App::Notes.app_id());
        assert_eq!(app.dock_app, Some(App::Notes));
        assert!(app.icon.is_none());

        assert!(fixture.source("", Some("local.veyra.Notes")).is_none());
        fs::write(
            &notes_entry,
            "[Desktop Entry]\nType=Application\nName=Notes\nExec=direct\n",
        )
        .unwrap();
        let unrelated = fixture.source("", Some("local.veyra.Notes")).unwrap();
        assert_eq!(unrelated.desktop_id, App::Notes.app_id());
        assert_eq!(unrelated.dock_app, None);
        assert_eq!(fixture.source("direct", None).unwrap().desktop_id, "direct");
    }

    #[test]
    fn refuses_symlinks_and_writable_ancestry() {
        let mut fixture = Fixture::new();
        let outside = fixture._temp.path().join("unlisted.png");
        fs::write(&outside, sample_png()).unwrap();
        symlink(&outside, &fixture.png).unwrap();
        assert!(fixture.resolve("direct", None).is_none());
        fixture.resolver.cache.clear();
        fs::remove_file(&fixture.png).unwrap();
        fs::write(&fixture.png, sample_png()).unwrap();
        let icon_dir = fixture.png.parent().unwrap().to_owned();
        fs::set_permissions(&icon_dir, fs::Permissions::from_mode(0o775)).unwrap();
        assert!(fixture.resolve("direct", None).is_none());
        fixture.resolver.cache.clear();
        fs::set_permissions(&icon_dir, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&fixture.desktop, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(fixture.resolve("direct", None).is_none());
    }

    #[test]
    fn normalized_artwork_cache_rechecks_source_revision_and_ancestry() {
        let mut fixture = Fixture::new();
        fs::write(&fixture.png, sample_png()).unwrap();
        let first = fixture.resolve("direct", None).unwrap();
        assert!(first.is_app_canvas());
        assert_eq!(fixture.resolver.cache.len(), 1);
        assert_eq!(fixture.resolve("direct", None), Some(first.clone()));
        assert_eq!(fixture.resolver.cache.len(), 1);

        // Replace under same canonical name while the old cache is fresh.
        let mut image = Pixmap::new(16, 8).unwrap();
        image.fill(Color::from_rgba8(21, 173, 201, 220));
        let next = fixture.png.with_extension("replacement");
        fs::write(&next, image.encode_png().unwrap()).unwrap();
        fs::rename(next, &fixture.png).unwrap();
        let changed = fixture.resolve("direct", None).unwrap();
        assert_ne!(first, changed);
        assert_eq!(fixture.resolver.cache.len(), 1);

        // A stale cached result must not survive a symlink, public directory,
        // removed asset or untrusted desktop identity.
        fs::set_permissions(
            fixture.png.parent().unwrap(),
            fs::Permissions::from_mode(0o777),
        )
        .unwrap();
        assert!(fixture.resolve("direct", None).is_none());
        fs::set_permissions(
            fixture.png.parent().unwrap(),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        fs::remove_file(&fixture.png).unwrap();
        let outside = fixture._temp.path().join("outside.png");
        fs::write(&outside, sample_png()).unwrap();
        symlink(outside, &fixture.png).unwrap();
        assert!(fixture.resolve("direct", None).is_none());
        fs::remove_file(&fixture.png).unwrap();
        assert!(fixture.resolve("direct", None).is_none());
    }

    #[test]
    fn canonical_cache_is_byte_bounded_and_notice_tier_stays_small() {
        let mut fixture = Fixture::new();
        let icon = fixture
            .resolver
            .canonical(&decode_png(&sample_png()).unwrap())
            .unwrap();
        assert_eq!(icon.raster_bytes(), SIDE as usize * SIDE as usize * 4);
        for i in 0..64 {
            let mut source = Pixmap::new(1, 1).unwrap();
            source.fill(Color::from_rgba8(i, 255, 255, 255));
            fixture.resolver.remember(
                IconKey::Colloid(Arc::new(source)),
                Instant::now(),
                Some(icon.clone()),
            );
        }
        assert!(fixture.resolver.cache.len() <= CACHE_SIZE);
        let used: usize = fixture
            .resolver
            .cache
            .iter()
            .map(|(_, _, art)| art.as_ref().map_or(0, NotificationIcon::raster_bytes))
            .sum();
        assert!(used <= CACHE_BYTES);
        let small = Resolver::new()
            .notification_resolution()
            .canonical(&decode_png(&sample_png()).unwrap())
            .unwrap();
        assert_eq!(
            small.raster_bytes(),
            NOTICE_SIDE as usize * NOTICE_SIDE as usize * 4
        );
        assert!(small.is_app_canvas() && icon.is_app_canvas());
    }

    #[test]
    fn fake_blender_desktop_cannot_enter_private_override_path() {
        let mut fixture = Fixture::new();
        let blender = fixture._temp.path().join("applications/blender.desktop");
        fs::write(
            &blender,
            "[Desktop Entry]\nType=Application\nName=Blender\nExec=direct %U\nIcon=blender\n",
        )
        .unwrap();
        assert!(
            !fixture
                .resolver
                .verified_blender_source("blender", &blender, &fixture.sender)
        );
        let verified = fixture.source("blender", Some("blender")).unwrap();
        assert_eq!(verified.desktop_id, "blender");
        assert!(fixture.resolver.local_blender.is_none());
        assert!(verified.icon.is_none());
        assert!(!fixture.resolver.verified_blender_source(
            "not-blender",
            Path::new("/usr/share/applications/blender.desktop"),
            Path::new("/usr/bin/blender")
        ));
    }

    #[test]
    fn malformed_png_is_rejected_before_render() {
        let mut bad = sample_png();
        bad[16..20].copy_from_slice(&513_u32.to_be_bytes());
        assert!(decode_png(&bad).is_none());
        bad[16..20].copy_from_slice(&0_u32.to_be_bytes());
        assert!(decode_png(&bad).is_none());
        let mut large = sample_png();
        large.resize(MAX_PNG + 1, 0);
        assert!(decode_png(&large).is_none());
        assert!(decode_png(b"not a PNG").is_none());
    }

    #[test]
    fn svg_is_static_and_bounded() {
        let mut fixture = Fixture::new();
        let standard = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 64"><rect width="128" height="64" fill="#329146"/></svg>"##;
        fs::write(&fixture.svg, standard).unwrap();
        assert!(fixture.resolve("", Some("direct")).is_some());
        let pixmap = decode_svg(standard, SIDE).unwrap();
        assert_eq!(pixmap.pixel(SIDE / 2, 0).unwrap().alpha(), 0);
        assert_eq!(pixmap.pixel(SIDE / 2, SIDE / 2).unwrap().green(), 145);
        for svg in [
            r#"<!DOCTYPE svg><svg xmlns="http://www.w3.org/2000/svg"/>"#,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12"><image href="file:///tmp/unused"/></svg>"#,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12"><rect fill="url(https://example.com/unused)" width="12" height="12"/></svg>"#,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12"><use id="loop" href='#loop'/></svg>"#,
        ] {
            assert!(decode_svg(svg.as_bytes(), SIDE).is_none());
        }
    }

    #[test]
    #[ignore = "requires installed Arch Blender and qv4l2; reads only trusted catalogue and artwork"]
    fn installed_catalogue_icon_matches_verified_notification_source() {
        // Blender exercises a real scalable SVG; qv4l2 a real sized PNG.
        let mut resolver = Resolver::new();
        for (query, id, exe) in [
            ("Blender", "blender", "/usr/bin/blender"),
            ("V4L2 test Utility", "qv4l2", "/usr/bin/qv4l2"),
        ] {
            let app = crate::spotlight_apps::search(query, || false, None)
                .into_iter()
                .find(|app| app.entry.id() == id)
                .expect("installed catalogue entry");
            assert_eq!(app.entry.verified_blender(), id == "blender");
            let artwork = resolver
                .catalog_icon(&app.entry)
                .expect("installed catalogue icon");
            let verified = resolver
                .resolve("", Some(&format!("{id}.desktop")), Some(Path::new(exe)))
                .expect("installed notification identity");
            assert_eq!(verified.desktop_id, app.entry.id());
            assert!(artwork.is_app_canvas());
            assert!(verified.icon.as_ref() == Some(&artwork));
            assert!(
                resolver
                    .resolve(id, Some(id), Some(Path::new("/usr/bin/notify-send")))
                    .is_none()
            );
        }
    }

    #[test]
    #[ignore = "explicit private Colloid pack probe; no installed process launches"]
    fn selected_colloid_uses_exact_verified_desktop_icon_not_display_name() {
        let source =
            veyra_ui::colloid_icons::app_icon("firefox").expect("valid explicit Colloid pack");
        let mut fixture = Fixture::new();
        fs::write(&fixture.png, sample_png()).unwrap();
        let original = fs::read_to_string(&fixture.desktop).unwrap();
        let expected = fixture.resolver.themed_canvas(&source).unwrap();
        fs::write(
            &fixture.desktop,
            original.replace("Icon=local-art", "Icon=firefox"),
        )
        .unwrap();
        assert_eq!(fixture.resolve("direct", None), Some(expected.clone()));
        fs::write(
            &fixture.desktop,
            original.replace("Icon=local-art", "Icon=org.mozilla.Firefox"),
        )
        .unwrap();
        assert_eq!(fixture.resolve("direct", None), Some(expected.clone()));
        assert_eq!(
            fixture.resolver.cache.len(),
            1,
            "identical approved alias must share source cache"
        );
        fs::write(
            &fixture.desktop,
            original.replace("Installed Fixture", "Firefox"),
        )
        .unwrap();
        assert_ne!(fixture.resolve("firefox", Some("direct")), Some(expected));
        assert!(
            fixture
                .resolver
                .resolve("firefox", Some("direct"), None)
                .is_none()
        );
    }

    #[test]
    #[ignore = "requires both private artwork packs and installed Blender; no process launch"]
    fn installed_blender_selected_theme_precedes_original_for_catalogue_and_notice() {
        assert!(
            LocalBlenderIcon::open().is_some(),
            "competing original must exist"
        );
        let source = veyra_ui::colloid_icons::app_icon("blender").expect("Colloid Blender");
        let entry = crate::spotlight_apps::search("Blender", || false, None)
            .into_iter()
            .find(|app| app.entry.id() == "blender")
            .expect("installed Blender")
            .entry;
        assert!(entry.verified_blender());
        for mut resolver in [Resolver::new(), Resolver::new().notification_resolution()] {
            let expected = resolver.themed_canvas(&source).unwrap();
            assert_eq!(resolver.catalog_icon(&entry), Some(expected.clone()));
            assert_eq!(
                resolver
                    .resolve(
                        "",
                        Some("blender.desktop"),
                        Some(Path::new("/usr/bin/blender"))
                    )
                    .unwrap()
                    .icon,
                Some(expected),
            );
            assert!(
                resolver.local_blender.is_none(),
                "no competing fallback load"
            );
            assert!(
                resolver
                    .resolve(
                        "blender",
                        Some("blender"),
                        Some(Path::new("/usr/bin/notify-send"))
                    )
                    .is_none()
            );
        }
    }

    #[test]
    #[ignore = "explicit read-only probe of installed Blender and user-authorized private source"]
    fn installed_blender_private_canvas_requires_real_identity() {
        let source = LocalBlenderIcon::open().expect("explicit valid private Blender artwork");
        let expected = NotificationIcon::from_app_canvas_rgba8(
            SIDE,
            source
                .raster(SIDE)
                .expect("valid transparent sRGB canvas")
                .take(),
        )
        .unwrap();
        let mut resolver = Resolver::new();
        let entry = crate::spotlight_apps::search("Blender", || false, None)
            .into_iter()
            .find(|app| app.entry.id() == "blender")
            .unwrap()
            .entry;
        assert!(entry.verified_blender());
        assert_eq!(resolver.catalog_icon(&entry), Some(expected.clone()));
        assert!(resolver.local_blender.is_some());
        assert_eq!(
            resolver
                .resolve(
                    "blender",
                    Some("blender"),
                    Some(Path::new("/usr/bin/blender"))
                )
                .unwrap()
                .icon,
            Some(expected)
        );
        assert!(
            resolver
                .resolve(
                    "blender",
                    Some("blender"),
                    Some(Path::new("/usr/bin/notify-send"))
                )
                .is_none()
        );
        assert!(!crate::spotlight_apps::test_pinnable_entry("blender", 1).verified_blender());
    }

    #[test]
    #[ignore = "requires installed Arch Blender package; only reads metadata/artwork, never launches it"]
    fn installed_blender_artwork_resolves() {
        let mut resolver = Resolver::new();
        let app = resolver
            .resolve(
                "blender",
                Some("blender"),
                Some(Path::new("/usr/bin/blender")),
            )
            .expect("trusted Blender metadata");
        assert_eq!(app.name.as_deref(), Some("Blender"));
        assert!(app.icon.is_some());
        assert!(
            resolver
                .resolve(
                    "blender",
                    Some("blender"),
                    Some(Path::new("/usr/bin/notify-send"))
                )
                .is_none()
        );
    }
}
