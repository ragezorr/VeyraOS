//! V41 Spotlight glass plates and shared paint/hit geometry. Runtime rows
//! are supplied by the compositor; the example catalog is a visual fixture.
use crate::{
    Layer, Layout, NotificationIcon, Rect, files_icon, filled, linear, notes_icon, outlined, path,
    rgba, settings_icon, stop, svg_rect,
};
use tiny_skia::{PathBuilder, PixmapPaint, Rect as SkRect, Transform};
use veyra_ui::{Fonts, Painter, Pixmap, TextWeight, rgb};

const MARGIN: i32 = 48;
const PIN_H: f32 = 26.;
const PIN_W: f32 = 69.;
const PIN_W_COMPACT: f32 = 28.;
const PIN_LABEL_MIN_PANEL_WIDTH: f32 = 218.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpotlightPatch {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub radius: f32,
    pub results: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpotlightArt {
    Files,
    Settings,
    Notes,
    Monitor,
    App,
    Terminal,
    Folder,
    Text,
    Image,
    Archive,
    // Preserve an exact original fallback if a private theme asset is absent.
    ThemedFolder(veyra_ui::file_art::FileArt),
    ThemedText(veyra_ui::file_art::FileArt),
    ThemedImage(veyra_ui::file_art::FileArt),
    ThemedArchive(veyra_ui::file_art::FileArt),
}

impl SpotlightArt {
    pub fn with_file_art(self, art: veyra_ui::file_art::FileArt) -> Self {
        match self {
            Self::Folder => Self::ThemedFolder(art),
            Self::Text => Self::ThemedText(art),
            Self::Image => Self::ThemedImage(art),
            Self::Archive => Self::ThemedArchive(art),
            other => other,
        }
    }
}

#[derive(Clone, Copy)]
struct DemoItem {
    name: &'static str,
    subtitle: &'static str,
    aliases: &'static str,
    art: SpotlightArt,
}
const DEMO: &[DemoItem] = &[
    DemoItem {
        name: "Файлы",
        subtitle: "Приложение",
        aliases: "files finder file manager",
        art: SpotlightArt::Files,
    },
    DemoItem {
        name: "Настройки",
        subtitle: "Приложение",
        aliases: "settings preferences конфигурация",
        art: SpotlightArt::Settings,
    },
    DemoItem {
        name: "Терминал",
        subtitle: "Приложение",
        aliases: "terminal консоль shell",
        art: SpotlightArt::Terminal,
    },
    DemoItem {
        name: "Проекты",
        subtitle: "Папка",
        aliases: "projects",
        art: SpotlightArt::Folder,
    },
    DemoItem {
        name: "Документы",
        subtitle: "Папка",
        aliases: "documents",
        art: SpotlightArt::Folder,
    },
    DemoItem {
        name: "Загрузки",
        subtitle: "Папка",
        aliases: "downloads",
        art: SpotlightArt::Folder,
    },
    DemoItem {
        name: "Заметки о дизайне.txt",
        subtitle: "Проекты · Текст",
        aliases: "design макет",
        art: SpotlightArt::Text,
    },
    DemoItem {
        name: "План релиза.txt",
        subtitle: "Документы · Текст",
        aliases: "release plan",
        art: SpotlightArt::Text,
    },
    DemoItem {
        name: "Палитра.png",
        subtitle: "Проекты · Изображение",
        aliases: "color palette",
        art: SpotlightArt::Image,
    },
    DemoItem {
        name: "Демонстрационные материалы.zip",
        subtitle: "Загрузки · Архив",
        aliases: "archive demo",
        art: SpotlightArt::Archive,
    },
    DemoItem {
        name: "Заметки о локации.txt",
        subtitle: "Tideline · Текст",
        aliases: "tideline солтвик",
        art: SpotlightArt::Text,
    },
];

fn normalized(text: &str) -> String {
    text.trim().to_lowercase().replace('ё', "е")
}
fn demo_results(query: &str) -> Vec<DemoItem> {
    let q = normalized(query);
    if q.is_empty() {
        return Vec::new();
    }
    let mut matches: Vec<_> = DEMO
        .iter()
        .copied()
        .filter(|item| {
            let haystack = normalized(&format!("{} {} {}", item.name, item.subtitle, item.aliases));
            q.split_whitespace().all(|term| haystack.contains(term))
        })
        .collect();
    matches.sort_by_key(|item| !normalized(item.name).starts_with(&q));
    matches.truncate(6);
    matches
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpotlightPin {
    Pin,
    Unpin,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SpotlightRow {
    pub name: String,
    pub subtitle: String,
    pub art: SpotlightArt,
    pub icon: Option<NotificationIcon>,
    /// Available only for a supported live application. Visual fixtures and
    /// document rows must never expose catalogue mutations.
    pub pin: Option<SpotlightPin>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SpotlightView {
    pub query: String,
    pub rows: Vec<SpotlightRow>,
    pub selected: usize,
    pub notice: Option<&'static str>,
}

impl SpotlightView {
    /// Immutable visual fixture only. Normal runtime never calls this catalog.
    pub fn preview(query: &str) -> Self {
        Self {
            query: query.into(),
            rows: demo_results(query)
                .into_iter()
                .map(|item| SpotlightRow {
                    name: item.name.into(),
                    subtitle: item.subtitle.into(),
                    art: item.art,
                    icon: None,
                    pin: None,
                })
                .collect(),
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy)]
struct Geometry {
    form: SpotlightPatch,
    gap: f32,
    results_radius: f32,
    row_height: f32,
    results_padding: f32,
    max_results_height: f32,
    compact: bool,
    field_font: f32,
}
impl Geometry {
    fn new(layout: &Layout) -> Option<Self> {
        let viewport_width = layout.bar().width as f32;
        let viewport_height = layout.height as f32;
        if viewport_width < 160. || viewport_height < 155. {
            return None;
        }
        let compact = viewport_width <= 480.;
        let short = viewport_height <= 520.;
        let height = if compact {
            52.
        } else if short {
            54.
        } else {
            62.
        };
        let gap = 7.;
        let outer_width = (viewport_width - 24.).min(490.);
        // Chromium layout units are 1/64 CSS px; retain the measured phase.
        let y = 1.
            + (viewport_height * if short && !compact { 0.07 } else { 0.08 } * 64.).floor() / 64.;
        let form = SpotlightPatch {
            x: (viewport_width - outer_width) / 2. + 1.,
            y,
            width: outer_width - 2.,
            height,
            radius: height / 2.,
            results: false,
        };
        let max_results_height = (viewport_height - y + 1. - height - gap - 18.).clamp(0., 278.);
        Some(Self {
            form,
            gap,
            results_radius: if compact { 17. } else { 20. },
            row_height: 39.,
            results_padding: if compact { 5. } else { 6. },
            compact,
            max_results_height,
            field_font: if compact { 17.5 } else { 19. },
        })
    }
    fn close_button(self) -> (f32, f32) {
        let right_padding = if self.compact { 12. } else { 16. };
        (
            self.form.x + self.form.width - right_padding - 28.,
            self.form.y + self.form.height / 2. - 11.,
        )
    }

    fn results(self, count: usize) -> Option<SpotlightPatch> {
        let inner = if count == 0 {
            28.
        } else {
            self.row_height * count as f32
        };
        let height = (inner + self.results_padding * 2. + 2.).min(self.max_results_height);
        if height < 28. {
            return None;
        }
        Some(SpotlightPatch {
            y: self.form.y + self.form.height + self.gap,
            height,
            radius: self.results_radius,
            results: true,
            ..self.form
        })
    }
    fn patches(self, view: &SpotlightView) -> Vec<SpotlightPatch> {
        let mut patches = vec![self.form];
        if !view.query.trim().is_empty()
            && let Some(results) = self.results(view.rows.len().min(6))
        {
            patches.push(results);
        }
        patches
    }
}

pub fn spotlight_popup_bounds(layout: &Layout, query: &str) -> Option<Rect> {
    spotlight_view_bounds(layout, &SpotlightView::preview(query))
}
pub fn spotlight_view_bounds(layout: &Layout, view: &SpotlightView) -> Option<Rect> {
    let patches = spotlight_view_patches(layout, view);
    let a = patches.first()?;
    let b = patches.last()?;
    let x = a.x.floor() as i32;
    let y = a.y.floor() as i32;
    Some(Rect {
        x,
        y,
        width: ((a.x + a.width).ceil() as i32 - x) as u32,
        height: ((b.y + b.height).ceil() as i32 - y) as u32,
    })
}
pub fn spotlight_popup_patches(layout: &Layout, query: &str) -> Vec<SpotlightPatch> {
    spotlight_view_patches(layout, &SpotlightView::preview(query))
}
pub fn spotlight_view_patches(layout: &Layout, view: &SpotlightView) -> Vec<SpotlightPatch> {
    Geometry::new(layout).map_or_else(Vec::new, |geo| geo.patches(view))
}

pub fn spotlight_visible_rows(layout: &Layout, view: &SpotlightView) -> usize {
    let Some(geo) = Geometry::new(layout) else {
        return 0;
    };
    if view.query.trim().is_empty() {
        return 0;
    }
    geo.results(view.rows.len().min(6))
        .map_or(0, |panel| {
            ((panel.height - geo.results_padding - 2.) / geo.row_height)
                .floor()
                .max(0.) as usize
        })
        .min(view.rows.len())
        .min(6)
}

fn row_hit(
    layout: &Layout,
    view: &SpotlightView,
    x: f64,
    y: f64,
) -> Option<(Geometry, SpotlightPatch, usize)> {
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    let geo = Geometry::new(layout)?;
    let panel = geo.results(view.rows.len().min(6))?;
    let inset = geo.results_padding + 1.;
    let y0 = f64::from(panel.y + inset);
    if x < f64::from(panel.x + inset) || x >= f64::from(panel.x + panel.width - inset) || y < y0 {
        return None;
    }
    let index = ((y - y0) / f64::from(geo.row_height)) as usize;
    (index < spotlight_visible_rows(layout, view)).then_some((geo, panel, index))
}

pub fn spotlight_row_hit(layout: &Layout, view: &SpotlightView, x: f64, y: f64) -> Option<usize> {
    let (geo, panel, index) = row_hit(layout, view, x, y)?;
    // The button and the launch row are mutually exclusive, even if a
    // compositor caller checks normal launch first.
    (!pin_button(geo, panel, index, &view.rows[index]).is_some_and(|b| b.contains(x, y)))
        .then_some(index)
}

/// Pin/unpin control in an individually painted and visible installed-app row.
pub fn spotlight_pin_row_hit(
    layout: &Layout,
    view: &SpotlightView,
    x: f64,
    y: f64,
) -> Option<usize> {
    let (geo, panel, index) = row_hit(layout, view, x, y)?;
    pin_button(geo, panel, index, &view.rows[index])?
        .contains(x, y)
        .then_some(index)
}

/// The 28×22 Esc control from V41, hit-tested in logical output pixels.
pub fn spotlight_close_hit(layout: &Layout, x: f64, y: f64) -> bool {
    Geometry::new(layout).is_some_and(|geo| {
        let (left, top) = geo.close_button();
        let (x, y) = (x as f32, y as f32);
        x >= left && x < left + 28. && y >= top && y < top + 22.
    })
}

fn premul_blend(px: &mut [u8], color: u32, alpha: f32) {
    let a = (alpha.clamp(0., 1.) * 255.).round() as u16;
    for (dst, src) in px.iter_mut().zip(rgb(color).into_iter().chain([255])) {
        *dst = ((u16::from(src) * a + u16::from(*dst) * (255 - a) + 127) / 255) as u8;
    }
}

#[derive(Clone, Copy)]
struct BoxF {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
}
impl BoxF {
    fn from_patch(p: SpotlightPatch, ox: f32, oy: f32) -> Self {
        Self {
            x: p.x - ox,
            y: p.y - oy,
            w: p.width,
            h: p.height,
            r: p.radius,
        }
    }
    fn coverage(self, x: f32, y: f32, scale: f32) -> f32 {
        (0.5 - self.distance(x, y) * scale).clamp(0., 1.)
    }
    fn distance(self, x: f32, y: f32) -> f32 {
        let radius = self.r.min(self.w / 2.).min(self.h / 2.);
        let dx = (x - self.x - self.w / 2.).abs() - (self.w / 2. - radius);
        let dy = (y - self.y - self.h / 2.).abs() - (self.h / 2. - radius);
        dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - radius
    }
    fn inset(self, n: f32) -> Self {
        Self {
            x: self.x + n,
            y: self.y + n,
            w: self.w - 2. * n,
            h: self.h - 2. * n,
            r: (self.r - n).max(0.),
        }
    }
    fn moved(self, y: f32) -> Self {
        Self {
            y: self.y + y,
            ..self
        }
    }
    fn fill(self, pix: &mut Pixmap, color: u32, alpha: u8, tf: Transform) {
        if let Some(p) = svg_rect(self.x, self.y, self.w, self.h, self.r) {
            filled(pix, &p, rgba(color, alpha), tf);
        }
    }
}

#[derive(Clone, Copy)]
struct PinButton {
    rect: BoxF,
    state: SpotlightPin,
    shows_label: bool,
}

impl PinButton {
    fn contains(self, x: f64, y: f64) -> bool {
        let b = self.rect;
        x >= f64::from(b.x)
            && x < f64::from(b.x + b.w)
            && y >= f64::from(b.y)
            && y < f64::from(b.y + b.h)
    }

    fn paint(
        self,
        pixmap: &mut Pixmap,
        labels: &mut Painter<'_>,
        origin: (i32, i32),
        dark: bool,
        low: u32,
        tf: Transform,
    ) -> Option<()> {
        let b = BoxF {
            x: self.rect.x - origin.0 as f32,
            y: self.rect.y - origin.1 as f32,
            ..self.rect
        };
        let fill = if dark { (0xfff3e7, 21) } else { (0x49372f, 19) };
        b.fill(pixmap, fill.0, fill.1, tf);
        let gx = b.x + if self.shows_label { 13. } else { b.w / 2. };
        let gy = b.y + b.h / 2.;
        let glyph = path(|p| {
            p.move_to(gx - 3.75, gy);
            p.line_to(gx + 3.75, gy);
            if self.state == SpotlightPin::Pin {
                p.move_to(gx, gy - 3.75);
                p.line_to(gx, gy + 3.75);
            }
        })?;
        outlined(pixmap, &glyph, rgba(low, 240), 1.3, tf);
        if self.shows_label {
            let label = match self.state {
                SpotlightPin::Pin => "В Dock",
                SpotlightPin::Unpin => "Из Dock",
            };
            labels.text(label, b.x + 23., gy + 3.75, 10.5, false, rgb(0xffffff));
        }
        Some(())
    }
}

fn pin_button(
    geo: Geometry,
    panel: SpotlightPatch,
    index: usize,
    row: &SpotlightRow,
) -> Option<PinButton> {
    let state = row.pin?;
    if !matches!(
        row.art,
        SpotlightArt::App
            | SpotlightArt::Terminal
            | SpotlightArt::Files
            | SpotlightArt::Settings
            | SpotlightArt::Monitor
            | SpotlightArt::Notes
    ) {
        return None;
    }
    let shows_label = panel.width >= PIN_LABEL_MIN_PANEL_WIDTH;
    let w = if shows_label { PIN_W } else { PIN_W_COMPACT };
    let inset = geo.results_padding + 1.;
    let top = panel.y + inset + index as f32 * geo.row_height;
    let right = panel.x + panel.width - inset - 6.;
    Some(PinButton {
        rect: BoxF {
            x: right - w,
            y: top + (geo.row_height - PIN_H) / 2.,
            w,
            h: PIN_H,
            r: 8.,
        },
        state,
        shows_label,
    })
}

struct Material {
    stops: &'static [(f32, u32, u8)],
    angle: f32,
    border: (u32, u8),
    shadows: [(u32, u8, f32, f32); 2],
}
fn material(dark: bool, results: bool) -> Material {
    match (dark, results) {
        (false, false) => Material {
            stops: &[
                (0., 0xfcf7ed, 189),
                (0.58, 0xf8efdf, 154),
                (1., 0xf4f0f1, 174),
            ],
            angle: 160.,
            border: (0xfffbeb, 150),
            shadows: [(0x251b24, 62, 13., 34.), (0x292129, 35, 2., 6.)],
        },
        (true, false) => Material {
            stops: &[
                (0., 0x141315, 237),
                (0.65, 0x221f23, 187),
                (1., 0x2d2b32, 173),
            ],
            angle: 167.,
            border: (0xfef6e4, 69),
            shadows: [(0x0c0816, 81, 16., 36.), (0x0a081b, 33, 2., 7.)],
        },
        (false, true) => Material {
            stops: &[(0., 0xf8eee2, 183), (1., 0xf4ebe7, 199)],
            angle: 154.,
            border: (0xfffbeb, 150),
            shadows: [(0x211929, 55, 10., 26.), (0x241e2f, 24, 2., 7.)],
        },
        (true, true) => Material {
            stops: &[
                (0., 0x443b39, 163),
                (0.68, 0x302b2b, 174),
                (1., 0x2d2b35, 172),
            ],
            angle: 159.,
            border: (0xfef6e4, 69),
            shadows: [(0x211929, 55, 10., 26.), (0x241e2f, 24, 2., 7.)],
        },
    }
}

fn snap_device(value: f32, scale: u32) -> f32 {
    (value * scale as f32).round() / scale as f32
}

/// Compact result plates use Chromium's rasterized border-box rows, not
/// their fractional CSS layout rows. Keep the original unsnapped geometry
/// separately for layout, shadow and gradient.
fn compact_result_raster(b: BoxF, scale: u32) -> BoxF {
    let y = snap_device(b.y, scale);
    let h = snap_device(b.y + b.h, scale) - y;
    BoxF { y, h, ..b }
}

/// Smooth closed-form estimate of the exterior Gaussian tail. Canvas is
/// entirely transparent outside the two glass pieces and their soft shadows.
fn paint_glass(pix: &mut Pixmap, b: BoxF, m: Material, scale: u32, compact_results: bool) {
    let k = scale as f32;
    let stride = pix.width() as usize;
    let x0 = ((b.x - 38.) * k).floor().max(0.) as usize;
    let x1 = (((b.x + b.w + 38.) * k).ceil() as usize).min(stride);
    let y0 = ((b.y - 36.) * k).floor().max(0.) as usize;
    let y1 = (((b.y + b.h + 48.) * k).ceil() as usize).min(pix.height() as usize);
    let raster = if compact_results {
        compact_result_raster(b, scale)
    } else {
        b
    };
    let inner = raster.inset(1.);
    let angle = m.angle.to_radians();
    let dir = (angle.sin(), -angle.cos());
    let line = (b.w * dir.0.abs() + b.h * dir.1.abs()).max(1.);
    let center = (b.x + b.w / 2., b.y + b.h / 2.);
    let bytes = pix.data_mut();
    for y in y0..y1 {
        for x in x0..x1 {
            let lx = (x as f32 + 0.5) / k;
            let ly = (y as f32 + 0.5) / k;
            let cov = raster.coverage(lx, ly, k);
            let pad = inner.coverage(lx, ly, k);
            let offset = (y * stride + x) * 4;
            let px = &mut bytes[offset..offset + 4];
            if cov < 1. {
                for (ink, alpha, dy, blur) in m.shadows {
                    let z = (0.5 - b.moved(dy).distance(lx, ly) / (3. * blur)).clamp(0., 1.);
                    let f = z * z * (3. - 2. * z);
                    premul_blend(
                        px,
                        ink,
                        f * f * (3. - 2. * f) * (1. - cov) * f32::from(alpha) / 255.,
                    );
                }
            }
            if cov <= 0. {
                continue;
            }
            let z =
                (0.5 + ((lx - center.0) * dir.0 + (ly - center.1) * dir.1) / line).clamp(0., 1.);
            let pair = m
                .stops
                .windows(2)
                .find(|p| z <= p[1].0)
                .unwrap_or(&m.stops[m.stops.len() - 2..]);
            let (z0, c0, a0) = pair[0];
            let (z1, c1, a1) = pair[1];
            let r = ((z - z0) / (z1 - z0)).clamp(0., 1.);
            let a = f32::from(a0) * (1. - r) + f32::from(a1) * r;
            let rgb0 = rgb(c0);
            let rgb1 = rgb(c1);
            let c = (0..3).fold(0_u32, |c, j| {
                (c << 8)
                    | (((f32::from(rgb0[j]) * f32::from(a0) * (1. - r)
                        + f32::from(rgb1[j]) * f32::from(a1) * r)
                        / a)
                        .round() as u32)
            });
            premul_blend(px, c, cov * a / 255.);
            premul_blend(
                px,
                0xffffff,
                (pad - inner.moved(1.).coverage(lx, ly, k)).max(0.) * 34. / 255.,
            );
            premul_blend(
                px,
                m.border.0,
                (cov - pad).max(0.) * f32::from(m.border.1) / 255.,
            );
        }
    }
}

fn circle(x: f32, y: f32, r: f32) -> Option<tiny_skia::Path> {
    SkRect::from_xywh(x - r, y - r, r * 2., r * 2.).and_then(PathBuilder::from_oval)
}
fn magnifier(pix: &mut Pixmap, x: f32, y: f32, color: u32, tf: Transform) -> Option<()> {
    let circle = circle(x + 10.5 * 17. / 24., y + 10.5 * 17. / 24., 6.4 * 17. / 24.)?;
    let line = path(|p| {
        p.move_to(x + 15.3 * 17. / 24., y + 15.3 * 17. / 24.);
        p.line_to(x + 19.5 * 17. / 24., y + 19.5 * 17. / 24.);
    })?;
    outlined(pix, &circle, rgba(color, 255), 1.8 * 17. / 24., tf);
    outlined(pix, &line, rgba(color, 255), 1.8 * 17. / 24., tf);
    Some(())
}

fn terminal_art(pix: &mut Pixmap, tf: Transform) -> Option<()> {
    let plate = svg_rect(5., 5., 38., 38., 10.)?;
    linear(
        pix,
        &plate,
        (5., 5.),
        (5., 43.),
        vec![stop(0., 0x424951, 255), stop(1., 0x0f141b, 255)],
        tf,
    );
    let screen = svg_rect(10., 13., 28., 21., 4.)?;
    filled(pix, &screen, rgba(0x141b24, 255), tf);
    outlined(pix, &screen, rgba(0x73839b, 255), 1., tf);
    let glyph = path(|p| {
        p.move_to(15., 19.);
        p.line_to(20., 23.);
        p.line_to(15., 27.);
        p.move_to(23., 27.);
        p.line_to(30., 27.);
    })?;
    outlined(pix, &glyph, rgba(0xd9f7ee, 255), 2., tf);
    Some(())
}
fn art(
    pix: &mut Pixmap,
    kind: SpotlightArt,
    cx: f32,
    cy: f32,
    scale: u32,
    dark: bool,
) -> Option<()> {
    let themed = match kind {
        SpotlightArt::ThemedFolder(file) => Some((file, SpotlightArt::Folder)),
        SpotlightArt::ThemedText(file) => Some((file, SpotlightArt::Text)),
        SpotlightArt::ThemedImage(file) => Some((file, SpotlightArt::Image)),
        SpotlightArt::ThemedArchive(file) => Some((file, SpotlightArt::Archive)),
        _ => None,
    };
    if let Some((file, fallback)) = themed {
        if veyra_ui::file_art::paint_file_art(
            pix,
            veyra_ui::Box2::at(cx - 11.5, cy - 11.5, 23., 23.),
            scale,
            dark,
            file,
        ) {
            return Some(());
        }
        return art(pix, fallback, cx, cy, scale, dark);
    }
    let k = scale as f32;
    let app = matches!(
        kind,
        SpotlightArt::Files
            | SpotlightArt::Settings
            | SpotlightArt::Monitor
            | SpotlightArt::Notes
            | SpotlightArt::App
            | SpotlightArt::Terminal
    );
    let box_size = if app { 25. } else { 23. };
    let native = match kind {
        SpotlightArt::Files => Some(crate::App::Files),
        SpotlightArt::Notes => Some(crate::App::Notes),
        SpotlightArt::Settings => Some(crate::App::Settings),
        SpotlightArt::Monitor => Some(crate::App::Monitor),
        _ => None,
    };
    if native.is_some_and(|app| {
        crate::paint_local_native_icon(
            pix,
            app,
            veyra_ui::Box2::at(cx - box_size / 2., cy - box_size / 2., box_size, box_size),
            scale,
            dark,
        )
    }) {
        return Some(());
    }
    let ratio = box_size / if app { 48. } else { 24. };
    let tf = Transform::from_row(
        ratio * k,
        0.,
        0.,
        ratio * k,
        (cx - box_size / 2.) * k,
        (cy - box_size / 2.) * k,
    );
    let draw =
        |pix: &mut Pixmap, path: &tiny_skia::Path, color| filled(pix, path, rgba(color, 255), tf);
    match kind {
        SpotlightArt::Files => files_icon(pix, tf)?,
        SpotlightArt::Settings => settings_icon(pix, tf)?,
        SpotlightArt::Notes => notes_icon(pix, tf)?,
        SpotlightArt::App | SpotlightArt::Monitor => {
            filled(
                pix,
                &svg_rect(4., 4., 40., 40., 10.)?,
                rgba(0x597ca9, 255),
                tf,
            );
            for (x, y) in [(12., 12.), (25., 12.), (12., 25.), (25., 25.)] {
                filled(pix, &svg_rect(x, y, 11., 11., 3.)?, rgba(0xf5faff, 255), tf);
            }
        }
        SpotlightArt::Terminal => terminal_art(pix, tf)?,
        SpotlightArt::Folder => {
            let top = path(|p| {
                p.move_to(1.9, 6.4);
                p.cubic_to(1.9, 5.4, 2.7, 4.6, 3.7, 4.6);
                p.line_to(9.2, 4.6);
                p.line_to(11., 6.4);
                p.line_to(19.9, 6.4);
                p.cubic_to(21.1, 6.4, 22.1, 7.3, 22.1, 8.5);
                p.line_to(22.1, 18.);
                p.cubic_to(22.1, 19.4, 21.1, 20.2, 19.8, 20.2);
                p.line_to(4.2, 20.2);
                p.cubic_to(2.7, 20.2, 1.9, 19.3, 1.9, 18.);
                p.close();
            })?;
            draw(pix, &top, 0x41a1e2);
            let front = path(|p| {
                p.move_to(2.8, 9.1);
                p.line_to(21.1, 9.1);
                p.line_to(21.1, 17.9);
                p.cubic_to(21.1, 18.7, 20.6, 19.1, 19.7, 19.1);
                p.line_to(4.2, 19.1);
                p.cubic_to(3.3, 19.1, 2.8, 18.6, 2.8, 17.9);
                p.close();
            })?;
            draw(pix, &front, 0x70c9fb);
            let line = path(|p| {
                p.move_to(3.4, 9.3);
                p.line_to(20.6, 9.3);
            })?;
            outlined(pix, &line, rgba(0xc9efff, 186), 1., tf);
        }
        SpotlightArt::Text => {
            let doc = path(|p| {
                p.move_to(5.7, 2.8);
                p.line_to(14.5, 2.8);
                p.line_to(18.5, 6.8);
                p.line_to(18.5, 20.);
                p.cubic_to(18.5, 20.8, 17.9, 21.2, 17.2, 21.2);
                p.line_to(6., 21.2);
                p.cubic_to(5.2, 21.2, 4.8, 20.8, 4.8, 20.);
                p.line_to(4.8, 4.);
                p.cubic_to(4.8, 3.3, 5.2, 2.8, 5.7, 2.8);
                p.close();
            })?;
            draw(pix, &doc, 0xf5f8fc);
            outlined(pix, &doc, rgba(0x91a1b0, 255), 0.8, tf);
            let fold = path(|p| {
                p.move_to(14.4, 2.9);
                p.line_to(14.4, 7.3);
                p.line_to(18.6, 7.3);
                p.close();
            })?;
            draw(pix, &fold, 0xc4d5e1);
            let lines = path(|p| {
                for (y, x) in [(10.1, 15.5), (13., 15.5), (16., 12.7)] {
                    p.move_to(7.6, y);
                    p.line_to(x, y);
                }
            })?;
            outlined(pix, &lines, rgba(0x7591a8, 255), 1.15, tf);
        }
        SpotlightArt::Image => {
            let card = svg_rect(2.7, 4.5, 18.6, 15., 3.)?;
            draw(pix, &card, 0xe9f1f6);
            outlined(pix, &card, rgba(0x8194a2, 255), 0.75, tf);
            for (x, w, c) in [
                (4.6, 5., 0x345d80),
                (9.6, 4.9, 0x937a9b),
                (14.5, 4.9, 0xe5a587),
            ] {
                draw(pix, &svg_rect(x, 8., w, 7.8, 0.)?, c);
            }
        }
        SpotlightArt::Archive => {
            let box_path = path(|p| {
                p.move_to(2.9, 6.9);
                p.line_to(12., 2.7);
                p.line_to(21.1, 6.9);
                p.line_to(21.1, 16.9);
                p.line_to(12., 21.3);
                p.line_to(2.9, 16.9);
                p.close();
            })?;
            draw(pix, &box_path, 0xead2a5);
            outlined(pix, &box_path, rgba(0x9c7750, 255), 0.8, tf);
            let panel = path(|p| {
                p.move_to(12., 11.1);
                p.line_to(20.7, 7.3);
                p.line_to(20.7, 16.7);
                p.line_to(12., 21.);
                p.close();
            })?;
            draw(pix, &panel, 0xc99b67);
            let tape = path(|p| {
                p.move_to(7., 5.5);
                p.line_to(15.8, 9.6);
                p.line_to(15.8, 13.6);
                p.line_to(17.9, 12.6);
                p.line_to(17.9, 8.6);
                p.line_to(9., 4.6);
                p.close();
            })?;
            draw(pix, &tape, 0xfff0cb);
        }
        SpotlightArt::ThemedFolder(_)
        | SpotlightArt::ThemedText(_)
        | SpotlightArt::ThemedImage(_)
        | SpotlightArt::ThemedArchive(_) => unreachable!("handled themed file fallback above"),
    }
    Some(())
}

fn fitted(text: &Painter<'_>, chars: &str, size: f32, bold: bool, limit: f32) -> String {
    if text.measure(chars, size, bold) <= limit {
        return chars.to_string();
    }
    let mut end = chars.to_string();
    while !end.is_empty() && text.measure(&format!("{end}…"), size, bold) > limit {
        end.pop();
    }
    end.push('…');
    end
}

pub fn render_spotlight_popup(
    layout: &Layout,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    query: &str,
) -> Option<Layer> {
    render_spotlight_view(layout, scale, dark, fonts, &SpotlightView::preview(query))
}

pub fn render_spotlight_view(
    layout: &Layout,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    view: &SpotlightView,
) -> Option<Layer> {
    let query = view.query.as_str();
    let geo = Geometry::new(layout)?;
    let rect = spotlight_view_bounds(layout, view)?;
    let x = rect.x - MARGIN;
    let y = rect.y - MARGIN;
    let w = rect.width + 2 * MARGIN as u32;
    let h = rect.height + 2 * MARGIN as u32;
    let mut p = Painter::new(w, h, scale, fonts)?;
    let tf = Transform::from_scale(scale as f32, scale as f32);
    let mut masks: [Painter<'_>; 3] = [
        Painter::new(w, h, scale, fonts)?,
        Painter::new(w, h, scale, fonts)?,
        Painter::new(w, h, scale, fonts)?,
    ];
    let pix = p.pixmap_mut();
    let white = rgb(0xffffff);
    let (ink, low, selection) = if dark {
        (0xf8f4ef, 0xd9ccc2, 0xfff3e7)
    } else {
        (0x27231f, 0x5a514b, 0x49372f)
    };
    let patches = geo.patches(view);
    let a = BoxF::from_patch(patches[0], x as f32, y as f32);
    for pt in patches.iter().copied() {
        paint_glass(
            pix,
            BoxF::from_patch(pt, x as f32, y as f32),
            material(dark, pt.results),
            scale,
            geo.compact && pt.results,
        );
    }
    let center = a.y + a.h / 2.;
    let padding = if geo.compact { 15. } else { 20. };
    let gap = if geo.compact { 8. } else { 10. };
    magnifier(pix, a.x + padding, center - 8.5, low, tf)?;
    let field_x = a.x + padding + 17. + gap;
    let esc_x = geo.close_button().0 + 14. - x as f32;
    let visible = if query.is_empty() {
        "Поиск в Veyra"
    } else {
        query
    };
    let q = fitted(
        &masks[0],
        visible,
        geo.field_font,
        false,
        esc_x - field_x - 23.,
    );
    masks[usize::from(query.is_empty())].text_weight(
        &q,
        field_x,
        center + geo.field_font * 0.345,
        geo.field_font,
        TextWeight::Medium,
        white,
    );
    let esc_dx = masks[2].measure("Esc", 10.5, false) / 2.;
    masks[2].text("Esc", esc_x - esc_dx, center + 3.5, 10.5, false, white);
    if let Some(pt) = patches.get(1) {
        let panel = BoxF::from_patch(*pt, x as f32, y as f32);
        let matches = &view.rows;
        if matches.is_empty() {
            let notice = fitted(
                &masks[1],
                view.notice.unwrap_or("Ничего не найдено."),
                11.,
                false,
                panel.w - 2. * (geo.results_padding + 11.),
            );
            masks[1].text(
                &notice,
                panel.x + geo.results_padding + 11.,
                panel.y + geo.results_padding + 22.,
                11.,
                false,
                white,
            );
        } else {
            for (i, item) in matches.iter().enumerate() {
                let row_y = panel.y + geo.results_padding + 1. + i as f32 * geo.row_height;
                if row_y + geo.row_height > panel.y + panel.h - 1. {
                    break;
                }
                let row_x = panel.x + geo.results_padding + 1.;
                let width = panel.w - 2. * (geo.results_padding + 1.);
                if i == view
                    .selected
                    .min(spotlight_visible_rows(layout, view).saturating_sub(1))
                {
                    BoxF {
                        x: row_x,
                        y: if geo.compact {
                            snap_device(row_y, scale)
                        } else {
                            row_y
                        },
                        w: width,
                        h: geo.row_height,
                        r: 11.,
                    }
                    .fill(pix, selection, 40, tf);
                }
                let icon_x = row_x + 9.;
                let cy = row_y + geo.row_height / 2.;
                if let Some(icon) = &item.icon {
                    icon.paint_fitted(pix, icon_x, cy - 12.5, 25., scale);
                } else {
                    art(pix, item.art, icon_x + 12.5, cy, scale, dark)?;
                }
                let label = icon_x + 34.;
                let pin = pin_button(geo, *pt, i, item);
                let action_arrow = pin.map_or(
                    Some(row_x + width - if geo.compact { 20. } else { 24. }),
                    |button| button.shows_label.then_some(button.rect.x - x as f32 - 19.),
                );
                let label_limit = pin.map_or(row_x + width - label - 42., |button| {
                    let x_end = button.rect.x - x as f32;
                    x_end - label - if button.shows_label { 31. } else { 7. }
                });
                let name = fitted(&masks[0], &item.name, 13., true, label_limit);
                let subtitle = fitted(&masks[1], &item.subtitle, 11., false, label_limit);
                masks[0].text(&name, label, cy - 3., 13., true, white);
                masks[1].text(&subtitle, label, cy + 12., 11., false, white);
                if i == view
                    .selected
                    .min(spotlight_visible_rows(layout, view).saturating_sub(1))
                    && let Some(arrow_x) = action_arrow
                {
                    masks[2].text("↵", arrow_x, cy + 4.5, 13., false, white);
                }
                if let Some(button) = pin {
                    button.paint(pix, &mut masks[2], (x, y), dark, low, tf)?;
                }
            }
        }
    }
    for (mask, (ink, alpha)) in masks
        .into_iter()
        .zip([(ink, 255_u16), (low, 255), (low, 219)])
    {
        let [r, g, b] = rgb(ink);
        let mut im = mask.finish();
        for px in im.data_mut().chunks_exact_mut(4) {
            let a = (u16::from(px[0]) * alpha + 127) / 255;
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
    Some(Layer {
        pixmap: p.finish(),
        x,
        y,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_results_raster_keeps_border_on_the_measured_row() {
        let b = BoxF {
            x: 13.,
            y: 113.59375,
            w: 364.,
            h: 51.,
            r: 17.,
        };
        let raster = compact_result_raster(b, 1);
        assert_eq!((raster.y, raster.h), (114., 51.));
        assert_eq!(raster.coverage(170.5, 164.5, 1.), 1.);
        assert_eq!(raster.inset(1.).coverage(170.5, 163.5, 1.), 1.);
        assert_eq!(raster.inset(1.).coverage(170.5, 164.5, 1.), 0.);
        assert_eq!(snap_device(119.59375, 1) + 39., 159.);
    }

    #[test]
    fn spotlight_catalog_is_local_and_deterministic() {
        assert!(demo_results("").is_empty());
        let hits = demo_results("  ФАЙ ");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "Файлы");
        assert_eq!(
            demo_results("ЗАМЕТКИ  ПРОЕКТЫ")[0].name,
            "Заметки о дизайне.txt"
        );
        assert!(demo_results("/home/anc").is_empty());
    }
    #[test]
    fn live_row_hit_uses_the_painted_rows_and_excludes_plate_padding() {
        let layout = Layout::new(1000, 670);
        let mut runtime = SpotlightView {
            query: "qa".into(),
            notice: Some("Поиск…"),
            ..Default::default()
        };
        assert_eq!(spotlight_row_hit(&layout, &runtime, 300., 150.), None);
        runtime.notice = None;
        runtime.rows = ["A", "B"]
            .map(|name| SpotlightRow {
                name: name.into(),
                subtitle: "Файл".into(),
                art: SpotlightArt::Text,
                icon: None,
                pin: None,
            })
            .to_vec();
        assert_eq!(spotlight_visible_rows(&layout, &runtime), 2);
        assert_eq!(spotlight_row_hit(&layout, &runtime, 300., 150.), Some(0));
        assert_eq!(spotlight_row_hit(&layout, &runtime, 300., 188.), Some(1));
        assert_eq!(spotlight_row_hit(&layout, &runtime, 258., 150.), None);
        assert_eq!(spotlight_row_hit(&layout, &runtime, 300., 213.), None);
        assert_eq!(spotlight_visible_rows(&Layout::new(390, 155), &runtime), 1);
    }

    fn app_row(pin: Option<SpotlightPin>) -> SpotlightRow {
        SpotlightRow {
            name: "Тестовый редактор установленных приложений".into(),
            subtitle: "Приложение".into(),
            art: SpotlightArt::App,
            icon: None,
            pin,
        }
    }

    #[test]
    fn live_pin_and_launch_regions_never_overlap() {
        for (width, height) in [(1000, 670), (390, 670), (160, 170)] {
            let layout = Layout::new(width, height);
            let view = SpotlightView {
                query: "редактор".into(),
                rows: vec![app_row(Some(SpotlightPin::Pin)), app_row(None)],
                ..Default::default()
            };
            let geo = Geometry::new(&layout).unwrap();
            let panel = geo.results(view.rows.len()).unwrap();
            let button = pin_button(geo, panel, 0, &view.rows[0]).unwrap();
            let b = button.rect;
            let x = f64::from(b.x + b.w / 2.);
            let y = f64::from(b.y + b.h / 2.);
            assert_eq!(spotlight_pin_row_hit(&layout, &view, x, y), Some(0));
            assert_eq!(spotlight_row_hit(&layout, &view, x, y), None);
            assert_eq!(
                spotlight_row_hit(&layout, &view, f64::from(b.x) - 1., y),
                Some(0)
            );
            assert_eq!(
                spotlight_pin_row_hit(&layout, &view, f64::from(b.x) - 1., y),
                None
            );
            assert_eq!(
                spotlight_row_hit(&layout, &view, f64::from(b.x + b.w), y),
                Some(0)
            );
            assert_eq!(
                spotlight_pin_row_hit(&layout, &view, f64::from(b.x + b.w), y),
                None
            );
            let hidden = (height == 170).then_some(spotlight_visible_rows(&layout, &view));
            assert!(hidden.is_none_or(|visible| visible == 1));
            assert_eq!(
                spotlight_pin_row_hit(&layout, &view, x, y + f64::from(geo.row_height)),
                None
            );
            assert_eq!(spotlight_pin_row_hit(&layout, &view, f64::NAN, y), None);
            assert_eq!(button.shows_label, width != 160);
            let mut file = app_row(Some(SpotlightPin::Unpin));
            file.art = SpotlightArt::Text;
            let file_view = SpotlightView {
                rows: vec![file],
                ..view
            };
            assert_eq!(spotlight_pin_row_hit(&layout, &file_view, x, y), None);
            assert_eq!(spotlight_row_hit(&layout, &file_view, x, y), Some(0));
        }
    }

    #[test]
    fn installed_app_art_and_distinct_pin_states_stay_inside_their_cells() {
        let fonts = Fonts::load().unwrap();
        for (width, scale) in [(1000, 1), (390, 1), (390, 2), (160, 2)] {
            let layout = Layout::new(width, 670);
            let mut view = SpotlightView {
                query: "редактор".into(),
                rows: vec![app_row(Some(SpotlightPin::Pin))],
                ..Default::default()
            };
            let geo = Geometry::new(&layout).unwrap();
            let panel = geo.results(1).unwrap();
            let button = pin_button(geo, panel, 0, &view.rows[0]).unwrap().rect;
            for dark in [false, true] {
                view.rows[0].pin = Some(SpotlightPin::Pin);
                view.rows[0].icon = None;
                let before = render_spotlight_view(&layout, scale, dark, &fonts, &view).unwrap();
                view.rows[0].pin = Some(SpotlightPin::Unpin);
                let after = render_spotlight_view(&layout, scale, dark, &fonts, &view).unwrap();
                let mut changed = 0;
                let k = scale as f32;
                for (index, (l, r)) in before
                    .pixmap
                    .data()
                    .chunks_exact(4)
                    .zip(after.pixmap.data().chunks_exact(4))
                    .enumerate()
                {
                    if l == r {
                        continue;
                    }
                    changed += 1;
                    let stride = before.pixmap.width() as usize;
                    let x = before.x as f32 + (index % stride) as f32 / k;
                    let y = before.y as f32 + (index / stride) as f32 / k;
                    assert!(x >= button.x && x < button.x + button.w);
                    assert!(y >= button.y && y < button.y + button.h);
                }
                assert!(changed >= 5);
                view.rows[0].icon =
                    NotificationIcon::from_rgba8(2, 1, &[248, 11, 43, 255, 248, 11, 43, 255]);
                let actual = render_spotlight_view(&layout, scale, dark, &fonts, &view).unwrap();
                let icon_cx = (panel.x + geo.results_padding + 22.5 - actual.x as f32) * k;
                let icon_cy = (panel.y + geo.results_padding + 20.5 - actual.y as f32) * k;
                let sample = actual.pixmap.pixel(icon_cx as u32, icon_cy as u32).unwrap();
                assert_eq!((sample.red(), sample.green(), sample.blue()), (248, 11, 43));
            }
        }
        let fixture = SpotlightView::preview("фай");
        assert!(
            fixture
                .rows
                .iter()
                .all(|row| row.icon.is_none() && row.pin.is_none())
        );
    }

    #[test]
    fn two_patch_spotlight_stays_inside_each_preview_viewport() {
        for width in [390, 1000] {
            let layout = Layout::new(width, 670);
            assert_eq!(spotlight_popup_patches(&layout, "").len(), 1);
            let patches = spotlight_popup_patches(&layout, "фай");
            assert_eq!(patches.len(), 2);
            assert_eq!(patches[0].x, patches[1].x);
            assert_eq!(patches[0].y, 54.59375);
            let expected = if width == 390 {
                (13., 364., 52., 113.59375, 51.)
            } else {
                (256., 488., 62., 123.59375, 53.)
            };
            assert_eq!(
                (
                    patches[0].x,
                    patches[0].width,
                    patches[0].height,
                    patches[1].y,
                    patches[1].height
                ),
                expected
            );
            assert!(patches[0].y + patches[0].height < patches[1].y);
            assert!(patches[1].results && patches[1].x + patches[1].width < width as f32);
            assert!(
                spotlight_popup_bounds(&layout, "фай").unwrap().height
                    > spotlight_popup_bounds(&layout, "").unwrap().height
            );
        }
    }
}
