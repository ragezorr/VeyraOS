use crate::{
    dock_glass::DockGlass,
    dock_motion::Presentation,
    notification_motion::MotionFrame,
    popup_glass::PopupGlass,
    state::{PresentedInputMenu, STATUS_REGION_COUNT, StatusRegions, status_popup_index, status_popup_name},
};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Frame, ImportMem, Texture,
            gles::{GlesError, GlesFrame, GlesRenderer, GlesTexture, ffi},
        },
    },
    utils::{Logical, Physical, Point, Rectangle, Size, Transform},
};
use std::{borrow::Cow, error::Error, io, sync::Arc};
use veyra_shell::{
    APP_MENU_KINDS, App, AppMenuKind, AppMenuPaint, BarBattery, BarState, BatteryPopupData,
    ControlChromeCache, ControlGlassTile, ControlPopupData, DockMenuView, FileMenuAvailability,
    InputMenuAction, InputMenuView, Layer, Layout, Rect, Status, StatusPopup, WifiPopupData, WifiStatus,
};

/// The normal nested projection maps top-left desktop coordinates to bottom-up GL.
fn scissor_box(output: Size<i32, Physical>, r: Rectangle<i32, Physical>) -> Option<[i32; 4]> {
    if output.is_empty() || r.is_empty() || !Rectangle::from_size(output).contains_rect(r) {
        return None;
    }
    Some([r.loc.x, output.h - r.loc.y - r.size.h, r.size.w, r.size.h])
}

struct RestoreScissor<'a, 'frame, 'buffer> {
    frame: &'a mut GlesFrame<'frame, 'buffer>,
    previous: [i32; 4],
}
impl Drop for RestoreScissor<'_, '_, '_> {
    fn drop(&mut self) {
        let [x, y, w, h] = self.previous;
        let _ = self
            .frame
            .with_context(|gl| unsafe { gl.Scissor(x, y, w, h) });
    }
}

/// Preserve the canonical full-quad rasterization (including its interpolation
/// and blend order), but reject framebuffer writes outside the fresh damage.
/// Passing smaller quads instead can round filtered wallpaper differently.
/// No persistent GL state or CPU framebuffer readback. Ok(None) guarantees
/// paint was not called: caller can replay the ordinary unmodified full frame.
pub(crate) fn with_damage_scissor<'frame, 'buffer, T>(
    frame: &mut GlesFrame<'frame, 'buffer>,
    output: Size<i32, Physical>,
    damage: Rectangle<i32, Physical>,
    paint: impl FnOnce(&mut GlesFrame<'frame, 'buffer>) -> Result<T, GlesError>,
) -> Result<Option<T>, GlesError> {
    let Some(requested) = scissor_box(output, damage) else {
        return Ok(None);
    };
    if frame.transformation() != Transform::Flipped180 {
        return Ok(None);
    }
    // Pin to the Smithay 0.7 nested GLES pass contract: it begins with an
    // enabled, output-sized scissor and does not alter it between draws.
    let prior = frame.with_context(|gl| unsafe {
        let mut prior = [0; 4];
        gl.GetIntegerv(ffi::SCISSOR_BOX, prior.as_mut_ptr());
        (gl.IsEnabled(ffi::SCISSOR_TEST) != 0 && prior == [0, 0, output.w, output.h])
            .then_some(prior)
    })?;
    let Some(previous) = prior else {
        return Ok(None);
    };
    let guard = RestoreScissor { frame, previous };
    let accepted = guard.frame.with_context(|gl| unsafe {
        let [x, y, w, h] = requested;
        gl.Scissor(x, y, w, h);
        let mut actual = [0; 4];
        gl.GetIntegerv(ffi::SCISSOR_BOX, actual.as_mut_ptr());
        actual == requested
    })?;
    if !accepted {
        return Ok(None);
    }
    paint(guard.frame).map(Some)
}

// Scope the fitted dual-theme GPU material by actual desktop geometry,
// not theme or arbitrary status-layer size.
fn native_control_geometry(kind: StatusPopup, bounds: Rect) -> bool {
    kind == StatusPopup::Control && bounds.width == 293 && bounds.height == 444
}

pub(crate) enum PopupData<'a> {
    Battery(BatteryPopupData),
    Wifi(WifiPopupData<'a>),
    Control(ControlPopupData, Option<&'a str>),
    Spotlight(Cow<'a, veyra_shell::SpotlightView>),
    InputSource(&'a InputMenuView),
    Notifications(NotificationView, NotificationClock),
    NotificationBanner(bool),
    LiveNotifications(&'a LiveNotificationCenter, NotificationClock),
    LiveNotificationBanner(bool, &'a LiveNotification),
    AppMenu(
        AppMenuKind,
        Option<usize>,
        Option<FileMenuAvailability>,
        bool,
    ),
}

impl PopupData<'_> {
    fn kind(&self) -> StatusPopup {
        match self {
            Self::Battery(_) => StatusPopup::Battery,
            Self::Wifi(_) => StatusPopup::Wifi,
            Self::Control(..) => StatusPopup::Control,
            Self::Spotlight(_) => StatusPopup::Spotlight,
            Self::InputSource(_) => StatusPopup::InputSource,
            Self::Notifications(..) | Self::LiveNotifications(..) => StatusPopup::Notifications,
            Self::NotificationBanner(_) | Self::LiveNotificationBanner(..) => {
                StatusPopup::NotificationBanner
            }
            Self::AppMenu(kind, ..) => StatusPopup::AppMenu(*kind),
        }
    }
}

enum CachedPopupData {
    Battery(BatteryPopupData),
    Wifi(WifiStatus, Option<String>),
    Control(ControlPopupData, Option<String>),
    Spotlight(veyra_shell::SpotlightView),
    InputSource(InputMenuView),
    Notifications(NotificationView, NotificationClock),
    NotificationBanner(bool),
    LiveNotifications(LiveNotificationCenter, NotificationClock),
    LiveNotificationBanner(bool, LiveNotification),
    AppMenu(
        AppMenuKind,
        Option<usize>,
        Option<FileMenuAvailability>,
        bool,
    ),
}

impl CachedPopupData {
    fn matches(&self, data: &PopupData<'_>) -> bool {
        match (self, data) {
            (Self::Battery(a), PopupData::Battery(b)) => a == b,
            (Self::Control(a, name), PopupData::Control(b, label)) => {
                a == b && name.as_deref() == *label
            }
            (Self::Spotlight(a), PopupData::Spotlight(b)) => a == b.as_ref(),
            (Self::InputSource(a), PopupData::InputSource(b)) => a == *b,
            (Self::Notifications(a, c), PopupData::Notifications(b, d)) => a == b && c == d,
            (Self::NotificationBanner(a), PopupData::NotificationBanner(b)) => a == b,
            (Self::LiveNotifications(a, c), PopupData::LiveNotifications(b, d)) => {
                a == *b && c == d
            }
            (Self::LiveNotificationBanner(a, c), PopupData::LiveNotificationBanner(b, d)) => {
                a == b && c == *d
            }
            (Self::AppMenu(k, a, i, m), PopupData::AppMenu(l, b, j, n)) => {
                k == l && a == b && i == j && m == n
            }
            (Self::Wifi(status, network), PopupData::Wifi(b)) => {
                *status == b.status && network.as_deref() == b.network
            }
            _ => false,
        }
    }
}

struct StatusLayer {
    scene: SceneKey,
    bounds: Rect,
    kind: StatusPopup,
    data: CachedPopupData,
    adaptive_app_menu_rim: bool,
    tiles: Vec<ControlGlassTile>,
    spotlight_patches: Vec<SpotlightPatch>,
    notification_patches: Vec<NotificationPatch>,
    layer: UploadedLayer,
}
use veyra_shell::{
    LiveNotification, LiveNotificationCenter, NotificationClock, NotificationPatch,
    NotificationView, SpotlightPatch,
};
use veyra_ui::{Fonts, Pixmap, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SceneKey {
    logical: Size<i32, Logical>,
    raster_scale: u32,
    dark: bool,
}

#[derive(Clone)]
struct UploadedLayer {
    texture: GlesTexture,
    pos: Point<i32, Logical>,
    logical: Size<i32, Logical>,
}

impl UploadedLayer {
    fn upload(
        renderer: &mut GlesRenderer,
        image: &Pixmap,
        pos: Point<i32, Logical>,
        scale: u32,
    ) -> Result<Self, GlesError> {
        // tiny-skia supplies premultiplied RGBA bytes. GLES' Abgr8888 import
        // maps directly to GL_RGBA; the frame uses premultiplied blending.
        let size = (image.width() as i32, image.height() as i32).into();
        let texture = renderer.import_memory(image.data(), Fourcc::Abgr8888, size, false)?;
        Ok(Self {
            texture,
            pos,
            logical: (
                image.width() as i32 / scale as i32,
                image.height() as i32 / scale as i32,
            )
                .into(),
        })
    }

    fn overlay(renderer: &mut GlesRenderer, layer: Layer, scale: u32) -> Result<Self, GlesError> {
        Self::upload(renderer, &layer.pixmap, (layer.x, layer.y).into(), scale)
    }

    fn overlay_reused(
        renderer: &mut GlesRenderer,
        layer: Layer,
        scale: u32,
        previous: Option<Self>,
    ) -> Result<Self, GlesError> {
        let canvas: Size<i32, smithay::utils::Buffer> =
            (layer.pixmap.width() as i32, layer.pixmap.height() as i32).into();
        if let Some(mut previous) = previous.filter(|layer| layer.texture.size() == canvas) {
            renderer.update_memory(
                &previous.texture,
                layer.pixmap.data(),
                Rectangle::from_size(canvas),
            )?;
            previous.pos = (layer.x, layer.y).into();
            previous.logical = (canvas.w / scale as i32, canvas.h / scale as i32).into();
            return Ok(previous);
        }
        Self::overlay(renderer, layer, scale)
    }

    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        output_scale: f64,
        full_cover: Option<Size<i32, Physical>>,
    ) -> Result<(), GlesError> {
        self.draw_shifted(frame, output_scale, full_cover, 0)
    }

    fn draw_shifted(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        output_scale: f64,
        full_cover: Option<Size<i32, Physical>>,
        offset_x: i32,
    ) -> Result<(), GlesError> {
        let pos = Point::<i32, Logical>::from((self.pos.x + offset_x, self.pos.y));
        let loc = pos.to_physical_precise_round(output_scale);
        let size =
            full_cover.unwrap_or_else(|| self.logical.to_physical_precise_round(output_scale));
        let dst = Rectangle::new(loc, size);
        let original = self.texture.size().to_f64();
        // The V41 SVG uses xMidYMid slice (centered cover), not stretch.
        let src = if full_cover.is_some() {
            let fit = (f64::from(size.w) / original.w).max(f64::from(size.h) / original.h);
            let visible = Size::<f64, smithay::utils::Buffer>::from((
                f64::from(size.w) / fit,
                f64::from(size.h) / fit,
            ));
            Rectangle::new(
                ((original.w - visible.w) / 2., (original.h - visible.h) / 2.).into(),
                visible,
            )
        } else {
            Rectangle::from_size(original)
        };
        Frame::render_texture_from_to(
            frame,
            &self.texture,
            src,
            dst,
            &[Rectangle::from_size(dst.size)],
            &[],
            Transform::Normal,
            1.0,
        )
    }
}

#[derive(Clone, PartialEq, Eq)]
struct DockKey {
    raster_scale: u32,
    flags: Status,
    launch: veyra_shell::DockLaunchPose,
    layout: Layout,
    motion: Presentation,
    external: Vec<veyra_shell::ExternalDockItem>,
    glass_available: bool,
}

struct DockLayers {
    key: DockKey,
    overlay: UploadedLayer,
}

struct DockContextPanel {
    body: ControlGlassTile,
    tail_x: Option<f32>,
    opaque: UploadedLayer,
    live: Option<UploadedLayer>,
}

struct DockContextLayer {
    scene: SceneKey,
    view: DockMenuView,
    downloads: Option<veyra_shell::DownloadsView>,
    raster_scale: u32,
    capture: Rect,
    primary: DockContextPanel,
    submenu: Option<DockContextPanel>,
}

fn dock_context_union(a: Rect, b: Rect) -> Option<Rect> {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let right =
        a.x.checked_add(a.width.try_into().ok()?)?
            .max(b.x.checked_add(b.width.try_into().ok()?)?);
    let bottom =
        a.y.checked_add(a.height.try_into().ok()?)?
            .max(b.y.checked_add(b.height.try_into().ok()?)?);
    Some(Rect {
        x,
        y,
        width: right.checked_sub(x)?.try_into().ok()?,
        height: bottom.checked_sub(y)?.try_into().ok()?,
    })
}

#[derive(Clone, PartialEq, Eq)]
struct BarKey {
    scene: SceneKey,
    active_app: Option<App>,
    battery: Option<BarBattery>,
    input_source: Option<veyra_ui::input_sources::Source>,
    popup_open: Option<StatusPopup>,
    date: String,
    time: String,
}

/// Identity of the non-Dock shell pixels in a certified normal desktop scene.
/// The bar key includes wallpaper theme/raster scale as well as all bar labels.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct NonDockSignature(Arc<BarKey>);

/// Independently version the uploaded artwork and the actual optical inputs.
/// Drift checks never copy icon pixels or labels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DockSceneRevision(u64, u64);

#[derive(Default)]
pub(crate) struct DesktopRender {
    fonts: Option<Fonts>,
    wallpapers: [Option<UploadedLayer>; 2],
    base: Option<(SceneKey, UploadedLayer)>,
    bar: Option<(Arc<BarKey>, UploadedLayer)>,
    slide_bar: Option<UploadedLayer>,
    slide_bar_active: bool,
    status_regions: StatusRegions,
    input_menu_regions: Option<PresentedInputMenu>,
    // Default hit geometry is immutable for a bar layout. Live popup hit boxes
    // still come from their current data and must never be substituted here.
    default_notification_bounds: Option<Rect>,
    default_banner_bounds: Option<Rect>,
    file_region_actions: Option<FileMenuAvailability>,
    status_layer: Option<StatusLayer>,
    control_chrome: ControlChromeCache,
    arrange_layer: Option<(
        SceneKey,
        veyra_shell::ArrangeMenu,
        UploadedLayer,
        UploadedLayer,
    )>,
    arrange_glass_ready: bool,
    arrange_glass_reported: bool,
    dock_context: Option<DockContextLayer>,
    dock_remove_hint: Option<(SceneKey, UploadedLayer)>,
    dock_context_glass_ready: bool,
    dock_context_glass_failed: bool,
    dock_context_glass_reported: bool,
    popup_glass: Option<PopupGlass>,
    popup_glass_failed: bool,
    popup_glass_ready: bool,
    disable_adaptive_app_menu_rim: bool,
    popup_motion: Option<MotionFrame>,
    popup_glass_reported: [bool; STATUS_REGION_COUNT],
    dock: Option<DockLayers>,
    dock_painter: Option<veyra_shell::DockOverlayPainter>,
    glass_attempted: bool,
    glass_prepared: bool,
    glass_radius: f32,
    glass: Option<DockGlass>,
    reported_glass: bool,
    dock_overlay_revision: u64,
}

impl DesktopRender {
    pub fn new() -> Self {
        Self {
            disable_adaptive_app_menu_rim: std::env::var("VEYRA_FILE_MENU_RIM_V41").as_deref()
                == Ok("1"),
            ..Self::default()
        }
    }

    #[allow(clippy::too_many_arguments)] // Native geometry, texture context and Dock content.
    pub fn update(
        &mut self,
        renderer: &mut GlesRenderer,
        output: Size<i32, Physical>,
        scale: f64,
        status: Status,
        layout: Layout,
        motion: Presentation,
        launch: veyra_shell::DockLaunchPose,
        external: Vec<veyra_shell::ExternalDockItem>,
        windows: impl Iterator<Item = Rectangle<i32, Logical>>,
    ) -> Result<(), Box<dyn Error>> {
        let logical: Size<i32, Logical> = (
            (output.w as f64 / scale).round() as i32,
            (output.h as f64 / scale).round() as i32,
        )
            .into();
        let selected = theme::load()
            .ok()
            .flatten()
            .unwrap_or(theme::ThemeChoice::Auto);
        let native_raster_scale = (scale.ceil() as u32).clamp(1, 2);
        let key = SceneKey {
            logical,
            raster_scale: if output.w <= 2048 && output.h <= 2048 {
                native_raster_scale
            } else {
                1
            },
            dark: theme::is_dark(selected),
        };
        if self.base.as_ref().is_none_or(|(old, _)| *old != key) {
            if self.fonts.is_none() {
                self.fonts = Some(Fonts::load()?);
            }
            let variant = usize::from(key.dark);
            if self.wallpapers[variant].is_none() {
                let bytes: &[u8] = if key.dark {
                    include_bytes!("../../../design/reference/v41/wallpaper-dark.png")
                } else {
                    include_bytes!("../../../design/reference/v41/wallpaper-light.png")
                };
                let image = Pixmap::decode_png(bytes)?;
                self.wallpapers[variant] =
                    Some(UploadedLayer::upload(renderer, &image, (0, 0).into(), 1)?);
            }
            let wallpaper = self.wallpapers[variant]
                .as_ref()
                .expect("V41 wallpaper loaded")
                .clone();
            self.base = Some((key, wallpaper));
            self.dock = None;
        }
        if !self.glass_attempted {
            self.glass_attempted = true;
            if std::env::var("VEYRA_DOCK_GLASS").as_deref() != Ok("off") {
                match DockGlass::new(renderer) {
                    Ok(glass) => self.glass = Some(glass),
                    Err(err) => eprintln!("Dock glass unavailable: {err}"),
                }
            }
        }
        let fonts = self.fonts.as_ref().expect("initialized fonts");
        let prepared = self
            .dock_painter
            .get_or_insert_with(|| veyra_shell::DockOverlayPainter::new(fonts))
            .prepare(layout, motion.factors(), motion.external_factors())
            .with_launch(launch)
            .with_label_alpha(motion.label_alpha);
        let bounds = prepared.tray();
        self.glass_radius = layout.dock_radius();
        let physical_dock = Rectangle::new(
            (f64::from(bounds.x) * scale, f64::from(bounds.y) * scale).into(),
            (
                f64::from(bounds.width) * scale,
                f64::from(bounds.height) * scale,
            )
                .into(),
        );
        self.glass_prepared = match &mut self.glass {
            Some(glass) => match glass.prepare(renderer, output, physical_dock, scale, windows) {
                Ok(prepared) => prepared,
                Err(err) => {
                    eprintln!("Dock glass disabled after a rendering error: {err}");
                    self.glass = None;
                    false
                }
            },
            None => false,
        };
        let dock_key = DockKey {
            // The Dock is a small bounded overlay, not a full-output scene.
            // Keep native device-pixel artwork even on a large 2× output.
            raster_scale: native_raster_scale,
            flags: status,
            launch,
            layout,
            motion,
            external,
            glass_available: self.glass_prepared,
        };
        if self.dock.as_ref().is_none_or(|dock| dock.key != dock_key) {
            let layer = prepared
                .paint(
                    dock_key.raster_scale,
                    key.dark,
                    status,
                    motion.target_label(),
                    self.glass_prepared,
                    &dock_key.external,
                )
                .ok_or_else(|| io::Error::other("desktop Dock could not be rasterized"))?;
            let mut cached = self.dock.take();
            if cached.as_ref().is_none_or(|old| old.key.raster_scale != dock_key.raster_scale)
                && std::env::var("VEYRA_DESKTOP_TRACE").as_deref() == Ok("1")
            {
                eprintln!(
                    "dock overlay raster scale={} size={}x{} output_scale={scale}",
                    dock_key.raster_scale, layer.pixmap.width(), layer.pixmap.height()
                );
            }
            let overlay = match &mut cached {
                Some(previous)
                    if previous.key.raster_scale == dock_key.raster_scale
                        && previous.overlay.texture.size()
                            == (layer.pixmap.width() as i32, layer.pixmap.height() as i32).into() =>
                {
                    renderer.update_memory(
                        &previous.overlay.texture,
                        layer.pixmap.data(),
                        Rectangle::from_size(previous.overlay.texture.size()),
                    )?;
                    previous.overlay.pos = (layer.x, layer.y).into();
                    cached.take().expect("cached Dock").overlay
                }
                _ => UploadedLayer::overlay(renderer, layer, dock_key.raster_scale)?,
            };
            self.dock_overlay_revision = self.dock_overlay_revision.saturating_add(1);
            self.dock = Some(DockLayers {
                key: dock_key,
                overlay,
            });
        }
        Ok(())
    }

    pub fn update_bar(
        &mut self,
        renderer: &mut GlesRenderer,
        state: BarState<'_>,
        popup: Option<PopupData<'_>>,
        file_actions: Option<FileMenuAvailability>,
        input_menu: Option<&InputMenuView>,
    ) -> Result<StatusRegions, Box<dyn Error>> {
        let Some((scene, _)) = &self.base else {
            self.input_menu_regions=None;
            return Ok([(None, None); STATUS_REGION_COUNT]);
        };
        let pickup = popup.as_ref().map(PopupData::kind);
        if pickup != Some(StatusPopup::Control) {
            self.control_chrome.clear();
        }
        let bar_pickup = pickup.filter(|kind| *kind != StatusPopup::NotificationBanner);
        let adaptive_app_menu_rim = matches!(pickup, Some(StatusPopup::AppMenu(_)))
            && scene.dark
            && !self.disable_adaptive_app_menu_rim
            && !self.popup_glass_failed;
        let fonts = self.fonts.as_ref().expect("initialized fonts");
        let layout = Layout::new(scene.logical.w.max(1) as u32, scene.logical.h.max(1) as u32);
        // The indicator is part of the bar key; menu height/row roster can
        // change independently of its label. Compute both from the same
        // already verified source snapshot rather than guessing coordinates.
        let input_slot=status_popup_index(StatusPopup::InputSource);
        self.status_regions[input_slot]=(
            veyra_shell::bar_input_source_bounds(&layout,scene.raster_scale,fonts,state),
            input_menu.and_then(|v|veyra_shell::input_menu_bounds(&layout,scene.raster_scale,fonts,state,v)),
        );
        let unchanged = self.bar.as_ref().is_some_and(|(key, _)| {
            key.scene == *scene
                && key.active_app == state.active_app
                && key.battery == state.battery
                && key.input_source == state.input_source
                && key.popup_open == bar_pickup
                && key.date == state.clock_date
                && key.time == state.clock_time
        });
        if !unchanged {
            let k = scene.raster_scale;
            self.default_notification_bounds =
                veyra_shell::notifications_popup_bounds(&layout, NotificationView::Default);
            self.default_banner_bounds = veyra_shell::notification_banner_bounds(&layout);
            let status = [
                (
                    veyra_shell::bar_battery_bounds(&layout, k, fonts, state),
                    veyra_shell::battery_popup_bounds(&layout, k, fonts, state),
                ),
                (
                    veyra_shell::bar_wifi_bounds(&layout, k, fonts, state),
                    veyra_shell::wifi_popup_bounds(&layout, k, fonts, state),
                ),
                (
                    veyra_shell::bar_control_bounds(&layout, k, fonts, state),
                    veyra_shell::control_popup_bounds(&layout, k, fonts, state),
                ),
                (
                    veyra_shell::bar_spotlight_bounds(&layout, k, fonts, state),
                    veyra_shell::spotlight_popup_bounds(&layout, ""),
                ),
                (
                    veyra_shell::bar_clock_bounds(&layout, k, fonts, state),
                    self.default_notification_bounds,
                ),
                (None, self.default_banner_bounds),
            ];
            self.status_regions[..status.len()].copy_from_slice(&status);
            let anchors = veyra_shell::bar_app_menu_anchors(&layout, k, fonts, state);
            for menu in APP_MENU_KINDS {
                let slot = status_popup_index(StatusPopup::AppMenu(menu));
                let anchor = anchors[veyra_shell::app_menu_slot(menu)];
                self.status_regions[slot] = (
                    anchor,
                    anchor.and_then(|a| veyra_shell::app_menu_bounds(&layout, a, menu)),
                );
            }
            let layer = veyra_shell::render_bar_with_status_popup(
                &layout,
                k,
                scene.dark,
                fonts,
                state,
                [255; 3],
                bar_pickup
                    .filter(|kind| self.status_regions[status_popup_index(*kind)].1.is_some()),
            )
            .ok_or_else(|| io::Error::other("desktop menu bar could not be rasterized"))?;
            let key = BarKey {
                scene: *scene,
                active_app: state.active_app,
                battery: state.battery,
                input_source: state.input_source,
                popup_open: bar_pickup,
                date: state.clock_date.to_owned(),
                time: state.clock_time.to_owned(),
            };
            let mut cached = self.bar.take();
            let canvas = (layer.pixmap.width() as i32, layer.pixmap.height() as i32).into();
            let overlay = match &mut cached {
                Some((_, previous))
                    if previous.texture.size() == canvas
                        && !self.slide_bar.as_ref().is_some_and(|source| {
                            source.texture.tex_id() == previous.texture.tex_id()
                        }) =>
                {
                    renderer.update_memory(
                        &previous.texture,
                        layer.pixmap.data(),
                        Rectangle::from_size(canvas),
                    )?;
                    previous.clone()
                }
                _ => UploadedLayer::overlay(renderer, layer, k)?,
            };
            self.bar = Some((Arc::new(key), overlay));
        }
        // Query edits must update hit regions without rebuilding the menu bar.
        if let Some(PopupData::Spotlight(query)) = popup.as_ref() {
            self.status_regions[status_popup_index(StatusPopup::Spotlight)].1 =
                veyra_shell::spotlight_view_bounds(&layout, query);
        }
        self.status_regions[status_popup_index(StatusPopup::Notifications)].1 = match popup.as_ref()
        {
            Some(data @ PopupData::LiveNotifications(view, _)) => self
                .status_layer
                .as_ref()
                .filter(|old| old.scene == *scene && old.data.matches(data))
                .map(|old| old.bounds)
                .or_else(|| veyra_shell::live_notifications_popup_bounds(&layout, view)),
            Some(PopupData::Notifications(view, _)) => {
                veyra_shell::notifications_popup_bounds(&layout, *view)
            }
            _ => self.default_notification_bounds,
        };
        self.status_regions[status_popup_index(StatusPopup::NotificationBanner)].1 =
            match popup.as_ref() {
                Some(PopupData::LiveNotificationBanner(hovered, item)) => {
                    veyra_shell::live_notification_banner_bounds(&layout, item, *hovered)
                }
                _ => self.default_banner_bounds,
            };
        if !unchanged || self.file_region_actions != file_actions {
            for kind in [AppMenuKind::File, AppMenuKind::Window] {
                let slot = status_popup_index(StatusPopup::AppMenu(kind));
                self.status_regions[slot].1 = self.status_regions[slot].0.and_then(|anchor| {
                    veyra_shell::app_menu_bounds_with_file_actions(
                        &layout,
                        anchor,
                        kind,
                        file_actions,
                    )
                });
            }
            self.file_region_actions = file_actions;
        }
        let selected = pickup.and_then(|kind| self.status_regions[status_popup_index(kind)].1);
        if let Some((data, bounds)) = popup.zip(selected) {
            let anchor = self.status_regions[status_popup_index(data.kind())].0;
            if self.status_layer.as_ref().is_none_or(|old| {
                old.scene != *scene
                    || old.bounds != bounds
                    || old.adaptive_app_menu_rim != adaptive_app_menu_rim
                    || !old.data.matches(&data)
            }) {
                let kind = data.kind();
                let k = scene.raster_scale;
                let (layer, data) = match data {
                    PopupData::Battery(data) => (
                        veyra_shell::render_battery_popup(
                            &layout, k, scene.dark, fonts, state, data,
                        ),
                        CachedPopupData::Battery(data),
                    ),
                    PopupData::Control(data, wifi_name) => (
                        veyra_shell::render_control_popup(
                            &layout,
                            k,
                            scene.dark,
                            fonts,
                            state,
                            data,
                            wifi_name,
                            &mut self.control_chrome,
                        ),
                        CachedPopupData::Control(data, wifi_name.map(str::to_owned)),
                    ),
                    PopupData::Spotlight(query) => (
                        veyra_shell::render_spotlight_view(&layout, k, scene.dark, fonts, &query),
                        CachedPopupData::Spotlight(query.into_owned()),
                    ),
                    PopupData::InputSource(view) => (
                        veyra_shell::render_input_menu(&layout,k,scene.dark,fonts,state,view),
                        CachedPopupData::InputSource(view.clone()),
                    ),
                    PopupData::Notifications(view, clock) => (
                        veyra_shell::render_notifications_popup_with_clock(
                            &layout, k, scene.dark, fonts, view, clock,
                        ),
                        CachedPopupData::Notifications(view, clock),
                    ),
                    PopupData::NotificationBanner(hovered) => (
                        veyra_shell::render_notification_banner(
                            &layout, k, scene.dark, fonts, hovered,
                        ),
                        CachedPopupData::NotificationBanner(hovered),
                    ),
                    PopupData::LiveNotifications(view, clock) => (
                        veyra_shell::render_live_notifications_popup(
                            &layout, k, scene.dark, fonts, view, clock,
                        ),
                        CachedPopupData::LiveNotifications(view.clone(), clock),
                    ),
                    PopupData::LiveNotificationBanner(hovered, item) => (
                        veyra_shell::render_live_notification_banner(
                            &layout, k, scene.dark, fonts, hovered, item,
                        ),
                        CachedPopupData::LiveNotificationBanner(hovered, item.clone()),
                    ),
                    PopupData::AppMenu(menu, hovered, file_actions, window_commands_disabled) => (
                        anchor.and_then(|anchor| {
                            veyra_shell::render_app_menu(
                                &layout,
                                anchor,
                                k,
                                scene.dark,
                                fonts,
                                menu,
                                AppMenuPaint {
                                    hovered,
                                    adaptive_rim: adaptive_app_menu_rim,
                                    window_commands_disabled,
                                    file_actions,
                                },
                            )
                        }),
                        CachedPopupData::AppMenu(
                            menu,
                            hovered,
                            file_actions,
                            window_commands_disabled,
                        ),
                    ),
                    PopupData::Wifi(data) => {
                        let cached =
                            CachedPopupData::Wifi(data.status, data.network.map(str::to_owned));
                        (
                            veyra_shell::render_wifi_popup(
                                &layout, k, scene.dark, fonts, state, data,
                            ),
                            cached,
                        )
                    }
                };
                let layer = layer.ok_or_else(|| {
                    io::Error::other("desktop status popup could not be rasterized")
                })?;
                self.status_layer = Some(StatusLayer {
                    scene: *scene,
                    bounds,
                    kind,
                    adaptive_app_menu_rim,
                    spotlight_patches: match &data {
                        CachedPopupData::Spotlight(query) => {
                            veyra_shell::spotlight_view_patches(&layout, query)
                        }
                        _ => Vec::new(),
                    },
                    notification_patches: match &data {
                        CachedPopupData::Notifications(view, _) => {
                            let mut patches =
                                veyra_shell::notifications_popup_patches(&layout, *view);
                            patches.extend(veyra_shell::notifications_popup_demo_patch(
                                &layout, *view,
                            ));
                            patches
                        }
                        CachedPopupData::LiveNotifications(view, _) => {
                            veyra_shell::live_notifications_popup_patches(&layout, view)
                        }
                        CachedPopupData::LiveNotificationBanner(hovered, item) => {
                            veyra_shell::live_notification_banner_patch(&layout, item, *hovered)
                                .into_iter()
                                .collect()
                        }
                        CachedPopupData::NotificationBanner(_) => {
                            veyra_shell::notification_banner_patch(&layout)
                                .into_iter()
                                .collect()
                        }
                        _ => Vec::new(),
                    },
                    data,
                    tiles: if kind == StatusPopup::Control {
                        veyra_shell::control_popup_tiles(bounds)
                    } else if let StatusPopup::AppMenu(menu) = kind {
                        anchor
                            .and_then(|anchor| {
                                veyra_shell::app_menu_patch_with_file_actions(
                                    &layout,
                                    anchor,
                                    menu,
                                    scene.dark,
                                    file_actions,
                                )
                            })
                            .into_iter()
                            .collect()
                    } else {
                        Vec::new()
                    },
                    layer: UploadedLayer::overlay(renderer, layer, k)?,
                });
            }
        } else {
            self.status_layer = None;
        }
        self.input_menu_regions=match self.status_layer.as_ref().map(|layer| &layer.data) {
            Some(CachedPopupData::InputSource(view)) => {
                let rows=view.sources.iter().copied().map(InputMenuAction::Select)
                    .chain(std::iter::once(InputMenuAction::Settings))
                    .filter_map(|action|veyra_shell::input_menu_action_bounds(
                        &layout,scene.raster_scale,fonts,state,view,action).map(|r|(action,r)))
                    .collect::<Vec<_>>();
                (rows.len()==view.sources.len()+1).then(||PresentedInputMenu {
                    sources:view.sources.clone(),active:view.active,rows,
                })
            }
            _=>None,
        };
        Ok(self.status_regions)
    }

    pub(crate) fn presented_input_menu(&self) -> Option<PresentedInputMenu> {
        self.input_menu_regions.clone()
    }

    fn notifications_region(scene: SceneKey, panel: Rect) -> (Rect, bool) {
        let w = scene.logical.w.max(0) as u32;
        let h = scene.logical.h.max(0) as u32;
        let compact = w <= 560;
        let width = if compact {
            (w * 94 / 100).min(412)
        } else {
            w.min(406)
        };
        let bottom = (panel.y.max(0) as u32 + panel.height + 32).min(h);
        (
            Rect {
                x: (w - width) as i32,
                y: 42,
                width,
                height: bottom.saturating_sub(42),
            },
            compact,
        )
    }

    pub fn prepare_popup_glass(
        &mut self,
        renderer: &mut GlesRenderer,
        output: Size<i32, Physical>,
        scale: f64,
        motion: Option<MotionFrame>,
    ) {
        self.prepare_dock_context_glass(renderer, output, scale);
        // Released light/dark Control Center optics share the exact
        // measured 293×444 desktop envelope and bounded scene scratch.
        // Independent shader coefficients choose the actual theme; compact
        // and every other status material retain their established path.
        let native_control = self
            .status_layer
            .as_ref()
            .is_some_and(|popup| native_control_geometry(popup.kind, popup.bounds));
        if !native_control && let Some(glass) = &mut self.popup_glass {
            // Drop dedicated broad-filter scratch once the panel closes or
            // changes material; never schedule an idle frame to retain it.
            glass.clear_control();
        }
        // Use the actual currently presented animated tray, not a guessed
        // screen margin. The broad field must end above even a moving Dock.
        let safe_control_bottom =
            self.dock
                .as_ref()
                .map_or(output.h as f32 / scale as f32, |dock| {
                    let bounds = dock.key.layout.visual_tray_precise_with_external(
                        dock.key.motion.factors(),
                        dock.key.motion.external_factors(),
                    );
                    (bounds.y - 4.).max(0.)
                });
        self.popup_glass_ready = false;
        self.popup_motion = motion;
        self.arrange_glass_ready = false;
        if self.status_layer.is_none()
            && !self.popup_glass_failed
            && let Some((scene, menu, _, _)) = &self.arrange_layer
        {
            if self.popup_glass.is_none() {
                self.popup_glass = PopupGlass::new(renderer).ok();
                self.popup_glass_failed = self.popup_glass.is_none();
            }
            if let Some(glass) = &mut self.popup_glass {
                self.arrange_glass_ready = glass
                    .prepare(
                        renderer,
                        output,
                        menu.body,
                        scale,
                        if scene.dark {
                            StatusPopup::Battery
                        } else {
                            StatusPopup::AppMenu(AppMenuKind::Window)
                        },
                    )
                    .unwrap_or(false);
            }
            return;
        }

        let Some(StatusLayer {
            bounds,
            kind,
            scene,
            ..
        }) = &self.status_layer
        else {
            return;
        };
        if self.popup_glass_failed {
            return;
        }
        if self.popup_glass.is_none() {
            match PopupGlass::new(renderer) {
                Ok(glass) => self.popup_glass = Some(glass),
                Err(err) => {
                    eprintln!("Status popup glass unavailable: {err}");
                    self.popup_glass_failed = true;
                }
            }
        }
        if let Some(glass) = &mut self.popup_glass {
            let offset = motion.map_or(0, |frame| frame.offset_x);
            let mut on_screen = *bounds;
            if matches!(
                *kind,
                StatusPopup::Notifications | StatusPopup::NotificationBanner
            ) {
                on_screen.x = (bounds.x + offset).min(scene.logical.w);
                let right = (bounds.x + offset + bounds.width as i32).min(scene.logical.w);
                on_screen.width = (right - on_screen.x).max(0) as u32;
            }
            let bounds = if *kind == StatusPopup::Notifications {
                let (region, _) = Self::notifications_region(*scene, *bounds);
                let x = region.x.min(on_screen.x);
                let y = region.y.min(on_screen.y);
                let right =
                    (region.x + region.width as i32).max(on_screen.x + on_screen.width as i32);
                let bottom =
                    (region.y + region.height as i32).max(on_screen.y + on_screen.height as i32);
                Rect {
                    x,
                    y,
                    width: (right - x) as u32,
                    height: (bottom - y) as u32,
                }
            } else {
                on_screen
            };
            let prepared = if *kind == StatusPopup::Control {
                glass.prepare_control(
                    renderer,
                    output,
                    bounds,
                    scale,
                    native_control.then_some(scene.dark),
                    safe_control_bottom,
                )
            } else {
                glass.prepare(renderer, output, bounds, scale, *kind)
            };
            match prepared {
                Ok(ready) => self.popup_glass_ready = ready,
                Err(err) => {
                    eprintln!("Status popup glass disabled: {err}");
                    self.popup_glass = None;
                    self.popup_glass_failed = true;
                }
            }
        }
    }

    /// Small, bounded drag-only overlay. The texture is rasterized once
    /// for a theme/scale; subsequent pointer moves only translate it.
    pub fn update_dock_remove_hint(
        &mut self,
        renderer: &mut GlesRenderer,
        pointer: Option<(i32, i32)>,
    ) {
        let (Some((x, y)), Some((scene, _)), Some(fonts)) = (pointer, &self.base, &self.fonts)
        else {
            self.dock_remove_hint = None;
            return;
        };
        let scene = *scene;
        let scale = scene.raster_scale;
        let width = 76;
        let height = 25;
        let pos = ((x - width / 2).clamp(0, (scene.logical.w - width).max(0)),
                   (y - height - 16).clamp(0, (scene.logical.h - height).max(0))).into();
        if let Some((old_scene, layer)) = &mut self.dock_remove_hint
            && *old_scene == scene {
            layer.pos = pos;
            return;
        }
        let Some(mut painter) = veyra_ui::Painter::new(width as u32, height as u32, scale, fonts) else { return; };
        painter.fill(veyra_ui::Box2 { x: 0., y: 0., w: width as f32, h: height as f32 }, 8.,
            veyra_ui::rgb(if scene.dark { 0x3e4148 } else { 0xe2e3e7 }));
        painter.fill(veyra_ui::Box2 { x: 1., y: 1., w: (width - 2) as f32, h: (height - 2) as f32 }, 7.,
            veyra_ui::rgb(if scene.dark { 0x24262b } else { 0xf7f7fa }));
        let text = "Удалить";
        let text_w = fonts.text_width(text, 12., veyra_ui::TextWeight::Medium);
        painter.text_weight(text, (width as f32 - text_w) * 0.5, 17., 12.,
            veyra_ui::TextWeight::Medium, veyra_ui::rgb(if scene.dark { 0xf4f4f6 } else { 0x27282b }));
        self.dock_remove_hint = UploadedLayer::upload(renderer, &painter.finish(), pos, scale)
            .ok().map(|layer| (scene, layer));
    }

    pub fn dock_remove_hint_foreground(
        &self, frame: &mut GlesFrame<'_, '_>, scale: f64,
    ) -> Result<(), GlesError> {
        if let Some((_, layer)) = &self.dock_remove_hint {
            layer.draw(frame, scale, None)?;
        }
        Ok(())
    }

    pub fn update_dock_context(
        &mut self,
        renderer: &mut GlesRenderer,
        view: Option<&DockMenuView>,
    ) {
        let (Some(view), Some((scene, _)), Some(fonts)) = (view, &self.base, &self.fonts) else {
            self.clear_dock_context();
            return;
        };
        if self
            .dock_context
            .as_ref()
            .is_some_and(|layer| layer.scene == *scene && layer.downloads.is_none() && layer.view == *view)
        {
            return;
        }

        let layout = Layout::new(scene.logical.w.max(1) as u32, scene.logical.h.max(1) as u32);
        let (Some(mut capture), Some(body)) = (
            veyra_shell::dock_menu_bounds(&layout, view),
            veyra_shell::dock_menu_patch(&layout, view),
        ) else {
            self.clear_dock_context();
            return;
        };
        let tail_x = veyra_shell::dock_menu_tail_x(&layout, view);
        if tail_x.is_some() {
            capture.height = capture
                .height
                .saturating_add(veyra_shell::DOCK_MENU_TAIL_HEIGHT);
        }

        let (old_primary, old_submenu) = self
            .dock_context
            .take()
            .map_or((None, None), |layer| (Some(layer.primary), layer.submenu));
        let can_use_glass = !self.popup_glass_failed && !self.dock_context_glass_failed;
        let mut panel = |body, tail_x, old: Option<DockContextPanel>, child| {
            let (old_opaque, old_live) =
                old.map_or((None, None), |panel| (Some(panel.opaque), panel.live));
            let mut upload = |live, old| {
                let render = if child {
                    veyra_shell::render_dock_submenu
                } else {
                    veyra_shell::render_dock_menu
                };
                let raster = render(&layout, scene.raster_scale, scene.dark, fonts, view, live)?;
                UploadedLayer::overlay_reused(renderer, raster, scene.raster_scale, old).ok()
            };
            Some(DockContextPanel {
                body,
                tail_x,
                opaque: upload(false, old_opaque)?,
                live: can_use_glass.then(|| upload(true, old_live)).flatten(),
            })
        };
        let Some(primary) = panel(body, tail_x, old_primary, false) else {
            self.clear_dock_context();
            return;
        };
        let submenu = veyra_shell::dock_submenu_bounds(&layout, view)
            .zip(veyra_shell::dock_submenu_patch(&layout, view))
            .and_then(|(child_capture, body)| {
                let union = dock_context_union(capture, child_capture)?;
                let menu = panel(body, None, old_submenu, true)?;
                capture = union;
                Some(menu)
            });

        self.dock_context = Some(DockContextLayer {
            scene: *scene,
            view: view.clone(),
            downloads: None,
            raster_scale: scene.raster_scale,
            capture,
            primary,
            submenu,
        });
    }

    pub fn update_downloads_stack(&mut self, renderer: &mut GlesRenderer, view: &veyra_shell::DownloadsView, scale: f64) {
        let (Some((scene,_)),Some(fonts)) = (&self.base,&self.fonts) else {self.clear_dock_context();return;};
        let raster_scale=(scale.ceil() as u32).clamp(1,2);
        if self.dock_context.as_ref().is_some_and(|layer|layer.scene==*scene&&layer.downloads.as_ref()==Some(view)&&layer.raster_scale==raster_scale) {return;}
        let layout=Layout::new(scene.logical.w.max(1) as u32,scene.logical.h.max(1) as u32);
        let (Some(mut capture),Some(body),Some(tail))=(veyra_shell::downloads_bounds(&layout,view),veyra_shell::downloads_patch(&layout,view),veyra_shell::downloads_tail_x(&layout,view)) else {self.clear_dock_context();return;};
        capture.height=capture.height.saturating_add(veyra_shell::DOCK_MENU_TAIL_HEIGHT);
        let old=self.dock_context.take().map(|layer|layer.primary);
        let (opaque_old,live_old)=old.map_or((None,None),|panel|(Some(panel.opaque),panel.live));
        let can_use_glass=!self.popup_glass_failed&&!self.dock_context_glass_failed;
        let mut upload=|live,old| {
            let raster=veyra_shell::render_downloads(&layout,raster_scale,scene.dark,fonts,view,live)?;
            UploadedLayer::overlay_reused(renderer,raster,raster_scale,old).ok()
        };
        let Some(opaque)=upload(false,opaque_old) else {self.clear_dock_context();return;};
        let live=can_use_glass.then(||upload(true,live_old)).flatten();
        self.dock_context=Some(DockContextLayer {
            scene:*scene,
            view:DockMenuView{anchor:view.anchor,rows:Vec::new(),hovered:None,submenu:None},
            downloads:Some(view.clone()),raster_scale,capture,
            primary:DockContextPanel{body,tail_x:Some(tail),opaque,live},submenu:None,
        });
    }

    fn clear_dock_context(&mut self) {
        self.dock_context = None;
        if let Some(glass) = &mut self.popup_glass {
            glass.clear_dock_context();
        }
    }

    fn prepare_dock_context_glass(
        &mut self,
        renderer: &mut GlesRenderer,
        output: Size<i32, Physical>,
        scale: f64,
    ) {
        self.dock_context_glass_ready = false;
        let Some(menu) = self.dock_context.as_ref().filter(|menu| {
            menu.primary.live.is_some()
                || menu
                    .submenu
                    .as_ref()
                    .is_some_and(|child| child.live.is_some())
        }) else {
            return;
        };
        if self.popup_glass_failed || self.dock_context_glass_failed {
            return;
        }
        if self.popup_glass.is_none() {
            match PopupGlass::new(renderer) {
                Ok(glass) => self.popup_glass = Some(glass),
                Err(err) => {
                    eprintln!("Dock context glass unavailable: {err}");
                    self.popup_glass_failed = true;
                }
            }
        }
        if let Some(glass) = &mut self.popup_glass {
            match glass.prepare_dock_context(renderer, output, menu.capture, scale) {
                Ok(ready) => self.dock_context_glass_ready = ready,
                Err(err) => {
                    eprintln!("Dock context glass disabled: {err}");
                    self.dock_context_glass_failed = true;
                    glass.clear_dock_context();
                }
            }
        }
    }

    /// Draw after the Dock and window thumbnails, so the mask samples the
    /// actual scene and the menu remains its own topmost interaction layer.
    pub fn dock_context_foreground(
        &mut self,
        frame: &mut GlesFrame<'_, '_>,
        scale: f64,
    ) -> Result<(), GlesError> {
        let Some(menu) = &self.dock_context else {
            return Ok(());
        };
        let backdrop = self
            .dock_context_glass_ready
            .then(|| {
                self.popup_glass
                    .as_ref()?
                    .begin_dock_context(frame, menu.scene.dark)
            })
            .flatten();
        let mut any_live = false;
        for panel in std::iter::once(&menu.primary).chain(menu.submenu.as_ref()) {
            let live = panel.live.is_some()
                && backdrop
                    .as_ref()
                    .is_some_and(|glass| glass.draw(frame, panel.body, panel.tail_x));
            any_live |= live;
            panel
                .live
                .as_ref()
                .filter(|_| live)
                .unwrap_or(&panel.opaque)
                .draw(frame, scale, None)?;
        }
        if any_live && !self.dock_context_glass_reported {
            self.dock_context_glass_reported = true;
            if std::env::var("VEYRA_DESKTOP_TRACE").as_deref() == Ok("1") {
                eprintln!("desktop dock-context glass gpu active");
            }
        } else if self.dock_context_glass_ready && !any_live {
            self.dock_context_glass_failed = true;
            self.dock_context_glass_ready = false;
        }

        Ok(())
    }

    pub fn update_arrange_layer(
        &mut self,
        renderer: &mut GlesRenderer,
        menu: Option<veyra_shell::ArrangeMenu>,
    ) {
        let (Some(menu), Some((scene, _)), Some(fonts)) = (menu, &self.base, &self.fonts) else {
            self.arrange_layer = None;
            return;
        };
        if self
            .arrange_layer
            .as_ref()
            .is_some_and(|(key, data, _, _)| key == scene && *data == menu)
        {
            return;
        }
        let mut layer = |glass| {
            veyra_shell::paint_arrange_menu(menu, scene.raster_scale, scene.dark, fonts, glass)
                .and_then(|layer| UploadedLayer::overlay(renderer, layer, scene.raster_scale).ok())
        };
        self.arrange_layer = layer(false)
            .zip(layer(true))
            .map(|(opaque, coat)| (*scene, menu, opaque, coat));
    }

    pub fn arrangement_foreground(
        &mut self,
        frame: &mut GlesFrame<'_, '_>,
        scale: f64,
    ) -> Result<(), GlesError> {
        if let Some((scene, menu, opaque, coat)) = &self.arrange_layer {
            let glass = self.arrange_glass_ready
                && self.popup_glass.as_ref().is_some_and(|glass| {
                    if scene.dark {
                        glass.draw_arrange(frame, true)
                    } else {
                        let r = menu.body;
                        glass.draw_app_menu(
                            frame,
                            false,
                            false,
                            ControlGlassTile {
                                x: r.x as f32,
                                y: r.y as f32,
                                width: r.width as f32,
                                height: r.height as f32,
                                radius: 13.,
                            },
                        )
                    }
                });
            if glass { coat } else { opaque }.draw(frame, scale, None)?;
            if glass
                && !self.arrange_glass_reported
                && std::env::var("VEYRA_WINDOW_ARRANGE_TRACE").as_deref() == Ok("1")
            {
                self.arrange_glass_reported = true;
                eprintln!("window arrange glass gpu active");
            }
        }
        Ok(())
    }

    pub fn background(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        scale: f64,
        size: Size<i32, Physical>,
    ) -> Result<(), GlesError> {
        if let Some((_, wallpaper)) = &self.base {
            wallpaper.draw(frame, scale, Some(size))?;
        }
        Ok(())
    }

    pub fn dock_scene_revision(&self) -> Option<DockSceneRevision> {
        if !self.glass_prepared
            || self.dock.is_none()
            || self.dock_overlay_revision == 0
            || self.dock_overlay_revision == u64::MAX
        {
            return None;
        }
        Some(DockSceneRevision(
            self.dock_overlay_revision,
            self.glass.as_ref()?.prepared_revision()?,
        ))
    }

    pub fn non_dock_signature(&self) -> Option<NonDockSignature> {
        let (scene, _) = self.base.as_ref()?;
        let (bar, _) = self.bar.as_ref()?;
        (bar.scene == *scene
            && bar.popup_open.is_none()
            && self.status_layer.is_none()
            && self.arrange_layer.is_none()
            && self.dock_context.is_none()
            && self.popup_motion.is_none()
            && !self.slide_bar_active)
            .then(|| NonDockSignature(Arc::clone(bar)))
    }

    /// The actual uploaded layer contains every painted icon, badge, shadow and
    /// tooltip (including external labels). The shader reads a *larger* rectangle
    /// of live backdrop; restore the entire read rect before composing the Dock.
    /// None means the normal full renderer is the only certified path.
    pub fn dock_damage_bounds(
        &self,
        output: Size<i32, Physical>,
        scale: f64,
    ) -> Option<Rectangle<i32, Physical>> {
        if !self.glass_prepared || !scale.is_finite() || scale <= 0. {
            return None;
        }
        let glass = self.glass.as_ref()?.backdrop_bounds(output)?;
        let layer = &self.dock.as_ref()?.overlay;
        let overlay = Rectangle::new(
            layer.pos.to_physical_precise_round(scale),
            layer.logical.to_physical_precise_round(scale),
        );
        Rectangle::from_size(output).intersection(overlay.merge(glass))
    }

    pub fn overview_wallpaper(&self) -> Option<&GlesTexture> {
        self.base.as_ref().map(|(_, layer)| &layer.texture)
    }

    pub fn overview_wallpaper_dark(&self) -> bool {
        self.base.as_ref().is_some_and(|(key, _)| key.dark)
    }

    /// Capture the actual previously presented bar before update_bar changes
    /// it for the destination workspace. Release it at the first settled frame.
    /// No static or fabricated status bar is used for the outgoing desktop.
    pub fn capture_slide_bar(&mut self, active: bool) {
        if active && !self.slide_bar_active {
            self.slide_bar = self.bar.as_ref().map(|(_, layer)| layer.clone());
        } else if !active {
            self.slide_bar = None;
        }
        self.slide_bar_active = active;
    }

    pub fn workspace_slide_foreground(
        &mut self,
        frame: &mut GlesFrame<'_, '_>,
        scale: f64,
        offsets: (i32, i32),
        zooming: bool,
    ) -> Result<bool, GlesError> {
        // Mission Control hid the topbar before the thumbnail zoom; retain
        // that absence until the destination's normal frame is presented.
        if zooming {
            return self.overview_dock_foreground(frame, scale);
        }
        // The real workspace planes (including menu bars) slide past a
        // gap. Keep the existing visible Dock in place and reuse its glass.
        let draw = |layer: &UploadedLayer, frame: &mut GlesFrame<'_, '_>, offset: i32| {
            let mut loc = layer.pos.to_physical_precise_round::<f64, i32>(scale);
            loc.x += offset;
            let dst = Rectangle::new(loc, layer.logical.to_physical_precise_round(scale));
            Frame::render_texture_from_to(
                frame,
                &layer.texture,
                Rectangle::from_size(layer.texture.size().to_f64()),
                dst,
                &[Rectangle::from_size(dst.size)],
                &[],
                Transform::Normal,
                1.,
            )
        };
        if let Some(old) = &self.slide_bar {
            draw(old, frame, offsets.0)?;
        }
        if let Some((_, bar)) = &self.bar {
            draw(bar, frame, offsets.1)?;
        }
        self.overview_dock_foreground(frame, scale)
    }

    // App Exposé keeps the ordinary Dock visible while removing the
    // top bar and all menu/notification overlays. Preserve the same glass
    // material and failure policy instead of painting a second Dock.
    pub fn overview_dock_foreground(
        &mut self,
        frame: &mut GlesFrame<'_, '_>,
        scale: f64,
    ) -> Result<bool, GlesError> {
        let glass_active = self.draw_dock_glass(frame);
        if let Some(dock) = &self.dock {
            dock.overlay.draw(frame, scale, None)?;
        }
        Ok(self.dock_glass_fallback(glass_active))
    }

    fn draw_dock_glass(&mut self, frame: &mut GlesFrame<'_, '_>) -> bool {
        let glass_active = self.glass_prepared
            && self.glass.as_ref().is_some_and(|glass| {
                let dark = self.base.as_ref().is_some_and(|(key, _)| key.dark);
                glass.draw(frame, dark, self.glass_radius)
            });
        if glass_active && !self.reported_glass {
            self.reported_glass = true;
            if std::env::var("VEYRA_DESKTOP_TRACE").as_deref() == Ok("1") {
                eprintln!("dock glass gpu active");
            }
        }
        glass_active
    }

    fn dock_glass_fallback(&mut self, glass_active: bool) -> bool {
        // A failing GL backend gets one transparent coat frame; repaint
        // using the ordinary matte Dock next tick. Never rasterize/upload
        // both alternatives preemptively on every animation frame.
        let repaint = self.glass_prepared && !glass_active;
        if repaint {
            eprintln!("Dock glass unavailable during composition; using matte material");
            self.glass = None;
            self.glass_prepared = false;
        }
        repaint
    }

    pub fn foreground(
        &mut self,
        frame: &mut GlesFrame<'_, '_>,
        scale: f64,
    ) -> Result<bool, GlesError> {
        let glass_active = self.draw_dock_glass(frame);
        let mut app_menu_rim_fallback = false;
        if let Some(popup) = &self.status_layer {
            let offset = self.popup_motion.map_or(0, |frame| frame.offset_x);
            if let Some(glass) = self.popup_glass.as_ref().filter(|_| self.popup_glass_ready) {
                let drawn = match popup.kind {
                    StatusPopup::Control => {
                        glass.draw_control(frame, popup.scene.dark, &popup.tiles)
                    }
                    StatusPopup::Spotlight => {
                        glass.draw_spotlight(frame, popup.scene.dark, &popup.spotlight_patches)
                    }
                    StatusPopup::Notifications => {
                        let (region, compact) =
                            Self::notifications_region(popup.scene, popup.bounds);
                        glass.draw_notifications(
                            frame,
                            region,
                            compact,
                            &popup.notification_patches,
                            offset,
                            self.popup_motion.map_or(255, |f| f.backdrop_alpha),
                        )
                    }
                    StatusPopup::AppMenu(_) => popup.tiles.first().is_some_and(|tile| {
                        glass.draw_app_menu(
                            frame,
                            popup.scene.dark,
                            popup.adaptive_app_menu_rim,
                            *tile,
                        )
                    }),
                    StatusPopup::NotificationBanner => popup
                        .notification_patches
                        .first()
                        .is_some_and(|patch| glass.draw_notification_banner(frame, *patch, offset)),
                    _ => glass.draw(frame, popup.scene.dark),
                };
                let i = status_popup_index(popup.kind);
                app_menu_rim_fallback = popup.adaptive_app_menu_rim && !drawn;
                if drawn && !self.popup_glass_reported[i] {
                    self.popup_glass_reported[i] = true;
                    if std::env::var("VEYRA_DESKTOP_TRACE").as_deref() == Ok("1") {
                        eprintln!("desktop {} glass gpu active", status_popup_name(popup.kind));
                    }
                }
            } else {
                app_menu_rim_fallback = popup.adaptive_app_menu_rim;
            }
            popup.layer.draw_shifted(frame, scale, None, offset)?;
        }
        if let Some((_, bar)) = &self.bar {
            bar.draw(frame, scale, None)?;
        }
        if let Some(dock) = &self.dock {
            dock.overlay.draw(frame, scale, None)?;
        }
        let repaint_with_fallback = self.dock_glass_fallback(glass_active);
        if app_menu_rim_fallback {
            // Retry with the fixed V41 rim once, not on every frame.
            self.disable_adaptive_app_menu_rim = true;
        }
        Ok(repaint_with_fallback || app_menu_rim_fallback)
    }
}

#[cfg(test)]
mod native_control_scope_tests {
    use super::*;
    #[test]
    fn scissor_covers_exact_bottom_up_physical_pixels_and_rejects_clipped_inputs() {
        let output = (1600, 1000).into();
        let r = |x, y, w, h| Rectangle::new((x, y).into(), (w, h).into());
        assert_eq!(
            scissor_box(output, r(40, 701, 504, 298)),
            Some([40, 1, 504, 298])
        );
        assert_eq!(scissor_box(output, r(11, 995, 20, 5)), Some([11, 0, 20, 5]));
        assert_eq!(scissor_box(output, r(0, 0, 10, 1)), Some([0, 999, 10, 1]));
        for bad in [r(0, 999, 10, 2), r(-1, 0, 10, 1), r(0, 0, 0, 1)] {
            assert_eq!(scissor_box(output, bad), None);
        }
    }

    #[test]
    fn fitted_material_is_only_exact_desktop_control_center() {
        let native = Rect {
            x: 693,
            y: 33,
            width: 293,
            height: 444,
        };
        assert!(native_control_geometry(StatusPopup::Control, native));
        assert!(!native_control_geometry(
            StatusPopup::Control,
            Rect {
                height: 443,
                ..native
            }
        ));
        assert!(!native_control_geometry(
            StatusPopup::Control,
            Rect {
                width: 302,
                height: 328,
                ..native
            }
        ));
        assert!(!native_control_geometry(
            StatusPopup::Control,
            Rect {
                width: 301,
                height: 371,
                ..native
            }
        ));
        for kind in [
            StatusPopup::Battery,
            StatusPopup::Wifi,
            StatusPopup::Spotlight,
            StatusPopup::Notifications,
            StatusPopup::NotificationBanner,
        ] {
            assert!(!native_control_geometry(kind, native));
        }
    }
}
