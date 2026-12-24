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
    model::{AncestorColumn, SortKey, SortSpec},
    preview::PreviewContent,
};
pub(crate) use icons::EntryArtwork;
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
    Trash,
}
const SIDES: [Sidebar; 5] = [
    Sidebar::Home,
    Sidebar::Desktop,
    Sidebar::Documents,
    Sidebar::Downloads,
    Sidebar::Trash,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Chrome(ChromeHit),
    Sidebar(Sidebar),
    Entry(usize),
    Ancestor(usize, usize),
    Column,
    Gallery,
    Sort(SortKey),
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
pub struct Layout {
    w: u32,
    h: u32,
    rail: f32,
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
            (2. * left + total as f32 * (cell_w + col_gap) - col_gap - (w as f32 - rail)).max(0.)
        } else {
            (content_h - body_end).max(0.)
        };
        Self {
            w,
            h,
            rail,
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
                HEADER_HEIGHT,
                (self.w as f32 - x).max(0.),
                (self.body_end - HEADER_HEIGHT).max(0.),
            )
        });
        self
    }

    fn gallery_stage(&self) -> Box2 {
        Box2::at(
            self.rail + 10.,
            HEADER_HEIGHT + 9.,
            (self.w as f32 - self.rail - 20.).max(1.),
            (self.body_y - HEADER_HEIGHT - 37.).max(1.),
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
                    81. + 25. * i as f32,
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
        if self.style != ViewStyle::List || self.body_end <= HEADER_HEIGHT {
            return Vec::new();
        }
        let rect = Box2::at(self.rail + self.left, HEADER_HEIGHT, self.cell_w, 28.);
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
            } else if r.x + r.w > self.w as f32 - self.left {
                r.x + r.w - self.w as f32 + self.left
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
            81.
        } else if self.style == ViewStyle::Gallery {
            self.body_y
        } else {
            HEADER_HEIGHT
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
            if r.x + r.w <= self.rail || r.x >= self.w as f32 || r.x < self.rail {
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
    fn side(&self, i: usize) -> Box2 {
        if SIDES[i] == Sidebar::Trash {
            // The reference puts Trash in Locations, beneath Favorites.
            let top = 254_f32.min((self.h as f32 - 33.).max(185.));
            Box2::at(9., top, (self.rail - 18.).clamp(1., 131.), 26.)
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
                self.side(index)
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

    // Stable, generous input extents; toolbar paint derives its visual subrects from these.
    fn controls(&self) -> [(Hit, Box2); 7] {
        let w = self.w as f32;
        let pane = w - self.rail;
        let nav = if pane < 280. { 22. } else { 30. };
        let mode = if pane < 280. { 22. } else { 36. };
        let action = if self.w > 700 { 36.5 } else { 0. };
        let search = if pane < 230. {
            24.
        } else if self.w < 708 {
            (pane * 0.32).clamp(66., 179.)
        } else {
            (179. + (w - 708.) * 125. / 182.).clamp(179., 304.)
        };
        let end = w - 14.;
        let actions = end - search - 8. - 2. * action;
        let modes = actions
            - (if self.w >= 900 { 4. } else { 2. }) * mode
            - if action > 0. { 8. } else { 0. };
        [
            (Hit::Back, Box2::at(self.rail + 12., 11., nav, 33.)),
            (Hit::Forward, Box2::at(self.rail + 12. + nav, 11., nav, 33.)),
            (Hit::List, Box2::at(modes, 11., mode, 33.)),
            (Hit::Grid, Box2::at(modes + mode, 11., mode, 33.)),
            (Hit::Preview, Box2::at(actions, 11., action, 33.)),
            (Hit::More, Box2::at(actions + action, 11., action, 33.)),
            (Hit::Search, Box2::at(end - search, 11., search, 33.)),
        ]
    }
    fn extra_mode_controls(&self) -> Vec<(Hit, Box2)> {
        if self.w < 900 {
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
                141.,
            )
        }
    }
    fn menu_rows(&self) -> [(Hit, Box2); 5] {
        let r = self.panel_bounds(false);
        [
            (Hit::Preview, Box2::at(r.x + 4., r.y + 4., r.w - 8., 23.)),
            (Hit::Details, Box2::at(r.x + 4., r.y + 30., r.w - 8., 23.)),
            (Hit::Search, Box2::at(r.x + 4., r.y + 60., r.w - 8., 23.)),
            (Hit::Column, Box2::at(r.x + 4., r.y + 86., r.w - 8., 23.)),
            (Hit::Gallery, Box2::at(r.x + 4., r.y + 112., r.w - 8., 23.)),
        ]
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
            (self.rail, self.w as f32)
        };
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
        {
            if rect.contains(point) {
                return Some(hit);
            }
        }
        if y < HEADER_HEIGHT as f64 {
            return chrome_hit(point).map(Hit::Chrome);
        }
        if x < (self.rail as f64) {
            return SIDES
                .into_iter()
                .enumerate()
                .find_map(|(i, side)| self.side(i).contains(point).then_some(Hit::Sidebar(side)));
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
        if self.style == ViewStyle::Gallery {
            let i = ((x as f32 + self.scroll - self.rail - self.left)
                / (self.cell_w + self.col_gap))
                .floor();
            if i < 0. || (i as usize) >= self.total {
                return None;
            }
            let tile = self.entry(i as usize);
            return (tile.x >= self.rail
                && tile.x + tile.w <= self.w as f32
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
    } else {
        (70., 60.)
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
        let name = clip_text(p, e.name, 13., stage.w - 8., true);
        p.center(
            &name,
            stage.x + stage.w / 2.,
            l.body_y - 17.,
            13.,
            true,
            pal.ink,
        );
        let info = format!("{} · {}", e.artwork.label(), e.size);
        let info = clip_text(p, &info, 10.5, stage.w - 8., false);
        p.center(
            &info,
            stage.x + stage.w / 2.,
            l.body_y - 4.,
            10.5,
            false,
            pal.muted,
        );
    } else {
        p.center(
            if s.entries.is_empty() {
                "Папка пуста"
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
        Box2::at(l.rail, l.body_y - 1., l.w as f32 - l.rail, 1.),
        0.,
        pal.rail_edge,
    );
    let first = (l.scroll / (l.cell_w + l.col_gap)).floor().max(0.) as usize;
    let count = ((l.w as f32 - l.rail) / (l.cell_w + l.col_gap)).ceil() as usize + 2;
    for i in first..(first + count).min(s.entries.len()) {
        let r = l.entry(i);
        // Don't paint across the sidebar or outside the window.
        if r.x < l.rail || r.x + r.w > l.w as f32 {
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
        if r.x >= l.rail && r.x + r.w <= l.w as f32 {
            let slot = inline_slot(l, r, edit.text, p);
            paint_inline_editor(p, edit, slot, s.dark);
        }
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
        p.text(&title, x + 8., 73., 11., true, pal.muted);
        p.fill(
            Box2::at(
                x + l.column_width - 1.,
                HEADER_HEIGHT,
                1.,
                l.body_end - HEADER_HEIGHT,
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
    p.text(&title, x + 4., 73., 11., true, pal.muted);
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
                115.,
                14.,
                false,
                color(s.dark, 0x666970, 0xb1b1ba),
            );
        } else {
            p.center(
                "Папка пуста",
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
    let from = first.saturating_mul(l.columns).min(s.entries.len());
    let until = last.saturating_mul(l.columns).min(s.entries.len());
    for i in from..until {
        let e = &s.entries[i];
        let r = l.entry(i);
        let edit = s.inline_edit.filter(|edit| edit.visible_index == i);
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
                    let name = clip_text(p, e.name, 12., (r.w - 46.).max(1.), false);
                    p.text(&name, r.x + 33., r.y + 16.5, 12., false, ink);
                }
                if e.artwork.label() == "Папка" {
                    p.text("›", r.x + r.w - 10., r.y + 17., 13., true, ink);
                }
                continue;
            }
            let columns = list_columns(l, r);
            if edit.is_none() {
                let name = clip_text(p, e.name, 12., (columns[1] - r.x - 36.).max(14.), false);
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
    let real_blur = l.scroll > 0. && h >= top && w.saturating_mul(h) <= 2_000_000;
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
    for py in 0..top {
        let start = (py * stride + x) * 4;
        for (src, dst) in cache.rgb[py * w * 3..(py + 1) * w * 3]
            .chunks_exact(3)
            .zip(pix.data_mut()[start..start + w * 4].chunks_exact_mut(4))
        {
            dst[..3].copy_from_slice(src);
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
    for [i, j] in [[0, 1], [2, 3], [4, 5]] {
        let a = controls[i].1;
        let b = controls[j].1;
        let width = a.w
            + b.w
            + if i == 2 {
                extra.iter().map(|(_, r)| r.w).sum::<f32>()
            } else {
                0.
            };
        icons::toolbar_capsule(
            p,
            Box2::at(a.x, a.y, width, a.h),
            ToolbarCapsule::Buttons,
            s.dark,
            scale,
        );
    }
    icons::toolbar_capsule(
        p,
        controls[6].1,
        ToolbarCapsule::Search {
            focused: l.w > 700 && s.search.is_some() && s.inline_edit.is_none(),
        },
        s.dark,
        scale,
    );

    let ink = color(s.dark, 0x1d2026, 0xf0f0f2);
    for (hit, r) in controls.into_iter().chain(extra) {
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
            || hit == Hit::More && matches!(s.panel, Some(Panel::More));
        // Keep the broad interaction geometry, but reproduce the visible CSS
        // 27px-high buttons inside their 33px pill.
        let inner = match hit {
            Hit::Back => Box2::at(r.x + 3., r.y + 3., (r.w - 3.).max(0.), 27.),
            Hit::Forward => Box2::at(r.x, r.y + 3., (r.w - 3.).max(0.), 27.),
            Hit::List | Hit::Preview if r.w >= 31. => Box2::at(r.x + 5., r.y + 3., 31., 27.),
            Hit::Grid if r.w >= 31. => Box2::at(r.x, r.y + 3., 31., 27.),
            Hit::More if r.w >= 31. => Box2::at(r.x + 0.5, r.y + 3., 31., 27.),
            _ => Box2::at(r.x + 2., r.y + 3., (r.w - 4.).max(0.), 27.),
        };
        if active {
            let (tint, a) = if s.dark {
                (0xffffff, 37)
            } else {
                (0x656a77, 38)
            };
            icons::toolbar_state(p, inner, tint, a, scale);
        } else if highlighted && hit != Hit::Search {
            let (tint, a) = if s.dark {
                (0xffffff, 25)
            } else {
                (0x363745, 20)
            };
            icons::toolbar_state(p, inner, tint, a, scale);
        }

        if hit == Hit::Forward {
            let (tint, a) = if s.dark {
                (0xf2f4fb, 41)
            } else {
                (0x20242b, 36)
            };
            icons::toolbar_divider(p, r.x - 1., r.y + 9., tint, a, scale);
        }
        if matches!(hit, Hit::Column | Hit::Gallery) {
            // Original, crisp vector glyphs for the two new view presets.
            // Draw one-pixel strokes and preserve the 15pt optical canvas.
            let x = (inner.x + inner.w / 2. - 7.5).round();
            let y = (inner.y + 13.5 - 6.).round();
            let c = color(s.dark, 0x222325, 0xf1f1f3);
            for r in [
                Box2::at(x, y, 15., 1.),
                Box2::at(x, y + 11., 15., 1.),
                Box2::at(x, y, 1., 12.),
                Box2::at(x + 14., y, 1., 12.),
            ] {
                p.fill(r, 0.4, c);
            }
            if hit == Hit::Column {
                p.fill(Box2::at(x + 5., y + 1., 1., 10.), 0., c);
                p.fill(Box2::at(x + 9., y + 1., 1., 10.), 0., c);
            } else {
                p.fill(Box2::at(x + 1., y + 7., 13., 1.), 0., c);
                for i in 0..3 {
                    p.fill(Box2::at(x + 2. + 4. * i as f32, y + 9., 2.5, 1.), 0., c);
                }
            }
            continue;
        }
        let glyph = match hit {
            Hit::Back => G::Back,
            Hit::Forward => G::Forward,
            Hit::Grid => G::Grid,
            Hit::List => G::List,
            Hit::Preview => G::Preview,
            Hit::More => G::More,
            Hit::Search => {
                let gx = if r.w <= 36. {
                    r.x + r.w / 2.
                } else {
                    r.x + 16.5
                };
                toolbar_glyph::draw(
                    p,
                    gx,
                    r.y + 16.5,
                    13.,
                    scale,
                    G::Search,
                    color(s.dark, 0x666970, 0xb1b1ba),
                    0.86,
                );
                if r.w > 36. {
                    let text = s.search.filter(|v| !v.is_empty()).unwrap_or("Поиск");
                    let text = clip_text(p, text, 12., r.w - 36., false);
                    let ink = if s.search.is_some() {
                        ink
                    } else {
                        color(s.dark, 0x666970, 0xb1b1ba)
                    };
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
        toolbar_glyph::draw(
            p,
            inner.x + inner.w * 0.5,
            inner.y + 13.5,
            15.,
            scale,
            glyph,
            glyph_ink,
            opacity,
        );
    }

    let start = controls[1].1.x + controls[1].1.w + 8.;
    let end = controls[2].1.x - 5.;
    let size = if l.w > 700 { 14. } else { 12. };
    let badge = l.w > 505 && end - start >= 36.;
    let text_start = if badge {
        toolbar_glyph::folder_badge(p, Box2::at(start, 23., 16., 12.), scale, s.focused);
        start + 22.
    } else {
        start
    };
    let title = clip_text(p, s.title, size, end - text_start, true);
    let title_ink = if s.focused {
        ink
    } else {
        color(s.dark, 0x626672, 0xbfc0c8)
    };
    draw_tracked_title(p, &title, text_start, size, title_ink);
}

fn paint_chrome(
    p: &mut Painter<'_>,
    l: &Layout,
    s: &ViewState<'_>,
    pal: ChromePalette,
    scale: u32,
) {
    paint_toolbar(p, l, s, scale);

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
    p.text("Избранное", 12., 62., 10.8, true, pal.muted);
    for (i, side) in SIDES.into_iter().enumerate() {
        let rect = l.side(i);
        let trash = side == Sidebar::Trash;
        if trash {
            p.text("Расположение", 12., rect.y - 7., 10.8, true, pal.muted);
        }
        let current = side == s.location;
        if current || s.hover == Some(Hit::Sidebar(side)) {
            p.fill(
                rect,
                if trash { 5. } else { 6. },
                if current && trash {
                    color(s.dark, 0xd9dadb, 0x444649)
                } else if current {
                    pal.selection
                } else {
                    color(s.dark, 0xe6e7ea, 0x33353a)
                },
            );
        }
        chrome_icon(
            p,
            side,
            rect.x + 9.,
            rect.y + if trash { 13. } else { 12. },
            scale,
            color(s.dark, 0x3277cb, 0x81ade7),
        );
        let name = clip_text(p, sidebar_label(side), 12., rect.w - 24., current);
        p.text(
            &name,
            rect.x + 20.,
            rect.y + if trash { 17. } else { 16. },
            12.,
            current,
            pal.ink,
        );
    }

    if l.style == ViewStyle::List && l.body_end > 54. {
        let r = Box2::at(l.rail + l.left, HEADER_HEIGHT, l.cell_w, 28.);
        let join = color(s.dark, 0xfafafa, 0x222327);
        p.fill(
            Box2::at(l.rail, HEADER_HEIGHT, l.w as f32 - l.rail, 28.),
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
    let trail = if s.location == Sidebar::Trash {
        "Veyra Disk  ›  Корзина".to_owned()
    } else if s.title == "Домой" {
        "Домой".to_owned()
    } else {
        format!("Домой  ›  {}", s.title)
    };
    let crumb = clip_text(p, &trail, 10.5, l.w as f32 - l.rail - 34., false);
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
    let footer = clip_text(p, text, 10.5, l.w as f32 - l.rail - 16., false);
    p.center(
        &footer,
        (l.rail + l.w as f32) * 0.5,
        l.body_end + l.path_h + 12.,
        10.5,
        false,
        if status.is_some_and(|status| status.warn) {
            color(s.dark, 0x8c3028, 0xf1aaa2)
        } else {
            pal.muted
        },
    );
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

fn paint_panel(
    p: &mut Painter<'_>,
    l: &Layout,
    s: &ViewState<'_>,
    pal: ChromePalette,
    scale: u32,
    backdrop: &mut QuickLookBackdrop,
) {
    let Some(panel) = &s.panel else { return };
    if matches!(panel, Panel::More) {
        let r = l.panel_bounds(false);
        p.fill(
            Box2::at(r.x - 2., r.y + 3., r.w + 4., r.h + 1.),
            12.,
            color(s.dark, 0xe1e1e9, 0x171921),
        );
        p.fill(r, 11., pal.rail_edge);
        p.fill(r.inset(1.), 10., color(s.dark, 0xf8f9fb, 0x282a31));
        for ((hit, row), label) in l.menu_rows().into_iter().zip([
            "Предпросмотр",
            "Сведения о выделенном файле",
            "Поиск в папке",
            "Колонки      Ctrl+3",
            "Галерея      Ctrl+4",
        ]) {
            let enabled = matches!(hit, Hit::Search | Hit::Column | Hit::Gallery)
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
                row.y + 16.,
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
            Box2::at(r.x + 11., r.y + 56., r.w - 22., 1.),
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
        Panel::More => return,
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
    paint_glass(&mut p, layout, scale, state, cache);
    paint_chrome(&mut p, layout, state, pal, scale);
    paint_panel(&mut p, layout, state, pal, scale, &mut cache.quick_look);
    if let Some(group) = state.group_copy {
        paint_group_copy(&mut p, layout, state, group, pal, scale);
    }
    p.finish_window()
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!((hit[0].1.x, hit[0].1.y, hit[0].1.w), (160., 11., 30.));
        assert_eq!(
            (visual[0].1.x, visual[0].1.y, visual[0].1.w),
            (161., 12., 30.)
        );
        assert_eq!(
            (visual[6].1.x, visual[6].1.y, visual[6].1.w),
            (516., 12., 179.)
        );
        assert_eq!(layout.hit((175., 25.)), Some(Hit::Back));
        assert_eq!(layout.hit((585., 26.)), Some(Hit::Search));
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
                let focused = render(&layout, scale, &fonts, &do_focus, &mut cache).unwrap();
                let at = |im: &Pixmap, x, y| im.pixel(x * scale, y * scale).unwrap();
                let before = at(&top, 600, 12);
                let after = at(&focused, 600, 12);
                if dark {
                    assert_eq!(after, before);
                } else {
                    assert!(after.blue() > after.red() + 80);
                }
                assert!(
                    (230..245).any(|x| (22..36).any(|y| {
                        let q = at(&top, x, y);
                        q.blue() > q.red().saturating_add(55)
                            && q.green() > q.red().saturating_add(40)
                    })),
                    "local title badge missing at {scale}×"
                );
                assert!(
                    (528..539).any(|x| (23..35).any(|y| at(&top, x, y) != at(&top, 541, y))),
                    "13px search glyph missing at {scale}×"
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
            assert_eq!(extra.len(), if w >= 900 { 2 } else { 0 });
            if w >= 900 {
                assert!(original[2].1.x - (original[1].1.x + original[1].1.w) > 60.);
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
    fn v41_action_capsules_and_read_only_panel_hits_share_geometry() {
        let l = Layout::new(708, 413, ViewStyle::Grid, 10, 0.);
        for (x, hit) in [
            (372., Hit::List),
            (408., Hit::Grid),
            (452., Hit::Preview),
            (489., Hit::More),
            (560., Hit::Search),
        ] {
            assert_eq!(l.hit((x, 27.)), Some(hit));
        }
        for (y, hit) in [
            (62., Hit::Preview),
            (88., Hit::Details),
            (118., Hit::Search),
        ] {
            assert_eq!(l.hit_overlay((420., y), true, false), Some(hit));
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
