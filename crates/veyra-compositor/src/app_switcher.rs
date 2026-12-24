//! App-scoped switcher: the compositor supplies a verified MRU list of
//! mapped, non-accessory toplevels. This module never launches a process or
//! attributes artwork to an unverified xdg app-id.
//!
//! Golden Gate light observation (MacMost, 24 Nov 2026, 04:38, 2560×1440):
//! at inferred 2×, seven icons have 104×104 visible art, pitch 134, plate
//! 980×174, selected neutral tile 120×120, selected-name baseline +164.
//! The plate is centered, with no whole-screen dim and no blue selection.
//! /tmp reference comparison matched sigma 4–5 physical px with ~76%
//! retained blurred backdrop luminance. Dark and very compact layouts are
//! explicit Veyra adaptations pending corresponding release captures.
use crate::popup_glass::PopupGlass;
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Frame, ImportMem, Texture,
            gles::{GlesError, GlesFrame, GlesRenderer, GlesTexture},
        },
    },
    utils::{Logical, Physical, Point, Rectangle, Size, Transform as OutputTransform},
};
use std::{cell::Cell, time::Instant};
use tiny_skia::{Color, FillRule, Paint, Path, PathBuilder, Stroke, Transform};
use veyra_shell::{App, ControlGlassTile, NotificationIcon, Rect};
use veyra_ui::{Fonts, Painter, TextWeight, rgb};

const MAX_WINDOWS: usize = 64;
const PITCH: f32 = 134.;
const OUTSIDE_WIDTH: f32 = 42.;
const HEIGHT: f32 = 174.;
const RADIUS: f32 = 56.;
const CENTER_FIRST: f32 = 88.;
const ICON_SIDE: f32 = 104.;
const SELECTED_SIDE: f32 = 120.;
const SELECTED_RADIUS: f32 = 34.;
const LABEL_BASELINE: f32 = 164.;
const LABEL_SIZE: f32 = 13.5;
const MIN_FIT: f32 = 0.58;
// A bounded plate fits the shared regional texture at a real 2× buffer.
const MAX_PLATE_WIDTH: f32 = 980.;
// Exercise the real shader on a bounded, pre-cleared first-frame patch.
// The caller clears it again before drawing/submitting the actual desktop.
const WARM_BOUNDS: Rect = Rect {
    x: 2,
    y: 2,
    width: 18,
    height: 14,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Identity<W> {
    Native(App),
    /// This identity is valid only when the supplied window's actual PID,
    /// executable/lineage and app-id have been checked by the compositor.
    Verified(String),
    /// Never group unrelated clients by their self-reported name or app-id.
    Window(W),
}

#[derive(Clone)]
pub(crate) struct Candidate<W> {
    pub identity: Identity<W>,
    pub window: W,
    pub label: String,
    pub icon: Option<NotificationIcon>,
}

struct Entry<W> {
    identity: Identity<W>,
    windows: Vec<W>,
    label: String,
    icon: Option<NotificationIcon>,
}

/// Stable modal snapshot. The compositor owns keyboard modality, focus,
/// protocol integration and revalidation of the exact selected window.
pub(crate) struct Switcher<W> {
    entries: Vec<Entry<W>>,
    selected: usize,
}

fn clean_label(s: &str) -> String {
    let result = s
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(
                    *c,
                    '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                )
        })
        .take(96)
        .collect::<String>();
    let bounded = result.trim();
    if bounded.is_empty() {
        "Окно".into()
    } else {
        bounded.into()
    }
}

impl<W: Clone + Eq> Switcher<W> {
    pub fn start(
        mut candidates: Vec<Candidate<W>>,
        active: Option<&W>,
        reverse: bool,
    ) -> Option<Self> {
        // Real focus wins over an older stacking hint. Subsequent cycling is
        // stable for this modal invocation, even as another client maps.
        if let Some(index) = active.and_then(|w| candidates.iter().position(|c| &c.window == w)) {
            let focused = candidates.remove(index);
            candidates.insert(0, focused);
        }
        let mut entries: Vec<Entry<W>> = Vec::new();
        for candidate in candidates.into_iter().take(MAX_WINDOWS) {
            if entries
                .iter()
                .any(|e| e.windows.contains(&candidate.window))
            {
                continue;
            }
            // Unverified identity is always exact window identity; artwork
            // cannot be passed through this path, even accidentally.
            let identity = match candidate.identity {
                Identity::Window(_) => Identity::Window(candidate.window.clone()),
                verified => verified,
            };
            if let Some(entry) = entries.iter_mut().find(|e| e.identity == identity) {
                entry.windows.push(candidate.window);
            } else {
                let icon = match &identity {
                    Identity::Verified(_) => candidate.icon,
                    _ => None,
                };
                entries.push(Entry {
                    identity,
                    windows: vec![candidate.window],
                    label: clean_label(&candidate.label),
                    icon,
                });
            }
        }
        if entries.is_empty() {
            return None;
        }
        let has_active = active.is_some_and(|a| entries[0].windows.contains(a));
        let selected = if reverse {
            entries.len() - 1
        } else if has_active {
            1 % entries.len()
        } else {
            0
        };
        Some(Self { entries, selected })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn cycle(&mut self, reverse: bool) -> bool {
        let count = self.entries.len();
        if count == 0 {
            return false;
        }
        let previous = self.selected;
        self.selected = if reverse {
            (self.selected + count - 1) % count
        } else {
            (self.selected + 1) % count
        };
        previous != self.selected
    }

    pub fn selected(&self) -> Option<&W> {
        self.window_at(self.selected)
    }

    pub fn window_at(&self, index: usize) -> Option<&W> {
        self.entries.get(index)?.windows.first()
    }

    pub fn identity_of(&self, window: &W) -> Option<&Identity<W>> {
        self.entries
            .iter()
            .find(|entry| entry.windows.contains(window))
            .map(|entry| &entry.identity)
    }

    /// Revalidate the exact invocation snapshot before activation. Any
    /// stale/revoked window invalidates the modal session; the compositor
    /// cancels it rather than silently activating an unseen replacement.
    pub fn all_live(&self, mut live: impl FnMut(&Identity<W>, &W) -> bool) -> bool {
        self.entries
            .iter()
            .all(|entry| entry.windows.iter().all(|w| live(&entry.identity, w)))
    }

    /// A pointer selects only a cell actually shown by the same geometry
    /// used for rendering. Commit/cancel remains with the modal input owner.
    pub fn select_at(&mut self, point: (f64, f64), width: i32, height: i32) -> bool {
        let Some(index) = self.view(width, height).and_then(|v| v.hit(point)) else {
            return false;
        };
        self.selected = index;
        true
    }

    pub fn view(&self, width: i32, height: i32) -> Option<SwitcherView> {
        if self.entries.is_empty() || width < 120 || height < 110 {
            return None;
        }
        let available = (width as f32 - 16.).min(MAX_PLATE_WIDTH);
        let height_available = height as f32 - 12.;
        // Preserve the recording's relative dimensions whenever possible.
        // Tiny/numerous groups page only when a smaller tile would cease to
        // be an effective hit/label target. Keyboard cycling visits all.
        let fit_floor = MIN_FIT.min(height_available / HEIGHT);
        let capacity = (((available / fit_floor - OUTSIDE_WIDTH) / PITCH).floor() as usize).max(1);
        let slots = self.entries.len().min(capacity);
        let start = self.selected / slots * slots;
        let end = (start + slots).min(self.entries.len());
        let nominal_width = slots as f32 * PITCH + OUTSIDE_WIDTH;
        let factor = (available / nominal_width)
            .min(height_available / HEIGHT)
            .min(1.);
        let w = (nominal_width * factor).round() as i32;
        let h = (HEIGHT * factor).round() as i32;
        let bounds = Rect {
            x: (width - w) / 2,
            y: (height - h) / 2,
            width: w as u32,
            height: h as u32,
        };
        let f = |v: f32| (v * factor).round() as i32;
        let side = f(ICON_SIDE).max(1);
        let selected_side = f(SELECTED_SIDE).max(1);
        // Keep the body's geometry stable across pages. Center the last
        // page's shorter run in the same plate rather than snapping it.
        let page_offset = (slots - (end - start)) as f32 * PITCH * 0.5;
        let mut items = Vec::with_capacity(end - start);
        for (local, entry) in self.entries[start..end].iter().enumerate() {
            let i = start + local;
            let cx = bounds.x + f(CENTER_FIRST + page_offset + local as f32 * PITCH);
            let cy = bounds.y + h / 2;
            let selection = Rect {
                x: cx - selected_side / 2,
                y: cy - selected_side / 2,
                width: selected_side as u32,
                height: selected_side as u32,
            };
            let art = Rect {
                x: cx - side / 2,
                y: cy - side / 2,
                width: side as u32,
                height: side as u32,
            };
            let left = bounds.x + f(CENTER_FIRST + page_offset + (local as f32 - 0.5) * PITCH);
            let right = bounds.x + f(CENTER_FIRST + page_offset + (local as f32 + 0.5) * PITCH);
            items.push(SwitcherViewItem {
                index: i,
                bounds: Rect {
                    x: left,
                    y: bounds.y + f(20.),
                    width: (right - left).max(1) as u32,
                    height: (h - f(22.)).max(1) as u32,
                },
                art,
                selection,
                label: entry.label.clone(),
                native: match entry.identity {
                    Identity::Native(app) => Some(app),
                    _ => None,
                },
                icon: entry.icon.clone(),
            });
        }
        Some(SwitcherView {
            bounds,
            items,
            selected: self.selected,
            factor,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SwitcherView {
    pub bounds: Rect,
    pub items: Vec<SwitcherViewItem>,
    pub selected: usize,
    factor: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SwitcherViewItem {
    pub index: usize,
    pub bounds: Rect,
    art: Rect,
    selection: Rect,
    label: String,
    native: Option<App>,
    icon: Option<NotificationIcon>,
}

impl SwitcherView {
    pub fn hit(&self, point: (f64, f64)) -> Option<usize> {
        // Exclude the visible rounded-rect corners, even if the bounding
        // cell extends into them. The same quadratic contour is in paint
        // and the GPU clip.
        let b = self.bounds;
        if !b.contains(point.0, point.1) {
            return None;
        }
        let r = f64::from(self.factor * RADIUS)
            .min(f64::from(b.width) * 0.5)
            .min(f64::from(b.height) * 0.5);
        let x = point.0 - f64::from(b.x);
        let y = point.1 - f64::from(b.y);
        let d = y.min(f64::from(b.height) - y);
        let inset = if r > 0. && d < r {
            r * (1. - (d / r).sqrt()).powi(2)
        } else {
            0.
        };
        if x < inset || x >= f64::from(b.width) - inset {
            return None;
        }
        self.items
            .iter()
            .find(|i| i.bounds.contains(point.0, point.1))
            .map(|i| i.index)
    }

    fn glass_tile(&self) -> ControlGlassTile {
        ControlGlassTile {
            x: self.bounds.x as f32,
            y: self.bounds.y as f32,
            width: self.bounds.width as f32,
            height: self.bounds.height as f32,
            radius: RADIUS * self.factor,
        }
    }
}

fn round(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Option<Path> {
    if w <= 0. || h <= 0. {
        return None;
    }
    let r = radius.min(w / 2.).min(h / 2.);
    let mut p = PathBuilder::new();
    p.move_to(x + r, y);
    p.line_to(x + w - r, y);
    p.quad_to(x + w, y, x + w, y + r);
    p.line_to(x + w, y + h - r);
    p.quad_to(x + w, y + h, x + w - r, y + h);
    p.line_to(x + r, y + h);
    p.quad_to(x, y + h, x, y + h - r);
    p.line_to(x, y + r);
    p.quad_to(x, y, x + r, y);
    p.close();
    p.finish()
}

fn rgba(hex: u32, alpha: u8) -> Paint<'static> {
    let mut p = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    p.set_color(Color::from_rgba8(
        (hex >> 16) as u8,
        (hex >> 8) as u8,
        hex as u8,
        alpha,
    ));
    p
}

fn fit_label(p: &Painter<'_>, label: &str, size: f32, max_width: f32) -> String {
    let width = |s: &str| p.measure_weight(s, size, TextWeight::SemiBold);
    if width(label) <= max_width {
        return label.to_owned();
    }
    let mut result = label.to_owned();
    loop {
        if result.pop().is_none() {
            return "…".into();
        }
        let candidate = format!("{}…", result.trim_end());
        if width(&candidate) <= max_width {
            return candidate;
        }
    }
}

fn raster(
    view: &SwitcherView,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    live: bool,
) -> Option<veyra_ui::Pixmap> {
    let b = view.bounds;
    let mut p = Painter::new(b.width, b.height, scale, fonts)?;
    let tf = Transform::from_scale(scale as f32, scale as f32);
    let w = b.width as f32;
    let h = b.height as f32;
    let radius = RADIUS * view.factor;
    let plate = round(0., 0., w, h, radius)?;
    let (coat, alpha) = match (dark, live) {
        // Light measured fit ≈ 0.76 * Gaussian(scene, σ2.2) + 35.
        (false, true) => (0x929292, 61),
        (false, false) => (0xd6d6d7, 255),
        // This is a theme-compatible approximation, not a captured dark
        // Golden Gate color/material constant.
        (true, true) => (0x26272a, 140),
        (true, false) => (0x37383b, 255),
    };
    p.pixmap_mut()
        .fill_path(&plate, &rgba(coat, alpha), FillRule::Winding, tf, None);
    // The release frame has a fine bright perimeter, not a thick border.
    let rim = round(0.5, 0.5, w - 1., h - 1., (radius - 0.5).max(0.))?;
    p.pixmap_mut().stroke_path(
        &rim,
        &rgba(0xffffff, if dark { 48 } else { 150 }),
        &Stroke {
            width: 0.65,
            ..Stroke::default()
        },
        tf,
        None,
    );
    for item in &view.items {
        if view.selected == item.index {
            let r = item.selection;
            let shape = round(
                (r.x - b.x) as f32,
                (r.y - b.y) as f32,
                r.width as f32,
                r.height as f32,
                SELECTED_RADIUS * view.factor,
            )?;
            p.pixmap_mut().fill_path(
                &shape,
                &rgba(
                    if dark { 0xffffff } else { 0x171717 },
                    if dark { 63 } else { 104 },
                ),
                FillRule::Winding,
                tf,
                None,
            );
        }
        let art = item.art;
        veyra_shell::paint_application_icon(
            p.pixmap_mut(),
            item.native,
            item.icon.as_ref(),
            (art.x - b.x) as f32,
            (art.y - b.y) as f32,
            art.width as f32,
            scale,
            dark,
        )?;
    }
    if let Some(item) = view.items.iter().find(|item| view.selected == item.index) {
        let size = (LABEL_SIZE * view.factor).max(9.);
        let center = (item.art.x - b.x) as f32 + item.art.width as f32 * 0.5;
        let inset = 12. * view.factor;
        let max_width = (center.min(w - center) * 2. - inset).max(12.);
        let label = fit_label(
            &p,
            &item.label,
            size,
            max_width.min(2. * PITCH * view.factor),
        );
        let label_width = p.measure_weight(&label, size, TextWeight::SemiBold);
        p.text_over(
            &label,
            (center - label_width * 0.5, LABEL_BASELINE * view.factor),
            size,
            TextWeight::SemiBold,
            rgb(if dark { 0xf3f3f3 } else { 0x202020 }),
        );
    }
    Some(p.finish())
}

struct Uploaded {
    texture: GlesTexture,
    bounds: Rect,
}

impl Uploaded {
    fn new(
        renderer: &mut GlesRenderer,
        image: &veyra_ui::Pixmap,
        bounds: Rect,
        previous: Option<Self>,
    ) -> Result<Self, GlesError> {
        let raster = (image.width() as i32, image.height() as i32).into();
        if let Some(mut old) = previous.filter(|old| old.texture.size() == raster) {
            renderer.update_memory(&old.texture, image.data(), Rectangle::from_size(raster))?;
            old.bounds = bounds;
            return Ok(old);
        }
        Ok(Self {
            texture: renderer.import_memory(image.data(), Fourcc::Abgr8888, raster, false)?,
            bounds,
        })
    }

    fn draw(&self, frame: &mut GlesFrame<'_, '_>, scale: f64) -> Result<(), GlesError> {
        let loc = Point::<i32, Logical>::from((self.bounds.x, self.bounds.y))
            .to_physical_precise_round(scale);
        let size =
            Size::<i32, Logical>::from((self.bounds.width as i32, self.bounds.height as i32))
                .to_physical_precise_round(scale);
        let dst = Rectangle::new(loc, size);
        Frame::render_texture_from_to(
            frame,
            &self.texture,
            Rectangle::from_size(self.texture.size().to_f64()),
            dst,
            &[Rectangle::from_size(dst.size)],
            &[],
            OutputTransform::Normal,
            1.,
        )
    }
}

#[derive(PartialEq)]
struct Key {
    view: SwitcherView,
    raster_scale: u32,
    output_scale: f64,
    output: Size<i32, Physical>,
    dark: bool,
}

struct Layer {
    key: Key,
    fallback: Uploaded,
    live: Option<Uploaded>,
}

/// The one-time startup prewarm exercises a tiny region of the real
/// first-frame target before the actual desktop is painted. No visible
/// fixture or permanent scratch texture is kept. Geometry/content cache
/// invalidates only on a real selection, mode, output or catalog change.
/// Closing frees both paint layers and temporary scene buffers, while
/// keeping only the compiled shader/font.
#[derive(Default)]
pub(crate) struct SwitcherRender {
    fonts: Option<Fonts>,
    layer: Option<Layer>,
    glass: Option<PopupGlass>,
    glass_failed: bool,
    glass_ready: bool,
    warm_attempted: bool,
    warm_pending: bool,
    reported: Cell<bool>,
}

impl SwitcherRender {
    pub fn new() -> Self {
        Self::default()
    }

    fn init_assets(&mut self, renderer: &mut GlesRenderer) {
        if self.fonts.is_none() {
            self.fonts = Fonts::load().ok();
        }
        if self.glass.is_none() && !self.glass_failed {
            match PopupGlass::new(renderer) {
                Ok(glass) => self.glass = Some(glass),
                Err(err) => {
                    eprintln!("Veyra app switcher glass unavailable: {err}");
                    self.glass_failed = true;
                }
            }
        }
    }

    /// Prepare bounded scratch and compile the shared shader exactly once,
    /// outside any open GlesFrame. Called after normal prepare so the closed
    /// path cannot clear scratch between this and warm_frame.
    pub fn warm(&mut self, renderer: &mut GlesRenderer, output: Size<i32, Physical>) {
        if self.warm_attempted || self.layer.is_some() {
            return;
        }
        self.warm_attempted = true;
        let start = Instant::now();
        self.init_assets(renderer);
        if let Some(glass) = self.glass.as_mut() {
            match glass.prepare_switcher_context(renderer, output, WARM_BOUNDS, 1.) {
                Ok(true) => self.warm_pending = true,
                Ok(false) => glass.clear_dock_context(),
                Err(err) => {
                    // Warm-up is not a capability verdict. A later actual
                    // panel can still use the real GPU path.
                    eprintln!("Veyra app switcher warm-up unavailable: {err}");
                    glass.clear_dock_context();
                }
            }
        }
        if std::env::var("VEYRA_DESKTOP_TRACE").as_deref() == Ok("1") {
            eprintln!(
                "desktop app-switcher warm prepare_us={} pending={}",
                start.elapsed().as_micros(),
                self.warm_pending
            );
        }
    }

    /// Run both actual regional blur passes on the already cleared
    /// presentation target, not an alternate-format FBO. Mesa can compile a
    /// driver-specific pipeline on the first draw rather than at GLSL link.
    /// The caller must clear the actual frame again if this returns true.
    pub fn warm_frame(&mut self, frame: &mut GlesFrame<'_, '_>) -> bool {
        if !std::mem::take(&mut self.warm_pending) {
            return false;
        }
        let start = Instant::now();
        let drew = self
            .glass
            .as_ref()
            .and_then(|glass| glass.begin_switcher_context(frame, false))
            .is_some_and(|backdrop| {
                backdrop.draw(
                    frame,
                    ControlGlassTile {
                        x: WARM_BOUNDS.x as f32,
                        y: WARM_BOUNDS.y as f32,
                        width: WARM_BOUNDS.width as f32,
                        height: WARM_BOUNDS.height as f32,
                        radius: 4.,
                    },
                    None,
                )
            });
        if let Some(glass) = self.glass.as_mut() {
            glass.clear_dock_context();
        }
        if std::env::var("VEYRA_DESKTOP_TRACE").as_deref() == Ok("1") {
            eprintln!(
                "desktop app-switcher warm draw_us={} gpu={drew}",
                start.elapsed().as_micros()
            );
        }
        // The first blur pass could have succeeded even if the second did
        // not: always request a clear after a warm attempt.
        true
    }

    pub fn prepare(
        &mut self,
        renderer: &mut GlesRenderer,
        view: Option<SwitcherView>,
        output: Size<i32, Physical>,
        output_scale: f64,
        raster_scale: u32,
        dark: bool,
    ) -> Result<(), GlesError> {
        let view = match view {
            Some(v) => v,
            None => {
                self.layer = None;
                self.glass_ready = false;
                if let Some(glass) = self.glass.as_mut() {
                    glass.clear_dock_context();
                }
                return Ok(());
            }
        };
        let key = Key {
            view,
            raster_scale,
            output_scale,
            output,
            dark,
        };
        if self.layer.as_ref().is_some_and(|l| l.key == key) {
            return Ok(());
        }
        self.warm_attempted = true;
        self.init_assets(renderer);
        let Some(fonts) = &self.fonts else {
            return Ok(());
        };
        self.glass_ready = false;
        if let Some(glass) = self.glass.as_mut()
            && !self.glass_failed
        {
            match glass.prepare_switcher_context(renderer, output, key.view.bounds, output_scale) {
                Ok(ready) => self.glass_ready = ready,
                Err(err) => {
                    eprintln!("Veyra app switcher glass disabled: {err}");
                    self.glass_failed = true;
                    glass.clear_dock_context();
                }
            }
        }
        let Some(fallback) = raster(&key.view, raster_scale, dark, fonts, false) else {
            self.layer = None;
            return Ok(());
        };
        let (old_fallback, old_live) = self
            .layer
            .take()
            .map_or((None, None), |l| (Some(l.fallback), l.live));
        let fallback = Uploaded::new(renderer, &fallback, key.view.bounds, old_fallback)?;
        let live = if self.glass_ready {
            raster(&key.view, raster_scale, dark, fonts, true)
                .map(|image| Uploaded::new(renderer, &image, key.view.bounds, old_live))
                .transpose()?
        } else {
            None
        };
        self.layer = Some(Layer {
            key,
            fallback,
            live,
        });
        Ok(())
    }

    pub fn draw(&self, frame: &mut GlesFrame<'_, '_>, output_scale: f64) -> Result<(), GlesError> {
        let Some(layer) = &self.layer else {
            return Ok(());
        };
        let rendered_glass = self.glass_ready
            && layer.live.is_some()
            && self
                .glass
                .as_ref()
                .and_then(|glass| glass.begin_switcher_context(frame, layer.key.dark))
                .is_some_and(|backdrop| backdrop.draw(frame, layer.key.view.glass_tile(), None));
        if rendered_glass
            && !self.reported.replace(true)
            && std::env::var("VEYRA_DESKTOP_TRACE").as_deref() == Ok("1")
        {
            eprintln!("desktop app-switcher glass gpu active");
        }
        layer
            .live
            .as_ref()
            .filter(|_| rendered_glass)
            .unwrap_or(&layer.fallback)
            .draw(frame, output_scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(window: u32, identity: Identity<u32>, label: &str) -> Candidate<u32> {
        Candidate {
            identity,
            window,
            label: label.into(),
            icon: None,
        }
    }
    fn sample() -> Vec<Candidate<u32>> {
        vec![
            candidate(1, Identity::Native(App::Files), "Файлы"),
            candidate(2, Identity::Verified("org.app".into()), "Программа"),
            candidate(3, Identity::Verified("org.app".into()), "Программа"),
            candidate(4, Identity::Window(4), "Неизвестное окно"),
            candidate(5, Identity::Window(5), "Неизвестное окно"),
        ]
    }

    #[test]
    fn mru_forward_reverse_and_same_app_grouping() {
        let mut switcher = Switcher::start(sample(), Some(&1), false).unwrap();
        assert_eq!(switcher.len(), 4);
        assert_eq!(switcher.selected(), Some(&2));
        switcher.cycle(false);
        assert_eq!(switcher.selected(), Some(&4));
        switcher.cycle(false);
        assert_eq!(switcher.selected(), Some(&5));
        switcher.cycle(false);
        assert_eq!(switcher.selected(), Some(&1));
        switcher.cycle(true);
        assert_eq!(switcher.selected(), Some(&5));
        let reverse = Switcher::start(sample(), Some(&1), true).unwrap();
        assert_eq!(reverse.selected(), Some(&5));
    }

    #[test]
    fn actual_focus_moves_its_own_group_first() {
        let switcher = Switcher::start(sample(), Some(&3), false).unwrap();
        assert_eq!(switcher.window_at(0), Some(&3));
        assert_eq!(switcher.selected(), Some(&1));
    }

    #[test]
    fn removed_rebound_or_unmapped_window_invalidates_exact_snapshot() {
        let switcher = Switcher::start(sample(), Some(&1), false).unwrap();
        assert!(switcher.all_live(|_, _| true));
        assert!(!switcher.all_live(|_, w| *w != 2));
        assert!(!switcher.all_live(|_, w| *w != 3)); // grouped sibling must remain valid
        assert!(!switcher.all_live(|id, w| *w != 2 || id == &Identity::Window(2)));
        assert_eq!(
            switcher.identity_of(&2),
            Some(&Identity::Verified("org.app".into()))
        );
        assert_eq!(switcher.identity_of(&3), switcher.identity_of(&2));
        assert_eq!(switcher.identity_of(&4), Some(&Identity::Window(4)));
        assert_eq!(switcher.identity_of(&99), None);
        assert_eq!(switcher.selected(), Some(&2)); // no silent target substitution
    }

    #[test]
    fn unknown_windows_never_share_identity_or_claim_artwork_even_with_identical_title() {
        let icon = NotificationIcon::from_rgba8(1, 1, &[0, 0, 250, 255]).unwrap();
        let mut unknown = sample();
        unknown[3].icon = Some(icon.clone());
        unknown[4].identity = Identity::Window(4); // caller cannot group by a claimed ID
        unknown[4].icon = Some(icon);
        let switcher = Switcher::start(unknown, None, false).unwrap();
        let view = switcher.view(1000, 670).unwrap();
        let visible = &view.items;
        assert_eq!(visible.len(), 4);
        assert!(visible[2].icon.is_none());
        assert!(visible[3].icon.is_none());
    }

    #[test]
    fn release_capture_geometry_matches_seven_icons_at_inferred_retina_scale() {
        let list = (0..7)
            .map(|i| candidate(i, Identity::Window(i), "App"))
            .collect();
        let switcher = Switcher::start(list, Some(&0), false).unwrap();
        let view = switcher.view(1280, 720).unwrap();
        assert_eq!(
            view.bounds,
            Rect {
                x: 150,
                y: 273,
                width: 980,
                height: 174
            }
        );
        let first = &view.items[0];
        assert_eq!((first.art.x, first.art.y, first.art.width), (186, 308, 104));
        assert_eq!(view.items[1].art.x - first.art.x, 134);
        assert_eq!(view.items[1].selection.width, 120);
        assert_eq!(view.hit((372., 360.)), Some(1));
        assert_eq!(view.hit((150., 273.)), None);
    }

    #[test]
    fn compact_pages_all_apps_remain_selectable_and_hit_geometry_is_shared() {
        let candidates = (0..32)
            .map(|i| candidate(i, Identity::Window(i), "Window"))
            .collect();
        let mut switcher = Switcher::start(candidates, Some(&0), false).unwrap();
        for i in 1..=32 {
            let view = switcher.view(390, 260).unwrap();
            assert!(view.bounds.x >= 0 && view.bounds.x + view.bounds.width as i32 <= 390);
            let selected = i % 32;
            assert_eq!(switcher.selected(), Some(&selected));
            let item = view
                .items
                .iter()
                .find(|item| item.index == selected as usize)
                .unwrap();
            let center = (
                f64::from(item.art.x) + f64::from(item.art.width) / 2.,
                f64::from(item.art.y) + f64::from(item.art.height) / 2.,
            );
            assert_eq!(view.hit(center), Some(selected as usize));
            assert!(switcher.select_at(center, 390, 260));
            switcher.cycle(false);
        }
    }

    #[test]
    fn both_themes_and_scales_keep_actual_icon_pixels_and_local_alpha() {
        let mut candidates = sample();
        candidates[1].icon = NotificationIcon::from_rgba8(1, 1, &[230, 20, 100, 255]);
        let switcher = Switcher::start(candidates, Some(&1), false).unwrap();
        let view = switcher.view(1000, 670).unwrap();
        let fonts = Fonts::load().unwrap();
        for dark in [false, true] {
            for scale in [1, 2] {
                let p = raster(&view, scale, dark, &fonts, true).unwrap();
                assert_eq!(p.width(), view.bounds.width * scale);
                assert_eq!(p.height(), view.bounds.height * scale);
                assert_eq!(p.pixel(0, 0).unwrap().alpha(), 0);
                let icon = &view.items[1].art;
                let x = ((icon.x - view.bounds.x) as u32 + icon.width / 2) * scale;
                let y = ((icon.y - view.bounds.y) as u32 + icon.height / 2) * scale;
                let c = p.pixel(x, y).unwrap();
                assert_eq!(
                    [c.red(), c.green(), c.blue(), c.alpha()],
                    [230, 20, 100, 255]
                );
                let background = p.pixel(p.width() / 2, 4 * scale).unwrap();
                assert_eq!(background.alpha(), if dark { 140 } else { 61 });
            }
        }
    }
}
