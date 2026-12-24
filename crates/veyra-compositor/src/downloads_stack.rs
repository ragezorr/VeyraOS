//! One bounded snapshot per explicit stack expansion. No persistent watcher,
//! no reading file content at enumeration, no following links or mounts.
use std::{
    ffi::OsString,
    fs,
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use veyra_files::open_file::{OpenStatus, ScopedIdentity, ScopedRoot, open_scoped};
use veyra_shell::{DownloadTile, DownloadsStatus, DownloadsView, MAX_DOWNLOAD_TILES, Rect};
const MAX_SCAN: usize = 1024;
const MAX_SCAN_TIME: Duration = Duration::from_millis(80);
#[derive(Clone)]
pub(crate) struct Entry {
    name: OsString,
    identity: ScopedIdentity,
    pub tile: DownloadTile,
}
pub(crate) struct Snapshot {
    pub root: Option<ScopedRoot>,
    pub entries: Vec<Entry>,
    pub status: DownloadsStatus,
    pub truncated: bool,
}
impl Snapshot {
    pub fn loading() -> Self {
        Self {
            root: None,
            entries: Vec::new(),
            status: DownloadsStatus::Loading,
            truncated: false,
        }
    }
    pub fn failed(status: DownloadsStatus) -> Self {
        Self {
            status,
            ..Self::loading()
        }
    }
    pub fn view(&self, anchor: Rect, hovered: Option<usize>) -> DownloadsView {
        DownloadsView {
            anchor,
            hovered,
            tiles: self.entries.iter().map(|e| e.tile.clone()).collect(),
            status: self.status,
            truncated: self.truncated,
        }
    }
    pub fn selected(&self, i: usize) -> Option<(ScopedRoot, Entry)> {
        Some((self.root.as_ref()?.clone(), self.entries.get(i)?.clone()))
    }
}
fn configured_path() -> Option<PathBuf> {
    let base = std::env::var_os("VEYRA_FILES_START_DIR").or_else(|| std::env::var_os("HOME"))?;
    let base = PathBuf::from(base);
    base.is_absolute().then(|| base.join("Downloads"))
}
fn safe_label(name: &std::ffi::OsStr) -> String {
    name.to_string_lossy().chars().filter(|c|!c.is_control()&&!matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')).take(128).collect()
}
pub(crate) fn scan() -> Snapshot {
    configured_path().map_or_else(
        || Snapshot::failed(DownloadsStatus::Unavailable),
        |path| scan_path(&path),
    )
}
fn scan_path(path: &Path) -> Snapshot {
    let root = match ScopedRoot::new(path.to_path_buf()) {
        Ok(v) => v,
        Err(_) => {
            return Snapshot::failed(
                if fs::symlink_metadata(path)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                {
                    DownloadsStatus::Missing
                } else {
                    DownloadsStatus::Unavailable
                },
            );
        }
    };
    let Ok(dir) = root.current() else {
        return Snapshot::failed(DownloadsStatus::Unavailable);
    };
    let Ok(entries) = fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd())) else {
        return Snapshot::failed(DownloadsStatus::Unavailable);
    };
    let deadline = Instant::now() + MAX_SCAN_TIME;
    let mut sorted = Vec::with_capacity(MAX_DOWNLOAD_TILES + 1);
    let mut complete = true;
    let mut eligible = 0;
    for (n, entry) in entries.enumerate() {
        if n >= MAX_SCAN || Instant::now() >= deadline {
            complete = false;
            break;
        }
        let Ok(entry) = entry else {
            complete = false;
            continue;
        };
        let name = entry.file_name();
        if name.as_encoded_bytes().starts_with(b".") { continue; }
        let label = safe_label(&name);
        if label.is_empty() {
            continue;
        }
        let Ok(pin) = root.child(&dir, &name) else {
            continue;
        };
        let Ok(meta) = pin.metadata() else { continue };
        if !meta.is_file() && !meta.is_dir() {
            continue;
        }
        eligible += 1;
        let art = veyra_ui::file_art::classify(
            &name,
            meta.is_dir(),
            meta.is_file() && meta.mode() & 0o111 != 0,
            None,
        );
        sorted.push((
            (meta.mtime(), meta.mtime_nsec()),
            Entry {
                name,
                identity: ScopedIdentity::observed(&meta),
                tile: DownloadTile { label, art },
            },
        ));
        sorted.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
        sorted.truncate(MAX_DOWNLOAD_TILES);
    }
    Snapshot {
        root: Some(root),
        entries: sorted.into_iter().map(|(_, e)| e).collect(),
        status: DownloadsStatus::Ready,
        truncated: !complete || eligible > MAX_DOWNLOAD_TILES,
    }
}
pub(crate) fn open(root: &ScopedRoot, entry: &Entry, socket: &Path) -> OpenStatus {
    open_scoped(
        root,
        std::slice::from_ref(&entry.name),
        entry.identity,
        socket,
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshots_are_bounded_and_links_never_selectable() {
        let stage = tempfile::tempdir().unwrap();
        for n in 0..20 {
            fs::write(stage.path().join(format!("file-{n}.txt")), "fixture").unwrap()
        }
        std::os::unix::fs::symlink("/etc/passwd", stage.path().join("link")).unwrap();
        fs::write(stage.path().join(".hidden"), "fixture").unwrap();
        fs::create_dir(stage.path().join("folder")).unwrap();
        let s = scan_path(stage.path());
        assert_eq!(s.entries.len(), MAX_DOWNLOAD_TILES);
        assert!(s.truncated);
        assert!(s.entries.iter().all(|e| e.name != "link" && e.name != ".hidden"));
        assert_eq!(
            scan_path(&stage.path().join("missing")).status,
            DownloadsStatus::Missing
        );
    }
}
