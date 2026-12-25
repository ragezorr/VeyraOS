//! Shared desktop topbar menu optics. Control Center and context menus deliberately do not use this dark coat.
use crate::svg_rect;
use tiny_skia::{Color, FillRule, Paint, Stroke, Transform};
use veyra_ui::{Ink, Pixmap, rgb};

// The released dark Golden Gate screenshots show graphite surfaces that
// attenuate a bright background, not the former V41 transparent brown
// app-menu lift. This is our measured adaptive tint, not Apple constants.
pub(super) const DARK_MENU_COAT: u32=0x12161c;
pub(super) const DARK_MENU_OPACITY:u8=230;
pub(super) const DARK_MENU_PRIMARY:u32=0xf4f5f7;
pub(super) const DARK_MENU_SECONDARY:u32=0xa3aab4;
pub(super) const DARK_MENU_DISABLED:u32=0x787e88;
pub(super) const DARK_MENU_RULE:u32=0xc6ced8;
pub(super) const DARK_MENU_RULE_ALPHA:u8=32;
pub(super) const DARK_MENU_EDGE:u32=0xb7c0cd;
pub(super) const DARK_MENU_EDGE_ALPHA:u8=31;


pub const fn status_popup_radius(dark: bool) -> f32 {
    if dark { 16. } else { 15. }
}

/// Logical blur radius, saturation, and brightness of the real scene behind the coat.
pub const fn status_popup_backdrop(dark: bool) -> (f32, f32, f32) {
    if dark {
        (22., 1.20, 0.83)
    } else {
        (20., 1.25, 1.06)
    }
}

/// Primary and secondary text on the shared status menu material.
pub(super) fn status_popup_text_inks(dark: bool) -> (Ink, Ink) {
    if dark {
        (rgb(DARK_MENU_PRIMARY), rgb(DARK_MENU_SECONDARY))
    } else {
        // Preserve the denser secondary ink from light Wi-Fi for legibility.
        (rgb(0x202227), rgb(0x374454))
    }
}

pub(super) fn paint_status_popup_surface(
    pix: &mut Pixmap,
    pos: f32,
    w: f32,
    h: f32,
    scale: u32,
    dark: bool,
) -> Option<()> {
    if dark {
        paint_dark(pix, pos, w, h, scale)
    } else {
        paint_light(pix, pos, w, h, scale)
    }
}

fn paint_dark(pix: &mut Pixmap, pos: f32, w: f32, h: f32, scale: u32) -> Option<()> {
    let k = scale as f32;
    let transform = Transform::from_scale(k, k);
    {
        let pitch = pix.width() as usize;
        let radius = status_popup_radius(true);
        let (wide_sigma, wide_alpha, tight_alpha) = (8.5, 0.19, 0.10);
        let dist = |x: f32, y: f32, offset: f32| {
            let x = (x - pos - w / 2.).abs() - (w / 2. - radius);
            let y = (y - pos - h / 2. - offset).abs() - (h / 2. - radius);
            x.max(0.).hypot(y.max(0.)) + x.max(y).min(0.) - radius
        };
        let soften = |d: f32, sigma: f32| {
            let t = (0.5 - d / (6. * sigma)).clamp(0., 1.);
            let a = t * t * (3. - 2. * t);
            a * a * (3. - 2. * a)
        };
        for (i, pixel) in pix.data_mut().chunks_exact_mut(4).enumerate() {
            let x = ((i % pitch) as f32 + 0.5) / k;
            let y = ((i / pitch) as f32 + 0.5) / k;
            let a = wide_alpha * soften(dist(x, y, 5.), wide_sigma);
            let b = tight_alpha * soften(dist(x, y, 1.), 1.5);
            let outside = (0.5 + dist(x, y, 0.) * k).clamp(0., 1.);
            let alpha = ((a + b - a * b) * outside * 255.).round() as u8;
            pixel.copy_from_slice(&[0, 0, 0, alpha]);
        }
        let mut fill = Paint::default();
        let [r,g,b]=rgb(DARK_MENU_COAT);
        fill.set_color(Color::from_rgba8(r,g,b,DARK_MENU_OPACITY));
        pix.fill_path(
            &svg_rect(pos, pos, w, h, radius)?,
            &fill,
            FillRule::Winding,
            transform,
            None,
        );
        let mut rim = Paint::default();
        let [r,g,b]=rgb(DARK_MENU_EDGE);
        rim.set_color(Color::from_rgba8(r,g,b,DARK_MENU_EDGE_ALPHA));
        pix.stroke_path(
            &svg_rect(pos + 0.5, pos + 0.5, w - 1., h - 1., radius - 0.5)?,
            &rim,
            &Stroke::default(),
            transform,
            None,
        );
    }
    Some(())
}

fn paint_light(pix: &mut Pixmap, pos: f32, w: f32, h: f32, scale: u32) -> Option<()> {
    let (x0, y0) = (pos, pos);
    let k = scale as f32;
    let stride = pix.width() as usize;
    let radius = status_popup_radius(false);
    let dist = |x: f32, y: f32| {
        let dx = (x - w / 2.).abs() - (w / 2. - radius);
        let dy = (y - h / 2.).abs() - (h / 2. - radius);
        dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - radius
    };
    let (top, bottom) = (rgb(0xf6fbff), rgb(0xeef7fc));
    let (top_alpha, bottom_alpha) = (0.78, 0.69);
    let edge = Color::from_rgba8(239, 249, 255, 136);
    let shadow = rgb(0x101d34);
    // The compositor supplies rounded live blur beneath this coat; this layer
    // itself uses the V41 gradient and a localized soft cast shadow.
    for (i, px) in pix.data_mut().chunks_exact_mut(4).enumerate() {
        let x = ((i % stride) as f32 + 0.5) / k - x0;
        let y = ((i / stride) as f32 + 0.5) / k - y0;
        let d = dist(x, y);
        let cov = (0.5 - d * k).clamp(0., 1.);
        let t = (0.4 * x / w + 0.6 * y / h).clamp(0., 1.);
        let a = cov * (top_alpha * (1. - t) + bottom_alpha * t);
        let s = (0.5 - dist(x, y - 6.) / 49.).clamp(0., 1.);
        let s = s * s * (3. - 2. * s);
        let sh = s * s * (3. - 2. * s) * (1. - cov) * 0.19;
        for j in 0..3 {
            let tint = f32::from(top[j]) * (1. - t) + f32::from(bottom[j]) * t;
            px[j] = (a * tint + (1. - a) * sh * f32::from(shadow[j])).round() as u8;
        }
        px[3] = ((a + (1. - a) * sh) * 255.).round() as u8;
    }
    {
        let mut paint = Paint::default();
        paint.set_color(edge);
        pix.stroke_path(
            &svg_rect(x0 + 0.5, y0 + 0.5, w - 1., h - 1., radius - 0.5)?,
            &paint,
            &Stroke::default(),
            Transform::from_scale(k, k),
            None,
        );
    }

    Some(())
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn graphite_tint_darkens_bright_scene_and_keeps_bounded_transmission(){
        for scale in [1,2]{
            let mut surface=Pixmap::new(160*scale,110*scale).unwrap();
            paint_status_popup_surface(&mut surface,24.,110.,60.,scale,true).unwrap();
            let rgba=surface.pixel(75*scale,50*scale).unwrap();
            assert_eq!(rgba.alpha(),DARK_MENU_OPACITY);
            let mut values=Vec::new();
            for bg in [[10,12,18],[140,120,90],[248,250,255]]{
                let mut target=Pixmap::new(surface.width(),surface.height()).unwrap();
                target.fill(Color::from_rgba8(bg[0],bg[1],bg[2],255));
                target.draw_pixmap(0,0,surface.as_ref(),&tiny_skia::PixmapPaint::default(),Transform::identity(),None);
                let pixel=target.pixel(75*scale,50*scale).unwrap();
                assert!(pixel.red()<43&&pixel.green()<47&&pixel.blue()<52,"overexposed tint {pixel:?}");
                assert!(pixel.alpha()==255);
                values.push(pixel.red());
            }
            assert!(values[2]>values[0]+15,"material flattened into an opaque fill");
        }
    }
}
