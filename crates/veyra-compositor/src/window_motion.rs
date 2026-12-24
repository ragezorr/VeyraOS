//! Native window composition, cached server titlebars and V41 CSD transitions.
use crate::state::{
    ExternalDecoration, State, Tile, WindowTransition, WindowTransitionKind as Kind,
};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                Element, Kind as ElementKind, render_elements,
                surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
                texture::{TextureBuffer, TextureRenderElement},
                utils::{Relocate, RelocateRenderElement, RescaleRenderElement},
            },
            gles::{GlesRenderer, GlesTexture},
        },
    },
    desktop::{PopupManager, Window},
    utils::{Logical, Physical, Point, Rectangle, Scale, Transform},
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use veyra_shell::{App, Layout, Rect};

pub(crate) type WindowElement =
    RelocateRenderElement<RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>>;
type HeaderElement = RelocateRenderElement<RescaleRenderElement<TextureRenderElement<GlesTexture>>>;

render_elements! {
    pub(crate) SceneElement<=GlesRenderer>;
    Client=WindowElement,
    Header=HeaderElement,
}

const HEADER_TEXTURE_LIMIT: usize = 24;
const HEADER_GPU_BUDGET: usize = 24 * 1024 * 1024;
const MAX_HEADER_WIDTH: u32 = 4096;

#[derive(PartialEq, Eq)]
struct HeaderKey {
    width: u32,
    scale: u32,
    dark: bool,
    active: bool,
    maximized: bool,
    minimize: bool,
    hover: Option<veyra_ui::ChromeHit>,
    title: String,
}

impl HeaderKey {
    fn projection(decoration: &ExternalDecoration, scale: f64, dark: bool) -> Option<Self> {
        let width = u32::try_from(decoration.bounds.size.w)
            .ok()?
            .min(MAX_HEADER_WIDTH);
        if width == 0 || decoration.bounds.size.h != veyra_ui::EXTERNAL_HEADER_HEIGHT as i32 {
            return None;
        }
        Some(Self {
            width,
            scale: (scale.ceil() as u32).clamp(1, 2),
            dark,
            active: decoration.active,
            maximized: decoration.maximized,
            minimize: decoration.minimize_enabled,
            // The shared painter reveals the glyph group, not an individual
            // light. Moving between buttons or dragging the bar cannot make
            // otherwise identical art consume another GPU upload.
            hover: match decoration.pressed.or(decoration.hover) {
                Some(veyra_ui::ChromeHit::Close | veyra_ui::ChromeHit::Maximize) => {
                    Some(veyra_ui::ChromeHit::Close)
                }
                Some(veyra_ui::ChromeHit::Minimize) if decoration.minimize_enabled => {
                    Some(veyra_ui::ChromeHit::Close)
                }
                _ => None,
            },
            title: decoration.title.clone(),
        })
    }

    fn bytes(&self) -> usize {
        self.width as usize
            * veyra_ui::EXTERNAL_HEADER_HEIGHT as usize
            * (self.scale * self.scale) as usize
            * 4
    }
}

struct HeaderTexture {
    window: Window,
    key: HeaderKey,
    buffer: TextureBuffer<GlesTexture>,
}

pub(crate) struct ExternalHeaders {
    textures: VecDeque<HeaderTexture>,
    fonts: Option<veyra_ui::Fonts>,
    bytes: usize,
    failed: bool,
    trace: bool,
}

impl ExternalHeaders {
    pub fn new() -> Self {
        Self {
            textures: VecDeque::new(),
            fonts: None,
            bytes: 0,
            failed: false,
            trace: std::env::var("VEYRA_EXTERNAL_CHROME_TRACE").as_deref() == Ok("1"),
        }
    }

    pub fn prune(&mut self, tiles: &[Tile]) {
        if self.textures.is_empty() {
            return;
        }
        self.textures.retain(|entry| {
            tiles
                .iter()
                .any(|tile| tile.mapped && tile.ssd_negotiated() && tile.window == entry.window)
        });
        self.bytes = self.textures.iter().map(|entry| entry.key.bytes()).sum();
    }

    fn remove(&mut self, index: usize) -> Option<HeaderTexture> {
        let old = self.textures.remove(index)?;
        self.bytes -= old.key.bytes();
        Some(old)
    }

    pub fn element(
        &mut self,
        renderer: &mut GlesRenderer,
        window: &Window,
        decoration: &ExternalDecoration,
        scale: f64,
        dark: bool,
    ) -> Option<TextureRenderElement<GlesTexture>> {
        let key = HeaderKey::projection(decoration, scale, dark)?;
        if let Some(index) = self
            .textures
            .iter()
            .position(|entry| entry.window == *window)
        {
            if self.textures[index].key == key {
                // Window movement only changes the per-frame quad. The uploaded art stays cached.
                let hit = self.textures.remove(index)?;
                let element = Self::quad(&hit.buffer, decoration, scale);
                self.textures.push_front(hit);
                return Some(element);
            }
            self.remove(index);
        }
        if self.failed {
            return None;
        }
        if self.fonts.is_none() {
            self.fonts = veyra_ui::Fonts::load().ok();
            if self.fonts.is_none() {
                self.failed = true;
                eprintln!("External window titlebar fonts unavailable");
                return None;
            }
        }
        let layout = veyra_ui::ExternalHeaderLayout::new(key.width).with_controls(
            veyra_ui::ExternalHeaderControls {
                close: true,
                minimize: key.minimize,
                maximize: true,
            },
        );
        let raster = veyra_ui::render_external_titlebar(
            layout,
            key.scale,
            self.fonts.as_ref()?,
            veyra_ui::ExternalHeaderState {
                title: &key.title,
                dark: key.dark,
                active: key.active,
                hover: key.hover,
                maximized: key.maximized,
            },
        )?;
        while self.textures.len() >= HEADER_TEXTURE_LIMIT
            || self.bytes + key.bytes() > HEADER_GPU_BUDGET
        {
            self.remove(self.textures.len().checked_sub(1)?)?;
        }
        let buffer = match TextureBuffer::from_memory(
            renderer,
            raster.data(),
            Fourcc::Abgr8888,
            (raster.width() as i32, raster.height() as i32),
            false,
            key.scale as i32,
            Transform::Normal,
            None,
        ) {
            Ok(buffer) => buffer,
            Err(_) => {
                self.failed = true;
                eprintln!("External window titlebar texture unavailable");
                return None;
            }
        };
        self.bytes += key.bytes();
        if self.trace {
            // Never trace window titles or other client content.
            eprintln!(
                "external chrome upload width={} scale={} active={} dark={}",
                key.width, key.scale, key.active, key.dark
            );
        }
        let element = Self::quad(&buffer, decoration, scale);
        self.textures.push_front(HeaderTexture {
            window: window.clone(),
            key,
            buffer,
        });
        Some(element)
    }

    fn quad(
        buffer: &TextureBuffer<GlesTexture>,
        decoration: &ExternalDecoration,
        scale: f64,
    ) -> TextureRenderElement<GlesTexture> {
        TextureRenderElement::from_texture_buffer(
            decoration
                .bounds
                .loc
                .to_physical_precise_round::<f64, i32>(scale)
                .to_f64(),
            buffer,
            None,
            None,
            None,
            ElementKind::Unspecified,
        )
    }
}

/// Smithay renders top-first (opaque coverage first, reverse order for draw).
/// Additional chrome belongs to one tile, not to the shell's top layer.
/// Reproduce its popup/body separation for SSD only so that a client popup
/// above its own titlebar keeps its normal xdg positioning and occlusion.
pub(crate) fn external_tile(
    renderer: &mut GlesRenderer,
    tile: &Tile,
    scale: f64,
    header: TextureRenderElement<GlesTexture>,
    elements: &mut Vec<SceneElement>,
) {
    let Some(top) = tile.window.toplevel() else {
        return;
    };
    let surface = top.wl_surface();
    let location = tile.pos.to_physical_precise_round(scale);
    for (popup, popup_offset) in PopupManager::popups_for_surface(surface) {
        let offset = (tile.window.geometry().loc + popup_offset - popup.geometry().loc)
            .to_physical_precise_round(scale);
        elements.extend(
            render_elements_from_surface_tree::<
                GlesRenderer,
                WaylandSurfaceRenderElement<GlesRenderer>,
            >(
                renderer,
                popup.wl_surface(),
                location + offset,
                scale,
                1.,
                ElementKind::Unspecified,
            )
            .into_iter()
            .map(ordinary)
            .map(SceneElement::from),
        );
    }
    elements.push(identity_transform(header).into());
    elements.extend(render_elements_from_surface_tree::<GlesRenderer,WaylandSurfaceRenderElement<GlesRenderer>>(
        renderer,surface,location,scale,1.,ElementKind::Unspecified,
    ).into_iter().map(ordinary).map(SceneElement::from));
}

const LIMIT: usize = 8;
const MINI_ALPHA: f32 = 0.42;

fn label(kind: Kind) -> &'static str {
    match kind {
        Kind::FirstMap => "first-map",
        Kind::Minimize => "minimize",
        Kind::Restore => "restore",
        Kind::Resize => "resize",
    }
}

fn span(kind: Kind) -> Duration {
    match kind {
        Kind::FirstMap => Duration::from_micros(133_333),
        Kind::Minimize => Duration::from_millis(236),
        Kind::Restore | Kind::Resize => Duration::from_millis(211),
    }
}

/// Invert CSS cubic-bezier(.26,.76,.24,1)'s x(t) using a bounded search.
fn ease(x: f64) -> f64 {
    if x <= 0. || x >= 1. {
        return x.clamp(0., 1.);
    }
    let bezier = |t: f64, a: f64, b: f64| {
        let u = 1. - t;
        3. * u * u * t * a + 3. * u * t * t * b + t * t * t
    };
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..13 {
        let t = (lo + hi) / 2.;
        if bezier(t, 0.26, 0.24) < x {
            lo = t;
        } else {
            hi = t;
        }
    }
    bezier((lo + hi) / 2., 0.76, 1.)
}

#[derive(Clone, Copy)]
pub(crate) struct Visual {
    rect: Rectangle<f64, Logical>,
    pub alpha: f32,
}

impl Visual {
    pub fn normal(rect: Rectangle<i32, Logical>) -> Self {
        Self {
            rect: rect.to_f64(),
            alpha: 1.,
        }
    }

    /// Damage and input rejection must cover the whole painted rectangle,
    /// including a partly covered logical pixel on either edge.
    pub fn logical_cover(self) -> Rectangle<i32, Logical> {
        self.rect.to_i32_up()
    }

    /// Match the GPU draw quad. Round once, on the output pixel grid rather
    /// than the logical desktop grid; a 2× window can now move one pixel.
    fn pixel_bounds(self, output_scale: f64) -> Rectangle<i32, Physical> {
        self.rect.to_physical_precise_round(output_scale)
    }

    fn interpolate(self, to: Self, progress: f64) -> Self {
        let a = self.rect;
        let b = to.rect;
        let blend = |u: f64, v: f64| u + (v - u) * progress;
        Self {
            rect: Rectangle::new(
                (blend(a.loc.x, b.loc.x), blend(a.loc.y, b.loc.y)).into(),
                (blend(a.size.w, b.size.w), blend(a.size.h, b.size.h)).into(),
            ),
            alpha: self.alpha + (to.alpha - self.alpha) * progress as f32,
        }
    }
}

type DockPose = (
    [f32; App::COUNT],
    [f32; veyra_shell::MAX_EXTERNAL_DOCK_SLOTS],
);

struct Motion {
    window: Window,
    kind: Kind,
    start: Instant,
    from: Visual,
    to: Visual,
    app: Option<App>,
    presented: Option<Visual>,
    qa_quarters: bool,
}

// Previously recorded widths attributed to the 1280x720/30fps Dec 16 Finder
// capture, 46.733..46.867s. The source video is not in this checkout.
// Width 931→943→947→949→951; both centers stay constant. This samples the
// visible tail, not Apple's hidden timesteps. No inferred opacity animation.
fn first_map_visual(to: Visual, phase: f64) -> Visual {
    let samples = [931., 943., 947., 949., 951.];
    let t = phase.clamp(0., 1.) * 4.;
    let i = (t.floor() as usize).min(3);
    let scale = (samples[i] + (samples[i + 1] - samples[i]) * (t - i as f64)) / 951.;
    let a = to.rect;
    let w = a.size.w * scale;
    let h = a.size.h * scale;
    Visual {
        rect: Rectangle::new(
            (
                a.loc.x + (a.size.w - w) * 0.5,
                a.loc.y + (a.size.h - h) * 0.5,
            )
                .into(),
            (w, h).into(),
        ),
        alpha: 1.,
    }
}

fn motion_phase(kind: Kind, start: Instant, presented: bool, now: Instant) -> f64 {
    // A cold client can map while the compositor waits for the next frame.
    // Never spend the short reveal budget before its first visible submission.
    if kind == Kind::FirstMap && !presented {
        return 0.;
    }
    now.saturating_duration_since(start).as_secs_f64() / span(kind).as_secs_f64()
}

impl Motion {
    fn phase(&self, now: Instant) -> f64 {
        motion_phase(self.kind, self.start, self.presented.is_some(), now)
    }

    fn sample(&self, now: Instant, layout: Layout, factors: DockPose) -> Visual {
        let phase = self.phase(now);
        // Debug capture only. Hold each exact timing sample long enough to
        // compare true transient pixels across independent renderer processes.
        if self.kind == Kind::FirstMap {
            return first_map_visual(self.to, phase);
        }
        let t = ease(if self.qa_quarters {
            (phase * 4.).floor() / 4.
        } else {
            phase
        });
        let target = if matches!(self.kind, Kind::Minimize) {
            self.app
                .and_then(|app| layout.thumbnail_with_external(app, factors.0, factors.1))
                .map_or(self.to.rect, |r| shell_rect(r).to_f64())
        } else {
            self.to.rect
        };
        self.from.interpolate(
            Visual {
                rect: target,
                ..self.to
            },
            t,
        )
    }
}

pub(crate) fn shell_rect(r: Rect) -> Rectangle<i32, Logical> {
    Rectangle::new((r.x, r.y).into(), (r.width as i32, r.height as i32).into())
}

pub(crate) struct Motions {
    active: Vec<Motion>,
    reduced: bool,
    trace: bool,
    qa_quarters: bool,
}

impl Motions {
    pub fn new() -> Self {
        Self {
            active: Vec::new(),
            qa_quarters: cfg!(debug_assertions)
                && std::env::var("VEYRA_TEST_WINDOW_POSE_STEPS").as_deref() == Ok("4")
                && std::env::var("VEYRA_TEST_XVFB").as_deref() == Ok("1")
                && std::env::var("DISPLAY").is_ok_and(|d| d.starts_with(':'))
                && std::env::var_os("WAYLAND_DISPLAY").is_none()
                && std::env::var_os("WAYLAND_SOCKET").is_none()
                && std::env::var_os("XAUTHORITY")
                    .map(std::path::PathBuf::from)
                    .is_some_and(|p| {
                        p.is_file()
                            && p.parent()
                                .and_then(std::path::Path::file_name)
                                .and_then(|s| s.to_str())
                                .is_some_and(|s| s.starts_with("xvfb-run."))
                    }),
            reduced: std::env::var("VEYRA_REDUCE_MOTION").as_deref() == Ok("1"),
            trace: std::env::var("VEYRA_WINDOW_MOTION_TRACE").as_deref() == Ok("1"),
        }
    }

    pub fn trace(&self) -> bool {
        self.trace
    }

    pub fn running(&self) -> bool {
        !self.active.is_empty()
    }

    pub fn clear(&mut self) {
        self.active.clear();
    }

    pub fn start(
        &mut self,
        transition: WindowTransition,
        app: Option<App>,
        now: Instant,
        layout: Layout,
        factors: DockPose,
    ) {
        if self.reduced
            || transition.from.size.is_empty()
            || transition.to.size.is_empty()
            || (transition.from == transition.to && transition.kind != Kind::FirstMap)
        {
            return;
        }
        let kind = transition.kind;
        let mut from = Visual {
            rect: transition.from.to_f64(),
            alpha: 1.,
        };
        let mut to = Visual {
            rect: transition.to.to_f64(),
            alpha: 1.,
        };
        match kind {
            Kind::Minimize => to.alpha = MINI_ALPHA,
            Kind::Restore => from.alpha = MINI_ALPHA,
            Kind::Resize | Kind::FirstMap => {}
        }
        if let Some(i) = self
            .active
            .iter()
            .position(|m| m.window == transition.window)
        {
            // Preserve the last actually presented transform if a request
            // reverses immediately. New surfaces remain client-owned.
            let old = self.active.swap_remove(i);
            from = old
                .presented
                .unwrap_or_else(|| old.sample(now, layout, factors));
        } else if self.active.len() >= LIMIT {
            self.active.remove(0);
        }
        self.active.push(Motion {
            window: transition.window,
            kind,
            start: now,
            from,
            to,
            app,
            presented: None,
            qa_quarters: self.qa_quarters,
        });
    }

    pub fn settle(&mut self, tiles: &[Tile], now: Instant) {
        let trace = self.trace;
        self.active.retain(|m| {
            let present = tiles.iter().any(|tile| {
                tile.window == m.window
                    && tile.mapped
                    && !tile.dock_hidden()
                    && (if m.kind == Kind::FirstMap {
                        tile.opening_rect().is_some_and(|r| r.to_f64() == m.to.rect)
                    } else {
                        !tile.ssd_negotiated()
                    })
            });
            let running = present && m.phase(now) < 1.;
            if trace && !running {
                eprintln!("window motion settled kind={}", label(m.kind));
            }
            running
        });
    }

    pub fn frame(
        &self,
        window: &Window,
        now: Instant,
        layout: Layout,
        factors: DockPose,
    ) -> Option<(Kind, Visual)> {
        let m = self.active.iter().find(|m| m.window == *window)?;
        Some((m.kind, m.sample(now, layout, factors)))
    }

    pub fn presented(&mut self, now: Instant, layout: Layout, factors: DockPose) {
        for m in &mut self.active {
            let presented = m.sample(now, layout, factors);
            if m.kind == Kind::FirstMap && m.presented.is_none() {
                // `now` is the frame's sampling time, before raster and submit.
                // Obtain the actual post-submit clock only once for the reveal.
                m.start = Instant::now().max(now);
            }
            m.presented = Some(presented);
        }
    }

    pub fn input_blocks(
        &self,
        now: Instant,
        layout: Layout,
        factors: DockPose,
    ) -> Vec<Rectangle<i32, Logical>> {
        let mut rects = Vec::with_capacity(self.active.len() * 2);
        for m in &self.active {
            // Keep the ghost and actual layout non-interactive until
            // they agree. State gives real Dock controls priority.
            rects.push(m.sample(now, layout, factors).logical_cover());
            if !matches!(m.kind, Kind::Minimize) {
                rects.push(m.to.logical_cover());
            }
        }
        rects
    }

    pub fn report(&self, kind: Kind, visual: Visual, scale: f64) {
        if self.trace {
            let r = visual.rect.to_i32_round::<i32>();
            let pixels = visual.pixel_bounds(scale);
            eprintln!(
                "window motion frame kind={} x={} y={} w={} h={} alpha={:.3} physical={},{},{}x{}",
                label(kind),
                r.loc.x,
                r.loc.y,
                r.size.w,
                r.size.h,
                visual.alpha,
                pixels.loc.x,
                pixels.loc.y,
                pixels.size.w,
                pixels.size.h
            );
        }
    }
}

fn identity_transform<E: Element>(element: E) -> RelocateRenderElement<RescaleRenderElement<E>> {
    RelocateRenderElement::from_element(
        RescaleRenderElement::from_element(element, (0, 0).into(), 1.),
        (0, 0),
        Relocate::Relative,
    )
}

pub(crate) fn ordinary(element: WaylandSurfaceRenderElement<GlesRenderer>) -> WindowElement {
    identity_transform(element)
}

/// One affine from the full SSD union, applied to both the client tree and
/// compositor-owned header. Never stretch the body independently of its titlebar.
/// The original texture caches are retained, so no readback or new raster per pose.
pub(crate) fn transformed_external_tile(
    renderer: &mut GlesRenderer,
    tile: &Tile,
    output_scale: f64,
    header: TextureRenderElement<GlesTexture>,
    visual: Visual,
    elements: &mut Vec<SceneElement>,
) -> bool {
    let Some(source) = tile.opening_rect() else {
        external_tile(renderer, tile, output_scale, header, elements);
        return false;
    };
    let Some(top) = tile.window.toplevel() else {
        return false;
    };
    let source = source.to_physical_precise_round(output_scale);
    let target = visual.pixel_bounds(output_scale);
    if source.size.is_empty() || target.size.is_empty() {
        external_tile(renderer, tile, output_scale, header, elements);
        return false;
    }
    let scale = Scale::from((
        f64::from(target.size.w) / f64::from(source.size.w),
        f64::from(target.size.h) / f64::from(source.size.h),
    ));
    let relocate = target.loc - source.loc;
    let header = RelocateRenderElement::from_element(
        RescaleRenderElement::from_element(header, source.loc, scale),
        relocate,
        Relocate::Relative,
    );
    elements.push(header.into());
    elements.extend(render_elements_from_surface_tree::<GlesRenderer, WaylandSurfaceRenderElement<GlesRenderer>>(
        renderer, top.wl_surface(), tile.pos.to_physical_precise_round(output_scale),
        output_scale, visual.alpha, ElementKind::Unspecified,
    ).into_iter().map(|e| {
        RelocateRenderElement::from_element(
            RescaleRenderElement::from_element(e, source.loc, scale), relocate, Relocate::Relative,
        )
    }).map(SceneElement::from));
    true
}

/// Scale only the real parent surface tree. No screen readback or offscreen
/// image persists between frames; desktop-owned popups are not thumbnails.
pub(crate) fn transformed(
    renderer: &mut GlesRenderer,
    window: &Window,
    pos: Point<i32, Logical>,
    output_scale: f64,
    visual: Visual,
) -> Vec<WindowElement> {
    let Some(toplevel) = window.toplevel() else {
        return Vec::new();
    };
    let source = window.bbox();
    if source.size.is_empty() || visual.rect.size.is_empty() {
        return Vec::new();
    }
    let source_pos = (source.loc + pos).to_physical_precise_round(output_scale);
    let target = visual.pixel_bounds(output_scale);
    let source_pixels = source
        .size
        .to_physical_precise_round::<f64, i32>(output_scale);
    if source_pixels.is_empty() || target.size.is_empty() {
        return Vec::new();
    }
    let scale = Scale::from((
        f64::from(target.size.w) / f64::from(source_pixels.w),
        f64::from(target.size.h) / f64::from(source_pixels.h),
    ));
    render_elements_from_surface_tree::<GlesRenderer, WaylandSurfaceRenderElement<GlesRenderer>>(
        renderer,
        toplevel.wl_surface(),
        pos.to_physical_precise_round(output_scale),
        output_scale,
        visual.alpha,
        ElementKind::Unspecified,
    )
    .into_iter()
    .map(|element| {
        RelocateRenderElement::from_element(
            RescaleRenderElement::from_element(element, source_pos, scale),
            target.loc - source_pos,
            Relocate::Relative,
        )
    })
    .collect()
}

pub(crate) fn retained_thumbnails(
    state: &State,
    layout: Layout,
    factors: DockPose,
) -> [Option<(Window, Rect)>; App::COUNT] {
    let windows = state.dock_minimized_windows();
    std::array::from_fn(|i| {
        let window = windows[i].as_ref()?.clone();
        let rect = layout.thumbnail_with_external(App::ALL[i], factors.0, factors.1)?;
        Some((window, rect))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_chrome_cache_key_matches_painted_state_not_world_position() {
        let height = veyra_ui::EXTERNAL_HEADER_HEIGHT as i32;
        let mut window = ExternalDecoration {
            bounds: Rectangle::new((30, 40).into(), (420, height).into()),
            title: "Тестовое окно".into(),
            active: true,
            maximized: false,
            minimize_enabled: true,
            hover: None,
            pressed: None,
        };
        let original = HeaderKey::projection(&window, 1., false).unwrap();
        window.bounds.loc += (199, 97).into();
        assert!(HeaderKey::projection(&window, 1., false).is_some_and(|key| key == original));
        window.hover = Some(veyra_ui::ChromeHit::Drag);
        assert!(HeaderKey::projection(&window, 1., false).is_some_and(|key| key == original));
        window.title = "Обновлённое название".into();
        let changed = HeaderKey::projection(&window, 1., false).unwrap();
        assert!(changed != original);
        window.hover = Some(veyra_ui::ChromeHit::Close);
        assert!(HeaderKey::projection(&window, 1., false).is_some_and(|key| key != changed));
        let hidpi = HeaderKey::projection(&window, 1.25, true).unwrap();
        assert_eq!(hidpi.bytes(), original.bytes() * 4);
        assert!(HeaderKey::projection(&window, 1.25, false).is_some_and(|key| key != hidpi));
        window.bounds.size.w = i32::MAX;
        let bounded = HeaderKey::projection(&window, 3., true).unwrap();
        assert_eq!(bounded.width, MAX_HEADER_WIDTH);
        assert!(bounded.bytes() < HEADER_GPU_BUDGET);
        window.bounds.size.h = height - 1;
        assert!(HeaderKey::projection(&window, 2., true).is_none());
    }

    #[test]
    fn v41_interpolation_rounds_on_the_output_pixel_grid_only() {
        // V41 interpolates its WAAPI matrix in CSS space; texel precision
        // must not be thrown away before the actual consumer scale is known.
        let from = Visual::normal(Rectangle::new((30, 34).into(), (708, 413).into()));
        let to = Visual {
            alpha: MINI_ALPHA,
            ..Visual::normal(Rectangle::new((561, 452).into(), (35, 25).into()))
        };
        let mut odd = 0;
        for ms in 0..=236 {
            let weight = ease(f64::from(ms) / 236.);
            let v = from.interpolate(to, weight);
            let exact = v.rect.to_physical(2.);
            let drawn = v.pixel_bounds(2.);
            for (actual, expected) in [
                (drawn.loc.x, exact.loc.x),
                (drawn.loc.y, exact.loc.y),
                (drawn.size.w, exact.size.w),
                (drawn.size.h, exact.size.h),
            ] {
                assert!((f64::from(actual) - expected).abs() <= 0.5);
                odd += usize::from(actual % 2 != 0);
            }
            assert_eq!(v.pixel_bounds(1.).loc.x, v.rect.loc.x.round() as i32);
            assert!(v.logical_cover().to_f64().contains_rect(v.rect));
            assert!((MINI_ALPHA - 1e-6..=1.).contains(&v.alpha));
        }
        assert!(odd > 300);
        assert_eq!(from.interpolate(to, 0.).rect, from.rect);
        assert_eq!(from.interpolate(to, 1.).rect, to.rect);
    }

    #[test]
    fn v41_scale_curve_is_bounded_and_uses_reference_durations() {
        assert_eq!(span(Kind::Minimize), Duration::from_millis(236));
        assert_eq!(span(Kind::Restore), Duration::from_millis(211));
        assert_eq!(ease(0.), 0.);
        assert_eq!(ease(1.), 1.);
        // Measured by pausing the immutable V41 WAAPI timeline in Chromium.
        // This checks the optical clock, not a rough "ease-out" lookalike.
        for (phase, alpha) in [
            (0.125, 0.780547),
            (0.25, 0.600477),
            (0.5, 0.461460),
            (0.75, 0.426810),
        ] {
            let ours = 1. - (1. - f64::from(MINI_ALPHA)) * ease(phase);
            assert!(
                (ours - alpha).abs() < 0.00015,
                "phase={phase}: {ours} vs {alpha}"
            );
        }
        let values = (0..=100)
            .map(|i| ease(f64::from(i) / 100.))
            .collect::<Vec<_>>();
        assert!(values.windows(2).all(|pair| pair[0] <= pair[1]));
    }
}

#[cfg(test)]
mod files_reveal_tests {
    use super::*;
    #[test]
    fn delayed_first_frame_does_not_skip_the_reveal() {
        let mapped = Instant::now();
        let first_draw = mapped + Duration::from_millis(400);
        assert_eq!(motion_phase(Kind::FirstMap, mapped, false, first_draw), 0.);
        assert_eq!(
            motion_phase(Kind::FirstMap, first_draw, true, first_draw),
            0.
        );
        assert_eq!(
            motion_phase(
                Kind::FirstMap,
                first_draw,
                true,
                first_draw + span(Kind::FirstMap)
            ),
            1.
        );
        // Other animation clocks retain their original behavior.
        assert!(motion_phase(Kind::Restore, mapped, false, first_draw) > 1.);
    }

    #[test]
    fn observed_first_window_tail_uses_constant_center_and_no_fade() {
        let dest = Visual::normal(Rectangle::new((194, 132).into(), (951, 545).into()));
        for (i, w) in [931., 943., 947., 949., 951.].into_iter().enumerate() {
            let v = first_map_visual(dest, i as f64 / 4.);
            assert!((v.rect.size.w - w).abs() < 0.0001);
            assert!((v.rect.loc.x + v.rect.size.w * 0.5 - 669.5).abs() < 0.0001);
            assert!((v.rect.loc.y + v.rect.size.h * 0.5 - 404.5).abs() < 0.0001);
            assert_eq!(v.alpha, 1.);
        }
        assert_eq!(first_map_visual(dest, 2.).rect, dest.rect);
    }
}
