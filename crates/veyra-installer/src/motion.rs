// Monotonic, bounded page transition. Cached native premultiplied frames;
// the settled target is returned unchanged. No idle timers.
use std::time::{Duration, Instant};
use veyra_ui::Pixmap;
pub const DURATION: Duration = Duration::from_millis(240);
pub struct Motion {
    pub from: Pixmap,
    pub start: Instant,
    pub forward: bool,
    pub frames: u32,
}
pub fn progress(elapsed: Duration) -> f32 {
    let t = (elapsed.as_secs_f32() / DURATION.as_secs_f32()).clamp(0., 1.);
    t * t * (3. - 2. * t)
}
pub fn compose(old: &Pixmap, new: &Pixmap, scale: u32, p: f32, forward: bool) -> Pixmap {
    if old.width() != new.width() || old.height() != new.height() || p >= 1. {
        return new.clone();
    }
    if p <= 0. {
        return old.clone();
    }
    let width = new.width() as usize;
    let height = new.height() as usize;
    let alpha = (p * 256.).round() as u16;
    let inv = 256 - alpha;
    let dir = if forward { 1isize } else { -1 };
    let old_dx = (14. * scale as f32 * p).round() as isize * dir;
    let new_dx = (14. * scale as f32 * (1. - p)).round() as isize * dir;
    let mut out = new.clone();
    let a = old.data();
    let b = new.data();
    let c = out.data_mut();
    #[inline]
    fn mix(out: &mut [u8], a: &[u8], b: &[u8], inv: u16, alpha: u16) {
        for ((d, &x), &y) in out.iter_mut().zip(a).zip(b) {
            *d = ((x as u16 * inv + y as u16 * alpha + 128) >> 8) as u8;
        }
    }
    let margin = 20 * scale as usize;
    for y in 0..height {
        let row = y * width * 4;
        if y >= 53 * scale as usize
            && y < height.saturating_sub(80 * scale as usize)
            && width > margin * 2
        {
            let left = margin * 4;
            let right = (width - margin) * 4;
            mix(
                &mut c[row..row + left],
                &a[row..row + left],
                &b[row..row + left],
                inv,
                alpha,
            );
            let ao = (left as isize + old_dx * 4) as usize;
            let bo = (left as isize - new_dx * 4) as usize;
            let len = right - left;
            mix(
                &mut c[row + left..row + right],
                &a[row + ao..row + ao + len],
                &b[row + bo..row + bo + len],
                inv,
                alpha,
            );
            let end = row + width * 4;
            mix(
                &mut c[row + right..end],
                &a[row + right..end],
                &b[row + right..end],
                inv,
                alpha,
            );
        } else {
            let end = row + width * 4;
            mix(&mut c[row..end], &a[row..end], &b[row..end], inv, alpha);
        }
    }
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_endpoints_and_intermediate() {
        let mut a = Pixmap::new(80, 150).unwrap();
        let mut b = a.clone();
        a.fill(tiny_skia::Color::from_rgba8(10, 20, 30, 255));
        b.fill(tiny_skia::Color::from_rgba8(210, 220, 230, 255));
        assert_eq!(compose(&a, &b, 1, 0., true).data(), a.data());
        assert_eq!(compose(&a, &b, 1, 1., true).data(), b.data());
        let m = compose(&a, &b, 1, 0.5, true);
        assert_eq!(&m.data()[0..4], &[110, 120, 130, 255]);
        assert_eq!(progress(Duration::ZERO), 0.);
        assert_eq!(progress(DURATION), 1.);
    }
}

// Intro: medallion grows into place with opacity, text follows.
// The final frame is byte-exact; the logo is the original vector rendered
// by view::hero, not a downloaded graphic.
pub const INTRO_DURATION: Duration = Duration::from_millis(800);
pub fn intro(target: &Pixmap, scale: u32, elapsed: Duration) -> Pixmap {
    use tiny_skia::{Color, FilterQuality, IntRect, Paint, PixmapPaint, Rect, Transform};
    let t = (elapsed.as_secs_f32() / INTRO_DURATION.as_secs_f32()).clamp(0., 1.);
    if t >= 1. {
        return target.clone();
    }
    let s = scale as f32;
    let w = target.width() as f32;
    let h = target.height() as f32;
    let top = ((h / s - 548.) / 2.).max(-12.);
    let (x, y, edge) = (w / 2. - 128. * s, (65. + top) * s, 256. * s);
    let Some(rect) =
        IntRect::from_xywh(x.round() as i32, y.round() as i32, edge as u32, edge as u32)
    else {
        return target.clone();
    };
    let Some(tile) = target.clone_rect(rect) else {
        return target.clone();
    };
    let text_y = (330. + top) * s;
    let text_h = 110. * s;
    let text_x = (w - 600. * s) / 2.;
    let Some(tr) = IntRect::from_xywh(
        text_x.round() as i32,
        text_y.round() as i32,
        (600. * s) as u32,
        text_h as u32,
    ) else {
        return target.clone();
    };
    let Some(text) = target.clone_rect(tr) else {
        return target.clone();
    };
    let mut out = target.clone();
    let idx = ((60. * s) as usize * target.width() as usize + (24. * s) as usize) * 4;
    let data = target.data();
    let bg = Color::from_rgba8(data[idx], data[idx + 1], data[idx + 2], 255);
    let mut paint = Paint::default();
    paint.set_color(bg);
    out.fill_rect(
        Rect::from_xywh(x, y, edge, edge).unwrap(),
        &paint,
        Transform::identity(),
        None,
    );
    out.fill_rect(
        Rect::from_xywh(text_x, text_y, 600. * s, text_h).unwrap(),
        &paint,
        Transform::identity(),
        None,
    );
    let eased = 1. - (1. - t).powi(3);
    let k = 0.88 + 0.12 * eased;
    let offs = edge * (1. - k) / 2.;
    let p = PixmapPaint {
        opacity: eased,
        quality: FilterQuality::Bilinear,
        ..Default::default()
    };
    out.draw_pixmap(
        0,
        0,
        tile.as_ref(),
        &p,
        Transform::from_scale(k, k).post_translate(x + offs, y + offs),
        None,
    );
    let f = ((t - 0.15) / 0.85).clamp(0., 1.);
    let p = PixmapPaint {
        opacity: f * f * (3. - 2. * f),
        ..Default::default()
    };
    out.draw_pixmap(
        text_x.round() as i32,
        text_y.round() as i32,
        text.as_ref(),
        &p,
        Transform::identity(),
        None,
    );
    out
}
