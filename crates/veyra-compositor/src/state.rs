use crate::arrange_popup::{ArrangePopup, Button as ArrangeButton};
use crate::desktop_policy::{
    Desktop, FILES_PROGRESS_APP_ID, FILES_PROGRESS_SIZE, files_progress_position,
    matches_toplevel_app_id,
};
use crate::dock_persistence;
use crate::external_dock::{self, ExternalDock};
use crate::notification_history::{Close, History};
use crate::notification_motion::{MotionFrame, MotionKind, NotificationMotion};
use crate::notification_service::{self, CloseReason};
use crate::spotlight_apps::{AppEntry, LaunchRecord};
use crate::spotlight_search::{self, Target as SpotlightTarget};
use crate::system_controls::{Intent as ControlIntent, Monitor as SystemControls};
use veyra_shell::{LiveNotification, LiveNotificationAction, LiveNotificationCenter};
#[path = "control_ipc_runtime.rs"]
mod control_ipc_runtime;
#[path = "input_menu_runtime.rs"]
mod input_menu_runtime;
#[path = "input_sources_runtime.rs"]
mod input_sources_runtime;
#[path = "session_end_runtime.rs"]
mod session_end_runtime;
#[path = "session_modal.rs"]
mod session_modal;
#[path = "session_runtime.rs"]
mod session_runtime;
pub(crate) use input_menu_runtime::PresentedInputMenu;
#[path = "spaces_runtime.rs"]
mod spaces_runtime;
#[path = "window_fullscreen.rs"]
mod window_fullscreen;
#[path = "window_title_click.rs"]
mod window_title_click;
#[path = "workspace_overlay.rs"]
mod workspace_overlay;
#[path = "xdg_popup_runtime.rs"]
mod xdg_popup_runtime;
use std::collections::BTreeMap;
use crate::window_resize::{self, Bounds as ResizeBounds, Edges as ResizeEdges};
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use smithay::{
    backend::{
        input::{
            self, AbsolutePositionEvent, Event, InputBackend, KeyboardKeyEvent, PointerAxisEvent,
            PointerButtonEvent, PointerMotionEvent,
        },
        renderer::utils::on_commit_buffer_handler,
    },
    delegate_compositor, delegate_data_device, delegate_output, delegate_seat, delegate_shm,
    delegate_xdg_shell,
    desktop::{PopupKind, PopupManager, Window, WindowSurfaceType, space::SpaceElement},
    input::{
        Seat, SeatHandler, SeatState,
        keyboard::{FilterResult, keysyms},
        pointer::{AxisFrame, ButtonEvent, MotionEvent},
    },
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::wayland_protocols::xdg::decoration::zv1::server::{
        zxdg_decoration_manager_v1::ZxdgDecorationManagerV1,
        zxdg_toplevel_decoration_v1::{self, Mode as DecorationMode, ZxdgToplevelDecorationV1},
    },
    reexports::wayland_server::{
        Client, DataInit, Dispatch, DisplayHandle, Resource,
        backend::{ClientData, GlobalId},
        delegate_dispatch, delegate_global_dispatch,
        protocol::{wl_buffer::WlBuffer, wl_seat::WlSeat, wl_surface::WlSurface},
    },
    utils::{Logical, Physical, Point, Rectangle, SERIAL_COUNTER, Serial, Size, Transform},
    wayland::{
        buffer::BufferHandler,
        compositor::{
            CompositorClientState, CompositorHandler, CompositorState, get_parent,
            is_sync_subsurface, with_states,
        },
        output::OutputHandler,
        selection::{
            SelectionHandler,
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
            },
        },
        shell::xdg::{
            PopupSurface, PositionerState, SurfaceCachedState, ToplevelSurface, XdgShellHandler,
            XdgShellState, XdgToplevelSurfaceData,
            decoration::{
                XdgDecorationHandler, XdgDecorationManagerGlobalData, XdgDecorationState,
            },
        },
        shm::{ShmHandler, ShmState},
    },
};
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use veyra_shell::{
    APP_MENU_KINDS, App as DesktopApp, AppMenuKind, DockTarget, ExternalDockItem,
    MAX_EXTERNAL_DOCK_SLOTS, NotificationAction, NotificationView, Rect as ShellRect, SpotlightPin,
    Status as DesktopStatus, StatusPopup,
};
use veyra_ui::{
    ChromeHit, EXTERNAL_HEADER_HEIGHT, ExternalHeaderControls, ExternalHeaderLayout,
    files_menu_ipc::{Action as FilesAction, Availability},
    notification_prefs::{Preferences, Session as NotificationPrefsSession},
};
use window_title_click::TitleClicks;

#[derive(Default)]
pub struct Peer {
    compositor: CompositorClientState,
}
impl ClientData for Peer {}

#[derive(Clone)]
pub struct Tile {
    pub window: Window,
    pub pos: Point<i32, Logical>,
    // A hidden toplevel remains protocol-mapped; only visibility changes.
    pub mapped: bool,
    minimized: bool,
    dock_hidden: bool,
    server_decoration: bool,
    decoration_live: bool,
    accessory_owner: Option<Window>,
    normal_placement: Option<Placement>,
    fullscreen_return: Option<window_fullscreen::Return>,
    compositor_fullscreen: bool,
    pending_placement: Option<ConfigurePlacement>,
    mode: WindowMode,
}

#[derive(Clone, Copy)]
struct Placement {
    pos: Point<i32, Logical>,
    size: Size<i32, Logical>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowArrange {
    Left,
    Right,
    Fill,
    Restore,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum WindowMode {
    #[default]
    Normal,
    Fullscreen,
    Left,
    Right,
    Fill,
}

impl WindowMode {
    fn from_arrange(action: WindowArrange) -> Self {
        match action {
            WindowArrange::Left => Self::Left,
            WindowArrange::Right => Self::Right,
            WindowArrange::Fill => Self::Fill,
            WindowArrange::Restore => Self::Normal,
        }
    }

    fn trace_label(self) -> &'static str {
        match self {
            Self::Normal => "unmaximized",
            Self::Fullscreen => "fullscreen",
            Self::Left => "tiled-left",
            Self::Right => "tiled-right",
            Self::Fill => "maximized",
        }
    }
}

#[derive(Clone, Copy)]
struct ConfiguredResize {
    initial: Rectangle<i32, Logical>,
    edges: ResizeEdges,
    active: bool,
}

#[derive(Clone, Copy)]
struct ConfigurePlacement {
    placement: Placement,
    mode: WindowMode,
    resize: Option<ConfiguredResize>,
}

struct ResizeGrab {
    window: Window,
    initial: Rectangle<i32, Logical>,
    pointer: Point<f64, Logical>,
    edges: ResizeEdges,
}

const SSD_HEIGHT: i32 = EXTERNAL_HEADER_HEIGHT as i32;

fn frame_content_placement(mut outer: Placement, header: i32) -> Placement {
    outer.pos.y += header;
    outer.size.h = (outer.size.h - header).max(1);
    outer
}

pub(crate) struct ExternalDecoration {
    pub bounds: Rectangle<i32, Logical>,
    pub title: String,
    pub active: bool,
    pub maximized: bool,
    pub minimize_enabled: bool,
    pub hover: Option<ChromeHit>,
    pub pressed: Option<ChromeHit>,
}

impl Tile {
    pub(crate) fn opening_rect(&self) -> Option<Rectangle<i32, Logical>> {
        if !self.mapped
            || self.minimized
            || self.dock_hidden
            || self.accessory_owner.is_some()
            || self.mode != WindowMode::Normal
            || self.pending_placement.is_some()
            || self.window.toplevel().is_none_or(|top| {
                top.parent().is_some()
                    || PopupManager::popups_for_surface(top.wl_surface())
                        .next()
                        .is_some()
                    || top
                        .current_state()
                        .states
                        .contains(xdg_toplevel::State::Fullscreen)
                    || top
                        .current_state()
                        .states
                        .contains(xdg_toplevel::State::Maximized)
            })
        {
            return None;
        }
        Some(self.rect())
    }

    pub(crate) fn dock_hidden(&self) -> bool {
        self.dock_hidden
    }

    pub(crate) fn ssd_negotiated(&self) -> bool {
        self.server_decoration
    }

    fn header_height(&self) -> i32 {
        if self.server_decoration
            && self.accessory_owner.is_none()
            && !self.window.toplevel().is_some_and(|top| {
                top.current_state()
                    .states
                    .contains(xdg_toplevel::State::Fullscreen)
            })
        {
            SSD_HEIGHT
        } else {
            0
        }
    }

    fn header_rect(&self) -> Option<Rectangle<i32, Logical>> {
        let geometry = self.geometry_rect();
        let height = self.header_height();
        (height > 0 && geometry.size.w > 0).then(|| {
            Rectangle::new(
                (geometry.loc.x, geometry.loc.y - height).into(),
                (geometry.size.w, height).into(),
            )
        })
    }

    fn outer_geometry_rect(&self) -> Rectangle<i32, Logical> {
        let mut rect = self.geometry_rect();
        let height = self.header_height();
        rect.loc.y -= height;
        rect.size.h += height;
        rect
    }

    fn content_placement(&self, outer: Placement) -> Placement {
        frame_content_placement(outer, self.header_height())
    }

    fn outer_size_bounds(&self) -> ResizeBounds {
        let limits = self.size_bounds();
        let height = self.header_height();
        if height == 0 {
            return limits;
        }
        let Some(top) = self.window.toplevel() else {
            return limits;
        };
        with_states(top.wl_surface(), |data| {
            let mut cached = data.cached_state.get::<SurfaceCachedState>();
            let current = cached.current();
            let min = (
                current.min_size.w,
                current.min_size.h.max(1).saturating_add(height),
            )
                .into();
            let max = (
                current.max_size.w,
                if current.max_size.h == 0 {
                    0
                } else {
                    current.max_size.h.saturating_add(height)
                },
            )
                .into();
            ResizeBounds::new(min, max)
        })
    }

    fn placement(&self) -> Placement {
        Placement {
            pos: self.pos,
            size: self.window.geometry().size,
        }
    }

    fn rect(&self) -> Rectangle<i32, Logical> {
        let mut rect = self.window.bbox();
        rect.loc += self.pos;
        if let Some(header) = self.header_rect() {
            let left = rect.loc.x.min(header.loc.x);
            let top = rect.loc.y.min(header.loc.y);
            let right = (rect.loc.x + rect.size.w).max(header.loc.x + header.size.w);
            let bottom = (rect.loc.y + rect.size.h).max(header.loc.y + header.size.h);
            rect = Rectangle::new((left, top).into(), (right - left, bottom - top).into());
        }
        rect
    }

    fn is_arranged_or_pending(&self) -> bool {
        self.normal_placement.is_some()
    }

    fn requested_mode(&self) -> WindowMode {
        self.pending_placement
            .map_or(self.mode, |pending| pending.mode)
    }

    fn geometry_rect(&self) -> Rectangle<i32, Logical> {
        let mut geometry = self.window.geometry();
        geometry.loc += self.pos;
        geometry
    }

    fn size_bounds(&self) -> ResizeBounds {
        let Some(top) = self.window.toplevel() else {
            return ResizeBounds::new((0, 0).into(), (0, 0).into());
        };
        with_states(top.wl_surface(), |data| {
            let mut cached = data.cached_state.get::<SurfaceCachedState>();
            let current = cached.current();
            ResizeBounds::new(current.min_size, current.max_size)
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowTransitionKind {
    FirstMap,
    Minimize,
    Restore,
    Resize,
}

pub(crate) struct WindowTransition {
    pub window: Window,
    pub kind: WindowTransitionKind,
    pub from: Rectangle<i32, Logical>,
    pub to: Rectangle<i32, Logical>,
}

pub(crate) const STATUS_REGION_COUNT: usize = 7 + APP_MENU_KINDS.len();
pub(crate) type StatusRegions = [(Option<ShellRect>, Option<ShellRect>); STATUS_REGION_COUNT];

const STATUS_POPUPS: [StatusPopup; 6] = [
    StatusPopup::Battery,
    StatusPopup::Wifi,
    StatusPopup::Control,
    StatusPopup::Spotlight,
    StatusPopup::Notifications,
    StatusPopup::InputSource,
];

pub(crate) fn status_popup_index(popup: StatusPopup) -> usize {
    match popup {
        StatusPopup::Battery => 0,
        StatusPopup::Wifi => 1,
        StatusPopup::Control => 2,
        StatusPopup::Spotlight => 3,
        StatusPopup::Notifications => 4,
        StatusPopup::NotificationBanner => 5,
        StatusPopup::AppMenu(kind) => 6 + veyra_shell::app_menu_slot(kind),
        StatusPopup::InputSource => 6 + APP_MENU_KINDS.len(),
    }
}

pub(crate) fn status_popup_name(popup: StatusPopup) -> &'static str {
    match popup {
        StatusPopup::Battery => "battery",
        StatusPopup::Wifi => "wifi",
        StatusPopup::Control => "control",
        StatusPopup::Spotlight => "spotlight",
        StatusPopup::Notifications => "notifications",
        StatusPopup::NotificationBanner => "notification banner",
        StatusPopup::InputSource => "input source",
        StatusPopup::AppMenu(kind) => match kind {
            AppMenuKind::System => "system menu",
            AppMenuKind::App => "app menu",
            AppMenuKind::File => "file menu",
            AppMenuKind::View => "view menu",
            AppMenuKind::Go => "go menu",
            AppMenuKind::Window => "window menu",
            AppMenuKind::Help => "help menu",
        },
    }
}

#[derive(Clone, Copy)]
struct ControlHoverFade {
    from: [u8; 2],
    target: [u8; 2],
    started: Instant,
}
impl ControlHoverFade {
    const DURATION: Duration = Duration::from_millis(300);
    fn sample(self, now: Instant) -> [u8; 2] {
        let t = (now.saturating_duration_since(self.started).as_secs_f64()
            / Self::DURATION.as_secs_f64())
        .clamp(0., 1.);
        // Opacity only; the measured thumb and rail geometry remain fixed.
        let t = t * t * (3. - 2. * t);
        std::array::from_fn(|i| {
            (f64::from(self.from[i]) + (f64::from(self.target[i]) - f64::from(self.from[i])) * t)
                .round() as u8
        })
    }
}
fn verified_wifi_display_label(wifi: &veyra_ui::network_ipc::WifiSnapshot) -> Option<&str> {
    use veyra_ui::network_ipc::RadioState;
    if wifi.enabled != Some(true) || wifi.state != RadioState::Connected {
        return None;
    }
    let key = wifi.current?;
    let label = wifi
        .networks
        .as_ref()?
        .iter()
        .find(|row| row.active && row.key == key)?
        .label
        .as_str();
    // Only a verified active AP label; no guessed name or stale cached row.
    (!label.is_empty()&&label.len()<=128&&label.chars().all(|ch|
        !ch.is_control()&&!matches!(ch,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))).then_some(label)
}
// Keep the actual broker failure independently. Only this popup invocation
// can display its own failed action, and a successful same-control readback
// clears it. An old completion can't change the new popup's status.
fn control_popup_outcome(
    current: Option<veyra_shell::ControlKind>,
    open_session: u64,
    originating_session: Option<u64>,
    kind: Option<veyra_shell::ControlKind>,
    failed: bool,
) -> Option<veyra_shell::ControlKind> {
    if originating_session != Some(open_session) {
        return current;
    }
    if failed {
        kind
    } else if current == kind {
        None
    } else {
        current
    }
}
#[derive(Default)]
struct StatusMenu {
    regions: StatusRegions,
    input_menu: input_menu_runtime::Interaction,
    open: Option<StatusPopup>,
    activating: Option<StatusPopup>,
    app_menu_hover: Option<usize>,
    app_menu_pressed: Option<usize>,
    files_action_pressed: Option<(Window, Availability)>,
    window_action_pressed: Option<Window>,
    intercepted: BTreeSet<u32>,
    control_pressed: Option<(veyra_shell::ControlKind, ShellRect, u64)>,
    control_popup_session: u64,
    control_popup_error: Option<veyra_shell::ControlKind>,
    control_hover: [u8; 2],
    control_hover_presented: [u8; 2],
    control_hover_fade: Option<ControlHoverFade>,
    esc_pressed: bool,
    spotlight_view: veyra_shell::SpotlightView,
    spotlight_targets: Vec<SpotlightTarget>,
    spotlight_missing_pins: Vec<String>,
    spotlight_revision: u64,
    spotlight_row_pressed: Option<(u64, usize)>,
    spotlight_pin_pressed: Option<(u64, usize, SpotlightPin)>,
    spotlight_presented: Option<(u64, usize, veyra_shell::Layout)>,
    spotlight_keys: BTreeSet<u32>,
    spotlight_close_pressed: bool,
    notifications: NotificationView,
    notification_pressed: Option<NotificationPick>,
    notification_demo: bool,
    notification_history: History,
    live_notifications: LiveNotificationCenter,
    notification_revision: u64,
    notification_presented: Option<(u64, veyra_shell::Layout)>,
    notification_presented_hover: Option<u32>,
    banner: Option<BannerTimer>,
    banner_pressed: Option<BannerAction>,
    banner_presented: Option<PresentedBanner>,
    banner_invalidated: bool,
    motion: Option<(MotionKind, NotificationMotion)>,
    presented_motion: Option<MotionFrame>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NotificationPick {
    Demo(NotificationAction),
    Live(LiveNotificationAction, u64),
}

const BANNER_LIFETIME: Duration = Duration::from_millis(8500);

#[derive(Clone, Copy, PartialEq, Eq)]
enum BannerAction {
    OpenCenter,
    Close,
    Activate(LiveNotificationAction),
}

#[derive(Clone, Copy)]
struct PresentedBanner {
    id: u32,
    layout: veyra_shell::Layout,
    bounds: ShellRect,
    offset_x: i32,
    hovered: bool,
}

struct BannerTimer {
    // The local visual deadline does not alter the sender's protocol TTL.
    deadline: Option<Instant>,
    id: Option<u32>,
    hovered: bool,
    persistent: bool,
}

impl BannerTimer {
    fn new(now: Instant) -> Self {
        Self {
            deadline: Some(now + BANNER_LIFETIME),
            id: None,
            hovered: false,
            persistent: false,
        }
    }

    fn set_persistent(&mut self, persistent: bool, now: Instant) {
        self.persistent = persistent;
        self.deadline = (!persistent && !self.hovered).then(|| now + BANNER_LIFETIME);
    }

    fn set_hovered(&mut self, hovered: bool, now: Instant) -> bool {
        if hovered == self.hovered {
            return false;
        }
        self.hovered = hovered;
        self.deadline = (!hovered && !self.persistent).then(|| now + BANNER_LIFETIME);
        true
    }

    fn expired(&self, now: Instant) -> bool {
        self.deadline.is_some_and(|deadline| deadline <= now)
    }
}

struct ExternalWindow {
    window: Window,
    id: String,
    process: external_dock::Process,
    launch: external_dock::Process,
    uid: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DockContextTarget {
    Native(DesktopApp),
    External(String),
    System(veyra_shell::DockSystemItem),
}

#[derive(Clone, PartialEq, Eq)]
enum DockMenuAction {
    Open,
    Focus(Window),
    Options,
    SetHidden { windows: Vec<Window>, hidden: bool },
    ShowAllWindows(Vec<Window>),
    Pin,
    Unpin,
    CloseWindows(Vec<Window>),
    QuitNative(u32),
}

impl DockMenuAction {
    fn row_kind(&self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Focus(_) => "window",
            Self::Options => "options",
            Self::ShowAllWindows(_) => "overview",
            Self::SetHidden { hidden: true, .. } => "hide",
            Self::SetHidden { hidden: false, .. } => "show",
            Self::Pin => "pin",
            Self::Unpin => "unpin",
            Self::CloseWindows(_) => "close",
            Self::QuitNative(_) => "quit",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DockMenuAddress {
    Main(usize),
    Submenu(usize),
}

#[derive(Default, PartialEq, Eq)]
struct DockMenuSection {
    rows: Vec<veyra_shell::DockMenuRow>,
    actions: Vec<Option<DockMenuAction>>,
}

impl DockMenuSection {
    fn item(&mut self, label: impl Into<String>, checked: bool, action: Option<DockMenuAction>) {
        self.rows
            .push(veyra_shell::DockMenuRow::Item(veyra_shell::DockMenuItem {
                label: label.into(),
                enabled: action.is_some(),
                checked,
            }));
        self.actions.push(action);
    }

    fn separator(&mut self) {
        self.rows.push(veyra_shell::DockMenuRow::Separator);
        self.actions.push(None);
    }

    fn options(&mut self, label: &str) {
        self.rows.push(veyra_shell::DockMenuRow::Submenu(
            veyra_shell::DockMenuItem {
                label: label.into(),
                enabled: true,
                checked: false,
            },
        ));
        self.actions.push(Some(DockMenuAction::Options));
    }
}

struct DockContext {
    target: DockContextTarget,
    revision: u64,
    generation: u64,
    view: veyra_shell::DockMenuView,
    actions: Vec<Option<DockMenuAction>>,
    options: DockMenuSection,
    downloads: Option<crate::downloads_stack::Snapshot>,
}

impl DockContext {
    fn action(&self, address: DockMenuAddress) -> Option<&DockMenuAction> {
        match address {
            DockMenuAddress::Main(index) => self.actions.get(index)?.as_ref(),
            DockMenuAddress::Submenu(index) => {
                self.view.submenu.as_ref()?;
                self.options.actions.get(index)?.as_ref()
            }
        }
    }
}

fn dock_menu_crossing(main: ShellRect, sub: ShellRect, x: f64, y: f64) -> bool {
    let x0 = f64::from(main.x);
    let x1 = x0 + f64::from(main.width);
    let sx0 = f64::from(sub.x);
    let sx1 = sx0 + f64::from(sub.width);
    let y0 = f64::from(sub.y);
    let y1 = y0 + f64::from(sub.height);
    if sx0 >= x1 {
        x >= x1 - 12. && x < sx0 + 12. && y >= y0 - 14. && y < y1 + 14.
    } else if sx1 <= x0 {
        x >= sx1 - 12. && x < x0 + 12. && y >= y0 - 14. && y < y1 + 14.
    } else {
        // The compact fallback may put the child immediately above/below.
        let my0 = f64::from(main.y);
        let my1 = my0 + f64::from(main.height);
        x >= sx0
            && x < sx1
            && if y1 <= my0 {
                y >= y1 - 12. && y < my0 + 12.
            } else {
                y0 >= my1 && y >= my1 - 12. && y < y0 + 12.
            }
    }
}

struct DockDrag {
    source: String,
    revision: u64,
    origin: Point<f64, Logical>,
    layout: veyra_shell::Layout,
    active: bool,
    destination: Option<String>,
    removing: bool,
}

pub struct State {
    display_handle: DisplayHandle,
    compositor: CompositorState,
    xdg: XdgShellState,
    _xdg_decoration: XdgDecorationState,
    shm: ShmState,
    seats: SeatState<Self>,
    data_device: DataDeviceState,
    files_dnd_source: Option<(
        smithay::reexports::wayland_server::protocol::wl_data_source::WlDataSource,
        bool,
    )>,
    seat: Seat<Self>,
    output: Output,
    output_global: GlobalId,
    retired_output_globals: Vec<(GlobalId,Instant)>,
    output_layout: Option<crate::output_layout::OutputLayout>,
    output_modes: Vec<(veyra_ui::display_ipc::DisplayPlacement,Size<i32,Physical>,i32)>,
    secondary_outputs: BTreeMap<u32,(Output,GlobalId)>,
    popups: PopupManager,
    xdg_popups: xdg_popup_runtime::Runtime,
    pub(crate) popup_scene_revision: u64,
    pub tiles: Vec<Tile>,
    pub dirty: bool,
    workspace_overlay: Option<workspace_overlay::Overlay>,
    spaces: crate::spaces::Spaces<Window>,
    session: Option<session_runtime::Session>,
    session_gate: session_modal::SessionGate,
    pub(crate) native_policy: Option<crate::native_session::Policy>,
    pub(crate) native_login_screen:bool,
    native_resume_offset: Option<i64>,
    input_sources: input_sources_runtime::Runtime,
    session_end: session_end_runtime::Controller,
    space_slide: Option<spaces_runtime::SpaceSlide>,
    workspace_pressed: Option<workspace_overlay::Pick>,
    workspace_buttons: BTreeSet<u32>,
    workspace_keys: BTreeSet<u32>,
    workspace_shift_keys: BTreeSet<u32>,
    pub running: bool,
    pointer_pos: Point<f64, Logical>,
    client_cursor_icon: winit::window::CursorIcon,
    _cursor_shapes: smithay::wayland::cursor_shape::CursorShapeManagerState,
    pub scale: f64,
    extent: Size<i32, Logical>,
    focus: Option<Window>,
    drag: Option<(Window, Point<f64, Logical>)>,
    resize_grab: Option<ResizeGrab>,
    resize_intercepted_buttons: BTreeSet<u32>,
    sequence: i32,
    title_clicks: TitleClicks<Window>,
    drag_consumes_button: bool,
    decoration_pressed: Option<(Window, ChromeHit, Rectangle<i32, Logical>)>,
    decoration_hover: Option<(Window, ChromeHit)>,
    decoration_intercepted: BTreeSet<u32>,
    desktop: Option<Desktop>,
    dock_hover_enabled: bool,
    dock_preferences: veyra_ui::dock_preferences::Preferences,
    dock_trash: veyra_shell::TrashAvailability,
    dock_factors: [f32; DesktopApp::COUNT],
    external_dock_factors: [f32; MAX_EXTERNAL_DOCK_SLOTS],
    external_dock: ExternalDock,
    external_windows: Vec<ExternalWindow>,
    external_request: u64,
    external_lookup: Option<(u64, AppEntry, bool)>,
    external_pin_drop: Option<(u64, String)>,
    dock_store: Option<dock_persistence::Monitor>,
    dock_restoring: bool,
    dock_restore_request: Option<u64>,
    dock_saved_order: Vec<String>,
    dock_save_revision: u64,
    dock_save_failed: bool,
    dock_context: Option<DockContext>,
    dock_context_generation: u64,
    dock_context_presented: Option<(u64, veyra_shell::Layout)>,
    dock_context_pressed: Option<(u64, DockMenuAddress)>,
    dock_context_intercepted: BTreeSet<u32>,
    dock_drag: Option<DockDrag>,
    spotlight_external_opening: Option<(u64, AppEntry, Option<veyra_shell::NotificationIcon>)>,
    presented_dock: Option<(veyra_shell::Layout, u64)>,
    status_menu: StatusMenu,
    system_controls: Option<SystemControls>,
    notification_service: Option<notification_service::Monitor>,
    notification_preferences: Preferences,
    notification_prefs_session: Option<NotificationPrefsSession>,
    spotlight: Option<spotlight_search::Monitor>,
    spotlight_launch: Option<u64>,
    control_data: veyra_shell::ControlPopupData,
    control_pending: Option<control_ipc_runtime::PendingControl>,
    control_slider: Option<control_ipc_runtime::ActiveSlider>,
    control_sequence: u64,
    control_ipc: veyra_ui::system_control_ipc::Snapshot,
    display_request: Option<(u32,u64,veyra_ui::display_ipc::DisplayRequest)>,
    control_worker_revision: u64,
    control_interest_mask: u8,
    control_wait_mask: u8,
    control_wait_ticket: u64,
    control_peer_pid: Option<u32>,
    control_pair_answered: Option<u64>,
    control_retry: Option<(Instant, u8)>,
    control_trace: bool,
    arrange_popup: ArrangePopup,
    window_transitions: Vec<WindowTransition>,
    dock_launches: crate::dock_launch::Launches,
    animated_window_regions: Vec<Rectangle<i32, Logical>>,
    animation_intercepted_buttons: BTreeSet<u32>,
}
impl State {
    pub fn new(dh: &DisplayHandle) -> Result<Self, Box<dyn std::error::Error>> {
        let mut seats = SeatState::new();
        let mut seat = seats.new_wl_seat(dh, "veyra-seat");
        seat.add_keyboard(Default::default(), 200, 25)?;
        seat.add_pointer();
        let output = Output::new(
            "VEYRA-NESTED-1".into(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Veyra".into(),
                model: "Nested Wayland".into(),
            },
        );
        let output_global=output.create_global::<Self>(dh);
        Ok(Self {
            display_handle: dh.clone(),
            compositor: CompositorState::new::<Self>(dh),
            xdg: XdgShellState::new::<Self>(dh),
            _xdg_decoration: XdgDecorationState::new::<Self>(dh),
            shm: ShmState::new::<Self>(dh, vec![]),
            seats,
            seat,
            output,
            output_global,
            retired_output_globals:Vec::new(),
            output_layout: None,
            output_modes: Vec::new(),
            secondary_outputs: BTreeMap::new(),
            popups: PopupManager::default(),
            xdg_popups: Default::default(),
            popup_scene_revision: 0,
            data_device: DataDeviceState::new::<Self>(dh),
            files_dnd_source: None,
            tiles: Vec::new(),
            dirty: true,
            workspace_overlay: None,
            spaces: Default::default(),
            session: None,
            session_gate: session_modal::SessionGate::default(),
            native_policy: None,
            native_login_screen:false,
            native_resume_offset: None,
            input_sources: input_sources_runtime::Runtime::default(),
            session_end: session_end_runtime::Controller::default(),
            space_slide: None,
            workspace_pressed: None,
            workspace_buttons: BTreeSet::new(),
            workspace_keys: BTreeSet::new(),
            workspace_shift_keys: BTreeSet::new(),
            running: true,
            pointer_pos: (0., 0.).into(),
            client_cursor_icon: winit::window::CursorIcon::Default,
            _cursor_shapes: smithay::wayland::cursor_shape::CursorShapeManagerState::new::<Self>(dh),
            scale: 1.,
            extent: (1, 1).into(),
            focus: None,
            drag: None,
            resize_grab: None,
            resize_intercepted_buttons: BTreeSet::new(),
            sequence: 0,
            title_clicks: TitleClicks::default(),
            drag_consumes_button: false,
            decoration_pressed: None,
            decoration_hover: None,
            decoration_intercepted: BTreeSet::new(),
            desktop: None,
            dock_hover_enabled: false,
            dock_preferences: veyra_ui::dock_preferences::Preferences::default(),
            dock_trash: veyra_shell::TrashAvailability::Unknown,
            dock_factors: [1.; DesktopApp::COUNT],
            external_dock_factors: [1.; MAX_EXTERNAL_DOCK_SLOTS],
            external_dock: ExternalDock::default(),
            external_windows: Vec::new(),
            external_request: 0,
            external_lookup: None,
            external_pin_drop: None,
            dock_store: None,
            dock_restoring: false,
            dock_restore_request: None,
            dock_saved_order: Vec::new(),
            dock_save_revision: 0,
            dock_save_failed: false,
            dock_context: None,
            dock_context_generation: 0,
            dock_context_presented: None,
            dock_context_pressed: None,
            dock_context_intercepted: BTreeSet::new(),
            dock_drag: None,
            spotlight_external_opening: None,
            presented_dock: None,
            status_menu: StatusMenu::default(),
            system_controls: None,
            notification_service: None,
            notification_preferences: Preferences::default(),
            notification_prefs_session: None,
            spotlight: None,
            spotlight_launch: None,
            control_data: Default::default(),
            control_pending: None,
            control_slider: None,
            control_sequence: 0,
            control_ipc: Default::default(),
            display_request: None,
            control_worker_revision: 0,
            control_interest_mask: 0,
            control_wait_mask: 0,
            control_wait_ticket: 0,
            control_peer_pid: None,
            control_pair_answered: None,
            control_retry: None,
            control_trace: std::env::var("VEYRA_SYSTEM_CONTROLS_TRACE").as_deref() == Ok("1"),
            arrange_popup: ArrangePopup::default(),
            window_transitions: Vec::new(),
            dock_launches: Default::default(),
            animated_window_regions: Vec::new(),
            animation_intercepted_buttons: BTreeSet::new(),
        })
    }
    pub fn resize(&mut self, size: Size<i32, Physical>, scale: f64) {
        self.resize_with_refresh(size, scale, 60_000);
    }
    pub(crate) fn resize_with_refresh(&mut self, size: Size<i32, Physical>, scale: f64, refresh: i32) {
        if size.w == 0 || size.h == 0 {
            return;
        }
        self.cancel_slider_active();
        if self.space_slide_due() {
            self.finish_space_slide(SERIAL_COUNTER.next_serial(), 0);
        }
        if self.workspace_modal() {
            self.cancel_workspace();
            self.restore_workspace_keyboard(SERIAL_COUNTER.next_serial());
        }
        self.close_dock_context();
        self.cancel_dock_drag();
        self.set_status_regions([(None, None); STATUS_REGION_COUNT]);
        self.scale = scale.max(1.);
        self.extent = (
            (size.w as f64 / self.scale).round() as i32,
            (size.h as f64 / self.scale).round() as i32,
        )
            .into();
        if self.output_layout.is_some() {
            self.dirty = true;
            return;
        }
        let mode = Mode {
            size,
            refresh,
        };
        self.output.change_current_state(
            Some(mode),
            Some(Transform::Normal),
            Some(Scale::Fractional(self.scale)),
            Some((0, 0).into()),
        );
        self.output.set_preferred(mode);
        let (min_y, max_y) = self.move_y_bounds();
        let extent = self.extent;
        let workspace = self.maximized_placement();
        for tile in &mut self.tiles {
            let mode = tile.requested_mode();
            if mode == WindowMode::Fullscreen {
                Self::request_placement(
                    tile,
                    Placement {
                        pos: (0, 0).into(),
                        size: extent,
                    },
                    mode,
                    None,
                );
            } else if mode != WindowMode::Normal {
                let target = tile.content_placement(Self::arranged_placement(workspace, mode));
                if mode == WindowMode::Fill || tile.size_bounds().permits(target.size) {
                    Self::request_placement(tile, target, mode, None);
                } else if let Some(mut normal) = tile.normal_placement {
                    normal.pos = Self::clamp_tile_origin(tile, extent, normal.pos, min_y, max_y);
                    Self::request_placement(tile, normal, WindowMode::Normal, None);
                }
            } else {
                tile.pos = Self::clamp_tile_origin(tile, extent, tile.pos, min_y, max_y);
                let pending_pos = tile.pending_placement.map(|pending| {
                    Self::clamp_tile_origin(tile, extent, pending.placement.pos, min_y, max_y)
                });
                if let Some((pending, pos)) = tile.pending_placement.as_mut().zip(pending_pos) {
                    pending.placement.pos = pos;
                }
            }
        }
        self.dirty = true;
        if self.session_input_blocked() {
            self.trace_session_geometry();
        }
    }
    /// Apply a real selected scanout layout. The primary shell keeps its local
    /// dimensions; additional output globals advertise their own origin/mode.
    pub(crate) fn reconcile_output_layout(&mut self, heads: &[(veyra_ui::display_ipc::DisplayPlacement,Size<i32,Physical>,i32)]) -> Result<(),Box<dyn std::error::Error>> {
        use crate::output_layout::{OutputLayout, OutputSpec};
        if heads.is_empty() { return Ok(()); }
        let specs:Vec<_>=heads.iter().map(|&(p,physical,_)|(OutputSpec{id:p.config.output,physical,scale_percent:p.config.scale_percent},(p.x,p.y).into())).collect();
        let next=OutputLayout::new(&specs,heads[0].0.config.output)?;
        if next.primary().logical.loc!=(0,0).into(){return Err("Primary logical output must start at origin".into());}
        let primary=next.primary();
        let scale=f64::from(primary.spec.scale_percent)/100.;
        if self.output_layout.as_ref()==Some(&next) && self.output_modes==heads{
            if self.extent!=primary.logical.size||self.scale!=scale{
                self.resize_with_refresh(primary.spec.physical,scale,heads[0].2);
            }
            return Ok(());
        }
        let old=self.output_layout.clone();
        if self.extent!=primary.logical.size||self.scale!=scale{
            self.resize_with_refresh(primary.spec.physical,scale,heads[0].2);
        }
        let old_primary=old.as_ref().map(|l|l.primary().spec.id);
        if old_primary!=Some(primary.spec.id){
            // A primary designation does not destroy a surviving wl_output.
            // Transfer its existing global and retain the old one as a secondary
            // until topology reconciliation determines whether it remains visible.
            let (output,global)=self.secondary_outputs.remove(&primary.spec.id).unwrap_or_else(||{
                let output=Output::new(format!("VEYRA-DISPLAY-{}",primary.spec.id),PhysicalProperties{
                    size:(0,0).into(),subpixel:Subpixel::Unknown,make:"Veyra".into(),model:"Native display".into()
                });
                let global=output.create_global::<Self>(&self.display_handle);
                (output,global)
            });
            let previous_global=std::mem::replace(&mut self.output_global,global);
            let previous_output=std::mem::replace(&mut self.output,output);
            if let Some(id)=old_primary{
                self.secondary_outputs.insert(id,(previous_output,previous_global));
            }else{
                self.display_handle.disable_global::<Self>(previous_global.clone());
                self.retired_output_globals.push((previous_global,Instant::now()+Duration::from_secs(3)));
            }
        }
        let primary_mode=Mode{size:primary.spec.physical,refresh:heads[0].2};
        self.output.change_current_state(Some(primary_mode),Some(Transform::Normal),Some(Scale::Fractional(scale)),Some(primary.logical.loc));
        self.output.set_preferred(primary_mode);
        // Stop captured movement when its coordinate topology changes. Do
        // not drop keyboard focus: that would erroneously cancel mode trials.
        self.drag=None;
        self.finish_edge_resize(SERIAL_COUNTER.next_serial(),0);
        self.close_dock_context();
        self.cancel_dock_drag();
        self.dismiss_xdg_grab(SERIAL_COUNTER.next_serial(),0);
        self.set_status_open(None);
        let vanished:Vec<_>=self.secondary_outputs.keys().copied().filter(|&id|next.get(id).is_none()).collect();
        for id in vanished {
            if let Some((output,global))=self.secondary_outputs.remove(&id) {
                for tile in &self.tiles { tile.window.output_leave(&output); }
                self.display_handle.disable_global::<Self>(global.clone());
                // Clients may still be binding the just-removed registry
                // entry. Delay actual destruction to avoid protocol errors.
                self.retired_output_globals.push((global,Instant::now()+Duration::from_secs(3)));
            }
        }
        for head in next.outputs().iter().skip(1) {
            let (output,_)=self.secondary_outputs.entry(head.spec.id).or_insert_with(||{
                let out=Output::new(format!("VEYRA-DISPLAY-{}",head.spec.id),PhysicalProperties{
                    size:(0,0).into(),subpixel:Subpixel::Unknown,make:"Veyra".into(),model:"Native display".into()
                });
                let global=out.create_global::<Self>(&self.display_handle);
                (out,global)
            });
            let refresh=heads.iter().find(|(p,_,_)|p.config.output==head.spec.id).map(|h|h.2).ok_or("Missing native output timing")?;
            let mode=Mode{size:head.spec.physical,refresh};
            output.change_current_state(Some(mode),Some(Transform::Normal),Some(Scale::Fractional(f64::from(head.spec.scale_percent)/100.)),Some(head.logical.loc));
            output.set_preferred(mode);
        }
        let primary_work=self.maximized_placement();
        let primary_id=next.primary().spec.id;
        if let Some(old)=old.as_ref() {
            for tile in &mut self.tiles {
                if let Some(normal)=tile.normal_placement.as_mut(){
                    *normal=Self::remap_saved_placement(*normal,old,&next,primary_work).0;
                }
                if let Some(saved)=tile.fullscreen_return.as_mut(){
                    saved.remap(old,&next,primary_work);
                }
                let outer=tile.outer_geometry_rect();
                let from=old.for_window(outer);
                let to=next.get(from.spec.id).unwrap_or_else(||next.for_window(outer));
                if from.logical==to.logical && from.spec.id==to.spec.id
                    && (from.spec.id==old.primary().spec.id)==(to.spec.id==primary_id){continue;}
                let work=if to.spec.id==primary_id {primary_work} else {Placement{pos:to.logical.loc,size:to.logical.size}};
                let mode=tile.requested_mode();
                if mode==WindowMode::Fullscreen {
                    Self::request_placement(tile,Placement{pos:to.logical.loc,size:to.logical.size},mode,None);
                } else if mode!=WindowMode::Normal {
                    let target=tile.content_placement(Self::arranged_placement(work,mode));
                    if mode==WindowMode::Fill||tile.size_bounds().permits(target.size) {
                        Self::request_placement(tile,target,mode,None);
                    } else {
                        tile.pending_placement=None;
                        tile.mode=WindowMode::Normal;
                        let target=Self::relocate_output_origin(tile,outer,from.logical,to.logical,work);
                        Self::request_placement(tile,Placement{pos:target,size:tile.window.geometry().size},WindowMode::Normal,None);
                    }
                } else {
                    let target=Self::relocate_output_origin(tile,outer,from.logical,to.logical,work);
                    let delta=target-tile.pos;
                    tile.pos=target;
                    if let Some(pending)=tile.pending_placement.as_mut(){pending.placement.pos+=delta;}
                }
            }
        }
        let pointed=old.as_ref().and_then(|l|l.at(self.pointer_pos)).and_then(|old_head|
            next.get(old_head.spec.id).map(|new_head|self.pointer_pos-old_head.logical.loc.to_f64()+new_head.logical.loc.to_f64()))
            .unwrap_or(self.pointer_pos);
        self.pointer_pos=next.project_pointer(pointed).unwrap_or((0.,0.).into());
        self.output_modes=heads.to_vec();
        self.output_layout=Some(next);
        self.sync_output_membership();
        self.refresh_pointer_focus(SERIAL_COUNTER.next_serial(),0);
        self.dirty=true;
        Ok(())
    }

    fn remap_saved_placement(saved:Placement,old:&crate::output_layout::OutputLayout,next:&crate::output_layout::OutputLayout,primary_work:Placement)->(Placement,Size<i32,Logical>){
        let rect=Rectangle::new(saved.pos,saved.size);
        let from=old.for_window(rect);
        let to=next.get(from.spec.id).unwrap_or_else(||next.for_window(rect));
        if from.logical==to.logical&&from.spec.id==to.spec.id
            &&(from.spec.id==old.primary().spec.id)==(to.spec.id==next.primary().spec.id){
            return (saved,to.logical.size);
        }
        let work=if to.spec.id==next.primary().spec.id{primary_work}else{Placement{pos:to.logical.loc,size:to.logical.size}};
        let wanted=to.logical.loc+saved.pos-from.logical.loc;
        let x=wanted.x.clamp(work.pos.x,(work.pos.x+work.size.w-saved.size.w.min(work.size.w)).max(work.pos.x));
        let y=wanted.y.clamp(work.pos.y,(work.pos.y+work.size.h-saved.size.h.min(work.size.h)).max(work.pos.y));
        (Placement{pos:(x,y).into(),size:saved.size},to.logical.size)
    }
    fn relocate_output_origin(tile:&Tile,outer:Rectangle<i32,Logical>,from:Rectangle<i32,Logical>,to:Rectangle<i32,Logical>,work:Placement)->Point<i32,Logical>{
        let desired=to.loc+outer.loc-from.loc;
        let end=work.pos+Point::<i32,Logical>::from((work.size.w,work.size.h));
        let x=desired.x.clamp(work.pos.x,(end.x-outer.size.w.min(work.size.w).max(1)).max(work.pos.x));
        let y=desired.y.clamp(work.pos.y,(end.y-outer.size.h.min(work.size.h).max(1)).max(work.pos.y));
        tile.pos+Point::<i32,Logical>::from((x-outer.loc.x,y-outer.loc.y))
    }

    pub(crate) fn output_layout(&self)->Option<&crate::output_layout::OutputLayout>{self.output_layout.as_ref()}

    pub(crate) fn sync_output_membership(&self) {
        let Some(layout)=self.output_layout.as_ref() else{return};
        for tile in &self.tiles {
            let mut bbox=tile.window.bbox_with_popups();
            bbox.loc+=tile.pos;
            for placement in layout.outputs() {
                let output=if placement.spec.id==layout.primary().spec.id {&self.output} else {
                    let Some((output,_))=self.secondary_outputs.get(&placement.spec.id) else{continue}; output
                };
                if self.tile_visible_on_output(tile,placement.logical.loc) && let Some(mut overlap)=bbox.intersection(placement.logical) {
                    overlap.loc-=tile.pos;
                    tile.window.output_enter(output,overlap);
                } else {
                    tile.window.output_leave(output);
                }
            }
        }
    }
    fn window_output_rect(&self,tile:&Tile)->Rectangle<i32,Logical>{
        self.output_layout.as_ref().map_or(Rectangle::from_size(self.extent),|l|l.for_window(tile.outer_geometry_rect()).logical)
    }
    fn workspace_for_tile(&self,tile:&Tile)->Placement {
        let rect=self.window_output_rect(tile);
        if rect.loc==(0,0).into(){self.maximized_placement()}else{Placement{pos:rect.loc,size:rect.size}}
    }
    fn pointer_output_origin(&self)->Point<i32,Logical>{
        self.output_layout.as_ref().and_then(|l|l.at(self.pointer_pos)).map_or((0,0).into(),|p|p.logical.loc)
    }
    pub(crate) fn fullscreen_owner_on_output(&self,origin:Point<i32,Logical>)->Option<&Window>{
        if let Some(owner)=self.fullscreen_owner(){
            if self.tiles.iter().find(|t|&t.window==owner).is_some_and(|t|self.window_output_rect(t).loc==origin){
                return Some(owner);
            }
        }
        if !self.output_layout.as_ref().is_some_and(|l|l.outputs().len()>1){return None;}
        let layout=self.output_layout.as_ref().unwrap();
        let viewport=layout.outputs().iter().find(|p|p.logical.loc==origin)?.logical;
        let tile=self.tiles.iter().rev().find(|t|self.tile_visible(t)&&t.outer_geometry_rect().intersection(viewport).is_some())?;
        if tile.mode==WindowMode::Fullscreen&&self.window_output_rect(tile).loc==origin{Some(&tile.window)}else{None}
    }
    pub(crate) fn tile_visible_on_output(&self,tile:&Tile,origin:Point<i32,Logical>)->bool {
        self.tile_visible(tile)&&self.fullscreen_owner_on_output(origin).is_none_or(|w|self.fullscreen_member(&tile.window,w))
    }
    pub(crate) fn tile_present_on_any_output(&self,tile:&Tile)->bool{
        let Some(layout)=self.output_layout.as_ref()else{return self.tile_frame_visible(tile);};
        let mut bbox=tile.window.bbox_with_popups();bbox.loc+=tile.pos;
        layout.outputs().iter().any(|p|self.tile_visible_on_output(tile,p.logical.loc)&&bbox.intersection(p.logical).is_some())
    }
    pub(crate) fn pointer_on_primary(&self)->bool {self.pointer_output_origin()==(0,0).into()}
    pub(crate) fn clamp_modal_pointer_to_primary(&mut self){
        if self.output_layout.is_some() {
            self.pointer_pos=crate::display_backend::relative_pointer_position(self.pointer_pos,(0.,0.).into(),self.extent).unwrap_or((0.,0.).into());
        }
    }

    pub fn housekeep(&mut self) {
        let now=Instant::now();
        self.retired_output_globals.retain(|(global,until)|{
            if now>=*until{self.display_handle.remove_global::<Self>(global.clone());false}else{true}
        });
        self.popups.cleanup();
        self.reconcile_xdg_grab();
        self.validate_workspace();
        if let Some(desktop) = &mut self.desktop {
            self.dirty |= desktop.reap();
        }
        self.tick_session_end();
        if self
            .files_dnd_source
            .as_ref()
            .is_some_and(|(source, native)| {
                *native
                    && (!source.is_alive()
                        || !source
                            .client()
                            .and_then(|c| c.get_credentials(&self.display_handle).ok())
                            .is_some_and(|cred| {
                                self.desktop
                                    .as_ref()
                                    .is_some_and(|d| d.owns_files_pid(cred.pid as u32))
                            }))
            })
        {
            self.cancel_files_dnd(SERIAL_COUNTER.next_serial(), 0);
        }
        self.service_control_peer();
        self.session_screen_tick();
    }
    pub fn enable_desktop(&mut self, socket: PathBuf, legacy_two: bool) {
        self.desktop = Some(Desktop::new(socket, legacy_two));
        self.initialize_input_sources();
        self.initialize_session_auth();
        self.dirty = true;
    }
    pub fn open_files(&mut self) -> std::io::Result<()> {
        if self.session_input_blocked() {
            self.defer_session_files();
            return Ok(());
        }
        self.desktop
            .as_mut()
            .ok_or_else(|| std::io::Error::other("desktop not enabled"))?
            .launch(DesktopApp::Files)
    }
    pub fn open_settings(&mut self) -> std::io::Result<()> {
        // Always respect Veyra's nested authentication boundary. An
        // explicitly requested Settings startup is skipped while locked.
        if self.session_input_blocked() {
            return Ok(());
        }
        self.desktop
            .as_mut()
            .ok_or_else(|| std::io::Error::other("desktop not enabled"))?
            .launch(DesktopApp::Settings)
    }
    /// The installer is launched through the same verified registry used by
    /// Spotlight apps, so minimize/restore and running-state share one ID.
    pub(crate) fn open_installer(&mut self)->std::io::Result<()>{
        if self.session_input_blocked(){return Err(std::io::Error::other("Veyra session locked"));}
        let entry=AppEntry::bundled_installer()?;
        if self.external_dock.index(entry.id()).is_some(){return Ok(());}
        let id=entry.id().to_owned();
        let icon=crate::notification_icons::installer_icon();
        if !self.external_dock.insert(entry.clone(),icon,false){return Err(std::io::Error::other("installer slot unavailable"));}
        let revision=self.next_external_request();
        if !self.spotlight.as_ref().is_some_and(|m|m.launch_pinned(revision,entry)){
            self.prune_external_slots();return Err(std::io::Error::other("installer launch worker unavailable"));
        }
        if let Some(i)=self.external_dock.index(&id){self.external_dock.slots[i].pending=Some(revision);}
        self.dirty=true;Ok(())
    }
    pub(crate) fn take_window_transitions(&mut self) -> Vec<WindowTransition> {
        std::mem::take(&mut self.window_transitions)
    }

    pub(crate) fn set_window_animation_input_block(
        &mut self,
        regions: Vec<Rectangle<i32, Logical>>,
    ) {
        let was_blocked = self.animated_window_at_pointer();
        self.animated_window_regions = regions;
        if was_blocked != self.animated_window_at_pointer() {
            self.refresh_pointer_focus(SERIAL_COUNTER.next_serial(), 0);
        }
    }

    fn animated_window_at_pointer(&self) -> bool {
        self.animated_window_regions
            .iter()
            .any(|area| area.to_f64().contains(self.pointer_pos))
    }

    pub(crate) fn tile_visible(&self, tile: &Tile) -> bool {
        self.tile_in_space(tile, self.current_space())
    }

    fn successor(&self) -> Option<Window> {
        self.tiles
            .iter()
            .rev()
            .find(|tile| self.tile_visible(tile) && tile.accessory_owner.is_none())
            .map(|tile| tile.window.clone())
    }

    pub(crate) fn window_transition_app(&self, window: &Window) -> Option<DesktopApp> {
        let desktop = self.desktop.as_ref()?;
        let top = window.toplevel()?;
        DesktopApp::ALL
            .into_iter()
            .find(|app| desktop.owns_surface(*app, top.wl_surface(), &self.display_handle))
    }

    pub(crate) fn dock_minimized_windows(&self) -> [Option<Window>; DesktopApp::COUNT] {
        let mut windows = std::array::from_fn(|_| None);
        for tile in self
            .tiles
            .iter()
            .filter(|tile| tile.mapped && tile.minimized)
        {
            if let Some(app) = self.window_transition_app(&tile.window) {
                windows[app as usize] = Some(tile.window.clone());
            }
        }
        windows
    }

    fn desktop_window(&self, app: DesktopApp) -> Option<Window> {
        let desktop = self.desktop.as_ref()?;
        self.tiles
            .iter()
            .rev()
            .filter(|tile| tile.mapped)
            .find_map(|tile| {
                let top = tile.window.toplevel()?;
                desktop
                    .owns_surface(app, top.wl_surface(), &self.display_handle)
                    .then(|| tile.window.clone())
            })
    }
    pub fn desktop_active_app(&self) -> Option<DesktopApp> {
        let focused = self.focus.as_ref()?;
        let desktop = self.desktop.as_ref()?;
        let top = focused.toplevel()?;
        DesktopApp::ALL
            .into_iter()
            .find(|app| desktop.owns_surface(*app, top.wl_surface(), &self.display_handle))
    }

    /// Only the shell-launched Files client's actually mapped main surface
    /// can confer the special role on its genuine xdg_toplevel child.
    fn files_progress_parent(&self, top: &ToplevelSurface) -> Option<&Tile> {
        let desktop = self.desktop.as_ref()?;
        let child = top.wl_surface();
        if !matches_toplevel_app_id(child, FILES_PROGRESS_APP_ID) {
            return None;
        }
        let client = child.client()?;
        let parent = top.parent()?;
        if parent == *child || parent.client().as_ref() != Some(&client) {
            return None;
        }
        self.tiles.iter().find(|tile| {
            tile.mapped
                && tile
                    .window
                    .toplevel()
                    .is_some_and(|owner| owner.wl_surface() == &parent)
                && desktop.owns_surface(DesktopApp::Files, &parent, &self.display_handle)
        })
    }

    /// Position only a real transient, or a grossly oversize additional surface
    /// from the exact live process of a verified application. A GTK chooser may
    /// arrive on a second Wayland connection with set_parent(NULL); no parent,
    /// focus privilege, metadata identity or workspace link is inferred from that.
    fn fit_new_external_dialog(&mut self, window: &Window) {
        let Some(top) = window.toplevel() else { return };
        let child = top.wl_surface();
        let Some(client) = child.client() else { return };
        let Some(idx) = self.tiles.iter().position(|t| &t.window == window) else {
            return;
        };
        let tile = &self.tiles[idx];
        if self.desktop.is_none()
            || self.window_transition_app(window).is_some()
            || tile.requested_mode() != WindowMode::Normal
            || tile.pending_placement.is_some()
        {
            return;
        }
        let parent_tile=top.parent().filter(|parent|parent!=child&&parent.client().as_ref()==Some(&client)).and_then(|parent|
            self.tiles.iter().find(|other|other.mapped&&other.window.toplevel().is_some_and(|p|p.wl_surface()==&parent)));
        let actual_parent=parent_tile.is_some();
        let work = parent_tile.map_or_else(||self.workspace_for_tile(tile),|parent|self.workspace_for_tile(parent));
        let bounds = Rectangle::new(work.pos, work.size);
        let outer = tile.outer_geometry_rect();
        if !actual_parent {
            if outer.size.w <= work.size.w || outer.size.h <= work.size.h {
                return;
            }
            let Ok(peer) = client.get_credentials(&self.display_handle) else {
                return;
            };
            let Ok(pid) = u32::try_from(peer.pid) else {
                return;
            };
            if !self.external_windows.iter().any(|bound| {
                &bound.window != window
                    && bound.uid == peer.uid
                    && bound.process.pid == pid
                    && self
                        .external_dock
                        .index(&bound.id)
                        .and_then(|i| self.external_dock.slots[i].launch.as_ref())
                        .is_some_and(|launch| {
                            external_dock::still_matches(bound.process, bound.uid, launch)
                        })
            }) {
                return;
            }
        }
        let (at, target) = dialog_fit(outer, bounds, tile.outer_size_bounds());
        let delta = at - outer.loc;
        let header = tile.header_height();
        let tile = &mut self.tiles[idx];
        tile.pos += delta;
        if let Some(s) = target {
            // One request on first buffer only. Respect client minima, no scale,
            // resize/maximize states, hot loop, or fabricated parent.
            top.with_pending_state(|state| state.size = Some((s.w, (s.h - header).max(1)).into()));
            top.send_pending_configure();
        }
        if self.banner_trace() && (delta != (0, 0).into() || target.is_some()) {
            let size = target.unwrap_or(outer.size);
            eprintln!(
                "window external fit child={actual_parent} at={},{} size={}x{} requested={}",
                at.x,
                at.y,
                size.w,
                size.h,
                target.is_some()
            );
        }
    }

    fn place_files_progress(&mut self, window: &Window) -> bool {
        let Some(owner) = window
            .toplevel()
            .and_then(|top| self.files_progress_parent(top))
        else {
            return false;
        };
        let owner_window = owner.window.clone();
        let layout = self.dock_layout();
        let output=self.window_output_rect(owner);
        let primary=output.loc==(0,0).into();
        let owner_local=owner.pos-output.loc;
        let local = files_progress_position(
            (owner_local.x, owner_local.y),
            owner.window.geometry().size.w,
            window.geometry().size,
            output.size,
            if primary{layout.bar().height as i32}else{0},
            if primary{layout.dock().y}else{output.size.h},
        );
        let pos=(local.0+output.loc.x,local.1+output.loc.y);
        if let Some(idx) = self.tiles.iter().position(|tile| &tile.window == window) {
            let mut tile = self.tiles.remove(idx);
            tile.pos = pos.into();
            tile.accessory_owner = Some(owner_window.clone());
            self.spaces.assign(tile.window.clone(), Some(&owner_window));
            // Keep the progress accessory above its parent, without jumping
            // above an unrelated window that the user has since activated.
            let insert_at = self
                .tiles
                .iter()
                .position(|tile| tile.window == owner_window)
                .map_or(self.tiles.len(), |idx| idx + 1);
            self.tiles.insert(insert_at, tile);
            if self.desktop.as_ref().is_some_and(|desktop| desktop.trace) {
                eprintln!(
                    "files progress mapped {},{} keyboard-owner={}",
                    pos.0,
                    pos.1,
                    self.focus.as_ref() == Some(&owner_window),
                );
            }
        }
        true
    }

    fn active_files_window(&self) -> Option<Window> {
        let focused = self.focus.as_ref()?;
        let desktop = self.desktop.as_ref()?;
        let pid = desktop.files_menu_pid()?;
        let top = focused.toplevel()?;
        let surface = top.wl_surface();
        let actual = surface
            .client()?
            .get_credentials(&self.display_handle)
            .ok()?
            .pid as u32;
        (actual == pid
            && desktop.owns_surface(DesktopApp::Files, surface, &self.display_handle)
            && self
                .tiles
                .iter()
                .any(|tile| &tile.window == focused && self.tile_visible(tile)))
        .then(|| focused.clone())
    }

    pub fn file_menu_availability(&self) -> Option<veyra_shell::FileMenuAvailability> {
        self.active_files_window()?;
        let current = self.desktop.as_ref()?.files_menu_availability();
        Some(veyra_shell::FileMenuAvailability {
            new_folder: current.is_some_and(|data| data.create),
            rename: current.is_some_and(|data| data.rename),
            show_copy_progress: current.is_some_and(|data| data.show_copy_progress),
        })
    }

    pub fn files_menu_pid(&self) -> Option<u32> {
        self.desktop.as_ref()?.files_menu_pid()
    }

    pub fn files_menu_watch(&self) -> std::io::Result<Option<std::os::fd::OwnedFd>> {
        self.desktop
            .as_ref()
            .map_or(Ok(None), Desktop::files_menu_watch)
    }

    pub fn drain_files_menu(&mut self) {
        if self.desktop.as_mut().is_some_and(Desktop::drain_files_menu) {
            self.update_app_menu_hover();
            self.dirty = true;
        }
    }

    fn window_command_target(&self) -> Option<Window> {
        let window = self.focus.as_ref()?;
        let app = self.window_transition_app(window)?;
        self.dock_layout()
            .dock_apps()
            .contains(&app)
            .then_some(())?;
        self.tiles
            .iter()
            .any(|tile| {
                &tile.window == window && tile.accessory_owner.is_none() && self.tile_visible(tile)
            })
            .then(|| window.clone())
    }

    pub(crate) fn window_commands_available(&self) -> bool {
        self.window_command_target().is_some()
    }

    fn dispatch_window_action(&mut self, row: usize, pressed: Option<Window>) {
        let Some(window) = pressed else { return };
        // Revalidate both identity and ownership at release. A client can
        // disappear while the pointer is held over the shell's menu.
        if let Some(desktop) = &mut self.desktop {
            self.dirty |= desktop.reap();
        }
        if self.status_open() != Some(StatusPopup::AppMenu(AppMenuKind::Window))
            || self.window_command_target().as_ref() != Some(&window)
        {
            return;
        }
        let name = match row {
            veyra_shell::WINDOW_MINIMIZE_ROW => {
                let Some(top) = window.toplevel() else { return };
                self.minimize_window(top);
                "minimize"
            }
            veyra_shell::WINDOW_TOGGLE_MAXIMIZED_ROW => {
                if !self.toggle_window_maximized(&window) {
                    return;
                }
                "toggle-maximized"
            }
            _ => return,
        };
        if self.desktop.as_ref().is_some_and(|desktop| desktop.trace) {
            eprintln!("desktop window menu action={name}");
        }
    }

    fn dispatch_files_action(&mut self, row: usize, pressed: Option<(Window, Availability)>) {
        let Some(StatusPopup::AppMenu(kind)) = self.status_open() else {
            return;
        };
        let Some((window, availability)) = pressed else {
            return;
        };
        // Pointer release can be delivered before the loop's normal
        // child reap, even when the tracked process is already a zombie.
        if let Some(desktop) = &mut self.desktop {
            self.dirty |= desktop.reap();
        }
        if self.active_files_window() != Some(window) {
            return;
        }
        let action = match kind {
            AppMenuKind::File => match veyra_shell::file_menu_item(row, true) {
                Some(veyra_shell::FileMenuItem::NewFolder) => FilesAction::NewFolder,
                Some(veyra_shell::FileMenuItem::Rename) => FilesAction::Rename,
                _ => return,
            },
            AppMenuKind::Window if row == veyra_shell::WINDOW_COPY_PROGRESS_ROW => {
                FilesAction::ShowCopyProgress
            }
            _ => return,
        };
        if let Some(desktop) = &mut self.desktop {
            let sent = desktop.send_files_menu(availability, action);
            if desktop.trace {
                let name = match action {
                    FilesAction::NewFolder => "new-folder",
                    FilesAction::Rename => "rename",
                    FilesAction::ShowCopyProgress => "show-copy-progress",
                };
                let popup = status_popup_name(StatusPopup::AppMenu(kind));
                eprintln!("desktop {popup} action={name} sent={sent}");
            }
            self.dirty = true;
        }
    }

    pub fn desktop_status(&self) -> Option<DesktopStatus> {
        let desktop = self.desktop.as_ref()?;
        Some(DesktopStatus {
            // Dock dots denote launched applications, not keyboard focus
            // or the presence/visibility of a particular document window.
            settings: desktop.owned(DesktopApp::Settings),
            notes: desktop.owned(DesktopApp::Notes),
            files: desktop.owned(DesktopApp::Files),
            monitor: desktop.owned(DesktopApp::Monitor),
            dock_badges: self.notification_badges(),
            trash: self.dock_trash,
        })
    }

    pub(crate) fn set_dock_trash(&mut self, status: veyra_shell::TrashAvailability) {
        if self.dock_trash != status {
            self.dock_trash = status;
            self.dirty = true;
            if self.banner_trace() {
                eprintln!("dock trash state={:?}", status);
            }
        }
    }

    pub fn desktop_wait_timeout(&self) -> Option<Duration> {
        let desktop = self.desktop.as_ref()?;
        (desktop.extra_reap_pending()
            || DesktopApp::ALL.into_iter().any(|app| {
                desktop.waiting_for_native_window(app) && self.desktop_window(app).is_none()
            }))
        .then(|| Duration::from_millis(200))
    }
    fn move_y_bounds(&self) -> (i32, i32) {
        if let Some(desktop) = &self.desktop {
            desktop.move_y_bounds(self.extent)
        } else {
            (0, (self.extent.h - 48).max(0))
        }
    }
    pub(crate) fn dock_preferences(&self) -> veyra_ui::dock_preferences::Preferences {
        self.dock_preferences
    }

    pub(crate) fn set_dock_preferences(
        &mut self,
        preferences: veyra_ui::dock_preferences::Preferences,
    ) {
        if self.dock_preferences != preferences {
            self.dock_preferences = preferences;
            self.dirty = true;
            if self.banner_trace() {
                eprintln!(
                    "dock preferences size={} magnification={} auto-hide={} indicators={} minimize-into-app={}",
                    preferences.size_percent,
                    preferences.magnification_percent,
                    u8::from(preferences.auto_hide),
                    u8::from(preferences.show_indicators),
                    u8::from(preferences.minimize_into_app),
                );
            }
            // A menu belongs to the last presented geometry. Do not leave a
            // stale action anchor after Dock sizing or visibility settings change.
            self.close_dock_context();
        }
    }

    pub fn dock_layout(&self) -> veyra_shell::Layout {
        static DOCK_SYSTEM_ITEMS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        self.desktop.as_ref().map_or_else(
            || veyra_shell::Layout::new(self.extent.w.max(1) as u32, self.extent.h.max(1) as u32),
            |desktop| {
                desktop
                    .layout(self.extent)
                    .with_system_items(*DOCK_SYSTEM_ITEMS.get_or_init(|| {
                        std::env::var("VEYRA_DOCK_SYSTEM_ITEMS").as_deref() != Ok("0")
                    }))
                    .with_monitor(
                        self.dock_pin_exists(DesktopApp::Monitor.app_id())
                            || desktop.owned(DesktopApp::Monitor),
                    )
                    .with_native_apps(self.native_dock_apps())
                    .with_dock_preferences(self.dock_preferences())
                    .with_minimized(
                        self.dock_minimized_windows()
                            .each_ref()
                            .map(Option::is_some),
                    )
                    .with_external_count(self.external_dock.slots.len())
            },
        )
    }

    /// A hidden Dock is requested only by the bottom edge; once showing,
    /// keep it while the pointer approaches the real icon/thumbnail band.
    /// Menus and balanced button/drag gestures hold it open independently.
    pub(crate) fn dock_visibility_target(&self, was_visible: bool) -> bool {
        if !self.dock_preferences.auto_hide || self.desktop.is_none() {
            return true;
        }
        if self.immersive() || self.workspace_modal() {
            return false;
        }
        if self.dock_pressed() || self.dock_drag.is_some() {
            return true;
        }
        if !self.dock_hover_enabled
            || self.status_open().is_some()
            || self.drag.is_some()
            || self.seat.get_pointer().is_some_and(|p| p.is_grabbed())
        {
            return false;
        }
        let p = self.pointer_pos;
        let h = f64::from(self.extent.h);
        if p.x < 0. || p.x >= f64::from(self.extent.w) || p.y < 0. || p.y >= h {
            return false;
        }
        if p.y >= h - 3. {
            return true;
        }
        let base = self.dock_layout();
        let tray = base.visual_tray_with_external(self.dock_factors, self.external_dock_factors);
        if was_visible
            && p.x >= f64::from(tray.x) - 12.
            && p.x < f64::from(tray.x) + f64::from(tray.width) + 12.
            && p.y >= f64::from(tray.y) - f64::from(base.dock_art_size()) - 12.
        {
            return true;
        }
        // During a reversal, the moving Dock itself may still be visible.
        self.presented_dock.is_some_and(|(layout, _)| {
            layout.dock().y < self.extent.h
                && layout
                    .visual_tray_with_external(self.dock_factors, self.external_dock_factors)
                    .contains(p.x, p.y)
        })
    }

    fn clamp_origin(
        extent: Size<i32, Logical>,
        pos: Point<i32, Logical>,
        min_y: i32,
        max_y: i32,
    ) -> Point<i32, Logical> {
        (
            pos.x.clamp(0, (extent.w - 96).max(0)),
            pos.y.clamp(min_y, max_y),
        )
            .into()
    }

    fn clamp_tile_origin(
        tile: &Tile,
        extent: Size<i32, Logical>,
        pos: Point<i32, Logical>,
        top: i32,
        bottom: i32,
    ) -> Point<i32, Logical> {
        let header = tile.header_height();
        if header == 0 {
            return Self::clamp_origin(extent, pos, top, bottom);
        }
        let geometry = tile.window.geometry();
        let min_y = top + header - geometry.loc.y;
        let max_y = (bottom + header - geometry.loc.y).max(min_y);
        let min_x = -geometry.loc.x;
        let max_x = (extent.w - 96).max(0) - geometry.loc.x;
        (pos.x.clamp(min_x, max_x), pos.y.clamp(min_y, max_y)).into()
    }

    fn maximized_placement(&self) -> Placement {
        let width = self.extent.w.max(1);
        let height = self.extent.h.max(1);
        let (top, bottom) = if self.desktop.is_some() {
            let layout = self.dock_layout();
            // Fill the full workspace directly below the top bar,
            // leaving only the small clear gap before the settled Dock.
            (
                (layout.bar().height as i32).min(height - 1),
                if self.dock_preferences.auto_hide {
                    height
                } else {
                    (layout.dock().y - 6).max(1)
                },
            )
        } else {
            (0, height)
        };
        Placement {
            pos: (0, top).into(),
            size: (width.min(4000), (bottom - top).clamp(1, 3000)).into(),
        }
    }

    fn arranged_placement(workspace: Placement, mode: WindowMode) -> Placement {
        let mut target = workspace;
        let split = workspace.size.w / 2;
        match mode {
            WindowMode::Left => target.size.w = split.max(1),
            WindowMode::Right => {
                target.pos.x += split;
                target.size.w = (workspace.size.w - split).max(1);
            }
            _ => {}
        }
        target
    }

    fn request_placement(
        tile: &mut Tile,
        placement: Placement,
        mode: WindowMode,
        resize: Option<ConfiguredResize>,
    ) {
        let Some(top) = tile.window.toplevel() else {
            return;
        };
        top.with_pending_state(|state| {
            state.size = (placement.size.w > 0 && placement.size.h > 0).then_some(placement.size);
            use xdg_toplevel::State as Flag;
            let tiled = matches!(mode, WindowMode::Left | WindowMode::Right);
            for (flag, on) in [
                (Flag::Fullscreen, mode == WindowMode::Fullscreen),
                (Flag::Maximized, mode == WindowMode::Fill),
                (Flag::TiledLeft, mode == WindowMode::Left),
                (Flag::TiledRight, mode == WindowMode::Right),
                (Flag::TiledTop, tiled),
                (Flag::TiledBottom, tiled),
                (Flag::Resizing, resize.is_some_and(|request| request.active)),
            ] {
                if on {
                    state.states.set(flag);
                } else {
                    state.states.unset(flag);
                }
            }
        });
        // Replies are observed only after the matching ack and commit.
        // A later resize/activation configure can coalesce with this one.
        if top.is_initial_configure_sent() {
            top.send_pending_configure();
        }
        tile.pending_placement = Some(ConfigurePlacement {
            placement,
            mode,
            resize,
        });
    }

    pub(crate) fn can_arrange_focused_window(&self, action: WindowArrange) -> bool {
        self.focus
            .as_ref()
            .is_some_and(|window| self.arrange_target(window, action).is_some())
    }

    pub(crate) fn arrange_focused_window(&mut self, action: WindowArrange) -> bool {
        let Some(window) = self.focus.clone() else {
            return false;
        };
        self.arrange_window(&window, action)
    }

    pub(crate) fn toggle_window_maximized(&mut self, window: &Window) -> bool {
        let action = if self
            .tiles
            .iter()
            .any(|tile| tile.window == *window && tile.requested_mode() == WindowMode::Fill)
        {
            WindowArrange::Restore
        } else {
            WindowArrange::Fill
        };
        self.arrange_window(window, action)
    }

    fn request_maximized(&mut self, surface: &ToplevelSurface, maximized: bool) {
        let Some(window) = self.tiles.iter().find_map(|tile| {
            tile.window
                .toplevel()
                .filter(|top| top.wl_surface() == surface.wl_surface())
                .map(|_| tile.window.clone())
        }) else {
            return;
        };
        if self
            .tiles
            .iter()
            .any(|t| t.window == window && t.requested_mode() == WindowMode::Fullscreen)
        {
            return;
        }
        self.arrange_window(
            &window,
            if maximized {
                WindowArrange::Fill
            } else {
                WindowArrange::Restore
            },
        );
    }

    fn arrange_target(
        &self,
        window: &Window,
        action: WindowArrange,
    ) -> Option<(usize, WindowMode, Placement)> {
        if self.resize_grab.is_some() {
            return None;
        }
        let index = self.tiles.iter().position(|tile| {
            &tile.window == window && self.tile_visible(tile) && tile.accessory_owner.is_none()
        })?;
        let tile = &self.tiles[index];
        let mode = WindowMode::from_arrange(action);
        if tile.requested_mode() == WindowMode::Fullscreen || mode == tile.requested_mode() {
            return None;
        }
        let placement = if mode == WindowMode::Normal {
            let mut normal = tile.normal_placement?;
            let (min_y, max_y) = self.move_y_bounds();
            if self.output_layout.is_some(){
                let layout=self.output_layout.as_ref().unwrap();
                let head=layout.for_window(Rectangle::new(normal.pos,normal.size));
                let work=if head.logical.loc==(0,0).into(){self.maximized_placement()}else{Placement{pos:head.logical.loc,size:head.logical.size}};
                normal.pos=(normal.pos.x.clamp(work.pos.x,(work.pos.x+work.size.w-normal.size.w.min(work.size.w)).max(work.pos.x)),
                            normal.pos.y.clamp(work.pos.y,(work.pos.y+work.size.h-normal.size.h.min(work.size.h)).max(work.pos.y))).into();
            }else{
                normal.pos = Self::clamp_tile_origin(tile, self.extent, normal.pos, min_y, max_y);
            }
            normal
        } else {
            let normal = tile.placement();
            let target =
                tile.content_placement(Self::arranged_placement(self.workspace_for_tile(tile), mode));
            if normal.size.w <= 0
                || normal.size.h <= 0
                || (mode != WindowMode::Fill && !tile.size_bounds().permits(target.size))
            {
                return None;
            }
            target
        };
        Some((index, mode, placement))
    }

    fn arrange_window(&mut self, window: &Window, action: WindowArrange) -> bool {
        let Some((index, mode, placement)) = self.arrange_target(window, action) else {
            return false;
        };
        let tile = &mut self.tiles[index];
        if mode != WindowMode::Normal {
            let normal = tile.placement();
            tile.normal_placement.get_or_insert(normal);
        }
        if self
            .drag
            .as_ref()
            .is_some_and(|(dragged, _)| dragged == window)
        {
            self.drag = None;
        }
        Self::request_placement(tile, placement, mode, None);
        true
    }

    fn resize_hit(&self, tile: &Tile) -> Option<ResizeEdges> {
        if tile.is_arranged_or_pending() || tile.accessory_owner.is_some() {
            return None;
        }
        window_resize::hit(
            tile.outer_geometry_rect(),
            self.pointer_pos,
            tile.outer_size_bounds(),
        )
    }

    pub(crate) fn edge_resize_cursor(&self) -> winit::window::CursorIcon {
        if self.workspace_modal() {
            return winit::window::CursorIcon::Default;
        }
        if self.dock_drag.as_ref().is_some_and(|drag| drag.active) {
            return winit::window::CursorIcon::Grabbing;
        }
        if self.dock_context.is_some() {
            return winit::window::CursorIcon::Default;
        }
        if let Some(grab) = &self.resize_grab {
            return grab.edges.cursor();
        }
        if !self.dock_hover_enabled
            || self.drag.is_some()
            || self.status_open().is_some()
            || self.departing_panel_at_pointer()
            || self.status_button_at_pointer().is_some()
            || self.banner_occludes_pointer()
            || self.dock_occludes_pointer()
            || self.animated_window_at_pointer()
            || self
                .seat
                .get_pointer()
                .is_some_and(|pointer| pointer.is_grabbed())
        {
            return winit::window::CursorIcon::Default;
        }
        let window = self
            .external_header_at_pointer()
            .map(|(window, _, _)| window)
            .or_else(|| self.under().map(|(window, _, _)| window));
        let edge = window
            .and_then(|window| self.tiles.iter().find(|tile| tile.window == window))
            .and_then(|tile| self.resize_hit(tile));
        if let Some(edge) = edge { return edge.cursor(); }
        // An app can request a named shape only while the actual pointer
        // focuses its surface. Window decorations/system UI keep ownership.
        if self.external_header_at_pointer().is_none()
            && let Some((_, surface, _)) = self.under()
            && self.seat.get_pointer().and_then(|p|p.current_focus()).as_ref() == Some(&surface)
        {
            return self.client_cursor_icon;
        }
        winit::window::CursorIcon::Default
    }

    fn begin_edge_resize(&mut self, window: &Window, serial: Serial, time: u32) -> bool {
        let Some(grab) = self
            .tiles
            .iter()
            .find(|tile| &tile.window == window)
            .and_then(|tile| {
                Some(ResizeGrab {
                    window: window.clone(),
                    initial: tile.outer_geometry_rect(),
                    pointer: self.pointer_pos,
                    edges: self.resize_hit(tile)?,
                })
            })
        else {
            return false;
        };
        self.resize_grab = Some(grab);
        self.resize_intercepted_buttons.insert(0x110);
        self.request_edge_resize(true);
        self.refresh_pointer_focus(serial, time);
        true
    }

    fn request_edge_resize(&mut self, active: bool) {
        let Some(grab) = &self.resize_grab else {
            return;
        };
        let Some(tile) = self
            .tiles
            .iter_mut()
            .find(|tile| tile.window == grab.window)
        else {
            return;
        };
        let rect = grab.edges.drag(
            grab.initial,
            self.pointer_pos - grab.pointer,
            tile.outer_size_bounds(),
        );
        let content = tile.content_placement(Placement {
            pos: rect.loc,
            size: rect.size,
        });
        if tile.pending_placement.is_some_and(|p| {
            p.placement.pos == content.pos
                && p.placement.size == content.size
                && p.resize.is_some_and(|resize| resize.active == active)
        }) {
            return;
        }
        Self::request_placement(
            tile,
            content,
            WindowMode::Normal,
            Some(ConfiguredResize {
                initial: grab.initial,
                edges: grab.edges,
                active,
            }),
        );
    }

    fn finish_edge_resize(&mut self, serial: Serial, time: u32) {
        if self.resize_grab.is_some() {
            self.request_edge_resize(false);
            self.resize_grab = None;
            self.refresh_pointer_focus(serial, time);
        }
    }

    fn dock_transition_rect(&self, app: DesktopApp) -> Rectangle<i32, Logical> {
        let layout = self.dock_layout();
        let rect = layout
            .thumbnail_with_external(app, self.dock_factors, self.external_dock_factors)
            .unwrap_or_else(|| layout.icon(app));
        Rectangle::new(
            (rect.x, rect.y).into(),
            (rect.width.max(1) as i32, rect.height.max(1) as i32).into(),
        )
    }

    fn push_window_transition(
        &mut self,
        window: &Window,
        kind: WindowTransitionKind,
        from: Rectangle<i32, Logical>,
        to: Rectangle<i32, Logical>,
    ) {
        // At most the newest intent per window in a single dispatch.
        self.window_transitions
            .retain(|intent| &intent.window != window);
        if kind == WindowTransitionKind::FirstMap
            || (from != to
                && !self
                    .tiles
                    .iter()
                    .any(|tile| &tile.window == window && tile.ssd_negotiated()))
        {
            self.window_transitions.push(WindowTransition {
                window: window.clone(),
                kind,
                from,
                to,
            });
        }
    }

    /// Only a newly mapped ordinary root toplevel, regardless of app or launch origin.
    /// Minimize/restore and repeated focus never enter this protocol-map path.
    fn consider_first_map(&mut self, window: &Window) {
        if self.workspace_modal() || self.space_slide_due() {
            return;
        }
        if let Some(rect) = self
            .tiles
            .iter()
            .find(|t| &t.window == window && self.tile_visible(t))
            .and_then(Tile::opening_rect)
        {
            self.push_window_transition(window, WindowTransitionKind::FirstMap, rect, rect);
        }
    }

    fn trace_window_state(&self, mode: &str, window: &Window, rect: Rectangle<i32, Logical>) {
        if self.desktop.as_ref().is_some_and(|desktop| desktop.trace) {
            let app = self
                .window_transition_app(window)
                .map_or("external", |app| app.app_id());
            eprintln!(
                "window state {mode} app={app} at={},{} size={}x{}",
                rect.loc.x, rect.loc.y, rect.size.w, rect.size.h,
            );
        }
    }

    fn minimize_window(&mut self, surface: &ToplevelSurface) {
        let Some(index) = self.tiles.iter().position(|tile| {
            self.tile_visible_anywhere(tile)
                && tile.accessory_owner.is_none()
                && tile
                    .window
                    .toplevel()
                    .is_some_and(|top| top.wl_surface() == surface.wl_surface())
        }) else {
            return;
        };
        let window = self.tiles[index].window.clone();
        // No minimize without a verified route back from the Dock. This also
        // prevents a detached child from being assigned a fake Dock item.
        let app = self.window_transition_app(&window);
        let external = self.external_minimize_verified(&window);
        if app.is_none() && !external
            || app.is_some_and(|app| !self.dock_layout().dock_apps().contains(&app))
        {
            return;
        }
        let from = self.tiles[index].rect();
        if self
            .resize_grab
            .as_ref()
            .is_some_and(|grab| grab.window == window)
        {
            self.finish_edge_resize(SERIAL_COUNTER.next_serial(), 0);
        }
        self.tiles[index].minimized = true;
        if let Some(app) = app
            && self.spaces.is_current(&window)
        {
            let target = self.dock_transition_rect(app);
            self.push_window_transition(&window, WindowTransitionKind::Minimize, from, target);
        }
        self.trace_window_state("minimized", &window, from);
        if self
            .drag
            .as_ref()
            .is_some_and(|(dragged, _)| dragged == &window)
        {
            self.drag = None;
        }
        let serial = SERIAL_COUNTER.next_serial();
        if self.focus.as_ref() == Some(&window) {
            self.change_focus(self.successor(), serial);
        }
        self.refresh_pointer_focus(serial, 0);
        self.dirty = true;
    }

    fn restore_window(&mut self, window: &Window, app: DesktopApp) {
        let Some(index) = self
            .tiles
            .iter()
            .position(|tile| &tile.window == window && tile.mapped && tile.minimized)
        else {
            return;
        };
        let from = self.dock_transition_rect(app);
        let to = self.tiles[index].rect();
        self.tiles[index].minimized = false;
        self.push_window_transition(window, WindowTransitionKind::Restore, from, to);
        self.trace_window_state("restored", window, to);
        self.dirty = true;
    }

    pub fn set_dock_factors(
        &mut self,
        factors: [f32; DesktopApp::COUNT],
        external: [f32; MAX_EXTERNAL_DOCK_SLOTS],
    ) {
        self.dock_factors = factors;
        self.external_dock_factors = external;
    }

    pub fn dock_presented(&mut self, layout: veyra_shell::Layout) {
        let frame = (layout, self.external_dock.revision);
        let visibility_changed = self
            .presented_dock
            .is_some_and(|(old, _)| old.dock_y_offset() != layout.dock_y_offset());
        let was_blocked = visibility_changed && self.dock_occludes_pointer();
        if self.presented_dock.is_none() || visibility_changed {
            static TRACE_VISIBILITY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if *TRACE_VISIBILITY
                .get_or_init(|| std::env::var("VEYRA_DOCK_VISIBILITY_TRACE").as_deref() == Ok("1"))
            {
                eprintln!(
                    "dock visibility offset={} tray_y={} hidden={}",
                    layout.dock_y_offset(),
                    layout.dock().y,
                    u8::from(layout.dock().y >= self.extent.h)
                );
            }
        }
        if self.presented_dock != Some(frame) && self.banner_trace() {
            let native_slots: Vec<_> = layout
                .dock_apps()
                .iter()
                .map(|app| {
                    let rect = layout.icon(*app);
                    format!(
                        "{}:{},{}",
                        app.app_id(),
                        rect.x + rect.width as i32 / 2,
                        rect.y + rect.height as i32 / 2
                    )
                })
                .collect();
            eprintln!("dock native order {}", native_slots.join(" "));
            for (index, slot) in self.external_dock.slots.iter().enumerate() {
                if let Some(rect) = layout.external_icon(index) {
                    eprintln!(
                        "dock external slot id={} index={index} center={},{}",
                        slot.entry.id(),
                        rect.x + rect.width as i32 / 2,
                        rect.y + rect.height as i32 / 2
                    );
                }
            }
            for item in veyra_shell::DockSystemItem::ALL {
                if let Some(rect) =
                    layout.system_item_rect(item, self.dock_factors, self.external_dock_factors)
                {
                    eprintln!(
                        "dock system item {:?} center={},{}",
                        item,
                        rect.x + rect.width as i32 / 2,
                        rect.y + rect.height as i32 / 2
                    );
                }
            }
        }
        self.presented_dock = Some(frame);
        if visibility_changed && was_blocked != self.dock_occludes_pointer() {
            self.refresh_pointer_focus(SERIAL_COUNTER.next_serial(), 0);
        }
    }

    // Requested only on structural revision, never allocated in the hot frame loop.
    pub(crate) fn dock_slot_ids(&self) -> Vec<String> {
        self.external_dock
            .slots
            .iter()
            .map(|s| s.entry.id().to_owned())
            .collect()
    }
    pub fn dock_revision(&self) -> u64 {
        self.external_dock.revision
    }

    fn presented_dock_hit(&self) -> Option<DockTarget> {
        if self.immersive() {
            return None;
        }
        self.desktop.as_ref()?;
        let (layout, _) = self.presented_dock?;
        if self.pointer_pos.y < 0.
            || self.pointer_pos.y >= f64::from(self.extent.h)
            || layout.dock().y >= self.extent.h
        {
            return None;
        }
        layout.visual_hit_target(
            self.pointer_pos.x,
            self.pointer_pos.y,
            self.dock_factors,
            self.external_dock_factors,
        )
    }

    fn dock_hit(&self) -> Option<DockTarget> {
        let (layout, revision) = self.presented_dock?;
        // Old or moving slots may still occlude a click, but never activate
        // a new ID or create a menu anchored to a transient vertical pose.
        if layout.dock_y_offset() != 0
            || revision != self.external_dock.revision
            || layout.base_layout() != self.dock_layout()
        {
            return None;
        }
        self.presented_dock_hit()
    }

    fn dock_occludes_pointer(&self) -> bool {
        self.presented_dock_hit().is_some()
    }

    pub fn external_dock_items(&self) -> Vec<ExternalDockItem> {
        self.external_dock
            .slots
            .iter()
            .map(|slot| {
                let id = slot.entry.id();
                let mapped = self.external_windows.iter().any(|bound| bound.id == id);
                let running = slot.running(mapped);
                let badge = if mapped {
                    self.status_menu
                        .notification_history
                        .unseen_external_badge(id, &self.notification_preferences)
                } else {
                    0
                };
                ExternalDockItem {
                    label: if slot.launch_failed && !running {
                        format!("{} · Не удалось открыть", slot.entry.name())
                    } else if self.dock_save_failed && slot.pinned {
                        format!("{} · Порядок не сохранён", slot.entry.name())
                    } else {
                        slot.entry.name().to_owned()
                    },
                    icon: slot.icon.clone(),
                    running,
                    badge,
                }
            })
            .collect()
    }

    fn external_badges(&self) -> [u8; MAX_EXTERNAL_DOCK_SLOTS] {
        std::array::from_fn(|i| {
            self.external_dock.slots.get(i).map_or(0, |slot| {
                let id = slot.entry.id();
                if self.external_windows.iter().any(|bound| bound.id == id) {
                    self.status_menu
                        .notification_history
                        .unseen_external_badge(id, &self.notification_preferences)
                } else {
                    0
                }
            })
        })
    }

    fn external_trace(&self, event: &'static str, id: &str) {
        if self.banner_trace() {
            eprintln!("dock external {event} id={id}");
        }
    }

    fn next_external_request(&mut self) -> u64 {
        self.external_request = self.external_request.wrapping_add(1);
        self.external_request
    }

    fn dock_menu_target(&self, target: DockTarget) -> Option<DockContextTarget> {
        Some(match target {
            DockTarget::Native(app) | DockTarget::Thumbnail(app) => DockContextTarget::Native(app),
            DockTarget::External(index) => DockContextTarget::External(
                self.external_dock.slots.get(index)?.entry.id().to_owned(),
            ),
            DockTarget::System(item) => DockContextTarget::System(item),
        })
    }

    fn dock_target_for(&self, target: &DockContextTarget) -> Option<DockTarget> {
        Some(match target {
            DockContextTarget::Native(app) => DockTarget::Native(*app),
            DockContextTarget::External(id) => DockTarget::External(self.external_dock.index(id)?),
            DockContextTarget::System(item) => DockTarget::System(*item),
        })
    }

    fn dock_menu_target_label(target: &DockContextTarget) -> &str {
        match target {
            DockContextTarget::Native(app) => app.app_id(),
            DockContextTarget::External(id) => id,
            DockContextTarget::System(veyra_shell::DockSystemItem::Downloads) => {
                "local.veyra.Dock.Downloads"
            }
            DockContextTarget::System(veyra_shell::DockSystemItem::Trash) => {
                "local.veyra.Dock.Trash"
            }
        }
    }

    fn dock_item_art(&self, target: DockTarget) -> Option<ShellRect> {
        let (layout, revision) = self.presented_dock?;
        (revision == self.external_dock.revision && layout.base_layout() == self.dock_layout())
            .then_some(())?;
        layout.dock_menu_anchor(target, self.dock_factors, self.external_dock_factors)
    }

    fn dock_menu_window_owned(&self, target: &DockContextTarget, window: &Window) -> bool {
        if !self
            .tiles
            .iter()
            .any(|tile| tile.window == *window && tile.mapped && tile.accessory_owner.is_none())
        {
            return false;
        }
        match target {
            DockContextTarget::Native(app) => self.window_transition_app(window) == Some(*app),
            DockContextTarget::System(_) => false,
            DockContextTarget::External(id) => {
                self.external_windows
                    .iter()
                    .any(|bound| bound.window == *window && bound.id == *id)
                    && self.external_minimize_verified(window)
                    && window
                        .toplevel()
                        .is_some_and(|top| matches_toplevel_app_id(top.wl_surface(), id))
            }
        }
    }

    fn dock_menu_windows(&self, target: &DockContextTarget) -> Vec<Window> {
        self.tiles
            .iter()
            .rev()
            .filter(|tile| self.dock_menu_window_owned(target, &tile.window))
            .map(|tile| tile.window.clone())
            .collect()
    }

    /// App-wide hiding is compositor-only and distinct from minimizing each
    /// window. The exact clicked list is qualified again at invocation; a
    /// hidden app keeps protocol, saved geometry, and minimized thumbnails.
    fn set_dock_windows_hidden(
        &mut self,
        target: &DockContextTarget,
        windows: &[Window],
        hidden: bool,
        serial: Serial,
    ) -> bool {
        let eligible = windows
            .iter()
            .filter(|window| self.dock_menu_window_owned(target, window))
            .cloned()
            .collect::<Vec<_>>();
        let mut changed = false;
        let mut hides_focus = false;
        let mut show_focus = None;
        for window in eligible {
            let Some(tile) = self.tiles.iter_mut().find(|tile| tile.window == window) else {
                continue;
            };
            if tile.minimized || tile.dock_hidden == hidden {
                continue;
            }
            tile.dock_hidden = hidden;
            changed = true;
            if hidden {
                hides_focus |= self.focus.as_ref() == Some(&window);
                self.window_transitions
                    .retain(|intent| intent.window != window);
            } else {
                show_focus.get_or_insert(window);
            }
        }
        if hides_focus {
            self.change_focus(self.successor(), serial);
        } else if let Some(window) = show_focus {
            self.focus_mapped_window(window, serial);
        }
        self.dirty |= changed;
        changed
    }

    fn show_dock_app(&mut self, target: &DockContextTarget, serial: Serial) -> bool {
        let windows = self
            .tiles
            .iter()
            .rev()
            .filter(|tile| tile.mapped && tile.dock_hidden)
            .map(|tile| tile.window.clone())
            .collect::<Vec<_>>();
        self.set_dock_windows_hidden(target, &windows, false, serial)
    }

    fn dock_menu_sections(
        &self,
        target: &DockContextTarget,
        anchor: ShellRect,
    ) -> (DockMenuSection, DockMenuSection) {
        let mut main = DockMenuSection::default();
        let mut options = DockMenuSection::default();
        if let DockContextTarget::System(item) = target {
            main.item("Открыть", false, Some(DockMenuAction::Open));
            if *item == veyra_shell::DockSystemItem::Trash {
                main.separator();
                // No permanent-delete actor exists or is authorized.
                main.item("Очистить корзину…", false, None);
            }
            return (main, options);
        }
        let windows = self.dock_menu_windows(target);
        let rows_fit =
            ((anchor.y - self.dock_layout().bar().height as i32 - 24).max(0) / 24) as usize;

        for (index, window) in windows
            .iter()
            .take(rows_fit.saturating_sub(6).clamp(1, 6))
            .enumerate()
        {
            let title = window
                .toplevel()
                .and_then(|top| {
                    with_states(top.wl_surface(), |states| {
                        states
                            .data_map
                            .get::<XdgToplevelSurfaceData>()
                            .and_then(|data| data.lock().ok())
                            .and_then(|attrs| attrs.title.as_deref().map(safe_external_title))
                    })
                })
                .filter(|title| !title.is_empty())
                .unwrap_or_else(|| format!("Окно {}", index + 1));
            main.item(
                title,
                self.focus.as_ref() == Some(window),
                Some(DockMenuAction::Focus(window.clone())),
            );
        }
        if !windows.is_empty() {
            main.separator();
        }
        match target {
            DockContextTarget::External(id) => {
                let pinned = self.dock_pin_exists(id);
                let pin = (!self.dock_restoring
                    && (pinned
                        || self.external_dock.pinned_ids().count() < MAX_EXTERNAL_DOCK_SLOTS
                            && self.external_lookup.is_none()
                            && self.external_dock.index(id).is_some_and(|index| {
                                self.external_dock.slots[index].entry.pinnable()
                            })
                            && self.spotlight.is_some()))
                .then_some(if pinned {
                    DockMenuAction::Unpin
                } else {
                    DockMenuAction::Pin
                });
                options.item(
                    if pinned && windows.is_empty() {
                        "Удалить из Dock"
                    } else {
                        "Оставить в Dock"
                    },
                    pinned && !windows.is_empty(),
                    pin,
                );
            }
            DockContextTarget::Native(app) if *app != DesktopApp::Files => {
                let pinned = self.dock_pin_exists(app.app_id());
                options.item(
                    if pinned && windows.is_empty() {
                        "Удалить из Dock"
                    } else {
                        "Оставить в Dock"
                    },
                    pinned && !windows.is_empty(),
                    (!self.dock_restoring).then_some(if pinned {
                        DockMenuAction::Unpin
                    } else {
                        DockMenuAction::Pin
                    }),
                );
            }
            DockContextTarget::System(_) => unreachable!("handled above"),
            DockContextTarget::Native(_) => {
                // Files is the foundational, fixed slot.
                options.item("Оставить в Dock", true, None);
            }
        }
        options.item("Открывать при входе", false, None);
        options.item("Показать в Finder", false, None);
        main.options("Параметры");
        main.separator();
        if windows.is_empty() {
            let action = match target {
                DockContextTarget::Native(_) => Some(DockMenuAction::Open),
                DockContextTarget::System(_) => unreachable!("handled above"),
                DockContextTarget::External(id) => self
                    .external_dock
                    .index(id)
                    .filter(|&i| {
                        !self.external_dock.slots[i].activity() && self.spotlight.is_some()
                    })
                    .map(|_| DockMenuAction::Open),
            };
            main.item("Открыть", false, action);
        } else {
            let overview_windows = windows
                .iter()
                .filter(|window| {
                    self.tiles
                        .iter()
                        .any(|tile| tile.window == **window && self.tile_visible_anywhere(tile))
                })
                .cloned()
                .collect::<Vec<_>>();
            main.item(
                "Показать все окна",
                false,
                (!overview_windows.is_empty())
                    .then_some(DockMenuAction::ShowAllWindows(overview_windows)),
            );
            let visible = windows.iter().any(|window| {
                self.tiles
                    .iter()
                    .any(|tile| tile.window == *window && !tile.minimized && !tile.dock_hidden)
            });
            let can_show = windows.iter().any(|window| {
                self.tiles
                    .iter()
                    .any(|tile| tile.window == *window && tile.dock_hidden && !tile.minimized)
            });
            let hidden = visible || !can_show;
            main.item(
                if hidden {
                    "Скрыть"
                } else {
                    "Показать"
                },
                false,
                (visible || can_show).then(|| DockMenuAction::SetHidden {
                    windows: windows.clone(),
                    hidden,
                }),
            );
            main.item(
                if windows.len() == 1 {
                    "Закрыть окно"
                } else {
                    "Закрыть все окна"
                },
                false,
                Some(DockMenuAction::CloseWindows(windows)),
            );
        }
        if let DockContextTarget::Native(app) = target
            && let Some(desktop) = self.desktop.as_ref()
            && desktop.supports_lifecycle(*app)
            && let Some(pid) = desktop.pid(*app)
        {
            main.item("Завершить", false, Some(DockMenuAction::QuitNative(pid)));
        }
        (main, options)
    }

    pub(crate) fn dock_context_view(&self) -> Option<&veyra_shell::DockMenuView> {
        self.dock_context.as_ref().map(|context| &context.view)
    }

    pub(crate) fn downloads_view(&self) -> Option<veyra_shell::DownloadsView> {
        let context = self.dock_context.as_ref()?;
        Some(
            context
                .downloads
                .as_ref()?
                .view(context.view.anchor, context.view.hovered),
        )
    }

    fn open_downloads_stack(&mut self, serial: Serial) {
        use veyra_shell::{DockSystemItem, DownloadsStatus};
        let Some(anchor) = self.dock_item_art(DockTarget::System(DockSystemItem::Downloads)) else {
            return;
        };
        self.set_status_open(None);
        self.arrange_popup.dismiss(true);
        self.dock_context_generation = self.dock_context_generation.wrapping_add(1);
        let generation = self.dock_context_generation;
        let requested = self
            .spotlight
            .as_ref()
            .is_some_and(|monitor| monitor.scan_downloads(generation));
        let snapshot = if requested {
            crate::downloads_stack::Snapshot::loading()
        } else {
            crate::downloads_stack::Snapshot::failed(DownloadsStatus::Unavailable)
        };
        self.dock_context = Some(DockContext {
            target: DockContextTarget::System(DockSystemItem::Downloads),
            revision: self.external_dock.revision,
            generation,
            view: veyra_shell::DockMenuView {
                anchor,
                rows: Vec::new(),
                hovered: None,
                submenu: None,
            },
            actions: Vec::new(),
            options: DockMenuSection::default(),
            downloads: Some(snapshot),
        });
        self.dock_context_pressed = None;
        self.dock_context_presented = None;
        self.dirty = true;
        self.trace_downloads_stack();
        self.update_external_hover();
        self.refresh_pointer_focus(serial, 0);
    }

    fn trace_downloads_stack(&self) {
        if !self.banner_trace() {
            return;
        }
        let Some(view) = self.downloads_view() else {
            return;
        };
        let layout = self.dock_layout();
        if let Some(b) = veyra_shell::downloads_bounds(&layout, &view) {
            eprintln!(
                "dock downloads open=true status={:?} count={} x={} y={} w={} h={}",
                view.status,
                view.tiles.len(),
                b.x,
                b.y,
                b.width,
                b.height
            );
            for i in 0..=veyra_shell::MAX_DOWNLOAD_TILES {
                if let Some(r) = veyra_shell::downloads_cell(&layout, &view, i) {
                    eprintln!(
                        "dock downloads cell index={i} center={},{}",
                        r.x + r.width as i32 / 2,
                        r.y + r.height as i32 / 2
                    );
                }
            }
        }
    }

    pub(crate) fn dock_context_presented(&mut self) {
        self.dock_context_presented = self
            .dock_context
            .as_ref()
            .map(|context| (context.generation, self.dock_layout()));
    }

    fn close_dock_context(&mut self) {
        if let Some(context) = self.dock_context.take() {
            self.dock_context_pressed = None;
            self.dock_context_presented = None;
            self.dirty = true;
            if self.banner_trace() {
                if context.view.submenu.is_some() {
                    eprintln!("dock submenu open=false");
                }
                if context.downloads.is_some() {
                    eprintln!("dock downloads open=false");
                }
                eprintln!("dock menu open=false");
            }
        }
    }

    fn trace_dock_menu_rows(
        layout: &veyra_shell::Layout,
        view: &veyra_shell::DockMenuView,
        actions: &[Option<DockMenuAction>],
        submenu: bool,
    ) {
        let panel = if submenu { "submenu" } else { "menu" };
        let row_bounds = if submenu {
            veyra_shell::dock_submenu_row_bounds
        } else {
            veyra_shell::dock_menu_row_bounds
        };
        for (index, action) in actions.iter().enumerate() {
            if let (Some(action), Some(rect)) = (action, row_bounds(layout, view, index)) {
                eprintln!(
                    "dock {panel} row index={index} kind={} center={},{} y={} h={}",
                    action.row_kind(),
                    rect.x + rect.width as i32 / 2,
                    rect.y + rect.height as i32 / 2,
                    rect.y,
                    rect.height
                );
            }
        }
    }

    fn open_dock_context(&mut self, target: DockTarget, serial: Serial, time: u32) {
        let Some(anchor) = self.dock_item_art(target) else {
            return;
        };
        let Some(target) = self.dock_menu_target(target) else {
            return;
        };
        let (main, options) = self.dock_menu_sections(&target, anchor);
        let view = veyra_shell::DockMenuView {
            anchor,
            rows: main.rows,
            hovered: None,
            submenu: None,
        };
        let layout = self.dock_layout();
        let Some(bounds) = veyra_shell::dock_menu_bounds(&layout, &view) else {
            return;
        };
        self.set_status_open(None);
        self.arrange_popup.dismiss(true);
        self.dock_context_generation = self.dock_context_generation.wrapping_add(1);
        if self.banner_trace() {
            eprintln!(
                "dock menu open=true id={} x={} y={} w={} h={}",
                Self::dock_menu_target_label(&target),
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height
            );
            Self::trace_dock_menu_rows(&layout, &view, &main.actions, false);
        }
        self.dock_context = Some(DockContext {
            target,
            revision: self.external_dock.revision,
            generation: self.dock_context_generation,
            view,
            actions: main.actions,
            options,
            downloads: None,
        });
        self.dock_context_pressed = None;
        self.dock_context_presented = None;
        self.dirty = true;
        self.update_external_hover();
        self.refresh_pointer_focus(serial, time);
    }

    fn mark_dock_context_changed(&mut self) {
        self.dock_context_generation = self.dock_context_generation.wrapping_add(1);
        if let Some(context) = &mut self.dock_context {
            context.generation = self.dock_context_generation;
        }
        self.dock_context_pressed = None;
        self.dock_context_presented = None;
        self.dirty = true;
    }

    fn refresh_open_dock_context(&mut self) {
        let Some(context) = &self.dock_context else {
            return;
        };
        if context.revision != self.external_dock.revision
            || self.dock_target_for(&context.target).is_none()
        {
            self.close_dock_context();
            return;
        }
        if context.downloads.is_some() {
            return;
        } // one snapshot per expansion
        let (main, options) = self.dock_menu_sections(&context.target, context.view.anchor);
        if main.rows == context.view.rows
            && main.actions == context.actions
            && options == context.options
        {
            return;
        }
        if let Some(context) = &mut self.dock_context {
            context.view.rows = main.rows;
            context.view.hovered = None;
            context.view.submenu = None;
            context.actions = main.actions;
            context.options = options;
        }
        self.mark_dock_context_changed();
    }

    fn dock_context_presented_for(&self, context: &DockContext) -> bool {
        context.revision == self.external_dock.revision
            && self.dock_context_presented == Some((context.generation, self.dock_layout()))
    }

    fn dock_context_row_at_pointer(&self) -> Option<DockMenuAddress> {
        let context = self.dock_context.as_ref()?;
        if !self.dock_context_presented_for(context) {
            return None;
        }
        let layout = self.dock_layout();
        let (x, y) = (self.pointer_pos.x, self.pointer_pos.y);
        if let Some(view) = self.downloads_view() {
            return veyra_shell::downloads_hit(&layout, &view, x, y).map(DockMenuAddress::Main);
        }
        let child_hit = veyra_shell::dock_submenu_hit(&layout, &context.view, x, y);
        if child_hit.is_some()
            || veyra_shell::dock_submenu_bounds(&layout, &context.view)
                .is_some_and(|bounds| bounds.contains(x, y))
        {
            return child_hit.map(DockMenuAddress::Submenu);
        }
        veyra_shell::dock_menu_hit(&layout, &context.view, x, y).map(DockMenuAddress::Main)
    }

    fn dock_context_open_options(&mut self, parent: usize, select_first: bool) {
        let layout = self.dock_layout();
        let trace = self.banner_trace();
        let Some(context) = &mut self.dock_context else {
            return;
        };
        if let Some(submenu) = &mut context.view.submenu
            && submenu.parent == parent
        {
            if select_first && submenu.hovered.is_none() {
                submenu.hovered = context.options.actions.iter().position(Option::is_some);
                self.dirty = true;
            }
            return;
        }
        if context.actions.get(parent).and_then(Option::as_ref) != Some(&DockMenuAction::Options) {
            return;
        }
        context.view.submenu = Some(veyra_shell::DockMenuSubmenu {
            parent,
            rows: context.options.rows.clone(),
            hovered: select_first
                .then(|| context.options.actions.iter().position(Option::is_some))
                .flatten(),
        });
        let Some(bounds) = veyra_shell::dock_submenu_bounds(&layout, &context.view) else {
            context.view.submenu = None;
            return;
        };
        context.view.hovered = Some(parent);
        if trace {
            eprintln!(
                "dock submenu open=true x={} y={} w={} h={}",
                bounds.x, bounds.y, bounds.width, bounds.height
            );
            Self::trace_dock_menu_rows(&layout, &context.view, &context.options.actions, true);
        }
        self.mark_dock_context_changed();
    }

    fn dock_context_close_options(&mut self, hovered: Option<usize>) {
        if let Some(context) = &mut self.dock_context
            && context.view.submenu.take().is_some()
        {
            context.view.hovered = hovered;
            if self.banner_trace() {
                eprintln!("dock submenu open=false");
            }
            self.mark_dock_context_changed();
        }
    }

    fn update_dock_context_hover(&mut self) {
        let Some(context) = self.dock_context.as_ref() else {
            return;
        };
        if !self.dock_context_presented_for(context) {
            return;
        }
        let layout = self.dock_layout();
        let row = self.dock_context_row_at_pointer();
        let child = context.view.submenu.as_ref().map(|submenu| submenu.parent);
        match row {
            Some(DockMenuAddress::Main(index))
                if context.actions.get(index).and_then(Option::as_ref)
                    == Some(&DockMenuAction::Options) =>
            {
                self.dock_context_open_options(index, false);
                if let Some(submenu) = self
                    .dock_context
                    .as_mut()
                    .and_then(|context| context.view.submenu.as_mut())
                {
                    self.dirty |= submenu.hovered.take().is_some();
                }
            }
            Some(DockMenuAddress::Submenu(index)) => {
                if let Some(submenu) = self
                    .dock_context
                    .as_mut()
                    .and_then(|context| context.view.submenu.as_mut())
                    && submenu.hovered != Some(index)
                {
                    submenu.hovered = Some(index);
                    self.dirty = true;
                }
            }
            _ => {
                let (x, y) = (self.pointer_pos.x, self.pointer_pos.y);
                if child.is_some()
                    && row.is_none()
                    && veyra_shell::dock_submenu_bounds(&layout, &context.view).is_some_and(|sub| {
                        sub.contains(x, y)
                            || veyra_shell::dock_menu_bounds(&layout, &context.view)
                                .is_some_and(|main| dock_menu_crossing(main, sub, x, y))
                    })
                {
                    if let Some(submenu) = self
                        .dock_context
                        .as_mut()
                        .and_then(|context| context.view.submenu.as_mut())
                    {
                        self.dirty |= submenu.hovered.take().is_some();
                    }
                    return;
                }
                let hovered = match row {
                    Some(DockMenuAddress::Main(index)) => Some(index),
                    _ => None,
                };
                if child.is_some() {
                    self.dock_context_close_options(hovered);
                } else if let Some(context) = &mut self.dock_context
                    && context.view.hovered != hovered
                {
                    context.view.hovered = hovered;
                    self.dirty = true;
                }
            }
        }
    }

    fn apply_dock_context(&mut self, address: DockMenuAddress, serial: Serial, time: u32) {
        let Some(context) = &self.dock_context else {
            return;
        };
        if !self.dock_context_presented_for(context) {
            return;
        }
        let layout = self.dock_layout();
        if let Some(snapshot) = &context.downloads {
            let DockMenuAddress::Main(i) = address else {
                return;
            };
            let Some(view) = self.downloads_view() else {
                return;
            };
            if veyra_shell::downloads_cell(&layout, &view, i).is_none() {
                return;
            }
            if i == veyra_shell::MAX_DOWNLOAD_TILES {
                self.close_dock_context();
                self.activate_system_item(veyra_shell::DockSystemItem::Downloads, serial);
                self.refresh_pointer_focus(serial, time);
                return;
            }
            if snapshot.status == veyra_shell::DownloadsStatus::Opening {
                return;
            }
            let Some((root, entry)) = snapshot.selected(i) else {
                return;
            };
            let generation = context.generation;
            let launched = self
                .spotlight
                .as_ref()
                .is_some_and(|monitor| monitor.open_download(generation, root, entry));
            if let Some(snapshot) = self
                .dock_context
                .as_mut()
                .and_then(|ctx| ctx.downloads.as_mut())
            {
                snapshot.status = if launched {
                    veyra_shell::DownloadsStatus::Opening
                } else {
                    veyra_shell::DownloadsStatus::OpenFailed
                };
            }
            self.dirty = true;
            self.trace_downloads_stack();
            return;
        }
        let bounds = match address {
            DockMenuAddress::Main(index) => {
                veyra_shell::dock_menu_row_bounds(&layout, &context.view, index)
            }
            DockMenuAddress::Submenu(index) => {
                veyra_shell::dock_submenu_row_bounds(&layout, &context.view, index)
            }
        };
        let Some(action) = context
            .action(address)
            .cloned()
            .filter(|_| bounds.is_some())
        else {
            return;
        };
        if action == DockMenuAction::Options {
            if let DockMenuAddress::Main(index) = address {
                self.dock_context_open_options(index, true);
            }
            return;
        }
        let target = context.target.clone();
        self.close_dock_context();
        let label = match action {
            DockMenuAction::Open => {
                if let Some(dock) = self.dock_target_for(&target) {
                    if let DockTarget::System(item) = dock {
                        self.activate_system_item(item, serial);
                    } else {
                        self.activate_dock_target(dock, serial);
                    }
                }
                "open"
            }
            DockMenuAction::Focus(window) if self.dock_menu_window_owned(&target, &window) => {
                if self.banner_trace()
                    && let Some(top) = window.toplevel()
                {
                    eprintln!(
                        "dock menu window surface={}",
                        top.wl_surface().id().protocol_id()
                    );
                }
                self.focus_mapped_window(window, serial);
                "focus-window"
            }
            DockMenuAction::ShowAllWindows(windows) => {
                if self.open_dock_overview(&target, &windows, serial, time) {
                    "overview"
                } else {
                    "stale"
                }
            }
            DockMenuAction::SetHidden { windows, hidden } => {
                if self.set_dock_windows_hidden(&target, &windows, hidden, serial) {
                    if hidden { "hide" } else { "show" }
                } else {
                    "stale"
                }
            }
            DockMenuAction::CloseWindows(windows) => {
                let mut sent = 0;
                for window in &windows {
                    // The row commits only the clicked frame's captured set;
                    // newly created windows never join an old close gesture.
                    if self.dock_menu_window_owned(&target, window)
                        && let Some(top) = window.toplevel()
                    {
                        top.send_close();
                        sent += 1;
                    }
                }
                if self.banner_trace() {
                    eprintln!("dock menu close windows={sent}");
                }
                "close"
            }
            DockMenuAction::QuitNative(pid) => {
                if let DockContextTarget::Native(app) = &target
                    && let Some(desktop) = self.desktop.as_mut()
                {
                    self.dirty |= desktop.reap();
                    if desktop.pid(*app) == Some(pid)
                        && desktop
                            .native_command(*app, veyra_ui::native_lifecycle::Command::Quit)
                            .is_ok()
                    {
                        "quit"
                    } else {
                        "stale"
                    }
                } else {
                    "stale"
                }
            }
            DockMenuAction::Pin => {
                if let DockContextTarget::Native(app) = &target
                    && *app != DesktopApp::Files
                    && !self.dock_restoring
                {
                    self.finish_dock_pin(app.app_id(), true);
                } else if let DockContextTarget::External(id) = &target
                    && let Some(index) = self.external_dock.index(id)
                {
                    self.request_dock_pin(self.external_dock.slots[index].entry.clone());
                }
                "pin"
            }
            DockMenuAction::Unpin => {
                if let DockContextTarget::Native(app) = &target
                    && *app != DesktopApp::Files
                    && !self.dock_restoring
                {
                    self.finish_dock_pin(app.app_id(), false);
                } else if let DockContextTarget::External(id) = &target
                    && self.dock_pin_exists(id)
                {
                    self.finish_dock_pin(id, false);
                }
                "unpin"
            }
            _ => "stale",
        };
        if self.banner_trace() {
            eprintln!(
                "dock menu action {label} id={}",
                Self::dock_menu_target_label(&target)
            );
        }
        self.refresh_pointer_focus(serial, time);
        self.dirty = true;
    }

    fn dock_context_pointer(
        &mut self,
        code: u32,
        edge: input::ButtonState,
        serial: Serial,
        time: u32,
    ) -> bool {
        if edge == input::ButtonState::Released {
            if !self.dock_context_intercepted.remove(&code) {
                return false;
            }
            if code == 0x110
                && let Some((generation, address)) = self.dock_context_pressed.take()
                && self
                    .dock_context
                    .as_ref()
                    .is_some_and(|context| context.generation == generation)
                && self.dock_context_row_at_pointer() == Some(address)
            {
                self.apply_dock_context(address, serial, time);
            }
            return true;
        }
        if let Some(context) = &self.dock_context {
            let layout = self.dock_layout();
            let over_menu = if let Some(view) = self.downloads_view() {
                veyra_shell::downloads_bounds(&layout, &view)
                    .is_some_and(|bounds| bounds.contains(self.pointer_pos.x, self.pointer_pos.y))
            } else {
                [
                    veyra_shell::dock_menu_bounds(&layout, &context.view),
                    veyra_shell::dock_submenu_bounds(&layout, &context.view),
                ]
                .into_iter()
                .flatten()
                .any(|bounds| bounds.contains(self.pointer_pos.x, self.pointer_pos.y))
            };
            self.dock_context_intercepted.insert(code);
            if code == 0x110
                && let Some(row) = self.dock_context_row_at_pointer()
            {
                self.dock_context_pressed = Some((context.generation, row));
            } else if !over_menu {
                self.close_dock_context();
                self.refresh_pointer_focus(serial, time);
            }
            return true;
        }
        if code == 0x111
            && self.status_open().is_none()
            && self.dock_occludes_pointer()
            && self.drag.is_none()
            && self.resize_grab.is_none()
            && self
                .seat
                .get_pointer()
                .is_none_or(|pointer| !pointer.is_grabbed())
        {
            self.dock_context_intercepted.insert(code);
            self.cancel_dock_drag();
            if let Some(target) = self.dock_hit() {
                self.open_dock_context(target, serial, time);
            }
            return true;
        }
        false
    }

    fn dock_context_key(&mut self, symbol: u32, serial: Serial, time: u32) {
        let Some(context) = &self.dock_context else {
            return;
        };
        if !self.dock_context_presented_for(context) {
            return;
        }
        if let Some(view) = self.downloads_view() {
            let layout = self.dock_layout();
            let step = match symbol {
                keysyms::KEY_Left => Some((-1, 0)),
                keysyms::KEY_Right => Some((1, 0)),
                keysyms::KEY_Up => Some((0, -1)),
                keysyms::KEY_Down => Some((0, 1)),
                _ => None,
            };
            if let Some((dx, dy)) = step {
                let next = veyra_shell::downloads_step(&layout, &view, dx, dy);
                if let Some(context) = &mut self.dock_context {
                    context.view.hovered = next;
                    self.dirty = true;
                }
            } else if matches!(
                symbol,
                keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_space
            ) {
                if let Some(index) = view.hovered {
                    self.apply_dock_context(DockMenuAddress::Main(index), serial, time);
                }
            }
            return;
        }
        let submenu = context.view.submenu.as_ref();
        match symbol {
            keysyms::KEY_Left => {
                if let Some(submenu) = submenu {
                    self.dock_context_close_options(Some(submenu.parent));
                }
            }
            keysyms::KEY_Right => {
                if let Some(index) = submenu
                    .map(|submenu| submenu.parent)
                    .or(context.view.hovered)
                {
                    self.dock_context_open_options(index, true);
                }
            }
            keysyms::KEY_Return | keysyms::KEY_KP_Enter => {
                if let Some(submenu) = submenu {
                    if let Some(index) = submenu.hovered {
                        self.apply_dock_context(DockMenuAddress::Submenu(index), serial, time);
                    }
                } else if let Some(index) = context.view.hovered {
                    self.apply_dock_context(DockMenuAddress::Main(index), serial, time);
                }
            }
            keysyms::KEY_Up | keysyms::KEY_Down => {
                let (actions, position) = if let Some(submenu) = submenu {
                    (&context.options.actions, submenu.hovered)
                } else {
                    (&context.actions, context.view.hovered)
                };
                let layout = self.dock_layout();
                let len = actions.len();
                if len == 0 {
                    return;
                }
                let down = symbol == keysyms::KEY_Down;
                let position = position.unwrap_or(if down { len - 1 } else { 0 });
                let next = (1..=len)
                    .map(|step| {
                        if down {
                            (position + step) % len
                        } else {
                            (position + len - step) % len
                        }
                    })
                    .find(|&index| {
                        if actions[index].is_none() {
                            return false;
                        }
                        if submenu.is_some() {
                            veyra_shell::dock_submenu_row_bounds(&layout, &context.view, index)
                        } else {
                            veyra_shell::dock_menu_row_bounds(&layout, &context.view, index)
                        }
                        .is_some()
                    });
                if let Some(context) = &mut self.dock_context {
                    if let Some(submenu) = &mut context.view.submenu {
                        submenu.hovered = next;
                    } else {
                        context.view.hovered = next;
                    }
                    self.dirty = true;
                }
            }
            _ => (),
        }
    }

    fn dock_drag_id(&self, target: DockTarget, pinned_only: bool) -> Option<String> {
        let id = match target {
            DockTarget::Native(app) => app.app_id(),
            DockTarget::External(index) => {
                let slot = self.external_dock.slots.get(index)?;
                if !slot.entry.pinnable() || pinned_only && !slot.pinned {
                    return None;
                }
                slot.entry.id()
            }
            // The right-hand shelf never accepts or starts application drags.
            _ => return None,
        };
        if pinned_only && !self.dock_pin_exists(id) {
            return None;
        }
        Some(id.to_owned())
    }

    fn arm_dock_drag(&mut self, target: DockTarget) {
        if self.dock_restoring {
            return;
        }
        let Some(source) = self.dock_drag_id(target, false) else {
            return;
        };
        self.dock_drag = Some(DockDrag {
            source,
            revision: self.external_dock.revision,
            origin: self.pointer_pos,
            layout: self.dock_layout(),
            active: false,
            destination: None,
            removing: false,
        });
    }

    fn drop_target_for(&self, source: &str) -> Option<String> {
        let destination = self.dock_drag_id(self.dock_hit()?, true)?;
        (source != DesktopApp::Files.app_id()
            && destination != DesktopApp::Files.app_id()
            && dock_persistence::native_id(source) == dock_persistence::native_id(&destination))
        .then_some(destination)
    }

    fn drag_remove_ready(&self, drag: &DockDrag) -> bool {
        // Deliberately require a substantial, upward gesture and offer an
        // explicit Remove hint first. A small miss outside the tray cancels.
        drag.source != DesktopApp::Files.app_id()
            && self.dock_pin_exists(&drag.source)
            && self.pointer_pos.y >= 0.
            && self.pointer_pos.y <= f64::from(drag.layout.dock().y) - 96.
    }

    fn update_dock_drag(&mut self) {
        let Some(drag) = &self.dock_drag else {
            return;
        };
        if drag.revision != self.external_dock.revision || drag.layout != self.dock_layout() {
            self.cancel_dock_drag();
            return;
        }
        let destination = self.drop_target_for(&drag.source);
        let removing = self.drag_remove_ready(drag);
        let was_removing = drag.removing;
        let drag = self.dock_drag.as_mut().unwrap();
        let delta = self.pointer_pos - drag.origin;
        let started = !drag.active && delta.x.hypot(delta.y) >= 6.;
        drag.active |= started;
        if drag.active
            && (started || drag.destination != destination || drag.removing != removing || removing)
        {
            drag.destination = destination;
            drag.removing = removing;
            self.dirty = true;
            if removing != was_removing {
                self.popup_scene_revision = self.popup_scene_revision.wrapping_add(1);
                if self.banner_trace() {
                    eprintln!("dock drag remove-hint={removing}");
                }
            }
        }
        if started && self.banner_trace() {
            eprintln!("dock drag start");
        }
    }

    pub(crate) fn dock_remove_hint(&self) -> Option<(i32, i32)> {
        self.dock_drag
            .as_ref()
            .filter(|drag| drag.active && drag.removing)?;
        Some((
            self.pointer_pos.x.round() as i32,
            self.pointer_pos.y.round() as i32,
        ))
    }

    pub(crate) fn dock_drop_marker(&self) -> Option<ShellRect> {
        let drag = self
            .dock_drag
            .as_ref()
            .filter(|drag| drag.active && !drag.removing)?;
        let destination = drag.destination.as_deref()?;
        if drag.source == destination {
            return None;
        }
        let (source, target, dock_target) = if dock_persistence::native_id(&drag.source) {
            let apps = drag.layout.dock_apps();
            let source = apps.iter().position(|app| app.app_id() == drag.source)?;
            let target = apps.iter().position(|app| app.app_id() == destination)?;
            (source, target, DockTarget::Native(apps[target]))
        } else {
            let source = self.external_dock.index(&drag.source)?;
            let target = self.external_dock.index(destination)?;
            (source, target, DockTarget::External(target))
        };
        let anchor = self.dock_item_art(dock_target)?;
        let x = if source < target {
            anchor.x + anchor.width as i32 + 3
        } else {
            anchor.x - 5
        };
        Some(ShellRect {
            x,
            y: anchor.y + 4,
            width: 2,
            height: anchor.height.saturating_sub(4).max(10),
        })
    }

    fn finish_dock_drag(&mut self) -> bool {
        let Some(drag) = self.dock_drag.take() else {
            return false;
        };
        let stable =
            drag.revision == self.external_dock.revision && drag.layout == self.dock_layout();
        if !drag.active && stable {
            return false;
        }
        if drag.removing {
            self.popup_scene_revision = self.popup_scene_revision.wrapping_add(1);
        }
        let result = if stable && drag.removing && self.drag_remove_ready(&drag) {
            self.finish_dock_pin(&drag.source, false);
            "remove"
        } else if stable && let Some(target) = self.drop_target_for(&drag.source) {
            if dock_persistence::native_id(&drag.source) {
                if self.reorder_native_pins(&drag.source, &target) {
                    "reorder"
                } else {
                    "cancel"
                }
            } else if self.external_dock.reorder_pinned(&drag.source, &target) {
                self.reorder_saved_pins();
                self.refresh_spotlight_pins();
                "reorder"
            } else if !self.dock_pin_exists(&drag.source)
                && let Some(index) = self.external_dock.index(&drag.source)
                && self.external_lookup.is_none()
            {
                // Ask the catalogue to revalidate this app just as with a
                // context-menu pin. Never turn a stale executable into a pin.
                let entry = self.external_dock.slots[index].entry.clone();
                self.request_dock_pin(entry);
                if let Some((request, _, true)) = &self.external_lookup {
                    self.external_pin_drop = Some((*request, target));
                    "pin"
                } else {
                    "cancel"
                }
            } else {
                "cancel"
            }
        } else {
            "cancel"
        };
        if let Some(desktop) = &mut self.desktop {
            desktop.pressed = None;
        }
        if self.banner_trace() {
            eprintln!("dock drag {result}");
        }
        self.dirty = true;
        true
    }

    fn cancel_dock_drag(&mut self) {
        if let Some(drag) = self.dock_drag.take() {
            if drag.removing {
                self.popup_scene_revision = self.popup_scene_revision.wrapping_add(1);
            }
            if let Some(desktop) = &mut self.desktop {
                desktop.pressed = None;
            }
            self.animation_intercepted_buttons.insert(0x110);
            if self.banner_trace() {
                eprintln!("dock drag cancel");
            }
            self.dirty = true;
        }
    }

    fn activate_system_item(&mut self, item: veyra_shell::DockSystemItem, serial: Serial) {
        use veyra_shell::DockSystemItem;
        use veyra_ui::native_lifecycle::Command;
        let command = match item {
            DockSystemItem::Downloads => Command::Downloads,
            DockSystemItem::Trash => Command::Trash,
        };
        if self
            .try_activate_desktop_app(DesktopApp::Files, serial)
            .is_ok()
            && let Some(desktop) = self.desktop.as_mut()
            && desktop.native_command(DesktopApp::Files, command).is_ok()
            && self.banner_trace()
        {
            eprintln!("dock system open {:?}", item);
        }
    }

    fn activate_dock_target(&mut self, target: DockTarget, serial: Serial) {
        match target {
            DockTarget::Native(app) | DockTarget::Thumbnail(app) => {
                self.activate_desktop_app(app, serial)
            }
            DockTarget::System(veyra_shell::DockSystemItem::Downloads) => {
                self.open_downloads_stack(serial)
            }
            DockTarget::System(item) => self.activate_system_item(item, serial),
            DockTarget::External(i) => {
                let Some(slot) = self.external_dock.slots.get(i) else {
                    return;
                };
                let entry = slot.entry.clone();
                if self.focus_external(entry.id(), serial) {
                    return;
                }
                let Some(index) = self.external_dock.index(entry.id()) else {
                    return;
                };
                if self.external_dock.slots[index].activity() {
                    return;
                }
                let revision = self.next_external_request();
                if self
                    .spotlight
                    .as_ref()
                    .is_some_and(|monitor| monitor.launch_pinned(revision, entry.clone()))
                {
                    self.external_dock.slots[index].pending = Some(revision);
                    self.external_dock.slots[index].launch_failed = false;
                    self.dirty = true;
                } else {
                    self.external_dock.slots[index].launch_failed = true;
                    self.external_trace("launch-unavailable", entry.id());
                    self.dirty = true;
                }
            }
        }
    }

    fn focus_external(&mut self, id: &str, serial: Serial) -> bool {
        let Some(index) = self.external_dock.index(id) else {
            return false;
        };
        if self.show_dock_app(&DockContextTarget::External(id.to_owned()), serial) {
            self.refresh_pointer_focus(serial, 0);
            self.external_trace("focus", id);
            return true;
        }
        let Some(launch) = &self.external_dock.slots[index].launch else {
            return false;
        };
        // Bindings alone have no focus semantics: their first element may
        // be the oldest document, or a separately minimized one. Read the
        // real stacking order and Space at the time of this Dock gesture.
        let candidates = self
            .external_windows
            .iter()
            .filter(|bound| bound.id == id)
            .filter_map(|bound| {
                let depth = self
                    .tiles
                    .iter()
                    .position(|tile| tile.window == bound.window && tile.mapped)?;
                let top = bound.window.toplevel()?;
                if !matches_toplevel_app_id(top.wl_surface(), id)
                    || !external_dock::still_matches(bound.process, bound.uid, launch)
                {
                    return None;
                }
                let tile = &self.tiles[depth];
                Some(external_dock::FocusCandidate {
                    depth,
                    visible: self.tile_visible_anywhere(tile),
                    current_space: self.tile_on_current_space(tile),
                    focused: self.focus.as_ref() == Some(&bound.window),
                })
            })
            .collect::<Vec<_>>();
        let Some(index) = external_dock::activation_window(&candidates) else {
            self.refresh_external_windows();
            return false;
        };
        let window = self.tiles[candidates[index].depth].window.clone();
        if !self.focus_mapped_window(window, serial) {
            return false;
        }
        self.external_trace("focus", id);
        self.dirty = true;
        true
    }

    fn refresh_external_windows(&mut self) {
        if self.external_dock.slots.is_empty() {
            return;
        }
        let before = self
            .external_windows
            .iter()
            .map(|bound| bound.id.clone())
            .collect::<BTreeSet<_>>();
        let old = std::mem::take(&mut self.external_windows);
        let mut bindings = Vec::new();
        for tile in self
            .tiles
            .iter()
            .filter(|tile| tile.mapped && tile.accessory_owner.is_none())
        {
            if bindings.len() >= 32 {
                break;
            }
            let Some(top) = tile.window.toplevel() else {
                continue;
            };
            let Some(client) = top.wl_surface().client() else {
                continue;
            };
            let Ok(credentials) = client.get_credentials(&self.display_handle) else {
                continue;
            };
            let Ok(pid) = u32::try_from(credentials.pid) else {
                continue;
            };
            // Socket ingress belongs to this nested session's own UID.
            let uid = credentials.uid;
            if uid != unsafe { libc::geteuid() } {
                continue;
            }
            for slot in &self.external_dock.slots {
                let id = slot.entry.id();
                let Some(launch) = &slot.launch else {
                    continue;
                };
                if !matches_toplevel_app_id(top.wl_surface(), id) {
                    continue;
                }
                // A verified GUI process can outlive its launcher and open
                // another document. Only an already authenticated, still
                // live Wayland connection for this exact launch generation
                // can attest a sibling. A new connection must prove lineage.
                let generation = external_dock::Process {
                    pid: launch.pid,
                    start: launch.start_time,
                };
                let existing = old.iter().find(|bound| {
                    bound.id == id
                        && bound.launch == generation
                        && bound.process.pid == pid
                        && bound.uid == uid
                        && (bound.window == tile.window
                            || bound.window.toplevel().is_some_and(|other| {
                                other.wl_surface().client().as_ref() == Some(&client)
                                    && matches_toplevel_app_id(other.wl_surface(), id)
                            }))
                });
                let process = if let Some(bound) = existing {
                    external_dock::still_matches(bound.process, uid, launch)
                        .then_some(bound.process)
                } else if !slot.exited {
                    external_dock::match_launch(pid, uid, launch)
                } else {
                    None
                };
                if let Some(process) = process {
                    bindings.push(ExternalWindow {
                        window: tile.window.clone(),
                        id: id.to_owned(),
                        process,
                        launch: generation,
                        uid,
                    });
                    break;
                }
            }
        }
        let after = bindings
            .iter()
            .map(|bound| bound.id.clone())
            .collect::<BTreeSet<_>>();
        for id in before.difference(&after) {
            self.external_trace("unmapped", id);
        }
        for id in after.difference(&before) {
            self.external_trace("mapped", id);
        }
        // A client that revokes its advertised ID must not be stranded in a hidden window.
        for tile in &mut self.tiles {
            if (tile.minimized || tile.dock_hidden)
                && old.iter().any(|bound| bound.window == tile.window)
                && !bindings.iter().any(|bound| bound.window == tile.window)
            {
                tile.minimized = false;
                tile.dock_hidden = false;
            }
        }
        self.external_windows = bindings;
        self.dirty |= before != after;
        self.prune_external_slots();
        self.refresh_open_dock_context();
    }

    fn prune_external_slots(&mut self) {
        let windows = &self.external_windows;
        if self
            .external_dock
            .prune(|id| windows.iter().any(|window| window.id == id))
        {
            self.dirty = true;
        }
    }

    pub fn dock_pressed(&self) -> bool {
        self.dock_context.is_some()
            || self
                .desktop
                .as_ref()
                .is_some_and(|desktop| desktop.pressed.is_some())
    }

    // The shader clips/feathers per window; do not switch the whole Dock
    // when a single foreground surface touches the tray.
    pub fn dock_windows(
        &self,
    ) -> impl Iterator<Item = smithay::utils::Rectangle<i32, Logical>> + '_ {
        self.tiles
            .iter()
            .filter(|tile| self.tile_visible(tile))
            .map(|tile| {
                let mut area = tile.window.bbox_with_popups();
                area.loc += tile.pos;
                area
            })
    }

    pub fn dock_motion_input(&self) -> (Option<f64>, Option<DockTarget>) {
        if self.immersive()
            || self.workspace_modal()
            || !self.dock_hover_enabled
            || self.status_open().is_some()
            || self.dock_context.is_some()
            || self.departing_panel_at_pointer()
            || self.drag.is_some()
            || self.seat.get_pointer().is_some_and(|p| p.is_grabbed())
        {
            return (None, None);
        }
        // Magnification and delayed labels are derived from a fully revealed
        // Dock. Sliding hit targets still match its actual presented layout.
        if self
            .presented_dock
            .is_some_and(|(layout, _)| layout.dock_y_offset() != 0)
        {
            return (None, None);
        }
        let hit = self.dock_hit();
        let base = self.dock_layout();
        // A roster interpolation is still the current revision. Keep hover
        // and hit-test on the actual presented tray until it settles.
        let layout = self
            .presented_dock
            .filter(|(layout, revision)| {
                *revision == self.external_dock.revision && layout.base_layout() == base
            })
            .map_or(base, |(layout, _)| layout);
        let on = hit.is_some()
            || layout
                .visual_tray_with_external(self.dock_factors, self.external_dock_factors)
                .contains(self.pointer_pos.x, self.pointer_pos.y);
        (on.then_some(self.pointer_pos.x), hit)
    }

    pub(crate) fn launch_feedback(&self, now: Instant) -> (veyra_shell::DockLaunchPose, bool) {
        self.dock_launches.frame(now, &self.external_dock.slots)
    }

    fn activate_desktop_app(&mut self, app: DesktopApp, serial: Serial) {
        if let Err(error) = self.try_activate_desktop_app(app, serial) {
            eprintln!("desktop launch app={}: {error}", app.app_id());
        }
    }

    fn try_activate_desktop_app(&mut self, app: DesktopApp, serial: Serial) -> std::io::Result<()> {
        if self.session_input_blocked() {
            return Err(std::io::Error::other("Veyra session locked"));
        }
        if self.show_dock_app(&DockContextTarget::Native(app), serial) {
            self.refresh_pointer_focus(serial, 0);
            return Ok(());
        }
        if let Some(window) = self.desktop_window(app) {
            if self.desktop.as_ref().is_some_and(|desktop| desktop.trace) {
                eprintln!("dock focus {}", app.app_id());
            }
            self.focus_mapped_window(window, serial);
            Ok(())
        } else {
            let started = self
                .desktop
                .as_mut()
                .ok_or_else(|| std::io::Error::other("desktop unavailable"))?
                .launch_if_needed(app)?;
            if started {
                if std::env::var("VEYRA_REDUCE_MOTION").as_deref() != Ok("1") {
                    self.dock_launches.native[app as usize] = Some(Instant::now());
                }
                self.dirty = true;
            } else if let Some(desktop) = self.desktop.as_mut()
                && desktop.supports_lifecycle(app)
            {
                desktop.native_command(app, veyra_ui::native_lifecycle::Command::Open)?;
            }
            Ok(())
        }
    }
    pub fn status_open(&self) -> Option<StatusPopup> {
        self.status_menu.open
    }

    pub(crate) fn spotlight_view(&self) -> &veyra_shell::SpotlightView {
        &self.status_menu.spotlight_view
    }

    pub(crate) fn install_spotlight(&mut self, monitor: spotlight_search::Monitor) {
        self.spotlight = Some(monitor);
    }

    pub(crate) fn install_dock_persistence(&mut self, monitor: dock_persistence::Monitor) {
        self.dock_store = Some(monitor);
        self.dock_restoring = true;
    }

    pub(crate) fn refresh_dock_persistence(&mut self) -> bool {
        let Some(store) = &self.dock_store else {
            return false;
        };
        let (alive, events) = store.drain();
        for event in events {
            match event {
                dock_persistence::Event::Loaded(Ok(ids)) => {
                    self.dock_saved_order = ids;
                    let external: Vec<_> = self
                        .dock_saved_order
                        .iter()
                        .filter(|id| !dock_persistence::native_id(id))
                        .cloned()
                        .collect();
                    self.dirty = true;
                    if external.is_empty() {
                        self.dock_restoring = false;
                    } else {
                        let revision = self.next_external_request();
                        if self
                            .spotlight
                            .as_ref()
                            .is_some_and(|monitor| monitor.lookup_restore(revision, external))
                        {
                            self.dock_restore_request = Some(revision);
                        } else {
                            self.dock_restoring = false;
                        }
                    }
                }
                dock_persistence::Event::Loaded(Err(_)) => {
                    // Retain the damaged/unreadable file untouched; this
                    // launch can still use session-local Dock changes.
                    self.dock_restoring = false;
                    self.dock_store = None;
                    self.dock_save_failed = true;
                    if self.banner_trace() {
                        eprintln!("dock pins load-failed");
                    }
                    self.refresh_spotlight_pins();
                    return false;
                }
                dock_persistence::Event::Saved { revision, result }
                    if revision == self.dock_save_revision =>
                {
                    self.dock_save_failed = result.is_err();
                    if self.banner_trace() {
                        eprintln!(
                            "dock pins saved={} count={}",
                            !self.dock_save_failed,
                            self.dock_saved_order.len()
                        );
                    }
                    self.dirty = true;
                }
                dock_persistence::Event::Saved { .. } => (),
            }
        }
        if !alive {
            self.dock_store = None;
            self.dock_restoring = false;
            self.dock_save_failed = true;
        }
        alive
    }

    fn persist_dock_pins(&mut self) {
        if let Some(store) = &self.dock_store {
            self.dock_save_revision = self.dock_save_revision.wrapping_add(1);
            if store
                .save(self.dock_save_revision, self.dock_saved_order.clone())
                .is_err()
            {
                self.dock_save_failed = true;
                self.dirty = true;
                if self.banner_trace() {
                    eprintln!("dock pins saved=false");
                }
            }
        }
    }

    fn restore_dock_entries(&mut self, mut resolved: spotlight_search::ResolvedApps) {
        if self.dock_restore_request != Some(resolved.revision) {
            return;
        }
        self.dock_restore_request = None;
        self.dock_restoring = false;
        for id in &self.dock_saved_order {
            if let Some(index) = resolved.entries.iter().position(|item| {
                item.entry.id() == id
                    && item.entry.pinnable()
                    && DesktopApp::ALL.iter().all(|app| app.app_id() != id)
            }) {
                let app = resolved.entries.swap_remove(index);
                self.external_dock.insert(app.entry, app.icon, true);
            }
        }
        if self.banner_trace() {
            eprintln!(
                "dock pins restored={} saved={}",
                self.external_dock.pinned_ids().count(),
                self.dock_saved_order.len()
            );
        }
        self.refresh_spotlight_pins();
        self.dirty = true;
    }

    fn native_dock_apps(&self) -> [Option<DesktopApp>; DesktopApp::COUNT - 1] {
        let mut apps = [None; DesktopApp::COUNT - 1];
        let mut n = 0;
        let mut add = |app| {
            if app != DesktopApp::Files && !apps.contains(&Some(app)) && n < apps.len() {
                apps[n] = Some(app);
                n += 1;
            }
        };
        if !dock_persistence::explicit_native_order(&self.dock_saved_order) {
            add(DesktopApp::Notes);
            add(DesktopApp::Settings);
        }
        for id in &self.dock_saved_order {
            if let Some(app) = DesktopApp::ALL.into_iter().find(|app| app.app_id() == id) {
                add(app);
            }
        }
        // An unpinned live native app remains discoverable for its actual
        // process lifespan, and vanishes only when it really quits.
        if let Some(desktop) = &self.desktop {
            for app in [DesktopApp::Notes, DesktopApp::Settings, DesktopApp::Monitor] {
                if desktop.owned(app) {
                    add(app);
                }
            }
        }
        apps
    }

    fn dock_pin_exists(&self, id: &str) -> bool {
        id == DesktopApp::Files.app_id()
            || !dock_persistence::explicit_native_order(&self.dock_saved_order)
                && (id == DesktopApp::Notes.app_id() || id == DesktopApp::Settings.app_id())
            || self.dock_saved_order.iter().any(|saved| saved == id)
    }

    fn materialize_native_order(&mut self) {
        if !dock_persistence::explicit_native_order(&self.dock_saved_order) {
            self.dock_saved_order.splice(
                0..0,
                [DesktopApp::Files, DesktopApp::Notes, DesktopApp::Settings]
                    .map(|app| app.app_id().to_owned()),
            );
        }
    }

    fn finish_dock_pin(&mut self, id: &str, pinned: bool) {
        if id == DesktopApp::Files.app_id() || self.dock_pin_exists(id) == pinned {
            return;
        }
        if id == DesktopApp::Notes.app_id() || id == DesktopApp::Settings.app_id() {
            self.materialize_native_order();
        }
        if pinned {
            if !dock_persistence::native_id(id)
                && self
                    .dock_saved_order
                    .iter()
                    .filter(|saved| !dock_persistence::native_id(saved))
                    .count()
                    >= MAX_EXTERNAL_DOCK_SLOTS
                && let Some(index) = self.dock_saved_order.iter().position(|saved| {
                    !dock_persistence::native_id(saved) && self.external_dock.index(saved).is_none()
                })
            {
                self.dock_saved_order.remove(index);
            }
            self.dock_saved_order.push(id.to_owned());
        } else {
            self.external_dock.set_pin(id, false);
            self.dock_saved_order.retain(|saved| saved != id);
            self.prune_external_slots();
        }
        self.external_trace(if pinned { "pin" } else { "unpin" }, id);
        self.persist_dock_pins();
        self.refresh_spotlight_pins();
        self.dirty = true;
    }

    fn reorder_native_pins(&mut self, source: &str, target: &str) -> bool {
        if source == target
            || source == DesktopApp::Files.app_id()
            || target == DesktopApp::Files.app_id()
            || !dock_persistence::native_id(source)
            || !dock_persistence::native_id(target)
            || !self.dock_pin_exists(target)
        {
            return false;
        }
        self.materialize_native_order();
        if !self.dock_pin_exists(source) {
            self.dock_saved_order.push(source.to_owned());
        }
        let Some(from) = self.dock_saved_order.iter().position(|id| id == source) else {
            return false;
        };
        let Some(to) = self.dock_saved_order.iter().position(|id| id == target) else {
            return false;
        };
        let item = self.dock_saved_order.remove(from);
        self.dock_saved_order.insert(to, item);
        self.persist_dock_pins();
        self.refresh_spotlight_pins();
        true
    }

    fn reorder_saved_pins(&mut self) {
        // Keep unresolved saved entries in their original slots. Reorder only
        // the visible, verified pins represented by this drag gesture.
        let order = self
            .external_dock
            .pinned_ids()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let mut ordered = order.iter();
        for saved in &mut self.dock_saved_order {
            if order.iter().any(|id| id == saved)
                && let Some(id) = ordered.next()
            {
                saved.clone_from(id);
            }
        }
        self.persist_dock_pins();
    }

    pub(crate) fn refresh_spotlight(&mut self) -> bool {
        let Some(monitor) = &self.spotlight else {
            return false;
        };
        let (alive, result, opened) = monitor.drain();
        let (downloads, download_opened) = monitor.drain_downloads();
        let (resolved, dock_opened, exits) = monitor.drain_dock();
        let restore = monitor.drain_restore();
        if !alive {
            self.spotlight = None;
            self.spotlight_launch = None;
            self.spotlight_external_opening = None;
            self.external_lookup = None;
            self.dock_restoring = false;
            self.dock_restore_request = None;
            for slot in &mut self.external_dock.slots {
                slot.pending = None;
                self.dirty |= !slot.exited && slot.launch.is_some();
                slot.exited = true;
            }
            self.prune_external_slots();
            if self.status_open() == Some(StatusPopup::Spotlight) {
                self.spotlight_failure("Поиск недоступен.");
            }
            return false;
        }
        if let Some((revision, snapshot)) = downloads
            && let Some(context) = &mut self.dock_context
            && context.generation == revision
            && context.downloads.is_some()
        {
            context.downloads = Some(snapshot);
            self.mark_dock_context_changed();
            self.trace_downloads_stack();
        }
        if let Some((revision, status)) = download_opened {
            let success = matches!(status, veyra_files::open_file::OpenStatus::Opened);
            if self.banner_trace() {
                eprintln!("dock downloads file-open success={}", u8::from(success));
            }
            if self.dock_context.as_ref().is_some_and(|context| {
                context.generation == revision && context.downloads.is_some()
            }) {
                if success {
                    self.close_dock_context();
                    self.refresh_pointer_focus(SERIAL_COUNTER.next_serial(), 0);
                } else if let Some(snapshot) = self
                    .dock_context
                    .as_mut()
                    .and_then(|ctx| ctx.downloads.as_mut())
                {
                    snapshot.status = veyra_shell::DownloadsStatus::OpenFailed;
                    self.dirty = true;
                    self.trace_downloads_stack();
                }
            }
        }
        if let Some(restore) = restore {
            self.restore_dock_entries(restore);
        }
        if let Some(resolved) = resolved
            && self
                .external_lookup
                .as_ref()
                .is_some_and(|(request, _, _)| *request == resolved.revision)
            && let Some((request, expected, pin)) = self.external_lookup.take()
        {
            let drop_target = self
                .external_pin_drop
                .take()
                .and_then(|(rev, target)| (rev == request).then_some(target));
            let candidate = resolved
                .entries
                .into_iter()
                .find(|app| app.entry == expected && app.entry.pinnable());
            if let Some(app) = candidate
                && (pin || self.external_dock.index(expected.id()).is_some())
                && self.external_dock.insert(app.entry, app.icon, pin)
            {
                if pin {
                    self.finish_dock_pin(expected.id(), true);
                    if let Some(target) = drop_target
                        && self.external_dock.reorder_pinned(expected.id(), &target)
                    {
                        self.reorder_saved_pins();
                        self.refresh_spotlight_pins();
                    }
                } else {
                    self.refresh_spotlight_pins();
                    self.dirty = true;
                }
            } else if pin {
                self.external_trace("pin-stale", expected.id());
            }
        }
        if let Some(dock_opened) = dock_opened {
            let slot = self
                .external_dock
                .slots
                .iter_mut()
                .find(|slot| slot.pending == Some(dock_opened.revision));
            if let Some(slot) = slot {
                slot.pending = None;
                let entry = slot.entry.clone();
                if let Some(launch) = dock_opened.launched {
                    self.record_external_launch(entry, launch, None);
                } else {
                    slot.launch_failed = true;
                    self.external_trace("launch-failed", entry.id());
                    self.prune_external_slots();
                    self.dirty = true;
                }
            }
        }
        if let Some(launch) = opened
            && self.spotlight_launch == Some(launch.revision)
        {
            let pending = self.spotlight_external_opening.take();
            if let Some(record) = launch.launched
                && let Some((expected, entry, icon)) = pending
                && expected == launch.revision
            {
                self.record_external_launch(entry, record, icon);
            }
            self.spotlight_launch = None;
            if self.desktop.as_ref().is_some_and(|d| d.trace) {
                eprintln!(
                    "spotlight open {}",
                    if launch.success { "success" } else { "failed" }
                );
            }
            if self.status_open() == Some(StatusPopup::Spotlight)
                && self.status_menu.spotlight_revision == launch.revision
            {
                if launch.success {
                    self.set_status_open(None);
                    self.refresh_pointer_focus(SERIAL_COUNTER.next_serial(), 0);
                } else {
                    self.spotlight_failure(launch.notice);
                }
            }
        }
        if !exits.is_empty() {
            for slot in &mut self.external_dock.slots {
                if slot
                    .launch
                    .as_ref()
                    .is_some_and(|launch| exits.contains(&(launch.pid, launch.start_time)))
                {
                    self.dirty |= !slot.exited;
                    slot.exited = true;
                }
            }
            self.refresh_external_windows();
        }
        if let Some(batch) = result
            && self.status_open() == Some(StatusPopup::Spotlight)
            && self.status_menu.spotlight_revision == batch.revision
            && self.spotlight_launch != Some(batch.revision)
        {
            let mut count = [0; 3];
            let mut rows = Vec::new();
            let mut targets = Vec::new();
            for mut search_match in batch.matches.into_iter().take(6) {
                search_match.row.pin = self.spotlight_pin_for(&search_match.target);
                count[match &search_match.target {
                    SpotlightTarget::Native(_) => 0,
                    SpotlightTarget::Application(_) => 1,
                    SpotlightTarget::File(_) => 2,
                }] += 1;
                rows.push(search_match.row);
                targets.push(search_match.target);
            }
            // Keep an explicit unpin route when an installed entry was
            // removed or changed. This retained record is not a live launch
            // grant: the worker still revalidates executable/desktop metadata.
            let query = self.status_menu.spotlight_view.query.to_lowercase();
            for slot in self.external_dock.slots.iter().filter(|slot| slot.pinned) {
                if rows.len() >= 6 {
                    break;
                }
                let searchable =
                    format!("{} {}", slot.entry.name(), slot.entry.id()).to_lowercase();
                if !query.split_whitespace().all(|word| searchable.contains(word))
                    || targets.iter().any(|target| matches!(target, SpotlightTarget::Application(entry) if entry.id() == slot.entry.id()))
                {
                    continue;
                }
                rows.push(veyra_shell::SpotlightRow {
                    name: slot.entry.name().to_owned(),
                    subtitle: if slot.launch_failed {
                        "Не удалось открыть · Закреплено"
                    } else {
                        "Закреплено в Dock"
                    }
                    .into(),
                    art: veyra_shell::SpotlightArt::App,
                    icon: slot.icon.clone(),
                    pin: Some(SpotlightPin::Unpin),
                });
                targets.push(SpotlightTarget::Application(slot.entry.clone()));
                count[1] += 1;
            }
            if self.desktop.as_ref().is_some_and(|desktop| desktop.trace) {
                eprintln!(
                    "spotlight results generation={} native={} apps={} files={} total={}",
                    batch.revision,
                    count[0],
                    count[1],
                    count[2],
                    rows.len()
                );
            }
            let menu = &mut self.status_menu;
            menu.spotlight_row_pressed = None;
            menu.spotlight_pin_pressed = None;
            menu.spotlight_presented = None;
            menu.spotlight_view.selected = 0;
            menu.spotlight_view.notice = rows.is_empty().then_some(if batch.has_root {
                "Нет совпадений в пределах поиска."
            } else {
                "Папка поиска файлов не задана."
            });
            menu.spotlight_view.rows = rows;
            menu.spotlight_targets = targets;
            self.append_unavailable_dock_pins();
            self.dirty = true;
        }
        true
    }

    pub fn notification_view(&self) -> NotificationView {
        self.status_menu.notifications
    }

    fn presented_notification_x(&self) -> i32 {
        self.status_menu.presented_motion.map_or(0, |f| f.offset_x)
    }

    fn center_exiting(&self) -> bool {
        matches!(self.status_menu.motion, Some((MotionKind::CenterExit, _)))
    }

    pub fn render_status_open(&self, now: Instant) -> Option<StatusPopup> {
        self.status_open().or_else(|| {
            (self.center_exiting() && !self.notification_motion_finished(now))
                .then_some(StatusPopup::Notifications)
        })
    }

    fn reset_notification_motion(&mut self) {
        self.status_menu.motion = None;
        self.status_menu.presented_motion = None;
    }

    fn center_travel(&self) -> Option<i32> {
        self.status_menu.regions[status_popup_index(StatusPopup::Notifications)]
            .1
            .map(|bounds| (self.extent.w - bounds.x).max(0))
    }

    fn start_notification_motion(&mut self, kind: MotionKind, now: Instant) {
        let previous = match kind {
            MotionKind::CenterExit => {
                Some(self.status_menu.presented_motion.unwrap_or(MotionFrame {
                    offset_x: 0,
                    backdrop_alpha: 255,
                }))
            }
            MotionKind::Center if self.center_exiting() => self.status_menu.presented_motion,
            _ => None,
        };
        self.reset_notification_motion();
        if std::env::var("VEYRA_REDUCE_MOTION").as_deref() == Ok("1") {
            return;
        }
        let travel = self.center_travel().unwrap_or(354);
        let slowed = cfg!(debug_assertions)
            && std::env::var("VEYRA_TEST_XVFB").as_deref() == Ok("1")
            && std::env::var("VEYRA_NOTIFICATION_MOTION_TEST_SLOW").as_deref() == Ok("1");
        let motion = match (kind, previous) {
            (MotionKind::CenterExit, Some(from)) => {
                NotificationMotion::closing_center(now, travel, from)
            }
            (MotionKind::Center, Some(from)) => {
                NotificationMotion::reopening_center(now, travel, from)
            }
            _ => NotificationMotion::new(kind, now, travel),
        }
        .with_slowdown(if slowed { 4 } else { 1 });
        self.status_menu.presented_motion = Some(motion.sample(now));
        self.status_menu.motion = Some((kind, motion));
    }

    pub fn notification_motion_frame(&self, now: Instant) -> Option<(MotionKind, MotionFrame)> {
        self.status_menu
            .motion
            .map(|(kind, motion)| (kind, motion.sample(now)))
    }

    pub fn notification_motion_finished(&self, now: Instant) -> bool {
        self.status_menu
            .motion
            .is_some_and(|(_, motion)| motion.is_finished(now))
    }

    pub fn notification_motion_presented(&mut self, frame: MotionFrame, now: Instant, time: u32) {
        let Some((kind, motion)) = self.status_menu.motion else {
            return;
        };
        let moved = self.presented_notification_x() != frame.offset_x;
        let was_over_departing_panel = self.departing_panel_at_pointer();
        self.status_menu.presented_motion = Some(frame);
        if motion.is_finished(now) {
            self.reset_notification_motion();
            if kind == MotionKind::CenterExit && self.status_open().is_none() {
                self.leave_live_notification_detail();
            }
        }
        if was_over_departing_panel != self.departing_panel_at_pointer() {
            self.refresh_pointer_focus(SERIAL_COUNTER.next_serial(), time);
        }
        // A stationary pointer can be entered or left by the moving banner.
        let hover = matches!(kind, MotionKind::Banner) && self.banner_occludes_pointer();
        if matches!(kind, MotionKind::Banner)
            && moved
            && self.notification_banner_hovered() != Some(hover)
        {
            self.update_banner_hover(hover, now);
            self.refresh_pointer_focus(SERIAL_COUNTER.next_serial(), time);
        }
    }

    pub fn enable_notification_demo(&mut self) {
        self.status_menu.notification_demo = true;
    }

    pub fn notification_demo(&self) -> bool {
        self.status_menu.notification_demo
    }

    pub fn live_notifications(&self) -> &LiveNotificationCenter {
        &self.status_menu.live_notifications
    }

    pub fn live_notification_banner(&self) -> Option<&LiveNotification> {
        self.status_menu
            .notification_history
            .card(self.status_menu.banner.as_ref()?.id?)
    }

    pub fn install_notification_service(&mut self, monitor: notification_service::Monitor) {
        self.notification_service = Some(monitor);
    }

    pub fn install_notification_prefs(&mut self, session: NotificationPrefsSession) {
        if let Some(desktop) = &mut self.desktop
            && let Some(dir) = session.prefs_path().parent()
        {
            desktop.set_notification_dir(dir.to_owned());
        }
        self.notification_prefs_session = Some(session);
        self.refresh_notification_prefs();
    }

    pub fn refresh_notification_prefs(&mut self) {
        let Some(next) = self
            .notification_prefs_session
            .as_ref()
            .and_then(|session| session.load_prefs().ok())
        else {
            return;
        };
        if next == self.notification_preferences {
            return;
        }
        let badges = self.notification_badge_state();
        self.notification_preferences = next;
        let mut closes = Vec::new();
        let permission_changed = self
            .status_menu
            .notification_history
            .enforce_permissions(&self.notification_preferences, &mut closes);
        self.close_notifications(closes);
        let presentation_changed = self
            .status_menu
            .notification_history
            .previews_and_grouping(&self.notification_preferences);
        if permission_changed || presentation_changed {
            self.refresh_notification_view();
            self.status_menu.banner_pressed = None;
            self.status_menu.banner_invalidated = true;
            self.dirty |= self.status_menu.banner.is_some();
        }
        if let Some(id) = self
            .status_menu
            .banner
            .as_ref()
            .and_then(|banner| banner.id)
        {
            let policy = self
                .status_menu
                .notification_history
                .card_policy(id, &self.notification_preferences);
            if policy.is_none_or(|policy| !policy.allow || !policy.desktop) {
                self.hide_notification_banner(Some("policy"));
            } else if let Some(banner) = &mut self.status_menu.banner
                && let Some(policy) = policy
                && banner.persistent != policy.persistent
            {
                banner.set_persistent(policy.persistent, Instant::now());
            }
        }
        self.mark_badge_change(badges);
        if self.banner_trace() {
            eprintln!("desktop notification preferences updated");
        }
    }

    fn notification_badges(&self) -> veyra_shell::DockBadges {
        self.status_menu
            .notification_history
            .dock_badges(&self.notification_preferences)
    }

    fn notification_badge_state(&self) -> (veyra_shell::DockBadges, [u8; MAX_EXTERNAL_DOCK_SLOTS]) {
        (self.notification_badges(), self.external_badges())
    }

    fn mark_badge_change(
        &mut self,
        previous: (veyra_shell::DockBadges, [u8; MAX_EXTERNAL_DOCK_SLOTS]),
    ) {
        let (badges, external) = self.notification_badge_state();
        if previous != (badges, external) {
            self.dirty = true;
            if self.banner_trace() {
                eprintln!(
                    "desktop notification badges files={} settings={} notes={}",
                    badges.count(DesktopApp::Files),
                    badges.count(DesktopApp::Settings),
                    badges.count(DesktopApp::Notes)
                );
                for (i, count) in external.into_iter().enumerate() {
                    if previous.1[i] != count
                        && let Some(slot) = self.external_dock.slots.get(i)
                    {
                        eprintln!("dock external badge id={} count={count}", slot.entry.id());
                    }
                }
            }
        }
    }

    pub fn refresh_notifications(&mut self) -> bool {
        let Some(service) = &self.notification_service else {
            return false;
        };
        let (alive, events) = service.drain();
        if !events.is_empty() {
            self.refresh_notification_prefs();
        }
        let now = Instant::now();
        let badges = self.notification_badge_state();
        let mut closes = Vec::new();
        let center_open = self.status_open() == Some(StatusPopup::Notifications);
        let revision = self.status_menu.notification_revision;
        let mut replaced_visible = false;
        for event in events {
            match event {
                notification_service::Event::Ready => {
                    self.status_menu.notification_history.online();
                }
                notification_service::Event::Notify(incoming) => {
                    if center_open
                        && self
                            .live_notifications()
                            .items
                            .iter()
                            .any(|item| item.id == incoming.id)
                    {
                        replaced_visible = true;
                    }
                    if self.status_menu.banner.as_ref().and_then(|b| b.id) == Some(incoming.id) {
                        // Same-ID replacement still invalidates any outstanding pointer press.
                        self.status_menu.banner_pressed = None;
                        self.status_menu.banner_invalidated = true;
                    }
                    if let Some(id) = incoming.desktop_id.as_deref()
                        && let Some(session) = &self.notification_prefs_session
                    {
                        let _ = session.remember(id, &incoming.app, incoming.dock_app.is_some());
                    }
                    if self.status_menu.notification_history.receive(
                        incoming,
                        now,
                        center_open,
                        &self.notification_preferences,
                        &mut closes,
                    ) {
                        crate::notification_sound::request();
                    }
                }
                notification_service::Event::Closed(id) => {
                    self.status_menu.notification_history.client_closed(id)
                }
            }
        }
        if !alive {
            self.status_menu.notification_history.offline();
            self.notification_service = None;
        }
        self.close_notifications(closes);
        self.refresh_notification_view();
        self.mark_badge_change(badges);
        if replaced_visible && self.status_menu.notification_revision == revision {
            // A new generation may carry identical pixels; an old press is
            // still not allowed to dismiss the replacement.
            self.invalidate_notification_view();
        }
        alive
    }

    fn close_notifications(&self, closes: Vec<Close>) {
        if let Some(service) = &self.notification_service {
            for (id, generation, reason) in closes {
                service.close_if_current(id, generation, reason);
            }
        }
    }

    fn refresh_notification_view(&mut self) {
        let mut next = self.status_menu.notification_history.snapshot();
        if next.detail.is_none() {
            next.hovered = self
                .live_notifications()
                .hovered
                .filter(|id| next.items.iter().any(|item| item.id == *id));
        }
        if next == self.status_menu.live_notifications {
            return;
        }
        if self.banner_trace() {
            if next.available != self.status_menu.live_notifications.available {
                eprintln!("desktop notifications service available={}", next.available);
            }
            let groups: BTreeSet<_> = next.items.iter().map(|item| item.group).collect();
            eprintln!(
                "desktop notifications history count={} groups={} dnd={}",
                next.items.len(),
                groups.len(),
                next.dnd
            );
        }
        self.status_menu.live_notifications = next;
        self.invalidate_notification_view();
    }

    fn invalidate_notification_view(&mut self) {
        self.status_menu.notification_revision =
            self.status_menu.notification_revision.wrapping_add(1);
        if self.status_open() == Some(StatusPopup::Notifications) {
            self.dirty = true;
        }
    }

    fn leave_live_notification_detail(&mut self) {
        if self.status_menu.notification_history.close_detail() {
            self.refresh_notification_view();
        }
    }

    fn refresh_live_notification_labels(&mut self, now: Instant) {
        if !self.notification_demo() && self.status_menu.notification_history.refresh_labels(now) {
            if self.banner_trace() {
                eprintln!("desktop notifications relative labels updated");
            }
            self.refresh_notification_view();
        }
    }

    pub fn notification_history_timeout(&self, now: Instant) -> Option<Duration> {
        if self.status_open().is_none()
            && !self.center_exiting()
            && self.status_menu.notification_history.has_pending()
        {
            return Some(Duration::ZERO);
        }
        let history = &self.status_menu.notification_history;
        let label = if self.status_open() == Some(StatusPopup::Notifications)
            && !self.notification_demo()
        {
            history.label_deadline()
        } else {
            None
        };
        history
            .deadline()
            .into_iter()
            .chain(label)
            .min()
            .map(|deadline| deadline.saturating_duration_since(now))
    }

    pub fn tick_notifications(&mut self, now: Instant, time: u32) {
        let mut closes = Vec::new();
        let previous = self.status_menu.banner.as_ref().and_then(|b| b.id);
        if self
            .status_menu
            .notification_history
            .expire(now, &mut closes)
        {
            self.refresh_notification_view();
        }
        if self.status_open() == Some(StatusPopup::Notifications)
            && !self.notification_demo()
            && self
                .status_menu
                .notification_history
                .label_deadline()
                .is_some_and(|deadline| deadline <= now)
        {
            self.refresh_live_notification_labels(now);
        }
        let mut changed = false;
        if let Some(id) = previous {
            match self
                .status_menu
                .notification_history
                .card_policy(id, &self.notification_preferences)
            {
                None => {
                    self.hide_notification_banner(Some("expired"));
                    changed = true;
                }
                Some(policy) if !policy.allow || !policy.desktop => {
                    self.hide_notification_banner(Some("policy"));
                    changed = true;
                }
                Some(_) => (),
            }
        }
        if self
            .status_menu
            .banner
            .as_ref()
            .is_some_and(|b| b.expired(now))
        {
            self.hide_notification_banner(Some("timeout"));
            changed = true;
        }
        if self.status_open().is_none()
            && !self.center_exiting()
            && let Some(id) = self.status_menu.notification_history.take_pending()
        {
            let policy = self
                .status_menu
                .notification_history
                .card_policy(id, &self.notification_preferences);
            if policy.is_some_and(|policy| policy.allow && policy.desktop) {
                if previous.is_some() && previous != Some(id) {
                    self.hide_notification_banner(None);
                }
                let refresh = self.status_menu.banner.as_ref().and_then(|b| b.id) == Some(id);
                let mut banner = BannerTimer::new(now);
                banner.id = Some(id);
                banner.set_persistent(policy.is_some_and(|policy| policy.persistent), now);
                if refresh && self.notification_banner_hovered() == Some(true) {
                    banner.set_hovered(true, now);
                }
                self.status_menu.banner = Some(banner);
                self.status_menu.banner_pressed = None;
                self.status_menu.banner_invalidated = true;
                if !refresh {
                    self.start_notification_motion(MotionKind::Banner, now);
                }
                if self.banner_trace() {
                    eprintln!("desktop notification banner id={id}");
                    if !refresh {
                        eprintln!("desktop notification banner open=true");
                    }
                }
                self.dirty = true;
                changed = true;
            } else {
                self.status_menu
                    .notification_history
                    .discard_transient(id, &mut closes);
            }
        }
        self.close_notifications(closes);
        if changed {
            // Banners affect only pointer hit-testing; never activate a client or change keyboard focus.
            self.refresh_pointer_focus(SERIAL_COUNTER.next_serial(), time);
        }
    }

    pub fn notification_presented(&mut self, offset_x: i32, now: Instant, time: u32) {
        let was_over = self.live_banner_at_pointer();
        self.status_menu.banner_invalidated = false;
        self.status_menu.banner_presented = self
            .status_menu
            .banner
            .as_ref()
            .and_then(|banner| banner.id)
            .and_then(|id| {
                Some(PresentedBanner {
                    id,
                    layout: self.dock_layout(),
                    offset_x,
                    bounds: self.status_menu.regions
                        [status_popup_index(StatusPopup::NotificationBanner)]
                    .1?,
                    hovered: self.notification_banner_hovered().unwrap_or(false),
                })
            });
        self.status_menu.notification_presented =
            if self.status_open() == Some(StatusPopup::Notifications) {
                Some((self.status_menu.notification_revision, self.dock_layout()))
            } else {
                None
            };
        self.status_menu.notification_presented_hover = self
            .live_notifications()
            .hovered
            .filter(|_| self.status_menu.notification_presented.is_some());
        self.update_live_notification_hover(offset_x);
        let over = self.live_banner_at_pointer();
        if self.status_menu.banner_presented.is_some() {
            self.update_banner_hover(over, now);
        }
        if was_over != over {
            self.refresh_pointer_focus(SERIAL_COUNTER.next_serial(), time);
        }
    }

    fn live_banner_at_pointer(&self) -> bool {
        let Some(banner) = self.status_menu.banner_presented else {
            return false;
        };
        banner.bounds.contains(
            self.pointer_pos.x - f64::from(banner.offset_x),
            self.pointer_pos.y,
        )
    }

    fn banner_occludes_pointer(&self) -> bool {
        if self.immersive() {
            return false;
        }
        if self.workspace_modal() {
            return false;
        }
        self.live_banner_at_pointer() || self.banner_action_at_pointer().is_some()
    }

    fn presented_live_notification_view(&self) -> std::borrow::Cow<'_, LiveNotificationCenter> {
        let view = self.live_notifications();
        let presented = self.status_menu.notification_presented_hover;
        if view.hovered == presented {
            std::borrow::Cow::Borrowed(view)
        } else {
            let mut frame = view.clone();
            frame.hovered = presented;
            std::borrow::Cow::Owned(frame)
        }
    }

    fn update_live_notification_hover(&mut self, offset_x: i32) {
        if self.status_open() != Some(StatusPopup::Notifications) || self.notification_demo() {
            return;
        }
        let layout = self.dock_layout();
        if self.status_menu.notification_presented
            != Some((self.status_menu.notification_revision, layout))
        {
            return;
        }
        let hovered = veyra_shell::live_notifications_popup_hovered(
            &layout,
            &self.presented_live_notification_view(),
            self.pointer_pos.x - f64::from(offset_x),
            self.pointer_pos.y,
        );
        if hovered != self.live_notifications().hovered {
            self.status_menu.live_notifications.hovered = hovered;
            // Named buttons may change subsequent row positions. All picks
            // still use the already submitted frame's hover geometry.
            self.dirty = true;
        }
    }

    fn notification_action_at_pointer(&self) -> Option<NotificationPick> {
        if self.status_open() != Some(StatusPopup::Notifications) {
            return None;
        }
        let layout = self.dock_layout();
        let x = self.pointer_pos.x - f64::from(self.presented_notification_x());
        let y = self.pointer_pos.y;
        if self.notification_demo() {
            return veyra_shell::notifications_popup_hit(&layout, self.notification_view(), x, y)
                .map(NotificationPick::Demo);
        }
        let revision = self.status_menu.notification_revision;
        if self.status_menu.notification_presented != Some((revision, layout)) {
            return None;
        }
        let action = veyra_shell::live_notifications_popup_hit(
            &layout,
            &self.presented_live_notification_view(),
            x,
            y,
        )?;
        let hover_target = match action {
            LiveNotificationAction::Dismiss(id) => Some(id),
            LiveNotificationAction::InvokeNamed(id, _)
                if self.live_notifications().detail.is_none() =>
            {
                Some(id)
            }
            _ => None,
        };
        if hover_target.is_some() && hover_target != self.status_menu.notification_presented_hover {
            return None;
        }
        Some(NotificationPick::Live(action, revision))
    }

    fn scroll_notifications(&mut self, amount: Option<f64>) {
        if self.notification_demo()
            || self.status_open() != Some(StatusPopup::Notifications)
            || !self.status_panel_at_pointer()
        {
            return;
        }
        let Some(amount) = amount else {
            return;
        };
        let limit = veyra_shell::live_notification_scroll_limit(
            &self.dock_layout(),
            self.live_notifications(),
        );
        let raw = self.live_notifications().offset;
        let previous = raw.min(limit);
        let next = if amount > 0.0 {
            previous.saturating_add(1).min(limit)
        } else if amount < 0.0 {
            previous.saturating_sub(1)
        } else {
            return;
        };
        if next != raw {
            self.status_menu.notification_history.set_offset(next);
            self.refresh_notification_view();
        }
    }

    pub fn notification_banner_hovered(&self) -> Option<bool> {
        self.status_menu.banner.as_ref().map(|b| b.hovered)
    }

    pub fn notification_banner_timeout(&self, now: Instant) -> Option<Duration> {
        self.status_menu
            .banner
            .as_ref()?
            .deadline
            .map(|d| d.saturating_duration_since(now))
    }

    fn banner_trace(&self) -> bool {
        self.desktop.as_ref().is_some_and(|desktop| desktop.trace)
    }

    fn hide_notification_banner(&mut self, action: Option<&str>) {
        if let Some(banner) = self.status_menu.banner.take() {
            let badges = self.notification_badge_state();
            if let Some(id) = banner.id {
                let mut closes = Vec::new();
                if action == Some("close") {
                    self.status_menu.notification_history.dismiss(
                        id,
                        CloseReason::Dismissed,
                        &mut closes,
                    );
                } else if !matches!(action, Some("invoke-default" | "invoke-named")) {
                    self.status_menu
                        .notification_history
                        .discard_transient(id, &mut closes);
                }
                self.close_notifications(closes);
                self.refresh_notification_view();
            }
            self.mark_badge_change(badges);
            self.status_menu.banner_pressed = None;
            self.status_menu.banner_invalidated = true;
            self.reset_notification_motion();
            self.dirty = true;
            if self.banner_trace() {
                if let Some(action) = action {
                    eprintln!("desktop notification banner action {action}");
                }
                eprintln!("desktop notification banner open=false");
            }
        }
    }

    fn banner_action_at_pointer(&self) -> Option<BannerAction> {
        let banner = self.status_menu.banner.as_ref()?;
        let y = self.pointer_pos.y;
        if let Some(id) = banner.id {
            let presented = self.status_menu.banner_presented?;
            if self.status_menu.banner_invalidated || id != presented.id {
                return None;
            }
            let x = self.pointer_pos.x - f64::from(presented.offset_x);
            if !presented.bounds.contains(x, y) {
                return None;
            }
            if presented.hovered
                && veyra_shell::notification_banner_dismiss_hit(&presented.layout, x, y)
            {
                return Some(BannerAction::Close);
            }
            let item = self.live_notification_banner()?;
            if let Some(action) = veyra_shell::live_notification_banner_hit(
                &presented.layout,
                item,
                presented.hovered,
                x,
                y,
            ) {
                return Some(BannerAction::Activate(action));
            }
            return (!item.has_default_action
                && veyra_shell::notification_banner_bounds(&presented.layout)?.contains(x, y))
            .then_some(BannerAction::OpenCenter);
        }
        let layout = self.dock_layout();
        let x = self.pointer_pos.x - f64::from(self.presented_notification_x());
        veyra_shell::notification_banner_bounds(&layout)?
            .contains(x, y)
            .then(|| {
                if veyra_shell::notification_banner_dismiss_hit(&layout, x, y) {
                    BannerAction::Close
                } else {
                    BannerAction::OpenCenter
                }
            })
    }

    fn update_banner_hover(&mut self, hovered: bool, now: Instant) {
        if self
            .status_menu
            .banner
            .as_mut()
            .is_some_and(|banner| banner.set_hovered(hovered, now))
        {
            self.dirty = true;
            if self.banner_trace() {
                eprintln!("desktop notification banner hover={hovered}");
            }
        }
    }

    fn invoke_notification_action(
        &mut self,
        action: LiveNotificationAction,
    ) -> Option<&'static str> {
        let (id, index, label) = match action {
            LiveNotificationAction::ActivateDefault(id) => (id, None, "invoke-default"),
            LiveNotificationAction::InvokeNamed(id, index) => (id, Some(index), "invoke-named"),
            _ => return None,
        };
        let now = Instant::now();
        let history = &self.status_menu.notification_history;
        let (generation, key) = history.action_target(id, index, now)?;
        let sent = self
            .notification_service
            .as_ref()
            .is_some_and(|service| service.invoke_if_current(id, generation, key));
        if self.banner_trace() {
            eprintln!("desktop notifications action {label} sent={sent}");
        }
        if !sent {
            return None;
        }
        let badges = self.notification_badge_state();
        self.status_menu
            .notification_history
            .consume_action(id, generation, index);
        self.refresh_notification_view();
        self.mark_badge_change(badges);
        Some(label)
    }

    fn apply_notification_action(&mut self, pick: NotificationPick) {
        let action = match pick {
            NotificationPick::Demo(action) => action,
            NotificationPick::Live(action, _) => {
                let badges = self.notification_badge_state();
                let label = match action {
                    LiveNotificationAction::Expand(_) => "expand",
                    LiveNotificationAction::Collapse(_) => "collapse",
                    LiveNotificationAction::Clear => "clear-all",
                    LiveNotificationAction::ClearGroup(_) => "clear-group",
                    LiveNotificationAction::Dismiss(_) => "dismiss",
                    LiveNotificationAction::ShowDetail(_) => "detail-open",
                    LiveNotificationAction::HideDetail(_) => "detail-close",
                    LiveNotificationAction::ToggleDnd => "dnd",
                    LiveNotificationAction::ActivateDefault(_)
                    | LiveNotificationAction::InvokeNamed(..) => {
                        self.invoke_notification_action(action);
                        return;
                    }
                };
                let mut closes = Vec::new();
                self.status_menu
                    .notification_history
                    .perform(action, &mut closes);
                self.close_notifications(closes);
                if self.banner_trace() {
                    eprintln!("desktop notifications action {label}");
                }
                self.refresh_notification_view();
                self.mark_badge_change(badges);
                return;
            }
        };
        if action == NotificationAction::Demo {
            if self.banner_trace() {
                eprintln!("desktop notifications action demo");
            }
            self.set_status_open(None);
            self.status_menu.notifications = match self.status_menu.notifications {
                NotificationView::Default => NotificationView::DemoDefault,
                NotificationView::Expanded => NotificationView::DemoExpanded,
                NotificationView::Cleared => NotificationView::DemoOnly,
                other => other,
            };
            let now = Instant::now();
            self.status_menu.banner = Some(BannerTimer::new(now));
            self.start_notification_motion(MotionKind::Banner, now);
            if self.banner_trace() {
                eprintln!("desktop notification banner open=true");
            }
            let hovered = self.banner_action_at_pointer().is_some();
            self.update_banner_hover(hovered, Instant::now());
            self.dirty = true;
            return;
        }
        let (view, label) = match action {
            NotificationAction::Expand => (
                if self.notification_view() == NotificationView::DemoDefault {
                    NotificationView::DemoExpanded
                } else {
                    NotificationView::Expanded
                },
                "expand",
            ),
            NotificationAction::Collapse => (
                if self.notification_view() == NotificationView::DemoExpanded {
                    NotificationView::DemoDefault
                } else {
                    NotificationView::Default
                },
                "collapse",
            ),
            NotificationAction::Clear => (NotificationView::Cleared, "clear-all"),
            NotificationAction::Demo => unreachable!("demo opens a banner, not a center state"),
        };
        self.status_menu.notifications = view;
        self.dirty = true;
        if self.desktop.as_ref().is_some_and(|desktop| desktop.trace) {
            eprintln!("desktop notifications action {label}");
        }
    }

    fn spotlight_failure(&mut self, text: &'static str) {
        self.status_menu.spotlight_view.rows.clear();
        self.status_menu.spotlight_targets.clear();
        self.status_menu.spotlight_missing_pins.clear();
        self.status_menu.spotlight_row_pressed = None;
        self.status_menu.spotlight_pin_pressed = None;
        self.status_menu.spotlight_presented = None;
        self.status_menu.spotlight_view.notice = Some(text);
        self.dirty = true;
    }

    pub(crate) fn spotlight_presented(&mut self) {
        let layout = self.dock_layout();
        self.status_menu.spotlight_presented = (self.status_open() == Some(StatusPopup::Spotlight))
            .then(|| {
                (
                    self.status_menu.spotlight_revision,
                    veyra_shell::spotlight_visible_rows(&layout, self.spotlight_view()),
                    layout,
                )
            });
    }

    fn spotlight_pickable(&self, index: usize) -> bool {
        self.status_open() == Some(StatusPopup::Spotlight)
            && self
                .status_menu
                .spotlight_presented
                .is_some_and(|(revision, count, layout)| {
                    revision == self.status_menu.spotlight_revision
                        && index < count
                        && layout == self.dock_layout()
                })
    }

    fn spotlight_pin_for(&self, target: &SpotlightTarget) -> Option<SpotlightPin> {
        if let SpotlightTarget::Native(app) = target {
            return (!self.dock_restoring && *app != DesktopApp::Files).then_some(
                if self.dock_pin_exists(app.app_id()) {
                    SpotlightPin::Unpin
                } else {
                    SpotlightPin::Pin
                },
            );
        }
        let SpotlightTarget::Application(entry) = target else {
            return None;
        };
        if self.dock_restoring || DesktopApp::ALL.iter().any(|app| app.app_id() == entry.id()) {
            return None;
        }
        if self.dock_pin_exists(entry.id()) {
            Some(SpotlightPin::Unpin)
        } else {
            entry.pinnable().then_some(SpotlightPin::Pin)
        }
    }

    fn append_unavailable_dock_pins(&mut self) {
        let menu = &mut self.status_menu;
        menu.spotlight_view
            .rows
            .truncate(menu.spotlight_targets.len());
        menu.spotlight_missing_pins.clear();
        if self.dock_restoring || menu.spotlight_view.query.trim().is_empty() {
            return;
        }
        let query = menu.spotlight_view.query.to_lowercase();
        for id in &self.dock_saved_order {
            if menu.spotlight_view.rows.len() >= 6 {
                break;
            }
            if dock_persistence::native_id(id) || self.external_dock.index(id).is_some()
                || menu.spotlight_targets.iter().any(|target| matches!(target, SpotlightTarget::Application(entry) if entry.id() == id))
                || !query.split_whitespace().all(|term| id.to_lowercase().contains(term))
            {
                continue;
            }
            menu.spotlight_view.rows.push(veyra_shell::SpotlightRow {
                name: id.clone(),
                subtitle: "Закреплено · недоступно".into(),
                art: veyra_shell::SpotlightArt::App,
                icon: None,
                pin: Some(SpotlightPin::Unpin),
            });
            menu.spotlight_missing_pins.push(id.clone());
            menu.spotlight_view.notice = None;
        }
    }

    fn refresh_spotlight_pins(&mut self) {
        let pins = self
            .status_menu
            .spotlight_targets
            .iter()
            .map(|target| self.spotlight_pin_for(target))
            .collect::<Vec<_>>();
        let menu = &mut self.status_menu;
        for (row, pin) in menu.spotlight_view.rows.iter_mut().zip(pins) {
            row.pin = pin;
        }
        menu.spotlight_pin_pressed = None;
        menu.spotlight_row_pressed = None;
        menu.spotlight_presented = None;
        self.append_unavailable_dock_pins();
        self.dirty = true;
    }

    fn spotlight_pin_at_pointer(&self) -> Option<(usize, SpotlightPin)> {
        if self.status_open() != Some(StatusPopup::Spotlight) {
            return None;
        }
        let index = veyra_shell::spotlight_pin_row_hit(
            &self.dock_layout(),
            self.spotlight_view(),
            self.pointer_pos.x,
            self.pointer_pos.y,
        )?;
        self.spotlight_pickable(index).then_some(())?;
        Some((index, self.spotlight_view().rows.get(index)?.pin?))
    }

    fn apply_spotlight_pin(&mut self, index: usize, action: SpotlightPin) {
        if self.dock_restoring {
            return;
        }
        if let Some(target @ SpotlightTarget::Native(app)) =
            self.status_menu.spotlight_targets.get(index)
        {
            if self.spotlight_pin_for(target) == Some(action) {
                self.finish_dock_pin(app.app_id(), action == SpotlightPin::Pin);
            }
            return;
        }
        let Some(SpotlightTarget::Application(entry)) =
            self.status_menu.spotlight_targets.get(index)
        else {
            if action == SpotlightPin::Unpin
                && let Some(offset) = index.checked_sub(self.status_menu.spotlight_targets.len())
                && let Some(missing) = self.status_menu.spotlight_missing_pins.get(offset).cloned()
                && self.dock_pin_exists(&missing)
            {
                self.finish_dock_pin(&missing, false);
            }
            return;
        };
        if self.spotlight_pin_for(&SpotlightTarget::Application(entry.clone())) != Some(action) {
            return;
        }
        let entry = entry.clone();
        if action == SpotlightPin::Unpin {
            self.finish_dock_pin(entry.id(), false);
            return;
        }
        self.request_dock_pin(entry);
    }

    fn request_dock_pin(&mut self, entry: AppEntry) {
        if self.dock_restoring || self.dock_pin_exists(entry.id()) || !entry.pinnable() {
            return;
        }
        if self.external_dock.pinned_ids().count() >= MAX_EXTERNAL_DOCK_SLOTS
            || self.external_dock.index(entry.id()).is_none()
                && self.external_dock.slots.len() == MAX_EXTERNAL_DOCK_SLOTS
        {
            self.status_menu.spotlight_view.notice =
                Some("В Dock помещается до четырёх дополнительных приложений.");
            self.dirty = true;
            self.external_trace("pin-limit", entry.id());
            return;
        }
        if self.external_lookup.is_some() {
            return;
        }
        let request = self.next_external_request();
        if self
            .spotlight
            .as_ref()
            .is_some_and(|monitor| monitor.lookup_apps(request, vec![entry.id().to_owned()]))
        {
            self.external_lookup = Some((request, entry, true));
        }
    }

    fn record_external_launch(
        &mut self,
        entry: AppEntry,
        launch: LaunchRecord,
        icon: Option<veyra_shell::NotificationIcon>,
    ) {
        if !entry.trackable()
            || DesktopApp::ALL.iter().any(|app| app.app_id() == entry.id())
            || launch.desktop_id != entry.id()
        {
            return;
        }
        let id = entry.id().to_owned();
        if entry.is_bundled_installer(){eprintln!("installer registered pid={} start={}",launch.pid,launch.start_time);}
        if !self.external_dock.insert(entry, icon, false) {
            self.external_trace("launch-untracked", &id);
            return;
        }
        if let Some(index) = self.external_dock.index(&id) {
            let slot = &mut self.external_dock.slots[index];
            slot.exited = false;
            slot.launch_failed = false;
            slot.launch_started =
                (std::env::var("VEYRA_REDUCE_MOTION").as_deref() != Ok("1")).then(Instant::now);
            slot.launch = Some(launch);
            slot.pending = None;
            self.external_trace("launch", &id);
            self.refresh_external_windows();
            self.refresh_spotlight_pins();
            self.dirty = true;
        }
    }

    fn spotlight_activate(&mut self, index: usize, serial: Serial) {
        if !self.spotlight_pickable(index) || self.spotlight_launch.is_some() {
            return;
        }
        let Some(target) = self.status_menu.spotlight_targets.get(index).cloned() else {
            return;
        };
        if self.desktop.as_ref().is_some_and(|d| d.trace) {
            eprintln!("spotlight activate {}", target.label());
        }
        match target {
            SpotlightTarget::Native(app) => {
                if self.try_activate_desktop_app(app, serial).is_ok() {
                    self.set_status_open(None);
                    self.refresh_pointer_focus(serial, 0);
                } else {
                    self.spotlight_failure("Не удалось запустить приложение.");
                }
            }
            target => {
                let revision = self.status_menu.spotlight_revision;
                let external = if let SpotlightTarget::Application(entry) = &target {
                    if self.dock_restoring && entry.pinnable() {
                        self.status_menu.spotlight_view.notice =
                            Some("Восстанавливаются закреплённые приложения.");
                        self.dirty = true;
                        return;
                    }
                    if self.focus_external(entry.id(), serial) {
                        self.set_status_open(None);
                        self.refresh_pointer_focus(serial, 0);
                        return;
                    }
                    if self
                        .external_dock
                        .index(entry.id())
                        .is_some_and(|i| self.external_dock.slots[i].activity())
                    {
                        self.status_menu.spotlight_view.notice =
                            Some("Приложение ещё запускается.");
                        self.dirty = true;
                        return;
                    }
                    let icon = self
                        .status_menu
                        .spotlight_view
                        .rows
                        .get(index)
                        .and_then(|row| row.icon.clone());
                    entry.trackable().then(|| (revision, entry.clone(), icon))
                } else {
                    None
                };
                if self
                    .spotlight
                    .as_ref()
                    .is_some_and(|monitor| monitor.launch(revision, target))
                {
                    self.spotlight_external_opening = external;
                    self.spotlight_launch = Some(revision);
                    self.spotlight_failure("Открытие…");
                } else {
                    self.spotlight_failure("Открытие недоступно.");
                }
            }
        }
    }

    fn spotlight_row_at_pointer(&self) -> Option<usize> {
        (self.status_open() == Some(StatusPopup::Spotlight))
            .then(|| {
                veyra_shell::spotlight_row_hit(
                    &self.dock_layout(),
                    self.spotlight_view(),
                    self.pointer_pos.x,
                    self.pointer_pos.y,
                )
            })
            .flatten()
            .filter(|&index| self.spotlight_pickable(index))
    }

    fn spotlight_edit(&mut self, symbol: u32, ch: Option<char>, serial: Serial) {
        if self.spotlight_launch == Some(self.status_menu.spotlight_revision) {
            return;
        }
        let count = veyra_shell::spotlight_visible_rows(&self.dock_layout(), self.spotlight_view());
        if matches!(symbol, keysyms::KEY_Return | keysyms::KEY_KP_Enter) {
            self.spotlight_activate(self.status_menu.spotlight_view.selected, serial);
            return;
        }
        if matches!(symbol, keysyms::KEY_Up | keysyms::KEY_Down) {
            if count != 0 {
                let selected = self.status_menu.spotlight_view.selected.min(count - 1);
                self.status_menu.spotlight_view.selected = (selected
                    + if symbol == keysyms::KEY_Up {
                        count - 1
                    } else {
                        1
                    })
                    % count;
                self.dirty = true;
            }
            return;
        }
        let menu = &mut self.status_menu;
        let query = &mut menu.spotlight_view.query;
        let changed = if symbol == keysyms::KEY_BackSpace {
            query.pop().is_some()
        } else if let Some(c) = ch.filter(|c| !c.is_control() && query.chars().count() < 64) {
            query.push(c);
            true
        } else {
            false
        };
        if changed {
            self.dirty = true;
            menu.spotlight_revision = menu.spotlight_revision.wrapping_add(1);
            menu.spotlight_view.rows.clear();
            menu.spotlight_view.selected = 0;
            menu.spotlight_targets.clear();
            menu.spotlight_missing_pins.clear();
            menu.spotlight_row_pressed = None;
            menu.spotlight_pin_pressed = None;
            menu.spotlight_presented = None;
            let pending = (!query.trim().is_empty()).then(|| query.clone());
            menu.spotlight_view.notice = pending.as_ref().map(|_| {
                if self.spotlight.is_some() {
                    "Поиск…"
                } else {
                    "Поиск недоступен."
                }
            });
            if let Some(monitor) = &self.spotlight {
                monitor.request(menu.spotlight_revision, pending);
            }
            if self.desktop.as_ref().is_some_and(|desktop| desktop.trace) {
                eprintln!(
                    "desktop spotlight preview query_chars={}",
                    query.chars().count()
                );
            }
        }
    }

    pub fn set_status_regions(&mut self, regions: StatusRegions) {
        for kind in STATUS_POPUPS
            .into_iter()
            .chain(APP_MENU_KINDS.map(StatusPopup::AppMenu))
        {
            let i = status_popup_index(kind);
            if kind == StatusPopup::InputSource
                && regions[i].0.is_none()
                && self.status_menu.regions[i].0.is_some()
                && self.banner_trace()
            {
                eprintln!("desktop input source anchor hidden");
            }
            if let Some(r) = regions[i]
                .0
                .filter(|r| Some(*r) != self.status_menu.regions[i].0)
            {
                if self.desktop.as_ref().is_some_and(|desktop| desktop.trace) {
                    eprintln!(
                        "desktop {} anchor {},{}",
                        status_popup_name(kind),
                        r.x + r.width as i32 / 2,
                        r.y + r.height as i32 / 2
                    );
                }
            }
        }
        self.status_menu.regions = regions;
        self.cancel_inactive_slider();
        self.tick_control_hover(Instant::now());
        self.update_app_menu_hover();
        if self.center_exiting() && self.center_travel().is_none() {
            self.reset_notification_motion();
        }
        if self
            .status_open()
            .is_some_and(|kind| regions[status_popup_index(kind)].1.is_none())
        {
            self.status_menu.activating = None;
            self.set_status_open(None);
        }
    }

    fn set_status_open(&mut self, open: Option<StatusPopup>) {
        if open.is_some() && self.session_input_blocked() {
            return;
        }
        if open.is_some() {
            self.close_dock_context();
            self.cancel_dock_drag();
        }
        let old = std::mem::replace(&mut self.status_menu.open, open);
        if old == open {
            return;
        }
        if old == Some(StatusPopup::InputSource) || open == Some(StatusPopup::InputSource) {
            self.reset_input_menu();
        }
        self.status_menu.control_pressed = None;
        self.status_menu.control_popup_error = None;
        if open == Some(StatusPopup::Control) {
            self.status_menu.control_popup_session =
                self.status_menu.control_popup_session.saturating_add(1);
        }
        self.control_data.adjusting = None;
        self.status_menu.control_hover = [0; 2];
        self.status_menu.control_hover_presented = [0; 2];
        self.status_menu.control_hover_fade = None;
        self.service_control_peer();
        self.status_menu.notification_pressed = None;
        self.status_menu.notification_presented = None;
        self.status_menu.notification_presented_hover = None;
        self.status_menu.app_menu_pressed = None;
        self.status_menu.files_action_pressed = None;
        self.status_menu.window_action_pressed = None;
        self.update_app_menu_hover();
        if open.is_some() {
            self.hide_notification_banner(None);
        }
        if open == Some(StatusPopup::Notifications) {
            let mut closes = Vec::new();
            self.status_menu
                .notification_history
                .suppress_pending(&mut closes);
            self.close_notifications(closes);
        }
        let now = Instant::now();
        match (old, open) {
            (_, Some(StatusPopup::Notifications)) => {
                let badges = self.notification_badge_state();
                self.status_menu.notification_history.mark_seen();
                self.mark_badge_change(badges);
                self.status_menu.live_notifications.hovered = None;
                self.refresh_live_notification_labels(now);
                self.start_notification_motion(MotionKind::Center, now);
            }
            (Some(StatusPopup::Notifications), None) if self.center_travel().is_some() => {
                self.start_notification_motion(MotionKind::CenterExit, now);
            }
            (Some(StatusPopup::Notifications), _) | (_, Some(_)) => {
                self.reset_notification_motion();
            }
            _ => {}
        }
        if old == Some(StatusPopup::Notifications) && !self.center_exiting() {
            self.leave_live_notification_detail();
        }
        if old == Some(StatusPopup::Spotlight) || open == Some(StatusPopup::Spotlight) {
            self.status_menu.spotlight_view = Default::default();
            self.status_menu.spotlight_targets.clear();
            self.status_menu.spotlight_missing_pins.clear();
            self.status_menu.spotlight_row_pressed = None;
            self.status_menu.spotlight_pin_pressed = None;
            self.status_menu.spotlight_presented = None;
            self.status_menu.spotlight_close_pressed = false;
            self.status_menu.spotlight_revision =
                self.status_menu.spotlight_revision.wrapping_add(1);
            if let Some(monitor) = &self.spotlight {
                monitor.request(self.status_menu.spotlight_revision, None);
            }
        }
        self.dirty = true;
        if self.desktop.as_ref().is_some_and(|desktop| desktop.trace) {
            if let Some(kind) = old {
                if matches!(kind, StatusPopup::AppMenu(_)) {
                    eprintln!("desktop {} open=false", status_popup_name(kind));
                } else {
                    eprintln!("desktop {} menu open=false", status_popup_name(kind));
                }
            }
            if let Some(kind) = open {
                if matches!(kind, StatusPopup::AppMenu(_)) {
                    eprintln!("desktop {} open=true", status_popup_name(kind));
                } else {
                    eprintln!("desktop {} menu open=true", status_popup_name(kind));
                }
            }
        }
    }

    pub(crate) fn control_data(&self) -> veyra_shell::ControlPopupData {
        let mut data = self.control_data;
        data.slider_hover = self.status_menu.control_hover;
        // An error in an earlier popup or an unrelated Settings action is
        // not a new Control Center failure. Keep broker/Settings ACKs true;
        // only the live popup's own presentation is scoped to its session.
        data.failed = self.status_menu.control_popup_error;
        data
    }
    pub(crate) fn connected_wifi_label(&self) -> Option<&str> {
        if self.status_open() != Some(StatusPopup::Control)
            || self.control_wait_mask & crate::system_controls::RADIOS != 0
            || self.control_data.wifi != Some(true)
        {
            return None;
        }
        verified_wifi_display_label(&self.control_ipc.radio.wifi)
    }
    fn set_current_control_popup_error(&mut self, error: Option<veyra_shell::ControlKind>) {
        if self.status_open() == Some(StatusPopup::Control)
            && self.status_menu.control_popup_error != error
        {
            self.status_menu.control_popup_error = error;
            self.dirty = true;
        }
    }
    fn record_control_popup_outcome(
        &mut self,
        session: Option<u64>,
        kind: Option<veyra_shell::ControlKind>,
        failed: bool,
    ) {
        if self.status_open() != Some(StatusPopup::Control) {
            return;
        }
        let next = control_popup_outcome(
            self.status_menu.control_popup_error,
            self.status_menu.control_popup_session,
            session,
            kind,
            failed,
        );
        self.set_current_control_popup_error(next);
    }
    pub fn control_hover_running(&self) -> bool {
        self.status_open() == Some(StatusPopup::Control)
            && (self.status_menu.control_hover_fade.is_some()
                || self.status_menu.control_hover != self.status_menu.control_hover_presented)
    }
    pub fn control_hover_presented(&mut self, alpha: [u8; 2]) {
        if self.status_open() == Some(StatusPopup::Control) {
            self.status_menu.control_hover_presented = alpha;
        }
    }
    pub fn tick_control_hover(&mut self, now: Instant) {
        use veyra_shell::ControlKind;
        let Some(bounds) = self.control_bounds() else {
            self.status_menu.control_hover = [0; 2];
            self.status_menu.control_hover_presented = [0; 2];
            self.status_menu.control_hover_fade = None;
            return;
        };
        let mut target = [0; 2];
        let hovered =
            veyra_shell::control_popup_slider_hover(bounds, self.pointer_pos.x, self.pointer_pos.y);
        for kind in [hovered, self.control_data.adjusting.map(|(kind, _)| kind)]
            .into_iter()
            .flatten()
        {
            match kind {
                ControlKind::Brightness => target[0] = 255,
                ControlKind::Volume => target[1] = 255,
                _ => {}
            }
        }
        let previous = self.status_menu.control_hover;
        let sampled = self
            .status_menu
            .control_hover_fade
            .map_or(previous, |fade| fade.sample(now));
        let old_target = self
            .status_menu
            .control_hover_fade
            .map_or(previous, |fade| fade.target);
        if target != old_target {
            if std::env::var("VEYRA_REDUCE_MOTION").as_deref() == Ok("1") {
                self.status_menu.control_hover = target;
                self.status_menu.control_hover_fade = None;
            } else {
                self.status_menu.control_hover = sampled;
                self.status_menu.control_hover_fade = Some(ControlHoverFade {
                    from: sampled,
                    target,
                    started: now,
                });
            }
        } else if let Some(fade) = self.status_menu.control_hover_fade {
            self.status_menu.control_hover = sampled;
            if now.saturating_duration_since(fade.started) >= ControlHoverFade::DURATION {
                self.status_menu.control_hover = fade.target;
                self.status_menu.control_hover_fade = None;
            }
        }
        self.dirty |= previous != self.status_menu.control_hover
            || self.status_menu.control_hover != self.status_menu.control_hover_presented;
    }

    fn set_control_data(&mut self, data: veyra_shell::ControlPopupData) {
        if self.control_data == data {
            return;
        }
        self.control_data = data;
        self.dirty |= self.status_open() == Some(StatusPopup::Control);
        if self.control_trace {
            eprintln!(
                "control state wifi={:?} bluetooth={:?} brightness={:?} volume={:?} pending={} failed={} writable={}",
                data.wifi,
                data.bluetooth,
                data.brightness,
                data.volume,
                data.busy,
                data.failed.is_some(),
                data.writable || data.write_mask != 0
            );
        }
    }

    fn control_bounds(&self) -> Option<ShellRect> {
        if self.status_open() != Some(StatusPopup::Control) {
            return None;
        }
        self.status_menu.regions[status_popup_index(StatusPopup::Control)].1
    }

    fn begin_control_press(&mut self) {
        use veyra_shell::{ControlKind, control_popup_hit, control_slider_value};
        use veyra_ui::system_control_ipc::LevelKind;
        let Some(bounds) = self.control_bounds() else {
            return;
        };
        let Some(kind) = control_popup_hit(bounds, self.pointer_pos.x, self.pointer_pos.y)
            .filter(|kind| self.control_data.can_write(*kind))
        else {
            return;
        };
        if let Some(value) = control_slider_value(bounds, kind, self.pointer_pos.x) {
            let level = match kind {
                ControlKind::Brightness => LevelKind::Brightness,
                ControlKind::Volume => LevelKind::OutputVolume,
                _ => return,
            };
            if let Some(sequence) = self.begin_slider(level, value, None, Some(bounds)) {
                self.status_menu.control_pressed = Some((kind, bounds, sequence));
            }
        } else {
            self.status_menu.control_pressed = Some((kind, bounds, self.control_worker_revision));
        }
    }

    fn control_motion(&mut self) {
        if let Some((kind, bounds, sequence)) = self.status_menu.control_pressed
            && kind.is_slider()
            && self.cc_slider_active(sequence, bounds)
        {
            if self.control_bounds() != Some(bounds)
                || veyra_shell::control_popup_hit(bounds, self.pointer_pos.x, self.pointer_pos.y)
                    .is_some_and(|other| other != kind)
            {
                self.cancel_slider_active();
                return;
            }
            if let Some(value) = veyra_shell::control_slider_value(bounds, kind, self.pointer_pos.x)
            {
                self.update_slider(sequence, value, false);
            }
        }
    }

    fn finish_control_press(
        &mut self,
        kind: veyra_shell::ControlKind,
        bounds: ShellRect,
        revision: u64,
    ) {
        use veyra_shell::{ControlKind, control_popup_hit, control_slider_value};
        if kind.is_slider() {
            if self.cc_slider_active(revision, bounds) {
                if self.control_bounds() != Some(bounds)
                    || control_popup_hit(bounds, self.pointer_pos.x, self.pointer_pos.y)
                        .is_some_and(|other| other != kind)
                {
                    self.cancel_slider_active();
                } else if let Some(value) = control_slider_value(bounds, kind, self.pointer_pos.x) {
                    self.update_slider(revision, value, true);
                } else {
                    self.cancel_slider_active();
                }
            }
            return;
        }
        if self.control_bounds() != Some(bounds)
            || revision != self.control_worker_revision
            || !self.control_data.can_write(kind)
            || control_popup_hit(bounds, self.pointer_pos.x, self.pointer_pos.y) != Some(kind)
        {
            return;
        }
        let intent = match kind {
            ControlKind::Wifi => self
                .control_data
                .wifi
                .map(|value| ControlIntent::Wifi(!value)),
            ControlKind::Bluetooth => self
                .control_data
                .bluetooth
                .map(|value| ControlIntent::Bluetooth(!value)),
            _ => None,
        };
        if let Some(intent) = intent
            && !self.submit_control(intent, None)
        {
            let mut data = self.control_data;
            data.failed = Some(kind);
            self.set_control_data(data);
            self.set_current_control_popup_error(Some(kind));
        }
    }

    pub fn app_menu_hover(&self) -> Option<usize> {
        self.status_menu.app_menu_hover
    }

    fn app_menu_row_at_pointer(&self) -> Option<usize> {
        let popup = self.status_open()?;
        let StatusPopup::AppMenu(kind) = popup else {
            return None;
        };
        let anchor = self.status_menu.regions[status_popup_index(popup)].0?;
        veyra_shell::app_menu_hit_with_file_actions(
            &self.dock_layout(),
            anchor,
            kind,
            self.pointer_pos.x,
            self.pointer_pos.y,
            self.file_menu_availability(),
        )
        .filter(|&row| {
            kind != AppMenuKind::Window
                || !matches!(
                    row,
                    veyra_shell::WINDOW_MINIMIZE_ROW | veyra_shell::WINDOW_TOGGLE_MAXIMIZED_ROW
                )
                || self.window_commands_available()
        })
    }

    fn update_app_menu_hover(&mut self) {
        let hover = self.app_menu_row_at_pointer();
        if std::mem::replace(&mut self.status_menu.app_menu_hover, hover) != hover {
            self.dirty = true;
            if let Some(kind @ StatusPopup::AppMenu(_)) = self.status_open()
                && self.desktop.as_ref().is_some_and(|d| d.trace)
            {
                let name = status_popup_name(kind);
                match hover {
                    Some(row) => eprintln!("desktop {name} hover={row}"),
                    None => eprintln!("desktop {name} hover=none"),
                }
            }
        }
    }

    fn status_button_at_pointer(&self) -> Option<StatusPopup> {
        if self.immersive() {
            return None;
        }
        STATUS_POPUPS
            .into_iter()
            .chain(APP_MENU_KINDS.map(StatusPopup::AppMenu))
            .find(|kind| {
                let (button, panel) = self.status_menu.regions[status_popup_index(*kind)];
                panel.is_some()
                    && button.is_some_and(|r| r.contains(self.pointer_pos.x, self.pointer_pos.y))
            })
    }

    fn status_panel_at_pointer(&self) -> bool {
        self.status_open().is_some_and(|kind| {
            let x = if kind == StatusPopup::Notifications {
                self.pointer_pos.x - f64::from(self.presented_notification_x())
            } else {
                self.pointer_pos.x
            };
            self.status_menu.regions[status_popup_index(kind)]
                .1
                .is_some_and(|r| r.contains(x, self.pointer_pos.y))
        })
    }

    // Closing has no active controls, but the still-visible panel owns
    // pointer events over its last submitted position.
    fn departing_panel_at_pointer(&self) -> bool {
        !self.immersive()
            && self.center_exiting()
            && self.status_menu.regions[status_popup_index(StatusPopup::Notifications)]
                .1
                .is_some_and(|r| {
                    r.contains(
                        self.pointer_pos.x - f64::from(self.presented_notification_x()),
                        self.pointer_pos.y,
                    )
                })
    }

    fn spotlight_close_at_pointer(&self) -> bool {
        self.status_open() == Some(StatusPopup::Spotlight)
            && veyra_shell::spotlight_close_hit(
                &self.dock_layout(),
                self.pointer_pos.x,
                self.pointer_pos.y,
            )
    }

    fn arrangement_at_pointer(&self) -> bool {
        self.arrange_popup.menu().is_some_and(|menu| {
            !menu.on_green(self.pointer_pos.x, self.pointer_pos.y)
                && menu.covers(self.pointer_pos.x, self.pointer_pos.y)
        })
    }

    pub(crate) fn arrange_menu(&self) -> Option<veyra_shell::ArrangeMenu> {
        self.arrange_popup.menu()
    }

    pub(crate) fn arrange_popup_timeout(&self, now: Instant) -> Option<Duration> {
        self.arrange_popup.timeout(now)
    }

    fn update_arrange_popup(&mut self, now: Instant) {
        if self.immersive() {
            self.arrange_popup.dismiss(true);
            return;
        }
        let candidate = (|| {
            if !self.dock_hover_enabled
                || self.status_open().is_some()
                || self.drag.is_some()
                || self.resize_grab.is_some()
                || self.seat.get_pointer().is_some_and(|p| p.is_grabbed())
                || self.animated_window_at_pointer()
            {
                return None;
            }
            let window = self.window_command_target()?;
            let tile = self.tiles.iter().find(|tile| tile.window == window)?;
            let (gx, gy) = veyra_ui::green_window_control_center();
            let green = (tile.pos.x + gx, tile.pos.y + gy);
            let layout = self.dock_layout();
            let menu = veyra_shell::ArrangeMenu::new(
                green,
                (self.extent.w, self.extent.h),
                layout.bar().height as i32,
                [
                    WindowArrange::Left,
                    WindowArrange::Right,
                    WindowArrange::Fill,
                    WindowArrange::Restore,
                ]
                .map(|action| self.can_arrange_focused_window(action)),
            )?;
            let root = window.toplevel()?.wl_surface();
            let unobstructed = self
                .under()
                .is_some_and(|(under, surface, _)| under == window && surface == *root);
            Some((window, menu, unobstructed))
        })();
        let previous = self.arrange_popup.menu();
        self.arrange_popup
            .update(candidate, (self.pointer_pos.x, self.pointer_pos.y), now);
        self.dirty |= self.arrange_popup.menu() != previous;
    }

    pub(crate) fn tick_arrange_popup(&mut self, now: Instant) {
        let was_blocked = self.arrangement_at_pointer();
        self.update_arrange_popup(now);
        if was_blocked != self.arrangement_at_pointer() {
            self.refresh_pointer_focus(SERIAL_COUNTER.next_serial(), 0);
        }
    }

    fn arrange_pointer_button(
        &mut self,
        code: u32,
        pressed: bool,
        serial: Serial,
        time: u32,
    ) -> bool {
        let previous = self.arrange_popup.menu();
        let event =
            self.arrange_popup
                .button(code, pressed, (self.pointer_pos.x, self.pointer_pos.y));
        let changed = previous != self.arrange_popup.menu();
        self.dirty |= changed;
        if changed {
            self.refresh_pointer_focus(serial, time);
        }
        match event {
            ArrangeButton::Forward => false,
            ArrangeButton::Consumed => true,
            ArrangeButton::Pick(window, cell) => {
                if self.window_command_target().as_ref() == Some(&window) {
                    let action = match cell {
                        veyra_shell::ArrangeCell::Left => WindowArrange::Left,
                        veyra_shell::ArrangeCell::Right => WindowArrange::Right,
                        veyra_shell::ArrangeCell::Fill => WindowArrange::Fill,
                        veyra_shell::ArrangeCell::Restore => WindowArrange::Restore,
                    };
                    let applied = self.arrange_focused_window(action);
                    if std::env::var("VEYRA_WINDOW_ARRANGE_TRACE").as_deref() == Ok("1") {
                        eprintln!("window arrange pick={cell:?} applied={applied}");
                    }
                }
                true
            }
        }
    }

    fn refresh_pointer_focus(&mut self, serial: Serial, time: u32) {
        if let Some(pointer) = self.seat.get_pointer() {
            if self.session_input_blocked() {
                if pointer.is_grabbed() {
                    pointer.unset_grab(self, serial, time);
                }
                pointer.motion(
                    self,
                    None,
                    &MotionEvent {
                        location: self.pointer_pos,
                        serial,
                        time,
                    },
                );
                pointer.frame(self);
                return;
            }
            if pointer.is_grabbed() && !self.xdg_pointer_grabbed() {
                return;
            }
            let focus = if self.workspace_modal()
                || self.resize_grab.is_some()
                || self.dock_context.is_some()
                || self.dock_drag.as_ref().is_some_and(|drag| drag.active)
                || self.status_open().is_some()
                || self.departing_panel_at_pointer()
                || self.status_button_at_pointer().is_some()
                || self.banner_occludes_pointer()
                || self.dock_occludes_pointer()
                || self.animated_window_at_pointer()
                || self.arrangement_at_pointer()
            {
                None
            } else {
                self.under().map(|(_, surface, loc)| (surface, loc))
            };
            pointer.motion(
                self,
                focus,
                &MotionEvent {
                    location: self.pointer_pos,
                    serial,
                    time,
                },
            );
            pointer.frame(self);
        }
    }

    // The shell owns both button edges. Dismissing outside never clicks
    // through into a client surface or starts a Dock action.
    fn status_pointer_button(
        &mut self,
        code: u32,
        edge: input::ButtonState,
        serial: Serial,
        time: u32,
    ) -> bool {
        if self.immersive() {
            return edge == input::ButtonState::Released
                && self.status_menu.intercepted.remove(&code);
        }
        let left = code == 0x110;
        if left
            && matches!(
                self.status_open(),
                Some(StatusPopup::AppMenu(
                    AppMenuKind::File | AppMenuKind::Window
                ))
            )
        {
            self.drain_files_menu();
        }
        if edge == input::ButtonState::Released {
            if !self.status_menu.intercepted.remove(&code) {
                return false;
            }
            if left {
                if self.finish_input_menu_press(serial, time) {
                    return true;
                }
                if let Some((kind, bounds, revision)) = self.status_menu.control_pressed.take() {
                    self.finish_control_press(kind, bounds, revision);
                    return true;
                }
                if let Some(row) = self.status_menu.app_menu_pressed.take() {
                    let pressed = self.status_menu.files_action_pressed.take();
                    let window = self.status_menu.window_action_pressed.take();
                    if self.app_menu_row_at_pointer() == Some(row) {
                        if self.status_open() == Some(StatusPopup::AppMenu(AppMenuKind::System)) {
                            self.set_status_open(None);
                            if let Some(action) = veyra_shell::session_action(row) {
                                self.request_session_action(action, serial);
                            } else {
                                match row {
                                    0 | 2 => {
                                        self.activate_desktop_app(DesktopApp::Settings, serial)
                                    }
                                    3 => self.set_status_open(Some(StatusPopup::Control)),
                                    _ => (),
                                }
                            }
                            self.refresh_pointer_focus(serial, time);
                            return true;
                        }
                        self.dispatch_window_action(row, window);
                        self.dispatch_files_action(row, pressed);
                        self.set_status_open(None);
                        self.refresh_pointer_focus(serial, time);
                    }
                    return true;
                }
                if let Some(action) = self.status_menu.banner_pressed.take() {
                    if self.banner_action_at_pointer() == Some(action) {
                        match action {
                            BannerAction::OpenCenter => {
                                self.hide_notification_banner(Some("open-center"));
                                self.set_status_open(Some(StatusPopup::Notifications));
                            }
                            BannerAction::Close => self.hide_notification_banner(Some("close")),
                            BannerAction::Activate(action) => {
                                if let Some(label) = self.invoke_notification_action(action) {
                                    self.hide_notification_banner(Some(label));
                                }
                            }
                        }
                        self.refresh_pointer_focus(serial, time);
                    }
                    return true;
                }
                if let Some(action) = self.status_menu.notification_pressed.take() {
                    if self.notification_action_at_pointer() == Some(action) {
                        self.apply_notification_action(action);
                        self.refresh_pointer_focus(serial, time);
                    }
                    return true;
                }
                if std::mem::take(&mut self.status_menu.spotlight_close_pressed) {
                    if self.spotlight_close_at_pointer() {
                        self.set_status_open(None);
                        self.refresh_pointer_focus(serial, time);
                    }
                    return true;
                }
                if let Some((revision, index, action)) =
                    self.status_menu.spotlight_pin_pressed.take()
                {
                    if revision == self.status_menu.spotlight_revision
                        && self.spotlight_pin_at_pointer() == Some((index, action))
                    {
                        self.apply_spotlight_pin(index, action);
                    }
                    return true;
                }
                if let Some((revision, index)) = self.status_menu.spotlight_row_pressed.take() {
                    if revision == self.status_menu.spotlight_revision
                        && self.spotlight_row_at_pointer() == Some(index)
                    {
                        self.spotlight_activate(index, serial);
                    }
                    return true;
                }
                let activated = self.status_menu.activating.take();
                if let Some(kind) =
                    activated.filter(|k| self.status_button_at_pointer() == Some(*k))
                {
                    self.set_status_open((self.status_open() != Some(kind)).then_some(kind));
                    self.refresh_pointer_focus(serial, time);
                }
            }
            return true;
        }
        if self.drag.is_some() || self.seat.get_pointer().is_some_and(|p| p.is_grabbed()) {
            return false;
        }
        if let Some(action) = self.banner_action_at_pointer() {
            if left {
                self.status_menu.banner_pressed = Some(action);
            }
            self.status_menu.intercepted.insert(code);
            return true;
        }
        // A still-presented banner may have expired or changed before we
        // submit its replacement frame. It cannot act, nor click through.
        if self.live_banner_at_pointer() {
            self.status_menu.intercepted.insert(code);
            return true;
        }
        if let Some(kind) = self.status_button_at_pointer() {
            if left {
                self.status_menu.activating = Some(kind);
            }
            self.status_menu.intercepted.insert(code);
            return true;
        }
        if self.departing_panel_at_pointer() {
            self.status_menu.intercepted.insert(code);
            return true;
        }
        if self.status_open().is_some() {
            if left {
                self.start_input_menu_press();
                self.begin_control_press();
                self.status_menu.app_menu_pressed = self.app_menu_row_at_pointer();
                if self.status_open() == Some(StatusPopup::AppMenu(AppMenuKind::Window))
                    && matches!(
                        self.status_menu.app_menu_pressed,
                        Some(
                            veyra_shell::WINDOW_MINIMIZE_ROW
                                | veyra_shell::WINDOW_TOGGLE_MAXIMIZED_ROW
                        )
                    )
                {
                    self.status_menu.window_action_pressed = self.window_command_target();
                }
                if self.status_menu.app_menu_pressed.is_some()
                    && matches!(
                        self.status_open(),
                        Some(StatusPopup::AppMenu(
                            AppMenuKind::File | AppMenuKind::Window
                        ))
                    )
                {
                    self.status_menu.files_action_pressed = self.active_files_window().zip(
                        self.desktop
                            .as_ref()
                            .and_then(Desktop::files_menu_availability),
                    );
                }
                self.status_menu.notification_pressed = self.notification_action_at_pointer();
            }
            if left && self.spotlight_close_at_pointer() {
                self.status_menu.spotlight_close_pressed = true;
            } else if left && let Some((index, action)) = self.spotlight_pin_at_pointer() {
                self.status_menu.spotlight_pin_pressed =
                    Some((self.status_menu.spotlight_revision, index, action));
            } else if left && let Some(index) = self.spotlight_row_at_pointer() {
                self.status_menu.spotlight_row_pressed =
                    Some((self.status_menu.spotlight_revision, index));
                self.status_menu.spotlight_view.selected = index;
                self.dirty = true;
            }
            self.status_menu.intercepted.insert(code);
            if !self.status_panel_at_pointer() {
                self.set_status_open(None);
                self.refresh_pointer_focus(serial, time);
            }
            return true;
        }
        false
    }

    fn change_focus(&mut self, window: Option<Window>, serial: Serial) {
        self.change_focus_impl(window, serial, false);
    }

    fn change_focus_impl(
        &mut self,
        window: Option<Window>,
        serial: Serial,
        preserve_overview: bool,
    ) {
        // Pointer events still target the actual progress surface. It is an
        // accessory and never takes keyboard focus away from its Files owner.
        let window = (!self.session_input_blocked())
            .then_some(window)
            .flatten()
            .and_then(|window| {
                self.tiles
                    .iter()
                    .find(|tile| tile.window == window && self.tile_visible(tile))
                    .map(|tile| {
                        tile.accessory_owner
                            .as_ref()
                            .unwrap_or(&tile.window)
                            .clone()
                    })
            });
        if self.focus == window {
            return;
        }
        self.dismiss_xdg_grab(serial, 0);
        self.xdg_popups.authorizations.clear();
        if !preserve_overview {
            self.cancel_workspace();
        }
        self.arrange_popup.dismiss(false);
        self.title_clicks = TitleClicks::default();
        if matches!(
            self.status_open(),
            Some(StatusPopup::AppMenu(
                AppMenuKind::File | AppMenuKind::Window
            ))
        ) {
            self.set_status_open(None);
        }
        let keyboard = self.seat.get_keyboard();
        if let Some(prev) = self.focus.take() {
            if prev.set_activated(false) {
                if let Some(top) = prev.toplevel() {
                    top.send_pending_configure();
                }
            }
        }
        if let Some(w) = window.clone() {
            if let Some(idx) = self.tiles.iter().position(|t| t.window == w) {
                let progress: Vec<_> = self
                    .tiles
                    .iter()
                    .filter(|tile| {
                        self.tile_visible(tile) && tile.accessory_owner.as_ref() == Some(&w)
                    })
                    .map(|tile| tile.window.clone())
                    .collect();
                let t = self.tiles.remove(idx);
                self.tiles.push(t);
                for accessory in progress {
                    if let Some(idx) = self.tiles.iter().position(|tile| tile.window == accessory) {
                        let tile = self.tiles.remove(idx);
                        self.tiles.push(tile);
                    }
                }
            }
            if w.set_activated(true) {
                if let Some(top) = w.toplevel() {
                    top.send_pending_configure();
                }
            }
        }
        self.focus = window;
        self.cancel_inactive_slider();
        if let Some(window) = self.focus.as_ref() {
            self.spaces.remember_focus(window);
        }
        self.refresh_open_dock_context();
        if let Some(k) = keyboard {
            let surface = if preserve_overview && self.workspace_modal() {
                None
            } else {
                self.focus
                    .as_ref()
                    .and_then(|w| w.toplevel().map(|t| t.wl_surface().clone()))
            };
            k.set_focus(self, surface, serial);
        }
        self.dirty = true;
    }
    fn external_minimize_available(&self, window: &Window) -> bool {
        self.external_windows
            .iter()
            .any(|bound| bound.window == *window && self.external_dock.index(&bound.id).is_some())
    }

    fn external_minimize_verified(&self, window: &Window) -> bool {
        self.external_windows.iter().any(|bound| {
            bound.window == *window
                && self
                    .external_dock
                    .index(&bound.id)
                    .and_then(|index| self.external_dock.slots[index].launch.as_ref())
                    .is_some_and(|launch| {
                        bound.launch.pid == launch.pid
                            && bound.launch.start == launch.start_time
                            && window.toplevel().is_some_and(|top| {
                                matches_toplevel_app_id(top.wl_surface(), &bound.id)
                            })
                            && external_dock::still_matches(bound.process, bound.uid, launch)
                    })
        })
    }

    fn external_header_layout(
        &self,
        tile: &Tile,
        bounds: Rectangle<i32, Logical>,
    ) -> ExternalHeaderLayout {
        ExternalHeaderLayout::new(bounds.size.w.max(1) as u32).with_controls(
            ExternalHeaderControls {
                close: true,
                minimize: self.external_minimize_available(&tile.window),
                maximize: true,
            },
        )
    }

    pub(crate) fn external_decoration(&self, tile: &Tile) -> Option<ExternalDecoration> {
        if !self.tile_visible(tile) {
            return None;
        }
        self.overview_decoration(tile)
    }

    pub(crate) fn overview_decoration(&self, tile: &Tile) -> Option<ExternalDecoration> {
        if !tile.mapped {
            return None;
        }
        let bounds = tile.header_rect()?;
        let top = tile.window.toplevel()?;
        let title = with_states(top.wl_surface(), |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .and_then(|data| data.lock().ok())
                .and_then(|attrs| attrs.title.as_deref().map(safe_external_title))
        })
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| "Приложение".into());
        Some(ExternalDecoration {
            bounds,
            title,
            active: self.focus.as_ref() == Some(&tile.window),
            maximized: tile.mode == WindowMode::Fill,
            minimize_enabled: self.external_minimize_available(&tile.window),
            hover: self
                .decoration_hover
                .as_ref()
                .filter(|(window, _)| window == &tile.window)
                .map(|(_, hit)| *hit),
            pressed: self
                .decoration_pressed
                .as_ref()
                .filter(|(window, _, old)| window == &tile.window && old == &bounds)
                .map(|(_, hit, _)| *hit),
        })
    }

    fn external_header_at_pointer(&self) -> Option<(Window, ChromeHit, Rectangle<i32, Logical>)> {
        if self.animated_window_at_pointer() {
            return None;
        }
        let owner = self.fullscreen_owner_on_output(self.pointer_output_origin());
        for tile in self.tiles.iter().rev().filter(|tile| {
            self.tile_visible(tile) && owner.is_none_or(|w| self.fullscreen_member(&tile.window, w))
        }) {
            let p = self.pointer_pos - tile.pos.to_f64();
            if let Some(bounds) = tile.header_rect()
                && bounds.to_f64().contains(self.pointer_pos)
            {
                if tile
                    .window
                    .surface_under(p, WindowSurfaceType::POPUP)
                    .is_some()
                {
                    return None;
                }
                let local = self.pointer_pos - bounds.loc.to_f64();
                return Some((
                    tile.window.clone(),
                    self.external_header_layout(tile, bounds)
                        .hit((local.x, local.y))
                        .unwrap_or(ChromeHit::Drag),
                    bounds,
                ));
            }
            if tile
                .window
                .surface_under(p, WindowSurfaceType::ALL)
                .is_some()
            {
                return None;
            }
        }
        None
    }

    fn update_external_hover(&mut self) {
        let next = if self.status_open().is_none()
            && self.dock_context.is_none()
            && !self.departing_panel_at_pointer()
            && !self.banner_occludes_pointer()
            && !self.dock_occludes_pointer()
            && self.drag.is_none()
            && self.resize_grab.is_none()
        {
            self.external_header_at_pointer()
                .map(|(window, hit, _)| (window, hit))
        } else {
            None
        };
        self.dirty |= self.decoration_hover != next;
        self.decoration_hover = next;
    }

    fn decoration_pointer_button(
        &mut self,
        code: u32,
        edge: input::ButtonState,
        serial: Serial,
        time: u32,
    ) -> bool {
        if edge == input::ButtonState::Released {
            if !self.decoration_intercepted.remove(&code) {
                return false;
            }
            if code == 0x110 {
                if let Some((window, hit, rect)) = self.decoration_pressed.take() {
                    if hit == ChromeHit::Drag {
                        if self
                            .drag
                            .as_ref()
                            .is_some_and(|(dragged, _)| dragged == &window)
                        {
                            self.drag = None;
                        }
                    } else if self.status_open().is_none()
                        && !self.banner_occludes_pointer()
                        && self.external_header_at_pointer() == Some((window.clone(), hit, rect))
                    {
                        self.apply_external_header(&window, hit);
                    }
                }
                self.update_external_hover();
                self.refresh_pointer_focus(serial, time);
                self.dirty = true;
            }
            return true;
        }
        if self.drag.is_some()
            || self
                .seat
                .get_pointer()
                .is_some_and(|pointer| pointer.is_grabbed())
        {
            return false;
        }
        let Some((window, hit, rect)) = self.external_header_at_pointer() else {
            return false;
        };
        if code == 0x110 && self.begin_edge_resize(&window, serial, time) {
            // The edge-resize handler owns its balanced button pair.
            self.change_focus(Some(window), serial);
            return true;
        }
        self.decoration_intercepted.insert(code);
        if code == 0x110 {
            self.decoration_pressed = Some((window.clone(), hit, rect));
            self.change_focus(Some(window.clone()), serial);
            if hit == ChromeHit::Drag
                && let Some(tile) = self
                    .tiles
                    .iter()
                    .find(|tile| tile.window == window && !tile.is_arranged_or_pending())
            {
                self.drag = Some((window, self.pointer_pos - tile.pos.to_f64()));
            }
            self.update_external_hover();
            self.refresh_pointer_focus(serial, time);
            self.dirty = true;
        }
        true
    }

    fn apply_external_header(&mut self, window: &Window, hit: ChromeHit) {
        let Some(top) = window.toplevel().cloned() else {
            return;
        };
        let label = match hit {
            ChromeHit::Close => {
                top.send_close();
                "close"
            }
            ChromeHit::Minimize if self.external_minimize_verified(window) => {
                self.minimize_window(&top);
                "minimize"
            }
            ChromeHit::Maximize => {
                let restoring = self.tiles.iter().any(|tile| {
                    tile.window == *window && tile.requested_mode() == WindowMode::Fill
                });
                if !self.toggle_window_maximized(window) {
                    return;
                }
                if restoring { "restore" } else { "maximize" }
            }
            _ => return,
        };
        if self.banner_trace() {
            eprintln!("window decoration action {label}");
        }
    }

    fn under(&self) -> Option<(Window, WlSurface, Point<f64, Logical>)> {
        if self.session_input_blocked() {
            return None;
        }
        let owner = self.fullscreen_owner_on_output(self.pointer_output_origin());
        for tile in self.tiles.iter().rev().filter(|tile| {
            self.tile_visible(tile) && owner.is_none_or(|w| self.fullscreen_member(&tile.window, w))
        }) {
            let origin = tile.pos.to_f64();
            let point = self.pointer_pos - origin;
            if tile
                .header_rect()
                .is_some_and(|header| header.to_f64().contains(self.pointer_pos))
            {
                return tile
                    .window
                    .surface_under(point, WindowSurfaceType::POPUP)
                    .map(|(surface, loc)| (tile.window.clone(), surface, origin + loc.to_f64()));
            }
            if let Some((surface, loc)) = tile.window.surface_under(point, WindowSurfaceType::ALL) {
                return Some((tile.window.clone(), surface, origin + loc.to_f64()));
            }
        }
        None
    }

    pub fn host_focus(&mut self, focused: bool) {
        let serial = SERIAL_COUNTER.next_serial();
        self.session_host_focus(focused, serial);
        if !focused {
            self.quiesce_client_focus();
            self.input_sources_host_blur(serial);
        } else if !self.session_input_blocked() && self.focus.is_none() {
            self.change_focus(self.space_focus_target(None), serial);
        }
    }

    fn quiesce_client_focus(&mut self) {
        self.dismiss_xdg_grab(SERIAL_COUNTER.next_serial(), 0);
        self.clear_xdg_input();
        self.cancel_slider_active();
        self.cancel_space_slide_on_blur();
        self.cancel_workspace();
        self.workspace_keys.clear();
        self.workspace_shift_keys.clear();
        self.workspace_buttons.clear();
        self.close_dock_context();
        self.cancel_dock_drag();
        self.dock_context_intercepted.clear();
        self.dirty |= self.arrange_popup.menu().is_some();
        self.arrange_popup.reset();
        self.title_clicks = TitleClicks::default();
        self.set_status_open(None);
        self.status_menu.activating = None;
        self.status_menu.esc_pressed = false;
        self.status_menu.intercepted.clear();
        self.status_menu.spotlight_keys.clear();
        self.animation_intercepted_buttons.clear();
        self.status_menu.banner_pressed = None;
        self.update_banner_hover(false, Instant::now());
        self.dock_hover_enabled = false;
        self.finish_edge_resize(SERIAL_COUNTER.next_serial(), 0);
        self.resize_intercepted_buttons.clear();
        self.decoration_pressed = None;
        self.decoration_hover = None;
        self.decoration_intercepted.clear();
        self.drag = None;
        self.drag_consumes_button = false;
        if let Some(desktop) = &mut self.desktop {
            desktop.pressed = None;
        }
        self.change_focus(None, SERIAL_COUNTER.next_serial());
    }
    pub(crate) fn initialize_native_pointer(&mut self) {
        self.pointer_pos = (f64::from(self.extent.w.saturating_sub(1)) / 2.,
            f64::from(self.extent.h.saturating_sub(1)) / 2.).into();
    }
    pub(crate) fn pointer_screen_position(&self) -> Point<f64, Logical> {
        self.pointer_pos
    }
    // One pointer path for nested and native relative/absolute motion: same
    // focus, system modal, drag, window resize and Dock rules.
    fn pointer_motion(&mut self, position: Point<f64, Logical>, serial: Serial, time: u32) {
        let primary_before = self
            .session_input_blocked()
            .then(|| self.session_primary_feedback());
        let moved=self.pointer_pos!=position;
        self.pointer_pos = position;
        if moved&&self.output_layout.is_some(){self.dirty=true;}
        if let Some(before) = primary_before {
            if moved{self.session_secure_pointer_moved();}
            self.session_feedback_changed(before);
            return;
        }
        if let Some((_, native)) = self.files_dnd_source.as_ref() {
            let native = *native;
            let blocked = self.dock_occludes_pointer()
                || self.status_button_at_pointer().is_some()
                || self.status_open().is_some()
                || self.banner_occludes_pointer()
                || self.animated_window_at_pointer();
            let under = (!blocked)
                .then(|| self.under())
                .flatten()
                .map(|(_, surface, loc)| (surface, loc))
                .filter(|(surface, _)| {
                    let owned = self.desktop.as_ref().is_some_and(|d| {
                        d.owns_surface(DesktopApp::Files, surface, &self.display_handle)
                    });
                    native == owned
                });
            if let Some(p) = self.seat.get_pointer() {
                if p.is_grabbed() {
                    p.motion(
                        self,
                        under,
                        &MotionEvent {
                            location: self.pointer_pos,
                            serial,
                            time: time,
                        },
                    );
                    p.frame(self);
                    return;
                }
            }
            self.files_dnd_source = None;
        }
        self.dock_hover_enabled = true;
        if self.workspace_motion(serial, time) {
            self.dock_hover_enabled = false;
            return;
        }
        self.update_dock_drag();
        self.update_dock_context_hover();
        if self.resize_grab.is_some() {
            self.request_edge_resize(true);
            return;
        }
        self.update_arrange_popup(Instant::now());
        self.control_motion();
        self.update_app_menu_hover();
        self.update_input_menu_hover();
        self.title_clicks.motion(self.pointer_pos);
        self.update_live_notification_hover(self.presented_notification_x());
        let over_banner = self.banner_occludes_pointer();
        self.update_banner_hover(over_banner, Instant::now());
        let (min_y, max_y) = self.move_y_bounds();
        let pointer_head=self.output_layout.as_ref().and_then(|l|l.at(self.pointer_pos)).copied();
        if let Some((window, delta)) = &self.drag {
            if let Some(t) = self.tiles.iter_mut().find(|t| t.window == *window) {
                let p = self.pointer_pos - *delta;
                let desired:Point<i32,Logical>=(p.x.round() as i32,p.y.round() as i32).into();
                t.pos=if let Some(head)=pointer_head{
                    // Keep the grabbed title on its owning output, allow
                    // the body to cross a shared boundary continuously.
                    let local=desired-head.logical.loc;
                    let (top,bottom)=if head.logical.loc==(0,0).into(){(min_y,max_y)}else{(0,(head.logical.size.h-48).max(0))};
                    let clamped=Self::clamp_tile_origin(t,head.logical.size,local,top,bottom)+head.logical.loc;
                    let extent=self.output_layout.as_ref().unwrap().bounds();
                    (desired.x.clamp(extent.loc.x,(extent.loc.x+extent.size.w-96).max(extent.loc.x)),clamped.y).into()
                }else{Self::clamp_tile_origin(t,self.extent,desired,min_y,max_y)};
                self.dirty = true;
            }
        }
        self.update_external_hover();
        if let Some(p) = self.seat.get_pointer() {
            let focus = if !p.is_grabbed()
                && self.drag.is_none()
                && (self.status_open().is_some()
                    || self.dock_context.is_some()
                    || self.dock_drag.as_ref().is_some_and(|drag| drag.active)
                    || self.departing_panel_at_pointer()
                    || self.status_button_at_pointer().is_some()
                    || self.banner_occludes_pointer()
                    || self.dock_occludes_pointer()
                    || self.animated_window_at_pointer()
                    || self.arrangement_at_pointer())
            {
                None
            } else {
                self.under().map(|(_, surface, loc)| (surface, loc))
            };
            p.motion(
                self,
                focus,
                &MotionEvent {
                    location: self.pointer_pos,
                    serial,
                    time: time,
                },
            );
            p.frame(self);
        }
    }

    pub fn input<B: InputBackend>(&mut self, event: input::InputEvent<B>) {
        let serial = SERIAL_COUNTER.next_serial();
        match event {
            input::InputEvent::Keyboard { event } => {
                let edge = event.state();
                let time = event.time_msec();
                let mut workspace_finish = None;
                if let Some(k) = self.seat.get_keyboard() {
                    let raw = event.key_code().raw();
                    self.input_sources_before_key(&k, raw, edge, serial, time);
                    let intercepted = k.input::<(), _>(
                        self,
                        event.key_code(),
                        event.state(),
                        serial,
                        event.time_msec(),
                        |state, modifiers, key| {
                            let symbol = key.modified_sym();
                            let code = key.raw_code().raw();
                            if state.input_sources_key(
                                code,
                                edge,
                                modifiers.ctrl,
                                modifiers.alt,
                                modifiers.shift,
                                modifiers.logo,
                                serial,
                            ) {
                                return FilterResult::Intercept(());
                            }
                            if state.session_keyboard(
                                code,
                                symbol.raw(),
                                symbol.key_char(),
                                edge,
                                modifiers.ctrl,
                                modifiers.alt,
                                modifiers.shift,
                                modifiers.logo,
                                serial,
                            ) {
                                return FilterResult::Intercept(());
                            }
                            // Alt+Shift may be an XKB group-switch chord, so the
                            // effective Shift modifier can be consumed. Preserve
                            // the actual held Shift keys for reverse application
                            // cycling, including left/right Shift scancodes.
                            let physical_shift = matches!(code, 50 | 62)
                                || key.raw_syms().iter().any(|key| {
                                    matches!(key.raw(), keysyms::KEY_Shift_L | keysyms::KEY_Shift_R)
                                });
                            if physical_shift {
                                match edge {
                                    input::KeyState::Pressed => {
                                        state.workspace_shift_keys.insert(code);
                                    }
                                    input::KeyState::Released => {
                                        state.workspace_shift_keys.remove(&code);
                                    }
                                }
                            }
                            let switch_reverse =
                                modifiers.shift || !state.workspace_shift_keys.is_empty();
                            if state.banner_trace()
                                && edge == input::KeyState::Pressed
                                && modifiers.alt
                                && matches!(
                                    symbol.raw(),
                                    keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab
                                )
                            {
                                eprintln!(
                                    "switcher shortcut shift_xkb={} shift_held={} reverse={}",
                                    modifiers.shift,
                                    !state.workspace_shift_keys.is_empty(),
                                    switch_reverse
                                );
                            }
                            if state.workspace_key(
                                code,
                                if physical_shift {
                                    keysyms::KEY_Shift_L
                                } else {
                                    symbol.raw()
                                },
                                edge,
                                modifiers.ctrl,
                                modifiers.alt,
                                switch_reverse,
                                modifiers.logo,
                                serial,
                                time,
                                &mut workspace_finish,
                            ) {
                                return FilterResult::Intercept(());
                            }
                            if edge == input::KeyState::Released
                                && state.status_menu.spotlight_keys.remove(&code)
                            {
                                return FilterResult::Intercept(());
                            }
                            if edge == input::KeyState::Pressed
                                && state.status_menu.spotlight_keys.contains(&code)
                                && !matches!(
                                    state.status_open(),
                                    Some(StatusPopup::Spotlight | StatusPopup::Control)
                                )
                            {
                                return FilterResult::Intercept(());
                            }
                            if edge == input::KeyState::Pressed
                                && state.input_menu_key(symbol.raw(), serial, time)
                            {
                                state.status_menu.spotlight_keys.insert(code);
                                return FilterResult::Intercept(());
                            }
                            if edge == input::KeyState::Pressed && state.dock_context.is_some() {
                                state.status_menu.spotlight_keys.insert(code);
                                if symbol.raw() == keysyms::KEY_Escape {
                                    state.close_dock_context();
                                    state.refresh_pointer_focus(serial, time);
                                } else {
                                    state.dock_context_key(symbol.raw(), serial, time);
                                }
                                return FilterResult::Intercept(());
                            }
                            if edge == input::KeyState::Pressed
                                && symbol.raw() == keysyms::KEY_Escape
                                && state.dock_drag.is_some()
                            {
                                state.cancel_dock_drag();
                                state.status_menu.spotlight_keys.insert(code);
                                return FilterResult::Intercept(());
                            }
                            if symbol.raw() == keysyms::KEY_Escape {
                                if edge == input::KeyState::Released
                                    && std::mem::take(&mut state.arrange_popup.escape)
                                {
                                    return FilterResult::Intercept(());
                                }
                                if edge == input::KeyState::Pressed
                                    && (state.arrange_popup.menu().is_some()
                                        || state.arrange_popup.escape)
                                {
                                    state.arrange_popup.escape = true;
                                    state.arrange_popup.dismiss(true);
                                    state.dirty = true;
                                    state.refresh_pointer_focus(serial, time);
                                    return FilterResult::Intercept(());
                                }
                                if edge == input::KeyState::Pressed
                                    && (state.status_open().is_some()
                                        || state.center_exiting()
                                        || state.banner_action_at_pointer().is_some()
                                        || state.status_menu.esc_pressed)
                                {
                                    state.status_menu.esc_pressed = true;
                                    state.set_status_open(None);
                                    if state.banner_action_at_pointer().is_some() {
                                        state.hide_notification_banner(Some("close"));
                                    }
                                    state.refresh_pointer_focus(serial, time);
                                    return FilterResult::Intercept(());
                                }
                                if edge == input::KeyState::Released
                                    && std::mem::take(&mut state.status_menu.esc_pressed)
                                {
                                    return FilterResult::Intercept(());
                                }
                            }
                            if edge == input::KeyState::Pressed
                                && symbol.raw() == keysyms::KEY_Escape
                                && state
                                    .files_dnd_source
                                    .as_ref()
                                    .is_some_and(|(_, native)| *native)
                            {
                                state.cancel_files_dnd(serial, time);
                                state.status_menu.spotlight_keys.insert(code);
                                return FilterResult::Intercept(());
                            }
                            if edge == input::KeyState::Pressed
                                && state.status_open().is_none()
                                && !state.xdg_pointer_grabbed()
                                && !state.workspace_modal()
                            {
                                let handled = if (modifiers.ctrl ^ modifiers.logo)
                                    && !modifiers.alt
                                    && !modifiers.shift
                                    && (matches!(symbol.raw(), keysyms::KEY_n | keysyms::KEY_N)
                                        || code == 57)
                                    && state.desktop_active_app() == Some(DesktopApp::Files)
                                    && !state.session_end_pending()
                                    && state.files_dnd_source.is_none()
                                {
                                    let opened = state.desktop.as_mut().is_some_and(|desktop| {
                                        desktop.open_extra_files().unwrap_or(false)
                                    });
                                    if opened {
                                        state.dirty = true;
                                    }
                                    true
                                } else if modifiers.ctrl
                                    && modifiers.logo
                                    && !modifiers.alt
                                    && !modifiers.shift
                                {
                                    match symbol.raw() {
                                        keysyms::KEY_f | keysyms::KEY_F => {
                                            state.toggle_focused_fullscreen()
                                        }
                                        keysyms::KEY_Left => state.arrange_pair(true),
                                        keysyms::KEY_Right => state.arrange_pair(false),
                                        _ => false,
                                    }
                                } else if symbol.raw() == keysyms::KEY_Escape
                                    && !modifiers.ctrl
                                    && !modifiers.alt
                                    && !modifiers.logo
                                    && !modifiers.shift
                                    && state.immersive()
                                    && state.focus.as_ref() == state.fullscreen_owner()
                                    && state.focus.as_ref().is_some_and(|w| {
                                        state
                                            .tiles
                                            .iter()
                                            .any(|t| &t.window == w && t.compositor_fullscreen)
                                    })
                                    && state
                                        .fullscreen_owner()
                                        .and_then(|w| w.toplevel())
                                        .is_some_and(|t| {
                                            PopupManager::popups_for_surface(t.wl_surface())
                                                .next()
                                                .is_none()
                                        })
                                {
                                    state.toggle_focused_fullscreen()
                                } else {
                                    false
                                };
                                if handled {
                                    state.status_menu.spotlight_keys.insert(code);
                                    return FilterResult::Intercept(());
                                }
                            }
                            if edge == input::KeyState::Pressed
                                && state.status_open() == Some(StatusPopup::Spotlight)
                            {
                                state.status_menu.spotlight_keys.insert(code);
                                if !modifiers.ctrl && !modifiers.alt && !modifiers.logo {
                                    state.spotlight_edit(symbol.raw(), symbol.key_char(), serial);
                                }
                                return FilterResult::Intercept(());
                            }
                            if edge == input::KeyState::Pressed
                                && state.status_open() == Some(StatusPopup::Control)
                            {
                                // The modal popup owns new key pairs; an older
                                // press's release still belongs to the client.
                                state.status_menu.spotlight_keys.insert(code);
                                return FilterResult::Intercept(());
                            }
                            FilterResult::Forward
                        },
                    );
                    if intercepted.is_none() && edge == input::KeyState::Pressed {
                        self.note_xdg_input(k.current_focus(), serial);
                    }
                    self.input_sources_after_key(raw, edge, intercepted.is_none(), serial, time);
                }
                if let Some(selected) = workspace_finish {
                    self.finish_workspace(selected, serial, time);
                }
            }
            input::InputEvent::PointerMotionAbsolute { event } => {
                let fixture=cfg!(debug_assertions)&&std::env::var("VEYRA_EXTENDED_TEST").as_deref()==Ok("1")
                    &&std::env::var("VEYRA_TEST_XVFB").as_deref()==Ok("1")
                    &&std::env::var("VEYRA_SYSTEM_CONTROLS").as_deref()==Ok("fixture")
                    &&std::env::var_os("DISPLAY").is_some()
                    &&std::env::var_os("WAYLAND_DISPLAY").is_none()&&std::env::var_os("WAYLAND_SOCKET").is_none();
                let target=if fixture&&!self.session_input_blocked()&&!self.workspace_modal(){
                    self.output_layout.as_ref().and_then(|l|l.project_pointer(event.position_transformed(l.bounds().size)+l.bounds().loc.to_f64()))
                        .unwrap_or_else(||event.position_transformed(self.extent))
                }else{event.position_transformed(self.extent)};
                self.pointer_motion(target,serial,event.time_msec());
            }
            input::InputEvent::PointerMotion { event } => {
                // Winit supplies absolute coordinates; libinput supplies accelerated
                // relative deltas from physical mice and touchpads.
                let position=if let Some(layout)=self.output_layout.as_ref().filter(|_|!self.session_input_blocked()&&!self.workspace_modal()) {
                    layout.relative_pointer(self.pointer_pos,event.delta())
                }else{crate::display_backend::relative_pointer_position(self.pointer_pos,event.delta(),self.extent)};
                if let Some(position)=position {
                    self.pointer_motion(position, serial, event.time_msec());
                }
            }
            input::InputEvent::PointerButton { event } => {
                let code = event.button_code();
                if self.session_pointer_button(code, event.state(), serial) {
                    return;
                }
                if self.files_dnd_source.is_some() {
                    if let Some(p) = self.seat.get_pointer() {
                        if p.is_grabbed() {
                            p.button(
                                self,
                                &ButtonEvent {
                                    serial,
                                    time: event.time_msec(),
                                    button: code,
                                    state: event.state(),
                                },
                            );
                            p.frame(self);
                            return;
                        }
                    }
                    self.files_dnd_source = None;
                }
                if self.xdg_popup_outside_click(code, event.state(), serial, event.time_msec()) {
                    return;
                }
                if self.workspace_pointer(code, event.state(), serial, event.time_msec()) {
                    return;
                }
                if self.resize_grab.is_some() {
                    match event.state() {
                        input::ButtonState::Pressed => {
                            self.resize_intercepted_buttons.insert(code);
                        }
                        input::ButtonState::Released => {
                            self.resize_intercepted_buttons.remove(&code);
                            if code == 0x110 {
                                self.finish_edge_resize(serial, event.time_msec());
                            }
                        }
                    }
                    return;
                }
                if event.state() == input::ButtonState::Released
                    && self.resize_intercepted_buttons.remove(&code)
                {
                    return;
                }
                if event.state() == input::ButtonState::Pressed {
                    self.title_clicks.press();
                }
                if event.state() == input::ButtonState::Released
                    && self.animation_intercepted_buttons.remove(&code)
                {
                    return;
                }
                if event.state() == input::ButtonState::Released
                    && self.decoration_pointer_button(
                        code,
                        event.state(),
                        serial,
                        event.time_msec(),
                    )
                {
                    return;
                }
                if self.dock_context_pointer(code, event.state(), serial, event.time_msec()) {
                    return;
                }
                if self.arrange_pointer_button(
                    code,
                    event.state() == input::ButtonState::Pressed,
                    serial,
                    event.time_msec(),
                ) {
                    return;
                }
                if self.status_pointer_button(
                    event.button_code(),
                    event.state(),
                    serial,
                    event.time_msec(),
                ) {
                    return;
                }
                if event.state() == input::ButtonState::Pressed
                    && !self.dock_occludes_pointer()
                    && !self.animated_window_at_pointer()
                    && self.decoration_pointer_button(
                        code,
                        event.state(),
                        serial,
                        event.time_msec(),
                    )
                {
                    return;
                }
                if let Some(p) = self.seat.get_pointer() {
                    let left = event.button_code() == 0x110;
                    if left && event.state() == input::ButtonState::Released {
                        if self.finish_dock_drag() {
                            self.refresh_pointer_focus(serial, event.time_msec());
                            return;
                        }
                        if let Some((target, revision)) = self
                            .desktop
                            .as_mut()
                            .and_then(|desktop| desktop.pressed.take())
                        {
                            if revision == self.external_dock.revision
                                && self.dock_hit() == Some(target)
                            {
                                self.activate_dock_target(target, serial);
                            }
                            return;
                        }
                    }
                    if event.state() == input::ButtonState::Pressed
                        && !p.is_grabbed()
                        && self.drag.is_none()
                    {
                        if self.dock_occludes_pointer() {
                            let target = self.dock_hit();
                            if left
                                && let Some(target) = target
                                && let Some(desktop) = &mut self.desktop
                            {
                                desktop.pressed = Some((target, self.external_dock.revision));
                                self.arm_dock_drag(target);
                            } else {
                                self.animation_intercepted_buttons.insert(code);
                            }
                            // No implicit client grab for a Dock action.
                            return;
                        }
                        if self.animated_window_at_pointer() {
                            self.animation_intercepted_buttons.insert(code);
                            return;
                        }
                    }
                    if event.state() == input::ButtonState::Pressed && !p.is_grabbed() {
                        let picked = self.under().map(|(w, _, _)| w);
                        self.change_focus(picked.clone(), serial);
                        let alt = self
                            .seat
                            .get_keyboard()
                            .is_some_and(|k| k.modifier_state().alt);
                        if left
                            && !alt
                            && self.drag.is_none()
                            && let Some(window) = picked.as_ref()
                            && self.begin_edge_resize(window, serial, event.time_msec())
                        {
                            return;
                        }
                        if left && alt {
                            if let Some(tile) = self.tiles.iter().find(|tile| {
                                Some(&tile.window) == picked.as_ref()
                                    && !tile.is_arranged_or_pending()
                            }) {
                                self.drag = Some((
                                    tile.window.clone(),
                                    self.pointer_pos - tile.pos.to_f64(),
                                ));
                                self.drag_consumes_button = true;
                                eprintln!("interactive move started (Alt+drag)");
                                return;
                            }
                        }
                    }
                    if event.state() == input::ButtonState::Released && event.button_code() == 0x110
                    {
                        if let Some((window, _)) = self.drag.take() {
                            self.remember_session_window(&window);
                            if let Some(tile) = self.tiles.iter().find(|tile| tile.window == window)
                            {
                                eprintln!(
                                    "interactive move finished {},{}",
                                    tile.pos.x, tile.pos.y
                                );
                            }
                        }
                    }
                    if left
                        && event.state() == input::ButtonState::Released
                        && std::mem::take(&mut self.drag_consumes_button)
                    {
                        return;
                    }
                    self.note_xdg_input(p.current_focus(), serial);
                    p.button(
                        self,
                        &ButtonEvent {
                            serial,
                            time: event.time_msec(),
                            button: event.button_code(),
                            state: event.state(),
                        },
                    );
                    p.frame(self);
                    if left
                        && event.state() == input::ButtonState::Released
                        && let Some(window) =
                            self.title_clicks.release(self.pointer_pos, Instant::now())
                        && self.window_command_target().as_ref() == Some(&window)
                        && self.toggle_window_maximized(&window)
                        && self.desktop.as_ref().is_some_and(|d| d.trace)
                    {
                        eprintln!("window title double-click toggle-maximized");
                    }
                }
            }
            input::InputEvent::PointerAxis { event } => {
                if self.session_input_blocked()
                    || self.workspace_modal()
                    || self.resize_grab.is_some()
                {
                    return;
                }
                if let Some(p) = self.seat.get_pointer() {
                    if !p.is_grabbed()
                        && self.drag.is_none()
                        && (self.status_open().is_some()
                            || self.dock_context.is_some()
                            || self.dock_drag.as_ref().is_some_and(|drag| drag.active)
                            || self.departing_panel_at_pointer()
                            || self.status_button_at_pointer().is_some()
                            || self.dock_occludes_pointer()
                            || self.animated_window_at_pointer()
                            || self.arrangement_at_pointer()
                            || self.external_header_at_pointer().is_some())
                    {
                        self.scroll_notifications(
                            event
                                .amount_v120(input::Axis::Vertical)
                                .or_else(|| event.amount(input::Axis::Vertical)),
                        );
                        return;
                    }
                    if !p.is_grabbed() && self.drag.is_none() && self.banner_occludes_pointer() {
                        return;
                    }
                    let mut frame = AxisFrame::new(event.time_msec()).source(event.source());
                    for axis in [input::Axis::Horizontal, input::Axis::Vertical] {
                        if let Some(value) = event
                            .amount(axis)
                            .or_else(|| event.amount_v120(axis).map(|v| v / 8.))
                        {
                            if value != 0.0 {
                                frame = frame.value(axis, value);
                            } else {
                                frame = frame.stop(axis);
                            }
                            if let Some(steps) = event.amount_v120(axis) {
                                frame = frame.v120(axis, steps as i32);
                            }
                        }
                    }
                    p.axis(self, frame);
                    p.frame(self);
                }
            }
            _ => {}
        }
    }
}
impl State {
    pub(super) fn cancel_files_dnd(&mut self, serial: Serial, time: u32) {
        if self.files_dnd_source.is_none() {
            return;
        }
        if let Some(pointer) = self.seat.get_pointer() {
            // Smithay's unset callback otherwise performs a validated drop.
            // First clear the offered target, then retire the grab.
            if pointer.is_grabbed() {
                pointer.motion(
                    self,
                    None,
                    &MotionEvent {
                        location: self.pointer_pos,
                        serial,
                        time,
                    },
                );
                pointer.frame(self);
                pointer.unset_grab(self, serial, time);
            }
        }
        self.files_dnd_source = None;
    }
}
impl ClientDndGrabHandler for State {
    fn started(
        &mut self,
        source: Option<smithay::reexports::wayland_server::protocol::wl_data_source::WlDataSource>,
        _icon: Option<WlSurface>,
        _seat: Seat<Self>,
    ) {
        self.files_dnd_source = source.map(|source| {
            let process = source
                .client()
                .and_then(|client| client.get_credentials(&self.display_handle).ok())
                .is_some_and(|cred| {
                    self.desktop
                        .as_ref()
                        .is_some_and(|d| d.owns_files_pid(cred.pid as u32))
                });
            let mime =
                smithay::wayland::selection::data_device::with_source_metadata(&source, |meta| {
                    meta.mime_types
                        .iter()
                        .any(|m| m == "application/vnd.veyra.files-lease-v1")
                })
                .unwrap_or(false);
            let native = process && mime;
            if self.desktop.as_ref().is_some_and(|d| d.trace) {
                eprintln!("desktop files dnd started native={native}");
            }
            (source, native)
        });
    }
    fn dropped(&mut self, _target: Option<WlSurface>, validated: bool, _seat: Seat<Self>) {
        if self.files_dnd_source.take().is_some() && self.desktop.as_ref().is_some_and(|d| d.trace)
        {
            eprintln!("desktop files dnd ended validated={validated}");
        }
    }
}
impl ServerDndGrabHandler for State {}
impl SelectionHandler for State {
    type SelectionUserData = ();
}
impl DataDeviceHandler for State {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device
    }
}
impl OutputHandler for State {}
impl ShmHandler for State {
    fn shm_state(&self) -> &ShmState {
        &self.shm
    }
}
impl BufferHandler for State {
    fn buffer_destroyed(&mut self, _: &WlBuffer) {}
}
impl CompositorHandler for State {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor
    }
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client
            .get_data::<Peer>()
            .expect("Veyra assigns compositor state at socket ingress")
            .compositor
    }
    fn destroyed(&mut self, surface: &WlSurface) {
        if self.xdg_popups.mapped.contains(surface) {
            self.xdg_popup_destroyed(surface);
        }
    }
    fn commit(&mut self, surface: &WlSurface) {
        let mut commit_root = surface.clone();
        while let Some(parent) = get_parent(&commit_root) {
            commit_root = parent;
        }
        let visible_before = self
            .tiles
            .iter()
            .find(|tile| {
                tile.window
                    .toplevel()
                    .is_some_and(|top| top.wl_surface() == &commit_root)
            })
            .map(|tile| self.tile_frame_visible(tile));
        let mut running_changed = false;
        on_commit_buffer_handler::<Self>(surface);
        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            // xdg metadata and set_parent arrive after new_toplevel but
            // before the initial empty commit. Probe before taking a tile
            // mutably, then classify again at the first mapped buffer.
            let fit_accessory = self.tiles.iter().any(|tile| {
                tile.window.toplevel().is_some_and(|top| {
                    top.wl_surface() == surface
                        && !top.is_initial_configure_sent()
                        && self.files_progress_parent(top).is_some()
                })
            });
            // CSD clients need not bind xdg-decoration. They still get the
            // same advisory work area as decorated clients on their first
            // xdg_toplevel configure. This is not a forced or maximized size.
            let initial_external_bounds = self.tiles.iter().any(|tile| {
                tile.window.toplevel().is_some_and(|top| {
                    top.wl_surface() == surface && !top.is_initial_configure_sent()
                })
            }) && !fit_accessory
                && self.desktop.as_ref().is_some_and(|desktop| {
                    !DesktopApp::ALL
                        .iter()
                        .any(|&app| desktop.owns_surface(app, surface, &self.display_handle))
                });
            let initial_external_bounds =
                initial_external_bounds.then(|| self.maximized_placement().size);
            // Settings uses a 764x590 logical preferred size. Unlike a regular
            // externally connected toplevel, the shell knows this exact trusted
            // native client and can give it a compact first configure before
            // any oversized buffer maps on a small output.
            let initial_settings = self.desktop.as_ref().is_some_and(|desktop| {
                desktop.owns_surface(DesktopApp::Settings, surface, &self.display_handle)
            }) && self.tiles.iter().any(|tile| {
                tile.window.toplevel().is_some_and(|top| {
                    top.wl_surface() == surface && !top.is_initial_configure_sent()
                })
            });
            let initial_settings_work = initial_settings.then(|| self.maximized_placement());
            let mut first = None;
            let mut changed_placement = None;
            let mut lost_visible = false;
            let mut external_mapping_changed = false;
            let mut decoration_changed = None;
            if let Some(t) = self.tiles.iter_mut().find(|t| {
                t.window
                    .toplevel()
                    .is_some_and(|top| top.wl_surface() == &root)
            }) {
                if let Some(top) = t
                    .window
                    .toplevel()
                    .filter(|top| top.wl_surface() == surface && !top.is_initial_configure_sent())
                {
                    if let Some(bounds) = initial_external_bounds {
                        top.with_pending_state(|state| {
                            state.bounds.get_or_insert(bounds);
                        });
                    }
                    if let Some(work) = initial_settings_work {
                        let (placement, constrained) =
                            initial_settings_placement(self.extent, work, t.pos);
                        t.pos = placement.pos;
                        if constrained {
                            top.with_pending_state(|state| {
                                state.bounds = Some(work.size);
                                state.size = Some(placement.size);
                            });
                        }
                        if self.desktop.as_ref().is_some_and(|desktop| desktop.trace) {
                            eprintln!(
                                "settings initial placement constrained={constrained} at={},{} logical={}x{}",
                                t.pos.x, t.pos.y, placement.size.w, placement.size.h
                            );
                        }
                    }
                    if fit_accessory {
                        let (width, height) = FILES_PROGRESS_SIZE;
                        if self.extent.w < width || self.extent.h < height {
                            top.with_pending_state(|state| {
                                state.size = Some(
                                    (
                                        width.min(self.extent.w.max(1)),
                                        height.min(self.extent.h.max(1)),
                                    )
                                        .into(),
                                );
                            });
                        }
                    }
                    top.send_configure();
                }
                let before = t.pending_placement.map(|_| t.rect());
                t.window.on_commit();
                if surface == &root {
                    let mode = t
                        .window
                        .toplevel()
                        .and_then(|top| top.current_state().decoration_mode);
                    let server = t.decoration_live && mode == Some(DecorationMode::ServerSide);
                    if t.server_decoration != server {
                        let old_height = t.header_height();
                        t.server_decoration = server;
                        let shift = t.header_height() - old_height;
                        t.pos.y += shift;
                        if let Some(normal) = &mut t.normal_placement {
                            normal.pos.y += shift;
                        }
                        decoration_changed = Some((t.window.clone(), server));
                    }
                }
                let size = t.window.bbox().size;
                let next = size.w > 0 && size.h > 0;
                if next && !t.mapped {
                    first = Some(t.window.clone());
                    eprintln!("client surface mapped {}x{}", size.w, size.h);
                    if self.output_layout.is_none(){self.output.enter(&root);}
                }
                if !next && t.mapped {
                    if self.output_layout.is_none(){self.output.leave(&root);}
                    t.minimized = false;
                    t.dock_hidden = false;
                    t.normal_placement = None;
                    t.fullscreen_return = None;
                    t.compositor_fullscreen = false;
                    t.pending_placement = None;
                    t.mode = WindowMode::Normal;
                    // A client can unmap without destroying its toplevel.
                    // Never keep its pointer capture or forward the unmatched
                    // release to the newly exposed window.
                    if self
                        .resize_grab
                        .as_ref()
                        .is_some_and(|grab| grab.window == t.window)
                    {
                        self.resize_grab = None;
                    }
                    lost_visible = self.focus.as_ref() == Some(&t.window);
                }
                external_mapping_changed = t.mapped != next;
                t.mapped = next;
                if next
                    && surface == &root
                    && let (Some(pending), Some(before), Some(top)) =
                        (t.pending_placement, before, t.window.toplevel())
                {
                    use xdg_toplevel::State as Flag;
                    let current = top.current_state();
                    let active = current.states.contains(Flag::Resizing);
                    let configured = current.size
                        == (pending.placement.size.w > 0 && pending.placement.size.h > 0)
                            .then_some(pending.placement.size)
                        && current.states.contains(Flag::Fullscreen)
                            == (pending.mode == WindowMode::Fullscreen)
                        && current.states.contains(Flag::Maximized)
                            == (pending.mode == WindowMode::Fill)
                        && current.states.contains(Flag::TiledLeft)
                            == (pending.mode == WindowMode::Left)
                        && current.states.contains(Flag::TiledRight)
                            == (pending.mode == WindowMode::Right)
                        && active == pending.resize.is_some_and(|resize| resize.active);
                    if let Some(resize) = pending.resize {
                        if active || configured {
                            let geometry = t.window.geometry();
                            let header = t.header_height();
                            let outer_size = (geometry.size.w, geometry.size.h + header).into();
                            t.pos = resize.edges.committed_origin(resize.initial, outer_size)
                                + Point::<i32, Logical>::from((0, header))
                                - geometry.loc;
                            if configured {
                                t.pending_placement = None;
                            }
                            if before != t.rect() || configured {
                                changed_placement = Some((
                                    t.window.clone(),
                                    before,
                                    t.rect(),
                                    WindowMode::Normal,
                                    t.minimized || t.dock_hidden,
                                    Some(active),
                                ));
                            }
                        }
                    } else if configured {
                        t.pos = pending.placement.pos;
                        if pending.mode == WindowMode::Fullscreen {
                            let got = t.window.geometry().size;
                            t.pos.x += (pending.placement.size.w - got.w).max(0) / 2;
                            t.pos.y += (pending.placement.size.h - got.h).max(0) / 2;
                        }
                        if pending.mode == WindowMode::Normal {
                            t.normal_placement = None;
                        } else {
                            t.pos -= t.window.geometry().loc;
                        }
                        t.mode = pending.mode;
                        t.pending_placement = None;
                        changed_placement = Some((
                            t.window.clone(),
                            before,
                            t.rect(),
                            t.mode,
                            t.minimized || t.dock_hidden,
                            None,
                        ));
                    }
                }
            }
            let header_trace = first
                .as_ref()
                .or(decoration_changed.as_ref().map(|(window, _)| window));
            if self.banner_trace()
                && let Some(window) = header_trace
                && let Some(header) = self
                    .tiles
                    .iter()
                    .find(|tile| &tile.window == window && tile.mapped)
                    .and_then(Tile::header_rect)
            {
                eprintln!(
                    "window decoration bounds x={} y={} w={} h={}",
                    header.loc.x, header.loc.y, header.size.w, header.size.h
                );
            }
            if let Some((window, server)) = decoration_changed {
                self.window_transitions
                    .retain(|intent| intent.window != window);
                if self
                    .decoration_pressed
                    .as_ref()
                    .is_some_and(|(pressed, _, _)| *pressed == window)
                {
                    self.decoration_pressed = None;
                }
                if self.banner_trace() {
                    eprintln!(
                        "window decoration {}",
                        if server { "server-side" } else { "client-side" }
                    );
                }
                // Current client pixels have now committed the negotiated mode.
                // If an already arranged window changed chrome, adjust its
                // content configure to reserve (or relinquish) the header.
                let workspace = self.tiles.iter().find(|tile|tile.window==window).map_or(self.maximized_placement(),|t|self.workspace_for_tile(t));
                let extent = self.extent;
                let native_layout=self.output_layout.is_some();
                let (min_y, max_y) = self.move_y_bounds();
                if let Some(tile) = self.tiles.iter_mut().find(|tile| tile.window == window) {
                    let mode = tile.requested_mode();
                    if mode == WindowMode::Fullscreen {
                        // Its negotiated content occupies the entire output without a header.
                    } else if mode != WindowMode::Normal {
                        let target =
                            tile.content_placement(Self::arranged_placement(workspace, mode));
                        let current = tile.geometry_rect();
                        if (current.loc != target.pos || current.size != target.size)
                            && !tile.pending_placement.is_some_and(|pending| {
                                pending.placement.pos == target.pos
                                    && pending.placement.size == target.size
                            })
                        {
                            Self::request_placement(tile, target, mode, None);
                        }
                    } else if !native_layout {
                        tile.pos = Self::clamp_tile_origin(tile, extent, tile.pos, min_y, max_y);
                    }
                }
                self.update_external_hover();
                self.refresh_pointer_focus(SERIAL_COUNTER.next_serial(), 0);
            }
            self.popups.commit(surface);
            if external_mapping_changed {
                running_changed = true;
                self.refresh_external_windows();
                self.refresh_open_dock_context();
            }
            if lost_visible {
                let serial = SERIAL_COUNTER.next_serial();
                self.change_focus(self.successor(), serial);
                self.refresh_pointer_focus(serial, 0);
            }
            if let Some((window, before, after, mode, minimized, resizing)) = changed_placement {
                if resizing != Some(true) {
                    self.remember_session_window(&window);
                }
                if let Some(active) = resizing {
                    if self.desktop.as_ref().is_some_and(|desktop| desktop.trace) {
                        let app = self
                            .window_transition_app(&window)
                            .map_or("external", |app| app.app_id());
                        eprintln!(
                            "window resize committed app={app} at={},{} size={}x{} active={active}",
                            after.loc.x, after.loc.y, after.size.w, after.size.h,
                        );
                    }
                } else {
                    self.trace_window_state(mode.trace_label(), &window, after);
                }
                if mode == WindowMode::Fullscreen {
                    self.set_status_open(None);
                    self.close_dock_context();
                    self.cancel_dock_drag();
                    self.arrange_popup.dismiss(true);
                }
                if !minimized && resizing.is_none() && mode != WindowMode::Fullscreen {
                    self.push_window_transition(
                        &window,
                        WindowTransitionKind::Resize,
                        before,
                        after,
                    );
                }
                let accessories: Vec<_> = self
                    .tiles
                    .iter()
                    .filter(|tile| tile.accessory_owner.as_ref() == Some(&window))
                    .map(|tile| tile.window.clone())
                    .collect();
                for accessory in accessories {
                    self.place_files_progress(&accessory);
                }
                self.refresh_pointer_focus(SERIAL_COUNTER.next_serial(), 0);
            }
            self.commit_xdg_popup(surface);
            if external_mapping_changed && first.is_none() {
                self.dismiss_root_popups(&root);
            }
            if let Some(window) = first {
                let accessory = self.place_files_progress(&window);
                if !accessory {
                    self.fit_new_external_dialog(&window);
                    self.restore_session_window(&window);
                    self.consider_first_map(&window);
                }
                if self.banner_trace() {
                    let desk = self.spaces.space_of(&window).map_or(0, |id| id.get());
                    eprintln!(
                        "space window mapped surface={} desk={desk} accessory={accessory}",
                        workspace_overlay::window_token(&window)
                    );
                }
                if !accessory && self.spaces.is_current(&window) && !self.space_slide_due() {
                    self.change_focus(Some(window), SERIAL_COUNTER.next_serial());
                }
            }
        }
        let visible_after = self
            .tiles
            .iter()
            .find(|tile| {
                tile.window
                    .toplevel()
                    .is_some_and(|top| top.wl_surface() == &commit_root)
            })
            .map(|tile| self.tile_frame_visible(tile));
        // A background Space may commit unsolicited buffers; do not redraw
        // the unrelated current desktop unless the changed content is actually
        // displayed in a live thumbnail/slide or changes global app presence.
        self.dirty |=
            running_changed || visible_before.unwrap_or(true) || visible_after.unwrap_or(true);
    }
}
/// Settings' trusted native preferred size. Normal screens keep the
/// established 764x590 geometry and initial cascade, only nudging a fully
/// fitting window back on screen. On a genuinely smaller output use the
/// measured workspace (which excludes topbar and visible Dock) as its
/// ordinary first-map bounds, not a maximize/fill state.
fn initial_settings_placement(
    output: Size<i32, Logical>,
    work: Placement,
    origin: Point<i32, Logical>,
) -> (Placement, bool) {
    let normal = Size::<i32, Logical>::from((764, 590));
    let constrained = normal.w > output.w || normal.h > output.h - work.pos.y;
    let (start, area, size) = if constrained {
        (
            work.pos,
            work.size,
            (
                normal.w.min(work.size.w).max(1),
                normal.h.min(work.size.h).max(1),
            )
                .into(),
        )
    } else {
        (
            Point::<i32, Logical>::from((0, work.pos.y)),
            (output.w, (output.h - work.pos.y).max(1)).into(),
            normal,
        )
    };
    let pos = (
        origin.x.clamp(start.x, start.x + (area.w - size.w).max(0)),
        origin.y.clamp(start.y, start.y + (area.h - size.h).max(0)),
    )
        .into();
    (Placement { pos, size }, constrained)
}

/// Work strictly in window geometry, not the buffer including CSD shadows.
fn dialog_fit(
    outer: Rectangle<i32, Logical>,
    work: Rectangle<i32, Logical>,
    limits: ResizeBounds,
) -> (Point<i32, Logical>, Option<Size<i32, Logical>>) {
    let smaller = Size::from((
        outer.size.w.min(work.size.w).max(1),
        outer.size.h.min(work.size.h).max(1),
    ));
    let target = (smaller != outer.size && limits.permits(smaller)).then_some(smaller);
    let size = target.unwrap_or(outer.size);
    let axis = |pos: i32, start: i32, room: i32, length: i32| {
        pos.clamp(
            start,
            start.saturating_add(room.saturating_sub(length).max(0)),
        )
    };
    (
        (
            axis(outer.loc.x, work.loc.x, work.size.w, size.w),
            axis(outer.loc.y, work.loc.y, work.size.h, size.h),
        )
            .into(),
        target,
    )
}

fn safe_external_title(title: &str) -> String {
    let mut body = String::new();
    let mut whitespace = false;
    let mut count = 0;
    for character in title.chars().take(4_096) {
        if character.is_whitespace() {
            whitespace = !body.is_empty();
            continue;
        }
        if character.is_control()
            || matches!(character, '\u{061c}' | '\u{200e}' | '\u{200f}'
                | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            continue;
        }
        if count + usize::from(whitespace) >= 255 {
            body.push('…');
            break;
        }
        if whitespace {
            body.push(' ');
            count += 1;
            whitespace = false;
        }
        body.push(character);
        count += 1;
    }
    body
}

impl State {
    fn configure_external_decoration(
        &mut self,
        toplevel: ToplevelSurface,
        preference: Option<DecorationMode>,
    ) {
        let surface = toplevel.wl_surface();
        let native = self.desktop.as_ref().is_none_or(|desktop| {
            DesktopApp::ALL
                .iter()
                .any(|&app| desktop.owns_surface(app, surface, &self.display_handle))
        }) || self.files_progress_parent(&toplevel).is_some();
        let mode = if native || preference == Some(DecorationMode::ClientSide) {
            DecorationMode::ClientSide
        } else {
            DecorationMode::ServerSide
        };
        let found=self.tiles.iter().find(|tile|tile.window.toplevel().is_some_and(|top|top.wl_surface()==surface));
        let workspace=found.map_or_else(||self.maximized_placement(),|t|self.workspace_for_tile(t));
        let output=found.map_or(Rectangle::from_size(self.extent),|t|self.window_output_rect(t));
        let height = if mode == DecorationMode::ServerSide {
            SSD_HEIGHT
        } else {
            0
        };
        let arranged = self.tiles.iter().find_map(|tile| {
            let window_mode = tile.requested_mode();
            (window_mode != WindowMode::Normal
                && tile
                    .window
                    .toplevel()
                    .is_some_and(|top| top.wl_surface() == surface))
            .then_some(window_mode)
        });
        let target = arranged.map(|arranged| {
            let target = if arranged == WindowMode::Fullscreen {
                Placement {
                    pos: output.loc,
                    size: output.size,
                }
            } else {
                frame_content_placement(Self::arranged_placement(workspace, arranged), height)
            };
            ConfigurePlacement {
                placement: target,
                mode: arranged,
                resize: None,
            }
        });
        let changed = toplevel.with_pending_state(|state| {
            if state.decoration_mode == Some(mode) {
                return false;
            }
            state.decoration_mode = Some(mode);
            if !native {
                state.bounds = Some((workspace.size.w, (workspace.size.h - height).max(1)).into());
            }
            if let Some(target) = target {
                state.size = Some(target.placement.size);
            }
            true
        });
        if changed {
            if let Some(target) = target
                && let Some(tile) = self.tiles.iter_mut().find(|tile| {
                    tile.window
                        .toplevel()
                        .is_some_and(|top| top.wl_surface() == surface)
                })
            {
                tile.pending_placement = Some(target);
            }
            // Before the first empty commit, send only one combined surface
            // configure containing whichever preference the client settled on.
            if toplevel.is_initial_configure_sent() {
                toplevel.send_pending_configure();
            }
        }
    }
}

impl XdgDecorationHandler for State {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        if let Some(tile) = self.tiles.iter_mut().find(|tile| {
            tile.window
                .toplevel()
                .is_some_and(|top| top.wl_surface() == toplevel.wl_surface())
        }) {
            tile.decoration_live = true;
        }
        self.configure_external_decoration(toplevel, None);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, preference: DecorationMode) {
        self.configure_external_decoration(toplevel, Some(preference));
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        self.configure_external_decoration(toplevel, None);
    }
}

impl XdgShellHandler for State {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg
    }
    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let n = self.sequence % 6;
        self.sequence = (self.sequence + 1) % 6;
        let (min_y, max_y) = self.move_y_bounds();
        let y = if self.desktop.is_some() {
            (34 + 38 * n).clamp(min_y, max_y)
        } else {
            34 + 38 * n
        };
        let window = Window::new_wayland_window(surface.clone());
        self.spaces.assign(window.clone(), None);
        if self.banner_trace() {
            eprintln!(
                "space window mapped-intent desk={}",
                self.current_space().get()
            );
        }
        self.tiles.push(Tile {
            window,
            pos: (30 + 42 * n, y).into(),
            mapped: false,
            minimized: false,
            dock_hidden: false,
            server_decoration: false,
            decoration_live: false,
            accessory_owner: None,
            normal_placement: None,
            fullscreen_return: None,
            compositor_fullscreen: false,
            pending_placement: None,
            mode: WindowMode::Normal,
        });
    }
    fn new_popup(&mut self, surface: PopupSurface, _: PositionerState) {
        if self.session_input_blocked() {
            surface.send_popup_done();
            return;
        }
        if self
            .popups
            .track_popup(PopupKind::Xdg(surface.clone()))
            .is_err()
        {
            surface.send_popup_done();
        }
        self.xdg_popup_changed();
    }
    fn popup_destroyed(&mut self, surface: PopupSurface) {
        self.xdg_popup_destroyed(surface.wl_surface());
    }
    fn grab(&mut self, surface: PopupSurface, seat: WlSeat, serial: Serial) {
        if self.session_input_blocked() {
            surface.send_popup_done();
            return;
        }
        self.grab_xdg_popup(surface, seat, serial);
    }
    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        surface.with_pending_state(|p| {
            p.geometry = positioner.get_geometry();
            p.positioner = positioner;
        });
        // Smithay sends repositioned + popup.configure + xdg_surface.configure as one set.
        surface.send_repositioned(token);
        self.xdg_popup_changed();
    }
    fn move_request(&mut self, surface: ToplevelSurface, seat: WlSeat, serial: Serial) {
        if Seat::<Self>::from_resource(&seat).as_ref() != Some(&self.seat) {
            return;
        }
        let Some(start) = self
            .seat
            .get_pointer()
            .filter(|p| p.has_grab(serial))
            .and_then(|p| p.grab_start_data())
        else {
            return;
        };
        if start.button != 0x110 {
            return;
        }
        let Some((mut grabbed, _)) = start.focus else {
            return;
        };
        while let Some(parent) = get_parent(&grabbed) {
            grabbed = parent;
        }
        if &grabbed != surface.wl_surface() {
            return;
        }
        if let Some(t) = self.tiles.iter().find(|t| {
            self.tile_visible(t)
                && t.window
                    .toplevel()
                    .is_some_and(|top| top.wl_surface() == surface.wl_surface())
                && self.focus.as_ref() == Some(&t.window)
        }) {
            let window = t.window.clone();
            let arranged = t.is_arranged_or_pending();
            let delta = start.location - t.pos.to_f64();
            // Verified native clients ask for move only from their title drag
            // region. Third-party CSD may handle its own title gestures.
            if self.window_command_target().as_ref() == Some(&window) {
                self.title_clicks
                    .arm(window.clone(), start.location, Instant::now());
                self.title_clicks.motion(self.pointer_pos);
            }
            if !arranged {
                self.drag = Some((window, delta));
                eprintln!("interactive move started");
            }
        }
    }
    fn maximize_request(&mut self, surface: ToplevelSurface) {
        self.request_maximized(&surface, true);
    }
    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        self.request_maximized(&surface, false);
    }
    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        output: Option<smithay::reexports::wayland_server::protocol::wl_output::WlOutput>,
    ) {
        let target=output.as_ref().and_then(|resource|self.output_layout.as_ref().and_then(|l|{
            if self.output.owns(resource){Some(l.primary().logical)}
            else{self.secondary_outputs.iter().find(|(_, (o,_))|o.owns(resource)).and_then(|(id,_)|l.get(*id)).map(|p|p.logical)}
        }));
        self.set_fullscreen_on(&surface,true,false,target);
    }
    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        self.set_fullscreen(&surface, false, false);
    }
    fn minimize_request(&mut self, surface: ToplevelSurface) {
        self.minimize_window(&surface);
    }
    fn app_id_changed(&mut self, _: ToplevelSurface) {
        self.refresh_external_windows();
    }

    fn title_changed(&mut self, surface: ToplevelSurface) {
        self.refresh_open_dock_context();
        self.dirty |= self.tiles.iter().any(|tile| {
            tile.ssd_negotiated()
                && tile
                    .window
                    .toplevel()
                    .is_some_and(|top| top.wl_surface() == surface.wl_surface())
        });
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        if let Some(desktop) = self.desktop.as_mut() {
            desktop.note_toplevel_destroyed();
        }
        self.dismiss_root_popups(surface.wl_surface());
        let owns = |w: &Window| {
            w.toplevel()
                .is_some_and(|top| top.wl_surface() == surface.wl_surface())
        };
        if self.session.is_some()
            && let Some(window) = self
                .tiles
                .iter()
                .find(|t| owns(&t.window))
                .map(|t| t.window.clone())
        {
            self.forget_session_window(&window);
        }
        for tile in self.tiles.iter().filter(|tile| owns(&tile.window)) {
            self.spaces.forget(&tile.window);
        }
        self.tiles.retain(|t| !owns(&t.window));
        self.refresh_open_dock_context();
        if self
            .decoration_pressed
            .as_ref()
            .is_some_and(|(window, _, _)| owns(window))
        {
            self.decoration_pressed = None;
        }
        self.update_external_hover();
        self.refresh_external_windows();
        self.window_transitions
            .retain(|intent| !owns(&intent.window));
        if self
            .resize_grab
            .as_ref()
            .is_some_and(|grab| owns(&grab.window))
        {
            self.resize_grab = None;
        }
        if self.drag.as_ref().is_some_and(|(w, _)| owns(w)) {
            self.drag = None;
        }
        if self.focus.as_ref().is_some_and(owns) {
            self.change_focus(self.successor(), SERIAL_COUNTER.next_serial());
        }
        self.dirty = true;
    }
}
impl SeatHandler for State {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;
    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seats
    }
    fn focus_changed(&mut self, seat: &Seat<Self>, focus: Option<&WlSurface>) {
        use smithay::reexports::wayland_server::Resource;
        smithay::wayland::selection::data_device::set_data_device_focus(
            &self.display_handle,
            seat,
            if self.session_input_blocked() {
                None
            } else {
                focus.and_then(Resource::client)
            },
        );
    }
    fn cursor_image(&mut self, _: &Seat<Self>, image: smithay::input::pointer::CursorImageStatus) {
        use smithay::input::pointer::CursorImageStatus;
        // Named requests have Smithay focus/serial validation. Custom surface
        // and hidden requests retain the existing visible compositor fallback.
        let next=match image {
            CursorImageStatus::Named(icon) if !self.session_input_blocked() => icon,
            _ => winit::window::CursorIcon::Default,
        };
        if self.client_cursor_icon!=next {self.client_cursor_icon=next;self.dirty=true;}
    }
}
impl smithay::wayland::tablet_manager::TabletSeatHandler for State {}
smithay::delegate_cursor_shape!(State);
delegate_compositor!(State);
delegate_xdg_shell!(State);
delegate_global_dispatch!(State: [ZxdgDecorationManagerV1: XdgDecorationManagerGlobalData] => XdgDecorationState);
delegate_dispatch!(State: [ZxdgDecorationManagerV1: ()] => XdgDecorationState);

impl Dispatch<ZxdgToplevelDecorationV1, ToplevelSurface> for State {
    fn request(
        state: &mut Self,
        client: &Client,
        resource: &ZxdgToplevelDecorationV1,
        request: zxdg_toplevel_decoration_v1::Request,
        toplevel: &ToplevelSurface,
        handle: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        let destroyed = matches!(request, zxdg_toplevel_decoration_v1::Request::Destroy);
        <XdgDecorationState as Dispatch<ZxdgToplevelDecorationV1, ToplevelSurface, Self>>::request(
            state, client, resource, request, toplevel, handle, init,
        );
        if destroyed {
            // Smithay releases the protocol object but retains the most
            // recently acked enum. The protocol removes SSD at next commit.
            if let Some(tile) = state.tiles.iter_mut().find(|tile| {
                tile.window
                    .toplevel()
                    .is_some_and(|top| top.wl_surface() == toplevel.wl_surface())
            }) {
                tile.decoration_live = false;
            }
        }
    }
}
delegate_shm!(State);
delegate_seat!(State);
delegate_output!(State);
delegate_data_device!(State);

pub fn peer() -> Arc<Peer> {
    Arc::new(Peer::default())
}

#[cfg(test)]
mod decoration_tests {
    use super::*;

    #[test]
    fn dialog_fit_respects_minimum_normal_geometry_and_dock_gap() {
        let work = Rectangle::new((0, 25).into(), (1000, 578).into());
        let limits = ResizeBounds::new((603, 327).into(), (0, 0).into());
        let fitting = Rectangle::new((75, 60).into(), (648, 425).into());
        assert_eq!(dialog_fit(fitting, work, limits), (fitting.loc, None));
        let blender = Rectangle::new((72, 73).into(), (1000, 578).into());
        assert_eq!(dialog_fit(blender, work, limits), (work.loc, None));
        let gtk = Rectangle::new((98, 95).into(), (1231, 949).into());
        assert_eq!(dialog_fit(gtk, work, limits), (work.loc, Some(work.size)));
        let narrow = Rectangle::new((0, 25).into(), (390, 350).into());
        assert_eq!(dialog_fit(gtk, narrow, limits), (narrow.loc, None));
    }

    #[test]
    fn decorated_maximize_places_header_inside_workarea_and_preserves_dock_gap() {
        let workspace = Placement {
            pos: (0, 25).into(),
            size: (1_000, 573).into(),
        };
        let client = frame_content_placement(workspace, SSD_HEIGHT);
        // Only the external frame reserves 30 logical pixels. The client
        // bottom and the settled six-pixel Dock clearance stay unchanged.
        assert_eq!(client.pos, (0, 55).into());
        assert_eq!(client.size, (1_000, 543).into());
        assert_eq!(604 - (client.pos.y + client.size.h), 6);
        let csd = frame_content_placement(workspace, 0);
        assert_eq!(csd.pos, workspace.pos);
        assert_eq!(csd.size, workspace.size);
    }

    #[test]
    fn external_header_hit_targets_end_at_the_thinner_band() {
        let layout = ExternalHeaderLayout::new(720).with_controls(ExternalHeaderControls {
            close: true,
            minimize: true,
            maximize: true,
        });
        assert_eq!(layout.hit((19., 15.)), Some(ChromeHit::Close));
        assert_eq!(layout.hit((42., 15.)), Some(ChromeHit::Minimize));
        assert_eq!(layout.hit((65., 15.)), Some(ChromeHit::Maximize));
        assert_eq!(layout.hit((350., 29.)), Some(ChromeHit::Drag));
        assert_eq!(
            layout.hit((19., 30.)),
            None,
            "the first client row belongs to the app"
        );
        assert_eq!(
            layout.hit((42., 48.)),
            None,
            "no invisible old header interception"
        );
    }

    #[test]
    fn title_ink_keeps_word_boundaries_rejects_bidi_and_marks_truncation() {
        assert_eq!(
            safe_external_title("  Blender\u{0007}\u{202e}\u{200f} \n Scene "),
            "Blender Scene"
        );
        let long = safe_external_title(&"Я".repeat(300));
        assert_eq!(long.chars().count(), 256);
        assert!(long.ends_with('…'));
    }
}

#[cfg(test)]
mod banner_tests {
    use super::*;

    #[test]
    fn persistent_banner_does_not_fake_hover_or_restart_a_visual_timer() {
        let now = Instant::now();
        let mut timer = BannerTimer::new(now);
        timer.set_persistent(true, now);
        assert!(!timer.hovered);
        assert!(timer.deadline.is_none());
        assert!(timer.set_hovered(true, now));
        assert!(timer.set_hovered(false, now));
        assert!(!timer.expired(now + Duration::from_secs(600)));
        timer.set_persistent(false, now);
        assert!(timer.expired(now + BANNER_LIFETIME));
    }

    #[test]
    fn banner_expiry_and_hover_match_the_local_reference() {
        let now = Instant::now();
        let mut timer = BannerTimer::new(now);
        assert!(!timer.expired(now + Duration::from_millis(8499)));
        assert!(timer.expired(now + BANNER_LIFETIME));
        assert!(timer.set_hovered(true, now + Duration::from_secs(1)));
        assert!(!timer.expired(now + Duration::from_secs(60)));
        assert!(!timer.set_hovered(true, now + Duration::from_secs(61)));
        let exit = now + Duration::from_secs(62);
        assert!(timer.set_hovered(false, exit));
        assert!(!timer.expired(exit + Duration::from_millis(8499)));
        assert!(timer.expired(exit + BANNER_LIFETIME));
    }
}

#[cfg(test)]
mod dock_context_tests {
    use super::*;

    #[test]
    fn settings_first_map_fits_small_logical_workspace_but_preserves_normal() {
        let small = Placement {
            pos: (0, 25).into(),
            size: (500, 419).into(),
        };
        let (compact, constrained) =
            initial_settings_placement((500, 500).into(), small, (30, 34).into());
        assert!(constrained);
        assert_eq!((compact.pos.x, compact.pos.y), (0, 25));
        assert_eq!((compact.size.w, compact.size.h), (500, 419));
        let large = Placement {
            pos: (0, 25).into(),
            size: (1000, 578).into(),
        };
        let (normal, constrained) =
            initial_settings_placement((1000, 670).into(), large, (30, 34).into());
        assert!(!constrained);
        assert_eq!((normal.pos.x, normal.pos.y), (30, 34));
        assert_eq!((normal.size.w, normal.size.h), (764, 590));
        let (nudged, constrained) =
            initial_settings_placement((1000, 670).into(), large, (282, 262).into());
        assert!(!constrained);
        assert!(nudged.pos.x + nudged.size.w <= 1000 && nudged.pos.y + nudged.size.h <= 670);
    }

    fn rect(x: i32, y: i32, width: u32, height: u32) -> ShellRect {
        ShellRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn dock_submenu_corridor_spans_facing_padding_and_gap_only() {
        let main = rect(50, 200, 150, 170);
        let right = rect(204, 248, 151, 60);
        assert!(dock_menu_crossing(main, right, 196., 260.));
        assert!(dock_menu_crossing(main, right, 202., 260.));
        assert!(dock_menu_crossing(main, right, 204., 245.));
        assert!(!dock_menu_crossing(main, right, 160., 260.));
        assert!(!dock_menu_crossing(main, right, 202., 340.));

        let main = rect(220, 200, 150, 170);
        let left = rect(69, 248, 146, 60);
        assert!(dock_menu_crossing(main, left, 222., 260.));
        assert!(dock_menu_crossing(main, left, 217., 260.));
        assert!(!dock_menu_crossing(main, left, 217., 346.));

        let above = rect(219, 116, 151, 80);
        assert!(dock_menu_crossing(main, above, 270., 198.));
        assert!(!dock_menu_crossing(main, above, 110., 198.));
    }
}

#[cfg(test)]
mod control_presentation_tests {
    use super::*;
    use veyra_shell::ControlKind;
    use veyra_ui::network_ipc::*;
    #[test]
    fn error_belongs_to_exact_popup_and_clears_only_on_same_control_success() {
        let volume = Some(ControlKind::Volume);
        let bright = Some(ControlKind::Brightness);
        assert_eq!(control_popup_outcome(None, 3, Some(2), volume, true), None);
        assert_eq!(control_popup_outcome(None, 3, None, volume, true), None);
        let failure = control_popup_outcome(None, 3, Some(3), volume, true);
        assert_eq!(failure, volume);
        assert_eq!(
            control_popup_outcome(failure, 3, Some(3), bright, false),
            volume
        );
        assert_eq!(
            control_popup_outcome(failure, 3, Some(3), volume, false),
            None
        );
        assert_eq!(control_popup_outcome(None, 4, Some(3), volume, true), None);
    }
    #[test]
    fn cc_network_label_requires_actual_current_active_ap_and_safe_text() {
        let mut wifi = WifiSnapshot {
            enabled: Some(true),
            state: RadioState::Connected,
            current: Some(NetworkKey(5)),
            networks: Some(vec![WifiNetwork {
                key: NetworkKey(5),
                label: "Synthetic QA".into(),
                signal: Some(80),
                security: WifiSecurity::Personal,
                saved: true,
                active: true,
                joinable: false,
            }]),
            ..Default::default()
        };
        assert_eq!(verified_wifi_display_label(&wifi), Some("Synthetic QA"));
        wifi.current = Some(NetworkKey(7));
        assert_eq!(verified_wifi_display_label(&wifi), None);
        wifi.current = Some(NetworkKey(5));
        wifi.networks.as_mut().unwrap()[0].active = false;
        assert_eq!(verified_wifi_display_label(&wifi), None);
        wifi.networks.as_mut().unwrap()[0].active = true;
        wifi.state = RadioState::Connecting;
        assert_eq!(verified_wifi_display_label(&wifi), None);
        wifi.state = RadioState::Connected;
        wifi.networks.as_mut().unwrap()[0].label = "QA\u{202e}unsafe".into();
        assert_eq!(verified_wifi_display_label(&wifi), None);
        wifi.networks.as_mut().unwrap()[0].label = "a".repeat(129);
        assert_eq!(verified_wifi_display_label(&wifi), None);
    }
}
