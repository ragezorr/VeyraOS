//! Shared window control artwork, drawn in logical pixels and independent of font assets.
use super::{Box2, ChromeHit, Ink, Painter, rgb};
use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, Stroke, Transform};

const CENTER_X: f32 = 19.;
pub(super) const CENTER_Y: f32 = 26.;
const PITCH: f32 = 23.;
const RADIUS: f32 = 7.;

/// Logical center of the green window control (shared compositor anchor).
pub const fn green_window_control_center() -> (i32, i32) {
    ((CENTER_X + 2. * PITCH) as i32, CENTER_Y as i32)
}

pub(super) fn hit_bounds(index: usize, center_y: f32) -> Box2 {
    // Preserve the generous click/drag margin while aligning each target with
    // the wider new spacing. The first center and header baseline do not move.
    Box2::at(
        CENTER_X + PITCH * index as f32 - PITCH / 2.,
        center_y - 12.,
        PITCH,
        24.,
    )
}

#[derive(Clone, Copy)]
pub struct WindowLightState {
    pub dark: bool,
    pub active: bool,
    pub hover: Option<ChromeHit>,
    pub maximized: bool,
}

#[derive(Clone, Copy)]
struct Glass {
    fill: [u32; 3],
    side: u32,
    glint: u32,
    glyph: u32,
}

const LIGHT: [Glass; 3] = [
    Glass {
        fill: [0xfa7066, 0xf77c74, 0xf68b83],
        side: 0xb83029,
        glint: 0xffd5ca,
        glyph: 0x92201a,
    },
    Glass {
        fill: [0xfbb925, 0xfdc937, 0xfcd345],
        side: 0xaa5300,
        glint: 0xfff099,
        glyph: 0x97510b,
    },
    Glass {
        fill: [0x61cf2e, 0x81d55b, 0x98da78],
        side: 0x258205,
        glint: 0xd1f1a6,
        glyph: 0x27610f,
    },
];
const DARK: [Glass; 3] = [
    Glass {
        fill: [0xf76759, 0xf45448, 0xf4655a],
        side: 0xbb362b,
        glint: 0xffded4,
        glyph: 0x961a10,
    },
    Glass {
        fill: [0xfbbd0d, 0xfbb400, 0xfbd029],
        side: 0xb36300,
        glint: 0xfff2aa,
        glyph: 0xa63900,
    },
    Glass {
        fill: [0x0dc300, 0x00bc00, 0x30c722],
        side: 0x008400,
        glint: 0xc7ffa8,
        glyph: 0x176805,
    },
];
const NEUTRAL_LIGHT: Glass = Glass {
    fill: [0xeaebef, 0xeaebef, 0xe7e8eb],
    side: 0xa4a6ae,
    glint: 0xffffff,
    glyph: 0x37373b,
};
const NEUTRAL_DARK: Glass = Glass {
    fill: [0x505050, 0x484848, 0x444444],
    side: 0x373737,
    glint: 0xb7b7b7,
    glyph: 0xc1c1c1,
};

fn lerp(a: Ink, b: Ink, t: f32) -> Ink {
    std::array::from_fn(|i| {
        (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * t).round() as u8
    })
}

impl Painter<'_> {
    pub fn window_lights(&mut self, state: WindowLightState) {
        self.available_window_lights(state, [true; 3], CENTER_Y);
    }

    pub(crate) fn available_window_lights(
        &mut self,
        state: WindowLightState,
        available: [bool; 3],
        center_y: f32,
    ) {
        let group_hover = ChromeHit::LIGHTS
            .into_iter()
            .zip(available)
            .any(|(hit, shown)| shown && state.hover == Some(hit));
        for (i, control) in ChromeHit::LIGHTS.into_iter().enumerate() {
            if !available[i] {
                continue;
            }
            self.light_at(
                (CENTER_X + PITCH * i as f32, center_y),
                control,
                state,
                group_hover,
            );
        }
    }

    /// Accessory windows have only this real control (no decorative fake
    /// minimize or maximize buttons). Shares the titlebar's circle and X.
    pub fn close_light_at(&mut self, x: f32, y: f32, dark: bool, hover: bool) {
        self.light_at(
            (x, y),
            ChromeHit::Close,
            WindowLightState {
                dark,
                active: true,
                hover: None,
                maximized: false,
            },
            hover,
        );
    }

    fn light_at(
        &mut self,
        (x, y): (f32, f32),
        control: ChromeHit,
        state: WindowLightState,
        glyph: bool,
    ) {
        let index = match control {
            ChromeHit::Close => 0,
            ChromeHit::Minimize => 1,
            ChromeHit::Maximize => 2,
            ChromeHit::Drag => return,
        };
        let material = match (state.dark, state.active || glyph) {
            (true, true) => DARK[index],
            (false, true) => LIGHT[index],
            (true, false) => NEUTRAL_DARK,
            (false, false) => NEUTRAL_LIGHT,
        };
        self.light_disk(x, y, material, state.dark);
        if glyph {
            self.light_glyph(x, y, control, rgb(material.glyph), state.maximized);
        }
    }

    fn light_disk(&mut self, cx: f32, cy: f32, material: Glass, dark: bool) {
        let scale = self.scale;
        let width = self.image.width() as usize;
        let height = self.image.height() as usize;
        let data = self.image.data_mut();
        let extent = RADIUS + 2.;
        let spans = |center: f32, limit: usize| {
            (((center - extent) * scale).floor() as usize).min(limit)
                ..(((center + extent) * scale).ceil() as usize).min(limit)
        };
        let fill = material.fill.map(rgb);
        for py in spans(cy, height) {
            let y = (py as f32 + 0.5) / scale - cy;
            let v = y / RADIUS;
            for px in spans(cx, width) {
                let x = (px as f32 + 0.5) / scale - cx;
                let distance = x.hypot(y);
                let coverage = ((RADIUS - distance) * scale + 0.5).clamp(0., 1.);
                let drop = ((RADIUS + 1.25 - x.hypot(y - 0.8)) / 2.25).clamp(0., 1.)
                    * if dark { 0.16 } else { 0.085 }
                    * (1. - coverage);
                if coverage == 0. && drop == 0. {
                    continue;
                }
                let base = if v < 0. {
                    lerp(fill[1], fill[0], (-v).min(1.))
                } else {
                    lerp(fill[1], fill[2], v.min(1.))
                };
                let special = (distance - (RADIUS - 1.35)).clamp(0., 1.);
                let inv_r = distance.max(1.).recip();
                let side = (x * inv_r).powi(6) * special * if dark { 0.52 } else { 0.82 };
                let apex = (y * inv_r).powi(8) * special * if dark { 0.92 } else { 0.42 };
                let lens = lerp(
                    lerp(base, rgb(material.side), side),
                    rgb(material.glint),
                    apex,
                );
                let idx = (py * width + px) * 4;
                for channel in 0..3 {
                    data[idx + channel] = (f32::from(lens[channel]) * coverage
                        + f32::from(data[idx + channel]) * (1. - drop) * (1. - coverage))
                        .round() as u8;
                }
                data[idx + 3] =
                    (255. * coverage + f32::from(data[idx + 3]) * (1. - coverage)).round() as u8;
            }
        }
    }

    fn light_glyph(&mut self, x: f32, y: f32, control: ChromeHit, ink: Ink, maximized: bool) {
        let mut path = PathBuilder::new();
        let segment = |path: &mut PathBuilder, (ax, ay), (bx, by)| {
            path.move_to(x + ax, y + ay);
            path.line_to(x + bx, y + by);
        };
        match control {
            ChromeHit::Close => {
                segment(&mut path, (-2.55, -2.55), (2.55, 2.55));
                segment(&mut path, (2.55, -2.55), (-2.55, 2.55));
            }
            ChromeHit::Minimize => segment(&mut path, (-3.1, 0.), (3.1, 0.)),
            ChromeHit::Maximize => {
                // Two compact, filled opposing corners, separated by a clean
                // rising diagonal. Never rely on a text font's arrow glyph.
                let points = if maximized {
                    [(-0.55, -0.55), (-0.55, -3.2), (-3.2, -0.55)]
                } else {
                    [(-3.2, -3.2), (2.05, -3.2), (-3.2, 2.05)]
                };
                for dir in [1., -1.] {
                    path.move_to(x + dir * points[0].0, y + dir * points[0].1);
                    for (px, py) in points.into_iter().skip(1) {
                        path.line_to(x + dir * px, y + dir * py);
                    }
                    path.close();
                }
            }
            ChromeHit::Drag => return,
        }
        let Some(path) = path.finish() else { return };
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(ink[0], ink[1], ink[2], 255));
        let scale = Transform::from_scale(self.scale, self.scale);
        if control == ChromeHit::Maximize {
            self.image
                .fill_path(&path, &paint, FillRule::Winding, scale, None);
        } else {
            self.image.stroke_path(
                &path,
                &paint,
                &Stroke {
                    width: 1.8,
                    line_cap: LineCap::Round,
                    ..Stroke::default()
                },
                scale,
                None,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Fonts;

    #[test]
    fn glass_traffic_lights_reveal_all_vectors_in_both_themes_and_scales() {
        let fonts = Fonts::bundled().unwrap();
        for scale in [1, 2] {
            for dark in [false, true] {
                let render = |active, hover, maximized| {
                    let mut p = Painter::new(90, 53, scale, &fonts).unwrap();
                    p.fill(
                        Box2::at(0., 0., 90., 53.),
                        0.,
                        rgb(if dark { 0x252525 } else { 0xf2f2f2 }),
                    );
                    p.window_lights(WindowLightState {
                        dark,
                        active,
                        hover,
                        maximized,
                    });
                    p.finish()
                };
                let idle = render(true, None, false);
                let hover = render(true, Some(ChromeHit::Close), false);
                let inactive = render(false, None, false);
                let restored = render(true, Some(ChromeHit::Close), true);
                let area = |p: &super::super::Pixmap, i| {
                    let x = (CENTER_X + i as f32 * PITCH) as u32 * scale;
                    let y = CENTER_Y as u32 * scale;
                    (y - 4 * scale..y + 4 * scale)
                        .flat_map(|py| {
                            (x - 4 * scale..x + 4 * scale).map(move |px| p.pixel(px, py).unwrap())
                        })
                        .collect::<Vec<_>>()
                };
                for i in 0..3 {
                    assert_ne!(area(&idle, i), area(&hover, i));
                    assert_ne!(area(&inactive, i), area(&idle, i));
                    assert_eq!(
                        area(&hover, i),
                        area(&render(false, Some(ChromeHit::Minimize), false), i)
                    );
                }
                assert_eq!(area(&hover, 0), area(&restored, 0));
                assert_eq!(area(&hover, 1), area(&restored, 1));
                assert_ne!(area(&hover, 2), area(&restored, 2));
                assert_eq!(
                    idle.data(),
                    render(true, Some(ChromeHit::Drag), false).data()
                );
            }
        }
    }
}
