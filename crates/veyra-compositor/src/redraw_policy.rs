//! Performance policy, never a source of validity for retained pixels.
//! Constants describe the measured tradeoff on the five-window workload
//! (see the window-damage and adaptive-windows benchmarks), not every GPU.
use crate::dock_damage::{Plan, Region};
use smithay::backend::renderer::element::{Element, Id};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Off,
    On,
    Auto,
}
impl Mode {
    pub(crate) fn parse(value: Option<&str>) -> Self {
        match value {
            Some("on") => Self::On,
            Some("auto") => Self::Auto,
            _ => Self::Off,
        }
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
            Self::Auto => "auto",
        }
    }
}

const BIG_OUTPUT: i64 = 1_000_000;
pub(crate) const MAX_ELEMENTS: usize = 24;
pub(crate) fn area(r: Region) -> i64 {
    i64::from(r.size.w.max(0)) * i64::from(r.size.h.max(0))
}

/// Pure integer decision, independent of renderer name, clock and focus. No
/// timing-feedback toggle: one slow swap must not change the next frame policy.
/// More complex scenes remain entirely outside this opt-in calibrated path.
pub(crate) fn area_useful(full: Region, paint: Region, kind: &str) -> bool {
    let total = area(full);
    let covered = area(paint);
    if !full.contains_rect(paint) || covered == 0 || total - covered < 65_536 {
        return false;
    }
    let max_percent = match (kind, total >= BIG_OUTPUT) {
        ("dock", _) => 20,
        // 2× five-window certified resizes covered 40.5–45.8%; the
        // previous 40% ceiling rejected all 118 frames in the auto run.
        ("window-resize", true) => 48,
        // Only the opt-in cost vote uses this tag. Single Restore is
        // identified by the actual compositor animation, never by a size
        // increase: maximize, a reversal to minimize, and overlapping
        // animations must keep the original conservative animation limit.
        ("window-restore", true) => 52,
        ("window-move" | "window-animation", true) => 42,
        ("window-move" | "window-resize" | "window-animation" | "window-restore", false) => 60,
        _ => return false,
    };
    i128::from(covered) * 100 <= i128::from(total) * max_percent
}

/// Lightweight *negative* preflight. A stable ordered identity and geometric
/// bounding union give a lower bound on how much a future certified plan
/// could save. This data NEVER permits a partial frame. Two vectors are
/// recycled; no cloning of src/pixels/opaque region lists on a rejected drag.
#[derive(Default)]
pub(crate) struct Probe {
    list: Vec<(Id, Region)>,
    surfaces: usize,
}
impl Probe {
    pub(crate) fn collect<A: Element, B: Element>(&mut self, a: &[A], b: &[B], scale: f64) {
        self.list.clear();
        self.surfaces = a.len();
        self.list
            .extend(a.iter().map(|e| (e.id().clone(), e.geometry(scale.into()))));
        self.list
            .extend(b.iter().map(|e| (e.id().clone(), e.geometry(scale.into()))));
    }
    pub(crate) fn reset(&mut self) {
        self.list.clear();
        self.surfaces = 0;
    }
    pub(crate) fn lower(
        &self,
        next: &Self,
        full: Region,
        animation: bool,
    ) -> Option<(&'static str, Region)> {
        if self.list.len() != next.list.len()
            || self.surfaces != next.surfaces
            || self.list.is_empty()
        {
            return None;
        }
        let mut bounds: Option<Region> = None;
        let mut resized = false;
        for ((ai, a), (bi, b)) in self.list.iter().zip(&next.list) {
            // Geometry from ordinary and XDG clients is untrusted. Only do
            // region arithmetic after validating all edges in a wider type.
            if ai != bi || !valid(*a) || !valid(*b) {
                return None;
            }
            if a == b {
                continue;
            }
            resized |= a.size != b.size;
            for r in [a, b].into_iter().filter_map(|r| full.intersection(*r)) {
                bounds = Some(bounds.map_or(r, |old| old.merge(r)));
            }
        }
        Some((
            if animation {
                "window-animation"
            } else if resized {
                "window-resize"
            } else {
                "window-move"
            },
            bounds?,
        ))
    }
}
fn valid(r: Region) -> bool {
    !r.is_empty()
        && i64::from(r.loc.x).abs() <= 1_000_000
        && i64::from(r.loc.y).abs() <= 1_000_000
        && r.size.w <= 1_000_000
        && r.size.h <= 1_000_000
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SeenMotion {
    None,
    SingleRestore,
    Other,
}

#[derive(Clone, Copy)]
pub(crate) struct Selection {
    motion: SeenMotion,
    pub(crate) kind: &'static str,
    pub(crate) pixels: i64,
    pub(crate) scope: &'static str,
    pub(crate) why: &'static str,
}
impl Selection {
    pub(crate) fn new(mode: Mode) -> Self {
        Self {
            motion: SeenMotion::None,
            kind: "none",
            pixels: 0,
            scope: "none",
            why: if mode == Mode::Auto {
                "uncertified"
            } else {
                "forced"
            },
        }
    }
    /// Record actual transitions contributing to this frame, including
    /// unrelated motions. A second one always clears the restore exception.
    pub(crate) fn observe_motion(&mut self, restore: bool) {
        self.motion = match (self.motion, restore) {
            (SeenMotion::None, true) => SeenMotion::SingleRestore,
            _ => SeenMotion::Other,
        };
    }
    pub(crate) fn cost_kind(&self, kind: &'static str) -> &'static str {
        if kind == "window-animation" && self.motion == SeenMotion::SingleRestore {
            "window-restore"
        } else {
            kind
        }
    }
    pub(crate) fn candidate(&mut self, kind: &'static str, region: Region, scope: &'static str) {
        self.kind = kind;
        self.pixels = area(region);
        self.scope = scope;
    }
    pub(crate) fn final_plan(&mut self, full: Region, plan: Plan) -> Plan {
        if !plan.is_partial() {
            return plan;
        }
        let kind = self.cost_kind(plan.reason);
        self.candidate(kind, plan.paint, "certified");
        if area_useful(full, plan.paint, kind) {
            self.why = "accept";
            plan
        } else {
            self.why = "area";
            plan.full_paint(full, "auto-area")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn r(w: i32, h: i32) -> Region {
        Region::from_size((w, h).into())
    }
    #[test]
    fn old_switches_keep_their_meaning() {
        assert_eq!(Mode::parse(None), Mode::Off);
        assert_eq!(Mode::parse(Some("yes")), Mode::Off);
        assert_eq!(Mode::parse(Some("off")), Mode::Off);
        assert_eq!(Mode::parse(Some("on")), Mode::On);
        assert_eq!(Mode::parse(Some("auto")), Mode::Auto);
    }
    #[test]
    fn measured_area_boundaries_are_inclusive_and_physical() {
        assert!(area_useful(r(1600, 1000), r(672, 1000), "window-move"));
        assert!(!area_useful(r(1600, 1000), r(673, 1000), "window-move"));
        assert!(area_useful(r(1600, 1000), r(768, 1000), "window-resize"));
        assert!(!area_useful(r(1600, 1000), r(769, 1000), "window-resize"));
        assert!(area_useful(r(800, 500), r(460, 500), "window-resize"));
        assert!(!area_useful(r(800, 500), r(481, 500), "window-animation"));
    }
    #[test]
    fn restore_limit_requires_exactly_one_actual_restore_and_a_certificate() {
        use crate::dock_damage::Journal;
        let full = r(1600, 1000);
        let glass = Region::new((1450, 930).into(), (36, 30).into());
        let output = |w, age| {
            Journal::default().window(
                full,
                r(w, 1000),
                (glass, glass),
                false,
                age,
                "window-animation",
            )
        };
        let mut single = Selection::new(Mode::Auto);
        assert!(!single.final_plan(full, output(832, Some(1))).is_partial());
        single.observe_motion(true);
        assert_eq!(single.cost_kind("window-move"), "window-move");
        assert_eq!(single.cost_kind("window-resize"), "window-resize");
        let accepted = single.final_plan(full, output(832, Some(1)));
        assert_eq!(single.kind, "window-restore");
        assert_eq!(accepted.reason, "window-animation"); // canonical path unchanged
        assert!(accepted.is_partial());
        assert!(!single.final_plan(full, output(833, Some(1))).is_partial());
        assert!(!single.final_plan(full, output(700, None)).is_partial());
        for seq in [&[false][..], &[true, true], &[false, true], &[true, false]] {
            let mut other = Selection::new(Mode::Auto);
            for &restoring in seq {
                other.observe_motion(restoring);
            }
            assert_eq!(other.cost_kind("window-animation"), "window-animation");
            assert!(!other.final_plan(full, output(673, Some(1))).is_partial());
        }
    }
    #[test]
    fn rejects_tiny_saving_unknown_action_unbounded_or_full_damage() {
        assert!(!area_useful(r(200, 200), r(3, 4), "dock"));
        assert!(!area_useful(r(800, 500), r(32, 48), "unknown"));
        assert!(!area_useful(r(800, 500), r(801, 1), "window-move"));
        assert!(!area_useful(r(800, 500), r(800, 500), "window-move"));
    }
    #[test]
    fn preflight_never_matches_reordered_or_unsafe_geometry() {
        let a = Id::new();
        let b = Id::new();
        let mk = |v| Probe {
            list: v,
            surfaces: 2,
        };
        let before = mk(vec![(a.clone(), r(3, 4)), (b.clone(), r(4, 6))]);
        assert!(
            before
                .lower(
                    &mk(vec![(b.clone(), r(5, 4)), (a.clone(), r(4, 6))]),
                    r(800, 500),
                    false
                )
                .is_none()
        );
        assert!(
            before
                .lower(
                    &mk(vec![
                        (a, r(5, 4)),
                        (b, Region::new((i32::MAX, 1).into(), (10, 10).into()))
                    ]),
                    r(800, 500),
                    false
                )
                .is_none()
        );
    }

    #[test]
    fn veto_after_certification_preserves_proven_semantic_history() {
        use crate::dock_damage::Journal;
        let full = r(1600, 1000);
        let big = r(792, 1000);
        let glass = Region::new((1550, 960).into(), (30, 35).into());
        let mut journal = Journal::default();
        let old = journal.window(full, big, (glass, glass), false, Some(1), "window-resize");
        assert!(old.is_partial());
        let mut choice = Selection::new(Mode::Auto);
        let reject = choice.final_plan(full, old);
        assert!(!reject.is_partial());
        assert_eq!(reject.paint, full);
        assert_eq!(choice.scope, "certified");
        journal.presented(reject);
        let smaller = Region::new((40, 100).into(), (20, 10).into());
        let repaint = journal.window(full, smaller, (glass, glass), false, Some(2), "window-move");
        assert_eq!(repaint.paint, big);
    }
}
