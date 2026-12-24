//! Shared original monochrome SVG artwork, drawn natively with Tiny-Skia.
//! SVG masters are compile-time included, loaded into a bounded immutable
//! geometry cache once. No filesystem reads, external SVG engines, network,
//! per-frame SVG parsing, font glyph dependency or resolution substitution.
//! Generic fit preserves source aspect; stretched mode is only for already
//! accepted non-uniform reference artwork such as the legacy Wi-Fi badge.
use crate::{Box2, Painter, Pixmap};
use std::sync::OnceLock;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, PixmapPaint, Stroke, Transform,
};

macro_rules! icons {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
        #[repr(usize)]
        pub enum Icon { $($variant),+ }
        impl Icon {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];
            pub const fn name(self)->&'static str {
                match self {$(Self::$variant=>$name),+}
            }
            pub const fn svg_source(self)->&'static str {
                match self {$(Self::$variant=>include_str!(concat!("../assets/icons/",$name,".svg"))),+}
            }
        }
    }
}
icons!(
    Wifi => "wifi",
    WifiOff => "wifi-off",
    WifiLow => "wifi-low",
    WifiMedium => "wifi-medium",
    Bluetooth => "bluetooth",
    Battery => "battery",
    BatteryFilled => "battery-filled",
    BatteryCharging => "battery-charging",
    SpeakerLow => "speaker-low",
    SpeakerHigh => "speaker-high",
    SpeakerMute => "speaker-mute",
    Microphone => "microphone",
    MicrophoneMute => "microphone-mute",
    SunLow => "sun-low",
    SunHigh => "sun-high",
    Sun => "sun",
    Moon => "moon",
    Nearby => "nearby",
    MusicNote => "music-note",
    Play => "play",
    Pause => "pause",
    Previous => "previous",
    Next => "next",
    Windows => "windows",
    Mirror => "mirror",
    Display => "display",
    AirPlay => "airplay",
    Keyboard => "keyboard",
    InputSource => "input-source",
    Control => "control",
    Gear => "gear",
    Appearance => "appearance",
    Bell => "bell",
    BellBadge => "bell-badge",
    Search => "search",
    ChevronLeft => "chevron-left",
    ChevronRight => "chevron-right",
    ChevronUp => "chevron-up",
    ChevronDown => "chevron-down",
    Lock => "lock",
    Check => "check",
    Plus => "plus",
    Close => "close",
    Info => "info",
    Warning => "warning",
    Power => "power",
    User => "user",
    // Settings category art only; shared status/Control Center glyphs
    // remain unchanged and their discriminants are not reordered.
    SettingsDesktopDock => "settings-desktop-dock",
    SettingsBattery => "settings-battery",
    SettingsGear => "settings-gear",
    SettingsKeyboard => "settings-keyboard",
    SettingsSun => "settings-sun",
    SettingsBell => "settings-bell",
);

struct Layer {
    path: Path,
    fill: bool,
    rule: FillRule,
    stroke: Option<Stroke>,
    opacity: f32,
}
struct Geometry {
    width: f32,
    height: f32,
    layers: Vec<Layer>,
}
static GEOMETRY: OnceLock<Vec<Option<Geometry>>> = OnceLock::new();

fn geometry(icon: Icon) -> Option<&'static Geometry> {
    GEOMETRY
        .get_or_init(|| Icon::ALL.iter().map(|i| parse(i.svg_source())).collect())
        .get(icon as usize)?
        .as_ref()
}

// This intentionally narrow parser only supports the self-owned, trusted,
// small static SVG master format. It does not parse arbitrary user input,
// stylesheets, external references, transforms or images. Asset validation
// tests cover every included file and reject unsupported path commands.
fn attr<'a>(mut tag: &'a str, key: &str) -> Option<&'a str> {
    tag = tag.trim_start().split_once(char::is_whitespace)?.1;
    loop {
        tag = tag.trim_start();
        let (name, tail) = tag.split_once('=')?;
        let value = tail.trim_start().strip_prefix('"')?;
        let (value, rest) = value.split_once('"')?;
        if name.trim() == key {
            return Some(value);
        }
        tag = rest;
    }
}
fn number(token: &str) -> Option<f32> {
    let n = token.parse::<f32>().ok()?;
    (n.is_finite() && n.abs() <= 128.).then_some(n)
}
fn val(tag: &str, key: &str) -> Option<f32> {
    number(attr(tag, key)?)
}
fn path_data(data: &str) -> Option<Path> {
    let mut words = data.split_ascii_whitespace();
    let mut p = PathBuilder::new();
    let mut count = 0usize;
    while let Some(command) = words.next() {
        count += 1;
        if count > 512 {
            return None;
        }
        let mut next = || number(words.next()?);
        match command {
            "M" => p.move_to(next()?, next()?),
            "L" => p.line_to(next()?, next()?),
            "Q" => p.quad_to(next()?, next()?, next()?, next()?),
            "C" => p.cubic_to(next()?, next()?, next()?, next()?, next()?, next()?),
            "Z" => p.close(),
            // In this exact asset subset, all coordinates are absolute and
            // every command explicit, avoiding complex implicit SVG syntax.
            _ => return None,
        }
    }
    p.finish()
}
fn rounded_rect(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Option<Path> {
    if w <= 0. || h <= 0. || radius < 0. {
        return None;
    }
    let r = radius.min(w / 2.).min(h / 2.);
    let k = r * 0.552_284_8;
    let right = x + w;
    let bottom = y + h;
    let mut p = PathBuilder::new();
    p.move_to(x + r, y);
    p.line_to(right - r, y);
    p.cubic_to(right - r + k, y, right, y + r - k, right, y + r);
    p.line_to(right, bottom - r);
    p.cubic_to(
        right,
        bottom - r + k,
        right - r + k,
        bottom,
        right - r,
        bottom,
    );
    p.line_to(x + r, bottom);
    p.cubic_to(x + r - k, bottom, x, bottom - r + k, x, bottom - r);
    p.line_to(x, y + r);
    p.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    p.close();
    p.finish()
}
fn parse(source: &str) -> Option<Geometry> {
    if source.len() > 24_576 {
        return None;
    }
    if !source.starts_with("<svg ") {
        return None;
    }
    // attr expects the leading element name.
    let root = &source[..source.find('>')?];
    let view = attr(root, "viewBox")?
        .split_ascii_whitespace()
        .map(number)
        .collect::<Option<Vec<_>>>()?;
    let [0., 0., width, height] = view.as_slice() else {
        return None;
    };
    if *width <= 0. || *height <= 0. {
        return None;
    }
    let root_fill = attr(root, "fill").unwrap_or("currentColor");
    let mut layers = Vec::new();
    for part in source.split('<').skip(2) {
        let tag = part.split_once('>')?.0.trim();
        let name = tag.split_ascii_whitespace().next()?;
        let path = match name {
            "path" => path_data(attr(tag, "d")?)?,
            "circle" => {
                let mut p = PathBuilder::new();
                let r = val(tag, "r")?;
                if r <= 0. {
                    return None;
                }
                p.push_circle(val(tag, "cx")?, val(tag, "cy")?, r);
                p.finish()?
            }
            "rect" => rounded_rect(
                val(tag, "x")?,
                val(tag, "y")?,
                val(tag, "width")?,
                val(tag, "height")?,
                val(tag, "rx").unwrap_or(0.),
            )?,
            "/svg" | "title" | "/title" => continue,
            n if n.starts_with("!--") => continue,
            _ => return None,
        };
        let fill = attr(tag, "fill").unwrap_or(root_fill) != "none";
        let stroke = if attr(tag, "stroke-width").is_some() {
            let width = val(tag, "stroke-width")?;
            if !(0.1..=8.).contains(&width) {
                return None;
            }
            Some(Stroke {
                width,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            })
        } else {
            None
        };
        let opacity = val(tag, "opacity").unwrap_or(1.);
        if !(0. ..=1.).contains(&opacity) || (!fill && stroke.is_none()) || layers.len() >= 32 {
            return None;
        }
        layers.push(Layer {
            path,
            fill,
            rule: if attr(tag, "fill-rule") == Some("evenodd") {
                FillRule::EvenOdd
            } else {
                FillRule::Winding
            },
            stroke,
            opacity,
        });
    }
    (!layers.is_empty()).then_some(Geometry {
        width: *width,
        height: *height,
        layers,
    })
}

fn draw_layers(pix: &mut Pixmap, g: &Geometry, color: [u8; 3], tf: Transform) {
    let [r, g_channel, b] = color;
    for layer in &g.layers {
        let mut paint = Paint {
            anti_alias: true,
            ..Default::default()
        };
        paint.set_color(Color::from_rgba8(
            r,
            g_channel,
            b,
            (255. * layer.opacity).round() as u8,
        ));
        if layer.fill {
            pix.fill_path(&layer.path, &paint, layer.rule, tf, None);
        }
        if let Some(stroke) = &layer.stroke {
            pix.stroke_path(&layer.path, &paint, stroke, tf, None);
        }
    }
}

fn draw(pix: &mut Pixmap, icon: Icon, rect: Box2, rgba: [u8; 4], scale: u32, stretch: bool) {
    let [r, g, b, alpha] = rgba;
    if alpha == 0
        || scale == 0
        || scale > 8
        || ![rect.x, rect.y, rect.w, rect.h]
            .iter()
            .all(|v| v.is_finite())
        || rect.w <= 0.
        || rect.h <= 0.
    {
        return;
    }
    let Some(geometry) = geometry(icon) else {
        return;
    };
    let (sx, sy) = (rect.w / geometry.width, rect.h / geometry.height);
    let (sx, sy) = if stretch {
        (sx, sy)
    } else {
        let s = sx.min(sy);
        (s, s)
    };
    let scale = scale as f32;
    let (x, y) = (
        (rect.x + (rect.w - geometry.width * sx) / 2.) * scale,
        (rect.y + (rect.h - geometry.height * sy) / 2.) * scale,
    );
    let (sx, sy) = (sx * scale, sy * scale);
    let width = geometry.width * sx;
    let height = geometry.height * sy;
    // Clip early, cap temporary icon group bounds. Nothing allocates a
    // desktop/window-sized scratch surface for a tiny toolbar glyph.
    if width > 1024.
        || height > 1024.
        || x + width < 0.
        || y + height < 0.
        || x > pix.width() as f32
        || y > pix.height() as f32
    {
        return;
    }
    if alpha == 255 {
        draw_layers(
            pix,
            geometry,
            [r, g, b],
            Transform::from_row(sx, 0., 0., sy, x, y),
        );
        return;
    }
    // An overall transparent ink scales the whole assembled icon, not
    // each overlapping stroke independently: corners never grow darker
    // and a half-transparent icon never exceeds its requested opacity.
    let left = x.floor() as i32 - 2;
    let top = y.floor() as i32 - 2;
    let w = (x + width).ceil() as i32 - left + 2;
    let h = (y + height).ceil() as i32 - top + 2;
    let Some(mut scratch) = Pixmap::new(w as u32, h as u32) else {
        return;
    };
    draw_layers(
        &mut scratch,
        geometry,
        [r, g, b],
        Transform::from_row(sx, 0., 0., sy, x - left as f32, y - top as f32),
    );
    pix.draw_pixmap(
        left,
        top,
        scratch.as_ref(),
        &PixmapPaint {
            opacity: f32::from(alpha) / 255.,
            ..Default::default()
        },
        Transform::identity(),
        None,
    );
}

/// Paint an original SVG glyph into a logical rectangle, preserving its
/// aspect ratio and rendering directly at the requested buffer scale.
pub fn draw_icon(pix: &mut Pixmap, icon: Icon, rect: Box2, rgba: [u8; 4], scale: u32) {
    draw(pix, icon, rect, rgba, scale, false);
}

/// Preserve pre-existing explicitly measured non-uniform geometry only.
/// Prefer `draw_icon` for new icons.
pub fn draw_icon_stretched(pix: &mut Pixmap, icon: Icon, rect: Box2, rgba: [u8; 4], scale: u32) {
    draw(pix, icon, rect, rgba, scale, true);
}

impl Painter<'_> {
    pub fn icon(&mut self, icon: Icon, rect: Box2, rgba: [u8; 4]) {
        draw_icon(&mut self.image, icon, rect, rgba, self.scale as u32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_asset_parses_once_into_bounded_native_geometry() {
        assert_eq!(Icon::ALL.len(), 53);
        for &icon in Icon::ALL {
            let g = geometry(icon).unwrap_or_else(|| panic!("invalid SVG master {}", icon.name()));
            assert!(g.width <= 24. && g.height <= 24. && g.layers.len() <= 32);
            assert!(std::ptr::eq(g, geometry(icon).unwrap()));
        }
    }

    #[test]
    fn native_icon_at_one_and_two_x_is_antialiased_tinted_and_bounded() {
        for &icon in Icon::ALL {
            for scale in [1, 2] {
                for (size, alpha) in [(13., 255), (20., 128), (24., 255)] {
                    let mut pix = Pixmap::new(40 * scale, 40 * scale).unwrap();
                    draw_icon(
                        &mut pix,
                        icon,
                        Box2::at(8., 8., size, size),
                        [65, 129, 219, alpha],
                        scale,
                    );
                    let mut covered = 0;
                    let mut partial = 0;
                    for y in 0..pix.height() {
                        for x in 0..pix.width() {
                            let pixel = pix.pixel(x, y).unwrap();
                            let a = pixel.alpha();
                            if a == 0 {
                                continue;
                            }
                            covered += 1;
                            partial += usize::from(a < alpha);
                            assert!(a <= alpha.saturating_add(1), "{} alpha {a}", icon.name());
                            assert!(
                                pixel.red() <= pixel.green() && pixel.green() <= pixel.blue(),
                                "{} wrong tint",
                                icon.name()
                            );
                            assert!(
                                x >= 7 * scale
                                    && y >= 7 * scale
                                    && x <= (9. + size) as u32 * scale
                                    && y <= (9. + size) as u32 * scale,
                                "{} escaped slot",
                                icon.name()
                            );
                        }
                    }
                    assert!(
                        covered > 6 * scale * scale,
                        "{} empty {}",
                        icon.name(),
                        scale
                    );
                    assert!(partial > 0, "{} no antialiasing", icon.name());
                }
            }
        }
    }

    #[test]
    fn wifi_strength_uses_neutral_same_shape_with_distinct_actual_opacity() {
        let mut out = Vec::new();
        for icon in [Icon::WifiLow, Icon::WifiMedium, Icon::Wifi] {
            let mut pix = Pixmap::new(36, 28).unwrap();
            draw_icon_stretched(
                &mut pix,
                icon,
                Box2::at(0., 0., 18., 14.),
                [255, 255, 255, 255],
                2,
            );
            out.push(
                pix.pixels()
                    .iter()
                    .map(|p| u64::from(p.alpha()))
                    .sum::<u64>(),
            );
        }
        assert!(out[0] < out[1] && out[1] < out[2]);
    }

    #[test]
    fn invalid_layout_never_allocates_or_draws() {
        let mut p = Pixmap::new(16, 16).unwrap();
        for rect in [
            Box2::at(f32::NAN, 0., 12., 12.),
            Box2::at(0., 0., -1., 4.),
            Box2::at(0., 0., 100_000., 100_000.),
        ] {
            draw_icon(&mut p, Icon::Wifi, rect, [255, 255, 255, 128], 2);
        }
        draw_icon(
            &mut p,
            Icon::Wifi,
            Box2::at(0., 0., 12., 12.),
            [255, 255, 255, 0],
            1,
        );
        assert!(p.pixels().iter().all(|p| p.alpha() == 0));
    }

    /// Artifact path is explicitly supplied by isolated QA; no output during
    /// ordinary tests or runtime. Native scale, never upscaled pixels.
    #[test]
    #[ignore = "explicit isolated native glyph sheet capture"]
    fn render_native_glyph_sheets() {
        let out = std::path::PathBuf::from(
            std::env::var_os("VEYRA_ICON_SHEET_DIR").expect("isolated sheet directory"),
        );
        let cols = 8usize;
        let rows = Icon::ALL.len().div_ceil(cols);
        for scale in [1, 2] {
            for dark in [false, true] {
                let mut p = Pixmap::new(8 * 58 * scale, rows as u32 * 54 * scale).unwrap();
                let bg = if dark { [35, 35, 38] } else { [245, 245, 247] };
                let ink = if dark {
                    [240, 240, 244, 255]
                } else {
                    [40, 40, 44, 255]
                };
                p.fill(Color::from_rgba8(bg[0], bg[1], bg[2], 255));
                for (idx, &icon) in Icon::ALL.iter().enumerate() {
                    let x = (idx % cols) as f32 * 58.;
                    let y = (idx / cols) as f32 * 54.;
                    draw_icon(
                        &mut p,
                        icon,
                        Box2::at(x + 16., y + 3., 26., 26.),
                        ink,
                        scale,
                    );
                    draw_icon(
                        &mut p,
                        icon,
                        Box2::at(x + 8., y + 34., 13., 13.),
                        ink,
                        scale,
                    );
                    draw_icon(
                        &mut p,
                        icon,
                        Box2::at(x + 31., y + 32., 17., 17.),
                        [ink[0], ink[1], ink[2], 140],
                        scale,
                    );
                }
                p.save_png(out.join(format!(
                    "veyra-glyphs-{}-{scale}x.png",
                    if dark { "dark" } else { "light" }
                )))
                .unwrap();
                let fonts = crate::Fonts::bundled().unwrap();
                let mut labeled = Painter::new(832, rows as u32 * 70, scale, &fonts).unwrap();
                labeled.fill(Box2::at(0., 0., 832., rows as f32 * 70.), 0., bg);
                for (idx, &icon) in Icon::ALL.iter().enumerate() {
                    let x = (idx % cols) as f32 * 104.;
                    let y = (idx / cols) as f32 * 70.;
                    labeled.icon(icon, Box2::at(x + 39., y + 3., 26., 26.), ink);
                    labeled.icon(icon, Box2::at(x + 30., y + 34., 13., 13.), ink);
                    labeled.icon(
                        icon,
                        Box2::at(x + 58., y + 32., 17., 17.),
                        [ink[0], ink[1], ink[2], 140],
                    );
                    let text_color = if dark {
                        [182, 183, 190]
                    } else {
                        [99, 100, 106]
                    };
                    let size = 9.5;
                    let text_width = labeled.measure(icon.name(), size, false);
                    labeled.text(
                        icon.name(),
                        x + (104. - text_width) / 2.,
                        y + 62.,
                        size,
                        false,
                        text_color,
                    );
                }
                labeled
                    .finish()
                    .save_png(out.join(format!(
                        "veyra-glyphs-labeled-{}-{scale}x.png",
                        if dark { "dark" } else { "light" }
                    )))
                    .unwrap();
            }
        }
    }
}
