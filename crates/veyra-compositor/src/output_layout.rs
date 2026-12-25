//! Topology-independent desktop geometry. Every enabled display owns a distinct
//! logical rectangle; unused gaps in the bounding canvas are never input
//! targets. Pure operations here deliberately do not allocate scanout buffers,
//! advertise Wayland globals or access hardware.

use smithay::utils::{Logical, Physical, Point, Rectangle, Size};

type Rect = Rectangle<i32, Logical>;
type Pos = Point<f64, Logical>;

const MAX_OUTPUTS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OutputSpec {
    pub id: u32,
    pub physical: Size<i32, Physical>,
    pub scale_percent: u16,
}

impl OutputSpec {
    pub(crate) fn logical_size(self) -> Result<Size<i32, Logical>, LayoutError> {
        if self.id == 0 || self.physical.w <= 0 || self.physical.h <= 0 || self.scale_percent == 0 {
            return Err(LayoutError::InvalidSpec);
        }
        let scale = i64::from(self.scale_percent);
        // Same nearest-integer geometry as State::resize_with_refresh; no
        // intermediate floating point or overflowing i32 arithmetic.
        let logical = |v: i32| {
            i32::try_from((i64::from(v) * 100 + scale / 2) / scale)
                .ok()
                .filter(|v| *v > 0)
                .ok_or(LayoutError::InvalidSpec)
        };
        Ok((logical(self.physical.w)?, logical(self.physical.h)?).into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OutputPlacement {
    pub spec: OutputSpec,
    pub logical: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LayoutError {
    Empty,
    TooMany,
    InvalidSpec,
    DuplicateId,
    MissingPrimary,
    CoordinateOverflow,
    Overlap,
}

impl std::fmt::Display for LayoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Invalid output layout: {self:?}")
    }
}
impl std::error::Error for LayoutError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OutputLayout {
    outputs: Vec<OutputPlacement>,
    primary: u32,
    bounds: Rect,
}

fn right(r: Rect) -> i64 { i64::from(r.loc.x) + i64::from(r.size.w) }
fn bottom(r: Rect) -> i64 { i64::from(r.loc.y) + i64::from(r.size.h) }

fn intersects(a: Rect, b: Rect) -> bool {
    i64::from(a.loc.x) < right(b) && i64::from(b.loc.x) < right(a)
        && i64::from(a.loc.y) < bottom(b) && i64::from(b.loc.y) < bottom(a)
}

fn overlap_area(a: Rect, b: Rect) -> i64 {
    let w = (right(a).min(right(b)) - i64::from(a.loc.x.max(b.loc.x))).max(0);
    let h = (bottom(a).min(bottom(b)) - i64::from(a.loc.y.max(b.loc.y))).max(0);
    w * h
}

fn inside(r: Rect, p: Pos) -> bool {
    p.x >= f64::from(r.loc.x) && p.x < right(r) as f64
        && p.y >= f64::from(r.loc.y) && p.y < bottom(r) as f64
}
fn finite(p: Pos) -> bool { p.x.is_finite() && p.y.is_finite() }

// End coordinates are exclusive; retain valid subpixel positions, including
// that last fractional logical pixel. 1e-6 exceeds the f64 ulp for all i32
// coordinates and keeps the result strictly in the selected output.
fn project(r: Rect, p: Pos) -> Pos {
    (p.x.clamp(f64::from(r.loc.x), right(r) as f64 - 1e-6),
     p.y.clamp(f64::from(r.loc.y), bottom(r) as f64 - 1e-6)).into()
}

fn distance(r: Rect, p: Pos) -> f64 {
    // For huge finite absolute coordinates hypot avoids overflow of squares.
    let p2 = project(r, p);
    (p.x - p2.x).hypot(p.y - p2.y)
}

// Adjacent rectangles must share a real edge, not merely a corner. Motion
// must never traverse unlit gaps by teleporting on a relative input event.
fn shared_edge(a: Rect, b: Rect) -> bool {
    let x1 = i64::from(a.loc.x.max(b.loc.x));
    let y1 = i64::from(a.loc.y.max(b.loc.y));
    let x2 = right(a).min(right(b));
    let y2 = bottom(a).min(bottom(b));
    (x1 == x2 && y1 < y2) || (y1 == y2 && x1 < x2)
}

/// Closed segment intersection in parameter space. Rect containment itself
/// remains half-open; this permits passing exactly across a shared edge.
fn segment_interval(rect: Rect, p: Pos, delta: Pos) -> Option<(f64, f64)> {
    let mut lo: f64 = 0.;
    let mut hi: f64 = 1.;
    for (start, d, min, max) in [
        (p.x, delta.x, f64::from(rect.loc.x), right(rect) as f64),
        (p.y, delta.y, f64::from(rect.loc.y), bottom(rect) as f64),
    ] {
        if d == 0. {
            if start < min || start >= max { return None; }
        } else {
            let entry = (min - start) / d;
            let exit = (max - start) / d;
            lo = lo.max(entry.min(exit));
            hi = hi.min(entry.max(exit));
            if lo > hi { return None; }
        }
    }
    Some((lo, hi))
}

impl OutputLayout {
    /// Deterministic primary-first horizontal topology, preserving input
    /// order for remaining heads. Logical origins need not match physical
    /// scanout dimensions when heads have different device scale.
    pub(crate) fn horizontal(specs: &[OutputSpec], primary: u32) -> Result<Self, LayoutError> {
        if specs.is_empty() { return Err(LayoutError::Empty); }
        if specs.len() > MAX_OUTPUTS { return Err(LayoutError::TooMany); }
        let index = specs.iter().position(|s| s.id == primary).ok_or(LayoutError::MissingPrimary)?;
        let mut next_x: i32 = 0;
        let mut positioned = Vec::with_capacity(specs.len());
        for i in std::iter::once(index).chain((0..specs.len()).filter(|n| *n != index)) {
            let spec = specs[i];
            let s = spec.logical_size()?;
            positioned.push((spec, (next_x, 0).into()));
            next_x = next_x.checked_add(s.w).ok_or(LayoutError::CoordinateOverflow)?;
        }
        Self::new(&positioned, primary)
    }

    /// Explicit non-overlapping origins. Negative origins are valid; bounds
    /// and endpoints must be representable as Smithay i32 logical geometry.
    /// Disconnected rectangles are valid for projected absolute input, while
    /// relative motion between them is intentionally blocked.
    pub(crate) fn new(
        specs: &[(OutputSpec, Point<i32, Logical>)], primary: u32,
    ) -> Result<Self, LayoutError> {
        if specs.is_empty() { return Err(LayoutError::Empty); }
        if specs.len() > MAX_OUTPUTS { return Err(LayoutError::TooMany); }
        let mut outputs: Vec<OutputPlacement> = Vec::with_capacity(specs.len());
        for &(spec, origin) in specs {
            if outputs.iter().any(|p| p.spec.id == spec.id) {
                return Err(LayoutError::DuplicateId);
            }
            let logical = Rect::new(origin, spec.logical_size()?);
            if right(logical) > i64::from(i32::MAX) || bottom(logical) > i64::from(i32::MAX) {
                return Err(LayoutError::CoordinateOverflow);
            }
            if outputs.iter().any(|p| intersects(p.logical, logical)) {
                return Err(LayoutError::Overlap);
            }
            outputs.push(OutputPlacement { spec, logical });
        }
        let primary_index = outputs.iter().position(|p| p.spec.id == primary)
            .ok_or(LayoutError::MissingPrimary)?;
        outputs[..=primary_index].rotate_right(1);
        let min_x = outputs.iter().map(|p| p.logical.loc.x).min().unwrap();
        let min_y = outputs.iter().map(|p| p.logical.loc.y).min().unwrap();
        let max_x = outputs.iter().map(|p| right(p.logical)).max().unwrap();
        let max_y = outputs.iter().map(|p| bottom(p.logical)).max().unwrap();
        let w = i32::try_from(max_x - i64::from(min_x)).map_err(|_| LayoutError::CoordinateOverflow)?;
        let h = i32::try_from(max_y - i64::from(min_y)).map_err(|_| LayoutError::CoordinateOverflow)?;
        Ok(Self { outputs, primary, bounds: Rect::new((min_x, min_y).into(), (w, h).into()) })
    }

    pub(crate) fn outputs(&self) -> &[OutputPlacement] { &self.outputs }
    pub(crate) fn primary(&self) -> &OutputPlacement { &self.outputs[0] }
    pub(crate) fn bounds(&self) -> Rect { self.bounds }
    pub(crate) fn get(&self, id: u32) -> Option<&OutputPlacement> {
        self.outputs.iter().find(|p| p.spec.id == id)
    }
    pub(crate) fn at(&self, p: Pos) -> Option<&OutputPlacement> {
        if !finite(p) { return None; }
        self.outputs.iter().find(|o| inside(o.logical, p))
    }
    pub(crate) fn nearest(&self, p: Pos) -> Option<&OutputPlacement> {
        if !finite(p) { return None; }
        if let Some(hit) = self.at(p) { return Some(hit); }
        self.outputs.iter().min_by(|a,b| {
            distance(a.logical, p).total_cmp(&distance(b.logical, p))
                .then_with(|| (b.spec.id == self.primary).cmp(&(a.spec.id == self.primary)))
                .then_with(|| a.spec.id.cmp(&b.spec.id))
        })
    }
    pub(crate) fn project_pointer(&self, p: Pos) -> Option<Pos> {
        Some(project(self.nearest(p)?.logical, p))
    }

    /// Follow a continuous movement across real common edges. If the segment
    /// exits the desktop through a gap, slide along the last reachable edge
    /// rather than jumping to a detached display. The active output retains
    /// fractional coordinates all the way to the exclusive logical edge.
    pub(crate) fn relative_pointer(&self, p: Pos, delta: Pos) -> Option<Pos> {
        if !finite(delta) { return None; }
        let p = self.project_pointer(p)?;
        let target: Pos = (p.x + delta.x, p.y + delta.y).into();
        if !finite(target) { return None; }
        let origin = self.at(p)?.spec.id;
        let start = self.outputs.iter().position(|o| o.spec.id == origin)?;
        let intervals: Vec<_> = self.outputs.iter().map(|o| segment_interval(o.logical, p, delta)).collect();
        let mut reached = vec![false; self.outputs.len()];
        reached[start] = true;
        // Reachability over intervals that touch; disallow point-only corner
        // connections. At most MAX_OUTPUTS passes, no input-dependent loop.
        for _ in 0..self.outputs.len() {
            let mut changed = false;
            for a in 0..self.outputs.len() {
                if !reached[a] { continue; }
                let Some((alo, ahi)) = intervals[a] else { continue; };
                for b in 0..self.outputs.len() {
                    if reached[b] || !shared_edge(self.outputs[a].logical,self.outputs[b].logical) { continue; }
                    let Some((blo, bhi)) = intervals[b] else { continue; };
                    if alo <= bhi && blo <= ahi {
                        reached[b] = true;
                        changed = true;
                    }
                }
            }
            if !changed { break; }
        }
        if let Some(o) = self.at(target) {
            let i = self.outputs.iter().position(|p| p.spec.id == o.spec.id)?;
            if reached[i] { return Some(target); }
        }
        let last = (0..self.outputs.len())
            .filter(|&i| reached[i] && intervals[i].is_some())
            .max_by(|&a,&b| intervals[a].unwrap().1.total_cmp(&intervals[b].unwrap().1)
                .then_with(|| (b == start).cmp(&(a == start))))
            .unwrap_or(start);
        Some(project(self.outputs[last].logical, target))
    }

    /// Window ownership by largest visible area, with the center's nearest
    /// output breaking an area tie. Windows completely outside all heads
    /// fall back to nearest rather than an arbitrary desktop canvas corner.
    pub(crate) fn for_window(&self, rect: Rect) -> &OutputPlacement {
        let center: Pos = (f64::from(rect.loc.x) + f64::from(rect.size.w.max(0)) / 2.,
                           f64::from(rect.loc.y) + f64::from(rect.size.h.max(0)) / 2.).into();
        let nearest = self.nearest(center).unwrap_or_else(|| self.primary());
        self.outputs.iter().max_by(|a,b| {
            overlap_area(a.logical,rect).cmp(&overlap_area(b.logical,rect))
                .then_with(|| (a.spec.id == nearest.spec.id).cmp(&(b.spec.id == nearest.spec.id)))
                .then_with(|| distance(b.logical,center).total_cmp(&distance(a.logical,center)))
                .then_with(|| (a.spec.id == self.primary).cmp(&(b.spec.id == self.primary)))
                .then_with(|| b.spec.id.cmp(&a.spec.id))
        }).unwrap_or(nearest)
    }

    /// Full logical work area for a head, reserving top/bottom desktop chrome.
    /// Negative reservations are ignored, height is never smaller than one.
    pub(crate) fn work_area(&self, id: u32, top: i32, bottom: i32) -> Option<Rect> {
        let r = self.get(id)?.logical;
        let top = top.clamp(0, r.size.h - 1);
        let reserved_bottom = bottom.clamp(0, r.size.h - top - 1);
        Some(Rect::new((r.loc.x, r.loc.y + top).into(),
            (r.size.w, r.size.h - top - reserved_bottom).into()))
    }

    /// Position a window on its surviving output using output-local
    /// coordinates, or on the closest live head if its old owner disappears.
    /// Fit geometry in the chosen work area; callers with client min-size
    /// constraints may request a larger content size separately.
    pub(crate) fn rehome_window(&self, old: &Self, rect: Rect, top: i32, bottom: i32) -> Rect {
        let from = old.for_window(rect);
        let surviving = self.get(from.spec.id);
        let to = surviving.unwrap_or_else(|| self.for_window(rect));
        let area = self.work_area(to.spec.id, top, bottom).unwrap();
        let old_area = old.work_area(from.spec.id, top, bottom).unwrap();
        let size: Size<i32, Logical> =
            (rect.size.w.clamp(1, area.size.w), rect.size.h.clamp(1, area.size.h)).into();
        let offset_x = i64::from(rect.loc.x) - i64::from(old_area.loc.x);
        let offset_y = i64::from(rect.loc.y) - i64::from(old_area.loc.y);
        let x = (i64::from(area.loc.x) + offset_x).clamp(i64::from(area.loc.x), right(area)-i64::from(size.w));
        let y = (i64::from(area.loc.y) + offset_y).clamp(i64::from(area.loc.y), self::bottom(area)-i64::from(size.h));
        Rect::new((x as i32, y as i32).into(), size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(id: u32,w:i32,h:i32,scale_percent:u16) -> OutputSpec {
        OutputSpec { id,physical:(w,h).into(),scale_percent }
    }
    fn rect(x:i32,y:i32,w:i32,h:i32) -> Rect {
        Rect::new((x,y).into(),(w,h).into())
    }
    #[test]
    fn horizontal_primary_first_and_independent_fractional_modes() {
        let layout = OutputLayout::horizontal(&[spec(7,1920,1080,125),spec(9,2560,1440,200),spec(8,1366,768,100)],9).unwrap();
        assert_eq!(layout.primary().spec.id,9);
        assert_eq!(layout.primary().logical,rect(0,0,1280,720));
        assert_eq!(layout.get(7).unwrap().logical,rect(1280,0,1536,864));
        assert_eq!(layout.get(8).unwrap().logical,rect(2816,0,1366,768));
        assert_eq!(layout.bounds(),rect(0,0,4182,864));
    }
    #[test]
    fn explicit_negative_origin_overlap_and_overflow_validation() {
        let a=spec(1,1920,1080,100);
        let b=spec(2,1080,1920,150);
        let l=OutputLayout::new(&[(b,(-720,-100).into()),(a,(0,0).into())],1).unwrap();
        assert_eq!(l.bounds(),rect(-720,-100,2640,1280));
        assert_eq!(l.primary().spec.id,1);
        assert_eq!(l.at((-0.25,10.).into()).unwrap().spec.id,2);
        assert_eq!(l.at((0.,10.).into()).unwrap().spec.id,1);
        assert_eq!(OutputLayout::new(&[(a,(0,0).into()),(b,(1900,0).into())],1),Err(LayoutError::Overlap));
        assert_eq!(OutputLayout::new(&[(a,(i32::MAX,0).into())],1),Err(LayoutError::CoordinateOverflow));
        assert_eq!(OutputLayout::horizontal(&[a,a],1),Err(LayoutError::DuplicateId));
        assert_eq!(OutputLayout::horizontal(&[a],2),Err(LayoutError::MissingPrimary));
        assert_eq!(OutputLayout::horizontal(&[spec(1,0,100,100)],1),Err(LayoutError::InvalidSpec));
    }
    #[test]
    fn relative_pointer_crosses_real_edge_preserving_fraction() {
        let a=spec(1,100,100,100);
        let b=spec(2,160,80,200);
        let l=OutputLayout::horizontal(&[a,b],1).unwrap();
        assert_eq!(l.relative_pointer((99.8,20.).into(),(0.5,0.25).into()),Some((100.3,20.25).into()));
        assert_eq!(l.relative_pointer((100.1,20.).into(),(-0.5,0.).into()),Some((99.6,20.).into()));
        let clamped=l.relative_pointer((98.,75.).into(),(20.,5.).into()).unwrap();
        assert!(clamped.x < 100. && clamped.x > 99.99);
        assert_eq!(clamped.y,80.);
        assert_eq!(l.at(clamped).unwrap().spec.id,1);
        assert_eq!(l.project_pointer((100.3,20.25).into()),Some((100.3,20.25).into()));
    }
    #[test]
    fn no_teleport_across_gap_or_corner() {
        let a=spec(1,100,100,100);
        let b=spec(2,100,100,100);
        let l=OutputLayout::new(&[(a,(0,0).into()),(b,(120,0).into())],1).unwrap();
        assert_eq!(l.at((110.,20.).into()),None);
        assert_eq!(l.at(l.relative_pointer((90.,20.).into(),(70.,0.).into()).unwrap()).unwrap().spec.id,1);
        assert_eq!(l.at(l.project_pointer((119.,20.).into()).unwrap()).unwrap().spec.id,2);
        let corner=OutputLayout::new(&[(a,(0,0).into()),(b,(100,100).into())],1).unwrap();
        assert_eq!(corner.at(corner.relative_pointer((90.,90.).into(),(30.,30.).into()).unwrap()).unwrap().spec.id,1);
        assert!(l.relative_pointer((0.,0.).into(),(f64::NAN,0.).into()).is_none());
        assert!(l.project_pointer((0.,f64::INFINITY).into()).is_none());
    }
    #[test]
    fn long_motion_can_cross_multiple_adjacent_outputs() {
        let a=spec(1,100,100,100);
        let b=spec(2,80,80,100);
        let c=spec(3,100,100,100);
        let l=OutputLayout::horizontal(&[a,b,c],1).unwrap();
        assert_eq!(l.outputs().len(),3);
        assert_eq!(l.relative_pointer((20.25,20.).into(),(230.5,1.).into()),Some((250.75,21.).into()));
        // The same large movement below the shorter middle head cannot
        // bypass it and land on the equally tall third head.
        let stopped=l.relative_pointer((20.25,90.).into(),(230.5,1.).into()).unwrap();
        assert_eq!(l.at(stopped).unwrap().spec.id,1);
        assert_eq!(stopped.y,91.);
    }
    #[test]
    fn invalid_canvas_extents_and_tiny_work_areas_are_bounded() {
        let a=spec(1,10,10,100);
        let b=spec(2,10,10,100);
        assert_eq!(OutputLayout::new(&[(a,(i32::MIN,0).into()),(b,(0,0).into())],1),Err(LayoutError::CoordinateOverflow));
        assert_eq!(OutputLayout::horizontal(&[],1),Err(LayoutError::Empty));
        assert_eq!(OutputLayout::horizontal(&[spec(1,10,10,0)],1),Err(LayoutError::InvalidSpec));
        let l=OutputLayout::horizontal(&[a],1).unwrap();
        assert_eq!(l.work_area(1,i32::MAX,i32::MAX),Some(rect(0,9,10,1)));
        assert_eq!(l.work_area(1,-1,-1),Some(rect(0,0,10,10)));
    }
    #[test]
    fn windows_choose_largest_intersection_and_per_head_work_area() {
        let l=OutputLayout::horizontal(&[spec(1,1920,1080,100),spec(2,2560,1440,200)],1).unwrap();
        assert_eq!(l.for_window(rect(1800,100,500,500)).spec.id,2);
        assert_eq!(l.for_window(rect(1800,100,100,500)).spec.id,1);
        assert_eq!(l.for_window(rect(4000,300,200,200)).spec.id,2);
        assert_eq!(l.work_area(2,28,70),Some(rect(1920,28,1280,622)));
        assert_eq!(l.work_area(1,28,70),Some(rect(0,28,1920,982)));
        assert_eq!(l.work_area(8,28,70),None);
    }
    #[test]
    fn output_unplug_and_movement_rehome_windows_in_actual_area() {
        let a=spec(1,1920,1080,100);
        let b=spec(2,1280,720,100);
        let before=OutputLayout::horizontal(&[a,b],1).unwrap();
        let only=OutputLayout::horizontal(&[a],1).unwrap();
        assert_eq!(only.rehome_window(&before,rect(2000,100,600,500),28,80),rect(80,100,600,500));
        assert_eq!(only.rehome_window(&before,rect(2000,600,2000,1000),28,80),rect(0,28,1920,972));
        let rearranged=OutputLayout::new(&[(a,(0,0).into()),(b,(-1280,0).into())],1).unwrap();
        assert_eq!(rearranged.rehome_window(&before,rect(2000,100,600,500),28,80),rect(-1200,100,600,500));
        assert_eq!(rearranged.rehome_window(&before,rect(150,100,600,500),28,80),rect(150,100,600,500));
    }
}
