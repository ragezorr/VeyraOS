//! Geometry for the single-space native window overview.
//!
//! Geometry is expressed in logical output coordinates. Every preview derives
//! from a real toplevel's outer rectangle, never from a flattened screenshot or
//! an invented workspace. The caller owns identity, visible-window eligibility
//! and input capture. A fixed, bounded search keeps packing off the animation
//! hot path. The layout is sampled, not repacked, during the transition.

use smithay::utils::{Logical, Point, Rectangle, Size};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OverviewMode {
    MissionControl,
    AppExpose,
}

#[derive(Clone, Debug)]
pub(crate) struct OverviewInput<T> {
    pub id: T,
    pub source: Rectangle<i32, Logical>,
    pub title: String,
    // Golden Gate omits minimized windows in its present overview.
    pub minimized: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct OverviewEntry<T> {
    pub id: T,
    pub source: Rectangle<i32, Logical>,
    pub preview: Rectangle<i32, Logical>,
    pub label: Rectangle<i32, Logical>,
    pub title: String,
}

#[derive(Clone, Debug)]
pub(crate) struct OverviewLayout<T> {
    pub entries: Vec<OverviewEntry<T>>,
    pub mode: OverviewMode,
    pub output: Size<i32, Logical>,
}

/// An intentionally bounded packing search. Limit rendering load independently
/// of what an untrusted client can map. Ordinary nested sessions are far below
/// this bound; thumbnails beyond it do not acquire a hit target.
const MAX_WINDOWS: usize = 64;

#[derive(Clone, Copy)]
struct Metrics {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    column_gap: i32,
    row_gap: i32,
    label_gap: i32,
    label_height: i32,
}

impl Metrics {
    fn new(mode: OverviewMode, size: Size<i32, Logical>, count: usize, spaces_height: i32) -> Self {
        let w = size.w.max(0);
        let h = size.h.max(0);
        // Measured from MacMost's 2026-11-24 Golden Gate recording at
        // 1280x720 logical: MC collapsed strip ~40px; preview footprint
        // x=18..1262, y=79..634; Exposé footprint x≈28..1243, 16–24px gaps,
        // aligned row tops and plain white titles below. Scale down the
        // gutters on compact outputs; reserve no space for fictitious Spaces.
        let side = match mode {
            OverviewMode::MissionControl => (w / 71).min(18),
            OverviewMode::AppExpose => (w / 46).min(28),
        };
        let top = match mode {
            OverviewMode::MissionControl => spaces_height
                .clamp(0, h)
                .saturating_add((h / 9).min(79).saturating_sub(40).max(0))
                .min(h),
            OverviewMode::AppExpose => (h / 24).min(30),
        };
        let bottom = match mode {
            OverviewMode::MissionControl => ((i64::from(h) * 86 / 720) as i32).min(86),
            OverviewMode::AppExpose => (h / 8).min(90),
        };
        let available_h = h.saturating_sub(top).saturating_sub(bottom);
        let available_w = w.saturating_sub(side.saturating_mul(2));
        let density = (count as f64).sqrt().ceil() as i32;
        let row_unit = available_h / density.max(1);
        let expose = matches!(mode, OverviewMode::AppExpose);
        Self {
            x: side,
            y: top,
            w: available_w,
            h: available_h,
            column_gap: (available_w / 30)
                .min(14)
                .min(available_w / (density * 3).max(1)),
            row_gap: (row_unit / 9).min(if expose { 24 } else { 14 }),
            label_gap: if expose { (row_unit / 22).min(9) } else { 0 },
            label_height: if expose { (row_unit / 6).min(16) } else { 0 },
        }
    }

    fn valid(self) -> bool {
        self.w > 0 && self.h > 0
    }

    fn label_reserve(self) -> i32 {
        self.label_gap + self.label_height
    }
}

#[derive(Clone, Copy)]
struct Item {
    index: usize,
    width: f64,
    height: f64,
    center_x: f64,
    center_y: f64,
}

impl Item {
    fn new<T>(index: usize, input: &OverviewInput<T>) -> Self {
        let width = f64::from(input.source.size.w);
        let height = f64::from(input.source.size.h);
        // Keep one scale across all real windows, including larger
        // maximized ones. Only the final integer projection rounds to pixels.
        Self {
            index,
            width,
            height,
            center_x: f64::from(input.source.loc.x) + width / 2.,
            center_y: f64::from(input.source.loc.y) + height / 2.,
        }
    }
}

struct Row {
    items: Vec<Item>,
}

struct Candidate {
    rows: Vec<Row>,
    scale: f64,
}

impl Candidate {
    fn new(y_sorted: &[Item], row_count: usize, m: Metrics) -> Option<Self> {
        let n = y_sorted.len();
        let mut rows = Vec::with_capacity(row_count);
        let mut scale = 1_f64;
        let mut unscaled_height = 0.;
        let mut start = 0;
        // Distribute windows across rows deterministically. Preserve the
        // spatial relationship in the desktop (vertical order, then left to
        // right) rather than sorting by mutable app names or z-order.
        for row_index in 0..row_count {
            let count = n / row_count + usize::from(row_index < n % row_count);
            let end = start + count;
            let mut items = y_sorted[start..end].to_vec();
            start = end;
            items.sort_by(|a, b| {
                a.center_x
                    .total_cmp(&b.center_x)
                    .then(a.center_y.total_cmp(&b.center_y))
                    .then(a.index.cmp(&b.index))
            });
            let width = items.iter().map(|i| i.width).sum::<f64>();
            let height = items.iter().map(|i| i.height).fold(0., f64::max);
            let gap_width = m.column_gap.saturating_mul((count - 1) as i32);
            let row_width = f64::from(m.w.saturating_sub(gap_width));
            if row_width < count as f64 {
                return None;
            }
            scale = scale.min(row_width / width);
            unscaled_height += height;
            rows.push(Row { items });
        }
        let reserved = m
            .label_reserve()
            .saturating_mul(row_count as i32)
            .saturating_add(m.row_gap.saturating_mul((row_count - 1) as i32));
        let remaining = m.h.saturating_sub(reserved);
        if remaining < row_count as i32 {
            return None;
        }
        scale = scale.min(f64::from(remaining) / unscaled_height);
        if !scale.is_finite() || scale <= 0. {
            return None;
        }

        // The continuous fit may undercount a very slender preview when its
        // smaller axis rounds up to the required one physical logical pixel.
        // Ensure a candidate really fits, with a bounded correction.
        let fits = |factor: f64| {
            let row_h = |row: &Row| {
                row.items
                    .iter()
                    .map(|item| pixel(item.height, factor))
                    .max()
                    .unwrap_or(1)
            };
            let actual_height = rows.iter().map(row_h).map(i64::from).sum::<i64>();
            actual_height <= i64::from(remaining)
                && rows.iter().all(|row| {
                    row.items
                        .iter()
                        .map(|item| i64::from(pixel(item.width, factor)))
                        .sum::<i64>()
                        + i64::from(m.column_gap) * (row.items.len() as i64 - 1)
                        <= i64::from(m.w)
                })
        };
        if !fits(scale) {
            if !fits(0.) {
                return None;
            }
            let (mut lo, mut hi) = (0., scale);
            for _ in 0..16 {
                let mid = (lo + hi) / 2.;
                if fits(mid) {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            scale = lo;
        }
        Some(Self { rows, scale })
    }
}

fn pixel(length: f64, factor: f64) -> i32 {
    (length * factor).floor().max(1.) as i32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Region {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Region {
    fn width(self) -> i32 {
        self.right - self.left
    }

    fn height(self) -> i32 {
        self.bottom - self.top
    }

    fn area(self) -> i64 {
        i64::from(self.width()) * i64::from(self.height())
    }

    fn contains(self, other: Self) -> bool {
        self.left <= other.left
            && self.top <= other.top
            && self.right >= other.right
            && self.bottom >= other.bottom
    }

    fn overlaps(self, other: Self) -> bool {
        self.left < other.right
            && self.right > other.left
            && self.top < other.bottom
            && self.bottom > other.top
    }

    // Split free rectangles into their maximal remaining regions. Some of
    // these overlap each other; every region is strictly disjoint from every
    // already placed preview plus its gap.
    fn split(self, used: Self, output: &mut Vec<Self>) {
        if !self.overlaps(used) {
            output.push(self);
            return;
        }
        for r in [
            Self {
                right: used.left.min(self.right),
                ..self
            },
            Self {
                left: used.right.max(self.left),
                ..self
            },
            Self {
                bottom: used.top.min(self.bottom),
                ..self
            },
            Self {
                top: used.bottom.max(self.top),
                ..self
            },
        ] {
            if r.width() > 0 && r.height() > 0 {
                output.push(r);
            }
        }
    }
}

type PackedRect = (usize, Rectangle<i32, Logical>);

/// For Mission Control with a crowded desktop, use the real source positions
/// as anchors and pack around them. This gives staggered windows, rather than
/// a uniform gallery, as seen in the release recording. Apple's private
/// packing policy is not known; use a deterministic native approximation.
/// The ordinary row candidate remains the non-overlap fallback.
fn natural_pack(
    m: Metrics,
    size: Size<i32, Logical>,
    items: &[Item],
    factor: f64,
) -> Option<Vec<PackedRect>> {
    const MAX_FREE_REGIONS: usize = 96;
    let mut items = items.to_vec();
    items.sort_by(|a, b| {
        (b.width * b.height)
            .total_cmp(&(a.width * a.height))
            .then(a.index.cmp(&b.index))
    });

    // Padded regions reserve a gap on the bottom and right of each window;
    // allow that final gap outside the inner area, but not the preview itself.
    let gap = m.column_gap.min(m.row_gap);
    let mut free = vec![Region {
        left: m.x,
        top: m.y,
        right: m.x.checked_add(m.w)?.checked_add(gap)?,
        bottom: m.y.checked_add(m.h)?.checked_add(gap)?,
    }];
    let mut packed = Vec::with_capacity(items.len());
    for item in items {
        let width = pixel(item.width, factor);
        let height = pixel(item.height, factor);
        let padded_w = width.checked_add(gap)?;
        let padded_h = height.checked_add(gap)?;
        let center_x =
            f64::from(m.x) + (item.center_x / f64::from(size.w)).clamp(0., 1.) * f64::from(m.w);
        let center_y =
            f64::from(m.y) + (item.center_y / f64::from(size.h)).clamp(0., 1.) * f64::from(m.h);
        let desired_x = (center_x - f64::from(width) / 2.).round() as i32;
        let desired_y = (center_y - f64::from(height) / 2.).round() as i32;

        let used = free
            .iter()
            .filter(|r| r.width() >= padded_w && r.height() >= padded_h)
            .map(|region| {
                let x = desired_x.clamp(region.left, region.right - padded_w);
                let y = desired_y.clamp(region.top, region.bottom - padded_h);
                let dx = (f64::from(x) - f64::from(desired_x)) / f64::from(m.w);
                let dy = (f64::from(y) - f64::from(desired_y)) / f64::from(m.h);
                let used = Region {
                    left: x,
                    top: y,
                    right: x + padded_w,
                    bottom: y + padded_h,
                };
                (dx * dx + dy * dy, region.area(), used)
            })
            .min_by(|a, b| {
                a.0.total_cmp(&b.0)
                    .then(a.1.cmp(&b.1))
                    .then(a.2.top.cmp(&b.2.top))
                    .then(a.2.left.cmp(&b.2.left))
            })?
            .2;

        packed.push((
            item.index,
            Rectangle::new((used.left, used.top).into(), (width, height).into()),
        ));
        let mut next = Vec::new();
        for region in free {
            region.split(used, &mut next);
        }
        // Eliminate contained/equal rectangles; cap frontier to the largest
        // useful cells. A pathological client can neither trigger an
        // unbounded search nor retain fake destinations.
        next.sort_by(|a, b| {
            b.area()
                .cmp(&a.area())
                .then(a.top.cmp(&b.top))
                .then(a.left.cmp(&b.left))
        });
        free = Vec::with_capacity(MAX_FREE_REGIONS);
        for region in next {
            if !free.iter().any(|r: &Region| r.contains(region)) {
                free.push(region);
                if free.len() == MAX_FREE_REGIONS {
                    break;
                }
            }
        }
    }
    // Deterministic spatial order for keyboard traversal and input.
    packed.sort_by_key(|(index, rect)| (rect.loc.y, rect.loc.x, *index));
    Some(packed)
}

impl<T: Clone> OverviewLayout<T> {
    pub fn new(mode: OverviewMode, size: Size<i32, Logical>, windows: &[OverviewInput<T>]) -> Self {
        Self::with_spaces_height(mode, size, windows, 40)
    }

    pub fn with_spaces_height(
        mode: OverviewMode,
        size: Size<i32, Logical>,
        windows: &[OverviewInput<T>],
        strip_height: i32,
    ) -> Self {
        let indices: Vec<usize> = windows
            .iter()
            .enumerate()
            .filter(|(_, input)| {
                !input.minimized && input.source.size.w > 0 && input.source.size.h > 0
            })
            .take(MAX_WINDOWS)
            .map(|(index, _)| index)
            .collect();
        let mut layout = Self {
            entries: Vec::with_capacity(indices.len()),
            mode,
            output: size,
        };
        if indices.is_empty() {
            return layout;
        }
        let m = Metrics::new(mode, size, indices.len(), strip_height);
        if !m.valid() {
            return layout;
        }
        let mut items: Vec<_> = indices
            .iter()
            .map(|&index| Item::new(index, &windows[index]))
            .collect();
        items.sort_by(|a, b| {
            a.center_y
                .total_cmp(&b.center_y)
                .then(a.center_x.total_cmp(&b.center_x))
                .then(a.index.cmp(&b.index))
        });

        // The same common scale preserves comparative size. Search candidate
        // row counts for the largest scale that fits all windows, without
        // overlap. Prefer fewer rows on exact ties. If integer-pixel rounding
        // would overflow, the candidate is rejected during final projection.
        let candidate = (1..=items.len())
            .filter_map(|rows| Candidate::new(&items, rows, m))
            .max_by(|a, b| {
                a.scale
                    .total_cmp(&b.scale)
                    .then_with(|| b.rows.len().cmp(&a.rows.len()))
            });
        let Some(candidate) = candidate else {
            return layout;
        };
        if matches!(mode, OverviewMode::MissionControl)
            && items.len() >= 5
            && let Some((mut lo, mut packed)) = [candidate.scale, candidate.scale * 0.94]
                .into_iter()
                .find_map(|factor| {
                    natural_pack(m, size, &items, factor).map(|packed| (factor, packed))
                })
        {
            let mut hi = 1.;
            // Keep the best proven non-overlapping result. Search only a
            // fixed number of times (never inside the animation loop).
            for _ in 0..8 {
                let mid = (lo + hi) / 2.;
                if let Some(better) = natural_pack(m, size, &items, mid) {
                    packed = better;
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            for (index, preview) in packed {
                let input = &windows[index];
                layout.entries.push(OverviewEntry {
                    id: input.id.clone(),
                    title: input.title.clone(),
                    source: input.source,
                    preview,
                    label: Rectangle::new(preview.loc, (0, 0).into()),
                });
            }
            return layout;
        }
        let row_height = |row: &Row| {
            row.items
                .iter()
                .map(|item| pixel(item.height, candidate.scale))
                .max()
                .unwrap_or(1)
        };
        let total_height = candidate
            .rows
            .iter()
            .map(|row| i64::from(row_height(row) + m.label_reserve()))
            .sum::<i64>()
            + i64::from(m.row_gap) * (candidate.rows.len() as i64 - 1);
        if total_height > i64::from(m.h) {
            return layout;
        }

        let mut y = m.y + (m.h - total_height as i32) / 2;
        for row in candidate.rows {
            let dimensions: Vec<_> = row
                .items
                .iter()
                .map(|item| {
                    (
                        pixel(item.width, candidate.scale),
                        pixel(item.height, candidate.scale),
                    )
                })
                .collect();
            let actual_width = dimensions.iter().map(|(w, _)| i64::from(*w)).sum::<i64>()
                + i64::from(m.column_gap) * (dimensions.len() as i64 - 1);
            if actual_width > i64::from(m.w) {
                layout.entries.clear();
                return layout;
            }
            let max_h = dimensions.iter().map(|(_, h)| *h).max().unwrap_or(1);
            let mut x = m.x + (m.w - actual_width as i32) / 2;
            // Each window can have a different width; align by top and spread
            // App Exposé columns across the real viewport, like the measured
            // 3-Pages and 4-Numbers layouts. If cells would collide, use the
            // tightly packed, centered row instead.
            let expose = matches!(mode, OverviewMode::AppExpose);
            let cell = f64::from(m.w) / dimensions.len() as f64;
            let cell_x: Vec<_> = dimensions
                .iter()
                .enumerate()
                .map(|(i, (w, _))| {
                    (f64::from(m.x) + cell * (i as f64 + 0.5) - f64::from(*w) / 2.).round() as i32
                })
                .collect();
            let cells_fit = expose
                && cell_x[0] >= m.x
                && cell_x[cell_x.len() - 1] + dimensions[dimensions.len() - 1].0 <= m.x + m.w
                && cell_x
                    .windows(2)
                    .zip(&dimensions)
                    .all(|(positions, (width, _))| {
                        i64::from(positions[0]) + i64::from(*width) + i64::from(m.column_gap / 2)
                            <= i64::from(positions[1])
                    });
            for (i, (item, (w, h))) in row.items.into_iter().zip(dimensions).enumerate() {
                let input = &windows[item.index];
                let px = if cells_fit { cell_x[i] } else { x };
                let py = if expose { y } else { y + (max_h - h) / 2 };
                let preview = Rectangle::new((px, py).into(), (w, h).into());
                let label = Rectangle::new(
                    (px, py + h + m.label_gap).into(),
                    (w, m.label_height).into(),
                );
                layout.entries.push(OverviewEntry {
                    id: input.id.clone(),
                    title: input.title.clone(),
                    source: input.source,
                    preview,
                    label,
                });
                x = x.saturating_add(w).saturating_add(m.column_gap);
            }
            y = y
                .saturating_add(max_h)
                .saturating_add(m.label_reserve())
                .saturating_add(m.row_gap);
        }
        layout
    }

    /// Disposable visual reflow for Spaces strip expansion/creation. Preserve
    /// each true source rectangle; only move the selected window previews
    /// from their prior displayed rectangles into the new available region.
    pub fn reflow_from(&self, from: &Self, progress: f64) -> Self
    where
        T: PartialEq,
    {
        if progress >= 1. || self.output != from.output || self.mode != from.mode {
            return self.clone();
        }
        let mut visual = self.clone();
        for entry in &mut visual.entries {
            if let Some(prior) = from.entries.iter().find(|prior| prior.id == entry.id) {
                entry.preview =
                    crate::spaces_layout::interpolate_rect(prior.preview, entry.preview, progress);
                entry.label =
                    crate::spaces_layout::interpolate_rect(prior.label, entry.label, progress);
            }
        }
        visual
    }

    /// Only final displayed geometry is actionable. The controller should
    /// suspend hits until its transition has arrived at this layout.
    pub fn hit(&self, point: Point<f64, Logical>) -> Option<&T> {
        self.entries.iter().find_map(|entry| {
            (entry.preview.to_f64().contains(point)
                || (matches!(self.mode, OverviewMode::AppExpose)
                    && entry.label.to_f64().contains(point)))
            .then_some(&entry.id)
        })
    }
}

impl<T> OverviewEntry<T> {
    /// Continuous relocation and uniform resize from actual outer geometry.
    /// Round only at the last step, so there are no accumulating per-frame
    /// errors or width/height oscillation when a fractional scale is used.
    pub fn rect_at(&self, progress: f64) -> Rectangle<i32, Logical> {
        let t = if progress.is_finite() {
            progress.clamp(0., 1.)
        } else {
            0.
        };
        // Smooth deceleration. State drives the duration and reverses the
        // same normalized trajectory on cancel; no mutable geometry here.
        let t = t * t * (3. - 2. * t);
        let a = self.source;
        let b = self.preview;
        let blend =
            |u: i32, v: i32| (f64::from(u) + (f64::from(v) - f64::from(u)) * t).round() as i32;
        Rectangle::new(
            (blend(a.loc.x, b.loc.x), blend(a.loc.y, b.loc.y)).into(),
            (
                blend(a.size.w, b.size.w).max(1),
                blend(a.size.h, b.size.h).max(1),
            )
                .into(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(id: usize, x: i32, y: i32, w: i32, h: i32) -> OverviewInput<usize> {
        OverviewInput {
            id,
            source: Rectangle::new((x, y).into(), (w, h).into()),
            title: format!("window {id}"),
            minimized: false,
        }
    }

    fn assert_safe_layout(layout: &OverviewLayout<usize>, size: Size<i32, Logical>) {
        for entry in &layout.entries {
            for rect in [entry.preview, entry.label] {
                assert!(rect.loc.x >= 0 && rect.loc.y >= 0);
                assert!(rect.loc.x + rect.size.w <= size.w);
                assert!(rect.loc.y + rect.size.h <= size.h);
            }
            assert!(entry.preview.size.w > 0 && entry.preview.size.h > 0);
            let a = entry.source.size;
            let b = entry.preview.size;
            // At most one logical pixel of each dimension is due to rounding.
            let error = (i64::from(a.w) * i64::from(b.h) - i64::from(a.h) * i64::from(b.w)).abs();
            assert!(error <= i64::from(a.w) + i64::from(a.h));
            assert_eq!(
                layout.hit(entry.preview.loc.to_f64() + Point::<f64, Logical>::from((0.5, 0.5))),
                Some(&entry.id)
            );
        }
        for (i, first) in layout.entries.iter().enumerate() {
            for second in &layout.entries[i + 1..] {
                for a in [first.preview, first.label] {
                    for b in [second.preview, second.label] {
                        if !a.size.is_empty() && !b.size.is_empty() {
                            assert!(!a.overlaps(b));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn mixed_aspect_windows_fit_real_compact_and_regular_outputs() {
        let windows: Vec<_> = (0..12)
            .map(|i| {
                window(
                    i,
                    (i % 4) as i32 * 73 - 100,
                    (i / 4) as i32 * 83,
                    [708, 390, 1000, 180][i % 4],
                    [413, 512, 578, 230][i % 4],
                )
            })
            .collect();
        for size in [(390, 670).into(), (1000, 670).into(), (670, 390).into()] {
            for mode in [OverviewMode::MissionControl, OverviewMode::AppExpose] {
                for n in 1..=windows.len() {
                    let layout = OverviewLayout::new(mode, size, &windows[..n]);
                    assert_eq!(layout.entries.len(), n);
                    assert_eq!(layout.mode, mode);
                    assert_safe_layout(&layout, size);
                }
            }
        }
    }

    #[test]
    fn minimized_invalid_and_unbounded_windows_have_no_fake_hit_targets() {
        let mut windows: Vec<_> = (0..100).map(|id| window(id, 40, 40, 640, 400)).collect();
        windows[0].minimized = true;
        windows[1].source.size.w = 0;
        let size = (390, 670).into();
        let layout = OverviewLayout::new(OverviewMode::MissionControl, size, &windows);
        assert_eq!(layout.entries.len(), MAX_WINDOWS);
        assert!(layout.entries.iter().all(|entry| entry.id >= 2));
        assert_safe_layout(&layout, size);
        assert!(
            OverviewLayout::new(OverviewMode::AppExpose, (0, 0).into(), &windows)
                .entries
                .is_empty()
        );
    }

    #[test]
    fn spatial_packing_retains_staggered_real_rectangles() {
        let size = (1280, 720).into();
        let windows = [
            window(0, 30, 20, 600, 350),
            window(1, 500, 30, 500, 250),
            window(2, 850, 120, 200, 550),
            window(3, 100, 300, 360, 200),
            window(4, 350, 260, 500, 400),
            window(5, 900, 400, 420, 280),
        ];
        let m = Metrics::new(OverviewMode::MissionControl, size, windows.len(), 40);
        let items: Vec<_> = windows
            .iter()
            .enumerate()
            .map(|(index, input)| Item::new(index, input))
            .collect();
        let packed =
            natural_pack(m, size, &items, 0.48).expect("space exists around source anchors");
        assert_eq!(packed.len(), windows.len());
        let mut y: Vec<_> = packed.iter().map(|(_, rect)| rect.loc.y).collect();
        y.sort_unstable();
        y.dedup();
        assert!(y.len() >= 4, "natural layout was not staggered");
        for (i, (_, first)) in packed.iter().enumerate() {
            assert!(first.loc.x >= m.x && first.loc.y >= m.y);
            assert!(first.loc.x + first.size.w <= m.x + m.w);
            assert!(first.loc.y + first.size.h <= m.y + m.h);
            assert!(
                packed[i + 1..]
                    .iter()
                    .all(|(_, other)| !first.overlaps(*other))
            );
        }
    }

    #[test]
    fn golden_gate_three_window_fixture_matches_measured_geometry_family() {
        // Relative source dimensions are derived from the actual 24 Nov
        // Pages preview rectangles, not asserted as Apple source window sizes.
        // They stress the same differing aspect ratios at 1280x720.
        let windows = [
            window(1, 40, 60, 794, 632),
            window(2, 100, 80, 794, 582),
            window(3, 180, 80, 762, 760),
        ];
        let layout = OverviewLayout::new(OverviewMode::AppExpose, (1280, 720).into(), &windows);
        assert_eq!(layout.entries.len(), 3);
        assert_safe_layout(&layout, (1280, 720).into());
        let mut left_to_right = layout.entries.iter().collect::<Vec<_>>();
        left_to_right.sort_by_key(|entry| entry.preview.loc.x);
        for (entry, x) in left_to_right.into_iter().zip([28, 441, 862]) {
            assert!(
                (entry.preview.loc.x - x).abs() <= 18,
                "x={}",
                entry.preview.loc.x
            );
            assert!(
                (entry.preview.loc.y - 128).abs() <= 15,
                "y={}",
                entry.preview.loc.y
            );
            assert_eq!(
                entry.label.loc.y - entry.preview.loc.y - entry.preview.size.h,
                9
            );
        }
        let mc = OverviewLayout::new(OverviewMode::MissionControl, (1280, 720).into(), &windows);
        assert!(mc.entries.iter().all(|entry| entry.label.size.h == 0));
    }

    #[test]
    fn expanded_spaces_reserves_real_strip_and_preserves_window_sources() {
        let windows = [
            window(1, 30, 20, 950, 600),
            window(2, 60, 80, 700, 440),
            window(3, 200, 100, 350, 400),
        ];
        for size in [(1280, 720).into(), (390, 670).into()] {
            let collapsed = OverviewLayout::new(OverviewMode::MissionControl, size, &windows);
            let expanded = OverviewLayout::with_spaces_height(
                OverviewMode::MissionControl,
                size,
                &windows,
                146,
            );
            assert_eq!(collapsed.entries.len(), 3);
            assert_eq!(expanded.entries.len(), 3);
            assert_safe_layout(&expanded, size);
            let moving = expanded.reflow_from(&collapsed, 0.);
            for entry in &moving.entries {
                let prior = collapsed.entries.iter().find(|w| w.id == entry.id).unwrap();
                assert_eq!(entry.preview, prior.preview);
                assert_eq!(entry.source, prior.source);
            }
            assert_eq!(
                expanded.reflow_from(&collapsed, 1.).entries[0].preview,
                expanded.entries[0].preview
            );
            for entry in expanded.entries {
                assert!(entry.preview.loc.y >= 146);
                let input = windows.iter().find(|w| w.id == entry.id).unwrap();
                assert_eq!(entry.source, input.source);
                assert_eq!(entry.rect_at(0.), input.source);
            }
        }
    }

    #[test]
    fn spatial_order_and_animation_endpoints_are_stable() {
        let windows = [window(1, 500, 60, 280, 300), window(2, 0, 50, 280, 300)];
        let layout = OverviewLayout::new(OverviewMode::AppExpose, (1000, 670).into(), &windows);
        assert_eq!(layout.entries[0].id, 2);
        assert_eq!(layout.entries[1].id, 1);
        assert!(layout.entries[0].preview.loc.x < layout.entries[1].preview.loc.x);
        for entry in &layout.entries {
            assert_eq!(entry.rect_at(0.), entry.source);
            assert_eq!(entry.rect_at(1.), entry.preview);
            assert_eq!(entry.rect_at(-1.), entry.source);
            assert_eq!(entry.rect_at(2.), entry.preview);
            assert_eq!(entry.rect_at(f64::NAN), entry.source);
            let mid = entry.rect_at(0.5);
            assert!(mid.size.w > 0 && mid.size.h > 0);
            assert_eq!(
                mid.loc.x,
                ((f64::from(entry.source.loc.x) + f64::from(entry.preview.loc.x)) / 2.).round()
                    as i32
            );
        }
    }
}
