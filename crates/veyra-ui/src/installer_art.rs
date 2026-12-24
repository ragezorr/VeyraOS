//! Original Veyra installer artwork. Vector-only, no copied OS assets.
//! The medallion and Dock tile share the same design and physical scale.
use tiny_skia::{
    Color, FillRule, FilterQuality, GradientStop, LineCap, LineJoin, LinearGradient, Mask, Paint,
    Path, PathBuilder, Pixmap, PixmapPaint, Point, SpreadMode, Stroke, Transform,
};
fn c(h: u32) -> Color {
    Color::from_rgba8((h >> 16) as u8, (h >> 8) as u8, h as u8, 255)
}
fn linear(
    p: &mut Pixmap,
    path: &Path,
    t: Transform,
    a: (f32, f32),
    b: (f32, f32),
    stops: &[(f32, u32)],
) {
    if let Some(shader) = LinearGradient::new(
        Point::from_xy(a.0, a.1),
        Point::from_xy(b.0, b.1),
        stops
            .iter()
            .map(|(x, h)| GradientStop::new(*x, c(*h)))
            .collect(),
        SpreadMode::Pad,
        Transform::identity(),
    ) {
        p.fill_path(
            path,
            &Paint {
                shader,
                anti_alias: true,
                ..Default::default()
            },
            FillRule::Winding,
            t,
            None,
        );
    }
}
fn line(p: &mut Pixmap, path: &Path, t: Transform, h: u32, alpha: u8, width: f32) {
    let mut paint = Paint::default();
    paint.set_color_rgba8((h >> 16) as u8, (h >> 8) as u8, h as u8, alpha);
    p.stroke_path(
        path,
        &paint,
        &Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        },
        t,
        None,
    );
}
fn ribbon(a: [f32; 14], closed: bool) -> Path {
    let [x, y, c1x, c1y, c2x, c2y, mx, my, c3x, c3y, c4x, c4y, ex, ey] = a;
    let mut p = PathBuilder::new();
    p.move_to(x, y);
    p.cubic_to(c1x, c1y, c2x, c2y, mx, my);
    p.cubic_to(c3x, c3y, c4x, c4y, ex, ey);
    if closed {
        p.line_to(280., 280.);
        p.line_to(-24., 280.);
        p.close();
    }
    p.finish().unwrap()
}
fn round_square(x: f32, y: f32, w: f32, r: f32) -> Path {
    let mut p = PathBuilder::new();
    p.move_to(x + r, y);
    p.line_to(x + w - r, y);
    p.quad_to(x + w, y, x + w, y + r);
    p.line_to(x + w, y + w - r);
    p.quad_to(x + w, y + w, x + w - r, y + w);
    p.line_to(x + r, y + w);
    p.quad_to(x, y + w, x, y + w - r);
    p.line_to(x, y + r);
    p.quad_to(x, y, x + r, y);
    p.close();
    p.finish().unwrap()
}
pub fn medallion(side: u32) -> Option<Pixmap> {
    let mut p = Pixmap::new(side, side)?;
    let t = Transform::from_scale(side as f32 / 256., side as f32 / 256.);
    let bg = PathBuilder::from_rect(tiny_skia::Rect::from_xywh(0., 0., 256., 256.)?);
    linear(
        &mut p,
        &bg,
        t,
        (13., 6.),
        (240., 224.),
        &[
            (0., 0x0b1635),
            (0.31, 0x284f9b),
            (0.59, 0x628fd7),
            (0.82, 0xa4bef3),
            (1., 0x6475ba),
        ],
    );
    let a = [
        -20., 122., 35., 27., 87., 161., 139., 78., 194., -10., 235., 103., 278., 143.,
    ];
    let b = [
        -20., 174., 42., 210., 96., 85., 149., 144., 202., 202., 228., 93., 278., 163.,
    ];
    let cpath = [
        -20., 236., 64., 142., 81., 256., 144., 199., 204., 143., 225., 231., 278., 220.,
    ];
    for (shape, from, to, stops, edge) in [
        (
            a,
            (0., 30.),
            (220., 218.),
            &[
                (0., 0xcbebff),
                (0.19, 0x9ec6ff),
                (0.38, 0x648acb),
                (0.66, 0x344985),
                (1., 0x14234d),
            ][..],
            0xe5f4ff,
        ),
        (
            b,
            (24., 234.),
            (224., 84.),
            &[
                (0., 0x17264d),
                (0.22, 0x3152a0),
                (0.46, 0x5598d5),
                (0.63, 0x9ce4ee),
                (0.79, 0x609fd9),
                (1., 0x344b93),
            ][..],
            0xd3faff,
        ),
        (
            cpath,
            (20., 252.),
            (234., 151.),
            &[
                (0., 0x6c91e6),
                (0.27, 0x4966ab),
                (0.57, 0x293e80),
                (0.79, 0x1a2d64),
                (1., 0x101b3e),
            ][..],
            0xb7d6ff,
        ),
    ] {
        linear(&mut p, &ribbon(shape, true), t, from, to, stops);
        // Thin specular fold light, kept subtle instead of a hard outline.
        line(&mut p, &ribbon(shape, false), t, edge, 118, 0.85);
    }
    // Gentle radial lighting creates material depth without flattening waves.
    let radial = tiny_skia::RadialGradient::new(
        Point::from_xy(86., 42.),
        Point::from_xy(128., 128.),
        183.,
        vec![
            GradientStop::new(0., Color::from_rgba8(255, 255, 255, 21)),
            GradientStop::new(0.64, Color::from_rgba8(255, 255, 255, 0)),
            GradientStop::new(1., Color::from_rgba8(3, 12, 40, 62)),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    );
    if let Some(shader) = radial {
        p.fill_path(
            &bg,
            &Paint {
                shader,
                ..Default::default()
            },
            FillRule::Winding,
            t,
            None,
        );
    }
    let circle = PathBuilder::from_circle(128., 128., 128.)?;
    let mut mask = Mask::new(side, side)?;
    mask.fill_path(&circle, FillRule::Winding, true, t);
    p.apply_mask(&mask);
    // Dimensional mark with thin shadow, rendered before final circle rim.
    let mut mark = PathBuilder::new();
    mark.move_to(98., 105.);
    mark.line_to(128., 158.);
    mark.line_to(158., 105.);
    let mark = mark.finish()?;
    line(&mut p, &mark, t.pre_translate(0., 1.7), 0x0e214b, 95, 7.5);
    line(&mut p, &mark, t, 0xffffff, 255, 6.5);
    let mut inner = PathBuilder::new();
    inner.move_to(128., 158.);
    inner.line_to(144., 129.);
    line(&mut p, &inner.finish()?, t, 0xd4ebff, 255, 6.5);
    let rim = PathBuilder::from_circle(128., 128., 127.3)?;
    line(&mut p, &rim, t, 0xe3f2ff, 123, 0.8);
    Some(p)
}
pub fn dock_tile(side: u32) -> Option<Pixmap> {
    let mut out = Pixmap::new(side, side)?;
    let t = Transform::from_scale(side as f32 / 128., side as f32 / 128.);
    let body = round_square(12.5, 12.5, 103., 23.);
    linear(
        &mut out,
        &body,
        t,
        (35., 11.),
        (99., 117.),
        &[
            (0., 0xf5f9ff),
            (0.4, 0xd5e4fa),
            (0.78, 0x9eb8e8),
            (1., 0x7593cd),
        ],
    );
    line(&mut out, &body, t, 0xffffff, 150, 0.85);
    let size = (side as f32 * 0.64).round() as u32;
    let med = medallion(size)?;
    let x = (side - size) / 2;
    out.draw_pixmap(
        x as i32,
        x as i32,
        med.as_ref(),
        &PixmapPaint {
            quality: FilterQuality::Bicubic,
            ..Default::default()
        },
        Transform::identity(),
        None,
    );
    Some(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_brand_has_bounded_canonical_art() {
        for side in [128, 256, 320] {
            let a = medallion(side).unwrap();
            let b = dock_tile(side).unwrap();
            assert_eq!(a.data()[3], 0);
            assert_eq!(b.data()[3], 0);
            assert!(
                b.data()
                    .chunks_exact(4)
                    .all(|px| px[..3].iter().all(|v| *v <= px[3]))
            );
            assert!(
                b.data().chunks_exact(4).filter(|p| p[3] > 230).count()
                    > (side * side / 2) as usize
            );
        }
    }
}
