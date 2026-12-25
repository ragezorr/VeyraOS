//! Nested session visuals only. The secure path never reads a client texture,
//! cached desktop surface, or backdrop. An optional UI is composited over black.
use crate::popup_glass::PopupGlass;
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Color32F, Frame, ImportMem, Texture,
            gles::{GlesError, GlesFrame, GlesRenderer, GlesTexture},
        },
    },
    utils::{Logical, Physical, Point, Rectangle, Size, Transform},
};
use std::time::{Duration, Instant};
use veyra_shell::{
    ControlGlassTile, Layer, Layout, LockScreenView, PowerDialogView, Rect, SessionScreen,
};

/// A finite entrance, anchored to the first successfully submitted visible
/// pose. It stays pending until the exact opaque endpoint has been submitted,
/// even if a slow GPU skips every intermediate timing sample.
pub(crate) struct Entrance {
    first: u8,
    span: Duration,
    started: Option<Instant>,
    pending: bool,
}
impl Entrance {
    pub fn new(first: u8, span: Duration, reduced: bool) -> Self {
        Self {
            first,
            span,
            started: None,
            pending: !reduced && first < 255 && !span.is_zero(),
        }
    }
    pub fn pending(&self) -> bool {
        self.pending
    }
    pub fn cancel(&mut self) {
        self.pending = false;
    }
    pub fn opacity(&self, now: Instant) -> u8 {
        if !self.pending {
            return 255;
        }
        let Some(started) = self.started else {
            return self.first;
        };
        let t = (now.saturating_duration_since(started).as_secs_f64() / self.span.as_secs_f64())
            .clamp(0., 1.);
        let eased = t * t * (3. - 2. * t);
        (f64::from(self.first) + (255. - f64::from(self.first)) * eased).round() as u8
    }
    pub fn presented(&mut self, opacity: u8, now: Instant) {
        if self.pending {
            self.started.get_or_insert(now);
            if opacity == 255 {
                self.pending = false;
            }
        }
    }
}

struct Upload {
    texture: GlesTexture,
    position: Point<i32, Logical>,
    logical: Size<i32, Logical>,
}
impl Upload {
    fn new(renderer: &mut GlesRenderer, layer: Layer, scale: u32) -> Result<Self, GlesError> {
        let w = layer.pixmap.width();
        let h = layer.pixmap.height();
        let texture = renderer.import_memory(
            layer.pixmap.data(),
            Fourcc::Abgr8888,
            (w as i32, h as i32).into(),
            false,
        )?;
        Ok(Self {
            texture,
            position: (layer.x, layer.y).into(),
            logical: ((w / scale) as i32, (h / scale) as i32).into(),
        })
    }
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        scale: f64,
        secure_size: Option<Size<i32, Physical>>,
        opacity: f32,
    ) -> Result<(), GlesError> {
        let dst = Rectangle::new(
            self.position.to_physical_precise_round(scale),
            secure_size.unwrap_or_else(|| self.logical.to_physical_precise_round(scale)),
        );
        Frame::render_texture_from_to(
            frame,
            &self.texture,
            Rectangle::from_size(self.texture.size().to_f64()),
            dst,
            &[Rectangle::from_size(dst.size)],
            &[],
            Transform::Normal,
            opacity,
        )
    }
}
#[derive(PartialEq, Eq)]
struct Key<V> {
    layout: Layout,
    scale: u32,
    dark: bool,
    view: V,
}

struct DialogRender {
    key: Key<PowerDialogView>,
    output: Size<i32, Physical>,
    scale_bits: u64,
    bounds: Option<Rect>,
    patch: Option<ControlGlassTile>,
    fallback: Option<Upload>,
    live: Option<Upload>,
}

#[derive(Default)]
pub(crate) struct SessionRender {
    fonts: Option<veyra_ui::Fonts>,
    secure: Option<(Key<LockScreenView>, Option<veyra_shell::secure_power_menu::View>, Option<Upload>)>,
    dialog: Option<DialogRender>,
    dialog_glass: Option<PopupGlass>,
    dialog_glass_failed: bool,
}
impl SessionRender {
    fn raster_scale(scale: f64, output: Size<i32, Physical>) -> u32 {
        // Bound full-screen allocation on very large outputs; real 1x/2x
        // normal desktop sizes keep native raster precision.
        if i64::from(output.w) * i64::from(output.h) > 16_000_000 {
            1
        } else {
            (scale.ceil() as u32).clamp(1, 2)
        }
    }
    pub fn clear_secure(&mut self) {
        self.secure = None;
    }
    pub fn clear_dialog(&mut self) {
        self.dialog = None;
        self.dialog_glass_failed = false;
        if let Some(glass) = &mut self.dialog_glass {
            // Drop scene/intermediate textures immediately when modal closes;
            // retain just its compiled shader for a future deliberate opening.
            glass.clear_dock_context();
        }
    }
    pub fn prepare_secure(
        &mut self,
        renderer: &mut GlesRenderer,
        layout: Layout,
        output: Size<i32, Physical>,
        scale: f64,
        dark: bool,
        view: LockScreenView,
        power: Option<veyra_shell::secure_power_menu::View>,
    ) {
        if matches!(view.screen, SessionScreen::Sleeping | SessionScreen::Ending) {
            self.secure = None;
            return;
        }
        let key = Key {
            layout,
            scale: Self::raster_scale(scale, output),
            dark,
            view,
        };
        if self.secure.as_ref().is_some_and(|(old,p,_)| old == &key && *p==power) {
            return;
        }
        // Never retain a previously valid lock image if generation/import fails.
        self.secure = None;
        if self.fonts.is_none() {
            self.fonts = veyra_ui::Fonts::load().ok();
        }
        let upload = self
            .fonts
            .as_ref()
            .and_then(|fonts| {
                let mut layer=veyra_shell::render_lock_screen(&key.layout,key.scale,key.dark,fonts,&key.view)?;
                if let Some(p)=power{veyra_shell::secure_power_menu::paint(&mut layer.pixmap,&key.layout,key.scale,fonts,key.view.language,p.menu,p.available,p.hover,p.preview)?;}
                Some(layer)
            })
            .filter(|layer| {
                layer.x == 0
                    && layer.y == 0
                    && layer.pixmap.width() / key.scale
                        == ((f64::from(output.w) / scale).round() as u32)
                    && layer.pixmap.height() / key.scale
                        == ((f64::from(output.h) / scale).round() as u32)
            })
            .and_then(|layer| Upload::new(renderer, layer, key.scale).ok());
        if upload.is_none() {
            eprintln!("secure session UI unavailable; using opaque black");
        }
        self.secure = Some((key,power,upload));
    }
    pub fn draw_secure(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        output: Size<i32, Physical>,
        scale: f64,
        opacity: u8,
    ) -> Result<bool, GlesError> {
        let damage = Rectangle::from_size(output);
        let black = Color32F::new(0., 0., 0., 1.);
        frame.clear(black, &[damage])?;
        if let Some((_,_,Some(layer))) = &self.secure {
            if layer
                .draw(frame, scale, Some(output), f32::from(opacity) / 255.)
                .is_ok()
            {
                return Ok(true);
            }
            // Even a partially issued failed UI draw cannot leave stale pixels.
            frame.clear(black, &[damage])?;
            eprintln!("secure session UI draw failed; using opaque black");
        }
        Ok(false)
    }
    pub fn prepare_dialog(
        &mut self,
        renderer: &mut GlesRenderer,
        layout: Layout,
        output: Size<i32, Physical>,
        scale: f64,
        dark: bool,
        view: PowerDialogView,
    ) {
        let key = Key {
            layout,
            scale: Self::raster_scale(scale, output),
            dark,
            view,
        };
        if self.dialog.as_ref().is_some_and(|old| {
            old.key == key && old.output == output && old.scale_bits == scale.to_bits()
        }) {
            return;
        }
        self.dialog = None;
        if self.fonts.is_none() {
            self.fonts = veyra_ui::Fonts::load().ok();
        }
        let fallback = self
            .fonts
            .as_ref()
            .and_then(|fonts| {
                veyra_shell::render_power_dialog(&key.layout, key.scale, key.dark, fonts, &key.view)
            })
            .and_then(|layer| Upload::new(renderer, layer, key.scale).ok());
        if fallback.is_none() {
            eprintln!("power dialog UI unavailable; using modal scrim");
        }
        let bounds = veyra_shell::power_dialog_bounds(&key.layout, &key.view);
        let patch = veyra_shell::power_dialog_patch(&key.layout, &key.view);
        let mut live = None;
        // Test/fallback opt-out; default uses real GPU scene material.
        if !self.dialog_glass_failed
            && std::env::var("VEYRA_POWER_DIALOG_GLASS").as_deref() != Ok("off")
            && let (Some(bounds), Some(_), Some(fonts)) = (bounds, patch, self.fonts.as_ref())
        {
            if self.dialog_glass.is_none() {
                self.dialog_glass = PopupGlass::new(renderer).ok();
            }
            let ready = self.dialog_glass.as_mut().is_some_and(|glass| {
                glass
                    .prepare_power_dialog(renderer, output, bounds, scale)
                    .unwrap_or(false)
            });
            if ready {
                live = veyra_shell::render_power_dialog_with_material(
                    &key.layout,
                    key.scale,
                    key.dark,
                    fonts,
                    &key.view,
                    true,
                )
                .and_then(|layer| Upload::new(renderer, layer, key.scale).ok());
            }
            if live.is_none() {
                self.dialog_glass_failed = true;
                if let Some(glass) = &mut self.dialog_glass {
                    glass.clear_dock_context();
                }
                eprintln!("power dialog GPU material unavailable; using opaque panel");
            }
        }
        self.dialog = Some(DialogRender {
            key,
            output,
            scale_bits: scale.to_bits(),
            bounds,
            patch,
            fallback,
            live,
        });
    }
    pub fn dialog_physical_bounds(&self, scale: f64) -> Option<Rectangle<i32, Physical>> {
        let r = self.dialog.as_ref()?.bounds?;
        let loc = Point::<i32, Logical>::from((r.x, r.y)).to_physical_precise_round(scale);
        let size = Size::<i32, Logical>::from((r.width as i32, r.height as i32))
            .to_physical_precise_round(scale);
        Some(Rectangle::new(loc, size))
    }
    /// True only when both GPU diffusion passes and the translucent chrome
    /// completed successfully. The caller reports it after submit.
    pub fn draw_dialog(
        &mut self,
        frame: &mut GlesFrame<'_, '_>,
        output: Size<i32, Physical>,
        scale: f64,
        opacity: u8,
    ) -> Result<bool, GlesError> {
        let alpha = f32::from(opacity) / 255.;
        let r = Rectangle::from_size(output);
        // Preserve the visible scene through the modal's material. This is
        // product tuning from the brighter Finder alert reference, not a
        // measured macOS system-modal opacity.
        frame.draw_solid(r, &[r], Color32F::new(0., 0., 0., 0.26 * alpha))?;
        let Some(dialog) = self.dialog.as_ref() else {
            return Ok(false);
        };
        if !self.dialog_glass_failed
            && let (Some(glass), Some(patch), Some(live)) =
                (&self.dialog_glass, dialog.patch, &dialog.live)
        {
            if glass.draw_power_dialog(frame, patch, alpha)
                && live.draw(frame, scale, None, alpha).is_ok()
            {
                return Ok(true);
            }
            // Fallback in the same frame; never request an animation/retry
            // loop because a driver rejected its optional backdrop.
            self.dialog_glass_failed = true;
            eprintln!("power dialog GPU material draw failed; using opaque panel");
        }
        if let Some(layer) = &dialog.fallback {
            if layer.draw(frame, scale, None, alpha).is_err() {
                eprintln!("power dialog draw unavailable");
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entrance_waits_for_first_present_and_exact_terminal_frame() {
        let t = Instant::now();
        let span = Duration::from_millis(180);
        let mut m = Entrance::new(140, span, false);
        let delayed = t + Duration::from_secs(2);
        assert_eq!(m.opacity(delayed), 140);
        m.presented(140, delayed);
        assert_eq!(m.opacity(delayed), 140);
        assert!((141..255).contains(&m.opacity(delayed + span / 2)));
        assert_eq!(m.opacity(delayed + span), 255);
        assert!(m.pending(), "the actual terminal frame is still due");
        m.presented(255, delayed + span);
        assert!(!m.pending());
        assert_eq!(m.opacity(delayed + span * 2), 255);
    }

    #[test]
    fn reduced_and_cancelled_entrances_never_schedule_frames() {
        let t = Instant::now();
        let reduced = Entrance::new(184, Duration::from_millis(140), true);
        assert_eq!(reduced.opacity(t), 255);
        assert!(!reduced.pending());
        let mut cancelled = Entrance::new(184, Duration::from_millis(140), false);
        cancelled.cancel();
        assert!(!cancelled.pending());
        assert_eq!(cancelled.opacity(t), 255);
    }
}
