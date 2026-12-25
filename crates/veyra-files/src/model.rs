#[path = "folder_preferences.rs"]
mod folder_preferences;
#[path = "grouping.rs"]
mod grouping;
pub use grouping::{GroupKey,GroupSection};
use crate::{file_operations::{ChangedEntry, Directory, Source, TrashEntry, TrashListing}, storage::{Catalog, Volume}};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs, io,
    path::{Path, PathBuf},
    os::unix::ffi::{OsStrExt,OsStringExt},
    hash::{Hash,Hasher},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: OsString,
    pub name: String,
    pub folder: bool,
    pub size: String,
    pub modified: String,
    pub source: Option<Source>,
    pub trash: Option<TrashEntry>,
    /// Read-only scoped result proof. It is deliberately separate from Source,
    /// which is authority for ordinary per-directory operations.
    pub collection:Option<CollectionProof>,
}

impl Entry {
    pub fn actual_name(&self)->&OsStr {
        self.collection.as_ref().map(|p|p.source().key())
            .or_else(||self.trash.as_ref().map(TrashEntry::name)).unwrap_or(self.key.as_os_str())
    }
    /// Exact source for display metadata only. Never feed this to mutation workers.
    pub fn display_source(&self)->Option<&Source>{
        self.source.as_ref().or_else(||self.collection.as_ref().map(CollectionProof::source))
    }
    pub fn collection_parent_label(&self)->Option<String>{
        let parts=self.collection.as_ref()?.parent_parts();
        Some(if parts.is_empty(){"Домой".into()}else{parts.iter().map(|p|display_name(p)).collect::<Vec<_>>().join(" / ")})
    }
    fn timestamp(&self) -> Option<(i64, i64)> {
        self.display_source()
            .map(Source::modified)
            .or_else(|| self.trash.as_ref().map(TrashEntry::modified))
    }
    fn byte_size(&self) -> Option<u64> {
        if self.folder && self.trash.is_none() {
            return None;
        }
        self.display_source()
            .map(Source::size)
            .or_else(|| self.trash.as_ref().map(TrashEntry::size))
    }
    fn kind(&self) -> &'static str {
        let name=self.actual_name();
        let executable=self.display_source().is_some_and(Source::has_executable_mode);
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

/// Stable location identity. A smart folder's name is a display label, not its identity.
#[derive(Clone,Copy,Debug,Hash,PartialEq,Eq)]
pub enum CollectionId { Tag(u8), Smart([u8;16]) }
#[derive(Clone,Debug)]
pub struct CollectionLocation { pub id:CollectionId,pub title:String }
impl PartialEq for CollectionLocation {fn eq(&self,other:&Self)->bool{self.id==other.id}}
impl Eq for CollectionLocation{}
impl Hash for CollectionLocation {fn hash<H:Hasher>(&self,state:&mut H){self.id.hash(state)}}

/// Opaque async publication permit for exactly the current navigation incarnation.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct CollectionTicket { tab:u64,epoch:u64 }

/// A result is not a filesystem target until its original scoped proof is
/// revalidated by the appropriate collection backend.
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum CollectionProof {
    Tag(crate::file_operations::tags::TaggedHit),
    Smart{hit:crate::file_operations::recursive_search::Hit,scope:crate::file_operations::recursive_search::SearchScope},
}
impl CollectionProof{
    pub fn source(&self)->&Source{match self{Self::Tag(hit)=>&hit.source,Self::Smart{hit,..}=>&hit.source}}
    pub fn parent(&self)->&Directory{match self{Self::Tag(hit)=>&hit.parent,Self::Smart{hit,..}=>&hit.parent}}
    pub fn parent_parts(&self)->&[OsString]{match self{Self::Tag(hit)=>hit.parent_parts(),Self::Smart{hit,..}=>hit.parent_parts()}}
    fn matches_location(&self,id:CollectionId)->bool{
        match (self,id){(Self::Tag(_),CollectionId::Tag(n))=>n<7,(Self::Smart{scope,..},CollectionId::Smart(_))=>!scope.is_volume(),_=>false}
    }
    fn belongs_to_root(&self,root:&Path)->bool{
        // Compare exact observed parent proof, raw path and source-parent relation;
        // no filesystem I/O is necessary on the paint/UI thread.
        let mut expected=root.to_path_buf();expected.extend(self.parent_parts());expected.push(self.source().key());
        self.parent().clipboard_path(self.source()).as_ref()==Some(&expected)
    }
    fn key(&self,ticket:CollectionTicket)->OsString{
        // An opaque, non-path row identity; the NUL prefix is intentionally
        // impossible in a real filename. Include the navigation epoch so an
        // old selection cannot silently select a replacement in a new query.
        let mut bytes=b"\0veyra-collection\0".to_vec();
        bytes.extend_from_slice(&ticket.tab.to_le_bytes());
        bytes.extend_from_slice(&ticket.epoch.to_le_bytes());
        for part in self.parent_parts().iter().map(OsString::as_os_str).chain(std::iter::once(self.source().key())){
            let raw=part.as_bytes();
            bytes.extend_from_slice(&(raw.len() as u64).to_le_bytes());
            bytes.extend_from_slice(raw);
        }
        OsString::from_vec(bytes)
    }
}

#[derive(Clone, Hash, PartialEq, Eq)]
enum Location {
    Directory(Vec<OsString>),
    Locations,
    Volume(Volume, Vec<OsString>),
    Trash,
    Collection(CollectionLocation),
}

/// Durable view preference, independent of the entry ordering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FolderView {
    pub style: crate::view::ViewStyle,
    pub icon_size: u16,
}
impl Default for FolderView {
    fn default() -> Self {
        Self { style: crate::view::ViewStyle::Grid, icon_size: 64 }
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TabInfo {
    pub id: u64,
    pub title: String,
    pub active: bool,
}

const MAX_TABS: usize = 8;
struct ParkedTab {
    history: Vec<Location>,
    cursor: usize,
}
struct TabSlot {
    id: u64,
    // None is exclusively the active tab. Inactive tabs contain no live
    // listing, operation directory or mutation authority.
    navigation: Option<ParkedTab>,
    ui: Option<TabUiSnapshot>,
}
struct TabUiSnapshot {
    location: Location,
    directory: Option<Directory>,
    scroll: f32,
    // Source metadata is only an opaque comparison stamp, never surfaced
    // as a target. Restored selections come from the fresh listing.
    selected: Vec<(OsString, Source)>,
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

// Bound the synchronous snapshot, but never silently claim it is complete.
// The next stage makes directory enumeration incremental and asynchronous.
const MAX_LISTED_ENTRIES: usize = 16_384;
const MAX_SCANNED_ENTRIES: usize = 65_536;

pub struct Browser {
    root: Option<PathBuf>,
    observed_root: Option<PathBuf>,
    history: Vec<Location>,
    cursor: usize,
    sorts: HashMap<Location, SortSpec>,
    groups: HashMap<Location, GroupKey>,
    grouped_sections: Vec<GroupSection>,
    views: HashMap<Location, FolderView>,
    preferences: folder_preferences::Store,
    tabs: Vec<TabSlot>,
    active_tab: u64,
    next_tab: u64,
    column_snapshots: HashMap<Vec<OsString>, Vec<ColumnRow>>,
    pub operation_dir: Option<Directory>,
    read_only_dir: Option<Directory>,
    revealed_hidden: Option<(Directory, Source)>,
    catalog: Catalog,
    volumes: Vec<Volume>,
    pub entries: Vec<Entry>,
    pub error: Option<String>,
    pub listing_incomplete: bool,
    collection_epoch:u64,
    collection_loading:bool,
    collection_refreshing:bool,
}
impl Browser {
    pub fn new() -> Self {
        let root = std::env::var_os("VEYRA_FILES_START_DIR")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from);
        let mut browser = Self::at(root);
        browser.catalog = Catalog::current();
        browser.preferences = folder_preferences::Store::from_environment();
        browser.sort_entries();
        browser
    }
    fn at(root: Option<PathBuf>) -> Self {
        let mut s = Self {
            root,
            observed_root: None,
            history: vec![Location::Directory(vec![])],
            cursor: 0,
            sorts: HashMap::new(),
            groups: HashMap::new(),
            grouped_sections: Vec::new(),
            views: HashMap::new(),
            preferences: folder_preferences::Store::disabled(),
            tabs: vec![TabSlot { id: 1, navigation: None, ui: None }],
            active_tab: 1,
            next_tab: 2,
            column_snapshots: HashMap::new(),
            operation_dir: None,
            read_only_dir: None,
            revealed_hidden: None,
            catalog: Catalog::Disabled,
            volumes: Vec::new(),
            entries: vec![],
            error: None,
            listing_incomplete: false,
            collection_epoch:0,
            collection_loading:false,
            collection_refreshing:false,
        };
        s.refresh();
        s
    }
    pub fn active_tab_id(&self) -> u64 { self.active_tab }

    pub fn tabs(&self) -> Vec<TabInfo> {
        self.tabs.iter().map(|slot| {
            let active = slot.id == self.active_tab;
            let location = slot.navigation.as_ref().map_or(
                &self.history[self.cursor], |tab| &tab.history[tab.cursor],
            );
            TabInfo { id: slot.id, title: location_title(location), active }
        }).collect()
    }

    pub fn can_add_tab(&self) -> bool {
        self.tabs.len() < MAX_TABS && self.next_tab < u64::MAX
    }

    /// Duplicate the currently visible location, with fresh back/forward
    /// history. Never rebind by a volume's displayed name or mount path.
    pub fn add_tab(&mut self) -> Option<u64> {
        if !self.can_add_tab() { return None; }
        let id = self.next_tab;
        self.next_tab = self.next_tab.checked_add(1)?;
        self.tabs.push(TabSlot {
            id,
            navigation: Some(ParkedTab { history: vec![self.history[self.cursor].clone()], cursor: 0 }),
            ui: None,
        });
        let switched = self.switch_tab(id);
        debug_assert!(switched);
        if !switched { self.tabs.pop(); return None; }
        Some(id)
    }

    /// Switch returns true only for an actual active-tab change. Reactivate
    /// from an observed location and fresh listing, never stale entries.
    pub fn switch_tab(&mut self, id: u64) -> bool {
        if id == self.active_tab { return false; }
        let Some(new) = self.tabs.iter().position(|slot| slot.id == id) else { return false; };
        let Some(old) = self.tabs.iter().position(|slot| slot.id == self.active_tab) else { return false; };
        let Some(parked) = self.tabs[new].navigation.take() else { return false; };
        self.tabs[old].navigation = Some(ParkedTab {
            history: std::mem::replace(&mut self.history, parked.history),
            cursor: std::mem::replace(&mut self.cursor, parked.cursor),
        });
        self.active_tab = id;
        // Ancestor rows are optional presentation data. Discard rather than
        // retain large or obsolete directory snapshots in an inactive tab.
        self.column_snapshots.clear();
        self.entries.clear();
        self.operation_dir = None;
        self.read_only_dir = None;
        self.revealed_hidden = None;
        self.volumes.clear();
        self.refresh();
        true
    }

    /// Close an inactive tab without disturbing the active listing, or select
    /// its nearest neighbor when closing the active tab. Never close the last.
    pub fn close_tab(&mut self, id: u64) -> bool {
        if self.tabs.len() <= 1 { return false; }
        let Some(index) = self.tabs.iter().position(|slot| slot.id == id) else { return false; };
        if id == self.active_tab {
            let neighbor = if index + 1 < self.tabs.len() { index + 1 } else { index - 1 };
            let next = self.tabs[neighbor].id;
            if !self.switch_tab(next) { return false; }
        }
        self.tabs.remove(index);
        true
    }

    /// Save only presentation state, before switching away. Cap selection
    /// stamps and compare them to a freshly listed source on restoration.
    pub fn save_tab_ui(&mut self, scroll: f32, selected: &[OsString]) {
        let selected: HashSet<_> = selected.iter().take(64).collect();
        let snapshot = TabUiSnapshot {
            location: self.history[self.cursor].clone(),
            directory: self.watch_dir().cloned(),
            scroll: if scroll.is_finite() { scroll.max(0.) } else { 0. },
            selected: self.entries.iter().filter(|entry| selected.contains(&entry.key))
                .filter_map(|entry| Some((entry.key.clone(), entry.source.clone()?))).collect(),
        };
        if let Some(slot) = self.tabs.iter_mut().find(|slot| slot.id == self.active_tab) {
            slot.ui = Some(snapshot);
        }
    }

    /// Called after switching and clearing UI state. Trash/virtual selection
    /// is deliberately not restored; an async trash list may still be pending.
    pub fn restored_tab_ui(&self) -> (f32, Vec<OsString>) {
        // A collection is streamed afresh on activation, with a new opaque
        // row incarnation; never restore old row selection or scroll.
        if self.in_collection(){return (0.,Vec::new());}
        let Some(snapshot) = self.tabs.iter().find(|slot| slot.id == self.active_tab)
            .and_then(|slot| slot.ui.as_ref()) else { return (0., Vec::new()); };
        if snapshot.location != self.history[self.cursor]
            || snapshot.directory.as_ref() != self.watch_dir() || self.error.is_some() {
            return (0., Vec::new());
        }
        let selected = snapshot.selected.iter().filter_map(|(key, proof)| {
            self.entries.iter().any(|e| e.key == *key && e.source.as_ref() == Some(proof))
                .then(|| key.clone())
        }).collect();
        (snapshot.scroll, selected)
    }

    pub fn path(&self) -> &[OsString] {
        match &self.history[self.cursor] {
            Location::Directory(path) | Location::Volume(_, path) => path,
            Location::Locations | Location::Trash | Location::Collection(_) => &[],
        }
    }

    pub fn collection(&self)->Option<&CollectionLocation>{
        match &self.history[self.cursor]{Location::Collection(location)=>Some(location),_=>None}
    }
    pub fn in_collection(&self)->bool{self.collection().is_some()}
    pub fn collection_loading(&self)->bool{self.in_collection()&&self.collection_loading}
    pub fn collection_ticket(&self)->Option<CollectionTicket>{
        (self.in_collection()&&self.collection_epoch!=u64::MAX)
            .then_some(CollectionTicket{tab:self.active_tab,epoch:self.collection_epoch})
    }
    /// Start a fresh background query without hiding old visible rows.
    /// A separate epoch permits only the newly issued operation to publish,
    /// even if a previous worker completion is delivered late.
    pub fn begin_collection_update(&mut self)->Option<CollectionTicket>{
        if !self.in_collection()||self.collection_loading||self.collection_refreshing{return None;}
        let epoch=self.collection_epoch.checked_add(1).filter(|v|*v!=u64::MAX)?;
        self.collection_epoch=epoch;
        self.collection_refreshing=true;
        self.collection_ticket()
    }
    /// Worker proved the refreshed set unchanged. Keep old row keys/state,
    /// and never repaint or disturb the active selection just for polling.
    pub fn finish_collection_unchanged(&mut self,ticket:CollectionTicket)->bool{
        if self.collection_ticket()!=Some(ticket)||!self.collection_refreshing{return false;}
        self.collection_refreshing=false;
        true
    }
    pub fn collection_row(&self,index:usize)->Option<&CollectionProof>{
        if !self.in_collection(){return None;}
        self.entries.get(index)?.collection.as_ref()
    }
    pub fn go_collection(&mut self,mut location:CollectionLocation){
        if matches!(location.id,CollectionId::Tag(n) if n>=7){return;}
        location.title=location.title.chars().filter(|c|!c.is_control()).take(180).collect();
        if self.collection().is_some_and(|c|c.id==location.id){
            self.history[self.cursor]=Location::Collection(location);
            self.refresh();
        }else{self.go_to(Location::Collection(location));}
    }
    pub fn update_collection_title(&mut self,title:String){
        if let Location::Collection(location)=&mut self.history[self.cursor]{
            location.title=title.chars().filter(|c|!c.is_control()).take(180).collect();
        }
    }
    /// Only the single currently-loading incarnation may publish. Malformed,
    /// duplicate or foreign-root entries are omitted and signaled incomplete.
    pub fn record_collection(&mut self,ticket:CollectionTicket,proofs:Vec<CollectionProof>,partial:bool,error:Option<String>)->bool{
        if self.collection_ticket()!=Some(ticket)||!(self.collection_loading||self.collection_refreshing){return false;}
        let Some(id)=self.collection().map(|c|c.id)else{return false;};
        self.collection_loading=false;
        self.collection_refreshing=false;
        self.operation_dir=None;self.read_only_dir=None;self.revealed_hidden=None;
        self.entries.clear();
        self.error=error;
        self.listing_incomplete=partial;
        if self.error.is_some(){return true;}
        let Some(root)=self.observed_root.as_ref()else{
            self.error=Some("Домашняя папка недоступна".into());return true;
        };
        let mut keys=HashSet::new();
        if proofs.len()>MAX_LISTED_ENTRIES{self.listing_incomplete=true;}
        for proof in proofs.into_iter().take(MAX_LISTED_ENTRIES){
            if !proof.matches_location(id)||!proof.belongs_to_root(root){self.listing_incomplete=true;continue;}
            let key=proof.key(ticket);
            if !keys.insert(key.clone()){self.listing_incomplete=true;continue;}
            let source=proof.source();
            let folder=source.can_copy_folder();
            if !folder&&!source.can_copy_file(){self.listing_incomplete=true;continue;}
            self.entries.push(Entry{key,name:display_name(source.key()),folder,
                size:if folder{"—".into()}else{display_size(source.size())},
                modified:display_modified(Some(source.modified())),source:None,trash:None,collection:Some(proof)});
        }
        self.sort_entries();
        true
    }

    pub fn root_path(&self) -> Option<&Path> {
        self.observed_root.as_deref()
    }

    pub fn storage_enabled(&self) -> bool { self.catalog.enabled() }
    pub fn in_locations(&self) -> bool { self.history[self.cursor] == Location::Locations }
    pub fn storage_volume(&self, index: usize) -> Option<&Volume> {
        if !self.in_locations() { return None; }
        let key = &self.entries.get(index)?.key;
        self.volumes.iter().find(|v| &v.key == key)
    }
    pub fn current_volume(&self) -> Option<&Volume> {
        match &self.history[self.cursor] {
            Location::Volume(volume, _) => Some(volume),
            _ => None,
        }
    }
    pub fn in_storage(&self) -> bool {
        matches!(self.history[self.cursor], Location::Locations | Location::Volume(..))
    }
    pub fn watch_dir(&self) -> Option<&Directory> {
        self.operation_dir.as_ref().or(self.read_only_dir.as_ref())
    }
    pub fn go_locations(&mut self) {
        if self.storage_enabled() { self.go_to(Location::Locations); }
    }
    pub fn go_home(&mut self, parts: Vec<OsString>) {
        self.go_to(Location::Directory(parts));
    }
    pub fn storage_changed(&self) -> bool {
        match &self.history[self.cursor] {
            Location::Locations => self.catalog.list().map_or(self.error.is_none(), |now| self.error.is_some() || now != self.volumes),
            Location::Volume(volume, _) => self.read_only_dir.is_some() && !volume.alive(),
            _ => false,
        }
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
                folder: entry.is_folder(),
                size: display_size(entry.size()),
                modified: display_modified(Some(entry.modified())),
                source: None,
                trash: Some(entry),
                collection:None,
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
        let Some(next) = self.cursor.checked_add_signed(d as isize) else { return; };
        if next != self.cursor && next < self.history.len() {
            self.remember_column();
            self.cursor = next;
            self.refresh();
        }
    }
    pub fn go(&mut self, p: Vec<OsString>) {
        let location = match &self.history[self.cursor] {
            Location::Volume(volume, _) => Location::Volume(volume.clone(), p),
            Location::Locations | Location::Collection(_) => return,
            _ => Location::Directory(p),
        };
        self.go_to(location);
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
                let cached = (!self.in_storage()).then(|| self.column_snapshots.get(&path[..depth])).flatten();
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
                        .unwrap_or_else(|| if let Location::Volume(v, _) = &self.history[self.cursor] {
                            v.label.clone()
                        } else { "Домой".into() }),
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
        if let Some(rows) = (!self.in_storage()).then(|| self.column_snapshots.get(&path[..depth])).flatten() {
            let entry = rows.get(row)?;
            Some((path[..depth].to_vec(), entry.key.clone(), entry.folder))
        } else if row == 0 {
            Some((path[..depth].to_vec(), active.clone(), true))
        } else {
            None
        }
    }

    pub fn open(&mut self, i: usize) {
        if self.in_trash() || self.in_collection() {
            return;
        }
        if self.in_locations() {
            let volume = self.entries.get(i).and_then(|entry| self.volumes.iter()
                .find(|v| v.key == entry.key && v.browsable())).cloned();
            if let Some(volume) = volume { self.go_to(Location::Volume(volume, Vec::new())); }
            return;
        }
        if let Some(e) = self.entries.get(i).filter(|x| x.folder) {
            let mut p = self.path().to_vec();
            if p.len() < 24 {
                p.push(e.key.clone());
                // A separately mounted directory is opened as its own
                // catalog scope, never by crossing an unchecked mount.
                if let Location::Volume(volume, _) = &self.history[self.cursor] {
                    if let Some(root) = &volume.root {
                        let mut absolute = root.clone();
                        absolute.extend(&p);
                        if let Ok(volumes) = self.catalog.list() {
                            if let Some(target) = volumes.into_iter().find(|v| v.root.as_ref() == Some(&absolute) && v.browsable()) {
                                self.go_to(Location::Volume(target, Vec::new()));
                                return;
                            }
                        }
                    }
                }
                self.go(p);
            }
        }
    }
    /// Open an exact collection folder without ever treating an opaque row key
    /// as a path. Read the destination and verify its identity before committing
    /// history; a replaced directory never acquires ordinary operation authority.
    /// Caller must first revalidate the collection-specific proof (including
    /// current tag or saved query) and provide that exact resulting source.
    pub fn open_collection_folder_checked(&mut self,parent_parts:&[OsString],source:&Source)->bool{
        use crate::file_operations::recursive_search::{Hit,SearchScope};
        use std::os::fd::AsRawFd;
        if !self.in_collection()||!source.can_copy_folder()||parent_parts.len()>=24{return false;}
        let Some(proof)=self.entries.iter().filter_map(|e|e.collection.as_ref())
            .find(|p|p.parent_parts()==parent_parts&&p.source()==source) else{return false;};
        let parent=proof.parent().clone();
        let Ok(scope)=SearchScope::observe(parent.clone(),None)else{return false;};
        let hit=Hit{parent:parent.clone(),source:source.clone(),relative_parent:vec![]};
        if hit.revalidate(&scope).is_err(){return false;}
        let Ok(parent_pin)=parent.watch_pin()else{return false;};
        let mut pinned=PathBuf::from(format!("/proc/self/fd/{}",parent_pin.as_raw_fd()));
        pinned.push(source.key());
        let Ok(meta)=fs::symlink_metadata(pinned)else{return false;};
        if !meta.is_dir()||veyra_files::open_file::ScopedIdentity::observed(&meta)!=source.open_identity(){return false;}
        let Some(root)=self.observed_root.clone()else{return false;};
        let mut parts=parent_parts.to_vec();parts.push(source.key().to_os_string());
        let Ok(expected)=Directory::observed(root.clone(),parts.clone(),&meta)else{return false;};
        let Ok((anchor,directory,entries,incomplete))=self.read_parts_with_limits(&parts,MAX_LISTED_ENTRIES,MAX_SCANNED_ENTRIES)else{return false;};
        if anchor!=root||directory!=expected||hit.revalidate(&scope).is_err(){return false;}
        self.commit_collection_directory(parts,directory,entries,incomplete,None);
        true
    }

    /// Reveal an exact observed collection result in its original directory.
    /// The directory and requested file/folder must both match before the
    /// ordinary directory becomes the current model. A hidden result is
    /// appended only through the existing explicit hidden-source check.
    pub fn reveal_collection_parent_checked(&mut self,parent:&Directory,parts:&[OsString],source:&Source)->bool{
        use crate::file_operations::recursive_search::{Hit,SearchScope,revalidate_hidden};
        if !self.in_collection()||parts.len()>48{return false;}
        if !self.entries.iter().filter_map(|e|e.collection.as_ref())
            .any(|p|p.parent()==parent&&p.parent_parts()==parts&&p.source()==source){return false;}
        let Some(root)=self.observed_root.clone()else{return false;};
        let Ok(scope)=SearchScope::observe(parent.clone(),None)else{return false;};
        let hit=Hit{parent:parent.clone(),source:source.clone(),relative_parent:vec![]};
        if hit.revalidate(&scope).is_err(){return false;}
        let Ok((anchor,directory,mut entries,incomplete))=self.read_parts_with_limits(parts,MAX_LISTED_ENTRIES,MAX_SCANNED_ENTRIES)else{return false;};
        if anchor!=root||&directory!=parent||hit.revalidate(&scope).is_err(){return false;}
        let mut reveal=None;
        if !entries.iter().any(|e|e.key==source.key()&&e.source.as_ref()==Some(source)){
            if entries.len()>=MAX_LISTED_ENTRIES||!revalidate_hidden(&directory,None,source){return false;}
            let folder=source.can_copy_folder();
            let key=source.key().to_os_string();
            entries.retain(|e|e.key!=key);
            entries.push(Entry{name:display_name(&key),key,folder,
                size:if folder{"—".into()}else{display_size(source.size())},
                modified:display_modified(Some(source.modified())),source:Some(source.clone()),trash:None,collection:None});
            reveal=Some((directory.clone(),source.clone()));
        }
        self.commit_collection_directory(parts.to_vec(),directory,entries,incomplete,reveal);
        true
    }
    fn commit_collection_directory(&mut self,parts:Vec<OsString>,directory:Directory,entries:Vec<Entry>,incomplete:bool,reveal:Option<(Directory,Source)>){
        self.history.truncate(self.cursor+1);
        self.history.push(Location::Directory(parts));
        if self.history.len()>64{self.history.remove(0);}
        self.cursor=self.history.len()-1;
        self.collection_epoch=self.collection_epoch.saturating_add(1);
        self.collection_loading=false;
        self.collection_refreshing=false;
        self.error=None;self.listing_incomplete=incomplete;self.revealed_hidden=reveal;self.read_only_dir=None;
        self.operation_dir=Some(directory);self.entries=entries;
        self.sort_entries();
    }

    pub fn transfer_endpoint(&self) -> Option<crate::file_operations::volume_transfer::Endpoint> {
        use crate::file_operations::volume_transfer::Endpoint;
        if self.in_trash() || self.in_locations() || self.in_collection() || self.error.is_some() { return None; }
        let volume = if let Location::Volume(v, _) = &self.history[self.cursor] { Some(v.clone()) } else { None };
        Endpoint::observe(self.watch_dir()?.clone(), volume).ok()
    }
    pub fn storage_transfer_hint(&self) -> bool {
        self.read_only_dir.is_some() && matches!(&self.history[self.cursor], Location::Volume(volume, _) if volume.control.is_some())
    }
    pub fn storage_writable(&self) -> bool {
        matches!(&self.history[self.cursor], Location::Volume(volume, _) if volume.writable)
    }
    pub fn storage_preview_target(&self, index: usize) -> Option<(Volume, Vec<OsString>, Directory, Source)> {
        let Location::Volume(volume, parts) = &self.history[self.cursor] else { return None };
        let entry = self.entries.get(index).filter(|e| !e.folder)?;
        let source = entry.source.clone()?;
        source.can_copy_file().then_some(())?;
        Some((volume.clone(), parts.clone(), self.read_only_dir.clone()?, source))
    }

    pub fn regular_file_target(&self, index: usize) -> Option<(PathBuf, Vec<OsString>)> {
        if self.in_trash() || self.in_storage() || self.in_collection() {
            return None;
        }
        let entry = self.entries.get(index).filter(|entry| !entry.folder)?;
        let mut parts = self.path().to_vec();
        parts.push(entry.key.clone());
        Some((self.root.clone()?, parts))
    }
    pub fn title(&self) -> String { location_title(&self.history[self.cursor]) }
    /// Reveal only an explicitly selected, exactly revalidated hidden search hit.
    /// Other dot names stay hidden; refresh preserves this one row only while
    /// its original directory and metadata stamp still match.
    pub(super) fn reveal_hidden_source(&mut self,directory:&Directory,source:&Source)->bool {
        if self.watch_dir()!=Some(directory) || self.error.is_some()
            || !crate::file_operations::recursive_search::revalidate_hidden(directory,self.current_volume(),source) {
            return false;
        }
        if self.entries.len()>=MAX_LISTED_ENTRIES && !self.entries.iter().any(|e|e.key==source.key()) {
            self.listing_incomplete=true;
            return false;
        }
        if let Some((_,previous))=self.revealed_hidden.take(){
            self.entries.retain(|entry|entry.source.as_ref()!=Some(&previous));
        }
        let key=source.key().to_os_string();
        self.entries.retain(|entry|entry.key!=key);
        let folder=source.can_copy_folder();
        self.entries.push(Entry{key:key.clone(),name:display_name(&key),folder,
            size:if folder{"—".into()}else{display_size(source.size())},
            modified:display_modified(Some(source.modified())),source:Some(source.clone()),trash:None,collection:None});
        self.revealed_hidden=Some((directory.clone(),source.clone()));
        self.sort_entries();
        true
    }
    fn restore_hidden_reveal(&mut self) {
        if let Some((directory,source))=self.revealed_hidden.take(){
            self.reveal_hidden_source(&directory,&source);
        }
    }
    pub(super) fn refresh_after_drag(&mut self) { self.refresh(); }
    pub(super) fn refresh(&mut self) {
        self.collection_epoch=self.collection_epoch.saturating_add(1);
        self.collection_loading=false;
        self.collection_refreshing=false;
        self.error = None;
        self.listing_incomplete = false;
        self.read_only_dir = None;
        if self.in_collection(){
            self.revealed_hidden=None;
            self.operation_dir=None;
            self.entries.clear();
            self.collection_loading=self.collection_epoch!=u64::MAX;
            if !self.collection_loading {self.error=Some("Обновление коллекции недоступно".into());}
            return;
        }
        if self.in_locations() {
            self.revealed_hidden=None;
            self.operation_dir = None;
            self.entries.clear();
            match self.catalog.list() {
                Ok(volumes) => {
                    self.volumes = volumes;
                    self.entries = self.volumes.iter().map(|v| Entry {
                        key: v.key.clone(),
                        name: if v.filesystem == "fixture" { v.label.clone() } else { format!("{} · {}", v.label, v.filesystem) },
                        folder: v.browsable(),
                        size: v.size.map(display_size).unwrap_or_else(|| "—".into()),
                        modified: "—".into(), source: None, trash: None, collection:None,
                    }).collect();
                }
                Err(_) => { self.volumes.clear(); self.error = Some("Накопители недоступны".into()); }
            }
            self.sort_entries();
            return;
        }
        if let Location::Volume(volume, parts) = &self.history[self.cursor] {
            self.operation_dir = None;
            self.entries.clear();
            match Self::read_volume(volume, parts) {
                Ok((directory, entries, incomplete)) => {
                    self.read_only_dir = Some(directory);
                    self.entries = entries;
                    self.listing_incomplete = incomplete;
                }
                Err(_) => self.error = Some("Том или папка недоступны".into()),
            }
            self.restore_hidden_reveal();
            self.sort_entries();
            return;
        }
        if self.in_trash() {
            self.revealed_hidden=None;
            self.operation_dir = None;
            self.entries.clear();
            return;
        }
        match self.read() {
            Ok((root, directory, entries, incomplete)) => {
                self.listing_incomplete = incomplete;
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
        self.restore_hidden_reveal();
        self.sort_entries();
    }
    // Durable home preferences use exact raw bytes, including the configured
    // browsing root. Volume preferences stay memory-only and keyed by the
    // original observed incarnation: reconnecting a device cannot inherit
    // another mounted device's settings.
    fn preference_key(&self) -> Option<Vec<u8>> {
        let root = self.observed_root.as_ref()?;
        let mut key = Vec::new();
        let location = &self.history[self.cursor];
        key.push(match location {
            Location::Directory(_) => b'H',
            Location::Locations => b'C',
            Location::Trash => b'T',
            Location::Volume(..) | Location::Collection(_) => return None,
        });
        key.extend_from_slice(root.as_os_str().as_bytes());
        key.push(0);
        if let Location::Directory(parts) = location {
            for part in parts { key.extend_from_slice(part.as_bytes()); key.push(0); }
        }
        Some(key)
    }

    pub fn saved_folder_view(&self) -> Option<FolderView> {
        self.views.get(&self.history[self.cursor]).copied().or_else(|| {
            self.preferences.values.get(&self.preference_key()?)?.view
        })
    }
    pub fn folder_view(&self) -> FolderView {
        self.saved_folder_view().unwrap_or_default()
    }
    pub fn set_folder_style(&mut self, style: crate::view::ViewStyle) -> io::Result<()> {
        self.update_folder_view(|view| view.style = style)
    }
    pub fn set_folder_icon_size(&mut self, icon_size: u16) -> io::Result<()> {
        self.update_folder_view(|view| view.icon_size = icon_size.clamp(32, 128))
    }
    fn update_folder_view(&mut self, update: impl Fn(&mut FolderView)) -> io::Result<()> {
        let location = self.history[self.cursor].clone();
        let mut view = self.folder_view();
        update(&mut view);
        if self.views.len() >= 128 && !self.views.contains_key(&location) {
            if let Some(key) = self.views.keys().next().cloned() { self.views.remove(&key); }
        }
        self.views.insert(location.clone(), view);
        if let Some(key) = self.preference_key() {
            self.preferences.update(key.clone(), |p| {
                let mut latest = p.view.unwrap_or_default();
                update(&mut latest);
                p.view = Some(latest);
            })?;
            if let Some(latest) = self.preferences.values.get(&key).and_then(|p| p.view) {
                self.views.insert(location, latest);
            }
        }
        Ok(())
    }

    pub fn sort_spec(&self) -> SortSpec {
        self.sorts
            .get(&self.history[self.cursor])
            .copied()
            .or_else(|| self.preferences.values.get(&self.preference_key()?)?.sort)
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
            if let Some(key) = self.sorts.keys().next().cloned() { self.sorts.remove(&key); }
        }
        self.sorts.insert(location, next);
        if let Some(key) = self.preference_key() {
            // Sorting remains functional in read-only/unavailable config
            // environments; a failed write never destroys the old store.
            let _ = self.preferences.update(key, |p| p.sort = Some(next));
        }
        self.sort_entries();
    }

    pub fn group_key(&self)->GroupKey {
        self.groups.get(&self.history[self.cursor]).copied()
            .or_else(||self.preferences.values.get(&self.preference_key()?)?.group)
            .unwrap_or_default()
    }

    pub fn set_group(&mut self,group:GroupKey)->io::Result<()> {
        let location=self.history[self.cursor].clone();
        if self.groups.len()>=128&&!self.groups.contains_key(&location){
            if let Some(key)=self.groups.keys().next().cloned(){self.groups.remove(&key);}
        }
        self.groups.insert(location,group);
        self.sort_entries();
        if let Some(key)=self.preference_key(){
            self.preferences.update(key,|p|p.group=Some(group))?;
        }
        Ok(())
    }

    /// Map cached, contiguous model sections to filtered UI indices. This
    /// never sorts, probes metadata, or scans all entries during rendering.
    pub fn group_sections(&self,visible:&[usize])->Vec<GroupSection> {
        if visible.is_empty() || self.group_key()==GroupKey::None
            || self.grouped_sections.last().map(|g|g.end)!=Some(self.entries.len()){
            return Vec::new();
        }
        self.grouped_sections.iter().filter_map(|group|{
            let start=visible.partition_point(|i|*i<group.start);
            let end=visible.partition_point(|i|*i<group.end);
            (start<end).then(||GroupSection{start,end,label:group.label.clone()})
        }).collect()
    }

    fn sort_entries(&mut self) {
        let spec = self.sort_spec();
        self.entries.sort_by(|a, b| spec.compare(a, b));
        let group=self.group_key();
        let today=grouping::today();
        // Stable cached-key sorting preserves the exact established SortSpec
        // inside each real group and computes each metadata bucket once.
        if group!=GroupKey::None {
            self.entries.sort_by_cached_key(|e|group.bucket(e,today));
        }
        self.grouped_sections=grouping::sections(&self.entries,group,today);
    }
    pub fn record_created(&mut self, change: ChangedEntry) -> Option<OsString> {
        if self.in_collection(){return None;}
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
            collection:None,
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
            collection:None,
        })
    }

    pub fn record_copied(&mut self, change: ChangedEntry) -> Option<OsString> {
        if self.in_collection(){return None;}
        let entry = Self::copied_entry(change)?;
        let key = entry.key.clone();
        self.entries.retain(|item| item.key != key);
        self.entries.push(entry);
        self.sort_entries();
        Some(key)
    }

    pub fn record_copied_batch(&mut self, changes: Vec<ChangedEntry>) -> bool {
        if self.in_collection(){return false;}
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
        if self.in_collection(){return ;}
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.source.as_ref() == Some(source))
        {
            entry.source = None;
            if self.group_key()!=GroupKey::None {self.sort_entries();}
        }
    }

    pub fn record_departed(&mut self, source: &Source) -> bool {
        if self.in_collection(){return false;}
        let previous = self.entries.len();
        self.entries
            .retain(|entry| entry.source.as_ref() != Some(source));
        let changed=self.entries.len()!=previous;
        if changed&&self.group_key()!=GroupKey::None {self.sort_entries();}
        changed
    }

    pub fn record_renamed(&mut self, previous: &OsStr, change: ChangedEntry) -> Option<OsString> {
        if self.in_collection(){return None;}
        let source = change.source?;
        let key: OsString = change.name.clone().into();
        // A stale listing may still display a previously removed destination.
        self.entries
            .retain(|entry| entry.key != key || entry.key == previous);
        let Some(item)=self.entries.iter_mut().find(|entry|entry.key==previous) else {
            if self.group_key()!=GroupKey::None{self.sort_entries();}
            return None;
        };
        item.key = key.clone();
        item.name = change.name;
        item.modified = display_modified(Some(source.modified()));
        item.source = Some(source);
        self.sort_entries();
        Some(key)
    }
    fn read_volume(volume: &Volume, parts: &[OsString]) -> io::Result<(Directory, Vec<Entry>, bool)> {
        use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
        let pin = volume.pin(parts)?;
        let root = volume.root.as_ref().ok_or_else(|| io::Error::other("storage root unavailable"))?;
        let meta = pin.metadata()?;
        let directory = Directory::observed(root.clone(), parts.to_vec(), &meta)
            .map_err(|_| io::Error::other("invalid storage directory"))?;
        let mut entries = Vec::new();
        let mut incomplete = false;
        for (scanned, result) in fs::read_dir(format!("/proc/self/fd/{}", pin.as_raw_fd()))?.enumerate() {
            if scanned >= MAX_SCANNED_ENTRIES || entries.len() >= MAX_LISTED_ENTRIES {
                incomplete = true;
                break;
            }
            let e = match result { Ok(e) => e, Err(_) => { incomplete = true; continue; } };
            let t = match e.file_type() { Ok(t) => t, Err(_) => { incomplete = true; continue; } };
            if !(t.is_file() || t.is_dir()) { continue; }
            let key = e.file_name();
            let name = display_name(&key);
            if name.starts_with('.') || (root == Path::new("/") && parts.is_empty()
                && crate::storage::forbidden_system_child(&key)) { continue; }
            let observed = e.metadata().ok();
            let source = observed.as_ref().and_then(|m| Source::in_directory(&directory, key.clone(), m).ok());
            let size = if t.is_dir() { "—".into() } else { observed.as_ref().map(|m| display_size(m.len())).unwrap_or_else(|| "—".into()) };
            entries.push(Entry { key, name, folder: t.is_dir(), size,
                modified: display_modified(source.as_ref().map(Source::modified)), source, trash: None, collection:None });
        }
        let check = volume.pin(parts)?.metadata()?;
        if (check.dev(), check.ino()) != (meta.dev(), meta.ino()) {
            return Err(io::Error::other("storage directory changed"));
        }
        Ok((directory, entries, incomplete))
    }

    fn read(&self) -> io::Result<(PathBuf, Directory, Vec<Entry>, bool)> {
        self.read_with_limits(MAX_LISTED_ENTRIES, MAX_SCANNED_ENTRIES)
    }

    fn read_with_limits(
        &self,
        max_listed: usize,
        max_scanned: usize,
    ) -> io::Result<(PathBuf, Directory, Vec<Entry>, bool)> {
        self.read_parts_with_limits(self.path(),max_listed,max_scanned)
    }
    fn read_parts_with_limits(&self,parts:&[OsString],max_listed:usize,max_scanned:usize)
        -> io::Result<(PathBuf,Directory,Vec<Entry>,bool)> {
        let root = self
            .root
            .as_ref()
            .ok_or_else(|| io::Error::other("home not configured"))?;
        if !root.is_absolute() {
            return Err(io::Error::other("root must be absolute"));
        }
        let anchor = root.canonicalize()?;
        // A previously established browsing root may not be redirected
        // by replacing it with a symlink during a live refresh.
        if self.observed_root.as_ref().is_some_and(|previous| *previous != anchor) {
            return Err(io::Error::other("browsing root changed"));
        }
        let mut current = anchor.clone();
        for piece in parts {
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
        let directory = Directory::observed(anchor.clone(), parts.to_vec(), &dir_meta)
            .map_err(|_| io::Error::other("invalid file operation directory"))?;
        let mut entries = Vec::new();
        let mut incomplete = false;
        let pin = directory.watch_pin().map_err(|_| io::Error::other("directory changed"))?;
        use std::os::fd::AsRawFd;
        // Read through the verified directory descriptor, not a pathname
        // that can be replaced between validation and enumeration.
        let pinned_path = format!("/proc/self/fd/{}", pin.as_raw_fd());
        for (scanned, result) in fs::read_dir(pinned_path)?.enumerate() {
            if scanned >= max_scanned || entries.len() >= max_listed {
                incomplete = true;
                break;
            }
            let e = match result { Ok(e) => e, Err(_) => { incomplete = true; continue; } };
            let t = match e.file_type() { Ok(t) => t, Err(_) => { incomplete = true; continue; } };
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
                collection:None,
            });
        }
        Ok((anchor, directory, entries, incomplete))
    }
}

fn location_title(location: &Location) -> String {
    match location {
        Location::Trash => "Корзина".into(),
        Location::Collection(location)=>location.title.clone(),
        Location::Locations => "Компьютер".into(),
        Location::Directory(parts) => parts.last().map(|p| display_name(p)).unwrap_or_else(|| "Домой".into()),
        Location::Volume(volume, parts) => parts.last().map(|p| display_name(p)).unwrap_or_else(|| volume.label.clone()),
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
    fn tabs_have_independent_histories_and_never_restore_stale_sources() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("one"))?;
        fs::create_dir(root.path().join("two"))?;
        fs::write(root.path().join("one").join("selected"), "original")?;
        fs::write(root.path().join("one").join("other"), "unchanged")?;
        let mut b = Browser::at(Some(root.path().into()));
        let first = b.active_tab_id();
        b.go(vec!["one".into()]);
        let one_dir = b.operation_dir.clone();
        b.save_tab_ui(93., &["selected".into(), "other".into()]);
        let second = b.add_tab().unwrap();
        assert_ne!(first, second);
        assert_eq!(b.path(), &["one"]);
        assert!(!b.back(), "new tab has fresh history");
        b.go_home(vec!["two".into()]);
        assert!(b.back());
        // Replace one selected file while its tab is inactive.
        fs::rename(root.path().join("one/selected"), root.path().join("one/old"))?;
        fs::write(root.path().join("one/selected"), "replacement")?;
        assert!(b.switch_tab(first));
        assert_eq!(b.operation_dir, one_dir);
        assert!(b.back());
        assert_eq!(b.restored_tab_ui(), (93., vec!["other".into()]));
        b.step(-1);
        assert_eq!(b.title(), "Домой");
        assert!(b.forward());
        assert!(b.switch_tab(second));
        assert_eq!(b.title(), "two");
        b.step(-1);
        assert_eq!(b.title(), "one");
        assert!(!b.back());
        assert!(b.close_tab(first));
        assert_eq!(b.active_tab_id(), second);
        assert!(!b.close_tab(second));
        assert_eq!(b.tabs().len(), 1);
        Ok(())
    }

    #[test]
    fn bounded_tabs_and_neighbor_close_use_stable_ids() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let mut b = Browser::at(Some(root.path().into()));
        let first = b.active_tab_id();
        let mut ids = vec![first];
        while b.can_add_tab() { ids.push(b.add_tab().unwrap()); }
        assert_eq!(ids.len(), MAX_TABS);
        assert!(b.add_tab().is_none());
        assert_eq!(b.tabs().iter().filter(|tab| tab.active).count(), 1);
        assert!(b.switch_tab(ids[3]));
        assert!(b.close_tab(ids[3]));
        assert_eq!(b.active_tab_id(), ids[4]);
        let newest = b.add_tab().unwrap();
        assert!(newest > *ids.last().unwrap());
        assert!(!b.switch_tab(ids[3]));
        Ok(())
    }

    #[test]
    fn inactive_volume_is_not_rebound_and_trash_remains_logical() -> io::Result<()> {
        let stage = tempfile::tempdir()?;
        let home = stage.path().join("home");
        let mounts = stage.path().join("mounts");
        let disk = mounts.join("USB");
        fs::create_dir(&home)?;
        fs::create_dir_all(&disk)?;
        fs::write(disk.join("same.txt"), "old device")?;
        let mut b = Browser::at(Some(home));
        b.catalog = Catalog::Fixture(mounts);
        b.go_locations();
        b.open(0);
        assert!(b.storage_preview_target(0).is_some());
        let old_volume_tab = b.active_tab_id();
        b.set_folder_style(crate::view::ViewStyle::Gallery)?;
        let trash_tab = b.add_tab().unwrap();
        b.go_trash();
        assert!(b.operation_dir.is_none());
        fs::rename(&disk, stage.path().join("old-device"))?;
        fs::create_dir(&disk)?;
        fs::write(disk.join("same.txt"), "new device")?;
        assert!(b.switch_tab(old_volume_tab));
        assert!(b.entries.is_empty() && b.error.is_some());
        assert!(b.operation_dir.is_none() && b.transfer_endpoint().is_none());
        assert!(b.switch_tab(trash_tab));
        assert!(b.in_trash() && b.operation_dir.is_none());
        assert!(b.regular_file_target(0).is_none());
        b.go_locations();
        b.open(0);
        assert!(b.error.is_none());
        assert_eq!(b.saved_folder_view(), None, "new mount never inherits old preference");
        assert_eq!(b.entries[0].name, "same.txt");
        Ok(())
    }

    #[test]
    fn folder_preferences_round_trip_and_do_not_cross_directory_or_root() -> io::Result<()> {
        use std::os::unix::ffi::OsStringExt;
        let stage = tempfile::tempdir()?;
        let root = stage.path().join("home");
        let other_root = stage.path().join("other-home");
        let config = stage.path().join("config");
        fs::create_dir(&root)?;
        fs::create_dir(&other_root)?;
        fs::create_dir(&config)?;
        let raw = OsString::from_vec(b"bad-\xff\nname".to_vec());
        fs::create_dir(root.join(&raw))?;
        fs::create_dir(root.join("other"))?;
        fs::create_dir(other_root.join(&raw))?;
        let mut b = Browser::at(Some(root.clone()));
        b.preferences = folder_preferences::Store::at(&config)?;
        b.go(vec![raw.clone()]);
        b.toggle_sort(SortKey::Size);
        b.toggle_sort(SortKey::Size);
        b.set_folder_style(crate::view::ViewStyle::Column)?;
        b.set_folder_icon_size(90)?;
        b.go_home(vec!["other".into()]);
        assert_eq!(b.folder_view(), FolderView::default());
        assert_eq!(b.saved_folder_view(), None);
        drop(b);
        let mut c = Browser::at(Some(root));
        c.preferences = folder_preferences::Store::at(&config)?;
        c.go(vec![raw.clone()]);
        assert_eq!(c.folder_view(), FolderView { style: crate::view::ViewStyle::Column, icon_size: 90 });
        assert_eq!(c.sort_spec(), SortSpec { key: SortKey::Size, descending: true });
        let mut other = Browser::at(Some(other_root));
        other.preferences = folder_preferences::Store::at(&config)?;
        other.go(vec![raw]);
        assert_eq!(other.saved_folder_view(), None);
        assert_eq!(other.sort_spec(), SortSpec::default());
        Ok(())
    }

    #[test]
    fn grouping_is_independent_of_sort_and_persists_per_folder() -> io::Result<()> {
        let stage=tempfile::tempdir()?;
        let root=stage.path().join("home");let config=stage.path().join("config");
        fs::create_dir(&root)?;fs::create_dir(&config)?;
        fs::create_dir(root.join("Folder"))?;
        fs::write(root.join("A-large.txt"),vec![0;10000])?;
        fs::write(root.join("Z-small.txt"),vec![0;2])?;
        fs::write(root.join("B-image.png"),vec![0;3])?;
        fs::write(root.join("C-doc.pdf"),vec![0;4])?;
        let mut b=Browser::at(Some(root.clone()));
        b.preferences=folder_preferences::Store::at(&config)?;
        b.toggle_sort(SortKey::Size);
        b.set_group(GroupKey::Kind)?;
        let sections=b.group_sections(&(0..b.entries.len()).collect::<Vec<_>>());
        assert_eq!(sections.len(),4);
        assert_eq!(sections[0].label,"Папки");
        let pair=sections.iter().find(|g|g.end-g.start==2).unwrap();
        assert_eq!(b.entries[pair.start].name,"Z-small.txt");
        let folder_key=b.entries[0].key.clone();
        b.toggle_sort(SortKey::Size);
        assert_eq!(b.group_sections(&(0..b.entries.len()).collect::<Vec<_>>()),sections);
        assert_eq!(b.entries[pair.start].name,"A-large.txt");
        let filtered=b.group_sections(&[pair.start,pair.end-1]);
        assert_eq!(filtered,vec![GroupSection{start:0,end:2,label:pair.label.clone()}]);
        let configured=b.sort_spec();
        b.go(vec![folder_key]);
        assert_eq!(b.group_key(),GroupKey::None);
        assert_eq!(b.sort_spec(),SortSpec::default());
        b.step(-1);
        assert_eq!(b.group_key(),GroupKey::Kind);
        assert_eq!(b.sort_spec(),configured);
        b.set_folder_style(crate::view::ViewStyle::List)?;
        drop(b);
        let mut restored=Browser::at(Some(root));
        restored.preferences=folder_preferences::Store::at(&config)?;
        restored.sort_entries();
        assert_eq!(restored.group_key(),GroupKey::Kind);
        assert_eq!(restored.sort_spec(),configured);
        assert_eq!(restored.folder_view().style,crate::view::ViewStyle::List);
        assert_eq!(restored.group_sections(&(0..restored.entries.len()).collect::<Vec<_>>()),sections);
        restored.set_group(GroupKey::None)?;
        assert!(restored.group_sections(&(0..restored.entries.len()).collect::<Vec<_>>()).is_empty());
        assert_eq!(restored.sort_spec(),configured);
        Ok(())
    }

    #[test]
    fn grouping_buckets_use_observed_dates_sizes_and_update_after_departure() -> io::Result<()> {
        use std::time::{SystemTime,Duration};
        let root=tempfile::tempdir()?;
        for (name,bytes,days) in [("0-empty.txt",0,0),("A-tiny.txt",8,2),("B-small.txt",10*1024,10),
            ("C-old.txt",100*1024,45),("D-future.txt",2*1024*1024,-3)] {
            let path=root.path().join(name);
            fs::write(&path,vec![0;bytes])?;
            let t=SystemTime::now();
            let modified=if days<0 {t+Duration::from_secs((-days) as u64*86400)}else{t-Duration::from_secs(days as u64*86400)};
            fs::File::options().write(true).open(&path)?.set_times(fs::FileTimes::new().set_modified(modified))?;
        }
        let mut b=Browser::at(Some(root.path().into()));
        // Without a config store the change remains functional in memory.
        let _=b.set_group(GroupKey::Modified);
        let labels=|b:&Browser|b.group_sections(&(0..b.entries.len()).collect::<Vec<_>>()).into_iter().map(|g|g.label).collect::<Vec<_>>();
        assert_eq!(labels(&b),["Будущие даты","Сегодня","Предыдущие 7 дней","Предыдущие 30 дней","Ранее"]);
        let _=b.set_group(GroupKey::Size);
        assert_eq!(labels(&b),["Пустые (0 Б)","До 10 КиБ","10–100 КиБ","100 КиБ–1 МиБ","1–100 МиБ"]);
        let source=b.entries[0].source.clone().unwrap();
        assert!(b.record_departed(&source));
        assert_eq!(labels(&b),["До 10 КиБ","10–100 КиБ","100 КиБ–1 МиБ","1–100 МиБ"]);
        let _=b.set_group(GroupKey::Name);
        assert_eq!(labels(&b),["A","B","C","D"]);
        Ok(())
    }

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

    fn smart_proof(root:&Path,parts:Vec<OsString>,name:OsString)->CollectionProof{
        use crate::file_operations::recursive_search::{Hit,SearchScope};
        let base=Directory::inspect(root.to_path_buf(),vec![]).unwrap();
        let scope=SearchScope::observe(base,None).unwrap();
        let parent=Directory::inspect(root.to_path_buf(),parts.clone()).unwrap();
        let mut path=root.to_path_buf();path.extend(&parts);path.push(&name);
        let source=Source::in_directory(&parent,name,&fs::symlink_metadata(path).unwrap()).unwrap();
        CollectionProof::Smart{hit:Hit{parent,source,relative_parent:parts},scope}
    }
    fn smart_location(name:&str,id:u8)->CollectionLocation{
        CollectionLocation{id:CollectionId::Smart([id;16]),title:name.into()}
    }
    #[test]
    fn collection_duplicate_names_sort_and_never_grant_ordinary_authority()->io::Result<()>{
        let root=tempfile::tempdir()?;
        for name in ["alpha","beta"]{fs::create_dir(root.path().join(name))?;}
        fs::write(root.path().join("alpha/report.PDF"),b"small")?;
        fs::write(root.path().join("beta/report.PDF"),vec![1;50])?;
        let raw=OsString::from_vec(b"raw-\xff.txt".to_vec());
        fs::write(root.path().join("beta").join(&raw),b"raw")?;
        let a=smart_proof(root.path(),vec!["alpha".into()],"report.PDF".into());
        let b=smart_proof(root.path(),vec!["beta".into()],"report.PDF".into());
        let c=smart_proof(root.path(),vec!["beta".into()],raw.clone());
        let mut model=Browser::at(Some(root.path().into()));
        model.go_collection(smart_location("Reports",1));
        let ticket=model.collection_ticket().unwrap();
        assert!(model.collection_loading()&&model.entries.is_empty());
        assert!(model.record_collection(ticket,vec![a.clone(),b.clone(),c],false,None));
        assert_eq!(model.title(),"Reports");assert_eq!(model.entries.len(),3);
        let duplicate:Vec<_>=model.entries.iter().filter(|e|e.name=="report.PDF").collect();
        assert_eq!(duplicate.len(),2);assert_ne!(duplicate[0].key,duplicate[1].key);
        assert_ne!(duplicate[0].collection_parent_label(),duplicate[1].collection_parent_label());
        assert!(model.entries.iter().all(|e|e.source.is_none()&&e.key.as_bytes().contains(&0)));
        assert!(model.entries.iter().any(|e|e.actual_name()==raw));
        assert!(model.entries.iter().filter(|e|e.name=="report.PDF").all(|e|e.kind()=="PDF"));
        model.toggle_sort(SortKey::Size);
        assert_eq!(model.entries[2].display_source().unwrap().size(),50);
        assert_eq!(model.collection_row(2),Some(&b));assert_eq!(model.collection_row(1),Some(&a));
        assert!(model.operation_dir.is_none()&&model.watch_dir().is_none()&&model.transfer_endpoint().is_none());
        assert!(model.regular_file_target(0).is_none());
        model.open(0);model.go(vec!["alpha".into()]);assert!(model.in_collection());
        assert!(model.set_folder_style(crate::view::ViewStyle::List).is_ok());
        assert!(model.set_folder_icon_size(88).is_ok());
        assert_eq!(model.folder_view().style,crate::view::ViewStyle::List);
        model.step(-1);assert!(!model.in_collection());assert_eq!(model.folder_view(),FolderView::default());
        model.step(1);assert!(model.in_collection());assert!(model.collection_loading());assert_eq!(model.folder_view().icon_size,88);
        assert!(!model.record_collection(ticket,vec![],false,None));
        Ok(())
    }

    #[test]
    fn collection_history_tabs_background_tickets_and_foreign_proofs()->io::Result<()>{
        let root=tempfile::tempdir()?;let foreign=tempfile::tempdir()?;
        fs::write(root.path().join("report"),b"one")?;
        fs::write(foreign.path().join("report"),b"foreign")?;
        let proof=smart_proof(root.path(),vec![],"report".into());
        let other=smart_proof(foreign.path(),vec![],"report".into());
        let mut model=Browser::at(Some(root.path().into()));
        model.go_collection(smart_location("Reports",2));
        let first=model.collection_ticket().unwrap();
        assert!(model.record_collection(first,vec![proof.clone(),other],false,None));
        assert!(model.listing_incomplete&&model.entries.len()==1);
        let key=model.entries[0].key.clone();
        let background=model.begin_collection_update().unwrap();
        assert_ne!(background,first);assert!(!model.collection_loading());assert!(model.begin_collection_update().is_none());
        assert_eq!(model.entries[0].key,key);assert!(!model.record_collection(first,vec![],false,None));
        assert!(model.finish_collection_unchanged(background));assert_eq!(model.entries[0].key,key);
        let background2=model.begin_collection_update().unwrap();
        model.go_home(vec![]);assert!(!model.record_collection(background2,vec![proof.clone()],false,None));
        model.step(-1);assert!(model.in_collection()&&model.collection_loading());
        let returned=model.collection_ticket().unwrap();assert_ne!(returned,background2);
        assert!(model.record_collection(returned,vec![proof.clone()],false,None));
        assert_ne!(model.entries[0].key,key);
        model.save_tab_ui(100.,&[model.entries[0].key.clone()]);
        let tab=model.add_tab().unwrap();assert_eq!(model.active_tab_id(),tab);
        let new_tab_ticket=model.collection_ticket().unwrap();assert_ne!(new_tab_ticket,returned);
        assert!(model.switch_tab(1));assert!(model.in_collection()&&model.collection_loading());
        assert_eq!(model.restored_tab_ui(),(0.,vec![]));
        assert!(!model.record_collection(new_tab_ticket,vec![proof.clone()],false,None));
        let current=model.collection_ticket().unwrap();
        assert!(model.record_collection(current,vec![proof],false,None));
        model.update_collection_title("New title".into());assert_eq!(model.title(),"New title");
        assert_eq!(model.tabs().iter().find(|t|t.active).unwrap().title,"New title");
        model.go_collection(smart_location("Other folder",3));
        assert_ne!(model.collection_ticket().unwrap(),current);assert!(model.back());
        Ok(())
    }

    #[test]
    fn collection_folder_open_checks_exact_target_before_history_commit()->io::Result<()>{
        let root=tempfile::tempdir()?;
        let parent=root.path().join("parent");fs::create_dir(&parent)?;
        fs::create_dir(parent.join("safe"))?;fs::write(parent.join("safe/child.txt"),b"fixture")?;
        fs::create_dir(parent.join("stale"))?;
        let safe=smart_proof(root.path(),vec!["parent".into()],"safe".into());
        let stale=smart_proof(root.path(),vec!["parent".into()],"stale".into());
        let mut model=Browser::at(Some(root.path().into()));
        model.go_collection(smart_location("Folders",4));
        let ticket=model.collection_ticket().unwrap();
        assert!(model.record_collection(ticket,vec![safe.clone(),stale.clone()],false,None));
        fs::rename(parent.join("stale"),parent.join("original"))?;
        fs::create_dir(parent.join("stale"))?;
        assert!(!model.open_collection_folder_checked(stale.parent_parts(),stale.source()));
        assert!(model.in_collection());assert!(model.operation_dir.is_none());assert_eq!(model.title(),"Folders");
        assert!(model.open_collection_folder_checked(safe.parent_parts(),safe.source()));
        assert_eq!(model.path(),&[OsString::from("parent"),OsString::from("safe")]);
        assert!(model.operation_dir.is_some());assert_eq!(model.entries.len(),1);
        assert_eq!(model.entries[0].actual_name(),OsStr::new("child.txt"));
        model.step(-1);assert!(model.in_collection()&&model.collection_loading());assert!(model.operation_dir.is_none());
        assert!(!model.record_collection(ticket,vec![safe],false,None));
        Ok(())
    }

    #[test]
    fn collection_parent_reveal_preserves_explicit_hidden_and_rejects_replacement()->io::Result<()>{
        let root=tempfile::tempdir()?;
        fs::create_dir(root.path().join("visible"))?;
        fs::write(root.path().join("visible/.secret"),b"fixture")?;
        fs::write(root.path().join("visible/.unselected"),b"other")?;
        fs::create_dir(root.path().join("replaced"))?;
        fs::write(root.path().join("replaced/item"),b"original")?;
        let hidden=smart_proof(root.path(),vec!["visible".into()],".secret".into());
        let stale=smart_proof(root.path(),vec!["replaced".into()],"item".into());
        let mut model=Browser::at(Some(root.path().into()));
        model.go_collection(smart_location("All files",5));
        let ticket=model.collection_ticket().unwrap();
        assert!(model.record_collection(ticket,vec![hidden.clone(),stale.clone()],false,None));
        fs::rename(root.path().join("replaced"),root.path().join("original"))?;
        fs::create_dir(root.path().join("replaced"))?;
        fs::write(root.path().join("replaced/item"),b"substitute")?;
        assert!(!model.reveal_collection_parent_checked(stale.parent(),stale.parent_parts(),stale.source()));
        assert!(model.in_collection()&&model.operation_dir.is_none());
        assert!(model.reveal_collection_parent_checked(hidden.parent(),hidden.parent_parts(),hidden.source()));
        assert_eq!(model.watch_dir(),Some(hidden.parent()));assert_eq!(model.entries.len(),1);
        assert_eq!(model.entries[0].source.as_ref(),Some(hidden.source()));
        assert_eq!(model.entries[0].key,OsStr::new(".secret"));
        model.refresh();assert_eq!(model.entries.len(),1);assert_eq!(model.entries[0].source.as_ref(),Some(hidden.source()));
        model.step(-1);assert!(model.in_collection()&&model.collection_loading());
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
    fn volume_history_is_independent_of_home_and_never_a_mutation_target() -> io::Result<()> {
        let stage = tempfile::tempdir()?;
        let home = stage.path().join("home");
        let mounts = stage.path().join("mounts");
        fs::create_dir(&home)?;
        fs::create_dir(&mounts)?;
        let disk = mounts.join("USB");
        fs::create_dir(&disk)?;
        fs::write(disk.join("item.txt"), b"volume")?;
        fs::create_dir(disk.join("folder"))?;
        fs::write(home.join("home.txt"), b"home")?;
        let mut b = Browser::at(Some(home.clone()));
        b.catalog = Catalog::Fixture(mounts.clone());
        b.go_locations();
        assert!(b.in_locations() && b.entries.len() == 1);
        assert!(b.operation_dir.is_none());
        b.open(0);
        assert!(b.in_storage() && !b.in_locations() && b.entries.len() == 2);
        assert!(b.operation_dir.is_none() && b.watch_dir().is_some());
        assert_eq!(b.root_path(), Some(home.as_path()));
        let file = b.entries.iter().position(|e| e.key == "item.txt").unwrap();
        assert!(b.regular_file_target(file).is_none());
        assert!(b.storage_preview_target(file).is_some());
        b.go_home(vec![]);
        assert!(!b.in_storage() && b.operation_dir.is_some());
        assert_eq!(b.entries[0].name, "home.txt");
        b.step(-1);
        assert!(b.in_storage() && b.operation_dir.is_none());
        fs::rename(&disk, stage.path().join("old-usb"))?;
        fs::create_dir(&disk)?;
        fs::write(disk.join("foreign.txt"), b"new incarnation")?;
        assert!(b.storage_changed());
        b.refresh();
        assert!(b.entries.is_empty() && b.error.is_some());
        b.go_locations();
        b.open(0);
        assert_eq!(b.entries[0].name, "foreign.txt");
        assert!(b.operation_dir.is_none());
        Ok(())
    }

    #[test]
    fn listing_over_2048_has_all_entries_and_accurate_status() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        for i in 0..3100 {
            fs::File::create(root.path().join(format!("{i:05}.txt")))?;
        }
        let mut b = Browser::at(Some(root.path().into()));
        assert_eq!(b.entries.len(), 3100);
        assert!(!b.listing_incomplete);
        assert_eq!(b.entries.last().unwrap().name, "03099.txt");
        fs::remove_file(root.path().join("00000.txt"))?;
        fs::write(root.path().join("new.txt"), b"added")?;
        b.refresh();
        assert_eq!(b.entries.len(), 3100);
        assert!(b.entries.iter().any(|e| e.key == "new.txt"));
        assert!(!b.entries.iter().any(|e| e.key == "00000.txt"));
        Ok(())
    }

    #[test]
    fn listing_limit_reports_partial_results_instead_of_silent_truncation() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        for i in 0..5 {
            fs::File::create(root.path().join(format!("{i}.txt")))?;
        }
        let b = Browser::at(Some(root.path().into()));
        let (_, _, exact, incomplete) = b.read_with_limits(5, 5)?;
        assert_eq!(exact.len(), 5);
        assert!(!incomplete);
        let (_, _, partial, incomplete) = b.read_with_limits(3, 10)?;
        assert_eq!(partial.len(), 3);
        assert!(incomplete);
        let (_, _, scanned, incomplete) = b.read_with_limits(10, 3)?;
        assert_eq!(scanned.len(), 3);
        assert!(incomplete);
        Ok(())
    }

    #[test]
    fn replaced_browsing_root_symlink_cannot_redirect_refresh() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("root");
        let other = temp.path().join("other");
        fs::create_dir(&root)?;
        fs::create_dir(&other)?;
        fs::write(other.join("outside"), b"not part of root")?;
        let mut b = Browser::at(Some(root.clone()));
        fs::rename(&root, temp.path().join("old"))?;
        std::os::unix::fs::symlink(&other, &root)?;
        b.refresh();
        assert!(b.operation_dir.is_none());
        assert!(b.entries.is_empty());
        assert!(b.error.is_some());
        Ok(())
    }

    #[test]
    fn explicit_hidden_reveal_is_scoped_and_stamp_checked() -> io::Result<()> {
        let root=tempfile::tempdir()?;
        let sub=root.path().join("sub");fs::create_dir(&sub)?;
        let path=sub.join(".secret");fs::write(&path,b"original")?;
        fs::write(sub.join(".other"),b"not requested")?;
        fs::write(sub.join(".veyra-internal"),b"transaction")?;
        let mut b=Browser::at(Some(root.path().into()));b.open(0);
        assert!(b.entries.is_empty());
        let directory=b.operation_dir.clone().unwrap();
        let capture=|name:&str|Source::in_directory(&directory,name.into(),&fs::symlink_metadata(sub.join(name)).unwrap()).unwrap();
        let source=capture(".secret");
        assert!(!b.reveal_hidden_source(&directory,&capture(".veyra-internal")));
        assert!(b.reveal_hidden_source(&directory,&source));
        assert_eq!(b.entries.len(),1);assert_eq!(b.entries[0].key,".secret");
        b.refresh();assert_eq!(b.entries.len(),1);
        fs::rename(&path,sub.join(".retired"))?;fs::write(&path,b"replacement")?;
        b.refresh();assert!(b.entries.is_empty());
        assert!(!b.reveal_hidden_source(&directory,&source));
        assert!(b.reveal_hidden_source(&directory,&capture(".secret")));
        b.step(-1);b.step(1);assert!(b.entries.is_empty());
        assert!(b.reveal_hidden_source(&directory,&capture(".secret")));
        b.add_tab();assert!(b.entries.is_empty());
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
