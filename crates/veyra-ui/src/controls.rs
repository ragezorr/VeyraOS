//! Shared native Settings controls, based on actual released macOS 27.
//! Ordinary and radio artwork differ. Enlarged vertical hit bounds preserve
//! the exact visual center travel and stay within the owning Settings row.
//! Control Center's independent glass rail is not a Settings widget.
use crate::{Box2, Ink, Painter, rgb, theme_color};

pub const SWITCH_WIDTH: f32 = 44.;
pub const SWITCH_HEIGHT: f32 = 20.;
pub const SWITCH_KNOB_WIDTH: f32 = 26.;
pub const SWITCH_KNOB_HEIGHT: f32 = 16.;
pub const REGULAR_SWITCH_WIDTH: f32 = 36.;
pub const REGULAR_SWITCH_HEIGHT: f32 = 16.;
pub const REGULAR_SWITCH_KNOB_WIDTH: f32 = 21.;
pub const REGULAR_SWITCH_KNOB_HEIGHT: f32 = 14.;
pub const SLIDER_HEIGHT: f32 = 16.;
pub const SLIDER_THUMB_WIDTH: f32 = 20.;
pub const SLIDER_TRACK_HEIGHT: f32 = 6.;

pub fn switch_in_row(row: Box2, right_padding: f32) -> Box2 {
    Box2::at(
        row.x + row.w - right_padding - SWITCH_WIDTH,
        row.y + (row.h - SWITCH_HEIGHT) / 2.,
        SWITCH_WIDTH,
        SWITCH_HEIGHT,
    )
}

/// The visible large radio stays 44×20. Give it a forgiving vertical
/// target inside its own row without making an adjacent label actionable.
pub fn switch_hit_in_row(row: Box2, right_padding: f32) -> Box2 {
    let visual = switch_in_row(row, right_padding);
    let h = row.h.min(28.);
    Box2::at(visual.x, row.y + (row.h - h) * 0.5, visual.w, h)
}

pub fn switch_thumb(bounds: Box2, on: bool) -> Box2 {
    Box2::at(
        bounds.x + if on { 16. } else { 2. },
        bounds.y + 2.,
        SWITCH_KNOB_WIDTH,
        SWITCH_KNOB_HEIGHT,
    )
}

/// Composite CSS sRGB alpha onto the known opaque row material.
fn over(foreground: Ink, background: Ink, alpha: u8) -> Ink {
    std::array::from_fn(|i| {
        ((u32::from(foreground[i]) * u32::from(alpha)
            + u32::from(background[i]) * (255 - u32::from(alpha))
            + 127)
            / 255) as u8
    })
}

/// Compact artwork inside the existing larger click rectangle. Right-align
/// to the same row edge and leave the input geometry untouched.
pub fn regular_switch_track(bounds: Box2) -> Box2 {
    Box2::at(
        bounds.x + bounds.w - REGULAR_SWITCH_WIDTH,
        bounds.y + (bounds.h - REGULAR_SWITCH_HEIGHT) * 0.5,
        REGULAR_SWITCH_WIDTH,
        REGULAR_SWITCH_HEIGHT,
    )
}
pub fn regular_switch_thumb(bounds: Box2, on: bool) -> Box2 {
    let track = regular_switch_track(bounds);
    Box2::at(
        track.x
            + if on {
                track.w - REGULAR_SWITCH_KNOB_WIDTH - 1.
            } else {
                1.
            },
        track.y + 1.,
        REGULAR_SWITCH_KNOB_WIDTH,
        REGULAR_SWITCH_KNOB_HEIGHT,
    )
}

/// Shared accent for native Settings switches/sliders (not Control Center).
/// Light colors derived from the original 512 Pixels Golden Gate capture;
/// dark blue preserves a readable default accent without copying an
/// author's custom lime theme.
pub const fn settings_control_accent(dark: bool) -> Ink {
    theme_color(dark, 0x0077f9, 0x0a84ff)
}

/// Genuine 512 Pixels Golden Gate two-scale switch core RGB differs
/// slightly from the slider rail: (0,118,247) vs (0,119,249).
pub const fn settings_switch_accent(dark: bool) -> Ink {
    theme_color(dark, 0x0076f7, 0x0a84ff)
}

fn switch_shadow(painter: &mut Painter<'_>, thumb: Box2, enabled: bool) {
    // The real on and off knobs both cast a short, soft local shadow. In
    // particular the lower edge extends outside the track by a few pixels.
    use tiny_skia::{Color, FillRule, Paint, Transform};
    for (extent, alpha) in [(4.5, 2u8), (3.2, 2), (2.2, 3), (1.25, 5), (0.35, 8)] {
        let shadow = Box2::at(
            thumb.x - extent,
            thumb.y + 0.55 - extent,
            thumb.w + 2. * extent,
            thumb.h + 2. * extent,
        );
        if let Some(path) = crate::round_path(shadow, thumb.h * 0.5 + extent) {
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba8(
                0,
                0,
                0,
                if enabled { alpha } else { alpha / 2 },
            ));
            let scale = painter.scale;
            painter.pixmap_mut().fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::from_scale(scale, scale),
                None,
            );
        }
    }
}

/// Keyboard-focus affordance local to a Settings control (not a filled
/// blue row or another application's focus). Used only by visible focused
/// native preferences. This is an accessibility affordance, not a claimed
/// pixel-identical Apple keyboard-focus reference.
pub fn settings_focus_ring(painter: &mut Painter<'_>, bounds: Box2, radius: f32, dark: bool) {
    use tiny_skia::{Color, Paint, Stroke, Transform};
    let rect = Box2::at(bounds.x - 2., bounds.y - 2., bounds.w + 4., bounds.h + 4.);
    if let Some(path) = crate::round_path(rect, radius + 2.) {
        let c = settings_control_accent(dark);
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(c[0], c[1], c[2], 170));
        let scale = painter.scale;
        painter.pixmap_mut().stroke_path(
            &path,
            &paint,
            &Stroke {
                width: 1.5,
                ..Default::default()
            },
            Transform::from_scale(scale, scale),
            None,
        );
    }
}

fn paint_switch(
    painter: &mut Painter<'_>,
    track: Box2,
    thumb: Box2,
    on: bool,
    enabled: bool,
    dark: bool,
    background: Ink,
) {
    let ink = if on {
        settings_switch_accent(dark)
    } else {
        theme_color(dark, 0xdddddd, 0x515156)
    };
    let visible = |c| over(c, background, if enabled { 255 } else { 130 });
    // No chunky border or double track. The native pill is almost flush
    // with a one-point inset on ordinary switches and two on large ones.
    painter.fill(track, track.h * 0.5, visible(ink));
    switch_shadow(painter, thumb, enabled);
    painter.fill(
        thumb,
        thumb.h * 0.5,
        visible(theme_color(dark, 0xffffff, 0xf7f7f8)),
    );
}

/// Normal grouped Settings row: 36×16 track, 21×14 white oblong knob.
pub fn settings_switch(
    painter: &mut Painter<'_>,
    bounds: Box2,
    on: bool,
    enabled: bool,
    dark: bool,
    background: Ink,
) {
    paint_switch(
        painter,
        regular_switch_track(bounds),
        regular_switch_thumb(bounds, on),
        on,
        enabled,
        dark,
        background,
    );
}

/// Wi-Fi/Bluetooth primary radio row: larger 44×20 track with 26×16 knob.
/// This is a different native control size, not a larger hit region.
pub fn settings_switch_large(
    painter: &mut Painter<'_>,
    bounds: Box2,
    on: bool,
    enabled: bool,
    dark: bool,
    background: Ink,
) {
    paint_switch(
        painter,
        bounds,
        switch_thumb(bounds, on),
        on,
        enabled,
        dark,
        background,
    );
}

/// Released macOS Sound uses a checkbox for mute, unlike radio switches.
pub fn settings_checkbox(
    painter: &mut Painter<'_>,
    b: Box2,
    checked: bool,
    enabled: bool,
    dark: bool,
    background: Ink,
) {
    let visible = |c| over(c, background, if enabled { 255 } else { 130 });
    painter.fill(
        b,
        5.,
        visible(if checked {
            settings_control_accent(dark)
        } else {
            theme_color(dark, 0xdadada, 0x4b4b4e)
        }),
    );
    if checked {
        // Native vector stroke, not a font-dependent symbol.
        use tiny_skia::{Color, LineCap, LineJoin, Paint, PathBuilder, Stroke, Transform};
        let mut path = PathBuilder::new();
        path.move_to(b.x + 4., b.y + 8.);
        path.line_to(b.x + 7., b.y + 11.);
        path.line_to(b.x + 12., b.y + 5.);
        if let Some(path) = path.finish() {
            let check = visible(rgb(0xffffff));
            let mut paint = Paint {
                anti_alias: true,
                ..Default::default()
            };
            paint.set_color(Color::from_rgba8(check[0], check[1], check[2], 255));
            let scale = painter.scale;
            painter.pixmap_mut().stroke_path(
                &path,
                &paint,
                &Stroke {
                    width: 1.7,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                },
                Transform::from_scale(scale, scale),
                None,
            );
        }
    }
}

#[derive(Clone, Copy)]
pub struct SliderGeometry {
    pub bounds: Box2,
}
impl SliderGeometry {
    pub fn new(bounds: Box2) -> Self {
        Self { bounds }
    }

    pub fn center_start(self) -> f32 {
        self.bounds.x + (SLIDER_THUMB_WIDTH / 2.).min(self.bounds.w / 2.)
    }

    pub fn center_end(self) -> f32 {
        self.bounds.x + self.bounds.w - (SLIDER_THUMB_WIDTH / 2.).min(self.bounds.w / 2.)
    }

    pub fn thumb_center(self, percent: u8) -> f32 {
        self.center_start()
            + (self.center_end() - self.center_start()) * f32::from(percent.min(100)) / 100.
    }

    /// 24-point vertical target while keeping the same x span and padded
    /// center endpoints. Never overlap another row's control.
    pub fn hit_bounds(self, row_height: f32) -> Box2 {
        let h = 24f32.min(row_height.max(0.));
        Box2::at(
            self.bounds.x,
            self.bounds.y + (self.bounds.h - h) * 0.5,
            self.bounds.w,
            h,
        )
    }

    pub fn percent_at(self, x: f64) -> Option<u8> {
        rail_percent(
            self.center_start(),
            self.center_end() - self.center_start(),
            x,
        )
    }
}

/// Shared endpoint mapping, giving endpoints 0/100 even with overshoot.
/// Control Center supplies its full glass rail span; Settings supplies the
/// center travel of its visible pill, so no one-size-fits-all artwork.
pub fn rail_percent(start: f32, length: f32, x: f64) -> Option<u8> {
    if !x.is_finite() || !start.is_finite() || !length.is_finite() || length <= 0. {
        return None;
    }
    Some((((x - f64::from(start)) / f64::from(length)).clamp(0., 1.) * 100.).round() as u8)
}

/// Released macOS 27 Sound/Display: unbordered six-point rail, white
/// 20×16 pill, seven two-point tick centers for audio only. Geometry and
/// endpoint mapping are inherited unchanged from the live hardware view.
pub fn settings_slider(
    painter: &mut Painter<'_>,
    geometry: SliderGeometry,
    value: u8,
    enabled: bool,
    ticks: bool,
    dark: bool,
    background: Ink,
) {
    let b = geometry.bounds;
    if b.w < SLIDER_THUMB_WIDTH {
        return;
    }
    paint_settings_slider(
        painter,
        b,
        geometry.thumb_center(value),
        f32::from(value.min(100)) / 100.,
        (geometry.center_start(), geometry.center_end()),
        enabled,
        ticks,
        false,
        dark,
        background,
    );
}

/// Real Desktop & Dock Settings sliders use the same inset thumb centers
/// as other native sliders, plus endpoint marks (and optionally the first
/// enabled Magnification tick). The actual preference range/step is unchanged.
pub fn settings_slider_preference(
    painter: &mut Painter<'_>,
    geometry: SliderGeometry,
    fraction: f32,
    enabled: bool,
    extra_tick: Option<f32>,
    dark: bool,
    background: Ink,
) {
    let bounds = geometry.bounds;
    if bounds.w < SLIDER_THUMB_WIDTH || !fraction.is_finite() {
        return;
    }
    let f = fraction.clamp(0., 1.);
    let ends = (geometry.center_start(), geometry.center_end());
    paint_settings_slider(
        painter,
        bounds,
        ends.0 + (ends.1 - ends.0) * f,
        f,
        ends,
        enabled,
        false,
        true,
        dark,
        background,
    );
    if let Some(tick) = extra_tick.filter(|t| t.is_finite() && *t > 0. && *t < 1.) {
        let cx = ends.0 + (ends.1 - ends.0) * tick;
        // The extra Small marker is underneath the rail, not an invented
        // intermediate preference. Avoid painting over the moving knob.
        let knob = ends.0 + (ends.1 - ends.0) * f;
        if (cx - knob).abs() > SLIDER_THUMB_WIDTH * 0.5 {
            let ink = theme_color(dark, 0xb6b6b6, 0x58595d);
            painter.fill(
                Box2::at(cx - 1., bounds.y + bounds.h / 2. + 5.75, 2., 2.),
                1.,
                if enabled {
                    ink
                } else {
                    over(ink, background, 135)
                },
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_settings_slider(
    painter: &mut Painter<'_>,
    b: Box2,
    cx: f32,
    fraction: f32,
    endpoints: (f32, f32),
    enabled: bool,
    ticks: bool,
    endpoint_marks: bool,
    dark: bool,
    background: Ink,
) {
    let cy = b.y + b.h / 2.;
    let rail = Box2::at(b.x, cy - SLIDER_TRACK_HEIGHT / 2., b.w, SLIDER_TRACK_HEIGHT);
    let visible = |c| over(c, background, if enabled { 255 } else { 135 });
    let base = theme_color(dark, 0xdfdfdf, if ticks { 0x47474b } else { 0x3f3f43 });
    let accent = settings_control_accent(dark);
    painter.fill(rail, 3., visible(base));
    let progress = if fraction <= 0. {
        0.
    } else if fraction >= 1. {
        rail.w
    } else {
        (cx - rail.x).max(0.)
    };
    if progress > 0. {
        painter.fill(
            Box2::at(rail.x, rail.y, progress, rail.h),
            3.,
            visible(accent),
        );
    }
    if ticks || endpoint_marks {
        // Audio has seven positions; the real Desktop & Dock Size rail
        // shows only endpoint dots. Preserve the existing full-span hit
        // centers instead of moving the preferences' value mapping.
        let intervals = if ticks { 6 } else { 1 };
        for i in 0..=intervals {
            let x = endpoints.0 + (endpoints.1 - endpoints.0) * i as f32 / intervals as f32;
            painter.fill(
                Box2::at(x - 1., cy + 5.75, 2., 2.),
                1.,
                visible(theme_color(dark, 0xb6b6b6, 0x58595d)),
            );
        }
    }
    let knob = Box2::at(
        cx - SLIDER_THUMB_WIDTH / 2.,
        cy - SLIDER_HEIGHT / 2.,
        SLIDER_THUMB_WIDTH,
        SLIDER_HEIGHT,
    );
    // Local soft penumbra over both the rail and underlying card. Actual
    // release shadow fades within about 5.5 logical px, not a ring/stroke.
    // Use bounded antialiased vector layers (no screenshot-sized blur).
    for (extent, alpha) in [(5.5, 2_u8), (4.2, 2), (3., 3), (2., 4), (1., 5), (0.3, 7)] {
        let shadow = Box2::at(
            knob.x - extent,
            knob.y + 0.8 - extent,
            knob.w + 2. * extent,
            knob.h + 2. * extent,
        );
        if let Some(path) = crate::round_path(shadow, 8. + extent) {
            use tiny_skia::{Color, FillRule, Paint, Transform};
            let mut paint = Paint {
                anti_alias: true,
                ..Default::default()
            };
            paint.set_color(Color::from_rgba8(
                0,
                0,
                0,
                if enabled { alpha } else { alpha / 2 },
            ));
            let scale = painter.scale;
            painter.pixmap_mut().fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::from_scale(scale, scale),
                None,
            );
        }
    }
    let knob_ink = if ticks {
        theme_color(dark, 0xffffff, 0xe2e2e2)
    } else {
        theme_color(dark, 0xffffff, 0xfafafa)
    };
    painter.fill(knob, 8., visible(knob_ink));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Fonts;

    #[test]
    fn switch_pill_geometry_and_true_colors_native_scales() {
        let fonts = Fonts::load().unwrap();
        for scale in [1, 2] {
            for dark in [false, true] {
                for large in [false, true] {
                    for on in [false, true] {
                        let bg = theme_color(dark, 0xffffff, 0x2c2d31);
                        let hit = Box2::at(2., 2., SWITCH_WIDTH, SWITCH_HEIGHT);
                        let track = if large {
                            hit
                        } else {
                            regular_switch_track(hit)
                        };
                        let thumb = if large {
                            switch_thumb(hit, on)
                        } else {
                            regular_switch_thumb(hit, on)
                        };
                        assert_eq!(
                            (track.w, track.h),
                            if large { (44., 20.) } else { (36., 16.) }
                        );
                        assert_eq!(
                            (thumb.w, thumb.h),
                            if large { (26., 16.) } else { (21., 14.) }
                        );
                        assert_eq!(track.x + track.w, hit.x + hit.w);
                        assert!(thumb.x >= track.x && thumb.x + thumb.w <= track.x + track.w);
                        let mut p = Painter::new(48, 24, scale, &fonts).unwrap();
                        p.fill(Box2::at(0., 0., 48., 24.), 0., bg);
                        if large {
                            settings_switch_large(&mut p, hit, on, true, dark, bg);
                        } else {
                            settings_switch(&mut p, hit, on, true, dark, bg);
                        }
                        let image = p.finish();
                        let read = |x: f32, y: f32| {
                            let px = image
                                .pixel((x * scale as f32) as u32, (y * scale as f32) as u32)
                                .unwrap();
                            [px.red(), px.green(), px.blue()]
                        };
                        assert_eq!(
                            read(thumb.x + thumb.w * 0.5, 12.),
                            theme_color(dark, 0xffffff, 0xf7f7f8)
                        );
                        if on {
                            assert_eq!(read(track.x + 6., 12.), settings_switch_accent(dark));
                        }
                        if !large {
                            assert_eq!(read(hit.x + 2., 12.), bg);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn preference_slider_uses_inset_native_endpoint_centers() {
        let fonts = Fonts::load().unwrap();
        for scale in [1, 2] {
            let bg = rgb(0xf7f7f7);
            let b = Box2::at(16., 8., 160., 16.);
            for fraction in [0., 0.5, 1.] {
                let mut p = Painter::new(192, 32, scale, &fonts).unwrap();
                p.fill(Box2::at(0., 0., 192., 32.), 0., bg);
                settings_slider_preference(
                    &mut p,
                    SliderGeometry::new(b),
                    fraction,
                    true,
                    None,
                    false,
                    bg,
                );
                let im = p.finish();
                let geometry = SliderGeometry::new(b);
                let cx = geometry.thumb_center((fraction * 100.) as u8) as u32;
                let px = im.pixel(cx * scale, 16 * scale).unwrap();
                assert_eq!([px.red(), px.green(), px.blue()], rgb(0xffffff));
                // Exact same padded endpoint mapping as visual knob.
                assert_eq!(
                    geometry.percent_at(f64::from(cx)),
                    Some((fraction * 100.) as u8)
                );
            }
        }
    }

    #[test]
    fn released_mac27_slider_pill_track_and_ticks_match_both_scales() {
        let fonts = Fonts::load().unwrap();
        for scale in [1, 2] {
            for dark in [false, true] {
                let bg = theme_color(dark, 0xf2f2f2, 0x2f3033);
                let render = |value, ticks, enabled| {
                    let mut p = Painter::new(230, 32, scale, &fonts).unwrap();
                    p.fill(Box2::at(0., 0., 230., 32.), 0., bg);
                    let g = SliderGeometry::new(Box2::at(12., 8., 205., 16.));
                    settings_slider(&mut p, g, value, enabled, ticks, dark, bg);
                    p.finish()
                };
                let sample = |img: &crate::Pixmap, x: u32, y: u32| {
                    let c = img.pixel(x * scale, y * scale).unwrap();
                    [c.red(), c.green(), c.blue()]
                };
                let g = SliderGeometry::new(Box2::at(12., 8., 205., 16.));
                let image = render(50, true, true);
                assert_eq!(sample(&image, 35, 16), settings_control_accent(dark));
                assert_eq!(
                    sample(&image, 205, 16),
                    theme_color(dark, 0xdfdfdf, 0x47474b)
                );
                assert_eq!(
                    sample(&image, g.thumb_center(50).round() as u32, 16),
                    theme_color(dark, 0xffffff, 0xe2e2e2)
                );
                assert_ne!(sample(&image, 22, 23), bg);
                let brightness = render(50, false, true);
                assert_eq!(sample(&brightness, 22, 23), bg);
                assert_eq!(
                    sample(&brightness, g.thumb_center(50).round() as u32, 16),
                    theme_color(dark, 0xffffff, 0xfafafa)
                );
                let zero = render(0, true, true);
                let max = render(100, true, true);
                assert_eq!(sample(&zero, 22, 16), theme_color(dark, 0xffffff, 0xe2e2e2));
                assert_eq!(
                    sample(&zero, 205, 16),
                    theme_color(dark, 0xdfdfdf, 0x47474b)
                );
                assert_eq!(sample(&max, 207, 16), theme_color(dark, 0xffffff, 0xe2e2e2));
                assert_eq!(sample(&max, 35, 16), settings_control_accent(dark));
                let disabled = render(50, true, false);
                assert_ne!(sample(&disabled, 35, 16), sample(&image, 35, 16));
            }
        }
    }

    #[test]
    fn thumb_and_hit_endpoints_match_compact_and_wide() {
        for w in [95., 226.] {
            let g = SliderGeometry::new(Box2::at(10., 1., w, 16.));
            for value in [0, 1, 55, 72, 99, 100] {
                assert_eq!(g.percent_at(f64::from(g.thumb_center(value))), Some(value));
            }
            assert_eq!(g.percent_at(-100.), Some(0));
            assert_eq!(g.percent_at(999.), Some(100));
            assert_eq!(g.percent_at(f64::NAN), None);
        }
    }
}
