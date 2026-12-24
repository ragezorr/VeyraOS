use crate::file_operations::{ChangedEntry, Directory, Source, TrashEntry, TrashListing};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs, io,
    path::{Path, PathBuf},
};

pub struct Entry {
    pub key: OsString,
    pub name: String,
    pub folder: bool,
    pub size: String,
    pub modified: String,
    pub source: Option<Source>,
    pub trash: Option<TrashEntry>,
}

impl Entry {
    fn timestamp(&self) -> Option<(i64, i64)> {
        self.source
            .as_ref()
            .map(Source::modified)
            .or_else(|| self.trash.as_ref().map(TrashEntry::modified))
    }
    fn byte_size(&self) -> Option<u64> {
        if self.folder {
            return None;
        }
        self.source
            .as_ref()
            .map(Source::size)
            .or_else(|| self.trash.as_ref().map(TrashEntry::size))
    }
    fn kind(&self) -> &'static str {
        let name = self
            .trash
            .as_ref()
            .map_or(self.key.as_os_str(), |record| record.name());
        let executable = self
            .source
            .as_ref()
            .is_some_and(Source::has_executable_mode);
        crate::view::EntryArtwork::kind_label(name, self.folder, executable)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortKey {
    #[default]
    Name,
    Modified,
    Kind,
    Size,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SortSpec {
    pub key: SortKey,
    pub descending: bool,
}

impl SortSpec {
    fn compare(self, a: &Entry, b: &Entry) -> Ordering {
        let name = || {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.key.cmp(&b.key))
        };
        let direction = |order: Ordering| {
            if self.descending {
                order.reverse()
            } else {
                order
            }
        };
        let primary = match self.key {
            SortKey::Name => b.folder.cmp(&a.folder).then_with(|| direction(name())),
            SortKey::Modified => compare_optional(a.timestamp(), b.timestamp(), self.descending),
            SortKey::Kind => direction(a.kind().cmp(b.kind())),
            SortKey::Size => compare_optional(a.byte_size(), b.byte_size(), self.descending),
        };
        primary.then_with(name)
    }
}

fn compare_optional<T: Ord>(a: Option<T>, b: Option<T>, descending: bool) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => {
            if descending {
                b.cmp(&a)
            } else {
                a.cmp(&b)
            }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

#[derive(Clone, Hash, PartialEq, Eq)]
enum Location {
    Directory(Vec<OsString>),
    Trash,
}

/// Read-only row captured as the column was left; never an operation target.
#[derive(Clone, Debug)]
pub struct ColumnRow {
    pub key: OsString,
    pub name: String,
    pub folder: bool,
}

#[derive(Clone, Debug)]
pub struct AncestorColumn {
    pub depth: usize,
    pub title: String,
    pub rows: Vec<ColumnRow>,
    pub row_offset: usize,
    pub active: OsString,
}

pub struct Browser {
    root: Option<PathBuf>,
    observed_root: Option<PathBuf>,
    history: Vec<Location>,
    cursor: usize,
    sorts: HashMap<Location, SortSpec>,
    column_snapshots: HashMap<Vec<OsString>, Vec<ColumnRow>>,
    pub operation_dir: Option<Directory>,
    pub entries: Vec<Entry>,
    pub error: Option<String>,
}
impl Browser {
    pub fn new() -> Self {
        let root = std::env::var_os("VEYRA_FILES_START_DIR")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from);
        Self::at(root)
    }
    fn at(root: Option<PathBuf>) -> Self {
        let mut s = Self {
            root,
            observed_root: None,
            history: vec![Location::Directory(vec![])],
            cursor: 0,
            sorts: HashMap::new(),
            column_snapshots: HashMap::new(),
            operation_dir: None,
            entries: vec![],
            error: None,
        };
        s.refresh();
        s
    }
    pub fn path(&self) -> &[OsString] {
        match &self.history[self.cursor] {
            Location::Directory(path) => path,
            Location::Trash => &[],
        }
    }

    pub fn root_path(&self) -> Option<&Path> {
        self.observed_root.as_deref()
    }

    pub fn in_trash(&self) -> bool {
        self.history[self.cursor] == Location::Trash
    }

    pub fn go_trash(&mut self) {
        self.go_to(Location::Trash);
    }

    pub fn record_trash_listing(&mut self, listing: TrashListing) {
        if !self.in_trash() {
            return;
        }
        self.entries = listing
            .entries
            .into_iter()
            .map(|entry| Entry {
                key: entry.key().to_os_string(),
                name: display_name(entry.name()),
                folder: false,
                size: display_size(entry.size()),
                modified: display_modified(Some(entry.modified())),
                source: None,
                trash: Some(entry),
            })
            .collect();
        self.sort_entries();
    }

    pub fn record_restored(&mut self, record: &TrashEntry) -> bool {
        let previous = self.entries.len();
        if self.in_trash() {
            self.entries
                .retain(|entry| entry.trash.as_ref() != Some(record));
        }
        self.entries.len() != previous
    }
    pub fn back(&self) -> bool {
        self.cursor > 0
    }
    pub fn forward(&self) -> bool {
        self.cursor + 1 < self.history.len()
    }
    pub fn step(&mut self, d: i32) {
        if (d < 0 && self.back()) || (d > 0 && self.forward()) {
            self.remember_column();
            self.cursor = (self.cursor as i32 + d) as usize;
            self.refresh();
        }
    }
    pub fn go(&mut self, p: Vec<OsString>) {
        self.go_to(Location::Directory(p));
    }

    fn go_to(&mut self, p: Location) {
        if p == self.history[self.cursor] {
            return;
        }
        self.remember_column();
        self.history.truncate(self.cursor + 1);
        self.history.push(p);
        if self.history.len() > 64 {
            self.history.remove(0);
        }
        self.cursor = self.history.len() - 1;
        self.refresh();
    }
    fn remember_column(&mut self) {
        if self.in_trash() || self.operation_dir.is_none() {
            return;
        }
        let path = self.path().to_vec();
        if self.column_snapshots.len() >= 25 && !self.column_snapshots.contains_key(&path) {
            self.column_snapshots.retain(|p, _| path.starts_with(p));
        }
        let rows = self
            .entries
            .iter()
            .map(|e| ColumnRow {
                key: e.key.clone(),
                name: e.name.clone(),
                folder: e.folder,
            })
            .collect();
        self.column_snapshots.insert(path, rows);
    }

    /// Keep the two nearest ancestor columns. Snapshots are only used to show
    /// navigation choices: choosing one always reopens through normal path checks.
    pub fn ancestor_columns(&self, limit: usize, max_rows: usize) -> Vec<AncestorColumn> {
        let path = self.path();
        (path.len().saturating_sub(limit)..path.len())
            .map(|depth| {
                let active = path[depth].clone();
                let cached = self.column_snapshots.get(&path[..depth]);
                let (row_offset, rows) = if let Some(cached) = cached {
                    let selected = cached.iter().position(|row| row.key == active).unwrap_or(0);
                    let start = selected
                        .saturating_sub(max_rows / 2)
                        .min(cached.len().saturating_sub(max_rows));
                    (
                        start,
                        cached.iter().skip(start).take(max_rows).cloned().collect(),
                    )
                } else {
                    (
                        0,
                        vec![ColumnRow {
                            key: active.clone(),
                            name: display_name(&active),
                            folder: true,
                        }],
                    )
                };
                AncestorColumn {
                    depth,
                    active,
                    row_offset,
                    title: depth
                        .checked_sub(1)
                        .and_then(|i| path.get(i))
                        .map(|part| display_name(part))
                        .unwrap_or_else(|| "Домой".into()),
                    rows,
                }
            })
            .collect()
    }

    pub fn ancestor_choice(
        &self,
        depth: usize,
        row: usize,
    ) -> Option<(Vec<OsString>, OsString, bool)> {
        let path = self.path();
        let active = path.get(depth)?;
        if let Some(rows) = self.column_snapshots.get(&path[..depth]) {
            let entry = rows.get(row)?;
            Some((path[..depth].to_vec(), entry.key.clone(), entry.folder))
        } else if row == 0 {
            Some((path[..depth].to_vec(), active.clone(), true))
        } else {
            None
        }
    }

    pub fn open(&mut self, i: usize) {
        if self.in_trash() {
            return;
        }
        if let Some(e) = self.entries.get(i).filter(|x| x.folder) {
            let mut p = self.path().to_vec();
            if p.len() < 24 {
                p.push(e.key.clone());
                self.go(p);
            }
        }
    }
    pub fn regular_file_target(&self, index: usize) -> Option<(PathBuf, Vec<OsString>)> {
        if self.in_trash() {
            return None;
        }
        let entry = self.entries.get(index).filter(|entry| !entry.folder)?;
        let mut parts = self.path().to_vec();
        parts.push(entry.key.clone());
        Some((self.root.clone()?, parts))
    }
    pub fn title(&self) -> String {
        if self.in_trash() {
            return "Корзина".into();
        }
        self.path()
            .last()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Домой".into())
    }
    pub(super) fn refresh_after_drag(&mut self) { self.refresh(); }
    fn refresh(&mut self) {
        self.error = None;
        if self.in_trash() {
            self.operation_dir = None;
            self.entries.clear();
            return;
        }
        match self.read() {
            Ok((root, directory, entries)) => {
                self.observed_root = Some(root);
                self.operation_dir = Some(directory);
                self.entries = entries;
            }
            Err(_) => {
                self.operation_dir = None;
                self.error = Some("Папка недоступна".into());
                self.entries.clear();
            }
        }
        self.sort_entries();
    }
    pub fn sort_spec(&self) -> SortSpec {
        self.sorts
            .get(&self.history[self.cursor])
            .copied()
            .unwrap_or_default()
    }

    pub fn toggle_sort(&mut self, key: SortKey) {
        let previous = self.sort_spec();
        let next = SortSpec {
            key,
            descending: previous.key == key && !previous.descending,
        };
        let location = self.history[self.cursor].clone();
        if self.sorts.len() >= 128 && !self.sorts.contains_key(&location) {
            self.sorts.retain(|p, _| self.history.contains(p));
        }
        self.sorts.insert(location, next);
        self.sort_entries();
    }

    fn sort_entries(&mut self) {
        let spec = self.sort_spec();
        self.entries.sort_by(|a, b| spec.compare(a, b));
    }
    pub fn record_created(&mut self, change: ChangedEntry) -> Option<OsString> {
        let source = change.source?;
        let key: OsString = change.name.clone().into();
        self.entries.retain(|entry| entry.key != key);
        self.entries.push(Entry {
            key: key.clone(),
            name: change.name,
            folder: true,
            size: "—".into(),
            modified: display_modified(Some(source.modified())),
            source: Some(source),
            trash: None,
        });
        self.sort_entries();
        Some(key)
    }
    fn copied_entry(change: ChangedEntry) -> Option<Entry> {
        let source = change.source?;
        let key = source.key().to_os_string();
        let folder = source.can_copy_folder();
        Some(Entry {
            name: display_name(&key),
            key,
            folder,
            size: if folder {
                "—".into()
            } else {
                display_size(source.size())
            },
            modified: display_modified(Some(source.modified())),
            source: Some(source),
            trash: None,
        })
    }

    pub fn record_copied(&mut self, change: ChangedEntry) -> Option<OsString> {
        let entry = Self::copied_entry(change)?;
        let key = entry.key.clone();
        self.entries.retain(|item| item.key != key);
        self.entries.push(entry);
        self.sort_entries();
        Some(key)
    }

    pub fn record_copied_batch(&mut self, changes: Vec<ChangedEntry>) -> bool {
        let additions: Vec<_> = changes.into_iter().filter_map(Self::copied_entry).collect();
        if additions.is_empty() {
            return false;
        }
        let keys: HashSet<_> = additions.iter().map(|entry| &entry.key).collect();
        self.entries.retain(|entry| !keys.contains(&entry.key));
        self.entries.extend(additions);
        self.sort_entries();
        true
    }

    pub fn invalidate_source(&mut self, source: &Source) {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.source.as_ref() == Some(source))
        {
            entry.source = None;
        }
    }

    pub fn record_departed(&mut self, source: &Source) -> bool {
        let previous = self.entries.len();
        self.entries
            .retain(|entry| entry.source.as_ref() != Some(source));
        self.entries.len() != previous
    }

    pub fn record_renamed(&mut self, previous: &OsStr, change: ChangedEntry) -> Option<OsString> {
        let source = change.source?;
        let key: OsString = change.name.clone().into();
        // A stale listing may still display a previously removed destination.
        self.entries
            .retain(|entry| entry.key != key || entry.key == previous);
        let item = self
            .entries
            .iter_mut()
            .find(|entry| entry.key == previous)?;
        item.key = key.clone();
        item.name = change.name;
        item.modified = display_modified(Some(source.modified()));
        item.source = Some(source);
        self.sort_entries();
        Some(key)
    }
    fn read(&self) -> io::Result<(PathBuf, Directory, Vec<Entry>)> {
        let root = self
            .root
            .as_ref()
            .ok_or_else(|| io::Error::other("home not configured"))?;
        if !root.is_absolute() {
            return Err(io::Error::other("root must be absolute"));
        }
        let anchor = root.canonicalize()?;
        let mut current = anchor.clone();
        for piece in self.path() {
            current.push(piece);
            if !fs::symlink_metadata(&current)?.is_dir() {
                return Err(io::Error::other("not a directory"));
            }
        }
        let current = current.canonicalize()?;
        if !current.starts_with(&anchor) {
            return Err(io::Error::other("outside root"));
        }
        let dir_meta = fs::symlink_metadata(&current)?;
        let directory = Directory::observed(anchor.clone(), self.path().to_vec(), &dir_meta)
            .map_err(|_| io::Error::other("invalid file operation directory"))?;
        let mut entries = Vec::new();
        for e in fs::read_dir(current)?.take(2048).filter_map(Result::ok) {
            let Ok(t) = e.file_type() else { continue };
            if !(t.is_dir() || t.is_file()) {
                continue;
            }
            let key = e.file_name();
            let name = display_name(&key);
            if name.starts_with('.') {
                continue;
            }
            let meta = e.metadata().ok();
            let source = meta
                .as_ref()
                .and_then(|m| Source::in_directory(&directory, key.clone(), m).ok());
            let size = if t.is_dir() {
                "—".into()
            } else {
                meta.map(|m| display_size(m.len()))
                    .unwrap_or_else(|| "—".into())
            };
            entries.push(Entry {
                key,
                name,
                folder: t.is_dir(),
                size,
                modified: display_modified(source.as_ref().map(Source::modified)),
                source,
                trash: None,
            });
        }
        Ok((anchor, directory, entries))
    }
}

fn display_name(key: &OsStr) -> String {
    key.to_string_lossy()
        .chars()
        .map(|c| if c.is_control() { '�' } else { c })
        .take(180)
        .collect()
}

fn display_modified(timestamp: Option<(i64, i64)>) -> String {
    let Some((seconds, _)) = timestamp else {
        return "—".into();
    };
    let time: libc::time_t = seconds;
    let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: valid pointers; localtime_r initializes output on success.
    let local = unsafe {
        if libc::localtime_r(&time, local.as_mut_ptr()).is_null() {
            return "—".into();
        }
        local.assume_init()
    };
    format!(
        "{:02}.{:02}.{:04}",
        local.tm_mday,
        local.tm_mon + 1,
        local.tm_year + 1900
    )
}

fn display_size(size: u64) -> String {
    if size < 1024 {
        format!("{size} Б")
    } else if size < 1024 * 1024 {
        format!("{:.1} КБ", size as f64 / 1024.)
    } else if size < 1024 * 1024 * 1024 {
        format!("{:.1} МБ", size as f64 / (1024. * 1024.))
    } else {
        format!("{:.1} ГБ", size as f64 / (1024. * 1024. * 1024.))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sort_raw_metadata_remembers_folder() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("Folder"))?;
        fs::write(root.path().join("A-large.txt"), vec![0; 10000])?;
        fs::write(root.path().join("Z-small.txt"), vec![0; 2])?;
        let mut b = Browser::at(Some(root.path().into()));
        assert_eq!(b.entries[0].name, "Folder");
        assert_ne!(b.entries[1].modified, "—");
        b.toggle_sort(SortKey::Size);
        assert_eq!(b.entries[0].name, "Z-small.txt");
        assert_eq!(b.entries[2].name, "Folder");
        b.toggle_sort(SortKey::Size);
        assert_eq!(b.entries[0].name, "A-large.txt");
        b.open(2);
        assert_eq!(b.sort_spec(), SortSpec::default());
        b.step(-1);
        assert_eq!(
            b.sort_spec(),
            SortSpec {
                key: SortKey::Size,
                descending: true
            }
        );
        assert_eq!(b.entries[0].name, "A-large.txt");
        assert_eq!(
            compare_optional(Some((1, 5)), Some((1, 9)), true),
            Ordering::Greater
        );
        assert_eq!(compare_optional(Some(1), None, true), Ordering::Less);
        Ok(())
    }

    #[test]
    fn sort_kind_matches_actual_raw_type_labels() -> io::Result<()> {
        use std::os::unix::ffi::OsStringExt;
        let root = tempfile::tempdir()?;
        let long = OsString::from_vec([vec![b'x'; 190], b".PDF".to_vec()].concat());
        for name in [
            &long,
            &"movie.mp4".into(),
            &"note.txt".into(),
            &"photo.png".into(),
        ] {
            fs::write(root.path().join(name), b"fixture")?;
        }
        let mut b = Browser::at(Some(root.path().into()));
        b.toggle_sort(SortKey::Kind);
        let kinds: Vec<_> = b.entries.iter().map(Entry::kind).collect();
        assert_eq!(kinds, ["PDF", "Видео", "Изображение", "Текст"]);
        let pdf = &b.entries[0];
        assert!(!pdf.name.ends_with(".PDF"));
        assert_eq!(pdf.key, long);
        b.toggle_sort(SortKey::Kind);
        assert_eq!(b.entries[0].kind(), "Текст");
        Ok(())
    }

    #[test]
    fn logical_trash_history_cannot_resolve_ordinary_file_targets() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        fs::write(root.path().join("file.txt"), "fixture")?;
        let mut browser = Browser::at(Some(root.path().into()));
        assert!(browser.regular_file_target(0).is_some());
        browser.go_trash();
        assert!(browser.in_trash() && browser.operation_dir.is_none());
        assert_eq!(browser.title(), "Корзина");
        assert!(browser.regular_file_target(0).is_none());
        browser.open(0);
        assert!(browser.in_trash());
        browser.step(-1);
        assert!(!browser.in_trash());
        assert!(browser.regular_file_target(0).is_some());
        browser.step(1);
        assert!(browser.in_trash() && browser.operation_dir.is_none());
        Ok(())
    }

    #[test]
    fn contained_read_only_navigation() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let sub = root.path().join("Documents");
        fs::create_dir(&sub)?;
        fs::write(sub.join("note.txt"), "fixture contents")?;
        fs::write(sub.join(".hidden"), "skip")?;
        std::os::unix::fs::symlink(root.path().parent().unwrap(), root.path().join("escape"))?;
        let mut b = Browser::at(Some(root.path().into()));
        assert_eq!(b.entries.len(), 1);
        b.open(0);
        assert_eq!(b.title(), "Documents");
        assert_eq!(b.entries.len(), 1);
        assert_eq!(b.entries[0].name, "note.txt");
        b.step(-1);
        assert!(b.forward());
        b.step(1);
        assert_eq!(b.entries[0].name, "note.txt");
        Ok(())
    }
}
