//! Shape-aware presentation of **already resolved** application artwork.
//!
//! This module does not identify applications, read a theme, load files, or
//! modify a source asset. The trusted caller supplies a bounded premultiplied
//! pixmap. Do not use this on arbitrary notification content images.
//!
//! The 824/1024 body is the measured macOS icon canvas proportion; the
//! neutral plate approximates the white/frosted automatic legacy wrapping
//! shown by Apple (WWDC25/220, Photo Booth example). A curated modern icon
//! and its authored shadow are not re-plated or recolored.
use crate::Pixmap;

pub const BODY_FRACTION: f32 = 824. / 1024.;
/// Max dimension of an irregular brand silhouette relative to its plate.
/// The source legacy-wrapping example's combined artwork spans ~83%; leave
/// a little more optically safe margin for arbitrary non-square marks.
pub const LOGO_FRACTION: f32 = 0.79;
const MAX_SOURCE_SIDE: u32 = 1024;
const MAX_OUTPUT_SIDE: u32 = 512;
// Continuous corner sampled from the macOS27 Beta5 exported Finder alpha
// contour, normalized to its 824px body. The official auto-wrap preview
// independently has the same broad shape. This is geometry, not Apple art.
// Pixel centers have .5 offset. Monotone interpolation + coverage yields
// the continuous corner instead of a classical circular radius.
const CORNER_CONTOUR: [(f32, f32); 24] = [
    (0., 270.),
    (0.5, 250.),
    (1.5, 223.),
    (2.5, 208.),
    (5.5, 181.),
    (10.5, 155.),
    (15.5, 137.),
    (20.5, 124.),
    (30.5, 104.),
    (40.5, 88.),
    (50.5, 75.),
    (60.5, 65.),
    (70.5, 55.),
    (80.5, 47.),
    (90.5, 39.),
    (100.5, 33.),
    (120.5, 22.),
    (140.5, 14.),
    (160.5, 9.),
    (180.5, 6.),
    (200.5, 3.),
    (220.5, 2.),
    (240.5, 1.),
    (260.5, 0.),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExternalIconShape {
    /// A filled rounded tile (possibly with an authored transparent gutter
    /// and natural shadow); retain existing artwork, never add a second plate.
    RoundedTile,
    /// A genuinely filled, sharp square (including cropped white-backed
    /// artwork). Normalize its own body using the rounded mask, no new plate.
    SquareTile,
    /// A floating logo, circle, diamond, letter, hollow mark, or non-square art.
    Logo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Bounds {
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
}
impl Bounds {
    fn whole(w: u32, h: u32) -> Self {
        Self {
            x0: 0,
            y0: 0,
            x1: w,
            y1: h,
        }
    }
    fn width(self) -> u32 {
        self.x1 - self.x0
    }
    fn height(self) -> u32 {
        self.y1 - self.y0
    }
    fn longest(self) -> f32 {
        self.width().max(self.height()) as f32
    }
    fn center(self) -> (f32, f32) {
        (
            (self.x0 as f32 + self.x1 as f32) * 0.5,
            (self.y0 as f32 + self.y1 as f32) * 0.5,
        )
    }
    fn contains(self, x: u32, y: u32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }
    fn expand(self, n: u32, w: u32, h: u32) -> Self {
        Self {
            x0: self.x0.saturating_sub(n),
            y0: self.y0.saturating_sub(n),
            x1: self.x1.saturating_add(n).min(w),
            y1: self.y1.saturating_add(n).min(h),
        }
    }
    fn intersection(self, other: Self) -> Option<Self> {
        let b = Self {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        };
        (b.x0 < b.x1 && b.y0 < b.y1).then_some(b)
    }
}

#[derive(Clone, Copy, Debug)]
struct Analysis {
    shape: ExternalIconShape,
    body: Bounds,
    visible: Bounds,
    max_alpha: u8,
}
fn alpha_bbox(source: &Pixmap, threshold: u8) -> Option<Bounds> {
    let w = source.width();
    let h = source.height();
    let mut b = Bounds {
        x0: w,
        y0: h,
        x1: 0,
        y1: 0,
    };
    for (i, p) in source.data().chunks_exact(4).enumerate() {
        if p[3] < threshold {
            continue;
        }
        let x = (i % w as usize) as u32;
        let y = (i / w as usize) as u32;
        b.x0 = b.x0.min(x);
        b.y0 = b.y0.min(y);
        b.x1 = b.x1.max(x + 1);
        b.y1 = b.y1.max(y + 1);
    }
    (b.x0 < b.x1 && b.y0 < b.y1).then_some(b)
}
fn occupancy(source: &Pixmap, b: Bounds, threshold: u8, region: [f32; 4]) -> f32 {
    let [x0, y0, x1, y1] = region;
    let stride = source.width() as usize * 4;
    let mut opaque = 0_u32;
    let mut total = 0_u32;
    // Evaluate normalized pixel-center positions relative to the *whole
    // silhouette*, not the source's arbitrary transparent canvas.
    for y in b.y0..b.y1 {
        let fy = (y as f32 + 0.5 - b.y0 as f32) / b.height() as f32;
        if fy < y0 || fy >= y1 {
            continue;
        }
        for x in b.x0..b.x1 {
            let fx = (x as f32 + 0.5 - b.x0 as f32) / b.width() as f32;
            if fx < x0 || fx >= x1 {
                continue;
            }
            let alpha = source.data()[y as usize * stride + x as usize * 4 + 3];
            opaque += u32::from(alpha >= threshold);
            total += 1;
        }
    }
    if total == 0 {
        // Very small real icons may have no center in a narrow sampling
        // region. Fall back to the nearest pixel, not invented occupancy.
        let x = (b.x0 as f32 + (x0 + x1) * 0.5 * b.width() as f32).floor() as u32;
        let y = (b.y0 as f32 + (y0 + y1) * 0.5 * b.height() as f32).floor() as u32;
        let a = source.data()[y.min(b.y1 - 1) as usize * stride + x.min(b.x1 - 1) as usize * 4 + 3];
        return f32::from(a >= threshold);
    }
    opaque as f32 / total as f32
}

fn analyze(source: &Pixmap) -> Option<Analysis> {
    if source.width() > MAX_SOURCE_SIDE || source.height() > MAX_SOURCE_SIDE {
        return None;
    }
    let mut max_alpha = 0;
    for p in source.data().chunks_exact(4) {
        // A Pixmap can also be populated via data_mut. Reject malformed
        // premultiplication rather than creating colored fringes on a plate.
        if p[..3].iter().any(|&c| c > p[3]) {
            return None;
        }
        max_alpha = max_alpha.max(p[3]);
    }
    if max_alpha == 0 {
        return None;
    }
    let threshold = ((u16::from(max_alpha) * 60).div_ceil(100) as u8).max(1);
    let body = alpha_bbox(source, threshold)?;
    let visible = alpha_bbox(source, 1)?;
    let aspect = body.width() as f32 / body.height() as f32;
    let mut shape = ExternalIconShape::Logo;
    if (0.92..=1.087).contains(&aspect) && max_alpha >= 160 {
        let cover = occupancy(source, body, threshold, [0., 0., 1., 1.]);
        let core = occupancy(source, body, threshold, [0.2, 0.2, 0.8, 0.8]);
        // Real squircle edges are almost flat. Filled circles/diamonds,
        // hollow letters and other marks cannot pass both fill and ALL
        // four central edge strips even when their bounding box is square.
        let edges = [
            [0.00, 0.23, 0.07, 0.77],
            [0.93, 0.23, 1.00, 0.77],
            [0.23, 0.00, 0.77, 0.07],
            [0.23, 0.93, 0.77, 1.00],
        ];
        if cover >= 0.86
            && core >= 0.90
            && edges
                .into_iter()
                .all(|r| occupancy(source, body, threshold, r) >= 0.88)
        {
            let corners = [
                [0., 0., 0.08, 0.08],
                [0.92, 0., 1., 0.08],
                [0., 0.92, 0.08, 1.],
                [0.92, 0.92, 1., 1.],
            ]
            .map(|r| occupancy(source, body, threshold, r));
            let curved = corners.iter().filter(|&&c| c < 0.43).count() >= 3
                && corners.iter().all(|&c| c < 0.72);
            if curved {
                shape = ExternalIconShape::RoundedTile;
            } else if corners.iter().all(|&c| c > 0.78) || cover >= 0.94 {
                shape = ExternalIconShape::SquareTile;
            }
        }
    }
    Some(Analysis {
        shape,
        body,
        visible,
        max_alpha,
    })
}

/// Classification has no dependency on filename, app identity, or RGB hue.
pub fn classify_external_icon(source: &Pixmap) -> Option<ExternalIconShape> {
    Some(analyze(source)?.shape)
}

/// Fit artwork from an explicitly selected, curated theme to the common
/// application canvas. A theme owns its silhouette (including non-square
/// marks), colors, gutter and shadow: never synthesize another background.
pub fn normalize_authored_theme_icon(source: &Pixmap, side: u32) -> Option<Pixmap> {
    if !(8..=MAX_OUTPUT_SIDE).contains(&side) {
        return None;
    }
    fit_authored_canvas(source, side, &analyze(source)?)
}

fn fit_authored_canvas(source: &Pixmap, side: u32, a: &Analysis) -> Option<Pixmap> {
    let s = side as f32;
    let body = s * BODY_FRACTION;
    let center = s * 0.5;
    let (cx, cy) = a.body.center();
    let w = source.width() as f32;
    let h = source.height() as f32;
    let canonical = source.width() == source.height()
        && (a.body.longest() / w - BODY_FRACTION).abs() <= 0.045
        && (cx - w * 0.5).abs() <= w * 0.035
        && (cy - h * 0.5).abs() <= h * 0.035;
    // Authored canonical plate/gutter/shadow: copy byte-for-byte at
    // equal size; otherwise resample its whole original canvas.
    if canonical && source.width() == side {
        return Some(source.clone());
    }
    let mut out = Pixmap::new(side, side)?;
    let (k, tx, ty) = if canonical {
        (s / w, 0., 0.)
    } else {
        let visible_extent = (cx - a.visible.x0 as f32)
            .max(a.visible.x1 as f32 - cx)
            .max(cy - a.visible.y0 as f32)
            .max(a.visible.y1 as f32 - cy);
        // Preserve the entire authored visible silhouette/shadow even
        // if an unusually large natural shadow needs a little gutter.
        let k = (body / a.body.longest()).min((center - 0.25) / visible_extent.max(0.5));
        (k, center - cx * k, center - cy * k)
    };
    draw_resampled(
        &mut out,
        source,
        Bounds::whole(source.width(), source.height()),
        k,
        tx,
        ty,
        None,
    );
    Some(out)
}

/// A bounded, deterministic full-canvas representation. Returns no artwork
/// for empty/malformed data. No file reads, user theme writes, or networks.
pub fn normalize_external_icon(source: &Pixmap, side: u32) -> Option<Pixmap> {
    if !(8..=MAX_OUTPUT_SIDE).contains(&side) {
        return None;
    }
    let a = analyze(source)?;
    let s = side as f32;
    let body = s * BODY_FRACTION;
    let center = s * 0.5;
    if a.shape == ExternalIconShape::RoundedTile {
        return fit_authored_canvas(source, side, &a);
    }

    let mut out = Pixmap::new(side, side)?;
    let mask = plate_mask(side);
    paint_shadow(&mut out, body);
    if a.shape == ExternalIconShape::SquareTile {
        // A cropped opaque tile already owns its background and art. Mask
        // its own corners instead of surrounding it with white-on-white.
        let (cx, cy) = a.body.center();
        let k = body / a.body.longest();
        // A slightly rectangular accepted square is never stretched. Its
        // actual opaque image covers the complete mask via uniform cover.
        let k = k.max(body / a.body.width().min(a.body.height()) as f32);
        draw_resampled(
            &mut out,
            source,
            a.body,
            k,
            center - cx * k,
            center - cy * k,
            Some(&mask),
        );
        return Some(out);
    }

    paint_plate(&mut out, &mask, body);
    let crop = safe_logo_crop(source, a);
    let k = body * LOGO_FRACTION / crop.longest();
    let (cx, cy) = crop.center();
    let (ix, iy) = optical_center(source, crop, a.max_alpha);
    let max_shift = crop.longest() * 0.06;
    // Balance alpha mass against the complete silhouette; never shift so
    // far that a protruding Blender-like arm crowds the plate's clear edge.
    let shift_x = ((ix - cx) * 0.35).clamp(-max_shift, max_shift);
    let shift_y = ((iy - cy) * 0.35).clamp(-max_shift, max_shift);
    draw_resampled(
        &mut out,
        source,
        crop,
        k,
        center - (cx + shift_x) * k,
        center - (cy + shift_y) * k,
        Some(&mask),
    );
    Some(out)
}

fn safe_logo_crop(source: &Pixmap, a: Analysis) -> Bounds {
    // Never remove parts of a brand solely because they're translucent.
    // Trim only a small, objectively dark/neutral, low-opacity halo with
    // negligible alpha mass surrounding the main silhouette. Colored,
    // bright, distant, or stronger translucent detail retains its bounds.
    let margin = (a.body.longest() * 0.025).ceil().max(1.) as u32;
    let keep = a.body.expand(margin, source.width(), source.height());
    let limit = a.body.expand(
        (a.body.longest() * 0.15).ceil().max(4.) as u32,
        source.width(),
        source.height(),
    );
    let mut mass = 0_u64;
    let mut tail = 0_u64;
    let w = source.width() as usize;
    for y in a.visible.y0..a.visible.y1 {
        for x in a.visible.x0..a.visible.x1 {
            let i = (y as usize * w + x as usize) * 4;
            let p = &source.data()[i..i + 4];
            let alpha = u32::from(p[3]);
            mass += u64::from(alpha);
            if alpha == 0 || keep.contains(x, y) {
                continue;
            }
            if !limit.contains(x, y) || alpha * 100 > u32::from(a.max_alpha) * 18 {
                return a.visible;
            }
            let max = u32::from(*p[..3].iter().max().unwrap());
            let min = u32::from(*p[..3].iter().min().unwrap());
            // Bound *straight* color without dividing or inventing RGB.
            // Very low alpha quantization gets one channel LSB tolerance.
            if max * 255 > 72 * alpha + 255 || (max - min) * 255 > 12 * alpha + 255 {
                return a.visible;
            }
            tail += u64::from(alpha);
        }
    }
    if tail > 0 && tail * 1000 <= mass * 35 {
        keep.intersection(a.visible).unwrap_or(a.visible)
    } else {
        a.visible
    }
}

fn optical_center(source: &Pixmap, crop: Bounds, max_alpha: u8) -> (f32, f32) {
    let mut mass = 0_f64;
    let mut sx = 0_f64;
    let mut sy = 0_f64;
    let w = source.width() as usize;
    for y in crop.y0..crop.y1 {
        for x in crop.x0..crop.x1 {
            let a = source.data()[(y as usize * w + x as usize) * 4 + 3];
            if a == 0 {
                continue;
            }
            let w = (f64::from(a) / f64::from(max_alpha)).powi(2);
            mass += w;
            sx += (f64::from(x) + 0.5) * w;
            sy += (f64::from(y) + 0.5) * w;
        }
    }
    if mass > 0. {
        ((sx / mass) as f32, (sy / mass) as f32)
    } else {
        crop.center()
    }
}

fn corner_inset(depth: f32, body: f32) -> f32 {
    let t = (depth / body * 824.).max(0.);
    if t >= CORNER_CONTOUR.last().unwrap().0 {
        return 0.;
    }
    let i = CORNER_CONTOUR
        .partition_point(|&(y, _)| y <= t)
        .saturating_sub(1);
    let (a, x0) = CORNER_CONTOUR[i];
    let (b, x1) = CORNER_CONTOUR[i + 1];
    (x0 + (x1 - x0) * (t - a) / (b - a)) * body / 824.
}
fn squircle_distance(x: f32, y: f32, cx: f32, cy: f32, body: f32) -> f32 {
    let half = body * 0.5;
    let dx = half - (x - cx).abs();
    let dy = half - (y - cy).abs();
    // Symmetric row/column contour. This is a conservative signed edge
    // distance for the subtle shadow/rim, not a circular-radius mask.
    (corner_inset(dy, body) - dx).max(corner_inset(dx, body) - dy)
}
fn plate_mask(side: u32) -> Vec<u8> {
    let center = side as f32 * 0.5;
    let body = side as f32 * BODY_FRACTION;
    let mut mask = vec![0; side as usize * side as usize];
    for y in 0..side {
        for x in 0..side {
            let x0 = x as f32;
            let y0 = y as f32;
            let near_x = center.clamp(x0, x0 + 1.);
            let near_y = center.clamp(y0, y0 + 1.);
            let far_x = if (x0 - center).abs() > (x0 + 1. - center).abs() {
                x0
            } else {
                x0 + 1.
            };
            let far_y = if (y0 - center).abs() > (y0 + 1. - center).abs() {
                y0
            } else {
                y0 + 1.
            };
            // Monotone symmetric shape: the closest/farthest point of the
            // pixel rectangle prove full exterior/interior respectively.
            // Supersample only partially covered pixels, even near the
            // steep tangents where a radial-distance threshold would alias.
            let a = if squircle_distance(far_x, far_y, center, center, body) <= 0. {
                255
            } else if squircle_distance(near_x, near_y, center, center, body) > 0. {
                0
            } else {
                let mut inside = 0_u32;
                for yy in 0..8 {
                    for xx in 0..8 {
                        inside += u32::from(
                            squircle_distance(
                                x0 + (xx as f32 + 0.5) / 8.,
                                y0 + (yy as f32 + 0.5) / 8.,
                                center,
                                center,
                                body,
                            ) <= 0.,
                        );
                    }
                }
                ((inside * 255 + 32) / 64) as u8
            };
            mask[(y * side + x) as usize] = a;
        }
    }
    mask
}
fn paint_shadow(out: &mut Pixmap, body: f32) {
    let s = out.width();
    let center = s as f32 * 0.5;
    // One restrained drop shadow for a newly formed body. Existing rounded
    // source art never goes through this pass, avoiding doubled shadows.
    let sigma = (body * 0.022).max(0.5);
    for y in 0..s {
        for x in 0..s {
            let d = squircle_distance(
                x as f32 + 0.5,
                y as f32 + 0.5,
                center,
                center + body * 0.018,
                body,
            )
            .max(0.);
            if d >= sigma * 3. {
                continue;
            }
            let a = (0.15 * (-0.5 * (d / sigma).powi(2)).exp() * 255.).round() as u8;
            let i = (y * s + x) as usize * 4;
            over(&mut out.data_mut()[i..i + 4], [0, 0, 0, a]);
        }
    }
}
fn paint_plate(out: &mut Pixmap, mask: &[u8], body: f32) {
    let s = out.width();
    let center = s as f32 * 0.5;
    let top = center - body * 0.5;
    // Measured official legacy wrapping demo: neutral near-white top,
    // frosted 246-247 mid, subtle 238-242 lower body. Not brand recolor.
    let colors = [[253., 254., 254.], [246., 247., 248.], [238., 241., 243.]];
    for y in 0..s {
        let t = ((y as f32 + 0.5 - top) / body).clamp(0., 1.);
        let (a, b, f) = if t < 0.5 {
            (colors[0], colors[1], t * 2.)
        } else {
            (colors[1], colors[2], (t - 0.5) * 2.)
        };
        let base = std::array::from_fn::<_, 3, _>(|i| a[i] + (b[i] - a[i]) * f);
        for x in 0..s {
            let i = (y * s + x) as usize;
            let alpha = mask[i];
            if alpha == 0 {
                continue;
            }
            let d = -squircle_distance(x as f32 + 0.5, y as f32 + 0.5, center, center, body);
            let rim = (1. - d.max(0.) / (body * 0.009).max(0.65)).clamp(0., 1.);
            let glint = rim * (3. * (1. - t * 2.).max(0.) - 2. * (t * 2. - 1.).max(0.));
            let mut p = [0_u8; 4];
            for (dst, src) in p[..3].iter_mut().zip(base) {
                let c = (src + glint).round().clamp(0., 255.) as u16;
                *dst = ((c * u16::from(alpha) + 127) / 255) as u8;
            }
            p[3] = alpha;
            over(&mut out.data_mut()[i * 4..i * 4 + 4], p);
        }
    }
}

fn over(dst: &mut [u8], src: [u8; 4]) {
    if src[3] == 0 {
        return;
    }
    let inv = 255 - u16::from(src[3]);
    for (d, s) in dst.iter_mut().zip(src) {
        *d = (u16::from(s) + (u16::from(*d) * inv + 127) / 255).min(255) as u8;
    }
    // Integer rounding must never break the premultiplied invariant.
    let a = dst[3];
    for c in &mut dst[..3] {
        *c = (*c).min(a);
    }
}
fn source_pixel(source: &Pixmap, crop: Bounds, x: i32, y: i32) -> [u8; 4] {
    if x < 0 || y < 0 || !crop.contains(x as u32, y as u32) {
        return [0; 4];
    }
    let i = (y as usize * source.width() as usize + x as usize) * 4;
    source.data()[i..i + 4].try_into().unwrap()
}
fn quantize(sum: [f64; 4]) -> [u8; 4] {
    let mut p = sum.map(|v| v.round().clamp(0., 255.) as u8);
    let a = p[3];
    for c in &mut p[..3] {
        *c = (*c).min(a);
    }
    p
}
fn area_sample(source: &Pixmap, crop: Bounds, x0: f64, y0: f64, x1: f64, y1: f64) -> [u8; 4] {
    let denom = (x1 - x0) * (y1 - y0);
    if denom <= 0. {
        return [0; 4];
    }
    let mut sum = [0_f64; 4];
    // Clip the loop (but not the denominator) to preserve the correct
    // fractional coverage of source/crop boundaries. Downsampling is
    // exact box/area integration in premultiplied color, not point sampling.
    for y in (y0.floor() as i32).max(crop.y0 as i32)..(y1.ceil() as i32).min(crop.y1 as i32) {
        let wy = (y1.min(f64::from(y + 1)) - y0.max(f64::from(y))).max(0.);
        for x in (x0.floor() as i32).max(crop.x0 as i32)..(x1.ceil() as i32).min(crop.x1 as i32) {
            let wx = (x1.min(f64::from(x + 1)) - x0.max(f64::from(x))).max(0.);
            let w = wx * wy / denom;
            let p = source_pixel(source, crop, x, y);
            for (s, c) in sum.iter_mut().zip(p) {
                *s += f64::from(c) * w;
            }
        }
    }
    quantize(sum)
}
fn bilinear_sample(source: &Pixmap, crop: Bounds, x: f64, y: f64) -> [u8; 4] {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - f64::from(ix);
    let fy = y - f64::from(iy);
    let mut sum = [0_f64; 4];
    for (dx, wx) in [(0, 1. - fx), (1, fx)] {
        for (dy, wy) in [(0, 1. - fy), (1, fy)] {
            let p = source_pixel(source, crop, ix + dx, iy + dy);
            for (s, c) in sum.iter_mut().zip(p) {
                *s += f64::from(c) * wx * wy;
            }
        }
    }
    quantize(sum)
}
fn draw_resampled(
    out: &mut Pixmap,
    source: &Pixmap,
    crop: Bounds,
    k: f32,
    tx: f32,
    ty: f32,
    mask: Option<&[u8]>,
) {
    if !k.is_finite() || k <= 0. {
        return;
    }
    let k = f64::from(k);
    let tx = f64::from(tx);
    let ty = f64::from(ty);
    let s = out.width() as usize;
    let x0 = (tx + f64::from(crop.x0) * k - 1.).floor().max(0.) as usize;
    let y0 = (ty + f64::from(crop.y0) * k - 1.).floor().max(0.) as usize;
    let x1 = (tx + f64::from(crop.x1) * k + 1.).ceil().max(0.) as usize;
    let y1 = (ty + f64::from(crop.y1) * k + 1.).ceil().max(0.) as usize;
    for y in y0.min(s)..y1.min(s) {
        for x in x0.min(s)..x1.min(s) {
            let dx = x as f64;
            let dy = y as f64;
            let mut p = if k < 1. {
                area_sample(
                    source,
                    crop,
                    (dx - tx) / k,
                    (dy - ty) / k,
                    (dx + 1. - tx) / k,
                    (dy + 1. - ty) / k,
                )
            } else {
                // Premultiplied bilinear upsampling preserves actual RGB
                // without ringing or a dark fringe from straight alpha.
                bilinear_sample(
                    source,
                    crop,
                    (dx + 0.5 - tx) / k - 0.5,
                    (dy + 0.5 - ty) / k - 0.5,
                )
            };
            if let Some(mask) = mask {
                let a = u16::from(mask[y * s + x]);
                for c in &mut p {
                    *c = ((u16::from(*c) * a + 127) / 255) as u8;
                }
            }
            let i = (y * s + x) * 4;
            over(&mut out.data_mut()[i..i + 4], p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const MAGENTA: [u8; 4] = [239, 69, 187, 255];
    const GREEN: [u8; 4] = [23, 177, 91, 255];
    fn make(side: u32, mut pixel: impl FnMut(f32, f32) -> [u8; 4]) -> Pixmap {
        let mut p = Pixmap::new(side, side).unwrap();
        for y in 0..side {
            for x in 0..side {
                let i = ((y * side + x) * 4) as usize;
                p.data_mut()[i..i + 4].copy_from_slice(&pixel(
                    (x as f32 + 0.5) / side as f32,
                    (y as f32 + 0.5) / side as f32,
                ));
            }
        }
        p
    }
    fn opaque_body(p: &Pixmap) -> Bounds {
        alpha_bbox(p, 240).unwrap()
    }
    fn color_bbox(p: &Pixmap, color: [u8; 4]) -> Bounds {
        let mut filtered = p.clone();
        for pixel in filtered.data_mut().chunks_exact_mut(4) {
            if pixel != color {
                pixel.fill(0);
            }
        }
        alpha_bbox(&filtered, 1).unwrap()
    }
    #[test]
    fn canonical_compatible_rounded_art_is_byte_identical_and_no_double_plate() {
        let side = 128;
        let mask = plate_mask(side);
        let mut source = Pixmap::new(side, side).unwrap();
        for (p, a) in source.data_mut().chunks_exact_mut(4).zip(mask) {
            p.copy_from_slice(&[
                (u16::from(GREEN[0]) * u16::from(a) / 255) as u8,
                (u16::from(GREEN[1]) * u16::from(a) / 255) as u8,
                (u16::from(GREEN[2]) * u16::from(a) / 255) as u8,
                a,
            ]);
        }
        assert_eq!(
            classify_external_icon(&source),
            Some(ExternalIconShape::RoundedTile)
        );
        let result = normalize_external_icon(&source, side).unwrap();
        assert_eq!(result.data(), source.data());
        let small = normalize_external_icon(&source, 64).unwrap();
        assert_eq!(small.pixel(32, 32).unwrap().green(), GREEN[1]);
    }
    #[test]
    fn different_padding_existing_tile_rescales_its_own_color_not_plate() {
        let source = make(128, |x, y| {
            if squircle_distance(x, y, 0.5, 0.5, 0.50) <= 0. {
                GREEN
            } else {
                [0; 4]
            }
        });
        assert_eq!(
            classify_external_icon(&source),
            Some(ExternalIconShape::RoundedTile)
        );
        let out = normalize_external_icon(&source, 128).unwrap();
        assert_eq!(out.pixel(64, 64).unwrap().green(), GREEN[1]);
        let body = opaque_body(&out);
        assert!((body.width() as f32 - 128. * BODY_FRACTION).abs() <= 3.);
        assert_eq!(out.pixel(4, 4).unwrap().alpha(), 0);
    }
    #[test]
    fn curated_theme_keeps_authored_wide_color_and_transparent_corners() {
        let src = make(128, |x, y| {
            if (0.05..0.95).contains(&x) && (0.4..0.6).contains(&y) {
                MAGENTA
            } else {
                [0; 4]
            }
        });
        let dst = normalize_authored_theme_icon(&src, 128).unwrap();
        assert_eq!(dst.pixel(64, 64).unwrap().red(), MAGENTA[0]);
        assert_eq!(dst.pixel(64, 25).unwrap().alpha(), 0, "no invented plate");
        let b = opaque_body(&dst);
        assert!((b.width() as f32 - 128. * BODY_FRACTION).abs() <= 3.);
        assert!(b.width() > 4 * b.height(), "authored aspect ratio");
    }

    #[test]
    fn cropped_white_square_rounds_own_background_without_double_plate() {
        let source = make(128, |x, y| {
            if (0.25..=0.75).contains(&x) && (0.35..=0.65).contains(&y) {
                MAGENTA
            } else {
                [255; 4]
            }
        });
        assert_eq!(
            classify_external_icon(&source),
            Some(ExternalIconShape::SquareTile)
        );
        let out = normalize_external_icon(&source, 128).unwrap();
        assert_eq!(out.pixel(64, 64).unwrap().red(), MAGENTA[0]);
        assert_eq!(out.pixel(64, 22).unwrap().red(), 255); // own white, not frosted plate
        assert_eq!(out.pixel(4, 4).unwrap().alpha(), 0);
        assert!((opaque_body(&out).width() as f32 - 128. * BODY_FRACTION).abs() <= 3.);
    }
    #[test]
    fn circle_diamond_hollow_and_letters_are_not_tiles() {
        let shapes: [fn(f32, f32) -> bool; 4] = [
            |x, y| (x - 0.5).hypot(y - 0.5) < 0.39,
            |x, y| (x - 0.5).abs() + (y - 0.5).abs() < 0.42,
            |x, y| {
                let r = (x - 0.5).hypot(y - 0.5);
                (0.22..0.40).contains(&r)
            },
            |x, y| {
                ((0.18..0.32).contains(&x) && (0.12..0.85).contains(&y))
                    || ((0.18..0.78).contains(&x) && (0.72..0.85).contains(&y))
            },
        ];
        for shape in shapes {
            let src = make(128, |x, y| if shape(x, y) { MAGENTA } else { [0; 4] });
            assert_eq!(classify_external_icon(&src), Some(ExternalIconShape::Logo));
            let out = normalize_external_icon(&src, 128).unwrap();
            let body = opaque_body(&out);
            assert!((body.longest() - 128. * BODY_FRACTION).abs() <= 3.);
            let brand = color_bbox(&out, MAGENTA);
            assert!(brand.longest() <= 128. * BODY_FRACTION * LOGO_FRACTION + 2.);
            assert!(brand.longest() >= 128. * BODY_FRACTION * LOGO_FRACTION - 5.);
            assert_eq!(out.pixel(3, 3).unwrap().alpha(), 0);
        }
    }
    #[test]
    fn asymmetric_wide_and_tall_logos_keep_aspect_and_real_color() {
        for (w, h) in [(0.8, 0.2), (0.2, 0.8)] {
            let source = make(128, |x, y| {
                if (x - 0.5).abs() < w / 2. && (y - 0.5).abs() < h / 2. {
                    GREEN
                } else {
                    [0; 4]
                }
            });
            assert_eq!(
                classify_external_icon(&source),
                Some(ExternalIconShape::Logo)
            );
            for side in [48, 96, 128] {
                let out = normalize_external_icon(&source, side).unwrap();
                let b = color_bbox(&out, GREEN);
                let src = analyze(&source).unwrap().visible;
                let expected_k = side as f32 * BODY_FRACTION * LOGO_FRACTION / src.longest();
                // At 48px exact RGB is lost only at area-averaged edge
                // pixels; each dimension must still match the same scale.
                assert!((b.width() as f32 - src.width() as f32 * expected_k).abs() <= 2.5);
                assert!((b.height() as f32 - src.height() as f32 * expected_k).abs() <= 2.5);
                assert!(
                    out.data()
                        .chunks_exact(4)
                        .all(|p| p[..3].iter().all(|&c| c <= p[3]))
                );
            }
        }
    }
    #[test]
    fn trim_only_faint_neutral_halo_not_real_colored_detail() {
        let shadow = make(128, |x, y| {
            let r = (x - 0.5).hypot(y - 0.5);
            if r < 0.30 {
                GREEN
            } else if r < 0.34 {
                [1, 1, 1, 10]
            } else {
                [0; 4]
            }
        });
        let a = analyze(&shadow).unwrap();
        assert!(safe_logo_crop(&shadow, a).longest() < a.visible.longest());
        let colored = make(128, |x, y| {
            let r = (x - 0.5).hypot(y - 0.5);
            if r < 0.30 {
                GREEN
            } else if r < 0.34 {
                [12, 0, 0, 16]
            } else {
                [0; 4]
            }
        });
        let a = analyze(&colored).unwrap();
        assert_eq!(safe_logo_crop(&colored, a), a.visible);
    }
    #[test]
    #[ignore = "explicit private QA fixture export, not a runtime file path"]
    fn export_private_qa_normalization_rasters() {
        use std::{fs, path::PathBuf};
        let root = PathBuf::from(std::env::var_os("VEYRA_EXTERNAL_ICON_QA_DIR").expect("QA dir"));
        let source_dir = root.join("source-shapes");
        let dest_dir = root.join("normalized");
        fs::create_dir_all(&dest_dir).unwrap();
        for name in ["cobalt", "amber", "jade", "rose", "pearl", "opaque-square"] {
            let path = source_dir.join(format!("{name}.png"));
            let data = fs::read(path).unwrap();
            assert!(data.len() <= 8 * 1024 * 1024);
            assert!(data.starts_with(b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR"));
            let w = u32::from_be_bytes(data[16..20].try_into().unwrap());
            let h = u32::from_be_bytes(data[20..24].try_into().unwrap());
            assert!(w <= MAX_SOURCE_SIDE && h <= MAX_SOURCE_SIDE);
            let src = Pixmap::decode_png(&data).unwrap();
            let kind = classify_external_icon(&src).unwrap();
            let out = normalize_external_icon(&src, 128).unwrap();
            out.save_png(dest_dir.join(format!("{name}.png"))).unwrap();
            println!(
                "{name}: {kind:?} {}x{} -> 128x128",
                src.width(),
                src.height()
            );
        }
    }

    #[test]
    fn area_sampling_is_premultiplied_exact_and_rejects_invalid_input() {
        let mut p = Pixmap::new(2, 2).unwrap();
        p.data_mut()
            .copy_from_slice(&[255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 255, 255, 0, 0, 0, 0]);
        assert_eq!(
            area_sample(&p, Bounds::whole(2, 2), 0., 0., 2., 2.),
            [64, 0, 64, 128]
        );
        assert!(normalize_external_icon(&Pixmap::new(32, 32).unwrap(), 128).is_none());
        p.data_mut()[0] = 255;
        p.data_mut()[3] = 1;
        assert!(normalize_external_icon(&p, 128).is_none());
        assert!(normalize_external_icon(&make(32, |_, _| GREEN), 513).is_none());
        assert!(normalize_external_icon(&Pixmap::new(1025, 1).unwrap(), 128).is_none());
    }
}
