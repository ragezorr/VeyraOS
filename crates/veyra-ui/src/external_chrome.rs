//! Compositor-owned titlebar for a negotiated server-decorated Wayland window.
//! Drawing and hit testing share the same capability mask and use the native
//! traffic-light artwork in a shorter header. No app content is sampled or painted.
use super::{
    Box2, ChromeHit, ChromePalette, Fonts, Painter, Pixmap, WINDOW_CORNER_RADIUS,
    WINDOW_FRAME_INSET, WINDOW_TITLE_BASELINE, WINDOW_TITLE_SIZE, WindowLightState, round_path,
    window_lights,
};
use tiny_skia::{FillRule, Mask, Transform};

pub const EXTERNAL_HEADER_HEIGHT: u32 = 30;
const CENTER_Y: f32 = EXTERNAL_HEADER_HEIGHT as f32 / 2.;
const TITLE_BASELINE: f32 = CENTER_Y + (WINDOW_TITLE_BASELINE - window_lights::CENTER_Y);
const TITLE_LEFT: f32 = 77.;
const TITLE_RIGHT: f32 = 14.;
const MAX_TITLE_CHARS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExternalHeaderControls {
    pub close: bool,
    pub minimize: bool,
    pub maximize: bool,
}

impl Default for ExternalHeaderControls {
    fn default() -> Self {
        Self {
            close: true,
            minimize: true,
            maximize: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExternalHeaderLayout {
    width: u32,
    controls: ExternalHeaderControls,
}

impl ExternalHeaderLayout {
    pub fn new(width: u32) -> Self {
        Self {
            width,
            controls: ExternalHeaderControls::default(),
        }
    }

    pub fn with_controls(mut self, controls: ExternalHeaderControls) -> Self {
        self.controls = controls;
        self
    }

    fn available(self) -> [bool; 3] {
        let enabled = [
            self.controls.close,
            self.controls.minimize,
            self.controls.maximize,
        ];
        std::array::from_fn(|index| {
            let bounds = window_lights::hit_bounds(index, CENTER_Y);
            enabled[index] && bounds.x + bounds.w <= self.width as f32
        })
    }

    /// Header-relative logical coordinates. Missing controls leave a draggable
    /// region, never an invisible action. Content begins below this header.
    pub fn hit(self, point: (f64, f64)) -> Option<ChromeHit> {
        if !(0. ..f64::from(self.width)).contains(&point.0)
            || !(0. ..f64::from(EXTERNAL_HEADER_HEIGHT)).contains(&point.1)
        {
            return None;
        }
        for (index, (hit, available)) in ChromeHit::LIGHTS
            .into_iter()
            .zip(self.available())
            .enumerate()
        {
            if available && window_lights::hit_bounds(index, CENTER_Y).contains(point) {
                return Some(hit);
            }
        }
        Some(ChromeHit::Drag)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ExternalHeaderState<'a> {
    pub title: &'a str,
    pub dark: bool,
    pub active: bool,
    pub hover: Option<ChromeHit>,
    pub maximized: bool,
}

fn plain_title(title: &str) -> (String, bool) {
    let mut chars = title.chars();
    let mut line = String::new();
    let mut space = false;
    for ch in chars.by_ref().take(MAX_TITLE_CHARS) {
        if ch.is_whitespace() {
            space = !line.is_empty();
            continue;
        }
        if ch.is_control()
            || matches!(
                ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
            )
        {
            continue;
        }
        if space {
            line.push(' ');
            space = false;
        }
        line.push(ch);
    }
    (line, chars.next().is_some())
}

fn fitted_title(title: &str, max_width: f32, draw: &Painter<'_>) -> String {
    if max_width <= 0. {
        return String::new();
    }
    let (mut title, truncated) = plain_title(title);
    let font = &draw.fonts.semibold;
    let size = WINDOW_TITLE_SIZE * draw.scale;
    let max_px = max_width * draw.scale;
    let kern = |a, b| font.horizontal_kern(a, b, size).unwrap_or(0.);
    let ellipsis_width = font.metrics('…', size).advance_width;
    let mut width = 0.;
    let mut previous = None;
    let mut prefix = 0;
    // Track the last prefix whose exact kerning still leaves room for the
    // ellipsis. Scan once even for a maximum-length client-supplied title.
    for (offset, ch) in title.char_indices() {
        if let Some(previous) = previous {
            width += kern(previous, ch);
        }
        width += font.metrics(ch, size).advance_width;
        if ch != ' ' && width + kern(ch, '…') + ellipsis_width <= max_px {
            prefix = offset + ch.len_utf8();
        }
        previous = Some(ch);
    }
    if title.is_empty() || (!truncated && width <= max_px) {
        return title;
    }
    if ellipsis_width > max_px {
        return String::new();
    }
    title.truncate(prefix);
    title.push('…');
    title
}

/// Paint only the native-style header, to be placed directly above the client
/// geometry. The top corner mask uses the same curve as client-side Veyra
/// frames without rounding the contact edge into the client's first row.
pub fn render_external_titlebar(
    layout: ExternalHeaderLayout,
    scale: u32,
    fonts: &Fonts,
    state: ExternalHeaderState<'_>,
) -> Option<Pixmap> {
    let mut draw = Painter::new(layout.width, EXTERNAL_HEADER_HEIGHT, scale, fonts)?;
    let palette = ChromePalette::new(state.dark);
    draw.window_chrome_at_height(palette, 0., EXTERNAL_HEADER_HEIGHT as f32);
    draw.available_window_lights(
        WindowLightState {
            dark: state.dark,
            active: state.active,
            hover: state.hover,
            maximized: state.maximized,
        },
        layout.available(),
        CENTER_Y,
    );
    let width = layout.width as f32;
    // Keep the glyph overhang inside the right edge, even for custom fonts.
    let title = fitted_title(state.title, width - TITLE_LEFT - TITLE_RIGHT, &draw);
    draw.text(
        &title,
        TITLE_LEFT,
        TITLE_BASELINE,
        WINDOW_TITLE_SIZE,
        true,
        if state.active {
            palette.ink
        } else {
            palette.muted
        },
    );

    let mut image = draw.finish();
    let outline = round_path(
        Box2::at(
            WINDOW_FRAME_INSET,
            WINDOW_FRAME_INSET,
            width - 2. * WINDOW_FRAME_INSET,
            EXTERNAL_HEADER_HEIGHT as f32 + WINDOW_CORNER_RADIUS,
        ),
        WINDOW_CORNER_RADIUS,
    )?;
    let mut mask = Mask::new(image.width(), image.height())?;
    mask.fill_path(
        &outline,
        FillRule::Winding,
        true,
        Transform::from_scale(scale as f32, scale as f32),
    );
    image.apply_mask(&mask);
    Some(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(title: &str, dark: bool) -> ExternalHeaderState<'_> {
        ExternalHeaderState {
            title,
            dark,
            active: true,
            hover: None,
            maximized: false,
        }
    }

    #[test]
    fn external_header_controls_are_centered_and_do_not_intercept_content() {
        let frame = ExternalHeaderLayout::new(140);
        for (x, hit) in [
            (19., ChromeHit::Close),
            (42., ChromeHit::Minimize),
            (65., ChromeHit::Maximize),
            (90., ChromeHit::Drag),
        ] {
            assert_eq!(frame.hit((x, 15.)), Some(hit));
            assert_eq!(frame.hit((x, 30.)), None);
        }
        assert_eq!(frame.hit((19., 2.99)), Some(ChromeHit::Drag));
        assert_eq!(frame.hit((19., 3.)), Some(ChromeHit::Close));
        assert_eq!(frame.hit((19., 26.99)), Some(ChromeHit::Close));
        assert_eq!(frame.hit((19., 27.)), Some(ChromeHit::Drag));
        assert_eq!(frame.hit((90., 29.99)), Some(ChromeHit::Drag));
        assert_eq!(frame.hit((90., f64::NAN)), None);
        for x in [-1., 140., f64::NAN, f64::INFINITY] {
            assert_eq!(frame.hit((x, 15.)), None);
        }
        let constrained = ExternalHeaderLayout::new(66);
        assert_eq!(constrained.hit((65., 15.)), Some(ChromeHit::Drag));
        assert_eq!(constrained.hit((42., 15.)), Some(ChromeHit::Minimize));
        let no_restore = frame.with_controls(ExternalHeaderControls {
            minimize: false,
            ..ExternalHeaderControls::default()
        });
        assert_eq!(no_restore.hit((42., 15.)), Some(ChromeHit::Drag));
        assert_eq!(no_restore.hit((65., 15.)), Some(ChromeHit::Maximize));
    }

    #[test]
    fn thin_header_preserves_shifted_native_title_and_lights_in_both_themes_and_scales() {
        let fonts = Fonts::bundled().unwrap();
        for scale in [1, 2] {
            for dark in [false, true] {
                for hover in [None, Some(ChromeHit::Close)] {
                    for maximized in [false, true] {
                        let state = ExternalHeaderState {
                            hover,
                            maximized,
                            ..state("Blender", dark)
                        };
                        let header = render_external_titlebar(
                            ExternalHeaderLayout::new(240),
                            scale,
                            &fonts,
                            state,
                        )
                        .unwrap();
                        let palette = ChromePalette::new(dark);
                        let mut native = Painter::new(240, 130, scale, &fonts).unwrap();
                        native.window_chrome(palette, 0.);
                        native.window_title("Blender", TITLE_LEFT, palette);
                        native.window_lights(WindowLightState {
                            dark,
                            active: true,
                            hover,
                            maximized,
                        });
                        let native = native.finish_window().unwrap();
                        assert_eq!(header.width(), 240 * scale);
                        assert_eq!(header.height(), 30 * scale);
                        for y in 5 * scale..26 * scale {
                            let start_x = 8 * scale;
                            let end_x = 150 * scale;
                            let width = header.width();
                            let row = |y| {
                                ((y * width + start_x) * 4) as usize
                                    ..((y * width + end_x) * 4) as usize
                            };
                            assert_eq!(
                                &header.data()[row(y)],
                                &native.data()[row(y + 11 * scale)],
                                "{scale}x dark={dark} hover={hover:?} maximized={maximized} row {y}"
                            );
                        }
                        let pixel = |y| {
                            let p = header.pixel(200 * scale, y * scale).unwrap();
                            ([p.red(), p.green(), p.blue()], p.alpha())
                        };
                        assert_eq!(pixel(28), (palette.toolbar, 255));
                        assert_eq!(pixel(29), (palette.edge, 255));
                    }
                }
            }
        }
    }

    #[test]
    fn disabled_and_clipped_controls_are_not_painted_or_hovered() {
        let fonts = Fonts::bundled().unwrap();
        for scale in [1, 2] {
            for dark in [false, true] {
                let header = ExternalHeaderLayout::new(66).with_controls(ExternalHeaderControls {
                    minimize: false,
                    ..ExternalHeaderControls::default()
                });
                let focused = state("", dark);
                let plain = render_external_titlebar(header, scale, &fonts, focused).unwrap();
                let masked_hover = render_external_titlebar(
                    header,
                    scale,
                    &fonts,
                    ExternalHeaderState {
                        hover: Some(ChromeHit::Minimize),
                        ..focused
                    },
                )
                .unwrap();
                assert_eq!(plain.data(), masked_hover.data());
                let neutral = render_external_titlebar(
                    header,
                    scale,
                    &fonts,
                    ExternalHeaderState {
                        active: false,
                        ..focused
                    },
                )
                .unwrap();
                let pixel = |image: &Pixmap, x| image.pixel(x * scale, 15 * scale).unwrap();
                assert_ne!(pixel(&plain, 19u32), pixel(&neutral, 19u32));
                assert_eq!(pixel(&plain, 42u32), pixel(&plain, 54u32));
                assert_eq!(pixel(&plain, 61u32), pixel(&plain, 54u32));
            }
        }
    }

    #[test]
    fn compact_title_is_single_line_plain_text_with_measured_ellipsis() {
        let fonts = Fonts::bundled().unwrap();
        let (title, truncated) = plain_title(" \tБле\u{202e}ндер \r\n Scene\u{2067}  ");
        assert_eq!(title, "Блендер Scene");
        assert!(!truncated);
        for scale in [1, 2] {
            let draw = Painter::new(140, EXTERNAL_HEADER_HEIGHT, scale, &fonts).unwrap();
            let fitted = fitted_title("Редактирование длинной сцены — Blender", 49., &draw);
            assert!(fitted.starts_with("Ред"));
            assert!(fitted.ends_with('…'));
            assert!(draw.measure(&fitted, WINDOW_TITLE_SIZE, true) <= 49.);
            assert!(fitted_title("Blender", 3., &draw).is_empty());
            let huge = "ш".repeat(4096);
            let fitted = fitted_title(&huge, 8000., &draw);
            assert_eq!(fitted.chars().count(), MAX_TITLE_CHARS + 1);
            assert!(fitted.ends_with('…'));
        }
    }
}
