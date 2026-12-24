//! Output/backend boundary. The desktop and Wayland state must not require a
//! window-system event type. The existing Winit adapter is the baseline; a
//! direct DRM adapter must supply its own real presentation and cursor policy.
use crate::state::State;
use ::winit::window::CursorIcon;
use smithay::{
    backend::{
        egl::ffi::egl,
        renderer::gles::{GlesFrame, GlesRenderer, GlesTarget},
        winit::{self, WinitEvent, WinitGraphicsBackend},
    },
    reexports::calloop::LoopHandle,
    utils::{Logical, Physical, Point, Rectangle, Size, Transform},
};
use std::{cell::Cell, error::Error, rc::Rc};

pub(crate) type DamageEpoch = Rc<Cell<u64>>;

// A buffer age is only meaningful for the exact bound target. Do not reuse
// an EGL window age for a GBM swapchain or claim retention on unknown targets.
#[derive(Clone, Copy)]
pub(crate) enum AgeSource {
    EglWindow(egl::types::EGLSurface),
    // A non-EGL target with no verified age must take the full repaint path.
    #[cfg_attr(not(feature = "native-drm"), allow(dead_code))]
    Unknown,
}

impl AgeSource {
    pub(crate) fn bound_age(self, frame: &GlesFrame<'_, '_>) -> Option<usize> {
        let Self::EglWindow(expected) = self else {
            return None;
        };
        if !frame.egl_context().display().supports_damage() {
            return None;
        }
        // SAFETY: the frame owns the current EGL context; compare the opaque
        // handles only. QuerySurface writes one EGLint and takes no ownership.
        unsafe {
            let display = egl::GetCurrentDisplay();
            let surface = egl::GetCurrentSurface(egl::DRAW as i32);
            if display == egl::NO_DISPLAY || surface == egl::NO_SURFACE || surface != expected {
                return None;
            }
            let mut age = 0;
            if egl::QuerySurface(display, surface, egl::BUFFER_AGE_EXT as i32, &mut age)
                == egl::FALSE
            {
                let _ = egl::GetError();
                return None;
            }
            usize::try_from(age).ok()
        }
    }
}

pub(crate) trait DisplayBackend: Sized {
    fn open(
        logical_size: (u32, u32),
        handle: &LoopHandle<'_, State>,
        damage_epoch: DamageEpoch,
    ) -> Result<Self, Box<dyn Error>>;
    fn size(&self) -> Size<i32, Physical>;
    fn scale(&self) -> f64;
    fn refresh_mhz(&self) -> i32 {
        60_000
    }
    fn software_cursor(&self) -> bool {
        false
    }
    fn transform(&self) -> Transform;
    fn bind(&mut self) -> Result<(&mut GlesRenderer, GlesTarget<'_>), Box<dyn Error>>;
    fn age_source(&self) -> AgeSource;
    // Synchronous success contract used by the current scene: the underlying
    // backend accepted presentation. A native KMS implementation must also
    // account for the outstanding page flip before retiring its old buffer.
    fn submit(&mut self, damage: Option<&[Rectangle<i32, Physical>]>)
    -> Result<(), Box<dyn Error>>;
    fn set_cursor(&self, icon: CursorIcon);
    fn hide_on_secure_failure(&mut self);
}

pub(crate) struct WindowOutput(WinitGraphicsBackend<GlesRenderer>);

impl DisplayBackend for WindowOutput {
    fn open(
        (width, height): (u32, u32),
        handle: &LoopHandle<'_, State>,
        damage_epoch: DamageEpoch,
    ) -> Result<Self, Box<dyn Error>> {
        let (backend, source) = winit::init_from_attributes::<GlesRenderer>(
            ::winit::window::Window::default_attributes()
                .with_title("Veyra — тестовый сеанс")
                .with_inner_size(::winit::dpi::LogicalSize::new(
                    f64::from(width),
                    f64::from(height),
                ))
                .with_visible(true),
        )?;
        handle.insert_source(source, move |event, _, state| {
            if matches!(
                event,
                WinitEvent::Resized { .. } | WinitEvent::Redraw | WinitEvent::Focus(_)
            ) {
                damage_epoch.set(damage_epoch.get().wrapping_add(1));
            }
            match event {
                WinitEvent::Resized { size, scale_factor } => state.resize(size, scale_factor),
                WinitEvent::Input(event) => state.input(event),
                WinitEvent::Redraw => state.dirty = true,
                WinitEvent::Focus(active) => state.host_focus(active),
                WinitEvent::CloseRequested => state.running = false,
            }
        })?;
        Ok(Self(backend))
    }
    fn size(&self) -> Size<i32, Physical> {
        self.0.window_size()
    }
    fn scale(&self) -> f64 {
        self.0.scale_factor()
    }
    fn transform(&self) -> Transform {
        Transform::Flipped180
    }
    fn bind(&mut self) -> Result<(&mut GlesRenderer, GlesTarget<'_>), Box<dyn Error>> {
        Ok(self.0.bind()?)
    }
    fn age_source(&self) -> AgeSource {
        AgeSource::EglWindow(self.0.egl_surface().get_surface_handle())
    }
    fn submit(
        &mut self,
        damage: Option<&[Rectangle<i32, Physical>]>,
    ) -> Result<(), Box<dyn Error>> {
        Ok(self.0.submit(damage)?)
    }
    fn set_cursor(&self, icon: CursorIcon) {
        self.0.window().set_cursor(icon);
    }
    fn hide_on_secure_failure(&mut self) {
        self.0.window().set_visible(false);
    }
}

/// Physical mice supply relative deltas, unlike the nested absolute host
/// pointer. Reject non-finite events and keep the result on a valid logical
/// output pixel, including a temporarily 1x1 screen during initialization.
pub(crate) fn relative_pointer_position(
    pos: Point<f64, Logical>,
    delta: Point<f64, Logical>,
    extent: Size<i32, Logical>,
) -> Option<Point<f64, Logical>> {
    if extent.w <= 0
        || extent.h <= 0
        || ![pos.x, pos.y, delta.x, delta.y]
            .into_iter()
            .all(f64::is_finite)
    {
        return None;
    }
    Some(
        (
            (pos.x + delta.x).clamp(0., f64::from(extent.w - 1)),
            (pos.y + delta.y).clamp(0., f64::from(extent.h - 1)),
        )
            .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relative_motion_preserves_fractional_logical_coordinates() {
        assert_eq!(
            relative_pointer_position((20., 30.).into(), (2.5, -4.25).into(), (100, 100).into()),
            Some((22.5, 25.75).into())
        );
    }
    #[test]
    fn relative_motion_clamps_all_edges_and_one_pixel_output() {
        assert_eq!(
            relative_pointer_position((20., 30.).into(), (-999., 999.).into(), (100, 80).into()),
            Some((0., 79.).into())
        );
        assert_eq!(
            relative_pointer_position((20., 30.).into(), (999., -999.).into(), (100, 80).into()),
            Some((99., 0.).into())
        );
        assert_eq!(
            relative_pointer_position((0., 0.).into(), (999., 999.).into(), (1, 1).into()),
            Some((0., 0.).into())
        );
    }
    #[test]
    fn invalid_relative_motion_and_empty_output_ignored() {
        assert_eq!(
            relative_pointer_position((0., 0.).into(), (f64::NAN, 0.).into(), (100, 100).into()),
            None
        );
        assert_eq!(
            relative_pointer_position(
                (0., 0.).into(),
                (f64::INFINITY, 0.).into(),
                (100, 100).into()
            ),
            None
        );
        assert_eq!(
            relative_pointer_position((0., 0.).into(), (0., 0.).into(), (0, 100).into()),
            None
        );
    }
}

/// Baseline software pointer for scanout targets without a host cursor. It is
/// intentionally painted only during full redraws; partial repair would need
/// both the old and new cursor damage. Clips to the physical output.
pub(crate) fn draw_pointer(
    frame: &mut GlesFrame<'_, '_>,
    pos: Point<f64, Logical>,
    scale: f64,
    size: Size<i32, Physical>,
    icon: CursorIcon,
) -> Result<(), smithay::backend::renderer::gles::GlesError> {
    use smithay::backend::renderer::Color32F;
    let origin = pos.to_physical(scale).to_i32_round();
    let screen = Rectangle::from_size(size);
    let mut paint = |x: i32, y: i32, w: i32, h: i32, color: Color32F| {
        let rect = Rectangle::<i32, Logical>::new((x, y).into(), (w, h).into())
            .to_physical_precise_round(scale);
        let dest = Rectangle::new(rect.loc + origin, rect.size);
        if let Some(clipped) = dest.intersection(screen) {
            frame.draw_solid(clipped, &[Rectangle::from_size(clipped.size)], color)?;
        }
        Ok::<_, smithay::backend::renderer::gles::GlesError>(())
    };
    let white = Color32F::new(1., 1., 1., 1.);
    let black = Color32F::new(0.04, 0.04, 0.04, 1.);
    // First a legible outlined cursor. Match resize direction with a small
    // crosshair until the native hardware cursor plane/shape atlas is added.
    if icon != CursorIcon::Default {
        paint(-8, -2, 17, 5, white)?;
        paint(-2, -8, 5, 17, white)?;
        paint(-7, -1, 15, 3, black)?;
        paint(-1, -7, 3, 15, black)?;
        return Ok(());
    }
    for y in 0..14 {
        paint(0, y, (y / 2 + 2).min(9), 1, white)?;
    }
    paint(4, 12, 4, 6, white)?;
    for y in 2..12 {
        paint(1, y, (y / 2).max(1), 1, black)?;
    }
    paint(5, 12, 2, 4, black)?;
    Ok(())
}
