//! Original Veyra vector optical adjustments for Control Center only.
//! Shared UI icons and system/Dock assets stay untouched. Draw directly from
//! analytic paths rather than parse a separate SVG in every chrome frame.
use crate::svg_rect;
use tiny_skia::{Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Stroke, Transform};
use veyra_ui::{Box2, Icon, Pixmap};

fn fill(pix: &mut Pixmap, path: PathBuilder, paint: &Paint<'_>, tf: Transform) {
    if let Some(path) = path.finish() {
        pix.fill_path(&path, paint, FillRule::Winding, tf, None);
    }
}
fn outline(pix: &mut Pixmap, path: PathBuilder, paint: &Paint<'_>, width: f32, tf: Transform) {
    if let Some(path) = path.finish() {
        pix.stroke_path(
            &path,
            paint,
            &Stroke {
                width,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            },
            tf,
            None,
        );
    }
}
fn rect(
    pix: &mut Pixmap,
    box_: Box2,
    radius: f32,
    paint: &Paint<'_>,
    stroke: Option<f32>,
    tf: Transform,
) {
    if let Some(path) = svg_rect(box_.x, box_.y, box_.w, box_.h, radius) {
        if let Some(width) = stroke {
            pix.stroke_path(
                &path,
                paint,
                &Stroke {
                    width,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                },
                tf,
                None,
            );
        } else {
            pix.fill_path(&path, paint, FillRule::Winding, tf, None);
        }
    }
}
fn rounded_triangle(p: &mut PathBuilder, left: f32, top: f32, w: f32, h: f32, forward: bool) {
    let x = |u: f32| left + if forward { u } else { w - u };
    let y = |v: f32| top + v;
    let c = h / 2.;
    p.move_to(x(0.9), y(0.));
    p.quad_to(x(0.), y(-0.1), x(0.), y(1.));
    p.line_to(x(0.), y(h - 1.));
    p.quad_to(x(0.), y(h + 0.1), x(0.9), y(h));
    p.line_to(x(w - 0.7), y(c + 0.65));
    p.quad_to(x(w + 0.15), y(c), x(w - 0.7), y(c - 0.65));
    p.close();
}

/// Circular partial ring drawn as four cubic segments; both caps stay round.
/// Angles use screen-space (positive Y down), leaving the gap at the bottom.
fn ring(p: &mut PathBuilder, r: f32) {
    const SEGMENTS: usize = 4;
    let start = 124_f32.to_radians();
    let step = 292_f32.to_radians() / SEGMENTS as f32;
    let center = (12., 11.8);
    let point = |a: f32| (center.0 + r * a.cos(), center.1 + r * a.sin());
    let (x, y) = point(start);
    p.move_to(x, y);
    for i in 0..SEGMENTS {
        let a = start + step * i as f32;
        let b = a + step;
        let k = 4. / 3. * (step / 4.).tan() * r;
        let (ax, ay) = point(a);
        let (bx, by) = point(b);
        p.cubic_to(
            ax - k * a.sin(),
            ay + k * a.cos(),
            bx + k * b.sin(),
            by - k * b.cos(),
            bx,
            by,
        );
    }
}

/// Return false for every shared/non-audited glyph so the usual renderer
/// still paints brightness, audio, Bluetooth, Focus and the remaining art.
pub(super) fn draw(pix: &mut Pixmap, kind: Icon, bounds: Box2, rgba: [u8; 4], scale: u32) -> bool {
    if !matches!(
        kind,
        Icon::Previous
            | Icon::Next
            | Icon::Play
            | Icon::InputSource
            | Icon::Windows
            | Icon::Nearby
            | Icon::Wifi
    ) {
        return false;
    }
    let (vw, vh) = if kind == Icon::Wifi {
        (18., 14.)
    } else {
        (24., 24.)
    };
    let fit = (bounds.w / vw).min(bounds.h / vh);
    let dx = bounds.x + (bounds.w - vw * fit) / 2.;
    let dy = bounds.y + (bounds.h - vh * fit) / 2.;
    let s = scale as f32;
    let tf = Transform::from_scale(fit * s, fit * s).post_translate(dx * s, dy * s);
    let mut paint = Paint::default();
    paint.anti_alias = true;
    paint.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
    match kind {
        Icon::Previous | Icon::Next => {
            let mut p = PathBuilder::new();
            let forward = kind == Icon::Next;
            rounded_triangle(&mut p, 1., 5.5, 10.6, 13., forward);
            rounded_triangle(&mut p, 12.1, 5.5, 10.6, 13., forward);
            // Seek/skip in the native CC visual uses two chevrons, NOT a
            // transport-track boundary bar. No new functional action implied.
            fill(pix, p, &paint, tf);
        }
        Icon::Play => {
            let mut p = PathBuilder::new();
            rounded_triangle(&mut p, 4., 2., 17.8, 20., true);
            fill(pix, p, &paint, tf);
        }
        Icon::InputSource => {
            rect(
                pix,
                Box2::at(2.1, 4., 19.8, 16.),
                2.9,
                &paint,
                Some(1.8),
                tf,
            );
            let mut p = PathBuilder::new();
            p.move_to(4.3, 8.5);
            p.line_to(19.7, 8.5);
            outline(pix, p, &paint, 1.65, tf);
            rect(
                pix,
                Box2::at(5.1, 14.25, 13.8, 2.65),
                0.85,
                &paint,
                None,
                tf,
            );
        }
        Icon::Windows => {
            rect(
                pix,
                Box2::at(8.2, 4.1, 14.6, 15.8),
                2.7,
                &paint,
                Some(1.95),
                tf,
            );
            for y in [4.4, 10., 15.6] {
                rect(pix, Box2::at(0.9, y, 3.75, 4.), 0.6, &paint, None, tf);
            }
        }
        Icon::Nearby => {
            let mut p = PathBuilder::new();
            for r in [9.25, 6.9, 4.55] {
                ring(&mut p, r);
            }
            outline(pix, p, &paint, 1.65, tf);
            let mut center = PathBuilder::new();
            center.push_circle(12., 11.8, 1.5);
            fill(pix, center, &paint, tf);
        }
        Icon::Wifi => {
            // Keep Veyra's radio arc spacing and center, with a slightly
            // stronger blue silhouette in the 36-point CC badge. The topbar
            // Wi-Fi point was a different optical audit and is not shared.
            let mut p = PathBuilder::new();
            p.move_to(1.45, 4.25);
            p.cubic_to(3.55, 2.45, 6.22, 1.42, 9., 1.42);
            p.cubic_to(11.78, 1.42, 14.45, 2.45, 16.55, 4.25);
            p.move_to(4.3, 7.15);
            p.cubic_to(5.64, 6.02, 7.25, 5.45, 9., 5.45);
            p.cubic_to(10.75, 5.45, 12.36, 6.02, 13.7, 7.15);
            outline(pix, p, &paint, 2.3, tf);
            let mut point = PathBuilder::new();
            point.move_to(6.55, 9.55);
            point.cubic_to(7.95, 8.3, 10.05, 8.3, 11.45, 9.55);
            point.quad_to(11.78, 9.88, 11.45, 10.22);
            point.line_to(9.34, 12.4);
            point.quad_to(9., 12.78, 8.66, 12.4);
            point.line_to(6.55, 10.22);
            point.quad_to(6.22, 9.88, 6.55, 9.55);
            point.close();
            fill(pix, point, &paint, tf);
        }
        _ => unreachable!(),
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn media_without_track_bars_and_window_has_both_internal_rows() {
        for scale in [1, 2] {
            let mut p = Pixmap::new(24 * scale, 24 * scale).unwrap();
            let bounds = Box2::at(0., 0., 24., 24.);
            assert!(draw(
                &mut p,
                Icon::Previous,
                bounds,
                [255, 255, 255, 153],
                scale
            ));
            assert_eq!(
                p.pixel(1 * scale, 6 * scale).unwrap().alpha(),
                0,
                "legacy outside track bar"
            );
            assert!(p.pixel(5 * scale, 12 * scale).unwrap().alpha() > 0);
            let mut p = Pixmap::new(24 * scale, 24 * scale).unwrap();
            assert!(draw(
                &mut p,
                Icon::InputSource,
                bounds,
                [255, 255, 255, 255],
                scale
            ));
            assert!(
                p.pixel(12 * scale, 8 * scale).unwrap().alpha() > 0,
                "upper internal line"
            );
            assert!(
                p.pixel(12 * scale, 15 * scale).unwrap().alpha() > 0,
                "lower internal line"
            );
            assert!(!draw(
                &mut p,
                Icon::SunHigh,
                bounds,
                [255, 255, 255, 255],
                scale
            ));
        }
    }
}
