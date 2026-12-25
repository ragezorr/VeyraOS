//! Native Settings chrome and navigation transcribed from approved V41.
//! Shared window lights, title palette, app artwork and theme choices are
//! reused; system pages render actual snapshots and typed broker intents.
use crate::{
    battery_history::HistoryPeriod,
    control_client::{ControlHit, ControlState, ControlTarget, DeviceDirection},
    dock_view, keyboard_view,
    notifications::{self, Action as NotifyAction, Geometry as NotificationsGeometry, Panel},
    radio_view::{self, RadioDialogView},
    system_data::SystemSnapshot,
    system_view,
};
use tiny_skia::{
    Color, FillRule, GradientStop, LinearGradient, Mask, Paint, Path, PathBuilder, PixmapPaint,
    Point, RadialGradient, SpreadMode, Stroke, Transform,
};
pub use veyra_ui::Fonts;
pub use veyra_ui::theme::ThemeChoice as Theme;
use veyra_ui::{
    Box2, ChromeHit, ChromePalette, Icon, Ink, Painter, Pixmap, TextWeight, WindowLightState,
    chrome_hit, network_ipc::RadioAction, rgb, theme_color,
};

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Page {
    Wifi,
    Bluetooth,
    General,
    Appearance,
    Display,
    Sound,
    Battery,
    Notifications,
    Dock,
    Keyboard,
    InputSources,
}
impl Page {
    pub const ALL: [Self; 10] = [
        Self::Wifi,
        Self::Bluetooth,
        Self::General,
        Self::Appearance,
        Self::Display,
        Self::Sound,
        Self::Battery,
        Self::Notifications,
        Self::Dock,
        Self::Keyboard,
    ];
    pub const fn name(self) -> &'static str {
        match self {
            Self::Wifi => "wifi",
            Self::Bluetooth => "bluetooth",
            Self::General => "general",
            Self::Appearance => "appearance",
            Self::Display => "display",
            Self::Sound => "sound",
            Self::Battery => "battery",
            Self::Notifications => "notifications",
            Self::Dock => "dock",
            Self::Keyboard => "keyboard",
            Self::InputSources => "input-sources",
        }
    }
    pub fn from_name(name: &str) -> Option<Self> {
        if name == Self::InputSources.name() {
            Some(Self::InputSources)
        } else {
            Self::ALL.into_iter().find(|p| p.name() == name)
        }
    }
    pub const fn title(self) -> &'static str {
        match self {
            Self::Wifi => "Wi-Fi",
            Self::Bluetooth => "Bluetooth",
            Self::General => "Основные",
            Self::Appearance => "Оформление",
            Self::Display => "Дисплей",
            Self::Sound => "Звук",
            Self::Battery => "Аккумулятор",
            Self::Notifications => "Уведомления",
            Self::Dock => "Рабочий стол и Dock",
            Self::Keyboard => "Клавиатура",
            Self::InputSources => "Источники ввода",
        }
    }
    const fn words(self) -> &'static str {
        match self {
            Self::Wifi => {
                "вайфай вай-фай беспроводная сеть интернет wlan wireless подключение wifi"
            }
            Self::Bluetooth => "блютуз блютус подключение устройства",
            Self::General => "общие информация версия о системе ядро linux arch about general",
            Self::Appearance => {
                "внешний вид цвет светлая тёмная темная авто оформление тема appearance"
            }
            Self::Display => "яркость монитор экран разрешение частота brightness display",
            Self::Sound => "громкость аудио динамики микрофон volume sound",
            Self::Battery => "питание батарея заряд энергия аккумулятор battery power",
            Self::Notifications => "оповещения уведомление баннер звук сообщения notifications",
            Self::Dock => {
                "док панель размер увеличение значки автоскрытие индикаторы сворачивание dock desktop"
            }
            Self::Keyboard | Self::InputSources => {
                "клавиатура раскладки источники ввода языки ввод переключение сочетания клавиш keyboard input sources language layout"
            }
        }
    }
    pub fn is_keyboard(self) -> bool {
        matches!(self, Self::Keyboard | Self::InputSources)
    }
    pub fn sidebar_page(self) -> Self {
        if self == Self::InputSources {
            Self::Keyboard
        } else {
            self
        }
    }
    pub fn matches(self, query: &str) -> bool {
        let normalize = |s: &str| {
            s.to_lowercase()
                .replace('ё', "е")
                .replace(['‑', '–', '—'], "-")
        };
        let hay = normalize(&format!("{} {}", self.title(), self.words()));
        normalize(query)
            .split_whitespace()
            .all(|word| hay.contains(word))
    }
    const fn group_start(self) -> bool {
        matches!(
            self,
            Self::General | Self::Display | Self::Battery | Self::Notifications
        )
    }
}

fn theme_label(theme: Theme) -> &'static str {
    match theme {
        Theme::Light => "Светлый",
        Theme::Dark => "Тёмный",
        Theme::Auto => "Авто",
    }
}
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Hit {
    Card(Theme),
    Page(Page),
    Search,
    Back,
    Forward,
    Control(ControlHit),
    SoundDirection(DeviceDirection),
    Radio(RadioAction),
    Display(veyra_ui::display_ipc::DisplayRequest),
    DisplayMonitor(u32),
    DisplaySelect(u32),
    RadioRemember,
    RadioDialogSubmit,
    RadioDialogCancel,
    RadioSecretField,
    BatteryPeriod(HistoryPeriod),
    Notify(NotifyAction),
    Dock(dock_view::Action),
    Keyboard(keyboard_view::Action),
    Close,
    Minimize,
    Maximize,
    Drag,
}

pub struct Layout {
    w: u32,
    h: u32,
    rail: f32,
    compact: bool,
    stacked_cards: bool,
    tools_h: f32,
    profile: bool,
    nav: Box2,
    header: Box2,
    search: Box2,
    body: Box2,
    group: Box2,
    cards: [Box2; 3],
}
impl Layout {
    pub fn new(w: u32, h: u32) -> Self {
        let f = w as f32;
        let height = h as f32;
        let compact = w < 520;
        let rail = if compact {
            0.
        } else if w < 641 {
            167.
        } else {
            ((f - 2.) * 0.315).clamp(175., 262.) + 1.
        };
        let tools_h = if compact {
            38.
        } else if w < 641 {
            50.
        } else {
            54.
        };
        let profile = !compact && w > 540;
        let nav_y = if compact {
            tools_h
        } else if profile {
            // Golden Gate sidebar has a little more space below the profile.
            tools_h + if w >= 641 { 98. } else { 85. }
        } else {
            tools_h + 37.
        };
        // Preserve the V41 header/body placement while clipping the
        // scrolling grid to two complete 24px rows with a 2px gap.
        let nav_h = if compact {
            50.
        } else {
            (height - nav_y - 1.).max(0.)
        };
        let nav = if compact {
            Box2::at(1., nav_y, (f - 2.).max(0.), nav_h)
        } else {
            Box2::at(1., nav_y, (rail - 2.).max(0.), nav_h)
        };
        let header_y = if compact {
            nav_y + if h <= 395 { 58. } else { 61. } + 1.
        } else {
            1.
        };
        let header_h = if compact {
            37.
        } else if w < 641 {
            49.
        } else {
            53.
        };
        let header = Box2::at(
            if compact { 1. } else { rail },
            header_y,
            (f - if compact { 2. } else { rail + 1. }).max(0.),
            header_h,
        );
        // Shared accepted native window lights remain at x19/42/65 and
        // y26; leave their full hit boxes outside the compact search.
        let search = if compact {
            Box2::at(86., 5., (f - 94.).max(24.), 29.)
        } else if w >= 641 {
            Box2::at(10., 60., (rail - 20.).max(20.), 28.)
        } else {
            Box2::at(12., tools_h, (rail - 24.).max(20.), 28.)
        };
        let margin_x = if compact { 8. } else { 15. };
        let margin_y = if compact { 7. } else { 12. };
        let body = Box2::at(
            header.x + margin_x,
            header.y + header.h + margin_y,
            (header.w - 2. * margin_x).max(0.),
            (height - header.y - header.h - margin_y - 1.).max(0.),
        );
        let stacked_cards = compact || w < 661;
        let card_w: f32 = if compact && h <= 330 {
            64.
        } else if !stacked_cards {
            74.
        } else {
            82.
        };
        let card_w = if stacked_cards {
            card_w.min(((body.w - 40.) / 3.).max(16.))
        } else {
            card_w
        };
        let card_h = if stacked_cards {
            card_w * 54. / 82.
        } else {
            50.
        };
        let gap = if compact { 7. } else { 10. };
        let group = Box2::at(
            body.x,
            body.y,
            body.w,
            if stacked_cards {
                (card_h + if h <= 330 { 50. } else { 65. }).max(82.)
            } else {
                86.
            },
        );
        let row_y = if stacked_cards {
            group.y + if compact && h <= 330 { 27. } else { 35. }
        } else {
            group.y + 12.
        };
        let total = 3. * card_w + 2. * gap;
        let x0 = if stacked_cards {
            group.x + (group.w - total) / 2.
        } else {
            group.x + group.w - 14. - total
        };
        let cards = std::array::from_fn(|i| {
            Box2::at(x0 + i as f32 * (card_w + gap), row_y, card_w, card_h)
        });
        Self {
            w,
            h,
            rail,
            compact,
            stacked_cards,
            tools_h,
            profile,
            nav,
            header,
            search,
            body,
            group,
            cards,
        }
    }

    pub fn search_bounds(&self) -> Box2 {
        self.search
    }
    pub fn history_bounds(&self) -> [Box2; 2] {
        // Measured Apple Golden Gate: 74×37 logical pill split into
        // two equal buttons. Compact navigation retains its existing size.
        if self.w >= 641 {
            let x = self.header.x + 8.;
            let y = self.header.y + (self.header.h - 37.) / 2.;
            return [
                Box2::at(x + 1., y + 1., 36., 35.),
                Box2::at(x + 37., y + 1., 36., 35.),
            ];
        }
        let x = self.header.x + if self.compact { 9. } else { 13. };
        let y = self.header.y
            + if self.compact {
                4.
            } else if self.w < 641 {
                10.
            } else {
                13.
            };
        [
            Box2::at(x + 1., y + 1., 27., 27.),
            Box2::at(x + 28., y + 1., 27., 27.),
        ]
    }
    pub fn is_sidebar_point(&self, p: (f64, f64)) -> bool {
        if self.compact {
            p.1 >= 0. && p.1 < f64::from(self.header.y)
        } else {
            p.0 >= 0. && p.0 < f64::from(self.rail)
        }
    }
    fn filtered_pages(query: &str) -> Vec<Page> {
        Page::ALL.into_iter().filter(|p| p.matches(query)).collect()
    }
    fn local_page_bounds(&self, query: &str) -> Vec<(Page, Box2)> {
        let pages = Self::filtered_pages(query);
        if self.compact {
            let col = ((self.nav.w - 10. - 6.) / 3.).max(1.);
            return pages
                .into_iter()
                .enumerate()
                .map(|(i, p)| {
                    (
                        p,
                        Box2::at(
                            5. + (i % 3) as f32 * (col + 3.),
                            (i / 3) as f32 * 26.,
                            col,
                            24.,
                        ),
                    )
                })
                .collect();
        }
        let mut y = 0.;
        pages
            .into_iter()
            .enumerate()
            .map(|(i, p)| {
                let wide = self.w >= 641;
                if i != 0 && p.group_start() {
                    y += if wide { 12. } else { 7. };
                }
                // 32pt rows and larger inter-section gap from real Settings.
                let inset = if wide { 9. } else { 8. };
                let h = if wide { 32. } else { 28. };
                let row = Box2::at(inset, y, (self.nav.w - 2. * inset).max(0.), h);
                y += if wide { h } else { h + 1. };
                (p, row)
            })
            .collect()
    }
    pub fn sidebar_scroll_limit(&self, query: &str) -> f32 {
        let bottom = self
            .local_page_bounds(query)
            .last()
            .map_or(0., |(_, r)| r.y + r.h);
        (bottom + if self.compact { 0. } else { 11. } - self.nav.h).max(0.)
    }
    /// Compact navigation is a two-row grid. Snap to whole row pitches so
    /// neither the visual label nor its hit rectangle can be half-hidden by
    /// a fractional resting position. Desktop sidebar stays continuous.
    pub fn compact_sidebar_step(&self) -> Option<f32> {
        self.compact.then_some(26.)
    }
    pub fn clamp_sidebar_scroll(&self, query: &str, scroll: f32) -> f32 {
        let max = self.sidebar_scroll_limit(query);
        let scroll = if scroll.is_finite() {
            scroll.clamp(0., max)
        } else {
            0.
        };
        if let Some(step) = self.compact_sidebar_step() {
            ((scroll / step).round() * step).clamp(0., max)
        } else {
            scroll
        }
    }
    /// Reveal a full category row (not just a few pixels of its clipped hit).
    /// Layout is the single authority for exact compact/wide row geometry.
    pub fn reveal_page_scroll(&self, query: &str, page: Page, scroll: f32) -> f32 {
        let scroll = self.clamp_sidebar_scroll(query, scroll);
        let Some((_, row)) = self
            .local_page_bounds(query)
            .into_iter()
            .find(|(p, _)| *p == page.sidebar_page())
        else {
            return scroll;
        };
        let target = if row.y < scroll {
            row.y
        } else if row.y + row.h > scroll + self.nav.h {
            row.y + row.h - self.nav.h
        } else {
            scroll
        };
        self.clamp_sidebar_scroll(query, target)
    }

    /// Actual visible row hit bounds, clipped to the scrolling nav viewport.
    pub fn page_bounds(&self, query: &str, scroll: f32) -> Vec<(Page, Box2)> {
        let scroll = self.clamp_sidebar_scroll(query, scroll);
        self.local_page_bounds(query)
            .into_iter()
            .filter_map(|(p, b)| {
                let y = self.nav.y + b.y - scroll;
                let top = y.max(self.nav.y);
                let bottom = (y + b.h).min(self.nav.y + self.nav.h);
                (bottom > top).then(|| (p, Box2::at(self.nav.x + b.x, top, b.w, bottom - top)))
            })
            .collect()
    }
    pub fn notification_scroll_height(&self) -> u32 {
        if self.compact {
            (self.h as f32 - (self.header.y + self.header.h - 53.).max(0.)).max(1.) as u32
        } else {
            self.h
        }
    }
    fn notifications(&self, scroll: f32) -> NotificationsGeometry {
        if self.compact {
            NotificationsGeometry::with_header(
                self.w,
                self.h,
                self.rail,
                scroll,
                self.header.y + self.header.h,
            )
        } else {
            NotificationsGeometry::new(self.w, self.h, self.rail, scroll)
        }
    }
    pub fn content_width(&self)->f32 {self.body.w}
    pub fn content_scroll_limit(&self, scene: &Scene<'_>) -> f32 {
        match scene.page {
            Page::Appearance => (self.group.h + 57. - self.body.h).max(0.),
            Page::Notifications => 0., // Panel owns existing detail/list scroll.
            Page::Dock => (dock_view::height(self.body.w) - self.body.h).max(0.),
            Page::Keyboard | Page::InputSources => {
                (keyboard_view::height(scene.page, self.body.w, &scene.keyboard) - self.body.h)
                    .max(0.)
            }
            _ => (system_view::content_height(scene, self.body.w, self.compact) - self.body.h)
                .max(0.),
        }
    }
    /// Visible actual scene control geometry, clipped to the scrolling body.
    pub fn control_bounds(&self, scene: &Scene<'_>) -> Vec<(Hit, Box2)> {
        if let Some(dialog) = scene.radio_dialog {
            return radio_view::bounds(self.w, self.h, dialog);
        }
        let scroll = scene
            .content_scroll
            .clamp(0., self.content_scroll_limit(scene));
        let actions = if scene.page == Page::Dock {
            dock_view::bounds(self.body.w, scene.dock)
                .into_iter()
                .map(|(action, b)| (Hit::Dock(action), b))
                .collect()
        } else if scene.page.is_keyboard() {
            keyboard_view::bounds(scene.page, self.body.w, &scene.keyboard)
                .into_iter()
                .map(|(action, b)| (Hit::Keyboard(action), b))
                .collect()
        } else {
            system_view::action_bounds(scene, self.body.w, self.compact)
        };
        actions
            .into_iter()
            .filter_map(|(hit, b)| {
                if !matches!(
                    hit,
                    Hit::Control(_)
                        | Hit::SoundDirection(_)
                        | Hit::Radio(_)
                        | Hit::Display(_) | Hit::DisplayMonitor(_) | Hit::DisplaySelect(_)
                        | Hit::BatteryPeriod(_)
                        | Hit::Page(_)
                        | Hit::Dock(_)
                        | Hit::Keyboard(_)
                ) {
                    return None;
                }
                let y = b.y + self.body.y - scroll;
                let top = y.max(self.body.y);
                let bottom = (y + b.h).min(self.body.y + self.body.h);
                (bottom > top).then(|| (hit, Box2::at(b.x + self.body.x, top, b.w, bottom - top)))
            })
            .collect()
    }
    pub fn keyboard_actions(&self, scene: &Scene<'_>) -> Vec<keyboard_view::Action> {
        keyboard_view::bounds(scene.page, self.body.w, &scene.keyboard)
            .into_iter()
            .map(|(action, _)| action)
            .collect()
    }
    pub fn reveal_keyboard_action(
        &self,
        scene: &Scene<'_>,
        action: keyboard_view::Action,
        scroll: f32,
    ) -> f32 {
        let Some((_, row)) = keyboard_view::bounds(scene.page, self.body.w, &scene.keyboard)
            .into_iter()
            .find(|(a, _)| *a == action)
        else {
            return scroll;
        };
        if row.y < scroll {
            row.y
        } else if row.y + row.h > scroll + self.body.h {
            (row.y + row.h - self.body.h).max(0.)
        } else {
            scroll
        }
    }
    pub fn reveal_dock_field(&self, field: dock_view::Field, scroll: f32) -> f32 {
        let row = dock_view::row_bounds(self.body.w, field);
        if row.y < scroll {
            row.y
        } else if row.y + row.h > scroll + self.body.h {
            (row.y + row.h - self.body.h).max(0.)
        } else {
            scroll
        }
    }
    pub fn control_value(
        &self,
        scene: &Scene<'_>,
        target: ControlTarget,
        p: (f64, f64),
    ) -> Option<u8> {
        if scene.radio_dialog.is_some() {
            return None;
        }
        if p.1 < f64::from(self.body.y) || p.1 >= f64::from(self.body.y + self.body.h) {
            return None;
        }
        let scroll = scene
            .content_scroll
            .clamp(0., self.content_scroll_limit(scene));
        system_view::control_value(
            scene,
            self.body.w,
            self.compact,
            target,
            (
                p.0 - f64::from(self.body.x),
                p.1 - f64::from(self.body.y) + f64::from(scroll),
            ),
        )
    }
    pub fn hit_with_scene(&self, p: (f64, f64), scene: &Scene<'_>) -> Option<Hit> {
        if let Some(dialog) = scene.radio_dialog {
            return radio_view::hit(self.w, self.h, dialog, p);
        }
        if self.search.contains(p) {
            return Some(Hit::Search);
        }
        if let Some((page, _)) = self
            .page_bounds(scene.query, scene.sidebar_scroll)
            .into_iter()
            .find(|(_, r)| r.contains(p))
        {
            return Some(Hit::Page(page));
        }
        let [back, forward] = self.history_bounds();
        let detail = scene.page == Page::Notifications
            && scene.panel.is_some_and(|panel| panel.app.is_some());
        if back.contains(p) {
            return if detail {
                Some(Hit::Notify(NotifyAction::Back))
            } else {
                scene.can_back.then_some(Hit::Back)
            };
        }
        if forward.contains(p) {
            return (!detail && scene.can_forward).then_some(Hit::Forward);
        }
        if scene.page == Page::Notifications {
            if let Some(panel) = scene.panel {
                if panel.menu.is_some() || p.1 >= f64::from(self.header.y + self.header.h) {
                    if let Some(action) = self.notifications(panel.scroll).hit(p, panel) {
                        return Some(Hit::Notify(action));
                    }
                }
            }
        } else if self.body.contains(p) {
            let scroll = scene
                .content_scroll
                .clamp(0., self.content_scroll_limit(scene));
            if scene.page == Page::Appearance {
                for (i, b) in self.cards.iter().enumerate() {
                    let card = Box2::at(b.x, b.y - scroll, b.w, b.h + 21.);
                    if card.contains(p) {
                        return Some(Hit::Card(Theme::ALL[i]));
                    }
                }
            } else {
                let local = (
                    p.0 - f64::from(self.body.x),
                    p.1 - f64::from(self.body.y) + f64::from(scroll),
                );
                if scene.page == Page::Dock {
                    if let Some(action) = dock_view::hit(self.body.w, scene.dock, local) {
                        return Some(Hit::Dock(action));
                    }
                } else if scene.page.is_keyboard() {
                    if let Some(action) =
                        keyboard_view::hit(scene.page, self.body.w, &scene.keyboard, local)
                    {
                        return Some(Hit::Keyboard(action));
                    }
                } else if let Some(hit) = system_view::hit(scene, self.body.w, self.compact, local)
                {
                    return Some(hit);
                }
            }
        }
        let chrome_zone = if self.compact {
            p.1 < f64::from(self.tools_h)
        } else {
            p.1 < 53.
        };
        if chrome_zone {
            return chrome_hit(p).map(|hit| match hit {
                ChromeHit::Close => Hit::Close,
                ChromeHit::Minimize => Hit::Minimize,
                ChromeHit::Maximize => Hit::Maximize,
                ChromeHit::Drag => Hit::Drag,
            });
        }
        self.header.contains(p).then_some(Hit::Drag)
    }
}

pub struct Scene<'a> {
    pub display_selected:Option<u32>,
    pub display_preview:Option<veyra_ui::display_ipc::DisplayLayout>,
    pub panel: Option<&'a Panel>,
    pub dock: dock_view::Panel,
    pub keyboard: keyboard_view::Panel,
    pub page: Page,
    pub query: &'a str,
    pub search_focused: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub sidebar_scroll: f32,
    pub content_scroll: f32,
    pub system: &'a SystemSnapshot,
    pub control: &'a ControlState,
    pub sound_direction: DeviceDirection,
    pub slider_focus: Option<ControlTarget>,
    pub radio_dialog: Option<&'a RadioDialogView>,
    pub battery_period: HistoryPeriod,
    pub theme: Theme,
    pub focus: Option<Theme>,
    pub hover: Option<Hit>,
    pub theme_error: bool,
    pub window_active: bool,
    pub maximized: bool,
}

// --- Native vector primitives following V41 SVG symbols ---
pub(crate) fn path_round(b: Box2, r: f32) -> Option<Path> {
    if b.w <= 0. || b.h <= 0. {
        return None;
    }
    let r = r.min(b.w / 2.).min(b.h / 2.).max(0.);
    if r == 0. {
        return Some(PathBuilder::from_rect(tiny_skia::Rect::from_xywh(
            b.x, b.y, b.w, b.h,
        )?));
    }
    let k = r * 0.552_284_8;
    let x = b.x;
    let y = b.y;
    let right = x + b.w;
    let bottom = y + b.h;
    let mut p = PathBuilder::new();
    p.move_to(x + r, y);
    p.line_to(right - r, y);
    p.cubic_to(right - r + k, y, right, y + r - k, right, y + r);
    p.line_to(right, bottom - r);
    p.cubic_to(
        right,
        bottom - r + k,
        right - r + k,
        bottom,
        right - r,
        bottom,
    );
    p.line_to(x + r, bottom);
    p.cubic_to(x + r - k, bottom, x, bottom - r + k, x, bottom - r);
    p.line_to(x, y + r);
    p.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    p.close();
    p.finish()
}
fn rgba(ink: Ink, a: u8) -> Color {
    Color::from_rgba8(ink[0], ink[1], ink[2], a)
}

pub(crate) fn gradient(
    p: &mut Painter<'_>,
    b: Box2,
    r: f32,
    scale: u32,
    stops: &[(f32, Ink, u8)],
    diagonal: bool,
) {
    let Some(path) = path_round(b, r) else { return };
    let from = Point::from_xy(b.x, b.y);
    let to = Point::from_xy(if diagonal { b.x + b.w * 0.5 } else { b.x }, b.y + b.h);
    let Some(shader) = LinearGradient::new(
        from,
        to,
        stops
            .iter()
            .map(|(at, c, a)| GradientStop::new(*at, rgba(*c, *a)))
            .collect(),
        SpreadMode::Pad,
        Transform::identity(),
    ) else {
        return;
    };
    p.pixmap_mut().fill_path(
        &path,
        &Paint {
            shader,
            anti_alias: true,
            ..Default::default()
        },
        FillRule::Winding,
        Transform::from_scale(scale as f32, scale as f32),
        None,
    );
}
// Shared editable SVG masters rendered natively at the logical scale.
// Keep the V41 glyph boxes and established text/chrome metrics; no font
// symbol or duplicate hand-drawn Settings path substitutes the same icon.
#[derive(Clone, Copy)]
pub(crate) enum Glyph {
    Wifi,
    Bluetooth,
    Lock,
    Search,
    Back,
    Forward,
}
pub(crate) fn glyph(
    p: &mut Painter<'_>,
    glyph: Glyph,
    b: Box2,
    _scale: u32,
    ink: Ink,
    _stroke: f32,
) {
    let icon = match glyph {
        Glyph::Wifi => Icon::Wifi,
        Glyph::Bluetooth => Icon::Bluetooth,
        Glyph::Lock => Icon::Lock,
        Glyph::Search => Icon::Search,
        Glyph::Back => Icon::ChevronLeft,
        Glyph::Forward => Icon::ChevronRight,
    };
    p.icon(icon, b, [ink[0], ink[1], ink[2], 255]);
}
#[derive(Clone, Copy)]
pub(crate) enum SliderGlyph {
    Speaker,
    Microphone,
    Sun,
}
pub(crate) fn slider_glyph(
    p: &mut Painter<'_>,
    symbol: SliderGlyph,
    b: Box2,
    high: bool,
    _scale: u32,
    ink: Ink,
) {
    let icon = match (symbol, high) {
        (SliderGlyph::Speaker, false) => Icon::SpeakerLow,
        (SliderGlyph::Speaker, true) => Icon::SpeakerHigh,
        (SliderGlyph::Microphone, _) => Icon::Microphone,
        (SliderGlyph::Sun, false) => Icon::SunLow,
        (SliderGlyph::Sun, true) => Icon::SunHigh,
    };
    p.icon(icon, b, [ink[0], ink[1], ink[2], 255]);
}
/// Original category art and approximate sampled palette from actual
/// Golden Gate Settings images. Category-only variants avoid changing
/// the shared monochrome glyphs in Control Center and the system UI.
fn page_icon_art(page: Page) -> (Icon, u32, u32) {
    match page {
        Page::Wifi => (Icon::Wifi, 0x0094ff, 0x007bf5),
        Page::Bluetooth => (Icon::Bluetooth, 0x0094ff, 0x007bf5),
        Page::General => (Icon::SettingsGear, 0xa5a5aa, 0x8e8e93),
        Page::Appearance => (Icon::Appearance, 0x080808, 0x000000),
        Page::Display => (Icon::SettingsSun, 0x0094ff, 0x007bf5),
        Page::Sound => (Icon::SpeakerHigh, 0xff3b68, 0xff2d55),
        Page::Battery => (Icon::SettingsBattery, 0x43d260, 0x30c452),
        Page::Notifications => (Icon::SettingsBell, 0xff454b, 0xff3539),
        Page::Dock => (Icon::SettingsDesktopDock, 0x0b0b0c, 0x000000),
        Page::Keyboard | Page::InputSources => (Icon::SettingsKeyboard, 0xa6a6ac, 0x8b8b90),
    }
}
pub(crate) fn page_icon(p: &mut Painter<'_>, page: Page, b: Box2, scale: u32) {
    let (symbol, hi, lo) = page_icon_art(page);
    gradient(
        p,
        b,
        b.w * 5.5 / 20.,
        scale,
        &[(0., rgb(hi), 255), (1., rgb(lo), 255)],
        true,
    );
    // Normalized SVGs include their own optical padding.
    let inset = b.w * 1.8 / 20.;
    p.icon(symbol, b.inset(inset), [255, 255, 255, 255]);
}
/// One material for all Settings panes (released 27.2.1 light/dark);
/// V41 window/body/rail geometry and shared chrome remain immutable.
pub(crate) fn pane_palette(dark: bool) -> ChromePalette {
    let mut palette = ChromePalette::new(dark);
    palette.card = theme_color(dark, 0xf5f5f5, 0x29272a);
    palette.rule = theme_color(dark, 0xe7e7e7, 0x2c2a2d);
    palette
}
pub(crate) fn settings_card(p: &mut Painter<'_>, b: Box2, dark: bool) {
    p.fill(b, 12., pane_palette(dark).card);
}
pub(crate) fn settings_button(
    p: &mut Painter<'_>,
    b: Box2,
    dark: bool,
    enabled: bool,
    hovered: bool,
) {
    let color = if !enabled {
        theme_color(dark, 0xefefef, 0x302e31)
    } else if hovered {
        theme_color(dark, 0xdbdbdc, 0x3e3c3f)
    } else {
        theme_color(dark, 0xe6e6e7, 0x333134)
    };
    p.fill(b, 6., color);
}
pub(crate) fn settings_logo(p: &mut Painter<'_>, b: Box2, scale: u32, dark: bool) {
    let side = b.w.min(b.h) * 38. / 48.;
    let _ = veyra_shell::paint_application_icon(
        p.pixmap_mut(),
        Some(veyra_shell::App::Settings),
        None,
        b.x + (b.w - side) / 2.,
        b.y + (b.h - side) / 2.,
        side,
        scale,
        dark,
    );
}
pub(crate) fn fitted_text(
    p: &Painter<'_>,
    text: &str,
    size: f32,
    weight: TextWeight,
    max: f32,
) -> String {
    let measure = |s: &str| p.measure_weight(s, size, weight);
    let mut clean:String=text.chars().filter(|c|!c.is_control()&&!matches!(*c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')).take(256).collect();
    if measure(&clean) <= max {
        return clean;
    }
    if max < measure("…") {
        return String::new();
    }
    while clean.pop().is_some() {
        if measure(&clean) + measure("…") <= max {
            clean.push('…');
            return clean;
        }
    }
    "…".to_owned()
}
fn cap(p: &mut Painter<'_>, b: Box2, scale: u32, dark: bool) {
    let stops = if dark {
        [(0., rgb(0xffffff), 36), (1., rgb(0xffffff), 19)]
    } else {
        [(0., rgb(0xffffff), 209), (1., rgb(0xf7f7f9), 156)]
    };
    gradient(p, b, b.h / 2., scale, &stops, false);
    if let Some(path) = path_round(b.inset(0.5), b.h / 2. - 0.5) {
        let mut paint = Paint {
            anti_alias: true,
            ..Default::default()
        };
        paint.set_color(if dark {
            rgba(rgb(0xffffff), 25)
        } else {
            rgba(rgb(0x2f3039), 21)
        });
        p.pixmap_mut().stroke_path(
            &path,
            &paint,
            &Stroke {
                width: 1.,
                ..Default::default()
            },
            Transform::from_scale(scale as f32, scale as f32),
            None,
        );
    }
}
fn composite(p: &mut Painter<'_>, child: Pixmap, b: Box2, scale: u32) {
    p.pixmap_mut().draw_pixmap(
        (b.x * scale as f32).round() as i32,
        (b.y * scale as f32).round() as i32,
        child.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
}

fn draw_rail(
    p: &mut Painter<'_>,
    l: &Layout,
    fonts: &Fonts,
    scale: u32,
    s: &Scene<'_>,
    dark: bool,
    palette: ChromePalette,
) -> Option<()> {
    let nav_clip = l.nav;
    let rail_area = Box2::at(
        0.,
        0.,
        if l.compact { l.w as f32 } else { l.rail },
        if l.compact { l.header.y } else { l.h as f32 },
    );
    let stops = if dark {
        [
            (0., rgb(0x28292d), 255),
            (0.67, rgb(0x26272a), 255),
            (1., rgb(0x242529), 255),
        ]
    } else {
        [
            (0., rgb(0xefeff0), 255),
            (0.82, rgb(0xeeeeef), 255),
            (1., rgb(0xeeeeef), 255),
        ]
    };
    gradient(p, rail_area, 0., scale, &stops, false);
    if l.compact {
        p.fill(
            Box2::at(0., l.header.y - 1., l.w as f32, 1.),
            0.,
            palette.rail_edge,
        )
    } else {
        p.fill(
            Box2::at(l.rail - 1., 0., 1., l.h as f32),
            0.,
            palette.rail_edge,
        )
    }
    cap(p, l.search, scale, dark);
    glyph(
        p,
        Glyph::Search,
        Box2::at(
            l.search.x + 8.,
            l.search.y + (l.search.h - 13.) / 2.,
            13.,
            13.,
        ),
        scale,
        theme_color(dark, 0x626672, 0xbfc0c8),
        1.65,
    );
    let placeholder = s.query.is_empty();
    let raw = if placeholder { "Поиск" } else { s.query };
    let text = fitted_text(p, raw, 13., TextWeight::Regular, (l.search.w - 38.).max(0.));
    let tx = l.search.x + 28.;
    let baseline = l.search.y + (l.search.h - 13.) / 2. + 11.;
    p.text(
        &text,
        tx,
        baseline,
        13.,
        false,
        if placeholder {
            theme_color(dark, 0x626672, 0xbfc0c8)
        } else {
            palette.ink
        },
    );
    if s.search_focused && !placeholder {
        let cursor = tx + p.measure(&text, 13., false) + 1.;
        if cursor < l.search.x + l.search.w - 7. {
            p.fill(
                Box2::at(cursor, baseline - 11., 1., 14.),
                0.,
                palette.accent,
            );
        }
    }
    if l.profile {
        let wide = l.w >= 641;
        let y = l.tools_h + if wide { 47. } else { 42. };
        let logo = if wide { 35. } else { 31. };
        settings_logo(p, Box2::at(12., y, logo, logo), scale, dark);
        p.text_weight(
            "Veyra",
            if wide { 59. } else { 52. },
            y + if wide { 14. } else { 12. },
            12.5,
            TextWeight::SemiBold,
            palette.ink,
        );
        p.text(
            "Настройки системы",
            if wide { 59. } else { 52. },
            y + if wide { 29. } else { 27. },
            10.5,
            false,
            palette.muted,
        );
    }
    if nav_clip.w > 0. && nav_clip.h > 0. {
        let mut nav = Painter::new(
            nav_clip.w.floor().max(1.) as u32,
            nav_clip.h.floor().max(1.) as u32,
            scale,
            fonts,
        )?;
        let scroll = l.clamp_sidebar_scroll(s.query, s.sidebar_scroll);
        let rows = l.local_page_bounds(s.query);
        if rows.is_empty() {
            nav.text_over(
                "Ничего не найдено",
                (12., 15.),
                11.,
                TextWeight::Regular,
                palette.muted,
            );
        }
        for (page, row) in rows {
            let b = Box2::at(row.x, row.y - scroll, row.w, row.h);
            if b.y + b.h <= 0. || b.y >= nav_clip.h {
                continue;
            }
            let selected = page == s.page.sidebar_page();
            let hovered = s.hover == Some(Hit::Page(page)) && !selected;
            if selected {
                let ink = if s.window_active {
                    // Solid default-blue selection, sampled from Golden Gate
                    // light Wi-Fi. Dark variant uses the same blue family.
                    theme_color(dark, 0x0070f5, 0x0874f4)
                } else {
                    theme_color(dark, 0xd9d9dc, 0x45454a)
                };
                nav.fill(b, 8., ink);
            } else if hovered {
                nav.fill(b, 7.5, theme_color(dark, 0xe3e4e6, 0x343539));
            }
            let icon = if l.compact {
                16.
            } else if l.w >= 641 {
                20.
            } else {
                19.
            };
            let optical = if l.compact {
                if l.w >= 470 { 18. } else { 16. }
            } else {
                20.
            };
            let x = b.x
                + if l.compact {
                    4.
                } else if l.w >= 641 {
                    8.
                } else {
                    6.
                };
            // Increase the artwork around the already reserved center;
            // keep existing sidebar row and title position/hit geometry.
            page_icon(
                &mut nav,
                page,
                Box2::at(
                    x + (icon - optical) * 0.5,
                    b.y + (b.h - optical) / 2.,
                    optical,
                    optical,
                ),
                scale,
            );
            let size = if l.compact {
                if l.w >= 470 { 12. } else { 11. }
            } else {
                13.
            };
            let weight = if selected {
                TextWeight::SemiBold
            } else {
                TextWeight::Regular
            };
            let tx = x + icon + if l.compact { 4. } else { 7. };
            let label = fitted_text(&nav, page.title(), size, weight, b.x + b.w - tx - 3.);
            // Transparent nav layer needs true source-over glyph coverage.
            nav.text_over(
                &label,
                (tx, b.y + b.h / 2. + size * 0.34),
                size,
                weight,
                if selected && s.window_active {
                    rgb(0xfbfbfd)
                } else {
                    palette.ink
                },
            );
        }
        if l.compact {
            let limit = l.sidebar_scroll_limit(s.query);
            if limit > 0. {
                // A restrained scrollbar makes the additional categories
                // discoverable without stealing a whole row of content.
                let thumb = (nav_clip.h * nav_clip.h / (nav_clip.h + limit)).max(8.);
                let y = (nav_clip.h - thumb) * (scroll / limit);
                nav.fill(
                    Box2::at(nav_clip.w - 3., y, 2., thumb),
                    1.,
                    theme_color(dark, 0xb6b7bc, 0x5d6068),
                );
            }
        }
        composite(p, nav.finish(), nav_clip, scale);
    }
    p.window_lights(WindowLightState {
        dark,
        active: s.window_active,
        hover: match s.hover {
            Some(Hit::Close) => Some(ChromeHit::Close),
            Some(Hit::Minimize) => Some(ChromeHit::Minimize),
            Some(Hit::Maximize) => Some(ChromeHit::Maximize),
            _ => None,
        },
        maximized: s.maximized,
    });
    Some(())
}

fn draw_header(
    p: &mut Painter<'_>,
    l: &Layout,
    scale: u32,
    s: &Scene<'_>,
    dark: bool,
    palette: ChromePalette,
) {
    let stops = if dark {
        [(0., rgb(0x292a2e), 255), (1., rgb(0x222326), 255)]
    } else {
        [(0., rgb(0xfdfdfd), 255), (1., rgb(0xfafafa), 255)]
    };
    gradient(p, l.header, 0., scale, &stops, false);
    p.fill(
        Box2::at(l.header.x, l.header.y + l.header.h - 1., l.header.w, 1.),
        0.,
        palette.edge,
    );
    let [back, forward] = l.history_bounds();
    let capsule = Box2::at(
        back.x - 1.,
        back.y - 1.,
        back.w + forward.w + 2.,
        back.h + 2.,
    );
    cap(p, capsule, scale, dark);
    let detail = s.page == Page::Notifications && s.panel.is_some_and(|panel| panel.app.is_some());
    if (s.can_back || detail)
        && matches!(s.hover, Some(Hit::Back | Hit::Notify(NotifyAction::Back)))
    {
        p.fill(back, back.h / 2., theme_color(dark, 0xe8e9ec, 0x46484e));
    }
    if s.can_forward && !detail && s.hover == Some(Hit::Forward) {
        p.fill(
            forward,
            forward.h / 2.,
            theme_color(dark, 0xe8e9ec, 0x46484e),
        );
    }
    p.fill(
        Box2::at(forward.x, back.y + back.h * 0.23, 1., back.h * 0.54),
        0.,
        palette.rail_edge,
    );
    let off = theme_color(dark, 0xc1c2c8, 0x66686c);
    // The shared vector at 14pt painted only ~5×9pt of ink.
    // Golden Gate active back chevron measures ~8×14pt. Increase
    // only the Settings-local normal-size glyph box.
    let arrow_side = if l.w >= 641 { 20. } else { 14. };
    glyph(
        p,
        Glyph::Back,
        Box2::at(
            back.x + (back.w - arrow_side) / 2.,
            back.y + (back.h - arrow_side) / 2.,
            arrow_side,
            arrow_side,
        ),
        scale,
        if s.can_back || detail {
            palette.ink
        } else {
            off
        },
        1.65,
    );
    glyph(
        p,
        Glyph::Forward,
        Box2::at(
            forward.x + (forward.w - arrow_side) / 2.,
            forward.y + (forward.h - arrow_side) / 2.,
            arrow_side,
            arrow_side,
        ),
        scale,
        if s.can_forward && !detail {
            palette.ink
        } else {
            off
        },
        1.65,
    );
    let title = s
        .panel
        .filter(|_| detail)
        .and_then(Panel::source)
        .map_or(s.page.title(), |src| src.name.as_str());
    let tx = capsule.x + capsule.w + if l.w >= 641 { 11. } else { 8. };
    let size = if l.w < 641 { 12.5 } else { 14. };
    let title = fitted_text(
        p,
        title,
        size,
        TextWeight::SemiBold,
        (l.header.x + l.header.w - tx - 8.).max(0.),
    );
    p.text_weight(
        &title,
        tx,
        l.header.y + l.header.h / 2. + size * 0.34,
        size,
        TextWeight::SemiBold,
        if s.window_active {
            palette.ink
        } else {
            theme_color(dark, 0x626672, 0xbfc0c8)
        },
    );
}

// V41 mini-window CSS has rounded upper corners but reaches the
// thumbnail's bottom padding edge. The sidebar rounds only at upper left.
fn mini_window_path(b: Box2, left: f32, right: f32) -> Option<Path> {
    let mut path = PathBuilder::new();
    let k = 0.552_284_8;
    let x = b.x;
    let y = b.y;
    let x1 = x + b.w;
    let y1 = y + b.h;
    let left = left.min(b.w / 2.);
    let right = right.min(b.w / 2.);
    path.move_to(x + left, y);
    path.line_to(x1 - right, y);
    path.cubic_to(
        x1 - right + right * k,
        y,
        x1,
        y + right - right * k,
        x1,
        y + right,
    );
    path.line_to(x1, y1);
    path.line_to(x, y1);
    path.line_to(x, y + left);
    path.cubic_to(x, y + left - left * k, x + left - left * k, y, x + left, y);
    path.close();
    path.finish()
}

fn miniature(p: &mut Painter, b: Box2, t: Theme, scale: u32) {
    // Transcribed V41 as vector shapes in a tiny clipped native surface,
    // preserving 1×/2× sampling without a screenshot or SVG browser.
    let Some(mut art) = Pixmap::new(
        (b.w * scale as f32).round().max(1.) as u32,
        (b.h * scale as f32).round().max(1.) as u32,
    ) else {
        return;
    };
    let b0 = Box2::at(0., 0., b.w, b.h);
    let Some(clip_path) = path_round(b0, 4.) else {
        return;
    };
    let transform = Transform::from_scale(scale as f32, scale as f32);
    let Some(mut mask) = Mask::new(art.width(), art.height()) else {
        return;
    };
    mask.fill_path(&clip_path, FillRule::Winding, true, transform);
    // CSS radial-gradient(ellipse farthest-corner at 76% 88%,...).
    let center = Point::from_xy(0., 0.);
    let Some(wallpaper) = RadialGradient::new(
        center,
        center,
        std::f32::consts::SQRT_2,
        [(0.03, 0xe9bc86), (0.60, 0xab8574), (0.93, 0x5f536d)]
            .into_iter()
            .map(|(stop, c)| GradientStop::new(stop, rgba(rgb(c), 255)))
            .collect(),
        SpreadMode::Pad,
        Transform::from_row(b.w * 0.76, 0., 0., b.h * 0.88, b.w * 0.76, b.h * 0.88),
    ) else {
        return;
    };
    art.fill_path(
        &clip_path,
        &Paint {
            shader: wallpaper,
            anti_alias: true,
            ..Default::default()
        },
        FillRule::Winding,
        transform,
        None,
    );
    let win = Box2::at(b.w * 0.14, b.h * 0.17, b.w * 0.76, b.h * 0.83);
    let mut solid = |path: &Path, color: u32, alpha: u8| {
        let mut paint = Paint {
            anti_alias: true,
            ..Default::default()
        };
        paint.set_color(rgba(rgb(color), alpha));
        art.fill_path(path, &paint, FillRule::Winding, transform, Some(&mask));
    };
    // Bounded soft penumbra for the mini CSS 0 2px 7px #1d17256c
    // shadow, clipped to the thumbnail; no window-sized transient blur.
    for (extent, alpha) in [
        (7., 4),
        (6., 5),
        (5., 8),
        (4., 11),
        (3., 15),
        (2., 20),
        (1., 25),
    ] {
        if let Some(path) = path_round(
            Box2::at(
                win.x - extent,
                win.y + 2. - extent,
                win.w + 2. * extent,
                win.h + 2. * extent,
            ),
            5. + extent * 0.5,
        ) {
            solid(&path, 0x1d1725, alpha);
        }
    }
    let (window, sidebar, lines) = match t {
        Theme::Light => (0xf5f6fa, 0xdedee8, 0xbfc9db),
        Theme::Dark => (0x24252b, 0x33353e, 0x484e5f),
        Theme::Auto => (0xf2f4f8, 0xdedee8, 0x758296),
    };
    if let Some(path) = mini_window_path(win, 5., 5.) {
        solid(&path, window, 255);
    }
    if t == Theme::Auto {
        let edge = win.x + win.w * 0.53;
        if let Some(path) = mini_window_path(Box2::at(edge, win.y, win.w * 0.47, win.h), 0., 5.) {
            solid(&path, 0x24252b, 255);
        }
    }
    if let Some(path) = mini_window_path(Box2::at(win.x, win.y, win.w * 0.28, win.h), 5., 0.) {
        solid(&path, sidebar, 255);
    }
    for (i, color) in [0xff655a, 0xffba47, 0x34c264].into_iter().enumerate() {
        if let Some(path) = path_round(
            Box2::at(
                win.x + win.w * 0.07 + i as f32 * 3.,
                win.y + win.h * 0.12,
                2.,
                2.,
            ),
            1.,
        ) {
            solid(&path, color, 255);
        }
    }
    for i in 0..3 {
        if let Some(path) = path_round(
            Box2::at(b.w * 0.44, b.h * 0.45 + i as f32 * 6., b.w * 0.40, 2.),
            1.,
        ) {
            solid(&path, lines, 255);
        }
    }
    composite(p, art, b, scale);
}

fn draw_appearance(
    p: &mut Painter<'_>,
    l: &Layout,
    s: &Scene<'_>,
    dark: bool,
    palette: ChromePalette,
    scroll: f32,
    scale: u32,
) {
    let local = |b: Box2| Box2::at(b.x - l.body.x, b.y - l.body.y - scroll, b.w, b.h);
    let b = local(l.group);
    settings_card(p, b, dark);
    p.text_weight(
        "Внешний вид",
        b.x + 13.,
        if l.stacked_cards {
            b.y + 19.
        } else {
            b.y + 23.
        },
        13.,
        if l.stacked_cards {
            TextWeight::SemiBold
        } else {
            TextWeight::Regular
        },
        palette.ink,
    );
    for (i, card) in l.cards.into_iter().enumerate() {
        let card = local(card);
        let t = Theme::ALL[i];
        // Keep the V41 2px transparent border while inactive. Existing
        // hover/focus and selection feedback remain separate from the art.
        if s.focus == Some(t) {
            p.fill(
                Box2::at(card.x - 2., card.y - 2., card.w + 4., card.h + 4.),
                8.,
                theme_color(dark, 0x83b5ff, 0x8bafff),
            );
        }
        if t == s.theme {
            p.fill(card, 6., palette.accent);
        } else if s.hover == Some(Hit::Card(t)) {
            p.fill(card, 6., theme_color(dark, 0x9daec8, 0x707f96));
        }
        miniature(p, card.inset(2.), t, scale);
        p.center(
            theme_label(t),
            card.x + card.w * 0.5,
            card.y + card.h + 13.,
            11.5,
            t == s.theme,
            if t == s.theme {
                palette.ink
            } else {
                palette.muted
            },
        );
    }
    system_view::draw_wrapped(
        p,
        "«Авто» следует цветовой схеме системы. Тему можно переключить и в Пункте управления.",
        2.,
        b.y + b.h + 12.,
        (b.w - 4.).max(0.),
        11.5,
        palette.muted,
    );
    if s.theme_error {
        system_view::draw_wrapped(
            p,
            "Не удалось синхронизировать тему сеанса.",
            2.,
            b.y + b.h + 47.,
            (b.w - 4.).max(0.),
            12.,
            theme_color(dark, 0xb62927, 0xff8e8b),
        );
    }
}

pub fn render(l: &Layout, scale: u32, fonts: &Fonts, s: Scene<'_>) -> Option<Pixmap> {
    let dark = veyra_ui::theme::is_dark(s.theme);
    let palette = ChromePalette::new(dark);
    let mut p = Painter::new(l.w, l.h, scale, fonts)?;
    p.window_chrome(palette, l.rail);
    if s.page == Page::Notifications {
        if let Some(panel) = s.panel {
            notifications::draw(
                &mut p,
                l.notifications(panel.scroll),
                panel,
                match s.hover {
                    Some(Hit::Notify(action)) => Some(action),
                    _ => None,
                },
                dark,
                scale,
            );
        }
        // Header/rail paint last so scrolling cannot spill into shell
        // navigation, including the top nav grid at compact width.
    } else if l.body.w > 0. && l.body.h > 0. {
        let scroll = s.content_scroll.clamp(0., l.content_scroll_limit(&s));
        let mut content = Painter::new(
            l.body.w.floor().max(1.) as u32,
            l.body.h.floor().max(1.) as u32,
            scale,
            fonts,
        )?;
        // Ordinary painter text assumes an opaque body surface; paint that
        // exact V41 material in the clipped child before glyphs.
        content.fill(Box2::at(0., 0., l.body.w, l.body.h), 0., palette.surface);
        if s.page == Page::Appearance {
            draw_appearance(&mut content, l, &s, dark, palette, scroll, scale);
        } else if s.page == Page::Dock {
            dock_view::draw(
                &mut content,
                l.body.w,
                s.dock,
                match s.hover {
                    Some(Hit::Dock(action)) => Some(action.field),
                    _ => None,
                },
                scroll,
                dark,
            );
        } else if s.page.is_keyboard() {
            keyboard_view::draw(
                &mut content,
                s.page,
                l.body.w,
                &s.keyboard,
                match s.hover {
                    Some(Hit::Keyboard(a)) => Some(a),
                    _ => None,
                },
                scroll,
                dark,
            );
        } else {
            system_view::draw(&mut content, &s, l.body.w, l.compact, scale, scroll, dark);
        }
        composite(&mut p, content.finish(), l.body, scale);
    }
    draw_rail(&mut p, l, fonts, scale, &s, dark, palette)?;
    draw_header(&mut p, l, scale, &s, dark, palette);
    if let Some(dialog) = s.radio_dialog {
        radio_view::draw(&mut p, l.w, l.h, scale, dialog, s.hover, dark);
    }
    p.finish_window()
}

#[cfg(test)]
mod tests {
    use super::*;
    static TEST_CONTROL: std::sync::OnceLock<ControlState> = std::sync::OnceLock::new();
    fn scene(snapshot: &SystemSnapshot, page: Page) -> Scene<'_> {
        Scene {
            display_selected:None,display_preview:None,
            panel: None,
            dock: Default::default(),
            keyboard: Default::default(),
            page,
            query: "",
            search_focused: false,
            can_back: false,
            can_forward: false,
            sidebar_scroll: 0.,
            content_scroll: 0.,
            system: snapshot,
            control: TEST_CONTROL.get_or_init(Default::default),
            sound_direction: DeviceDirection::Output,
            slider_focus: None,
            radio_dialog: None,
            battery_period: HistoryPeriod::Day,
            theme: Theme::Light,
            focus: None,
            hover: None,
            theme_error: false,
            window_active: true,
            maximized: false,
        }
    }
    #[test]
    fn settings_category_motifs_are_not_aliased_to_system_status_art() {
        assert_eq!(page_icon_art(Page::Dock).0, Icon::SettingsDesktopDock);
        assert_eq!(page_icon_art(Page::Battery).0, Icon::SettingsBattery);
        assert_eq!(page_icon_art(Page::General).0, Icon::SettingsGear);
        assert_eq!(page_icon_art(Page::Keyboard).0, Icon::SettingsKeyboard);
        assert_eq!(page_icon_art(Page::Display).0, Icon::SettingsSun);
        assert_eq!(page_icon_art(Page::Notifications).0, Icon::SettingsBell);
        assert_ne!(
            page_icon_art(Page::Dock).0,
            page_icon_art(Page::Appearance).0
        );
        assert_ne!(page_icon_art(Page::Battery).0, Icon::BatteryFilled);
    }

    #[test]
    fn all_svg_category_tiles_are_distinct_and_native_hidpi() {
        let fonts = Fonts::load().unwrap();
        for scale in [1, 2] {
            let mut p = Painter::new(24 * Page::ALL.len() as u32, 24, scale, &fonts).unwrap();
            for (i, page) in Page::ALL.into_iter().enumerate() {
                page_icon(
                    &mut p,
                    page,
                    Box2::at(24. * i as f32 + 2., 2., 20., 20.),
                    scale,
                );
            }
            let image = p.finish();
            let tile = |i: usize, x: u32, y: u32| {
                let pix = image.pixel((24 * i as u32 + x) * scale, y * scale).unwrap();
                [pix.red(), pix.green(), pix.blue(), pix.alpha()]
            };
            // A sampled background corner confirms actual category color,
            // not eight generic gray outlines; white glyph optical density
            // must survive 1× and true 2× rendering.
            let appearance = tile(3, 6, 6);
            assert!(appearance[0] < 30 && appearance[1] < 30 && appearance[2] < 30);
            let display = tile(4, 6, 6);
            assert!(display[2] > display[0] + 70);
            let battery = tile(6, 6, 6);
            assert!(battery[1] > battery[0] + 50);
            let bell = tile(7, 6, 6);
            assert!(bell[0] > bell[1] + 60);
            for i in 0..Page::ALL.len() {
                let mut pale = 0;
                for y in 3 * scale..20 * scale {
                    for x in (24 * i as u32 + 3) * scale..(24 * i as u32 + 20) * scale {
                        let px = image.pixel(x, y).unwrap();
                        if px.red() > 220 && px.green() > 220 && px.blue() > 220 && px.alpha() > 220
                        {
                            pale += 1;
                        }
                    }
                }
                assert!(
                    pale >= 2 * scale * scale,
                    "SVG missing category {i} at {scale}×"
                );
                assert_eq!(tile(i, 0, 0)[3], 0);
            }
        }
    }

    #[test]
    fn layered_text_has_no_dark_antialias_fringe() {
        let layout = Layout::new(764, 590);
        let sys = SystemSnapshot::default();
        let fonts = Fonts::load().unwrap();
        for (theme, dark) in [(Theme::Light, false), (Theme::Dark, true)] {
            let palette = ChromePalette::new(dark);
            for scale in [1, 2] {
                let mut s = scene(&sys, Page::General);
                s.theme = theme;
                let image = render(&layout, scale, &fonts, s).unwrap();
                // Interior glyph areas only: no icon, edge, selection, or
                // shadow pixels. Every channel in a glyph's fringe must be
                // between the source ink and the actual opaque backdrop.
                for (x0, y0, x1, y1, background) in [
                    (47, 152, 114, 184, palette.rail),
                    (430, 132, 575, 153, palette.surface),
                ] {
                    let mut visible = false;
                    for y in y0 * scale..y1 * scale {
                        for x in x0 * scale..x1 * scale {
                            let pixel = image.pixel(x, y).unwrap();
                            let rgb = [pixel.red(), pixel.green(), pixel.blue()];
                            assert_eq!(pixel.alpha(), 255);
                            for (channel, value) in rgb.into_iter().enumerate() {
                                // Dark rail has a V41 gradient, whose end
                                // colors differ from the base rail by <=5.
                                let min = palette.ink[channel]
                                    .min(background[channel])
                                    .saturating_sub(if dark && x0 < 200 { 5 } else { 0 });
                                assert!(value >= min, "{theme:?} {scale}x {x},{y}: {rgb:?}");
                            }
                            visible |= if dark {
                                pixel.red() > 140
                            } else {
                                pixel.red() < 150
                            };
                        }
                    }
                    assert!(
                        visible,
                        "expected visible native glyphs: {theme:?} {scale}x"
                    );
                }
            }
        }
    }

    #[test]
    fn miniature_has_v41_wallpaper_and_split_window_at_native_scales() {
        let fonts = Fonts::load().unwrap();
        for scale in [1, 2] {
            for (theme, rail, left, right) in [
                (Theme::Light, 0xdedee8, 0xf5f6fa, 0xf5f6fa),
                (Theme::Dark, 0x33353e, 0x24252b, 0x24252b),
                (Theme::Auto, 0xdedee8, 0xf2f4f8, 0x24252b),
            ] {
                let mut p = Painter::new(82, 54, scale, &fonts).unwrap();
                p.fill(Box2::at(0., 0., 82., 54.), 0., rgb(0xffffff));
                miniature(&mut p, Box2::at(2., 2., 78., 50.), theme, scale);
                let image = p.finish();
                let sample = |x, y| {
                    let c = image.pixel(x * scale, y * scale).unwrap();
                    [c.red(), c.green(), c.blue()]
                };
                assert_eq!(sample(21, 44), rgb(rail));
                assert_eq!(sample(38, 44), rgb(left));
                assert_eq!(sample(55, 44), rgb(right));
                // Wallpaper is the warm non-flat V41 radial ellipse.
                let dark_corner = sample(5, 5);
                let warm_corner = sample(76, 46);
                assert!(dark_corner[0] + 40 < warm_corner[0]);
                assert!(warm_corner[0] > warm_corner[2] + 50);
            }
        }
    }

    #[test]
    fn modal_excludes_underlying_page_hits_and_history_periods_are_reachable() {
        use crate::radio_view::{RadioDialogIcon, RadioDialogView};
        let layout = Layout::new(764, 590);
        let snapshot = SystemSnapshot::default();
        let mut scene = scene(&snapshot, Page::Battery);
        let controls = layout.control_bounds(&scene);
        for period in [HistoryPeriod::Day, HistoryPeriod::TenDays] {
            let (_, b) = controls
                .iter()
                .find(|(h, _)| *h == Hit::BatteryPeriod(period))
                .unwrap();
            assert_eq!(
                layout.hit_with_scene(
                    (f64::from(b.x + b.w / 2.), f64::from(b.y + b.h / 2.)),
                    &scene
                ),
                Some(Hit::BatteryPeriod(period))
            );
        }
        let dialog = RadioDialogView {
            icon: RadioDialogIcon::Wifi,
            title: "Отключить Wi-Fi?".into(),
            message: "Текущее подключение будет прервано.".into(),
            field: None,
            code: None,
            confirm_label: Some("Отключить"),
            cancel_label: "Отмена",
            can_submit: true,remember:None,remember_focused:false,
        };
        scene.radio_dialog = Some(&dialog);
        assert!(layout.hit_with_scene((20., 152.), &scene).is_none());
        assert!(layout.hit_with_scene((18., 26.), &scene).is_none());
        let bounds = layout.control_bounds(&scene);
        assert_eq!(bounds.len(), 2);
        assert!(
            bounds
                .iter()
                .all(|(h, _)| matches!(h, Hit::RadioDialogCancel | Hit::RadioDialogSubmit))
        );
    }

    #[test]
    fn appearance_cards_match_golden_gate_proportions_and_remain_reachable() {
        let l = Layout::new(764, 590);
        let sys = SystemSnapshot::default();
        let s = scene(&sys, Page::Appearance);
        assert_eq!(l.cards[0].w, 74.);
        assert_eq!(l.cards[0].h, 50.);
        assert_eq!(l.cards[1].x - l.cards[0].x, 84.);
        assert_eq!(l.group.h, 86.);
        assert!((l.cards[0].x - 492.).abs() < 1.);
        assert!((l.cards[0].y - 78.).abs() < 0.01);
        for (i, b) in l.cards.iter().enumerate() {
            assert_eq!(
                l.hit_with_scene(((b.x + b.w / 2.) as f64, (b.y + b.h / 2.) as f64), &s),
                Some(Hit::Card(Theme::ALL[i]))
            );
        }
    }
    #[test]
    fn wide_golden_gate_navigation_geometry_and_hit_regions() {
        let l = Layout::new(764, 590);
        let rows = l.page_bounds("", 0.);
        for ((_, r), y) in rows[..6].iter().zip([152., 184., 228., 260., 304., 336.]) {
            assert_eq!(r.y, y);
            assert_eq!(r.h, 32.);
        }
        assert_eq!(l.search_bounds().y, 60.);
        assert!((l.header.x - 241.).abs() < 0.1);
        let [back, forward] = l.history_bounds();
        assert_eq!(back.w + forward.w + 2., 74.);
        assert_eq!(back.h + 2., 37.);
        assert_eq!(back.x + back.w, forward.x);
        assert!(back.y > l.header.y && back.y + back.h < l.header.y + l.header.h);
        let snapshot = SystemSnapshot::default();
        let mut s = scene(&snapshot, Page::Sound);
        s.can_back = true;
        s.can_forward = true;
        assert_eq!(
            l.hit_with_scene(
                (f64::from(back.x + back.w - 2.), f64::from(back.y + 2.)),
                &s
            ),
            Some(Hit::Back)
        );
        assert_eq!(
            l.hit_with_scene(
                (
                    f64::from(forward.x + forward.w - 2.),
                    f64::from(forward.y + 2.)
                ),
                &s
            ),
            Some(Hit::Forward)
        );
    }
    #[test]
    fn compact_reachable_and_no_hidden_hits() {
        let l = Layout::new(380, 300);
        let scroll = l.sidebar_scroll_limit("");
        let first = l.page_bounds("", 0.);
        assert_eq!(first.len(), 6);
        assert!(first.iter().all(|(_, r)| r.h == 24.));
        assert_eq!(scroll, 52.);
        let rows = l.page_bounds("", scroll);
        assert!(rows.iter().all(|(_, r)| r.h == 24.));
        assert!(rows.iter().any(|(p, _)| *p == Page::Notifications));
        for (_, r) in rows {
            assert!(r.y >= l.nav.y && r.y + r.h <= l.nav.y + l.nav.h);
        }
        assert!(
            l.page_bounds("громкость", 0.)
                .iter()
                .all(|(p, _)| *p == Page::Sound)
        );
        assert!(l.page_bounds("абсолютно нет", 0.).is_empty());
    }
    #[test]
    fn compact_selected_category_is_fully_visible_at_500_and_resting_wheel_snaps() {
        for (w, h) in [(380, 300), (480, 410), (500, 419)] {
            let l = Layout::new(w, h);
            for page in Page::ALL {
                let scroll = l.reveal_page_scroll("", page, 13.);
                let rows = l.page_bounds("", scroll);
                assert!(rows.iter().all(|(_, r)| (r.h - 24.).abs() < 0.01));
                assert!(
                    rows.iter()
                        .any(|(p, r)| *p == page && (r.h - 24.).abs() < 0.01)
                );
            }
            let scroll = l.reveal_page_scroll("", Page::InputSources, 0.);
            assert!(
                l.page_bounds("", scroll)
                    .iter()
                    .any(|(p, _)| *p == Page::Keyboard)
            );
            assert_eq!(l.clamp_sidebar_scroll("", 11.), 0.);
            assert_eq!(l.clamp_sidebar_scroll("", 16.), 26.);
            assert_eq!(l.clamp_sidebar_scroll("громкость", 200.), 0.);
        }
    }

    #[test]
    fn keyboard_cycles() {
        assert_eq!(Theme::Auto.step(1), Theme::Light);
        assert_eq!(Theme::Light.step(-1), Theme::Auto);
    }
    #[test]
    fn search_matches_russian_synonyms() {
        assert!(Page::Wifi.matches("беспроводная сеть"));
        assert!(Page::Appearance.matches("ТЁМНАЯ"));
        assert!(Page::Battery.matches("заряд батарея"));
        assert!(!Page::Sound.matches("вайфай"));
    }
}
