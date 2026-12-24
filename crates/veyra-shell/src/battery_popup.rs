//! V41 battery geometry and a translucent CPU coat; the shell never reads host power state.
use crate::menubar::paint_popup_battery;
use crate::status_popup_surface::{paint_status_popup_surface, status_popup_text_inks};
use crate::{BarState, Layer, Layout, Rect, bar_battery_bounds};
use veyra_ui::{Fonts, Painter, rgb};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BatteryPowerSource {
    Battery,
    Adapter,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BatteryStatus {
    Charging,
    Discharging,
    Full,
    NotCharging,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BatteryPopupData {
    pub source: BatteryPowerSource,
    pub status: BatteryStatus,
}

/// Card bounds only; the outer soft shadow is not interactive.
pub fn battery_popup_bounds(
    layout: &Layout,
    scale: u32,
    fonts: &Fonts,
    state: BarState<'_>,
) -> Option<Rect> {
    let bar = layout.bar();
    let trigger = bar_battery_bounds(layout, scale, fonts, state)?;
    let (w, h) = (bar.width.saturating_sub(12).min(284), 86);
    let y = trigger.y + trigger.height as i32 + 2;
    if w < 142 || layout.height < y as u32 + h + 6 {
        return None;
    }
    Some(Rect {
        x: trigger.x.clamp(6, (bar.width - w - 6) as i32),
        y,
        width: w,
        height: h,
    })
}

/// Render real percent, source and status, without fake app usage or inert actions.
pub fn render_battery_popup(
    layout: &Layout,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    state: BarState<'_>,
    data: BatteryPopupData,
) -> Option<Layer> {
    let r = battery_popup_bounds(layout, scale, fonts, state)?;
    let battery = state.battery?;
    let margin = 23;
    let mut p = Painter::new(
        r.width + margin * 2,
        r.height + margin * 2 + 6,
        scale,
        fonts,
    )?;
    let pos = margin as f32;
    let (w, h) = (r.width as f32, r.height as f32);
    paint_status_popup_surface(p.pixmap_mut(), pos, w, h, scale, dark)?;
    let (title, sub) = status_popup_text_inks(dark);
    let left = pos + 14.;
    let right = pos + w - 14.;
    let percent = format!("{}%", battery.percent.min(100));
    p.text("Батарея", left, pos + 25., 13., true, title);
    let percent_x = right - p.measure(&percent, 13., false);
    // The percentage-dependent fill and charging clearance are the existing
    // approved menubar battery master. A generic category battery symbol
    // would discard real charge level and the cutout, so keep this exact
    // specialized shared status glyph on its miniature isolated layer.
    paint_popup_battery(
        p.pixmap_mut(),
        (percent_x - 17., pos + 20.5),
        scale,
        battery,
        rgb(if dark { 0xd0d4de } else { 0x58626a }),
    );
    p.text(&percent, percent_x, pos + 25., 13., false, sub);
    let source = match data.source {
        BatteryPowerSource::Battery => "Источник питания: аккумулятор",
        BatteryPowerSource::Adapter => "Источник питания: адаптер",
        BatteryPowerSource::Unknown => "Источник питания неизвестен",
    };
    let status = match data.status {
        BatteryStatus::Charging => "Заряжается",
        BatteryStatus::Discharging => "Питание от аккумулятора",
        BatteryStatus::Full => "Полностью заряжена",
        BatteryStatus::NotCharging => "Не заряжается",
        BatteryStatus::Unknown => "Состояние неизвестно",
    };
    let mut width = 13.;
    while p.measure(source, width, false) > w - 30. && width > 9. {
        width -= 0.5;
    }
    let source = if p.measure(source, width, false) <= w - 30. {
        source
    } else {
        match data.source {
            BatteryPowerSource::Battery => "Аккумулятор",
            BatteryPowerSource::Adapter => "Адаптер",
            BatteryPowerSource::Unknown => "Источник неизвестен",
        }
    };
    p.text(source, left, pos + 50., width, false, sub);
    let mut status_size = 13.;
    while p.measure(status, status_size, false) > w - 30. && status_size > 9. {
        status_size -= 0.5;
    }
    p.text(status, left, pos + 68., status_size, false, sub);
    Some(Layer {
        pixmap: p.finish(),
        x: r.x - margin as i32,
        y: r.y - margin as i32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BarBattery, render_bar_with_battery_popup};

    #[test]
    fn charging_svg_change_is_local_and_never_erases_translucent_material_at_both_scales() {
        let fonts = Fonts::load().expect("Veyra bundled fonts");
        let layout = Layout::new(1000, 670);
        for dark in [false, true] {
            for scale in [1u32, 2] {
                let state = BarState {
                    clock_time: "12:46",
                    clock_date: "Вт, 22 дек.",
                    battery: Some(BarBattery {
                        percent: 74,
                        charging: false,
                    }),
                    ..BarState::default()
                };
                let r = battery_popup_bounds(&layout, scale, &fonts, state).unwrap();
                let data = BatteryPopupData {
                    source: BatteryPowerSource::Adapter,
                    status: BatteryStatus::NotCharging,
                };
                let plain =
                    render_battery_popup(&layout, scale, dark, &fonts, state, data).unwrap();
                let charging = render_battery_popup(
                    &layout,
                    scale,
                    dark,
                    &fonts,
                    BarState {
                        battery: Some(BarBattery {
                            percent: 74,
                            charging: true,
                        }),
                        ..state
                    },
                    data,
                )
                .unwrap();
                assert_eq!(
                    (
                        plain.x,
                        plain.y,
                        plain.pixmap.width(),
                        plain.pixmap.height()
                    ),
                    (
                        charging.x,
                        charging.y,
                        charging.pixmap.width(),
                        charging.pixmap.height()
                    )
                );
                let mut material =
                    Painter::new(r.width + 46, r.height + 52, scale, &fonts).unwrap();
                let percent_x = 23. + r.width as f32 - 14. - material.measure("74%", 13., false);
                let center_x = percent_x - 17.;
                let center_y = 43.5;
                paint_status_popup_surface(
                    material.pixmap_mut(),
                    23.,
                    r.width as f32,
                    r.height as f32,
                    scale,
                    dark,
                )
                .unwrap();
                let material = material.finish();
                let width = charging.pixmap.width() as usize;
                let mut changed = 0;
                for (n, ((a, b), base)) in plain
                    .pixmap
                    .data()
                    .chunks_exact(4)
                    .zip(charging.pixmap.data().chunks_exact(4))
                    .zip(material.data().chunks_exact(4))
                    .enumerate()
                {
                    let x = (n % width) as f32 / scale as f32;
                    let y = (n / width) as f32 / scale as f32;
                    if a != b {
                        changed += 1;
                        assert!(
                            (center_x - 11. ..=center_x + 11.).contains(&x)
                                && (center_y - 7. ..=center_y + 7.).contains(&y),
                            "charge difference outside icon at {x},{y}"
                        );
                        // DestinationOut applies to the miniature glyph only,
                        // never to the original translucent popup coat.
                        assert!(b[3] >= base[3], "charging clearance erased glass alpha");
                    }
                }
                assert!(changed > 4 * scale as usize);
            }
        }
    }

    #[test]
    fn battery_card_follows_real_cell_and_capsule_changes_only_cell() {
        let Ok(fonts) = Fonts::load() else { return };
        for (w, dark) in [(1000, false), (390, true)] {
            let l = Layout::new(w, 670);
            let mut state = BarState {
                clock_time: "12:46",
                clock_date: "Вт, 22 дек.",
                ..BarState::default()
            };
            assert!(battery_popup_bounds(&l, 1, &fonts, state).is_none());
            state.battery = Some(BarBattery {
                percent: 17,
                charging: true,
            });
            let selection = crate::menubar::status_selection_bounds(
                &l,
                &fonts,
                state,
                crate::StatusPopup::Battery,
            )
            .unwrap();
            let card = battery_popup_bounds(&l, 1, &fonts, state).unwrap();
            assert_eq!(card.y, 26);
            assert_eq!(card.width, 284);
            assert!(card.x >= 6 && card.x + card.width as i32 <= w as i32 - 6);
            let ink = [244, 245, 246];
            let closed =
                render_bar_with_battery_popup(&l, 1, dark, &fonts, state, ink, false).unwrap();
            let open =
                render_bar_with_battery_popup(&l, 1, dark, &fonts, state, ink, true).unwrap();
            let count = closed
                .pixmap
                .data()
                .chunks_exact(4)
                .zip(open.pixmap.data().chunks_exact(4))
                .enumerate()
                .filter(|(i, (a, b))| {
                    if a == b {
                        return false;
                    }
                    assert!(selection.contains((i % w as usize) as f64, (i / w as usize) as f64));
                    true
                })
                .count();
            assert!(count > 100);
            let popup = render_battery_popup(
                &l,
                1,
                dark,
                &fonts,
                state,
                BatteryPopupData {
                    source: BatteryPowerSource::Adapter,
                    status: BatteryStatus::Charging,
                },
            )
            .unwrap();
            assert_eq!(popup.x + 23, card.x);
            assert_eq!(popup.y + 23, card.y);
        }
    }
}
