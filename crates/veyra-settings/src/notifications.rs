//! Native Settings pages derived from the macOS 27.2 Notifications screenshots.
//! Shared Veyra chrome and theme tokens stay unchanged outside the pane.
use veyra_ui::{
    Box2, ChromePalette, Icon, Ink, Painter,
    notification_prefs::{DesktopId, Policy, Preferences, Session, Source},
    rgb, theme_color,
};

pub const TITLE: &str = "Уведомления";
const LIST_Y: f32 = 304.;
const LIST_ROW: f32 = 53.;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Menu {
    Previews,
    Group,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Back,
    Source(usize),
    Allow,
    Desktop,
    Center,
    Temporary,
    Persistent,
    Badge,
    Sound,
    Menu(Menu),
    Choice(Menu, bool),
    CancelMenu,
}

#[derive(Default)]
pub struct Panel {
    pub app: Option<DesktopId>,
    pub menu: Option<Menu>,
    pub scroll: f32,
    pub sources: Vec<Source>,
    pub prefs: Preferences,
    pub session: Option<Session>,
    pub failed: bool,
}

impl Panel {
    pub fn refresh(&mut self) {
        let Some(session) = &self.session else { return };
        match (session.load_prefs(), session.load_sources()) {
            (Ok(prefs), Ok(mut sources)) => {
                sources.sort_by(|a, b| {
                    a.name
                        .to_lowercase()
                        .cmp(&b.name.to_lowercase())
                        .then(a.id.cmp(&b.id))
                });
                self.prefs = prefs;
                self.sources = sources;
                self.failed = false;
                if self.app.is_some() && self.source().is_none() {
                    self.back();
                }
            }
            _ => self.failed = true,
        }
    }

    pub fn source(&self) -> Option<&Source> {
        self.sources
            .iter()
            .find(|source| Some(&source.id) == self.app.as_ref())
    }

    pub fn back(&mut self) {
        self.app = None;
        self.menu = None;
        self.scroll = 0.;
    }

    pub fn scroll(&mut self, amount: f32, height: u32) {
        if self.menu.is_some() {
            return;
        }
        let end = if self.app.is_some() {
            458.
        } else {
            LIST_Y + LIST_ROW * self.sources.len().max(1) as f32 + 15.
        };
        self.scroll = (self.scroll + amount).clamp(0., (end - height as f32).max(0.));
    }

    pub fn activate(&mut self, action: Action) -> Option<(&'static str, bool)> {
        match action {
            Action::Back => {
                self.back();
                self.refresh();
                return None;
            }
            Action::Source(i) => {
                let id = self.sources.get(i)?.id.clone();
                self.refresh();
                if self.sources.iter().any(|source| source.id == id) && !self.failed {
                    self.app = Some(id);
                    self.scroll = 0.;
                }
                return None;
            }
            Action::Menu(menu) => {
                self.menu = if self.menu == Some(menu) {
                    None
                } else {
                    Some(menu)
                };
                return None;
            }
            Action::CancelMenu => {
                self.menu = None;
                return None;
            }
            _ => {}
        }
        self.menu = None;
        if self.failed {
            return None;
        }
        let session = self.session.as_ref()?;
        if let Action::Choice(Menu::Previews, show) = action {
            match session.set_show_previews(show) {
                Ok(prefs) => {
                    self.prefs = prefs;
                    return Some(("previews", show));
                }
                Err(_) => {
                    self.failed = true;
                    return None;
                }
            }
        }
        let source = self.source()?;
        let before = self.prefs.policy(&source.id);
        let mut after = before;
        if !after.allow && action != Action::Allow {
            return None;
        }
        let result = match action {
            Action::Allow => {
                after.allow = !after.allow;
                ("allow", after.allow)
            }
            Action::Desktop => {
                after.desktop = !after.desktop;
                ("desktop", after.desktop)
            }
            Action::Center => {
                after.notification_center = !after.notification_center;
                ("center", after.notification_center)
            }
            Action::Temporary if after.desktop => {
                after.persistent = false;
                ("temporary", true)
            }
            Action::Persistent if after.desktop => {
                after.persistent = true;
                ("persistent", true)
            }
            Action::Badge if source.badge_available => {
                after.badge = !after.badge;
                ("badge", after.badge)
            }
            Action::Sound => {
                after.sound = !after.sound;
                ("sound", after.sound)
            }
            Action::Choice(Menu::Group, group) if after.notification_center => {
                after.group_by_app = group;
                ("group", group)
            }
            _ => return None,
        };
        // Re-read the bounded, private store in set_policy and revalidate the selected ID.
        // The only writer is this native Settings process.
        if after != before {
            match session.set_policy(&source.id, after) {
                Ok(prefs) => self.prefs = prefs,
                Err(_) => {
                    self.failed = true;
                    return None;
                }
            }
        }
        Some(result)
    }
}

#[derive(Clone, Copy)]
pub struct Geometry {
    x: f32,
    width: f32,
    height: f32,
    offset: f32,
    header: f32,
}
impl Geometry {
    pub fn new(width: u32, height: u32, rail: f32, scroll: f32) -> Self {
        let margin = if rail < 1. { 15. } else { 20. };
        Self {
            x: rail + margin,
            width: width as f32 - rail - 2. * margin,
            height: height as f32,
            offset: scroll,
            header: if rail < 1. { 89. } else { 53. },
        }
    }
    /// V41 compact Settings has a real top navigation grid. Keep the
    /// existing row offsets and hit mapping below its actual page header.
    pub fn with_header(width: u32, height: u32, rail: f32, scroll: f32, header: f32) -> Self {
        let mut geometry = Self::new(width, height, rail, scroll);
        geometry.header = header;
        geometry
    }
    fn b(self, y: f32, h: f32) -> Box2 {
        Box2::at(self.x, y + self.header - 53. - self.offset, self.width, h)
    }
    fn content_box(self) -> Box2 {
        Box2::at(self.x, self.header, self.width, self.height - self.header)
    }
    pub fn back(self) -> Box2 {
        if self.header == 53. {
            Box2::at(self.x - 12., 12., 46., 28.)
        } else {
            Box2::at(self.x, 9., 28., 32.)
        }
    }
    fn destination(self, i: usize) -> Box2 {
        let group = self.b(126., 181.);
        Box2::at(
            group.x + group.w * (0.06 + i as f32 * 0.47),
            group.y + 12.,
            group.w * 0.41,
            123.,
        )
    }
    fn timing(self, persistent: bool) -> Box2 {
        let r = self.b(269., 38.);
        let w = if self.width < 365. { 82. } else { 95. };
        let x = r.x + r.w - 10. - w * if persistent { 1. } else { 2. };
        Box2::at(x, r.y, w, r.h)
    }
    fn dropdown(self, menu: Menu) -> Box2 {
        let r = self.b(if menu == Menu::Previews { 215. } else { 401. }, 37.);
        let width = 142.;
        let y = if r.y + r.h + 62. <= self.height - 6. {
            r.y + r.h - 1.
        } else {
            r.y - 61.
        };
        Box2::at(r.x + r.w - width - 8., y.max(self.header), width, 61.)
    }
    fn row(self, i: usize) -> Box2 {
        self.b(LIST_Y + LIST_ROW * i as f32, LIST_ROW)
    }

    pub fn hit(self, point: (f64, f64), panel: &Panel) -> Option<Action> {
        if panel.app.is_some() && self.header == 53. && self.back().contains(point) {
            return Some(Action::Back);
        }
        if panel.app.is_some()
            && self.header != 53.
            && Box2::at(self.x + self.width - 70., 8., 70., 34.).contains(point)
        {
            return Some(Action::Back);
        }
        if let Some(menu) = panel.menu {
            let popup = self.dropdown(menu);
            let choice =
                |index: f32| Box2::at(popup.x + 4., popup.y + 4. + index * 26., popup.w - 8., 26.);
            return Some(if choice(0.).contains(point) {
                Action::Choice(menu, true)
            } else if choice(1.).contains(point) {
                Action::Choice(menu, false)
            } else {
                Action::CancelMenu
            });
        }
        if !self.content_box().contains(point) || panel.failed || panel.session.is_none() {
            return None;
        }
        if let Some(source) = panel.source() {
            let policy = panel.prefs.policy(&source.id);
            if self.b(64., 52.).contains(point) {
                return Some(Action::Allow);
            }
            if !policy.allow {
                return None;
            }
            if self.destination(0).contains(point) {
                return Some(Action::Desktop);
            }
            if self.destination(1).contains(point) {
                return Some(Action::Center);
            }
            if policy.desktop && self.timing(false).contains(point) {
                return Some(Action::Temporary);
            }
            if policy.desktop && self.timing(true).contains(point) {
                return Some(Action::Persistent);
            }
            if source.badge_available && self.b(317., 37.).contains(point) {
                return Some(Action::Badge);
            }
            if self.b(354., 37.).contains(point) {
                return Some(Action::Sound);
            }
            if policy.notification_center && self.b(401., 37.).contains(point) {
                return Some(Action::Menu(Menu::Group));
            }
            None
        } else if self.b(215., 37.).contains(point) {
            Some(Action::Menu(Menu::Previews))
        } else {
            panel
                .sources
                .iter()
                .enumerate()
                .find(|(i, _)| self.row(*i).contains(point))
                .map(|(i, _)| Action::Source(i))
        }
    }
}

fn bell(p: &mut Painter, b: Box2, scale: u32) {
    crate::view::page_icon(p, crate::view::Page::Notifications, b, scale);
}

fn source_icon(p: &mut Painter, b: Box2, source: &Source, dark: bool, scale: u32) {
    use veyra_shell::App;
    // Reuse actual Veyra application artwork for exact known identities.
    // Source metadata does not carry external icon pixels; do not infer
    // third-party artwork from display names or claim it is a real icon.
    let known = match source.id.as_str() {
        "local.veyra.Notes" | "veyra-notes" => Some(App::Notes),
        "local.veyra.Files" | "veyra-files" => Some(App::Files),
        "local.veyra.Settings" | "veyra-settings" => Some(App::Settings),
        _ => None,
    };
    if let Some(app) = known {
        let _ = veyra_shell::paint_application_icon(
            p.pixmap_mut(),
            Some(app),
            None,
            b.x,
            b.y,
            b.w.min(b.h),
            scale,
            dark,
        );
    } else {
        p.fill(b, b.w * 5. / 26., theme_color(dark, 0x9a9b9e, 0x727277));
        p.icon(Icon::Windows, b.inset(b.w * 5. / 26.), [255, 255, 255, 255]);
    }
}

fn box_color(dark: bool) -> Ink {
    crate::view::pane_palette(dark).card
}
fn muted(dark: bool) -> Ink {
    theme_color(dark, 0x727273, 0xa3a3ab)
}
fn disabled(dark: bool) -> Ink {
    theme_color(dark, 0x929299, 0x777982)
}
fn rule(dark: bool) -> Ink {
    crate::view::pane_palette(dark).rule
}

fn draw_rule(p: &mut Painter, b: Box2, y: f32, dark: bool) {
    p.fill(Box2::at(b.x + 10., b.y + y, b.w - 20., 1.), 0., rule(dark));
}
fn clipped(p: &mut Painter, text: &str, x: f32, y: f32, max: f32, size: f32, color: Ink) {
    if p.measure(text, size, false) <= max {
        p.text(text, x, y, size, false, color);
    } else {
        let mut prefix: String = text.to_owned();
        while prefix.pop().is_some() {
            if p.measure(&prefix, size, false) + p.measure("…", size, false) <= max {
                p.text(&format!("{prefix}…"), x, y, size, false, color);
                break;
            }
        }
    }
}
fn switch(p: &mut Painter, b: Box2, on: bool, enabled: bool, dark: bool) {
    let bounds = veyra_ui::controls::switch_in_row(b, 10.);
    veyra_ui::controls::settings_switch(p, bounds, on, enabled, dark, box_color(dark));
}

fn check(p: &mut Painter, b: Box2, on: bool, enabled: bool, dark: bool) {
    veyra_ui::controls::settings_checkbox(p, b, on, enabled, dark, box_color(dark));
}
fn radio(p: &mut Painter, b: Box2, text: &str, selected: bool, enabled: bool, dark: bool) {
    let y = b.y + b.h / 2.;
    let c = if enabled {
        ChromePalette::new(dark).ink
    } else {
        disabled(dark)
    };
    let accent = if selected && enabled {
        rgb(0x2a73ed)
    } else {
        theme_color(dark, 0xe1e0e3, 0x50515a)
    };
    p.fill(Box2::at(b.x + 1., y - 7., 14., 14.), 7., accent);
    if selected {
        p.fill(
            Box2::at(b.x + 5.5, y - 2.5, 5., 5.),
            2.5,
            if enabled {
                rgb(0xffffff)
            } else {
                disabled(dark)
            },
        );
    }
    p.text(
        text,
        b.x + 19.,
        y + 4.5,
        if b.w < 90. { 10.8 } else { 12. },
        false,
        c,
    );
}
fn chooser(p: &mut Painter, b: Box2, title: &str, value: &str, enabled: bool, dark: bool) {
    let c = if enabled {
        ChromePalette::new(dark).ink
    } else {
        disabled(dark)
    };
    let cy = b.y + b.h / 2.;
    let x = b.x + b.w - 24.;
    p.text(title, b.x + 10., cy + 4.5, 13., false, c);
    let w = p.measure(value, 12., false);
    p.text(value, x - w - 9., cy + 4., 12., false, c);
    p.fill(
        Box2::at(x - 1., cy - 9., 19., 19.),
        9.5,
        theme_color(dark, 0xe5e4e6, 0x45464e),
    );
    let rgba = [c[0], c[1], c[2], 255];
    p.icon(Icon::ChevronUp, Box2::at(x + 3.5, cy - 6., 10., 7.), rgba);
    p.icon(Icon::ChevronDown, Box2::at(x + 3.5, cy, 10., 7.), rgba);
}
fn miniature(p: &mut Painter, r: Box2, center: bool, dark: bool, enabled: bool) {
    let w = 88_f32.min(r.w - 12.);
    let b = Box2::at(r.x + (r.w - w) * 0.5, r.y + 8., w, 58.);
    let c = |a, b| theme_color(dark, a, b);
    // Thin strips sample the reference blue-to-violet scene without loading a wallpaper.
    p.fill(b, 3., c(0x886da7, 0x584667));
    let stops = [(113., 165., 203.), (124., 132., 183.), (134., 112., 166.)];
    for i in 0..52 {
        let u = i as f32 / 51. * 2.;
        let j = (u.floor() as usize).min(1);
        let f = u - j as f32;
        let (a, z) = (stops[j], stops[j + 1]);
        let d = if dark { 0.79 } else { 1. };
        let blend = |x: f32, y: f32| ((x + (y - x) * f) * d) as u8;
        p.fill(
            Box2::at(b.x + 1., b.y + 1. + i as f32, b.w - 2., 1.),
            0.,
            [blend(a.0, z.0), blend(a.1, z.1), blend(a.2, z.2)],
        );
    }
    for i in 0..6 {
        p.fill(
            Box2::at(b.x + 4. + i as f32 * 3., b.y + 3., 2., 1.),
            0.,
            rgb(0xc3d8ef),
        );
    }
    p.fill(
        Box2::at(b.x + b.w / 2. - 17., b.y + b.h - 6., 34., 4.5),
        2.,
        rgb(0xbfa8d3),
    );
    for i in 0..if center { 7 } else { 1 } {
        let h = if center { 5. } else { 6. };
        p.fill(
            Box2::at(b.x + b.w - 25., b.y + 5. + i as f32 * 6.1, 23., h),
            1.5,
            rgb(0xe6e8ee),
        );
    }
    let text = if center {
        "Центр уведомлений"
    } else {
        "Рабочий стол"
    };
    let size = if r.w < 150. { 11. } else { 12. };
    p.center(
        text,
        r.x + r.w / 2.,
        r.y + 87.,
        size,
        false,
        if enabled {
            ChromePalette::new(dark).ink
        } else {
            disabled(dark)
        },
    );
}

fn bounded_text(p: &mut Painter, b: Box2, text: &str, y: f32, size: f32, color: Ink) {
    clipped(p, text, b.x + 10., b.y + y, b.w - 20., size, color);
}

pub fn draw(
    p: &mut Painter,
    g: Geometry,
    panel: &Panel,
    hover: Option<Action>,
    dark: bool,
    scale: u32,
) {
    let palette = ChromePalette::new(dark);
    let surface = box_color(dark);
    let enabled = panel.session.is_some() && !panel.failed;
    let visible = |b: Box2| b.y + b.h > g.header && b.y < g.height;
    let color = muted(dark);
    if let Some(app) = panel.source() {
        let pol = panel.prefs.policy(&app.id);
        let active = enabled && pol.allow;
        let allow = g.b(64., 52.);
        if visible(allow) {
            p.fill(allow, 12., surface);
            source_icon(
                p,
                Box2::at(allow.x + 10., allow.y + 13., 26., 26.),
                app,
                dark,
                scale,
            );
            p.text(
                "Разрешить уведомления",
                allow.x + 47.,
                allow.y + 23.,
                13.,
                false,
                palette.ink,
            );
            clipped(
                p,
                &app.name,
                allow.x + 47.,
                allow.y + 39.,
                allow.w - 113.,
                11.5,
                color,
            );
            switch(p, allow, pol.allow, enabled, dark);
        }
        let dest = g.b(126., 181.);
        if visible(dest) {
            p.fill(dest, 12., surface);
            for (i, on) in [pol.desktop, pol.notification_center]
                .into_iter()
                .enumerate()
            {
                let r = g.destination(i);
                miniature(p, r, i == 1, dark, active);
                check(
                    p,
                    Box2::at(r.x + r.w / 2. - 8., r.y + 97., 16., 16.),
                    on,
                    active,
                    dark,
                );
            }
            draw_rule(p, dest, 143., dark);
            p.text(
                "Стиль уведомлений",
                dest.x + 10.,
                dest.y + 166.,
                if g.width < 365. { 11. } else { 13. },
                false,
                palette.ink,
            );
            radio(
                p,
                g.timing(false),
                "Временные",
                !pol.persistent,
                active && pol.desktop,
                dark,
            );
            radio(
                p,
                g.timing(true),
                "Постоянные",
                pol.persistent,
                active && pol.desktop,
                dark,
            );
        }
        let rows = g.b(317., 74.);
        if visible(rows) {
            p.fill(rows, 12., surface);
            p.text(
                "Наклейка на значке приложения",
                rows.x + 10.,
                rows.y + 22.,
                12.5,
                false,
                if app.badge_available {
                    palette.ink
                } else {
                    disabled(dark)
                },
            );
            if app.badge_available {
                switch(p, g.b(317., 37.), pol.badge, active, dark);
            } else {
                let label = "Нет в Dock";
                let w = p.measure(label, 11., false);
                p.text(
                    label,
                    rows.x + rows.w - 10. - w,
                    rows.y + 22.,
                    11.,
                    false,
                    color,
                );
            }
            draw_rule(p, rows, 37., dark);
            p.text(
                "Звук уведомления",
                rows.x + 10.,
                rows.y + 59.,
                13.,
                false,
                palette.ink,
            );
            switch(p, g.b(354., 37.), pol.sound, active, dark);
        }
        let group = g.b(401., 37.);
        if visible(group) {
            p.fill(group, 12., surface);
            chooser(
                p,
                group,
                "Группировка",
                if pol.group_by_app {
                    "По приложению"
                } else {
                    "Выкл."
                },
                active && pol.notification_center,
                dark,
            );
        }
    } else {
        let intro = g.b(64., 65.);
        if visible(intro) {
            p.fill(intro, 12., surface);
            bell(p, Box2::at(intro.x + 10., intro.y + 12., 26., 26.), scale);
            p.text(TITLE, intro.x + 47., intro.y + 23., 13., false, palette.ink);
            clipped(
                p,
                "Настройте, как появляются уведомления,",
                intro.x + 47.,
                intro.y + 39.,
                intro.w - 57.,
                11.5,
                color,
            );
            clipped(
                p,
                "звучат ли они и какие приложения их отправляют.",
                intro.x + 47.,
                intro.y + 53.,
                intro.w - 57.,
                11.5,
                color,
            );
        }
        let info = g.b(161., 54.);
        if visible(info) {
            p.text(
                "Центр уведомлений",
                info.x + 10.,
                info.y + 12.,
                13.,
                true,
                palette.ink,
            );
            bounded_text(
                p,
                info,
                "Центр уведомлений появляется справа вверху.",
                28.,
                11.5,
                color,
            );
            bounded_text(
                p,
                info,
                "Чтобы открыть или скрыть его, нажмите на часы в меню.",
                42.,
                11.5,
                color,
            );
        }
        let previews = g.b(215., 37.);
        if visible(previews) {
            p.fill(previews, 12., surface);
            chooser(
                p,
                previews,
                "Показ миниатюр",
                if panel.prefs.show_previews {
                    "Всегда"
                } else {
                    "Никогда"
                },
                enabled,
                dark,
            );
        }
        let heading = g.b(275., 29.);
        if visible(heading) {
            p.text(
                "Уведомления приложений",
                heading.x + 10.,
                heading.y + 16.,
                13.,
                true,
                palette.ink,
            );
        }
        let count = panel.sources.len();
        let list = g.b(LIST_Y, (count.max(1) as f32) * LIST_ROW);
        if visible(list) {
            p.fill(list, 12., surface);
            if count == 0 {
                let label = if panel.failed {
                    "Не удалось прочитать настройки сеанса."
                } else if panel.session.is_none() {
                    "Служба уведомлений недоступна в этом сеансе."
                } else {
                    "Пока нет подтверждённых приложений."
                };
                bounded_text(p, list, label, 23., 12.5, palette.ink);
                if enabled {
                    bounded_text(
                        p,
                        list,
                        "Они появятся, когда пришлют первое уведомление.",
                        40.,
                        11.,
                        color,
                    );
                }
            }
            for (i, app) in panel.sources.iter().enumerate() {
                let r = g.row(i);
                if !visible(r) {
                    continue;
                }
                if hover == Some(Action::Source(i)) && enabled {
                    p.fill(r.inset(3.), 8., theme_color(dark, 0xe9ecf4, 0x363842));
                }
                source_icon(
                    p,
                    Box2::at(r.x + 10., r.y + 12., 26., 26.),
                    app,
                    dark,
                    scale,
                );
                clipped(
                    p,
                    &app.name,
                    r.x + 47.,
                    r.y + 23.,
                    r.w - 75.,
                    13.,
                    palette.ink,
                );
                p.text(
                    if panel.prefs.policy(&app.id).allow {
                        "Вкл."
                    } else {
                        "Выкл."
                    },
                    r.x + 47.,
                    r.y + 39.,
                    11.5,
                    false,
                    color,
                );
                p.icon(
                    Icon::ChevronRight,
                    Box2::at(r.x + r.w - 20., r.y + r.h / 2. - 6., 12., 12.),
                    [color[0], color[1], color[2], 255],
                );
                if i + 1 < count {
                    draw_rule(p, r, r.h - 1., dark);
                }
            }
        }
    }
    if panel.failed && (panel.app.is_some() || !panel.sources.is_empty()) {
        let b = g.b(if panel.app.is_some() { 437. } else { 252. }, 22.);
        if visible(b) {
            bounded_text(
                p,
                b,
                "Настройки недоступны. Откройте раздел заново.",
                17.,
                11.,
                theme_color(dark, 0xb34a45, 0xffa4a0),
            );
        }
    }
    if let Some(menu) = panel.menu {
        let b = g.dropdown(menu);
        p.fill(Box2::at(b.x - 1., b.y, b.w + 2., b.h + 2.), 9., rule(dark));
        p.fill(b, 8., theme_color(dark, 0xf9f9fb, 0x35363d));
        let (options, selected) = match menu {
            Menu::Previews => (["Всегда", "Никогда"], panel.prefs.show_previews),
            Menu::Group => (
                ["По приложению", "Выкл."],
                panel
                    .source()
                    .map_or_else(Policy::default, |s| panel.prefs.policy(&s.id))
                    .group_by_app,
            ),
        };
        for (i, label) in options.into_iter().enumerate() {
            let r = Box2::at(b.x + 4., b.y + 4. + 26. * i as f32, b.w - 8., 26.);
            let highlighted = hover == Some(Action::Choice(menu, i == 0));
            if highlighted {
                p.fill(r, 5., rgb(0x2a73ed));
            }
            let ink = if highlighted {
                rgb(0xffffff)
            } else {
                palette.ink
            };
            if selected == (i == 0) {
                p.text("✓", r.x + 5., r.y + 17., 12., true, ink);
            }
            p.text(label, r.x + 24., r.y + 17., 12., false, ink);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_require_session_and_exact_source_capability() -> std::io::Result<()> {
        use std::os::unix::fs::DirBuilderExt;
        let dir = std::env::temp_dir().join(format!(
            "veyra-settings-test-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let mut panel = Panel::default();
        let g = Geometry::new(764, 590, 241., 0.);
        assert_eq!(g.hit((700., 233.), &panel), None);
        panel.session = Some(Session::new(&dir)?);
        panel
            .session
            .as_ref()
            .unwrap()
            .remember("org.example.App", "Example", false)?;
        panel.refresh();
        assert_eq!(
            g.hit((700., 233.), &panel),
            Some(Action::Menu(Menu::Previews))
        );
        assert_eq!(g.hit((700., 330.), &panel), Some(Action::Source(0)));
        panel.activate(Action::Source(0));
        assert_eq!(g.hit((700., 335.), &panel), None);
        assert_eq!(g.hit((700., 372.), &panel), Some(Action::Sound));
        assert_eq!(panel.activate(Action::Sound), Some(("sound", true)));
        panel.activate(Action::Allow);
        assert_eq!(g.hit((700., 372.), &panel), None);
        assert!(panel.prefs.for_app(Some("org.example.App")).sound);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
