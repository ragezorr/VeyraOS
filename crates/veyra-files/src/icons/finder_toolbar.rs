//! Native path transcription from the pinned V41 Files toolbar SVG, not app art.
use super::{circle, fill, path, rgba, rounded, stroke};
use tiny_skia::{Color, Pixmap, PixmapPaint, Transform};
use veyra_ui::{Box2, Ink, Painter};

#[derive(Clone, Copy)]
pub enum Glyph {
    Back,
    Forward,
    Search,
    Preview,
    More,
    List,
    Grid,
    Column,
    Gallery,
    Sort,
    Tag,
    ChevronDown,
}

/// Draw the complete 24×24 source SVG into a centered square viewport.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    p: &mut Painter<'_>,
    center_x: f32,
    center_y: f32,
    size: f32,
    scale: u32,
    glyph: Glyph,
    ink: Ink,
    opacity: f32,
) {
    let scale = scale as f32;
    let k = size * scale / 24.;
    let t = Transform::from_row(
        k,
        0.,
        0.,
        k,
        center_x * scale - 12. * k,
        center_y * scale - 12. * k,
    );
    let c = Color::from_rgba8(
        ink[0],
        ink[1],
        ink[2],
        (opacity.clamp(0., 1.) * 255.).round() as u8,
    );
    let px = p.pixmap_mut();
    let outline = |px: &mut Pixmap, shape: &tiny_skia::Path| stroke(px, shape, c, 1.65, true, t);
    match glyph {
        Glyph::Back | Glyph::Forward => {
            let (outer, inner) = if matches!(glyph, Glyph::Back) {
                (15., 8.)
            } else {
                (9., 16.)
            };
            outline(
                px,
                &path(|p| {
                    p.move_to(outer, 5.);
                    p.line_to(inner, 12.);
                    p.line_to(outer, 19.);
                }),
            );
        }
        Glyph::Search => {
            outline(
                px,
                &path(|p| {
                    p.push_circle(10., 10., 6.);
                    p.move_to(14.5, 14.5);
                    p.line_to(19.5, 19.5);
                }),
            );
        }
        Glyph::Preview => {
            outline(px, &rounded(3., 4., 18., 16., 2.));
            outline(px, &circle(9., 9., 1.4));
            outline(
                px,
                &path(|p| {
                    p.move_to(4., 17.);
                    p.line_to(9., 13.);
                    p.line_to(12., 15.);
                    p.line_to(16., 10.);
                    p.line_to(20., 15.);
                }),
            );
        }
        Glyph::More => {
            // V41 fills each circle and inherits the same monochrome 1.65 stroke.
            for x in [4., 12., 20.] {
                fill(px, &circle(x, 12., 1. + 1.65 / 2.), c, t);
            }
        }
        Glyph::List => {
            outline(
                px,
                &path(|p| {
                    for y in [5., 12., 19.] {
                        p.move_to(8., y);
                        p.line_to(21., y);
                        p.move_to(3., y);
                        p.line_to(4., y);
                    }
                }),
            );
        }
        Glyph::Grid => {
            for x in [3., 14.] {
                for y in [3., 14.] {
                    outline(px, &rounded(x, y, 7., 7., 1.));
                }
            }
        }
        Glyph::Column => {
            outline(px, &rounded(3., 4., 18., 16., 2.));
            outline(px, &path(|p| {
                for x in [9., 15.] { p.move_to(x, 4.); p.line_to(x, 20.); }
            }));
        }
        Glyph::Gallery => {
            outline(px, &rounded(3., 4., 18., 11., 1.7));
            for x in [3., 10., 17.] {
                outline(px, &rounded(x, 18., 4., 3., 0.6));
            }
        }
        Glyph::Sort => {
            // Arrange / Group: two actual groups, with a header above each.
            // Same monochrome stroke and optical viewport as the view icons.
            outline(px, &path(|p| {
                for y in [3.5, 14.] { p.move_to(2.5, y); p.line_to(21.5, y); }
            }));
            for y in [6.5, 17.] {
                for x in [3., 10., 17.] {
                    outline(px, &rounded(x, y, 4., 4., 0.8));
                }
            }
        }
        Glyph::ChevronDown => {
            outline(px,&path(|p|{p.move_to(5.,9.);p.line_to(12.,16.);p.line_to(19.,9.);}));
        }
        Glyph::Tag => {
            outline(px, &path(|p| {
                p.move_to(3., 12.); p.line_to(12., 3.); p.line_to(20., 3.);
                p.line_to(21., 4.); p.line_to(21., 12.); p.line_to(12., 21.);
                p.close();
            }));
            fill(px, &circle(16.5, 7.5, 1.4), c, t);
        }
    }
}

fn paint_folder(px: &mut Pixmap, t: Transform) {
    // CSS URL's path: M3 6a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v10
    // a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z.
    let k = 2. * 0.5522848;
    let shell = path(|p| {
        p.move_to(3., 6.);
        p.cubic_to(3., 6. - k, 5. - k, 4., 5., 4.);
        p.line_to(9., 4.);
        p.line_to(11., 6.);
        p.line_to(19., 6.);
        p.cubic_to(19. + k, 6., 21., 8. - k, 21., 8.);
        p.line_to(21., 18.);
        p.cubic_to(21., 18. + k, 19. + k, 20., 19., 20.);
        p.line_to(5., 20.);
        p.cubic_to(5. - k, 20., 3., 18. + k, 3., 18.);
        p.close();
    });
    fill(px, &shell, rgba(0x5db7ea, 255), t);
    stroke(px, &shell, rgba(0x3590c5, 255), 1.2, false, t);
    let crease = path(|p| {
        p.move_to(4., 9.);
        p.line_to(20., 9.);
    });
    stroke(px, &crease, rgba(0xc3eaff, 255), 1.15, false, t);
}

/// Paint the title's CSS ::before image, respecting its 16×12 contained viewport.
pub fn folder_badge(p: &mut Painter<'_>, bounds: Box2, scale: u32, active: bool) {
    let scale = scale as f32;
    let (x, y) = (bounds.x * scale, bounds.y * scale);
    let (w, h) = (bounds.w * scale, bounds.h * scale);
    let (ix, iy) = (x.floor(), y.floor());
    let k = w.min(h) / 24.;
    let pixel_w = ((x + w).ceil() - ix) as u32;
    let pixel_h = ((y + h).ceil() - iy) as u32;
    let Some(mut layer) = Pixmap::new(pixel_w, pixel_h) else {
        return;
    };
    let t = Transform::from_row(
        k,
        0.,
        0.,
        k,
        x - ix + (w - 24. * k) / 2.,
        y - iy + (h - 24. * k) / 2.,
    );
    paint_folder(&mut layer, t);
    p.pixmap_mut().draw_pixmap(
        ix as i32,
        iy as i32,
        layer.as_ref(),
        &PixmapPaint {
            opacity: if active { 0.92 } else { 0.62 },
            ..PixmapPaint::default()
        },
        Transform::identity(),
        None,
    );
}
