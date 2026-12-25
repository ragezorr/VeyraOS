//! Shared, truthful file artwork categories for Files and Spotlight.
//!
//! Classification uses the caller's already-observed metadata and raw name,
//! never opens the file, executes anything, or guesses the contents. The
//! optional Colloid art preserves the exported natural aspect/transparent
//! canvas. Missing assets return false so the caller retains its existing
//! V41 file art. System symbols and built-in app icons are not handled here.
use crate::{
    Box2, Pixmap,
    colloid_icons::{self, Category},
};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    path::{Component, Path, PathBuf},
    sync::OnceLock,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FolderRole {
    Generic,
    Home,
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Music,
    Videos,
    PublicShare,
    Templates,
    /// Explicit UI context; never guessed from a directory's name.
    Trash,
    TrashFull,
}
impl FolderRole {
    fn key(self) -> &'static str {
        match self {
            Self::Generic => "folder",
            Self::Home => "folder-home",
            Self::Desktop => "folder-desktop",
            Self::Documents => "folder-documents",
            Self::Downloads => "folder-download",
            Self::Pictures => "folder-pictures",
            Self::Music => "folder-music",
            Self::Videos => "folder-videos",
            Self::PublicShare => "folder-publicshare",
            Self::Templates => "folder-templates",
            Self::Trash => "trash",
            Self::TrashFull => "trash-full",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileArt {
    Folder(FolderRole),
    Generic,
    Text,
    Code,
    Image,
    Pdf,
    Archive,
    Package,
    Audio,
    Video,
    OfficeDocument,
    Spreadsheet,
    Presentation,
    Executable,
    DesktopEntry,
    Font,
    DiskImage,
}
impl FileArt {
    fn key(self) -> (Category, &'static str) {
        let name = match self {
            Self::Folder(role) => return (Category::Places, role.key()),
            Self::Generic => "application-octet-stream",
            Self::Text => "text-x-generic",
            Self::Code => "text-x-script",
            Self::Image => "image-x-generic",
            Self::Pdf => "application-pdf",
            Self::Archive => "application-x-archive",
            Self::Package => "package-x-generic",
            Self::Audio => "audio-x-generic",
            Self::Video => "video-x-generic",
            Self::OfficeDocument => "x-office-document",
            Self::Spreadsheet => "x-office-spreadsheet",
            Self::Presentation => "x-office-presentation",
            Self::Executable => "application-x-executable",
            Self::DesktopEntry => "application-x-desktop",
            Self::Font => "font-x-generic",
            Self::DiskImage => "application-x-cd-image",
        };
        (Category::Mimetypes, name)
    }
}

/// Pure extension/metadata classification with optional exact known folder
/// role. The caller supplies an *observed* absolute real directory path, not
/// a display name or untrusted proposed destination. No candidate path
/// canonicalization or filesystem reads occur while painting a file list.
pub fn classify(
    name: &OsStr,
    folder: bool,
    executable: bool,
    absolute_path: Option<&Path>,
) -> FileArt {
    if folder {
        return FileArt::Folder(absolute_path.map_or(FolderRole::Generic, known_folder_role));
    }
    // Finite ASCII extension groups only. A non-UTF8 or suspicious path is
    // rendered as generic artwork; nothing here confers MIME certainty or
    // permission to open/execute it. Actual metadata is supplied by caller.
    let path = Path::new(name);
    if path.file_name() != Some(name) {
        return FileArt::Generic;
    }
    // Compound Arch package extensions are distinct from generic tar
    // archives. This is artwork classification only, not MIME verification.
    if name.to_str().is_some_and(|s| {
        let s = s.to_ascii_lowercase();
        s.ends_with(".pkg.tar.zst") || s.ends_with(".pkg.tar.xz") || s.ends_with(".pkg.tar.gz")
    }) {
        return FileArt::Package;
    }
    let ext = path
        .extension()
        .and_then(OsStr::to_str)
        .filter(|s| s.len() <= 16 && s.is_ascii())
        .map(str::to_ascii_lowercase);
    match ext.as_deref().unwrap_or("") {
        "png" | "apng" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff" | "svg"
        | "avif" | "heic" | "heif" | "jxl" | "ico" | "xcf" | "psd" | "raw" => FileArt::Image,
        "pdf" => FileArt::Pdf,
        "zip" | "7z" | "rar" | "tar" | "gz" | "bz2" | "xz" | "zst" | "tgz" | "tbz" | "tbz2"
        | "txz" | "lz" | "lzma" | "cab" => FileArt::Archive,
        "deb" | "rpm" | "apk" | "msi" | "pkg" => FileArt::Package,
        "mp3" | "wav" | "flac" | "ogg" | "oga" | "opus" | "m4a" | "aac" | "aiff" | "wma" => {
            FileArt::Audio
        }
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "m4v" | "mpeg" | "mpg" | "wmv" | "ogv" => {
            FileArt::Video
        }
        "doc" | "docx" | "odt" | "rtf" | "docm" | "ott" => FileArt::OfficeDocument,
        "xls" | "xlsx" | "xlsm" | "ods" | "csv" | "tsv" | "ots" => FileArt::Spreadsheet,
        "ppt" | "pptx" | "pptm" | "odp" | "pps" | "ppsx" | "otp" => FileArt::Presentation,
        "ttf" | "otf" | "woff" | "woff2" | "ttc" => FileArt::Font,
        "iso" | "img" | "dmg" => FileArt::DiskImage,
        "desktop" => FileArt::DesktopEntry,
        "appimage" | "exe" | "com" => FileArt::Executable,
        "txt" | "md" | "markdown" | "rst" | "log" | "nfo" => FileArt::Text,
        "rs" | "c" | "h" | "cc" | "cpp" | "hpp" | "cxx" | "cs" | "go" | "java" | "kt" | "py"
        | "js" | "mjs" | "ts" | "tsx" | "jsx" | "rb" | "php" | "lua" | "sql" | "sh" | "bash"
        | "zsh" | "fish" | "pl" | "svelte" | "vue" | "html" | "css" | "scss" | "json" | "xml"
        | "yaml" | "yml" | "toml" | "ini" | "conf" | "glsl" | "wgsl" | "gd" | "swift" => {
            FileArt::Code
        }
        _ if name == OsStr::new("Makefile") || name == OsStr::new("Dockerfile") => FileArt::Code,
        _ if executable => FileArt::Executable,
        _ => FileArt::Generic,
    }
}

/// Paint only approved file/folder artwork. Never normalize file art as an
/// app squircle; preserve the complete transparent original and its natural
/// aspect at 1x/2x. Return false on missing/corrupt/unavailable artwork so the
/// caller can use its established file icon. Real thumbnails take priority
/// in the caller (they are not file type artwork).
pub fn paint_file_art(
    target: &mut Pixmap,
    bounds: Box2,
    scale: u32,
    dark: bool,
    art: FileArt,
) -> bool {
    let (category, key) = art.key();
    if colloid_icons::paint(category, key, dark, target, bounds, scale) {
        return true;
    }
    // A specialized folder without an authored Colloid asset is still a
    // folder; use the real generic themed folder if available. Explicit
    // trash status is not silently substituted by a different state.
    match art {
        FileArt::Folder(role)
            if !matches!(
                role,
                FolderRole::Generic | FolderRole::Trash | FolderRole::TrashFull
            ) =>
        {
            colloid_icons::paint(
                Category::Places,
                FolderRole::Generic.key(),
                dark,
                target,
                bounds,
                scale,
            )
        }
        _ => false,
    }
}

const XDG_ROLES: &[(&str, FolderRole, &str)] = &[
    ("XDG_DESKTOP_DIR", FolderRole::Desktop, "Desktop"),
    ("XDG_DOCUMENTS_DIR", FolderRole::Documents, "Documents"),
    ("XDG_DOWNLOAD_DIR", FolderRole::Downloads, "Downloads"),
    ("XDG_PICTURES_DIR", FolderRole::Pictures, "Pictures"),
    ("XDG_MUSIC_DIR", FolderRole::Music, "Music"),
    ("XDG_VIDEOS_DIR", FolderRole::Videos, "Videos"),
    ("XDG_PUBLICSHARE_DIR", FolderRole::PublicShare, "Public"),
    ("XDG_TEMPLATES_DIR", FolderRole::Templates, "Templates"),
];
#[derive(Default)]
struct RoleMap {
    home: Option<PathBuf>,
    paths: Vec<(PathBuf, FolderRole)>,
}
fn absolute_real_directory(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute()
        || path.as_os_str().len() > 4096
        || path.components().any(|p| matches!(p, Component::ParentDir))
    {
        return None;
    }
    let path = path.canonicalize().ok()?;
    path.is_dir().then_some(path)
}
fn decode_xdg_value(value: &str, home: &Path) -> Option<PathBuf> {
    // XDG user-dirs.dirs is generated as a shell-like quoted assignment.
    // Interpret only the quoted path and literal $HOME prefix; never source
    // it or expand commands/other environment names. Honor escaped literal
    // quote/backslash/dollar; reject unescaped expansion and control bytes.
    let raw = value.trim().strip_prefix('"')?.strip_suffix('"')?;
    if raw.len() > 4096 {
        return None;
    }
    let (base, raw) = if raw == "$HOME" {
        return Some(home.to_path_buf());
    } else if let Some(rest) = raw.strip_prefix("$HOME/") {
        (Some(home), rest)
    } else {
        (None, raw)
    };
    let mut string = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next()? {
                escaped @ ('\\' | '"' | '$') => string.push(escaped),
                _ => return None,
            },
            '$' | '`' | '"' => return None,
            c if c.is_control() => return None,
            c => string.push(c),
        }
    }
    let p = PathBuf::from(string);
    let p = if let Some(base) = base {
        if p.is_absolute() {
            return None;
        }
        base.join(p)
    } else {
        p
    };
    (p.is_absolute() && !p.components().any(|c| matches!(c, Component::ParentDir))).then_some(p)
}

// Parse into a bounded, fixed set of roles. Ambiguous duplicate assignments
// are ignored, not interpreted as arbitrary shell expressions.
fn parse_config(text: &str, home: &Path) -> HashMap<FolderRole, PathBuf> {
    let mut map = HashMap::new();
    let mut ambiguous = HashSet::new();
    for line in text.lines().take(256) {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let Some((_, role, _)) = XDG_ROLES.iter().find(|(k, _, _)| *k == key.trim()) else {
            continue;
        };
        if let Some(path) = decode_xdg_value(val, home) {
            if map.get(role).is_some_and(|p| p != &path) {
                map.remove(role);
                ambiguous.insert(*role);
            } else if !ambiguous.contains(role) {
                map.insert(*role, path);
            }
        } else {
            map.remove(role);
            ambiguous.insert(*role);
        }
    }
    map
}
impl RoleMap {
    fn from_home_and_config(home: &Path, config: Option<&str>) -> Self {
        let Some(real_home) = absolute_real_directory(home) else {
            return Self::default();
        };
        // When XDG config is present, use only the exact explicitly assigned
        // roles. Otherwise conventional default paths must be actual direct
        // home subdirectories; an unrelated nested "Documents" is generic.
        let values = if let Some(config) = config {
            parse_config(config, home)
        } else {
            XDG_ROLES
                .iter()
                .map(|(_, role, name)| (*role, home.join(name)))
                .collect()
        };
        let mut paths = Vec::<(PathBuf, FolderRole)>::new();
        let mut ambiguous = HashSet::new();
        for (_, role, _) in XDG_ROLES {
            let Some(path) = values.get(role).and_then(|p| absolute_real_directory(p)) else {
                continue;
            };
            if path == real_home || ambiguous.contains(&path) {
                continue;
            }
            if let Some(i) = paths.iter().position(|(p, _)| p == &path) {
                paths.remove(i);
                ambiguous.insert(path);
                continue;
            }
            paths.push((path, *role));
        }
        Self {
            home: Some(real_home),
            paths,
        }
    }
    fn from_environment() -> Self {
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            return Self::default();
        };
        if !home.is_absolute() {
            return Self::default();
        }
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        let contents = colloid_icons::read_user_dirs_config(&config);
        let config = contents
            .as_deref()
            .and_then(|v| std::str::from_utf8(v).ok());
        Self::from_home_and_config(&home, config)
    }
    fn role(&self, path: &Path) -> FolderRole {
        // Pure lexical comparison of already-observed canonical directory
        // path against the finite canonical known role map.
        if self.home.as_deref() == Some(path) {
            return FolderRole::Home;
        }
        self.paths
            .iter()
            .find(|(p, _)| p == path)
            .map_or(FolderRole::Generic, |(_, r)| *r)
    }
}
fn roles() -> &'static RoleMap {
    static ROLES: OnceLock<RoleMap> = OnceLock::new();
    ROLES.get_or_init(RoleMap::from_environment)
}
pub(crate) fn preload_roles() {
    let _ = roles();
}
/// Exact known canonical XDG role. No basename heuristics, no candidate
/// filesystem metadata/content read, and no role lookup IO in default V41.
pub fn known_folder_role(path: &Path) -> FolderRole {
    if !path.is_absolute() || !colloid_icons::enabled() {
        return FolderRole::Generic;
    }
    roles().role(path)
}

/// Native Files may opt into the same verified exact XDG role map even
/// without the optional Colloid art pack. Existing themed callers retain
/// their original gate; this API never classifies an arbitrary basename.
pub fn native_known_folder_role(path: &Path) -> FolderRole {
    if !path.is_absolute() {
        return FolderRole::Generic;
    }
    roles().role(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn truthful_extension_and_metadata_categories() {
        let c = |n, folder, exec| classify(OsStr::new(n), folder, exec, None);
        assert_eq!(c("picture.PNG", false, false), FileArt::Image);
        assert_eq!(c("report.docx", false, false), FileArt::OfficeDocument);
        assert_eq!(c("report.pdf", false, false), FileArt::Pdf);
        assert_eq!(c("backup.tar.xz", false, false), FileArt::Archive);
        assert_eq!(c("sound.FLAC", false, false), FileArt::Audio);
        assert_eq!(c("movie.mkv", false, false), FileArt::Video);
        assert_eq!(c("table.xlsx", false, false), FileArt::Spreadsheet);
        assert_eq!(c("app.desktop", false, false), FileArt::DesktopEntry);
        assert_eq!(
            c("document.pdf", true, false),
            FileArt::Folder(FolderRole::Generic)
        );
        assert_eq!(c("unknown.bin", false, true), FileArt::Executable);
        assert_eq!(c("unknown.bin", false, false), FileArt::Generic);
        assert_eq!(c("../image.png", false, false), FileArt::Generic);
    }
    #[test]
    fn xdg_parser_accepts_literal_quoted_paths_not_commands_or_traversal() {
        let home = Path::new("/home/fixture");
        let text = "XDG_DOCUMENTS_DIR=\"$HOME/My Docs\"\nXDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\nXDG_PICTURES_DIR=\"$(evil)\"\nXDG_MUSIC_DIR=\"$HOME/../other\"\nXDG_VIDEOS_DIR=\"/mnt/media\"\nXDG_DESKTOP_DIR=\"$HOME/\"\n";
        let map = parse_config(text, home);
        assert_eq!(map.get(&FolderRole::Documents), Some(&home.join("My Docs")));
        assert_eq!(
            map.get(&FolderRole::Downloads),
            Some(&home.join("Downloads"))
        );
        assert_eq!(
            map.get(&FolderRole::Videos),
            Some(&PathBuf::from("/mnt/media"))
        );
        assert!(!map.contains_key(&FolderRole::Pictures));
        assert!(!map.contains_key(&FolderRole::Music));
        assert_eq!(map.get(&FolderRole::Desktop), Some(&home.to_path_buf()));
        assert!(decode_xdg_value("\"$OTHER/dir\"", home).is_none());
        assert_eq!(
            decode_xdg_value("\"$HOME/with\\\"quote\"", home),
            Some(home.join("with\"quote"))
        );
    }
    #[test]
    fn role_map_only_matches_real_exact_configured_directory() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        for p in [
            "My Docs",
            "Downloads",
            "Other",
            "Other/Documents",
            "Documents",
        ] {
            fs::create_dir_all(home.join(p)).unwrap();
        }
        let r = RoleMap::from_home_and_config(
            &home,
            Some(
                "XDG_DOCUMENTS_DIR=\"$HOME/My Docs\"\nXDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\nXDG_MUSIC_DIR=\"$HOME/\"\n",
            ),
        );
        assert_eq!(r.role(&home), FolderRole::Home);
        assert_eq!(r.role(&home.join("My Docs")), FolderRole::Documents);
        assert_eq!(r.role(&home.join("Downloads")), FolderRole::Downloads);
        assert_eq!(r.role(&home.join("Documents")), FolderRole::Generic);
        assert_eq!(r.role(&home.join("Other/Documents")), FolderRole::Generic);
        assert_eq!(r.role(Path::new("Documents")), FolderRole::Generic);
        let duplicate = RoleMap::from_home_and_config(
            &home,
            Some("XDG_DOCUMENTS_DIR=\"$HOME/My Docs\"\nXDG_DOWNLOAD_DIR=\"$HOME/My Docs\"\n"),
        );
        assert_eq!(duplicate.role(&home.join("My Docs")), FolderRole::Generic);
    }
}
