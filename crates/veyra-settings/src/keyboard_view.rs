//! Native Keyboard > Text Input > Input Sources. A single layout drives
//! painting, hit testing and keyboard focus. Only supported XKB controls.
use crate::view::{Page, fitted_text};
use veyra_ui::{
    Box2, ChromePalette, Painter, TextWeight,
    input_sources::{MAX_SOURCES, Preferences, Source},
    rgb,
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Edit,
    Select(Source),
    OpenAdd,
    Choose(Source),
    Add(Source),
    CancelAdd,
    Remove(Source),
    Up(Source),
    Down(Source),
    Indicator,
    AltShift,
}
impl Action {
    pub fn name(self) -> String {
        match self {
            Self::Edit => "edit".into(),
            Self::OpenAdd => "add-menu".into(),
            Self::CancelAdd => "cancel-add".into(),
            Self::Indicator => "indicator".into(),
            Self::AltShift => "alt-shift".into(),
            Self::Select(s) => format!("select-{}", s.id()),
            Self::Choose(s) => format!("choose-{}", s.id()),
            Self::Add(s) => format!("add-{}", s.id()),
            Self::Remove(s) => format!("remove-{}", s.id()),
            Self::Up(s) => format!("up-{}", s.id()),
            Self::Down(s) => format!("down-{}", s.id()),
        }
    }
    pub fn mutation(self) -> bool {
        matches!(
            self,
            Self::Add(_)
                | Self::Remove(_)
                | Self::Up(_)
                | Self::Down(_)
                | Self::Indicator
                | Self::AltShift
        )
    }
    pub fn apply(self, prefs: &mut Preferences) -> bool {
        let before = prefs.clone();
        match self {
            Self::Add(s) if prefs.sources.len() < MAX_SOURCES && !prefs.sources.contains(&s) => {
                prefs.sources.push(s)
            }
            Self::Remove(s) if prefs.sources.len() > 1 => prefs.sources.retain(|v| *v != s),
            Self::Up(s) => {
                if let Some(i) = prefs
                    .sources
                    .iter()
                    .position(|v| *v == s)
                    .filter(|i| *i > 0)
                {
                    prefs.sources.swap(i, i - 1);
                }
            }
            Self::Down(s) => {
                if let Some(i) = prefs
                    .sources
                    .iter()
                    .position(|v| *v == s)
                    .filter(|i| i + 1 < prefs.sources.len())
                {
                    prefs.sources.swap(i, i + 1);
                }
            }
            Self::Indicator => prefs.show_indicator = !prefs.show_indicator,
            Self::AltShift => prefs.alt_shift = !prefs.alt_shift,
            _ => (),
        }
        if !prefs.valid() {
            *prefs = before;
            false
        } else {
            *prefs != before
        }
    }
}
#[derive(Clone, Debug)]
pub struct Panel {
    pub prefs: Preferences,
    pub available: bool,
    pub failed: bool,
    pub selected: Option<Source>,
    pub adding: bool,
    pub candidate: Option<Source>,
    pub focus: Option<Action>,
}
impl Default for Panel {
    fn default() -> Self {
        let prefs = Preferences::default();
        let selected = prefs.sources.first().copied();
        Self {
            prefs,
            selected,
            available: false,
            failed: false,
            adding: false,
            candidate: None,
            focus: None,
        }
    }
}
impl Panel {
    pub fn reconcile(&mut self) {
        if self
            .selected
            .is_none_or(|s| !self.prefs.sources.contains(&s))
        {
            self.selected = self.prefs.sources.first().copied();
        }
        if self
            .candidate
            .is_none_or(|s| self.prefs.sources.contains(&s))
        {
            let candidate = self.available_sources().next();
            self.candidate = candidate;
        }
        if self.prefs.sources.len() >= MAX_SOURCES {
            self.adding = false;
        }
    }
    pub fn available_sources(&self) -> impl Iterator<Item = Source> + '_ {
        Source::ALL
            .into_iter()
            .filter(|s| !self.prefs.sources.contains(s))
    }
    pub fn local(&mut self, action: Action) {
        match action {
            Action::Select(s) => {
                self.selected = Some(s);
                self.adding = false;
            }
            Action::OpenAdd => {
                self.adding = true;
                let candidate = self.available_sources().next();
                self.candidate = candidate;
            }
            Action::Choose(s) => self.candidate = Some(s),
            Action::CancelAdd => {
                self.adding = false;
                self.candidate = None;
            }
            _ => (),
        };
        self.focus = Some(action);
    }
}
#[derive(Clone, Copy)]
struct Geometry {
    list: Box2,
    detail: Box2,
    content_height: f32,
}
const ROW: f32 = 40.;
const TOOL: f32 = 38.;
fn geo(width: f32, p: &Panel) -> Geometry {
    let list_rows = if p.adding {
        p.available_sources().count()
    } else {
        p.prefs.sources.len()
    };
    let list_h = 34. + ROW * list_rows as f32 + TOOL;
    let wide = width >= 430.;
    let list_w = if wide {
        (width * 0.42).clamp(174., 220.)
    } else {
        width
    };
    let detail = if wide {
        Box2::at(list_w + 12., 24., width - list_w - 12., 216.)
    } else {
        Box2::at(0., 24. + list_h + 15., width, 216.)
    };
    let list = Box2::at(0., 24., list_w, list_h);
    Geometry {
        list,
        detail,
        content_height: (list.y + list.h).max(detail.y + detail.h) + 54.,
    }
}
fn row(g: Geometry, i: usize) -> Box2 {
    Box2::at(
        g.list.x + 7.,
        g.list.y + 34. + i as f32 * ROW,
        g.list.w - 14.,
        ROW,
    )
}
fn toolbar(g: Geometry) -> [Box2; 4] {
    let y = g.list.y + g.list.h - TOOL + 4.;
    let x = g.list.x + 8.;
    let w = (g.list.w - 16. - 3. * 5.) / 4.;
    std::array::from_fn(|i| Box2::at(x + i as f32 * (w + 5.), y, w, 29.))
}
fn add_toolbar(g: Geometry) -> [Box2; 2] {
    let y = g.list.y + g.list.h - TOOL + 4.;
    let w = (g.list.w - 21.) * 0.5;
    [
        Box2::at(g.list.x + 8., y, w, 29.),
        Box2::at(g.list.x + 13. + w, y, w, 29.),
    ]
}
pub fn height(page: Page, width: f32, p: &Panel) -> f32 {
    if page == Page::Keyboard {
        246.
    } else {
        geo(width, p).content_height
    }
}
pub fn bounds(page: Page, width: f32, p: &Panel) -> Vec<(Action, Box2)> {
    let mut a = Vec::new();
    if !p.available {
        return a;
    }
    if page == Page::Keyboard {
        a.push((Action::Edit, Box2::at(0., 24., width, 50.)));
        return a;
    }
    let g = geo(width, p);
    if p.adding {
        for (i, s) in p.available_sources().enumerate() {
            a.push((Action::Choose(s), row(g, i)));
        }
        let b = add_toolbar(g);
        a.push((Action::CancelAdd, b[0]));
        if let Some(s) = p.candidate.filter(|s| !p.prefs.sources.contains(s)) {
            a.push((Action::Add(s), b[1]));
        }
    } else {
        for (i, s) in p.prefs.sources.iter().copied().enumerate() {
            a.push((Action::Select(s), row(g, i)));
        }
        let b = toolbar(g);
        if p.prefs.sources.len() < MAX_SOURCES {
            a.push((Action::OpenAdd, b[0]));
        }
        if let Some(s) = p.selected {
            if p.prefs.sources.len() > 1 {
                a.push((Action::Remove(s), b[1]));
            }
            if let Some(i) = p.prefs.sources.iter().position(|v| *v == s) {
                if i > 0 {
                    a.push((Action::Up(s), b[2]));
                }
                if i + 1 < p.prefs.sources.len() {
                    a.push((Action::Down(s), b[3]));
                }
            }
        }
    }
    a.push((
        Action::Indicator,
        Box2::at(g.detail.x, g.detail.y + 0., g.detail.w, 47.),
    ));
    a.push((
        Action::AltShift,
        Box2::at(g.detail.x, g.detail.y + 47., g.detail.w, 47.),
    ));
    a
}
pub fn hit(page: Page, width: f32, p: &Panel, point: (f64, f64)) -> Option<Action> {
    bounds(page, width, p)
        .into_iter()
        .find(|(_, b)| b.contains(point))
        .map(|(a, _)| a)
}
fn shifted(b: Box2, scroll: f32) -> Box2 {
    Box2::at(b.x, b.y - scroll, b.w, b.h)
}
fn text(p: &mut Painter<'_>, s: &str, b: Box2, size: f32, weight: TextWeight, c: veyra_ui::Ink) {
    let s = fitted_text(p, s, size, weight, b.w.max(0.));
    p.text_weight(&s, b.x, b.y, size, weight, c);
}
fn button(
    p: &mut Painter<'_>,
    b: Box2,
    label: &str,
    enabled: bool,
    primary: bool,
    focused: bool,
    pal: ChromePalette,
) {
    if focused && enabled {
        p.fill(b, 7., pal.accent);
        p.fill(b.inset(1.), 6., pal.card);
    }
    let q = if focused && enabled { b.inset(2.) } else { b };
    p.fill(
        q,
        5.,
        if primary && enabled {
            pal.accent
        } else {
            pal.rule
        },
    );
    let ink = if primary && enabled {
        rgb(0xffffff)
    } else if enabled {
        pal.ink
    } else {
        pal.muted
    };
    let content = fitted_text(p, label, 13., TextWeight::Medium, (b.w - 6.).max(0.));
    p.center(
        &content,
        b.x + b.w / 2.,
        b.y + b.h * 0.5 + 4.5,
        13.,
        false,
        ink,
    )
}
fn source_row(
    p: &mut Painter<'_>,
    r: Box2,
    source: Source,
    selected: bool,
    focused: bool,
    pal: ChromePalette,
) {
    if selected {
        p.fill(r.inset(2.), 6., pal.accent)
    } else if focused {
        p.fill(r.inset(2.), 6., pal.selection)
    }
    let badge = Box2::at(r.x + 7., r.y + 8., 32., 24.);
    p.fill(badge, 5., if selected { rgb(0xe9f0ff) } else { pal.rule });
    p.center(
        source.short_label(),
        badge.x + 16.,
        badge.y + 16.,
        10.,
        true,
        if selected { rgb(0x1358af) } else { pal.ink },
    );
    text(
        p,
        source.label(),
        Box2::at(r.x + 46., r.y + 25., (r.w - 50.).max(1.), 16.),
        13.,
        TextWeight::Regular,
        if selected { rgb(0xffffff) } else { pal.ink },
    );
}
pub fn draw(
    p: &mut Painter<'_>,
    page: Page,
    width: f32,
    panel: &Panel,
    hover: Option<Action>,
    scroll: f32,
    dark: bool,
) {
    let pal = ChromePalette::new(dark);
    let available = panel.available;
    let emphasis = |a| panel.focus == Some(a) || hover == Some(a);
    if page == Page::Keyboard {
        p.text("Ввод текста", 10., 15. - scroll, 13., true, pal.ink);
        let r = shifted(Box2::at(0., 24., width, 50.), scroll);
        p.fill(r, 11., pal.card);
        text(
            p,
            "Источники ввода",
            Box2::at(12., r.y + 29., (width - 154.).max(80.), 20.),
            13.,
            TextWeight::Regular,
            pal.ink,
        );
        let summary = panel
            .prefs
            .sources
            .iter()
            .map(|s| s.short_label())
            .collect::<Vec<_>>()
            .join(" · ");
        let button_width = 84.;
        let right = width - 12.;
        let advance = p.measure(&summary, 12., false);
        if width > 330. {
            text(
                p,
                &summary,
                Box2::at(
                    (right - button_width - 9. - advance).max(136.),
                    r.y + 29.,
                    (right - button_width - 9. - 136.).max(1.),
                    20.,
                ),
                12.,
                TextWeight::Regular,
                pal.muted,
            );
        }
        button(
            p,
            Box2::at(right - button_width, r.y + 10., button_width, 30.),
            "Изменить…",
            available,
            false,
            emphasis(Action::Edit),
            pal,
        );
        p.text("Сочетания клавиш", 10., 103. - scroll, 13., true, pal.ink);
        p.fill(Box2::at(0., 112. - scroll, width, 86.), 11., pal.card);
        for (i, (label, keys)) in [
            ("Предыдущий источник", "Ctrl+Space"),
            ("Следующий источник", "Ctrl+Alt+Space"),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 112. + i as f32 * 43. - scroll;
            if i == 1 {
                p.fill(Box2::at(12., y, width - 24., 1.), 0., pal.rule);
            }
            text(
                p,
                label,
                Box2::at(12., y + 26., (width - 145.).max(50.), 18.),
                13.,
                TextWeight::Regular,
                pal.ink,
            );
            let tw = p.measure(keys, 12., false);
            p.text(
                keys,
                (width - 12. - tw).max(12.),
                y + 26.,
                12.,
                false,
                pal.muted,
            );
        }
        let status = if panel.failed {
            "Не удалось загрузить или сохранить настройки ввода."
        } else if !available {
            "Хранилище источников ввода недоступно."
        } else {
            "Языки ввода применяются только внутри Veyra."
        };
        text(
            p,
            status,
            Box2::at(10., 221. - scroll, width - 20., 14.),
            11.,
            TextWeight::Regular,
            pal.muted,
        );
        return;
    }
    let g = geo(width, panel);
    p.text(
        if panel.adding {
            "Добавление источника"
        } else {
            "Установленные источники"
        },
        8.,
        15. - scroll,
        13.,
        true,
        pal.ink,
    );
    p.fill(shifted(g.list, scroll), 10., pal.card);
    text(
        p,
        &format!("{} из {} • XKB", panel.prefs.sources.len(), MAX_SOURCES),
        Box2::at(g.list.x + 12., g.list.y + 23. - scroll, g.list.w - 24., 16.),
        11.,
        TextWeight::Regular,
        pal.muted,
    );
    if panel.adding {
        for (i, source) in panel.available_sources().enumerate() {
            source_row(
                p,
                shifted(row(g, i), scroll),
                source,
                panel.candidate == Some(source),
                emphasis(Action::Choose(source)),
                pal,
            );
        }
        let b = add_toolbar(g);
        button(
            p,
            shifted(b[0], scroll),
            "Отмена",
            available,
            false,
            emphasis(Action::CancelAdd),
            pal,
        );
        button(
            p,
            shifted(b[1], scroll),
            "Добавить",
            available && panel.candidate.is_some(),
            true,
            panel.candidate.is_some_and(|s| emphasis(Action::Add(s))),
            pal,
        );
    } else {
        for (i, source) in panel.prefs.sources.iter().copied().enumerate() {
            source_row(
                p,
                shifted(row(g, i), scroll),
                source,
                panel.selected == Some(source),
                emphasis(Action::Select(source)),
                pal,
            );
        }
        let b = toolbar(g);
        let has = bounds(page, width, panel);
        let enabled = |a| has.iter().any(|(x, _)| *x == a);
        let controls = [
            (Some(Action::OpenAdd), "+"),
            (panel.selected.map(Action::Remove), "−"),
            (panel.selected.map(Action::Up), "↑"),
            (panel.selected.map(Action::Down), "↓"),
        ];
        for (i, (a, label)) in controls.into_iter().enumerate() {
            button(
                p,
                shifted(b[i], scroll),
                label,
                a.is_some_and(enabled),
                false,
                a.is_some_and(emphasis),
                pal,
            );
        }
    }
    let d = shifted(g.detail, scroll);
    p.fill(d, 10., pal.card);
    for (i, (a, label, on)) in [
        (
            Action::Indicator,
            "Меню ввода в строке меню",
            panel.prefs.show_indicator,
        ),
        (
            Action::AltShift,
            "Переключать по Alt+Shift",
            panel.prefs.alt_shift,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let y = d.y + i as f32 * 47.;
        if i == 1 {
            p.fill(Box2::at(d.x + 12., y, d.w - 24., 1.), 0., pal.rule);
        }
        if emphasis(a) {
            p.fill(Box2::at(d.x + 3., y + 2., d.w - 6., 43.), 7., pal.selection);
        }
        text(
            p,
            label,
            Box2::at(d.x + 12., y + 29., (d.w - 64.).max(20.), 16.),
            12.,
            TextWeight::Regular,
            pal.ink,
        );
        veyra_ui::controls::settings_switch(
            p,
            Box2::at(d.x + d.w - 47., y + 14., 36., 20.),
            on,
            available,
            dark,
            if emphasis(a) { pal.selection } else { pal.card },
        );
    }
    p.fill(Box2::at(d.x + 12., d.y + 94., d.w - 24., 1.), 0., pal.rule);
    let chosen = if panel.adding {
        panel.candidate
    } else {
        panel.selected
    };
    if let Some(s) = chosen {
        text(
            p,
            "Выбранная раскладка",
            Box2::at(d.x + 12., d.y + 119., d.w - 24., 18.),
            12.,
            TextWeight::SemiBold,
            pal.ink,
        );
        text(
            p,
            s.label(),
            Box2::at(d.x + 12., d.y + 145., d.w - 24., 18.),
            13.,
            TextWeight::Regular,
            pal.ink,
        );
        text(
            p,
            &format!("XKB · {}", s.xkb_layout()),
            Box2::at(d.x + 12., d.y + 165., d.w - 24., 15.),
            12.,
            TextWeight::Regular,
            pal.muted,
        );
    }
    text(
        p,
        "Ctrl+Space · предыдущий",
        Box2::at(d.x + 12., d.y + 188., d.w - 24., 16.),
        11.,
        TextWeight::Regular,
        pal.muted,
    );
    text(
        p,
        "Ctrl+Alt+Space · следующий",
        Box2::at(d.x + 12., d.y + 203., d.w - 24., 16.),
        11.,
        TextWeight::Regular,
        pal.muted,
    );
    let status = if panel.failed {
        "Не удалось загрузить или сохранить настройки ввода."
    } else if !available {
        "Хранилище источников ввода недоступно."
    } else if panel.prefs.sources.len() == 1 {
        "Меню ввода скрыто, пока установлен один источник."
    } else {
        "Изменения применяются внутри Veyra."
    };
    text(
        p,
        status,
        Box2::at(8., g.content_height - 31. - scroll, width - 16., 14.),
        11.,
        TextWeight::Regular,
        pal.muted,
    );
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordered_actions_respect_max_uniqueness_and_last_source() {
        let mut p = Preferences::default();
        assert!(Action::Add(Source::De).apply(&mut p));
        assert_eq!(p.sources.len(), MAX_SOURCES);
        assert!(!Action::Add(Source::Fr).apply(&mut p));
        assert!(!Action::Add(Source::De).apply(&mut p));
        assert!(Action::Up(Source::De).apply(&mut p));
        assert!(Action::Down(Source::De).apply(&mut p));
        while p.sources.len() > 1 {
            let s = p.sources[0];
            assert!(Action::Remove(s).apply(&mut p));
        }
        assert!(!Action::Remove(p.sources[0]).apply(&mut p));
        assert!(p.valid());
    }
    #[test]
    fn selector_hits_share_actual_bounds_in_compact_and_wide() {
        let mut p = Panel {
            available: true,
            ..Default::default()
        };
        for width in [280., 520.] {
            for adding in [false, true] {
                p.adding = adding;
                p.reconcile();
                for (a, b) in bounds(Page::InputSources, width, &p) {
                    assert_eq!(
                        hit(
                            Page::InputSources,
                            width,
                            &p,
                            ((b.x + b.w * 0.5) as f64, (b.y + b.h * 0.5) as f64)
                        ),
                        Some(a)
                    );
                }
            }
        }
    }
}
