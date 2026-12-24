//! Logical-coordinate resize geometry for the nested workspace.
use smithay::utils::{Logical, Point, Rectangle, Size};
use winit::window::CursorIcon;

const EDGE_ZONE: f64 = 5.;
const CORNER_ZONE: f64 = 13.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    None,
    Near,
    Far,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Edges(Side, Side);

#[derive(Clone, Copy)]
pub(crate) struct Bounds {
    min: Size<i32, Logical>,
    max: Size<i32, Logical>,
}

impl Bounds {
    pub(crate) fn new(min: Size<i32, Logical>, max: Size<i32, Logical>) -> Self {
        let ceiling = |value: i32, hardware: i32| {
            if value > 0 {
                value.min(hardware)
            } else {
                hardware
            }
        };
        // Same finite allocation ceilings as the bundled clients.
        let max = (ceiling(max.w, 4000), ceiling(max.h, 3000)).into();
        let max: Size<i32, Logical> = max;
        Self {
            min: (min.w.clamp(1, max.w), min.h.clamp(1, max.h)).into(),
            max,
        }
    }

    pub(crate) fn limits(self) -> (Size<i32, Logical>, Size<i32, Logical>) {
        (self.min, self.max)
    }
    pub(crate) fn permits(self, size: Size<i32, Logical>) -> bool {
        (self.min.w..=self.max.w).contains(&size.w) && (self.min.h..=self.max.h).contains(&size.h)
    }
}

fn side(position: f64, span: i32, zone: f64) -> Side {
    if position < zone {
        Side::Near
    } else if position >= f64::from(span) - zone {
        Side::Far
    } else {
        Side::None
    }
}

pub(crate) fn hit(
    rect: Rectangle<i32, Logical>,
    point: Point<f64, Logical>,
    limits: Bounds,
) -> Option<Edges> {
    if !rect.to_f64().contains(point) {
        return None;
    }
    let local = point - rect.loc.to_f64();
    let horizontal = limits.min.w != limits.max.w;
    let vertical = limits.min.h != limits.max.h;
    let x = if horizontal {
        side(local.x, rect.size.w, EDGE_ZONE)
    } else {
        Side::None
    };
    let y = if vertical {
        side(local.y, rect.size.h, EDGE_ZONE)
    } else {
        Side::None
    };
    if x == Side::None && y == Side::None {
        return None;
    }
    // A wider diagonal zone requires at least one actual boundary hit,
    // so a click within the title, sidebar or app content is untouched.
    Some(Edges(
        if horizontal {
            side(local.x, rect.size.w, CORNER_ZONE)
        } else {
            Side::None
        },
        if vertical {
            side(local.y, rect.size.h, CORNER_ZONE)
        } else {
            Side::None
        },
    ))
}

impl Edges {
    pub(crate) fn cursor(self) -> CursorIcon {
        use Side::{Far, Near, None};
        match (self.0, self.1) {
            (Near, Near) | (Far, Far) => CursorIcon::NwseResize,
            (Near, Far) | (Far, Near) => CursorIcon::NeswResize,
            (None, _) => CursorIcon::NsResize,
            (_, None) => CursorIcon::EwResize,
        }
    }

    pub(crate) fn drag(
        self,
        initial: Rectangle<i32, Logical>,
        delta: Point<f64, Logical>,
        limits: Bounds,
    ) -> Rectangle<i32, Logical> {
        let axis = |side, loc: i32, len: i32, delta: f64, min, max| {
            let delta = delta.round() as i32;
            match side {
                Side::None => (loc, len),
                Side::Far => (loc, len.saturating_add(delta).clamp(min, max)),
                Side::Near => {
                    let next = len.saturating_sub(delta).clamp(min, max);
                    (loc.saturating_add(len - next), next)
                }
            }
        };
        let (x, w) = axis(
            self.0,
            initial.loc.x,
            initial.size.w,
            delta.x,
            limits.min.w,
            limits.max.w,
        );
        let (y, h) = axis(
            self.1,
            initial.loc.y,
            initial.size.h,
            delta.y,
            limits.min.h,
            limits.max.h,
        );
        Rectangle::new((x, y).into(), (w, h).into())
    }

    pub(crate) fn committed_origin(
        self,
        target: Rectangle<i32, Logical>,
        actual: Size<i32, Logical>,
    ) -> Point<i32, Logical> {
        // Generic XDG clients may legally choose a different normal size
        // from the hint. Re-anchor their committed size, not the suggestion.
        let axis = |side, loc: i32, desired: i32, actual: i32| {
            if side == Side::Near {
                loc.saturating_add(desired.saturating_sub(actual))
            } else {
                loc
            }
        };
        (
            axis(self.0, target.loc.x, target.size.w, actual.w),
            axis(self.1, target.loc.y, target.size.h, actual.h),
        )
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corner_keeps_far_edges_fixed_at_client_limits() {
        let original = Rectangle::new((80, 90).into(), (700, 420).into());
        let limits = Bounds::new((380, 230).into(), (900, 600).into());
        let edges = hit(original, (82., 91.).into(), limits).unwrap();
        let smaller = edges.drag(original, (950., 950.).into(), limits);
        assert_eq!(
            smaller,
            Rectangle::new((400, 280).into(), (380, 230).into())
        );
        let larger = edges.drag(original, (-950., -950.).into(), limits);
        assert_eq!(
            larger,
            Rectangle::new((-120, -90).into(), (900, 600).into())
        );
        assert_eq!(
            edges.committed_origin(smaller, (400, 250).into()),
            (380, 260).into()
        );
    }

    #[test]
    fn edge_hit_does_not_claim_title_or_fixed_axis() {
        let rect = Rectangle::new((0, 0).into(), (705, 420).into());
        let limits = Bounds::new((380, 420).into(), (0, 420).into());
        assert!(hit(rect, (14., 26.).into(), limits).is_none());
        assert!(hit(rect, (130., 2.).into(), limits).is_none());
        assert!(hit(rect, (705., 390.).into(), limits).is_none());
        let side = hit(rect, (704., 415.).into(), limits).unwrap();
        assert_eq!(side.cursor(), CursorIcon::EwResize);
        assert_eq!(
            side.drag(rect, (25., 80.).into(), limits).size,
            (730, 420).into()
        );
    }
}
