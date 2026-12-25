//! Shared CPU-drawn Wayland app chrome. This crate does not own sockets, input,
//! surface buffers, app content or persistence.
mod external_chrome;
pub use external_chrome::{
    EXTERNAL_HEADER_HEIGHT, ExternalHeaderControls, ExternalHeaderLayout, ExternalHeaderState,
    render_external_titlebar,
};
pub mod battery_history;
pub mod colloid_icons;
pub mod controls;
pub mod dock_preferences;
pub mod input_sources;
pub mod installer_art;
pub mod external_app_icons;
pub mod file_art;
pub mod files_menu_ipc;
pub mod display_ipc;
pub mod icons;
pub mod local_app_icons;
pub use icons::{Icon, draw_icon, draw_icon_stretched};
pub mod native_lifecycle;
pub mod network_ipc;
pub mod notification_prefs;
pub mod system_control_ipc;
pub mod theme;
mod window_lights;
pub use window_lights::{WindowLightState, green_window_control_center};

use fontdue::{Font, FontSettings, Metrics};
use std::{
    collections::HashMap,
    fs,
    sync::{Arc, Mutex, OnceLock},
};
pub use tiny_skia::Pixmap;
use tiny_skia::{Color, FillRule, Mask, Paint, PathBuilder, Rect, Transform};

#[derive(Copy, Clone)]
pub struct Box2 {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl Box2 {
    pub fn at(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn contains(self, point: (f64, f64)) -> bool {
        let (x, y) = (point.0 as f32, point.1 as f32);
        self.x <= x && x < self.x + self.w && self.y <= y && y < self.y + self.h
    }
    pub fn inset(self, a: f32) -> Self {
        Self::at(self.x + a, self.y + a, self.w - a * 2., self.h - a * 2.)
    }
}
#[derive(Clone)]
pub struct Fonts {
    normal: Arc<Font>,
    medium: Arc<Font>,
    semibold: Arc<Font>,
    glyphs: Arc<Mutex<GlyphCache>>,
}

// Cache only deterministic, uncolored coverage masks, not text strings or
// rendered surfaces. Every font set owns its cache, including custom fonts.
// Bound both entry count (including spaces) and bitmap bytes.
const GLYPH_LIMIT: usize = 1024;
const GLYPH_BYTES: usize = 4 * 1024 * 1024;
type GlyphKey = (TextWeight, u32, char);
type Glyph = (Metrics, Vec<u8>);

#[derive(Default)]
struct GlyphCache {
    entries: HashMap<GlyphKey, Glyph>,
    bytes: usize,
}
impl GlyphCache {
    fn get<'a>(&'a mut self, key: GlyphKey, font: &Font, scratch: &'a mut Option<Glyph>) -> &'a Glyph {
        if !self.entries.contains_key(&key) {
            let glyph = font.rasterize(key.2, f32::from_bits(key.1));
            let len = glyph.1.len();
            if len > GLYPH_BYTES {
                return scratch.insert(glyph);
            }
            if self.entries.len() >= GLYPH_LIMIT || self.bytes + len > GLYPH_BYTES {
                self.entries.clear();
                self.bytes = 0;
            }
            self.bytes += len;
            self.entries.insert(key, glyph);
        }
        &self.entries[&key]
    }
}
const INTER_REGULAR: &[u8] = include_bytes!("../assets/inter/Inter-Regular.ttf");
static PACKAGED_REGULAR: OnceLock<Result<Arc<Font>, &'static str>> = OnceLock::new();
static PACKAGED_MEDIUM: OnceLock<Result<Arc<Font>, &'static str>> = OnceLock::new();
static PACKAGED_SEMIBOLD: OnceLock<Result<Arc<Font>, &'static str>> = OnceLock::new();
const INTER_MEDIUM: &[u8] = include_bytes!("../assets/inter/Inter-Medium.ttf");
const INTER_SEMIBOLD: &[u8] = include_bytes!("../assets/inter/Inter-SemiBold.ttf");

impl Fonts {
    pub fn load() -> Result<Self, Box<dyn std::error::Error>> {
        let custom =
            std::env::var_os("VEYRA_UI_FONT").or_else(|| std::env::var_os("VEYRA_SETTINGS_FONT"));
        if let Some(path) = custom {
            return Self::custom(&path);
        }
        Self::bundled()
    }

    fn custom(path: &std::ffi::OsStr) -> Result<Self, Box<dyn std::error::Error>> {
        // A custom file is still re-read on each load; just share that parse
        // among the three weights, exactly as the old deep clones did.
        let font = Arc::new(Font::from_bytes(fs::read(path)?, FontSettings::default())?);
        Ok(Self {
            normal: Arc::clone(&font),
            medium: Arc::clone(&font),
            semibold: font,
            glyphs: Default::default(),
        })
    }

    /// Font metrics in pixel units, with no throwaway raster surface.
    pub fn text_width(&self, text: &str, size: f32, weight: TextWeight) -> f32 {
        text_width(weight.face(self), text, size)
    }

    fn bundled_medium() -> Result<&'static Arc<Font>, &'static str> {
        PACKAGED_MEDIUM
            .get_or_init(|| Font::from_bytes(INTER_MEDIUM, FontSettings::default()).map(Arc::new))
            .as_ref()
            .map_err(|&error| error)
    }

    fn bundled_regular() -> Result<&'static Arc<Font>, &'static str> {
        PACKAGED_REGULAR
            .get_or_init(|| Font::from_bytes(INTER_REGULAR, FontSettings::default()).map(Arc::new))
            .as_ref()
            .map_err(|&error| error)
    }

    /// Logical Inter metrics for responsive geometry shared by scratch-free
    /// hit testing and rendering. The renderer still honors local font overrides.
    pub fn bundled_regular_width(text: &str, size: f32) -> f32 {
        Self::bundled_regular().map_or(0., |font| text_width(font, text, size))
    }

    fn bundled_semibold() -> Result<&'static Arc<Font>, &'static str> {
        PACKAGED_SEMIBOLD
            .get_or_init(|| Font::from_bytes(INTER_SEMIBOLD, FontSettings::default()).map(Arc::new))
            .as_ref()
            .map_err(|&error| error)
    }

    /// Logical semibold width for chrome whose hit geometry must keep the
    /// same title wrapping as the bundled-font draw path.
    pub fn bundled_semibold_width(text: &str, size: f32) -> f32 {
        Self::bundled_semibold().map_or(0., |font| text_width(font, text, size))
    }

    fn bundled() -> Result<Self, Box<dyn std::error::Error>> {
        Ok(Self {
            normal: Arc::clone(Self::bundled_regular()?),
            medium: Arc::clone(Self::bundled_medium()?),
            semibold: Arc::clone(Self::bundled_semibold()?),
            glyphs: Default::default(),
        })
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum TextWeight {
    Regular,
    Medium,
    SemiBold,
}

impl TextWeight {
    fn from_bold(bold: bool) -> Self {
        if bold { Self::SemiBold } else { Self::Regular }
    }

    fn face(self, fonts: &Fonts) -> &Font {
        match self {
            Self::Regular => &fonts.normal,
            Self::Medium => &fonts.medium,
            Self::SemiBold => &fonts.semibold,
        }
    }
}

/// Copy tiny-skia premultiplied RGBA to native-endian Wayland ARGB8888.
/// Keep alpha and all color values exact; no unpremultiplication or unsafe SIMD.
pub fn copy_argb8888(dst: &mut [u8], src: &[u8]) {
    // SCTK rounds a slot up for alignment; do not touch trailing padding.
    assert!(dst.len() >= src.len());
    assert_eq!(src.len() % 4, 0);
    for (out, pixel) in dst[..src.len()].chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        #[cfg(target_endian = "little")]
        out.copy_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        #[cfg(target_endian = "big")]
        out.copy_from_slice(&[pixel[3], pixel[0], pixel[1], pixel[2]]);
    }
}

pub type Ink = [u8; 3];
pub const fn rgb(x: u32) -> Ink {
    [(x >> 16) as u8, (x >> 8) as u8, x as u8]
}
fn text_width(font: &Font, text: &str, size: f32) -> f32 {
    let mut previous = None;
    let mut width = 0.;
    for ch in text.chars() {
        if let Some(p) = previous {
            width += font.horizontal_kern(p, ch, size).unwrap_or(0.);
        }
        width += font.metrics(ch, size).advance_width;
        previous = Some(ch);
    }
    width
}

pub struct Painter<'a> {
    image: Pixmap,
    scale: f32,
    fonts: &'a Fonts,
}
const WINDOW_CORNER_RADIUS: f32 = 14.;
const WINDOW_TITLE_SIZE: f32 = 14.;
const WINDOW_TITLE_BASELINE: f32 = 33.;
const WINDOW_FRAME_INSET: f32 = 0.5;

fn round_path(rect: Box2, r: f32) -> Option<tiny_skia::Path> {
    let Box2 { x, y, w, h } = rect;
    if w <= 0. || h <= 0. {
        return None;
    }
    let r = r.min(w / 2.).min(h / 2.).max(0.);
    if r == 0. {
        return Some(PathBuilder::from_rect(Rect::from_xywh(x, y, w, h)?));
    }
    let mut p = PathBuilder::new();
    p.move_to(x + r, y);
    p.line_to(x + w - r, y);
    p.quad_to(x + w, y, x + w, y + r);
    p.line_to(x + w, y + h - r);
    p.quad_to(x + w, y + h, x + w - r, y + h);
    p.line_to(x + r, y + h);
    p.quad_to(x, y + h, x, y + h - r);
    p.line_to(x, y + r);
    p.quad_to(x, y, x + r, y);
    p.close();
    p.finish()
}
impl<'a> Painter<'a> {
    pub fn new(w: u32, h: u32, scale: u32, fonts: &'a Fonts) -> Option<Self> {
        let (width, height) = (w.checked_mul(scale)?, h.checked_mul(scale)?);
        Some(Self {
            image: Pixmap::new(width, height)?,
            scale: scale as f32,
            fonts,
        })
    }
    pub fn fill(&mut self, b: Box2, r: f32, color: Ink) {
        let Some(path) = round_path(b, r) else { return };
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(color[0], color[1], color[2], 255));
        self.image.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::from_scale(self.scale, self.scale),
            None,
        );
    }
    pub fn text(&mut self, s: &str, x: f32, baseline: f32, size: f32, bold: bool, c: Ink) {
        self.text_weight(s, x, baseline, size, TextWeight::from_bold(bold), c);
    }

    pub fn text_weight(
        &mut self,
        s: &str,
        x: f32,
        baseline: f32,
        size: f32,
        weight: TextWeight,
        c: Ink,
    ) {
        self.raster_text(s, (x, baseline), size, weight, c, false);
    }

    /// Source-over antialiasing for glass coatings that have translucent pixels.
    /// The ordinary opaque widget text path retains its existing rasterization.
    pub fn text_over(
        &mut self,
        s: &str,
        origin: (f32, f32),
        size: f32,
        weight: TextWeight,
        c: Ink,
    ) {
        self.raster_text(s, origin, size, weight, c, true);
    }

    fn raster_text(
        &mut self,
        s: &str,
        (x, baseline): (f32, f32),
        size: f32,
        weight: TextWeight,
        c: Ink,
        preserve_alpha: bool,
    ) {
        let font = weight.face(self.fonts);
        let scale = self.scale;
        let width = self.image.width() as i32;
        let height = self.image.height() as i32;
        let data = self.image.data_mut();
        let mut px = x * scale;
        let base = (baseline * scale).round() as i32;
        let size = size * scale;
        let mut prev = None;
        let mut glyphs = self.fonts.glyphs.lock().unwrap_or_else(|e| e.into_inner());
        for ch in s.chars() {
            if let Some(p) = prev {
                px += font.horizontal_kern(p, ch, size).unwrap_or(0.);
            }
            let mut scratch = None;
            let (m, bitmap) = glyphs.get((weight, size.to_bits(), ch), font, &mut scratch);
            let ox = px.round() as i32 + m.xmin;
            let oy = base - m.ymin - m.height as i32;
            for row in 0..m.height {
                let y = oy + row as i32;
                if !(0..height).contains(&y) {
                    continue;
                }
                for col in 0..m.width {
                    let x = ox + col as i32;
                    if !(0..width).contains(&x) {
                        continue;
                    }
                    let alpha = bitmap[row * m.width + col] as u32;
                    if alpha == 0 {
                        continue;
                    }
                    let i = ((y * width + x) * 4) as usize;
                    for k in 0..3 {
                        data[i + k] = ((c[k] as u32 * alpha
                            + data[i + k] as u32 * (255 - alpha)
                            + 127)
                            / 255) as u8;
                    }
                    data[i + 3] = if preserve_alpha {
                        (alpha + (u32::from(data[i + 3]) * (255 - alpha) + 127) / 255) as u8
                    } else {
                        255
                    };
                }
            }
            px += m.advance_width;
            prev = Some(ch);
        }
    }
    pub fn measure(&self, s: &str, size: f32, bold: bool) -> f32 {
        self.measure_weight(s, size, TextWeight::from_bold(bold))
    }

    pub fn measure_weight(&self, s: &str, size: f32, weight: TextWeight) -> f32 {
        text_width(weight.face(self.fonts), s, size * self.scale) / self.scale
    }

    /// Character wrapping with the same physical-pixel advances and kerning
    /// (and floating-point addition order) as measure(), without remeasuring
    /// each growing prefix. Explicit newlines and overwide single glyphs stay.
    pub fn wrap_chars(&self, text: &str, size: f32, max_width: f32) -> Vec<String> {
        let font = TextWeight::Regular.face(self.fonts);
        let size = size * self.scale;
        let mut lines = vec![String::new()];
        let mut width = 0.;
        let mut previous = None;
        for ch in text.chars() {
            if ch == '\n' {
                lines.push(String::new());
                width = 0.;
                previous = None;
                continue;
            }
            let advance = font.metrics(ch, size).advance_width;
            let mut next = width;
            if let Some(p) = previous {
                next += font.horizontal_kern(p, ch, size).unwrap_or(0.);
            }
            next += advance;
            let line = lines.last_mut().expect("initial line");
            if !line.is_empty() && next / self.scale > max_width {
                lines.push(ch.to_string());
                width = advance;
            } else {
                line.push(ch);
                width = next;
            }
            previous = Some(ch);
        }
        lines
    }

    pub fn center(&mut self, s: &str, x: f32, y: f32, size: f32, bold: bool, c: Ink) {
        self.text(s, x - self.measure(s, size, bold) / 2., y, size, bold, c);
    }

    /// Access premultiplied pixels for in-place effects before painting controls.
    pub fn pixmap_mut(&mut self) -> &mut Pixmap {
        &mut self.image
    }

    pub fn finish(self) -> Pixmap {
        self.image
    }

    pub fn finish_window(mut self) -> Option<Pixmap> {
        let (w, h) = (
            self.image.width() as f32 / self.scale,
            self.image.height() as f32 / self.scale,
        );
        let outline = round_path(
            Box2::at(
                WINDOW_FRAME_INSET,
                WINDOW_FRAME_INSET,
                w - 2. * WINDOW_FRAME_INSET,
                h - 2. * WINDOW_FRAME_INSET,
            ),
            WINDOW_CORNER_RADIUS,
        )?;
        let mut mask = Mask::new(self.image.width(), self.image.height())?;
        mask.fill_path(
            &outline,
            FillRule::Winding,
            true,
            Transform::from_scale(self.scale, self.scale),
        );
        self.image.apply_mask(&mask);
        Some(self.image)
    }

    pub fn window_chrome(&mut self, palette: ChromePalette, rail_width: f32) {
        self.window_chrome_at_height(palette, rail_width, HEADER_HEIGHT);
    }

    fn window_chrome_at_height(&mut self, palette: ChromePalette, rail_width: f32, height: f32) {
        let (w, h) = (
            self.image.width() as f32 / self.scale,
            self.image.height() as f32 / self.scale,
        );
        self.fill(Box2::at(0., 0., w, h), 0., palette.surface);
        self.fill(Box2::at(0., 0., w, height), 0., palette.toolbar);
        self.fill(Box2::at(0., height - 1., w, 1.), 0., palette.edge);
        if rail_width >= 1. {
            let rail_width = rail_width.min(w);
            self.fill(Box2::at(0., 0., rail_width, h), 0., palette.rail);
            self.fill(Box2::at(rail_width - 1., 0., 1., h), 0., palette.rail_edge);
        }
    }

    pub fn window_title(&mut self, title: &str, x: f32, palette: ChromePalette) {
        self.text(
            title,
            x,
            WINDOW_TITLE_BASELINE,
            WINDOW_TITLE_SIZE,
            true,
            palette.ink,
        );
    }
}
pub const fn theme_color(dark: bool, light: u32, dark_hex: u32) -> Ink {
    rgb(if dark { dark_hex } else { light })
}

/// Shared titlebar geometry. App-specific controls may claim their own regions first.
pub const HEADER_HEIGHT: f32 = 53.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChromeHit {
    Close,
    Minimize,
    Maximize,
    Drag,
}

impl ChromeHit {
    const LIGHTS: [Self; 3] = [Self::Close, Self::Minimize, Self::Maximize];
}

pub fn chrome_hit(p: (f64, f64)) -> Option<ChromeHit> {
    if p.0 < 0. || !(0. ..HEADER_HEIGHT as f64).contains(&p.1) {
        return None;
    }
    for (i, hit) in ChromeHit::LIGHTS.into_iter().enumerate() {
        if window_lights::hit_bounds(i, window_lights::CENTER_Y).contains(p) {
            return Some(hit);
        }
    }
    Some(ChromeHit::Drag)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChromePalette {
    pub surface: Ink,
    pub toolbar: Ink,
    pub edge: Ink,
    pub rail: Ink,
    pub rail_edge: Ink,
    pub ink: Ink,
    pub muted: Ink,
    pub card: Ink,
    pub rule: Ink,
    pub selection: Ink,
    pub accent: Ink,
}

impl ChromePalette {
    pub const fn new(dark: bool) -> Self {
        Self {
            surface: theme_color(dark, 0xfafafa, 0x1d1d21),
            toolbar: theme_color(dark, 0xfdfdfd, 0x292a2e),
            edge: theme_color(dark, 0xe4e4e7, 0x3a3b42),
            rail: theme_color(dark, 0xefeff0, 0x28292d),
            rail_edge: theme_color(dark, 0xdedee0, 0x37383c),
            ink: theme_color(dark, 0x1d2026, 0xf0f0f2),
            muted: theme_color(dark, 0x646672, 0xb7b8c0),
            card: theme_color(dark, 0xffffff, 0x2c2d31),
            rule: theme_color(dark, 0xe3e3e6, 0x3a3b41),
            selection: theme_color(dark, 0xd9dade, 0x3f4248),
            accent: rgb(0x2679ec),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_glyphs_are_exact_and_bounded() {
        let fonts = Fonts::bundled().unwrap();
        let mut cache = GlyphCache::default();
        let mut scratch = None;
        for weight in [TextWeight::Regular, TextWeight::Medium, TextWeight::SemiBold] {
            for size in [11.0_f32, 14.0, 22.0, 28.0, 28.25] {
                for ch in "AaVёЇ漢🙂 ".chars() {
                    let expected = weight.face(&fonts).rasterize(ch, size);
                    for _ in 0..2 {
                        let actual = cache.get((weight, size.to_bits(), ch), weight.face(&fonts), &mut scratch);
                        assert_eq!(expected.0.advance_width.to_bits(), actual.0.advance_width.to_bits());
                        assert_eq!((expected.0.xmin, expected.0.ymin, expected.0.width, expected.0.height),
                                   (actual.0.xmin, actual.0.ymin, actual.0.width, actual.0.height));
                        assert_eq!(expected.1, actual.1);
                    }
                }
            }
        }
        for n in 0..(GLYPH_LIMIT * 2) {
            let size = 10. + n as f32 / 2048.;
            cache.get((TextWeight::Regular, size.to_bits(), 'W'), &fonts.normal, &mut scratch);
            assert!(cache.bytes <= GLYPH_BYTES && cache.entries.len() <= GLYPH_LIMIT);
        }
    }

    #[test]
    fn incremental_wrap_matches_old_prefix_measure_exactly() {
        let fonts = Fonts::bundled().unwrap();
        for scale in [1, 2] {
            let p = Painter::new(200, 40, scale, &fonts).unwrap();
            for width in [1., 12.5, 42.0, 100., 200.] {
                for text in ["", "WWWWW", " AVA To To. ЙоЇї ёя 🙂", "\n\nhello\n", "Тест\nПривет! AVA To Tя"] {
                    let mut expected = vec![String::new()];
                    for ch in text.chars() {
                        if ch == '\n' { expected.push(String::new()); continue; }
                        let line = expected.last_mut().unwrap();
                        let mut next = line.clone();
                        next.push(ch);
                        if !line.is_empty() && p.measure(&next, 14., false) > width {
                            expected.push(ch.to_string());
                        } else { *line = next; }
                    }
                    assert_eq!(p.wrap_chars(text, 14., width), expected);
                }
            }
        }
    }

    #[test]
    fn argb_copy_matches_original_endian_conversion_including_alpha() {
        let src: Vec<u8> = (0..4096).map(|n| ((n * 73 + n / 17) % 256) as u8).collect();
        let mut actual = vec![0; src.len()];
        copy_argb8888(&mut actual, &src);
        let expected: Vec<u8> = src.chunks_exact(4).flat_map(|p|
            u32::from_be_bytes([p[3], p[0], p[1], p[2]]).to_ne_bytes()).collect();
        assert_eq!(actual, expected);
        let mut padded = vec![0xAC; src.len()+48];
        copy_argb8888(&mut padded, &src);
        assert_eq!(&padded[..src.len()], expected.as_slice());
        assert!(padded[src.len()..].iter().all(|&b| b == 0xAC));
    }

    #[test]
    fn bundled_inter_has_three_real_weights_and_russian_glyphs() {
        let fonts = Fonts::bundled().unwrap();
        for c in "ЁёЙйЖжЩщЪъАя0%…—".chars() {
            assert!(fonts.normal.has_glyph(c), "regular lacks {c}");
            assert!(fonts.medium.has_glyph(c), "medium lacks {c}");
            assert!(fonts.semibold.has_glyph(c), "semibold lacks {c}");
        }
        for scale in [1, 2] {
            let ink = |weight| {
                let mut p = Painter::new(160, 28, scale, &fonts).unwrap();
                p.text_weight("Энергия · 100%", 4., 20., 13., weight, rgb(0xffffff));
                p.finish().data().iter().map(|&x| u64::from(x)).sum::<u64>()
            };
            let regular = ink(TextWeight::Regular);
            let medium = ink(TextWeight::Medium);
            let semibold = ink(TextWeight::SemiBold);
            assert!(regular > 0 && regular < medium && medium < semibold);
        }
    }

    fn sample_text(fonts: &Fonts, scale: u32, dark: bool) -> Pixmap {
        let mut p = Painter::new(144, 78, scale, fonts).unwrap();
        let color = if dark { rgb(0xe8eaef) } else { rgb(0x22232a) };
        for (i, weight) in [
            TextWeight::Regular,
            TextWeight::Medium,
            TextWeight::SemiBold,
        ]
        .iter()
        .enumerate()
        {
            p.text_over(
                "Настройки · Wi-Fi",
                (3.25, 18. + 24. * i as f32),
                13.,
                *weight,
                color,
            );
        }
        p.finish()
    }

    #[test]
    fn repeated_bundled_loads_share_all_faces_and_keep_exact_pixels() {
        let a = Fonts::bundled().unwrap();
        let b = Fonts::bundled().unwrap();
        assert!(Arc::ptr_eq(&a.normal, &b.normal));
        assert!(Arc::ptr_eq(&a.medium, &b.medium));
        assert!(Arc::ptr_eq(&a.semibold, &b.semibold));
        let parse = |bytes| Arc::new(Font::from_bytes(bytes, FontSettings::default()).unwrap());
        let old = Fonts {
            normal: parse(INTER_REGULAR),
            medium: parse(INTER_MEDIUM),
            semibold: parse(INTER_SEMIBOLD),
            glyphs: Default::default(),
        };
        for scale in [1, 2] {
            for dark in [false, true] {
                assert_eq!(
                    sample_text(&a, scale, dark).data(),
                    sample_text(&old, scale, dark).data()
                );
            }
        }
    }

    #[test]
    #[ignore = "isolated warm bundled-font CPU benchmark; does not set a host font"]
    fn bench_warm_bundled_font_cpu() {
        use std::{hint::black_box, time::Instant};
        black_box(Fonts::bundled().unwrap());
        let mut times: [Vec<u128>; 2] = Default::default();
        for round in 0..7 {
            for parity in 0..2 {
                let mode = (round + parity) % 2;
                let count = if mode == 0 { 3 } else { 20_000 };
                let start = Instant::now();
                for _ in 0..count {
                    if mode == 0 {
                        // Previous bundled path: only the Medium parse was repeated.
                        black_box((
                            Arc::clone(Fonts::bundled_regular().unwrap()),
                            Font::from_bytes(black_box(INTER_MEDIUM), FontSettings::default())
                                .unwrap(),
                            Arc::clone(Fonts::bundled_semibold().unwrap()),
                        ));
                    } else {
                        black_box(Fonts::bundled().unwrap());
                    }
                }
                times[mode].push(start.elapsed().as_nanos() / count);
            }
        }
        for t in &mut times {
            t.sort_unstable();
        }
        eprintln!(
            "Warm bundled Inter median ns/load: old={} new={} (7 alternating batches; 3 vs 20000 loads/batch)",
            times[0][3], times[1][3]
        );
    }

    #[test]
    fn custom_font_reloads_file_but_shares_one_parse_within_each_load() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("override.ttf");
        fs::write(&path, INTER_REGULAR).unwrap();
        let regular = Fonts::custom(path.as_os_str()).unwrap();
        assert!(
            Arc::ptr_eq(&regular.normal, &regular.medium)
                && Arc::ptr_eq(&regular.normal, &regular.semibold)
        );
        fs::write(&path, INTER_SEMIBOLD).unwrap();
        let heavier = Fonts::custom(path.as_os_str()).unwrap();
        assert!(!Arc::ptr_eq(&regular.normal, &heavier.normal));
        assert_ne!(
            sample_text(&regular, 1, false).data(),
            sample_text(&heavier, 1, false).data()
        );
        fs::write(&path, b"not a font").unwrap();
        assert!(Fonts::custom(path.as_os_str()).is_err());
    }

    #[test]
    fn glass_text_keeps_antialias_pixels_translucent_and_premultiplied() {
        let fonts = Fonts::bundled().unwrap();
        for scale in [1, 2] {
            let mut painter = Painter::new(144, 28, scale, &fonts).unwrap();
            for pixel in painter.pixmap_mut().data_mut().chunks_exact_mut(4) {
                pixel.copy_from_slice(&[204, 205, 207, 212]);
            }
            painter.text_over(
                "Размер и позиция",
                (16., 23.),
                11.,
                TextWeight::Regular,
                rgb(0x747a7d),
            );
            let image = painter.finish();
            let pixels = || image.data().chunks_exact(4);
            assert!(
                pixels().any(|p| p[3] > 212 && p[3] < 253),
                "lost partial glyph alpha at {scale}x"
            );
            assert!(pixels().any(|p| p[3] == 212), "untouched material changed");
            assert!(
                pixels().all(|p| p[0].max(p[1]).max(p[2]) <= p[3]),
                "invalid premultiplied text"
            );
        }
    }

    #[test]
    fn header_controls_keep_independent_hits() {
        assert_eq!(chrome_hit((19., 26.)), Some(ChromeHit::Close));
        assert_eq!(chrome_hit((39., 26.)), Some(ChromeHit::Minimize));
        assert_eq!(chrome_hit((59., 26.)), Some(ChromeHit::Maximize));
        assert_eq!(chrome_hit((90., 26.)), Some(ChromeHit::Drag));
        assert_eq!(chrome_hit((90., 53.)), None);
        assert_eq!(chrome_hit((-1., 26.)), None);
    }

    #[test]
    fn shared_palette_keeps_original_settings_chrome() {
        let light = ChromePalette::new(false);
        let dark = ChromePalette::new(true);
        assert_eq!(light.surface, rgb(0xfafafa));
        assert_eq!(dark.surface, rgb(0x1d1d21));
        assert_eq!(dark.rail, rgb(0x28292d));
        assert_eq!(light.accent, dark.accent);
    }
}
