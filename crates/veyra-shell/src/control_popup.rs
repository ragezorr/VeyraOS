//! Native Control Center: released macOS 27 desktop layout, V41 compact layout,
//! shared vector icons and real control hit geometry.
use crate::{BarState, Layer, Layout, Rect, bar_control_bounds, svg_rect};
use tiny_skia::{Color, FillRule, Paint, Path, PixmapPaint, Transform};
use veyra_ui::{Box2, Fonts, Icon, Painter, Pixmap, TextWeight, draw_icon, rgb};
#[path = "control_popup_glyphs.rs"]
mod glyphs;
pub(super) fn paint_secure_keyboard(pix:&mut veyra_ui::Pixmap,bounds:veyra_ui::Box2,scale:u32){
    if !glyphs::draw(pix,veyra_ui::Icon::InputSource,bounds,[255,255,255,255],scale){
        veyra_ui::icons::draw_icon(pix,veyra_ui::Icon::Keyboard,bounds,[255,255,255,255],scale);
    }
}

const TOP: i32 = 33;
const MARGIN: u32 = 6;
const ORIGINAL_DESKTOP_WIDTH: u32 = 293;
const ORIGINAL_DESKTOP_HEIGHT: u32 = 444;
fn original_desktop(bounds: Rect) -> bool {
    bounds.width == ORIGINAL_DESKTOP_WIDTH && bounds.height == ORIGINAL_DESKTOP_HEIGHT
}

pub fn control_popup_bounds(
    layout: &Layout,
    scale: u32,
    fonts: &Fonts,
    state: BarState<'_>,
) -> Option<Rect> {
    bar_control_bounds(layout, scale, fonts, state)?;
    let bar = layout.bar();
    let original = bar.width > 700 && layout.height > 580;
    let width = if original {
        ORIGINAL_DESKTOP_WIDTH
    } else if bar.width > 700 {
        302
    } else {
        bar.width.saturating_sub(20).min(301)
    };
    let height = if original {
        ORIGINAL_DESKTOP_HEIGHT
    } else if layout.height <= 580 {
        if bar.width <= 700 { 330 } else { 328 }
    } else if bar.width <= 700 {
        371
    } else {
        415
    };
    if width < 236 || layout.height < TOP as u32 + height + MARGIN {
        return None;
    }
    Some(Rect {
        x: (bar.width - width - if original { 14 } else { 11 }) as i32,
        y: TOP,
        width,
        height,
    })
}

#[derive(Clone, Copy)]
struct Tile {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
}
impl Tile {
    fn new(x: f32, y: f32, w: f32, h: f32, r: f32) -> Self {
        Self {
            x,
            y,
            w,
            h,
            r: r.min(w / 2.).min(h / 2.),
        }
    }
    fn at(mut self, dx: f32, dy: f32) -> Self {
        self.x += dx;
        self.y += dy;
        self
    }
    fn outline(self, inset: f32) -> Option<Path> {
        svg_rect(
            self.x + inset,
            self.y + inset,
            self.w - inset * 2.,
            self.h - inset * 2.,
            (self.r - inset).max(0.),
        )
    }
    fn center(self) -> (f32, f32) {
        (self.x + self.w / 2., self.y + self.h / 2.)
    }
}

fn tile_grid(bounds: Rect) -> [Tile; 11] {
    if original_desktop(bounds) {
        // Actual released 27 desktop, measured on both light and dark
        // MacMost frames. Keep exact asymmetry, not fractional columns.
        return [
            Tile::new(0., 0., 142., 64., 32.),
            Tile::new(0., 76., 142., 64., 32.),
            Tile::new(0., 152., 142., 64., 32.),
            Tile::new(153., 0., 140., 140., 30.),
            Tile::new(153., 152., 64., 64., 32.),
            Tile::new(229., 152., 64., 64., 32.),
            Tile::new(0., 228., 64., 64., 32.),
            Tile::new(76., 228., 64., 64., 32.),
            Tile::new(153., 228., 140., 64., 32.),
            Tile::new(0., 304., 293., 64., 24.),
            Tile::new(0., 380., 293., 64., 24.),
        ];
    }
    let (pad, row, row_slider, gap, diameter) = match bounds.height {
        328 => (0., 48., 53., 6., 47.),
        330 => (1., 48., 53., 6., 47.),
        371 => (1., 55., 57., 7., 54.),
        _ => (0., 60., 65., 9., 60.),
    };
    // Match the real Chromium-measured compact grid, including its 15 px
    // scrollbar gutter. Do not draw a faux scrollbar on this static preview.
    let width = bounds.width as f32 - 2. * pad - if pad > 0. { 15. } else { 0. };
    let horizontal_gap = gap;
    let cell = (width - 3. * horizontal_gap) / 4.;
    let step = cell + horizontal_gap;
    let half = cell * 2. + horizontal_gap;
    let pitch = row + gap;
    let circle = |col: f32, r: f32| {
        let d = f32::min(cell, diameter);
        Tile::new(
            pad + col * step + (cell - d) / 2.,
            pad + r * pitch,
            d,
            d,
            d / 2.,
        )
    };
    [
        Tile::new(pad, pad, half, row, 33.),
        Tile::new(pad, pad + pitch, half, row, 33.),
        Tile::new(pad, pad + 2. * pitch, half, row, 33.),
        Tile::new(pad + 2. * step, pad, half, row + pitch, 26.),
        circle(2., 2.),
        circle(3., 2.),
        circle(0., 3.),
        circle(1., 3.),
        Tile::new(pad + 2. * step, pad + 3. * pitch, half, row, 33.),
        Tile::new(pad, pad + 4. * pitch, width, row_slider, 22.),
        Tile::new(
            pad,
            pad + 4. * pitch + row_slider + gap,
            width,
            row_slider,
            22.,
        ),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlKind {
    Wifi,
    Bluetooth,
    Brightness,
    Volume,
}

impl ControlKind {
    pub fn is_slider(self) -> bool {
        matches!(self, Self::Brightness | Self::Volume)
    }

    pub const fn bit(self) -> u8 {
        match self {
            Self::Wifi => 1,
            Self::Bluetooth => 2,
            Self::Brightness => 4,
            Self::Volume => 8,
        }
    }

    fn tile(self) -> usize {
        match self {
            Self::Wifi => 0,
            Self::Bluetooth => 1,
            Self::Brightness => 9,
            Self::Volume => 10,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ControlPopupData {
    pub wifi: Option<bool>,
    pub bluetooth: Option<bool>,
    pub brightness: Option<u8>,
    pub volume: Option<u8>,
    pub muted: bool,
    pub writable: bool,
    /// Exact live capabilities; zero falls back only to legacy fixture mode.
    pub write_mask: u8,
    pub busy: bool,
    pub pending: Option<ControlKind>,
    pub failed: Option<ControlKind>,
    pub adjusting: Option<(ControlKind, u8)>,
    /// Presentation-only alpha of the actual macOS 27 hover pill, ordered
    /// brightness/volume. No backend state, no idle animation.
    pub slider_hover: [u8; 2],
    // Immutable visual reference capture only. It never controls a service.
    pub preview: bool,
    /// True only for the direct DRM desktop; no development view-only label.
    pub native_session: bool,
}

impl ControlPopupData {
    pub fn available(self, kind: ControlKind) -> bool {
        match kind {
            ControlKind::Wifi => self.wifi.is_some(),
            ControlKind::Bluetooth => self.bluetooth.is_some(),
            ControlKind::Brightness => self.brightness.is_some(),
            ControlKind::Volume => self.volume.is_some(),
        }
    }

    pub fn supports_write(self, kind: ControlKind) -> bool {
        if self.write_mask != 0 {
            self.write_mask & kind.bit() != 0
        } else {
            self.writable
        }
    }

    pub fn can_write(self, kind: ControlKind) -> bool {
        !self.preview
            && !self.busy
            && self.supports_write(kind)
            && self.pending.is_none()
            && self.available(kind)
    }
}

fn slider_geometry(tile: Tile) -> (f32, f32, f32) {
    if tile.h == 64. {
        // Original desktop Display rail: x+37, 217.5×4, y+42.
        // Sound has the same full usable rail in Veyra because a real
        // route-selection submenu is not part of this surface.
        (tile.x + 37., (tile.w - 75.5).max(1.), tile.y + 42.)
    } else {
        (
            tile.x + 33.,
            (tile.w - 69.).max(1.),
            tile.y + tile.h / 2. + 8.6875,
        )
    }
}

pub fn control_popup_hit(bounds: Rect, x: f64, y: f64) -> Option<ControlKind> {
    if !bounds.contains(x, y) {
        return None;
    }
    let x = (x - f64::from(bounds.x)) as f32;
    let y = (y - f64::from(bounds.y)) as f32;
    let tiles = tile_grid(bounds);
    [
        ControlKind::Wifi,
        ControlKind::Bluetooth,
        ControlKind::Brightness,
        ControlKind::Volume,
    ]
    .into_iter()
    .find(|&kind| {
        let t = tiles[kind.tile()];
        if kind.is_slider() {
            let (rail_x, length, cy) = slider_geometry(t);
            (rail_x - 8. ..=rail_x + length + 8.).contains(&x)
                && (cy - 12. ..=cy + 12.).contains(&y)
        } else {
            rectangle_distance(t, x, y) <= 0.
        }
    })
}

/// Hover artwork is controlled by the entire rounded slider tile, including
/// its title, unlike the narrower rail hit target used for actual writes.
pub fn control_popup_slider_hover(bounds: Rect, x: f64, y: f64) -> Option<ControlKind> {
    if !bounds.contains(x, y) {
        return None;
    }
    let x = (x - f64::from(bounds.x)) as f32;
    let y = (y - f64::from(bounds.y)) as f32;
    let tiles = tile_grid(bounds);
    [ControlKind::Brightness, ControlKind::Volume]
        .into_iter()
        .find(|kind| rectangle_distance(tiles[kind.tile()], x, y) <= 0.)
}
pub fn control_slider_value(bounds: Rect, kind: ControlKind, x: f64) -> Option<u8> {
    if !kind.is_slider() || !x.is_finite() {
        return None;
    }
    let (rail_x, length, _) = slider_geometry(tile_grid(bounds)[kind.tile()]);
    veyra_ui::controls::rail_percent(rail_x, length, x - f64::from(bounds.x))
}

/// Exact logical tile geometry shared with the compositor's GPU clip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlGlassTile {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub radius: f32,
}

/// Tile clips in draw order, with the reference CSS grid's fractions intact.
pub fn control_popup_tiles(bounds: Rect) -> Vec<ControlGlassTile> {
    tile_grid(bounds)
        .into_iter()
        .map(|t| ControlGlassTile {
            x: bounds.x as f32 + t.x,
            y: bounds.y as f32 + t.y,
            width: t.w,
            height: t.h,
            radius: t.r,
        })
        .collect()
}

fn paint_color(color: u32, alpha: u8) -> Paint<'static> {
    let [r, g, b] = rgb(color);
    let mut p = Paint::default();
    p.set_color(Color::from_rgba8(r, g, b, alpha));
    p
}

fn tile_fill(p: &mut Pixmap, t: Tile, color: u32, a: u8, tf: Transform) {
    if let Some(q) = t.outline(0.) {
        p.fill_path(&q, &paint_color(color, a), FillRule::Winding, tf, None);
    }
}

fn rectangle_distance(t: Tile, x: f32, y: f32) -> f32 {
    let (cx, cy) = t.center();
    let qx = (x - cx).abs() - (0.5 * t.w - t.r);
    let qy = (y - cy).abs() - (0.5 * t.h - t.r);
    qx.max(0.).hypot(qy.max(0.)) + qx.max(qy).min(0.) - t.r
}

fn mix_over(px: &mut [u8], ink: [u8; 3], alpha: f32) {
    let a = (alpha.clamp(0., 1.) * 255.).round() as u16;
    if a == 0 {
        return;
    }
    for (dst, src) in px.iter_mut().zip(ink.into_iter().chain([255])) {
        *dst = ((u16::from(src) * a + u16::from(*dst) * (255 - a) + 127) / 255) as u8;
    }
}

/// Normal CDF at sigma=2 px, the standard deviation of a CSS 4 px box-shadow.
fn shadow_cdf(x: f32) -> f32 {
    let z = x.abs() * 0.5;
    if z > 3.5 {
        return if x >= 0. { 1. } else { 0. };
    }
    let t = 1. / (1. + 0.231_641_9 * z);
    let tail = 0.398_942_3
        * (-0.5 * z * z).exp()
        * t
        * (0.319_381_54
            + t * (-0.356_563_78 + t * (1.781_477_9 + t * (-1.821_256 + t * 1.330_274_5))));
    if x >= 0. { 1. - tail } else { tail }
}

fn outer_shadow(t: Tile, x: f32, y: f32) -> f32 {
    let (cx, cy) = t.center();
    let x = x - cx;
    let y = y - cy - 2.;
    let hw = 0.5 * t.w;
    let hh = 0.5 * t.h;
    // The rounded silhouette has a closed-form horizontal Gaussian integral
    // per row; integrate vertically with normalized, symmetric 1 px samples.
    const WEIGHTS: [f32; 7] = [
        0.197_641, 0.174_697, 0.120_999, 0.065_718, 0.028_032, 0.009_243, 0.002_401,
    ];
    let mut coverage = 0.;
    for j in -6_i32..=6 {
        let cy = (y + j as f32).abs();
        if cy >= hh {
            continue;
        }
        let corner = (cy - (hh - t.r)).max(0.);
        let reach = hw - t.r + (t.r * t.r - corner * corner).max(0.).sqrt();
        coverage +=
            (shadow_cdf(reach - x) - shadow_cdf(-reach - x)) * WEIGHTS[j.unsigned_abs() as usize];
    }
    coverage
}

fn glass_tile(p: &mut Pixmap, t: Tile, dark: bool, circular: bool, original: bool, tf: Transform) {
    // Compact V41 retains its exact original coat. Both measured desktop
    // themes use their separately fitted live GPU lens, with a restrained
    // fallback coat (dark no longer has its former matte 49% fill).
    // Outer shadow never darkens the glass through its translucent backdrop.
    let scale = tf.sx;
    let stride = p.width() as usize;
    let x0 = ((t.x - 6.) * scale).floor().max(0.) as usize;
    let y0 = ((t.y - if original { 6. } else { 4. }) * scale)
        .floor()
        .max(0.) as usize;
    let x1 = (((t.x + t.w + 6.) * scale).ceil() as usize).min(stride);
    let y1 = (((t.y + t.h + 8.) * scale).ceil() as usize).min(p.height() as usize);
    let (coat, coat_alpha) = if original {
        if dark {
            (0x161a23, 0.16)
        } else {
            (0x191d25, 0.06)
        }
    } else {
        match (dark, circular) {
            (false, false) => (0x191d25, 0.46),
            (true, false) => (0x161a23, 0.49),
            (false, true) => (0x181517, 0.115),
            (true, true) => (0x151318, 0.15),
        }
    };
    let (shadow, shadow_alpha, inset, inset_alpha, top, side, bottom) = if original {
        // Both matched release backgrounds show essentially no exterior
        // shadow on neutral white; only the local colored/darker side gets
        // a one-pixel contact contour, now produced by the live GPU lens.
        // Retain the thin coat and tiny horizontal edge, no painted white
        // side ring or constant exterior dark halo.
        (
            0x17151d,
            0.0,
            0xfff7f1,
            0.008,
            (0xfcf7f4, 0.020),
            (0xf3f2f8, 0.003),
            (0xfaf1f0, 0.018),
        )
    } else if dark {
        (
            0x090818,
            38. / 255.,
            0xfff8f0,
            10. / 255.,
            (0xf6f2f1, 0.24),
            (0xe5e4f0, 0.16),
            (0xf5ecec, 0.18),
        )
    } else {
        (
            0x17151d,
            25. / 255.,
            0xfff7f1,
            12. / 255.,
            (0xfcf7f4, 0.26),
            (0xf3f2f8, 0.18),
            (0xfaf1f0, 0.20),
        )
    };
    let inner = Tile::new(t.x + 1., t.y + 1., t.w - 2., t.h - 2., t.r - 1.);
    let pseudo_radius = if circular {
        inner.r
    } else if t.r * 2. >= t.h {
        inner.h / 2.
    } else {
        t.r
    };
    let pseudo = Tile::new(inner.x, inner.y, inner.w, inner.h, pseudo_radius);
    let pixels = p.data_mut();
    for y in y0..y1 {
        for x in x0..x1 {
            let lx = (x as f32 + 0.5) / scale;
            let ly = (y as f32 + 0.5) / scale;
            let cov =
                |shape, dy| (0.5 - rectangle_distance(shape, lx, ly - dy) * scale).clamp(0., 1.);
            let outer = cov(t, 0.);
            let pad = cov(inner, 0.);
            let i = 4 * (y * stride + x);
            let px = &mut pixels[i..i + 4];
            if outer < 1. && shadow_alpha > 0. {
                // Legacy V41/dark retains its existing soft penumbra.
                // Native desktop instead uses the sampled GPU contact term.
                mix_over(
                    px,
                    rgb(shadow),
                    (1. - outer) * shadow_alpha * outer_shadow(t, lx, ly),
                );
            }
            if outer == 0. {
                continue;
            }
            let coat_depth = if original {
                (-rectangle_distance(t, lx, ly) / 1.2).clamp(0., 1.)
            } else {
                1.
            };
            mix_over(px, rgb(coat), coat_alpha * outer * coat_depth);
            // CSS radial pseudo-element sits within the tile padding box.
            let dx = (lx - inner.x - inner.w * 0.53) / (inner.w * 1.17);
            let dy = (ly - inner.y + inner.h * 0.28) / (inner.h * 1.40);
            let shine = (1. - dx.hypot(dy) / 0.74).clamp(0., 1.);
            mix_over(
                px,
                [255; 3],
                shine
                    * (0x44 as f32 / 255.)
                    * (if original { 0.025 } else { 0.10 })
                    * cov(pseudo, 0.),
            );
            mix_over(px, rgb(inset), inset_alpha * (pad - cov(inner, 1.)).max(0.));
            // All borders are 1 CSS px; the corner joins follow the equal-width
            // CSS border sides, not an opacity ramp down the whole rectangle.
            let sy = ly - t.y;
            let sx = lx - t.x;
            let side_distance = sx.min(t.w - sx);
            let (ink, a) = if side_distance <= sy.min(t.h - sy) {
                side
            } else if sy < t.h / 2. {
                top
            } else {
                bottom
            };
            mix_over(px, rgb(ink), a * (outer - pad).max(0.));
        }
    }
}

fn icon(
    pix: &mut Pixmap,
    kind: Icon,
    at: (f32, f32),
    size: f32,
    color: u32,
    alpha: u8,
    scale: u32,
) {
    let [r, g, b] = rgb(color);
    // Snap the logical origin; native 1× and 2× artwork share the same
    // position, aspect ratio, and single redacted color/opacity API.
    let bounds = Box2::at(
        (at.0 - size / 2.).round(),
        (at.1 - size / 2.).round(),
        size,
        size,
    );
    if !glyphs::draw(pix, kind, bounds, [r, g, b, alpha], scale) {
        draw_icon(pix, kind, bounds, [r, g, b, alpha], scale);
    }
}

/// A normal slider's original title has no numeric or transient debug
/// detail. Only real failure, unavailable or view-only state gets a label;
/// mute is represented by the confirmed mute glyph, not by the proposal.
fn slider_detail(data: ControlPopupData, kind: ControlKind) -> Option<&'static str> {
    if data.preview {
        return None;
    }
    if data.failed == Some(kind) {
        return Some("Не удалось");
    }
    if !data.available(kind) {
        return Some("Недоступно");
    }
    if !data.supports_write(kind) {
        return Some(if data.native_session { "Недоступно" } else { "Просмотр" });
    }
    None
}

fn clip_panel_chrome(pix: &mut Pixmap, bounds: Rect, scale: u32) {
    let stride = pix.width() as usize * 4;
    let left = (MARGIN * scale * 4) as usize;
    let right = ((MARGIN + bounds.width) * scale * 4) as usize;
    let top = (MARGIN * scale) as usize;
    let bottom = ((MARGIN + bounds.height) * scale) as usize;
    for (y, row) in pix.data_mut().chunks_exact_mut(stride).enumerate() {
        if y < top || y >= bottom {
            row.fill(0);
        } else {
            row[..left].fill(0);
            row[right..].fill(0);
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct ChromeKey {
    width: u32,
    height: u32,
    scale: u32,
    dark: bool,
    clip: bool,
}

/// One pre-rasterized coat, shared across dynamic readings/drag frames.
/// It does not contain host data, text, or actual captured backdrop pixels.
#[derive(Default)]
pub struct ControlChromeCache(Option<(ChromeKey, Pixmap)>);

impl ControlChromeCache {
    pub fn clear(&mut self) {
        self.0 = None;
    }

    fn coat(&mut self, bounds: Rect, scale: u32, dark: bool, clip: bool) -> Option<Pixmap> {
        let key = ChromeKey {
            width: bounds.width,
            height: bounds.height,
            scale,
            dark,
            clip,
        };
        if let Some((old, pix)) = &self.0
            && *old == key
        {
            return Some(pix.clone());
        }
        let mut pix = Pixmap::new(
            (bounds.width + 2 * MARGIN).checked_mul(scale)?,
            (bounds.height + 2 * MARGIN).checked_mul(scale)?,
        )?;
        let tf = Transform::from_scale(scale as f32, scale as f32);
        let tiles = tile_grid(bounds).map(|t| t.at(MARGIN as f32, MARGIN as f32));
        for (i, t) in tiles.into_iter().enumerate() {
            glass_tile(
                &mut pix,
                t,
                dark,
                (4..=7).contains(&i),
                original_desktop(bounds),
                tf,
            );
        }
        if clip {
            // V41 places compact/short chrome within the overflow slot.
            clip_panel_chrome(&mut pix, bounds, scale);
        }
        self.0 = Some((key, pix.clone()));
        Some(pix)
    }
}

// Layout text against the rounded silhouette at the line's entire vertical
// band, rather than just the widest middle of a pill. The small, independently
// rasterized line image is clipped even if a custom font has unusual ink
// overhangs. Its integer logical origin preserves native 1×/2× glyph placement.
#[derive(Clone, Copy)]
struct TextSlot {
    x: f32,
    baseline: f32,
    size: f32,
    weight: TextWeight,
    top: f32,
    bottom: f32,
    edge_pad: f32,
    right_limit: Option<f32>,
    align_right: bool,
}
impl TextSlot {
    fn new(
        x: f32,
        baseline: f32,
        size: f32,
        weight: TextWeight,
        band: (f32, f32),
        edge_pad: f32,
    ) -> Self {
        Self {
            x,
            baseline,
            size,
            weight,
            top: band.0,
            bottom: band.1,
            edge_pad,
            right_limit: None,
            align_right: false,
        }
    }
}
fn rounded_span(t: Tile, top: f32, bottom: f32, pad: f32) -> (f32, f32) {
    let dy = (t.y + t.r - top)
        .max(bottom - (t.y + t.h - t.r))
        .clamp(0., t.r);
    let inset = t.r - (t.r * t.r - dy * dy).max(0.).sqrt() + pad;
    (t.x + inset, t.x + t.w - inset)
}

/// Do not expose controls, line breaks, bidi overrides, or unbounded text
/// from a network name to the glyph renderer. Preserve ordinary visible
/// Unicode and interior spaces; cap the amount of font work per label.
fn clean_control_label(raw: &str) -> String {
    let mut chars=raw.chars().filter(|&ch|!ch.is_control()&&!matches!(
        ch,'\u{061c}'|'\u{180e}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'
    ));
    let mut result: String = chars.by_ref().take(64).collect();
    if chars.next().is_some() {
        result.push('…');
    }
    result.trim().to_owned()
}
fn fit_control_label(
    text: &Painter<'_>,
    value: &str,
    size: f32,
    weight: TextWeight,
    max: f32,
) -> String {
    if !max.is_finite() || max <= 0. {
        return String::new();
    }
    let mut value = clean_control_label(value);
    let measure = |s: &str| text.measure_weight(s, size, weight);
    if measure(&value) <= max {
        return value;
    }
    if measure("…") > max {
        return String::new();
    }
    // Remove an existing cap ellipsis before choosing the exact fitting
    // endpoint. In particular, do not append two ellipses or truncate UTF-8.
    if value.ends_with('…') {
        value.pop();
    }
    while !value.is_empty() {
        let candidate = format!("{}…", value.trim_end());
        if measure(&candidate) <= max {
            return candidate;
        }
        value.pop();
    }
    "…".into()
}
fn layout_control_line(
    text: &Painter<'_>,
    t: Tile,
    slot: TextSlot,
    raw: &str,
) -> Option<(String, Box2, f32)> {
    let top = slot.top.max(t.y + 2.).ceil();
    let bottom = slot.bottom.min(t.y + t.h - 2.).floor();
    if bottom <= top {
        return None;
    }
    let (left, right) = rounded_span(t, top, bottom, slot.edge_pad);
    let x0 = slot.x.max(left);
    let left = (x0 - 1.).max(left).ceil();
    let right = slot.right_limit.unwrap_or(right).min(right).floor();
    if right <= left + 2. {
        return None;
    }
    // Reserve a logical pixel before the clip edge, beyond the font's
    // advance width; actual anti-aliased ink remains clipped to the slot.
    let x = slot.x.max(left);
    let value = fit_control_label(text, raw, slot.size, slot.weight, right - x - 1.5);
    if value.is_empty() {
        return None;
    }
    let x = if slot.align_right {
        (right - 1. - text.measure_weight(&value, slot.size, slot.weight)).max(x)
    } else {
        x
    };
    Some((value, Box2::at(left, top, right - left, bottom - top), x))
}
fn paint_control_line(
    text: &mut Painter<'_>,
    fonts: &Fonts,
    scale: u32,
    t: Tile,
    slot: TextSlot,
    raw: &str,
) {
    let Some((value, clip, x)) = layout_control_line(text, t, slot, raw) else {
        return;
    };
    let Some(mut line) = Painter::new(clip.w as u32, clip.h as u32, scale, fonts) else {
        return;
    };
    line.text_weight(
        &value,
        x - clip.x,
        slot.baseline - clip.y,
        slot.size,
        slot.weight,
        rgb(0xffffff),
    );
    let line = line.finish();
    text.pixmap_mut().draw_pixmap(
        (clip.x * scale as f32).round() as i32,
        (clip.y * scale as f32).round() as i32,
        line.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
}

fn radio_token_label(t: Tile, original: bool, compact: bool) -> (f32, f32) {
    let token = t.x
        + if original {
            14.
        } else if compact {
            7.
        } else {
            9.
        };
    let label = t.x
        + if original {
            57.
        } else if compact {
            46.
        } else {
            52.
        };
    (token, label)
}
fn radio_status(
    data: ControlPopupData,
    kind: ControlKind,
    value: Option<bool>,
) -> (&'static str, Option<&'static str>) {
    if data.failed == Some(kind) {
        return ("Не удалось", None);
    }
    if data.pending == Some(kind) {
        return ("Применение…", None);
    }
    match value {
        Some(true) => ("Вкл.", (!data.supports_write(kind) && !data.native_session).then_some("Просмотр")),
        Some(false) => ("Выкл.", (!data.supports_write(kind) && !data.native_session).then_some("Просмотр")),
        None => ("Недоступно", None),
    }
}
fn radio_label_slots<'a>(
    t: Tile,
    original: bool,
    compact: bool,
    title: &'a str,
    detail: &'a str,
    extra: Option<&'a str>,
) -> Vec<(&'a str, TextSlot)> {
    let (_, x) = radio_token_label(t, original, compact);
    let cy = t.y + t.h / 2.;
    let size = if compact { 11.5 } else { 12.5 };
    let title_weight = TextWeight::SemiBold;
    let detail_weight = TextWeight::Medium;
    let edge = 8.;
    let nearby = title == "Обмен рядом";
    if nearby || extra.is_some() {
        // The original AirDrop tile uses three lines. Veyra's truthful
        // localized feature name is two words (not Apple's AirDrop brand).
        // On the short viewport tighten only the line spacing.
        let (b1, b2, b3) = if t.h <= 48. {
            (cy - 8., cy + 4., cy + 16.)
        } else {
            (cy - 10., cy + 3., cy + 16.)
        };
        let (first, second, third) = if nearby {
            (
                ("Обмен", size, title_weight),
                ("рядом", size, title_weight),
                (detail, 10.5, detail_weight),
            )
        } else {
            (
                (title, size, title_weight),
                (detail, 10.5, detail_weight),
                (extra.unwrap_or(""), 10.5, detail_weight),
            )
        };
        let (cut1, cut2) = (b1 + 3.5, b2 + 4.);
        let slot = |(raw, s, weight), baseline, top, bottom| {
            (
                raw,
                TextSlot::new(x, baseline, s, weight, (top, bottom), edge),
            )
        };
        vec![
            slot(first, b1, b1 - size - 1., cut1),
            slot(second, b2, cut1, cut2),
            slot(third, b3, cut2, b3 + 4.),
        ]
    } else {
        vec![
            (
                title,
                TextSlot::new(
                    x,
                    cy - 3.,
                    size,
                    title_weight,
                    (cy - 3. - size - 1., cy + 1.),
                    edge,
                ),
            ),
            (
                detail,
                TextSlot::new(x, cy + 12., 10.5, detail_weight, (cy + 1., cy + 16.), edge),
            ),
        ]
    }
}
fn media_label_slots(
    t: Tile,
    original: bool,
    small: bool,
    text: &Painter<'_>,
) -> Vec<(&'static str, TextSlot)> {
    let x = t.x + if original { 14. } else { 10. };
    let size = if small { 11.5 } else { 11.8 };
    let pad = if original { 14. } else { 10. };
    let weight = TextWeight::SemiBold;
    let b = if original { t.y + 84. } else { t.y + t.h - 44. };
    let one = TextSlot::new(x, b, size, weight, (b - size - 1., b + 4.), pad);
    // Preserve the original status, not an inaccurate claim about music.
    // Most original and compact tiles use two lines; the short layout
    // uses its concise semantically equivalent wording to avoid controls.
    let (a, b) = if original {
        (t.y + 76., t.y + 90.)
    } else {
        (t.y + t.h - 50., t.y + t.h - 37.)
    };
    let cut = a + 3.;
    let first = TextSlot::new(x, a, size, weight, (a - size - 1., cut), pad);
    let second = TextSlot::new(x, b, size, weight, (cut, b + 4.), pad);
    let fits = |raw, slot| {
        layout_control_line(text, t, slot, raw).is_some_and(|(fitted, _, _)| fitted == raw)
    };
    if t.h >= 117. && fits("Нет", first) && fits("воспроизведения", second) {
        vec![("Нет", first), ("воспроизведения", second)]
    } else {
        vec![("Нет медиа", one)]
    }
}

fn paint_control_labels(
    text: &mut Painter<'_>,
    fonts: &Fonts,
    scale: u32,
    bounds: Rect,
    bar_width: u32,
    data: ControlPopupData,
    wifi_name: Option<&str>,
) {
    let original = original_desktop(bounds);
    let compact = bounds.width <= 301 && bar_width <= 335;
    let margin = MARGIN as f32;
    let tiles = tile_grid(bounds).map(|t| t.at(margin, margin));
    let wifi_name = wifi_name.map(clean_control_label).filter(|v| !v.is_empty());
    let wifi = if data.preview {
        ("Astra Lab", None)
    } else if data.failed != Some(ControlKind::Wifi)
        && data.pending != Some(ControlKind::Wifi)
        && data.wifi == Some(true)
    {
        wifi_name
            .as_deref()
            .map(|n| (n, None))
            .unwrap_or_else(|| radio_status(data, ControlKind::Wifi, data.wifi))
    } else {
        radio_status(data, ControlKind::Wifi, data.wifi)
    };
    let bluetooth = if data.preview {
        ("Вкл.", None)
    } else {
        radio_status(data, ControlKind::Bluetooth, data.bluetooth)
    };
    let nearby = if data.preview {
        "Контакты"
    } else {
        "Недоступно"
    };
    for (i, (title, detail, extra)) in [
        ("Wi-Fi", wifi.0, wifi.1),
        ("Bluetooth", bluetooth.0, bluetooth.1),
        ("Обмен рядом", nearby, None),
    ]
    .into_iter()
    .enumerate()
    {
        for (raw, slot) in radio_label_slots(tiles[i], original, compact, title, detail, extra) {
            paint_control_line(text, fonts, scale, tiles[i], slot, raw);
        }
    }
    for (raw, slot) in media_label_slots(tiles[3], original, bar_width <= 335, text) {
        paint_control_line(text, fonts, scale, tiles[3], slot, raw);
    }
    let focus = tiles[8];
    let cy = focus.y + focus.h / 2.;
    paint_control_line(
        text,
        fonts,
        scale,
        focus,
        TextSlot::new(
            focus.x + if original { 57. } else { 50. },
            cy + 4.,
            12.5,
            TextWeight::SemiBold,
            (cy - 9., cy + 8.),
            8.,
        ),
        "Фокус",
    );
    for (i, (name, kind)) in [
        ("Дисплей", ControlKind::Brightness),
        ("Звук", ControlKind::Volume),
    ]
    .into_iter()
    .enumerate()
    {
        let t = tiles[9 + i];
        let baseline = if original {
            t.y + 23.
        } else {
            t.y + t.h / 2. - 8.5
        };
        let inset = if original { 16. } else { 13. };
        let band = (baseline - 13.5, baseline + 4.);
        let mid = t.x + t.w / 2.;
        let mut title = TextSlot::new(t.x + inset, baseline, 12.5, TextWeight::SemiBold, band, 8.);
        title.right_limit = Some(mid - 5.);
        paint_control_line(text, fonts, scale, t, title, name);
        if let Some(detail) = slider_detail(data, kind) {
            let mut slot =
                TextSlot::new(mid + 5., baseline, 10.5, TextWeight::Regular, band, inset);
            slot.align_right = true;
            paint_control_line(text, fonts, scale, t, slot, detail);
        }
    }
}

#[allow(clippy::too_many_arguments)] // Borrowed live SSID and cached chrome are intentionally separate.
pub fn render_control_popup(
    layout: &Layout,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    state: BarState<'_>,
    data: ControlPopupData,
    wifi_name: Option<&str>,
    chrome: &mut ControlChromeCache,
) -> Option<Layer> {
    let bounds = control_popup_bounds(layout, scale, fonts, state)?;
    let original = original_desktop(bounds);
    let (pw, ph) = (bounds.width + 2 * MARGIN, bounds.height + 2 * MARGIN);
    let margin = MARGIN as f32;
    let mut pixmap = chrome.coat(
        bounds,
        scale,
        dark,
        layout.bar().width <= 700 || layout.height <= 580,
    )?;
    let mut text = Painter::new(pw, ph, scale, fonts)?;
    let tf = Transform::from_scale(scale as f32, scale as f32);
    let pix = &mut pixmap;
    let tiles = tile_grid(bounds).map(|t| t.at(margin, margin));
    for (i, (symbol, enabled)) in [
        (Icon::Wifi, data.preview || data.wifi == Some(true)),
        (
            Icon::Bluetooth,
            data.preview || data.bluetooth == Some(true),
        ),
        (Icon::Nearby, data.preview),
    ]
    .into_iter()
    .enumerate()
    {
        let t = tiles[i];
        let center = t.y + t.h / 2.;
        let compact = bounds.width <= 301 && layout.bar().width <= 335;
        let (token, _) = radio_token_label(t, original, compact);
        tile_fill(
            pix,
            Tile::new(token, center - 18., 36., 36., 18.),
            0xfffdf9,
            if enabled { 255 } else { 88 },
            tf,
        );
        icon(
            pix,
            symbol,
            (token + 18., center),
            if original {
                match i {
                    0 => 20.,
                    1 => 22.,
                    _ => 22.,
                }
            } else {
                18.
            },
            if enabled { 0x136edd } else { 0xffffff },
            if enabled { 255 } else { 185 },
            scale,
        );
    }
    let media = tiles[3];
    if original {
        tile_fill(
            pix,
            Tile::new(media.x + 14., media.y + 14., 40., 40., 10.),
            0xffffff,
            34,
            tf,
        );
    } else {
        tile_fill(
            pix,
            Tile::new(media.x + 10., media.y + 11., 36., 36., 9.),
            0xffffff,
            34,
            tf,
        );
        icon(
            pix,
            Icon::MusicNote,
            (media.x + 28., media.y + 29.),
            21.,
            0xffffff,
            153,
            scale,
        );
    }
    for (i, symbol) in [Icon::Previous, Icon::Play, Icon::Next]
        .into_iter()
        .enumerate()
    {
        let x = media.x + 10. + (media.w - 20.) * (i as f32 + 0.5) / 3.;
        // Inline side SVGs pick up the compact line box's extra 3/8px.
        let y = media.y + media.h - if original { 28. } else { 21. }
            + if i != 1 && media.h == 117. { 0.375 } else { 0. };
        icon(
            pix,
            symbol,
            (x, y),
            if original {
                // Reference 2x outer pairs ≈45×26px, Play ≈35×39px.
                24.
            } else if i == 1 {
                20.5
            } else {
                18.5
            },
            0xffffff,
            if original {
                153
            } else if i == 1 {
                255
            } else {
                153
            },
            scale,
        );
    }
    for (i, symbol) in [
        Icon::Windows,
        Icon::Mirror,
        if original {
            Icon::Appearance
        } else if dark {
            Icon::Moon
        } else {
            Icon::Sun
        },
        if original {
            Icon::InputSource
        } else {
            Icon::Control
        },
    ]
    .into_iter()
    .enumerate()
    {
        icon(
            pix,
            symbol,
            tiles[i + 4].center(),
            if original {
                match i {
                    0 => 29.,
                    1 => 28.,
                    2 => 24.,
                    _ => 28.,
                }
            } else {
                23.
            },
            if i == 1 { 0xfffffa } else { 0xfaf7f3 },
            if i == 1 { 101 } else { 255 },
            scale,
        );
    }
    let f = tiles[8];
    let center = f.y + f.h * 0.5;
    let focus_token = f.x + if original { 14. } else { 7. };
    tile_fill(
        pix,
        Tile::new(focus_token, center - 18., 36., 36., 18.),
        0xffffff,
        34,
        tf,
    );
    icon(
        pix,
        Icon::Moon,
        (focus_token + 18., center),
        if original { 23. } else { 18. },
        0xffffff,
        255,
        scale,
    );
    for (i, (kind, current, preview, left_icon, right_icon)) in [
        (
            ControlKind::Brightness,
            data.brightness,
            0.72,
            Icon::SunLow,
            Icon::SunHigh,
        ),
        (
            ControlKind::Volume,
            data.volume,
            0.55,
            Icon::SpeakerLow,
            Icon::SpeakerHigh,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let t = tiles[9 + i];
        let (rail_x, rail, cy) = slider_geometry(t);
        let shown = data
            .adjusting
            .filter(|(k, _)| *k == kind)
            .map(|(_, value)| value)
            .or(current);
        let val = if data.preview {
            preview
        } else {
            f32::from(shown.unwrap_or(0)) / 100.
        };
        // Chromium snaps the painted 4px pseudo-element to device rows.
        // Keep the fractional center as-is for icons and the layout contract.
        let rail_y = ((cy - 2.) * scale as f32).round() / scale as f32;
        tile_fill(
            pix,
            Tile::new(rail_x, rail_y, rail, 4., 2.),
            0xf7f7fa,
            if dark { 32 } else { 37 },
            tf,
        );
        tile_fill(
            pix,
            Tile::new(rail_x, rail_y, rail * val, 4., 2.),
            0xfafafa,
            if data.preview || data.supports_write(kind) {
                255
            } else {
                155
            },
            tf,
        );
        let available = data.preview || current.is_some();
        let icon_alpha = if available { 255 } else { 115 };
        let right_icon =
            if kind == ControlKind::Volume && data.muted && current.is_some() && !data.preview {
                Icon::SpeakerMute
            } else {
                right_icon
            };
        icon(
            pix,
            left_icon,
            (t.x + if original { 23.5 } else { 20.5 }, cy),
            if original && kind == ControlKind::Volume {
                18.
            } else if original {
                14.
            } else {
                15.
            },
            0xfafafa,
            icon_alpha,
            scale,
        );
        icon(
            pix,
            right_icon,
            (t.x + t.w - if original { 23.5 } else { 22. }, cy),
            if original && kind == ControlKind::Volume {
                20.
            } else {
                18.
            },
            0xfafafa,
            icon_alpha,
            scale,
        );
        // Actual original macOS 27 main CC is thumb-less at rest and
        // shows a small white 18×14 pill on tile hover. An active drag
        // lease holds it even when the pointer leaves that tile.
        let adjusting = data.adjusting.is_some_and(|(target, _)| target == kind);
        let alpha = if adjusting {
            255
        } else if data.adjusting.is_some() {
            // The other slider has a captured gesture and is not interactive.
            0
        } else if data.preview || (data.supports_write(kind) && shown.is_some()) {
            data.slider_hover[i]
        } else {
            0
        };
        if alpha > 0 {
            let cx = rail_x + rail * val;
            for (extent, shadow) in [(2.5, 5_u8), (1.5, 10), (0.5, 15)] {
                let a = ((u16::from(shadow) * u16::from(alpha) + 127) / 255) as u8;
                tile_fill(
                    pix,
                    Tile::new(
                        cx - 9. - extent,
                        cy - 7. - extent + 0.7,
                        18. + 2. * extent,
                        14. + 2. * extent,
                        7. + extent,
                    ),
                    0x090a10,
                    a,
                    tf,
                );
            }
            tile_fill(
                pix,
                Tile::new(cx - 9., cy - 7., 18., 14., 7.),
                0xfafafa,
                alpha,
                tf,
            );
        }
    }
    paint_control_labels(
        &mut text,
        fonts,
        scale,
        bounds,
        layout.bar().width,
        data,
        wifi_name,
    );
    let mut letters = text.finish();
    for px in letters.data_mut().chunks_exact_mut(4) {
        // Painter's red is text coverage; restore premultiplied transparent edges.
        px[3] = px[0];
    }
    pix.draw_pixmap(
        0,
        0,
        letters.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    Some(Layer {
        pixmap,
        x: bounds.x - MARGIN as i32,
        y: bounds.y - MARGIN as i32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_bounds(width: u32, height: u32) -> Rect {
        Rect {
            x: 0,
            y: 0,
            width,
            height,
        }
    }
    #[test]
    fn localized_radio_and_media_labels_fit_without_truncation() {
        let fonts = Fonts::load().unwrap();
        for bounds in [
            text_bounds(293, 444),
            text_bounds(301, 371),
            text_bounds(302, 415),
        ] {
            for scale in [1, 2] {
                let painter = Painter::new(bounds.width, bounds.height, scale, &fonts).unwrap();
                let original = original_desktop(bounds);
                let tiles = tile_grid(bounds);
                let cases = [
                    ("Wi-Fi", "Имя сети", None),
                    ("Bluetooth", "Вкл.", Some("Просмотр")),
                    ("Обмен рядом", "Недоступно", None),
                ];
                for (i, (title, detail, extra)) in cases.into_iter().enumerate() {
                    for (raw, slot) in
                        radio_label_slots(tiles[i], original, false, title, detail, extra)
                    {
                        let (fitted, _, _) = layout_control_line(&painter, tiles[i], slot, raw)
                            .unwrap_or_else(|| {
                                panic!(
                                    "missing {raw} in {}x{} @{scale}x",
                                    bounds.width, bounds.height
                                )
                            });
                        assert_eq!(
                            fitted, raw,
                            "clipped static {raw} in {}x{} @{scale}x",
                            bounds.width, bounds.height
                        );
                    }
                }
                let words: Vec<_> = media_label_slots(tiles[3], original, false, &painter)
                    .iter()
                    .map(|(s, _)| *s)
                    .collect();
                assert_eq!(
                    words,
                    ["Нет", "воспроизведения"],
                    "media {}x{} @{scale}x",
                    bounds.width,
                    bounds.height
                );
            }
        }
    }
    #[test]
    fn line_raster_preserves_every_bundled_glyph_inside_its_clip() {
        let fonts = Fonts::load().unwrap();
        for bounds in [
            text_bounds(293, 444),
            text_bounds(301, 371),
            text_bounds(302, 415),
            text_bounds(236, 330),
        ] {
            for scale in [1, 2] {
                let original = original_desktop(bounds);
                let small = bounds.width < 280;
                let tiles = tile_grid(bounds);
                let mut lines = Vec::new();
                for (i, (title, detail, extra)) in [
                    ("Wi-Fi", "ЙЁ Длинная сеть с символами и пробелами", None),
                    ("Bluetooth", "Вкл.", Some("Просмотр")),
                    ("Обмен рядом", "Недоступно", None),
                ]
                .into_iter()
                .enumerate()
                {
                    lines.extend(
                        radio_label_slots(tiles[i], original, small, title, detail, extra)
                            .into_iter()
                            .map(|(raw, slot)| (tiles[i], raw, slot)),
                    );
                }
                let reference = Painter::new(bounds.width, bounds.height, scale, &fonts).unwrap();
                lines.extend(
                    media_label_slots(tiles[3], original, small, &reference)
                        .into_iter()
                        .map(|(raw, slot)| (tiles[3], raw, slot)),
                );
                for (tile, raw, slot) in lines {
                    let Some((fitted, clip, x)) = layout_control_line(&reference, tile, slot, raw)
                    else {
                        continue;
                    };
                    let mut expected =
                        Painter::new(bounds.width, bounds.height, scale, &fonts).unwrap();
                    expected.text_weight(
                        &fitted,
                        x,
                        slot.baseline,
                        slot.size,
                        slot.weight,
                        rgb(0xffffff),
                    );
                    let expected = expected.finish();
                    let mut drawn =
                        Painter::new(bounds.width, bounds.height, scale, &fonts).unwrap();
                    paint_control_line(&mut drawn, &fonts, scale, tile, slot, raw);
                    let drawn = drawn.finish();
                    // Compare every native pixel without logging giant buffers.
                    let different = expected
                        .data()
                        .chunks_exact(4)
                        .zip(drawn.data().chunks_exact(4))
                        .filter(|(a, b)| a != b)
                        .count();
                    assert_eq!(
                        different,
                        0,
                        "ink unexpectedly clipped for {fitted} clip {:?}, scale {scale}, {}x{}",
                        (clip.x, clip.y, clip.w, clip.h),
                        bounds.width,
                        bounds.height
                    );
                }
            }
        }
    }
    #[test]
    fn actual_label_ink_never_escapes_tile_or_overlaps_icon_at_both_native_scales() {
        let fonts = Fonts::load().unwrap();
        let long = format!(
            "\u{202e}{}\n\u{2067}\t",
            "Очень длинное название сети ЙЁ ".repeat(100)
        );
        assert!(clean_control_label(&long).chars().count() <= 65);
        assert!(!clean_control_label(&long).chars().any(char::is_control));
        assert!(!clean_control_label(&long).contains('\u{202e}'));
        let data = ControlPopupData {
            wifi: Some(true),
            bluetooth: Some(true),
            brightness: Some(60),
            volume: Some(40),
            ..Default::default()
        };
        for (bounds, bar_width) in [
            (text_bounds(293, 444), 1000),
            (text_bounds(301, 371), 390),
            (text_bounds(302, 415), 1000),
            (text_bounds(301, 330), 390),
            (text_bounds(236, 330), 256),
        ] {
            for scale in [1, 2] {
                let mut p = Painter::new(
                    bounds.width + 2 * MARGIN,
                    bounds.height + 2 * MARGIN,
                    scale,
                    &fonts,
                )
                .unwrap();
                paint_control_labels(&mut p, &fonts, scale, bounds, bar_width, data, Some(&long));
                let ink = p.finish();
                let tiles = tile_grid(bounds).map(|t| t.at(MARGIN as f32, MARGIN as f32));
                let original = original_desktop(bounds);
                let compact = bounds.width <= 301 && bar_width <= 335;
                let mut count = 0usize;
                for y in 0..ink.height() {
                    for x in 0..ink.width() {
                        if ink.pixel(x, y).unwrap().red() == 0 {
                            continue;
                        }
                        count += 1;
                        let lx = (x as f32 + 0.5) / scale as f32;
                        let ly = (y as f32 + 0.5) / scale as f32;
                        let i = tiles
                            .iter()
                            .position(|&tile| rectangle_distance(tile, lx, ly) <= -1.)
                            .unwrap_or_else(|| {
                                panic!(
                                    "escaped ink {lx},{ly} at {}x{} @{scale}x",
                                    bounds.width, bounds.height
                                )
                            });
                        match i {
                            0..=2 => {
                                let (token, _) = radio_token_label(tiles[i], original, compact);
                                assert!(lx >= token + 36. + 1., "radio ink on icon");
                            }
                            3 => {
                                let t = tiles[i];
                                let artwork_bottom = t.y + if original { 54. } else { 47. };
                                let buttons_top = t.y + t.h - if original { 38. } else { 29.5 };
                                assert!(
                                    ly >= artwork_bottom && ly < buttons_top,
                                    "media ink on artwork/buttons {lx},{ly}"
                                );
                            }
                            8 => assert!(
                                lx >= tiles[i].x + if original { 50. } else { 43. },
                                "focus ink on icon"
                            ),
                            9 | 10 => assert!(
                                ly < slider_geometry(tiles[i]).2 - 4.,
                                "slider text on rail"
                            ),
                            _ => panic!("text drawn on utility tile"),
                        }
                    }
                }
                assert!(
                    count > 250 * scale as usize * scale as usize,
                    "no native text"
                );
            }
        }
    }
    #[test]
    fn original_desktop_cc_geometry_and_hits_match_release_frame() {
        let bounds = Rect {
            x: 693,
            y: 33,
            width: 293,
            height: 444,
        };
        let t = control_popup_tiles(bounds);
        let g = |v: ControlGlassTile| (v.x, v.y, v.width, v.height, v.radius);
        assert_eq!(t.len(), 11);
        assert_eq!(g(t[0]), (693., 33., 142., 64., 32.));
        assert_eq!(g(t[3]), (846., 33., 140., 140., 30.));
        assert_eq!(g(t[1]), (693., 109., 142., 64., 32.));
        assert_eq!(g(t[2]), (693., 185., 142., 64., 32.));
        assert_eq!(g(t[4]), (846., 185., 64., 64., 32.));
        assert_eq!(g(t[5]), (922., 185., 64., 64., 32.));
        assert_eq!(g(t[6]), (693., 261., 64., 64., 32.));
        assert_eq!(g(t[7]), (769., 261., 64., 64., 32.));
        assert_eq!(g(t[8]), (846., 261., 140., 64., 32.));
        assert_eq!(g(t[9]), (693., 337., 293., 64., 24.));
        assert_eq!(g(t[10]), (693., 413., 293., 64., 24.));
        for (kind, center) in [(ControlKind::Brightness, 379.), (ControlKind::Volume, 455.)] {
            let tile = tile_grid(bounds)[kind.tile()];
            let (x, w, y) = slider_geometry(tile);
            assert_eq!((x, w, y + 33.), (37., 217.5, center));
            assert_eq!(
                control_popup_hit(bounds, 730., f64::from(center)),
                Some(kind)
            );
            assert_eq!(control_slider_value(bounds, kind, 730.), Some(0));
            assert_eq!(control_slider_value(bounds, kind, 947.5), Some(100));
            assert_eq!(
                control_popup_slider_hover(bounds, 743., f64::from(center - 26.)),
                Some(kind)
            );
            assert_eq!(
                control_popup_hit(bounds, 743., f64::from(center - 26.)),
                None
            );
        }
        assert!(
            t.iter().all(|v| v.x >= 693.
                && v.y >= 33.
                && v.x + v.width <= 986.
                && v.y + v.height <= 477.)
        );
    }
    #[test]
    fn normal_cc_slider_details_are_silent_failure_precedes_pending() {
        let mut data = ControlPopupData {
            volume: Some(55),
            brightness: Some(72),
            write_mask: ControlKind::Volume.bit() | ControlKind::Brightness.bit(),
            ..Default::default()
        };
        for kind in [ControlKind::Volume, ControlKind::Brightness] {
            assert_eq!(slider_detail(data, kind), None);
        }
        data.adjusting = Some((ControlKind::Volume, 75));
        data.pending = Some(ControlKind::Volume);
        data.busy = true;
        assert_eq!(slider_detail(data, ControlKind::Volume), None);
        data.failed = Some(ControlKind::Volume);
        assert_eq!(slider_detail(data, ControlKind::Volume), Some("Не удалось"));
        data.failed = None;
        data.pending = None;
        data.adjusting = None;
        data.busy = false;
        data.muted = true;
        assert_eq!(slider_detail(data, ControlKind::Volume), None);
        data.write_mask = ControlKind::Brightness.bit();
        assert_eq!(slider_detail(data, ControlKind::Volume), Some("Просмотр"));
        data.native_session = true;
        assert_eq!(slider_detail(data, ControlKind::Volume), Some("Недоступно"));
        assert!(!data.can_write(ControlKind::Volume));
        assert_eq!(slider_detail(data, ControlKind::Brightness), None);
        assert_eq!(radio_status(data, ControlKind::Wifi, Some(true)), ("Вкл.", None));
        data.volume = None;
        assert_eq!(slider_detail(data, ControlKind::Volume), Some("Недоступно"));
    }

    #[test]
    fn per_kind_broker_capabilities_never_make_radios_writable() {
        let mut data = ControlPopupData {
            wifi: Some(true),
            bluetooth: Some(false),
            brightness: Some(72),
            volume: Some(55),
            write_mask: ControlKind::Brightness.bit() | ControlKind::Volume.bit(),
            ..ControlPopupData::default()
        };
        assert!(data.can_write(ControlKind::Volume));
        assert!(data.can_write(ControlKind::Brightness));
        assert!(!data.can_write(ControlKind::Wifi));
        assert!(!data.can_write(ControlKind::Bluetooth));
        data.busy = true;
        assert!(!data.can_write(ControlKind::Volume));
        assert!(data.supports_write(ControlKind::Volume));
        data.busy = false;
        data.pending = Some(ControlKind::Brightness);
        assert!(!data.can_write(ControlKind::Volume));
        data.pending = None;
        data.volume = None;
        assert!(!data.can_write(ControlKind::Volume));
    }

    #[test]
    fn mac27_hover_covers_tile_title_without_enlarging_write_hit() {
        let bounds = Rect {
            x: 687,
            y: 33,
            width: 302,
            height: 415,
        };
        let tile = control_popup_tiles(bounds)[9];
        let point = (f64::from(tile.x + tile.width / 2.), f64::from(tile.y + 12.));
        assert_eq!(
            control_popup_slider_hover(bounds, point.0, point.1),
            Some(ControlKind::Brightness)
        );
        assert_eq!(control_popup_hit(bounds, point.0, point.1), None);
        let tile = control_popup_tiles(bounds)[10];
        assert_eq!(
            control_popup_slider_hover(
                bounds,
                f64::from(tile.x + tile.width / 2.),
                f64::from(tile.y + 12.)
            ),
            Some(ControlKind::Volume)
        );
        let r = tile_grid(bounds)[10];
        let (x, len, _) = slider_geometry(r);
        assert_eq!(
            control_slider_value(
                bounds,
                ControlKind::Volume,
                f64::from(bounds.x) + f64::from(x)
            ),
            Some(0)
        );
        assert_eq!(
            control_slider_value(
                bounds,
                ControlKind::Volume,
                f64::from(bounds.x) + f64::from(x + len)
            ),
            Some(100)
        );
    }
    #[test]
    fn original_desktop_thin_coats_keep_v41_compact_material() {
        let t = Tile::new(8., 8., 140., 63., 31.5);
        for scale in [1_u32, 2] {
            let mut current = Pixmap::new(156 * scale, 79 * scale).unwrap();
            let mut legacy = current.clone();
            let tf = Transform::from_scale(scale as f32, scale as f32);
            glass_tile(&mut current, t, false, false, true, tf);
            glass_tile(&mut legacy, t, false, false, false, tf);
            let c = current.pixel(70 * scale, 40 * scale).unwrap();
            let old = legacy.pixel(70 * scale, 40 * scale).unwrap();
            assert!(c.alpha() < 25 && old.alpha() > 105);
            // Native light has no fixed outer halo even adjacent to the
            // SDF edge: any colored side contact is sampled by the GPU.
            assert_eq!(current.pixel(70 * scale, 3 * scale).unwrap().alpha(), 0);
            assert_eq!(current.pixel(70 * scale, 7 * scale).unwrap().alpha(), 0);

            let mut dark = Pixmap::new(156 * scale, 79 * scale).unwrap();
            let mut dark_legacy = dark.clone();
            glass_tile(&mut dark, t, true, false, true, tf);
            glass_tile(&mut dark_legacy, t, true, false, false, tf);
            // Dark desktop now uses the fitted GPU material instead of
            // the opaque V41 coat. Compact still has the previous coat.
            assert!(dark.pixel(70 * scale, 40 * scale).unwrap().alpha() < 60);
            assert!(dark_legacy.pixel(70 * scale, 40 * scale).unwrap().alpha() > 105);
            assert_eq!(dark.pixel(70 * scale, 7 * scale).unwrap().alpha(), 0);
        }
    }
    #[test]
    fn v41_chrome_keeps_directional_border_and_exterior_shadow() {
        for dark in [false, true] {
            let tile = Tile::new(12., 12., 60., 60., 12.);
            let mut p = Pixmap::new(84, 84).unwrap();
            glass_tile(&mut p, tile, dark, false, false, Transform::identity());
            let alpha = |x, y| p.pixel(x, y).unwrap().alpha();
            assert_eq!(alpha(12, 12), 0);
            assert!(alpha(42, 12) > alpha(12, 42)); // CSS top border is brighter than side.
            assert!(alpha(42, 13) > alpha(42, 42)); // Thin inset highlight, no solid halo.
            assert!(alpha(42, 72) > alpha(42, 11)); // Drop shadow offset, only on the outside.
            assert_eq!(alpha(42, 81), 0);
        }
    }

    #[test]
    fn compact_chrome_respects_css_overflow_edges_at_both_scales() {
        let bounds = Rect {
            x: 78,
            y: 33,
            width: 301,
            height: 371,
        };
        for scale in [1, 2] {
            let mut pix = Pixmap::new(
                (bounds.width + 2 * MARGIN) * scale,
                (bounds.height + 2 * MARGIN) * scale,
            )
            .unwrap();
            pix.fill(Color::WHITE);
            clip_panel_chrome(&mut pix, bounds, scale);
            let alpha = |x, y| pix.pixel(x, y).unwrap().alpha();
            assert_eq!(alpha(MARGIN * scale - 1, MARGIN * scale), 0);
            assert_eq!(alpha(MARGIN * scale, MARGIN * scale - 1), 0);
            assert_eq!(alpha(MARGIN * scale, MARGIN * scale), 255);
            assert_eq!(alpha((MARGIN + bounds.width) * scale, MARGIN * scale), 0);
            assert_eq!(alpha(MARGIN * scale, (MARGIN + bounds.height) * scale), 0);
        }
    }

    #[test]
    fn v41_grid_has_transparent_gaps_and_stable_geometry() {
        let bounds = Rect {
            x: 687,
            y: 33,
            width: 302,
            height: 415,
        };
        let tiles = control_popup_tiles(bounds);
        assert_eq!(tiles.len(), 11);
        let geometry = |t: ControlGlassTile| (t.x, t.y, t.width, t.height, t.radius);
        assert_eq!(geometry(tiles[0]), (687., 33., 146.5, 60., 30.));
        assert_eq!(geometry(tiles[3]), (842.5, 33., 146.5, 129., 26.));
        assert_eq!(geometry(tiles[4]), (846.875, 171., 60., 60., 30.));
        assert_eq!(geometry(tiles[9]), (687., 309., 302., 65., 22.));
        assert_eq!(geometry(tiles[10]), (687., 383., 302., 65., 22.));
        assert!(
            tiles.iter().all(|t| !(t.x <= 836.
                && 836. < t.x + t.width
                && t.y <= 85.
                && 85. < t.y + t.height))
        );
        let compact = control_popup_tiles(Rect {
            x: 78,
            y: 33,
            width: 301,
            height: 371,
        });
        assert_eq!(geometry(compact[0]), (79., 34., 138.5, 55., 27.5));
        assert_eq!(geometry(compact[9]), (79., 282., 284., 57., 22.));
    }
}
