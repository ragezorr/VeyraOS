//! Actual configured keyboard input sources. No native/host keyboard
//! discovery, flags, guessed active source or synthetic source entries.
use crate::status_popup_surface::{paint_status_popup_surface,status_popup_text_inks,DARK_MENU_RULE,DARK_MENU_RULE_ALPHA};
use crate::{
    BarState, Layer, Layout, Rect, bar_input_source_bounds, filled, outlined, rgba, svg_rect,
};
use tiny_skia::{PathBuilder, Transform};
use veyra_ui::input_sources::{MAX_SOURCES, Source};
use veyra_ui::{Box2, Fonts, Ink, Painter, TextWeight, rgb};

const PAD: u32 = 5;
const SEPARATOR: u32 = 8;
const SHADOW: u32 = 23;

// The official Apple Pages Input menu image shows a monochrome filled
// rounded badge, not free-standing language text or a national flag.
// Golden Gate's exact multiple-source glyphs are not yet captured; these
// are authored Veyra XKB labels, with Cyrillic RU and UA clearly distinct.
pub(super) const BADGE_W: f32 = 22.;
pub(super) const BADGE_H: f32 = 16.;
pub(super) fn input_badge_label(source: Source) -> &'static str {
    match source {
        Source::Ru => "РУ",
        Source::Ua => "УК",
        _ => source.short_label(),
    }
}
pub(super) fn input_badge_ink(background_ink: Ink) -> Ink {
    if background_ink.iter().copied().max().unwrap_or(0) < 128 {
        rgb(0xfdfdff)
    } else {
        rgb(0x202227)
    }
}
/// Draw after the bar's monochrome mask is tinted so the two-tone rounded
/// template retains its actual inverse glyph in both contrast modes.
pub(super) fn paint_input_badge(
    p: &mut Painter<'_>,
    source: Source,
    cx: f32,
    cy: f32,
    badge_ink: Ink,
    glyph_ink: Ink,
) {
    paint_badge(
        p, source, cx, cy, badge_ink, glyph_ink, BADGE_W, BADGE_H, 10.,
    );
}

/// The bar's badge shares the same source lettering and contrast but has a
/// smaller optical envelope than the menu row; preserve the row geometry.
pub(super) fn paint_bar_input_badge(
    p: &mut Painter<'_>,
    source: Source,
    cx: f32,
    cy: f32,
    badge_ink: Ink,
    glyph_ink: Ink,
) {
    paint_badge(p, source, cx, cy, badge_ink, glyph_ink, 20., 14., 9.5);
}

fn paint_badge(
    p: &mut Painter<'_>,
    source: Source,
    cx: f32,
    cy: f32,
    badge_ink: Ink,
    glyph_ink: Ink,
    width: f32,
    height: f32,
    size: f32,
) {
    p.fill(
        Box2::at(cx - width * 0.5, cy - height * 0.5, width, height),
        height * (5. / 16.),
        badge_ink,
    );
    let label = input_badge_label(source);
    let weight = TextWeight::SemiBold;
    let w = p.measure_weight(label, size, weight);
    p.text_over(
        label,
        (cx - w * 0.5, cy + size * 0.345),
        size,
        weight,
        glyph_ink,
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputMenuAction {
    Select(Source),
    Settings,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputMenuView {
    pub sources: Vec<Source>,
    pub active: Source,
    /// Pointer hover or explicit keyboard navigation, owned by compositor.
    pub highlighted: Option<InputMenuAction>,
}

fn actions(view: &InputMenuView) -> Option<Vec<InputMenuAction>> {
    // Defensive validation of the typed snapshot. Don't fabricate a
    // fallback language or allow duplicate/unknown hit targets.
    if view.sources.is_empty()
        || view.sources.len() > MAX_SOURCES
        || !view.sources.contains(&view.active)
        || view
            .sources
            .iter()
            .enumerate()
            .any(|(i, s)| view.sources[..i].contains(s))
    {
        return None;
    }
    Some(
        view.sources
            .iter()
            .copied()
            .map(InputMenuAction::Select)
            .chain(std::iter::once(InputMenuAction::Settings))
            .collect(),
    )
}

fn geometry(
    layout: &Layout,
    scale: u32,
    fonts: &Fonts,
    state: BarState<'_>,
    view: &InputMenuView,
) -> Option<(Rect, u32, Vec<InputMenuAction>)> {
    // This snapshot must correspond to the same active-source anchor.
    if state.input_source != Some(view.active) {
        return None;
    }
    let actions = actions(view)?;
    let trigger = bar_input_source_bounds(layout, scale, fonts, state)?;
    let width = layout.bar().width.saturating_sub(12).min(224);
    let y = trigger.y + trigger.height as i32 + 2;
    let available = layout
        .height
        .saturating_sub(y.max(0) as u32 + 6 + 2 * PAD + SEPARATOR);
    let row = (available / actions.len() as u32).min(26);
    if width < 140 || row < 20 {
        return None;
    }
    let height = 2 * PAD + row * actions.len() as u32 + SEPARATOR;
    let x = trigger.x.clamp(6, (layout.bar().width - width - 6) as i32);
    Some((
        Rect {
            x,
            y,
            width,
            height,
        },
        row,
        actions,
    ))
}

/// Actual interactive rounded card, excluding the soft shadow.
pub fn input_menu_bounds(
    layout: &Layout,
    scale: u32,
    fonts: &Fonts,
    state: BarState<'_>,
    view: &InputMenuView,
) -> Option<Rect> {
    geometry(layout, scale, fonts, state, view).map(|(r, _, _)| r)
}
fn row_rect(r: Rect, row: u32, index: usize, settings: bool) -> Rect {
    Rect {
        x: r.x + PAD as i32,
        y: r.y
            + PAD as i32
            + (row * index as u32) as i32
            + if settings { SEPARATOR as i32 } else { 0 },
        width: r.width - 2 * PAD,
        height: row,
    }
}

/// Boundaries shared by paint, pointer and keyboard presentation snapshots.
pub fn input_menu_action_bounds(
    layout: &Layout,
    scale: u32,
    fonts: &Fonts,
    state: BarState<'_>,
    view: &InputMenuView,
    action: InputMenuAction,
) -> Option<Rect> {
    let (r, row, actions) = geometry(layout, scale, fonts, state, view)?;
    let i = actions.iter().position(|a| *a == action)?;
    Some(row_rect(r, row, i, action == InputMenuAction::Settings))
}
pub fn input_menu_hit(
    layout: &Layout,
    scale: u32,
    fonts: &Fonts,
    state: BarState<'_>,
    view: &InputMenuView,
    x: f64,
    y: f64,
) -> Option<InputMenuAction> {
    let (r, row, actions) = geometry(layout, scale, fonts, state, view)?;
    actions.iter().copied().enumerate().find_map(|(i, a)| {
        row_rect(r, row, i, a == InputMenuAction::Settings)
            .contains(x, y)
            .then_some(a)
    })
}

fn fitted_label(p: &Painter<'_>, text: &str, width: f32) -> (String, f32) {
    let mut size = 13.;
    while p.measure_weight(text, size, TextWeight::Regular) > width && size > 10. {
        size -= 0.5;
    }
    let mut label = text.to_owned();
    if p.measure_weight(&label, size, TextWeight::Regular) > width {
        while !label.is_empty()
            && p.measure_weight(&format!("{label}…"), size, TextWeight::Regular) > width
        {
            label.pop();
        }
        label.push('…');
    }
    (label, size)
}

pub fn render_input_menu(
    layout: &Layout,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    state: BarState<'_>,
    view: &InputMenuView,
) -> Option<Layer> {
    let (r, row, actions) = geometry(layout, scale, fonts, state, view)?;
    let mut p = Painter::new(
        r.width + 2 * SHADOW,
        r.height + 2 * SHADOW + 6,
        scale,
        fonts,
    )?;
    let pos = SHADOW as f32;
    paint_status_popup_surface(
        p.pixmap_mut(),
        pos,
        r.width as f32,
        r.height as f32,
        scale,
        dark,
    )?;
    let (title, _) = status_popup_text_inks(dark);
    let tf = Transform::from_scale(scale as f32, scale as f32);
    for (i, action) in actions.iter().copied().enumerate() {
        let bounds = row_rect(r, row, i, action == InputMenuAction::Settings);
        let x = (bounds.x - r.x) as f32 + pos;
        let y = (bounds.y - r.y) as f32 + pos;
        let w = bounds.width as f32;
        let h = bounds.height as f32;
        if action == InputMenuAction::Settings {
            let divider = svg_rect(x + 7., y - SEPARATOR as f32 * 0.5, w - 14., 1., 0.5)?;
            filled(
                p.pixmap_mut(),
                &divider,
                if dark { rgba(DARK_MENU_RULE,DARK_MENU_RULE_ALPHA) } else { rgba(0x333842,42) },
                tf,
            );
        }
        let highlighted = view.highlighted == Some(action);
        if highlighted {
            let shape = svg_rect(x, y + 0.5, w, h - 1., 6.)?;
            // Match the native Golden Gate menu's blue row selection, not a
            // weak overlay that leaves text visually indistinguishable.
            filled(p.pixmap_mut(), &shape, rgba(0x0876f8, 255), tf);
        }
        let row_ink = if highlighted { rgb(0xffffff) } else { title };
        let baseline = y + h * 0.5 + 4.5;
        match action {
            InputMenuAction::Select(source) => {
                if source == view.active {
                    let mut check = PathBuilder::new();
                    check.move_to(x + 7., y + h * 0.5);
                    check.line_to(x + 10.5, y + h * 0.5 + 3.5);
                    check.line_to(x + 16., y + h * 0.5 - 3.5);
                    outlined(
                        p.pixmap_mut(),
                        &check.finish()?,
                        rgba(
                            if highlighted || dark {
                                0xf8f9fd
                            } else {
                                0x273442
                            },
                            255,
                        ),
                        1.45,
                        tf,
                    );
                }
                // Leading badge is the same graphic as the actual bar
                // indicator. Checkmark stays independently active/selected.
                // No duplicate right-hand plain country code.
                paint_input_badge(
                    &mut p,
                    source,
                    x + 33.,
                    y + h * 0.5,
                    row_ink,
                    if highlighted {
                        rgb(0x174887)
                    } else {
                        input_badge_ink(row_ink)
                    },
                );
                let available = (w - 60.).max(20.);
                let (label, size) = fitted_label(&p, source.label(), available);
                p.text_over(
                    &label,
                    (x + 52., baseline),
                    size,
                    TextWeight::Regular,
                    row_ink,
                );
            }
            InputMenuAction::Settings => {
                let (label, size) = fitted_label(&p, "Настройки клавиатуры…", w - 16.);
                p.text_over(
                    &label,
                    (x + 8., baseline),
                    size,
                    TextWeight::Regular,
                    row_ink,
                );
            }
        }
    }
    Some(Layer {
        pixmap: p.finish(),
        x: r.x - SHADOW as i32,
        y: r.y - SHADOW as i32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filled_input_badges_are_constant_size_distinct_and_legible_in_both_themes() {
        let fonts = Fonts::load().unwrap();
        let mut labels = std::collections::HashSet::new();
        for source in Source::ALL {
            let label = input_badge_label(source);
            assert!(
                labels.insert(label),
                "input badges must identify distinct real sources"
            );
            assert!(fonts.text_width(label, 10., TextWeight::SemiBold) <= BADGE_W - 4.);
        }
        assert_eq!(input_badge_label(Source::Us), "US");
        assert_ne!(input_badge_label(Source::Ru), input_badge_label(Source::Ua));
        for scale in [1, 2] {
            for badge in [rgb(0x202227), rgb(0xf8f9fd)] {
                let mut previous: Option<Vec<u8>> = None;
                for source in Source::ALL {
                    let mut p = Painter::new(32, 24, scale, &fonts).unwrap();
                    paint_input_badge(&mut p, source, 16., 12., badge, input_badge_ink(badge));
                    let pix = p.finish();
                    let mut fill = 0;
                    let mut glyph = 0;
                    for (i, px) in pix.data().chunks_exact(4).enumerate() {
                        if px[3] == 0 {
                            continue;
                        }
                        let x =
                            (i % pix.width() as usize) as f32 / scale as f32 + 0.5 / scale as f32;
                        let y =
                            (i / pix.width() as usize) as f32 / scale as f32 + 0.5 / scale as f32;
                        assert!((16. - BADGE_W * 0.5..16. + BADGE_W * 0.5).contains(&x));
                        assert!((12. - BADGE_H * 0.5..12. + BADGE_H * 0.5).contains(&y));
                        assert!(px[..3].iter().all(|&c| c <= px[3]));
                        if px[3] == 255 {
                            fill += usize::from(px[..3] == badge);
                            glyph += usize::from(
                                (0..3)
                                    .map(|c| i32::from(px[c]).abs_diff(i32::from(badge[c])))
                                    .sum::<u32>()
                                    > 180,
                            );
                        }
                    }
                    assert!(fill > 20 * scale as usize * scale as usize);
                    assert!(
                        glyph > 0,
                        "contrasting script glyph failed to rasterize: {source:?}, {scale}x"
                    );
                    if let Some(prev) = previous.as_ref() {
                        assert_ne!(
                            pix.data(),
                            prev.as_slice(),
                            "distinct input sources must have distinct pixels"
                        );
                    }
                    previous = Some(pix.data().to_vec());
                }
            }
        }
    }
    #[test]
    fn source_rows_keep_real_order_and_disjoint_hit_cells_at_1x_and_2x() {
        let fonts = Fonts::load().unwrap();
        let view = InputMenuView {
            sources: vec![Source::Ua, Source::Us, Source::Ru],
            active: Source::Us,
            highlighted: None,
        };
        let state = BarState {
            input_source: Some(Source::Us),
            clock_time: "14:52",
            clock_date: "23 декабря",
            ..Default::default()
        };
        for width in [390, 500, 1000, 1408] {
            let l = Layout::new(width, 670);
            let bounds = input_menu_bounds(&l, 1, &fonts, state, &view).unwrap();
            assert_eq!(Some(bounds), input_menu_bounds(&l, 2, &fonts, state, &view));
            assert!(bounds.x >= 0 && bounds.x + bounds.width as i32 <= width as i32);
            let mut previous = None::<Rect>;
            for action in [
                InputMenuAction::Select(Source::Ua),
                InputMenuAction::Select(Source::Us),
                InputMenuAction::Select(Source::Ru),
                InputMenuAction::Settings,
            ] {
                let a = input_menu_action_bounds(&l, 1, &fonts, state, &view, action).unwrap();
                assert_eq!(
                    Some(a),
                    input_menu_action_bounds(&l, 2, &fonts, state, &view, action)
                );
                if let Some(p) = previous {
                    assert!(p.y + p.height as i32 <= a.y);
                }
                previous = Some(a);
                assert_eq!(
                    input_menu_hit(
                        &l,
                        2,
                        &fonts,
                        state,
                        &view,
                        f64::from(a.x) + f64::from(a.width) * 0.5,
                        f64::from(a.y) + f64::from(a.height) * 0.5
                    ),
                    Some(action)
                );
            }
            assert!(
                input_menu_action_bounds(
                    &l,
                    1,
                    &fonts,
                    state,
                    &view,
                    InputMenuAction::Select(Source::De)
                )
                .is_none()
            );
            assert!(
                input_menu_hit(
                    &l,
                    1,
                    &fonts,
                    state,
                    &view,
                    f64::from(bounds.x) - 1.,
                    f64::from(bounds.y)
                )
                .is_none()
            );
        }
    }

    #[test]
    fn menu_actual_active_and_highlight_change_pixels_in_both_themes() {
        let fonts = Fonts::load().unwrap();
        let l = Layout::new(390, 670);
        let mut view = InputMenuView {
            sources: vec![Source::Us, Source::Ru, Source::Ua],
            active: Source::Us,
            highlighted: None,
        };
        let mut state = BarState {
            input_source: Some(Source::Us),
            ..Default::default()
        };
        for scale in [1, 2] {
            for dark in [false, true] {
                view.active = Source::Us;
                view.highlighted = None;
                state.input_source = Some(Source::Us);
                let a = render_input_menu(&l, scale, dark, &fonts, state, &view).unwrap();
                view.highlighted = Some(InputMenuAction::Select(Source::Ru));
                let b = render_input_menu(&l, scale, dark, &fonts, state, &view).unwrap();
                assert_ne!(a.pixmap.data(), b.pixmap.data());
                view.active = Source::Ru;
                state.input_source = Some(Source::Ru);
                view.highlighted = None;
                let c = render_input_menu(&l, scale, dark, &fonts, state, &view).unwrap();
                assert_eq!(a.pixmap.width(), c.pixmap.width());
                assert_ne!(a.pixmap.data(), c.pixmap.data());
            }
        }
        // A stale view must not expose a selectable row.
        state.input_source = Some(Source::Ua);
        assert!(input_menu_bounds(&l, 1, &fonts, state, &view).is_none());
        state.input_source = Some(Source::Ru);
        view.sources.push(Source::Ru);
        assert!(input_menu_bounds(&l, 1, &fonts, state, &view).is_none());
    }
}
