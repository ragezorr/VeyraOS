//! Physical output-space damage journal for the nested Dock. No assumptions
//! about double/triple buffering. Only submitted frames enter the journal.
use smithay::{
    backend::renderer::{
        element::{Element, Id},
        utils::CommitCounter,
    },
    utils::{Buffer, Physical, Rectangle, Transform},
};
use std::collections::VecDeque;

pub(crate) type Region = Rectangle<i32, Physical>;
const CAP: usize = 8;

#[derive(Clone, Copy)]
pub(crate) struct Plan {
    pub(crate) paint: Region,
    pub(crate) reason: &'static str,
    /// What *actually changed* since the previous presentation, regardless
    /// of a full repaint needed to reconstruct a stale or undefined buffer.
    semantic: Region,
}

impl Plan {
    pub(crate) fn full(full: Region, reason: &'static str) -> Self {
        Self {
            paint: full,
            semantic: full,
            reason,
        }
    }
    /// A performance veto changes physical repaint, not previously certified
    /// semantic damage. Do not poison the journal of older swapchain buffers.
    pub(crate) fn full_paint(self, full: Region, reason: &'static str) -> Self {
        Self {
            paint: full,
            semantic: self.semantic,
            reason,
        }
    }
    pub(crate) fn is_partial(self) -> bool {
        matches!(
            self.reason,
            "dock" | "window-move" | "window-resize" | "window-animation"
        )
    }
}

// Front-to-back identity and draw parameters of an actual Smithay element.
// No textures, client handles, pixel copies or handles to external icons.
#[derive(Clone, PartialEq)]
pub(crate) struct ElementStamp {
    id: Id,
    commit: CommitCounter,
    rect: Region,
    src: Rectangle<f64, Buffer>,
    transform: Transform,
    alpha: u32,
    opaque: Vec<Region>,
    external_chrome: bool,
}

impl ElementStamp {
    pub(crate) fn capture(e: &impl Element, scale: f64, external_chrome: bool) -> Option<Self> {
        let rect = e.geometry(scale.into());
        let src = e.src();
        let alpha = e.alpha();
        let opaque = e.opaque_regions(scale.into());
        // Limit bookkeeping; an unusual client never forces an unbounded
        // retained scene or supplies coordinates unsafe for region arithmetic.
        if rect.is_empty()
            || !(-1_000_000..=1_000_000).contains(&rect.loc.x)
            || !(-1_000_000..=1_000_000).contains(&rect.loc.y)
            || rect.size.w > 1_000_000
            || rect.size.h > 1_000_000
            || opaque.len() > 32
            || opaque.iter().any(|r| {
                r.loc.x < 0
                    || r.loc.y < 0
                    || r.size.w < 0
                    || r.size.h < 0
                    || i64::from(r.loc.x) + i64::from(r.size.w) > i64::from(rect.size.w)
                    || i64::from(r.loc.y) + i64::from(r.size.h) > i64::from(rect.size.h)
            })
            || !src.loc.x.is_finite()
            || !src.loc.y.is_finite()
            || !src.size.w.is_finite()
            || !src.size.h.is_finite()
            || src.size.w <= 0.0
            || src.size.h <= 0.0
            || !(0.0..=1.0).contains(&alpha)
        {
            return None;
        }
        Some(Self {
            id: e.id().clone(),
            commit: e.current_commit(),
            rect,
            src,
            transform: e.transform(),
            alpha: alpha.to_bits(),
            opaque: opaque.to_vec(),
            external_chrome,
        })
    }
    // The retained fields were already validated on capture. Exact equality
    // thus also validates this draw, without cloning IDs or opaque rectangles.
    fn matches_draw(&self, e: &impl Element, scale: f64, external: bool) -> bool {
        self.external_chrome == external
            && &self.id == e.id()
            && self.commit == e.current_commit()
            && self.rect == e.geometry(scale.into())
            && self.src == e.src()
            && self.transform == e.transform()
            && self.alpha == e.alpha().to_bits()
            && self.opaque.as_slice() == &*e.opaque_regions(scale.into())
    }
    pub(crate) fn write_pose(e: &impl Element, scale: f64, out: &mut String) {
        use std::fmt::Write;
        let r = e.geometry(scale.into());
        let _ = write!(
            out,
            "{},{},{}x{}@{:08x};",
            r.loc.x,
            r.loc.y,
            r.size.w,
            r.size.h,
            e.alpha().to_bits()
        );
    }
}

#[derive(Default)]
struct StackDelta {
    region: Option<Region>,
    resized: bool,
    moved: bool,
}

impl StackDelta {
    // Compare in the exact renderer order. Content-only commits, changing
    // stack identities, and moving external server-side chrome are never
    // licensed by an unrelated motion. Both complete bounds are repaired on
    // a real resize, not just the newly exposed strip.
    fn compare(
        &mut self,
        old: &[ElementStamp],
        new: &[ElementStamp],
        full: Region,
        animation: bool,
    ) -> bool {
        if old.len() != new.len() {
            return false;
        }
        for (i, (a, b)) in old.iter().zip(new).enumerate() {
            if a.id != b.id
                || a.external_chrome != b.external_chrome
                || a.transform != b.transform
                || old[..i].iter().any(|x| x.id == a.id)
            {
                return false;
            }
            if a == b {
                continue;
            }
            let size = a.rect.size != b.rect.size;
            let pos = a.rect.loc != b.rect.loc;
            let alpha = a.alpha != b.alpha;
            if a.external_chrome
                || !(size || pos || (animation && alpha))
                || (alpha && !animation)
                || (!size && (a.commit != b.commit || a.src != b.src))
            {
                return false;
            }
            for rect in [a.rect, b.rect]
                .into_iter()
                .filter_map(|r| full.intersection(r))
            {
                self.region = Some(self.region.map_or(rect, |x| x.merge(rect)));
            }
            self.resized |= size;
            self.moved |= pos || size || alpha;
        }
        true
    }
}

#[derive(PartialEq)]
pub(crate) struct Windows {
    pub(crate) surfaces: Vec<ElementStamp>,
    pub(crate) thumbs: Vec<ElementStamp>,
}

impl Windows {
    pub(crate) fn matches_dock_underlay(
        &self,
        elements: &[impl Element],
        scale: f64,
        external: &[Id],
    ) -> bool {
        self.thumbs.is_empty()
            && self.surfaces.len() == elements.len()
            && self
                .surfaces
                .iter()
                .zip(elements)
                .all(|(old, e)| old.matches_draw(e, scale, external.contains(e.id())))
    }
    pub(crate) fn change(
        &self,
        new: &Self,
        full: Region,
        animation: bool,
    ) -> Option<(Region, &'static str)> {
        let mut delta = StackDelta::default();
        if !delta.compare(&self.surfaces, &new.surfaces, full, animation)
            || !delta.moved
            || !delta.compare(&self.thumbs, &new.thumbs, full, animation)
        {
            return None;
        }
        Some((
            delta.region?,
            if animation {
                "window-animation"
            } else if delta.resized {
                "window-resize"
            } else {
                "window-move"
            },
        ))
    }
}

#[derive(Default)]
pub(crate) struct Journal(VecDeque<Region>);

impl Journal {
    /// A certified single-scene transition from the old to the new Dock.
    /// Both footprints include every sampled backdrop texel and the actual
    /// overlay canvas (including shadow and previous/current tooltip).
    pub(crate) fn dock(
        &self,
        full: Region,
        before: Region,
        after: Region,
        age: Option<usize>,
    ) -> Plan {
        if before.is_empty()
            || after.is_empty()
            || !full.contains_rect(before)
            || !full.contains_rect(after)
        {
            return Plan::full(full, "bounds");
        }
        self.repair(full, before.merge(after), age, "dock", None)
    }
    pub(crate) fn window(
        &self,
        full: Region,
        motion: Region,
        optics: (Region, Region),
        optical_change: bool,
        age: Option<usize>,
        reason: &'static str,
    ) -> Plan {
        let (before, after) = optics;
        if [motion, before, after]
            .into_iter()
            .any(|r| r.is_empty() || !full.contains_rect(r))
        {
            return Plan::full(full, "bounds");
        }
        let footprint = before.merge(after);
        let semantic = if optical_change || motion.overlaps(footprint) {
            motion.merge(footprint)
        } else {
            motion
        };
        self.repair(full, semantic, age, reason, Some(footprint))
    }
    fn repair(
        &self,
        full: Region,
        semantic: Region,
        age: Option<usize>,
        reason: &'static str,
        optical: Option<Region>,
    ) -> Plan {
        let fallback = |reason| Plan {
            paint: full,
            semantic,
            reason,
        };
        let Some(age) = age.filter(|age| *age > 0) else {
            return fallback("no-age");
        };
        if age > CAP || age - 1 > self.0.len() {
            return fallback("old-age");
        }
        let mut paint = self
            .0
            .iter()
            .take(age - 1)
            .fold(semantic, |r, &old| r.merge(old));
        // The extra repaint needed by a stale back buffer can itself cut
        // through the glass even when this frame's semantic change did not.
        if let Some(footprint) = optical
            && paint.overlaps(footprint)
        {
            paint = paint.merge(footprint);
        }
        // A prior output mode could have different bounds. Never submit an
        // inherited rectangle outside the current output on any path.
        if !full.contains_rect(paint) || paint == full {
            return fallback("full-history");
        }
        Plan {
            paint,
            semantic,
            reason,
        }
    }
    pub(crate) fn presented(&mut self, plan: Plan) {
        if self.0.len() == CAP {
            self.0.pop_back();
        }
        self.0.push_front(plan.semantic);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn r(x: i32, y: i32, w: i32, h: i32) -> Region {
        Region::new((x, y).into(), (w, h).into())
    }
    const WHOLE: (i32, i32) = (200, 150);
    fn full() -> Region {
        Region::from_size(WHOLE.into())
    }
    #[test]
    fn tooltip_disappearance_and_sample_source_union() {
        let j = Journal::default();
        let p = j.dock(full(), r(20, 70, 90, 70), r(40, 108, 100, 37), Some(1));
        assert!(p.is_partial());
        assert_eq!(p.paint, r(20, 70, 120, 75));
    }
    #[test]
    fn stale_back_buffer_reconstructs_all_intervening_frames() {
        let mut j = Journal::default();
        let a = r(1, 105, 10, 10);
        let b = r(30, 92, 17, 11);
        let c = r(80, 120, 25, 12);
        let d = r(106, 107, 8, 8);
        j.presented(j.dock(full(), a, b, Some(1)));
        j.presented(j.dock(full(), b, c, Some(1)));
        assert_eq!(
            j.dock(full(), c, d, Some(3)).paint,
            a.merge(b).merge(c).merge(d)
        );
        assert_eq!(j.dock(full(), c, d, Some(1)).paint, c.merge(d));
    }
    #[test]
    fn unknown_stale_or_missing_age_never_reuses_pixels() {
        let j = Journal::default();
        let d = r(1, 100, 10, 10);
        for age in [None, Some(0), Some(2), Some(99)] {
            assert_eq!(j.dock(full(), d, d, age).paint, full());
        }
        assert_eq!(j.dock(full(), d, r(-1, 10, 1, 1), Some(1)).reason, "bounds");
    }
    #[test]
    fn full_invalidation_propagates_until_old_buffer_rotates_out() {
        let mut j = Journal::default();
        let d = r(1, 100, 10, 10);
        j.presented(Plan::full(full(), "scene"));
        assert_eq!(j.dock(full(), d, d, Some(2)).paint, full());
        j.presented(j.dock(full(), d, d, None));
        assert!(j.dock(full(), d, d, Some(2)).is_partial());
        assert_eq!(j.dock(full(), d, d, Some(3)).paint, full());
    }
    #[test]
    fn old_mode_or_unknown_extent_forces_full_current_output() {
        let mut j = Journal::default();
        let d = r(2, 100, 10, 10);
        j.presented(Plan::full(r(0, 0, 400, 300), "resize"));
        let p = j.dock(full(), d, d, Some(2));
        assert_eq!(p.paint, full());
        assert!(!p.is_partial());
    }
    fn stamp(rect: Region) -> ElementStamp {
        ElementStamp {
            id: Id::new(),
            commit: CommitCounter::default(),
            rect,
            src: Rectangle::from_size((30., 20.).into()),
            transform: Transform::Normal,
            alpha: 1f32.to_bits(),
            opaque: Vec::new(),
            external_chrome: false,
        }
    }
    fn windows(elements: Vec<ElementStamp>) -> Windows {
        Windows {
            surfaces: elements,
            thumbs: vec![],
        }
    }
    #[test]
    fn translate_repaints_both_complete_shadowed_surfaces_clipped_to_output() {
        let a = stamp(r(-8, 20, 40, 30));
        let mut b = a.clone();
        b.rect.loc.x = 13;
        assert_eq!(
            windows(vec![a]).change(&windows(vec![b]), full(), false),
            Some((r(0, 20, 53, 30), "window-move"))
        );
    }
    #[test]
    fn real_resize_can_replace_its_own_buffer_but_not_silence_an_unrelated_commit() {
        let a = stamp(r(5, 10, 40, 20));
        let mut b = a.clone();
        b.rect.size.w = 55;
        b.src.size.w = 90.;
        b.commit.increment();
        assert_eq!(
            windows(vec![a.clone()]).change(&windows(vec![b.clone()]), full(), false),
            Some((r(5, 10, 55, 20), "window-resize"))
        );
        let c = stamp(r(40, 0, 30, 30));
        let mut d = c.clone();
        d.commit.increment();
        assert!(
            windows(vec![a, c])
                .change(&windows(vec![b, d]), full(), false)
                .is_none()
        );
    }
    #[test]
    fn new_removed_restacked_and_repeated_id_are_full_even_if_same_rect() {
        let a = stamp(r(5, 10, 40, 20));
        let b = stamp(r(60, 0, 40, 30));
        let mut m = a.clone();
        m.rect.loc.x += 1;
        for new in [
            vec![b.clone(), m.clone()],
            vec![m.clone()],
            vec![m.clone(), b.clone(), a.clone()],
        ] {
            assert!(
                windows(vec![a.clone(), b.clone()])
                    .change(&windows(new), full(), false)
                    .is_none()
            );
        }
        assert!(
            windows(vec![a.clone(), a.clone()])
                .change(&windows(vec![m.clone(), m]), full(), false)
                .is_none()
        );
    }
    #[test]
    fn content_only_transform_and_ssd_change_are_uncertified() {
        let a = stamp(r(60, 80, 30, 20));
        let mut b = a.clone();
        b.commit.increment();
        assert!(
            windows(vec![a.clone()])
                .change(&windows(vec![b.clone()]), full(), true)
                .is_none()
        );
        b.rect.loc.x += 2;
        b.transform = Transform::_90;
        assert!(
            windows(vec![a.clone()])
                .change(&windows(vec![b]), full(), true)
                .is_none()
        );
        let mut a = a;
        a.external_chrome = true;
        let mut b = a.clone();
        b.rect.loc.y += 2;
        assert!(
            windows(vec![a])
                .change(&windows(vec![b]), full(), false)
                .is_none()
        );
    }
    #[test]
    fn animation_requires_identical_thumbnail_membership_and_tracks_unrounded_alpha() {
        let a = stamp(r(10, 20, 30, 40));
        let mut b = a.clone();
        b.alpha = 0.99999f32.to_bits();
        assert!(
            windows(vec![a.clone()])
                .change(&windows(vec![b.clone()]), full(), false)
                .is_none()
        );
        assert_eq!(
            windows(vec![a.clone()]).change(&windows(vec![b.clone()]), full(), true),
            Some((a.rect, "window-animation"))
        );
        let mut target = windows(vec![b]);
        target.thumbs.push(stamp(r(85, 128, 20, 10)));
        assert!(windows(vec![a]).change(&target, full(), true).is_none());
    }
    #[test]
    fn glass_restores_whole_read_field_for_encoded_or_historical_overlap() {
        let mut j = Journal::default();
        let d = r(75, 100, 50, 40);
        let left = r(1, 5, 20, 20);
        let close = r(50, 125, 27, 1);
        assert_eq!(
            j.window(full(), left, (d, d), false, Some(1), "window-move")
                .paint,
            left
        );
        assert_eq!(
            j.window(full(), left, (d, d), true, Some(1), "window-move")
                .paint,
            left.merge(d)
        );
        assert_eq!(
            j.window(full(), close, (d, d), false, Some(1), "window-move")
                .paint,
            close.merge(d)
        );
        // Neither semantic rect touches the glass. The bounding repair for
        // a two-frame-old back buffer crosses it, so optical closure is needed.
        let low = r(150, 115, 5, 5);
        j.presented(j.window(full(), low, (d, d), false, Some(1), "window-move"));
        assert_eq!(
            j.window(full(), left, (d, d), false, Some(2), "window-move")
                .paint,
            low.merge(left).merge(d)
        );
    }
}
