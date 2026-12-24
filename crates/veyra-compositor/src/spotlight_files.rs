//! Bounded, ephemeral filename search of an explicitly selected local folder.
//! The compositor never reads file contents as part of lookup.
use std::{
    collections::VecDeque,
    ffi::{OsStr, OsString},
    fs,
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
pub(crate) use veyra_files::open_file::{OpenStatus, ScopedRoot as Root};
use veyra_files::open_file::{ScopedIdentity, open_scoped};

const MAX_SCAN: usize = 8192;
const MAX_QUEUE: usize = 512;
const MAX_DEPTH: usize = 8;
const LIMIT: usize = 6;
const SLICE: Duration = Duration::from_millis(180);

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct Hit {
    pub name: String,
    pub detail: String,
    pub is_dir: bool,
    executable: bool,
    parts: Vec<OsString>,
    observed: ScopedIdentity,
}

impl Hit {
    pub(crate) fn themed_art(&self, root: &Root) -> veyra_ui::file_art::FileArt {
        // The path and raw filename come from the already-scoped descriptor
        // enumeration; classification does not open content or broaden scope.
        let path = self
            .parts
            .iter()
            .fold(root.path().to_owned(), |p, part| p.join(part));
        veyra_ui::file_art::classify(
            self.parts
                .last()
                .map_or(OsStr::new(""), OsString::as_os_str),
            self.is_dir,
            self.executable,
            Some(&path),
        )
    }
}

pub(crate) fn configured_root() -> Option<Root> {
    // Unlike the file browser's normal Home default, Spotlight never assumes
    // permission to enumerate a whole home directory. An empty/invalid
    // explicit root also never silently broadens the search.
    let root = std::env::var_os("VEYRA_SPOTLIGHT_ROOT")
        .or_else(|| std::env::var_os("VEYRA_FILES_START_DIR"))?;
    Root::new(PathBuf::from(root)).ok()
}

pub(crate) fn search(root: &Root, query: &str, mut cancelled: impl FnMut() -> bool) -> Vec<Hit> {
    let query = normalize(query.trim());
    if query.is_empty() || query.chars().count() > 128 || cancelled() {
        return Vec::new();
    }
    let tokens: Vec<&str> = query.split_whitespace().take(9).collect();
    if tokens.len() > 8 {
        return Vec::new();
    }
    let deadline = Instant::now() + SLICE;
    let Ok(anchor) = root.current() else {
        return Vec::new();
    };
    let mut dirs: VecDeque<Vec<OsString>> = VecDeque::from([Vec::new()]);
    let mut examined = 0;
    let mut best = Vec::<(u8, usize, String, Hit)>::with_capacity(LIMIT + 1);
    'scan: while let Some(parts) = dirs.pop_front() {
        if cancelled() {
            return Vec::new();
        }
        if Instant::now() >= deadline {
            break;
        }
        let Some(dir) = anchor
            .try_clone()
            .ok()
            .and_then(|pin| root.descend(pin, &parts).ok())
        else {
            continue;
        };
        // Enumerate the already-revalidated directory descriptor, never an
        // arbitrary symlink pathname supplied by a result or search query.
        let Ok(entries) = fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd())) else {
            continue;
        };
        for entry in entries {
            if cancelled() {
                return Vec::new();
            }
            if examined == MAX_SCAN || Instant::now() >= deadline {
                break 'scan;
            }
            examined += 1;
            let Ok(entry) = entry else { continue };
            let leaf = entry.file_name();
            let normal = normalize(&leaf.to_string_lossy());
            let rank = match_rank(&normal, &query, &tokens);
            let descend = parts.len() < MAX_DEPTH && dirs.len() < MAX_QUEUE;
            // A non-matching ordinary entry does not need a descriptor.
            if rank.is_none() && (!descend || entry.file_type().ok().is_none_or(|ty| !ty.is_dir()))
            {
                continue;
            }
            let Ok(pin) = root.child(&dir, &leaf) else {
                continue;
            };
            let Ok(meta) = pin.metadata() else {
                continue;
            };
            let folder = meta.is_dir();
            let mut path = parts.clone();
            path.push(leaf.clone());
            if folder && descend {
                dirs.push_back(path.clone());
            }
            if let Some(rank) = rank {
                best.push((
                    rank,
                    parts.len(),
                    normal,
                    Hit {
                        name: display(&leaf),
                        detail: breadcrumb(root.path(), &parts),
                        is_dir: folder,
                        executable: meta.is_file() && meta.mode() & 0o111 != 0,
                        parts: path,
                        observed: ScopedIdentity::observed(&meta),
                    },
                ));
                best.sort_unstable_by(|a, b| {
                    (&a.0, &a.1, &a.2, &a.3.parts).cmp(&(&b.0, &b.1, &b.2, &b.3.parts))
                });
                best.truncate(LIMIT);
            }
        }
    }
    if cancelled() {
        Vec::new()
    } else {
        best.into_iter().map(|(_, _, _, hit)| hit).collect()
    }
}

pub(crate) fn open(root: &Root, hit: &Hit, nested_socket: &Path) -> OpenStatus {
    open_scoped(root, &hit.parts, hit.observed, nested_socket)
}

fn normalize(text: &str) -> String {
    text.to_lowercase().replace('ё', "е")
}

fn match_rank(name: &str, query: &str, tokens: &[&str]) -> Option<u8> {
    if name == query {
        Some(0)
    } else if name.starts_with(query) {
        Some(1)
    } else if tokens.iter().all(|term| {
        name.split(|c: char| !c.is_alphanumeric())
            .any(|word| word.starts_with(term))
    }) {
        Some(2)
    } else if tokens.iter().all(|term| name.contains(term)) {
        Some(3)
    } else {
        None
    }
}

fn display(name: &OsStr) -> String {
    name.to_string_lossy()
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
                '�'
            } else {
                c
            }
        })
        .take(128)
        .collect()
}

fn breadcrumb(root: &Path, parts: &[OsString]) -> String {
    // Only the root's visible basename and its relative path; never show
    // absolute home/user names or throw away raw identity used for opening.
    let base = root
        .file_name()
        .map_or_else(|| "Рабочая папка".into(), display);
    let mut breadcrumb = base;
    for item in parts {
        breadcrumb.push_str(" / ");
        breadcrumb.push_str(&display(item));
    }
    breadcrumb.chars().take(160).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{
        ffi::OsStringExt,
        fs::{PermissionsExt, symlink},
    };
    use tempfile::tempdir;

    #[test]
    fn ranks_visible_names_and_preserves_exact_raw_components() {
        let sandbox = tempdir().unwrap();
        let dir = sandbox.path().join("Рабочая папка");
        fs::create_dir_all(dir.join("Подпапка")).unwrap();
        fs::write(dir.join("Ёлка"), b"sample").unwrap();
        fs::write(dir.join("Подпапка/ёлка.txt"), b"sample").unwrap();
        let unusual = OsString::from_vec(b"some-r\xff.txt".to_vec());
        fs::write(dir.join(&unusual), b"sample").unwrap();
        let root = Root::new(dir).unwrap();
        let results = search(&root, "ЕлКа", || false);
        assert_eq!(
            results.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(),
            ["Ёлка", "ёлка.txt"],
        );
        assert!(results[1].detail.ends_with(" / Подпапка"));
        assert_eq!(search(&root, "some-r", || false)[0].parts, [unusual]);
        let folders = search(&root, "подпап", || false);
        assert_eq!(folders.len(), 1);
        assert!(folders[0].is_dir);
    }

    #[test]
    fn suppresses_hidden_links_executables_and_limits_matches() {
        let sandbox = tempdir().unwrap();
        let dir = sandbox.path().join("scope");
        fs::create_dir_all(dir.join(".private")).unwrap();
        fs::write(dir.join(".private/tag-leak"), b"x").unwrap();
        fs::write(dir.join(".tag"), b"x").unwrap();
        fs::write(sandbox.path().join("tag-outside"), b"x").unwrap();
        symlink(sandbox.path().join("tag-outside"), dir.join("tag-link")).unwrap();
        symlink(sandbox.path(), dir.join("tag-linked-dir")).unwrap();
        fs::write(dir.join("tag.desktop"), b"[Desktop Entry]").unwrap();
        let exec = dir.join("tag-executable");
        fs::write(&exec, b"x").unwrap();
        fs::set_permissions(&exec, fs::Permissions::from_mode(0o700)).unwrap();
        let root = Root::new(dir.clone()).unwrap();
        assert!(search(&root, "tag", || false).is_empty());
        for i in 0..12 {
            fs::write(dir.join(format!("tag-{i:02}.txt")), b"x").unwrap();
        }
        let results = search(&root, "tag", || false);
        assert_eq!(results.len(), LIMIT);
        assert_eq!(results[0].name, "tag-00.txt");
        assert_eq!(results[5].name, "tag-05.txt");
        let mut checks = 0;
        assert!(
            search(&root, "tag", || {
                checks += 1;
                checks > 3
            })
            .is_empty()
        );
    }

    #[test]
    fn rejects_stale_result_replaced_root_and_pseudo_filesystem() {
        let sandbox = tempdir().unwrap();
        let dir = sandbox.path().join("scope");
        fs::create_dir(&dir).unwrap();
        let file = dir.join("file.txt");
        fs::write(&file, b"old").unwrap();
        let root = Root::new(dir.clone()).unwrap();
        let hit = search(&root, "file", || false).pop().unwrap();
        fs::write(&file, b"new and changed").unwrap();
        // Refusal occurs before any GIO command can run.
        assert_eq!(
            open(&root, &hit, Path::new("/nonexistent/wayland")),
            OpenStatus::Refused
        );
        fs::rename(&dir, sandbox.path().join("old")).unwrap();
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("file.txt"), b"replacement").unwrap();
        assert!(search(&root, "file", || false).is_empty());
        assert!(Root::new(PathBuf::from("/proc")).is_err());
        assert!(Root::new(PathBuf::from("/")).is_err());
        symlink(&dir, sandbox.path().join("scope-link")).unwrap();
        assert!(Root::new(sandbox.path().join("scope-link")).is_err());
    }
}
