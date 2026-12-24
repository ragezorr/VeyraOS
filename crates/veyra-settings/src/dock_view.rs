//! Native Dock preferences. The same geometry drives painting and hit-tests.
use veyra_ui::{
    Box2, Painter, TextWeight,
    controls::{self, SliderGeometry},
    dock_preferences::{MAX_MAGNIFICATION, MAX_SIZE, MIN_MAGNIFICATION, MIN_SIZE, Preferences},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Field {
    Size,
    Magnification,
    AutoHide,
    Indicators,
    Minimize,
}
impl Field {
    pub const ALL: [Self; 5] = [
        Self::Size,
        Self::Magnification,
        Self::AutoHide,
        Self::Indicators,
        Self::Minimize,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Size => "size",
            Self::Magnification => "magnification",
            Self::AutoHide => "auto-hide",
            Self::Indicators => "indicators",
            Self::Minimize => "minimize-into-app",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Size => "Размер",
            Self::Magnification => "Увеличение значков",
            Self::AutoHide => "Автоматически скрывать Dock",
            Self::Indicators => "Индикаторы открытых приложений",
            Self::Minimize => "Сворачивать в значок приложения",
        }
    }
    pub fn range(self) -> Option<(u8, u8)> {
        match self {
            Self::Size => Some((MIN_SIZE, MAX_SIZE)),
            Self::Magnification => Some((MIN_MAGNIFICATION, MAX_MAGNIFICATION)),
            _ => None,
        }
    }
    fn value(self, prefs: Preferences) -> u8 {
        match self {
            Self::Size => prefs.size_percent,
            Self::Magnification => prefs.magnification_percent,
            Self::AutoHide => u8::from(prefs.auto_hide),
            Self::Indicators => u8::from(prefs.show_indicators),
            Self::Minimize => u8::from(prefs.minimize_into_app),
        }
    }
    pub fn action(self, prefs: Preferences, delta: i16) -> Action {
        let value = self
            .range()
            .map_or(u8::from(self.value(prefs) == 0), |(lo, hi)| {
                (i16::from(self.value(prefs)) + delta).clamp(i16::from(lo), i16::from(hi)) as u8
            });
        Action { field: self, value }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Action {
    pub field: Field,
    pub value: u8,
}
impl Action {
    pub fn apply(self, mut v: Preferences) -> Preferences {
        match self.field {
            Field::Size => v.size_percent = self.value,
            Field::Magnification => v.magnification_percent = self.value,
            Field::AutoHide => v.auto_hide = self.value != 0,
            Field::Indicators => v.show_indicators = self.value != 0,
            Field::Minimize => v.minimize_into_app = self.value != 0,
        }
        v
    }
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Panel {
    pub prefs: Preferences,
    pub available: bool,
    pub failed: bool,
    pub focus: Option<Field>,
}
const WIDE_THRESHOLD: f32 = 420.;
const SLIDER_ROW: f32 = 70.;
const SWITCH_ROW: f32 = 38.;
fn slider_group_height(width: f32) -> f32 {
    if width >= WIDE_THRESHOLD {
        SLIDER_ROW
    } else {
        SLIDER_ROW * 2.
    }
}
fn switches_y(width: f32) -> f32 {
    slider_group_height(width) + 10.
}
pub fn height(width: f32) -> f32 {
    switches_y(width) + SWITCH_ROW * 3. + 35.
}
fn rows(width: f32) -> [(Field, Box2); 5] {
    let w = width.max(1.);
    let wide = w >= WIDE_THRESHOLD;
    let split = if wide { w / 2. } else { w };
    let switch_y = switches_y(w);
    [
        (Field::Size, Box2::at(0., 0., split, SLIDER_ROW)),
        (
            Field::Magnification,
            Box2::at(
                if wide { split } else { 0. },
                if wide { 0. } else { SLIDER_ROW },
                if wide { w - split } else { w },
                SLIDER_ROW,
            ),
        ),
        (Field::AutoHide, Box2::at(0., switch_y, w, SWITCH_ROW)),
        (
            Field::Indicators,
            Box2::at(0., switch_y + SWITCH_ROW, w, SWITCH_ROW),
        ),
        (
            Field::Minimize,
            Box2::at(0., switch_y + SWITCH_ROW * 2., w, SWITCH_ROW),
        ),
    ]
}
fn slider_geometry(row: Box2) -> SliderGeometry {
    SliderGeometry::new(Box2::at(
        row.x + 14.,
        row.y + 28.,
        (row.w - 28.).max(1.),
        controls::SLIDER_HEIGHT,
    ))
}
fn track(row: Box2) -> Box2 {
    slider_geometry(row).hit_bounds(row.h)
}
pub fn bounds(width: f32, panel: Panel) -> Vec<(Action, Box2)> {
    if !panel.available {
        return Vec::new();
    }
    rows(width)
        .into_iter()
        .map(|(field, row)| {
            if field.range().is_some() {
                (
                    Action {
                        field,
                        value: field.value(panel.prefs),
                    },
                    track(row),
                )
            } else {
                (field.action(panel.prefs, 0), row)
            }
        })
        .collect()
}
pub fn row_bounds(width: f32, field: Field) -> Box2 {
    rows(width)
        .into_iter()
        .find(|(f, _)| *f == field)
        .unwrap()
        .1
}
pub fn hit(width: f32, panel: Panel, p: (f64, f64)) -> Option<Action> {
    for (mut action, b) in bounds(width, panel) {
        if b.contains(p) {
            if let Some((lo, hi)) = action.field.range() {
                let geometry = SliderGeometry::new(b);
                // Map the raw pointer directly over the inset endpoint
                // travel (not integer-percent first), then use the same
                // established 5% preference step and actual min/max.
                let span = f64::from(geometry.center_end() - geometry.center_start());
                if span <= 0. || !p.0.is_finite() {
                    return None;
                }
                let f = ((p.0 - f64::from(geometry.center_start())) / span).clamp(0., 1.);
                action.value = lo + ((f * f64::from(hi - lo) / 5.).round() as u8) * 5;
            }
            return Some(action);
        }
    }
    None
}
pub fn draw(
    p: &mut Painter<'_>,
    width: f32,
    panel: Panel,
    _hover: Option<Field>,
    scroll: f32,
    dark: bool,
) {
    let pal = crate::view::pane_palette(dark);
    let sliders = slider_group_height(width);
    let sy = switches_y(width);
    p.fill(Box2::at(0., -scroll, width, sliders), 11., pal.card);
    p.fill(
        Box2::at(0., sy - scroll, width, SWITCH_ROW * 3.),
        11.,
        pal.card,
    );
    for (field, row) in rows(width) {
        let y = row.y - scroll;
        if matches!(field, Field::Indicators | Field::Minimize)
            || (field == Field::Magnification && width < WIDE_THRESHOLD)
        {
            p.fill(Box2::at(12., y, (width - 24.).max(1.), 1.), 0., pal.rule);
        }
        let color = if panel.available { pal.ink } else { pal.muted };
        if let Some((lo, hi)) = field.range() {
            let v = field.value(panel.prefs);
            let value = format!("{v}%");
            let value_w = p.measure(&value, 12., false);
            let label = crate::view::fitted_text(
                p,
                field.label(),
                13.,
                TextWeight::Regular,
                (row.w - 28. - value_w - 7.).max(0.),
            );
            p.text(&label, row.x + 14., y + 23., 13., false, color);
            p.text(
                &value,
                row.x + row.w - 14. - value_w,
                y + 23.,
                12.,
                false,
                pal.muted,
            );
            let mut geometry = slider_geometry(row);
            geometry.bounds.y -= scroll;
            let fraction = f32::from(v - lo) / f32::from(hi - lo);
            let small = (field == Field::Magnification).then_some(20. / f32::from(hi - lo));
            controls::settings_slider_preference(
                p,
                geometry,
                fraction,
                panel.available,
                small,
                dark,
                pal.card,
            );
            if panel.focus == Some(field) && panel.available {
                controls::settings_focus_ring(p, geometry.bounds, 8., dark);
            }
            let b = geometry.bounds;
            let (min, max) = if field == Field::Magnification {
                ("Выкл.", "Больше")
            } else {
                ("Меньше", "Больше")
            };
            let label_size = 10.;
            let min_w = p.measure(min, label_size, false);
            let max_w = p.measure(max, label_size, false);
            if min_w + max_w + 8. <= b.w {
                p.text(min, b.x, y + 59., label_size, false, pal.muted);
                p.text(
                    max,
                    b.x + b.w - max_w,
                    y + 59.,
                    label_size,
                    false,
                    pal.muted,
                );
                if let Some(f) = small {
                    let text = "Мало";
                    let tw = p.measure(text, label_size, false);
                    let cx = geometry.center_start()
                        + (geometry.center_end() - geometry.center_start()) * f;
                    let x = cx - tw * 0.5;
                    if x >= b.x + min_w + 4. && x + tw + 4. <= b.x + b.w - max_w {
                        p.text(text, x, y + 59., label_size, false, pal.muted);
                    }
                }
            }
        } else {
            let label = crate::view::fitted_text(
                p,
                field.label(),
                13.,
                TextWeight::Regular,
                (width - 70.).max(0.),
            );
            p.text(&label, 14., y + row.h * 0.5 + 4.5, 13., false, color);
            let r = Box2::at(0., y, row.w, row.h);
            let visual = controls::switch_in_row(r, 14.);
            controls::settings_switch(
                p,
                visual,
                field.value(panel.prefs) != 0,
                panel.available,
                dark,
                pal.card,
            );
            if panel.focus == Some(field) && panel.available {
                controls::settings_focus_ring(p, controls::regular_switch_track(visual), 8., dark);
            }
        }
    }
    let status = if panel.failed {
        "Не удалось прочитать или сохранить настройки."
    } else if !panel.available {
        "Хранилище настроек недоступно."
    } else {
        "Изменения применяются и сохраняются сразу."
    };
    let text = crate::view::fitted_text(p, status, 11., TextWeight::Regular, (width - 12.).max(0.));
    p.text(
        &text,
        6.,
        height(width) - 12. - scroll,
        11.,
        false,
        pal.muted,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slider_pair_adapts_and_hit_centers_match_at_both_widths() {
        let panel = Panel {
            available: true,
            ..Default::default()
        };
        for width in [300., 468., 492.] {
            let size = row_bounds(width, Field::Size);
            let mag = row_bounds(width, Field::Magnification);
            if width >= WIDE_THRESHOLD {
                assert_eq!(size.y, mag.y);
                assert_eq!(size.x + size.w, mag.x);
                assert!(height(width) < 300.);
            } else {
                assert_eq!(size.y + size.h, mag.y);
            }
            for field in [Field::Size, Field::Magnification] {
                let geometry = slider_geometry(row_bounds(width, field));
                let (lo, hi) = field.range().unwrap();
                for (x, expected) in [(geometry.center_start(), lo), (geometry.center_end(), hi)] {
                    let a = hit(
                        width,
                        panel,
                        (
                            f64::from(x),
                            f64::from(geometry.bounds.y + geometry.bounds.h / 2.),
                        ),
                    )
                    .unwrap();
                    assert_eq!(
                        a,
                        Action {
                            field,
                            value: expected
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn sliders_and_switches_change_actual_values() {
        let panel = Panel {
            available: true,
            ..Default::default()
        };
        for (action, b) in bounds(300., panel) {
            let clicked = hit(
                300.,
                panel,
                (f64::from(b.x + b.w - 0.01), f64::from(b.y + b.h * 0.5)),
            )
            .unwrap();
            assert_eq!(clicked.field, action.field);
            let next = clicked.apply(panel.prefs);
            assert!(next.valid());
            assert_ne!(next, panel.prefs);
        }
        assert!(bounds(300., Panel::default()).is_empty());
    }
}
