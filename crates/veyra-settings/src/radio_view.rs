//! Native modal presentation of explicitly requested radio actions.
//! This module never receives a submitted passphrase/PIN, only masked length.
use crate::view::{self, Glyph, Hit};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Rect, Transform};
use veyra_ui::{Box2, ChromePalette, Fonts, Painter, TextWeight, rgb, theme_color};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum RadioDialogIcon {
    Wifi,
    Bluetooth,
}
pub(crate) struct RadioFieldView {
    pub label: &'static str,
    pub masked_len: usize,
    pub focused: bool,
}
pub(crate) struct RadioDialogView {
    pub icon: RadioDialogIcon,
    pub title: String,
    pub message: String,
    pub field: Option<RadioFieldView>,
    /// Only a received pairing comparison/display code; never input text.
    pub code: Option<String>,
    pub confirm_label: Option<&'static str>,
    pub cancel_label: &'static str,
    pub can_submit: bool,
    pub remember:Option<bool>,
    pub remember_focused:bool,
}

struct DialogLayout {
    card: Box2,
    field: Option<Box2>,
    code: Option<Box2>,
    remember:Option<Box2>,
    submit: Option<Box2>,
    cancel: Box2,
    message_bottom: f32,
}
impl DialogLayout {
    fn new(w: u32, h: u32, dialog: &RadioDialogView) -> Self {
        // Released 27.2.1 native confirmation: 265×216, R24,
        // stacked primary and Cancel. Input/challenge extends that material.
        let w = w as f32;
        let h = h as f32;
        let width = (if dialog.field.is_some() || dialog.code.is_some() || dialog.remember.is_some() {
            300_f32
        } else {
            265_f32
        })
        .min((w - 20.).max(120.));
        let height = (216_f32
            + if dialog.field.is_some() { 44. } else { 0. }
            + if dialog.code.is_some() { 34. } else { 0. }
            + if dialog.remember.is_some() { 29. } else {0.})
        .min((h - 14.).max(120.));
        let card = Box2::at((w - width) / 2., (h - height) / 2., width, height);
        // Released 27.2.1 alert: 17px inset, 28px pill buttons,
        // 6px gap, 9px lower margin. Preserve the modal's own bounds.
        let button_x = card.x + 17.;
        let button_w = card.w - 34.;
        let cancel = Box2::at(button_x, card.y + card.h - 37., button_w, 28.);
        let submit = dialog
            .confirm_label
            .map(|_| Box2::at(button_x, cancel.y - 34., button_w, 28.));
        let mut bottom = submit.map_or(cancel.y, |b| b.y) - 12.;
        let remember=dialog.remember.map(|_| {
            let r=Box2::at(button_x,bottom-22.,button_w,22.);
            bottom=r.y-7.;
            r
        });
        let field = dialog.field.as_ref().map(|_| {
            let b = Box2::at(button_x, bottom - 29., button_w, 29.);
            bottom = b.y - 20.;
            b
        });
        let code = dialog.code.as_ref().map(|_| {
            let b = Box2::at(button_x, bottom - 31., button_w, 31.);
            bottom = b.y - 8.;
            b
        });
        Self {
            card,
            field,
            code,
            remember,
            submit,
            cancel,
            message_bottom: bottom,
        }
    }
}

pub(crate) fn bounds(w: u32, h: u32, dialog: &RadioDialogView) -> Vec<(Hit, Box2)> {
    let l = DialogLayout::new(w, h, dialog);
    let mut result = vec![(Hit::RadioDialogCancel, l.cancel)];
    if let Some(b) = l.submit
        && dialog.can_submit
    {
        result.push((Hit::RadioDialogSubmit, b));
    }
    if let Some(b) = l.field {
        result.push((Hit::RadioSecretField, b));
    }
    if let Some(b)=l.remember {result.push((Hit::RadioRemember,b));}
    result
}
pub(crate) fn hit(w: u32, h: u32, dialog: &RadioDialogView, p: (f64, f64)) -> Option<Hit> {
    bounds(w, h, dialog)
        .into_iter()
        .find_map(|(hit, b)| b.contains(p).then_some(hit))
}

fn veil(p: &mut Painter<'_>, b: Box2, r: f32, alpha: u8, scale: u32) {
    let path = if r > 0. {
        view::path_round(b, r)
    } else {
        Rect::from_xywh(b.x, b.y, b.w, b.h).map(PathBuilder::from_rect)
    };
    if let Some(path) = path {
        let mut paint = Paint {
            anti_alias: true,
            ..Default::default()
        };
        paint.set_color(Color::from_rgba8(0, 0, 0, alpha));
        p.pixmap_mut().fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::from_scale(scale as f32, scale as f32),
            None,
        );
    }
}

fn wrap(message: &str, width: f32, max: usize, size: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in message.split_whitespace() {
        let next = if current.is_empty() {
            word.to_owned()
        } else {
            format!("{current} {word}")
        };
        if !current.is_empty() && Fonts::bundled_regular_width(&next, size) > width {
            lines.push(std::mem::take(&mut current));
            if lines.len() >= max {
                break;
            }
            current = word.to_owned();
        } else {
            current = next;
        }
    }
    if !current.is_empty() && lines.len() < max {
        lines.push(current);
    }
    lines
}

pub(crate) fn draw(
    p: &mut Painter<'_>,
    w: u32,
    h: u32,
    scale: u32,
    dialog: &RadioDialogView,
    hover: Option<Hit>,
    dark: bool,
) {
    let l = DialogLayout::new(w, h, dialog);
    let c = l.card;
    let palette = ChromePalette::new(dark);
    veil(
        p,
        Box2::at(0., 0., w as f32, h as f32),
        0.,
        if dark { 100 } else { 76 },
        scale,
    );
    for (extent, alpha) in [(12., 4), (9., 8), (6., 13), (3., 18)] {
        veil(
            p,
            Box2::at(
                c.x - extent,
                c.y - extent + 3.,
                c.w + 2. * extent,
                c.h + 2. * extent,
            ),
            24. + extent,
            alpha,
            scale,
        );
    }
    // Same alert proportions as the actual 27.2.1 light reference.
    // Dark material is Veyra's corresponding native glass tint, rather
    // than a claim of a verified dark capture of this exact alert.
    view::gradient(
        p,
        c,
        24.,
        scale,
        &[
            (0., theme_color(dark, 0xf5f5f5, 0x47454a), 255),
            (1., theme_color(dark, 0xe7e7e8, 0x343236), 255),
        ],
        false,
    );
    view::gradient(
        p,
        c.inset(1.5),
        22.5,
        scale,
        &[
            (0., theme_color(dark, 0xefeff0, 0x343236), 255),
            (1., theme_color(dark, 0xeaeaea, 0x2b292e), 255),
        ],
        false,
    );
    let tx = c.x + 24.;
    let text_width = (c.w - 48.).max(0.);
    let titles = wrap(&dialog.title, text_width, 2, 14.);
    for (i, line) in titles.iter().enumerate() {
        let fitted = view::fitted_text(p, line, 14., TextWeight::SemiBold, text_width);
        p.text_weight(
            &fitted,
            tx,
            c.y + 33. + i as f32 * 16.5,
            14.,
            TextWeight::SemiBold,
            palette.ink,
        );
    }
    let baseline = c.y + 33. + titles.len() as f32 * 16.5 + 6.;
    let max = ((l.message_bottom - baseline) / 15.).floor().max(1.) as usize + 1;
    for (i, line) in wrap(&dialog.message, text_width, max, 12.5)
        .iter()
        .enumerate()
    {
        let fitted = view::fitted_text(p, line, 12.5, TextWeight::Regular, text_width);
        p.text(
            &fitted,
            tx,
            baseline + i as f32 * 15.,
            12.5,
            false,
            palette.ink,
        );
    }
    if let (Some(code), Some(b)) = (&dialog.code, l.code) {
        let text = view::fitted_text(p, code, 22., TextWeight::SemiBold, b.w - 10.);
        p.fill(b, 7., theme_color(dark, 0xe8e9ed, 0x383a40));
        p.center(&text, b.x + b.w / 2., b.y + 23., 22., true, palette.ink);
    }
    if let (Some(field), Some(b)) = (&dialog.field, l.field) {
        p.text(field.label, b.x, b.y - 6., 11., false, palette.muted);
        p.fill(
            b,
            6.,
            if field.focused {
                palette.accent
            } else {
                palette.rule
            },
        );
        p.fill(
            b.inset(if field.focused { 1.5 } else { 1. }),
            5.,
            palette.card,
        );
        let icon = match dialog.icon {
            RadioDialogIcon::Wifi => Some(Glyph::Wifi),
            RadioDialogIcon::Bluetooth => Some(Glyph::Bluetooth),
        };
        let tx = if let Some(icon) = icon {
            view::glyph(
                p,
                icon,
                Box2::at(b.x + 7., b.y + 7., 15., 15.),
                scale,
                palette.muted,
                1.6,
            );
            b.x + 29.
        } else {
            b.x + 8.
        };
        let width = (b.x + b.w - tx - 8.).max(0.);
        let n = field.masked_len.min(64);
        let dots = "•".repeat(n);
        let text = if n == 0 {
            if field.focused { "" } else { field.label }
        } else {
            &dots
        };
        let fitted = view::fitted_text(p, text, 14., TextWeight::Regular, width);
        p.text(
            &fitted,
            tx,
            b.y + 19.,
            14.,
            false,
            if n == 0 { palette.muted } else { palette.ink },
        );
        if field.focused && p.measure(&fitted, 14., false) + 3. < width {
            p.fill(
                Box2::at(tx + p.measure(&fitted, 14., false) + 1., b.y + 7., 1., 15.),
                0.,
                palette.accent,
            );
        }
    }
    if let (Some(selected),Some(b))=(dialog.remember,l.remember){
        let control=Box2::at(b.x+2.,b.y+4.,14.,14.);
        if dialog.remember_focused {p.fill(control.inset(-2.),5.,palette.accent);}
        p.fill(control,4.,if selected {palette.accent}else{palette.rule});
        if selected {p.center("✓",control.x+7.,control.y+11.,12.,true,rgb(0xffffff));}
        else {p.fill(control.inset(1.),3.,palette.card);}
        p.text("Запомнить сеть",b.x+23.,b.y+15.,12.5,false,palette.ink);
    }
    if let (Some(label), Some(b)) = (dialog.confirm_label, l.submit) {
        let fill = if !dialog.can_submit {
            theme_color(dark, 0xacc7ea, 0x475c78)
        } else if hover == Some(Hit::RadioDialogSubmit) {
            theme_color(dark, 0x2765d8, 0x3989f4)
        } else {
            theme_color(dark, 0x3175ef, 0x3279eb)
        };
        p.fill(b, b.h / 2., fill);
        p.center(
            label,
            b.x + b.w / 2.,
            b.y + 18.5,
            12.5,
            false,
            rgb(0xffffff),
        );
    }
    let b = l.cancel;
    p.fill(
        b,
        b.h / 2.,
        if hover == Some(Hit::RadioDialogCancel) {
            theme_color(dark, 0xd8d9df, 0x484a50)
        } else {
            theme_color(dark, 0xd9d9da, 0x414044)
        },
    );
    p.center(
        dialog.cancel_label,
        b.x + b.w / 2.,
        b.y + 18.5,
        12.5,
        false,
        palette.ink,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alert_pill_proportions_and_disruption_warning_fit_native_sizes() {
        let dialog = RadioDialogView {
            icon: RadioDialogIcon::Wifi,
            title: "Подключение к Wi-Fi".into(),
            message:
                "Текущее соединение может быть разорвано. Введите пароль для сети «QA Secure»."
                    .into(),
            field: Some(RadioFieldView {
                label: "Пароль",
                masked_len: 5,
                focused: true,
            }),
            code: None,
            confirm_label: Some("Подключить"),
            cancel_label: "Отмена",
            can_submit: true, remember:None,remember_focused:false,
        };
        for (w, h) in [(764, 590), (390, 670), (320, 420)] {
            let l = DialogLayout::new(w, h, &dialog);
            let submit = l.submit.unwrap();
            assert_eq!(submit.h, 28.);
            assert_eq!(l.cancel.h, 28.);
            assert_eq!(l.cancel.y - submit.y - submit.h, 6.);
            let text_width = l.card.w - 48.;
            let titles = wrap(&dialog.title, text_width, 2, 14.);
            let baseline = l.card.y + 33. + titles.len() as f32 * 16.5 + 6.;
            let all = wrap(&dialog.message, text_width, 24, 12.5);
            assert_eq!(all.join(" "), dialog.message);
            assert!(baseline + (all.len() - 1) as f32 * 15. <= l.message_bottom);
        }
    }
    #[test]
    fn modal_geometry_keeps_actions_inside_and_disabled_has_no_hit() {
        let mut dialog = RadioDialogView {
            icon: RadioDialogIcon::Wifi,
            title: "Подключение".into(),
            message: "Тестовая сеть".into(),
            field: Some(RadioFieldView {
                label: "Пароль",
                masked_len: 0,
                focused: true,
            }),
            code: None,
            confirm_label: Some("Подключить"),
            cancel_label: "Отмена",
            can_submit: false, remember:None,remember_focused:false,
        };
        for (w, h) in [(764, 590), (380, 300)] {
            let b = bounds(w, h, &dialog);
            assert_eq!(b.len(), 2);
            assert!(b.iter().all(|(_, r)| r.x >= 0.
                && r.y >= 0.
                && r.x + r.w <= w as f32
                && r.y + r.h <= h as f32));
            let l = DialogLayout::new(w, h, &dialog);
            let submit = l.submit.unwrap();
            let pt = (
                f64::from(submit.x + submit.w / 2.),
                f64::from(submit.y + submit.h / 2.),
            );
            assert!(hit(w, h, &dialog, pt).is_none());
        }
        dialog.can_submit = true;
        assert!(
            bounds(380, 300, &dialog)
                .iter()
                .any(|(h, _)| *h == Hit::RadioDialogSubmit)
        );
        assert!(hit(380, 300, &dialog, (1., 1.)).is_none());
    }
}
