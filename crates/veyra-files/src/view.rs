//! Native V41-derived Finder view. All input rectangles come from `Layout`.
//! Nothing here reads directories, opens paths, or samples the desktop.
use std::{
    collections::hash_map::DefaultHasher,
    ffi::OsStr,
    fmt::Write as _,
    hash::{Hash, Hasher},
    os::unix::ffi::OsStrExt,
};
use veyra_ui::{
    Box2, ChromeHit, ChromePalette, Fonts, HEADER_HEIGHT, Ink, Painter, Pixmap, TextWeight,
    WindowLightState, chrome_hit, rgb,
};

#[path = "icons.rs"]
mod icons;
use crate::{
    model::{AncestorColumn, GroupKey, GroupSection, SortKey, SortSpec},
    preview::PreviewContent,
};
pub(crate) use icons::EntryArtwork;
pub use crate::sidebar_state::Section as SidebarSection;
use icons::{ToolbarCapsule, finder_toolbar as toolbar_glyph};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewStyle {
    Grid,
    List,
    Column,
    Gallery,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sidebar {
    Home,
    Desktop,
    Documents,
    Downloads,
    Locations,
    Trash,
}
const SIDES: [Sidebar; 6] = [
    Sidebar::Home,
    Sidebar::Desktop,
    Sidebar::Documents,
    Sidebar::Downloads,
    Sidebar::Locations,
    Sidebar::Trash,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Storage(crate::storage::Action),
    CrossCopy,
    CrossPaste,
    Tab(u64),
    CloseTab(u64),
    NewTab,
    Favorite(usize),
    ManageFavorites,
    TagCollection(u8),
    SmartFolder(usize),
    ManageSmartFolders,
    SidebarSection(SidebarSection),
    Chrome(ChromeHit),
    Sidebar(Sidebar),
    Entry(usize),
    Ancestor(usize, usize),
    Column,
    Gallery,
    Sort(SortKey),
    Group(GroupKey),
    ToolbarSort,
    ToolbarTags,
    Back,
    Forward,
    Grid,
    List,
    Preview,
    PreviewPrevious,
    PreviewNext,
    MediaPlay,
    MediaMute,
    MediaSeek(u16),
    MediaPrevious,
    MediaNext,
    More,
    Details,
    ArchiveExtract,
    ClosePanel,
    Search,
}

#[derive(Clone, Copy)]
pub struct EntryView<'a> {
    pub name: &'a str,
    pub modified: &'a str,
    pub size: &'a str,
    pub artwork: EntryArtwork,
    pub thumbnail: Option<&'a Pixmap>,
}
pub enum Panel<'a> {
    Preview(EntryView<'a>),
    Details(EntryView<'a>),
    More,
    Sort,
}
#[derive(Clone, Copy)]
pub struct FooterStatus<'a> {
    pub text: &'a str,
    pub warn: bool,
}
/// The active filename editor occupies the item's existing label slot.
#[derive(Clone, Copy)]
pub struct InlineEditView<'a> {
    pub visible_index: usize,
    pub text: &'a str,
    /// UTF-8 byte offsets (anchor, caret); either selection direction is allowed.
    pub selection: (usize, usize),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CopyControl {
    Skip,
    KeepBoth,
    Stop,
}

#[derive(Clone, Copy)]
pub struct GroupCopyView<'a> {
    pub conflict: Option<&'a str>,
    pub conflict_artwork: Option<EntryArtwork>,
    pub waiting: bool,
    pub stopping: bool,
}

pub fn escaped_copy_name(name: &OsStr) -> String {
    let mut escaped = String::new();
    for chunk in name.as_bytes().utf8_chunks() {
        for ch in chunk.valid().chars() {
            if ch == '\\'
                || ch.is_control()
                || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            {
                escaped.extend(ch.escape_default());
            } else {
                escaped.push(ch);
            }
        }
        for byte in chunk.invalid() {
            let _ = write!(escaped, "\\x{byte:02x}");
        }
    }
    escaped
}

pub struct ViewState<'a> {
    pub dark: bool,
    pub focused: bool,
    pub window_active: bool,
    pub maximized: bool,
    pub hover: Option<Hit>,
    pub location: Sidebar,
    pub title: &'a str,
    pub entries: &'a [EntryView<'a>],
    pub selected: Option<usize>,
    /// Sorted visible indices, nonempty only for a multiple selection.
    pub multi_selection: &'a [usize],
    pub inline_edit: Option<InlineEditView<'a>>,
    pub back: bool,
    pub forward: bool,
    pub search: Option<&'a str>,
    pub panel: Option<Panel<'a>>,
    pub preview_content: Option<&'a PreviewContent>,
    pub open_status: Option<FooterStatus<'a>>,
    pub group_copy: Option<GroupCopyView<'a>>,
}
#[derive(Clone,Debug)]
struct PositionedGroup {
    start:usize,
    end:usize,
    label:String,
    // Scroll-axis coordinates at scroll zero. Group headers have their own
    // geometry and never occupy a fake entry slot.
    header:f32,
    items:f32,
    content_end:f32,
    boundary:f32,
}

pub struct Layout {
    w: u32,
    h: u32,
    rail: f32,
    storage_enabled: bool,
    storage_unavailable: bool,
    storage_actions: Vec<crate::storage::Action>,
    storage_busy: bool,
    storage_copy: bool,
    storage_paste: bool,
    favorites_enabled:bool,
    favorites:Vec<(String,bool)>,
    tags:Vec<(usize,Vec<u32>)>,
    tag_section:bool,
    smart_section:bool,
    smart_names:Vec<String>,
    sidebar_scroll:f32,
    sidebar_requested_scroll:f32,
    sidebar_interactive:bool,
    sidebar_collapsed:u8,
    sidebar_indicator:u8,
    virtual_sidebar_selection:Option<Hit>,
    collection_status:Option<String>,
    tabs: Vec<(u64, String, bool)>,
    tab_height: f32,
    requested_scroll: f32,
    search_motion: f32,
    toolbar_sort_open: bool,
    toolbar_tags_enabled: bool,
    style: ViewStyle,
    total: usize,
    scroll: f32,
    columns: usize,
    left: f32,
    cell_w: f32,
    row_h: f32,
    gap: f32,
    col_gap: f32,
    body_y: f32,
    body_end: f32,
    path_h: f32,
    max_scroll: f32,
    sort: SortSpec,
    group: GroupKey,
    groups: Vec<PositionedGroup>,
    preview_position: Option<(usize, usize)>,
    video_playing: bool,
    video_muted: bool,
    video_audio_failed: bool,
    video_scrub: Option<u16>,
    ancestors: Vec<AncestorColumn>,
    column_width: f32,
    preview_box: Option<Box2>,
    current: Option<usize>,
}
impl Layout {
    pub fn new(w: u32, h: u32, style: ViewStyle, total: usize, scroll: f32) -> Self {
        let rail = match w {
            701..=u32::MAX => (w as f32 * 0.188).clamp(148., 170.),
            561..=700 => 119.,
            310..=560 => 110.,
            _ => 85.,
        }
        .min(w as f32 * 0.42);
        let (path_h, status_h) = if h <= 320 { (18., 16.) } else { (21., 19.) };
        let body_end = (h as f32 - path_h - status_h).max(HEADER_HEIGHT);
        let (left, cell_min, row_h, gap, col_gap, body_y, columns) = match style {
            ViewStyle::Grid => {
                let (pad, min, cell, gy, gx, start) = if w <= 430 {
                    (4., 62., 72., 3., 3., 62.)
                } else if w <= 700 {
                    (8., 74., 85., 5., 5., 67.)
                } else if w >= 900 {
                    (16., 118., 122., 14., 10., 69.)
                } else {
                    (13., 94., 105., 8., 6., 67.)
                };
                let pane = (w as f32 - rail - 2. * pad).max(1.);
                (
                    pad,
                    min,
                    cell,
                    gy,
                    gx,
                    start,
                    ((pane + gx) / (min + gx)).floor().max(1.) as usize,
                )
            }
            ViewStyle::List => (if w <= 560 { 4. } else { 8. }, 1., 25., 0., 0., 81., 1),
            ViewStyle::Column => (4., 1., 25., 0., 0., 81., 1),
            ViewStyle::Gallery => (8., 1., 76., 0., 8., (body_end - 81.).max(HEADER_HEIGHT), 1),
        };
        let _ = cell_min;
        let cell_w = if style == ViewStyle::Gallery {
            83.
        } else {
            ((w as f32 - rail - 2. * left - col_gap * (columns - 1) as f32) / columns as f32)
                .max(1.)
        };
        let nrows = total.div_ceil(columns);
        let content_h = body_y + nrows as f32 * (row_h + gap) - if nrows > 0 { gap } else { 0. }
            + if style == ViewStyle::Grid { 16. } else { 11. };
        let max_scroll = if style == ViewStyle::Gallery {
            (2. * left + total as f32 * (cell_w + col_gap) - col_gap
                - (w as f32 - rail - Self::gallery_info_width(w, h, rail))).max(0.)
        } else {
            (content_h - body_end).max(0.)
        };
        Self {
            w,
            h,
            rail,
            storage_enabled: false,
            storage_unavailable: false,
            storage_actions: Vec::new(),
            storage_busy: false,
            storage_copy: false,
            storage_paste: false,
            favorites_enabled:false,
            favorites:Vec::new(),
            tags:Vec::new(),
            tag_section:false,smart_section:false,smart_names:Vec::new(),sidebar_scroll:0.,
            sidebar_requested_scroll:0.,sidebar_interactive:false,sidebar_collapsed:0,sidebar_indicator:0,virtual_sidebar_selection:None,collection_status:None,
            tabs: Vec::new(),
            tab_height: 0.,
            requested_scroll: scroll,
            search_motion: 0.,
            toolbar_sort_open: false,
            toolbar_tags_enabled: false,
            style,
            total,
            scroll: if scroll.is_finite() {
                scroll.clamp(0., max_scroll)
            } else {
                0.
            },
            columns,
            left,
            cell_w,
            row_h,
            gap,
            col_gap,
            body_y,
            body_end,
            path_h,
            max_scroll,
            sort: SortSpec::default(),
            group: GroupKey::None,
            groups: Vec::new(),
            preview_position: None,
            video_playing: false,
            video_muted: false,
            video_audio_failed: false,
            video_scrub: None,
            ancestors: Vec::new(),
            column_width: 0.,
            preview_box: None,
            current: None,
        }
        .with_ancestors(Vec::new())
    }

    #[cfg(test)]
    pub fn with_search_expanded(self, expanded: bool) -> Self {
        self.with_search_motion(if expanded {1.} else {0.})
    }

    pub fn with_search_motion(mut self, fraction: f32) -> Self {
        self.search_motion = if fraction.is_finite() {fraction.clamp(0.,1.)} else {0.};
        self
    }

    pub fn with_toolbar_features(mut self, sort_open: bool, tags_enabled: bool) -> Self {
        self.toolbar_sort_open = sort_open;
        self.toolbar_tags_enabled = tags_enabled;
        self
    }

    pub fn with_storage(mut self, enabled: bool, unavailable: bool) -> Self {
        self.storage_enabled = enabled;
        self.storage_unavailable = unavailable;
        self
    }

    pub fn with_storage_actions(mut self, actions: Vec<crate::storage::Action>, busy: bool) -> Self {
        self.storage_actions = actions;
        self.storage_busy = busy;
        self
    }
    pub fn with_cross_controls(mut self, copy: bool, paste: bool) -> Self {
        self.storage_copy = copy;
        self.storage_paste = paste;
        self
    }
    pub fn with_organizer(mut self,enabled:bool,favorites:Vec<(String,bool)>,tags:Vec<(usize,Vec<u32>)>)->Self{
        self.favorites_enabled=enabled;self.favorites=favorites;self.tags=tags;self
    }
    pub fn with_sidebar_sections(mut self,tag_section:bool,smart_section:bool,smart_names:Vec<String>,scroll:f32)->Self{
        self.tag_section=tag_section;self.smart_section=smart_section;self.smart_names=smart_names;
        self.sidebar_requested_scroll=if scroll.is_finite(){scroll.max(0.)}else{0.};
        self.sidebar_scroll=self.sidebar_requested_scroll.clamp(0.,self.sidebar_max_scroll());
        self
    }
    /// Session state is separate from the disposable Layout built each frame.
    pub fn with_sidebar_state(mut self,collapsed:u8,indicator:u8)->Self {
        self.sidebar_interactive=true;
        self.sidebar_collapsed=collapsed;
        self.sidebar_indicator=indicator;
        self.sidebar_scroll=self.sidebar_requested_scroll.clamp(0.,self.sidebar_max_scroll());
        self
    }
    pub fn with_virtual_sidebar_selection(mut self,selection:Option<Hit>)->Self{
        self.virtual_sidebar_selection=selection.filter(|hit|matches!(hit,Hit::TagCollection(_)|Hit::SmartFolder(_)));
        self
    }
    pub fn with_collection_status(mut self,status:Option<String>)->Self{
        self.collection_status=status;self
    }
    fn virtual_location(&self)->bool{self.virtual_sidebar_selection.is_some()||self.collection_status.is_some()}
    fn extended_sidebar(&self)->bool{self.sidebar_interactive||self.tag_section||self.smart_section||(self.favorites_enabled&&!self.favorites.is_empty())}
    fn collapsed(&self,section:SidebarSection)->bool{self.sidebar_collapsed&section.bit()!=0}
    fn sidebar_clip(&self,r:Box2)->Option<Box2>{
        if !self.extended_sidebar(){return Some(r);}
        let y=r.y.max(HEADER_HEIGHT);
        let bottom=(r.y+r.h).min(self.h as f32-4.);
        (bottom>y).then(||Box2::at(r.x,y,r.w,bottom-y))
    }
    fn sidebar_row_visible(&self,r:Box2)->bool{self.sidebar_clip(r).is_some()}
    /// One native-style Favorites section: built-in shortcuts, custom
    /// pinned folders and saved searches. No secondary headings/managers.
    fn favorite_top(&self)->f32{167.}
    fn pinned_count(&self)->usize{
        if self.favorites_enabled&&!self.collapsed(SidebarSection::Favorites){self.favorites.len()}else{0}
    }
    fn smart_top(&self)->f32{self.favorite_top()+24.*self.pinned_count() as f32}
    fn smart_count(&self)->usize{
        if self.smart_section&&!self.collapsed(SidebarSection::Favorites){self.smart_names.len()}else{0}
    }
    fn locations_top(&self)->f32{
        let base=if self.collapsed(SidebarSection::Favorites){94.}
            else if self.extended_sidebar(){194.}
            else if self.storage_enabled{194_f32.min((self.h as f32-59.).max(170.))}
            else{194_f32.min((self.h as f32-33.).max(170.))};
        base+24.*(self.pinned_count()+self.smart_count()) as f32
    }
    fn tag_count(&self)->usize{
        if self.tag_section&&!self.collapsed(SidebarSection::Tags){7}else{0}
    }
    fn locations_end(&self)->f32{
        self.locations_top()+if self.collapsed(SidebarSection::Locations){0.}
            else if self.storage_enabled{51.}else{26.}
    }
    fn tag_top(&self)->f32{self.locations_end()+27.}
    pub fn sidebar_max_scroll(&self)->f32{
        if !self.extended_sidebar(){return 0.;}
        let end=if self.tag_section{self.tag_top()+24.*self.tag_count() as f32}else{self.locations_end()};
        (end+8.-self.h as f32).max(0.)
    }
    pub fn sidebar_contains(&self,point:(f64,f64))->bool{
        point.0>=0.&&point.0<f64::from(self.rail)&&point.1>=f64::from(HEADER_HEIGHT)&&point.1<f64::from(self.h.saturating_sub(4))
    }
    pub fn sidebar_scroll(&self)->f32{self.sidebar_scroll}
    fn section_headers(&self)->Vec<(SidebarSection,&'static str,Box2)>{
        let row=|top:f32| Box2::at(8.,top-20.-self.sidebar_scroll,self.rail-16.,19.);
        let mut headers=vec![(SidebarSection::Favorites,"Избранное",row(67.)),
            (SidebarSection::Locations,"Расположение",row(self.locations_top()))];
        if self.tag_section{headers.push((SidebarSection::Tags,"Теги",row(self.tag_top())));}
        headers.retain(|(_,_,r)|self.sidebar_row_visible(*r));
        headers
    }
    fn section_slots(&self)->Vec<(Hit,Box2)>{
        let mut rows=Vec::new();
        for i in 0..self.tag_count(){rows.push((Hit::TagCollection(i as u8),Box2::at(8.,self.tag_top()+i as f32*24.-self.sidebar_scroll,self.rail-16.,23.)));}
        for i in 0..self.smart_count(){
            rows.push((Hit::SmartFolder(i),Box2::at(8.,self.smart_top()+i as f32*24.-self.sidebar_scroll,self.rail-16.,23.)));
        }
        rows.into_iter().filter(|(_,r)|self.sidebar_row_visible(*r)).collect()
    }
    pub fn favorite_drop_at(&self,point:(f64,f64))->Option<(usize,Box2)>{
        if !self.favorites_enabled||self.collapsed(SidebarSection::Favorites)||!self.sidebar_contains(point){return None;}
        let top=self.favorite_top()-self.sidebar_scroll;
        let max=self.favorites.len();
        let y=point.1 as f32;
        // A gap is tied to a visible exact row, not to an off-screen target.
        // The zero-pin case retains the free insertion gap just below the
        // built-in shortcuts. Do not consume any Locations row or its header.
        if y<top-1.||y>=top+24.*max as f32+7.{return None;}
        let gap=((y-top+12.)/24.).floor().max(0.) as usize;
        let gap=gap.min(max);
        let line_y=top+24.*gap as f32-1.;
        let r=Box2::at(10.,line_y,self.rail-20.,2.);
        self.sidebar_clip(r).map(|r|(gap,r))
    }
    pub fn paint_favorite_drop(&self,image:&mut Pixmap,gap:usize,scale:u32){
        if gap>self.favorites.len()||self.collapsed(SidebarSection::Favorites){return;}
        let y=self.favorite_top()-self.sidebar_scroll+24.*gap as f32-1.;
        let Some(r)=self.sidebar_clip(Box2::at(10.,y,self.rail-20.,2.)) else{return;};
        let k=scale as f32;
        if let Some(rect)=tiny_skia::Rect::from_xywh(r.x*k,r.y*k,r.w*k,r.h*k){
            let mut paint=tiny_skia::Paint::default();paint.set_color_rgba8(43,117,239,255);
            image.fill_rect(rect,&paint,tiny_skia::Transform::identity(),None);
        }
    }
    fn favorite_slots(&self)->Vec<(Hit,Box2)>{
        let top=self.favorite_top()-self.sidebar_scroll;
        (0..self.pinned_count()).map(|i|(Hit::Favorite(i),
            Box2::at(8.,top+24.*i as f32,self.rail-16.,23.)))
            .filter(|(_,r)|self.sidebar_row_visible(*r)).collect()
    }
    fn storage_buttons(&self) -> Vec<(Hit, Box2)> {
        let gap = 6.;
        let mut hits: Vec<_> = self.storage_actions.iter().map(|action| Hit::Storage(*action)).collect();
        if self.storage_copy { hits.push(Hit::CrossCopy); }
        if self.storage_paste { hits.push(Hit::CrossPaste); }
        let count = hits.len();
        let w = if count == 0 { 96. } else {
            ((self.w as f32 - self.rail - 20. - gap * count as f32) / count as f32).clamp(64., 96.)
        };
        let left = self.w as f32 - 9. - count as f32 * (w + gap) + gap;
        hits.into_iter().enumerate().map(|(i, hit)| {
            (hit, Box2::at(left + i as f32 * (w + gap), self.h as f32 - 31., w, 24.))
        }).collect()
    }
    /// Genuine live tab identities supplied by the App. A single tab
    /// does not move the existing content. No action is inferred from titles.
    pub fn with_tabs(mut self, tabs: Vec<(u64, String, bool)>) -> Self {
        let old = self.tab_height;
        self.tab_height = if tabs.len() > 1 { 28. } else { 0. };
        self.tabs = tabs;
        let delta = self.tab_height - old;
        if self.style != ViewStyle::Gallery {
            self.body_y += delta;
            self.max_scroll = (self.body_y
                + self.total.div_ceil(self.columns) as f32 * (self.row_h + self.gap)
                - if self.total > 0 { self.gap } else { 0. }
                + if self.style == ViewStyle::Grid { 16. } else { 11. }
                - self.body_end).max(0.);
        } else {
            self.body_y = (self.body_end - 81.).max(self.content_top());
        }
        if let Some(mut box_) = self.preview_box {
            box_.y += delta;
            box_.h = (self.body_end - box_.y).max(0.);
            self.preview_box = Some(box_);
        }
        self.scroll = if self.requested_scroll.is_finite() {
            self.requested_scroll.clamp(0., self.max_scroll)
        } else { 0. };
        self
    }
    fn content_top(&self) -> f32 { HEADER_HEIGHT + self.tab_height }

    /// Visible slice contains the selected tab, even with narrow windows.
    /// Ctrl+Tab / Ctrl+Shift+Tab can reach tabs outside the visible slice.
    fn tab_slots(&self) -> Vec<(usize, Box2, Box2)> {
        if self.tab_height == 0. { return Vec::new(); }
        let usable = (self.w as f32 - self.rail - 38.).max(1.);
        let count = self.tabs.len().min((usable / 65.).floor().max(1.) as usize);
        let active = self.tabs.iter().position(|t| t.2).unwrap_or(0);
        let from = active.saturating_sub(count / 2).min(self.tabs.len() - count);
        let step = usable / count as f32;
        (from..from + count).map(|idx| {
            let rect = Box2::at(self.rail + 5. + (idx - from) as f32 * step,
                HEADER_HEIGHT + 3., (step - 2.).max(1.), self.tab_height - 6.);
            let close = Box2::at(rect.x + 3., rect.y + 3., 15., (rect.h - 6.).max(1.));
            (idx, rect, close)
        }).collect()
    }
    fn new_tab_button(&self) -> Option<Box2> {
        (self.tab_height > 0.).then(|| Box2::at(self.w as f32 - 31.,
            HEADER_HEIGHT + 3., 25., self.tab_height - 6.))
    }

    pub fn with_current(mut self, index: Option<usize>) -> Self {
        self.current = index;
        self
    }

    pub fn with_ancestors(mut self, ancestors: Vec<AncestorColumn>) -> Self {
        if self.style != ViewStyle::Column {
            return self;
        }
        let pane = self.w as f32 - self.rail;
        let previous = if pane >= 700. {
            2
        } else if pane >= 410. {
            1
        } else {
            0
        };
        let keep = ancestors.len().min(previous);
        let skip = ancestors.len().saturating_sub(keep);
        self.ancestors = ancestors.into_iter().skip(skip).collect();
        let has_preview = pane >= 265.;
        let panes = keep + 1 + usize::from(has_preview);
        self.column_width = pane / panes as f32;
        self.left = keep as f32 * self.column_width + 4.;
        self.cell_w = (self.column_width - 8.).max(1.);
        let x = self.rail + (keep + 1) as f32 * self.column_width;
        self.preview_box = has_preview.then(|| {
            Box2::at(
                x,
                self.content_top(),
                (self.w as f32 - x).max(0.),
                (self.body_end - self.content_top()).max(0.),
            )
        });
        self
    }

    fn gallery_info_width(w: u32, h: u32, rail: f32) -> f32 {
        let pane = w as f32 - rail;
        if pane >= 530. && h >= 330 {
            (pane * 0.235).clamp(148., 205.)
        } else { 0. }
    }
    fn gallery_right(&self) -> f32 {
        self.w as f32 - Self::gallery_info_width(self.w, self.h, self.rail)
    }
    fn gallery_info(&self) -> Option<Box2> {
        let width = Self::gallery_info_width(self.w, self.h, self.rail);
        (width > 0.).then(|| Box2::at(self.w as f32 - width, self.content_top(),
            width, (self.body_end - self.content_top()).max(0.)))
    }
    fn gallery_stage(&self) -> Box2 {
        Box2::at(
            self.rail + 10.,
            self.content_top() + 9.,
            (self.gallery_right() - self.rail - 20.).max(1.),
            (self.body_y - self.content_top() - self.group_band()
                - if self.gallery_info().is_some() { 18. } else { 37. }).max(1.),
        )
    }

    fn ancestor_rows(&self, col: usize) -> impl Iterator<Item = (usize, Box2)> + '_ {
        self.ancestors[col]
            .rows
            .iter()
            .enumerate()
            .filter_map(move |(i, _)| {
                let r = Box2::at(
                    self.rail + col as f32 * self.column_width + 4.,
                    81. + self.tab_height + 25. * i as f32,
                    (self.column_width - 8.).max(1.),
                    25.,
                );
                (r.y + r.h <= self.body_end + 0.1).then_some((i, r))
            })
    }
    pub fn with_sort(mut self, sort: SortSpec) -> Self {
        self.sort = sort;
        self
    }
    /// Apply only contiguous observed model sections. Called after tabs and
    /// columns have established the final viewport geometry.
    pub fn with_groups(mut self,group:GroupKey,sections:Vec<GroupSection>)->Self {
        self.group=group;
        if group==GroupKey::None || sections.is_empty() {return self;}
        let mut expected=0usize;
        for section in &sections {
            if section.start!=expected || section.end<=section.start || section.end>self.total {
                return self;
            }
            expected=section.end;
        }
        if expected!=self.total{return self;}
        let horizontal=self.style==ViewStyle::Gallery;
        let mut position=if horizontal{self.rail+self.left}else{self.body_y};
        let header_h=if self.style==ViewStyle::Grid{26.}else{24.};
        let group_gap=if horizontal{12.}else if self.style==ViewStyle::Grid{10.}else{5.};
        for section in sections {
            let count=section.end-section.start;
            let items=position+if horizontal{0.}else{header_h};
            let extent=if horizontal {
                (count as f32*(self.cell_w+self.col_gap)-self.col_gap).max(110.)
            } else {
                count.div_ceil(self.columns) as f32*(self.row_h+self.gap)-self.gap
            };
            let content_end=items+extent;
            let boundary=content_end+group_gap;
            self.groups.push(PositionedGroup{start:section.start,end:section.end,label:section.label,
                header:position,items,content_end,boundary});
            position=boundary;
        }
        let end=self.groups.last().expect("validated nonempty sections").content_end;
        self.max_scroll=if horizontal {
            (end+self.left-self.gallery_right()).max(0.)
        }else{
            (end+if self.style==ViewStyle::Grid{16.}else{11.}-self.body_end).max(0.)
        };
        self.scroll=if self.requested_scroll.is_finite(){self.requested_scroll.clamp(0.,self.max_scroll)}else{0.};
        self
    }

    fn group_of(&self,i:usize)->Option<(usize,&PositionedGroup)> {
        let at=self.groups.partition_point(|g|g.end<=i);
        let g=self.groups.get(at)?;
        (i>=g.start&&i<g.end).then_some((at,g))
    }

    fn group_band(&self)->f32 {
        if self.style==ViewStyle::Gallery&&!self.groups.is_empty(){
            20_f32.min((self.body_y-self.content_top()).max(0.))
        }else{0.}
    }

    fn group_header(&self,g:&PositionedGroup)->Box2 {
        if self.style==ViewStyle::Gallery{
            Box2::at(g.header-self.scroll,self.body_y-self.group_band(),g.content_end-g.header,self.group_band())
        }else{
            Box2::at(self.rail+self.left,g.header-self.scroll,
                if self.style==ViewStyle::Grid{(self.w as f32-self.rail-2.*self.left).max(1.)}else{self.cell_w},
                g.items-g.header)
        }
    }

    fn grouped_hit(&self,point:(f64,f64))->Option<Hit>{
        let horizontal=self.style==ViewStyle::Gallery;
        let axis=(if horizontal{point.0 as f32}else{point.1 as f32})+self.scroll;
        let group=self.groups.get(self.groups.partition_point(|g|g.boundary<=axis))?;
        if axis<group.items||axis>=group.content_end{return None;}
        let index=if horizontal{
            group.start+((axis-group.items)/(self.cell_w+self.col_gap)).floor() as usize
        }else{
            let col=((point.0 as f32-self.rail-self.left)/(self.cell_w+self.col_gap)).floor();
            if col<0.||col>=self.columns as f32{return None;}
            let row=((axis-group.items)/(self.row_h+self.gap)).floor() as usize;
            group.start+row*self.columns+col as usize
        };
        if index>=group.end{return None;}
        let r=self.entry(index);
        (r.contains(point)&&(!horizontal||(r.x>=self.rail&&r.x+r.w<=self.gallery_right())))
            .then_some(Hit::Entry(index))
    }

    /// The next real visual row; the partial last row of a group cannot
    /// wrap into another group's header or skip one of its first items.
    pub fn vertical_neighbor(&self,i:usize,down:bool)->usize{
        if self.total==0{return 0;}
        let i=i.min(self.total-1);
        let Some((at,g))=self.group_of(i)else{
            return if down{i.saturating_add(self.columns).min(self.total-1)}else{i.saturating_sub(self.columns)};
        };
        let rel=i-g.start;
        let row=rel/self.columns;
        let col=rel%self.columns;
        let rows=(g.end-g.start).div_ceil(self.columns);
        if down {
            if row+1<rows{return (g.start+(row+1)*self.columns+col).min(g.end-1);}
            if let Some(next)=self.groups.get(at+1){return (next.start+col).min(next.end-1);}
            self.total-1
        }else{
            if row>0{return g.start+(row-1)*self.columns+col;}
            if at>0 {
                let previous=&self.groups[at-1];
                let last=(previous.end-previous.start-1)/self.columns;
                return (previous.start+last*self.columns+col).min(previous.end-1);
            }
            0
        }
    }

    /// Binary slices of the actual item geometry. No scan of offscreen
    /// groups/entries, and vertical overscan includes pixels under glass.
    fn grouped_entries_in_view(&self)->std::ops::Range<usize>{
        let horizontal=self.style==ViewStyle::Gallery;
        let lower=if horizontal{self.rail}else{0.};
        let upper=if horizontal{self.gallery_right()}else{self.body_end};
        let search=|trailing:bool,edge:f32|{
            let (mut lo,mut hi)=(0,self.total);
            while lo<hi {
                let i=lo+(hi-lo)/2;
                let r=self.entry(i);
                let position=if horizontal{r.x+if trailing{r.w}else{0.}}
                    else{r.y+if trailing{r.h}else{0.}};
                if if trailing {position<=edge}else{position<edge} {lo=i+1;}else{hi=i;}
            }
            lo
        };
        search(true,lower)..search(false,upper)
    }

    pub fn with_preview_position(mut self, position: Option<(usize, usize)>) -> Self {
        self.preview_position = position;
        self
    }
    pub fn with_video_playing(mut self, playing: bool) -> Self {
        self.video_playing = playing;
        self
    }
    pub fn with_video_audio(mut self,muted:bool,failed:bool,scrub:Option<u16>)->Self {
        self.video_muted=muted;
        self.video_audio_failed=failed;
        self.video_scrub=scrub;
        self
    }
    fn headers(&self) -> Vec<(SortKey, &'static str, Box2)> {
        if self.style != ViewStyle::List || self.body_end <= self.content_top() {
            return Vec::new();
        }
        let rect = Box2::at(self.rail + self.left, self.content_top(), self.cell_w, 28.);
        let columns = list_columns(self, rect);
        let keys = [
            (SortKey::Name, "Имя"),
            (SortKey::Modified, "Дата изменения"),
            (SortKey::Kind, "Тип"),
            (SortKey::Size, "Размер"),
        ];
        let starts = [
            columns[0],
            columns[1],
            columns[2],
            columns[3],
            rect.x + rect.w,
        ];
        keys.into_iter()
            .enumerate()
            .filter_map(|(i, (key, label))| {
                let width = starts[i + 1] - starts[i];
                (width > 1.).then_some((
                    key,
                    label,
                    Box2::at(starts[i], rect.y, width, rect.h.min(self.body_end - rect.y)),
                ))
            })
            .collect()
    }
    pub fn max_scroll(&self) -> f32 {
        self.max_scroll
    }
    pub fn reveal_entry_scroll(&self, index: usize) -> f32 {
        if index >= self.total {
            return self.scroll;
        }
        let r = self.entry(index);
        if self.style == ViewStyle::Gallery {
            let dx = if r.x < self.rail + self.left {
                r.x - self.rail - self.left
            } else if r.x + r.w > self.gallery_right() - self.left {
                r.x + r.w - self.gallery_right() + self.left
            } else {
                0.
            };
            return (self.scroll + dx).clamp(0., self.max_scroll);
        }
        let dy = if r.y < self.body_visible_top() {
            r.y - self.body_visible_top()
        } else if r.y + r.h > self.body_end {
            r.y + r.h - self.body_end
        } else {
            0.
        };
        (self.scroll + dy).clamp(0., self.max_scroll)
    }
    pub fn inline_editor_caret(
        &self,
        state: InlineEditView<'_>,
        point: (f64, f64),
        fonts: &Fonts,
        scale: u32,
    ) -> Option<usize> {
        if state.visible_index >= self.total
            || point.1 < f64::from(self.body_visible_top())
            || point.1 >= f64::from(self.body_end)
        {
            return None;
        }
        let p = Painter::new(1, 1, scale, fonts)?;
        let slot = inline_slot(self, self.entry(state.visible_index), state.text, &p);
        if slot.area.w < 9. || !slot.area.contains(point) {
            return None;
        }
        let visible = inline_visible_text(&p, state, slot);
        let mut previous = (visible.from, visible.x);
        for (offset, ch) in state.text[visible.from..visible.until].char_indices() {
            let next = visible.from + offset + ch.len_utf8();
            let right = visible.ink_x(&p, state.text, slot.fs, next);
            if point.0 < f64::from((previous.1 + right) * 0.5) {
                return Some(previous.0);
            }
            previous = (next, right);
        }
        Some(visible.until)
    }
    pub fn columns(&self) -> usize {
        self.columns
    }
    fn body_visible_top(&self) -> f32 {
        if matches!(self.style, ViewStyle::List | ViewStyle::Column) {
            81. + self.tab_height
        } else if self.style == ViewStyle::Gallery {
            self.body_y
        } else {
            self.content_top()
        }
    }
    fn grid_icon_box(&self, i: usize) -> Box2 {
        let r = self.entry(i);
        let (w, h) = grid_icon_size(self);
        Box2::at(r.x + r.w * 0.5 - w * 0.5, r.y + 5., w, h)
    }
    /// Only the actual visible grid icon (not a label, partially hidden
    /// previous row, or list overscan) is eligible for a decode request.
    pub(crate) fn visible_thumbnail_box(&self, i: usize) -> Option<Box2> {
        if i >= self.total {
            return None;
        }
        if self.style == ViewStyle::Column {
            return (self.current == Some(i))
                .then(|| self.preview_box)
                .flatten()
                .map(|r| {
                    Box2::at(
                        r.x + 10.,
                        r.y + 12.,
                        (r.w - 20.).clamp(1., 256.),
                        (r.h - 95.).clamp(1., 256.),
                    )
                });
        }
        if self.style == ViewStyle::Gallery {
            if self.current == Some(i) {
                let r = self.gallery_stage();
                return Some(Box2::at(r.x, r.y, r.w.clamp(1., 256.), r.h.clamp(1., 256.)));
            }
            let r = self.entry(i);
            if r.x + r.w <= self.rail || r.x + r.w > self.gallery_right() || r.x < self.rail {
                return None;
            }
            return Some(Box2::at(r.x + 14., r.y + 4., r.w - 28., 45.));
        }
        if self.style != ViewStyle::Grid {
            return None;
        }
        let b = self.grid_icon_box(i);
        let top = self.body_visible_top();
        if self.body_end <= top
            || b.y + b.h <= top
            || b.y >= self.body_end
            || b.x + b.w <= self.rail
            || b.x >= self.w as f32
        {
            return None;
        }
        Some(b)
    }
    fn entry(&self, i: usize) -> Box2 {
        if let Some((_,g))=self.group_of(i) {
            let rel=i-g.start;
            if self.style==ViewStyle::Gallery {
                return Box2::at(g.items+rel as f32*(self.cell_w+self.col_gap)-self.scroll,
                    self.body_y,self.cell_w,self.row_h);
            }
            return Box2::at(self.rail+self.left+(rel%self.columns) as f32*(self.cell_w+self.col_gap),
                g.items+(rel/self.columns) as f32*(self.row_h+self.gap)-self.scroll,
                self.cell_w,self.row_h);
        }
        if self.style == ViewStyle::Gallery {
            return Box2::at(
                self.rail + self.left + i as f32 * (self.cell_w + self.col_gap) - self.scroll,
                self.body_y,
                self.cell_w,
                self.row_h,
            );
        }
        Box2::at(
            self.rail + self.left + (i % self.columns) as f32 * (self.cell_w + self.col_gap),
            self.body_y + (i / self.columns) as f32 * (self.row_h + self.gap) - self.scroll,
            self.cell_w,
            self.row_h,
        )
    }
    fn side(&self,i:usize)->Box2{
        let mut r=self.side_base(i);r.y-=self.sidebar_scroll;r
    }
    fn side_base(&self, i: usize) -> Box2 {
        if SIDES[i] == Sidebar::Locations || SIDES[i] == Sidebar::Trash {
            let top=self.locations_top()+if self.storage_enabled&&SIDES[i]==Sidebar::Trash{25.}else{0.};
            Box2::at(9.,top,(self.rail-18.).clamp(1.,131.),26.)
        } else {
            Box2::at(8., 67. + 25. * i as f32, (self.rail - 16.).max(1.), 24.)
        }
    }
    /// A highlighted in-window drop zone; never cover content outside the
    /// file body or paint a destination not exposed by normal hit testing.
    pub(super) fn paint_drop_indicator(
        &self,
        image: &mut Pixmap,
        hit: Hit,
        scale: u32,
        dark: bool,
        copy: bool,
    ) {
        let rect = match hit {
            Hit::Entry(index) if index < self.total => {
                let r = self.entry(index);
                let x0 = r.x.max(self.rail);
                let y0 = r.y.max(self.body_visible_top());
                let x1 = (r.x + r.w).min(self.w as f32);
                let y1 = (r.y + r.h).min(self.body_end);
                Box2::at(x0, y0, x1 - x0, y1 - y0)
            }
            Hit::Sidebar(side) => {
                let Some(index) = SIDES.iter().position(|s| *s == side) else {
                    return;
                };
                let Some(r)=self.sidebar_clip(self.side(index))else{return;};r
            }
            _ => return,
        };
        if rect.w <= 4. || rect.h <= 4. {
            return;
        }
        let Some(path) = ql_round_path(rect.inset(2.), 6.) else {
            return;
        };
        use tiny_skia::{Color, Paint, Stroke, Transform};
        let (red, green, blue) = if dark { (80, 159, 255) } else { (0, 106, 230) };
        let mut tint = Paint::default();
        tint.set_color(Color::from_rgba8(
            red,
            green,
            blue,
            if copy { 36 } else { 27 },
        ));
        let transform = Transform::from_scale(scale as f32, scale as f32);
        image.fill_path(&path, &tint, tiny_skia::FillRule::Winding, transform, None);
        tint.set_color(Color::from_rgba8(red, green, blue, 255));
        let stroke = Stroke {
            width: 2.,
            ..Default::default()
        };
        image.stroke_path(&path, &tint, &stroke, transform, None);
    }

    pub(super) fn paint_drag_ghost(
        &self,
        image: &mut Pixmap,
        fonts: &Fonts,
        point: (f64, f64),
        art: EntryArtwork,
        count: usize,
        scale: u32,
        dark: bool,
        copy: bool,
    ) {
        if !point.0.is_finite() || !point.1.is_finite() {
            return;
        }
        let Some(mut ghost) = Painter::new(52, 48, scale, fonts) else {
            return;
        };
        icons::file(&mut ghost, Box2::at(3., 3., 37., 37.), art, scale, dark);
        if count > 1 || copy {
            let label = if count > 1 {
                count.to_string()
            } else {
                "+".into()
            };
            ghost.fill(
                Box2::at(30., 0., 20., 20.),
                10.,
                rgb(if copy { 0x218a4f } else { 0x0a72e8 }),
            );
            ghost.center(&label, 40., 14., 11., true, rgb(0xffffff));
        }
        let x = (point.0 as f32 + 11.).clamp(0., (self.w as f32 - 52.).max(0.));
        let y = (point.1 as f32 + 8.).clamp(0., (self.h as f32 - 48.).max(0.));
        let ghost = ghost.finish();
        image.draw_pixmap(
            (x * scale as f32).round() as i32,
            (y * scale as f32).round() as i32,
            ghost.as_ref(),
            &tiny_skia::PixmapPaint {
                opacity: 0.86,
                ..Default::default()
            },
            tiny_skia::Transform::identity(),
            None,
        );
    }

    fn has_direct_modes(&self) -> bool { self.w as f32 - self.rail >= 500. }
    fn toolbar_action_factor(&self) -> f32 {
        if self.w < 708 {0.}
        else if self.w >= 890 {1.}
        else {1.-self.search_motion}
    }
    fn direct_toolbar_actions(&self) -> bool {
        // Overflow becomes available before a shrinking direct target is
        // too small to use; rendering and hit testing use its actual pose.
        self.toolbar_action_factor() >= 0.65
    }
    // Stable, generous input extents; toolbar paint derives its visual subrects from these.
    fn controls(&self) -> [(Hit, Box2); 7] {
        let w = self.w as f32;
        let pane = w - self.rail;
        let nav = if pane < 280. { 22. } else if self.w >= 708 { 35. } else { 30. };
        let mode = if self.w >= 890 { 38. } else if self.w >= 708 { 35. } else if pane < 320. { 22. } else { 28. };
        // More remains operable in narrow windows; Preview is available
        // from that menu / via Space when the dedicated button cannot fit.
        let more = if self.w > 700 { 36.5 } else { 28. };
        let preview = if self.w > 700 { 36.5 } else if pane >= 395. { 28. } else { 0. };
        let search = if self.w >= 708 {
            // Golden Gate uses a compact magnifier when idle; the actual
            // search field expands only when invoked, including Ctrl+F.
            let expanded = (pane * 0.28).clamp(150., 240.);
            35. + (expanded - 35.) * self.search_motion
        } else if pane < 320. {
            29.
        } else {
            (pane * 0.26).clamp(56., 162.)
        };
        let end = w - 14.;
        let action_factor = self.toolbar_action_factor();
        let tag = 35. * action_factor;
        let sort = 54. * action_factor;
        let actions = end - search - 8. - preview - tag - more;
        let modes = actions - sort
            - (if self.has_direct_modes() { 4. } else { 2. }) * mode - 8.;
        [
            (Hit::Back, Box2::at(self.rail + 12., 10., nav, 35.)),
            (Hit::Forward, Box2::at(self.rail + 12. + nav, 10., nav, 35.)),
            (Hit::Grid, Box2::at(modes, 10., mode, 35.)),
            (Hit::List, Box2::at(modes + mode, 10., mode, 35.)),
            (Hit::Preview, Box2::at(actions, 10., preview, 35.)),
            (Hit::More, Box2::at(actions + preview + tag, 10., more, 35.)),
            (Hit::Search, Box2::at(end - search, 10., search, 35.)),
        ]
    }
    fn extra_mode_controls(&self) -> Vec<(Hit, Box2)> {
        if !self.has_direct_modes() {
            return Vec::new();
        }
        let grid = self.controls()[3].1;
        vec![
            (
                Hit::Column,
                Box2::at(grid.x + grid.w, grid.y, grid.w, grid.h),
            ),
            (
                Hit::Gallery,
                Box2::at(grid.x + 2. * grid.w, grid.y, grid.w, grid.h),
            ),
        ]
    }
    fn extra_action_controls(&self) -> Vec<(Hit, Box2)> {
        let factor=self.toolbar_action_factor();
        if factor==0. { return Vec::new(); }
        let controls = self.controls();
        let r = controls[4].1;
        vec![
            (Hit::ToolbarSort, Box2::at(r.x - 54.*factor, r.y, 46.*factor, r.h)),
            (Hit::ToolbarTags, Box2::at(r.x + r.w, r.y, 35.*factor, r.h)),
        ].into_iter().filter(|(_,r)|r.w>2.).collect()
    }
    fn sort_menu_bounds(&self) -> Box2 {
        let anchor = self.extra_action_controls().into_iter()
            .find(|(hit,_)| *hit == Hit::ToolbarSort)
            .map(|(_,r)| r).unwrap_or(self.controls()[5].1);
        let w = (self.w as f32 - 16.).min(202.);
        Box2::at((anchor.x + anchor.w - w).clamp(8., self.w as f32 - w - 8.), 47., w,
            274_f32.min((self.h as f32-55.).max(1.)))
    }
    fn sort_menu_rows(&self) -> Vec<(Hit, Box2)> {
        let r = self.sort_menu_bounds();
        let k=r.h/274.;
        let mut rows:Vec<_>=[SortKey::Name, SortKey::Modified, SortKey::Kind, SortKey::Size]
            .into_iter().enumerate().map(|(i,key)| (Hit::Sort(key),
                Box2::at(r.x+4.,r.y+(26.+25.*i as f32)*k,r.w-8.,24.*k))).collect();
        rows.extend(GroupKey::ALL.into_iter().enumerate().map(|(i,key)|(Hit::Group(key),
            Box2::at(r.x+4.,r.y+(155.+23.*i as f32)*k,r.w-8.,22.*k))));
        rows
    }
    fn panel_bounds(&self, preview: bool) -> Box2 {
        if preview {
            let w = (self.w as f32 - 24.).min(380.);
            let h = (self.h as f32 - 24.).min(245.);
            Box2::at((self.w as f32 - w) / 2., (self.h as f32 - h) / 2., w, h)
        } else {
            let controls = self.controls();
            let r = controls[5].1;
            let w = (self.w as f32 - 16.).min(220.);
            Box2::at(
                (r.x + r.w - w).clamp(8., self.w as f32 - w - 8.),
                47.,
                w,
                (if self.direct_toolbar_actions() { 141_f32 } else { 193_f32 }).min((self.h as f32 - 55.).max(1.)),
            )
        }
    }
    fn menu_rows(&self) -> Vec<(Hit, Box2)> {
        let r = self.panel_bounds(false);
        let nominal = if self.direct_toolbar_actions() {141.} else {193.};
        let k=(r.h/nominal).min(1.);
        let row=|hit,offset| (hit,Box2::at(r.x+4.,r.y+offset*k,r.w-8.,23.*k));
        let mut rows = vec![
            row(Hit::Preview,4.), row(Hit::Details,30.), row(Hit::Search,60.),
            row(Hit::Column,86.), row(Hit::Gallery,112.),
        ];
        if !self.direct_toolbar_actions() {
            rows.push(row(Hit::ToolbarSort,138.));
            rows.push(row(Hit::ToolbarTags,164.));
        }
        rows
    }
    fn panel_close(&self) -> Box2 {
        let r = self.panel_bounds(true);
        Box2::at(r.x + r.w - 38., r.y + 7., 27., 26.)
    }
    fn copy_conflict_bounds(&self) -> Box2 {
        let w = (self.w as f32 - 26.).min(404.);
        let h = (self.h as f32 - 26.).min(106.);
        Box2::at(
            ((self.w as f32 - w) / 2.).floor(),
            ((self.h as f32 - h) / 2.).floor(),
            w,
            h,
        )
    }

    fn copy_conflict_buttons(&self) -> [(CopyControl, Box2); 3] {
        let r = self.copy_conflict_bounds();
        let gap = 8.;
        let width = ((r.w - 40.) / 3.).min(86.);
        let right = r.x + r.w - 12.;
        let y = r.y + r.h - 32.;
        [
            (
                CopyControl::KeepBoth,
                Box2::at(right - 3. * width - 2. * gap, y, width, 20.),
            ),
            (
                CopyControl::Stop,
                Box2::at(right - 2. * width - gap, y, width, 20.),
            ),
            (CopyControl::Skip, Box2::at(right - width, y, width, 20.)),
        ]
    }

    pub fn hit_copy_conflict(&self, point: (f64, f64)) -> Option<CopyControl> {
        self.copy_conflict_buttons()
            .into_iter()
            .find_map(|(control, bounds)| bounds.contains(point).then_some(control))
    }

    fn quick_look_bounds(&self, content: Option<&PreviewContent>) -> Box2 {
        let (width, height): (f32, f32) = match content {
            Some(PreviewContent::Text(_)) => (590., 209.),
            Some(PreviewContent::Archive(_)) => (590., 240.),
            Some(PreviewContent::Metadata) => (430., 178.),
            Some(PreviewContent::Pdf { .. } | PreviewContent::Video { .. }) => (640., 360.),
            _ => (590., 240.),
        };
        let w = width.min(self.w as f32 - 28.);
        let h = height.min(self.h as f32 - 28.);
        Box2::at((self.w as f32 - w) / 2., (self.h as f32 - h) / 2., w, h)
    }
    fn quick_look_close(r: Box2) -> Box2 {
        Box2::at(r.x + 9., r.y + 6., 20., 20.)
    }
    fn quick_look_arrows(r: Box2) -> [(Hit, Box2); 2] {
        [
            (
                Hit::PreviewPrevious,
                Box2::at(r.x + r.w - 90., r.y + 6., 23., 21.),
            ),
            (
                Hit::PreviewNext,
                Box2::at(r.x + r.w - 33., r.y + 6., 23., 21.),
            ),
        ]
    }
    fn archive_button(r: Box2) -> Box2 {
        Box2::at(r.x + r.w - 103., r.y + 6., 92., 21.)
    }
    fn media_play(r: Box2) -> Box2 {
        Box2::at(r.x + r.w - 93., r.y + r.h - 25., 26., 21.)
    }
    fn media_mute(r:Box2)->Box2 {
        Box2::at(r.x+r.w-122.,r.y+r.h-25.,26.,21.)
    }
    fn media_timeline(r:Box2)->Box2 {
        Box2::at(r.x+14.,r.y+r.h-46.,(r.w-28.).max(1.),17.)
    }
    pub fn video_seek_at(&self,point:(f64,f64),content:Option<&PreviewContent>,dragging:bool)->Option<u16> {
        let Some(PreviewContent::Video{info,..})=content else{return None;};
        if info.duration_ms.is_none(){return None;}
        let track=Self::media_timeline(self.quick_look_bounds(content));
        if (!dragging && !track.contains(point)) || !point.0.is_finite() {return None;}
        let fraction=((point.0 as f32-track.x)/track.w).clamp(0.,1.);
        Some((fraction*1000.).round() as u16)
    }
    fn media_arrows(r: Box2) -> [(Hit, Box2); 2] {
        [
            (
                Hit::MediaPrevious,
                Box2::at(r.x + r.w - 64., r.y + r.h - 25., 26., 21.),
            ),
            (
                Hit::MediaNext,
                Box2::at(r.x + r.w - 35., r.y + r.h - 25., 26., 21.),
            ),
        ]
    }
    pub fn hit_quick_look(
        &self,
        point: (f64, f64),
        content: Option<&PreviewContent>,
    ) -> Option<Hit> {
        let r = self.quick_look_bounds(content);
        if matches!(content,Some(PreviewContent::Video{info,..}) if info.audio) && Self::media_mute(r).contains(point) {
            return Some(Hit::MediaMute);
        }
        if let Some(value)=self.video_seek_at(point,content,false) {
            return Some(Hit::MediaSeek(value));
        }
        if matches!(content, Some(PreviewContent::Video { .. }))
            && Self::media_play(r).contains(point)
        {
            return Some(Hit::MediaPlay);
        }
        if let Some((previous, next)) = media_availability(content) {
            for ((hit, b), enabled) in Self::media_arrows(r).into_iter().zip([previous, next]) {
                if b.contains(point) {
                    return enabled.then_some(hit);
                }
            }
        }
        if let Some((position, count)) = self.preview_position {
            for (i, (hit, bounds)) in Self::quick_look_arrows(r).into_iter().enumerate() {
                if bounds.contains(point)
                    && (if i == 0 {
                        position > 0
                    } else {
                        position + 1 < count
                    })
                {
                    return Some(hit);
                }
            }
        }
        if self.preview_position.is_none()
            && matches!(content, Some(PreviewContent::Archive(_)))
            && Self::archive_button(r).contains(point)
        {
            return Some(Hit::ArchiveExtract);
        }
        (!r.contains(point) || Self::quick_look_close(r).contains(point)).then_some(Hit::ClosePanel)
    }
    pub fn hit_overlay(
        &self,
        point: (f64, f64),
        more_open: bool,
        preview_open: bool,
    ) -> Option<Hit> {
        if preview_open {
            return if self.panel_close().contains(point) || !self.panel_bounds(true).contains(point)
            {
                Some(Hit::ClosePanel)
            } else {
                None
            };
        }
        if more_open {
            if self.toolbar_sort_open {
                return self.sort_menu_rows().into_iter().find_map(|(hit,r)| r.contains(point).then_some(hit))
                    .or_else(|| (!self.sort_menu_bounds().contains(point)).then_some(Hit::ClosePanel));
            }
            return self
                .menu_rows()
                .into_iter()
                .find_map(|(hit, r)| r.contains(point).then_some(hit))
                .or_else(|| {
                    (!self.panel_bounds(false).contains(point)).then_some(Hit::ClosePanel)
                });
        }
        self.hit(point)
    }

    /// Context menus for blank pixels are confined to the file body, not
    /// the sidebar, column headers, toolbar, footer, or window chrome.
    pub fn contains_contents(&self, (x, y): (f64, f64)) -> bool {
        let (left, right) = if self.style == ViewStyle::Column {
            (
                self.rail + self.left - 4.,
                self.rail + self.left + self.cell_w + 4.,
            )
        } else {
            (self.rail, if self.style == ViewStyle::Gallery { self.gallery_right() } else { self.w as f32 })
        };
        if !self.groups.is_empty(){
            let horizontal=self.style==ViewStyle::Gallery;
            let axis=(if horizontal{x as f32}else{y as f32})+self.scroll;
            if let Some(g)=self.groups.get(self.groups.partition_point(|g|g.boundary<=axis)){
                if self.group_header(g).contains((x,y)){return false;}
            }
        }
        (f64::from(left)..f64::from(right)).contains(&x)
            && (f64::from(self.body_visible_top())..f64::from(self.body_end)).contains(&y)
    }

    pub fn hit(&self, point: (f64, f64)) -> Option<Hit> {
        let (x, y) = point;
        if !(0. ..self.w as f64).contains(&x) || !(0. ..self.h as f64).contains(&y) {
            return None;
        }
        for (hit, rect) in self
            .controls()
            .into_iter()
            .chain(self.extra_mode_controls())
            .chain(self.extra_action_controls())
        {
            if rect.w > 0. && rect.contains(point) {
                return Some(hit);
            }
        }
        if let Some(button) = self.new_tab_button() {
            if button.contains(point) { return Some(Hit::NewTab); }
            for (idx, rect, close) in self.tab_slots() {
                if close.contains(point) { return Some(Hit::CloseTab(self.tabs[idx].0)); }
                if rect.contains(point) { return Some(Hit::Tab(self.tabs[idx].0)); }
            }
            if x >= self.rail as f64 && y >= HEADER_HEIGHT as f64 && y < self.content_top() as f64 {
                return None;
            }
        }
        if y < HEADER_HEIGHT as f64 {
            return chrome_hit(point).map(Hit::Chrome);
        }
        if !self.storage_busy {
            if let Some((hit, _)) = self.storage_buttons().into_iter().find(|(_, rect)| rect.contains(point)) {
                return Some(hit);
            }
        }
        if x < (self.rail as f64) {
            if self.extended_sidebar()&&!self.sidebar_contains(point){return None;}
            if self.sidebar_interactive{
                if let Some((section,_,_))=self.section_headers().into_iter().find(|(_,_,r)|r.contains(point)){
                    return Some(Hit::SidebarSection(section));
                }
            }
            if let Some((hit,_))=self.favorite_slots().into_iter().chain(self.section_slots()).find(|(_,rect)|rect.contains(point)){return Some(hit);}
            return SIDES.into_iter().enumerate()
                .filter(|(_,side)| match side{
                    Sidebar::Locations=>self.storage_enabled&&!self.collapsed(SidebarSection::Locations),
                    Sidebar::Trash=>!self.collapsed(SidebarSection::Locations),
                    _=>!self.collapsed(SidebarSection::Favorites),
                })
                .find_map(|(i,side)|self.sidebar_clip(self.side(i)).filter(|r|r.contains(point)).map(|_|Hit::Sidebar(side)));
        }
        if let Some((key, _, _)) = self
            .headers()
            .into_iter()
            .find(|(_, _, rect)| rect.contains(point))
        {
            return Some(Hit::Sort(key));
        }
        if self.style == ViewStyle::Column {
            for (col, ancestor) in self.ancestors.iter().enumerate() {
                if let Some((row, _)) = self.ancestor_rows(col).find(|(_, r)| r.contains(point)) {
                    return Some(Hit::Ancestor(ancestor.depth, ancestor.row_offset + row));
                }
            }
        }
        if y < self.body_visible_top() as f64 || y >= self.body_end as f64 {
            return None;
        }
        if !self.groups.is_empty(){return self.grouped_hit(point);}
        if self.style == ViewStyle::Gallery {
            let i = ((x as f32 + self.scroll - self.rail - self.left)
                / (self.cell_w + self.col_gap))
                .floor();
            if i < 0. || (i as usize) >= self.total {
                return None;
            }
            let tile = self.entry(i as usize);
            return (tile.x >= self.rail
                && tile.x + tile.w <= self.gallery_right()
                && tile.contains(point))
            .then_some(Hit::Entry(i as usize));
        }
        let row = ((y as f32 + self.scroll - self.body_y) / (self.row_h + self.gap)).floor();
        let col = ((x as f32 - self.rail - self.left) / (self.cell_w + self.col_gap)).floor();
        if row < 0. || col < 0. || col >= self.columns as f32 {
            return None;
        }
        let i = (row as usize)
            .saturating_mul(self.columns)
            .saturating_add(col as usize);
        (i < self.total && self.entry(i).contains(point)).then_some(Hit::Entry(i))
    }
}

#[derive(Default)]
pub struct GlassCache {
    quick_look: QuickLookBackdrop,
    toolbar_menu: crate::context_menu::ContextBackdrop,
    key: Option<u64>,
    rgb: Vec<u8>,
    strips: [Vec<u8>; 2],
}

fn color(dark: bool, light: u32, night: u32) -> Ink {
    rgb(if dark { night } else { light })
}
fn mix(a: Ink, b: Ink, t: f32) -> Ink {
    std::array::from_fn(|i| (a[i] as f32 * (1. - t) + b[i] as f32 * t).round() as u8)
}
pub(crate) fn clip_text(p: &Painter<'_>, name: &str, size: f32, width: f32, bold: bool) -> String {
    if width < 8. {
        return String::new();
    }
    if p.measure(name, size, bold) <= width {
        return name.to_owned();
    }
    let mut end = name.len();
    while end > 0 {
        end = name[..end].char_indices().next_back().map_or(0, |(i, _)| i);
        let candidate = format!("{}…", &name[..end]);
        if p.measure(&candidate, size, bold) <= width {
            return candidate;
        }
    }
    "…".to_owned()
}
fn sidebar_label(side: Sidebar) -> &'static str {
    match side {
        Sidebar::Home => "Домой",
        Sidebar::Desktop => "Рабочий стол",
        Sidebar::Documents => "Документы",
        Sidebar::Downloads => "Загрузки",
        Sidebar::Locations => "Компьютер",
        Sidebar::Trash => "Корзина",
    }
}
fn chrome_icon(p: &mut Painter<'_>, side: Sidebar, x: f32, y: f32, scale: u32, ink: Ink) {
    use tiny_skia::{Color, LineCap, LineJoin, Paint, PathBuilder, Stroke, Transform};
    let mut b = PathBuilder::new();
    match side {
        Sidebar::Home => {
            b.move_to(-5., 0.);
            b.line_to(0., -4.7);
            b.line_to(5., 0.);
            b.move_to(-3.7, -0.3);
            b.line_to(-3.7, 3.7);
            b.line_to(3.7, 3.7);
            b.line_to(3.7, -0.3);
        }
        Sidebar::Desktop => {
            b.move_to(-4.7, -3.6);
            b.line_to(4.7, -3.6);
            b.line_to(4.7, 2.1);
            b.line_to(-4.7, 2.1);
            b.close();
            b.move_to(0., 2.2);
            b.line_to(0., 4.);
            b.move_to(-2., 4.);
            b.line_to(2., 4.);
        }
        Sidebar::Documents => {
            b.move_to(-3.8, -4.4);
            b.line_to(1., -4.4);
            b.line_to(3.8, -1.6);
            b.line_to(3.8, 4.4);
            b.line_to(-3.8, 4.4);
            b.close();
            b.move_to(-1.8, 0.);
            b.line_to(2., 0.);
            b.move_to(-1.8, 2.2);
            b.line_to(2., 2.2);
        }
        Sidebar::Downloads => {
            b.move_to(0., -4.8);
            b.line_to(0., 1.4);
            b.move_to(-2.5, -1.);
            b.line_to(0., 1.7);
            b.line_to(2.5, -1.);
            b.move_to(-4.5, 2.);
            b.line_to(-4.5, 4.2);
            b.line_to(4.5, 4.2);
            b.line_to(4.5, 2.);
        }
        Sidebar::Locations => {
            // Drive silhouette with a small activity light.
            b.move_to(-4.8, 0.); b.line_to(-3.4, -4.); b.line_to(3.4, -4.);
            b.line_to(4.8, 0.); b.line_to(4.8, 3.3); b.line_to(-4.8, 3.3); b.close();
            b.move_to(-4.8, 0.); b.line_to(4.8, 0.);
            b.move_to(2.4, 1.8); b.line_to(3.2, 1.8);
        }
        Sidebar::Trash => {
            // Native vector of the V41 trash outline, normalized to sidebar size.
            b.move_to(-4.5, -3.);
            b.line_to(4.5, -3.);
            b.move_to(-2., -3.);
            b.line_to(-2., -4.5);
            b.line_to(2., -4.5);
            b.line_to(2., -3.);
            b.move_to(-3., -3.);
            b.line_to(-2.5, 4.5);
            b.line_to(2.5, 4.5);
            b.line_to(3., -3.);
            b.move_to(-1., -1.);
            b.line_to(-1., 2.5);
            b.move_to(1., -1.);
            b.line_to(1., 2.5);
        }
    }
    if let Some(path) = b.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(ink[0], ink[1], ink[2], 255));
        let tf = Transform::from_row(
            scale as f32,
            0.,
            0.,
            scale as f32,
            x * scale as f32,
            y * scale as f32,
        );
        p.pixmap_mut().stroke_path(
            &path,
            &paint,
            &Stroke {
                width: 1.25,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            },
            tf,
            None,
        );
    }
}

fn palette_text(dark: bool) -> Ink {
    color(dark, 0x5c6370, 0xbec5d1)
}
fn char_floor(s: &str, offset: usize) -> usize {
    let mut i = offset.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

#[derive(Clone, Copy)]
struct InlineSlot {
    area: Box2,
    baseline: f32,
    fs: f32,
    grid: bool,
}
impl InlineSlot {
    fn pane(self) -> Box2 {
        self.area.inset(if self.grid { 2.5 } else { 1.65 })
    }
}
fn grid_icon_size(l: &Layout) -> (f32, f32) {
    if l.w <= 430 {
        (48., 42.)
    } else if l.w <= 700 {
        (53., 44.)
    } else if l.w >= 900 {
        (90., 77.)
    } else {
        (82., 70.)
    }
}
fn inline_slot(l: &Layout, r: Box2, text: &str, p: &Painter<'_>) -> InlineSlot {
    if l.style == ViewStyle::Grid {
        let (_, h) = grid_icon_size(l);
        let fs = if l.w <= 430 { 10.3 } else { 11.5 };
        let min_x = l.rail + 4.;
        let max_x = (l.w as f32 - 6.).max(min_x);
        // In Finder a grid editor is sized to the label and can exceed the
        // icon tile; keep a normal full name visible without crossing the pane.
        let max_width = (r.w * 1.55).max(132.).min(max_x - min_x);
        let width = (p.measure(text, fs, false) + 12.).max(32.).min(max_width);
        let x = (r.x + (r.w - width) * 0.5).clamp(min_x, max_x - width);
        let baseline = r.y + h + fs + 7.;
        InlineSlot {
            area: Box2::at(x, baseline - fs - 3.5, width, fs + 9.),
            baseline,
            fs,
            grid: true,
        }
    } else if l.style == ViewStyle::Gallery {
        InlineSlot {
            area: Box2::at(r.x + 2., r.y + 51., (r.w - 4.).max(1.), 20.),
            baseline: r.y + 65.,
            fs: 11.,
            grid: false,
        }
    } else {
        let available = if l.style == ViewStyle::Column {
            (r.w - 46.).max(1.)
        } else {
            (list_columns(l, r)[1] - r.x - 35.).max(1.)
        };
        let width = (p.measure(text, 12., false) + 9.).max(32.).min(available);
        InlineSlot {
            area: Box2::at(r.x + 30., r.y + 2.5, width, 20.),
            baseline: r.y + 16.5,
            fs: 12.,
            grid: false,
        }
    }
}
struct InlineVisibleText {
    anchor: usize,
    caret: usize,
    x: f32,
    right: f32,
    from: usize,
    until: usize,
}
impl InlineVisibleText {
    fn ink_x(&self, p: &Painter<'_>, text: &str, fs: f32, offset: usize) -> f32 {
        self.x + p.measure(&text[self.from..offset], fs, false)
    }
}
fn inline_visible_text(
    p: &Painter<'_>,
    state: InlineEditView<'_>,
    slot: InlineSlot,
) -> InlineVisibleText {
    let pane = slot.pane();
    let fs = slot.fs;
    let text = state.text;
    let anchor = char_floor(text, state.selection.0);
    let caret = char_floor(text, state.selection.1);
    let x = pane.x + 1.5;
    let right = pane.x + pane.w - 1.5;
    let available = (right - x - 1.).max(1.);
    // Scroll the text within the field rather than allowing long file names
    // to cover other rows/tiles. Keep a UTF-8 caret boundary in view.
    let mut from = 0;
    if p.measure(&text[..caret], fs, false) > available {
        from = caret;
        for (i, _) in text[..caret].char_indices().rev() {
            if p.measure(&text[i..caret], fs, false) > available {
                break;
            }
            from = i;
        }
    }
    let mut until = from;
    for (i, ch) in text[from..].char_indices() {
        let next = from + i + ch.len_utf8();
        if p.measure(&text[from..next], fs, false) > available {
            break;
        }
        until = next;
    }
    InlineVisibleText {
        anchor,
        caret,
        x,
        right,
        from,
        until,
    }
}

fn paint_inline_editor(
    p: &mut Painter<'_>,
    state: InlineEditView<'_>,
    slot: InlineSlot,
    dark: bool,
) {
    if slot.area.w < 9. {
        return;
    }
    // Inline regular field. Dark is an adaptation of the native Files palette,
    // as no original dark Finder editor raster has been verified.
    let (baseline, fs) = (slot.baseline, slot.fs);
    let radius = if slot.grid { 4. } else { 1.5 };
    p.fill(slot.area, radius, color(dark, 0x8cacfa, 0x5288df));
    let pane = slot.pane();
    p.fill(pane, (radius - 1.).max(0.), color(dark, 0xffffff, 0x24262e));
    let text = state.text;
    let visible = inline_visible_text(p, state, slot);
    let InlineVisibleText {
        anchor,
        caret,
        x,
        right,
        from,
        until,
    } = visible;
    let geometry = |p: &Painter<'_>, i| visible.ink_x(p, text, fs, i);
    let start = anchor.min(caret).clamp(from, until);
    let end = anchor.max(caret).clamp(from, until);
    if start != end {
        let left = geometry(p, start);
        let edge = geometry(p, end).min(right);
        p.fill(
            Box2::at(left, pane.y + 0.15, edge - left, pane.h - 0.3),
            0.,
            color(dark, 0xadcefa, 0x3e619c),
        );
    }
    p.text(
        &text[from..until],
        x,
        baseline,
        fs,
        false,
        color(dark, 0x16191e, 0xf3f3f6),
    );
    if anchor == caret {
        let leading = geometry(p, caret.clamp(from, until)).min(right - 1.);
        p.fill(
            Box2::at(leading, pane.y + 1., 1., pane.h - 2.),
            0.,
            color(dark, 0x166cde, 0x88baff),
        );
    }
}

fn draw_preview_art(
    p: &mut Painter<'_>,
    entry: &EntryView<'_>,
    area: Box2,
    scale: u32,
    dark: bool,
) {
    use tiny_skia::{FilterQuality, PixmapPaint, Transform};
    if let Some(image) = entry.thumbnail {
        let ratio = (area.w * scale as f32 / image.width() as f32)
            .min(area.h * scale as f32 / image.height() as f32)
            .min(2.);
        let (w, h) = (
            image.width() as f32 * ratio / scale as f32,
            image.height() as f32 * ratio / scale as f32,
        );
        let x = area.x + (area.w - w) * 0.5;
        let y = area.y + (area.h - h) * 0.5;
        p.pixmap_mut().draw_pixmap(
            0,
            0,
            image.as_ref(),
            &PixmapPaint {
                quality: FilterQuality::Bilinear,
                ..Default::default()
            },
            Transform::from_row(ratio, 0., 0., ratio, x * scale as f32, y * scale as f32),
            None,
        );
    } else {
        let h = area.h.min(78.).max(1.);
        let w = area.w.min(86.).max(1.);
        icons::file(
            p,
            Box2::at(
                area.x + (area.w - w) * 0.5,
                area.y + (area.h - h) * 0.5,
                w,
                h,
            ),
            entry.artwork,
            scale,
            dark,
        );
    }
}

fn paint_group_headers(p:&mut Painter<'_>,l:&Layout,pal:ChromePalette) {
    if l.groups.is_empty(){return;}
    let horizontal=l.style==ViewStyle::Gallery;
    let lower=if horizontal{l.rail}else{0.};
    let upper=if horizontal{l.gallery_right()}else{l.body_end};
    let start=l.groups.partition_point(|g|g.boundary<=lower+l.scroll);
    for g in l.groups.iter().skip(start).take_while(|g|g.header-l.scroll<upper) {
        let mut r=l.group_header(g);
        if horizontal{
            let end=(r.x+r.w).min(l.gallery_right());
            r.x=r.x.max(l.rail+3.);
            r.w=end-r.x;
        }
        if r.w<=12.||r.h<12.||r.y+r.h<=0.||r.y>=l.body_end{continue;}
        if l.style==ViewStyle::Column && r.y<l.body_visible_top(){continue;}
        let fs=if horizontal||l.style==ViewStyle::Column{11.}else{12.};
        let label=clip_text(p,&g.label,fs,(r.w-15.).max(1.),true);
        p.text(&label,r.x+6.,r.y+r.h*0.5+fs*0.35,fs,true,pal.ink);
        if !horizontal {
            let x=r.x+5.;
            p.fill(Box2::at(x,r.y+r.h-2.,(r.w-10.).max(0.),1.),0.,pal.rail_edge);
        } else {
            p.fill(Box2::at(r.x,r.y+3.,1.,(r.h-6.).max(1.)),0.,pal.rail_edge);
        }
    }
}

fn paint_gallery(
    p: &mut Painter<'_>,
    l: &Layout,
    s: &ViewState<'_>,
    pal: ChromePalette,
    scale: u32,
) {
    let stage = l.gallery_stage();
    let active = l.current.and_then(|i| s.entries.get(i));
    if let Some(e) = active {
        draw_preview_art(p, e, stage, scale, s.dark);
        if l.gallery_info().is_none() {
            let name = clip_text(p, e.name, 13., stage.w - 8., true);
            p.center(
                &name, stage.x + stage.w / 2., l.body_y - l.group_band() - 17., 13., true, pal.ink,
            );
            let info = format!("{} · {}", e.artwork.label(), e.size);
            let info = clip_text(p, &info, 10.5, stage.w - 8., false);
            p.center(
                &info, stage.x + stage.w / 2., l.body_y - l.group_band() - 4., 10.5, false, pal.muted,
            );
        }
    } else {
        p.center(
            if s.entries.is_empty() {
                l.collection_status.as_deref().unwrap_or("Папка пуста")
            } else {
                "Выберите объект"
            },
            stage.x + stage.w / 2.,
            stage.y + stage.h / 2.,
            12.,
            false,
            pal.muted,
        );
    }
    p.fill(
        Box2::at(l.rail, l.body_y - l.group_band() - 1., l.gallery_right() - l.rail, 1.),
        0.,
        pal.rail_edge,
    );
    let first = (l.scroll / (l.cell_w + l.col_gap)).floor().max(0.) as usize;
    let count = ((l.gallery_right() - l.rail) / (l.cell_w + l.col_gap)).ceil() as usize + 2;
    let visible=if l.groups.is_empty(){first..(first+count).min(s.entries.len())}
        else{l.grouped_entries_in_view()};
    paint_group_headers(p,l,pal);
    for i in visible {
        let r = l.entry(i);
        // Don't paint across the sidebar or outside the window.
        if r.x < l.rail || r.x + r.w > l.gallery_right() {
            continue;
        }
        let e = &s.entries[i];
        let selected = s.selected == Some(i) || s.multi_selection.binary_search(&i).is_ok();
        if selected {
            p.fill(r, 7., color(s.dark, 0xe1ebf7, 0x3b4b62));
        }
        draw_preview_art(
            p,
            e,
            Box2::at(r.x + 12., r.y + 4., r.w - 24., 45.),
            scale,
            s.dark,
        );
        if s.inline_edit.is_some_and(|edit| edit.visible_index == i) {
            continue;
        }
        let name = clip_text(p, e.name, 11., r.w - 6., false);
        p.center(&name, r.x + r.w / 2., r.y + 65., 11., selected, pal.ink);
    }
    if let Some(edit) = s.inline_edit {
        let r = l.entry(edit.visible_index);
        if r.x >= l.rail && r.x + r.w <= l.gallery_right() {
            let slot = inline_slot(l, r, edit.text, p);
            paint_inline_editor(p, edit, slot, s.dark);
        }
    }
    if let Some(info) = l.gallery_info() {
        paint_gallery_info(p, info, active, pal, scale, s.dark);
    }
}

/// The side pane only uses metadata already furnished by the Files model.
/// In particular we never report a thumbnail's scaled dimensions as an
/// original file's dimensions, or fabricate creation dates/tags.
fn paint_gallery_info(
    p: &mut Painter<'_>,
    area: Box2,
    active: Option<&EntryView<'_>>,
    pal: ChromePalette,
    scale: u32,
    dark: bool,
) {
    p.fill(area, 0., color(dark, 0xf0f0f1, 0x292b30));
    p.fill(Box2::at(area.x, area.y, 1., area.h), 0., pal.rail_edge);
    let x = area.x + 10.;
    let width = (area.w - 20.).max(1.);
    if let Some(entry) = active {
        let icon = Box2::at(x, area.y + 11., 34., 34.);
        draw_preview_art(p, entry, icon, scale, dark);
        let label = clip_text(p, entry.name, 12., width - 42., true);
        p.text(&label, x + 42., area.y + 22., 12., true, pal.ink);
        let subtitle = clip_text(p, entry.artwork.label(), 10.5, width - 42., false);
        p.text(&subtitle, x + 42., area.y + 38., 10.5, false, pal.muted);
        p.fill(Box2::at(x, area.y + 52., width, 1.), 0., pal.rail_edge);
        p.text("Сведения", x, area.y + 68., 11.5, true, pal.ink);
        let fields = [
            ("Имя", entry.name),
            ("Размер", entry.size),
            ("Дата изменения", entry.modified),
        ];
        for (i, (label, value)) in fields.into_iter().enumerate() {
            let y = area.y + 88. + i as f32 * 38.;
            if y + 16. > area.y + area.h - 6. { break; }
            p.text(label, x, y, 10.5, false, pal.muted);
            let value = clip_text(p, if value.is_empty() { "—" } else { value }, 11., width, false);
            p.text(&value, x, y + 16., 11., false, pal.ink);
        }
    } else {
        p.text("Сведения", x, area.y + 21., 11.5, true, pal.ink);
        let label = clip_text(p, "Нет выбранного объекта", 11., width, false);
        p.text(&label, x, area.y + 42., 11., false, pal.muted);
    }
}

fn paint_columns(
    p: &mut Painter<'_>,
    l: &Layout,
    s: &ViewState<'_>,
    pal: ChromePalette,
    scale: u32,
) {
    for (col, a) in l.ancestors.iter().enumerate() {
        let x = l.rail + col as f32 * l.column_width;
        let title = clip_text(p, &a.title, 11., l.column_width - 16., true);
        p.text(&title, x + 8., 73. + l.tab_height, 11., true, pal.muted);
        p.fill(
            Box2::at(
                x + l.column_width - 1.,
                l.content_top(),
                1.,
                (l.body_end - l.content_top()).max(0.),
            ),
            0.,
            pal.rail_edge,
        );
        for (i, r) in l.ancestor_rows(col) {
            let row = &a.rows[i];
            let selected = row.key == a.active;
            if selected {
                p.fill(r, 5., color(s.dark, 0xe3e4e7, 0x484a50));
            } else if s.hover == Some(Hit::Ancestor(a.depth, a.row_offset + i)) {
                p.fill(r, 5., color(s.dark, 0xecf0f5, 0x30323a));
            }
            let art = EntryArtwork::legacy(&row.name, row.folder);
            icons::file(
                p,
                Box2::at(r.x + 5., r.y + 4., 19., 17.),
                art,
                scale,
                s.dark,
            );
            let label = clip_text(p, &row.name, 12., (r.w - 42.).max(1.), false);
            p.text(&label, r.x + 29., r.y + 17., 12., false, pal.ink);
            if row.folder {
                p.text("›", r.x + r.w - 10., r.y + 17., 13., true, pal.muted);
            }
        }
    }
    let x = l.rail + l.left;
    let title = clip_text(p, s.title, 11., l.cell_w - 12., true);
    p.text(&title, x + 4., 73. + l.tab_height, 11., true, pal.muted);
    if let Some(r) = l.preview_box {
        p.fill(Box2::at(r.x - 1., r.y, 1., r.h), 0., pal.rail_edge);
        if let Some(e) = l.current.and_then(|i| s.entries.get(i)) {
            let area = Box2::at(
                r.x + 9.,
                r.y + 12.,
                (r.w - 18.).max(1.),
                (r.h - 95.).max(1.),
            );
            draw_preview_art(p, e, area, scale, s.dark);
            let name = clip_text(p, e.name, 12., r.w - 18., true);
            p.center(&name, r.x + r.w / 2., r.y + r.h - 63., 12., true, pal.ink);
            for (i, text) in [e.artwork.label(), e.size, e.modified]
                .into_iter()
                .enumerate()
            {
                let label = clip_text(p, text, 11., r.w - 18., false);
                p.center(
                    &label,
                    r.x + r.w / 2.,
                    r.y + r.h - 44. + i as f32 * 15.,
                    11.,
                    false,
                    pal.muted,
                );
            }
        } else {
            p.center(
                "Выберите объект",
                r.x + r.w / 2.,
                r.y + r.h / 2.,
                11.,
                false,
                pal.muted,
            );
        }
    }
}

fn paint_content(
    p: &mut Painter<'_>,
    l: &Layout,
    s: &ViewState<'_>,
    pal: ChromePalette,
    scale: u32,
) {
    if l.storage_unavailable {
        let center = l.rail + (l.w as f32 - l.rail) * 0.5;
        let y = l.body_visible_top() + 40.;
        p.center("Том или папка недоступны", center, y, 13., true, pal.ink);
        let hint = clip_text(p, "Вернитесь к компьютеру или нажмите F5",
            11., l.w as f32 - l.rail - 16., false);
        p.center(&hint, center, y + 22., 11., false, pal.muted);
        return;
    }
    if l.style == ViewStyle::Gallery {
        paint_gallery(p, l, s, pal, scale);
        return;
    }
    if l.style == ViewStyle::Column {
        paint_columns(p, l, s, pal, scale);
    }
    if s.entries.is_empty() {
        if s.location == Sidebar::Trash {
            let text = if s.open_status.is_some_and(|status| status.warn) {
                "Нет доступных записей"
            } else {
                "В этой папке пусто"
            };
            p.text(
                text,
                l.rail + 17.,
                115. + l.tab_height,
                14.,
                false,
                color(s.dark, 0x666970, 0xb1b1ba),
            );
        } else {
            p.center(
                l.collection_status.as_deref().unwrap_or("Папка пуста"),
                if l.style == ViewStyle::Column {
                    l.rail + l.left + l.cell_w / 2.
                } else {
                    l.rail + (l.w as f32 - l.rail) / 2.
                },
                l.body_visible_top() + 42.,
                12.,
                false,
                pal.muted,
            );
        }
        return;
    }
    let row_pitch = l.row_h + l.gap;
    let first = ((l.scroll - l.body_y) / row_pitch).floor().max(0.) as usize;
    let last = ((l.scroll + l.body_end - l.body_y) / row_pitch)
        .ceil()
        .max(0.) as usize
        + 1;
    let range=if l.groups.is_empty(){
        first.saturating_mul(l.columns).min(s.entries.len())..last.saturating_mul(l.columns).min(s.entries.len())
    }else{l.grouped_entries_in_view()};
    let from=range.start;
    let until=range.end.min(s.entries.len());
    paint_group_headers(p,l,pal);
    for i in from..until {
        let e = &s.entries[i];
        let r = l.entry(i);
        let edit = s.inline_edit.filter(|edit| edit.visible_index == i);
        let tag_count=l.tags.binary_search_by_key(&i,|(index,_)|*index).ok()
            .map_or(0,|at|l.tags[at].1.len().min(7));
        let tag_space=if tag_count>0 {tag_count as f32*7.+4.}else{0.};
        let selected =
            s.selected == Some(i) || s.multi_selection.binary_search(&i).is_ok() || edit.is_some();
        let hovered = s.hover == Some(Hit::Entry(i));
        let highlight = color(s.dark, 0x075bc6, 0x2b69c7);
        let select_bg = if s.focused {
            highlight
        } else {
            color(s.dark, 0xe3e4e7, 0x484a50)
        };
        let ink = if selected && s.focused {
            rgb(0xffffff)
        } else {
            pal.ink
        };
        if l.style == ViewStyle::Grid {
            let (w, h) = grid_icon_size(l);
            let cx = r.x + r.w * 0.5;
            if selected {
                p.fill(
                    Box2::at(cx - (w + 9.) * 0.5, r.y + 3., w + 9., h + 1.),
                    9.,
                    if edit.is_some() {
                        color(s.dark, 0xe0e0e2, 0x45474f)
                    } else {
                        color(s.dark, 0xe1ebf7, 0x3b4b62)
                    },
                )
            }
            let icon_box = l.grid_icon_box(i);
            if !e
                .thumbnail
                .is_some_and(|image| icons::thumbnail(p, icon_box, image, scale))
            {
                icons::file(p, icon_box, e.artwork, scale, s.dark);
            }
            let fs = if l.w <= 430 { 10.3 } else { 11.5 };
            if edit.is_some() {
                continue;
            }
            let text = clip_text(p, e.name, fs, r.w - 10., false);
            if selected {
                let label = p.measure(&text, fs, false) + 8.;
                p.fill(
                    Box2::at(cx - label * 0.5, r.y + h + 7., label, fs + 5.),
                    4.,
                    select_bg,
                );
            }
            p.center(&text, cx, r.y + h + fs + 7., fs, false, ink);
        } else {
            if selected || hovered || i % 2 == 1 {
                let bg = if selected {
                    select_bg
                } else if hovered {
                    color(s.dark, 0xecf0f5, 0x30323a)
                } else {
                    color(s.dark, 0xf3f4f6, 0x25262b)
                };
                p.fill(r, 5., bg);
            }
            icons::file(
                p,
                Box2::at(r.x + 8., r.y + 4., 19., 17.),
                e.artwork,
                scale,
                s.dark,
            );
            if l.style == ViewStyle::Column {
                if edit.is_none() {
                    let name = clip_text(p, e.name, 12., (r.w - 46. - tag_space).max(1.), false);
                    p.text(&name, r.x + 33., r.y + 16.5, 12., false, ink);
                }
                if e.artwork.label() == "Папка" {
                    p.text("›", r.x + r.w - 10., r.y + 17., 13., true, ink);
                }
                continue;
            }
            let columns = list_columns(l, r);
            if edit.is_none() {
                let name = clip_text(p, e.name, 12., (columns[1] - r.x - 36. - tag_space).max(14.), false);
                p.text(&name, r.x + 33., r.y + 16.5, 12., false, ink);
            }
            let second = if selected && s.focused {
                ink
            } else {
                palette_text(s.dark)
            };
            if l.w > 560 {
                let modified = clip_text(
                    p,
                    e.modified,
                    11.5,
                    (columns[2] - columns[1] - 11.).max(10.),
                    false,
                );
                p.text(&modified, columns[1] + 9., r.y + 16.5, 11.5, false, second);
            }
            if l.w > 700 {
                let kind = clip_text(p, e.artwork.label(), 11.5,
                    (columns[3] - columns[2] - 11.).max(10.), false);
                p.text(&kind, columns[2] + 9., r.y + 16.5, 11.5, false, second);
            }
            let text = clip_text(
                p,
                e.size,
                11.5,
                (r.x + r.w - columns[3] - 13.).max(10.),
                false,
            );
            p.text(
                &text,
                r.x + r.w - 9. - p.measure(&text, 11.5, false),
                r.y + 16.5,
                11.5,
                false,
                second,
            );
        }
    }
    if let Some(edit) = s
        .inline_edit
        .filter(|edit| (from..until).contains(&edit.visible_index))
    {
        let slot = inline_slot(l, l.entry(edit.visible_index), edit.text, p);
        paint_inline_editor(p, edit, slot, s.dark);
    }
    if l.style==ViewStyle::Column&&!l.groups.is_empty(){
        let x=l.rail+l.left-4.;
        let h=(l.body_visible_top()-l.content_top()).max(0.);
        p.fill(Box2::at(x,l.content_top(),l.cell_w+8.,h),0.,pal.surface);
        let title=clip_text(p,s.title,11.,l.cell_w-12.,true);
        p.text(&title,x+8.,73.+l.tab_height,11.,true,pal.muted);
        p.fill(Box2::at(x,l.body_visible_top()-1.,l.cell_w+8.,1.),0.,pal.rail_edge);
    }
}
fn list_columns(l: &Layout, r: Box2) -> [f32; 4] {
    if l.w <= 560 {
        [r.x, r.x + r.w * 0.74, r.x + r.w * 0.74, r.x + r.w * 0.74]
    } else if l.w <= 700 {
        [r.x, r.x + r.w * 0.54, r.x + r.w * 0.83, r.x + r.w * 0.83]
    } else {
        [r.x, r.x + r.w * 0.44, r.x + r.w * 0.69, r.x + r.w * 0.86]
    }
}

pub(crate) fn blur_pass(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize, vertical: bool) {
    let (lines, n, stride) = if vertical { (w, h, w) } else { (h, w, 1) };
    let denom = (2 * r + 1) as u32;
    for line in 0..lines {
        let start = if vertical { line } else { line * w };
        let mut sum = [0u32; 3];
        for i in 0..=2 * r {
            let x = i.saturating_sub(r).min(n - 1);
            let at = (start + x * stride) * 3;
            for c in 0..3 {
                sum[c] += u32::from(src[at + c]);
            }
        }
        for x in 0..n {
            let out = (start + x * stride) * 3;
            let old = (start + x.saturating_sub(r) * stride) * 3;
            let add = (start + (x + r + 1).min(n - 1) * stride) * 3;
            for c in 0..3 {
                dst[out + c] = ((sum[c] + denom / 2) / denom) as u8;
                sum[c] = sum[c] + u32::from(src[add + c]) - u32::from(src[old + c]);
            }
        }
    }
}
fn coat(y: f32, dark: bool) -> (Ink, f32) {
    let t = (y / 53.).clamp(0., 1.);
    let (a, b, c, p, q) = if dark {
        (0x292a2e, 0x25262a, 0x222327, 0.85, 0.82)
    } else {
        (0xfdfdfd, 0xfbfbfb, 0xfafafa, 0.88, 0.8)
    };
    if t <= 0.5 {
        (mix(rgb(a), rgb(b), 2. * t), p + (0.65 - p) * t * 2.)
    } else {
        (
            mix(rgb(b), rgb(c), 2. * t - 1.),
            0.65 + (q - 0.65) * (2. * t - 1.),
        )
    }
}
/// V41 content lies beneath the toolbar even at rest. Its quiet seed is
/// a pane-local gradient, plus the distinct 28px sticky-list surface.
fn pane_seed(y: f32, style: ViewStyle, dark: bool) -> Ink {
    let top = rgb(if dark { 0x292a2e } else { 0xfdfdfd });
    let surface = rgb(if dark { 0x1d1d21 } else { 0xfafafa });
    let join = if style == ViewStyle::List && dark {
        rgb(0x222327)
    } else {
        surface
    };
    if y < HEADER_HEIGHT {
        mix(top, join, (y / HEADER_HEIGHT).clamp(0., 1.))
    } else if style == ViewStyle::List && y < HEADER_HEIGHT + 29. {
        mix(join, surface, (y - HEADER_HEIGHT - 28.).clamp(0., 1.))
    } else {
        surface
    }
}

fn seed_toolbar_backdrop(p: &mut Painter<'_>, l: &Layout, scale: u32, dark: bool) {
    let pix = p.pixmap_mut();
    let w = pix.width() as usize;
    let x = ((l.rail * scale as f32).round() as usize).min(w);
    let h = ((HEADER_HEIGHT + if l.style == ViewStyle::List { 29. } else { 0. }).min(l.body_end)
        * scale as f32) as usize;
    for (y, row) in pix.data_mut().chunks_exact_mut(w * 4).take(h).enumerate() {
        let [r, g, b] = pane_seed((y as f32 + 0.5) / scale as f32, l.style, dark);
        for q in row[x * 4..].chunks_exact_mut(4) {
            q.copy_from_slice(&[r, g, b, 255]);
        }
    }
}

fn toolbar_seed_profile(height: usize, scale: u32, style: ViewStyle, dark: bool) -> Vec<u8> {
    let mut a = Vec::with_capacity(height * 3);
    for y in 0..height {
        a.extend(pane_seed((y as f32 + 0.5) / scale as f32, style, dark));
    }
    let mut b = vec![0; a.len()];
    for radius in [12, 12, 13] {
        blur_pass(&a, &mut b, 1, height, radius * scale as usize, true);
        std::mem::swap(&mut a, &mut b);
    }
    a
}

fn toolbar_saturation(rgb: Ink) -> Ink {
    // The final V41 specificity yields .88 in both active and inactive.
    let y = 0.213 * f32::from(rgb[0]) + 0.715 * f32::from(rgb[1]) + 0.072 * f32::from(rgb[2]);
    rgb.map(|c| (y + (f32::from(c) - y) * 0.88).round() as u8)
}

struct ToolbarOpticalRow {
    tint: Ink,
    opacity: f32,
    join: f32,
    gain: f32,
}

impl ToolbarOpticalRow {
    fn new(y: f32, dark: bool, style: ViewStyle) -> Self {
        let (tint, opacity) = coat(y, dark);
        // Compare matched V41 grid and list at equal scroll. Calibrate only
        // the lower response to moving content, not the whole toolbar tint.
        let target = match (style, dark) {
            (ViewStyle::List, _) => 1.68,
            (ViewStyle::Grid, true) => 0.75,
            _ => 1.,
        };
        let t = ((y - 31.) / 18.).clamp(0., 1.);
        let gain = 1. + (target - 1.) * t * t * (3. - 2. * t);
        // V41's last CSS raster row is a subtle optical join, not a broad
        // separator. Render the measured rise in the final one logical px.
        let join = if y >= HEADER_HEIGHT - 1. {
            if dark { 0.025 } else { 0.6 }
        } else {
            0.
        };
        Self {
            tint,
            opacity,
            join,
            gain,
        }
    }

    fn coat(&self, background: Ink) -> Ink {
        let rgb = mix(background, self.tint, self.opacity);
        if self.join == 0. {
            rgb
        } else {
            mix(rgb, [255; 3], self.join)
        }
    }

    fn reconcile(&self, background: Ink, quiet: Ink) -> Ink {
        if self.gain == 1. {
            return background;
        }
        // A uniform pane stays unchanged by this part of the optics.
        std::array::from_fn(|c| {
            (f32::from(quiet[c]) + (f32::from(background[c]) - f32::from(quiet[c])) * self.gain)
                .round()
                .clamp(0., 255.) as u8
        })
    }
}

fn toolbar_scroll_mix(scroll: f32) -> f32 {
    let t = (scroll / 28.).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn paint_glass(
    p: &mut Painter<'_>,
    l: &Layout,
    scale: u32,
    s: &ViewState<'_>,
    cache: &mut GlassCache,
) {
    let k = scale as usize;
    let pix = p.pixmap_mut();
    let stride = pix.width() as usize;
    let x = (l.rail * scale as f32).round() as usize;
    let w = stride.saturating_sub(x);
    let top = HEADER_HEIGHT as usize * k;
    if w == 0 || top == 0 || top > pix.height() as usize {
        return;
    }
    let radii = [12 * k, 12 * k, 13 * k];
    let h = (top + radii.iter().sum::<usize>()).min((l.body_end * scale as f32) as usize);
    let strength = toolbar_scroll_mix(l.scroll);
    let real_blur = strength > 0. && h >= top && w.saturating_mul(h) <= 2_000_000;
    if !real_blur {
        // At rest, a separable 1D profile suffices, on the same CSS-like
        // gradient seed used by dynamic scroll glass.
        let seed = toolbar_seed_profile(h.max(top), scale, l.style, s.dark);
        for py in 0..top {
            let y = (py as f32 + 0.5) / scale as f32;
            let base = [seed[3 * py], seed[3 * py + 1], seed[3 * py + 2]];
            let c = ToolbarOpticalRow::new(y, s.dark, l.style).coat(toolbar_saturation(base));
            let start = (py * stride + x) * 4;
            for pixel in pix.data_mut()[start..start + w * 4].chunks_exact_mut(4) {
                pixel.copy_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
        return;
    }
    // Key the effect on the actual sampled strip, not tooltip/caret state.
    // Copy/blur bounded pane pixels only: no outer/window or wallpaper sample.
    let data = pix.data();
    let mut key = DefaultHasher::new();
    (w, h, top, k, s.dark, l.style == ViewStyle::List).hash(&mut key);
    for line in data.chunks_exact(stride * 4).take(h) {
        line[x * 4..stride * 4].hash(&mut key);
    }
    let key = key.finish();
    if cache.key != Some(key) {
        let [a, b] = &mut cache.strips;
        a.resize(w * h * 3, 0);
        b.resize(a.len(), 0);
        for (py, line) in data.chunks_exact(stride * 4).take(h).enumerate() {
            for (out, src) in a[py * w * 3..(py + 1) * w * 3]
                .chunks_exact_mut(3)
                .zip(line[x * 4..].chunks_exact(4))
            {
                out.copy_from_slice(&src[0..3]);
            }
        }
        // Three moving-window box stages provide sigma ≈ 12.9 CSS px;
        // edge expansion is clamped to the captured pane rather than wallpaper.
        for r in radii {
            blur_pass(a, b, w, h, r, false);
            blur_pass(b, a, w, h, r, true);
        }
        cache.rgb.resize(w * top * 3, 0);
        let seed = toolbar_seed_profile(h, scale, l.style, s.dark);
        for py in 0..top {
            let y = (py as f32 + 0.5) / scale as f32;
            let optics = ToolbarOpticalRow::new(y, s.dark, l.style);
            let base = toolbar_saturation([seed[3 * py], seed[3 * py + 1], seed[3 * py + 2]]);
            for (src, dst) in a[py * w * 3..(py + 1) * w * 3]
                .chunks_exact(3)
                .zip(cache.rgb[py * w * 3..(py + 1) * w * 3].chunks_exact_mut(3))
            {
                let bg = toolbar_saturation([src[0], src[1], src[2]]);
                let bg = optics.reconcile(bg, base);
                dst.copy_from_slice(&optics.coat(bg));
            }
        }
        cache.key = Some(key);
    }
    // No discontinuity when crossing zero scroll. The underlying content
    // determines optical strength with a reversible smoothstep shoulder,
    // and the settled blur remains cached independently of this blend.
    let quiet = (strength < 1.).then(|| toolbar_seed_profile(h, scale, l.style, s.dark));
    for py in 0..top {
        let start = (py * stride + x) * 4;
        let stationary = quiet.as_ref().map(|seed| {
            let base = [seed[3 * py], seed[3 * py + 1], seed[3 * py + 2]];
            ToolbarOpticalRow::new((py as f32 + 0.5) / scale as f32, s.dark, l.style)
                .coat(toolbar_saturation(base))
        });
        for (src, dst) in cache.rgb[py * w * 3..(py + 1) * w * 3]
            .chunks_exact(3)
            .zip(pix.data_mut()[start..start + w * 4].chunks_exact_mut(4))
        {
            if let Some(base) = stationary {
                dst[..3].copy_from_slice(&mix(base, [src[0], src[1], src[2]], strength));
            } else {
                dst[..3].copy_from_slice(src);
            }
            dst[3] = 255;
        }
    }
}
fn visual_toolbar_controls(l: &Layout) -> [(Hit, Box2); 7] {
    // Reference frames include the single-pixel window border. Shift only
    // artwork, not the input model; outer capsule dimensions stay fixed.
    l.controls()
        .map(|(hit, r)| (hit, Box2::at(r.x + 1., r.y + 1., r.w, r.h)))
}

fn draw_tracked_title(p: &mut Painter<'_>, title: &str, x: f32, size: f32, ink: Ink) {
    let tracking = -0.021 * size;
    let weight = TextWeight::SemiBold;
    for (n, (i, ch)) in title.char_indices().enumerate() {
        let end = i + ch.len_utf8();
        let one = &title[i..end];
        // Prefix advances preserve the same font kerning while adding CSS tracking.
        let advance =
            p.measure_weight(&title[..end], size, weight) - p.measure_weight(one, size, weight);
        p.text_weight(
            one,
            x + advance + n as f32 * tracking,
            33.,
            size,
            weight,
            ink,
        );
    }
}

fn paint_toolbar(p: &mut Painter<'_>, l: &Layout, s: &ViewState<'_>, scale: u32) {
    use toolbar_glyph::Glyph as G;
    let controls = visual_toolbar_controls(l);
    let extra: Vec<_> = l
        .extra_mode_controls()
        .into_iter()
        .map(|(hit, r)| (hit, Box2::at(r.x + 1., r.y + 1., r.w, r.h)))
        .collect();
    let actions: Vec<_> = l.extra_action_controls().into_iter()
        .map(|(hit,r)| (hit,Box2::at(r.x+1.,r.y+1.,r.w,r.h))).collect();
    for [i, j] in [[0, 1], [2, 3], [4, 5]] {
        let a = controls[i].1;
        let b = controls[j].1;
        let width = if i == 2 {
            a.w + b.w + extra.iter().map(|(_, r)| r.w).sum::<f32>()
        } else { b.x + b.w - a.x };
        icons::toolbar_capsule(
            p,
            Box2::at(a.x, a.y, width, a.h),
            ToolbarCapsule::Buttons,
            s.dark,
            scale,
        );
    }
    if let Some((_,r)) = actions.iter().find(|(hit,_)| *hit==Hit::ToolbarSort) {
        icons::toolbar_capsule(p,*r,ToolbarCapsule::Buttons,s.dark,scale);
    }
    icons::toolbar_capsule(
        p,
        controls[6].1,
        if controls[6].1.w <= 36. && l.w < 708 {
            ToolbarCapsule::Buttons
        } else {
            ToolbarCapsule::Search {
                focused: l.w > 700 && (s.search.is_some() || l.search_motion>0.) && s.inline_edit.is_none(),
                expansion: if l.w>=708 {l.search_motion} else {1.},
            }
        },
        s.dark,
        scale,
    );

    let ink = color(s.dark, 0x1d2026, 0xf0f0f2);
    for (hit, r) in controls.into_iter().chain(extra).chain(actions) {
        if r.w <= 0. {
            continue;
        }
        let enabled = match hit {
            Hit::Back => s.back,
            Hit::Forward => s.forward,
            Hit::Preview => {
                s.location != Sidebar::Trash
                    && (s.selected.is_some() || !s.multi_selection.is_empty())
            }
            Hit::More => s.location != Sidebar::Trash,
            Hit::ToolbarTags => l.toolbar_tags_enabled,
            Hit::ToolbarSort => s.location != Sidebar::Trash,
            _ => true,
        };
        let active = matches!(
            (hit, l.style),
            (Hit::Grid, ViewStyle::Grid)
                | (Hit::List, ViewStyle::List)
                | (Hit::Column, ViewStyle::Column)
                | (Hit::Gallery, ViewStyle::Gallery)
        );
        let highlighted = s.hover == Some(hit) && enabled
            || hit == Hit::More && matches!(s.panel, Some(Panel::More))
            || hit == Hit::ToolbarSort && matches!(s.panel, Some(Panel::Sort));
        // Keep generous input bounds with a 27px active segment inside the 35px pill.
        let inner = match hit {
            Hit::Back => Box2::at(r.x + 3., r.y + 4., (r.w - 3.).max(0.), 27.),
            Hit::Forward => Box2::at(r.x, r.y + 4., (r.w - 3.).max(0.), 27.),
            Hit::Preview if r.w >= 31. => Box2::at(r.x + 5., r.y + 4., 31., 27.),
            Hit::More if r.w >= 31. => Box2::at(r.x + 0.5, r.y + 4., 31., 27.),
            _ => Box2::at(r.x + 2., r.y + 4., (r.w - 4.).max(0.), 27.),
        };
        if active {
            let (tint, a) = if s.dark {
                (0xffffff, 29)
            } else {
                (0x656a77, 26)
            };
            icons::toolbar_state(p, inner, tint, a, scale);
        } else if highlighted && hit != Hit::Search {
            let (tint, a) = if s.dark {
                (0xffffff, 20)
            } else {
                (0x363745, 16)
            };
            icons::toolbar_state(p, inner, tint, a, scale);
        }

        // The reference group uses hairline separators between inactive
        // mode segments, but never cuts across the selected segment.
        let previous = match hit { Hit::List=>Some(ViewStyle::Grid),
            Hit::Column=>Some(ViewStyle::List),Hit::Gallery=>Some(ViewStyle::Column),_=>None };
        if hit == Hit::Forward || previous.is_some_and(|style| style!=l.style && !active) {
            let (tint,a) = if s.dark {(0xf2f4fb,32)}else{(0x20242b,29)};
            icons::toolbar_divider(p,r.x-0.5,r.y+10.,tint,a,scale);
        }
        let glyph = match hit {
            Hit::Back => G::Back,
            Hit::Forward => G::Forward,
            Hit::Grid => G::Grid,
            Hit::List => G::List,
            Hit::Column => G::Column,
            Hit::Gallery => G::Gallery,
            Hit::ToolbarSort => G::Sort,
            Hit::ToolbarTags => G::Tag,
            Hit::Preview => G::Preview,
            Hit::More => G::More,
            Hit::Search => {
                let expansion=if l.w>=708 {l.search_motion} else if r.w<=36. {0.} else {1.};
                let gx = r.x + if l.w>=708 {
                    17.5 + (16.5-17.5)*expansion
                } else if r.w<=36. { r.w/2. } else {16.5};
                toolbar_glyph::draw(
                    p,
                    gx,
                    r.y + r.h / 2.,
                    19.,
                    scale,
                    G::Search,
                    mix(color(s.dark,0x222325,0xf1f1f3),color(s.dark,0x666970,0xb1b1ba),expansion),
                    1. - 0.14*expansion,
                );
                if r.w > 36. {
                    let text = s.search.filter(|v| !v.is_empty()).unwrap_or("Поиск");
                    let text = clip_text(p, text, 12., r.w - 36., false);
                    let ink = if s.search.is_some() {
                        ink
                    } else {
                        color(s.dark, 0x666970, 0xb1b1ba)
                    };
                    // A closing field and a newly available text slot fade
                    // with its glass pose, rather than popping at 36 px.
                    let fade=if l.w>=708 {(l.search_motion*2.).clamp(0.,1.)} else {1.};
                    let ink=mix(color(s.dark,0xf3f7fc,0x383b42),ink,fade);
                    p.text(&text, r.x + 29., r.y + 20., 12., false, ink);
                }
                continue;
            }
            _ => continue,
        };
        let opacity = if enabled {
            if matches!(glyph, G::Preview | G::More) {
                0.86
            } else {
                1.
            }
        } else {
            0.35
        };
        let glyph_ink = color(s.dark, 0x222325, 0xf1f1f3);
        let factor=if matches!(hit,Hit::ToolbarSort|Hit::ToolbarTags) {l.toolbar_action_factor()}else{1.};
        toolbar_glyph::draw(
            p,
            inner.x + inner.w * 0.5 - if hit==Hit::ToolbarSort {4.5*factor} else {0.},
            inner.y + 13.5,
            19.*factor,
            scale,
            glyph,
            glyph_ink,
            opacity*factor,
        );
        if hit == Hit::ToolbarSort {
            toolbar_glyph::draw(p, r.x+r.w-10.*factor, r.y+r.h/2., 10.*factor, scale,
                G::ChevronDown,glyph_ink,opacity*factor);
        }
    }

    let start = controls[1].1.x + controls[1].1.w + 8.;
    let end = controls[2].1.x - 5.;
    let mut size = if l.w > 700 { 14. } else { 12. };
    let badge = l.w > 505 && end - start >= 36.;
    let tag_color=if let Some(Hit::TagCollection(i))=l.virtual_sidebar_selection{
        [0xff5852,0xff9b3a,0xf5cb30,0x4fc25d,0x4c9bf4,0xb172e0,0x95969e].get(i as usize).copied()
    }else{None};
    let text_start = if badge {
        if let Some(c)=tag_color{
            p.fill(Box2::at(start+1.,23.5,10.,10.),5.,rgb(c));
            start+16.
        }else{
            start
        }
    } else {
        start
    };
    // Leave all input controls where they were. Only short tag labels may
    // reduce their typography slightly to fit alongside the actual color dot.
    if tag_color.is_some()&&s.title.chars().count()<=9{
        let available=(end-text_start).max(1.);
        let desired=p.measure(s.title,size,true);
        if desired>available {size=(size*available/desired).max(11.5);}
    }
    let title = clip_text(p, s.title, size, end - text_start, true);
    let title_ink = if s.focused {
        ink
    } else {
        color(s.dark, 0x626672, 0xbfc0c8)
    };
    draw_tracked_title(p, &title, text_start, size, title_ink);
}

fn paint_tabs(p: &mut Painter<'_>, l: &Layout, s: &ViewState<'_>, pal: ChromePalette) {
    if l.tab_height == 0. { return; }
    // The strip is its own matte layer over content; no sampling outside
    // this client and no fabricated tabs on the one-tab default.
    p.fill(Box2::at(l.rail, HEADER_HEIGHT, l.w as f32 - l.rail, l.tab_height),
        0., color(s.dark, 0xf2f2f3, 0x25262b));
    p.fill(Box2::at(l.rail + 5., HEADER_HEIGHT + 3., l.w as f32 - l.rail - 38.,
        l.tab_height - 6.), 10., color(s.dark, 0xe6e7e9, 0x383a40));
    for (idx, rect, close) in l.tab_slots() {
        let (id, title, active) = &l.tabs[idx];
        if *active {
            p.fill(rect, 10., color(s.dark, 0xfcfcfd, 0x55575f));
        } else if s.hover == Some(Hit::Tab(*id)) {
            p.fill(rect, 10., color(s.dark, 0xdadce0, 0x464850));
        }
        if s.hover == Some(Hit::CloseTab(*id)) {
            p.fill(close, 6., color(s.dark, 0xd2d4d8, 0x666872));
        }
        p.center("×", close.x + close.w * 0.5, close.y + 11.5,
            13., false, pal.muted);
        let left = close.x + close.w + 2.;
        let width = (rect.x + rect.w - left - 4.).max(1.);
        let name = clip_text(p, title, 11., width, *active);
        p.center(&name, left + width * 0.5, rect.y + 15., 11., *active,
            if *active { pal.ink } else { pal.muted });
    }
    if let Some(r) = l.new_tab_button() {
        p.fill(r, 10., if s.hover == Some(Hit::NewTab) {
            color(s.dark, 0xdadce0, 0x464850)
        } else { color(s.dark, 0xe6e7e9, 0x383a40) });
        let cx = r.x + r.w * 0.5;
        let cy = r.y + r.h * 0.5;
        p.fill(Box2::at(cx - 4., cy - 0.5, 8., 1.), 0.5, pal.ink);
        p.fill(Box2::at(cx - 0.5, cy - 4., 1., 8.), 0.5, pal.ink);
    }
    p.fill(Box2::at(l.rail, l.content_top() - 1., l.w as f32 - l.rail, 1.), 0., pal.rail_edge);
}

fn paint_sidebar(
    p:&mut Painter<'_>,l:&Layout,s:&ViewState<'_>,pal:ChromePalette,scale:u32
){
    for (section,label,r) in l.section_headers(){
        let label=clip_text(p,label,10.8,(r.w-17.).max(1.),true);
        p.text(&label,r.x+4.,r.y+15.,10.8,true,pal.muted);
        let collapsed=l.collapsed(section);
        if l.sidebar_interactive&&(collapsed||s.hover==Some(Hit::SidebarSection(section))){
            // Finder shows the disclosure chevron on hover, retaining a
            // right-pointing arrow for collapsed sections.
            use tiny_skia::{Color,LineCap,LineJoin,Paint,PathBuilder,Stroke,Transform};
            let cx=r.x+r.w-8.;let cy=r.y+10.;
            let mut path=PathBuilder::new();
            if collapsed{path.move_to(cx-2.,cy-3.);path.line_to(cx+1.5,cy);path.line_to(cx-2.,cy+3.);}
            else{path.move_to(cx-3.,cy-2.);path.line_to(cx,cy+1.5);path.line_to(cx+3.,cy-2.);}
            if let Some(path)=path.finish(){
                let [red,green,blue]=pal.muted;
                let mut paint=Paint::default();paint.set_color(Color::from_rgba8(red,green,blue,255));paint.anti_alias=true;
                let stroke=Stroke{width:1.4,line_cap:LineCap::Round,line_join:LineJoin::Round,..Default::default()};
                p.pixmap_mut().stroke_path(&path,&paint,&stroke,Transform::from_scale(scale as f32,scale as f32),None);
            }
        }
    }
    for (i, side) in SIDES.into_iter().enumerate() {
        if match side{
            Sidebar::Locations=>!l.storage_enabled||l.collapsed(SidebarSection::Locations),
            Sidebar::Trash=>l.collapsed(SidebarSection::Locations),
            _=>l.collapsed(SidebarSection::Favorites),
        }{continue;}
        let rect=l.side(i);
        if !l.sidebar_row_visible(rect){continue;}
        let trash=side==Sidebar::Trash;
        let current=side==s.location&&!l.virtual_location()&&!l.favorites.iter().any(|(_,selected)|*selected);
        if current||s.hover==Some(Hit::Sidebar(side)){
            p.fill(rect,if trash{5.}else{6.},if current&&trash{color(s.dark,0xd9dadb,0x444649)}
                else if current{pal.selection}else{color(s.dark,0xe6e7ea,0x33353a)});
        }
        chrome_icon(p,side,rect.x+9.,rect.y+if trash{13.}else{12.},scale,
            if matches!(side,Sidebar::Locations|Sidebar::Trash){color(s.dark,0x6e747d,0xa0a4ac)}
            else{color(s.dark,0x3277cb,0x81ade7)});
        let name=clip_text(p,sidebar_label(side),12.,rect.w-24.,current);
        p.text(&name,rect.x+20.,rect.y+if trash{17.}else{16.},12.,current,pal.ink);
    }
    for (hit,r) in l.favorite_slots(){
        let Hit::Favorite(i)=hit else{continue;};
        let (label,current)=(&l.favorites[i].0[..],l.favorites[i].1&&!l.virtual_location());
        if current||s.hover==Some(hit){p.fill(r,6.,if current{pal.selection}else{color(s.dark,0xe6e7ea,0x33353a)});}
        chrome_icon(p,Sidebar::Documents,r.x+9.,r.y+11.5,scale,color(s.dark,0x3277cb,0x81ade7));
        let label=clip_text(p,label,11.5,r.w-24.,current);
        p.text(&label,r.x+20.,r.y+16.,11.5,current,pal.ink);
    }
    const TAGS:[(&str,u32);7]=[("Красный",0xff5852),("Оранжевый",0xff9b3a),("Жёлтый",0xf5cb30),("Зелёный",0x4fc25d),("Синий",0x4c9bf4),("Фиолетовый",0xb172e0),("Серый",0x95969e)];
    for (hit,r) in l.section_slots(){
        let selected=l.virtual_sidebar_selection==Some(hit);
        if selected||s.hover==Some(hit){p.fill(r,6.,if selected{pal.selection}else{color(s.dark,0xe6e7ea,0x33353a)});}
        let label=match hit{
            Hit::TagCollection(i)=>{let (name,c)=TAGS[i as usize];p.fill(Box2::at(r.x+4.,r.y+6.,11.,11.),5.5,rgb(c));name}
            Hit::SmartFolder(i)=>{chrome_icon(p,Sidebar::Documents,r.x+9.,r.y+11.5,scale,color(s.dark,0x8d61b9,0xbda0ed));&l.smart_names[i]}
            _=>continue
        };
        let label=clip_text(p,label,11.5,r.w-24.,selected);p.text(&label,r.x+20.,r.y+16.,11.5,selected,pal.ink);
    }
    let max=l.sidebar_max_scroll();
    if l.sidebar_indicator>0&&max>0. {
        let track=(l.h as f32-HEADER_HEIGHT-7.).max(1.);
        let thumb=(track*track/(track+max)).clamp(18.,track);
        let top=HEADER_HEIGHT+1.+(track-thumb)*l.sidebar_scroll/max;
        if let Some(path)=ql_round_path(Box2::at(l.rail-5.,top,3.,thumb),1.5){
            let [r,g,b]=color(s.dark,0xc6c8cc,0x585b64);
            let mut paint=tiny_skia::Paint::default();
            paint.set_color_rgba8(r,g,b,l.sidebar_indicator);
            paint.anti_alias=true;
            p.pixmap_mut().fill_path(&path,&paint,tiny_skia::FillRule::Winding,
                tiny_skia::Transform::from_scale(scale as f32,scale as f32),None);
        }
    }
}

fn paint_chrome(
    p: &mut Painter<'_>,
    l: &Layout,
    s: &ViewState<'_>,
    pal: ChromePalette,
    scale: u32,
    fonts:&Fonts,
) {
    paint_toolbar(p, l, s, scale);
    paint_tabs(p, l, s, pal);

    let hovered = s.hover.and_then(|h| {
        if let Hit::Chrome(c) = h {
            Some(c)
        } else {
            None
        }
    });
    p.window_lights(WindowLightState {
        dark: s.dark,
        active: s.window_active,
        hover: hovered,
        maximized: s.maximized,
    });
    // Sidebar rows can move smoothly underneath the fixed titlebar. Seed a
    // rail-sized layer with the real background so Painter's opaque glyph
    // antialiasing blends correctly, paint at the original coordinates, then
    // replace only the clipped viewport pixels (not the titlebar or edge).
    if l.extended_sidebar(){
        if let Some(mut rail)=Painter::new(l.rail.ceil() as u32,l.h,scale,fonts){
            let full=p.pixmap_mut();
            let stride=full.width() as usize*4;
            let rail_stride=rail.pixmap_mut().width() as usize*4;
            for (src,dst) in full.data().chunks_exact(stride).zip(rail.pixmap_mut().data_mut().chunks_exact_mut(rail_stride)){
                dst.copy_from_slice(&src[..rail_stride]);
            }
            paint_sidebar(&mut rail,l,s,pal,scale);
            let rail=rail.finish();
            let clip_top=HEADER_HEIGHT as usize*scale as usize;
            let clip_bottom=l.h.saturating_sub(4) as usize*scale as usize;
            let clip_bytes=l.rail.floor().max(1.) as usize*scale as usize*4-scale as usize*4;
            let full=p.pixmap_mut();
            for y in clip_top..clip_bottom{
                full.data_mut()[y*stride..y*stride+clip_bytes]
                    .copy_from_slice(&rail.data()[y*rail_stride..y*rail_stride+clip_bytes]);
            }
        }
    } else {paint_sidebar(p,l,s,pal,scale);}

    if l.style == ViewStyle::List && l.body_end > l.content_top() {
        let r = Box2::at(l.rail + l.left, l.content_top(), l.cell_w, 28.);
        let join = color(s.dark, 0xfafafa, 0x222327);
        p.fill(
            Box2::at(l.rail, l.content_top(), l.w as f32 - l.rail, 28.),
            0.,
            join,
        );
        p.fill(Box2::at(r.x, r.y + r.h - 1., r.w, 1.), 0., pal.rail_edge);
        for (key, name, rect) in l.headers() {
            let active = l.sort.key == key;
            if s.hover == Some(Hit::Sort(key)) {
                p.fill(rect.inset(2.), 4., color(s.dark, 0xeaeaec, 0x34353a));
            }
            if key != SortKey::Name {
                p.fill(Box2::at(rect.x, rect.y + 5., 1., 18.), 0., pal.rail_edge);
            }
            let arrow = if active { 13. } else { 0. };
            let label = clip_text(p, name, 11., (rect.w - 18. - arrow).max(1.), true);
            let x = if key == SortKey::Size {
                rect.x + rect.w - 9. - arrow - p.measure(&label, 11., true)
            } else {
                rect.x + 9.
            };
            let ink = if active {
                pal.ink
            } else {
                palette_text(s.dark)
            };
            p.text(&label, x, rect.y + 18., 11., true, ink);
            if active && rect.w > 21. {
                let cx = rect.x + rect.w - 10.;
                let cy = rect.y + 14.;
                // A crisp three-step chevron, independent of font availability.
                for dx in -2i32..=2 {
                    let dy = if l.sort.descending {
                        2 - dx.abs()
                    } else {
                        dx.abs()
                    };
                    p.fill(
                        Box2::at(cx + dx as f32, cy + dy as f32 - 1., 1., 1.4),
                        0.,
                        ink,
                    );
                }
            }
        }
    }
    let bottom = color(s.dark, 0xf8f8f9, 0x202125);
    p.fill(
        Box2::at(
            l.rail,
            l.body_end,
            l.w as f32 - l.rail,
            l.h as f32 - l.body_end,
        ),
        0.,
        bottom,
    );
    p.fill(
        Box2::at(l.rail, l.body_end, l.w as f32 - l.rail, 1.),
        0.,
        pal.rail_edge,
    );
    chrome_icon(
        p,
        Sidebar::Desktop,
        l.rail + 15.,
        l.body_end + 9.,
        scale,
        pal.muted,
    );
    let trail = if l.virtual_location(){
        s.title.to_owned()
    } else if s.location == Sidebar::Trash {
        "Veyra Disk  ›  Корзина".to_owned()
    } else if s.location == Sidebar::Locations {
        if s.title == "Компьютер" { "Компьютер".to_owned() }
        else { format!("Компьютер  ›  {}", s.title) }
    } else if s.title == "Домой" {
        "Домой".to_owned()
    } else {
        format!("Домой  ›  {}", s.title)
    };
    let storage_buttons = l.storage_buttons();
    let footer_right = storage_buttons.first().map_or(l.w as f32, |(_, r)| r.x - 6.);
    let crumb = clip_text(p, &trail, 10.5, footer_right - l.rail - 34., false);
    p.text(
        &crumb,
        l.rail + 23.,
        l.body_end + 13.,
        10.5,
        false,
        pal.muted,
    );
    let count = format!("Объектов: {}", s.entries.len());
    let status = s.open_status.filter(|_| l.w as f32 > l.rail + 8.);
    let text = status.map_or(count.as_str(), |status| status.text);
    let footer = clip_text(p, text, 10.5, footer_right - l.rail - 16., false);
    p.center(
        &footer,
        (l.rail + footer_right) * 0.5,
        l.body_end + l.path_h + 12.,
        10.5,
        false,
        if status.is_some_and(|status| status.warn) {
            color(s.dark, 0x8c3028, 0xf1aaa2)
        } else {
            pal.muted
        },
    );
    for (hit, rect) in storage_buttons {
        let label = match hit { Hit::Storage(action) => action.label(),
            Hit::CrossCopy => "Копировать", Hit::CrossPaste => "Вставить", _ => continue };
        let hover = s.hover == Some(hit) && !l.storage_busy;
        p.fill(rect, 8., if hover { pal.accent } else { color(s.dark, 0xe3e5e8, 0x383b43) });
        let ink = if hover { rgb(0xffffff) } else if l.storage_busy { pal.muted } else { pal.ink };
        p.center(label, rect.x + rect.w * 0.5, rect.y + 16., 11., true, ink);
    }
}

fn ql_round_path(r: Box2, radius: f32) -> Option<tiny_skia::Path> {
    use tiny_skia::PathBuilder;
    let (x, y, right, bottom) = (r.x, r.y, r.x + r.w, r.y + r.h);
    let k = radius * 0.552_284_8;
    let mut path = PathBuilder::new();
    path.move_to(x + radius, y);
    path.line_to(right - radius, y);
    path.cubic_to(
        right - radius + k,
        y,
        right,
        y + radius - k,
        right,
        y + radius,
    );
    path.line_to(right, bottom - radius);
    path.cubic_to(
        right,
        bottom - radius + k,
        right - radius + k,
        bottom,
        right - radius,
        bottom,
    );
    path.line_to(x + radius, bottom);
    path.cubic_to(
        x + radius - k,
        bottom,
        x,
        bottom - radius + k,
        x,
        bottom - radius,
    );
    path.line_to(x, y + radius);
    path.cubic_to(x, y + radius - k, x + radius - k, y, x + radius, y);
    path.close();
    path.finish()
}

fn rounded_tint(p: &mut Painter<'_>, r: Box2, radius: f32, ink: Ink, alpha: u8, scale: u32) {
    use tiny_skia::{Color, FillRule, Paint, Transform};
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(ink[0], ink[1], ink[2], alpha));
    if let Some(path) = ql_round_path(r, radius) {
        p.pixmap_mut().fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::from_scale(scale as f32, scale as f32),
            None,
        );
    }
}

fn image_fit(stage: Box2, width: u32, height: u32) -> Box2 {
    let ratio = (stage.w / width as f32)
        .min(stage.h / height as f32)
        .min(1.);
    let (w, h) = (width as f32 * ratio, height as f32 * ratio);
    Box2::at(
        stage.x + (stage.w - w) / 2.,
        stage.y + (stage.h - h) / 2.,
        w,
        h,
    )
}

// Cached pixels of just the Files-local crop, never a desktop or another client surface.
#[derive(Default)]
struct QuickLookBackdrop {
    key: Option<u64>,
    pixels: Vec<u8>,
}

fn rounded_distance(r: Box2, radius: f32, x: f32, y: f32) -> f32 {
    let dx = (x - r.x - r.w / 2.).abs() - (r.w / 2. - radius);
    let dy = (y - r.y - r.h / 2.).abs() - (r.h / 2. - radius);
    dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - radius
}

// Approximate the CDF of a Gaussian for an analytically soft shadow.
fn shadow_coverage(distance: f32, sigma: f32) -> f32 {
    let t = (0.5 - distance / (6. * sigma)).clamp(0., 1.);
    let u = t * t * (3. - 2. * t);
    u * u * (3. - 2. * u)
}

fn quick_look_backdrop(
    pix: &mut Pixmap,
    r: Box2,
    scale: u32,
    dark: bool,
    cache: &mut QuickLookBackdrop,
) {
    // Three sliding box filters approximate CSS blur(19px). Each pass has a
    // finite support; copy that halo too so the card border never clamps the blur.
    let k = scale as f32;
    let radius = ((19. * k).powi(2) + 0.25).sqrt() - 0.5;
    let tap = radius.round() as usize;
    let halo = (3 * tap) as f32;
    let width = pix.width() as usize;
    let height = pix.height() as usize;
    let x0 = (r.x * k - halo).floor().max(0.) as usize;
    let y0 = (r.y * k - halo).floor().max(0.) as usize;
    let x1 = ((r.x + r.w) * k + halo).ceil().min(width as f32) as usize;
    let y1 = ((r.y + r.h) * k + halo + 18. * k).ceil().min(height as f32) as usize;
    let (w, h) = (x1 - x0, y1 - y0);
    let span = |y| ((y * width + x0) * 4)..((y * width + x1) * 4);
    let mut hasher = DefaultHasher::new();
    (x0, y0, w, h, scale, dark).hash(&mut hasher);
    for x in [r.x, r.y, r.w, r.h] {
        x.to_bits().hash(&mut hasher);
    }
    for y in y0..y1 {
        pix.data()[span(y)].hash(&mut hasher);
    }
    let key = hasher.finish();
    if cache.key != Some(key) {
        let mut unblurred = Vec::with_capacity(w * h * 3);
        cache.pixels.clear();
        for y in y0..y1 {
            let row = &pix.data()[span(y)];
            cache.pixels.extend_from_slice(row);
            for px in row.chunks_exact(4) {
                let alpha = f32::from(px[3]) / 255.;
                if alpha > 0. {
                    unblurred.extend(
                        px[..3]
                            .iter()
                            .map(|v| (f32::from(*v) / alpha).round().min(255.) as u8),
                    );
                } else {
                    unblurred.extend_from_slice(&rgb(if dark { 0x1d1d21 } else { 0xfafafa }));
                }
            }
        }
        let mut blurred = unblurred;
        let mut scratch = vec![0; blurred.len()];
        for _ in 0..3 {
            blur_pass(&blurred, &mut scratch, w, h, tap, false);
            blur_pass(&scratch, &mut blurred, w, h, tap, true);
        }
        // V41 has a broad 12px-offset shadow and a tighter 2px-offset one.
        let layers: [(f32, f32, u32, u8); 2] = if dark {
            [(12., 17., 0x05050a, 0x77), (2., 3., 0x05050a, 0x4a)]
        } else {
            [(12., 16., 0x161218, 0x40), (2., 3., 0x18141a, 0x24)]
        };
        for (i, px) in cache.pixels.chunks_exact_mut(4).enumerate() {
            if px[3] == 0 {
                continue;
            }
            let opacity = f32::from(px[3]) / 255.;
            let premult = |color: Ink| color.map(|v| (f32::from(v) * opacity).round() as u8);
            let x = (x0 as f32 + (i % w) as f32 + 0.5) / k;
            let y = (y0 as f32 + (i / w) as f32 + 0.5) / k;
            let d = rounded_distance(r, 14., x, y);
            let cov = (0.5 - d * k).clamp(0., 1.);
            if cov < 1. {
                for (offset, sigma, tone, alpha) in layers {
                    let coverage = shadow_coverage(rounded_distance(r, 14., x, y - offset), sigma)
                        * f32::from(alpha)
                        / 255.;
                    if coverage > 0. {
                        let out = mix([px[0], px[1], px[2]], premult(rgb(tone)), coverage);
                        px[..3].copy_from_slice(&out);
                    }
                }
            }
            if cov > 0. {
                let b = i * 3;
                let col = [blurred[b], blurred[b + 1], blurred[b + 2]].map(f32::from);
                let luma = col[0] * 0.213 + col[1] * 0.715 + col[2] * 0.072;
                let sat = col.map(|v| (luma + (v - luma) * 1.22).round().clamp(0., 255.) as u8);
                let out = mix([px[0], px[1], px[2]], premult(sat), cov);
                px[..3].copy_from_slice(&out);
            }
        }
        cache.key = Some(key);
    }
    for (y, row) in (y0..y1).zip(cache.pixels.chunks_exact(w * 4)) {
        pix.data_mut()[span(y)].copy_from_slice(row);
    }
}

fn media_availability(content: Option<&PreviewContent>) -> Option<(bool, bool)> {
    match content? {
        PreviewContent::Pdf { page, has_next, .. } => Some((*page > 1, *has_next)),
        PreviewContent::Video {
            position_ms, has_next, ..
        } => Some((*position_ms > 0, *has_next)),
        _ => None,
    }
}

fn paint_quick_look(
    p: &mut Painter<'_>,
    l: &Layout,
    s: &ViewState<'_>,
    entry: EntryView<'_>,
    pal: ChromePalette,
    scale: u32,
    backdrop: &mut QuickLookBackdrop,
) {
    use tiny_skia::{FilterQuality, PixmapPaint, Transform};
    let content = s.preview_content;
    let r = l.quick_look_bounds(content);
    let close = Layout::quick_look_close(r);
    let live = matches!(
        content,
        Some(
            PreviewContent::Image(_)
                | PreviewContent::Pdf { .. }
                | PreviewContent::Video { .. }
                | PreviewContent::Text(_)
                | PreviewContent::Archive(_)
        )
    );
    if live {
        quick_look_backdrop(p.pixmap_mut(), r, scale, s.dark, backdrop);
    } else {
        let shadow = color(s.dark, 0x161218, 0x05050a);
        for (spread, offset, alpha) in [(7., 7., 9), (5., 6., 18), (3., 4., 23)] {
            rounded_tint(
                p,
                Box2::at(
                    r.x - spread,
                    r.y + offset - spread,
                    r.w + 2. * spread,
                    r.h + 2. * spread,
                ),
                14. + spread,
                shadow,
                alpha,
                scale,
            );
        }
    }
    let alpha = if s.dark { 34 } else { 153 };
    if live {
        use tiny_skia::{Color, Paint, Stroke};
        rounded_tint(p, r, 14., color(s.dark, 0xf8f4ef, 0x222126), 163, scale);
        if let Some(path) = ql_round_path(r.inset(0.5), 13.5) {
            let mut rim = Paint::default();
            rim.set_color(Color::from_rgba8(255, 255, 255, alpha));
            p.pixmap_mut().stroke_path(
                &path,
                &rim,
                &Stroke::default(),
                Transform::from_scale(scale as f32, scale as f32),
                None,
            );
        }
    } else {
        rounded_tint(p, r, 14., rgb(0xffffff), alpha, scale);
        rounded_tint(
            p,
            r.inset(1.),
            13.,
            color(s.dark, 0xf8f4ef, 0x222126),
            196,
            scale,
        );
    }
    let ink = color(s.dark, 0x222832, 0xf9faff);
    let archive =
        l.preview_position.is_none() && matches!(content, Some(PreviewContent::Archive(_)));
    let title = clip_text(
        p,
        entry.name,
        14.,
        r.w - if archive || l.preview_position.is_some() {
            149.
        } else {
            45.
        },
        true,
    );
    p.text(&title, r.x + 35., r.y + 21., 14., true, ink);
    let close_ink = color(s.dark, 0x34302e, 0xe5e2df);
    let alpha = if s.hover == Some(Hit::ClosePanel) {
        255
    } else if s.dark {
        174
    } else {
        224
    };
    rounded_tint(p, close.inset(3.), 7., close_ink, alpha, scale);
    p.center(
        "×",
        close.x + 10.,
        close.y + 13.,
        10.,
        true,
        color(s.dark, 0xfffdf8, 0x302d2f),
    );
    if let Some((position, count)) = l.preview_position {
        for (i, (hit, b)) in Layout::quick_look_arrows(r).into_iter().enumerate() {
            let enabled = if i == 0 {
                position > 0
            } else {
                position + 1 < count
            };
            if enabled && s.hover == Some(hit) {
                rounded_tint(p, b, 8., ink, 44, scale);
            }
            p.center(
                if i == 0 { "‹" } else { "›" },
                b.x + b.w * 0.5,
                b.y + 15.,
                16.,
                true,
                if enabled { ink } else { pal.muted },
            );
        }
        let count = format!("{}/{}", position + 1, count);
        p.center(&count, r.x + r.w - 50., r.y + 20., 10., false, ink);
    }
    if archive {
        let b = Layout::archive_button(r);
        rounded_tint(
            p,
            b,
            10.,
            ink,
            if s.hover == Some(Hit::ArchiveExtract) {
                44
            } else {
                27
            },
            scale,
        );
        p.center("Распаковать", b.x + b.w * 0.5, b.y + 14.5, 11., true, ink);
    }
    let stage = Box2::at(r.x + 5., r.y + 32., r.w - 10.,
        (r.h-if matches!(content,Some(PreviewContent::Video{..})){77.}else{57.}).max(1.));
    let art = entry.artwork;
    let is_metadata = matches!(content, Some(PreviewContent::Metadata));
    if is_metadata {
        rounded_tint(p, stage, 11., color(s.dark, 0xfaf9f7, 0x25262a), 186, scale);
    } else {
        p.fill(stage, 10., color(s.dark, 0xffffff, 0x202125));
    }
    let (x_pad, top_pad, bottom_pad) = if r.w < 430. {
        (10., 10., 9.)
    } else {
        (17., 16., 14.)
    };
    let inner = Box2::at(
        stage.x + x_pad,
        stage.y + top_pad,
        stage.w - 2. * x_pad,
        (stage.h - top_pad - bottom_pad).max(1.),
    );
    let center_x = r.x + r.w * 0.5;
    match content {
        Some(
            PreviewContent::Image(image)
            | PreviewContent::Pdf { image, .. }
            | PreviewContent::Video { image, .. },
        ) => {
            let dest = image_fit(inner, image.width(), image.height());
            let scale = scale as f32;
            let sx = dest.w * scale / image.width() as f32;
            let sy = dest.h * scale / image.height() as f32;
            let paint = PixmapPaint {
                quality: FilterQuality::Bilinear,
                ..Default::default()
            };
            p.pixmap_mut().draw_pixmap(
                0,
                0,
                image.as_ref(),
                &paint,
                Transform::from_row(sx, 0., 0., sy, dest.x * scale, dest.y * scale),
                None,
            );
        }
        Some(PreviewContent::Archive(list)) => {
            if list.lines.is_empty() {
                p.center(
                    "Пустой архив",
                    center_x,
                    stage.y + stage.h * 0.5,
                    12.,
                    false,
                    pal.muted,
                );
            } else {
                for (i, line) in list
                    .lines
                    .iter()
                    .skip(list.offset)
                    .take((inner.h / 20.) as usize)
                    .enumerate()
                {
                    let text = clip_text(p, line, 12., inner.w, false);
                    p.text(
                        &text,
                        inner.x,
                        inner.y + 13. + i as f32 * 20.,
                        12.,
                        false,
                        pal.ink,
                    );
                }
            }
        }
        Some(PreviewContent::UnsupportedArchive) => {
            p.center(
                "Этот ZIP нельзя безопасно открыть",
                center_x,
                stage.y + stage.h * 0.5,
                12.,
                false,
                pal.muted,
            );
        }
        Some(PreviewContent::Text(lines)) => {
            let size = if r.w < 430. { 12. } else { 13. };
            let line_h = size * 1.55;
            let rows = (inner.h / line_h).floor().max(0.) as usize;
            for (i, line) in lines.iter().take(rows).enumerate() {
                // Bound a single hostile/oversized display line before measuring its width.
                let prefix: String = line
                    .chars()
                    .take(180)
                    .flat_map(|c| match c {
                        '\t' => [' ', ' ', ' ', ' '].into_iter().take(4),
                        c if c.is_control() => ['�', ' ', ' ', ' '].into_iter().take(1),
                        c => [c, ' ', ' ', ' '].into_iter().take(1),
                    })
                    .collect();
                let tail = (i + 1 == rows && lines.len() > rows) || line.chars().count() > 180;
                let line = if tail { format!("{prefix}…") } else { prefix };
                let label = clip_text(p, &line, size, inner.w, false);
                p.text(
                    &label,
                    inner.x,
                    inner.y + size + i as f32 * line_h,
                    size,
                    false,
                    pal.ink,
                );
            }
            if lines.is_empty() {
                p.text(
                    "Пустой файл",
                    inner.x,
                    inner.y + size,
                    size,
                    false,
                    pal.muted,
                );
            }
        }
        Some(PreviewContent::Metadata) => {
            icons::file(
                p,
                Box2::at(center_x - 27., stage.y + stage.h * 0.5 - 24., 54., 48.),
                art,
                scale,
                s.dark,
            );
        }
        Some(PreviewContent::Unavailable) => {
            let has_art = icons::try_themed(
                p,
                Box2::at(center_x - 27., stage.y + stage.h * 0.5 - 38., 54., 48.),
                art,
                scale,
                s.dark,
            );
            p.center(
                "Предпросмотр недоступен",
                center_x,
                stage.y + stage.h * 0.5 + if has_art { 28. } else { 4. },
                12.,
                false,
                pal.muted,
            );
        }
        Some(PreviewContent::Loading) | None => {
            p.center(
                "Загрузка…",
                center_x,
                stage.y + stage.h * 0.5 + 4.,
                12.,
                false,
                pal.muted,
            );
        }
    }
    let mut details = art.label().to_string();
    for value in [entry.size, entry.modified] {
        if !value.is_empty() {
            details.push_str(" · ");
            details.push_str(value);
        }
    }
    if let Some(PreviewContent::Archive(list)) = content {
        let shown = (inner.h / 20.) as usize;
        let first = if list.lines.is_empty() {
            0
        } else {
            list.offset + 1
        };
        details = format!(
            "{}–{} из {} · {} байт",
            first,
            (list.offset + shown).min(list.lines.len()),
            list.lines.len(),
            list.total
        );
    }
    let media = media_availability(content);
    match content {
        Some(PreviewContent::Pdf { page, .. }) => details = format!("Страница {page} · {details}"),
        Some(PreviewContent::Video { position_ms, info, .. }) => {
            // The timeline is actual bounded container duration, never a
            // fabricated estimate. Scrubbing paints the requested thumb/time
            // immediately but decodes only once on pointer release.
            let track=Layout::media_timeline(r);
            let shown_ms=if let (Some(scrub),Some(duration))=(l.video_scrub,info.duration_ms) {
                (u64::from(duration)*u64::from(scrub)/1000) as u32
            }else{*position_ms};
            let format_time=|ms:u32| {
                let sec=ms/1000;
                if sec>=3600{format!("{}:{:02}:{:02}",sec/3600,(sec/60)%60,sec%60)}else{format!("{}:{:02}",sec/60,sec%60)}
            };
            let rail=Box2::at(track.x,track.y+7.,track.w,3.);
            rounded_tint(p,rail,1.5,ink,55,scale);
            if let Some(duration)=info.duration_ms.filter(|d|*d>0) {
                let ratio=(shown_ms as f32/duration as f32).clamp(0.,1.);
                let progress=rail.w*ratio;
                if progress>0. {p.fill(Box2::at(rail.x,rail.y,progress,rail.h),1.5,pal.accent);}
                let thumb=Box2::at(rail.x+progress-4.,rail.y-2.5,8.,8.);
                p.fill(thumb,4.,if matches!(s.hover,Some(Hit::MediaSeek(_))) || l.video_scrub.is_some(){pal.accent}else{ink});
            }
            let sound=if !info.audio {"нет аудиодорожки"}else if l.video_audio_failed {"звук недоступен"}else if l.video_muted {"без звука"}else{"звук"};
            details=format!("{} / {} · {sound}",format_time(shown_ms),
                info.duration_ms.map(format_time).unwrap_or_else(||"—".into()));
            let mute=Layout::media_mute(r);
            if info.audio && s.hover==Some(Hit::MediaMute){rounded_tint(p,mute,7.,ink,44,scale);}
            let micx=mute.x+mute.w/2.;let micy=mute.y+mute.h/2.;
            let icon=if info.audio && !l.video_audio_failed{ink}else{pal.muted};
            // Native compact speaker: box and flared cone, waves or crossed mark.
            p.fill(Box2::at(micx-7.,micy-3.,4.,6.),0.7,icon);
            use tiny_skia::{Color,FillRule,Paint,PathBuilder,Transform};
            let mut cone=PathBuilder::new();
            cone.move_to(micx-3.,micy-3.);cone.line_to(micx+1.,micy-6.);
            cone.line_to(micx+1.,micy+6.);cone.line_to(micx-3.,micy+3.);cone.close();
            if let Some(path)=cone.finish() {
                let mut pen=Paint::default();pen.set_color(Color::from_rgba8(icon[0],icon[1],icon[2],255));
                p.pixmap_mut().fill_path(&path,&pen,FillRule::Winding,Transform::from_scale(scale as f32,scale as f32),None);
            }
            if l.video_muted || !info.audio || l.video_audio_failed {
                p.center("×",micx+5.,micy+4.,10.,true,icon);
            } else {
                p.center(")",micx+5.,micy+4.,10.,true,icon);
            }
            let b = Layout::media_play(r);
            if s.hover == Some(Hit::MediaPlay) {
                rounded_tint(p, b, 7., ink, 44, scale);
            }
            let cx = b.x + b.w / 2.;
            let cy = b.y + b.h / 2.;
            if l.video_playing {
                p.fill(Box2::at(cx - 4., cy - 5., 2.7, 10.), 0.7, ink);
                p.fill(Box2::at(cx + 1.3, cy - 5., 2.7, 10.), 0.7, ink);
            } else {
                use tiny_skia::{Color, FillRule, Paint, PathBuilder, Transform};
                let mut triangle = PathBuilder::new();
                triangle.move_to(cx - 3.5, cy - 5.5);
                triangle.line_to(cx + 5., cy);
                triangle.line_to(cx - 3.5, cy + 5.5);
                triangle.close();
                if let Some(path) = triangle.finish() {
                    let mut pen = Paint::default();
                    pen.set_color(Color::from_rgba8(ink[0], ink[1], ink[2], 255));
                    p.pixmap_mut().fill_path(
                        &path,
                        &pen,
                        FillRule::Winding,
                        Transform::from_scale(scale as f32, scale as f32),
                        None,
                    );
                }
            }
        }
        _ => {}
    }
    if let Some((previous, next)) = media {
        for ((hit, b), enabled) in Layout::media_arrows(r).into_iter().zip([previous, next]) {
            if enabled && s.hover == Some(hit) {
                rounded_tint(p, b, 7., ink, 44, scale);
            }
            p.center(
                if hit == Hit::MediaPrevious {
                    "‹"
                } else {
                    "›"
                },
                b.x + b.w / 2.,
                b.y + 15.,
                15.,
                true,
                if enabled { ink } else { pal.muted },
            );
        }
    }
    let label = clip_text(
        p,
        &details,
        11.,
        r.w - if matches!(content, Some(PreviewContent::Video { .. })) {
            148.
        } else if media.is_some() {
            90.
        } else {
            28.
        },
        false,
    );
    p.text(&label, r.x + 14., r.y + r.h - 8., 11., false, ink);
}

pub(crate) fn paint_progress_icon(
    p: &mut Painter<'_>,
    bounds: Box2,
    artwork: EntryArtwork,
    scale: u32,
    dark: bool,
) {
    icons::file(p, bounds, artwork, scale, dark);
}

fn paint_group_copy(
    p: &mut Painter<'_>,
    l: &Layout,
    s: &ViewState<'_>,
    group: GroupCopyView<'_>,
    pal: ChromePalette,
    scale: u32,
) {
    if let Some(name) = group.conflict {
        let r = l.copy_conflict_bounds();
        // The late-November Finder capture supplies the compact shape,
        // 64px text column and 20px neutral controls. V41 has no conflict
        // state; dark uses our window palette, not guessed macOS colors.
        icons::conflict_panel(p, r, pal, s.dark, scale);
        let art = group
            .conflict_artwork
            .unwrap_or_else(|| EntryArtwork::legacy(name, false));
        icons::conflict_file(p, r.x + 13., r.y + 26., art, scale, s.dark);
        let text_x = r.x + 62.;
        let available = r.w - 74.;
        let title = clip_text(p, "Файл с таким именем уже есть", 12., available, true);
        p.text(&title, text_x, r.y + 32., 12., true, pal.ink);
        let name = clip_text(p, name, 11.5, available, false);
        p.text(&name, text_x, r.y + 48., 11.5, false, pal.ink);
        let note = if group.stopping {
            "Остановка…"
        } else if group.waiting {
            "Выполняется…"
        } else {
            "Существующий файл останется без изменений."
        };
        let note = clip_text(p, note, 11., available, false);
        p.text(&note, text_x, r.y + 64., 11., false, pal.muted);
        let button_color = match (s.dark, group.waiting) {
            (false, false) => rgb(0xebebeb),
            (false, true) => rgb(0xf1f1f1),
            (true, false) => pal.selection,
            (true, true) => pal.rule,
        };
        for (choice, button) in l.copy_conflict_buttons() {
            p.fill(button, 5., button_color);
            let label = match choice {
                CopyControl::Stop => "Остановить",
                CopyControl::Skip => "Пропустить",
                CopyControl::KeepBoth => "Сохранить оба",
            };
            let label = clip_text(p, label, 10.5, button.w - 8., false);
            p.center(
                &label,
                button.x + button.w / 2.,
                button.y + 14.,
                10.5,
                false,
                if group.waiting { pal.muted } else { pal.ink },
            );
        }
    }
}

fn paint_toolbar_menu_surface(p:&mut Painter<'_>,r:Box2,dark:bool,scale:u32,cache:&mut crate::context_menu::ContextBackdrop) {
    // Reuse the actual Files context-menu blur, not a solid rectangle.
    let tile=veyra_shell::ControlGlassTile{x:r.x,y:r.y,width:r.w,height:r.h,radius:11.};
    let live=crate::context_menu::blur_menu_surface(p.pixmap_mut(),tile,scale,dark,cache);
    // Soft, bounded outer shadow (no shadow painted over the glass itself).
    let k=scale as f32;
    let pix=p.pixmap_mut();let w=pix.width() as usize;let h=pix.height() as usize;
    let x0=((r.x-14.)*k).floor().max(0.) as usize;
    let x1=((r.x+r.w+14.)*k).ceil().min(w as f32) as usize;
    let y0=((r.y-12.)*k).floor().max(0.) as usize;
    let y1=((r.y+r.h+20.)*k).ceil().min(h as f32) as usize;
    for py in y0..y1 {for px in x0..x1 {
        let x=(px as f32+0.5)/k;let y=(py as f32+0.5)/k;
        let d=rounded_distance(r,11.,x,y);
        let outside=(0.5+d*k).clamp(0.,1.);
        if outside==0. {continue;}
        let shade=outside*shadow_coverage(rounded_distance(r,11.,x,y-3.),5.)*if dark{0.27}else{0.14};
        let i=(py*w+px)*4;
        for c in &mut pix.data_mut()[i..i+3] {*c=(f32::from(*c)*(1.-shade)).round() as u8;}
    }}
    let (tone,alpha)=match (dark,live) {
        (false,true)=>(0xf3f7fc,173),(true,true)=>(0x1f2229,176),
        (false,false)=>(0xf0f4f8,255),(true,false)=>(0x292c34,255),
    };
    rounded_tint(p,r,11.,rgb(tone),alpha,scale);
    if let Some(path)=ql_round_path(r.inset(0.5),10.5) {
        use tiny_skia::{Color,Paint,Stroke,Transform};
        let mut paint=Paint::default();
        paint.set_color(if dark {Color::from_rgba8(255,255,255,24)}else{Color::from_rgba8(35,40,50,24)});
        p.pixmap_mut().stroke_path(&path,&paint,&Stroke{width:1.,..Default::default()},
            Transform::from_scale(k,k),None);
    }
}

fn paint_panel(
    p: &mut Painter<'_>,
    l: &Layout,
    s: &ViewState<'_>,
    pal: ChromePalette,
    scale: u32,
    backdrop: &mut QuickLookBackdrop,
    menu_backdrop: &mut crate::context_menu::ContextBackdrop,
) {
    let Some(panel) = &s.panel else { return };
    if matches!(panel, Panel::Sort) {
        let r=l.sort_menu_bounds();
        paint_toolbar_menu_surface(p,r,s.dark,scale,menu_backdrop);
        let k=r.h/274.;
        let head_fs=(11.*k).max(9.);
        p.text("Сортировка",r.x+12.,r.y+18.*k,head_fs,true,pal.muted);
        p.fill(Box2::at(r.x+10.,r.y+129.*k,r.w-20.,1.),0.,pal.rail_edge);
        p.text("Группировка",r.x+12.,r.y+147.*k,head_fs,true,pal.muted);
        for (hit,row) in l.sort_menu_rows() {
            let (label,active,direction)=match hit{
                Hit::Sort(key)=>(match key{SortKey::Name=>"По имени",SortKey::Modified=>"По дате изменения",
                    SortKey::Kind=>"По типу",SortKey::Size=>"По размеру"},l.sort.key==key,
                    (l.sort.key==key).then_some(if l.sort.descending{"↓"}else{"↑"})),
                Hit::Group(key)=>(key.label(),l.group==key,None),
                _=>continue,
            };
            let hover=s.hover==Some(hit);
            if hover {p.fill(row,5.,pal.accent);}
            let ink=if hover {rgb(0xffffff)}else{pal.ink};
            let fs=(13.*k).max(10.);
            let baseline=row.y+row.h*0.5+fs*0.35;
            if active {
                p.text("✓",row.x+8.,baseline,fs,false,ink);
                if let Some(direction)=direction{p.text(direction,row.x+row.w-19.,baseline,fs,false,ink);}
            }
            let label=clip_text(p,label,fs,(row.w-50.).max(12.),false);
            p.text(&label,row.x+28.,baseline,fs,false,ink);
        }
        return;
    }
    if matches!(panel, Panel::More) {
        let r = l.panel_bounds(false);
        paint_toolbar_menu_surface(p,r,s.dark,scale,menu_backdrop);
        for ((hit, row), label) in l.menu_rows().into_iter().zip([
            "Предпросмотр",
            "Сведения о выделенном файле",
            "Поиск в папке",
            "Колонки      Ctrl+3",
            "Галерея      Ctrl+4",
            "Сортировка…",
            "Теги…",
        ]) {
            let enabled = matches!(hit, Hit::Search | Hit::Column | Hit::Gallery | Hit::ToolbarSort)
                || (hit==Hit::ToolbarTags && l.toolbar_tags_enabled)
                || (hit == Hit::Preview && (s.selected.is_some() || !s.multi_selection.is_empty()))
                || (hit == Hit::Details && s.selected.is_some() && s.multi_selection.is_empty());
            let hover = s.hover == Some(hit) && enabled;
            if hover {
                p.fill(row, 5., pal.accent);
            }
            let active = matches!(
                (l.style, hit),
                (ViewStyle::Column, Hit::Column) | (ViewStyle::Gallery, Hit::Gallery)
            );
            let label = if active {
                format!("✓ {label}")
            } else {
                label.to_owned()
            };
            let text = clip_text(p, &label, 13., row.w - 16., false);
            p.text(
                &text,
                row.x + 8.,
                row.y + row.h*0.5 + 4.5,
                13.,
                false,
                if hover {
                    rgb(0xffffff)
                } else if enabled {
                    pal.ink
                } else {
                    pal.muted
                },
            );
        }
        p.fill(
            Box2::at(r.x + 11., r.y + 56.*(r.h/if l.direct_toolbar_actions(){141.}else{193.}), r.w - 22., 1.),
            0.,
            pal.rail_edge,
        );
        return;
    }
    let (title, entry) = match panel {
        Panel::Preview(e) => {
            paint_quick_look(p, l, s, *e, pal, scale, backdrop);
            return;
        }
        Panel::Details(e) => ("Сведения", e),
        Panel::More | Panel::Sort => return,
    };
    let r = l.panel_bounds(true);
    let close = l.panel_close();
    p.fill(
        Box2::at(r.x - 3., r.y + 4., r.w + 6., r.h + 2.),
        15.,
        color(s.dark, 0xd8dae2, 0x15161b),
    );
    p.fill(r, 14., pal.rail_edge);
    p.fill(r.inset(1.), 13., pal.surface);
    p.fill(
        Box2::at(r.x + 1., r.y + 1., r.w - 2., 38.),
        13.,
        pal.toolbar,
    );
    p.text(title, r.x + 15., r.y + 25., 14., true, pal.ink);
    icons::capsule(p, close, s.dark, scale);
    p.center(
        "×",
        close.x + close.w * 0.5,
        close.y + 17.,
        15.,
        true,
        pal.ink,
    );
    let art = entry.artwork;
    icons::file(
        p,
        Box2::at(r.x + r.w * 0.5 - 35., r.y + 49., 70., 60.),
        art,
        scale,
        s.dark,
    );
    let name = clip_text(p, entry.name, 14., r.w - 30., true);
    p.center(&name, r.x + r.w * 0.5, r.y + 130., 14., true, pal.ink);
    let mut y = r.y + 157.;
    for (label, value) in [
        ("Тип", art.label()),
        ("Размер", entry.size),
        ("Дата изменения", entry.modified),
    ] {
        if value.is_empty() {
            continue;
        }
        p.text(label, r.x + 19., y, 11.5, false, pal.muted);
        let value = clip_text(p, value, 11.5, r.w * 0.55, false);
        p.text(
            &value,
            r.x + r.w - 19. - p.measure(&value, 11.5, false),
            y,
            11.5,
            false,
            pal.ink,
        );
        y += 21.;
    }
}

pub fn render(
    layout: &Layout,
    scale: u32,
    fonts: &Fonts,
    state: &ViewState<'_>,
    cache: &mut GlassCache,
) -> Option<Pixmap> {
    let mut p = Painter::new(layout.w, layout.h, scale, fonts)?;
    let pal = ChromePalette::new(state.dark);
    p.window_chrome(pal, layout.rail);
    let pix = p.pixmap_mut();
    let width = pix.width() as usize;
    let height = pix.height() as usize;
    let rail = (layout.rail * scale as f32).floor() as usize;
    for (py, row) in pix.data_mut().chunks_exact_mut(width * 4).enumerate() {
        let t = py as f32 / height as f32;
        let tone = if state.dark {
            if t < 0.67 {
                mix(rgb(0x28292d), rgb(0x26272a), t / 0.67)
            } else {
                mix(rgb(0x26272a), rgb(0x242529), (t - 0.67) / 0.33)
            }
        } else {
            mix(rgb(0xefeff0), rgb(0xeeeeef), t)
        };
        for pixel in row[..rail.saturating_sub(scale as usize) * 4].chunks_exact_mut(4) {
            pixel[..3].copy_from_slice(&tone);
        }
    }
    seed_toolbar_backdrop(&mut p, layout, scale, state.dark);
    paint_content(&mut p, layout, state, pal, scale);
    // Draw bounded color dots inside the actual visible item geometry.
    // Do not overlap header/toolbar/rail or cover hidden rows.
    for (i,colors) in &layout.tags{
        if *i>=state.entries.len()||colors.is_empty(){continue;}
        let r=layout.entry(*i);let count=colors.len().min(7);
        let (x,y)=if layout.style==ViewStyle::Grid||layout.style==ViewStyle::Gallery{
            (r.x+r.w-8.-count as f32*7.,r.y+6.)
        }else if layout.style==ViewStyle::Column{
            (r.x+r.w-19.-count as f32*7.,r.y+r.h*0.5-3.)
        }else{(list_columns(layout,r)[1]-6.-count as f32*7.,r.y+r.h*0.5-3.)};
        if (layout.style==ViewStyle::Grid||layout.style==ViewStyle::Gallery||x>=r.x+32.)
            && x>=layout.rail&&y>=layout.body_visible_top()&&y+6.<=layout.body_end
            && x+count as f32*7.<=if layout.style==ViewStyle::Gallery{layout.gallery_right()}else{layout.w as f32}{
            for (j,c) in colors.iter().take(count).enumerate(){p.fill(Box2::at(x+j as f32*7.,y,6.,6.),3.,rgb(*c));}
        }
    }
    paint_glass(&mut p, layout, scale, state, cache);
    paint_chrome(&mut p, layout, state, pal, scale, fonts);
    paint_panel(&mut p, layout, state, pal, scale, &mut cache.quick_look, &mut cache.toolbar_menu);
    if let Some(group) = state.group_copy {
        paint_group_copy(&mut p, layout, state, group, pal, scale);
    }
    p.finish_window()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_sidebar_scroll_reaches_all_tag_smart_and_pin_rows(){
        let make=|scroll|Layout::new(708,413,ViewStyle::Grid,0,0.).with_storage(true,false)
            .with_organizer(true,(0..8).map(|i|(format!("Folder {i}"),false)).collect(),vec![])
            .with_sidebar_sections(true,true,vec!["Saved".into()],scroll);
        let max=make(0.).sidebar_max_scroll();
        let mut seen=Vec::new();
        for scroll in (0..=max.ceil() as usize).step_by(10).chain(std::iter::once(max.ceil() as usize)){
            let l=make(scroll as f32);
            for (hit,r) in l.favorite_slots().into_iter().chain(l.section_slots()){
                // Partial rows stay painted and clickable in the visible
                // viewport, never in the titlebar or below the clip.
                let clip=l.sidebar_clip(r).expect("intersecting visible row");
                assert!(clip.y>=HEADER_HEIGHT&&clip.y+clip.h<=409.);
                assert_eq!(l.hit((f64::from(clip.x+clip.w/2.),f64::from(clip.y+clip.h/2.))),Some(hit));
                if !seen.contains(&hit){seen.push(hit);}
            }
        }
        for i in 0..8{assert!(seen.contains(&Hit::Favorite(i)));}
        for i in 0..7{assert!(seen.contains(&Hit::TagCollection(i)));}
        assert!(seen.contains(&Hit::SmartFolder(0)));
        assert!(!seen.contains(&Hit::ManageFavorites)&&!seen.contains(&Hit::ManageSmartFolders));
    }
    #[test]
    fn collapsed_sidebar_reflows_without_hidden_hits(){
        let make=|mask,scroll| Layout::new(708,413,ViewStyle::Grid,0,0.)
            .with_storage(true,false)
            .with_organizer(true,vec![("Pinned folder".into(),false)],vec![])
            .with_sidebar_sections(true,true,vec!["Saved".into()],scroll)
            .with_sidebar_state(mask,0);
        let all=make(0,0.);
        let collapsed=make(SidebarSection::Favorites.bit()|SidebarSection::Locations.bit()|SidebarSection::Tags.bit(),10000.);
        assert!(collapsed.sidebar_scroll()<=collapsed.sidebar_max_scroll());
        assert!(collapsed.sidebar_max_scroll()<all.sidebar_max_scroll());
        assert!(collapsed.favorite_slots().is_empty());
        assert!(collapsed.section_slots().is_empty());
        let sections=collapsed.section_headers();
        for(section,_,r) in sections {
            let rr=collapsed.sidebar_clip(r).unwrap();
            assert_eq!(collapsed.hit((rr.x as f64+4.,(rr.y+rr.h/2.) as f64)),Some(Hit::SidebarSection(section)));
        }
        let blank=make(0,79.);
        let partial=blank.section_headers().into_iter().find(|(_,_,r)|r.y<HEADER_HEIGHT&&r.y+r.h>HEADER_HEIGHT);
        if let Some((section,_,r))=partial{
            assert_eq!(blank.hit((10.,f64::from((HEADER_HEIGHT+r.y+r.h)/2.))),Some(Hit::SidebarSection(section)));
        }
    }
    #[test]
    fn merged_favorites_drop_zero_pins_and_saved_searches_share_section(){
        let make=|pins:Vec<(String,bool)>,mask| Layout::new(708,413,ViewStyle::Grid,0,0.)
            .with_storage(true,false)
            .with_organizer(true,pins,vec![])
            .with_sidebar_sections(true,true,vec!["Saved".into()],0.)
            .with_sidebar_state(mask,0);
        let empty=make(vec![],0);
        assert_eq!(empty.favorite_drop_at((80.,168.)).map(|(gap,_)|gap),Some(0));
        assert_eq!(empty.favorite_slots().len(),0);
        assert_eq!(empty.hit((80.,178.)),Some(Hit::SmartFolder(0)));
        let open=make(vec![("A".into(),false),("B".into(),true)],0);
        assert_eq!(open.hit((80.,178.)),Some(Hit::Favorite(0)));
        assert_eq!(open.hit((80.,202.)),Some(Hit::Favorite(1)));
        assert_eq!(open.hit((80.,226.)),Some(Hit::SmartFolder(0)));
        assert_eq!(open.locations_top(),266.);
        let headers=open.section_headers();
        assert_eq!(headers.iter().map(|(s,_,_)|*s).collect::<Vec<_>>(),
            vec![SidebarSection::Favorites,SidebarSection::Locations,SidebarSection::Tags]);
        assert_eq!(open.favorite_drop_at((80.,216.)).map(|(gap,_)|gap),Some(2));
        assert!(open.favorite_drop_at((80.,252.)).is_none());
        let closed=make(vec![("A".into(),false),("B".into(),false)],SidebarSection::Favorites.bit());
        assert!(closed.favorite_slots().is_empty());
        assert!(closed.section_slots().iter().all(|(h,_)|!matches!(h,Hit::SmartFolder(_))));
        assert!(closed.favorite_drop_at((80.,168.)).is_none());
        assert_eq!(closed.locations_top(),94.);
    }
    #[test]
    fn sidebar_clipped_raster_and_overlay_both_themes_and_dpr(){
        let Ok(fonts)=Fonts::load()else{return};
        let make=|scroll,indicator|Layout::new(708,413,ViewStyle::Grid,0,0.)
            .with_storage(true,false)
            .with_organizer(true,(0..8).map(|i|(format!("Folder {i}"),false)).collect(),vec![])
            .with_sidebar_sections(true,true,(0..8).map(|i|format!("Smart {i}")).collect(),scroll)
            .with_sidebar_state(0,indicator)
            .with_virtual_sidebar_selection(Some(Hit::TagCollection(0)));
        let initial=make(0.,0);
        // Position a red dot across the top clip: the bottom half remains visible.
        let scroll=initial.smart_top()+8.-HEADER_HEIGHT;
        let hidden=make(scroll,0);
        assert!((hidden.sidebar_scroll()-scroll).abs()<1.);
        let shown=make(scroll,255);
        let fading=make(scroll,128);
        assert_eq!(hidden.hit((17.,HEADER_HEIGHT as f64+2.)),Some(Hit::SmartFolder(0)));
        for dark in [false,true]{
            for scale in [1,2]{
                let state=ViewState{
                    dark,focused:true,window_active:true,maximized:false,hover:None,
                    location:Sidebar::Home,title:"Красный",entries:&[],selected:None,multi_selection:&[],
                    inline_edit:None,back:true,forward:false,search:None,panel:None,preview_content:None,
                    open_status:None,group_copy:None,
                };
                // Opaque widget glyphs must be painted against the actual
                // backdrop, not transparent black. Compare the clipped rail
                // against direct opaque paint at identical coordinates.
                let pal=ChromePalette::new(dark);
                let mut direct=Painter::new(708,413,scale,&fonts).unwrap();
                direct.window_chrome(pal,hidden.rail);
                paint_sidebar(&mut direct,&hidden,&state,pal,scale);
                let direct=direct.finish();
                let mut composed=Painter::new(708,413,scale,&fonts).unwrap();
                composed.window_chrome(pal,hidden.rail);
                paint_chrome(&mut composed,&hidden,&state,pal,scale,&fonts);
                let composed=composed.finish();
                for y in 54*scale..409*scale{
                    for x in 8*scale..145*scale{assert_eq!(direct.pixel(x,y),composed.pixel(x,y),"clipped glyph differs from normal opaque rail at {scale}x ({x},{y})");}
                }
                let mut cache=GlassCache::default();
                let top=render(&initial,scale,&fonts,&state,&mut cache).unwrap();
                let idle=render(&hidden,scale,&fonts,&state,&mut cache).unwrap();
                let active=render(&shown,scale,&fonts,&state,&mut cache).unwrap();
                let middle=render(&fading,scale,&fonts,&state,&mut cache).unwrap();
                assert!((54*scale..409*scale).any(|y|(143*scale..146*scale).any(|x|{
                    let a=idle.pixel(x,y).unwrap().red();
                    let b=active.pixel(x,y).unwrap().red();
                    let c=middle.pixel(x,y).unwrap().red();
                    a.min(b)<c&&c<a.max(b)
                })),"fade opacity must produce intermediate actual pixels");
                let edge=HEADER_HEIGHT as u32*scale;
                for y in 0..edge {
                    for x in 5*scale..145*scale {assert_eq!(idle.pixel(x,y),top.pixel(x,y),"sidebar escaped titlebar clip");}
                }
                assert!((edge..edge+10*scale).any(|y|(12*scale..23*scale).any(|x|idle.pixel(x,y)!=top.pixel(x,y))),
                    "partial smart row wasn't rendered");
                assert!((edge..409*scale).any(|y|(143*scale..146*scale).any(|x|idle.pixel(x,y)!=active.pixel(x,y))),
                    "overlay did not appear at {scale}x");
                for y in 0..413*scale {
                    for x in 148*scale..708*scale {assert_eq!(idle.pixel(x,y),active.pixel(x,y),"indicator changed content pane");}
                }
            }
        }
    }
    #[test]
    fn favorite_slots_fit_and_share_hit_geometry(){
        for (w,h) in [(380,230),(708,413),(1000,670)]{
            let l=Layout::new(w,h,ViewStyle::Grid,0,0.).with_storage(true,false)
                .with_organizer(true,(0..8).map(|i|(format!("Folder {i}"),false)).collect(),vec![]);
            for (hit,r) in l.favorite_slots(){
                let rr=l.sidebar_clip(r).unwrap();
                assert!(rr.y+rr.h<=h as f32&&rr.x+rr.w<=l.rail);
                assert_eq!(l.hit((f64::from(rr.x+rr.w/2.),f64::from(rr.y+rr.h/2.))),Some(hit));
            }
        }
    }
    #[test]
    fn thumbnail_requests_use_existing_visible_grid_icon_box_only() {
        for (w, h) in [(708, 413), (390, 300), (1000, 670)] {
            for scroll in [0., 200., 2000.] {
                let layout = Layout::new(w, h, ViewStyle::Grid, 180, scroll);
                let (iw, ih) = grid_icon_size(&layout);
                let mut count = 0;
                for i in 0..180 {
                    let b = layout.grid_icon_box(i);
                    let intersects = b.y + b.h > layout.body_visible_top()
                        && b.y < layout.body_end
                        && b.x + b.w > layout.rail
                        && b.x < w as f32;
                    let visible = layout.visible_thumbnail_box(i);
                    assert_eq!(visible.is_some(), intersects);
                    if let Some(actual) = visible {
                        count += 1;
                        assert_eq!((actual.x, actual.y, actual.w, actual.h), (b.x, b.y, iw, ih));
                    }
                }
                assert!(count > 0 && count < 180);
                assert!(layout.visible_thumbnail_box(180).is_none());
                let list = Layout::new(w, h, ViewStyle::List, 180, scroll);
                assert!((0..180).all(|i| list.visible_thumbnail_box(i).is_none()));
            }
        }
    }

    #[test]
    fn copy_conflict_escapes_raw_name_and_has_no_replace_control() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt as _;
        let name = OsString::from_vec(vec![b'a', b'\\', 0xff]);
        assert_eq!(escaped_copy_name(&name), "a\\\\\\xff");
        for (width, height) in [(708, 413), (380, 230)] {
            let l = Layout::new(width, height, ViewStyle::Grid, 1, 0.);
            let panel = l.copy_conflict_bounds();
            let buttons = l.copy_conflict_buttons();
            assert_eq!(
                buttons.map(|b| b.0),
                [CopyControl::KeepBoth, CopyControl::Stop, CopyControl::Skip]
            );
            assert!(
                buttons
                    .windows(2)
                    .all(|pair| pair[0].1.x + pair[0].1.w < pair[1].1.x)
            );
            for (action, r) in buttons {
                assert!(r.x > panel.x && r.x + r.w < panel.x + panel.w);
                assert_eq!(
                    l.hit_copy_conflict((f64::from(r.x + r.w / 2.), f64::from(r.y + r.h / 2.))),
                    Some(action)
                );
            }
            assert_eq!(l.hit_copy_conflict((12., 40.)), None);
        }
    }

    #[test]
    fn multiple_selection_reuses_single_item_pixels_at_both_device_scales() {
        let Ok(fonts) = Fonts::load() else { return };
        let entries = [
            EntryView {
                name: "Альфа.txt",
                modified: "",
                size: "13 Б",
                artwork: EntryArtwork::legacy("Альфа.txt", false),
                thumbnail: None,
            },
            EntryView {
                name: "Бета",
                modified: "",
                size: "",
                artwork: EntryArtwork::legacy("Бета", true),
                thumbnail: None,
            },
            EntryView {
                name: "Гамма.txt",
                modified: "",
                size: "8 Б",
                artwork: EntryArtwork::legacy("Гамма.txt", false),
                thumbnail: None,
            },
        ];
        for dark in [false, true] {
            for focused in [false, true] {
                for scale in [1, 2] {
                    for style in [ViewStyle::Grid, ViewStyle::List] {
                        let l = Layout::new(708, 413, style, entries.len(), 0.);
                        let render = |selected, multi_selection| {
                            let s = ViewState {
                                dark,
                                focused,
                                window_active: focused,
                                maximized: false,
                                hover: None,
                                location: Sidebar::Home,
                                title: "Домой",
                                entries: &entries,
                                selected,
                                multi_selection,
                                inline_edit: None,
                                back: false,
                                forward: false,
                                search: None,
                                panel: None,
                                preview_content: None,
                                open_status: None,
                                group_copy: None,
                            };
                            let mut p = Painter::new(708, 413, scale, &fonts).unwrap();
                            let pal = ChromePalette::new(dark);
                            p.window_chrome(pal, l.rail);
                            paint_content(&mut p, &l, &s, pal, scale);
                            p.finish()
                        };
                        let multi = render(None, &[0, 2]);
                        for (i, expected) in [
                            (0, render(Some(0), &[])),
                            (1, render(None, &[])),
                            (2, render(Some(2), &[])),
                        ] {
                            let r = l.entry(i);
                            let factor = scale as f32;
                            for y in
                                (r.y * factor).ceil() as u32..((r.y + r.h) * factor).floor() as u32
                            {
                                for x in (r.x * factor).ceil() as u32
                                    ..((r.x + r.w) * factor).floor() as u32
                                {
                                    assert_eq!(
                                        multi.pixel(x, y),
                                        expected.pixel(x, y),
                                        "{i}: {style:?} dark={dark}, focused={focused}, scale={scale} at {x},{y}"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn multiple_selection_toolbar_preview_can_light_up() {
        let Ok(fonts) = Fonts::load() else { return };
        let l = Layout::new(708, 413, ViewStyle::Grid, 2, 0.);
        for dark in [false, true] {
            for scale in [1, 2] {
                let draw = |hover, multi_selection| {
                    let s = ViewState {
                        dark,
                        focused: true,
                        window_active: true,
                        maximized: false,
                        hover,
                        location: Sidebar::Home,
                        title: "Домой",
                        entries: &[],
                        selected: Some(0),
                        multi_selection,
                        inline_edit: None,
                        back: false,
                        forward: false,
                        search: None,
                        panel: None,
                        preview_content: None,
                        open_status: None,
                        group_copy: None,
                    };
                    let mut p = Painter::new(708, 66, scale, &fonts).unwrap();
                    paint_toolbar(&mut p, &l, &s, scale);
                    p.finish()
                };
                let multi = draw(None, &[0, 1]);
                let hover = draw(Some(Hit::Preview), &[0, 1]);
                let single = draw(Some(Hit::Preview), &[]);
                assert_ne!(multi.data(), hover.data());
                assert_eq!(hover.data(), single.data());
            }
        }
    }

    #[test]
    fn filename_editor_paints_only_the_item_slot_and_preserves_extension_treatment() {
        let Ok(fonts) = Fonts::load() else { return };
        let text = "Ёлка.txt";
        let prefix = "Ёлка".len();
        assert_eq!(char_floor(text, 1), 0);
        let e = EntryView {
            name: text,
            modified: "",
            size: "",
            artwork: EntryArtwork::legacy(text, false),
            thumbnail: None,
        };
        let entries = [e; 8];
        for scale in [1, 2] {
            for dark in [false, true] {
                for style in [ViewStyle::Grid, ViewStyle::List] {
                    let layout = Layout::new(708, 413, style, entries.len(), 0.);
                    let index = if style == ViewStyle::Grid {
                        layout.columns() + 1
                    } else {
                        2
                    };
                    let state = ViewState {
                        dark,
                        focused: true,
                        window_active: true,
                        maximized: false,
                        hover: None,
                        location: Sidebar::Home,
                        title: "Домой",
                        entries: &entries,
                        selected: Some(index),
                        multi_selection: &[],
                        inline_edit: None,
                        back: false,
                        forward: false,
                        search: None,
                        panel: None,
                        preview_content: None,
                        open_status: None,
                        group_copy: None,
                    };
                    let mut cache = GlassCache::default();
                    let rest = render(&layout, scale, &fonts, &state, &mut cache).unwrap();
                    let editing = ViewState {
                        inline_edit: Some(InlineEditView {
                            visible_index: index,
                            text,
                            selection: (0, prefix),
                        }),
                        ..state
                    };
                    let active = render(&layout, scale, &fonts, &editing, &mut cache).unwrap();
                    let r = layout.entry(index);
                    let top = if style == ViewStyle::Grid {
                        r.y + 61.
                    } else {
                        r.y + 2.
                    };
                    let target_left = if style == ViewStyle::Grid {
                        r.x
                    } else {
                        r.x + 30.
                    };
                    let target_width = if style == ViewStyle::Grid { r.w } else { 92. };
                    let at = |im: &Pixmap, x, y| im.pixel(x, y).unwrap();
                    assert_eq!(
                        at(&rest, 95 * scale, 25 * scale),
                        at(&active, 95 * scale, 25 * scale)
                    );
                    let mut seen = (false, false);
                    for y in (top * scale as f32) as u32..((top + 25.) * scale as f32) as u32 {
                        for x in (target_left * scale as f32) as u32
                            ..((target_left + target_width) * scale as f32) as u32
                        {
                            let p = at(&active, x, y);
                            let p = [p.red(), p.green(), p.blue()];
                            seen.0 |= p == color(dark, 0xadcefa, 0x3e619c);
                            seen.1 |= p == color(dark, 0xffffff, 0x24262e);
                        }
                    }
                    assert_eq!(seen, (true, true), "{style:?} {scale}× dark={dark}");
                    assert_ne!(rest.data(), active.data());
                }
            }
        }
    }

    #[test]
    fn filename_editor_keeps_localized_default_and_clickable_utf8_caret() {
        let Ok(fonts) = Fonts::load() else { return };
        let name = "папка без названия";
        for scale in [1, 2] {
            for width in [390, 708] {
                let layout = Layout::new(width, 413, ViewStyle::Grid, 4, 0.);
                let state = InlineEditView {
                    visible_index: 2,
                    text: name,
                    selection: (0, name.len()),
                };
                let p = Painter::new(1, 1, scale, &fonts).unwrap();
                let slot = inline_slot(&layout, layout.entry(state.visible_index), name, &p);
                let visible = inline_visible_text(&p, state, slot);
                assert_eq!((visible.from, visible.until), (0, name.len()));
                let y = f64::from(slot.area.y + slot.area.h * 0.5);
                let first_char = "п".len();
                let x = visible.ink_x(&p, name, slot.fs, first_char);
                assert_eq!(
                    layout.inline_editor_caret(state, (f64::from(x), y), &fonts, scale),
                    Some(first_char)
                );
                assert_eq!(
                    layout.inline_editor_caret(state, (1., y), &fonts, scale),
                    None
                );
            }
        }
    }

    #[test]
    fn filename_editor_reveals_offscreen_rows_without_moving_visible_rows() {
        for style in [ViewStyle::Grid, ViewStyle::List] {
            let l = Layout::new(708, 413, style, 60, 0.);
            assert_eq!(l.reveal_entry_scroll(1), 0.);
            assert_eq!(l.reveal_entry_scroll(100), 0.);
            let scroll = l.reveal_entry_scroll(59);
            assert!(scroll > 0.);
            let l = Layout::new(708, 413, style, 60, scroll);
            let r = l.entry(59);
            assert!(r.y >= l.body_visible_top() && r.y + r.h <= l.body_end + 0.01);
            assert_eq!(l.reveal_entry_scroll(59), scroll);
            let back = l.reveal_entry_scroll(1);
            assert!(back < scroll);
            let earlier = Layout::new(708, 413, style, 60, back);
            assert!(earlier.entry(1).y >= earlier.body_visible_top());
        }
    }

    #[test]
    fn files_toolbar_paints_measured_capsules_title_and_focus_at_both_dprs() {
        let Ok(fonts) = Fonts::load() else { return };
        let layout = Layout::new(708, 413, ViewStyle::Grid, 0, 0.);
        let hit = layout.controls();
        let visual = visual_toolbar_controls(&layout);
        assert_eq!((hit[0].1.x, hit[0].1.y, hit[0].1.w), (160., 10., 35.));
        assert_eq!(
            (visual[0].1.x, visual[0].1.y, visual[0].1.w),
            (161., 11., 35.)
        );
        assert_eq!(
            (visual[6].1.x, visual[6].1.y, visual[6].1.w),
            (660., 11., 35.)
        );
        assert_eq!(layout.hit((175., 25.)), Some(Hit::Back));
        assert_eq!(layout.hit((676., 26.)), Some(Hit::Search));
        for scale in [1, 2] {
            for dark in [false, true] {
                let state = ViewState {
                    dark,
                    focused: true,
                    window_active: true,
                    maximized: false,
                    hover: None,
                    location: Sidebar::Home,
                    title: "Домой",
                    entries: &[],
                    selected: None,
                    multi_selection: &[],
                    inline_edit: None,
                    back: true,
                    forward: false,
                    search: None,
                    panel: None,
                    preview_content: None,
                    open_status: None,
                    group_copy: None,
                };
                let mut cache = GlassCache::default();
                let top = render(&layout, scale, &fonts, &state, &mut cache).unwrap();
                let do_focus = ViewState {
                    search: Some(""),
                    ..state
                };
                let active_layout = Layout::new(708, 413, ViewStyle::Grid, 0, 0.)
                    .with_search_expanded(true);
                let focused = render(&active_layout, scale, &fonts, &do_focus, &mut cache).unwrap();
                let at = |im: &Pixmap, x, y| im.pixel(x * scale, y * scale).unwrap();
                let after = at(&focused, 677, 11);
                if dark {
                    let idle_search = ViewState { search: None, ..do_focus };
                    let unfocused = render(&active_layout, scale, &fonts, &idle_search, &mut cache).unwrap();
                    assert_eq!(after, at(&unfocused, 677, 11));
                } else {
                    assert!(after.blue() > after.red() + 80);
                }
                assert!(
                    (239..295).any(|x| (23..34).any(|y| {
                        let q = at(&top, x, y);
                        let bg = at(&top, x, 18);
                        if dark { q.red() > bg.red().saturating_add(70) }
                        else { q.red().saturating_add(70) < bg.red() }
                    })),
                    "text-only title missing at {scale}×"
                );
                assert!(
                    (669..685).any(|x| (23..35).any(|y| at(&top, x, y) != at(&top, 688, y))),
                    "15px search glyph missing at {scale}×"
                );
            }
        }
    }

    #[test]
    fn quick_look_blurs_only_local_card_and_keeps_soft_shadow_and_cache() {
        for dark in [false, true] {
            let mut base = Pixmap::new(300, 250).unwrap();
            for (i, pixel) in base.data_mut().chunks_exact_mut(4).enumerate() {
                let tone = if i % 300 < 150 { 75 } else { 175 };
                pixel.copy_from_slice(&[tone, tone, tone, 255]);
            }
            let mut got = base.clone();
            let card = Box2::at(77., 66., 145., 90.);
            let mut cache = QuickLookBackdrop::default();
            quick_look_backdrop(&mut got, card, 1, dark, &mut cache);
            let val = |pix: &Pixmap, x: usize, y: usize| pix.data()[(y * 300 + x) * 4];
            assert_eq!(val(&got, 150, 20), val(&base, 150, 20));
            assert!(val(&got, 145, 110) > 100 && val(&got, 155, 110) < 147);
            let levels: Vec<_> = (158..192).map(|y| val(&got, 160, y)).collect();
            assert!(levels.windows(2).all(|ab| ab[0] <= ab[1]));
            assert!(levels.windows(2).filter(|ab| ab[0] != ab[1]).count() > 10);
            let key = cache.key.unwrap();
            let mut repeat = base;
            quick_look_backdrop(&mut repeat, card, 1, dark, &mut cache);
            assert_eq!(cache.key, Some(key));
            assert_eq!(repeat.data(), got.data());
        }
    }

    #[test]
    fn quick_look_keeps_bitmap_aspect_and_uses_visual_close_bounds() {
        let l = Layout::new(708, 413, ViewStyle::Grid, 0, 0.);
        let image = PreviewContent::Image(Pixmap::new(800, 400).unwrap());
        let r = l.quick_look_bounds(Some(&image));
        assert_eq!((r.w, r.h), (590., 240.));
        let stage = Box2::at(15., 22., 500., 160.);
        let dst = image_fit(stage, 800, 400);
        assert_eq!((dst.x, dst.y, dst.w, dst.h), (105., 22., 320., 160.));
        let close = Layout::quick_look_close(r);
        assert_eq!(
            l.hit_quick_look(
                (f64::from(close.x + 5.), f64::from(close.y + 5.)),
                Some(&image)
            ),
            Some(Hit::ClosePanel)
        );
        assert_eq!(l.hit_quick_look((70., 170.), Some(&image)), None);
        assert_eq!(
            l.hit_quick_look((10., 170.), Some(&image)),
            Some(Hit::ClosePanel)
        );
        let text = PreviewContent::Text(vec!["Hello".into()]);
        assert_eq!(l.quick_look_bounds(Some(&text)).h, 209.);
    }

    #[test]
    fn hit_geometry_tracks_scroll_without_hitting_hidden_rows() {
        let l = Layout::new(890, 500, ViewStyle::List, 60, 160.);
        assert_eq!(l.rail, (890_f32 * 0.188).clamp(148., 170.));
        assert_eq!(l.body_visible_top(), 81.);
        assert_eq!(l.hit((340., 58.)), Some(Hit::Sort(SortKey::Name)));
        assert_eq!(l.hit((340., 87.)), Some(Hit::Entry(6)));
        assert_eq!(l.hit((20., 24.)), Some(Hit::Chrome(ChromeHit::Close)));
        assert_eq!(l.hit((30., 98.)), Some(Hit::Sidebar(Sidebar::Desktop)));
        let grid = Layout::new(890, 500, ViewStyle::Grid, 100, 0.);
        assert_eq!(grid.columns(), 7);
        assert_eq!(grid.hit((202., 80.)), Some(Hit::Entry(0)));
        assert!(grid.max_scroll() > 500.);
    }

    #[test]
    fn list_header_clicks_match_painted_columns_at_all_widths() {
        for w in [320, 560, 640, 708, 890] {
            let layout = Layout::new(w, 413, ViewStyle::List, 40, 125.);
            let headers = layout.headers();
            assert_eq!(
                headers.len(),
                if w <= 560 {
                    2
                } else if w <= 700 {
                    3
                } else {
                    4
                }
            );
            for (key, _, r) in headers {
                let point = ((r.x + r.w / 2.) as f64, (r.y + r.h / 2.) as f64);
                assert_eq!(layout.hit(point), Some(Hit::Sort(key)));
                assert!(!layout.contains_contents(point));
            }
        }
    }

    #[test]
    fn wide_mode_buttons_and_gallery_visible_hits_share_geometry() {
        for w in [708, 890, 900, 1000, 1440] {
            let l = Layout::new(w, 413, ViewStyle::Gallery, 20, 23.);
            let original = l.controls();
            let extra = l.extra_mode_controls();
            assert_eq!(extra.len(), 2);
            {
                assert!(original[2].1.x >= original[1].1.x + original[1].1.w);
                assert!(extra[1].1.x + extra[1].1.w <= original[4].1.x);
                for (hit, b) in extra {
                    assert_eq!(
                        l.hit(((b.x + b.w / 2.) as f64, (b.y + b.h / 2.) as f64)),
                        Some(hit)
                    );
                }
            }
            let row = l.entry(0);
            assert!(row.x < l.rail && row.x + row.w > l.rail);
            assert_eq!(
                l.hit(((l.rail + 2.) as f64, (row.y + row.h / 2.) as f64)),
                None
            );
            let next = l.entry(1);
            assert_eq!(
                l.hit(((next.x + next.w / 2.) as f64, (next.y + next.h / 2.) as f64)),
                Some(Hit::Entry(1))
            );
        }
    }

    #[test]
    fn toolbar_modes_remain_ordered_and_more_reachable_at_all_widths() {
        for w in [320, 380, 560, 640, 680, 708, 890, 900, 1000, 1440] {
            let l = Layout::new(w, 413, ViewStyle::Grid, 20, 0.);
            let c = l.controls();
            let extra = l.extra_mode_controls();
            assert_eq!((c[2].0,c[3].0),(Hit::Grid,Hit::List));
            assert_eq!(extra.len(), if l.has_direct_modes() {2} else {0});
            assert!(c[2].1.x >= c[1].1.x + c[1].1.w);
            assert!(c[2].1.x + c[2].1.w <= c[3].1.x);
            for (hit,r) in c.into_iter().chain(extra).chain(l.extra_action_controls()) {
                if r.w > 0. {
                    assert_eq!(l.hit(((r.x+r.w/2.) as f64,(r.y+r.h/2.) as f64)),Some(hit));
                }
            }
        }
    }

    #[test]
    fn tabs_use_same_hit_and_paint_slots_without_covering_entries() {
        let tabs = vec![(11,"Home".into(),false),(22,"Pictures".into(),true),(33,"Music".into(),false)];
        for w in [320,708,1000] {
            for style in [ViewStyle::Grid,ViewStyle::List,ViewStyle::Column,ViewStyle::Gallery] {
                let original = Layout::new(w,413,style,60,0.);
                let single = Layout::new(w,413,style,60,0.)
                    .with_tabs(vec![(11,"Home".into(),true)]);
                assert_eq!(original.body_y,single.body_y);
                assert_eq!(original.max_scroll,single.max_scroll);
                assert!(single.tab_slots().is_empty());
                let l = Layout::new(w,413,style,60,0.).with_tabs(tabs.clone());
                let slots = l.tab_slots();
                assert!(slots.iter().any(|(i,_,_)|*i==1));
                for (i,r,c) in slots {
                    let p=((r.x+r.w-4.) as f64,(r.y+r.h/2.) as f64);
                    assert_eq!(l.hit(p),Some(Hit::Tab(tabs[i].0)));
                    assert!(!l.contains_contents(p));
                    assert_eq!(l.hit(((c.x+c.w/2.) as f64,(c.y+c.h/2.) as f64)),Some(Hit::CloseTab(tabs[i].0)));
                }
                let b=l.new_tab_button().unwrap();
                assert_eq!(l.hit(((b.x+b.w/2.) as f64,(b.y+b.h/2.) as f64)),Some(Hit::NewTab));
                assert!(l.body_visible_top() >= HEADER_HEIGHT+28.);
                if style == ViewStyle::List {
                    assert_eq!(l.headers()[0].2.y,HEADER_HEIGHT+28.);
                }
            }
        }
    }

    #[test]
    fn tabs_and_gallery_panel_rasterize_in_both_themes_and_device_scales() {
        let Ok(fonts) = Fonts::load() else { return };
        let entries = [EntryView { name: "Example.png", modified: "25.12.2026", size: "278 Б",
            artwork: EntryArtwork::legacy("Example.png", false), thumbnail: None }];
        let l = Layout::new(708,413,ViewStyle::Gallery,1,0.).with_current(Some(0))
            .with_tabs(vec![(1,"Home".into(),false),(2,"Pictures".into(),true)]);
        let info=l.gallery_info().unwrap();
        for dark in [false,true] {
            for scale in [1,2] {
                let state = ViewState { dark, focused:true, window_active:true, maximized:false,
                    hover:None, location:Sidebar::Home, title:"Pictures", entries:&entries,
                    selected:Some(0), multi_selection:&[], inline_edit:None, back:false, forward:false,
                    search:None, panel:None, preview_content:None, open_status:None, group_copy:None };
                let image=render(&l,scale,&fonts,&state,&mut GlassCache::default()).unwrap();
                assert_eq!((image.width(),image.height()),(708*scale,413*scale));
                let sample=|x:f32,y:f32| {
                    let i=((y*scale as f32) as usize*image.width() as usize+(x*scale as f32) as usize)*4;
                    &image.data()[i..i+4]
                };
                let slots=l.tab_slots();
                assert_ne!(sample(slots[0].1.x+25.,slots[0].1.y+3.),
                           sample(slots[1].1.x+25.,slots[1].1.y+3.));
                let expected=if dark {[0x29,0x2b,0x30,255]}else{[0xf0,0xf0,0xf1,255]};
                assert_eq!(sample(info.x+info.w-7.,info.y+info.h-7.),&expected);
            }
        }
    }

    #[test]
    fn gallery_metadata_does_not_steal_thumbnail_hits_or_scroll() {
        for w in [708,1000] {
            let l = Layout::new(w,413,ViewStyle::Gallery,60,0.);
            let info=l.gallery_info().unwrap();
            assert!(l.gallery_stage().x+l.gallery_stage().w <= info.x);
            assert!(l.hit(((info.x+info.w/2.) as f64,(info.y+info.h/2.) as f64)).is_none());
            assert!(!l.contains_contents(((info.x+info.w/2.) as f64,(info.y+info.h/2.) as f64)));
            let end=Layout::new(w,413,ViewStyle::Gallery,60,l.reveal_entry_scroll(59));
            let box_=end.entry(59);
            assert_eq!(end.hit(((box_.x+box_.w/2.) as f64,(box_.y+box_.h/2.) as f64)),Some(Hit::Entry(59)));
            assert!(end.visible_thumbnail_box(59).is_some());
        }
    }

    #[test]
    fn v41_action_capsules_and_read_only_panel_hits_share_geometry() {
        let l = Layout::new(708, 413, ViewStyle::Grid, 10, 0.);
        for (x, hit) in [
            (358.5, Hit::Grid),
            (393.5, Hit::List),
            (428.5, Hit::Column),
            (463.5, Hit::Gallery),
            (512., Hit::ToolbarSort),
            (561.25, Hit::Preview),
            (597., Hit::ToolbarTags),
            (632.75, Hit::More),
            (676.5, Hit::Search),
        ] {
            assert_eq!(l.hit((x, 27.)), Some(hit));
        }
        for (y, hit) in [
            (62., Hit::Preview),
            (88., Hit::Details),
            (118., Hit::Search),
        ] {
            assert_eq!(l.hit_overlay((500., y), true, false), Some(hit));
        }
        assert_eq!(
            l.hit_overlay((200., 90.), true, false),
            Some(Hit::ClosePanel)
        );
        assert_eq!(l.hit_overlay((354., 190.), false, true), None);
        assert_eq!(
            l.hit_overlay((20., 190.), false, true),
            Some(Hit::ClosePanel)
        );
    }

    fn sample_sections()->Vec<GroupSection>{
        vec![GroupSection{start:0,end:3,label:"Папки".into()},
            GroupSection{start:3,end:9,label:"Текстовый документ".into()},
            GroupSection{start:9,end:11,label:"Изображение".into()}]
    }

    #[test]
    fn grouped_views_share_geometry_scroll_and_exclude_headers_from_hits(){
        for w in [390,708,1000] {for style in [ViewStyle::Grid,ViewStyle::List,ViewStyle::Column,ViewStyle::Gallery]{
            let make=|scroll|Layout::new(w,413,style,11,scroll).with_groups(GroupKey::Kind,sample_sections());
            let flat=Layout::new(w,413,style,11,0.);
            let top=make(0.);
            assert!(!top.groups.is_empty());
            assert!(top.max_scroll()>=flat.max_scroll());
            // All entries have a reachable, actual clickable rect, with no
            // inserted header occupying an index.
            for i in 0..11{
                let l=make(top.reveal_entry_scroll(i));
                let r=l.entry(i);
                let at=((r.x+r.w*0.5) as f64,(r.y+r.h*0.5) as f64);
                assert_eq!(l.hit(at),Some(Hit::Entry(i)),"{w} {style:?} {i}");
                assert!(l.grouped_entries_in_view().contains(&i));
                let visible=l.grouped_entries_in_view();
                assert!(visible.end<=11);
            }
            for g in &top.groups {
                let r=top.group_header(g);
                let at=((r.x+r.w*0.5) as f64,(r.y+r.h*0.5) as f64);
                if r.x>=top.rail&&r.x+r.w<=w as f32&&r.y>=top.content_top()&&r.y+r.h<top.body_end {
                    assert_eq!(top.hit(at),None,"header must not hit entry {style:?}");
                    assert!(!top.contains_contents(at),"header must not be a mutation target");
                }
            }
        }}
        let l=Layout::new(708,413,ViewStyle::Grid,11,0.).with_groups(GroupKey::Kind,sample_sections());
        assert!(l.columns()>=3);
        assert_eq!(l.vertical_neighbor(1,true),4);
        assert_eq!(l.vertical_neighbor(4,false),1);
        assert_eq!(l.vertical_neighbor(8,true),9);
        assert_eq!(l.vertical_neighbor(10,false),8);
    }

    #[test]
    fn grouped_sections_reflow_with_tabs_and_scroll_without_fake_entries(){
        let sections=sample_sections();
        let tabs=vec![(1,"Home".into(),true),(2,"Other".into(),false)];
        let a=Layout::new(708,413,ViewStyle::List,11,0.).with_groups(GroupKey::Kind,sections.clone());
        let b=Layout::new(708,413,ViewStyle::List,11,0.).with_tabs(tabs.clone()).with_groups(GroupKey::Kind,sections.clone());
        assert_eq!(b.entry(3).y-a.entry(3).y,28.);
        let c=Layout::new(708,413,ViewStyle::List,11,b.max_scroll()).with_tabs(tabs).with_groups(GroupKey::Kind,sections);
        assert_eq!(c.scroll,b.max_scroll());
        assert_eq!(c.entry(10).y,b.entry(10).y-c.scroll);
        let broken=Layout::new(708,413,ViewStyle::List,11,0.).with_groups(GroupKey::Name,
            vec![GroupSection{start:1,end:11,label:"Invalid".into()}]);
        assert!(broken.groups.is_empty());
    }

    #[test]
    fn group_menu_compact_height_all_group_options_have_real_hits(){
        for (w,h) in [(330,230),(708,413),(1000,670)] {
            let l=Layout::new(w,h,ViewStyle::Grid,11,0.).with_toolbar_features(true,true);
            let bounds=l.sort_menu_bounds();
            assert!(bounds.y+bounds.h<=h as f32-7.);
            let rows=l.sort_menu_rows();
            assert_eq!(rows.len(),9);
            for (hit,r) in &rows{
                assert!(r.y>=bounds.y&&r.y+r.h<=bounds.y+bounds.h);
                assert_eq!(l.hit_overlay(((r.x+r.w*0.5) as f64,(r.y+r.h*0.5) as f64),true,false),Some(*hit));
            }
        }
    }

    #[test]
    fn search_motion_intermediate_geometry_stays_disjoint_and_clickable() {
        for width in [320,560,708,768,889,890,1000,1440] {
            let mut previous:Option<f32>=None;
            for frame in 0..=64 {
                let fraction=frame as f32/64.;
                let layout=Layout::new(width,413,ViewStyle::Grid,20,0.).with_search_motion(fraction);
                let c=layout.controls();
                let search=c[6].1;
                if let Some(old)=previous {assert!(search.w>=old);}
                previous=Some(search.w);
                let mut all:Vec<_>=c.into_iter().chain(layout.extra_mode_controls())
                    .chain(layout.extra_action_controls()).filter(|(_,r)|r.w>0.).collect();
                all.sort_by(|a,b|a.1.x.total_cmp(&b.1.x));
                assert!(all.windows(2).all(|p|p[0].1.x+p[0].1.w<=p[1].1.x+0.02),
                    "overlap {width} progress {fraction}");
                for (hit,r) in all {
                    assert_eq!(layout.hit(((r.x+r.w/2.) as f64,(r.y+r.h/2.) as f64)),Some(hit));
                }
            }
        }
    }

    #[test]
    fn search_motion_intermediate_frames_are_distinct_at_both_dprs_and_themes() {
        let Ok(fonts)=Fonts::load() else{return};
        for scale in [1,2] {for dark in [false,true] {
            let state=ViewState {
                dark,focused:true,window_active:true,maximized:false,hover:None,location:Sidebar::Home,
                title:"Домой",entries:&[],selected:None,multi_selection:&[],inline_edit:None,
                back:true,forward:false,search:Some("example"),panel:None,preview_content:None,
                open_status:None,group_copy:None,
            };
            let mut cache=GlassCache::default();
            let mut draw=|f| {
                let layout=Layout::new(708,413,ViewStyle::Grid,0,0.).with_search_motion(f);
                render(&layout,scale,&fonts,&state,&mut cache).unwrap()
            };
            let start=draw(0.);
            let middle=draw(0.5);
            let end=draw(1.);
            assert_ne!(start.data(),middle.data());
            assert_ne!(middle.data(),end.data());
            assert_eq!(middle.data(),draw(0.5).data());
        }}
    }

    #[test]
    fn toolbar_wide_search_expands_with_shared_hit_geometry() {
        for width in [708, 890, 1000, 1440] {
            let idle = Layout::new(width, 500, ViewStyle::Grid, 20, 0.);
            let expanded = Layout::new(width, 500, ViewStyle::Grid, 20, 0.)
                .with_search_expanded(true);
            assert_eq!(idle.controls()[6].1.w, 35.);
            assert!(expanded.controls()[6].1.w >= 150.);
            for layout in [idle, expanded] {
                let c = layout.controls();
                assert_eq!(c[0].1.w + c[1].1.w, 70.);
                assert_eq!(c[2].1.w * 4., if width >= 890 {152.} else {140.});
                assert!(c[2].1.x > c[1].1.x + c[1].1.w);
                for (hit,r) in c.into_iter().chain(layout.extra_mode_controls()).chain(layout.extra_action_controls()) {
                    if r.w > 0. {
                        assert_eq!(layout.hit(((r.x+r.w/2.) as f64,(r.y+r.h/2.) as f64)),Some(hit));
                    }
                }
            }
        }
    }

    #[test]
    fn sort_and_tag_controls_reflow_and_sort_rows_share_hit_geometry() {
        for width in [320,560,708,890,1000,1440] {
            for expanded in [false,true] {
                let l=Layout::new(width,413,ViewStyle::Grid,20,0.)
                    .with_search_expanded(expanded).with_toolbar_features(true,true);
                let mut all:Vec<_>=l.controls().into_iter().chain(l.extra_mode_controls())
                    .chain(l.extra_action_controls()).filter(|(_,r)|r.w>0.).collect();
                all.sort_by(|a,b|a.1.x.total_cmp(&b.1.x));
                assert!(all.windows(2).all(|p|p[0].1.x+p[0].1.w<=p[1].1.x+0.01));
                for (hit,r) in all {
                    assert_eq!(l.hit(((r.x+r.w/2.) as f64,(r.y+r.h/2.) as f64)),Some(hit));
                }
                for (hit,r) in l.sort_menu_rows() {
                    assert_eq!(l.hit_overlay(((r.x+r.w/2.) as f64,(r.y+r.h/2.) as f64),true,false),Some(hit));
                }
                assert_eq!(l.hit_overlay((1.,1.),true,false),Some(Hit::ClosePanel));
                if !l.direct_toolbar_actions() {
                    assert!(l.menu_rows().iter().any(|(hit,_)|*hit==Hit::ToolbarSort));
                    assert!(l.menu_rows().iter().any(|(hit,_)|*hit==Hit::ToolbarTags));
                }
            }
        }
    }

    #[test]
    fn toolbar_popup_glass_blurs_local_background_at_both_dprs() {
        let Ok(fonts)=Fonts::load() else{return};
        for scale in [1,2] {for dark in [false,true] {
            let mut cache=crate::context_menu::ContextBackdrop::default();
            let mut draw=|split| {
                let mut p=Painter::new(320,230,scale,&fonts).unwrap();
                p.fill(Box2::at(0.,0.,320.,230.),0.,[24,35,60]);
                if split {p.fill(Box2::at(160.,0.,160.,230.),0.,[235,178,95]);}
                paint_toolbar_menu_surface(&mut p,Box2::at(85.,45.,150.,132.),dark,scale,&mut cache);
                p.finish()
            };
            let flat=draw(false);
            let split=draw(true);
            let at=|img:&Pixmap,x,y|img.pixel(x*scale,y*scale).unwrap().red();
            assert_eq!(at(&flat,20,110),at(&split,20,110));
            assert!(at(&split,160,110).abs_diff(at(&split,159,110))<20);
            assert!(at(&split,160,110)>at(&flat,160,110)+10);
            assert_eq!(split.data(),draw(true).data());
        }}
    }

    #[test]
    fn toolbar_overflow_menu_keeps_added_actions_inside_compact_window() {
        for (w,h) in [(320,230),(560,230),(708,230),(640,320)] {
            let l=Layout::new(w,h,ViewStyle::Grid,20,0.).with_search_expanded(true);
            let menu=l.panel_bounds(false);
            assert!(menu.y+menu.h <= h as f32-7.);
            for (hit,row) in l.menu_rows() {
                assert!(row.y+row.h <= menu.y+menu.h);
                assert_eq!(l.hit_overlay(((row.x+row.w/2.) as f64,(row.y+row.h/2.) as f64),true,false),Some(hit));
            }
        }
    }

    #[test]
    fn toolbar_scroll_material_has_continuous_reversible_shoulder() {
        assert_eq!(toolbar_scroll_mix(0.), 0.);
        assert_eq!(toolbar_scroll_mix(14.), 0.5);
        assert_eq!(toolbar_scroll_mix(28.), 1.);
        assert_eq!(toolbar_scroll_mix(180.), 1.);
        assert!(toolbar_scroll_mix(1.) < 0.005);
        let values: Vec<_> = (0..=28).map(|x| toolbar_scroll_mix(x as f32)).collect();
        assert!(values.windows(2).all(|p| p[0] < p[1]));
        assert!(values.windows(2).all(|p| p[1]-p[0] < 0.055));
    }

    #[test]
    fn toolbar_material_blends_actual_pixels_without_switching_the_blur_cache() {
        let Ok(fonts) = Fonts::load() else { return };
        for scale in [1, 2] {
            for dark in [false, true] {
                let state = ViewState { dark, focused:true, window_active:true, maximized:false,
                    hover:None, location:Sidebar::Home, title:"Fixture", entries:&[],
                    selected:None, multi_selection:&[], inline_edit:None, back:false, forward:false,
                    search:None, panel:None, preview_content:None, open_status:None, group_copy:None };
                let mut cache = GlassCache::default();
                let mut draw = |scroll| {
                    let layout = Layout::new(708, 413, ViewStyle::Grid, 60, scroll);
                    let mut p = Painter::new(708, 413, scale, &fonts).unwrap();
                    seed_toolbar_backdrop(&mut p, &layout, scale, dark);
                    // Fixed controlled pane content makes the mix observable
                    // independently of the underlying scroll displacement.
                    p.fill(Box2::at(250., 25., 300., 65.), 0., [40, 100, 245]);
                    paint_glass(&mut p, &layout, scale, &state, &mut cache);
                    (p.finish(), cache.key)
                };
                let (quiet, rest_key) = draw(0.);
                let (half, half_key) = draw(14.);
                let (full, full_key) = draw(28.);
                assert_eq!(rest_key, None);
                assert!(half_key.is_some());
                assert_eq!(half_key, full_key);
                let at = |img:&Pixmap| img.pixel(400*scale, 40*scale).unwrap();
                let (a,b,c) = (at(&quiet), at(&half), at(&full));
                assert_ne!(a,c);
                for (lo,mid,hi) in [(a.red(),b.red(),c.red()),(a.green(),b.green(),c.green()),(a.blue(),b.blue(),c.blue())] {
                    assert!((2*i32::from(mid)-i32::from(lo)-i32::from(hi)).abs() <= 1);
                }
            }
        }
    }

    #[test]
    fn moving_average_preserves_dc_and_softens_step_without_gaps() {
        let w = 8;
        let h = 60;
        let mut src = vec![20; w * h * 3];
        src[30 * w * 3..].fill(220);
        let mut out = vec![0; src.len()];
        blur_pass(&src, &mut out, w, h, 12, true);
        let read = |y: usize| out[y * w * 3];
        assert_eq!(read(0), 20);
        assert_eq!(read(59), 220);
        assert!((20..40).all(|y| read(y) < read(y + 1)));
    }

    #[test]
    fn unchanged_scroll_glass_reuses_cache_and_sticky_header_remains_identical() {
        let Ok(fonts) = Fonts::load() else { return };
        let labels: Vec<_> = (0..60).map(|i| format!("Документ {i:02}")).collect();
        let es: Vec<_> = labels
            .iter()
            .map(|name| EntryView {
                name,
                modified: "",
                size: "",
                artwork: EntryArtwork::legacy(name, true),
                thumbnail: None,
            })
            .collect();
        for dark in [false, true] {
            let s = ViewState {
                dark,
                focused: true,
                window_active: true,
                maximized: false,
                hover: None,
                location: Sidebar::Home,
                title: "Astra Disk",
                entries: &es,
                selected: Some(6),
                multi_selection: &[],
                inline_edit: None,
                back: false,
                forward: false,
                search: None,
                panel: None,
                preview_content: None,
                open_status: None,
                group_copy: None,
            };
            let mut c = GlassCache::default();
            let at_rest = render(
                &Layout::new(890, 500, ViewStyle::List, 60, 0.),
                1,
                &fonts,
                &s,
                &mut c,
            )
            .unwrap();
            assert!(c.key.is_none());
            let l = Layout::new(890, 500, ViewStyle::List, 60, 160.);
            let scrolled = render(&l, 1, &fonts, &s, &mut c).unwrap();
            let key = c.key.unwrap();
            assert_eq!(
                render(&l, 1, &fonts, &s, &mut c).unwrap().data(),
                scrolled.data()
            );
            assert_eq!(c.key, Some(key));
            let ix = |x: usize, y: usize| (y * 890 + x) * 4;
            assert_eq!(
                &at_rest.data()[ix(430, 55)..ix(600, 78)],
                &scrolled.data()[ix(430, 55)..ix(600, 78)]
            );
            assert_ne!(
                &at_rest.data()[ix(195, 37)..ix(600, 49)],
                &scrolled.data()[ix(195, 37)..ix(600, 49)]
            );
        }
    }
}
