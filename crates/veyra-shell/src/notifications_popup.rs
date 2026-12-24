//! V41 Notification Center skin and isolated visual fixtures. This module
//! draws and hit-tests a plain-text snapshot, without consuming D-Bus.
use crate::{Layer, Layout, Rect, filled, linear, outlined, path, rgba, stop, svg_rect};
use std::{fmt, sync::Arc};
use tiny_skia::{
    BlendMode, FillRule, FilterQuality, IntSize, Paint, PathBuilder, PixmapPaint, Rect as SkRect,
    Transform,
};
use veyra_ui::{Fonts, Painter, Pixmap, TextWeight, rgb};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NotificationView {
    #[default]
    Default,
    Expanded,
    Cleared,
    DemoDefault,
    DemoExpanded,
    DemoOnly,
}
impl NotificationView {
    fn folded(self) -> bool {
        matches!(self, Self::Default | Self::DemoDefault)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationAction {
    Expand,
    Collapse,
    Clear,
    Demo,
}

/// Coordinates are absolute logical CSS pixels, not relative to the popup.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NotificationPatch {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub radius: f32,
    pub lens: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotificationClock {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
}
impl Default for NotificationClock {
    fn default() -> Self {
        Self {
            year: 2026,
            month: 12,
            day: 21,
            hour: 12,
            minute: 34,
        }
    }
}

const MONTH: [&str; 12] = [
    "январь",
    "февраль",
    "март",
    "апрель",
    "май",
    "июнь",
    "июль",
    "август",
    "сентябрь",
    "октябрь",
    "ноябрь",
    "декабрь",
];
const SHORT_MONTH: [&str; 12] = [
    "ЯНВ", "ФЕВР", "МАР", "АПР", "МАЙ", "ИЮН", "ИЮЛ", "АВГ", "СЕНТ", "ОКТ", "НОЯБ", "ДЕК",
];
const MARGIN: i32 = 12;

#[derive(Clone, Copy)]
enum Kind {
    Message,
    Mail,
    Urgent,
}
#[derive(Clone, Copy)]
struct Card {
    kind: Kind,
    title: &'static str,
    body: &'static str,
    time: &'static str,
}
const URGENT: Card = Card {
    kind: Kind::Urgent,
    title: "Разбор дизайна",
    body: "Сегодня, 16:30",
    time: "",
};
const DEMO: Card = Card {
    kind: Kind::Message,
    title: "Демо Veyra",
    body: "Так выглядит новое уведомление.",
    time: "сейчас",
};
const MESSAGES: [Card; 3] = [
    Card {
        kind: Kind::Message,
        title: "Лена",
        body: "Добавила правки к макету.",
        time: "2 мин",
    },
    Card {
        kind: Kind::Message,
        title: "Артём",
        body: "Новый вариант обоев лежит в общей папке.",
        time: "18 мин",
    },
    Card {
        kind: Kind::Message,
        title: "Лена",
        body: "Скинула референсы для светлой темы.",
        time: "43 мин",
    },
];
const MAIL: Card = Card {
    kind: Kind::Mail,
    title: "Недельная сводка",
    body: "Итоги недели от команды Astra.",
    time: "1 ч",
};

#[derive(Clone, Copy)]
struct Bubble {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
}
impl Bubble {
    fn new(x: f32, y: f32, w: f32, h: f32, r: f32) -> Self {
        Self { x, y, w, h, r }
    }
    fn rect(self) -> Rect {
        let x = self.x.floor() as i32;
        let y = self.y.floor() as i32;
        Rect {
            x,
            y,
            width: ((self.x + self.w).ceil() as i32 - x) as u32,
            height: ((self.y + self.h).ceil() as i32 - y) as u32,
        }
    }
    fn patch(self, lens: bool) -> NotificationPatch {
        NotificationPatch {
            x: self.x,
            y: self.y,
            width: self.w,
            height: self.h,
            radius: self.r,
            lens,
        }
    }
    fn at(self, x: f32, y: f32) -> Self {
        Self {
            x: self.x + x,
            y: self.y + y,
            ..self
        }
    }
    fn outline(self, inset: f32) -> Option<tiny_skia::Path> {
        svg_rect(
            self.x + inset,
            self.y + inset,
            self.w - 2. * inset,
            self.h - 2. * inset,
            (self.r - inset).max(0.),
        )
    }
    fn draw(self, pix: &mut Pixmap, color: u32, alpha: u8, tf: Transform) {
        if let Some(q) = self.outline(0.) {
            filled(pix, &q, rgba(color, alpha), tf);
        }
    }
}
struct Geometry {
    bounds: Rect,
    priority: Bubble,
    header: Bubble,
    clear: Option<Bubble>,
    collapse: Option<Bubble>,
    group_y: f32,
    messages: Vec<Bubble>,
    mail: Option<Bubble>,
    empty: Option<Bubble>,
    widgets: [Bubble; 2],
    demo: Bubble,
}
impl Geometry {
    fn new(layout: &Layout, view: NotificationView) -> Option<Self> {
        let viewport_w = layout.bar().width as f32;
        let viewport_h = layout.height as f32;
        if viewport_w < 220. || viewport_h < 245. {
            return None;
        }
        let compact = viewport_w <= 420.;
        let right = if compact { 6. } else { 12. };
        let panel_w = 342_f32.min(viewport_w - right * 2.);
        let panel_x = viewport_w - right - panel_w;
        let x = panel_x + 6.;
        let w = panel_w - 12.;
        let priority = Bubble::new(x, 42., w, 67., 19.);
        let header = Bubble::new(
            x,
            122.,
            w,
            if view == NotificationView::Cleared {
                26.28125
            } else {
                28.
            },
            0.,
        );
        let clear = (view != NotificationView::Cleared)
            .then(|| Bubble::new(x + w - 22., 123., 20., 20., 10.));
        let group_y = header.y + header.h;
        let mut collapse = None;
        let mut messages = Vec::new();
        let mut mail = None;
        let mut empty = None;
        let widget_y = match view {
            NotificationView::Default | NotificationView::DemoDefault => {
                let collapsed = Bubble::new(x, group_y, w, 62.484375, 18.);
                messages.push(collapsed);
                let next = Bubble::new(x, collapsed.y + collapsed.h + 16., w, 52., 18.);
                mail = Some(next);
                next.y + next.h + 12.
            }
            NotificationView::Expanded | NotificationView::DemoExpanded => {
                collapse = Some(Bubble::new(
                    x + w - 72.625,
                    group_y + 3.,
                    70.625,
                    24.296875,
                    12.1484375,
                ));
                let mut yy = group_y + 34.296875;
                let heights: &[f32] = if view == NotificationView::DemoExpanded {
                    &[52., 52., 65.640625, 52.]
                } else {
                    &[52., 65.640625, 52.]
                };
                for &height in heights {
                    messages.push(Bubble::new(x, yy, w, height, 18.));
                    yy += height + 7.;
                }
                let next = Bubble::new(x, yy, w, 52., 18.);
                mail = Some(next);
                next.y + next.h + 12.
            }
            NotificationView::DemoOnly => {
                let card = Bubble::new(x, group_y, w, 52., 18.);
                messages.push(card);
                card.y + card.h + 12.
            }
            NotificationView::Cleared => {
                let blank = Bubble::new(x, group_y, w, 41.59375, 18.);
                empty = Some(blank);
                blank.y + blank.h + 12.
            }
        };
        let cell = (w - 9.) / 2.;
        let wh = ((cell / 1.12).max(143.) * 64.).floor() / 64.;
        let widgets = [
            Bubble::new(x, widget_y, cell, wh, 23.),
            Bubble::new(x + cell + 9., widget_y, cell, wh, 23.),
        ];
        let demo_width = 146.09375;
        let demo = Bubble::new(
            x + (w - demo_width) / 2.,
            widget_y + wh + 13.,
            demo_width,
            26.296875,
            13.1484375,
        );
        let bounds = Bubble::new(
            panel_x,
            39.,
            panel_w,
            (demo.y + demo.h + 20. - 39.).min(viewport_h - 51.),
            0.,
        )
        .rect();
        Some(Self {
            bounds,
            priority,
            header,
            clear,
            collapse,
            group_y,
            messages,
            mail,
            empty,
            widgets,
            demo,
        })
    }
    fn patches(&self) -> Vec<NotificationPatch> {
        std::iter::once(self.priority)
            .chain(self.messages.iter().copied())
            .chain(self.mail)
            .map(|b| b.patch(true))
            .chain(
                self.empty
                    .into_iter()
                    .chain(self.widgets)
                    .map(|b| b.patch(false)),
            )
            .filter(|r| r.y < self.bounds.y as f32 + self.bounds.height as f32)
            .collect()
    }
}

pub fn notifications_popup_bounds(layout: &Layout, view: NotificationView) -> Option<Rect> {
    Geometry::new(layout, view).map(|geo| geo.bounds)
}
pub fn notifications_popup_patches(
    layout: &Layout,
    view: NotificationView,
) -> Vec<NotificationPatch> {
    Geometry::new(layout, view).map_or_else(Vec::new, |geo| geo.patches())
}
/// The small footer button is glass but not a lens, and is not part of
/// the regular card/widget patch inventory.
pub fn notifications_popup_demo_patch(
    layout: &Layout,
    view: NotificationView,
) -> Option<NotificationPatch> {
    let geo = Geometry::new(layout, view)?;
    (geo.demo.y + geo.demo.h <= (geo.bounds.y as f32 + geo.bounds.height as f32))
        .then(|| geo.demo.patch(false))
}
pub fn notifications_popup_hit(
    layout: &Layout,
    view: NotificationView,
    x: f64,
    y: f64,
) -> Option<NotificationAction> {
    let geo = Geometry::new(layout, view)?;
    if !geo.bounds.contains(x, y) {
        return None;
    }
    if geo.demo.rect().contains(x, y)
        && geo.demo.y + geo.demo.h <= (geo.bounds.y as f32 + geo.bounds.height as f32)
    {
        return Some(NotificationAction::Demo);
    }
    if geo.clear.is_some_and(|r| r.rect().contains(x, y)) {
        return Some(NotificationAction::Clear);
    }
    if geo.collapse.is_some_and(|r| r.rect().contains(x, y)) {
        return Some(NotificationAction::Collapse);
    }
    if view.folded()
        && let Some(card) = geo.messages.first()
    {
        let body = Bubble::new(card.x + 52., card.y + 8., card.w - 108., card.h - 16., 0.);
        if body.rect().contains(x, y) {
            return Some(NotificationAction::Expand);
        }
    }
    None
}

/// Bounded icon pixels resolved from trusted local desktop metadata.
/// The shell only handles in-memory, premultiplied pixmaps.
#[derive(Clone)]
pub struct NotificationIcon(Arc<Pixmap>, bool);

impl NotificationIcon {
    /// Raw notice artwork retains its original trust/size boundary.
    pub const MAX_SIDE: u32 = 128;
    /// Only the verified application-canvas constructor uses this bound.
    pub const MAX_APP_SIDE: u32 = 320;

    pub(crate) fn pixmap(&self) -> &Pixmap {
        &self.0
    }

    /// Copies straight-alpha RGBA, validating its exact dimensions before
    /// converting to the premultiplied representation used by the painter.
    pub fn from_rgba8(width: u32, height: u32, pixels: &[u8]) -> Option<Self> {
        let size = Self::checked_shape(width, height, pixels)?;
        let mut pixels = pixels.to_vec();
        for pixel in pixels.chunks_exact_mut(4) {
            let alpha = u16::from(pixel[3]);
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
            }
        }
        Self::from_checked_pixels(size, pixels)
    }

    /// Takes ownership of already-premultiplied RGBA, rejecting malformed
    /// pixels. Allows a validated local decoder to hand over its buffer.
    pub fn from_premultiplied_rgba8(width: u32, height: u32, pixels: Vec<u8>) -> Option<Self> {
        let size = Self::checked_shape(width, height, &pixels)?;
        if pixels
            .chunks_exact(4)
            .any(|p| p[..3].iter().any(|&c| c > p[3]))
        {
            return None;
        }
        Self::from_checked_pixels(size, pixels)
    }

    /// Worker-normalized, verified installed application artwork. A full
    /// canonical canvas contains the icon body plus its transparent margin;
    /// arbitrary/raster notification content must use the ordinary constructor.
    pub fn from_app_canvas_rgba8(side: u32, pixels: Vec<u8>) -> Option<Self> {
        let size = Self::checked_shape_limit(side, side, &pixels, Self::MAX_APP_SIDE)?;
        if pixels
            .chunks_exact(4)
            .any(|p| p[..3].iter().any(|&c| c > p[3]))
        {
            return None;
        }
        Pixmap::from_vec(pixels, size).map(|pixmap| Self(Arc::new(pixmap), true))
    }

    pub fn is_app_canvas(&self) -> bool {
        self.1
    }

    pub fn raster_bytes(&self) -> usize {
        self.0.data().len()
    }

    /// Draw the bounded, decoded artwork without loading files in the shell.
    pub(crate) fn paint_fitted(&self, target: &mut Pixmap, x: f32, y: f32, side: f32, scale: u32) {
        let icon = self.pixmap();
        let (w, h) = (icon.width() as f32, icon.height() as f32);
        let fit = side / w.max(h);
        let k = scale as f32;
        let left = (x + (side - w * fit) / 2.) * k;
        let top = (y + (side - h * fit) / 2.) * k;
        let tf = Transform::from_row(fit * k, 0., 0., fit * k, left, top);
        target.draw_pixmap(
            0,
            0,
            icon.as_ref(),
            &PixmapPaint {
                quality: FilterQuality::Bicubic,
                ..PixmapPaint::default()
            },
            tf,
            None,
        );
    }

    fn checked_shape(width: u32, height: u32, pixels: &[u8]) -> Option<IntSize> {
        Self::checked_shape_limit(width, height, pixels, Self::MAX_SIDE)
    }

    fn checked_shape_limit(width: u32, height: u32, pixels: &[u8], max: u32) -> Option<IntSize> {
        let size = IntSize::from_wh(width, height)?;
        if width > max
            || height > max
            || pixels.len() != width as usize * height as usize * 4
            || !pixels.chunks_exact(4).any(|p| p[3] != 0)
        {
            return None;
        }
        Some(size)
    }

    fn from_checked_pixels(size: IntSize, pixels: Vec<u8>) -> Option<Self> {
        Pixmap::from_vec(pixels, size).map(|pixmap| Self(Arc::new(pixmap), false))
    }
}

impl PartialEq for NotificationIcon {
    fn eq(&self, other: &Self) -> bool {
        self.1 == other.1 && (Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0)
    }
}

impl Eq for NotificationIcon {}

impl fmt::Debug for NotificationIcon {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NotificationIcon")
            .field("width", &self.0.width())
            .field("height", &self.0.height())
            .finish_non_exhaustive()
    }
}

/// A real named command advertised by an application's current notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveNotificationButton {
    pub key: String,
    pub label: String,
}

/// Plain-text projection of one accepted D-Bus notification.
/// The compositor assigns the group identity, independently of app_name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveNotification {
    pub id: u32,
    pub group: u64,
    pub app: String,
    pub title: String,
    pub body: String,
    pub time: String,
    pub urgent: bool,
    pub icon: Option<NotificationIcon>,
    pub has_default_action: bool,
    pub actions: Vec<LiveNotificationButton>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveNotificationCenter {
    /// Newest first, bounded in the compositor as well as here.
    pub items: Vec<LiveNotification>,
    pub expanded: Option<u64>,
    pub detail: Option<u32>,
    pub hovered: Option<u32>,
    pub offset: usize,
    pub dnd: bool,
    pub available: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveNotificationAction {
    Expand(u64),
    Collapse(u64),
    ShowDetail(u32),
    HideDetail(u32),
    Dismiss(u32),
    ClearGroup(u64),
    ActivateDefault(u32),
    InvokeNamed(u32, usize),
    Clear,
    ToggleDnd,
}

const LIVE_HISTORY_LIMIT: usize = 64;
const LIVE_STACK_HEIGHT: f32 = 62.484375;
const LIVE_CARD_HEIGHT: f32 = 52.;
const LIVE_WRAPPED_HEIGHT: f32 = 65.640625;
const LIVE_GROUP_HEIGHT: f32 = 34.296875;
// The native Inter body is wider than the browser reference fallback.
// Reclaim 14 px of the unused timestamp column below the title so the
// approved short bodies stay on one line without altering the card bounds.
const LIVE_BODY_INSETS: f32 = 94.;

#[derive(Clone, Copy)]
enum LiveRow<'a> {
    Card {
        item: &'a LiveNotification,
        more: usize,
        in_group: bool,
        wrapped: bool,
    },
    Expanded(&'a LiveNotification),
}

impl LiveRow<'_> {
    fn card(item: &LiveNotification, more: usize, in_group: bool, width: f32) -> LiveRow<'_> {
        let wrapped = more == 0
            && Fonts::bundled_regular_width(clean_live_text(&item.body).trim(), 12.)
                > width - LIVE_BODY_INSETS;
        LiveRow::Card {
            item,
            more,
            in_group,
            wrapped,
        }
    }

    fn frame(self) -> (f32, f32) {
        match self {
            Self::Card {
                more: 0,
                wrapped: false,
                ..
            } => (LIVE_CARD_HEIGHT, 7.),
            Self::Card {
                more: 0,
                wrapped: true,
                ..
            } => (LIVE_WRAPPED_HEIGHT, 7.),
            Self::Card { .. } => (LIVE_STACK_HEIGHT, 16.),
            Self::Expanded(_) => (LIVE_GROUP_HEIGHT, 0.),
        }
    }

    fn paint_height(self) -> f32 {
        self.frame().0
            + if matches!(self, Self::Card {more, ..} if more > 0) {
                12.
            } else {
                0.
            }
    }
}

const MAX_LIVE_BUTTONS: usize = 4;
const LIVE_BUTTON_H: f32 = 22.;
const LIVE_BUTTON_GAP: f32 = 4.;

fn live_named_buttons(
    item: &LiveNotification,
) -> impl Iterator<Item = (usize, &LiveNotificationButton)> {
    item.actions
        .iter()
        .enumerate()
        .take(MAX_LIVE_BUTTONS)
        .filter(|(_, button)| {
            !button.key.is_empty() && button.key != "default" && !button.label.trim().is_empty()
        })
}

fn live_button_height(item: &LiveNotification) -> f32 {
    match live_named_buttons(item).count() {
        0 => 0.,
        1 | 2 => 34.,
        _ => 60.,
    }
}

/// Use the same compact two-column tray in the banner, hover card and detail.
/// Positions are derived from the unexpanded content box; client strings never
/// affect hit boxes or the action index the shell returns.
fn live_button_tray(
    base: Bubble,
    item: &LiveNotification,
) -> impl Iterator<Item = (Bubble, usize, &LiveNotificationButton)> {
    let count = live_named_buttons(item).count();
    live_named_buttons(item)
        .enumerate()
        .map(move |(slot, (index, button))| {
            let row = slot / 2;
            let col = slot % 2;
            let columns = (count - row * 2).min(2);
            let width = ((base.w - 24. - LIVE_BUTTON_GAP * (columns - 1) as f32) / columns as f32)
                .min(116.);
            let right = base.x + base.w - 12.;
            let x = right
                - (columns - col) as f32 * width
                - (columns - col - 1) as f32 * LIVE_BUTTON_GAP;
            let y = base.y + base.h + 5. + row as f32 * (LIVE_BUTTON_H + LIVE_BUTTON_GAP);
            (
                Bubble::new(x, y, width, LIVE_BUTTON_H, LIVE_BUTTON_H / 2.),
                index,
                button,
            )
        })
}

fn live_button_hit(
    base: Bubble,
    item: &LiveNotification,
    x: f64,
    y: f64,
) -> Option<LiveNotificationAction> {
    live_button_tray(base, item)
        .find(|(b, _, _)| rounded_bubble_hit(*b, x, y))
        .map(|(_, index, _)| LiveNotificationAction::InvokeNamed(item.id, index))
}

fn rounded_bubble_hit(b: Bubble, x: f64, y: f64) -> bool {
    if !b.rect().contains(x, y) {
        return false;
    }
    let half_w = f64::from(b.w) / 2.;
    let half_h = f64::from(b.h) / 2.;
    let r = f64::from(b.r).min(half_w).min(half_h);
    let dx = ((x - f64::from(b.x) - half_w).abs() - (half_w - r)).max(0.);
    let dy = ((y - f64::from(b.y) - half_h).abs() - (half_h - r)).max(0.);
    dx.hypot(dy) <= r
}

const DETAIL_LINE_STEP: f32 = 14.2;
const DETAIL_BODY_TOP: f32 = 34.;
const DETAIL_ARROW_SIZE: f32 = 19.;

#[derive(Clone, Copy)]
enum DetailWeight {
    Title,
    Body,
}

impl DetailWeight {
    fn size(self) -> f32 {
        match self {
            Self::Title => 13.,
            Self::Body => 12.,
        }
    }

    fn weight(self) -> TextWeight {
        match self {
            Self::Title => TextWeight::SemiBold,
            Self::Body => TextWeight::Regular,
        }
    }

    fn width(self, line: &str) -> f32 {
        match self {
            Self::Title => Fonts::bundled_semibold_width(line, self.size()),
            Self::Body => Fonts::bundled_regular_width(line, self.size()),
        }
    }
}

struct LiveDetail<'a> {
    item: &'a LiveNotification,
    card: Bubble,
    back: Bubble,
    lines: Vec<(DetailWeight, String)>,
    first: usize,
    visible: usize,
    content_height: f32,
}

impl<'a> LiveDetail<'a> {
    fn new(item: &'a LiveNotification, x: f32, w: f32, viewport_h: f32, offset: usize) -> Self {
        let mut lines = Vec::new();
        let max_body_width = w - 65.;
        for (kind, contents) in [
            (DetailWeight::Title, live_title(item)),
            (DetailWeight::Body, item.body.as_str()),
        ] {
            let clean = clean_live_text(contents);
            let mut pending = clean.trim();
            while !pending.is_empty() {
                let (line, rest) = fit_line(pending, max_body_width, kind);
                if line.is_empty() || rest.len() == pending.len() {
                    break;
                }
                lines.push((kind, line.to_owned()));
                pending = rest;
            }
        }
        let y = 70.;
        let button_height = live_button_height(item);
        let available = viewport_h - 18. - y - DETAIL_BODY_TOP - 9. - button_height;
        let capacity = (available / DETAIL_LINE_STEP).floor().max(1.) as usize;
        let visible = capacity.min(lines.len());
        let first = offset.min(lines.len().saturating_sub(visible));
        let content_height = DETAIL_BODY_TOP + visible as f32 * DETAIL_LINE_STEP + 9.;
        let card = Bubble::new(x, y, w, content_height + button_height, 18.);
        let back = Bubble::new(x + 2., 45., 20., 20., 10.);
        Self {
            item,
            card,
            back,
            lines,
            first,
            visible,
            content_height,
        }
    }
}

fn detail_needed(item: &LiveNotification, card_width: f32, priority: bool, in_group: bool) -> bool {
    if live_button_height(item) > 0. {
        return true;
    }
    let title_limit = card_width
        - 65.
        - if priority || item.time.is_empty() {
            0.
        } else {
            51.
        };
    let title = clean_live_text(live_title(item));
    let title_width = Fonts::bundled_semibold_width(title.trim(), 13.);
    if title_width > title_limit {
        return true;
    }
    // The detail shows the complete source when the quiet inline label will
    // not fit beside the title and timestamp. Never reclaim message copy.
    if !in_group
        && !priority
        && separate_live_source(item).is_some_and(|app| {
            title_limit - title_width - 12. < Fonts::bundled_regular_width(app, 10.)
        })
    {
        return true;
    }
    let clean = clean_live_text(&item.body);
    let body_width = if priority {
        card_width - 65.
    } else {
        card_width - LIVE_BODY_INSETS
    };
    if Fonts::bundled_regular_width(clean.trim(), 12.) <= body_width {
        return false;
    }
    if priority {
        return true;
    }
    let (_, rest) = live_body_prefix(clean.trim(), body_width);
    Fonts::bundled_regular_width(rest, 12.) > body_width
}

fn detail_disclosure(b: Bubble) -> Bubble {
    Bubble::new(
        b.x + b.w - DETAIL_ARROW_SIZE - 3.,
        b.y + 7.,
        DETAIL_ARROW_SIZE,
        DETAIL_ARROW_SIZE,
        DETAIL_ARROW_SIZE / 2.,
    )
}

fn round_bubble_hit(b: Bubble, x: f64, y: f64) -> bool {
    let (x0, y0) = (f64::from(b.x + b.w / 2.), f64::from(b.y + b.h / 2.));
    (x - x0).hypot(y - y0) <= f64::from(b.r)
}

struct LiveGeometry<'a> {
    bounds: Rect,
    detail: Option<LiveDetail<'a>>,
    priority: Option<(Bubble, &'a LiveNotification)>,
    header: Bubble,
    clear: Option<Bubble>,
    dnd: Option<Bubble>,
    rows: Vec<(Bubble, LiveRow<'a>)>,
    empty: Option<Bubble>,
    widgets: Option<[Bubble; 2]>,
    scrolled: usize,
    scroll_max: usize,
    list_box: Bubble,
}

impl<'a> LiveGeometry<'a> {
    fn new(layout: &Layout, view: &'a LiveNotificationCenter) -> Option<Self> {
        let viewport_w = layout.bar().width as f32;
        let viewport_h = layout.height as f32;
        if viewport_w < 220. || viewport_h < 245. {
            return None;
        }
        let right = if viewport_w <= 420. { 6. } else { 12. };
        let panel_w = 342_f32.min(viewport_w - right * 2.);
        let panel_x = viewport_w - right - panel_w;
        let x = panel_x + 6.;
        let w = panel_w - 12.;
        let items = &view.items[..view.items.len().min(LIVE_HISTORY_LIMIT)];
        if let Some(item) = view
            .detail
            .and_then(|id| items.iter().find(|item| item.id == id))
        {
            let detail = LiveDetail::new(item, x, w, viewport_h, view.offset);
            let bounds = Bubble::new(
                panel_x,
                39.,
                panel_w,
                detail.card.y + detail.card.h + 8. - 39.,
                0.,
            )
            .rect();
            let list_box = Bubble::new(
                x,
                detail.card.y + DETAIL_BODY_TOP,
                w,
                detail.visible as f32 * DETAIL_LINE_STEP,
                0.,
            );
            let (scrolled, scroll_max) = (
                detail.first,
                detail.lines.len().saturating_sub(detail.visible),
            );
            return Some(Self {
                bounds,
                detail: Some(detail),
                priority: None,
                header: Bubble::new(x + 26., 42., w - 26., 28., 0.),
                clear: None,
                dnd: None,
                rows: Vec::new(),
                empty: None,
                widgets: None,
                scrolled,
                scroll_max,
                list_box,
            });
        }
        let priority_index = items.iter().position(|n| n.urgent);
        let priority = priority_index.map(|i| {
            let item = &items[i];
            let tray = live_button_height(item);
            // At small heights leave room for the header and the first
            // history card. The detail chevron still exposes all commands.
            let extra = if view.hovered == Some(item.id) && viewport_h >= 220. + tray {
                tray
            } else {
                0.
            };
            (Bubble::new(x, 42., w, 67. + extra, 19.), item)
        });
        let header_y = priority.map_or(42., |(b, _)| 122. + b.h - 67.);
        let header = Bubble::new(x, header_y, w, 28., 0.);
        let clear =
            (!items.is_empty()).then(|| Bubble::new(x + w - 22., header_y + 1., 20., 20., 10.));
        let dnd = view
            .available
            .then(|| Bubble::new(x + w - 51., header_y + 1., 20., 20., 10.));

        // Stable first-seen ordering from the timestamp-ordered model. Never
        // mix sources that happen to supply identical app display names.
        let mut groups: Vec<(u64, Vec<&LiveNotification>)> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            if Some(i) == priority_index {
                continue;
            }
            if let Some((_, members)) = groups.iter_mut().find(|(g, _)| *g == item.group) {
                members.push(item);
            } else {
                groups.push((item.group, vec![item]));
            }
        }
        let mut all = Vec::with_capacity(items.len() + 1);
        for (key, members) in groups {
            if members.len() > 1 && view.expanded == Some(key) {
                all.push(LiveRow::Expanded(members[0]));
                all.extend(
                    members
                        .into_iter()
                        .map(|item| LiveRow::card(item, 0, true, w)),
                );
            } else {
                all.push(LiveRow::card(members[0], members.len() - 1, false, w));
            }
        }

        let list_y = header.y + header.h;
        let cell = (w - 9.) / 2.;
        let wh = ((cell / 1.12).max(143.) * 64.).floor() / 64.;
        let usable = viewport_h - 18. - list_y;
        let show_widgets = usable >= wh + 12. + LIVE_STACK_HEIGHT + 16.;
        let capacity = usable - if show_widgets { wh + 12. } else { 0. };
        let (list_height, scroll_max) = match all.split_last() {
            None => (41.59375, 0),
            Some((&last, earlier)) => {
                // Match the start of the visible suffix to what the same
                // row-fit loop below can paint, including a final stack rim.
                let mut total = last.paint_height();
                let mut max = earlier.len();
                for (idx, &row) in earlier.iter().enumerate().rev() {
                    let (h, gap) = row.frame();
                    total += h + gap;
                    if total <= capacity {
                        max = idx;
                    }
                }
                (total, max)
            }
        };
        let scrolled = view.offset.min(scroll_max);
        let mut cursor = list_y;
        let mut tail = 0.;
        let mut rows = Vec::new();
        for &row in all.iter().skip(scrolled) {
            let (h, gap) = row.frame();
            let paint_h = row.paint_height();
            if cursor + paint_h > list_y + capacity {
                break;
            }
            let extra = match row {
                LiveRow::Card { item, more: 0, .. } if view.hovered == Some(item.id) => {
                    let needed = live_button_height(item);
                    if cursor + paint_h + needed <= list_y + capacity {
                        needed
                    } else {
                        0.
                    }
                }
                _ => 0.,
            };
            rows.push((Bubble::new(x, cursor, w, h + extra, 18.), row));
            tail = cursor + paint_h + extra - list_y;
            cursor += h + extra + gap;
        }
        let list_h = list_height.min(capacity).max(tail);
        let empty = all
            .is_empty()
            .then(|| Bubble::new(x, list_y, w, list_h, 18.));
        let widget_y = list_y + list_h + 12.;
        let widgets = show_widgets.then(|| {
            [
                Bubble::new(x, widget_y, cell, wh, 23.),
                Bubble::new(x + cell + 9., widget_y, cell, wh, 23.),
            ]
        });
        let bottom = if show_widgets {
            widget_y + wh
        } else {
            list_y + list_h
        };
        let bounds = Bubble::new(panel_x, 39., panel_w, bottom + 8. - 39., 0.).rect();
        Some(Self {
            bounds,
            detail: None,
            priority,
            header,
            clear,
            dnd,
            rows,
            empty,
            widgets,
            scroll_max,
            scrolled,
            list_box: Bubble::new(x, list_y, w, list_h, 0.),
        })
    }

    fn collapse(row: Bubble) -> Bubble {
        Bubble::new(
            row.x + row.w - 72.625,
            row.y + 3.,
            70.625,
            24.296875,
            12.1484375,
        )
    }

    fn clear_group(row: Bubble) -> Bubble {
        let collapse = Self::collapse(row);
        Bubble::new(
            collapse.x - 70.625 - 6.,
            collapse.y,
            70.625,
            collapse.h,
            collapse.r,
        )
    }

    fn items(&self) -> impl Iterator<Item = (Bubble, &LiveNotification)> + '_ {
        self.priority
            .into_iter()
            .chain(self.rows.iter().filter_map(|&(b, row)| match row {
                LiveRow::Card { item, .. } => Some((b, item)),
                _ => None,
            }))
    }

    fn patches(&self) -> Vec<NotificationPatch> {
        if let Some(detail) = &self.detail {
            return vec![detail.card.patch(true)];
        }
        let card = self.rows.iter().filter_map(|(b, row)| match row {
            LiveRow::Expanded(_) => None,
            _ => Some(b.patch(true)),
        });
        self.priority
            .iter()
            .map(|(b, _)| b.patch(true))
            .chain(card)
            .chain(self.empty.into_iter().map(|b| b.patch(false)))
            .chain(self.widgets.into_iter().flatten().map(|b| b.patch(false)))
            .collect()
    }
}

pub fn live_notifications_popup_bounds(
    layout: &Layout,
    view: &LiveNotificationCenter,
) -> Option<Rect> {
    LiveGeometry::new(layout, view).map(|geo| geo.bounds)
}

pub fn live_notifications_popup_patches(
    layout: &Layout,
    view: &LiveNotificationCenter,
) -> Vec<NotificationPatch> {
    LiveGeometry::new(layout, view).map_or_else(Vec::new, |geo| geo.patches())
}

pub fn live_notification_scroll_limit(layout: &Layout, view: &LiveNotificationCenter) -> usize {
    LiveGeometry::new(layout, view).map_or(0, |geo| geo.scroll_max)
}

pub fn live_notifications_popup_hit(
    layout: &Layout,
    view: &LiveNotificationCenter,
    x: f64,
    y: f64,
) -> Option<LiveNotificationAction> {
    let geo = LiveGeometry::new(layout, view)?;
    if !geo.bounds.contains(x, y) {
        return None;
    }
    if let Some(detail) = &geo.detail {
        if round_bubble_hit(detail.back, x, y) {
            return Some(LiveNotificationAction::HideDetail(detail.item.id));
        }
        let base = Bubble {
            h: detail.content_height,
            ..detail.card
        };
        return live_button_hit(base, detail.item, x, y).or_else(|| {
            (detail.item.has_default_action && rounded_bubble_hit(base, x, y))
                .then_some(LiveNotificationAction::ActivateDefault(detail.item.id))
        });
    }
    if geo.clear.is_some_and(|b| b.rect().contains(x, y)) {
        return Some(LiveNotificationAction::Clear);
    }
    if geo.dnd.is_some_and(|b| b.rect().contains(x, y)) {
        return Some(LiveNotificationAction::ToggleDnd);
    }
    for (b, item) in geo.items() {
        if view.hovered == Some(item.id) && round_bubble_hit(banner_dismiss(b), x, y) {
            return Some(LiveNotificationAction::Dismiss(item.id));
        }
    }
    if let Some((b, item)) = geo.priority {
        let base = Bubble { h: 67., ..b };
        if detail_needed(item, b.w, true, false) && detail_disclosure(base).rect().contains(x, y) {
            return Some(LiveNotificationAction::ShowDetail(item.id));
        }
        if b.h > base.h
            && let Some(action) = live_button_hit(base, item, x, y)
        {
            return Some(action);
        }
        if item.has_default_action && rounded_bubble_hit(base, x, y) {
            return Some(LiveNotificationAction::ActivateDefault(item.id));
        }
    }
    for (b, row) in geo.rows {
        match row {
            LiveRow::Card { item, more, .. } if more > 0 && b.rect().contains(x, y) => {
                return Some(LiveNotificationAction::Expand(item.group));
            }
            LiveRow::Card {
                item,
                more: 0,
                in_group,
                ..
            } => {
                let base = Bubble {
                    h: row.frame().0,
                    ..b
                };
                if detail_disclosure(base).rect().contains(x, y)
                    && detail_needed(item, b.w, false, in_group)
                {
                    return Some(LiveNotificationAction::ShowDetail(item.id));
                }
                if b.h > base.h
                    && let Some(action) = live_button_hit(base, item, x, y)
                {
                    return Some(action);
                }
                if item.has_default_action && rounded_bubble_hit(base, x, y) {
                    return Some(LiveNotificationAction::ActivateDefault(item.id));
                }
            }
            LiveRow::Expanded(item) if LiveGeometry::collapse(b).rect().contains(x, y) => {
                return Some(LiveNotificationAction::Collapse(item.group));
            }
            LiveRow::Expanded(item) if LiveGeometry::clear_group(b).rect().contains(x, y) => {
                return Some(LiveNotificationAction::ClearGroup(item.group));
            }
            _ => (),
        }
    }
    None
}

pub fn live_notifications_popup_hovered(
    layout: &Layout,
    view: &LiveNotificationCenter,
    x: f64,
    y: f64,
) -> Option<u32> {
    if view.detail.is_some() {
        return None;
    }
    let geo = LiveGeometry::new(layout, view)?;
    let current = view.hovered;
    let hovered = geo.items().find(|(b, item)| {
        b.rect().contains(x, y)
            || (current == Some(item.id) && round_bubble_hit(banner_dismiss(*b), x, y))
    });
    hovered.map(|(_, item)| item.id)
}

/// Analytic soft cast shadow for a rounded rectangle. Evaluate in CSS
/// pixels to preserve the falloff on 1× and 2× outputs.
fn cast_shadow(
    pix: &mut Pixmap,
    b: Bubble,
    style: u8,
    color: u32,
    opacity: u8,
    scale: f32,
) -> Option<()> {
    let (offset, sigma, ambient_sigma, spread) = match style {
        1 => (1.1, 0.85, 1.4, 5.),
        2 | 3 => (2.5, 1.75, 3.1, 12.),
        6 => (3., 2.1, 3.5, 12.),
        7 => (3., 1.8, 3.0, 11.),
        _ => (1.7, 1.25, 2.55, 10.),
    };
    let area = Bubble::new(
        b.x - spread,
        b.y - spread,
        b.w + 2. * spread,
        b.h + 2. * spread,
        0.,
    )
    .rect();
    let k = scale.round() as i32;
    let mut shadow = Pixmap::new(
        area.width.checked_mul(k as u32)?,
        area.height.checked_mul(k as u32)?,
    )?;
    let width = shadow.width() as usize;
    let [red, green, blue] = rgb(color).map(f32::from);
    let cx = b.x + b.w / 2.;
    let cy = b.y + b.h / 2.;
    let hx = b.w / 2. - b.r;
    let hy = b.h / 2. - b.r;
    let distance = |x: f32, y: f32| {
        let qx = x.abs() - hx;
        let qy = y.abs() - hy;
        qx.max(0.).hypot(qy.max(0.)) + qx.max(qy).min(0.) - b.r
    };
    // Fast normal CDF approximation, continuous on both sides of the edge.
    let blur_edge = |d: f32, sigma: f32| {
        let x = d / sigma;
        0.5 * (1. - x / (1.6 + x * x).sqrt())
    };
    for (i, px) in shadow.data_mut().chunks_exact_mut(4).enumerate() {
        let x = area.x as f32 + ((i % width) as f32 + 0.5) / scale - cx;
        let y = area.y as f32 + ((i / width) as f32 + 0.5) / scale - cy;
        let d = distance(x, y);
        let outside = (d * scale + 0.5).clamp(0., 1.);
        if outside == 0. {
            continue;
        }
        let direct = blur_edge(distance(x, y - offset), sigma);
        let ambient = blur_edge(distance(x, y - offset * 0.55), ambient_sigma);
        // Taper the final tail continuously to zero before its small raster allocation ends.
        let u = ((spread - d - offset) / 3.).clamp(0., 1.);
        let tail = u * u * (3. - 2. * u);
        let alpha = (direct * 0.61 + ambient * 0.39) * outside * tail * (f32::from(opacity) / 255.);
        px.copy_from_slice(&[red, green, blue, 255.].map(|v| (v * alpha).round() as u8));
    }
    pix.draw_pixmap(
        area.x * k,
        area.y * k,
        shadow.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    Some(())
}

fn glass(pix: &mut Pixmap, b: Bubble, dark: bool, style: u8, tf: Transform) -> Option<()> {
    let (c0, a0, c1, a1, rim, ra, shadow, sa) = match (dark, style) {
        (false, 0 | 5) => (0xf8fbff, 166, 0xeff4fc, 143, 0xffffff, 61, 0x101a2e, 34),
        (true, 0 | 5) => (0x1c222c, 168, 0x161d28, 173, 0xe0eeff, 39, 0x050815, 55),
        (false, 1) => (0xf8fbff, 166, 0xeff4fc, 143, 0xebf2fc, 38, 0x121c2c, 20),
        (true, 1) => (0x1c222c, 168, 0x161d28, 173, 0xdee9fb, 26, 0x050810, 31),
        (false, 2) => (0xfbfbff, 232, 0xf2f4fb, 224, 0xffffff, 64, 0x131a2b, 31),
        (true, 2) => (0x242d3c, 231, 0x1f2633, 227, 0xe0eeff, 39, 0x050812, 61),
        (false, 3) => (0x3a3d46, 255, 0x282b35, 255, 0xffffff, 64, 0x131a2b, 31),
        (true, 3) => (0x3a3d46, 255, 0x282b35, 255, 0xe0eeff, 39, 0x050812, 61),
        (false, 7) => (0xfafbfd, 166, 0xf0f4f9, 145, 0xffffff, 66, 0x101722, 37),
        (true, 7) => (0x1e222a, 163, 0x181d27, 168, 0xe0eeff, 41, 0x050815, 67),
        (true, 6) => (0x1c2029, 158, 0x161b25, 166, 0xd9ecff, 54, 0x040711, 66),
        (false, _) => (0xf7faff, 171, 0xf0f5fc, 148, 0xffffff, 94, 0x1b2334, 38),
        (true, _) => (0x1c2029, 158, 0x161b25, 166, 0xd9ecff, 54, 0x040711, 66),
    };
    cast_shadow(pix, b, style, shadow, sa, tf.sx)?;
    let q = b.outline(0.)?;
    if style == 5 {
        // The underlying stack adds tint to the face in V41. Reproduce
        // that soft coat without compositing the rear cards' edge strokes.
        let (color, top, shoulder, body) = if dark {
            (0x1a212c, 0, 135, 218)
        } else {
            (0xf7faff, 56, 138, 195)
        };
        linear(
            pix,
            &q,
            (b.x, b.y),
            (b.x, b.y + b.h),
            vec![
                stop(0., color, top),
                stop(0.25, color, shoulder),
                stop(0.52, color, body),
                stop(1., color, body),
            ],
            tf,
        );
    }
    let angle = (match style {
        2 | 3 => 145_f32,
        6 => 150_f32,
        _ => 153_f32,
    })
    .to_radians();
    let (dx, dy) = (angle.sin(), -angle.cos());
    let length = (dx.abs() * b.w + dy.abs() * b.h) / 2.;
    let (cx, cy) = (b.x + b.w / 2., b.y + b.h / 2.);
    linear(
        pix,
        &q,
        (cx - dx * length, cy - dy * length),
        (cx + dx * length, cy + dy * length),
        vec![stop(0., c0, a0), stop(1., c1, a1)],
        tf,
    );
    let rim_path = b.outline(0.5)?;
    outlined(pix, &rim_path, rgba(rim, ra), 1., tf);
    let highlight = path(|p| {
        p.move_to(b.x + b.r, b.y + 1.);
        p.line_to(b.x + b.w - b.r, b.y + 1.);
    })?;
    outlined(
        pix,
        &highlight,
        rgba(0xffffff, if dark { 17 } else { 34 }),
        0.8,
        tf,
    );
    Some(())
}

/// Rear cards are painted into a separate group so their rims cannot show
/// through the translucent face. Only the exposed portions are composited.
fn folded_backplates(pix: &mut Pixmap, face: Bubble, dark: bool, scale: u32) -> Option<()> {
    let area = Bubble::new(face.x - 4., face.y - 4., face.w + 8., face.h + 20., 0.).rect();
    let b = face.at(-area.x as f32, -area.y as f32);
    let tf = Transform::from_scale(scale as f32, scale as f32);
    let mut stack = Pixmap::new(
        area.width.checked_mul(scale)?,
        area.height.checked_mul(scale)?,
    )?;
    glass(
        &mut stack,
        Bubble::new(b.x + 15., b.y + 16., b.w - 30., b.h - 5., 18.),
        dark,
        1,
        tf,
    )?;
    glass(
        &mut stack,
        Bubble::new(b.x + 7., b.y + 10., b.w - 14., b.h - 4., 18.),
        dark,
        1,
        tf,
    )?;
    let punch = Paint {
        blend_mode: BlendMode::DestinationOut,
        ..Paint::default()
    };
    stack.fill_path(&b.outline(0.)?, &punch, FillRule::Winding, tf, None);
    pix.draw_pixmap(
        area.x * scale as i32,
        area.y * scale as i32,
        stack.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    Some(())
}

fn text_mask(mask: &mut Painter<'_>, s: &str, x: f32, y: f32, size: f32, w: TextWeight) {
    mask.text_weight(s, x, y, size, w, rgb(0xffffff));
}
/// A title-only, softly blurred downward shadow. The original glyph
/// coverage is composited once, with no dilation, stroke, or extra outline.
fn heading_contrast(glyphs: &Pixmap, scale: u32) -> Option<Pixmap> {
    let width = glyphs.width() as usize;
    let height = glyphs.height() as usize;
    let k = scale as f32;
    let sigma = 1.06 * k;
    let spread = (3. * sigma + k).ceil() as isize;
    let kernel = |offset: f32| {
        let weights: Vec<_> = (-spread..=spread)
            .map(|i| (-0.5 * ((i as f32 - offset) / sigma).powi(2)).exp())
            .collect();
        let sum: f32 = weights.iter().sum();
        weights.into_iter().map(|v| v / sum).collect::<Vec<_>>()
    };
    let (xs, ys) = (kernel(0.), kernel(1.22 * k));
    let mut horizontal = vec![0_f32; width * height];
    for (i, a) in horizontal.iter_mut().enumerate() {
        let x = (i % width) as isize;
        let row = i / width * width;
        for (dx, weight) in (-spread..=spread).zip(&xs) {
            if (0..width as isize).contains(&(x - dx)) {
                let source = (row + (x - dx) as usize) * 4 + 3;
                *a += (f32::from(glyphs.data()[source]) / 255.) * weight;
            }
        }
    }

    let mut contrast = Pixmap::new(glyphs.width(), glyphs.height())?;
    for (i, px) in contrast.data_mut().chunks_exact_mut(4).enumerate() {
        let x = i % width;
        let y = (i / width) as isize;
        let shadow: f32 = (-spread..=spread)
            .zip(&ys)
            .filter(|(dy, _)| (0..height as isize).contains(&(y - dy)))
            .map(|(dy, weight)| horizontal[(y - dy) as usize * width + x] * weight)
            .sum::<f32>()
            * 0.77;
        let alpha = shadow;
        px.copy_from_slice(&[20., 24., 37., 255.].map(|v| (v * alpha).round() as u8));
    }
    Some(contrast)
}

fn white_coverage_to_alpha(mask: &mut Pixmap) {
    // Painter stores glyph coverage in RGB; its alpha is for opaque text
    // targets. This heading is instead composited over arbitrary live glass.
    for px in mask.data_mut().chunks_exact_mut(4) {
        let a = px[0];
        px.fill(a);
    }
}

fn heading(pix: &mut Pixmap, fonts: &Fonts, head: Bubble, scale: u32, baseline: f32) -> Option<()> {
    heading_labeled(pix, fonts, head, scale, baseline, "Центр уведомлений")
}

fn heading_labeled(
    pix: &mut Pixmap,
    fonts: &Fonts,
    head: Bubble,
    scale: u32,
    baseline: f32,
    label: &str,
) -> Option<()> {
    let x = head.x.floor() as i32 - 4;
    let y = head.y.floor() as i32 - 4;
    let mut title = Painter::new(head.w.min(208.).ceil() as u32 + 8, 32, scale, fonts)?;
    text_mask(
        &mut title,
        label,
        head.x + 2. - x as f32,
        head.y + baseline - y as f32,
        15.5,
        TextWeight::SemiBold,
    );
    let mut glyphs = title.finish();
    white_coverage_to_alpha(&mut glyphs);
    let contrast = heading_contrast(&glyphs, scale)?;
    for layer in [&contrast, &glyphs] {
        pix.draw_pixmap(
            x * scale as i32,
            y * scale as i32,
            layer.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
    }
    Some(())
}

fn centered(mask: &mut Painter<'_>, s: &str, x: f32, y: f32, size: f32, w: TextWeight) {
    let left = x - mask.measure_weight(s, size, w) / 2.;
    text_mask(mask, s, left, y, size, w);
}
fn words(text: &Painter<'_>, s: &'static str, size: f32, width: f32) -> Vec<&'static str> {
    if text.measure(s, size, false) <= width {
        return vec![s];
    }
    let mut lines = Vec::new();
    let mut start = 0;
    while start < s.len() && lines.len() < 2 {
        let mut last = start;
        let tail = &s[start..];
        for (i, c) in tail.char_indices() {
            if c == ' ' && text.measure(&s[start..start + i], size, false) <= width {
                last = start + i;
            }
        }
        if text.measure(tail, size, false) <= width || last == start {
            lines.push(tail);
            break;
        }
        lines.push(&s[start..last]);
        start = last + 1;
    }
    lines
}

fn icon(pix: &mut Pixmap, kind: Kind, x: f32, y: f32, scale: u32) -> Option<()> {
    let k = scale as f32;
    let tf = Transform::from_scale(k, k);
    let badge = Bubble::new(x, y, 28., 28., 8.);
    let q = badge.outline(0.)?;
    let (c0, c1) = match kind {
        Kind::Urgent => (0xffffff, 0xe5edfa),
        Kind::Message => (0x68cf77, 0x269658),
        Kind::Mail => (0x61cdf6, 0x377de1),
    };
    linear(
        pix,
        &q,
        (x, y),
        (x + 10., y + 28.),
        vec![stop(0., c0, 255), stop(1., c1, 255)],
        tf,
    );
    if !matches!(kind, Kind::Urgent) {
        let tf = Transform::from_row(0.85 * k, 0., 0., 0.85 * k, (x + 5.5) * k, (y + 5.5) * k);
        if matches!(kind, Kind::Mail) {
            outlined(
                pix,
                &svg_rect(3.7, 5.3, 12.6, 9.4, 2.)?,
                rgba(0xffffff, 255),
                1.7,
                tf,
            );
            let glyph = path(|p| {
                p.move_to(4.8, 7.2);
                p.line_to(10., 10.8);
                p.line_to(15.2, 7.2);
            })?;
            outlined(pix, &glyph, rgba(0xffffff, 255), 1.7, tf);
        } else {
            let glyph = path(|p| {
                p.move_to(16., 12.);
                p.cubic_to(15.3, 14.8, 13., 16., 10., 16.);
                p.line_to(8., 16.);
                p.line_to(5., 18.);
                p.line_to(5.7, 15.);
                p.cubic_to(4.6, 14., 4., 12.7, 4., 11.);
                p.cubic_to(4., 8.2, 6.8, 6., 10., 6.);
                p.cubic_to(14., 6., 16., 8., 16., 11.);
                p.close();
            })?;
            outlined(pix, &glyph, rgba(0xffffff, 255), 1.7, tf);
        }
    }
    Some(())
}

fn month_index(clock: NotificationClock) -> usize {
    (clock.month.clamp(1, 12) - 1) as usize
}
fn month_days(clock: NotificationClock) -> u8 {
    let y = clock.year;
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    [
        31,
        28 + u8::from(leap),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ][month_index(clock)]
}
fn monday_first(clock: NotificationClock) -> u8 {
    let m = month_index(clock) + 1;
    let y = i32::from(clock.year.max(1)) - i32::from(m < 3);
    let sun = (y + y / 4 - y / 100 + y / 400 + [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4][m - 1] + 1) % 7;
    ((sun + 6) % 7) as u8
}

fn disk(pix: &mut Pixmap, cx: f32, cy: f32, r: f32, color: u32, tf: Transform) -> Option<()> {
    filled(
        pix,
        &SkRect::from_xywh(cx - r, cy - r, r * 2., r * 2.).and_then(PathBuilder::from_oval)?,
        rgba(color, 255),
        tf,
    );
    Some(())
}
fn clock_diameter(viewport_width: u32) -> f32 {
    (0.19 * viewport_width as f32).clamp(51., 88.)
}

fn clock_face(
    pix: &mut Pixmap,
    b: Bubble,
    diameter: f32,
    clock: NotificationClock,
    tf: Transform,
) -> Option<()> {
    let (cx, cy) = (b.x + b.w / 2., b.y + b.h / 2. + 0.0078125);
    let r = (diameter / 2.).min((b.w - 20.) / 2.);
    disk(pix, cx, cy + 2., r + 1., 0x262331, tf)?;
    disk(pix, cx, cy, r, 0xfff8f6, tf)?;
    for tick in 0..12 {
        let a = std::f32::consts::TAU * tick as f32 / 12.;
        let (dx, dy) = (a.sin(), -a.cos());
        let q = path(|p| {
            p.move_to(cx + dx * (r * 0.72), cy + dy * (r * 0.72));
            p.line_to(cx + dx * (r - 4.), cy + dy * (r - 4.));
        })?;
        outlined(pix, &q, rgba(0xa6a0a7, 255), 1.4, tf);
    }
    for (angle, length, width) in [
        (
            f32::from(clock.hour % 12) * 30. + f32::from(clock.minute) / 2.,
            r * 0.5,
            3.,
        ),
        (f32::from(clock.minute) * 6., r * 0.74, 2.),
    ] {
        let a = angle.to_radians();
        let q = path(|p| {
            p.move_to(cx, cy);
            p.line_to(cx + a.sin() * length, cy - a.cos() * length);
        })?;
        outlined(pix, &q, rgba(0x332339, 255), width, tf);
    }
    disk(pix, cx, cy, 3.7, 0xffffff, tf)?;
    disk(pix, cx, cy, 3., 0x4a2a4d, tf)
}

fn recolor_text(pix: &mut Pixmap, mut im: Pixmap, color: u32) {
    let [r, g, b] = rgb(color);
    for px in im.data_mut().chunks_exact_mut(4) {
        let a = u16::from(px[0]);
        px.copy_from_slice(&[
            ((u16::from(r) * a + 127) / 255) as u8,
            ((u16::from(g) * a + 127) / 255) as u8,
            ((u16::from(b) * a + 127) / 255) as u8,
            a as u8,
        ]);
    }
    pix.draw_pixmap(
        0,
        0,
        im.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
}

/// Present notifications as plain text. Remove layout controls, retain
/// recognizable text and fit within the notification's chrome.
fn clean_live_text(s: &str) -> String {
    s.chars().take(512).filter_map(|c| {
        if matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
            None
        } else if c.is_whitespace() {
            Some(' ')
        } else {
            (!c.is_control()).then_some(c)
        }
    }).collect()
}

fn live_label(p: &Painter<'_>, s: &str, size: f32, weight: TextWeight, width: f32) -> String {
    let clean = clean_live_text(s);
    let clean = clean.trim();
    if p.measure_weight(clean, size, weight) <= width {
        return clean.to_owned();
    }
    let dots = "…";
    let remaining = width - p.measure_weight(dots, size, weight);
    if remaining < 0. {
        return String::new();
    }
    let mut stop = 0;
    for (i, ch) in clean.char_indices() {
        let next = i + ch.len_utf8();
        if p.measure_weight(&clean[..next], size, weight) > remaining {
            break;
        }
        stop = next;
    }
    format!("{}{dots}", clean[..stop].trim_end())
}

fn live_text(
    p: &mut Painter<'_>,
    s: &str,
    origin: (f32, f32),
    size: f32,
    weight: TextWeight,
    color: u32,
    max_width: f32,
) {
    let s = live_label(p, s, size, weight, max_width);
    p.text_over(&s, origin, size, weight, rgb(color));
}

fn live_center(
    p: &mut Painter<'_>,
    s: &str,
    b: Bubble,
    baseline: f32,
    size: f32,
    weight: TextWeight,
    color: u32,
) {
    let s = live_label(p, s, size, weight, b.w - 8.);
    let left = b.x + (b.w - p.measure_weight(&s, size, weight)) / 2.;
    p.text_over(&s, (left, baseline), size, weight, rgb(color));
}

const NOTIFICATION_ICON_BOX: f32 = 28.;

fn live_notice_icon(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    item: &LiveNotification,
    scale: u32,
) -> Option<()> {
    let Some(icon) = &item.icon else {
        return generic_notice_icon(pixmap, x, y, item.urgent, scale);
    };
    icon.paint_fitted(pixmap, x, y, NOTIFICATION_ICON_BOX, scale);
    Some(())
}

fn generic_notice_icon(pix: &mut Pixmap, x: f32, y: f32, urgent: bool, scale: u32) -> Option<()> {
    let k = scale as f32;
    let tf = Transform::from_scale(k, k);
    let badge = Bubble::new(x, y, 28., 28., 8.);
    let (hi, lo) = if urgent {
        (0xeaa74c, 0xc7662d)
    } else {
        (0x7e9fcc, 0x526d9e)
    };
    linear(
        pix,
        &badge.outline(0.)?,
        (x, y),
        (x + 10., y + 28.),
        vec![stop(0., hi, 255), stop(1., lo, 255)],
        tf,
    );
    let bell = path(|p| {
        p.move_to(x + 14., y + 7.);
        p.cubic_to(x + 11., y + 7., x + 9.5, y + 9.7, x + 9.5, y + 12.5);
        p.cubic_to(x + 9.5, y + 15.5, x + 9., y + 16.8, x + 7.7, y + 18.);
        p.line_to(x + 20.3, y + 18.);
        p.cubic_to(x + 19., y + 16.8, x + 18.5, y + 15.5, x + 18.5, y + 12.5);
        p.cubic_to(x + 18.5, y + 9.7, x + 17., y + 7., x + 14., y + 7.);
        p.close();
        p.move_to(x + 12.2, y + 20.);
        p.quad_to(x + 14., y + 22., x + 15.8, y + 20.);
    })?;
    outlined(pix, &bell, rgba(0xffffff, 255), 1.4, tf);
    Some(())
}

fn moon_button(p: &mut Painter<'_>, b: Bubble, dark: bool, enabled: bool, tf: Transform) {
    let pix = p.pixmap_mut();
    let (c, a) = if enabled {
        (0x7456d4, 241)
    } else if dark {
        (0xb2c3df, 59)
    } else {
        (0xeef3ff, 140)
    };
    b.draw(pix, c, a, tf);
    if let Some(q) = b.outline(0.5) {
        outlined(pix, &q, rgba(0xffffff, 51), 1., tf);
    }
    let (cx, cy) = (b.x + 10., b.y + 10.);
    if let Some(moon) = path(|p| {
        p.move_to(cx + 1., cy - 5.);
        p.cubic_to(cx - 1.8, cy - 4.4, cx - 2.8, cy - 0.2, cx - 0.2, cy + 1.7);
        p.cubic_to(cx + 1.5, cy + 3., cx + 3.7, cy + 2.5, cx + 5., cy + 1.);
        p.cubic_to(cx + 4.3, cy + 4.2, cx + 1., cy + 6., cx - 2., cy + 4.7);
        p.cubic_to(cx - 6.5, cy + 2.8, cx - 6.1, cy - 4.5, cx + 1., cy - 5.);
        p.close();
    }) {
        filled(
            pix,
            &moon,
            rgba(if enabled || dark { 0xffffff } else { 0x212839 }, 255),
            tf,
        );
    }
}

enum LiveCardMode {
    Priority {
        disclose: bool,
    },
    History {
        more: usize,
        in_group: bool,
        wrapped: bool,
        disclose: bool,
    },
}

fn live_source(item: &LiveNotification) -> &str {
    let app = item.app.trim();
    if app.is_empty() {
        "Приложение"
    } else {
        app
    }
}

fn live_title(item: &LiveNotification) -> &str {
    let title = item.title.trim();
    if title.is_empty() {
        live_source(item)
    } else {
        title
    }
}

/// Source is secondary metadata, independent from both payload fields.
fn separate_live_source(item: &LiveNotification) -> Option<&str> {
    let app = item.app.trim();
    (!app.is_empty() && app != "Приложение" && !app.eq_ignore_ascii_case(live_title(item)))
        .then_some(app)
}

fn source_metadata(
    p: &Painter<'_>,
    item: &LiveNotification,
    title: &str,
    allowed: f32,
) -> Option<(String, f32)> {
    let app = separate_live_source(item)?;
    let used = p.measure_weight(title, 13., TextWeight::SemiBold);
    let budget = (allowed - used - 12.).min(96.);
    let available = p.measure_weight(app, 10., TextWeight::Regular);
    if budget < available.min(27.) {
        return None;
    }
    let text = live_label(p, app, 10., TextWeight::Regular, budget);
    let width = p.measure_weight(&text, 10., TextWeight::Regular);
    (!text.is_empty()).then_some((text, allowed - width))
}

/// Wrap once at the last fitting word, or at a character boundary for
/// long tokens. The second line uses the same single-line ellipsis path.
fn live_body_prefix(text: &str, width: f32) -> (&str, &str) {
    fit_line(text, width, DetailWeight::Body)
}

fn fit_line(text: &str, width: f32, kind: DetailWeight) -> (&str, &str) {
    let mut word_end = None;
    let mut char_end = 0;
    for (index, ch) in text.char_indices() {
        if ch.is_whitespace() && index > 0 {
            word_end = Some(index);
        }
        let end = index + ch.len_utf8();
        if kind.width(&text[..end]) > width {
            break;
        }
        char_end = end;
    }
    let index = if char_end == text.len() {
        char_end
    } else {
        word_end.unwrap_or(char_end)
    };
    (text[..index].trim_end(), text[index..].trim_start())
}

fn paint_live_card(
    canvas: &mut Painter<'_>,
    b: Bubble,
    item: &LiveNotification,
    mode: LiveCardMode,
    dark: bool,
    scale: u32,
) -> Option<()> {
    let priority = matches!(mode, LiveCardMode::Priority { .. });
    let (more, in_group, wrapped, disclose) = match mode {
        LiveCardMode::Priority { disclose } => (0, true, false, disclose),
        LiveCardMode::History {
            more,
            in_group,
            wrapped,
            disclose,
        } => (more, in_group, wrapped, disclose),
    };
    let pix = canvas.pixmap_mut();
    let tf = Transform::from_scale(scale as f32, scale as f32);
    if more > 0 {
        folded_backplates(pix, b, dark, scale)?;
    }
    glass(pix, b, dark, if more > 0 { 5 } else { 0 }, tf)?;
    let content_h = if priority {
        67.
    } else if more > 0 {
        LIVE_STACK_HEIGHT
    } else if wrapped {
        LIVE_WRAPPED_HEIGHT
    } else {
        LIVE_CARD_HEIGHT
    };
    let has_tray = b.h > content_h;
    let b = Bubble { h: content_h, ..b };
    live_notice_icon(
        pix,
        b.x + 13.,
        b.y + b.h / 2. - NOTIFICATION_ICON_BOX / 2.,
        item,
        scale,
    )?;
    let bold = TextWeight::SemiBold;
    let regular = TextWeight::Regular;
    let ink = if dark { 0xf8faff } else { 0x121824 };
    let sub = if dark { 0xe4ebf5 } else { 0x293346 };
    let width = b.w - 52. - 13.;
    let x = b.x + 52.;
    let title = live_title(item);
    let primary = b.y
        + if priority {
            37.
        } else if more > 0 {
            35.
        } else {
            23.
        };
    if more > 0 || priority {
        let meta = if priority {
            separate_live_source(item)
                .map_or_else(|| "СРОЧНОЕ".to_owned(), |app| format!("СРОЧНОЕ · {app}"))
        } else if live_source(item) == title {
            format!("Ещё {more}")
        } else {
            format!("{} · ещё {more}", live_source(item))
        };
        live_text(
            canvas,
            &meta,
            (x, primary - 17.),
            if priority { 9. } else { 10. },
            if priority { bold } else { regular },
            sub,
            width - 44.,
        );
    }
    let time = live_label(canvas, &item.time, 10., regular, 43.);
    let time_w = canvas.measure_weight(&time, 10., regular);
    let time_right = width - if disclose { 22. } else { 0. };
    canvas.text_over(
        &time,
        (x + time_right - time_w, b.y + 20.),
        10.,
        regular,
        rgb(sub),
    );
    let allowed_title = if priority || more > 0 {
        width
    } else {
        time_right - if time.is_empty() { 0. } else { time_w + 8. }
    };
    let label = live_label(canvas, title, 13., bold, allowed_title);
    canvas.text_over(&label, (x, primary), 13., bold, rgb(ink));
    if !in_group && !priority && more == 0 {
        if let Some((source, dx)) = source_metadata(canvas, item, &label, allowed_title) {
            canvas.text_over(&source, (x + dx, primary), 10., regular, rgb(sub));
        }
    }
    if wrapped {
        let clean = clean_live_text(&item.body);
        let body_width = b.w - LIVE_BODY_INSETS;
        let (first, second) = live_body_prefix(clean.trim(), body_width);
        live_text(
            canvas,
            first,
            (x, primary + 16.),
            12.,
            regular,
            sub,
            body_width,
        );
        live_text(
            canvas,
            second,
            (x, primary + 30.2),
            12.,
            regular,
            sub,
            body_width,
        );
    } else {
        live_text(
            canvas,
            &item.body,
            (x, primary + 16.),
            12.,
            regular,
            sub,
            if more == 0 && !priority {
                b.w - LIVE_BODY_INSETS
            } else {
                width
            },
        );
    }
    if disclose {
        paint_live_chevron(canvas, detail_disclosure(b), false, dark, tf)?;
    }
    if has_tray {
        paint_live_buttons(canvas, b, item, dark, tf);
    }
    Some(())
}

fn paint_live_buttons(
    canvas: &mut Painter<'_>,
    base: Bubble,
    item: &LiveNotification,
    dark: bool,
    tf: Transform,
) {
    let (fill, opacity, foreground) = if dark {
        (0xafbed4, 52, 0xf5f7fc)
    } else {
        (0xf2f6ff, 151, 0x263142)
    };
    for (button, _, action) in live_button_tray(base, item) {
        button.draw(canvas.pixmap_mut(), fill, opacity, tf);
        live_center(
            canvas,
            &action.label,
            button,
            button.y + 14.7,
            11.,
            TextWeight::SemiBold,
            foreground,
        );
    }
}

fn paint_live_chevron(
    canvas: &mut Painter<'_>,
    b: Bubble,
    back: bool,
    dark: bool,
    tf: Transform,
) -> Option<()> {
    let pix = canvas.pixmap_mut();
    let (c, a, ink) = if dark {
        (0xb2c3df, 42, 0xf1f5fa)
    } else {
        (0xf2f6ff, 116, 0x252d3b)
    };
    b.draw(pix, c, a, tf);
    let x = b.x + b.w / 2.;
    let y = b.y + b.h / 2.;
    let direction = if back { -1. } else { 1. };
    let q = path(|p| {
        p.move_to(x - direction * 1.5, y - 3.25);
        p.line_to(x + direction * 1.8, y);
        p.line_to(x - direction * 1.5, y + 3.25);
    })?;
    outlined(pix, &q, rgba(ink, 245), 1.25, tf);
    Some(())
}

fn paint_live_dismiss(canvas: &mut Painter<'_>, b: Bubble, dark: bool, scale: u32) -> Option<()> {
    let pix = canvas.pixmap_mut();
    let tf = Transform::from_scale(scale as f32, scale as f32);
    let (fill, ink) = if dark {
        (0x535c6a, 0xffffff)
    } else {
        (0xe5eaf0, 0x2c3541)
    };
    cast_shadow(pix, b, 1, 0x0b102a, 37, scale as f32)?;
    b.draw(pix, fill, 238, tf);
    live_center(canvas, "×", b, b.y + 14.5, 15., TextWeight::Regular, ink);
    Some(())
}

fn paint_live_detail(
    canvas: &mut Painter<'_>,
    detail: &LiveDetail<'_>,
    dx: f32,
    dy: f32,
    dark: bool,
    scale: u32,
) -> Option<()> {
    let item = detail.item;
    let card = detail.card.at(dx, dy);
    let pix = canvas.pixmap_mut();
    let tf = Transform::from_scale(scale as f32, scale as f32);
    glass(pix, card, dark, 0, tf)?;
    live_notice_icon(pix, card.x + 13., card.y + 12., item, scale)?;
    let x = card.x + 52.;
    let width = card.w - 65.;
    let y = card.y + 23.;
    let colors = if dark {
        (0xf8faff, 0xe4ebf5)
    } else {
        (0x121824, 0x293346)
    };
    let regular = TextWeight::Regular;
    let time = live_label(canvas, &item.time, 10., regular, 43.);
    let time_width = canvas.measure_weight(&time, 10., regular);
    canvas.text_over(
        &time,
        (x + width - time_width, y),
        10.,
        regular,
        rgb(colors.1),
    );
    if live_source(item) != live_title(item) {
        live_text(
            canvas,
            live_source(item),
            (x, y),
            11.,
            regular,
            colors.1,
            width - time_width - 8.,
        );
    }
    let body_y = card.y + DETAIL_BODY_TOP + 11.;
    for (n, (kind, line)) in detail
        .lines
        .iter()
        .skip(detail.first)
        .take(detail.visible)
        .enumerate()
    {
        let color = match kind {
            DetailWeight::Title => colors.0,
            DetailWeight::Body => colors.1,
        };
        // All retained characters belong in disclosure. Bundled Inter fits
        // by construction. A local font override may be wider; fit that line
        // instead of adding an ellipsis that could lose already-wrapped text.
        let weight = kind.weight();
        let size = kind.size();
        let advance = canvas.measure_weight(line, size, weight);
        let size = if advance > width {
            size * (width / advance)
        } else {
            size
        };
        canvas.text_over(
            line,
            (x, body_y + n as f32 * DETAIL_LINE_STEP),
            size,
            weight,
            rgb(color),
        );
    }
    if card.h > detail.content_height {
        paint_live_buttons(
            canvas,
            Bubble {
                h: detail.content_height,
                ..card
            },
            item,
            dark,
            tf,
        );
    }
    paint_live_chevron(canvas, detail.back.at(dx, dy), true, dark, tf)?;
    Some(())
}

fn paint_live_scrollbar(
    p: &mut Painter<'_>,
    r: Bubble,
    scrolled: usize,
    scroll_max: usize,
    dark: bool,
    tf: Transform,
) {
    if scroll_max > 0 {
        let thumb = (r.h * 0.22).clamp(12., 40.);
        let at = r.y + (r.h - thumb) * scrolled as f32 / scroll_max as f32;
        Bubble::new(r.x + r.w + 3., at, 2., thumb, 1.).draw(
            p.pixmap_mut(),
            if dark { 0xe0eeff } else { 0x28354c },
            117,
            tf,
        );
    }
}

pub fn render_live_notifications_popup(
    layout: &Layout,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    view: &LiveNotificationCenter,
    clock: NotificationClock,
) -> Option<Layer> {
    let geo = LiveGeometry::new(layout, view)?;
    let x = geo.bounds.x - MARGIN;
    let y = geo.bounds.y - MARGIN;
    let w = geo.bounds.width + 2 * MARGIN as u32;
    let h = geo.bounds.height + 2 * MARGIN as u32;
    let local = |b: Bubble| b.at(-x as f32, -y as f32);
    let mut p = Painter::new(w, h, scale, fonts)?;
    let tf = Transform::from_scale(scale as f32, scale as f32);
    let bold = TextWeight::SemiBold;
    let regular = TextWeight::Regular;
    let head = local(geo.header);
    let label = if geo.detail.is_some() {
        "Уведомление"
    } else if head.w < 233. {
        "Уведомления"
    } else {
        "Центр уведомлений"
    };
    heading_labeled(p.pixmap_mut(), fonts, head, scale, 16.4, label)?;
    if let Some(detail) = &geo.detail {
        paint_live_detail(&mut p, detail, -x as f32, -y as f32, dark, scale)?;
    }
    if let Some((b, item)) = geo.priority {
        paint_live_card(
            &mut p,
            local(b),
            item,
            LiveCardMode::Priority {
                disclose: detail_needed(item, b.w, true, false),
            },
            dark,
            scale,
        )?;
    }
    if let Some(rect) = geo.dnd {
        moon_button(&mut p, local(rect), dark, view.dnd, tf);
    }
    if let Some(rect) = geo.clear {
        let b = local(rect);
        let (c, a) = if dark {
            (0xb2c3df, 59)
        } else {
            (0xeef3ff, 140)
        };
        let pix = p.pixmap_mut();
        b.draw(pix, c, a, tf);
        if let Some(q) = b.outline(0.5) {
            outlined(pix, &q, rgba(0xffffff, 51), 1., tf);
        }
        live_center(
            &mut p,
            "×",
            b,
            b.y + 14.,
            15.,
            TextWeight::Medium,
            if dark { 0xffffff } else { 0x121824 },
        );
    }
    for &(b, row) in &geo.rows {
        let b = local(b);
        match row {
            LiveRow::Card {
                item,
                more,
                in_group,
                wrapped,
            } => paint_live_card(
                &mut p,
                b,
                item,
                LiveCardMode::History {
                    more,
                    in_group,
                    wrapped,
                    disclose: more == 0 && detail_needed(item, b.w, false, in_group),
                },
                dark,
                scale,
            )?,
            LiveRow::Expanded(item) => {
                for (button, label) in [
                    (LiveGeometry::collapse(b), "Свернуть"),
                    (LiveGeometry::clear_group(b), "Очистить"),
                ] {
                    button.draw(p.pixmap_mut(), 0x302534, 153, tf);
                    live_center(&mut p, label, button, button.y + 16., 11., bold, 0xffffff);
                }
                live_text(
                    &mut p,
                    live_source(item),
                    (b.x + 7., b.y + 19.),
                    11.,
                    bold,
                    0xffffff,
                    b.w - 162.,
                );
            }
        }
    }
    if let Some(hovered) = view.hovered
        && let Some((b, _)) = geo.items().find(|(_, item)| item.id == hovered)
    {
        paint_live_dismiss(&mut p, banner_dismiss(local(b)), dark, scale)?;
    }
    if let Some(rect) = geo.empty {
        let b = local(rect);
        glass(p.pixmap_mut(), b, dark, 4, tf)?;
        live_center(
            &mut p,
            if view.available {
                "Нет новых уведомлений"
            } else {
                "Служба уведомлений не запущена"
            },
            b,
            b.y + b.h / 2. + 4.,
            12.,
            regular,
            if dark { 0xd9e1eb } else { 0x323948 },
        );
    }
    paint_live_scrollbar(
        &mut p,
        local(geo.list_box),
        geo.scrolled,
        geo.scroll_max,
        dark,
        tf,
    );
    if let Some(widgets) = geo.widgets {
        paint_live_widgets(
            &mut p,
            widgets.map(local),
            layout,
            dark,
            fonts,
            clock,
            scale,
        )?;
    }
    clip_vertical(p.pixmap_mut(), geo.bounds.height, scale);
    Some(Layer {
        pixmap: p.finish(),
        x,
        y,
    })
}

#[allow(clippy::too_many_arguments)]
fn paint_live_widgets(
    p: &mut Painter<'_>,
    [left, right]: [Bubble; 2],
    layout: &Layout,
    dark: bool,
    fonts: &Fonts,
    clock: NotificationClock,
    scale: u32,
) -> Option<()> {
    let x = left.x.floor() as i32 - MARGIN;
    let y = left.y.floor() as i32 - MARGIN;
    let w = ((right.x + right.w).ceil() as i32 - x + MARGIN)
        .try_into()
        .ok()?;
    let h = ((right.y + right.h).ceil() as i32 - y + MARGIN)
        .try_into()
        .ok()?;
    let mut canvas = Painter::new(w, h, scale, fonts)?;
    let mut masks: Vec<_> = (0..9)
        .map(|_| Painter::new(w, h, scale, fonts))
        .collect::<Option<_>>()?;
    let tf = Transform::from_scale(scale as f32, scale as f32);
    let pix = canvas.pixmap_mut();
    paint_widgets(
        pix,
        &mut masks,
        [left, right].map(|b| b.at(-x as f32, -y as f32)),
        layout.bar().width,
        clock,
        tf,
        dark,
    )?;
    for (i, mask) in masks.into_iter().enumerate() {
        let color = match i {
            0 => 0xffffff,
            4 => {
                if dark {
                    0xf4f8fe
                } else {
                    0x232d3c
                }
            }
            5 => {
                if dark {
                    0xc7d6e6
                } else {
                    0x49566b
                }
            }
            6 => 0xe1d7e4,
            _ => continue,
        };
        recolor_text(pix, mask.finish(), color);
    }
    let image = canvas.finish();
    p.pixmap_mut().draw_pixmap(
        x * scale as i32,
        y * scale as i32,
        image.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    Some(())
}

fn paint_widgets(
    pix: &mut Pixmap,
    masks: &mut [Painter<'_>],
    [cal, face]: [Bubble; 2],
    viewport_width: u32,
    clock: NotificationClock,
    tf: Transform,
    dark: bool,
) -> Option<()> {
    let bold = TextWeight::SemiBold;
    let regular = TextWeight::Regular;
    let medium = TextWeight::Medium;
    glass(pix, cal, dark, 2, tf)?;
    glass(pix, face, dark, 3, tf)?;
    text_mask(
        &mut masks[5],
        "КАЛЕНДАРЬ",
        cal.x + 11.,
        cal.y + 20.,
        10.,
        bold,
    );
    let day = clock.day.clamp(1, month_days(clock)).to_string();
    let day_x = cal.x + 11.;
    text_mask(&mut masks[4], &day, day_x, cal.y + 45., 22., medium);
    let month_x = day_x + masks[4].measure_weight(&day, 22., medium) + 6.;
    text_mask(
        &mut masks[5],
        MONTH[month_index(clock)],
        month_x,
        cal.y + 45.,
        10.,
        regular,
    );
    let cell = (cal.w - 28.) / 7.;
    for (i, s) in ["П", "В", "С", "Ч", "П", "С", "В"].into_iter().enumerate() {
        centered(
            &mut masks[5],
            s,
            cal.x + 11. + cell / 2. + i as f32 * (cell + 1.),
            cal.y + 61.,
            9.,
            bold,
        );
    }
    let start = monday_first(clock);
    for n in 1..=month_days(clock) {
        let index = n - 1 + start;
        let cx = cal.x + 11. + cell / 2. + f32::from(index % 7) * (cell + 1.);
        let base = cal.y + 72. + f32::from(index / 7) * 12.;
        let selected = n == clock.day;
        if selected {
            Bubble::new(cx - cell / 2., base - 8., cell, 11., 6.).draw(pix, 0xc64059, 255, tf);
        }
        centered(
            &mut masks[if selected { 0 } else { 4 }],
            &n.to_string(),
            cx,
            base,
            9.,
            if selected { bold } else { regular },
        );
    }
    text_mask(
        &mut masks[6],
        "МЕСТНОЕ ВРЕМЯ",
        face.x + 11.,
        face.y + 20.,
        10.,
        bold,
    );
    clock_face(pix, face, clock_diameter(viewport_width), clock, tf)?;
    centered(
        &mut masks[6],
        &format!("{:02}:{:02}", clock.hour % 24, clock.minute % 60),
        face.x + face.w / 2.,
        face.y + face.h - 12.,
        10.,
        bold,
    );

    Some(())
}

fn banner_card(layout: &Layout) -> Option<Bubble> {
    let viewport = layout.bar().width as f32;
    if viewport < 220. || layout.height < 105 {
        return None;
    }
    let right = if viewport <= 420. { 12. } else { 18. };
    let width = 330_f32.min(viewport - right * 2.);
    // Leave room for the same word wrapping on compact displays below 302px.
    let height = if width < 278. { 64. } else { 58. };
    Some(Bubble::new(
        viewport - right - width,
        42.,
        width,
        height,
        18.,
    ))
}

fn banner_dismiss(card: Bubble) -> Bubble {
    Bubble::new(card.x - 3., card.y - 3., 20., 20., 10.)
}

fn banner_bounds_for(card: Bubble) -> Rect {
    Bubble::new(card.x - 3., card.y - 3., card.w + 3., card.h + 3., card.r).rect()
}

pub fn notification_banner_bounds(layout: &Layout) -> Option<Rect> {
    Some(banner_bounds_for(banner_card(layout)?))
}

pub fn notification_banner_patch(layout: &Layout) -> Option<NotificationPatch> {
    Some(banner_card(layout)?.patch(true))
}

fn live_banner_card(layout: &Layout, item: &LiveNotification, hovered: bool) -> Option<Bubble> {
    let base = banner_card(layout)?;
    let tray = if hovered {
        live_button_height(item)
    } else {
        0.
    };
    let height = if base.y + base.h + tray + 8. <= layout.height as f32 {
        base.h + tray
    } else {
        base.h
    };
    Some(Bubble { h: height, ..base })
}

pub fn live_notification_banner_bounds(
    layout: &Layout,
    item: &LiveNotification,
    hovered: bool,
) -> Option<Rect> {
    Some(banner_bounds_for(live_banner_card(layout, item, hovered)?))
}

pub fn live_notification_banner_patch(
    layout: &Layout,
    item: &LiveNotification,
    hovered: bool,
) -> Option<NotificationPatch> {
    Some(live_banner_card(layout, item, hovered)?.patch(true))
}

pub fn live_notification_banner_hit(
    layout: &Layout,
    item: &LiveNotification,
    hovered: bool,
    x: f64,
    y: f64,
) -> Option<LiveNotificationAction> {
    let base = banner_card(layout)?;
    let card = live_banner_card(layout, item, hovered)?;
    if hovered && notification_banner_dismiss_hit(layout, x, y) {
        return None; // the controller owns visible dismissal
    }
    if card.h > base.h
        && let Some(action) = live_button_hit(base, item, x, y)
    {
        return Some(action);
    }
    (item.has_default_action && rounded_bubble_hit(base, x, y))
        .then_some(LiveNotificationAction::ActivateDefault(item.id))
}

pub fn notification_banner_dismiss_hit(layout: &Layout, x: f64, y: f64) -> bool {
    banner_card(layout).is_some_and(|card| {
        let d = banner_dismiss(card);
        (x - f64::from(d.x + d.r)).hypot(y - f64::from(d.y + d.r)) <= f64::from(d.r)
    })
}

pub fn render_notification_banner(
    layout: &Layout,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    hovered: bool,
) -> Option<Layer> {
    render_notification_banner_impl(layout, scale, dark, fonts, hovered, None)
}

pub fn render_live_notification_banner(
    layout: &Layout,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    hovered: bool,
    item: &LiveNotification,
) -> Option<Layer> {
    render_notification_banner_impl(layout, scale, dark, fonts, hovered, Some(item))
}

fn render_notification_banner_impl(
    layout: &Layout,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    hovered: bool,
    item: Option<&LiveNotification>,
) -> Option<Layer> {
    let base = banner_card(layout)?;
    let card = match item {
        Some(item) => live_banner_card(layout, item, hovered)?,
        None => base,
    };
    let bounds = banner_bounds_for(card);
    let x = bounds.x - MARGIN;
    let y = bounds.y - MARGIN;
    let w = bounds.width + 2 * MARGIN as u32;
    let h = bounds.height + 2 * MARGIN as u32;
    let card = card.at(-x as f32, -y as f32);
    let b = base.at(-x as f32, -y as f32);
    let mut canvas = Painter::new(w, h, scale, fonts)?;
    let mut title = Painter::new(w, h, scale, fonts)?;
    let mut body = Painter::new(w, h, scale, fonts)?;
    let pix = canvas.pixmap_mut();
    let tf = Transform::from_scale(scale as f32, scale as f32);
    glass(pix, card, dark, 7, tf)?;
    if let Some(item) = item {
        live_notice_icon(
            pix,
            b.x + 13.,
            b.y + b.h / 2. - NOTIFICATION_ICON_BOX / 2.,
            item,
            scale,
        )?;
        let width = b.w - 65.;
        let label = live_label(&title, live_title(item), 13., TextWeight::SemiBold, width);
        let text = clean_live_text(&item.body);
        let (first_line, remainder) = live_body_prefix(text.trim(), width);
        let subtitle_count = if text.trim().is_empty() {
            0
        } else if remainder.is_empty() {
            1
        } else {
            2
        };
        let first = b.y
            + b.h / 2.
            + match subtitle_count {
                0 => 4.5,
                1 => -4.1,
                _ => -4.1 - 14.28 / 2.,
            };
        text_mask(
            &mut title,
            &label,
            b.x + 52.,
            first,
            13.,
            TextWeight::SemiBold,
        );
        if let Some((source, dx)) = source_metadata(&title, item, &label, width) {
            text_mask(
                &mut body,
                &source,
                b.x + 52. + dx,
                first,
                10.,
                TextWeight::Regular,
            );
        }
        if subtitle_count > 0 {
            let line = live_label(&body, first_line, 12., TextWeight::Regular, width);
            text_mask(
                &mut body,
                &line,
                b.x + 52.,
                first + 16.25,
                12.,
                TextWeight::Regular,
            );
        }
        if subtitle_count == 2 {
            let line = live_label(&body, remainder, 12., TextWeight::Regular, width);
            text_mask(
                &mut body,
                &line,
                b.x + 52.,
                first + 30.53,
                12.,
                TextWeight::Regular,
            );
        }
    } else {
        icon(pix, Kind::Message, b.x + 13., b.y + b.h / 2. - 14., scale)?;
        let copy = DEMO.body;
        let lines = words(&body, copy, 12., b.w - 65.);
        let first = b.y + (b.h - (lines.len() as f32 - 1.) * 14.28) / 2. - 4.1;
        text_mask(
            &mut title,
            DEMO.title,
            b.x + 52.,
            first,
            13.,
            TextWeight::SemiBold,
        );
        for (i, line) in lines.into_iter().enumerate() {
            text_mask(
                &mut body,
                line,
                b.x + 52.,
                first + 16.25 + i as f32 * 14.28,
                12.,
                TextWeight::Regular,
            );
        }
    }
    let (ink, secondary) = if dark {
        (0xf7f8fb, 0xf7f9fe)
    } else {
        (0x161c28, 0x1d2430)
    };
    recolor_text(pix, title.finish(), ink);
    recolor_text(pix, body.finish(), secondary);
    if hovered {
        let d = banner_dismiss(b);
        let (fill, rim, rim_alpha, ink) = if dark {
            (0x535c6a, 0xbdd1e0, 53, 0xffffff)
        } else {
            (0xe5eaf0, 0xffffff, 101, 0x2c3541)
        };
        cast_shadow(pix, d, 1, 0x0b102a, 37, scale as f32)?;
        d.draw(pix, fill, 238, tf);
        outlined(pix, &d.outline(0.5)?, rgba(rim, rim_alpha), 1., tf);
        let mut mask = Painter::new(w, h, scale, fonts)?;
        centered(
            &mut mask,
            "×",
            d.x + d.r,
            d.y + 14.5,
            15.,
            TextWeight::Regular,
        );
        recolor_text(pix, mask.finish(), ink);
    }
    if card.h > b.h
        && let Some(item) = item
    {
        paint_live_buttons(&mut canvas, b, item, dark, tf);
    }
    Some(Layer {
        pixmap: canvas.finish(),
        x,
        y,
    })
}

pub fn render_notifications_popup_with_clock(
    layout: &Layout,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    view: NotificationView,
    clock: NotificationClock,
) -> Option<Layer> {
    let geo = Geometry::new(layout, view)?;
    let x = geo.bounds.x - MARGIN;
    let y = geo.bounds.y - MARGIN;
    let w = geo.bounds.width + 2 * MARGIN as u32;
    let h = geo.bounds.height + 2 * MARGIN as u32;
    let local = |r: Bubble| r.at(-x as f32, -y as f32);
    let mut canvas = Painter::new(w, h, scale, fonts)?;
    let mut masks: Vec<_> = (0..9)
        .map(|_| Painter::new(w, h, scale, fonts))
        .collect::<Option<_>>()?;
    let tf = Transform::from_scale(scale as f32, scale as f32);
    let pix = canvas.pixmap_mut();
    let bold = TextWeight::SemiBold;
    let regular = TextWeight::Regular;
    let medium = TextWeight::Medium;
    let ink = if dark { 0xf8faff } else { 0x121824 };
    let sub = if dark { 0xf7f9fe } else { 0x1d2430 };
    let widget_ink = if dark { 0xf4f8fe } else { 0x232d3c };
    let widget_sub = if dark { 0xc7d6e6 } else { 0x49566b };
    let head = local(geo.header);
    heading(
        pix,
        fonts,
        head,
        scale,
        if view == NotificationView::Cleared {
            15.5
        } else {
            16.4
        },
    )?;

    if let Some(r) = geo.clear {
        let b = local(r);
        let (c, a) = if dark {
            (0xb2c3df, 59)
        } else {
            (0xeef3ff, 140)
        };
        b.draw(pix, c, a, tf);
        if let Some(q) = b.outline(0.5) {
            outlined(pix, &q, rgba(0xffffff, 51), 1., tf);
        }
        centered(
            &mut masks[if dark { 0 } else { 1 }],
            "×",
            b.x + 10.,
            b.y + 14.,
            15.,
            medium,
        );
    }
    if let Some(r) = geo.collapse {
        let b = local(r);
        b.draw(pix, 0x302534, 129, tf);
        centered(
            &mut masks[0],
            "Свернуть",
            b.x + b.w / 2.,
            b.y + 16.,
            11.,
            bold,
        );
        text_mask(
            &mut masks[0],
            "Сообщения",
            head.x + 7.,
            geo.group_y - y as f32 + 19.,
            11.,
            bold,
        );
    }
    if view.folded()
        && let Some(front) = geo.messages.first().copied()
    {
        folded_backplates(pix, local(front), dark, scale)?;
    }

    let mut cards = vec![(geo.priority, URGENT, false)];
    for (i, b) in geo.messages.iter().copied().enumerate() {
        let c = match (view, i) {
            (
                NotificationView::DemoDefault
                | NotificationView::DemoExpanded
                | NotificationView::DemoOnly,
                0,
            ) => DEMO,
            (NotificationView::DemoExpanded, index) => MESSAGES[index - 1],
            (_, index) => MESSAGES[index],
        };
        cards.push((b, c, view.folded()));
    }
    if let Some(b) = geo.mail {
        cards.push((b, MAIL, false));
    }
    for (at, c, stack) in cards {
        let b = local(at);
        let urgent = matches!(c.kind, Kind::Urgent);
        glass(pix, b, dark, if stack { 5 } else { 0 }, tf)?;
        icon(pix, c.kind, b.x + 13., b.y + b.h / 2. - 14., scale)?;
        if urgent {
            let cx = b.x + 27.;
            let cy = b.y + b.h / 2.;
            centered(
                &mut masks[7],
                SHORT_MONTH[month_index(clock)],
                cx,
                cy - 4.7,
                6.,
                bold,
            );
            centered(
                &mut masks[8],
                &clock.day.to_string(),
                cx,
                cy + 8.,
                14.,
                bold,
            );
        }
        let meta = if urgent {
            Some("СРОЧНОЕ")
        } else if stack {
            Some(if view == NotificationView::DemoDefault {
                "Сообщения · ещё 3"
            } else {
                "Сообщения · ещё 2"
            })
        } else {
            None
        };
        let cx = b.x + 52.;
        let primary_y = if urgent {
            b.y + 37.
        } else if stack {
            b.y + 35.
        } else {
            b.y + 23.
        };
        if let Some(meta) = meta {
            text_mask(
                &mut masks[2],
                meta,
                cx,
                primary_y - 17.,
                if urgent { 9. } else { 10. },
                if urgent { bold } else { regular },
            );
        }
        text_mask(&mut masks[1], c.title, cx, primary_y, 13., bold);
        let allowed = b.w - 52. - if urgent { 13. } else { 56. };
        // Chromium's reference font fits the third message on a single line
        // at full width. The packaged Inter fallback is slightly wider, but
        // there is still clear space before the card edge below the timestamp.
        let allowed = if b.w >= 330. && c.body == MESSAGES[2].body {
            b.w - 52. - 13.
        } else {
            allowed
        };
        for (n, line) in words(&masks[2], c.body, 12., allowed)
            .into_iter()
            .enumerate()
        {
            text_mask(
                &mut masks[2],
                line,
                cx,
                primary_y + 16. + n as f32 * 14.2,
                12.,
                regular,
            );
        }
        if !urgent {
            let len = masks[2].measure(c.time, 10., false);
            text_mask(
                &mut masks[2],
                c.time,
                b.x + b.w - 13. - len,
                b.y + 20.,
                10.,
                regular,
            );
        }
    }
    if let Some(blank) = geo.empty {
        let b = local(blank);
        glass(pix, b, dark, 4, tf)?;
        centered(
            &mut masks[3],
            "Нет новых уведомлений",
            b.x + b.w / 2.,
            b.y + b.h / 2. + 4.,
            12.,
            regular,
        );
    }

    paint_widgets(
        pix,
        &mut masks,
        geo.widgets.map(local),
        layout.bar().width,
        clock,
        tf,
        dark,
    )?;

    if notifications_popup_demo_patch(layout, view).is_some() {
        let b = local(geo.demo);
        glass(pix, b, dark, 6, tf)?;
        centered(
            &mut masks[1],
            "Показать демобаннер",
            b.x + b.w / 2.,
            b.y + 17.2,
            11.,
            bold,
        );
    }

    for (mask, color) in masks.into_iter().zip([
        0xffffff,
        ink,
        sub,
        if dark { 0xd9e1eb } else { 0x323948 },
        widget_ink,
        widget_sub,
        0xe1d7e4,
        0xae3b51,
        0x252533,
    ]) {
        recolor_text(pix, mask.finish(), color);
    }
    clip_vertical(pix, geo.bounds.height, scale);
    Some(Layer {
        pixmap: canvas.finish(),
        x,
        y,
    })
}

fn clip_vertical(pix: &mut Pixmap, height: u32, scale: u32) {
    // Match the V41 scrollport clip at short viewport heights. The compositor
    // uses the same bounds for hits, so clipped controls are not interactive.
    let k = scale as usize;
    let stride = pix.width() as usize * 4;
    let ymin = MARGIN as usize * k;
    let ymax = (MARGIN as usize + height as usize) * k;
    for (row, bytes) in pix.data_mut().chunks_exact_mut(stride).enumerate() {
        if row < ymin || row >= ymax {
            bytes.fill(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live_item(id: u32, group: u64) -> LiveNotification {
        LiveNotification {
            id,
            group,
            app: "Один ярлык".to_owned(),
            title: format!("Уведомление {id}"),
            body: "Тестовое тело".to_owned(),
            time: "14:35".to_owned(),
            urgent: false,
            icon: None,
            has_default_action: false,
            actions: Vec::new(),
        }
    }

    fn fixture_badge() -> NotificationIcon {
        // 4:2 aspect ratio, transparent top-left, antialiased half-alpha red.
        NotificationIcon::from_rgba8(
            4,
            2,
            &[
                255, 255, 255, 0, 204, 31, 9, 128, 204, 31, 9, 128, 204, 31, 9, 128, 204, 31, 9,
                128, 204, 31, 9, 128, 204, 31, 9, 128, 204, 31, 9, 128,
            ],
        )
        .unwrap()
    }

    #[test]
    fn high_resolution_canvas_does_not_relax_raw_notice_limit() {
        let side = NotificationIcon::MAX_APP_SIDE;
        let pixels = vec![255; side as usize * side as usize * 4];
        assert!(NotificationIcon::from_rgba8(side, side, &pixels).is_none());
        assert!(NotificationIcon::from_premultiplied_rgba8(side, side, pixels.clone()).is_none());
        let app = NotificationIcon::from_app_canvas_rgba8(side, pixels).unwrap();
        assert!(app.is_app_canvas());
        assert_eq!(app.raster_bytes(), side as usize * side as usize * 4);
        assert!(
            NotificationIcon::from_app_canvas_rgba8(
                side + 1,
                vec![255; ((side + 1) * (side + 1) * 4) as usize]
            )
            .is_none()
        );
    }

    #[test]
    fn trusted_icon_buffer_is_bounded_premultiplied_and_shared() {
        let icon = fixture_badge();
        assert!(Arc::ptr_eq(&icon.0, &icon.clone().0));
        assert_eq!(icon, fixture_badge());
        assert_eq!(&icon.0.data()[..8], &[0, 0, 0, 0, 102, 16, 5, 128]);
        assert!(NotificationIcon::from_rgba8(0, 2, &[]).is_none());
        assert!(NotificationIcon::from_rgba8(129, 1, &[32; 129 * 4]).is_none());
        assert!(NotificationIcon::from_rgba8(u32::MAX, u32::MAX, &[]).is_none());
        assert!(NotificationIcon::from_rgba8(15, 2, &[32; 119]).is_none());
        assert!(NotificationIcon::from_rgba8(1, 1, &[255, 0, 0, 0]).is_none());
        assert!(NotificationIcon::from_premultiplied_rgba8(1, 1, vec![129, 40, 60, 128]).is_none());
        assert_eq!(
            icon,
            NotificationIcon::from_premultiplied_rgba8(4, 2, icon.0.data().to_vec()).unwrap()
        );
    }

    #[test]
    fn trusted_icon_keeps_aspect_and_no_background_plate_at_native_scales() {
        for scale in [1, 2] {
            let mut canvas = Pixmap::new(64 * scale, 64 * scale).unwrap();
            let item = LiveNotification {
                icon: Some(fixture_badge()),
                ..Default::default()
            };
            live_notice_icon(&mut canvas, 10., 12., &item, scale).unwrap();
            let (mut xmin, mut ymin, mut xmax, mut ymax) = (u32::MAX, u32::MAX, 0, 0);
            for row in 0..canvas.height() {
                for col in 0..canvas.width() {
                    let pixel = canvas.pixel(col, row).unwrap();
                    if pixel.alpha() > 0 {
                        xmin = xmin.min(col);
                        xmax = xmax.max(col);
                        ymin = ymin.min(row);
                        ymax = ymax.max(row);
                        assert!(pixel.red() <= pixel.alpha());
                    }
                }
            }
            assert_eq!(
                (xmin, ymin, xmax, ymax),
                (10 * scale, 19 * scale, 38 * scale - 1, 33 * scale - 1)
            );
            assert!(
                canvas.pixel(11 * scale, 19 * scale).unwrap().alpha()
                    < canvas.pixel(35 * scale, 20 * scale).unwrap().alpha()
            );
        }
    }

    #[test]
    fn live_banner_and_center_change_only_inside_native_icon_slots() {
        let layout = Layout::new(1000, 670);
        let fonts = Fonts::load().unwrap();
        let item = live_item(1, 1);
        let icon_item = LiveNotification {
            icon: Some(fixture_badge()),
            ..item.clone()
        };
        let center = |item| LiveNotificationCenter {
            items: vec![item],
            available: true,
            ..Default::default()
        };
        for dark in [false, true] {
            for scale in [1, 2] {
                for (before, after, card_center_y) in [
                    (
                        render_live_notification_banner(&layout, scale, dark, &fonts, false, &item)
                            .unwrap(),
                        render_live_notification_banner(
                            &layout, scale, dark, &fonts, false, &icon_item,
                        )
                        .unwrap(),
                        71,
                    ),
                    (
                        render_live_notifications_popup(
                            &layout,
                            scale,
                            dark,
                            &fonts,
                            &center(item.clone()),
                            NotificationClock::default(),
                        )
                        .unwrap(),
                        render_live_notifications_popup(
                            &layout,
                            scale,
                            dark,
                            &fonts,
                            &center(icon_item.clone()),
                            NotificationClock::default(),
                        )
                        .unwrap(),
                        96,
                    ),
                ] {
                    assert_eq!(
                        (
                            before.x,
                            before.y,
                            before.pixmap.width(),
                            before.pixmap.height()
                        ),
                        (
                            after.x,
                            after.y,
                            after.pixmap.width(),
                            after.pixmap.height()
                        )
                    );
                    let mut touched = 0;
                    for (index, (a, b)) in before
                        .pixmap
                        .pixels()
                        .iter()
                        .zip(after.pixmap.pixels())
                        .enumerate()
                    {
                        if a != b {
                            touched += 1;
                            let x = (index as u32 % before.pixmap.width()) as i32
                                + before.x * scale as i32;
                            let y = (index as u32 / before.pixmap.width()) as i32
                                + before.y * scale as i32;
                            assert!((665 * scale as i32..693 * scale as i32).contains(&x));
                            assert!(
                                ((card_center_y - 14) * scale as i32
                                    ..(card_center_y + 14) * scale as i32)
                                    .contains(&y)
                            );
                        }
                    }
                    assert!(touched > 100 * scale * scale);
                }
            }
        }
    }

    fn button(key: &str, label: &str) -> LiveNotificationButton {
        LiveNotificationButton {
            key: key.to_owned(),
            label: label.to_owned(),
        }
    }

    fn actionable_item() -> LiveNotification {
        LiveNotification {
            id: 1,
            app: "Почта".to_owned(),
            title: "Заявка".to_owned(),
            body: "Одна строка.".to_owned(),
            has_default_action: true,
            actions: vec![button("open", "Открыть"), button("archive", "Архивировать")],
            ..live_item(1, 1)
        }
    }

    #[test]
    fn live_banner_actions_fit_only_the_visible_hover_tray() {
        let wide = Layout::new(1000, 670);
        let compact = Layout::new(220, 163);
        let mut item = actionable_item();
        assert_eq!(
            live_notification_banner_patch(&wide, &item, false),
            notification_banner_patch(&wide)
        );
        assert_eq!(
            live_notification_banner_patch(&wide, &item, true)
                .unwrap()
                .height,
            92.
        );
        assert_eq!(
            live_notification_banner_hit(&wide, &item, false, 792., 116.),
            None
        );
        assert_eq!(
            live_notification_banner_hit(&wide, &item, true, 792., 116.),
            Some(LiveNotificationAction::InvokeNamed(1, 0))
        );
        assert_eq!(
            live_notification_banner_hit(&wide, &item, true, 912., 116.),
            Some(LiveNotificationAction::InvokeNamed(1, 1))
        );
        assert_eq!(
            live_notification_banner_hit(&wide, &item, true, 790., 131.),
            None
        );
        assert_eq!(
            live_notification_banner_hit(&wide, &item, true, 659., 49.),
            None
        );
        assert_eq!(
            live_notification_banner_hit(&wide, &item, false, 795., 73.),
            Some(LiveNotificationAction::ActivateDefault(1))
        );
        // A non-renderable tray is neither painted nor clickable.
        item.actions.extend([
            button("long-key", "Очень длинная подпись"),
            button("second-row", "Показать в папке"),
        ]);
        assert_eq!(
            live_notification_banner_patch(&compact, &item, true),
            notification_banner_patch(&compact)
        );
        assert_eq!(
            live_notification_banner_hit(&compact, &item, true, 160., 145.),
            None
        );
    }

    #[test]
    fn named_command_indices_survive_filtering_and_layout_is_bounded() {
        let layout = Layout::new(220, 245);
        let item = LiveNotification {
            actions: vec![
                button("default", "Не рисовать"),
                button("open", "Очень длинная надпись для визуального сокращения"),
                button("empty-label", "    "),
                button("archive", "Архивировать"),
                button("excess", "Не отображается"),
            ],
            ..actionable_item()
        };
        let base = banner_card(&layout).unwrap();
        let targets: Vec<_> = live_button_tray(base, &item).collect();
        assert_eq!(targets.len(), 2);
        for (b, index, _) in targets {
            assert!(b.x >= base.x && b.x + b.w <= base.x + base.w);
            assert!(
                b.y > base.y + base.h && b.y + b.h < base.y + base.h + live_button_height(&item)
            );
            assert_eq!(
                live_button_hit(
                    base,
                    &item,
                    f64::from(b.x + b.w / 2.),
                    f64::from(b.y + b.h / 2.)
                ),
                Some(LiveNotificationAction::InvokeNamed(1, index))
            );
        }
        assert_eq!(
            live_named_buttons(&item)
                .map(|(i, _)| i)
                .collect::<Vec<_>>(),
            [1, 3]
        );
    }

    #[test]
    fn center_default_named_detail_and_group_actions_never_alias() {
        let layout = Layout::new(1000, 670);
        let mut view = LiveNotificationCenter {
            items: vec![actionable_item()],
            available: true,
            ..Default::default()
        };
        assert_eq!(
            live_notifications_popup_patches(&layout, &view)[0].height,
            52.
        );
        assert_eq!(
            live_notifications_popup_hit(&layout, &view, 795., 94.),
            Some(LiveNotificationAction::ActivateDefault(1))
        );
        assert_eq!(
            live_notifications_popup_hit(&layout, &view, 970., 87.),
            Some(LiveNotificationAction::ShowDetail(1))
        );
        assert_eq!(
            live_notifications_popup_hit(&layout, &view, 792., 138.),
            None
        );
        view.hovered = Some(1);
        assert_eq!(
            live_notifications_popup_patches(&layout, &view)[0].height,
            86.
        );
        assert_eq!(
            live_notifications_popup_hovered(&layout, &view, 792., 138.),
            Some(1)
        );
        assert_eq!(
            live_notifications_popup_hit(&layout, &view, 792., 138.),
            Some(LiveNotificationAction::InvokeNamed(1, 0))
        );
        assert_eq!(
            live_notifications_popup_hit(&layout, &view, 912., 138.),
            Some(LiveNotificationAction::InvokeNamed(1, 1))
        );
        view.hovered = None;
        view.detail = Some(1);
        assert_eq!(
            live_notifications_popup_hit(&layout, &view, 912., 157.),
            Some(LiveNotificationAction::InvokeNamed(1, 1))
        );
        assert_eq!(
            live_notifications_popup_hit(&layout, &view, 664., 55.),
            Some(LiveNotificationAction::HideDetail(1))
        );
        view.detail = None;
        view.items.push(live_item(2, 1));
        view.hovered = Some(1);
        assert_eq!(
            live_notifications_popup_hit(&layout, &view, 795., 94.),
            Some(LiveNotificationAction::Expand(1))
        );
        let patch = live_notifications_popup_patches(&layout, &view);
        assert_eq!(patch[0].height, 62.484375);
        assert_eq!(
            live_notifications_popup_hit(&layout, &view, 912., 138.),
            None
        );
    }

    #[test]
    fn banner_no_action_path_keeps_exact_old_preview_even_on_hover() {
        let layout = Layout::new(1000, 670);
        let fonts = Fonts::load().unwrap();
        for dark in [false, true] {
            for scale in [1, 2] {
                let named = actionable_item();
                let plain = LiveNotification {
                    has_default_action: false,
                    actions: Vec::new(),
                    ..named.clone()
                };
                let a =
                    render_live_notification_banner(&layout, scale, dark, &fonts, false, &named)
                        .unwrap();
                let b =
                    render_live_notification_banner(&layout, scale, dark, &fonts, false, &plain)
                        .unwrap();
                assert!(
                    a.pixmap.data() == b.pixmap.data(),
                    "hidden buttons must not change preview pixels"
                );
                assert_eq!(
                    live_notification_banner_bounds(&layout, &plain, true),
                    notification_banner_bounds(&layout)
                );
                let a = render_live_notification_banner(&layout, scale, dark, &fonts, true, &named)
                    .unwrap();
                let b = render_live_notification_banner(&layout, scale, dark, &fonts, true, &plain)
                    .unwrap();
                assert_eq!(a.pixmap.height(), b.pixmap.height() + 34 * scale);
            }
        }
    }

    #[test]
    fn live_disclosure_scrolls_retained_text_and_keeps_history_geometry() {
        let wide = Layout::new(1000, 670);
        let compact = Layout::new(220, 245);
        let mut item = live_item(1, 1);
        item.title = "Важное сообщение".into();
        item.body = "Ж".repeat(512);
        item.time = "1 мин".into();
        let mut view = LiveNotificationCenter {
            items: vec![item.clone(), live_item(2, 2)],
            available: true,
            ..Default::default()
        };
        assert_eq!(
            live_notifications_popup_hit(&wide, &view, 970., 87.),
            Some(LiveNotificationAction::ShowDetail(1))
        );
        assert_eq!(live_notifications_popup_hit(&wide, &view, 795., 96.), None);
        let original = live_notifications_popup_patches(&wide, &view);
        assert_eq!((original[0].y, original[0].height), (70., 65.640625));
        assert_eq!(original[1].y, original[0].y + original[0].height + 7.);
        view.detail = Some(1);
        assert_eq!(
            live_notifications_popup_hovered(&wide, &view, 675., 83.),
            None
        );
        assert_eq!(
            live_notifications_popup_hit(&wide, &view, 664., 55.),
            Some(LiveNotificationAction::HideDetail(1))
        );
        let geo = LiveGeometry::new(&compact, &view).unwrap();
        let detail = geo.detail.as_ref().unwrap();
        assert!(geo.scroll_max > 0);
        let retained: String = detail
            .lines
            .iter()
            .filter(|(kind, _)| matches!(kind, DetailWeight::Body))
            .map(|(_, line)| line.as_str())
            .collect();
        assert_eq!(retained, item.body);
        assert_eq!(geo.patches().len(), 1);
        assert!(detail.card.y + detail.card.h <= compact.height as f32 - 16.);
        let max = geo.scroll_max;
        view.offset = usize::MAX;
        let last = LiveGeometry::new(&compact, &view).unwrap();
        let page = last.detail.as_ref().unwrap();
        assert_eq!(last.scrolled, max);
        assert_eq!(page.first + page.visible, page.lines.len());
        view.detail = None;
        view.offset = 0;
        assert_eq!(live_notifications_popup_patches(&wide, &view), original);
    }

    #[test]
    fn disclosure_preserves_every_wrapped_semibold_title_glyph() {
        let fonts = Fonts::load().unwrap();
        for title in [
            "Уточнение планировки рабочего стола Центра уведомлений с очень длинным заголовком"
                .to_owned(),
            "Ж".repeat(96),
        ] {
            for viewport in [1000, 390, 220] {
                let layout = Layout::new(viewport, 670);
                let item = LiveNotification {
                    title: title.clone(),
                    ..live_item(1, 1)
                };
                let mut view = LiveNotificationCenter {
                    items: vec![item],
                    available: true,
                    ..Default::default()
                };
                let list = LiveGeometry::new(&layout, &view).unwrap();
                let row = list.rows[0].0;
                assert!(detail_needed(&view.items[0], row.w, false, false));
                view.detail = Some(1);
                let geo = LiveGeometry::new(&layout, &view).unwrap();
                let detail = geo.detail.as_ref().unwrap();
                let width = detail.card.w - 65.;
                let title_lines: Vec<_> = detail
                    .lines
                    .iter()
                    .filter(|(kind, _)| matches!(kind, DetailWeight::Title))
                    .map(|(_, line)| line.as_str())
                    .collect();
                assert!(title_lines.len() >= 2);
                assert_eq!(
                    title_lines.join(if title.contains(' ') { " " } else { "" }),
                    title
                );
                for scale in [1, 2] {
                    let painter = Painter::new(viewport, 100, scale, &fonts).unwrap();
                    for line in &title_lines {
                        assert!(painter.measure_weight(line, 13., TextWeight::SemiBold) <= width);
                        assert_eq!(
                            live_label(&painter, line, 13., TextWeight::SemiBold, width),
                            *line
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn live_hover_single_dismiss_and_expanded_group_clear_have_distinct_targets() {
        let layout = Layout::new(1000, 670);
        let mut view = LiveNotificationCenter {
            items: vec![live_item(2, 9), live_item(1, 9)],
            available: true,
            ..Default::default()
        };
        assert_eq!(
            live_notifications_popup_hovered(&layout, &view, 680., 93.),
            Some(2)
        );
        assert_ne!(
            live_notifications_popup_hit(&layout, &view, 659., 77.),
            Some(LiveNotificationAction::Dismiss(2))
        );
        view.hovered = Some(2);
        assert_eq!(
            live_notifications_popup_hit(&layout, &view, 659., 77.),
            Some(LiveNotificationAction::Dismiss(2))
        );
        assert_eq!(
            live_notifications_popup_hovered(&layout, &view, 650., 77.),
            Some(2)
        );
        assert_eq!(
            live_notifications_popup_hit(&layout, &view, 798., 100.),
            Some(LiveNotificationAction::Expand(9))
        );
        view.expanded = Some(9);
        view.hovered = None;
        assert_eq!(
            live_notifications_popup_hit(&layout, &view, 869., 85.),
            Some(LiveNotificationAction::ClearGroup(9))
        );
        assert_eq!(
            live_notifications_popup_hit(&layout, &view, 939., 85.),
            Some(LiveNotificationAction::Collapse(9))
        );
        assert_eq!(
            live_notifications_popup_hit(&layout, &view, 970., 53.),
            Some(LiveNotificationAction::Clear)
        );
    }

    #[test]
    fn source_changes_metadata_without_changing_short_body_or_card_size() {
        let layout = Layout::new(1000, 670);
        let fonts = Fonts::load().unwrap();
        let item = LiveNotification {
            app: "Атлас".into(),
            title: "Короткий заголовок".into(),
            body: "Это сообщение не зависит от источника.".into(),
            icon: Some(fixture_badge()),
            ..live_item(1, 1)
        };
        let other = LiveNotification {
            app: "Блиц".into(),
            ..item.clone()
        };
        let center = |item| LiveNotificationCenter {
            items: vec![item],
            available: true,
            ..Default::default()
        };
        for dark in [false, true] {
            let a =
                render_live_notification_banner(&layout, 1, dark, &fonts, false, &item).unwrap();
            let b =
                render_live_notification_banner(&layout, 1, dark, &fonts, false, &other).unwrap();
            assert_eq!((a.x, a.y), (b.x, b.y));
            let top = (74 - a.y) as usize * a.pixmap.width() as usize;
            assert!(
                a.pixmap.pixels()[..top] != b.pixmap.pixels()[..top],
                "different source labels should change the metadata region"
            );
            assert!(
                a.pixmap.pixels()[top..] == b.pixmap.pixels()[top..],
                "source must not change the body region"
            );

            let left = center(item.clone());
            let right = center(other.clone());
            assert_eq!(
                live_notifications_popup_patches(&layout, &left),
                live_notifications_popup_patches(&layout, &right)
            );
            let a = render_live_notifications_popup(
                &layout,
                1,
                dark,
                &fonts,
                &left,
                NotificationClock::default(),
            )
            .unwrap();
            let b = render_live_notifications_popup(
                &layout,
                1,
                dark,
                &fonts,
                &right,
                NotificationClock::default(),
            )
            .unwrap();
            let top = (96 - a.y) as usize * a.pixmap.width() as usize;
            assert!(
                a.pixmap.pixels()[..top] != b.pixmap.pixels()[..top],
                "different source labels should change the metadata region"
            );
            assert!(
                a.pixmap.pixels()[top..] == b.pixmap.pixels()[top..],
                "source must not change the body region"
            );
        }
    }

    #[test]
    fn narrow_live_banner_uses_its_second_line() {
        let layout = Layout::new(260, 670);
        let fonts = Fonts::load().unwrap();
        let item = LiveNotification {
            body: format!("{} Альфа", "Ж".repeat(15)),
            ..live_item(1, 1)
        };
        let other = LiveNotification {
            body: format!("{} Бета", "Ж".repeat(15)),
            ..item.clone()
        };
        for dark in [false, true] {
            let a =
                render_live_notification_banner(&layout, 1, dark, &fonts, false, &item).unwrap();
            let b =
                render_live_notification_banner(&layout, 1, dark, &fonts, false, &other).unwrap();
            assert_eq!(notification_banner_patch(&layout).unwrap().height, 64.);
            let top = (83 - a.y) as usize * a.pixmap.width() as usize;
            assert_eq!(&a.pixmap.pixels()[..top], &b.pixmap.pixels()[..top]);
            assert_ne!(&a.pixmap.pixels()[top..], &b.pixmap.pixels()[top..]);
        }
    }

    #[test]
    fn live_groups_use_source_identity_and_share_visual_and_hit_geometry() {
        for (width, x) in [(1000, 652.), (390, 48.)] {
            let layout = Layout::new(width, 670);
            let mut view = LiveNotificationCenter {
                items: vec![live_item(13, 5), live_item(12, 6), live_item(11, 5)],
                available: true,
                ..Default::default()
            };
            let patch = live_notifications_popup_patches(&layout, &view);
            assert_eq!(
                patch[0],
                NotificationPatch {
                    x,
                    y: 70.,
                    width: 330.,
                    height: LIVE_STACK_HEIGHT,
                    radius: 18.,
                    lens: true
                }
            );
            assert_eq!(patch[1].y, 70. + LIVE_STACK_HEIGHT + 16.);
            assert_eq!(patch[1].height, 52.);
            assert_eq!(patch[2].y, patch[1].y + 52. + 12.);
            assert_eq!(
                live_notifications_popup_hit(&layout, &view, f64::from(x) + 90., 95.),
                Some(LiveNotificationAction::Expand(5))
            );
            assert_eq!(
                live_notifications_popup_hit(
                    &layout,
                    &view,
                    f64::from(x) + 90.,
                    f64::from(patch[1].y) + 22.
                ),
                None
            );
            assert_eq!(
                live_notifications_popup_hit(&layout, &view, f64::from(x) + 289., 53.),
                Some(LiveNotificationAction::ToggleDnd)
            );
            assert_eq!(
                live_notifications_popup_hit(&layout, &view, f64::from(x) + 318., 53.),
                Some(LiveNotificationAction::Clear)
            );
            view.expanded = Some(5);
            let patch = live_notifications_popup_patches(&layout, &view);
            assert_eq!(patch.iter().filter(|p| p.lens).count(), 3);
            assert_eq!(patch[0].y, 70. + LIVE_GROUP_HEIGHT);
            assert_eq!(
                live_notifications_popup_hit(&layout, &view, f64::from(x) + 285., 85.),
                Some(LiveNotificationAction::Collapse(5))
            );
        }
    }

    #[test]
    fn live_empty_honors_service_and_never_exposes_demo_or_invisible_actions() {
        let layout = Layout::new(1000, 670);
        let mut view = LiveNotificationCenter::default();
        let patches = live_notifications_popup_patches(&layout, &view);
        assert_eq!(patches.len(), 3);
        assert!(patches.iter().all(|p| !p.lens));
        assert_eq!(live_notification_scroll_limit(&layout, &view), 0);
        assert_eq!(
            live_notifications_popup_hit(&layout, &view, 970., 53.),
            None
        );
        assert_eq!(
            live_notifications_popup_hit(&layout, &view, 941., 53.),
            None
        );
        assert_eq!(
            live_notifications_popup_hit(&layout, &view, 820., 460.),
            None
        );
        view.available = true;
        assert_eq!(
            live_notifications_popup_hit(&layout, &view, 941., 53.),
            Some(LiveNotificationAction::ToggleDnd)
        );
        assert!(live_notifications_popup_bounds(&Layout::new(200, 230), &view).is_none());
    }

    #[test]
    fn live_wrap_uses_the_v41_card_and_widget_geometry() {
        let layout = Layout::new(1000, 670);
        let mut view = LiveNotificationCenter {
            items: vec![
                live_item(14, 1),
                live_item(13, 5),
                live_item(12, 5),
                live_item(11, 5),
                live_item(10, 6),
            ],
            available: true,
            ..Default::default()
        };
        view.items[0].urgent = true;
        for (item, message) in view.items[1..]
            .iter_mut()
            .zip(MESSAGES.into_iter().chain([MAIL]))
        {
            item.app = if item.group == 5 {
                "Сообщения"
            } else {
                "Почта"
            }
            .into();
            item.title = message.title.into();
            item.body = message.body.into();
        }
        assert_eq!(
            live_notifications_popup_patches(&layout, &view),
            notifications_popup_patches(&layout, NotificationView::Default)
        );
        view.expanded = Some(5);
        assert_eq!(
            live_notifications_popup_patches(&layout, &view),
            notifications_popup_patches(&layout, NotificationView::Expanded)
        );

        let budget = 330. - LIVE_BODY_INSETS;
        let (first, second) = live_body_prefix(MESSAGES[1].body, budget);
        assert_eq!(first, "Новый вариант обоев лежит в общей");
        assert_eq!(second, "папке.");
        assert!(Fonts::bundled_regular_width(first, 12.) <= budget);
    }

    #[test]
    fn live_saturated_history_stays_on_screen_and_scrolls_to_last_group() {
        let layout = Layout::new(390, 245);
        let mut view = LiveNotificationCenter {
            items: (0..100)
                .map(|id| live_item(100 - id, u64::from(id.min(62))))
                .collect(),
            available: true,
            ..Default::default()
        };
        view.items[0].urgent = true;
        let first = LiveGeometry::new(&layout, &view).unwrap();
        assert_eq!(first.priority.unwrap().0.y, 42.);
        assert_eq!(first.rows[0].0.y, 150.);
        assert_eq!(first.scroll_max, 61);
        let bounds = first.bounds;
        view.offset = usize::MAX;
        let last = LiveGeometry::new(&layout, &view).unwrap();
        assert_eq!(last.bounds, bounds);
        assert_eq!(last.scrolled, 61);
        assert!(matches!(last.rows[0].1, LiveRow::Card {item, more:1, ..} if item.id == 38));
        assert_eq!(
            live_notifications_popup_hit(&layout, &view, 130., 175.),
            Some(LiveNotificationAction::Expand(62))
        );
        assert!(
            last.patches()
                .iter()
                .all(|p| p.y + p.height <= last.bounds.y as f32 + last.bounds.height as f32)
        );
    }

    #[test]
    fn live_notifications_clip_untrusted_text_and_render_both_themes_at_native_scale() {
        let fonts = Fonts::load().unwrap();
        let p = Painter::new(120, 80, 1, &fonts).unwrap();
        let control = "Пример\u{202e} <b>\nЯ</b>\u{2066}";
        let clear = "Пример <b> Я</b>";
        assert_eq!(
            live_label(&p, control, 12., TextWeight::Regular, 200.),
            clear
        );
        let long = "Ж".repeat(1024);
        let label = live_label(&p, &long, 12., TextWeight::Regular, 100.);
        assert!(label.ends_with('…'));
        assert!(p.measure_weight(&label, 12., TextWeight::Regular) <= 100.);
        let mut item = live_item(1, 1);
        item.body = long;
        let mut view = LiveNotificationCenter {
            items: vec![item.clone()],
            available: true,
            ..Default::default()
        };
        let layout = Layout::new(390, 350);
        for dark in [false, true] {
            for scale in [1, 2] {
                let layer = render_live_notifications_popup(
                    &layout,
                    scale,
                    dark,
                    &fonts,
                    &view,
                    NotificationClock::default(),
                )
                .unwrap();
                let bounds = live_notifications_popup_bounds(&layout, &view).unwrap();
                assert_eq!(
                    layer.pixmap.width(),
                    (bounds.width + (MARGIN * 2) as u32) * scale
                );
                assert_eq!(
                    layer.pixmap.height(),
                    (bounds.height + (MARGIN * 2) as u32) * scale
                );
                let other = LiveNotification {
                    title: "Видимые данные".into(),
                    ..item.clone()
                };
                view.items[0] = other.clone();
                let changed = render_live_notifications_popup(
                    &layout,
                    scale,
                    dark,
                    &fonts,
                    &view,
                    NotificationClock::default(),
                )
                .unwrap();
                assert_ne!(layer.pixmap.data(), changed.pixmap.data());
                view.items[0] = item.clone();
                let banner =
                    render_live_notification_banner(&layout, scale, dark, &fonts, false, &item)
                        .unwrap();
                let changed =
                    render_live_notification_banner(&layout, scale, dark, &fonts, false, &other)
                        .unwrap();
                assert_ne!(banner.pixmap.data(), changed.pixmap.data());
                let fixture =
                    render_notification_banner(&layout, scale, dark, &fonts, false).unwrap();
                assert_eq!(
                    (
                        fixture.x,
                        fixture.y,
                        fixture.pixmap.width(),
                        fixture.pixmap.height()
                    ),
                    (
                        banner.x,
                        banner.y,
                        banner.pixmap.width(),
                        banner.pixmap.height()
                    )
                );
                assert_ne!(fixture.pixmap.data(), banner.pixmap.data());
            }
        }
    }

    #[test]
    fn heading_antialias_is_white_coverage_not_opaque_dark_ink() {
        let mut mask = Pixmap::new(3, 1).unwrap();
        mask.data_mut()
            .copy_from_slice(&[0, 0, 0, 0, 24, 24, 24, 255, 255, 255, 255, 255]);
        white_coverage_to_alpha(&mut mask);
        assert_eq!(
            mask.data(),
            &[0, 0, 0, 0, 24, 24, 24, 24, 255, 255, 255, 255]
        );
    }
    #[test]
    fn clear_removes_history_but_preserves_priority_and_widgets() {
        let layout = Layout::new(1000, 670);
        let a = notifications_popup_patches(&layout, NotificationView::Default);
        let b = notifications_popup_patches(&layout, NotificationView::Expanded);
        let c = notifications_popup_patches(&layout, NotificationView::Cleared);
        assert_eq!(a.len(), 5);
        assert_eq!(b.len(), 7);
        assert_eq!(c.len(), 4);
        assert_eq!(a[0], c[0]);
    }
    #[test]
    fn chromium_panel_geometry_and_hits_agree() {
        for (width, x) in [(1000, 652.), (390, 48.)] {
            let layout = Layout::new(width, 670);
            let default = notifications_popup_patches(&layout, NotificationView::Default);
            let expanded = notifications_popup_patches(&layout, NotificationView::Expanded);
            let cleared = notifications_popup_patches(&layout, NotificationView::Cleared);
            assert_eq!(
                default[1],
                NotificationPatch {
                    x,
                    y: 150.,
                    width: 330.,
                    height: 62.484375,
                    radius: 18.,
                    lens: true
                }
            );
            assert_eq!(default[2].y, 228. + 31. / 64.);
            assert_eq!(default[3].height, 143. + 19. / 64.);
            assert_eq!(expanded[1].y, 184. + 19. / 64.);
            assert_eq!(expanded[2].height, 65.640625);
            assert_eq!(expanded[5].y, 438.9375);
            assert_eq!(cleared[1].y, 148.28125);
            assert!(!cleared[1].lens);
            assert_eq!(cleared[2].y, 201.875);
            assert_eq!(
                notifications_popup_hit(
                    &layout,
                    NotificationView::Default,
                    f64::from(x) + 60.,
                    175.
                ),
                Some(NotificationAction::Expand)
            );
            assert_eq!(
                notifications_popup_hit(
                    &layout,
                    NotificationView::Expanded,
                    f64::from(x) + 290.,
                    165.
                ),
                Some(NotificationAction::Collapse)
            );
            assert_eq!(
                notifications_popup_hit(
                    &layout,
                    NotificationView::Default,
                    f64::from(x) + 318.,
                    133.
                ),
                Some(NotificationAction::Clear)
            );
            assert_eq!(
                notifications_popup_hit(
                    &layout,
                    NotificationView::Cleared,
                    f64::from(x) + 318.,
                    133.
                ),
                None
            );
        }
    }
    #[test]
    fn demo_banner_and_footer_match_chromium_at_both_widths() {
        for (width, x) in [(1000, 652.), (390, 48.)] {
            let layout = Layout::new(width, 670);
            assert_eq!(
                notification_banner_patch(&layout),
                Some(NotificationPatch {
                    x,
                    y: 42.,
                    width: 330.,
                    height: 58.,
                    radius: 18.,
                    lens: true,
                })
            );
            assert!(
                notification_banner_bounds(&layout)
                    .unwrap()
                    .contains(f64::from(x) - 1., 40.)
            );
            assert!(notification_banner_dismiss_hit(
                &layout,
                f64::from(x) + 7.,
                49.
            ));
            assert!(!notification_banner_dismiss_hit(
                &layout,
                f64::from(x) + 50.,
                49.
            ));
            let footer =
                notifications_popup_demo_patch(&layout, NotificationView::Default).unwrap();
            assert_eq!((footer.x, footer.y), (x + 91.953125, 448.78125));
            assert!(!footer.lens);
            let center_x = f64::from(footer.x + footer.width / 2.);
            assert_eq!(
                notifications_popup_hit(&layout, NotificationView::Default, center_x, 460.),
                Some(NotificationAction::Demo)
            );
        }
    }

    #[test]
    fn demo_history_adds_one_row_or_remains_alone_after_clear() {
        let layout = Layout::new(1000, 670);
        let demo_folded = Geometry::new(&layout, NotificationView::DemoDefault).unwrap();
        let demo_expanded = Geometry::new(&layout, NotificationView::DemoExpanded).unwrap();
        let demo_only = Geometry::new(&layout, NotificationView::DemoOnly).unwrap();
        assert_eq!(demo_folded.messages.len(), 1);
        assert_eq!(demo_expanded.messages.len(), 4);
        assert_eq!(demo_only.messages.len(), 1);
        assert!(demo_only.mail.is_none());
        assert_eq!(demo_only.messages[0].h, 52.);
        assert!(!NotificationView::DemoOnly.folded());
    }

    #[test]
    fn chromium_clock_follows_viewport_clamp() {
        assert_eq!(clock_diameter(1000), 88.);
        assert!((clock_diameter(390) - 74.1).abs() < 0.001);
        assert_eq!(clock_diameter(220), 51.);
    }

    #[test]
    fn calendar_fixture_starts_on_tuesday_and_knows_leap_years() {
        let sample = NotificationClock::default();
        assert_eq!(monday_first(sample), 1);
        assert_eq!(month_days(sample), 31);
        assert_eq!(
            month_days(NotificationClock {
                year: 2028,
                month: 2,
                ..sample
            }),
            29
        );
    }
}
