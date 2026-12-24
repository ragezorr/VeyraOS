//! Original Veyra cursor shapes, inspired by the macOS black-fill/white-outline
//! pointer convention. No cursor-theme dependency or vendor bitmap. Rasterized
//! only when a shape/scale changes and uploaded into a bounded per-renderer cache.
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Frame, ImportMem, Texture,
            gles::{GlesError, GlesFrame, GlesRenderer, GlesTexture},
        },
    },
    utils::{Logical, Physical, Point, Rectangle, Size, Transform},
};
use std::collections::HashMap;
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Stroke};
use winit::window::CursorIcon;

const CANVAS: u32 = 32;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Shape {
    Arrow,
    Ew,
    Ns,
    Nwse,
    Nesw,
    Grab,
    Grabbing,
    Text,
    Pointer,
}
impl Shape {
    fn of(icon: CursorIcon) -> Self {
        match icon {
            CursorIcon::EwResize | CursorIcon::EResize | CursorIcon::WResize => Self::Ew,
            CursorIcon::NsResize | CursorIcon::NResize | CursorIcon::SResize => Self::Ns,
            CursorIcon::NwseResize | CursorIcon::NwResize | CursorIcon::SeResize => Self::Nwse,
            CursorIcon::NeswResize | CursorIcon::NeResize | CursorIcon::SwResize => Self::Nesw,
            CursorIcon::Grab => Self::Grab,
            CursorIcon::Grabbing => Self::Grabbing,
            CursorIcon::Text | CursorIcon::VerticalText => Self::Text,
            CursorIcon::Pointer => Self::Pointer,
            _ => Self::Arrow,
        }
    }
    fn hotspot(self) -> (f64, f64) {
        match self {
            Self::Arrow => (5., 4.),
            Self::Pointer => (12., 4.),
            _ => (16., 16.),
        }
    }
}

fn polygon(points: &[(f32, f32)]) -> Path {
    let mut b = PathBuilder::new();
    let (x, y) = points[0];
    b.move_to(x, y);
    for &(x, y) in &points[1..] {
        b.line_to(x, y);
    }
    b.close();
    b.finish().unwrap()
}

fn path(shape: Shape) -> Path {
    match shape {
        Shape::Arrow => polygon(&[
            (5., 4.),
            (5., 22.),
            (9.4, 17.8),
            (12.7, 25.5),
            (15.8, 24.1),
            (12.5, 16.6),
            (19., 16.6),
        ]),
        Shape::Ew | Shape::Ns | Shape::Nwse | Shape::Nesw => {
            let base = [
                (4.2, 16.),
                (11.8, 8.6),
                (11.8, 13.5),
                (20.2, 13.5),
                (20.2, 8.6),
                (27.8, 16.),
                (20.2, 23.4),
                (20.2, 18.5),
                (11.8, 18.5),
                (11.8, 23.4),
            ];
            let angle: f32 = match shape {
                Shape::Ns => 90.,
                Shape::Nwse => 45.,
                Shape::Nesw => -45.,
                _ => 0.,
            };
            let (s, c) = angle.to_radians().sin_cos();
            let points = base.map(|(x, y)| {
                (
                    16. + (x - 16.) * c - (y - 16.) * s,
                    16. + (x - 16.) * s + (y - 16.) * c,
                )
            });
            polygon(&points)
        }
        Shape::Text => polygon(&[
            (10., 6.),
            (22., 6.),
            (22., 8.4),
            (17.4, 8.4),
            (17.4, 23.6),
            (22., 23.6),
            (22., 26.),
            (10., 26.),
            (10., 23.6),
            (14.6, 23.6),
            (14.6, 8.4),
            (10., 8.4),
        ]),
        Shape::Grab | Shape::Grabbing => {
            let mut p = PathBuilder::new();
            if shape == Shape::Grabbing {
                p.move_to(8., 14.);
                p.cubic_to(8., 11., 10., 10., 12., 11.);
                p.cubic_to(12., 7., 15., 7., 16., 10.);
                p.cubic_to(17., 6.5, 20., 8., 20., 11.);
                p.cubic_to(22., 8.5, 25., 10., 25., 14.);
                p.line_to(25., 19.);
                p.cubic_to(25., 24., 21., 27., 16., 27.);
                p.cubic_to(11., 27., 8., 24., 6., 19.);
                p.cubic_to(4., 15., 6., 13., 8., 14.);
            } else {
                p.move_to(8., 14.);
                p.line_to(8., 8.);
                p.cubic_to(8., 4.5, 11., 4.5, 11.5, 8.);
                p.line_to(11.5, 13.);
                p.line_to(12., 5.);
                p.cubic_to(12., 2., 15., 2., 15.5, 5.);
                p.line_to(15.5, 12.);
                p.line_to(16.3, 5.8);
                p.cubic_to(16.5, 3., 20., 3.5, 20., 6.5);
                p.line_to(20., 13.);
                p.line_to(21., 9.);
                p.cubic_to(22., 6., 25., 8., 25., 11.);
                p.line_to(25., 19.5);
                p.cubic_to(25., 24., 21.5, 27., 16.5, 27.);
                p.cubic_to(11., 27., 8., 23., 5., 18.);
                p.cubic_to(3., 14., 5.5, 12.5, 8., 14.);
            }
            p.close();
            p.finish().unwrap()
        }
        Shape::Pointer => {
            let mut p = PathBuilder::new();
            p.move_to(10.5, 16.);
            p.line_to(10.5, 5.5);
            p.cubic_to(10.5, 2.8, 14., 2.8, 14., 5.5);
            p.line_to(14., 13.);
            p.cubic_to(15., 10.5, 18., 10.5, 18.5, 13.);
            p.cubic_to(20., 11.5, 22., 12., 22.5, 14.);
            p.cubic_to(24., 13., 26., 14.5, 26., 17.);
            p.line_to(26., 20.);
            p.cubic_to(26., 25., 22.5, 28., 17.5, 28.);
            p.cubic_to(12., 28., 10., 24., 7., 20.);
            p.cubic_to(4.5, 16., 7., 13.5, 10.5, 16.);
            p.close();
            p.finish().unwrap()
        }
    }
}
fn color(r: u8, g: u8, b: u8, a: u8) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, a);
    paint.anti_alias = true;
    paint
}

fn raster(shape: Shape, scale: u32) -> Pixmap {
    let mut pm = Pixmap::new(CANVAS * scale, CANVAS * scale).unwrap();
    let shape_path = path(shape);
    let factor = scale as f32;
    let t = tiny_skia::Transform::from_scale(factor, factor);
    let shadow = tiny_skia::Transform::from_row(factor, 0., 0., factor, 0.7 * factor, 1.2 * factor);
    let stroke = |width| Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    pm.stroke_path(&shape_path, &color(0, 0, 0, 24), &stroke(3.5), shadow, None);
    pm.stroke_path(&shape_path, &color(0, 0, 0, 44), &stroke(2.5), shadow, None);
    let hand = matches!(shape, Shape::Grab | Shape::Grabbing | Shape::Pointer);
    // White outline and black core on pointer/resize/text. Hand is the
    // familiar outlined light glove, distinctly different from drag arrows.
    let outline = if hand {
        color(28, 28, 30, 255)
    } else {
        color(255, 255, 255, 255)
    };
    let inside = if hand {
        color(249, 249, 250, 255)
    } else {
        color(18, 18, 20, 255)
    };
    pm.stroke_path(
        &shape_path,
        &outline,
        &stroke(if hand { 1.65 } else { 1.8 }),
        t,
        None,
    );
    pm.fill_path(&shape_path, &inside, FillRule::Winding, t, None);
    pm
}

#[derive(Default)]
pub(crate) struct CursorAtlas {
    scale: u32,
    textures: HashMap<Shape, GlesTexture>,
}
impl CursorAtlas {
    pub fn prepare(
        &mut self,
        renderer: &mut GlesRenderer,
        scale: f64,
        icon: CursorIcon,
    ) -> Result<(), GlesError> {
        let scale = scale.ceil().clamp(1., 4.) as u32;
        if self.scale != scale {
            self.textures.clear();
            self.scale = scale;
        }
        let kind = Shape::of(icon);
        if !self.textures.contains_key(&kind) {
            let pm = raster(kind, scale);
            let tex = renderer.import_memory(
                pm.data(),
                Fourcc::Abgr8888,
                (pm.width() as i32, pm.height() as i32).into(),
                false,
            )?;
            self.textures.insert(kind, tex);
        }
        Ok(())
    }
    pub fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        pos: Point<f64, Logical>,
        scale: f64,
        size: Size<i32, Physical>,
        icon: CursorIcon,
    ) -> Result<(), GlesError> {
        let shape = Shape::of(icon);
        let Some(texture) = self.textures.get(&shape) else {
            return Ok(());
        };
        let (hx, hy) = shape.hotspot();
        // Place the design hotspot on the same physical pixel used for input,
        // rather than rounding the hotspot and pointer independently.
        let loc = Point::<f64, Logical>::from((pos.x - hx, pos.y - hy))
            .to_physical(scale)
            .to_i32_round();
        let side = (f64::from(CANVAS) * scale).round() as i32;
        if side <= 0 {
            return Ok(());
        }
        let dst = Rectangle::<i32, Physical>::new(loc, (side, side).into());
        let Some(clip) = dst.intersection(Rectangle::from_size(size)) else {
            return Ok(());
        };
        let ratio = f64::from(texture.size().w) / f64::from(side);
        let src = Rectangle::new(
            (
                f64::from(clip.loc.x - dst.loc.x) * ratio,
                f64::from(clip.loc.y - dst.loc.y) * ratio,
            )
                .into(),
            (
                f64::from(clip.size.w) * ratio,
                f64::from(clip.size.h) * ratio,
            )
                .into(),
        );
        Frame::render_texture_from_to(
            frame,
            texture,
            src,
            clip,
            &[Rectangle::from_size(clip.size)],
            &[],
            Transform::Normal,
            1.0,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arrow_preserves_real_hotspot_and_outline_at_one_and_two_x() {
        for scale in [1, 2] {
            let p = raster(Shape::Arrow, scale);
            assert_eq!((p.width(), p.height()), (32 * scale, 32 * scale));
            let core = p.pixel(7 * scale, 11 * scale).unwrap();
            assert!(core.alpha() > 240 && core.red() < 35);
            assert!(
                p.data()
                    .chunks_exact(4)
                    .any(|s| s[0] > 235 && s[1] > 235 && s[2] > 235 && s[3] > 240)
            );
            assert!(p.data().chunks_exact(4).any(|s| s[3] > 0 && s[3] < 240));
            assert!(p.pixel(31 * scale, 31 * scale).unwrap().alpha() == 0);
            assert_eq!(Shape::Arrow.hotspot(), (5., 4.));
            assert!(p.pixel(5 * scale, 4 * scale).unwrap().alpha() > 0);
        }
    }
    #[test]
    fn resize_directions_and_drag_are_distinct() {
        let shapes = [
            Shape::Ew,
            Shape::Ns,
            Shape::Nwse,
            Shape::Nesw,
            Shape::Grab,
            Shape::Grabbing,
            Shape::Text,
            Shape::Pointer,
        ];
        let all = shapes.map(|shape| raster(shape, 2));
        for i in 0..all.len() {
            for j in i + 1..all.len() {
                assert_ne!(all[i].data(), all[j].data());
            }
        }
        for shape in [
            Shape::Ew,
            Shape::Ns,
            Shape::Nwse,
            Shape::Nesw,
            Shape::Grabbing,
        ] {
            assert_eq!(shape.hotspot(), (16., 16.));
        }
    }
}
