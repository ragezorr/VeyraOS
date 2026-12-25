//! The nested Veyra shell's layout and CPU artwork. No process spawning,
//! graphics device access, compositor state, socket handling or host settings.
mod lock_screen;
pub mod secure_power_menu;
pub mod glass_material;
pub use lock_screen::{LoginLanguage,
    LockScreenView, SessionAction, SessionAuthFeedback, SessionAuthMode, SessionAuthView,
    SessionScreen, render_lock_screen, session_primary_button, session_password_field, session_submit_button, session_password_help_available,
};
mod arrange_menu;
pub use arrange_menu::{ArrangeCell, ArrangeMenu, paint_arrange_menu};
mod dock_menu;
mod power_dialog;
pub use power_dialog::{PowerDialogButton, PowerDialogView, session_action, power_dialog_bounds, power_dialog_button_bounds, power_dialog_hit, power_dialog_patch, render_power_dialog, render_power_dialog_with_material};
mod downloads_stack;
pub use downloads_stack::{DownloadsView, DownloadTile, DownloadsStatus, MAX_DOWNLOAD_TILES, downloads_bounds, downloads_patch, downloads_tail_x, downloads_hit, downloads_cell, downloads_step, render_downloads};
pub use dock_menu::{
    DOCK_MENU_TAIL_HEIGHT, DockMenuItem, DockMenuRow, DockMenuSubmenu, DockMenuView,
    MAX_DOCK_MENU_ROWS, dock_menu_bounds, dock_menu_hit, dock_menu_patch, dock_menu_row_bounds,
    dock_menu_tail_x, dock_submenu_bounds, dock_submenu_hit, dock_submenu_patch,
    dock_submenu_row_bounds, render_dock_menu, render_dock_submenu,
};

use std::borrow::Cow;

use tiny_skia::{
    Color, FillRule, GradientStop, LinearGradient, Paint, Path, PathBuilder, Point, RadialGradient,
    SpreadMode, Stroke, Transform,
};
use veyra_ui::{Box2, Fonts, Painter, Pixmap, rgb};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum App {
    Settings,
    Notes,
    Files,
    Monitor,
}
impl App {
    pub const ALL: [Self; 4] = [Self::Settings, Self::Notes, Self::Files, Self::Monitor];
    pub const COUNT: usize = Self::ALL.len();
    pub const fn app_id(&self) -> &'static str {
        match self {
            Self::Settings => "local.veyra.Settings",
            Self::Notes => "local.veyra.Notes",
            Self::Files => "local.veyra.Files",
            Self::Monitor => "local.veyra.Monitor",
        }
    }
    pub const fn binary(&self) -> &'static str {
        match self {
            Self::Settings => "veyra-settings",
            Self::Notes => "veyra-notes",
            Self::Files => "veyra-files",
            Self::Monitor => "veyra-monitor",
        }
    }
}

/// Session catalog slots are bounded, ordered, and independent of native
/// app enum discriminants. The compositor owns stable app identity behind
/// each slot; the shell only projects geometry and supplied display data.
pub const MAX_EXTERNAL_DOCK_SLOTS: usize = 4;
/// Stable hover addresses for native window thumbnails and two system items.
pub const MAX_RIGHT_DOCK_SLOTS: usize = App::COUNT + 2;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockTarget {
    Native(App),
    External(usize),
    System(DockSystemItem),
    Thumbnail(App),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockSystemItem {
    Downloads,
    Trash,
}
impl DockSystemItem {
    pub const ALL: [Self; 2] = [Self::Downloads, Self::Trash];
    pub const fn label(self) -> &'static str {
        match self {
            Self::Downloads => "Загрузки",
            Self::Trash => "Корзина",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExternalDockItem {
    pub label: String,
    pub icon: Option<NotificationIcon>,
    pub running: bool,
    pub badge: u8,
}

/// Session-local unseen notification counts for pinned native applications.
/// The shell never derives these from app names or notification text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DockBadges([u8; App::COUNT]);

impl DockBadges {
    pub fn add_unseen(&mut self, app: App) {
        let count = &mut self.0[app as usize];
        *count = count.saturating_add(1).min(100);
    }

    pub fn count(self, app: App) -> u8 {
        self.0[app as usize]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrashAvailability {
    #[default]
    Unknown,
    Empty,
    Full,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub settings: bool,
    pub notes: bool,
    pub files: bool,
    pub monitor: bool,
    pub dock_badges: DockBadges,
    pub trash: TrashAvailability,
}
impl Status {
    fn is_running(self, app: App) -> bool {
        match app {
            App::Settings => self.settings,
            App::Notes => self.notes,
            App::Files => self.files,
            App::Monitor => self.monitor,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}
impl Rect {
    pub fn contains(self, x: f64, y: f64) -> bool {
        let (left, top) = (f64::from(self.x), f64::from(self.y));
        x >= left
            && x < left + f64::from(self.width)
            && y >= top
            && y < top + f64::from(self.height)
    }
}
/// Quantized transient roster geometry. Stored in Layout so the raster,
/// glass coverage, hit testing, and thumbnail geometry agree on every frame.
/// Offsets are logical sixteenths of a pixel; presence is 0..1000.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DockRosterPose {
    pub width_delta: i32,
    pub native_offset: [i32; App::COUNT],
    pub external_offset: [i32; MAX_EXTERNAL_DOCK_SLOTS],
    pub native_presence: [u16; App::COUNT],
    pub external_presence: [u16; MAX_EXTERNAL_DOCK_SLOTS],
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    width: u32,
    height: u32,
    legacy_two: bool,
    external_count: u8,
    monitor_visible: bool,
    native_apps: Option<[Option<App>; App::COUNT - 1]>,
    minimized: [bool; App::COUNT],
    roster_pose: Option<DockRosterPose>,
    dock_y_offset: i32,
    right_steps: [u16; MAX_RIGHT_DOCK_SLOTS],
    system_items: bool,
    size_percent: u8,
    magnification_percent: u8,
    show_indicators: bool,
    minimize_into_app: bool,
}
impl Layout {
    pub const fn new(logical_w: u32, logical_h: u32) -> Self {
        Self {
            width: logical_w,
            height: logical_h,
            legacy_two: false,
            external_count: 0,
            monitor_visible: false,
            native_apps: None,
            minimized: [false; App::COUNT],
            roster_pose: None,
            dock_y_offset: 0,
            right_steps: [0; MAX_RIGHT_DOCK_SLOTS],
            system_items: false,
            size_percent: 100,
            magnification_percent: 100,
            show_indicators: true,
            minimize_into_app: false,
        }
    }
    pub fn with_dock_preferences(mut self, prefs: veyra_ui::dock_preferences::Preferences) -> Self {
        self.size_percent = prefs.size_percent.clamp(70, 130);
        self.magnification_percent = prefs.magnification_percent.min(150);
        self.show_indicators = prefs.show_indicators;
        self.minimize_into_app = prefs.minimize_into_app;
        if self.minimize_into_app {
            self.minimized = [false; App::COUNT];
        }
        self
    }
    pub const fn with_system_items(mut self, visible: bool) -> Self {
        self.system_items = visible;
        self
    }
    pub const fn system_items(&self) -> bool {
        self.system_items && !self.legacy_two
    }
    pub const fn magnification_percent(&self) -> u8 {
        self.magnification_percent
    }
    pub fn with_roster_pose(mut self, pose: DockRosterPose) -> Self {
        self.roster_pose = Some(pose);
        self
    }
    pub const fn base_layout(mut self) -> Self {
        self.roster_pose = None;
        self.dock_y_offset = 0;
        self.right_steps = [0; MAX_RIGHT_DOCK_SLOTS];
        self
    }
    pub const fn with_right_steps(mut self, steps: [u16; MAX_RIGHT_DOCK_SLOTS]) -> Self {
        self.right_steps = steps;
        self
    }
    pub const fn with_dock_y_offset(mut self, offset: i32) -> Self {
        self.dock_y_offset = offset;
        self
    }
    pub const fn dock_y_offset(&self) -> i32 {
        self.dock_y_offset
    }
    pub const fn roster_pose(&self) -> Option<DockRosterPose> {
        self.roster_pose
    }
    /// Preserve the established two-icon pixel fixtures without affecting the desktop default.
    pub const fn with_legacy_two(mut self, legacy_two: bool) -> Self {
        self.legacy_two = legacy_two;
        self
    }
    pub const fn with_monitor(mut self, visible: bool) -> Self {
        self.monitor_visible = visible;
        self
    }
    /// Files stays first. State supplies the ordered optional native apps;
    /// retaining a static slice keeps the legacy geometry/motion API intact.
    pub const fn with_native_apps(mut self, apps: [Option<App>; App::COUNT - 1]) -> Self {
        self.native_apps = Some(apps);
        self
    }
    pub fn dock_apps(&self) -> &'static [App] {
        use App::{Files, Monitor, Notes, Settings};
        if self.legacy_two {
            return &[Notes, Settings];
        }
        match self.native_apps {
            Some([None, None, None]) => &[Files],
            Some([Some(Notes), None, None]) => &[Files, Notes],
            Some([Some(Settings), None, None]) => &[Files, Settings],
            Some([Some(Monitor), None, None]) => &[Files, Monitor],
            Some([Some(Notes), Some(Settings), None]) => &[Files, Notes, Settings],
            Some([Some(Notes), Some(Monitor), None]) => &[Files, Notes, Monitor],
            Some([Some(Settings), Some(Notes), None]) => &[Files, Settings, Notes],
            Some([Some(Settings), Some(Monitor), None]) => &[Files, Settings, Monitor],
            Some([Some(Monitor), Some(Notes), None]) => &[Files, Monitor, Notes],
            Some([Some(Monitor), Some(Settings), None]) => &[Files, Monitor, Settings],
            Some([Some(Notes), Some(Settings), Some(Monitor)]) => &[Files, Notes, Settings, Monitor],
            Some([Some(Notes), Some(Monitor), Some(Settings)]) => &[Files, Notes, Monitor, Settings],
            Some([Some(Settings), Some(Notes), Some(Monitor)]) => &[Files, Settings, Notes, Monitor],
            Some([Some(Settings), Some(Monitor), Some(Notes)]) => &[Files, Settings, Monitor, Notes],
            Some([Some(Monitor), Some(Notes), Some(Settings)]) => &[Files, Monitor, Notes, Settings],
            Some([Some(Monitor), Some(Settings), Some(Notes)]) => &[Files, Monitor, Settings, Notes],
            _ if self.monitor_visible => &[Files, Notes, Settings, Monitor],
            _ => &[Files, Notes, Settings],
        }
    }
    pub fn with_external_count(mut self, count: usize) -> Self {
        self.external_count = count.min(MAX_EXTERNAL_DOCK_SLOTS) as u8;
        self
    }

    pub const fn external_count(&self) -> usize {
        if self.legacy_two {
            0
        } else {
            self.external_count as usize
        }
    }

    fn application_count(&self) -> u32 {
        (self.dock_apps().len() + self.external_count()) as u32
    }

    pub fn external_icon(&self, index: usize) -> Option<Rect> {
        if index >= self.external_count() {
            return None;
        }
        let r = self.dock();
        let m = self.dock_metrics();
        let shift = (self.dock_apps().len() + index) as u32 * (m.cell + m.gap);
        Some(Rect {
            x: r.x + (m.pad + shift) as i32,
            y: self.icon_top().floor() as i32,
            width: m.cell,
            height: m.art,
        })
    }

    /// The compositor supplies only verified, retained window surfaces.
    pub fn with_minimized(mut self, minimized: [bool; App::COUNT]) -> Self {
        self.minimized = App::ALL.map(|app| {
            !self.minimize_into_app && minimized[app as usize] && self.dock_apps().contains(&app)
        });
        self
    }
    fn minimized_apps(&self) -> impl DoubleEndedIterator<Item = App> + '_ {
        self.dock_apps()
            .iter()
            .copied()
            .filter(|app| self.minimized[*app as usize])
    }
    fn minimized_count(&self) -> u32 {
        self.minimized_apps().count() as u32
    }
    fn right_count(&self) -> u32 {
        self.minimized_count() + if self.system_items() { 2 } else { 0 }
    }
    fn minimized_gutter(&self) -> u32 {
        if self.right_count() == 0 {
            0
        } else {
            (self.width / 16).min(8)
        }
    }
    pub fn bar(&self) -> Rect {
        Rect {
            x: 0,
            y: 0,
            width: self.width,
            height: 25.min(self.height),
        }
    }
    fn dock_metrics(&self) -> DockMetrics {
        let mut m = match self.width {
            1200.. => DockMetrics {
                cell: 45,
                art: 40,
                gap: 4,
                pad: 9,
                height: 63,
                radius: 20.,
            },
            901..=1199 => DockMetrics {
                cell: 40,
                art: 36,
                gap: 5,
                pad: 9,
                height: 57,
                radius: 18.,
            },
            706..=900 => DockMetrics {
                cell: 35,
                art: 33,
                gap: 4,
                pad: 9,
                height: 47,
                radius: 15.,
            },
            431..=705 => DockMetrics {
                cell: 32,
                art: 30,
                gap: 3,
                pad: 9,
                height: 45,
                radius: 15.,
            },
            341..=430 => DockMetrics {
                cell: 29,
                art: 27,
                gap: 2,
                pad: 6,
                height: 41,
                radius: 15.,
            },
            _ => DockMetrics {
                cell: 25,
                art: 24,
                gap: 1,
                pad: 5,
                height: 41,
                radius: 15.,
            },
        };
        if self.size_percent != 100 {
            let scale = f32::from(self.size_percent) / 100.;
            let pixels = |n: u32| (n as f32 * scale).round() as u32;
            m.cell = pixels(m.cell);
            m.art = pixels(m.art);
            m.gap = pixels(m.gap);
            m.pad = pixels(m.pad);
            m.height = pixels(m.height);
            m.radius *= scale;
        }
        // Fit the user's selected size into even a compact viewport.
        m.height = m.height.min(self.height.saturating_sub(32));
        m.pad = m.pad.min(self.width / 8);
        m.gap = m.gap.min(self.width / 8);
        let count = self.application_count() + self.right_count();
        let space = self
            .width
            .saturating_sub(2 * m.pad + self.minimized_gutter());
        m.gap = m.gap.min(space / count.saturating_sub(1).max(1));
        m.cell = m
            .cell
            .min(space.saturating_sub((count - 1) * m.gap) / count);
        m.art = m.art.min(m.cell).min(m.height.saturating_sub(4));
        m
    }
    pub fn dock(&self) -> Rect {
        let m = self.dock_metrics();
        let count = self.application_count() + self.right_count();
        let width = count * m.cell + (count - 1) * m.gap + 2 * m.pad + self.minimized_gutter();
        Rect {
            x: ((self.width - width) / 2) as i32,
            y: (self.height.saturating_sub(m.height + 4) as i32).saturating_add(self.dock_y_offset),
            width,
            height: m.height,
        }
    }
    /// The effective V41 media-query radius, independent of expansion.
    pub fn dock_radius(&self) -> f32 {
        let r = self.dock();
        self.dock_metrics()
            .radius
            .min(r.width as f32 / 2.)
            .min(r.height as f32 / 2.)
    }
    fn icon_top(&self) -> f32 {
        let r = self.dock();
        let m = self.dock_metrics();
        // align-items:center in height less padding 5px (top), 7px (bottom).
        r.y as f32 + ((r.height as f32 - m.art as f32 - 2.) * 0.5).max(0.)
    }
    fn dock_indicator_center_y(&self) -> f32 {
        // macOS 27 reference: an 8-device-pixel dot at 2×, centered
        // 11 device pixels above the lower edge of the glass. Retain
        // clearance from the icon and lower rim on compact viewports.
        let tray = self.dock();
        let bottom = tray.y as f32 + tray.height as f32;
        let art_bottom = self.icon_top() + self.dock_art_size();
        (bottom - 5.5).max(art_bottom + 4.).min(bottom - 2.5)
    }
    pub fn icon(&self, app: App) -> Rect {
        let r = self.dock();
        let m = self.dock_metrics();
        let Some(index) = self.dock_apps().iter().position(|a| *a == app) else {
            return Rect {
                x: r.x,
                y: self.icon_top().floor() as i32,
                width: 0,
                height: 0,
            };
        };
        let shift = index as u32 * (m.cell + m.gap);
        Rect {
            x: r.x + (m.pad + shift) as i32,
            y: self.icon_top().floor() as i32,
            width: m.cell,
            height: m.art,
        }
    }
    fn right_slots(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        let visible = self.system_items();
        std::iter::once(App::COUNT).filter(move |_| visible)
            .chain(self.minimized_apps().map(|app| app as usize))
            .chain(std::iter::once(App::COUNT + 1).filter(move |_| visible))
    }
    fn right_growth(&self, index: usize) -> f32 {
        f32::from(self.right_steps[index].min(830)) / 1000.
    }
    fn right_growth_sum(&self) -> f32 {
        self.right_slots().map(|i| self.right_growth(i)).sum()
    }
    fn fit_growth(&self, native: [f32; App::COUNT], extra: [f32; MAX_EXTERNAL_DOCK_SLOTS]) -> f32 {
        let grow = |scale: f32| if scale.is_finite() { (scale - 1.).clamp(0., 0.83) } else { 0. };
        let sum = (self.dock_apps().iter().map(|app|grow(native[*app as usize])).sum::<f32>()
            + extra[..self.external_count()].iter().copied().map(grow).sum::<f32>()
            + self.right_growth_sum()) * self.dock_art_size() * 1.12;
        let rack = self.dock();
        let gutter = 3_f32.min(rack.x as f32)
            .min(self.width as f32 - rack.x as f32 - rack.width as f32).max(0.);
        let room = (self.width as f32 - rack.width as f32 - 2. * gutter).max(0.);
        if sum > 0. { (room / sum).min(1.) } else { 1. }
    }
    // Place the complete right-hand rack backwards from the same presented
    // tray edge that the application solver expands. Expanded cell widths
    // reserve the actual growth, keeping adjacent icons and divider apart.
    fn right_slot_pose(&self, key: usize, rack: VisualTray, fit: f32) -> Option<(Rect,DockIcon)> {
        let m = self.dock_metrics();
        let art = m.art as f32;
        let mut edge = rack.x + rack.width - m.pad as f32;
        for index in self.right_slots().rev() {
            let g = self.right_growth(index) * fit;
            let w = m.cell as f32 + art * g * 1.12;
            let left = edge - w;
            if index == key {
                let icon = DockIcon { center: (edge+left)*0.5, size: art*(1.+g),
                    top: self.icon_top()-art*g-1.4*g };
                let x = left.round() as i32;
                let top = (icon.top-2.).round() as i32;
                let bottom = (self.icon_top()+art+6.).round() as i32;
                return Some((Rect { x,y:top,width:(edge.round() as i32-x).max(0) as u32,
                    height:(bottom-top).max(0) as u32 }, icon));
            }
            edge = left - m.gap as f32;
        }
        None
    }
    fn thumbnail_cell(&self, index: usize, rack: VisualTray, fit: f32) -> Rect {
        let key = self.minimized_apps().nth(index).expect("visible thumbnail") as usize;
        self.right_slot_pose(key, rack, fit).expect("visible thumbnail pose").0
    }
    fn system_key(item: DockSystemItem) -> usize {
        match item { DockSystemItem::Downloads => App::COUNT, DockSystemItem::Trash => App::COUNT+1 }
    }
    fn system_cell(&self, item: DockSystemItem, rack: VisualTray, fit: f32) -> Option<Rect> {
        self.right_slot_pose(Self::system_key(item), rack, fit).map(|p|p.0)
    }
    fn first_right_cell(&self, rack: VisualTray, fit: f32) -> Rect {
        self.system_cell(DockSystemItem::Downloads, rack, fit)
            .unwrap_or_else(|| self.thumbnail_cell(0, rack, fit))
    }
    fn system_pose(&self, item: DockSystemItem, rack: VisualTray, fit: f32) -> Option<DockIcon> {
        self.right_slot_pose(Self::system_key(item), rack, fit).map(|p|p.1)
    }
    pub fn system_item_rect(
        &self, item: DockSystemItem, native: [f32; App::COUNT],
        extra: [f32; MAX_EXTERNAL_DOCK_SLOTS],
    ) -> Option<Rect> {
        self.system_cell(item, self.visual_tray_precise_with_external(native, extra), self.fit_growth(native, extra))
    }
    pub fn right_base_rects(&self) -> [Option<Rect>; MAX_RIGHT_DOCK_SLOTS] {
        let base = self.base_layout();
        let r = base.dock();
        let rack = VisualTray { x:r.x as f32, y:r.y as f32, width:r.width as f32, height:r.height as f32 };
        std::array::from_fn(|i| base.right_slot_pose(i,rack,1.).map(|p|p.0))
    }

    /// Content rectangle of the actual retained client surface in the Dock.
    pub fn thumbnail(&self, app: App, magnification: [f32; App::COUNT]) -> Option<Rect> {
        self.thumbnail_with_external(app, magnification, [1.; MAX_EXTERNAL_DOCK_SLOTS])
    }

    pub fn thumbnail_with_external(
        &self,
        app: App,
        native: [f32; App::COUNT],
        extra: [f32; MAX_EXTERNAL_DOCK_SLOTS],
    ) -> Option<Rect> {
        let rack = self.visual_tray_precise_with_external(native, extra);
        if !self.system_items() && self.right_growth_sum() == 0. {
            let index = self.minimized_apps().position(|candidate| candidate == app)?;
            let cell = self.thumbnail_cell(index, rack, self.fit_growth(native,extra));
            let art = self.dock_metrics().art;
            let width = (art as f32 * 0.86).round() as u32;
            let height = (art as f32 * 0.60).round() as u32;
            return (width > 0 && height > 0).then_some(Rect {
                x: cell.x + (cell.width-width) as i32/2,
                y: cell.y + 2 + (art-height) as i32/2,
                width,height,
            });
        }
        let (_, icon) = self.right_slot_pose(app as usize, rack, self.fit_growth(native, extra))?;
        let width = (icon.size * 0.86).round() as u32;
        let height = (icon.size * 0.60).round() as u32;
        (width > 0 && height > 0).then_some(Rect {
            x: (icon.center - width as f32*0.5).round() as i32,
            y: (icon.top + (icon.size-height as f32)*0.5).round() as i32,
            width, height,
        })

    }
    pub fn hit(&self, x: f64, y: f64) -> Option<App> {
        self.visual_hit(x, y, [1.; App::COUNT])
    }

    pub fn dock_art_size(&self) -> f32 {
        self.dock_metrics().art as f32
    }

    /// V41's nonoverlapping hit-cell split follows the painted icon sizes.
    /// Callers can pin a pressed app while animating, as the original does.
    pub fn visual_hit(&self, x: f64, y: f64, magnification: [f32; App::COUNT]) -> Option<App> {
        if self.external_count() > 0 {
            return match self.visual_hit_target(x, y, magnification, [1.; MAX_EXTERNAL_DOCK_SLOTS])
            {
                Some(DockTarget::Native(app) | DockTarget::Thumbnail(app)) => Some(app),
                _ => None,
            };
        }
        let (rack, icons) = self.dock_pose(magnification);
        let fit = self.fit_growth(magnification, [1.; MAX_EXTERNAL_DOCK_SLOTS]);
        for (i, app) in self.minimized_apps().enumerate() {
            if self.thumbnail_cell(i, rack, fit).contains(x, y) {
                return Some(app);
            }
        }
        let (x, y) = (x as f32, y as f32);
        let m = self.dock_metrics();
        let h = m.art as f32;
        if h == 0. {
            return None;
        }
        let apps = self.dock_apps();
        let split = |left: DockIcon, right: DockIcon| {
            ((left.center + right.center + (left.size - right.size) * 0.5) * 0.5)
                .max(left.center + 1.)
                .min(right.center - 1.)
        };
        let bottom = self.icon_top() + h + 6.;
        apps.iter().enumerate().find_map(|(i, &app)| {
            let icon = icons[app as usize];
            let min = if i == 0 {
                (rack.x + 1.)
                    .min(icon.center - m.cell as f32 * 0.52)
                    .max(0.)
            } else {
                split(icons[apps[i - 1] as usize], icon)
            };
            let max = if i == apps.len() - 1 && self.right_count() > 0 {
                self.first_right_cell(rack, fit).x as f32 - m.gap as f32 * 0.5
            } else if i == apps.len() - 1 {
                (rack.x + rack.width - 1.)
                    .max(icon.center + m.cell as f32 * 0.52)
                    .min(self.width as f32)
            } else {
                split(icon, icons[apps[i + 1] as usize])
            };
            (icon.size >= 4. && x >= min && x < max && y >= icon.top - 2. && y <= bottom)
                .then_some(app)
        })
    }

    pub fn visual_hit_target(
        &self,
        x: f64,
        y: f64,
        native: [f32; App::COUNT],
        extra: [f32; MAX_EXTERNAL_DOCK_SLOTS],
    ) -> Option<DockTarget> {
        let (rack, icons, externals) = self.dock_pose_with_external(native, extra);
        let fit = self.fit_growth(native, extra);
        for item in DockSystemItem::ALL {
            if self
                .system_cell(item, rack, fit)
                .is_some_and(|cell| cell.contains(x, y))
            {
                return Some(DockTarget::System(item));
            }
        }
        for (i, app) in self.minimized_apps().enumerate() {
            if self.thumbnail_cell(i, rack, fit).contains(x, y) {
                // Legacy fixture layouts keep their old app-target API.
                return Some(if self.system_items() { DockTarget::Thumbnail(app) } else { DockTarget::Native(app) });
            }
        }
        if self.external_count() == 0 {
            return self.visual_hit(x, y, native).map(DockTarget::Native);
        }
        let (x, y) = (x as f32, y as f32);
        let m = self.dock_metrics();
        if m.art == 0 {
            return None;
        }
        let apps = self.dock_apps();
        let count = self.application_count() as usize;
        let cell = |i: usize| {
            apps.get(i)
                .map_or_else(|| externals[i - apps.len()], |app| icons[*app as usize])
        };
        let split = |left: DockIcon, right: DockIcon| {
            ((left.center + right.center + (left.size - right.size) * 0.5) * 0.5)
                .max(left.center + 1.)
                .min(right.center - 1.)
        };
        let bottom = self.icon_top() + m.art as f32 + 6.;
        (0..count).find_map(|i| {
            let icon = cell(i);
            let min = if i == 0 {
                (rack.x + 1.)
                    .min(icon.center - m.cell as f32 * 0.52)
                    .max(0.)
            } else {
                split(cell(i - 1), icon)
            };
            let max = if i + 1 == count && self.right_count() > 0 {
                self.first_right_cell(rack, fit).x as f32 - m.gap as f32 * 0.5
            } else if i + 1 == count {
                (rack.x + rack.width - 1.)
                    .max(icon.center + m.cell as f32 * 0.52)
                    .min(self.width as f32)
            } else {
                split(icon, cell(i + 1))
            };
            (icon.size >= 4. && x >= min && x < max && y >= icon.top - 2. && y <= bottom).then(
                || {
                    apps.get(i).map_or_else(
                        || DockTarget::External(i - apps.len()),
                        |app| DockTarget::Native(*app),
                    )
                },
            )
        })
    }

    /// Rounded bounds for callers that only need approximate layout.
    pub fn visual_tray(&self, magnification: [f32; App::COUNT]) -> Rect {
        self.visual_tray_with_external(magnification, [1.; MAX_EXTERNAL_DOCK_SLOTS])
    }
    pub fn visual_tray_with_external(
        &self,
        native: [f32; App::COUNT],
        extra: [f32; MAX_EXTERNAL_DOCK_SLOTS],
    ) -> Rect {
        let r = self.visual_tray_precise_with_external(native, extra);
        let x = r.x.round() as i32;
        Rect {
            x,
            y: r.y as i32,
            width: ((r.x + r.width).round() as i32 - x).max(0) as u32,
            height: r.height as u32,
        }
    }
    /// Unrounded visual bounds used by both raster decorations and GL coverage.
    pub fn visual_tray_precise(&self, magnification: [f32; App::COUNT]) -> VisualTray {
        self.dock_pose(magnification).0
    }
    pub fn visual_tray_precise_with_external(
        &self,
        native: [f32; App::COUNT],
        extra: [f32; MAX_EXTERNAL_DOCK_SLOTS],
    ) -> VisualTray {
        self.dock_pose_with_external(native, extra).0
    }

    fn dock_pose(&self, magnification: [f32; App::COUNT]) -> (VisualTray, [DockIcon; App::COUNT]) {
        let (tray, icons, _) =
            self.dock_pose_with_external(magnification, [1.; MAX_EXTERNAL_DOCK_SLOTS]);
        (tray, icons)
    }

    fn dock_pose_with_external(
        &self,
        native: [f32; App::COUNT],
        extra: [f32; MAX_EXTERNAL_DOCK_SLOTS],
    ) -> (
        VisualTray,
        [DockIcon; App::COUNT],
        [DockIcon; MAX_EXTERNAL_DOCK_SLOTS],
    ) {
        let (mut tray, mut icons, mut externals) =
            self.static_dock_pose_with_external(native, extra);
        if let Some(pose) = self.roster_pose {
            let transform = |icon: &mut DockIcon, offset: i32, presence: u16| {
                let old_size = icon.size;
                icon.center += offset as f32 / 16.;
                icon.size *= presence.min(1000) as f32 / 1000.;
                // Keep the bottom edge anchored while a new icon grows.
                icon.top += old_size - icon.size;
            };
            for (i, icon) in icons.iter_mut().enumerate() {
                transform(icon, pose.native_offset[i], pose.native_presence[i]);
            }
            for (i, icon) in externals.iter_mut().enumerate() {
                transform(icon, pose.external_offset[i], pose.external_presence[i]);
            }
            let delta = pose.width_delta as f32 / 16.;
            let mut left = tray.x - delta * 0.5;
            let mut right = tray.x + tray.width + delta * 0.5;
            // A magnified surviving icon need not shrink merely because a peer
            // has vanished. Keep its ink within the tray during interpolation.
            for icon in icons
                .iter()
                .chain(externals.iter())
                .filter(|i| i.size >= 4.)
            {
                left = left.min(icon.center - icon.size * 0.5 - 3.);
                right = right.max(icon.center + icon.size * 0.5 + 3.);
            }
            tray.x = left.clamp(0., self.width as f32);
            tray.width = right.clamp(tray.x, self.width as f32) - tray.x;
        }
        (tray, icons, externals)
    }

    /// Exact original solver for the fixed app sets. Dynamic slots use a
    /// separate branch so zero-slot legacy factors/pixels do not change.
    fn static_dock_pose_with_external(
        &self,
        native: [f32; App::COUNT],
        extra: [f32; MAX_EXTERNAL_DOCK_SLOTS],
    ) -> (
        VisualTray,
        [DockIcon; App::COUNT],
        [DockIcon; MAX_EXTERNAL_DOCK_SLOTS],
    ) {
        let count = self.external_count();
        let mut extra_icons = [DockIcon::EMPTY; MAX_EXTERNAL_DOCK_SLOTS];
        if count == 0 && self.right_growth_sum() == 0. {
            let (tray, icons) = self.native_dock_pose(native);
            return (tray, icons, extra_icons);
        }
        let rack = self.dock();
        let m = self.dock_metrics();
        let art = m.art as f32;
        let grow = |scale: f32| {
            if scale.is_finite() {
                (scale - 1.).clamp(0., 0.83)
            } else {
                0.
            }
        };
        let native_growth = native.map(grow);
        let extra_growth = extra.map(grow);
        let apps = self.dock_apps();
        let extra_shown = &extra_growth[..count];
        let widths = apps
            .iter()
            .map(|&app| native_growth[app as usize])
            .chain(extra_shown.iter().copied())
            .map(|growth| art * growth * 1.12);
        let sum: f32 = widths.sum::<f32>() + self.right_growth_sum() * art * 1.12;
        let rack_left = rack.x as f32;
        let rack_right = rack_left + rack.width as f32;
        let gutter = 3_f32
            .min(rack_left)
            .min(self.width as f32 - rack_right)
            .max(0.);
        let room = (self.width as f32 - rack.width as f32 - 2. * gutter).max(0.);
        let factor = if sum > 0. { (room / sum).min(1.) } else { 1. };
        let total = sum * factor;
        let top = self.icon_top();
        let pitch = (m.cell + m.gap) as f32;
        let start = rack_left + m.pad as f32 + m.cell as f32 / 2.;
        let mut cursor = -total * 0.5;
        let mut place = |index: usize, growth: f32| {
            let shift_width = art * growth * 1.12 * factor;
            let center = start + pitch * index as f32 + cursor + shift_width * 0.5;
            cursor += shift_width;
            let g = growth * factor;
            DockIcon {
                center,
                top: top - art * g - 1.4 * g,
                size: art * (1. + g),
            }
        };
        let mut native_icons = [DockIcon::EMPTY; App::COUNT];
        for (i, &app) in apps.iter().enumerate() {
            native_icons[app as usize] = place(i, native_growth[app as usize]);
        }
        for (i, &growth) in extra_shown.iter().enumerate() {
            extra_icons[i] = place(apps.len() + i, growth);
        }
        let x = (rack_left - total * 0.5).clamp(0., self.width as f32);
        let end = (rack_right + total * 0.5).clamp(x, self.width as f32);
        (
            VisualTray {
                x,
                y: rack.y as f32,
                width: end - x,
                height: rack.height as f32,
            },
            native_icons,
            extra_icons,
        )
    }

    fn native_dock_pose(
        &self,
        magnification: [f32; App::COUNT],
    ) -> (VisualTray, [DockIcon; App::COUNT]) {
        let rack = self.dock();
        let m = self.dock_metrics();
        let art = m.art as f32;
        let base = App::ALL.map(|app| {
            let c = self.icon(app);
            c.x as f32 + c.width as f32 / 2.
        });
        let growth = App::ALL.map(|app| {
            let k = magnification[app as usize];
            if self.dock_apps().contains(&app) && k.is_finite() {
                (k - 1.).clamp(0., 0.83)
            } else {
                0.
            }
        });
        let widths = growth.map(|g| art * g * 1.12);
        let sum: f32 = widths.iter().sum();
        let gutter = 3_f32
            .min(rack.x as f32)
            .min((self.width as i32 - rack.x - rack.width as i32) as f32)
            .max(0.);
        let room = (self.width as f32 - rack.width as f32 - 2. * gutter).max(0.);
        let factor = if sum > 0. { (room / sum).min(1.) } else { 1. };
        let total = sum * factor;
        let apps = self.dock_apps();
        let shifts = if self.legacy_two && self.minimized_count() == 0 {
            let shifts = [widths[1] * factor * 0.5, -widths[0] * factor * 0.5];
            let spacing = base[0] - base[1];
            // Recover the horizontal cursor position from the two Gaussian scales,
            // then use V41's interpolated edge anchor and viewport clamp.
            let mid = (base[0] + base[1]) * 0.5;
            let assumed_cursor = if growth[0] > 0. && growth[1] > 0. && spacing > 0. {
                mid + (spacing * 1.73).powi(2) * (growth[0] / growth[1]).ln() / (2. * spacing)
            } else if growth[0] > growth[1] {
                base[0]
            } else if growth[1] > growth[0] {
                base[1]
            } else {
                mid
            };
            let blend = if spacing > 0. {
                ((assumed_cursor - base[1]) / spacing).clamp(0., 1.)
            } else {
                0.5
            };
            let anchor = shifts[1] + (shifts[0] - shifts[1]) * blend;
            let lo = gutter - rack.x as f32 + total * 0.5;
            let hi = self.width as f32 - gutter - rack.x as f32 - rack.width as f32 - total * 0.5;
            let offset = (-anchor)
                .clamp(-total * 0.33, total * 0.33)
                .max(lo)
                .min(hi.max(lo));
            [shifts[0] + offset, shifts[1] + offset, 0., 0.]
        } else {
            // The effective V41 animation uses a centered cumulative spread.
            let mut cursor = -total * 0.5;
            let mut shifts = [0.; App::COUNT];
            for &app in apps {
                let i = app as usize;
                let width = widths[i] * factor;
                shifts[i] = cursor + width * 0.5;
                cursor += width;
            }
            shifts
        };
        let first = apps[0] as usize;
        let last = apps[apps.len() - 1] as usize;
        let left = rack.x as f32 + shifts[first] - art * growth[first] * factor * 0.56;
        let expansion = if self.right_count() > 0 {
            total * 0.5
        } else {
            shifts[last] + art * growth[last] * factor * 0.56
        };
        let right = rack.x as f32 + rack.width as f32 + expansion;
        let x = left.clamp(0., self.width as f32);
        let end = right.clamp(x, self.width as f32);
        let visual = VisualTray {
            x,
            y: rack.y as f32,
            width: end - x,
            height: rack.height as f32,
        };
        let top = self.icon_top();
        (
            visual,
            std::array::from_fn(|i| {
                let g = growth[i] * factor;
                DockIcon {
                    center: base[i] + shifts[i],
                    top: top - art * g - 1.4 * g,
                    size: if self.dock_apps().contains(&App::ALL[i]) {
                        art * (1. + g)
                    } else {
                        0.
                    },
                }
            }),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VisualTray {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy)]
struct DockMetrics {
    cell: u32,
    art: u32,
    gap: u32,
    pad: u32,
    height: u32,
    radius: f32,
}

/// Position in logical coordinates; image data in device pixels, premultiplied RGBA.
pub struct Layer {
    pub pixmap: Pixmap,
    pub x: i32,
    pub y: i32,
}

fn pixmap(w: u32, h: u32, scale: u32) -> Option<Pixmap> {
    Pixmap::new(w.checked_mul(scale)?, h.checked_mul(scale)?)
}
fn rgba(rgb: u32, alpha: u8) -> Color {
    Color::from_rgba8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, alpha)
}
fn stop(at: f32, rgb: u32, alpha: u8) -> GradientStop {
    GradientStop::new(at, rgba(rgb, alpha))
}
fn rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    if w <= 0. || h <= 0. {
        return None;
    }
    let r = r.min(w / 2.).min(h / 2.).max(0.);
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
fn filled(image: &mut Pixmap, path: &Path, color: Color, tf: Transform) {
    let mut paint = Paint::default();
    paint.set_color(color);
    image.fill_path(path, &paint, FillRule::Winding, tf, None);
}
fn outlined(image: &mut Pixmap, path: &Path, color: Color, width: f32, tf: Transform) {
    let mut paint = Paint::default();
    paint.set_color(color);
    image.stroke_path(
        path,
        &paint,
        &Stroke {
            width,
            line_cap: tiny_skia::LineCap::Round,
            line_join: tiny_skia::LineJoin::Round,
            ..Stroke::default()
        },
        tf,
        None,
    );
}
fn linear(
    image: &mut Pixmap,
    path: &Path,
    from: (f32, f32),
    to: (f32, f32),
    stops: Vec<GradientStop>,
    tf: Transform,
) {
    if let Some(shader) = LinearGradient::new(
        Point::from_xy(from.0, from.1),
        Point::from_xy(to.0, to.1),
        stops,
        SpreadMode::Pad,
        Transform::identity(),
    ) {
        let paint = Paint {
            shader,
            ..Paint::default()
        };
        image.fill_path(path, &paint, FillRule::Winding, tf, None);
    }
}
fn radial(
    image: &mut Pixmap,
    path: &Path,
    center: (f32, f32),
    radius: f32,
    stops: Vec<GradientStop>,
    tf: Transform,
) {
    let c = Point::from_xy(center.0, center.1);
    if let Some(shader) =
        RadialGradient::new(c, c, radius, stops, SpreadMode::Pad, Transform::identity())
    {
        let paint = Paint {
            shader,
            ..Paint::default()
        };
        image.fill_path(path, &paint, FillRule::Winding, tf, None);
    }
}
fn path(build: impl FnOnce(&mut PathBuilder)) -> Option<Path> {
    let mut p = PathBuilder::new();
    build(&mut p);
    p.finish()
}

/// Original procedural folded-landscape wallpaper; no sampled or host imagery.
pub fn render_background(l: &Layout, scale: u32, dark: bool) -> Option<Pixmap> {
    let mut im = pixmap(l.width, l.height, scale)?;
    let (w, h) = (l.width as f32, l.height as f32);
    let tf = Transform::from_scale(w, h);
    let canvas = rect(0., 0., 1., 1., 0.)?;
    let palette = if dark {
        [
            0x102131, 0x263c4b, 0x674f52, 0x1a2d3f, 0x242b42, 0x786557, 0x0d1c2c, 0x374d5a,
            0xc2a88f,
        ]
    } else {
        [
            0x253546, 0x495564, 0xbe957d, 0x283e53, 0x655664, 0xe8b489, 0x142d42, 0x67818c,
            0xffdfb8,
        ]
    };
    im.fill(rgba(palette[0], 255));
    linear(
        &mut im,
        &canvas,
        (0., 0.),
        (0.92, 0.85),
        vec![
            stop(0., palette[0], 255),
            stop(0.55, palette[1], 255),
            stop(1., palette[2], 255),
        ],
        tf,
    );
    radial(
        &mut im,
        &canvas,
        (0.83, 0.13),
        0.69,
        vec![
            stop(0., palette[5], 170),
            stop(0.42, palette[2], 72),
            stop(1., palette[2], 0),
        ],
        tf,
    );
    let ridge = path(|p| {
        p.move_to(-0.06, 0.42);
        p.cubic_to(0.19, 0.55, 0.39, 0.60, 0.58, 0.33);
        p.cubic_to(0.72, 0.13, 0.87, 0.07, 1.06, 0.16);
        p.line_to(1.07, 1.06);
        p.line_to(-0.06, 1.06);
        p.close();
    })?;
    linear(
        &mut im,
        &ridge,
        (0.10, 0.78),
        (0.91, 0.16),
        vec![
            stop(0., palette[3], 255),
            stop(0.63, palette[4], 255),
            stop(1., palette[5], 255),
        ],
        tf,
    );
    let rim = path(|p| {
        p.move_to(-0.06, 0.43);
        p.cubic_to(0.18, 0.56, 0.40, 0.60, 0.59, 0.34);
        p.cubic_to(0.74, 0.13, 0.88, 0.08, 1.06, 0.17);
        p.cubic_to(0.88, 0.12, 0.74, 0.18, 0.62, 0.36);
        p.cubic_to(0.42, 0.64, 0.20, 0.59, -0.06, 0.45);
        p.close();
    })?;
    linear(
        &mut im,
        &rim,
        (0., 0.58),
        (1., 0.15),
        vec![
            stop(0., palette[7], 30),
            stop(0.63, palette[8], 120),
            stop(1., palette[8], 16),
        ],
        tf,
    );
    let valley = path(|p| {
        p.move_to(-0.08, 0.76);
        p.cubic_to(0.23, 0.94, 0.43, 0.87, 0.65, 0.60);
        p.cubic_to(0.80, 0.43, 0.89, 0.40, 1.07, 0.46);
        p.line_to(1.07, 1.06);
        p.line_to(-0.08, 1.06);
        p.close();
    })?;
    linear(
        &mut im,
        &valley,
        (0.15, 1.),
        (0.90, 0.42),
        vec![
            stop(0., palette[6], 255),
            stop(0.60, palette[3], 255),
            stop(1., palette[7], 255),
        ],
        tf,
    );
    let foreground = path(|p| {
        p.move_to(-0.09, 0.97);
        p.cubic_to(0.25, 1.01, 0.52, 0.89, 0.75, 0.70);
        p.cubic_to(0.87, 0.61, 0.98, 0.60, 1.08, 0.66);
        p.line_to(1.08, 1.08);
        p.line_to(-0.09, 1.08);
        p.close();
    })?;
    linear(
        &mut im,
        &foreground,
        (0.27, 1.),
        (0.86, 0.75),
        vec![stop(0., palette[6], 255), stop(1., palette[3], 255)],
        tf,
    );
    Some(im)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BarBattery {
    pub percent: u8,
    /// Show the power bolt when charging or when full on an adapter.
    pub charging: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BarState<'a> {
    pub active_app: Option<App>,
    pub battery: Option<BarBattery>,
    pub clock_date: &'a str,
    pub clock_time: &'a str,
    /// Actual active configured source; None leaves old status geometry intact.
    pub input_source: Option<veyra_ui::input_sources::Source>,
}

#[path = "menubar.rs"]
mod menubar;
pub use menubar::{secure_power_cell,paint_secure_power_status};
pub use menubar::{
    APP_MENU_KINDS, StatusPopup, app_menu_slot, bar_app_menu_anchors, bar_battery_bounds,
    bar_clock_bounds, bar_control_bounds, bar_file_menu_bounds, bar_input_source_bounds, bar_spotlight_bounds,
    bar_wifi_bounds, render_bar_with_battery_popup, render_bar_with_contrast,
    render_bar_with_state, render_bar_with_status_popup,
};
mod input_menu;
pub use input_menu::{InputMenuAction, InputMenuView, input_menu_action_bounds, input_menu_bounds,
    input_menu_hit, render_input_menu};
mod status_popup_surface;
pub use status_popup_surface::{status_popup_backdrop, status_popup_radius};
mod battery_popup;
pub use battery_popup::{
    BatteryPopupData, BatteryPowerSource, BatteryStatus, battery_popup_bounds, render_battery_popup,
};
mod control_popup;
pub use control_popup::{
    ControlChromeCache, ControlGlassTile, ControlKind, ControlPopupData, control_popup_bounds,
    control_popup_hit, control_popup_slider_hover, control_popup_tiles, control_slider_value,
    render_control_popup,
};
mod file_menu;
pub use file_menu::{
    AppMenuKind, AppMenuPaint, FileContextMenuItem, FileContextMenuKind, FileContextMenuOptics,
    FileContextMenuPaint, FileContextMenuRights, FileMenuAvailability, FileMenuItem,
    WINDOW_COPY_PROGRESS_ROW, WINDOW_MINIMIZE_ROW, WINDOW_TOGGLE_MAXIMIZED_ROW, app_menu_bounds,
    app_menu_bounds_with_file_actions, app_menu_hit, app_menu_hit_with_file_actions,
    app_menu_patch, app_menu_patch_with_file_actions, file_context_menu_bounds,
    file_context_menu_hit, file_context_menu_optics, file_context_menu_patch, file_menu_bounds,
    file_menu_hit, file_menu_item, file_menu_patch, files_context_menu_bounds,
    files_context_menu_hit, files_context_menu_hit_with_clipboard,
    files_context_menu_hit_with_clipboard_kind, files_context_menu_hit_with_rights,
    files_context_menu_hit_with_selection, files_context_menu_patch, render_app_menu,
    render_file_context_menu, render_file_menu, render_file_menu_with_glass,
    render_files_context_menu, session_menu_row_bounds,
};
mod notifications_popup;
pub use notifications_popup::{
    LiveNotification, LiveNotificationAction, LiveNotificationButton, LiveNotificationCenter,
    NotificationAction, NotificationClock, NotificationIcon, NotificationPatch, NotificationView,
    live_notification_banner_bounds, live_notification_banner_hit, live_notification_banner_patch,
    live_notification_scroll_limit, live_notifications_popup_bounds, live_notifications_popup_hit,
    live_notifications_popup_hovered, live_notifications_popup_patches, notification_banner_bounds,
    notification_banner_dismiss_hit, notification_banner_patch, notifications_popup_bounds,
    notifications_popup_demo_patch, notifications_popup_hit, notifications_popup_patches,
    render_live_notification_banner, render_live_notifications_popup, render_notification_banner,
    render_notifications_popup_with_clock,
};
mod spotlight_popup;
pub use spotlight_popup::{
    SpotlightArt, SpotlightPatch, SpotlightPin, SpotlightRow, SpotlightView,
    render_spotlight_popup, render_spotlight_view, spotlight_close_hit, spotlight_pin_row_hit,
    spotlight_popup_bounds, spotlight_popup_patches, spotlight_row_hit, spotlight_view_bounds,
    spotlight_view_patches, spotlight_visible_rows,
};
mod wifi_popup;
pub use wifi_popup::{WifiPopupData, WifiStatus, render_wifi_popup, wifi_popup_bounds};

/// V41 bar with no battery or clock data (use the live-state entry point for both).
pub fn render_bar(l: &Layout, scale: u32, dark: bool, fonts: &Fonts) -> Option<Layer> {
    render_bar_with_state(l, scale, dark, fonts, BarState::default())
}

// Direct vector transcription of d-files, d-notes, and d-settings, their SVG viewBox
// and shared dock-paper/dock-metal/dock-edge stops in local V41. No web engine.
fn svg_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    if w <= 0. || h <= 0. {
        return None;
    }
    let r = r.min(w / 2.).min(h / 2.).max(0.);
    let k = r * 0.5522848;
    path(|p| {
        p.move_to(x + r, y);
        p.line_to(x + w - r, y);
        p.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
        p.line_to(x + w, y + h - r);
        p.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
        p.line_to(x + r, y + h);
        p.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
        p.line_to(x, y + r);
        p.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
        p.close();
    })
}
fn icon_edge(im: &mut Pixmap, tile: &Path, tf: Transform) -> Option<()> {
    let shader = LinearGradient::new(
        Point::from_xy(5., 5.),
        Point::from_xy(37.3, 43.),
        vec![
            stop(0., 0xffffff, 212),
            stop(0.55, 0xffffff, 28),
            stop(1., 0x051733, 89),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )?;
    im.stroke_path(
        tile,
        &Paint {
            shader,
            ..Paint::default()
        },
        &Stroke {
            width: 1.,
            ..Stroke::default()
        },
        tf,
        None,
    );
    Some(())
}
fn files_icon(im: &mut Pixmap, tf: Transform) -> Option<()> {
    let tile = svg_rect(4.5, 4.5, 39., 39., 10.)?;
    linear(
        im,
        &tile,
        (4.5, 4.5),
        (43.5, 43.5),
        vec![
            stop(0., 0x9ce5ff, 255),
            stop(0.45, 0x279aee, 255),
            stop(1., 0x1162ce, 255),
        ],
        tf,
    );
    icon_edge(im, &tile, tf)?;
    let pane = path(|p| {
        p.move_to(5., 14.);
        p.cubic_to(5., 9.0294, 9.0294, 5., 14., 5.);
        p.line_to(24., 5.);
        p.line_to(21., 18.);
        p.line_to(25., 22.);
        p.line_to(20., 43.);
        p.line_to(14., 43.);
        p.cubic_to(9.0294, 43., 5., 38.9706, 5., 34.);
        p.close();
    })?;
    filled(im, &pane, rgba(0xc9f0ff, 189), tf);
    let folder = path(|p| {
        p.move_to(12., 17.);
        p.line_to(18., 17.);
        p.line_to(21., 21.);
        p.line_to(36., 21.);
        p.line_to(36., 34.);
        p.line_to(12., 34.);
        p.close();
    })?;
    filled(im, &folder, rgba(0xffffff, 230), tf);
    outlined(im, &folder, rgba(0x0d65b7, 255), 1.5, tf);
    let rule = path(|p| {
        p.move_to(12., 24.);
        p.line_to(36., 24.);
    })?;
    outlined(im, &rule, rgba(0x1e8bdd, 255), 1.6, tf);
    Some(())
}

fn notes_icon(im: &mut Pixmap, tf: Transform) -> Option<()> {
    let tile = svg_rect(5., 5., 38., 38., 9.)?;
    linear(
        im,
        &tile,
        (5., 5.),
        (5., 43.),
        vec![stop(0., 0xffffff, 255), stop(1., 0xd8e0e9, 255)],
        tf,
    );
    icon_edge(im, &tile, tf)?;
    let yellow = path(|p| {
        p.move_to(5.5, 14.);
        p.cubic_to(5.5, 9.306, 9.306, 5.5, 14., 5.5);
        p.line_to(34., 5.5);
        p.cubic_to(38.694, 5.5, 42.5, 9.306, 42.5, 14.);
        p.line_to(42.5, 18.);
        p.line_to(5.5, 18.);
        p.close();
    })?;
    filled(im, &yellow, rgba(0xffc843, 255), tf);
    let rules = path(|p| {
        for (y, end) in [(25., 35.), (30.5, 35.), (36., 30.)] {
            p.move_to(11., y);
            p.line_to(end, y);
        }
    })?;
    outlined(im, &rules, rgba(0xacb4c0, 255), 1.1, tf);
    Some(())
}
fn settings_icon(im: &mut Pixmap, tf: Transform) -> Option<()> {
    let tile = svg_rect(5., 5., 38., 38., 10.)?;
    linear(
        im,
        &tile,
        (5., 5.),
        (5., 43.),
        vec![
            stop(0., 0xf4f7fa, 255),
            stop(0.43, 0xa9b3c0, 255),
            stop(0.78, 0xdee4ea, 255),
            stop(1., 0x8895a7, 255),
        ],
        tf,
    );
    icon_edge(im, &tile, tf)?;
    for (radius, fill, edge, width) in
        [(12., 0x677586, 0xf7f9fa, 1.3), (6., 0x9facba, 0xdce5ed, 1.)]
    {
        let mut circle = PathBuilder::new();
        circle.push_circle(24., 24., radius);
        let circle = circle.finish()?;
        filled(im, &circle, rgba(fill, 255), tf);
        outlined(im, &circle, rgba(edge, 255), width, tf);
    }
    let spokes = path(|p| {
        for (a, b, c, d) in [
            (24., 10., 24., 15.),
            (24., 33., 24., 38.),
            (10., 24., 15., 24.),
            (33., 24., 38., 24.),
            (14., 14., 17.5, 17.5),
            (30.5, 30.5, 34., 34.),
            (34., 14., 30.5, 17.5),
            (17.5, 30.5, 14., 34.),
        ] {
            p.move_to(a, b);
            p.line_to(c, d);
        }
    })?;
    outlined(im, &spokes, rgba(0xe9eef4, 255), 2., tf);
    Some(())
}
/// Stable fallback used by clients that do not animate or sample a backdrop.
pub fn render_dock(l: &Layout, scale: u32, dark: bool, status: Status) -> Option<Layer> {
    render_dock_layer(l, scale, dark, status, None, [1.; App::COUNT], None, false)
}

/// Composite chrome/icons only. The caller composites any real backdrop separately
/// into the original `Layout::dock()` rectangle, then places this expanded layer.
#[allow(clippy::too_many_arguments)] // Surface parameters plus explicit compositor animation inputs.
pub fn render_dock_animated(
    l: &Layout,
    scale: u32,
    dark: bool,
    status: Status,
    fonts: &Fonts,
    magnification: [f32; App::COUNT],
    tooltip: Option<App>,
    use_backdrop: bool,
) -> Option<Layer> {
    render_dock_layer(
        l,
        scale,
        dark,
        status,
        Some(fonts),
        magnification,
        tooltip,
        use_backdrop,
    )
}

/// Render a single shared pose for native and session catalog icons.
#[allow(clippy::too_many_arguments)] // Explicit scene, motion and ordered content.
pub fn render_dock_animated_with_external(
    l: &Layout,
    scale: u32,
    dark: bool,
    status: Status,
    fonts: &Fonts,
    native: [f32; App::COUNT],
    extra: [f32; MAX_EXTERNAL_DOCK_SLOTS],
    tooltip: Option<DockTarget>,
    use_backdrop: bool,
    items: &[ExternalDockItem],
) -> Option<Layer> {
    render_dock_layer_with_external(
        l,
        scale,
        dark,
        status,
        Some(fonts),
        native,
        extra,
        tooltip,
        use_backdrop,
        items,
    )
}

/// Screen-space placement and CPU artwork share one solution. Keep only the
/// current geometry and label pixels, not a growing cache of animation frames.
pub struct DockOverlayPainter {
    fonts: Fonts,
    pose: Option<DockPaintPose>,
    label: Option<DockLabelRaster>,
}

struct DockPaintPose {
    layout: Layout,
    native: [f32; App::COUNT],
    extra: [f32; MAX_EXTERNAL_DOCK_SLOTS],
    solved: (
        VisualTray,
        [DockIcon; App::COUNT],
        [DockIcon; MAX_EXTERNAL_DOCK_SLOTS],
    ),
}
impl DockPaintPose {
    fn new(
        layout: Layout,
        native: [f32; App::COUNT],
        extra: [f32; MAX_EXTERNAL_DOCK_SLOTS],
    ) -> Self {
        Self {
            layout,
            native,
            extra,
            solved: layout.dock_pose_with_external(native, extra),
        }
    }
}

#[derive(Default, Debug, Copy, Clone, Eq, PartialEq)]
pub struct DockLaunchPose {
    pub native: [u8; App::COUNT],
    pub external: [u8; MAX_EXTERNAL_DOCK_SLOTS],
}

pub struct PreparedDock<'a> {
    pose: &'a DockPaintPose,
    launch: DockLaunchPose,
    label_alpha: u8,
    fonts: &'a Fonts,
    label: &'a mut Option<DockLabelRaster>,
}

impl DockOverlayPainter {
    pub fn new(fonts: &Fonts) -> Self {
        Self {
            fonts: fonts.clone(),
            pose: None,
            label: None,
        }
    }

    pub fn prepare(
        &mut self,
        layout: Layout,
        native: [f32; App::COUNT],
        extra: [f32; MAX_EXTERNAL_DOCK_SLOTS],
    ) -> PreparedDock<'_> {
        if self
            .pose
            .as_ref()
            .is_none_or(|p| p.layout != layout || p.native != native || p.extra != extra)
        {
            self.pose = Some(DockPaintPose::new(layout, native, extra));
        }
        PreparedDock {
            launch: Default::default(),
            label_alpha: 255,
            pose: self.pose.as_ref().expect("initialized Dock pose"),
            fonts: &self.fonts,
            label: &mut self.label,
        }
    }
}
impl PreparedDock<'_> {
    pub fn with_label_alpha(mut self, alpha: u8) -> Self {
        self.label_alpha = alpha;
        self
    }

    pub fn with_launch(mut self, launch: DockLaunchPose) -> Self {
        self.launch = launch;
        self
    }

    pub fn tray(&self) -> VisualTray {
        self.pose.solved.0
    }

    pub fn paint(
        self,
        scale: u32,
        dark: bool,
        status: Status,
        tooltip: Option<DockTarget>,
        use_backdrop: bool,
        items: &[ExternalDockItem],
    ) -> Option<Layer> {
        render_prepared_dock(
            self.pose,
            scale,
            dark,
            status,
            Some(self.fonts),
            tooltip,
            use_backdrop,
            items,
            Some(self.label),
            self.launch,
            self.label_alpha,
        )
    }
}

#[derive(Clone, Copy)]
struct DockIcon {
    center: f32,
    top: f32,
    size: f32,
}

impl DockIcon {
    const EMPTY: Self = Self {
        center: 0.,
        top: 0.,
        size: 0.,
    };
}

#[derive(Clone, Copy)]
struct DockArt {
    left: f32,
    top: f32,
    scale: f32,
    body_start: f32,
    body_size: f32,
}

fn dock_art(icon: DockIcon, app: App, ink_scale: f32) -> DockArt {
    // Same centred/bottom-anchored transform as the existing V41 artwork.
    let scale_art = icon.size / 48.;
    let (body_start, body_size) = if app == App::Files {
        (4.5, 39.)
    } else {
        (5., 38.)
    };
    let source_origin = body_start + body_size * 0.43;
    DockArt {
        left: icon.center - 24. * scale_art * ink_scale,
        top: icon.top + source_origin * scale_art * (1. - ink_scale),
        scale: scale_art * ink_scale,
        body_start,
        body_size,
    }
}

#[derive(Clone, Copy)]
struct DockBadge {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    count: u8,
}

impl DockBadge {
    fn at(art: DockArt, count: u8) -> Option<Self> {
        let body = art.body_size * art.scale;
        if count == 0 || body < 12. {
            return None;
        }
        let height = (body * 0.40).clamp(9., 20.);
        let width = height
            * match count {
                1..=9 => 1.,
                10..=99 => 1.36,
                _ => 1.76,
            };
        let right = art.left + (art.body_start + art.body_size) * art.scale;
        let top = art.top + art.body_start * art.scale;
        let cx = right - height * 0.12;
        let cy = top + height * 0.10;
        Some(Self {
            left: cx - width * 0.5,
            top: cy - height * 0.5,
            width,
            height,
            count,
        })
    }

    fn label(self) -> String {
        if self.count > 99 {
            "99+".into()
        } else {
            self.count.to_string()
        }
    }

    fn paint(
        self,
        im: &mut Pixmap,
        x0: i32,
        y0: i32,
        scale: u32,
        dark: bool,
        fonts: &Fonts,
    ) -> Option<()> {
        let x = (self.left - x0 as f32).floor();
        let y = (self.top - y0 as f32).floor();
        let (dx, dy) = (self.left - x0 as f32 - x, self.top - y0 as f32 - y);
        let mut badge = Painter::new(
            (self.width + dx).ceil() as u32 + 1,
            (self.height + dy).ceil() as u32 + 1,
            scale,
            fonts,
        )?;
        badge.fill(
            Box2::at(dx, dy, self.width, self.height),
            self.height * 0.5,
            rgb(if dark { 0xff453a } else { 0xf53c32 }),
        );
        let size = self.height * 0.67;
        badge.center(
            &self.label(),
            dx + self.width * 0.5,
            dy + self.height * 0.5 + size * 0.35,
            size,
            true,
            rgb(0xffffff),
        );
        im.draw_pixmap(
            (x * scale as f32).round() as i32,
            (y * scale as f32).round() as i32,
            badge.finish().as_ref(),
            &tiny_skia::PixmapPaint::default(),
            Transform::identity(),
            None,
        );
        Some(())
    }
}

struct DockTip {
    text: Cow<'static, str>,
    left: f32,
    top: f32,
    width: f32,
    tail: f32,
}

fn dock_tip(output_width: f32, icon: DockIcon, app: App, fonts: &Fonts) -> Option<DockTip> {
    let text = match app {
        App::Settings => "Настройки",
        App::Notes => "Заметки",
        App::Files => "Файлы",
        App::Monitor => "Монитор системы",
    };
    dock_tip_label(output_width, icon, Cow::Borrowed(text), fonts)
}

fn dock_tip_label(
    output_width: f32,
    icon: DockIcon,
    text: Cow<'static, str>,
    fonts: &Fonts,
) -> Option<DockTip> {
    if icon.size < 4. {
        return None;
    }
    // V41 label: 13px/27px, 500 weight, padding 10px + 2px SVG gutter.
    let width = (fonts.text_width(&text, 13., veyra_ui::TextWeight::Regular) + 20.)
        .max(42.)
        .ceil()
        + 2.;
    if output_width < width + 8. {
        return None;
    }
    let top = (icon.top + icon.size * 0.106 - 34. - 11.).round();
    if top < 0. {
        return None;
    }
    let left = (icon.center - width * 0.5)
        .round()
        .clamp(4., output_width - width - 4.);
    Some(DockTip {
        text,
        left,
        top,
        width,
        tail: (icon.center - left).clamp(22., width - 22.),
    })
}

fn external_dock_tip(
    output_width: f32,
    icon: DockIcon,
    label: &str,
    fonts: &Fonts,
) -> Option<DockTip> {
    if icon.size < 4. || output_width < 52. {
        return None;
    }
    let measure = |text: &str| fonts.text_width(text, 13., veyra_ui::TextWeight::Regular);
    let bound = (output_width - 32.).min(212.);
    let clean: String = label.chars().take(128).filter_map(|c| {
        if matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}') {
            None
        } else if c.is_whitespace() {
            Some(' ')
        } else {
            (!c.is_control()).then_some(c)
        }
    }).collect();
    let mut clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        return None;
    }
    if measure(&clean) > bound {
        let max = bound - measure("…");
        let stop = clean
            .char_indices()
            .map(|(i, c)| i + c.len_utf8())
            .take_while(|&end| measure(&clean[..end]) <= max)
            .last()
            .unwrap_or(0);
        clean = format!("{}…", clean[..stop].trim_end());
    }
    dock_tip_label(output_width, icon, Cow::Owned(clean), fonts)
}

fn bubble_path(x: f32, y: f32, w: f32, tail: f32) -> Option<Path> {
    path(|p| {
        let h = 27.1;
        let r = 13.5;
        p.move_to(x + r, y + 0.7);
        p.line_to(x + w - r, y + 0.7);
        p.quad_to(x + w - 0.8, y + 0.7, x + w - 0.8, y + r);
        p.line_to(x + w - 0.8, y + h - r);
        p.quad_to(x + w - 0.8, y + h, x + w - r, y + h);
        p.line_to(x + tail + 7., y + h);
        p.quad_to(x + tail + 4.5, y + h, x + tail + 3., y + 29.2);
        p.line_to(x + tail + 1.1, y + 31.4);
        p.quad_to(x + tail, y + 32.7, x + tail - 1.1, y + 31.4);
        p.line_to(x + tail - 3., y + 29.2);
        p.quad_to(x + tail - 4.5, y + h, x + tail - 7., y + h);
        p.line_to(x + r, y + h);
        p.quad_to(x + 0.8, y + h, x + 0.8, y + h - r);
        p.line_to(x + 0.8, y + r);
        p.quad_to(x + 0.8, y + 0.7, x + r, y + 0.7);
        p.close();
    })
}

struct DockLabelRaster {
    text: String,
    width: u32,
    scale: u32,
    ink: u32,
    pixels: Pixmap,
}

#[allow(clippy::too_many_arguments)] // The optional cache is owned by a single font set.
fn paint_tip(
    im: &mut Pixmap,
    tip: &DockTip,
    layer_x: i32,
    layer_y: i32,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    cache: Option<&mut Option<DockLabelRaster>>,
) -> Option<()> {
    let x = tip.left - layer_x as f32;
    let y = tip.top - layer_y as f32;
    let tf = Transform::from_scale(scale as f32, scale as f32);
    let (background, alpha, edge, edge_alpha, ink) = if dark {
        (0x252a33, 219, 0xa5adb9, 48, 0xf4f5f7)
    } else {
        (0xebeaf5, 191, 0xfffdfc, 148, 0x28252a)
    };
    let body = bubble_path(x, y, tip.width, tip.tail)?;
    filled(
        im,
        &bubble_path(x, y + 1., tip.width, tip.tail)?,
        rgba(if dark {0x101319} else {0x161225},40),
        tf,
    );
    filled(im, &body, rgba(background, alpha), tf);
    outlined(im, &body, rgba(edge, edge_alpha), 0.7, tf);

    // Extract real glyph coverage from the common CPU painter. Compositing
    // colored premultiplied glyphs directly preserves the translucent fill.
    let raster = || -> Option<Pixmap> {
        let mut text = Painter::new(tip.width as u32, 27, scale, fonts)?;
        text.fill(Box2::at(0., 0., tip.width, 27.), 0., rgb(0));
        text.center(&tip.text, tip.width * 0.5, 18., 13., false, rgb(0xffffff));
        let mut text = text.finish();
        let ink = rgb(ink);
        for pixel in text.data_mut().chunks_exact_mut(4) {
            let alpha = u16::from(pixel[0]);
            for (d, c) in pixel[..3].iter_mut().zip(ink) {
                *d = ((u16::from(c) * alpha + 127) / 255) as u8;
            }
            pixel[3] = alpha as u8;
        }
        Some(text)
    };
    let uncached;
    // The capsule/tail depend on subpixel placement and paint directly into
    // the Dock. Only the label is an independent, integer-translated pixmap.
    // At 1×/2× retain at most 256 × 27 × 4 channels × 4 physical pixels
    // (108 KiB). Oversized/custom cases still render exactly, without retention.
    let text = if let Some(last) = cache.filter(|_| scale <= 2 && tip.width <= 256.) {
        let width = tip.width as u32;
        if last.as_ref().is_none_or(|r| {
            r.width != width || r.scale != scale || r.ink != ink || r.text != tip.text
        }) {
            *last = Some(DockLabelRaster {
                text: tip.text.to_string(),
                width,
                scale,
                ink,
                pixels: raster()?,
            });
        }
        &last.as_ref()?.pixels
    } else {
        uncached = raster()?;
        &uncached
    };
    im.draw_pixmap(
        (x * scale as f32).round() as i32,
        (y * scale as f32).round() as i32,
        text.as_ref(),
        &tiny_skia::PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    Some(())
}

fn external_dock_art(
    icon: DockIcon,
    artwork: Option<&NotificationIcon>,
    ink_scale: f32,
) -> DockArt {
    if artwork.is_some_and(NotificationIcon::is_app_canvas) {
        // Match native artwork's full canvas and optical body, not the old
        // raw-logo fit. This same body controls the real badge anchor.
        let k = icon.size / 48.;
        let body = 48. * veyra_ui::external_app_icons::BODY_FRACTION;
        let start = (48. - body) * 0.5;
        return DockArt {
            left: icon.center - 24. * k * ink_scale,
            top: icon.top + (start + body * 0.43) * k * (1. - ink_scale),
            scale: k * ink_scale,
            body_start: start,
            body_size: body,
        };
    }
    let side = icon.size * 0.92;
    DockArt {
        left: icon.center - side * 0.5,
        top: icon.top + icon.size * 0.04,
        scale: side,
        body_start: 0.,
        body_size: 1.,
    }
}

fn paint_external_dock_icon(
    im: &mut Pixmap,
    frame: DockArt,
    artwork: Option<&NotificationIcon>,
    x0: i32,
    y0: i32,
    scale: u32,
    dark: bool,
) -> Option<()> {
    let x = frame.left - x0 as f32;
    let y = frame.top - y0 as f32;
    let side = if artwork.is_some_and(NotificationIcon::is_app_canvas) {
        48. * frame.scale
    } else {
        frame.scale
    };
    if let Some(artwork) = artwork {
        artwork.paint_fitted(im, x, y, side, scale);
        return Some(());
    }
    // Untyped installed application: neutral shell glyph, not another
    // product's logo and not a fabricated notification thumbnail.
    let tf = Transform::from_scale(scale as f32, scale as f32);
    let outer = svg_rect(x, y, side, side, side * 0.22)?;
    let (base0, base1, tiles) = if dark {
        (0x647188, 0x364456, 0xeaf1fa)
    } else {
        (0xe4ecf6, 0xa6b7cd, 0x405773)
    };
    linear(
        im,
        &outer,
        (x, y),
        (x + side * 0.35, y + side),
        vec![stop(0., base0, 255), stop(1., base1, 255)],
        tf,
    );
    for (cx, cy) in [(0.25, 0.25), (0.53, 0.25), (0.25, 0.53), (0.53, 0.53)] {
        let tile = svg_rect(
            x + side * cx,
            y + side * cy,
            side * 0.22,
            side * 0.22,
            side * 0.04,
        )?;
        filled(im, &tile, rgba(tiles, 228), tf);
    }
    Some(())
}

/// Exact native app identity only. The optional private artwork is the
/// caller's full original canvas, so its transparent margin and natural
/// shadow remain relative to the existing 48-unit V41 icon frame.
fn paint_local_native_icon(
    image: &mut Pixmap,
    app: App,
    frame: Box2,
    scale: u32,
    dark: bool,
) -> bool {
    use veyra_ui::local_app_icons::{NativeAppIcon, paint_local_app_icon};
    let icon = match app {
        App::Files => NativeAppIcon::Files,
        App::Notes => NativeAppIcon::Notes,
        App::Settings => NativeAppIcon::Settings,
        App::Monitor => NativeAppIcon::Monitor,
    };
    paint_local_app_icon(image, icon, dark, frame, scale)
}

/// Paint existing, shared application artwork at an arbitrary logical size.
/// Native Veyra apps use the same optional private local artwork (or the
/// existing editable vector fallback) as the Dock; verified external artwork
/// retains its own aspect ratio. Unknown clients use the
/// existing neutral application symbol, never another application's identity.
#[allow(clippy::too_many_arguments)] // Explicit canvas, trusted artwork and geometry.
pub fn paint_application_icon(
    image: &mut Pixmap,
    app: Option<App>,
    artwork: Option<&NotificationIcon>,
    x: f32,
    y: f32,
    side: f32,
    scale: u32,
    dark: bool,
) -> Option<()> {
    if ![x, y, side].into_iter().all(f32::is_finite) || side <= 0. || scale == 0 {
        return None;
    }
    if let Some(app) = app {
        let (start, body) = if app == App::Files {
            (4.5, 39.)
        } else {
            (5., 38.)
        };
        let k = side / body;
        if paint_local_native_icon(
            image,
            app,
            Box2::at(x - start * k, y - start * k, 48. * k, 48. * k),
            scale,
            dark,
        ) {
            return Some(());
        }
        let s = scale as f32;
        let tf = Transform::from_row(
            k * s,
            0.,
            0.,
            k * s,
            (x - start * k) * s,
            (y - start * k) * s,
        );
        return match app {
            App::Files => files_icon(image, tf),
            App::Notes => notes_icon(image, tf),
            App::Settings => settings_icon(image, tf),
            App::Monitor => paint_application_icon(image, None, None, x, y, side, scale, dark),
        };
    }
    if let Some(artwork) = artwork.filter(|art| art.is_app_canvas()) {
        // The shared Switcher API receives a BODY rectangle like native
        // icons; expand the verified canonical canvas around that body.
        let full = side / veyra_ui::external_app_icons::BODY_FRACTION;
        let inset = (full - side) * 0.5;
        artwork.paint_fitted(image, x - inset, y - inset, full, scale);
        return Some(());
    }
    // The existing external painter's 92% inset belongs to Dock layout;
    // convert the caller's artwork box back to that helper's input frame.
    let size = side / 0.92;
    paint_external_dock_icon(
        image,
        external_dock_art(
            DockIcon {
                center: x + side * 0.5,
                top: y - size * 0.04,
                size,
            },
            artwork,
            1.,
        ),
        artwork,
        0,
        0,
        scale,
        dark,
    )
}

fn paint_dock_indicator(
    im: &mut Pixmap,
    cx: f32,
    cy: f32,
    dark: bool,
    tf: Transform,
) -> Option<()> {
    // macOS 27 uses a small filled, antialiased point, not a ring.
    let mut dot = PathBuilder::new();
    dot.push_circle(cx, cy, 2.);
    filled(
        im,
        &dot.finish()?,
        rgba(if dark { 0xe9eaf1 } else { 0x000000 }, 255),
        tf,
    );
    Some(())
}

#[allow(clippy::too_many_arguments)] // Mirrors the public layer contract with optional fonts.
fn render_dock_layer(
    l: &Layout,
    scale: u32,
    dark: bool,
    status: Status,
    fonts: Option<&Fonts>,
    magnification: [f32; App::COUNT],
    tooltip: Option<App>,
    use_backdrop: bool,
) -> Option<Layer> {
    render_dock_layer_with_external(
        l,
        scale,
        dark,
        status,
        fonts,
        magnification,
        [1.; MAX_EXTERNAL_DOCK_SLOTS],
        tooltip.map(DockTarget::Native),
        use_backdrop,
        &[],
    )
}

#[allow(clippy::too_many_arguments)] // Shared native/external scene and ordered content.
fn render_dock_layer_with_external(
    l: &Layout,
    scale: u32,
    dark: bool,
    status: Status,
    fonts: Option<&Fonts>,
    magnification: [f32; App::COUNT],
    extra: [f32; MAX_EXTERNAL_DOCK_SLOTS],
    tooltip: Option<DockTarget>,
    use_backdrop: bool,
    items: &[ExternalDockItem],
) -> Option<Layer> {
    let pose = DockPaintPose::new(*l, magnification, extra);
    render_prepared_dock(
        &pose,
        scale,
        dark,
        status,
        fonts,
        tooltip,
        use_backdrop,
        items,
        None,
        Default::default(),
        255,
    )
}

#[allow(clippy::too_many_arguments)]
fn paint_dock_system_item(
    image: &mut Pixmap,
    item: DockSystemItem,
    icon: DockIcon,
    x0: i32,
    y0: i32,
    scale: u32,
    dark: bool,
    trash: TrashAvailability,
) -> Option<()> {
    use veyra_ui::file_art::{FileArt, FolderRole, paint_file_art};
    if icon.size < 4. {
        return Some(());
    }
    let side = icon.size;
    let x = icon.center - x0 as f32 - side * 0.5;
    let y = icon.top - y0 as f32;
    let bounds = Box2::at(x, y, side, side);
    if item == DockSystemItem::Downloads
        && paint_file_art(
            image,
            bounds,
            scale,
            dark,
            FileArt::Folder(FolderRole::Downloads),
        )
    {
        return Some(());
    }
    if item == DockSystemItem::Trash && trash != TrashAvailability::Unknown {
        let role = if trash == TrashAvailability::Full { FolderRole::TrashFull } else { FolderRole::Trash };
        if paint_file_art(image, bounds, scale, dark, FileArt::Folder(role)) {
            return Some(());
        }
    }
    // Keep a neutral closed-bin fallback when occupancy cannot be verified.
    // With no approved icon available, full gets distinctive paper in the bin.
    match item {
        DockSystemItem::Downloads => {
            let tf = Transform::from_scale(scale as f32, scale as f32);
            let tab = svg_rect(
                x + side * 0.08,
                y + side * 0.18,
                side * 0.48,
                side * 0.28,
                side * 0.07,
            )?;
            let body = svg_rect(
                x + side * 0.06,
                y + side * 0.30,
                side * 0.88,
                side * 0.54,
                side * 0.08,
            )?;
            filled(image, &tab, rgba(0x469ecc, 255), tf);
            filled(image, &body, rgba(0x73c6f1, 255), tf);
            let mut arrow = PathBuilder::new();
            arrow.move_to(x + side * 0.45, y + side * 0.40);
            arrow.line_to(x + side * 0.55, y + side * 0.40);
            arrow.line_to(x + side * 0.55, y + side * 0.57);
            arrow.line_to(x + side * 0.67, y + side * 0.57);
            arrow.line_to(x + side * 0.50, y + side * 0.74);
            arrow.line_to(x + side * 0.33, y + side * 0.57);
            arrow.line_to(x + side * 0.45, y + side * 0.57);
            arrow.close();
            filled(image, &arrow.finish()?, rgba(0x246f99, 255), tf);
        }
        DockSystemItem::Trash => {
            let tf = Transform::from_scale(scale as f32, scale as f32);
            let mut body = PathBuilder::new();
            body.move_to(x + side * 0.18, y + side * 0.27);
            body.line_to(x + side * 0.82, y + side * 0.27);
            body.line_to(x + side * 0.72, y + side * 0.88);
            body.line_to(x + side * 0.28, y + side * 0.88);
            body.close();
            filled(
                image,
                &body.finish()?,
                rgba(if dark { 0x95a1ad } else { 0xb8c3ca }, 255),
                tf,
            );
            if trash == TrashAvailability::Full {
                // Two paper silhouettes visible above the front of the bin.
                for (coords, ink) in [
                    ([(0.24,0.39),(0.20,0.13),(0.48,0.07),(0.55,0.35)], 0xf5f3eb),
                    ([(0.50,0.36),(0.54,0.11),(0.77,0.16),(0.72,0.42)], 0xd9e8f1),
                ] {
                    let mut sheet=PathBuilder::new();
                    sheet.move_to(x+side*coords[0].0,y+side*coords[0].1);
                    for &(px,py) in &coords[1..] { sheet.line_to(x+side*px,y+side*py); }
                    sheet.close();
                    filled(image,&sheet.finish()?,rgba(ink,255),tf);
                }
                // A short front rim rather than a closed lid.
                let rim=svg_rect(x+side*0.15,y+side*0.26,side*0.70,side*0.06,side*0.02)?;
                filled(image,&rim,rgba(if dark { 0xaab6c1 } else { 0xd7e0e5 },255),tf);
                return Some(());
            }
            let lid = svg_rect(
                x + side * 0.11,
                y + side * 0.16,
                side * 0.78,
                side * 0.12,
                side * 0.04,
            )?;
            filled(
                image,
                &lid,
                rgba(if dark { 0xc8d2dd } else { 0xe3e9ed }, 255),
                tf,
            );
            let handle = svg_rect(
                x + side * 0.38,
                y + side * 0.09,
                side * 0.24,
                side * 0.11,
                side * 0.04,
            )?;
            filled(
                image,
                &handle,
                rgba(if dark { 0xc8d2dd } else { 0xe3e9ed }, 255),
                tf,
            );
        }
    }
    Some(())
}

fn render_prepared_dock(
    pose: &DockPaintPose,
    scale: u32,
    dark: bool,
    status: Status,
    fonts: Option<&Fonts>,
    tooltip: Option<DockTarget>,
    use_backdrop: bool,
    items: &[ExternalDockItem],
    label_cache: Option<&mut Option<DockLabelRaster>>,
    launch: DockLaunchPose,
    label_alpha: u8,
) -> Option<Layer> {
    let l = &pose.layout;
    // At the settled hidden endpoint even a launch bounce or tooltip must
    // not leak above an entirely off-screen tray. Bounded transparent layer.
    if l.dock().y >= l.height as i32 && l.dock_y_offset() > 0 {
        return Some(Layer {
            pixmap: pixmap(1, 1, scale)?,
            x: 0,
            y: l.height as i32,
        });
    }
    let magnification = pose.native;
    let extra = pose.extra;
    let (r, mut icons, mut externals) = pose.solved;
    let fit = l.fit_growth(magnification, extra);
    let shown = &items[..items.len().min(l.external_count())];
    let (w, h) = (r.width, r.height);
    let ink_scale = if l.width <= 430 { 1.09 } else { 1.145 };
    let tip = tooltip
        .filter(|_| label_alpha != 0)
        .and_then(|target| match target {
            DockTarget::Native(app) => dock_tip(l.width as f32, icons[app as usize], app, fonts?),
            DockTarget::External(index) => external_dock_tip(
                l.width as f32,
                *externals.get(index)?,
                &shown.get(index)?.label,
                fonts?,
            ),
            DockTarget::System(item) => external_dock_tip(
                l.width as f32,
                l.system_pose(item, r, fit)?,
                item.label(),
                fonts?,
            ),
            DockTarget::Thumbnail(app) => dock_tip(l.width as f32, l.right_slot_pose(app as usize,r,fit)?.1, app, fonts?),
        })
        .and_then(|mut tip| {
            // At rest (notably Reduce Motion), the label tail/shadow can
            // reach the tray's top edge. Reserve its full 34-unit ink,
            // the 2-unit fade travel and an antialiasing pixel. Magnified
            // icons already provide this clearance, so keep their pose.
            tip.top = tip.top.min(r.y.floor() - 37.);
            (tip.top >= 0.).then_some(tip)
        });
    // Layout, tooltip, hit boxes, tray, dot and separator stay stationary.
    // Only the authored icon, its shadow and any badge travel together.
    for (icon, phase) in icons
        .iter_mut()
        .zip(launch.native)
        .chain(externals.iter_mut().zip(launch.external))
    {
        icon.top -= icon.size * (0.34 / 255.) * f32::from(phase);
    }
    let mut x0 = r.x.floor() as i32;
    let mut x1 = (r.x + r.width).ceil() as i32;
    let mut y0 = r.y.floor() as i32;
    for i in icons
        .into_iter()
        .chain(externals[..shown.len()].iter().copied())
    {
        if i.size >= 4. {
            x0 = x0.min((i.center - i.size * 0.5 - 3.).floor() as i32);
            x1 = x1.max((i.center + i.size * 0.5 + 3.).ceil() as i32);
            y0 = y0.min((i.top - 2.).floor() as i32);
        }
    }
    for item in DockSystemItem::ALL {
        if let Some(icon) = l.system_pose(item, r, fit) {
            x0 = x0.min((icon.center-icon.size*0.5-3.).floor() as i32);
            x1 = x1.max((icon.center+icon.size*0.5+3.).ceil() as i32);
            y0 = y0.min((icon.top-2.).floor() as i32);
        }
    }
    if let Some(t) = &tip {
        x0 = x0.min(t.left as i32 - 3);
        x1 = x1.max((t.left + t.width + 3.).ceil() as i32);
        y0 = y0.min(t.top as i32 - 2);
    }
    // Resting fallback preserves exact tray geometry. Hover may use a larger
    // transport layer above/beside it, never a stretched backing image.
    if launch == DockLaunchPose::default()
        && magnification == [1.; App::COUNT]
        && extra[..l.external_count()]
            .iter()
            .all(|&factor| factor == 1.)
        && l.right_growth_sum() == 0.
        && tip.is_none()
    {
        x0 = r.x.floor() as i32;
        x1 = (r.x + r.width).ceil() as i32;
        y0 = r.y.floor() as i32;
    }
    let badges = App::ALL.map(|app| {
        fonts.and_then(|_| {
            DockBadge::at(
                dock_art(icons[app as usize], app, ink_scale),
                status.dock_badges.count(app),
            )
        })
    });
    let external_badges: [Option<DockBadge>; MAX_EXTERNAL_DOCK_SLOTS] = std::array::from_fn(|i| {
        let item = shown.get(i)?;
        fonts.and_then(|_| {
            DockBadge::at(
                external_dock_art(externals[i], item.icon.as_ref(), ink_scale),
                item.badge,
            )
        })
    });
    for badge in badges.iter().chain(&external_badges).flatten() {
        x0 = x0.min(badge.left.floor() as i32);
        x1 = x1.max((badge.left + badge.width).ceil() as i32 + 1);
        y0 = y0.min(badge.top.floor() as i32);
    }
    x0 = x0.max(0);
    x1 = x1.min(l.width as i32);
    y0 = y0.max(0);
    let mut im = pixmap(
        x1.saturating_sub(x0) as u32,
        ((r.y + r.height).ceil() as i32).saturating_sub(y0) as u32,
        scale,
    )?;
    let tf = Transform::from_scale(scale as f32, scale as f32);
    let (x, y) = (r.x - x0 as f32, r.y - y0 as f32);
    let radius = l.dock_radius();
    if !use_backdrop {
        // V41's non-WebGL CSS coat and thin fallback border. No invented
        // solid tint; actual screen-space refraction remains compositor-owned.
        let base = svg_rect(x + 0.5, y + 0.5, w - 1., h - 1., radius)?;
        filled(&mut im, &base, rgba(0xe7edf1, 0x29), tf);
        let shader = LinearGradient::new(
            Point::from_xy(x, y),
            Point::from_xy(x, y + h),
            vec![
                stop(0., 0xffffff, 0x52),
                stop(0.45, 0xffffff, 0x1c),
                stop(1., 0xffffff, 0x2a),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        )?;
        im.stroke_path(
            &base,
            &Paint {
                shader,
                ..Paint::default()
            },
            &Stroke {
                width: 1.,
                ..Stroke::default()
            },
            tf,
            None,
        );
    }
    let inset = svg_rect(x + 1., y + 1., w - 2., h - 2., radius)?;
    let wash = if dark {
        vec![
            stop(0., 0xfbebd2, 0x13),
            stop(0.5, 0, 0),
            stop(1., 0x151327, 0x1b),
        ]
    } else {
        vec![
            stop(0., 0xf8f1e1, 0x1b),
            stop(0.48, 0xf2eeec, 0x08),
            stop(1., 0x282944, 0x16),
        ]
    };
    linear(&mut im, &inset, (x, y), (x + w * 0.025, y + h), wash, tf);

    if l.right_count() > 0 {
        let cell = l.first_right_cell(r, fit);
        let mid =
            cell.x as f32 - x0 as f32 - (l.dock_metrics().gap + l.minimized_gutter()) as f32 * 0.5;
        if let Some(divider) = svg_rect(mid - 0.5, y + 9., 1., (h - 18.).max(1.), 0.5) {
            filled(
                &mut im,
                &divider,
                rgba(if dark { 0xe0deea } else { 0x33323a }, 77),
                tf,
            );
        }
    }

    let mut order = [DockTarget::Native(App::Files); App::COUNT + MAX_EXTERNAL_DOCK_SLOTS];
    let apps = l.dock_apps();
    for (place, &app) in order.iter_mut().zip(apps) {
        *place = DockTarget::Native(app);
    }
    for (index, place) in order
        .iter_mut()
        .skip(apps.len())
        .take(shown.len())
        .enumerate()
    {
        *place = DockTarget::External(index);
    }
    let order = &mut order[..apps.len() + shown.len()];
    let artwork = |target| match target {
        DockTarget::Native(app) => icons[app as usize],
        DockTarget::External(i) => externals[i],
        DockTarget::System(_) | DockTarget::Thumbnail(_) => DockIcon::EMPTY,
    };
    // Draw largest last, retaining left-to-right ordering when tied.
    order.sort_by(|&a, &b| artwork(a).size.total_cmp(&artwork(b).size));
    for &target in order.iter() {
        let icon = artwork(target);
        if icon.size < 4. {
            continue;
        }
        let app = match target {
            DockTarget::Native(app) => app,
            DockTarget::External(i) => {
                paint_external_dock_icon(
                    &mut im,
                    external_dock_art(icon, shown[i].icon.as_ref(), ink_scale),
                    shown[i].icon.as_ref(),
                    x0,
                    y0,
                    scale,
                    dark,
                )?;
                continue;
            }
            DockTarget::System(_) | DockTarget::Thumbnail(_) => continue,
        };
        let art = dock_art(icon, app, ink_scale);
        let (body_start, body_size, k) = (art.body_start, art.body_size, art.scale);
        // Keep float arithmetic ordering identical for existing icon pixels.
        let scale_art = icon.size / 48.;
        let left = icon.center - x0 as f32 - 24. * scale_art * ink_scale;
        let source_origin = body_start + body_size * 0.43;
        let top = icon.top - y0 as f32 + source_origin * scale_art * (1. - ink_scale);
        if paint_local_native_icon(
            &mut im,
            app,
            Box2::at(left, top, 48. * k, 48. * k),
            scale,
            dark,
        ) {
            // Genuine exported icon canvas already includes its authored
            // shadow. No extra synthetic shadow, body crop, or color overlay.
            continue;
        }
        if app == App::Monitor {
            paint_external_dock_icon(
                &mut im,
                external_dock_art(icon, None, ink_scale),
                None,
                x0,
                y0,
                scale,
                dark,
            )?;
            continue;
        }
        let body_radius = if app == App::Notes { 9. } else { 10. };
        for (grow, alpha) in [(1.4, 19), (0.8, 30), (0.2, 42)] {
            let shadow = svg_rect(
                left + body_start * k - grow,
                top + body_start * k + 2. - grow,
                body_size * k + grow * 2.,
                body_size * k + grow * 2.,
                body_radius * k + grow,
            )?;
            filled(&mut im, &shadow, rgba(0x131424, alpha), tf);
        }
        let icon_tf = Transform::from_row(
            k * scale as f32,
            0.,
            0.,
            k * scale as f32,
            left * scale as f32,
            top * scale as f32,
        );
        match app {
            App::Settings => settings_icon(&mut im, icon_tf)?,
            App::Notes => notes_icon(&mut im, icon_tf)?,
            App::Monitor => unreachable!("neutral fallback painted above"),
            App::Files => files_icon(&mut im, icon_tf)?,
        }
    }
    for item in DockSystemItem::ALL {
        if let Some(icon) = l.system_pose(item, r, fit) {
            paint_dock_system_item(&mut im, item, icon, x0, y0, scale, dark, status.trash)?;
        }
    }
    let cy = l.dock_indicator_center_y() - y0 as f32;
    for app in App::ALL {
        if l.show_indicators && status.is_running(app) && icons[app as usize].size >= 4. {
            // Use the same presented horizontal center as the artwork:
            // magnification and roster transitions move icons sideways.
            // The dot stays on the tray baseline, even during launch bounce.
            paint_dock_indicator(
                &mut im,
                icons[app as usize].center - x0 as f32,
                cy,
                dark,
                tf,
            )?;
        }
    }
    for (item, icon) in shown.iter().zip(externals) {
        if l.show_indicators && item.running && icon.size >= 4. {
            paint_dock_indicator(&mut im, icon.center - x0 as f32, cy, dark, tf)?;
        }
    }
    if let Some(fonts) = fonts {
        for badge in badges.into_iter().chain(external_badges).flatten() {
            badge.paint(&mut im, x0, y0, scale, dark, fonts)?;
        }
    }
    if let (Some(tip), Some(fonts)) = (tip, fonts) {
        if label_alpha == 255 {
            // Keep the fully visible approved raster byte-identical.
            paint_tip(&mut im, &tip, x0, y0, scale, dark, fonts, label_cache)?;
        } else {
            // CSS opacity applies to the complete composited label group,
            // not separately to the text, translucent edge and shadow.
            let ox = tip.left as i32 - 2;
            let oy = tip.top as i32 - 2;
            let mut group = pixmap(tip.width.ceil() as u32 + 4, 38, scale)?;
            paint_tip(&mut group, &tip, ox, oy, scale, dark, fonts, label_cache)?;
            let a = f32::from(label_alpha) / 255.;
            let paint = tiny_skia::PixmapPaint {
                opacity: a,
                quality: tiny_skia::FilterQuality::Bilinear,
                ..Default::default()
            };
            im.draw_pixmap(
                (ox - x0) * scale as i32,
                (oy - y0) * scale as i32,
                group.as_ref(),
                &paint,
                Transform::from_translate(0., 2. * (1. - a) * scale as f32),
                None,
            );
        }
    }
    Some(Layer {
        pixmap: im,
        x: x0,
        y: y0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tooltip_group_alpha_changes_only_the_label_and_settled_pixels_match_original() {
        let fonts = Fonts::load().unwrap();
        let mut painter = DockOverlayPainter::new(&fonts);
        let layout = Layout::new(1000, 670);
        let factors = [1.; App::COUNT];
        let ex = [1.; MAX_EXTERNAL_DOCK_SLOTS];
        let target = Some(DockTarget::Native(App::Notes));
        for scale in [1, 2] {
            for dark in [false, true] {
                let mut render = |alpha, label| {
                    painter
                        .prepare(layout, factors, ex)
                        .with_label_alpha(alpha)
                        .paint(scale, dark, Status::default(), label, true, &[])
                        .unwrap()
                };
                let empty = render(255, None);
                let hidden = render(0, target);
                assert_eq!((hidden.x, hidden.y), (empty.x, empty.y));
                assert_eq!(hidden.pixmap.data(), empty.pixmap.data());
                let half = render(128, target);
                let full = render(255, target);
                let gold = render_dock_animated_with_external(
                    &layout,
                    scale,
                    dark,
                    Status::default(),
                    &fonts,
                    factors,
                    ex,
                    target,
                    true,
                    &[],
                )
                .unwrap();
                assert_eq!((gold.x, gold.y), (full.x, full.y));
                assert_eq!(gold.pixmap.data(), full.pixmap.data());
                // Sum alpha well above the icon artwork (isolated label);
                // no dimming of tray/indicator/artwork below that boundary.
                let split = (empty.y - full.y) * scale as i32;
                assert!(split > 30 * scale as i32);
                let offset = split as usize * full.pixmap.width() as usize * 4;
                let ink = |p: &[u8]| p.chunks_exact(4).map(|x| u64::from(x[3])).sum::<u64>();
                let full_ink = ink(&full.pixmap.data()[..offset]);
                let half_ink = ink(&half.pixmap.data()[..offset]);
                assert!((0.48..0.52).contains(&(half_ink as f64 / full_ink as f64)));
                assert_eq!(&half.pixmap.data()[offset..], &full.pixmap.data()[offset..]);
            }
        }
    }

    #[test]
    fn cached_dock_matches_uncached_pixels_and_coordinates_across_state_changes() {
        let fonts = Fonts::load().unwrap();
        let mut painter = DockOverlayPainter::new(&fonts);
        let mut item = ExternalDockItem {
            label: "Подпись · редактор".into(),
            running: true,
            badge: 3,
            ..Default::default()
        };
        let status = Status {
            files: true,
            notes: true,
            ..Default::default()
        };
        for width in [390, 1000] {
            for dark in [false, true] {
                for scale in [1, 2] {
                    for (i, target) in [
                        None,
                        Some(DockTarget::Native(App::Settings)),
                        Some(DockTarget::Native(App::Settings)),
                        Some(DockTarget::External(0)),
                        Some(DockTarget::External(0)),
                        None,
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let layout = Layout::new(width, 670)
                            .with_external_count(1)
                            .with_minimized([i == 4, false, false, false]);
                        if i == 4 {
                            item.label = "Новая подпись".into();
                        }
                        let native = [1.013 * i as f32 / 12. + 1., 1.2153, 1., 1.];
                        let extra = [1.273 + 0.37 / (i + 1) as f32, 1., 1., 1.];
                        let scope = std::slice::from_ref(&item);
                        let backdrop = i % 2 == 0;
                        let gold = render_dock_animated_with_external(
                            &layout, scale, dark, status, &fonts, native, extra, target, backdrop,
                            scope,
                        )
                        .unwrap();
                        let frame = painter.prepare(layout, native, extra);
                        assert_eq!(
                            frame.tray(),
                            layout.visual_tray_precise_with_external(native, extra)
                        );
                        let cached = frame
                            .paint(scale, dark, status, target, backdrop, scope)
                            .unwrap();
                        assert_eq!(
                            (gold.x, gold.y, gold.pixmap.width(), gold.pixmap.height()),
                            (
                                cached.x,
                                cached.y,
                                cached.pixmap.width(),
                                cached.pixmap.height()
                            )
                        );
                        assert!(
                            gold.pixmap.data() == cached.pixmap.data(),
                            "Dock pixels differ at width={width} dark={dark} scale={scale} pose={i}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "isolated CPU preparation benchmark; no display or host session"]
    fn bench_prepared_dock_cpu() {
        use std::{hint::black_box, time::Instant};
        let fonts = Fonts::load().unwrap();
        let layout = Layout::new(1000, 670);
        let mut cached = DockOverlayPainter::new(&fonts);
        let extra = [1.; MAX_EXTERNAL_DOCK_SLOTS];
        let frame_count = 30;
        for scale in [1, 2] {
            for dark in [false, true] {
                let mut times: [Vec<u128>; 2] = Default::default();
                for round in 0..7 {
                    for parity in 0..2 {
                        let mode = (round + parity) % 2;
                        let start = Instant::now();
                        for frame in 0..frame_count {
                            let native =
                                [1.05 + 0.57 * frame as f32 / frame_count as f32, 1.1, 1., 1.];
                            let label = Some(DockTarget::Native(App::Settings));
                            let out = if mode == 1 {
                                let frame = cached.prepare(layout, native, extra);
                                black_box(frame.tray());
                                frame.paint(scale, dark, Status::default(), label, true, &[])
                            } else {
                                black_box(layout.visual_tray_precise_with_external(native, extra));
                                render_dock_animated_with_external(
                                    &layout,
                                    scale,
                                    dark,
                                    Status::default(),
                                    &fonts,
                                    native,
                                    extra,
                                    label,
                                    true,
                                    &[],
                                )
                            }
                            .unwrap();
                            black_box(out);
                        }
                        if round > 0 {
                            times[mode].push(start.elapsed().as_nanos() / frame_count);
                        }
                    }
                }
                for t in &mut times {
                    t.sort_unstable();
                }
                eprintln!(
                    "Dock CPU median ns/frame: scale={scale} dark={dark} uncached={} cached={} (6 alternating warm rounds × {frame_count} changing poses)",
                    times[0][3], times[1][3]
                );
            }
        }
        let loops = 100_000;
        let mut times: [Vec<u128>; 2] = Default::default();
        for round in 0..7 {
            for parity in 0..2 {
                let mode = (round + parity) % 2;
                let start = Instant::now();
                for _ in 0..loops {
                    let l = black_box(layout);
                    let native = black_box([1.3, 1.2, 1., 1.]);
                    if mode == 0 {
                        black_box(l.visual_tray_precise_with_external(native, extra));
                    } else {
                        black_box(cached.prepare(l, native, extra).tray());
                    }
                }
                times[mode].push(start.elapsed().as_nanos() / loops);
            }
        }
        for t in &mut times {
            t.sort_unstable();
        }
        eprintln!(
            "Dock geometry-only median ns/frame: uncached={} cached={} (7 × {loops} stable poses)",
            times[0][3], times[1][3]
        );
    }

    #[test]
    fn bounded_external_slots_precede_minimized_windows_in_the_shared_pose() {
        let rest_native = [1.; App::COUNT];
        let rest_extra = [1.; MAX_EXTERNAL_DOCK_SLOTS];
        let moving_native = [1.58, 1.25, f32::NAN, 1.];
        let moving_extra = [1.21, 1.58, f32::INFINITY, 1.31];
        for width in [220, 320, 390, 1000, 1920] {
            for count in 1..=4 {
                for minimized in [[false; App::COUNT], [true; App::COUNT]] {
                    let l = Layout::new(width, 670)
                        .with_external_count(count)
                        .with_minimized(minimized);
                    assert_eq!(l.external_count(), count);
                    assert!(l.external_icon(count).is_none());
                    assert!(l.external_icon(0).unwrap().x > l.icon(App::Settings).x);
                    for (native, extra) in
                        [(rest_native, rest_extra), (moving_native, moving_extra)]
                    {
                        let (rack, builtin, external) = l.dock_pose_with_external(native, extra);
                        assert!(rack.x >= 0. && rack.x + rack.width <= width as f32 + 0.001);
                        let center_hit = |icon: DockIcon, target| {
                            assert!(icon.center >= rack.x && icon.center <= rack.x + rack.width);
                            let x = f64::from(icon.center);
                            let y = f64::from(icon.top + icon.size * 0.5);
                            assert_eq!(l.visual_hit_target(x, y, native, extra), Some(target));
                        };
                        for &app in l.dock_apps() {
                            center_hit(builtin[app as usize], DockTarget::Native(app));
                        }
                        for (idx, icon) in external.into_iter().take(count).enumerate() {
                            center_hit(icon, DockTarget::External(idx));
                        }
                        if let Some(notes) = l.thumbnail_with_external(App::Notes, native, extra) {
                            let farthest = external[count - 1];
                            assert!(farthest.center + farthest.size / 2. <= notes.x as f32);
                            assert_eq!(
                                l.visual_hit_target(
                                    f64::from(notes.x) + f64::from(notes.width) / 2.,
                                    f64::from(notes.y) + f64::from(notes.height) / 2.,
                                    native,
                                    extra,
                                ),
                                Some(DockTarget::Native(App::Notes))
                            );
                        }
                    }
                }
            }
        }
        assert_eq!(
            Layout::new(390, 670)
                .with_external_count(usize::MAX)
                .external_count(),
            4
        );
        assert_eq!(
            Layout::new(390, 670)
                .with_legacy_two(true)
                .with_external_count(2)
                .external_count(),
            0
        );
    }

    #[test]
    fn canonical_external_canvas_shares_native_optical_body_and_badge_anchor() {
        let canvas = NotificationIcon::from_app_canvas_rgba8(1, vec![100, 40, 20, 255]).unwrap();
        let raw = NotificationIcon::from_rgba8(1, 1, &[100, 40, 20, 255]).unwrap();
        assert!(canvas.is_app_canvas());
        assert!(!raw.is_app_canvas());
        assert_ne!(canvas, raw);
        let icon = DockIcon {
            center: 100.,
            top: 20.,
            size: 48.,
        };
        for factor in [0.86, 1., 1.35] {
            let builtin = dock_art(icon, App::Notes, factor);
            let external = external_dock_art(icon, Some(&canvas), factor);
            assert!(
                (external.body_size * external.scale - builtin.body_size * builtin.scale).abs()
                    < 1.
            );
            let a = DockBadge::at(external, 3).unwrap();
            let b = DockBadge::at(builtin, 3).unwrap();
            assert!((a.left - b.left).abs() < 1.);
            assert!((a.top - b.top).abs() < 1.);
            assert_eq!(external_dock_art(icon, Some(&raw), factor).body_size, 1.);
        }
    }

    #[test]
    fn external_dock_raster_keeps_real_icon_pixels_badge_and_motion_in_both_themes() {
        let fonts = Fonts::load().unwrap();
        let pixel = [239, 69, 187, 255];
        let pixels: Vec<_> = std::iter::repeat_n(pixel, 32).flatten().collect();
        let verified = NotificationIcon::from_rgba8(8, 4, &pixels).unwrap();
        let item = ExternalDockItem {
            label: "Редактор".into(),
            icon: Some(verified),
            running: true,
            badge: 9,
        };
        let app_slots = [
            item,
            ExternalDockItem {
                label: "Без иконки".into(),
                ..Default::default()
            },
        ];
        let l = Layout::new(390, 670)
            .with_external_count(app_slots.len())
            .with_minimized([false, true, false, false]);
        let native = [1.1, 1.02, 1.38, 1.];
        let extra = [1.51, 1.3, 1., 1.];
        let (_, _, slots) = l.dock_pose_with_external(native, extra);
        let artwork = external_dock_art(slots[0], app_slots[0].icon.as_ref(), 1.);
        let badge = DockBadge::at(artwork, app_slots[0].badge).unwrap();
        let cy = l.dock_indicator_center_y();
        let mut baseline = app_slots.clone();
        baseline[0].running = false;
        baseline[0].badge = 0;
        for dark in [false, true] {
            for scale in [1, 2] {
                let out = render_dock_animated_with_external(
                    &l,
                    scale,
                    dark,
                    Status::default(),
                    &fonts,
                    native,
                    extra,
                    Some(DockTarget::External(0)),
                    true,
                    &app_slots,
                )
                .unwrap();
                let plain = render_dock_animated_with_external(
                    &l,
                    scale,
                    dark,
                    Status::default(),
                    &fonts,
                    native,
                    extra,
                    Some(DockTarget::External(0)),
                    true,
                    &baseline,
                )
                .unwrap();
                assert!(
                    out.x >= 0
                        && out.y >= 0
                        && out.x as u32 + out.pixmap.width() / scale <= l.bar().width
                );
                let read = |layer: &Layer, x: f32, y: f32| {
                    layer
                        .pixmap
                        .pixel(
                            ((x - layer.x as f32) * scale as f32).floor() as u32,
                            ((y - layer.y as f32) * scale as f32).floor() as u32,
                        )
                        .unwrap()
                };
                let center = read(&out, slots[0].center, artwork.top + artwork.scale * 0.5);
                assert_eq!(
                    [center.red(), center.green(), center.blue(), center.alpha()],
                    pixel
                );
                assert_ne!(
                    read(&out, slots[0].center, cy),
                    read(&plain, slots[0].center, cy)
                );
                assert_ne!(
                    read(
                        &out,
                        badge.left + badge.width * 0.35,
                        badge.top + badge.height * 0.26
                    ),
                    read(
                        &plain,
                        badge.left + badge.width * 0.35,
                        badge.top + badge.height * 0.26
                    ),
                );
                let tip =
                    external_dock_tip(l.bar().width as f32, slots[0], &app_slots[0].label, &fonts)
                        .unwrap();
                assert!(out.y <= tip.top as i32);
            }
        }
    }

    #[test]
    fn external_dock_tooltip_is_plain_bounded_and_legacy_entry_is_pixel_equal() {
        let fonts = Fonts::load().unwrap();
        let l = Layout::new(390, 670);
        let factors = [1.1, 1.23, 1.53, 1.];
        let status = Status {
            notes: true,
            ..Status::default()
        };
        for dark in [false, true] {
            for scale in [1, 2] {
                let before = render_dock_animated(
                    &l,
                    scale,
                    dark,
                    status,
                    &fonts,
                    factors,
                    Some(App::Files),
                    false,
                )
                .unwrap();
                let after = render_dock_animated_with_external(
                    &l,
                    scale,
                    dark,
                    status,
                    &fonts,
                    factors,
                    [1.51; MAX_EXTERNAL_DOCK_SLOTS],
                    Some(DockTarget::Native(App::Files)),
                    false,
                    &[],
                )
                .unwrap();
                assert_eq!((before.x, before.y), (after.x, after.y));
                assert!(before.pixmap.data() == after.pixmap.data());
            }
        }
        let l = l.with_external_count(4);
        let (_, _, slots) = l.dock_pose_with_external(factors, [1.41; MAX_EXTERNAL_DOCK_SLOTS]);
        let supplied = format!("  Инструмент\n{}\u{202e} ", "Д".repeat(200));
        let tip = external_dock_tip(390., slots[3], &supplied, &fonts).unwrap();
        assert!(tip.text.starts_with("Инструмент Д"));
        assert!(tip.text.ends_with('…'));
        assert!(!tip.text.contains('\u{202e}'));
        assert!(tip.left >= 4. && tip.left + tip.width <= 386.);
    }

    #[test]
    fn right_shelf_targets_and_thumbnail_have_distinct_cells() {
        let flat = [1.; App::COUNT];
        let extra = [1.; MAX_EXTERNAL_DOCK_SLOTS];
        for width in [390, 1000, 1408] {
            let native = Layout::new(width, 670);
            let layout = native
                .with_system_items(true)
                .with_external_count(1)
                .with_minimized(App::ALL.map(|a| a == App::Notes));
            assert!(layout.dock().width > native.dock().width);
            for factors in [flat, [1.58; App::COUNT]] {
                let dl = layout
                    .system_item_rect(DockSystemItem::Downloads, factors, extra)
                    .unwrap();
                let trash = layout
                    .system_item_rect(DockSystemItem::Trash, factors, extra)
                    .unwrap();
                let thumb = layout
                    .thumbnail_with_external(App::Notes, factors, extra)
                    .unwrap();
                assert!(dl.x + dl.width as i32 <= thumb.x);
                assert!(thumb.x + thumb.width as i32 <= trash.x);
                let hit = |r: Rect| {
                    layout.visual_hit_target(
                        f64::from(r.x) + f64::from(r.width) * 0.5,
                        f64::from(r.y) + f64::from(r.height) * 0.5,
                        factors,
                        extra,
                    )
                };
                assert_eq!(hit(dl), Some(DockTarget::System(DockSystemItem::Downloads)));
                assert_eq!(hit(trash), Some(DockTarget::System(DockSystemItem::Trash)));
                assert_eq!(hit(thumb), Some(DockTarget::Thumbnail(App::Notes)));
                assert!(trash.x + trash.width as i32 <= width as i32);
                assert!(
                    native
                        .system_item_rect(DockSystemItem::Trash, factors, extra)
                        .is_none()
                );
            }
        }
    }

    #[test]
    fn right_shelf_magnifies_with_shared_nonoverlap_and_hits() {
        let native=[1.3; App::COUNT];
        let extra=[1.2; MAX_EXTERNAL_DOCK_SLOTS];
        let base=Layout::new(1408,881).with_system_items(true).with_external_count(1)
            .with_minimized(App::ALL.map(|app|app==App::Notes));
        let mut steps=[0;MAX_RIGHT_DOCK_SLOTS];
        steps[App::COUNT]=330;
        steps[App::Notes as usize]=580;
        steps[App::COUNT+1]=420;
        let l=base.with_right_steps(steps);
        let r=l.visual_tray_precise_with_external(native,extra);
        assert!(r.width>base.visual_tray_precise_with_external(native,extra).width);
        let d=l.system_item_rect(DockSystemItem::Downloads,native,extra).unwrap();
        let t=l.system_item_rect(DockSystemItem::Trash,native,extra).unwrap();
        let thumb=l.thumbnail_with_external(App::Notes,native,extra).unwrap();
        assert!(thumb.width>base.thumbnail_with_external(App::Notes,native,extra).unwrap().width);
        assert!(d.x+d.width as i32 <= thumb.x);
        assert!(thumb.x+thumb.width as i32 <= t.x);
        for (rect,target) in [(d,DockTarget::System(DockSystemItem::Downloads)),(t,DockTarget::System(DockSystemItem::Trash)),(thumb,DockTarget::Thumbnail(App::Notes))] {
            assert_eq!(l.visual_hit_target(f64::from(rect.x)+f64::from(rect.width)*0.5,
                f64::from(rect.y)+f64::from(rect.height)*0.5,native,extra),Some(target));
        }
        assert_eq!(l.base_layout(),base);
    }

    #[test]
    fn dock_preferences_apply_and_offset_only_moves_dock() {
        use veyra_ui::dock_preferences::Preferences;
        let normal = Layout::new(1408, 881).with_system_items(true);
        let changed = normal
            .with_dock_preferences(Preferences {
                size_percent: 125,
                magnification_percent: 0,
                show_indicators: false,
                minimize_into_app: true,
                auto_hide: false,
            })
            .with_minimized([true; App::COUNT]);
        assert!(changed.dock_art_size() > normal.dock_art_size());
        assert_eq!(changed.magnification_percent(), 0);
        assert!(!changed.show_indicators);
        assert!(changed.thumbnail(App::Notes, [1.; App::COUNT]).is_none());
        let shifted = changed.with_dock_y_offset(31);
        assert_eq!(shifted.dock().y, changed.dock().y + 31);
        assert_eq!(shifted.bar(), changed.bar());
        assert_eq!(shifted.base_layout(), changed);
    }

    #[test]
    fn minimized_thumbnails_get_real_tray_and_hit_space() {
        for width in [120, 420, 1000] {
            let empty = Layout::new(width, 670);
            let layout = empty.with_minimized([true, true, false, false]);
            assert!(layout.dock().width >= empty.dock().width);
            assert!(layout.thumbnail(App::Files, [1.; App::COUNT]).is_none());
            for factors in [[1.; App::COUNT], [1.18, 1.43, 1.58, 1.]] {
                let tray = layout.visual_tray(factors);
                let notes = layout.thumbnail(App::Notes, factors).unwrap();
                let settings = layout.thumbnail(App::Settings, factors).unwrap();
                assert!(notes.x + (notes.width as i32) < settings.x);
                for (app, rect) in [(App::Notes, notes), (App::Settings, settings)] {
                    let x = f64::from(rect.x) + f64::from(rect.width) / 2.;
                    let y = f64::from(rect.y) + f64::from(rect.height) / 2.;
                    assert!(tray.contains(x, y));
                    assert_eq!(layout.visual_hit(x, y, factors), Some(app));
                }
            }
        }
    }

    #[test]
    fn files_dock_uses_v41_order_and_live_targets() {
        let layout = Layout::new(1000, 670);
        assert_eq!(layout.dock().width, 148);
        assert_eq!(layout.dock_apps(), &[App::Files, App::Notes, App::Settings]);
        for (x, app) in [
            (455., App::Files),
            (500., App::Notes),
            (545., App::Settings),
        ] {
            assert_eq!(layout.hit(x, 635.), Some(app));
        }
        let mut magnification = [1.; App::COUNT];
        magnification[App::Files as usize] = 1.58;
        let grown = layout.visual_tray_precise(magnification);
        assert!(grown.x < layout.dock().x as f32);
        assert_eq!(grown.height, layout.dock().height as f32);
        assert_eq!(
            layout.visual_hit(448., 605., magnification),
            Some(App::Files)
        );
    }

    #[test]
    fn dock_hits_match_logical_output_and_compact_boundaries() {
        let l = Layout::new(1000, 670).with_legacy_two(true);
        assert_eq!(
            l.bar(),
            Rect {
                x: 0,
                y: 0,
                width: 1000,
                height: 25
            }
        );
        assert_eq!(
            l.dock(),
            Rect {
                x: 448,
                y: 609,
                width: 103,
                height: 57
            }
        );
        assert_eq!(l.hit(477., 635.), Some(App::Notes));
        assert_eq!(l.hit(522., 635.), Some(App::Settings));
        assert_eq!(l.dock_radius(), 18.);
        assert_eq!(l.dock_art_size(), 36.);
        for (w, cell, art, height, radius) in [
            (1440, 45, 40, 63, 20.),
            (900, 35, 33, 47, 15.),
            (700, 32, 30, 45, 15.),
            (430, 29, 27, 41, 15.),
            (320, 25, 24, 41, 15.),
        ] {
            let b = Layout::new(w, 670).with_legacy_two(true);
            assert_eq!(b.icon(App::Notes).width, cell);
            assert_eq!(b.dock_art_size(), art as f32);
            assert_eq!(b.dock().height, height);
            assert_eq!(b.dock_radius(), radius);
            assert_eq!(b.dock().y + height as i32, 666);
        }
        assert_eq!(l.hit(440., 628.), None);
        assert_eq!(l.hit(500., 28.), None);
        for app in App::ALL {
            let r = Layout::new(80, 72).icon(app);
            assert!(
                r.x >= 0 && r.x as u32 + r.width <= 80 && r.y >= 28 && r.y as u32 + r.height <= 72
            );
        }
    }

    #[test]
    fn layers_are_deterministic_premultiplied_and_running_dots_only_touch_bottom() {
        let l = Layout::new(1000, 670).with_legacy_two(true);
        let light = render_background(&l, 1, false).unwrap();
        assert!(light.data().chunks_exact(4).all(|p| p[3] == 255));
        assert_eq!(
            light.data(),
            render_background(&l, 1, false).unwrap().data()
        );
        assert_ne!(light.data(), render_background(&l, 1, true).unwrap().data());
        let plain = render_dock(&l, 2, false, Status::default()).unwrap().pixmap;
        let running = render_dock(
            &l,
            2,
            false,
            Status {
                settings: true,
                notes: true,
                files: false,
                ..Status::default()
            },
        )
        .unwrap()
        .pixmap;
        assert_eq!((running.width(), running.height()), (206, 114));
        assert_eq!(running.data()[3], 0);
        let mut changes = 0;
        for ((p, q), i) in plain
            .data()
            .chunks_exact(4)
            .zip(running.data().chunks_exact(4))
            .zip(0..)
        {
            assert!(q[..3].iter().all(|&v| v <= q[3]));
            if p != q {
                assert!(i / 206 > 90);
                changes += 1;
            }
        }
        assert!(changes > 30);
    }
    #[test]
    fn trash_full_changes_only_own_artwork_in_both_themes_and_scales() {
        let layout=Layout::new(1000,670).with_system_items(true);
        let art=layout.dock_menu_anchor(
            DockTarget::System(DockSystemItem::Trash),
            [1.;App::COUNT], [1.;MAX_EXTERNAL_DOCK_SLOTS],
        ).unwrap();
        for dark in [false,true] {
            for scale in [1,2] {
                let empty=render_dock(&layout,scale,dark,Status { trash: TrashAvailability::Empty, ..Default::default() }).unwrap();
                let full=render_dock(&layout,scale,dark,Status { trash: TrashAvailability::Full, ..Default::default() }).unwrap();
                assert_eq!((empty.x,empty.y,empty.pixmap.width(),empty.pixmap.height()),
                           (full.x,full.y,full.pixmap.width(),full.pixmap.height()));
                let w=empty.pixmap.width() as usize;
                let mut changed=0;
                for (i,(a,b)) in empty.pixmap.data().chunks_exact(4).zip(full.pixmap.data().chunks_exact(4)).enumerate() {
                    if a!=b {
                        let x=empty.x as f32+(i%w) as f32/scale as f32;
                        let y=empty.y as f32+(i/w) as f32/scale as f32;
                        assert!(x>=art.x as f32-1. && x<=(art.x+art.width as i32) as f32+1.
                            && y>=art.y as f32-1. && y<=(art.y+art.height as i32) as f32+1.);
                        changed+=1;
                    }
                }
                assert!(changed>10);
            }
        }
    }

    #[test]
    fn native_running_dot_tracks_presented_artwork_center_in_both_themes_and_scales() {
        let l = Layout::new(1000, 670);
        let mut factors = [1.; App::COUNT];
        factors[App::Notes as usize] = 1.75;
        let mut offsets = [0; App::COUNT];
        offsets[App::Files as usize] = -8 * 16;
        let roster = l.with_roster_pose(DockRosterPose {
            width_delta: 18 * 16,
            native_offset: offsets,
            external_offset: [0; MAX_EXTERNAL_DOCK_SLOTS],
            native_presence: [1000; App::COUNT],
            external_presence: [1000; MAX_EXTERNAL_DOCK_SLOTS],
        });
        for layout in [l, roster] {
            let (_, icons) = layout.dock_pose(factors);
            let expected = icons[App::Files as usize].center;
            let cell = layout.icon(App::Files);
            assert!((expected - (cell.x as f32 + cell.width as f32 * 0.5)).abs() > 4.);
            for dark in [false, true] {
                for scale in [1, 2] {
                    let paint = |status| {
                        render_dock_layer(&layout, scale, dark, status, None, factors, None, false)
                            .unwrap()
                    };
                    let stopped = paint(Status::default());
                    let running = paint(Status {
                        files: true,
                        ..Status::default()
                    });
                    assert_eq!((stopped.x, stopped.y), (running.x, running.y));
                    let width = running.pixmap.width() as usize;
                    let changed = stopped
                        .pixmap
                        .data()
                        .chunks_exact(4)
                        .zip(running.pixmap.data().chunks_exact(4))
                        .enumerate()
                        .filter_map(|(i, (a, b))| (a != b).then_some((i % width, i / width)))
                        .collect::<Vec<_>>();
                    assert!(!changed.is_empty());
                    let left = changed.iter().map(|p| p.0).min().unwrap();
                    let right = changed.iter().map(|p| p.0).max().unwrap();
                    let cx = running.x as f32 + (left + right + 1) as f32 * 0.5 / scale as f32;
                    assert!((cx - expected).abs() <= 1.0, "dot={cx}, art={expected}");
                    let expected_y = layout.dock_indicator_center_y();
                    assert_eq!(expected_y, 660.5);
                    let top = changed.iter().map(|p| p.1).min().unwrap();
                    let bottom = changed.iter().map(|p| p.1).max().unwrap();
                    let cy = running.y as f32 + (top + bottom + 1) as f32 * 0.5 / scale as f32;
                    assert!(
                        (cy - expected_y).abs() <= 0.5,
                        "dot y={cy}, expected={expected_y}"
                    );
                    assert!(right - left + 1 >= (4 * scale - 1) as usize);
                    assert!(bottom - top + 1 >= (4 * scale - 1) as usize);
                    let core = running
                        .pixmap
                        .pixel(
                            ((expected - running.x as f32) * scale as f32).floor() as u32,
                            ((expected_y - running.y as f32) * scale as f32).floor() as u32,
                        )
                        .unwrap();
                    let color = if dark {
                        [233, 234, 241, 255]
                    } else {
                        [0, 0, 0, 255]
                    };
                    assert_eq!([core.red(), core.green(), core.blue(), core.alpha()], color);
                    let antialias = 0.75 / scale as f32;
                    assert!(
                        changed.iter().all(|p| {
                            let x = running.x as f32 + (p.0 as f32 + 0.5) / scale as f32;
                            let y = running.y as f32 + (p.1 as f32 + 0.5) / scale as f32;
                            (x - expected).hypot(y - expected_y) < 2.0 + antialias
                        }),
                        "running indicator must be a filled point without an outer halo"
                    );
                }
            }
        }
    }
    fn alpha(layer: &Layer, x: u32, y: u32) -> u8 {
        let px = (x as i32 - layer.x) as u32;
        let py = (y as i32 - layer.y) as u32;
        layer.pixmap.data()[4 * (py * layer.pixmap.width() + px) as usize + 3]
    }

    #[test]
    fn animated_overlay_keeps_receptive_cells_and_uses_real_transparent_coat() {
        let l = Layout::new(1000, 670).with_legacy_two(true);
        let status = Status {
            settings: true,
            notes: false,
            files: false,
            ..Status::default()
        };
        let rest = render_dock(&l, 1, true, status).unwrap();
        let plain =
            render_dock_layer(&l, 1, true, status, None, [1.; App::COUNT], None, false).unwrap();
        assert_eq!(
            (rest.x, rest.y, rest.pixmap.data()),
            (plain.x, plain.y, plain.pixmap.data())
        );
        let factors = [1.83, 1.59, 1., 1.];
        let visual = l.visual_tray(factors);
        assert_eq!(
            visual,
            Rect {
                x: 407,
                y: 609,
                width: 161,
                height: 57
            }
        );
        let animated = render_dock_layer(&l, 1, true, status, None, factors, None, true).unwrap();
        let glass =
            render_dock_layer(&l, 1, true, status, None, [1.; App::COUNT], None, true).unwrap();
        assert!(animated.y < rest.y - 10);
        assert!(alpha(&animated, 522, 598) > 100); // raised Settings art.
        assert!(alpha(&glass, 499, 652) < alpha(&rest, 499, 652)); // no duplicate SDF fill/rim.
        assert_eq!(l.hit(522., 598.), None);
        assert_eq!(l.visual_hit(522., 598., factors), Some(App::Settings));
        assert_eq!(l.hit(522., 635.), Some(App::Settings));
        assert!(alpha(&animated, 522, 660) > 200); // old base dot remains pinned.
        let invalid = render_dock_layer(
            &l,
            1,
            true,
            status,
            None,
            [f32::NAN, f32::INFINITY, 1., 1.],
            None,
            false,
        )
        .unwrap();
        assert_eq!(rest.pixmap.data(), invalid.pixmap.data());
    }

    #[test]
    fn unseen_dock_badge_stays_at_the_right_icon_corner_in_both_themes() {
        let fonts = Fonts::load().unwrap();
        for width in [390, 1000] {
            let layout = Layout::new(width, 670);
            let ink = if width <= 430 { 1.09 } else { 1.145 };
            for (factors, count) in [([1.; App::COUNT], 1), ([1.42, 1.29, 1.12, 1.], 12)] {
                let (_, icons) = layout.dock_pose(factors);
                let art = dock_art(icons[App::Notes as usize], App::Notes, ink);
                let badge = DockBadge::at(art, count).unwrap();
                let center = badge.left + badge.width * 0.5;
                let icon_right = art.left + (art.body_start + art.body_size) * art.scale;
                assert!((center - (icon_right - badge.height * 0.12)).abs() < 0.001);
                assert!(badge.top < art.top + art.body_start * art.scale);
                for dark in [false, true] {
                    for scale in [1, 2] {
                        let plain = render_dock_animated(
                            &layout,
                            scale,
                            dark,
                            Status::default(),
                            &fonts,
                            factors,
                            None,
                            true,
                        )
                        .unwrap();
                        let mut status = Status::default();
                        for _ in 0..count {
                            status.dock_badges.add_unseen(App::Notes);
                        }
                        let decorated = render_dock_animated(
                            &layout, scale, dark, status, &fonts, factors, None, true,
                        )
                        .unwrap();
                        let scale = scale as i32;
                        let left = plain.x.min(decorated.x) * scale;
                        let top = plain.y.min(decorated.y) * scale;
                        let right = (plain.x * scale + plain.pixmap.width() as i32)
                            .max(decorated.x * scale + decorated.pixmap.width() as i32);
                        let bottom = (plain.y * scale + plain.pixmap.height() as i32)
                            .max(decorated.y * scale + decorated.pixmap.height() as i32);
                        let mut changed = 0;
                        let mut red = 0;
                        let mut white = 0;
                        for x in left..right {
                            for y in top..bottom {
                                let pixel = |layer: &Layer| {
                                    layer
                                        .pixmap
                                        .pixel(
                                            (x - layer.x * scale) as u32,
                                            (y - layer.y * scale) as u32,
                                        )
                                        .map(|p| [p.red(), p.green(), p.blue(), p.alpha()])
                                        .unwrap_or([0; 4])
                                };
                                let after = pixel(&decorated);
                                if pixel(&plain) == after {
                                    continue;
                                }
                                changed += 1;
                                assert!(x >= (badge.left * scale as f32).floor() as i32);
                                assert!(
                                    x < ((badge.left + badge.width) * scale as f32).ceil() as i32
                                        + 1
                                );
                                assert!(y >= (badge.top * scale as f32).floor() as i32);
                                assert!(
                                    y < ((badge.top + badge.height) * scale as f32).ceil() as i32
                                        + 1
                                );
                                let [r, g, b, a] = after;
                                assert!(r <= a && g <= a && b <= a);
                                red += usize::from(r > 225 && g < 90 && b < 90 && a == 255);
                                white += usize::from(r > 225 && g > 190 && b > 190 && a == 255);
                            }
                        }
                        assert!(changed > 25, "{width} {dark} {scale} {count}");
                        assert!(
                            red > 10 && white > 0,
                            "{red} {white} {width} {dark} {scale} {count}"
                        );
                    }
                }
            }
        }
        let mut saturated = DockBadges::default();
        for _ in 0..300 {
            saturated.add_unseen(App::Notes);
        }
        assert_eq!(saturated.count(App::Notes), 100);
        assert_eq!(saturated.count(App::Settings), 0);
        let dummy = DockArt {
            left: 0.,
            top: 0.,
            scale: 1.,
            body_start: 5.,
            body_size: 38.,
        };
        assert_eq!(
            DockBadge::at(dummy, saturated.count(App::Notes))
                .unwrap()
                .label(),
            "99+"
        );
        assert!(DockBadge::at(dummy, 0).is_none());
    }

    #[test]
    fn bubble_tip_stays_with_icon_even_at_rest() {
        let Ok(fonts) = Fonts::load() else { return };
        let l = Layout::new(1000, 670).with_legacy_two(true);
        let status = Status::default();
        for factors in [[1.; App::COUNT], [1.83, 1.59, 1., 1.]] {
            let layer = render_dock_animated(
                &l,
                1,
                false,
                status,
                &fonts,
                factors,
                Some(App::Settings),
                true,
            )
            .unwrap();
            assert!(layer.y < l.dock().y - 30);
            assert!(alpha(&layer, 522, (layer.y + 11) as u32) > 175);
            assert!(
                layer
                    .pixmap
                    .data()
                    .chunks_exact(4)
                    .all(|p| p[..3].iter().all(|&v| v <= p[3]))
            );
        }
    }
}
