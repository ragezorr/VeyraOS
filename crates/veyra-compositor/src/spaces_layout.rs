//! Native logical geometry and exact hit targets for Mission Control's Spaces.
//!
//! Measurements: MacMost, 24 Nov 2026, Golden Gate release recording
//! (1280x720 logical; clean frames 6/34/38): the collapsed strip is 40px,
//! expanded strip 146px, expanded desktop previews y=28, h=90 with aspect
//! equal to the display, pitch 192px for 160px thumbnails, labels below.
//! The add glyph is 26px from the right edge and centered at y20 or y78.
//! No images or workspaces are manufactured here; the controller supplies
//! stable IDs of real workspaces and the renderer supplies real thumbnails.

use smithay::utils::{Logical, Point, Rectangle, Size};
use veyra_ui::Fonts;

type Rect = Rectangle<i32, Logical>;

pub(crate) use crate::spaces::MAX_SPACES;
pub(crate) const COLLAPSED_HEIGHT: i32 = 40;
pub(crate) const EXPANDED_HEIGHT: i32 = 146;

#[derive(Clone, Debug)]
pub(crate) struct SpaceInput<T> {
    pub id: T,
    pub title: String,
    pub active: bool,
    pub can_close: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct SpaceCard<T> {
    pub id: T,
    pub title: String,
    pub active: bool,
    /// Collapsed title target; empty when expanded.
    pub chip: Rect,
    /// Exact live preview footprint; empty when collapsed.
    pub thumbnail: Rect,
    pub label: Rect,
    /// Only painted/hit when this card is hovered and can actually close.
    pub close: Option<Rect>,
    /// Whole card hit/hover area, excluding neighboring gaps.
    pub slot: Rect,
}

#[derive(Clone, Debug)]
pub(crate) struct SpacesLayout<T> {
    pub output: Size<i32, Logical>,
    pub strip: Rect,
    pub expanded: bool,
    pub cards: Vec<SpaceCard<T>>,
    /// Add glyph and its input region, absent when capacity is reached.
    pub plus: Option<Rect>,
    /// The half-width wallpaper preview that the add target reveals on hover
    /// in expanded mode. Its content is the actual blank-desktop wallpaper.
    pub plus_preview: Option<Rect>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SpaceHit<T> {
    Select(T),
    Close(T),
    Add,
    Strip,
}

pub(crate) fn spaces_height(size: Size<i32, Logical>, expanded: bool) -> i32 {
    let h = size.h.max(0);
    let collapsed = COLLAPSED_HEIGHT.min(h);
    if expanded {
        // A short nested output still has usable space for real window
        // previews below the strip; never consume the entire output there.
        EXPANDED_HEIGHT.min((h / 2).max(collapsed)).min(h)
    } else {
        collapsed
    }
}

fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
    Rect::new((x, y).into(), (width.max(0), height.max(0)).into())
}

/// Shared eased animation geometry. The caller keeps true final hit targets
/// until the moving layout is actually settled/presented.
pub(crate) fn interpolate_rect(from: Rect, to: Rect, progress: f64) -> Rect {
    let t = if progress.is_finite() {
        progress.clamp(0., 1.)
    } else {
        0.
    };
    let t = t * t * (3. - 2. * t);
    let blend = |a: i32, b: i32| (f64::from(a) + (f64::from(b) - f64::from(a)) * t).round() as i32;
    rect(
        blend(from.loc.x, to.loc.x),
        blend(from.loc.y, to.loc.y),
        blend(from.size.w, to.size.w),
        blend(from.size.h, to.size.h),
    )
}

fn point_rect(r: Rect) -> Rect {
    rect(
        r.loc.x.saturating_add(r.size.w / 2),
        r.loc.y.saturating_add(r.size.h / 2),
        0,
        0,
    )
}

fn inside(r: Rect, point: Point<f64, Logical>) -> bool {
    !r.size.is_empty() && r.to_f64().contains(point)
}

fn center_x(output_width: i32, total_width: i32) -> i32 {
    (output_width.saturating_sub(total_width) / 2).max(0)
}

fn fit_aspect(output: Size<i32, Logical>, max_w: i32, max_h: i32) -> Size<i32, Logical> {
    if output.w <= 0 || output.h <= 0 || max_w <= 0 || max_h <= 0 {
        return (0, 0).into();
    }
    let factor =
        (f64::from(max_w) / f64::from(output.w)).min(f64::from(max_h) / f64::from(output.h));
    (
        (f64::from(output.w) * factor).round().max(1.) as i32,
        (f64::from(output.h) * factor).round().max(1.) as i32,
    )
        .into()
}

impl<T: Clone + Eq> SpacesLayout<T> {
    pub fn new(
        size: Size<i32, Logical>,
        inputs: &[SpaceInput<T>],
        expanded: bool,
        can_add: bool,
    ) -> Self {
        let output: Size<i32, Logical> = (size.w.max(0), size.h.max(0)).into();
        let strip_h = spaces_height(output, expanded);
        let w = output.w;
        let count = inputs.len().min(MAX_SPACES);
        let add_enabled =
            can_add && count < MAX_SPACES && w >= (count as i32 + 2).max(16) && strip_h > 0;
        let mut layout = Self {
            output,
            strip: rect(0, 0, w, strip_h),
            expanded,
            cards: Vec::with_capacity(count),
            plus: None,
            plus_preview: None,
        };
        if w == 0 || strip_h == 0 {
            return layout;
        }
        let control_width = 52.min(w / 3).min((w - count as i32).max(0) / 2).max(1);
        let control_height = 40.min(strip_h);
        let plus_center_y = if expanded {
            (strip_h / 2 + 5).min(strip_h - control_height / 2)
        } else {
            strip_h / 2
        };
        if add_enabled {
            layout.plus = Some(rect(
                w - control_width,
                (plus_center_y - control_height / 2).max(0),
                control_width,
                control_height,
            ));
        }
        if expanded {
            layout.expanded_cards(&inputs[..count], control_width, add_enabled);
        } else {
            layout.collapsed_cards(&inputs[..count], control_width, add_enabled);
        }
        layout
    }

    fn collapsed_cards(&mut self, inputs: &[SpaceInput<T>], control_width: i32, can_add: bool) {
        let count = inputs.len() as i32;
        if count == 0 {
            return;
        }
        let w = self.output.w;
        // Keep the title group centered in the real output, while reserving
        // symmetrical gutters for the add control. On narrow outputs all
        // real desktop IDs remain reachable rather than overlapping labels.
        let side = if can_add { control_width } else { 8.min(w / 8) };
        let side = side.min((w - count).max(0) / 2);
        let available = (w - side * 2).max(0);
        if available < count {
            return;
        }
        // Actual Oct 27 release recording, two collapsed desktops:
        // active chip x553..639 (86px), pitch88, y8..32, group center640.
        // The inactive title is plain text in an identically padded cell.
        // Natural widths use the actual bundled font at 14px; do not force
        // English widths onto longer Russian titles.
        let gap = 2.min((available - count).max(0) / count.saturating_mul(3).max(1));
        let width_budget = available - gap * (count - 1);
        let desired: Vec<i32> = inputs
            .iter()
            .map(|space| {
                (Fonts::bundled_regular_width(&space.title, 14.).ceil() as i32 + 20).clamp(34, 240)
            })
            .collect();
        let desired_total: i32 = desired.iter().sum();
        let mut widths = desired.clone();
        if desired_total > width_budget {
            // Proportional shrink with bounded integer rounding. Every slot
            // retains a positive hit region in compact supported sizes.
            let factor = f64::from(width_budget) / f64::from(desired_total);
            widths = desired
                .iter()
                .map(|width| (f64::from(*width) * factor).floor().max(1.) as i32)
                .collect();
            while widths.iter().sum::<i32>() > width_budget {
                let Some((_, largest)) = widths
                    .iter_mut()
                    .enumerate()
                    .max_by_key(|(_, width)| **width)
                else {
                    break;
                };
                *largest = (*largest - 1).max(1);
            }
        }
        let total = widths.iter().sum::<i32>() + gap * (count - 1);
        let mut x = center_x(w, total);
        let chip_h = 24.min(self.strip.size.h);
        let y = (self.strip.size.h - chip_h) / 2;
        for (space, width) in inputs.iter().zip(widths) {
            let chip = rect(x, y, width, chip_h);
            self.cards.push(SpaceCard {
                id: space.id.clone(),
                title: space.title.clone(),
                active: space.active,
                chip,
                thumbnail: rect(x, y, 0, 0),
                label: rect(x, y, 0, 0),
                close: None,
                slot: chip,
            });
            x += width + gap;
        }
    }

    fn expanded_cards(&mut self, inputs: &[SpaceInput<T>], control_width: i32, can_add: bool) {
        let count = inputs.len() as i32;
        let strip_h = self.strip.size.h;
        let w = self.output.w;
        let label_h = 16.min(strip_h / 5);
        let label_gap = 7.min(strip_h / 20);
        let thumb_y = 28.min(strip_h / 5);
        let max_h = 90.min((strip_h - thumb_y - label_h - label_gap - 5.min(strip_h / 15)).max(0));
        let nominal = fit_aspect(self.output, w, max_h);
        let half_nominal_w = (nominal.w / 2).max(1);
        if can_add && max_h > 0 {
            let half = half_nominal_w.min(w / 3).min((w - count).max(0) / 2).max(1);
            // Verified right-edge hover preview from the release recording:
            // 80x90 at x1200,y32 on a 1280x720 output.
            self.plus_preview = Some(rect(
                w - half,
                (thumb_y + 4).min((strip_h - nominal.h).max(0)),
                half,
                nominal.h,
            ));
        }
        if count == 0 {
            return;
        }
        let side = if can_add {
            control_width.max(self.plus_preview.map_or(0, |r| r.size.w.saturating_add(4)))
        } else {
            8
        };
        let side = side.min((w - count).max(0) / 2);
        let available = (w - 2 * side).max(0);
        if available < count || max_h < 1 {
            return;
        }
        let gap = 32.min((available - count).max(0) / (count.saturating_mul(6)).max(1));
        // If the normal pitch fits, retain the measured 32px gap. Uniformly
        // fit all cards only when necessary; every thumbnail derives from
        // the same real screen aspect ratio.
        let gap = if nominal
            .w
            .saturating_mul(count)
            .saturating_add(32 * (count - 1))
            <= available
        {
            32
        } else {
            gap
        };
        let slot_w = ((available - gap * (count - 1)) / count).max(0);
        let thumbnail_size = fit_aspect(self.output, slot_w, max_h);
        if thumbnail_size.is_empty() {
            return;
        }
        let total = thumbnail_size.w.saturating_mul(count) + gap * (count - 1);
        let mut x = center_x(w, total);
        // When horizontally constrained, center reduced-height cards in the
        // original 90px preview band instead of pinning them to the top.
        let y = thumb_y + (max_h - thumbnail_size.h) / 2;
        for space in inputs {
            let thumbnail = Rect::new((x, y).into(), thumbnail_size);
            let label = rect(
                x,
                y + thumbnail_size.h + label_gap,
                thumbnail_size.w,
                label_h,
            );
            let slot = rect(
                x,
                y,
                thumbnail_size.w,
                thumbnail_size.h + label_gap + label_h,
            );
            // Verified 19 Nov 2026 release recording: D22 filled circle
            // centered at the thumbnail's upper-left corner. At compact
            // widths shrink only as needed so neighboring targets stay disjoint.
            let close_size = 22.min(2 * gap).min(thumbnail_size.w).min(thumbnail_size.h);
            let close = (space.can_close && count > 1 && close_size >= 8).then(|| {
                let protrude = close_size / 2;
                rect(
                    (x - protrude).clamp(0, w - close_size),
                    (y - protrude).clamp(0, strip_h - close_size),
                    close_size,
                    close_size,
                )
            });
            self.cards.push(SpaceCard {
                id: space.id.clone(),
                title: space.title.clone(),
                active: space.active,
                chip: rect(x, y, 0, 0),
                thumbnail,
                label,
                close,
                slot,
            });
            x += thumbnail_size.w + gap;
        }
    }

    /// Interpolate a disposable visual layout from the prior presented
    /// layout. Match stable space identities, never displayed order/index.
    /// New real desks enter from the Add side, removed IDs disappear at once.
    /// Keep the final layout for input when animation is finished.
    pub fn interpolate(&self, from: &Self, progress: f64) -> Self {
        if progress >= 1. || self.output != from.output {
            return self.clone();
        }
        let mix = |a, b| interpolate_rect(a, b, progress);
        let mut visual = self.clone();
        visual.strip = mix(from.strip, self.strip);
        visual.plus = self
            .plus
            .map(|target| mix(from.plus.unwrap_or(target), target));
        visual.plus_preview = self
            .plus_preview
            .map(|target| mix(from.plus_preview.unwrap_or(target), target));
        for card in &mut visual.cards {
            let target = card.clone();
            if let Some(prior) = from.cards.iter().find(|old| old.id == target.id) {
                let old_chip = if prior.chip.size.is_empty() {
                    prior.label
                } else {
                    prior.chip
                };
                let old_thumbnail = if prior.thumbnail.size.is_empty() {
                    point_rect(old_chip)
                } else {
                    prior.thumbnail
                };
                let old_label = if prior.label.size.is_empty() {
                    old_chip
                } else {
                    prior.label
                };
                card.chip = mix(old_chip, target.chip);
                card.thumbnail = mix(old_thumbnail, target.thumbnail);
                card.label = mix(old_label, target.label);
                card.slot = mix(prior.slot, target.slot);
                card.close = target
                    .close
                    .map(|r| mix(prior.close.unwrap_or_else(|| point_rect(old_thumbnail)), r));
            } else {
                let add = from.plus.unwrap_or_else(|| rect(self.output.w, 0, 0, 0));
                if self.expanded {
                    // Actual release animation begins with the new preview
                    // partially exposed on the right. Keep its true aspect;
                    // ordinary output damage clipping hides off-edge pixels.
                    let origin_x = self.output.w.saturating_sub(target.thumbnail.size.w / 2);
                    let origin_y = from
                        .plus_preview
                        .map_or(target.thumbnail.loc.y, |r| r.loc.y);
                    let shift = origin_x.saturating_sub(target.thumbnail.loc.x);
                    let shift_y = origin_y.saturating_sub(target.thumbnail.loc.y);
                    let origin = |r: Rect| {
                        rect(
                            r.loc.x.saturating_add(shift),
                            r.loc.y.saturating_add(shift_y),
                            r.size.w,
                            r.size.h,
                        )
                    };
                    card.thumbnail = mix(origin(target.thumbnail), target.thumbnail);
                    card.label = mix(origin(target.label), target.label);
                    card.slot = mix(origin(target.slot), target.slot);
                    card.close = target.close.map(|r| mix(origin(r), r));
                } else {
                    card.chip = mix(point_rect(add), target.chip);
                    card.slot = card.chip;
                }
            }
        }
        visual
    }

    pub fn over_plus(&self, point: Point<f64, Logical>) -> bool {
        self.plus.is_some_and(|r| inside(r, point))
            || self.plus_preview.is_some_and(|r| inside(r, point))
    }

    /// Hover only real cards, not the gaps or a fabricated destination.
    pub fn hovered(&self, point: Point<f64, Logical>) -> Option<&T> {
        self.cards
            .iter()
            .find(|card| inside(card.slot, point) || card.close.is_some_and(|r| inside(r, point)))
            .map(|card| &card.id)
    }

    /// Input model is shared by drawing, pointer press/release, and drag.
    /// A close button only resolves if the caller has painted its card's
    /// hover state; capture the ID at press and re-hit before release.
    pub fn hit(&self, point: Point<f64, Logical>, hovered: Option<&T>) -> Option<SpaceHit<T>> {
        if !inside(self.strip, point) {
            return None;
        }
        if self.over_plus(point) {
            return Some(SpaceHit::Add);
        }
        for card in &self.cards {
            if hovered == Some(&card.id) && card.close.is_some_and(|r| inside(r, point)) {
                return Some(SpaceHit::Close(card.id.clone()));
            }
            if inside(card.slot, point) {
                return Some(SpaceHit::Select(card.id.clone()));
            }
        }
        Some(SpaceHit::Strip)
    }

    /// A dragged real window may drop on an existing expanded space's
    /// thumbnail. A label or add button is not a workspace thumbnail.
    pub fn drop_target(&self, point: Point<f64, Logical>) -> Option<&T> {
        self.expanded.then_some(())?;
        self.cards
            .iter()
            .find(|card| inside(card.thumbnail, point))
            .map(|card| &card.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(id: u64, active: bool, can_close: bool) -> SpaceInput<u64> {
        SpaceInput {
            id,
            title: format!("Рабочий стол {id}"),
            active,
            can_close,
        }
    }

    fn center(r: Rect) -> Point<f64, Logical> {
        (
            f64::from(r.loc.x) + f64::from(r.size.w) / 2.,
            f64::from(r.loc.y) + f64::from(r.size.h) / 2.,
        )
            .into()
    }

    #[test]
    fn measured_release_three_desktop_strip_at_reference_scale() {
        let inputs = [
            input(7, true, true),
            input(19, false, true),
            input(42, false, true),
        ];
        let layout = SpacesLayout::new((1280, 720).into(), &inputs, true, true);
        assert_eq!(layout.strip, rect(0, 0, 1280, 146));
        for (card, (id, x)) in layout.cards.iter().zip([(7, 368), (19, 560), (42, 752)]) {
            assert_eq!(card.id, id);
            assert_eq!(card.thumbnail, rect(x, 28, 160, 90));
            assert_eq!(card.label, rect(x, 125, 160, 16));
            assert_eq!(layout.drop_target(center(card.thumbnail)), Some(&id));
            assert_eq!(
                layout.hit(center(card.thumbnail), None),
                Some(SpaceHit::Select(id))
            );
            let close = card.close.unwrap();
            assert_eq!(close, rect(x - 11, 17, 22, 22));
            assert_eq!(
                layout.hit(center(close), Some(&id)),
                Some(SpaceHit::Close(id))
            );
            assert_ne!(layout.hit(center(close), None), Some(SpaceHit::Close(id)));
        }
        assert_eq!(center(layout.plus.unwrap()), (1254., 78.).into());
        assert_eq!(layout.plus_preview.unwrap(), rect(1200, 32, 80, 90));
        let compact = SpacesLayout::new((1280, 720).into(), &inputs, false, true);
        assert_eq!(compact.strip.size.h, 40);
        assert_eq!(center(compact.plus.unwrap()), (1254., 20.).into());
        assert!(
            compact
                .cards
                .iter()
                .all(|c| c.thumbnail.size.is_empty() && c.close.is_none())
        );
        assert_eq!(compact.drop_target(center(compact.cards[0].chip)), None);
        assert_eq!(compact.hovered(center(compact.cards[1].chip)), Some(&19));
    }

    #[test]
    fn measured_release_collapsed_two_title_cells_use_natural_width_and_two_pixel_gap() {
        let mut inputs = [input(7, true, true), input(19, false, true)];
        inputs[0].title = "Desktop 1".into();
        inputs[1].title = "Desktop 2".into();
        let layout = SpacesLayout::new((1280, 720).into(), &inputs, false, true);
        assert_eq!(layout.strip.size.h, 40);
        let first = layout.cards[0].chip;
        let second = layout.cards[1].chip;
        assert_eq!(first.loc.y, 8);
        assert_eq!(first.size.h, 24);
        assert_eq!(second.loc.x - first.loc.x - first.size.w, 2);
        assert!((first.loc.x + second.loc.x + second.size.w - 1280).abs() <= 1);
        // Apple's SF and Veyra's approved Inter differ slightly in glyph
        // advances. Keep the original padding and density, with a small
        // tolerance only for the natural text widths.
        assert!(
            (first.size.w - 86).abs() <= 4,
            "actual width={}",
            first.size.w
        );
        assert!((first.loc.x - 553).abs() <= 4, "actual x={}", first.loc.x);
        assert!(layout.cards[0].active && !layout.cards[1].active);
        inputs[0].title = "Рабочий стол 1".into();
        inputs[1].title = "Рабочий стол 2".into();
        let localized = SpacesLayout::new((390, 670).into(), &inputs, false, true);
        assert_eq!(
            localized.cards[1].chip.loc.x
                - localized.cards[0].chip.loc.x
                - localized.cards[0].chip.size.w,
            2
        );
        assert!(
            localized
                .cards
                .iter()
                .all(|card| card.chip.size.w > first.size.w)
        );
        assert!(
            localized
                .cards
                .iter()
                .all(|card| !card.slot.overlaps(localized.plus.unwrap()))
        );
    }

    #[test]
    fn compact_eight_real_desktop_targets_fit_without_overlap_or_stale_add() {
        let inputs: Vec<_> = (0..8).map(|n| input(100 + n * 9, n == 3, true)).collect();
        for size in [(390, 670).into(), (670, 390).into(), (1000, 670).into()] {
            for expanded in [false, true] {
                let layout = SpacesLayout::new(size, &inputs, expanded, true);
                assert_eq!(layout.cards.len(), 8);
                assert_eq!(layout.output, size);
                assert!(layout.plus.is_none() && layout.plus_preview.is_none());
                for (i, card) in layout.cards.iter().enumerate() {
                    let slot = card.slot;
                    assert!(slot.loc.x >= 0 && slot.loc.y >= 0);
                    assert!(slot.loc.x + slot.size.w <= size.w);
                    assert!(slot.loc.y + slot.size.h <= layout.strip.size.h);
                    assert!(layout.cards[i + 1..].iter().all(|b| !slot.overlaps(b.slot)));
                    assert_eq!(
                        layout.hit(
                            center(if expanded { card.thumbnail } else { card.chip }),
                            None
                        ),
                        Some(SpaceHit::Select(card.id))
                    );
                    if expanded {
                        let p = card.thumbnail.size;
                        let error = (i64::from(p.w) * i64::from(size.h)
                            - i64::from(p.h) * i64::from(size.w))
                        .abs();
                        assert!(error <= i64::from(size.w) + i64::from(size.h));
                        if let Some(close) = card.close {
                            assert!(close.loc.x >= 0 && close.loc.y >= 0);
                            assert!(close.loc.x + close.size.w <= size.w);
                            assert!(close.loc.y + close.size.h <= layout.strip.size.h);
                            assert!(
                                layout
                                    .cards
                                    .iter()
                                    .filter(|b| b.id != card.id)
                                    .all(|b| !close.overlaps(b.slot))
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn compact_seven_desktops_keep_add_and_close_targets_disjoint() {
        let inputs: Vec<_> = (0..7).map(|n| input(n + 1, n == 0, true)).collect();
        for expanded in [false, true] {
            let layout = SpacesLayout::new((390, 670).into(), &inputs, expanded, true);
            assert_eq!(layout.cards.len(), 7);
            let plus = layout.plus.unwrap();
            for card in &layout.cards {
                assert!(!plus.overlaps(card.slot));
                if let Some(half) = layout.plus_preview {
                    assert!(!half.overlaps(card.slot));
                }
                if let Some(close) = card.close {
                    assert!(!plus.overlaps(close));
                    assert!(
                        layout
                            .cards
                            .iter()
                            .filter(|c| c.id != card.id)
                            .all(|c| !close.overlaps(c.slot))
                    );
                }
                assert_eq!(
                    layout.hit(center(card.slot), None),
                    Some(SpaceHit::Select(card.id))
                );
            }
        }
    }

    #[test]
    fn final_space_cannot_close_and_blank_strip_has_no_desktop_id() {
        let layout = SpacesLayout::new((390, 670).into(), &[input(99, true, true)], true, true);
        assert!(layout.cards[0].close.is_none());
        let add = center(layout.plus.unwrap());
        assert!(layout.over_plus(add));
        assert_eq!(layout.hit(add, None), Some(SpaceHit::Add));
        assert_eq!(layout.drop_target(add), None);
        assert_eq!(layout.hit((1., 1.).into(), None), Some(SpaceHit::Strip));
        assert_eq!(layout.hit((0., 200.).into(), None), None);
        let empty = SpacesLayout::<u64>::new((0, 0).into(), &[], false, true);
        assert!(empty.cards.is_empty() && empty.plus.is_none());
    }

    #[test]
    fn animated_spaces_keep_real_ids_and_exact_settled_targets() {
        let size = (1280, 720).into();
        let old = [input(7, true, true), input(19, false, true)];
        let collapsed = SpacesLayout::new(size, &old, false, true);
        let expanded = SpacesLayout::new(size, &old, true, true);
        let mid = expanded.interpolate(&collapsed, 0.5);
        assert_eq!(mid.strip.size.h, 93);
        assert_eq!(mid.cards[0].id, 7);
        assert_eq!(mid.cards[0].thumbnail.size.h, 45);
        assert_eq!(mid.cards[0].thumbnail.size.w, 80);
        assert_eq!(
            expanded.interpolate(&collapsed, 1.).cards[1].thumbnail,
            expanded.cards[1].thumbnail
        );
        let added = SpacesLayout::new(
            size,
            &[
                input(7, true, true),
                input(19, false, true),
                input(42, false, true),
            ],
            true,
            true,
        );
        let entering = added.interpolate(&expanded, 0.);
        assert_eq!(entering.cards[0].thumbnail, expanded.cards[0].thumbnail);
        assert_eq!(entering.cards[2].id, 42);
        assert_eq!(entering.cards[2].thumbnail.loc.x, 1200);
        assert_eq!(
            entering.cards[2].thumbnail.size,
            added.cards[2].thumbnail.size
        );
        let removed = expanded.interpolate(&added, 0.5);
        assert!(removed.cards.iter().all(|card| card.id != 42));
    }

    #[test]
    fn physical_scale_conversion_rounds_same_logical_edges() {
        let inputs = [input(1, true, true), input(8, false, true)];
        let layout = SpacesLayout::new((1000, 670).into(), &inputs, true, true);
        for card in &layout.cards {
            let logical = card.thumbnail;
            let pixels: Rectangle<i32, smithay::utils::Physical> =
                logical.to_physical_precise_round(2.);
            assert_eq!(pixels.loc.x, logical.loc.x * 2);
            assert_eq!(pixels.loc.y, logical.loc.y * 2);
            assert_eq!(pixels.size.w, logical.size.w * 2);
            assert_eq!(pixels.size.h, logical.size.h * 2);
        }
    }
}
