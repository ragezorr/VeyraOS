//! Wi-Fi status: V41 header and network row, with no fabricated controls or station metadata.
use crate::status_popup_surface::{paint_status_popup_surface,status_popup_text_inks,DARK_MENU_RULE,DARK_MENU_RULE_ALPHA};
use crate::{BarState, Layer, Layout, Rect, bar_wifi_bounds, svg_rect};
use tiny_skia::{Color, FillRule, Paint, Transform};
use veyra_ui::{Box2, Fonts, Icon, Painter, Pixmap, draw_icon_stretched, rgb};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WifiStatus {
    Connected,
    Disconnected,
    Disabled,
    Unavailable,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WifiPopupData<'a> {
    pub status: WifiStatus,
    pub network: Option<&'a str>,
}

/// Interactive bounds exclude the decorative shadow.
pub fn wifi_popup_bounds(
    layout: &Layout,
    scale: u32,
    fonts: &Fonts,
    state: BarState<'_>,
) -> Option<Rect> {
    let bar = layout.bar();
    let trigger = bar_wifi_bounds(layout, scale, fonts, state)?;
    let width = bar.width.saturating_sub(12).min(252);
    let height = 93;
    let y = trigger.y + trigger.height as i32 + 2;
    if width < 128 || layout.height < y as u32 + height + 6 {
        return None;
    }
    let x = (trigger.x - 1).clamp(6, (bar.width - width - 6) as i32);
    Some(Rect {
        x,
        y,
        width,
        height,
    })
}

fn label(p: &Painter<'_>, network: Option<&str>, width: f32) -> String {
    let network = network
        .filter(|s| !s.is_empty())
        .unwrap_or("Имя сети недоступно");
    let mut buf: String = network
        .chars()
        .take(64)
        .map(|ch| if ch.is_control() { '�' } else { ch })
        .collect();
    if network.chars().nth(64).is_none() && p.measure(&buf, 12., true) <= width {
        return buf;
    }
    while !buf.is_empty() && p.measure(&format!("{buf}…"), 12., true) > width {
        buf.pop();
    }
    buf.push('…');
    buf
}

// The unified symbol library carries the exact previous V41 Wi-Fi SVG
// master. Preserve this popup's approved (slightly non-square) 14×10.7
// logical badge geometry and white ink; topbar geometry is untouched.
fn paint_wifi_badge(pix: &mut Pixmap, center: (f32, f32), scale: u32) {
    draw_icon_stretched(
        pix,
        Icon::Wifi,
        Box2::at(center.0 - 7., center.1 - 5.35, 14., 10.7),
        [255, 255, 255, 255],
        scale,
    );
}

pub fn render_wifi_popup(
    layout: &Layout,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    state: BarState<'_>,
    data: WifiPopupData<'_>,
) -> Option<Layer> {
    let r = wifi_popup_bounds(layout, scale, fonts, state)?;
    let margin = 24;
    let mut p = Painter::new(
        r.width + 2 * margin,
        r.height + 2 * margin + 6,
        scale,
        fonts,
    )?;
    let x0 = margin as f32;
    let y0 = x0;
    let (w, h) = (r.width as f32, r.height as f32);
    let k = scale as f32;
    paint_status_popup_surface(p.pixmap_mut(), x0, w, h, scale, dark)?;

    let left = x0 + 12.;
    let (ink, sub) = status_popup_text_inks(dark);
    p.text("Wi-Fi", left, y0 + 25., 13., true, ink);
    {
        let mut paint = Paint::default();
        paint.set_color(if dark {
            {let [r,g,b]=rgb(DARK_MENU_RULE);Color::from_rgba8(r,g,b,DARK_MENU_RULE_ALPHA)}
        } else {
            Color::from_rgba8(50, 68, 88, 39)
        });
        let line = svg_rect(left, y0 + 34., w - 24., 1., 0.)?;
        p.pixmap_mut().fill_path(
            &line,
            &paint,
            FillRule::Winding,
            Transform::from_scale(k, k),
            None,
        );
    }
    match data.status {
        WifiStatus::Connected => {
            p.text("Текущая сеть", left, y0 + 54., 11., true, sub);
            p.fill(Box2::at(left, y0 + 64., 22., 22.), 11., rgb(0x247be8));
            paint_wifi_badge(p.pixmap_mut(), (left + 11., y0 + 75.), scale);
            let name = label(&p, data.network, w - 54.);
            p.text(&name, left + 30., y0 + 79., 12., true, ink);
        }
        other => {
            let summary = match other {
                WifiStatus::Disconnected => "Нет подключения",
                WifiStatus::Disabled => "Wi-Fi выключен",
                WifiStatus::Unavailable => "Wi-Fi недоступен",
                _ => "Состояние неизвестно",
            };
            let mut size = 12.;
            while p.measure(summary, size, false) > w - 24. && size > 9. {
                size -= 0.5;
            }
            p.text(summary, left, y0 + 58., size, false, sub);
        }
    }
    Some(Layer {
        pixmap: p.finish(),
        x: r.x - margin as i32,
        y: r.y - margin as i32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BarBattery, StatusPopup, render_bar_with_status_popup};
    #[test]
    fn unified_wifi_badge_matches_accepted_svg_silhouette_at_1x_and_2x() {
        for scale in [1u32, 2] {
            let mut prior = Pixmap::new(40 * scale, 32 * scale).unwrap();
            prior.fill(Color::from_rgba8(36, 123, 232, 255));
            let mut current = prior.clone();
            crate::menubar::paint_popup_wifi(&mut prior, (19., 16.), scale);
            paint_wifi_badge(&mut current, (19., 16.), scale);
            let mut differing = 0;
            let mut absolute_difference = 0u64;
            let mut old_coverage = 0u64;
            for (i, (a, b)) in prior
                .data()
                .chunks_exact(4)
                .zip(current.data().chunks_exact(4))
                .enumerate()
            {
                if a != b {
                    differing += 1;
                    let x = (i % (40 * scale) as usize) as f32 / scale as f32;
                    let y = (i / (40 * scale) as usize) as f32 / scale as f32;
                    assert!((11. ..=27.).contains(&x) && (9. ..=23.).contains(&y));
                }
                absolute_difference += u64::from(a[0].abs_diff(b[0]));
                old_coverage += u64::from(a[0].saturating_sub(36));
                assert_eq!(b[3], 255);
            }
            assert!(old_coverage > 0);
            eprintln!(
                "Wi-Fi SVG {scale}x: differing={differing} red-channel-error={absolute_difference} reference-coverage={old_coverage}"
            );
            // Different native compositing order can alter rounding by a
            // small amount, but the authored paths and projected silhouette
            // must remain within a narrow pixel-error tolerance.
            assert!(
                absolute_difference * 1000 <= old_coverage * 5,
                "old/new SVG coverage mismatch at {scale}x: {differing} pixels, diff={absolute_difference}, old={old_coverage}"
            );
        }
    }
    #[test]
    fn unified_wifi_popup_full_both_themes_and_scales_geometry_and_truth_are_preserved() {
        let fonts = Fonts::load().expect("Veyra bundled fonts");
        for (w, dark) in [(1000, false), (1000, true), (390, false), (390, true)] {
            let layout = Layout::new(w, 670);
            for scale in [1u32, 2] {
                let state = BarState {
                    clock_time: "12:46",
                    clock_date: "Вт, 22 дек.",
                    ..Default::default()
                };
                let bounds = wifi_popup_bounds(&layout, scale, &fonts, state).unwrap();
                let connected = render_wifi_popup(
                    &layout,
                    scale,
                    dark,
                    &fonts,
                    state,
                    WifiPopupData {
                        status: WifiStatus::Connected,
                        network: Some("QA Network"),
                    },
                )
                .unwrap();
                let disconnected = render_wifi_popup(
                    &layout,
                    scale,
                    dark,
                    &fonts,
                    state,
                    WifiPopupData {
                        status: WifiStatus::Disconnected,
                        network: Some("Ignored"),
                    },
                )
                .unwrap();
                let no_name = render_wifi_popup(
                    &layout,
                    scale,
                    dark,
                    &fonts,
                    state,
                    WifiPopupData {
                        status: WifiStatus::Disconnected,
                        network: None,
                    },
                )
                .unwrap();
                assert_eq!((connected.x + 24, connected.y + 24), (bounds.x, bounds.y));
                assert_eq!(connected.pixmap.width(), (bounds.width + 48) * scale);
                assert_eq!(connected.pixmap.height(), (bounds.height + 54) * scale);
                assert_eq!(disconnected.pixmap.data(), no_name.pixmap.data());
                assert_ne!(connected.pixmap.data(), disconnected.pixmap.data());
            }
        }
    }
    #[test]
    fn wifi_hit_capsule_and_content_are_real_and_independent_from_battery() {
        let Ok(fonts) = Fonts::load() else { return };
        for (w, dark) in [(1000, false), (390, true)] {
            let l = Layout::new(w, 670);
            let state = BarState {
                clock_time: "12:46",
                clock_date: "Вт, 22 дек.",
                battery: Some(BarBattery {
                    percent: 80,
                    charging: true,
                }),
                ..BarState::default()
            };
            let wifi = bar_wifi_bounds(&l, 1, &fonts, state).unwrap();
            let battery = crate::bar_battery_bounds(&l, 1, &fonts, state).unwrap();
            assert!(battery.x + battery.width as i32 <= wifi.x + 1);
            let r = wifi_popup_bounds(&l, 1, &fonts, state).unwrap();
            assert_eq!((r.width, r.height, r.y), (252, 93, 26));
            assert!(r.x >= 6 && r.x + r.width as i32 <= w as i32 - 6);
            let get = |open| {
                render_bar_with_status_popup(&l, 1, dark, &fonts, state, [245, 245, 245], open)
                    .unwrap()
                    .pixmap
            };
            let base = get(None);
            for mode in [StatusPopup::Battery, StatusPopup::Wifi] {
                let selection =
                    crate::menubar::status_selection_bounds(&l, &fonts, state, mode).unwrap();
                let opened = get(Some(mode));
                let mut changed = 0;
                for (i, (a, b)) in base
                    .data()
                    .chunks_exact(4)
                    .zip(opened.data().chunks_exact(4))
                    .enumerate()
                {
                    if a != b {
                        changed += 1;
                        assert!(
                            selection.contains((i % w as usize) as f64, (i / w as usize) as f64)
                        )
                    }
                }
                assert!(changed > 90);
            }
            let get_popup = |status, network| {
                render_wifi_popup(
                    &l,
                    1,
                    dark,
                    &fonts,
                    state,
                    WifiPopupData { status, network },
                )
                .unwrap()
                .pixmap
            };
            let attached = get_popup(WifiStatus::Connected, Some("Local Link"));
            let absent = get_popup(WifiStatus::Disconnected, None);
            assert_ne!(attached.data(), absent.data());
            assert_eq!(
                absent.data(),
                get_popup(WifiStatus::Disconnected, Some("Ignored")).data()
            );
        }
    }
}
