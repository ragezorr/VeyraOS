//! V41 Dock input/motion, ported from astra-v18-native-dock-motion.
#[path = "dock_tooltip_fade.rs"]
mod tooltip;
use std::time::{Duration, Instant};
use veyra_shell::{
    App, DockSystemItem, DockTarget, Layout, MAX_EXTERNAL_DOCK_SLOTS, MAX_RIGHT_DOCK_SLOTS,
};

const STEPS: f32 = 1000.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Presentation {
    pub steps: [u16; App::COUNT],
    pub label: Option<App>,
    pub external_steps: [u16; MAX_EXTERNAL_DOCK_SLOTS],
    pub external_label: Option<usize>,
    pub system_label: Option<DockSystemItem>,
    pub thumbnail_label: Option<App>,
    pub right_steps: [u16; MAX_RIGHT_DOCK_SLOTS],
    pub label_alpha: u8,
}

impl Presentation {
    pub fn factors(self) -> [f32; App::COUNT] {
        self.steps.map(|steps| 1. + f32::from(steps) / STEPS)
    }
    pub fn external_factors(self) -> [f32; MAX_EXTERNAL_DOCK_SLOTS] {
        self.external_steps
            .map(|steps| 1. + f32::from(steps) / STEPS)
    }
    /// A Dock menu freezes its presented icon pose, not its hover label.
    /// Compare this same visible state both when choosing a wake deadline
    /// and when deciding to paint. Otherwise a masked tooltip can keep the
    /// idle event loop runnable indefinitely without submitting any frames.
    pub(crate) fn visible_with_menu(mut self, menu_open: bool) -> Self {
        if menu_open {
            self.label = None;
            self.external_label = None;
            self.system_label = None;
            self.thumbnail_label = None;
            self.label_alpha = 0;
        }
        self
    }

    pub fn target_label(self) -> Option<DockTarget> {
        self.label
            .map(DockTarget::Native)
            .or_else(|| self.external_label.map(DockTarget::External))
            .or_else(|| self.system_label.map(DockTarget::System))
            .or_else(|| self.thumbnail_label.map(DockTarget::Thumbnail))
    }
}

fn layout_pitch(layout: &Layout) -> f64 {
    let center = |r: veyra_shell::Rect| f64::from(r.x) + f64::from(r.width) * 0.5;
    let first = layout.dock_apps().first().map(|app| layout.icon(*app));
    layout
        .dock_apps()
        .windows(2)
        .next()
        .map(|pair| (center(layout.icon(pair[1])) - center(layout.icon(pair[0]))).abs())
        .or_else(|| {
            first.map(|r| {
                if let Some(extra) = layout.external_icon(0) {
                    (center(extra) - center(r)).abs()
                } else {
                    f64::from(r.width) + 4.
                }
            })
        })
        .unwrap_or(1.)
}
fn magnification_peak(layout: &Layout) -> f64 {
    let percent = f64::from(layout.magnification_percent());
    if percent <= 100. {
        0.58 * percent / 100.
    } else {
        0.58 + (percent - 100.) * 0.25 / 50.
    }
}

pub(crate) fn growth(layout: &Layout, pointer: Option<f64>) -> [f32; App::COUNT] {
    let Some(pointer) = pointer else {
        return [0.; App::COUNT];
    };
    let center = |app| {
        let r = layout.icon(app);
        f64::from(r.x) + f64::from(r.width) * 0.5
    };
    let pitch = layout_pitch(layout);
    if pitch < 1. {
        return [0.; App::COUNT];
    }
    let mut g = App::ALL.map(|app| {
        if !layout.dock_apps().contains(&app) {
            return 0.;
        }
        let t = (center(app) - pointer).abs() / (pitch * 3.05);
        if t >= 1. {
            0.
        } else {
            (magnification_peak(layout) * (1. + (std::f64::consts::PI * t).cos()) * 0.5) as f32
        }
    });
    let tray = layout.dock();
    let viewport = f64::from(layout.bar().width);
    let margin = (f64::from(tray.x) - 2.)
        .min(viewport - f64::from(tray.x) - f64::from(tray.width) - 2.)
        .max(0.)
        * 2.;
    let spread = f64::from(g.iter().sum::<f32>() * layout.dock_art_size() * 1.12);
    if spread > margin {
        let fit = (margin / spread) as f32;
        g = g.map(|g| g * fit);
    }
    g
}

/// Apply one V41 cosine profile to the whole rack, not independent magnifiers.
/// With no extras, exactly preserve the approved native profile.
pub(crate) fn growth_dynamic(
    layout: &Layout,
    pointer: Option<f64>,
) -> ([f32; App::COUNT], [f32; MAX_EXTERNAL_DOCK_SLOTS]) {
    if layout.external_count() == 0 {
        return (growth(layout, pointer), [0.; MAX_EXTERNAL_DOCK_SLOTS]);
    }
    let Some(pointer) = pointer else {
        return ([0.; App::COUNT], [0.; MAX_EXTERNAL_DOCK_SLOTS]);
    };
    let center = |r: veyra_shell::Rect| f64::from(r.x) + f64::from(r.width) * 0.5;
    let pitch = layout_pitch(layout);
    if pitch < 1. {
        return ([0.; App::COUNT], [0.; MAX_EXTERNAL_DOCK_SLOTS]);
    }
    let cosine = |x: f64| {
        let t = (x - pointer).abs() / (pitch * 3.05);
        if t >= 1. {
            0.
        } else {
            (magnification_peak(layout) * (1. + (std::f64::consts::PI * t).cos()) * 0.5) as f32
        }
    };
    let mut native = App::ALL.map(|app| {
        if layout.dock_apps().contains(&app) {
            cosine(center(layout.icon(app)))
        } else {
            0.
        }
    });
    let mut extra = std::array::from_fn(|index| {
        layout
            .external_icon(index)
            .map_or(0., |r| cosine(center(r)))
    });
    let tray = layout.dock();
    let viewport = f64::from(layout.bar().width);
    let margin = (f64::from(tray.x) - 2.)
        .min(viewport - f64::from(tray.x) - f64::from(tray.width) - 2.)
        .max(0.)
        * 2.;
    let spread = f64::from(
        (native.iter().sum::<f32>() + extra.iter().sum::<f32>()) * layout.dock_art_size() * 1.12,
    );
    if spread > margin {
        let fit = (margin / spread) as f32;
        native = native.map(|g| g * fit);
        extra = extra.map(|g| g * fit);
    }
    (native, extra)
}

/// One cosine profile and viewport fit budget for apps, system items and
/// retained thumbnails. System slots use stable keys (not current indices).
pub(crate) fn growth_all(
    layout: &Layout,
    pointer: Option<f64>,
) -> (
    [f32; App::COUNT],
    [f32; MAX_EXTERNAL_DOCK_SLOTS],
    [f32; MAX_RIGHT_DOCK_SLOTS],
) {
    let right_rects = layout.right_base_rects();
    if right_rects.iter().all(Option::is_none) {
        let (n, e) = growth_dynamic(layout, pointer);
        return (n, e, [0.; MAX_RIGHT_DOCK_SLOTS]);
    }
    let Some(x) = pointer else {
        return (
            [0.; App::COUNT],
            [0.; MAX_EXTERNAL_DOCK_SLOTS],
            [0.; MAX_RIGHT_DOCK_SLOTS],
        );
    };
    let midpoint = |r: veyra_shell::Rect| f64::from(r.x) + f64::from(r.width) * 0.5;
    let pitch = layout_pitch(layout).max(1.);
    let peak = magnification_peak(layout);
    let cosine = |r: veyra_shell::Rect| {
        let t = (midpoint(r) - x).abs() / (pitch * 3.05);
        if t >= 1. {
            0.
        } else {
            (peak * (1. + (std::f64::consts::PI * t).cos()) * 0.5) as f32
        }
    };
    let mut native = App::ALL.map(|app| {
        if layout.dock_apps().contains(&app) {
            cosine(layout.icon(app))
        } else {
            0.
        }
    });
    let mut ext = std::array::from_fn(|i| layout.external_icon(i).map_or(0., cosine));
    let mut right = right_rects.map(|r| r.map_or(0., cosine));
    let tray = layout.dock();
    let margin = (f64::from(tray.x) - 2.)
        .min(f64::from(layout.bar().width) - f64::from(tray.x) - f64::from(tray.width) - 2.)
        .max(0.)
        * 2.;
    let spread = f64::from(
        (native.iter().sum::<f32>() + ext.iter().sum::<f32>() + right.iter().sum::<f32>())
            * layout.dock_art_size()
            * 1.12,
    );
    if spread > margin {
        let fit = (margin / spread) as f32;
        native = native.map(|n| n * fit);
        ext = ext.map(|n| n * fit);
        right = right.map(|n| n * fit);
    }
    (native, ext, right)
}

const ROSTER_DURATION: Duration = Duration::from_millis(180);

/// Animates the geometric rack separately from hover magnification and
/// launch feedback. Stable IDs carry an interrupted transition forward.
pub(crate) struct DockRosterMotion {
    target: Layout,
    ids: Vec<String>,
    from: Option<(Instant, veyra_shell::DockRosterPose)>,
    paused_at: Option<Instant>,
}

impl DockRosterMotion {
    pub fn new(layout: Layout, ids: &[String]) -> Self {
        Self {
            target: layout.base_layout(),
            ids: ids.to_vec(),
            from: None,
            paused_at: None,
        }
    }
    pub fn active(&self, now: Instant) -> bool {
        self.paused_at.is_none()
            && self
                .from
                .is_some_and(|(at, _)| now.saturating_duration_since(at) < ROSTER_DURATION)
    }
    pub fn layout(&self, now: Instant) -> Layout {
        let now = self.paused_at.unwrap_or(now);
        let Some((at, from)) = self.from else {
            return self.target;
        };
        let t = now.saturating_duration_since(at).as_secs_f32() / ROSTER_DURATION.as_secs_f32();
        if t >= 1. {
            return self.target;
        }
        // Smoothstep gives zero velocity at the ends and exactly settled
        // baseline pixels (no fractional texture or glass cache drift).
        let rest = 1. - t * t * (3. - 2. * t);
        let offset = |n: i32| (n as f32 * rest).round() as i32;
        let presence = |n: u16| 1000 - ((1000 - n) as f32 * rest).round() as u16;
        self.target.with_roster_pose(veyra_shell::DockRosterPose {
            width_delta: offset(from.width_delta),
            native_offset: from.native_offset.map(offset),
            external_offset: from.external_offset.map(offset),
            native_presence: from.native_presence.map(presence),
            external_presence: from.external_presence.map(presence),
        })
    }
    pub fn set_paused(&mut self, paused: bool, now: Instant) {
        if paused {
            self.paused_at.get_or_insert(now);
        } else if let Some(at) = self.paused_at.take() {
            let elapsed = now.saturating_duration_since(at);
            self.from = self.from.map(|(start, pose)| (start + elapsed, pose));
        }
    }
    #[cfg(test)]
    pub fn update(&mut self, layout: Layout, ids: &[String], now: Instant, reduced: bool) {
        self.update_inner(layout, ids, now, reduced, None);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_presented(
        &mut self,
        layout: Layout,
        ids: &[String],
        now: Instant,
        reduced: bool,
        presented_layout: Layout,
        presented: Presentation,
        current: Presentation,
    ) {
        self.update_inner(
            layout,
            ids,
            now,
            reduced,
            Some((presented_layout, presented, current)),
        );
    }

    fn update_inner(
        &mut self,
        layout: Layout,
        ids: &[String],
        now: Instant,
        reduced: bool,
        presentation: Option<(Layout, Presentation, Presentation)>,
    ) {
        let now = self.paused_at.unwrap_or(now);
        let target = layout.base_layout();
        if reduced {
            self.target = target;
            if self.ids.as_slice() != ids {
                self.ids = ids.to_vec();
            }
            self.from = None;
            return;
        }
        if target == self.target && self.ids.as_slice() == ids {
            return;
        }
        let old = self.layout(now);
        let old_base = old.base_layout();
        if old_base.bar().width != target.bar().width || old_base.dock().y != target.dock().y {
            self.target = target;
            self.ids = ids.to_vec();
            self.from = None;
            return;
        }
        let prior = old.roster_pose();
        let previous_width = old.dock().width as i32 * 16 + prior.map_or(0, |p| p.width_delta);
        let new_width = target.dock().width as i32 * 16;
        let center = |r: veyra_shell::Rect| r.x * 16 + r.width as i32 * 8;
        let mut pose = veyra_shell::DockRosterPose {
            width_delta: previous_width - new_width,
            native_offset: [0; App::COUNT],
            external_offset: [0; MAX_EXTERNAL_DOCK_SLOTS],
            native_presence: [1000; App::COUNT],
            external_presence: [1000; MAX_EXTERNAL_DOCK_SLOTS],
        };
        let previous_center = old.bar().width as i32 * 8;
        // A newly inserted slot begins as a point projected into the old
        // rack; surviving slots keep their exact interpolated positions.
        let projected = |x: i32| {
            previous_center
                + ((x - previous_center) as f64 * previous_width as f64 / new_width.max(1) as f64)
                    .round() as i32
        };
        for &app in target.dock_apps() {
            let i = app as usize;
            let x = center(target.icon(app));
            if old.dock_apps().contains(&app) {
                pose.native_offset[i] =
                    center(old.icon(app)) + prior.map_or(0, |p| p.native_offset[i]) - x;
                pose.native_presence[i] = prior.map_or(1000, |p| p.native_presence[i]);
            } else {
                pose.native_offset[i] = projected(x) - x;
                pose.native_presence[i] = 0;
            }
        }
        for i in 0..target.external_count() {
            let x = center(target.external_icon(i).unwrap());
            let old_index = ids
                .get(i)
                .and_then(|id| self.ids.iter().position(|old| old == id));
            if let Some(j) = old_index.filter(|j| *j < old.external_count()) {
                pose.external_offset[i] = center(old.external_icon(j).unwrap())
                    + prior.map_or(0, |p| p.external_offset[j])
                    - x;
                pose.external_presence[i] = prior.map_or(1000, |p| p.external_presence[j]);
            } else {
                pose.external_offset[i] = projected(x) - x;
                pose.external_presence[i] = 0;
            }
        }
        if let Some((presented_layout, presented, current)) = presentation {
            // The removed slot's magnification vanished from Presentation
            // during identity remapping. Carry its contribution to the old
            // visible rack width into the structural interpolation rather
            // than abruptly shrinking the glass before the first frame.
            let previous = presented_layout.visual_tray_precise_with_external(
                presented.factors(),
                presented.external_factors(),
            );
            let next = target
                .with_right_steps(current.right_steps)
                .visual_tray_precise_with_external(current.factors(), current.external_factors());
            pose.width_delta = ((previous.width - next.width) * 16.).round() as i32;
            // The surviving slots also lose the removed peer's horizontal
            // spread. Preserve their actually presented centers at t=0.
            // The identity map belongs to old_base, so only use this path
            // when the preceding roster really reached the framebuffer.
            if presented_layout.base_layout() == old_base {
                let old_anchor = |target| {
                    presented_layout.dock_menu_anchor(
                        target,
                        presented.factors(),
                        presented.external_factors(),
                    )
                };
                let new_anchor = |app| {
                    target
                        .with_right_steps(current.right_steps)
                        .dock_menu_anchor(app, current.factors(), current.external_factors())
                };
                for &app in target.dock_apps() {
                    if !old_base.dock_apps().contains(&app) {
                        continue;
                    }
                    let key = DockTarget::Native(app);
                    if let (Some(a), Some(b)) = (old_anchor(key), new_anchor(key)) {
                        pose.native_offset[app as usize] = center(a) - center(b);
                    }
                }
                for i in 0..target.external_count() {
                    let old_index = ids
                        .get(i)
                        .and_then(|id| self.ids.iter().position(|old| old == id));
                    if let Some(j) = old_index
                        && let (Some(a), Some(b)) = (
                            old_anchor(DockTarget::External(j)),
                            new_anchor(DockTarget::External(i)),
                        )
                    {
                        pose.external_offset[i] = center(a) - center(b);
                    }
                }
            }
        }
        self.target = target;
        self.ids = ids.to_vec();
        self.from = (pose.width_delta != 0
            || pose.native_offset.iter().any(|&n| n != 0)
            || pose.external_offset.iter().any(|&n| n != 0)
            || pose.native_presence.iter().any(|&n| n != 1000)
            || pose.external_presence.iter().any(|&n| n != 1000))
        .then_some((now, pose));
    }
}

#[derive(Default)]
pub(crate) struct DockMotion {
    goal: [f32; App::COUNT],
    from: [f32; App::COUNT],
    external_goal: [f32; MAX_EXTERNAL_DOCK_SLOTS],
    external_from: [f32; MAX_EXTERNAL_DOCK_SLOTS],
    right_goal: [f32; MAX_RIGHT_DOCK_SLOTS],
    right_from: [f32; MAX_RIGHT_DOCK_SLOTS],
    started: Option<Instant>,
    live: bool,
    target: Option<DockTarget>,
    previous_label: Option<DockTarget>,
    label_at: Option<Instant>,
    reduced_labels: bool,
    tip_fade: tooltip::Fade,
    paused_at: Option<Instant>,
}

impl DockMotion {
    /// An external slot index is an address in one presented roster, not an
    /// app identity. Carry the sampled curves along with surviving apps and
    /// drop only removed items. Native apps are keyed by their fixed enum.
    /// In particular do not reset a hovered native icon when a peer exits.
    pub(crate) fn remap_external(&mut self, old: &[String], new: &[String]) {
        let indices: [Option<usize>; MAX_EXTERNAL_DOCK_SLOTS] = std::array::from_fn(|i| {
            new.get(i).and_then(|id| {
                old.iter()
                    .take(MAX_EXTERNAL_DOCK_SLOTS)
                    .position(|old| old == id)
            })
        });
        self.external_from = indices.map(|index| index.map_or(0., |i| self.external_from[i]));
        self.external_goal = indices.map(|index| index.map_or(0., |i| self.external_goal[i]));
        let remap_label = |label| match label {
            Some(DockTarget::External(i)) => indices
                .iter()
                .position(|old| *old == Some(i))
                .map(DockTarget::External),
            other => other,
        };
        self.target = remap_label(self.target);
        self.previous_label = remap_label(self.previous_label);
        if self.target.is_none() && self.previous_label.is_none() {
            self.dismiss_label();
        }
    }
    /// Closing and then quickly reopening an unpinned native app must not
    /// resurrect a hidden icon's previous magnification or tooltip.
    pub(crate) fn retain_native(&mut self, visible: &[App]) {
        for app in App::ALL {
            if !visible.contains(&app) {
                self.from[app as usize] = 0.;
                self.goal[app as usize] = 0.;
            }
        }
        let keep = |label: &DockTarget| !matches!(label,DockTarget::Native(app) | DockTarget::Thumbnail(app) if !visible.contains(app));
        self.target = self.target.filter(keep);
        self.previous_label = self.previous_label.filter(keep);
        if self.target.is_none() && self.previous_label.is_none() {
            self.dismiss_label();
        }
    }

    fn values(&self, now: Instant) -> [f32; App::COUNT] {
        let Some(started) = self.started else {
            return self.goal;
        };
        let tau = if self.live { 0.021 } else { 0.030 };
        let rest = (-now.saturating_duration_since(started).as_secs_f32() / tau).exp();
        std::array::from_fn(|i| {
            let difference = (self.from[i] - self.goal[i]) * rest;
            if difference.abs() < 0.00085 {
                self.goal[i]
            } else {
                self.goal[i] + difference
            }
        })
    }

    fn external_values(&self, now: Instant) -> [f32; MAX_EXTERNAL_DOCK_SLOTS] {
        let Some(started) = self.started else {
            return self.external_goal;
        };
        let tau = if self.live { 0.021 } else { 0.030 };
        let rest = (-now.saturating_duration_since(started).as_secs_f32() / tau).exp();
        std::array::from_fn(|i| {
            let difference = (self.external_from[i] - self.external_goal[i]) * rest;
            if difference.abs() < 0.00085 {
                self.external_goal[i]
            } else {
                self.external_goal[i] + difference
            }
        })
    }

    fn right_values(&self, now: Instant) -> [f32; MAX_RIGHT_DOCK_SLOTS] {
        let Some(started) = self.started else {
            return self.right_goal;
        };
        let tau = if self.live { 0.021 } else { 0.030 };
        let rest = (-now.saturating_duration_since(started).as_secs_f32() / tau).exp();
        std::array::from_fn(|i| {
            let difference = (self.right_from[i] - self.right_goal[i]) * rest;
            if difference.abs() < 0.00085 {
                self.right_goal[i]
            } else {
                self.right_goal[i] + difference
            }
        })
    }
    pub fn with_reduced_labels(reduced_labels: bool) -> Self {
        Self {
            reduced_labels,
            ..Self::default()
        }
    }

    fn label(&self, now: Instant) -> Option<DockTarget> {
        if self.label_at.is_some_and(|at| now < at) {
            self.previous_label
        } else {
            self.target
        }
    }

    pub fn dismiss_label(&mut self) {
        // Context menus call dismissDockTip in V41. Don't resurrect a frozen
        // label on Escape outside its icon, even for the first grace frame.
        self.target = None;
        self.previous_label = None;
        self.label_at = None;
        self.tip_fade = Default::default();
    }

    pub fn set_paused(&mut self, paused: bool, now: Instant) {
        if paused {
            self.paused_at.get_or_insert(now);
        } else if let Some(began) = self.paused_at.take() {
            let duration = now.saturating_duration_since(began);
            self.started = self.started.map(|at| at + duration);
            self.label_at = self.label_at.map(|at| at + duration);
            self.tip_fade.shift(duration);
        }
    }

    #[cfg(test)]
    pub fn set_target(
        &mut self,
        target: Option<App>,
        goal: [f32; App::COUNT],
        live: bool,
        now: Instant,
    ) {
        self.set_target_dynamic(
            target.map(DockTarget::Native),
            (goal, [0.; MAX_EXTERNAL_DOCK_SLOTS]),
            live,
            now,
        );
    }

    #[cfg(test)]
    pub fn set_target_dynamic(
        &mut self,
        target: Option<DockTarget>,
        (goal, external_goal): ([f32; App::COUNT], [f32; MAX_EXTERNAL_DOCK_SLOTS]),
        live: bool,
        now: Instant,
    ) {
        self.set_target_all(
            target,
            (goal, external_goal, [0.; MAX_RIGHT_DOCK_SLOTS]),
            live,
            now,
        );
    }
    pub fn set_target_all(
        &mut self,
        target: Option<DockTarget>,
        (goal, external_goal, right_goal): (
            [f32; App::COUNT],
            [f32; MAX_EXTERNAL_DOCK_SLOTS],
            [f32; MAX_RIGHT_DOCK_SLOTS],
        ),
        live: bool,
        now: Instant,
    ) {
        if self.paused_at.is_some() {
            return;
        }
        if self.goal != goal
            || self.external_goal != external_goal
            || self.right_goal != right_goal
            || self.live != live
        {
            self.from = self.values(now);
            self.external_from = self.external_values(now);
            self.right_from = self.right_values(now);
            self.goal = goal;
            self.external_goal = external_goal;
            self.right_goal = right_goal;
            self.live = live;
            self.started = Some(now);
        }
        if self.reduced_labels {
            // V41 revealDockTip()/hideDockTip(): no dwell, grace or redundant
            // wake in reduced motion, even when switching across native/external.
            self.target = target;
            self.previous_label = None;
            self.label_at = None;
        } else if self.target != target {
            let shown = self.label(now);
            // A dismissed DOM tooltip keeps its previous content until its
            // group fade finishes. A new hover may interrupt that fade.
            self.previous_label = shown.or_else(|| {
                (self.tip_fade.sample(now).0 > 0)
                    .then_some(self.previous_label)
                    .flatten()
            });
            let delay = match (target, shown) {
                (None, Some(_)) => 48,
                (Some(_), Some(_)) => 40,
                (Some(_), None) => 105,
                (None, None) => 0,
            };
            let at = now + Duration::from_millis(delay);
            self.label_at = Some(at);
            self.tip_fade.schedule(now, at, target.is_some());
            self.target = target;
        }
    }

    pub fn presentation(&self, now: Instant) -> Presentation {
        let now = self.paused_at.unwrap_or(now);
        let alpha = if self.reduced_labels {
            255
        } else {
            self.tip_fade.sample(now).0
        };
        let label = if alpha == 0 {
            None
        } else {
            self.label(now).or(self.previous_label)
        };
        Presentation {
            label_alpha: if label.is_some() { alpha } else { 0 },
            steps: self.values(now).map(|n| (n * STEPS).round() as u16),
            external_steps: self
                .external_values(now)
                .map(|n| (n * STEPS).round() as u16),
            label: match label {
                Some(DockTarget::Native(app)) => Some(app),
                _ => None,
            },
            external_label: match label {
                Some(DockTarget::External(index)) => Some(index),
                _ => None,
            },
            system_label: match label {
                Some(DockTarget::System(item)) => Some(item),
                _ => None,
            },
            thumbnail_label: match label {
                Some(DockTarget::Thumbnail(app)) => Some(app),
                _ => None,
            },
            right_steps: self.right_values(now).map(|n| (n * STEPS).round() as u16),
        }
    }

    pub fn next_deadline(&self, now: Instant, next_frame: Instant) -> Option<Instant> {
        if self.paused_at.is_some() {
            return None;
        }
        let animation = (self.values(now) != self.goal
            || self.external_values(now) != self.external_goal
            || self.right_values(now) != self.right_goal
            || (!self.reduced_labels && self.tip_fade.sample(now).1))
            .then(|| next_frame.max(now + Duration::from_millis(4)));
        [animation, self.label_at.filter(|when| *when > now)]
            .into_iter()
            .flatten()
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn right_items_share_hover_profile_and_reduced_motion() {
        let layout = Layout::new(1408, 881)
            .with_system_items(true)
            .with_minimized(App::ALL.map(|app| app == App::Notes));
        let rect = layout.right_base_rects()[App::COUNT + 1].unwrap();
        let x = f64::from(rect.x) + f64::from(rect.width) * 0.5;
        let goal = growth_all(&layout, Some(x));
        assert!((goal.2[App::COUNT + 1] - 0.58).abs() < 0.001);
        assert!(goal.2[App::COUNT] > 0.);
        assert!(goal.2[App::Notes as usize] > 0.);
        let t = Instant::now();
        let mut m = DockMotion::default();
        m.set_target_all(
            Some(DockTarget::System(DockSystemItem::Trash)),
            goal,
            true,
            t,
        );
        let mid = m.presentation(t + Duration::from_millis(20));
        assert!((1..580).contains(&mid.right_steps[App::COUNT + 1]));
        let settled = m.presentation(t + Duration::from_millis(300));
        assert_eq!(settled.right_steps[App::COUNT + 1], 580);
        assert_eq!(
            settled.target_label(),
            Some(DockTarget::System(DockSystemItem::Trash))
        );
        assert!(
            !m.next_deadline(
                t + Duration::from_millis(300),
                t + Duration::from_millis(316)
            )
            .is_some()
        );
        assert!(growth_all(&layout, None).2.iter().all(|&n| n == 0.));
    }

    #[test]
    fn roster_width_is_continuous_and_settles_exactly() {
        let start = Instant::now();
        let base = Layout::new(1000, 670);
        let larger = base.with_external_count(1);
        let ids = vec!["client".to_owned()];
        let mut m = DockRosterMotion::new(base, &[]);
        let flat = [1.; App::COUNT];
        let extra = [1.; MAX_EXTERNAL_DOCK_SLOTS];
        let width = |layout: Layout| layout.visual_tray_precise_with_external(flat, extra).width;
        m.update(larger, &ids, start, false);
        assert!((width(m.layout(start)) - width(base)).abs() < 1.);
        let mid = start + ROSTER_DURATION / 2;
        assert!(width(m.layout(mid)) > width(base));
        assert!(width(m.layout(mid)) < width(larger));
        // Interrupt while adding; removal must start at the sampled width.
        let sampled = width(m.layout(mid));
        m.update(base, &[], mid, false);
        assert!((width(m.layout(mid)) - sampled).abs() < 1.);
        assert_eq!(m.layout(mid + ROSTER_DURATION), base);
        assert!(!m.active(mid + ROSTER_DURATION));
        m.update(larger, &ids, mid + ROSTER_DURATION, true);
        assert_eq!(m.layout(mid + ROSTER_DURATION), larger);
        assert!(!m.active(mid + ROSTER_DURATION));
    }

    #[test]
    fn hovered_departing_slot_preserves_presented_width_and_surviving_art() {
        let t = Instant::now();
        let base = Layout::new(1000, 670);
        let old = base.with_external_count(1);
        let ids = vec!["client".to_owned()];
        let mut roster = DockRosterMotion::new(old, &ids);
        let mut hover = DockMotion::default();
        let (native, extra) = growth_dynamic(
            &old,
            old.external_icon(0)
                .map(|r| f64::from(r.x) + f64::from(r.width) * 0.5),
        );
        hover.set_target_dynamic(Some(DockTarget::External(0)), (native, extra), true, t);
        let settled = t + Duration::from_millis(300);
        let previous = hover.presentation(settled);
        assert_eq!(previous.external_steps[0], 580);
        hover.remap_external(&ids, &[]);
        let current = hover.presentation(settled);
        assert_eq!(current.steps, previous.steps);
        assert_eq!(current.external_steps[0], 0);
        let width = |layout: Layout, factors: Presentation| {
            layout
                .visual_tray_precise_with_external(factors.factors(), factors.external_factors())
                .width
        };
        roster.update_presented(base, &[], settled, false, old, previous, current);
        let first = roster.layout(settled);
        assert!((width(first, current) - width(old, previous)).abs() < 0.1);
        let surviving = DockTarget::Native(App::Settings);
        let a = old
            .dock_menu_anchor(surviving, previous.factors(), previous.external_factors())
            .unwrap();
        let b = first
            .dock_menu_anchor(surviving, current.factors(), current.external_factors())
            .unwrap();
        assert_eq!(a.width, b.width);
        assert!((a.x - b.x).abs() <= 1);
        let middle = roster.layout(settled + ROSTER_DURATION / 2);
        assert!(width(middle, current) < width(first, current));
        assert!(width(middle, current) > width(base, current));
        assert_eq!(roster.layout(settled + ROSTER_DURATION), base);
    }

    #[test]
    fn removed_hover_does_not_skip_next_tooltip_fade() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let flat = ([0.; App::COUNT], [0.; MAX_EXTERNAL_DOCK_SLOTS]);
        let mut m = DockMotion::default();
        m.set_target_dynamic(Some(DockTarget::External(0)), flat, false, ms(0));
        assert_eq!(m.presentation(ms(300)).label_alpha, 255);
        m.remap_external(&["old".into()], &["new".into()]);
        assert!(m.next_deadline(ms(300), ms(316)).is_none());
        m.set_target_dynamic(Some(DockTarget::External(0)), flat, false, ms(300));
        assert_eq!(m.presentation(ms(404)).label_alpha, 0);
        assert!((1..255).contains(&m.presentation(ms(435)).label_alpha));
    }

    #[test]
    fn roster_permutation_keeps_native_curves_and_maps_live_external_identity() {
        let t = Instant::now();
        let mut m = DockMotion::default();
        m.set_target_dynamic(
            Some(DockTarget::External(1)),
            ([0.42; App::COUNT], [0.31, 0.58, 0., 0.]),
            true,
            t,
        );
        let time = t + Duration::from_millis(140);
        let before = m.presentation(time);
        m.remap_external(&["a".into(), "b".into()], &["b".into(), "new".into()]);
        let after = m.presentation(time);
        assert_eq!(before.steps, after.steps);
        assert_eq!(after.external_steps, [before.external_steps[1], 0, 0, 0]);
        assert_eq!(after.target_label(), Some(DockTarget::External(0)));
        m.remap_external(&["b".into(), "new".into()], &[]);
        assert_eq!(m.presentation(time).target_label(), None);
        m.retain_native(&[App::Notes]);
        let p = m.presentation(time);
        for app in App::ALL {
            assert_eq!(p.steps[app as usize] != 0, app == App::Notes);
        }
    }

    #[test]
    fn external_motion_has_same_profile_and_no_phantom_label_after_leaving() {
        let t = Instant::now();
        let layout = Layout::new(1000, 670).with_external_count(2);
        let r = layout.external_icon(1).unwrap();
        let pointer = f64::from(r.x) + f64::from(r.width) / 2.;
        let (native, extra) = growth_dynamic(&layout, Some(pointer));
        assert!((extra[1] - 0.58).abs() < 0.001);
        assert!(extra[0] > 0. && extra[0] < extra[1]);
        assert!(native[App::Settings as usize] > 0.);
        assert_eq!(extra[2..], [0., 0.]);
        let mut motion = DockMotion::default();
        motion.set_target_dynamic(Some(DockTarget::External(1)), (native, extra), true, t);
        let settled = t + Duration::from_millis(200);
        let preview = motion.presentation(settled);
        assert_eq!(preview.external_steps[1], 580);
        assert_eq!(preview.target_label(), Some(DockTarget::External(1)));
        assert!(preview.label.is_none());
        motion.set_target_dynamic(
            None,
            ([0.; App::COUNT], [0.; MAX_EXTERNAL_DOCK_SLOTS]),
            false,
            settled,
        );
        assert_eq!(motion.presentation(settled), preview);
        assert_eq!(
            motion.presentation(settled + Duration::from_millis(300)),
            Presentation::default()
        );
        assert!(
            motion
                .next_deadline(settled + Duration::from_millis(300), settled)
                .is_none()
        );
    }

    #[test]
    fn dynamic_growth_fits_compact_rack_and_legacy_matches() {
        for width in [390, 1000] {
            let layout = Layout::new(width, 670).with_external_count(MAX_EXTERNAL_DOCK_SLOTS);
            for index in 0..layout.external_count() {
                let rect = layout.external_icon(index).unwrap();
                let x = f64::from(rect.x) + f64::from(rect.width) / 2.;
                let (native, extra) = growth_dynamic(&layout, Some(x));
                assert!(
                    native
                        .iter()
                        .chain(extra.iter())
                        .all(|g| (0. ..=0.58).contains(g))
                );
                let tray = layout.visual_tray_precise_with_external(
                    native.map(|g| 1. + g),
                    extra.map(|g| 1. + g),
                );
                assert!(tray.x >= 0. && tray.x + tray.width <= width as f32 + 0.01);
                let legacy = Layout::new(width, 670);
                assert_eq!(
                    growth_dynamic(&legacy, Some(x)),
                    (growth(&legacy, Some(x)), [0.; MAX_EXTERNAL_DOCK_SLOTS])
                );
            }
        }
    }

    #[test]
    fn shared_tip_fades_as_one_group_no_crossfade_on_switch_and_no_idle_wake() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let g = ([0.; App::COUNT], [0.; MAX_EXTERNAL_DOCK_SLOTS]);
        let mut m = DockMotion::default();
        m.set_target_dynamic(Some(DockTarget::Native(App::Notes)), g, false, t);
        assert_eq!(m.presentation(ms(104)).label_alpha, 0);
        assert!((1..255).contains(&m.presentation(ms(135)).label_alpha));
        assert_eq!(m.presentation(ms(205)).label_alpha, 255);
        m.set_target_dynamic(Some(DockTarget::External(0)), g, false, ms(210));
        assert_eq!(
            m.presentation(ms(249)).target_label(),
            Some(DockTarget::Native(App::Notes))
        );
        assert_eq!(
            m.presentation(ms(250)).target_label(),
            Some(DockTarget::External(0))
        );
        assert_eq!(m.presentation(ms(250)).label_alpha, 255);
        m.set_target_dynamic(None, g, false, ms(255));
        assert_eq!(m.presentation(ms(302)).label_alpha, 255);
        assert!((1..255).contains(&m.presentation(ms(333)).label_alpha));
        assert_eq!(
            m.presentation(ms(333)).target_label(),
            Some(DockTarget::External(0))
        );
        assert_eq!(m.presentation(ms(389)), Presentation::default());
        assert!(m.next_deadline(ms(389), ms(390)).is_none());
    }

    #[test]
    fn reduced_labels_switch_and_disappear_on_first_presentation_without_a_timer() {
        let now = Instant::now();
        let mut motion = DockMotion::with_reduced_labels(true);
        let goal = ([0.; App::COUNT], [0.; MAX_EXTERNAL_DOCK_SLOTS]);
        for target in [
            Some(DockTarget::Native(App::Notes)),
            Some(DockTarget::External(2)),
            None,
        ] {
            motion.set_target_dynamic(target, goal, false, now);
            let pose = motion.presentation(now);
            assert_eq!(pose.target_label(), target);
            assert_eq!(pose.visible_with_menu(true), Presentation::default());
            assert!(motion.next_deadline(now, now).is_none());
        }
    }

    #[test]
    fn v41_timing_and_cosine_profile() {
        let t = Instant::now();
        let mut motion = DockMotion::default();
        let layout = Layout::new(1000, 670);
        let rect = layout.icon(App::Settings);
        let x = f64::from(rect.x) + f64::from(rect.width) / 2.;
        let goal = growth(&layout, Some(x));
        assert!((goal[0] - 0.58).abs() < 0.001 && (0.4..0.58).contains(&goal[1]));
        motion.set_target(Some(App::Settings), goal, true, t);
        assert!(
            motion
                .presentation(t + Duration::from_millis(104))
                .label
                .is_none()
        );
        let settled = t + Duration::from_millis(200);
        let before = motion.presentation(settled);
        assert_eq!(before.steps[0], 580);
        assert_eq!(before.label, Some(App::Settings));
        motion.set_target(None, [0.; App::COUNT], false, settled);
        assert_eq!(before, motion.presentation(settled));
        assert!(
            motion
                .presentation(settled + Duration::from_millis(134))
                .label
                .is_none()
        );
        assert_eq!(
            motion.presentation(settled + Duration::from_millis(250)),
            Presentation::default()
        );
    }
}
