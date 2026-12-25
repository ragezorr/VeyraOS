//! Session-only power confirmations. The shell has no access to the host's
//! power management or session APIs. The compositor owns the requested action.
use crate::{
    ControlGlassTile, Layer, Layout, Rect, SessionAction, filled, outlined, rgba, stop, svg_rect,
};
use tiny_skia::{FillRule, LinearGradient, Mask, Paint, Point, SpreadMode, Transform};
use veyra_ui::{Box2, Fonts, Icon, Painter, TextWeight, rgb};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerDialogButton {
    Cancel,
    Confirm,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PowerDialogView {
    pub action: SessionAction,
    pub native: bool,
    pub focused: PowerDialogButton,
    /// Only an explicit keyboard navigation gesture makes focus visible.
    pub show_focus: bool,
    /// Retain a refused action as an explicit message, never as a fake success.
    pub error: Option<&'static str>,
}
/// Stable authored row indices include separators, so visual labels never
/// serve as command identity.
pub fn session_action(index: usize) -> Option<SessionAction> {
    Some(match index {
        5 => SessionAction::Sleep,
        6 => SessionAction::Restart,
        7 => SessionAction::Shutdown,
        9 => SessionAction::Lock,
        10 => SessionAction::Logout,
        _ => return None,
    })
}
const PAD: i32 = 16;
const TEXT_PAD: f32 = 22.;
const SHADOW: i32 = 24;
const RADIUS: f32 = 25.;
const BUTTON_H: i32 = 28;
const BODY_SIZE: f32 = 13.;
fn copy(action: SessionAction) -> (&'static str, &'static str, &'static str, Icon) {
    match action {
        SessionAction::Restart => (
            "Перезагрузить Veyra?",
            "Перезапустится только сеанс Veyra. Компьютер и основная ОС продолжат работу.",
            "Перезагрузить",
            Icon::Power,
        ),
        SessionAction::Shutdown => (
            "Выключить Veyra?",
            "Завершится только сеанс Veyra. Компьютер и основная ОС продолжат работу.",
            "Выключить",
            Icon::Power,
        ),
        SessionAction::Logout => (
            "Выйти из Veyra?",
            "Сеанс Veyra завершится, откроется экран входа Veyra. Основная ОС не изменится.",
            "Выйти",
            Icon::User,
        ),
        SessionAction::Sleep => (
            "Перевести Veyra в сон?",
            "Только экран Veyra перейдёт в сон. Компьютер продолжит работу.",
            "Сон",
            Icon::Moon,
        ),
        SessionAction::Lock => (
            "Заблокировать Veyra?",
            "Заблокируется только рабочий стол Veyra. Основная ОС не изменится.",
            "Заблокировать",
            Icon::Lock,
        ),
    }
}
fn native_copy(action:SessionAction)->(&'static str,&'static str,&'static str,Icon) {match action {
    SessionAction::Restart=>("Перезагрузить?","Открытые приложения Veyra будут завершены после сохранения. Компьютер перезагрузится.","Перезагрузить",Icon::Power),
    SessionAction::Shutdown=>("Выключить?","Открытые приложения Veyra будут завершены после сохранения. Компьютер выключится.","Выключить",Icon::Power),
    SessionAction::Logout=>("Выйти из сеанса?","Открытые приложения Veyra будут завершены. Затем откроется экран входа.","Выйти",Icon::User),
    SessionAction::Sleep=>("Перейти в сон?","Компьютер перейдёт в спящий режим. После пробуждения откроется экран блокировки.","Сон",Icon::Moon),
    SessionAction::Lock=>("Заблокировать экран?","Рабочий стол будет скрыт экраном блокировки.","Заблокировать",Icon::Lock),
}}
pub fn power_dialog_bounds(layout: &Layout, view: &PowerDialogView) -> Option<Rect> {
    let w = layout.bar().width as i32;
    let h = layout.height as i32;
    let width = (w - 24).min(272);
    let height = if view.error.is_some() { 276 } else { 234 };
    if width < 230 || h < height + 20 {
        return None;
    }
    Some(Rect {
        x: (w - width) / 2,
        y: (h - height) / 2,
        width: width as u32,
        height: height as u32,
    })
}
/// Exact logical panel shape for the compositor's rounded backdrop material.
/// The texture carries only coat/edge/art/text/shadow in live mode.
pub fn power_dialog_patch(layout: &Layout, view: &PowerDialogView) -> Option<ControlGlassTile> {
    let b = power_dialog_bounds(layout, view)?;
    Some(ControlGlassTile {
        x: b.x as f32,
        y: b.y as f32,
        width: b.width as f32,
        height: b.height as f32,
        radius: RADIUS,
    })
}
pub fn power_dialog_button_bounds(
    layout: &Layout,
    view: &PowerDialogView,
    button: PowerDialogButton,
) -> Option<Rect> {
    let b = power_dialog_bounds(layout, view)?;
    let width = (b.width as i32 - 2 * PAD - 8) / 2;
    let x = b.x
        + PAD
        + if button == PowerDialogButton::Confirm {
            width + 8
        } else {
            0
        };
    Some(Rect {
        x,
        y: b.y + b.height as i32 - PAD - BUTTON_H,
        width: width as u32,
        height: BUTTON_H as u32,
    })
}
pub fn power_dialog_hit(
    layout: &Layout,
    view: &PowerDialogView,
    x: f64,
    y: f64,
) -> Option<PowerDialogButton> {
    [PowerDialogButton::Cancel, PowerDialogButton::Confirm]
        .into_iter()
        .find(|button| {
            (*button != PowerDialogButton::Confirm || view.error.is_none())
                && power_dialog_button_bounds(layout, view, *button)
                    .is_some_and(|r| r.contains(x, y))
        })
}
fn fit(text: &str, w: f32, size: f32, fonts: &Fonts) -> String {
    if fonts.text_width(text, size, TextWeight::Regular) <= w {
        return text.into();
    }
    let mut s = String::new();
    for ch in text.chars() {
        if fonts.text_width(&format!("{s}{ch}…"), size, TextWeight::Regular) > w {
            break;
        }
        s.push(ch)
    }
    s.push('…');
    s
}
fn lines(text: &str, w: f32, size: f32, fonts: &Fonts, max: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace().take(64) {
        let next = if cur.is_empty() {
            word.into()
        } else {
            format!("{cur} {word}")
        };
        if fonts.text_width(&next, size, TextWeight::Regular) <= w || cur.is_empty() {
            cur = next
        } else {
            lines.push(std::mem::take(&mut cur));
            cur = word.into()
        }
    }
    if !cur.is_empty() {
        lines.push(cur)
    }
    let truncated = lines.len() > max;
    lines.truncate(max);
    if truncated {
        if let Some(last) = lines.last_mut() {
            last.push('…')
        }
    }
    lines.into_iter().map(|s| fit(&s, w, size, fonts)).collect()
}
/// Opaque CPU fallback with the same foreground/geometry as live material.
pub fn render_power_dialog(
    layout: &Layout,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    view: &PowerDialogView,
) -> Option<Layer> {
    render_power_dialog_with_material(layout, scale, dark, fonts, view, false)
}
fn gradient(
    p: &mut Painter<'_>,
    rect: Box2,
    radius: f32,
    scale: u32,
    colors: [(u32, u8); 2],
) -> Option<()> {
    let path = svg_rect(rect.x, rect.y, rect.w, rect.h, radius)?;
    let paint = Paint {
        shader: LinearGradient::new(
            Point::from_xy(rect.x, rect.y),
            Point::from_xy(rect.x + rect.w, rect.y + rect.h),
            vec![
                stop(0., colors[0].0, colors[0].1),
                stop(1., colors[1].0, colors[1].1),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        )?,
        anti_alias: true,
        ..Default::default()
    };
    p.pixmap_mut().fill_path(
        &path,
        &paint,
        FillRule::Winding,
        Transform::from_scale(scale as f32, scale as f32),
        None,
    );
    Some(())
}
fn soft_shadow(p: &mut Painter<'_>, shape: &tiny_skia::Path, scale: u32, dark: bool) -> Option<()> {
    let pix = p.pixmap_mut();
    let w = pix.width() as usize;
    let h = pix.height() as usize;
    let k = scale as usize;
    let mut mask = Mask::new(pix.width(), pix.height())?;
    mask.fill_path(
        shape,
        FillRule::Winding,
        true,
        Transform::from_scale(scale as f32, scale as f32),
    );
    let mut broad = mask.data().to_vec();
    let mut contact = broad.clone();
    crate::dock_menu::blur_alpha(&mut broad, w, h, &[5 * k, 6 * k, 6 * k]);
    crate::dock_menu::blur_alpha(&mut contact, w, h, &[k, 2 * k]);
    for (i, pixel) in pix.data_mut().chunks_exact_mut(4).enumerate() {
        let sample = |src: &[u8], offset: usize| {
            if i / w >= offset {
                f32::from(src[i - offset * w]) / 255.
            } else {
                0.
            }
        };
        let outside = 1. - f32::from(mask.data()[i]) / 255.;
        let alpha = (sample(&broad, 4 * k) * if dark { 0.48 } else { 0.37 }
            + sample(&contact, k) * if dark { 0.30 } else { 0.22 })
            * outside;
        pixel[3] = (alpha * 255.).round() as u8;
    }
    Some(())
}
fn center_over(
    p: &mut Painter<'_>,
    text: &str,
    x: f32,
    y: f32,
    size: f32,
    weight: TextWeight,
    color: veyra_ui::Ink,
) {
    let width = p.measure_weight(text, size, weight);
    p.text_over(text, (x - width * 0.5, y), size, weight, color);
}
fn button_text_size(text: &str, width: f32, fonts: &Fonts) -> f32 {
    let measured = fonts.text_width(text, 13., TextWeight::Medium).max(1.);
    (13. * (width - 10.) / measured).clamp(11., 13.)
}
/// Live mode is a premultiplied translucent coat and crisp foreground over
/// the caller's blurred, clipped backdrop. Fallback supplies an opaque warm
/// material gradient, not a blank white card or a fabricated glass sample.
pub fn render_power_dialog_with_material(
    layout: &Layout,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    view: &PowerDialogView,
    live_backdrop: bool,
) -> Option<Layer> {
    let b = power_dialog_bounds(layout, view)?;
    let s = SHADOW as f32;
    let w = b.width as f32;
    let h = b.height as f32;
    let mut p = Painter::new(
        b.width + 2 * SHADOW as u32,
        b.height + 2 * SHADOW as u32,
        scale,
        fonts,
    )?;
    let tf = Transform::from_scale(scale as f32, scale as f32);
    let panel = Box2::at(s, s, w, h);
    let shape = svg_rect(panel.x, panel.y, panel.w, panel.h, RADIUS)?;
    soft_shadow(&mut p, &shape, scale, dark)?;
    // The actual Golden Gate reference acquires warm ambient color from the
    // backdrop. Keep that influence in live mode; the fallback has a restrained
    // warm highlight instead of assuming a particular wallpaper is present.
    let coat = match (dark, live_backdrop) {
        (false, true) => [(0xe6d8cc, 184), (0xf7ece5, 200)],
        (false, false) => [(0xe5d5c8, 255), (0xf6e9e2, 255)],
        (true, true) => [(0x353438, 200), (0x26272c, 190)],
        (true, false) => [(0x3d393b, 255), (0x2a2b30, 255)],
    };
    gradient(&mut p, panel, RADIUS, scale, coat)?;
    // Fine luminous inner rim and slight contact edge, not an opaque outline.
    outlined(
        p.pixmap_mut(),
        &shape,
        rgba(
            if dark { 0x08090c } else { 0x927d70 },
            if dark { 113 } else { 63 },
        ),
        0.85,
        tf,
    );
    outlined(
        p.pixmap_mut(),
        &svg_rect(s + 0.75, s + 0.75, w - 1.5, h - 1.5, RADIUS - 0.75)?,
        rgba(
            if dark { 0xf0e9e7 } else { 0xffffff },
            if dark { 57 } else { 154 },
        ),
        0.8,
        tf,
    );
    let ink = rgb(if dark { 0xf5f1f0 } else { 0x25211f });
    let body_ink = rgb(if dark { 0xe5e0df } else { 0x38312e });
    let accent = 0x087cf7;
    let (title, body, label, icon) = if view.native {native_copy(view.action)} else {copy(view.action)};
    // Both choices always use the same typography. On a compact viewport,
    // fit the longer real action once rather than shrinking one button alone.
    let button_width =
        power_dialog_button_bounds(layout, view, PowerDialogButton::Confirm)?.width as f32;
    let common_button_size = button_text_size(label, button_width, fonts).min(button_text_size(
        "Отмена",
        button_width,
        fonts,
    ));
    // Veyra's own vector power symbol, with the size/placement of the
    // real alert's artwork; not Apple artwork or a generic alert placeholder.
    let art = Box2::at(s + TEXT_PAD, s + 22., 50., 50.);
    filled(
        p.pixmap_mut(),
        &svg_rect(art.x + 1., art.y + 2., art.w, art.h, 13.)?,
        rgba(0x21160f, 36),
        tf,
    );
    gradient(
        &mut p,
        art,
        13.,
        scale,
        if dark {
            [(0x77757c, 144), (0x403c44, 174)]
        } else {
            [(0xffffff, 154), (0xcdb8a9, 156)]
        },
    )?;
    outlined(
        p.pixmap_mut(),
        &svg_rect(art.x + 0.5, art.y + 0.5, art.w - 1., art.h - 1., 12.5)?,
        rgba(0xffffff, if dark { 64 } else { 172 }),
        0.8,
        tf,
    );
    p.icon(
        icon,
        Box2::at(art.x + 8., art.y + 8., 34., 34.),
        if dark {
            [246, 243, 243, 255]
        } else {
            [66, 55, 52, 255]
        },
    );
    // Source-over glyph coverage preserves the actual glass alpha, including
    // antialiased edges. The backdrop blur can never sample this foreground.
    let body_width = w - 2. * TEXT_PAD;
    p.text_over(
        &fit(title, body_width, 15., fonts),
        (s + TEXT_PAD, s + 102.),
        15.,
        TextWeight::SemiBold,
        ink,
    );
    for (i, line) in lines(body, body_width, BODY_SIZE, fonts, 5)
        .iter()
        .enumerate()
    {
        p.text_over(
            line,
            (s + TEXT_PAD, s + 124. + i as f32 * 16.),
            BODY_SIZE,
            TextWeight::Regular,
            body_ink,
        );
    }
    if let Some(error) = view.error {
        for (i, line) in lines(error, body_width, 12., fonts, 3).iter().enumerate() {
            p.text_over(
                line,
                (s + TEXT_PAD, s + 197. + i as f32 * 14.),
                12.,
                TextWeight::Medium,
                rgb(if dark { 0xffb8ac } else { 0x942d25 }),
            );
        }
    }
    for button in [PowerDialogButton::Cancel, PowerDialogButton::Confirm] {
        let r = power_dialog_button_bounds(layout, view, button)?;
        let x = s + (r.x - b.x) as f32;
        let y = s + (r.y - b.y) as f32;
        let rw = r.width as f32;
        let rh = r.height as f32;
        let rect = Box2::at(x, y, rw, rh);
        let radius = rh * 0.5;
        let enabled = button != PowerDialogButton::Confirm || view.error.is_none();
        let confirm = button == PowerDialogButton::Confirm;
        if confirm && enabled {
            gradient(
                &mut p,
                rect,
                radius,
                scale,
                [(0x0087ff, 255), (0x0876ee, 255)],
            )?;
        } else {
            filled(
                p.pixmap_mut(),
                &svg_rect(x, y, rw, rh, radius)?,
                rgba(
                    if dark { 0xc8c5c4 } else { 0x856f64 },
                    if enabled { 39 } else { 24 },
                ),
                tf,
            );
        }
        if view.show_focus && view.focused == button && enabled {
            // Golden Gate buttons have the same silhouette regardless of
            // focus. Keep the accessibility indicator entirely *inside* the
            // pill: even stroke coverage and AA stay within the hit bounds.
            const INSET: f32 = 1.5;
            outlined(
                p.pixmap_mut(),
                &svg_rect(
                    x + INSET,
                    y + INSET,
                    rw - 2. * INSET,
                    rh - 2. * INSET,
                    radius - INSET,
                )?,
                rgba(
                    if confirm { 0xf2f8ff } else { accent },
                    if confirm {
                        173
                    } else if dark {
                        174
                    } else {
                        145
                    },
                ),
                1.,
                tf,
            );
        }
        let color = if !enabled {
            rgb(if dark { 0xa9a4a5 } else { 0x72655e })
        } else if confirm {
            rgb(0xffffff)
        } else {
            ink
        };
        let text = if confirm { label } else { "Отмена" };
        // Keep the real action name readable even on the narrowest supported
        // alert; never ellipsize the safety-critical confirmation verb.
        center_over(
            &mut p,
            text,
            x + rw * 0.5,
            y + rh * 0.5 + common_button_size * 0.345,
            common_button_size,
            TextWeight::Medium,
            color,
        );
    }
    Some(Layer {
        pixmap: p.finish(),
        x: b.x - SHADOW,
        y: b.y - SHADOW,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_power_copy_is_explicit_and_fits_compact_dialog() {
        let fonts=Fonts::load().unwrap();let layout=Layout::new(254,670);
        for action in [SessionAction::Restart,SessionAction::Shutdown,SessionAction::Sleep,SessionAction::Logout] {
            let view=PowerDialogView {action,native:true,focused:PowerDialogButton::Cancel,show_focus:false,error:None};
            let b=power_dialog_bounds(&layout,&view).unwrap();let (title,body,_,_)=native_copy(action);
            let width=b.width as f32-2.*TEXT_PAD;
            assert!(fonts.text_width(title,15.,TextWeight::SemiBold)<=width);
            assert_eq!(lines(body,width,BODY_SIZE,&fonts,8).join(" "),body);
            assert!(lines(body,width,BODY_SIZE,&fonts,8).len()<=4);
            assert!(!body.contains("Основная ОС"));
        }
    }
    #[test]
    fn compact_dialog_copy_and_material_preserve_scope_and_real_glass() {
        let fonts = Fonts::load().unwrap();
        let narrow = Layout::new(254, 670);
        for action in [
            SessionAction::Restart,
            SessionAction::Shutdown,
            SessionAction::Logout,
            SessionAction::Sleep,
            SessionAction::Lock,
        ] {
            let v = PowerDialogView {
                action,
                native: false,
                focused: PowerDialogButton::Cancel,
                show_focus: false,
                error: None,
            };
            let b = power_dialog_bounds(&narrow, &v).unwrap();
            let (title, body, label, _) = copy(action);
            let text_width = b.width as f32 - 2. * TEXT_PAD;
            let wrapped = lines(body, text_width, BODY_SIZE, &fonts, 8);
            assert_eq!(
                wrapped.join(" "),
                body,
                "nested-only warning must never truncate"
            );
            assert!(
                wrapped.len() <= 4,
                "modal warning overlaps buttons: {wrapped:?}"
            );
            assert!(fonts.text_width(title, 15., TextWeight::SemiBold) <= text_width);
            let button =
                power_dialog_button_bounds(&narrow, &v, PowerDialogButton::Confirm).unwrap();
            let size = button_text_size(label, button.width as f32, &fonts);
            assert!(fonts.text_width(label, size, TextWeight::Medium) <= button.width as f32 - 8.);
        }
        let layout = Layout::new(1000, 670);
        let v = PowerDialogView {
            action: SessionAction::Shutdown,
                native: false,
            focused: PowerDialogButton::Cancel,
            show_focus: false,
            error: None,
        };
        let b = power_dialog_bounds(&layout, &v).unwrap();
        assert_eq!((b.width, b.height), (272, 234));
        let patch = power_dialog_patch(&layout, &v).unwrap();
        assert_eq!(
            (patch.x, patch.y, patch.width, patch.height, patch.radius),
            (
                b.x as f32,
                b.y as f32,
                b.width as f32,
                b.height as f32,
                RADIUS
            )
        );
        for dark in [false, true] {
            for scale in [1, 2] {
                let cpu = render_power_dialog(&layout, scale, dark, &fonts, &v).unwrap();
                let live =
                    render_power_dialog_with_material(&layout, scale, dark, &fonts, &v, true)
                        .unwrap();
                assert_eq!(
                    (live.x, live.y, live.pixmap.width(), live.pixmap.height()),
                    (cpu.x, cpu.y, cpu.pixmap.width(), cpu.pixmap.height())
                );
                let sample = |layer: &Layer, x: u32, y: u32| {
                    layer
                        .pixmap
                        .pixel((x + SHADOW as u32) * scale, (y + SHADOW as u32) * scale)
                        .unwrap()
                };
                let p = sample(&live, b.width - 34, 40);
                assert!(
                    (175..=210).contains(&p.alpha()),
                    "live blank coat must transmit actual backdrop: {}",
                    p.alpha()
                );
                assert_eq!(sample(&cpu, b.width - 34, 40).alpha(), 255);
                assert_ne!(
                    sample(&cpu, b.width - 34, 40),
                    sample(&cpu, b.width - 34, 160),
                    "fallback is a material gradient"
                );
                for layer in [&live, &cpu] {
                    assert!(
                        layer
                            .pixmap
                            .data()
                            .chunks_exact(4)
                            .all(|p| p[..3].iter().all(|&c| c <= p[3])),
                        "invalid premultiplied material pixels"
                    );
                    assert_eq!(layer.pixmap.pixel(0, 0).unwrap().alpha(), 0);
                    let shadow = layer
                        .pixmap
                        .pixel(
                            (SHADOW as u32 + b.width / 2) * scale,
                            (SHADOW as u32 + b.height + 5) * scale,
                        )
                        .unwrap();
                    assert!(
                        (1..=180).contains(&shadow.alpha()),
                        "soft shadow outside body"
                    );
                }
            }
        }
    }
    #[test]
    fn focused_pills_keep_equal_silhouettes_and_identical_baselines() {
        let fonts = Fonts::load().unwrap();
        for width in [254, 1000] {
            let layout = Layout::new(width, 670);
            let base = PowerDialogView {
                action: SessionAction::Restart,
                native: false,
                focused: PowerDialogButton::Cancel,
                show_focus: true,
                error: None,
            };
            let left =
                power_dialog_button_bounds(&layout, &base, PowerDialogButton::Cancel).unwrap();
            let right =
                power_dialog_button_bounds(&layout, &base, PowerDialogButton::Confirm).unwrap();
            assert_eq!(
                (left.width, left.height, left.y),
                (right.width, right.height, right.y)
            );
            assert_eq!(right.x - (left.x + left.width as i32), 8);
            assert_eq!(left.height, 28);
            if width == 1000 {
                assert_eq!(left.width, 116);
            }
            for dark in [false, true] {
                for scale in [1, 2] {
                    for live in [false, true] {
                        let cancel = render_power_dialog_with_material(
                            &layout, scale, dark, &fonts, &base, live,
                        )
                        .unwrap();
                        let confirm = render_power_dialog_with_material(
                            &layout,
                            scale,
                            dark,
                            &fonts,
                            &PowerDialogView {
                                focused: PowerDialogButton::Confirm,
                                ..base
                            },
                            live,
                        )
                        .unwrap();
                        assert_eq!(
                            (
                                cancel.x,
                                cancel.y,
                                cancel.pixmap.width(),
                                cancel.pixmap.height()
                            ),
                            (
                                confirm.x,
                                confirm.y,
                                confirm.pixmap.width(),
                                confirm.pixmap.height()
                            )
                        );
                        // Logical selection does not paint a ring without explicit keyboard navigation.
                        let hidden_cancel = render_power_dialog_with_material(
                            &layout,
                            scale,
                            dark,
                            &fonts,
                            &PowerDialogView {
                                show_focus: false,
                                ..base
                            },
                            live,
                        )
                        .unwrap();
                        let hidden_confirm = render_power_dialog_with_material(
                            &layout,
                            scale,
                            dark,
                            &fonts,
                            &PowerDialogView {
                                focused: PowerDialogButton::Confirm,
                                show_focus: false,
                                ..base
                            },
                            live,
                        )
                        .unwrap();
                        assert_eq!(hidden_cancel.pixmap.data(), hidden_confirm.pixmap.data());
                        assert_ne!(hidden_cancel.pixmap.data(), cancel.pixmap.data());
                        assert_ne!(hidden_confirm.pixmap.data(), confirm.pixmap.data());
                        let mut changed = [0usize; 2];
                        for (i, (a, b)) in cancel
                            .pixmap
                            .data()
                            .chunks_exact(4)
                            .zip(confirm.pixmap.data().chunks_exact(4))
                            .enumerate()
                        {
                            if a == b {
                                continue;
                            }
                            let x = f64::from(cancel.x)
                                + (i % cancel.pixmap.width() as usize) as f64 / f64::from(scale)
                                + 0.5 / f64::from(scale);
                            let y = f64::from(cancel.y)
                                + (i / cancel.pixmap.width() as usize) as f64 / f64::from(scale)
                                + 0.5 / f64::from(scale);
                            assert!(
                                left.contains(x, y) || right.contains(x, y),
                                "focus changed pixels outside pill: {x},{y}, DPR={scale}"
                            );
                            let r = if left.contains(x, y) {
                                changed[0] += 1;
                                left
                            } else {
                                changed[1] += 1;
                                right
                            };
                            // A rectangle test alone misses the rounded corner
                            // cutouts. At 1× even the antialias sample center must
                            // be within the actual 14-unit capsule silhouette.
                            let radius = f64::from(r.height) * 0.5;
                            let cx = x.clamp(
                                f64::from(r.x) + radius,
                                f64::from(r.x) + f64::from(r.width) - radius,
                            );
                            let cy = f64::from(r.y) + radius;
                            assert!(
                                (x - cx).hypot(y - cy) <= radius,
                                "focus leaked into the rounded corner at {x},{y}, DPR={scale}"
                            );
                            // Center strip contains the text and button fill. These
                            // pixels must be identical across focus; only the inset
                            // outline should change. No different label size/baseline.
                            if x >= f64::from(r.x + 14) && x < f64::from(r.x + r.width as i32 - 14)
                            {
                                assert!(
                                    y < f64::from(r.y + 4)
                                        || y >= f64::from(r.y + r.height as i32 - 4),
                                    "focus touched the button label or center fill at {x},{y}"
                                );
                            }
                        }
                        assert!(
                            changed[0] > 0 && changed[1] > 0,
                            "keyboard focus must remain visibly accessible"
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn exact_session_rows_and_modal_buttons_are_safe_in_both_themes_and_scales() {
        let f = Fonts::load().unwrap();
        for (row, action) in [
            (5, SessionAction::Sleep),
            (6, SessionAction::Restart),
            (7, SessionAction::Shutdown),
            (9, SessionAction::Lock),
            (10, SessionAction::Logout),
        ] {
            assert_eq!(session_action(row), Some(action));
        }
        for invalid in [0, 1, 2, 3, 4, 8, 11] {
            assert_eq!(session_action(invalid), None)
        }
        for width in [320, 1000] {
            let l = Layout::new(width, 670);
            for action in [
                SessionAction::Restart,
                SessionAction::Shutdown,
                SessionAction::Logout,
            ] {
                for error in [
                    None,
                    Some("Не удалось завершить сеанс. Открыты внешние приложения."),
                ] {
                    let v = PowerDialogView {
                        action,
                native: false,
                        focused: PowerDialogButton::Cancel,
                        show_focus: false,
                        error,
                    };
                    let b = power_dialog_bounds(&l, &v).unwrap();
                    assert!(b.x >= 0 && b.x + b.width as i32 <= width as i32);
                    for button in [PowerDialogButton::Cancel, PowerDialogButton::Confirm] {
                        let r = power_dialog_button_bounds(&l, &v, button).unwrap();
                        assert_eq!(
                            power_dialog_hit(
                                &l,
                                &v,
                                (r.x + r.width as i32 / 2) as f64,
                                (r.y + r.height as i32 / 2) as f64
                            ),
                            if button == PowerDialogButton::Confirm && error.is_some() {
                                None
                            } else {
                                Some(button)
                            }
                        )
                    }
                    assert_eq!(power_dialog_hit(&l, &v, 0., 0.), None);
                    for dark in [false, true] {
                        for scale in [1, 2] {
                            let layer = render_power_dialog(&l, scale, dark, &f, &v).unwrap();
                            assert_eq!(layer.pixmap.width(), (b.width + 2 * SHADOW as u32) * scale);
                            assert!(layer.pixmap.data().iter().any(|x| *x > 0));
                        }
                    }
                }
            }
        }
    }
}
