//! Nested Veyra session presentation, NOT a host authentication boundary.
//! Date/time and optional device status are supplied by the compositor.
//! Password mode consumes only bounded masked length and typed feedback; no
//! plaintext credentials, account enumeration, verification or system calls.
use crate::{Layer, Layout, Rect, filled, linear, outlined, rgba, stop, svg_rect};
use std::sync::OnceLock;
use tiny_skia::{FilterQuality, PathBuilder, PixmapPaint, Transform};
use veyra_ui::{Fonts, Painter, Pixmap, TextWeight, rgb};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionScreen {
    #[default]
    Desktop,
    Locked,
    Sleeping,
    Login,
    Ending,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionAction {
    Lock,
    Sleep,
    Logout,
    Restart,
    Shutdown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionAuthMode {
    #[default]
    Demo,
    Password,
    Unavailable,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionAuthFeedback {
    #[default]
    Ready,
    Verifying,
    Invalid,
    RateLimited,
    ConfigurationError,
}
/// The shell receives no plaintext password or editable text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionAuthView {
    pub mode: SessionAuthMode,
    pub masked_len: u8,
    pub field_focused: bool,
    pub feedback: SessionAuthFeedback,
    pub retry_seconds: u16,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LockScreenView {
    pub screen: SessionScreen,
    /// Localized date and clock from the real wall-clock source.
    pub date: String,
    pub time: String,
    /// Unknown device state is omitted, never invented.
    pub battery_percent: Option<u8>,
    pub network_connected: Option<bool>,
    /// Read-only actual configured keyboard source on the secure screen.
    pub input_source: Option<veyra_ui::input_sources::Source>,
    /// Modal input feedback; no implicit focus ring on entry.
    pub primary_hovered: bool,
    pub primary_pressed: bool,
    pub primary_focused: bool,
    pub auth: SessionAuthView,
}

#[derive(Clone, Copy, Debug)]
struct LockGeometry {
    center_x: f32,
    date_baseline: f32,
    date_size: f32,
    time_baseline: f32,
    time_size: f32,
    avatar_y: f32,
    avatar_size: f32,
    name_baseline: f32,
    name_size: f32,
    button: Rect,
    disclaimer_baseline: f32,
}

fn geometry(l: &Layout) -> LockGeometry {
    let (w, h) = (l.width as f32, l.height as f32);
    let center_x = w * 0.5;
    // The 27 Golden Gate Login Window source is 2816x1762 at 2x.
    // Its date ends at ~12% of the height and the clock at ~24%.
    // Relative proportions preserve the abundant central negative space.
    let date_size = (h * 0.026).clamp(11., 25.).min(w * 0.07);
    let time_size = (h * 0.133).clamp(28., 122.).min(w * 0.23);
    let date_baseline = (h * 0.118).max(date_size + 5.);
    let time_baseline = (h * 0.236).max(date_baseline + time_size * 0.88);

    // A single clearly identified demo user, with a distinct action
    // button rather than a lookalike password entry. Compact output
    // proportionally compresses the group but keeps its hit bounds.
    let k = (h / 500.).clamp(0.45, 1.);
    let avatar_size = (h * 0.052).clamp(30., 54.).min(w * 0.18);
    let button_width = (164. * k).max(126.).min((w - 20.).max(1.));
    let button_height = (33. * k).max(26.).min(h * 0.18);
    let footer_margin = (h * 0.057).max(10.);
    let disclaimer_baseline = h - footer_margin;
    let button_bottom = disclaimer_baseline - 12. * k;
    let button_y = (button_bottom - button_height).max(0.);
    let name_size = (14. * k).max(10.).min(w * 0.06);
    let name_baseline = button_y - 9. * k;
    let avatar_y = name_baseline - name_size - 6. * k - avatar_size;
    let button_x = (center_x - button_width * 0.5).round() as i32;
    LockGeometry {
        center_x,
        date_baseline,
        date_size,
        time_baseline,
        time_size,
        avatar_y,
        avatar_size,
        name_baseline,
        name_size,
        button: Rect {
            x: button_x.max(0),
            y: button_y.round() as i32,
            width: button_width.round().max(1.) as u32,
            height: button_height.round().max(1.) as u32,
        },
        disclaimer_baseline,
    }
}

/// Exact button bounds shared by input and painting. Sleeping, ending,
/// and ordinary desktop have no implicit credential/unlock hit target.
pub fn session_primary_button(l: &Layout, screen: SessionScreen) -> Option<Rect> {
    if !matches!(screen, SessionScreen::Locked | SessionScreen::Login)
        || l.width < 120
        || l.height < 220
    {
        return None;
    }
    Some(geometry(l).button)
}

/// Password entry is a separate target, never the submit button. The
/// compositor must independently gate it to configured Password mode.
pub fn session_password_field(l: &Layout, screen: SessionScreen) -> Option<Rect> {
    let submit = session_primary_button(l, screen)?;
    let width = 220_u32.min(l.width.saturating_sub(20));
    let height = submit.height;
    let x = (l.width - width) as i32 / 2;
    let y = submit.y - height as i32 - 8;
    (y >= 0).then_some(Rect {
        x,
        y,
        width,
        height,
    })
}

fn wallpaper(dark: bool) -> Option<&'static Pixmap> {
    static LIGHT: OnceLock<Option<Pixmap>> = OnceLock::new();
    static DARK: OnceLock<Option<Pixmap>> = OnceLock::new();
    if dark {
        DARK.get_or_init(|| {
            Pixmap::decode_png(include_bytes!(
                "../../../design/reference/v41/wallpaper-dark.png"
            ))
            .ok()
        })
        .as_ref()
    } else {
        LIGHT
            .get_or_init(|| {
                Pixmap::decode_png(include_bytes!(
                    "../../../design/reference/v41/wallpaper-light.png"
                ))
                .ok()
            })
            .as_ref()
    }
}

fn center_text(
    p: &mut Painter<'_>,
    text: &str,
    cx: f32,
    baseline: f32,
    size: f32,
    weight: TextWeight,
    max_width: f32,
    color: [u8; 3],
    shadow: bool,
) {
    if text.is_empty() || size <= 0. || max_width <= 0. {
        return;
    }
    let width = p.measure_weight(text, size, weight);
    let size = if width > max_width {
        size * max_width / width
    } else {
        size
    };
    let left = cx - p.measure_weight(text, size, weight) * 0.5;
    if shadow {
        p.text_over(text, (left, baseline + 1.), size, weight, rgb(0x272633));
    }
    p.text_over(text, (left, baseline), size, weight, color);
}

/// Render an antialiased text coverage mask only around the glyphs, then
/// composite a translucent, smoothly shaded ink into the actual wallpaper
/// pixels. This preserves the original Veyra wallpaper's spatial color in
/// the numerals. No capture/blur of a desktop, and no black drop shadow.
#[allow(clippy::too_many_arguments)]
fn glass_text(
    p: &mut Painter<'_>,
    fonts: &Fonts,
    text: &str,
    cx: f32,
    baseline: f32,
    size: f32,
    weight: TextWeight,
    max_width: f32,
    scale: u32,
    dark: bool,
    clock: bool,
) -> Option<()> {
    if text.is_empty() || size <= 0. || max_width <= 0. {
        return Some(());
    }
    // Keep digits on a stable grid so a changing time does not jump
    // side-to-side: a narrow "1" still occupies its digit advance.
    let tabular = clock && text.chars().all(|c| c.is_ascii_digit() || c == ':');
    let measure = |size| {
        if tabular {
            let advance = ('0'..='9')
                .map(|c| p.measure_weight(&c.to_string(), size, weight))
                .fold(0_f32, f32::max);
            let colon = p.measure_weight(":", size, weight);
            (
                text.chars()
                    .map(|c| if c == ':' { colon } else { advance })
                    .sum::<f32>(),
                advance,
                colon,
            )
        } else {
            (p.measure_weight(text, size, weight), 0., 0.)
        }
    };
    let (width, _, _) = measure(size);
    let size = if width > max_width {
        size * max_width / width
    } else {
        size
    };
    let (width, advance, colon) = measure(size);
    let origin_x = (cx - width * 0.5).floor() as i32 - 3;
    let origin_y = (baseline - size - 3.).floor() as i32;
    let mw = (width.ceil() as u32).saturating_add(8).max(1);
    let mh = (size * 1.25).ceil() as u32 + 8;
    let mut mask = Painter::new(mw, mh, scale, fonts)?;
    let mut pen = cx - width * 0.5 - origin_x as f32;
    let base = baseline - origin_y as f32;
    if tabular {
        for c in text.chars() {
            let slot = if c == ':' { colon } else { advance };
            let glyph = c.to_string();
            let ink = mask.measure_weight(&glyph, size, weight);
            mask.text_over(
                &glyph,
                (pen + (slot - ink) * 0.5, base),
                size,
                weight,
                rgb(0xffffff),
            );
            pen += slot;
        }
    } else {
        mask.text_over(text, (pen, base), size, weight, rgb(0xffffff));
    }
    let mask = mask.finish();
    let sw = mask.width() as usize;
    let sh = mask.height() as usize;
    let (dw, dh) = (
        p.pixmap_mut().width() as i32,
        p.pixmap_mut().height() as i32,
    );
    let dest = p.pixmap_mut().data_mut();
    let src = mask.data();
    let ox = origin_x.saturating_mul(scale as i32);
    let oy = origin_y.saturating_mul(scale as i32);
    // Bounded background patch. A bevel's small normal samples never read
    // a previous client frame, and never sample our already painted glyph.
    let pad = (scale as usize) * 2 + 1;
    let bw = sw + 2 * pad;
    let bh = sh + 2 * pad;
    let mut backdrop = vec![[0_u8; 3]; bw * bh];
    for y in 0..bh {
        let py = (oy + y as i32 - pad as i32).clamp(0, dh - 1);
        for x in 0..bw {
            let px = (ox + x as i32 - pad as i32).clamp(0, dw - 1);
            let idx = (py as usize * dw as usize + px as usize) * 4;
            backdrop[y * bw + x].copy_from_slice(&dest[idx..idx + 3]);
        }
    }
    let sample = |x: f32, y: f32, c: usize| {
        let x = x.clamp(0., (bw - 1) as f32);
        let y = y.clamp(0., (bh - 1) as f32);
        let x0 = x.floor() as usize;
        let y0 = y.floor() as usize;
        let x1 = (x0 + 1).min(bw - 1);
        let y1 = (y0 + 1).min(bh - 1);
        let u = x - x0 as f32;
        let v = y - y0 as f32;
        let a = f32::from(backdrop[y0 * bw + x0][c]) * (1. - u)
            + f32::from(backdrop[y0 * bw + x1][c]) * u;
        let b = f32::from(backdrop[y1 * bw + x0][c]) * (1. - u)
            + f32::from(backdrop[y1 * bw + x1][c]) * u;
        a * (1. - v) + b * v
    };
    let coverage = |x: usize, y: usize| f32::from(src[(y * sw + x) * 4 + 3]) / 255.;
    let (upper, lower) = if dark {
        ([222., 233., 250.], [239., 244., 255.])
    } else {
        ([245., 223., 201.], [255., 239., 220.])
    };
    let step = scale as usize;
    for y in 0..sh {
        let py = oy + y as i32;
        if py < 0 || py >= dh {
            continue;
        }
        // Inter glyph ink occupies approx. the central 0.7 em. Use actual
        // vertical position rather than a uniform colour for every digit.
        let t = ((y as f32 / scale as f32 - size * 0.18) / (size * 0.74)).clamp(0., 1.);
        for x in 0..sw {
            let a = coverage(x, y);
            if a <= 0. {
                continue;
            }
            let px = ox + x as i32;
            if px < 0 || px >= dw {
                continue;
            }
            let upward = if y >= step { coverage(x, y - step) } else { 0. };
            let downward = if y + step < sh {
                coverage(x, y + step)
            } else {
                0.
            };
            let left = if x >= step { coverage(x - step, y) } else { 0. };
            let right = if x + step < sw {
                coverage(x + step, y)
            } else {
                0.
            };
            let lit = (a - upward * 0.72 - left * 0.28).clamp(0., 1.);
            let shade = (a - downward * 0.72 - right * 0.28).clamp(0., 1.);
            let alpha = if clock {
                (0.62 + 0.17 * t + 0.26 * lit - 0.07 * shade).clamp(0.45, 0.97)
            } else {
                (0.88 + 0.05 * lit).min(1.)
            };
            let index = (py as usize * dw as usize + px as usize) * 4;
            // Normal-based refraction is confined to the clock's inner
            // edge. A 1.5 logical pixel max local offset is enough to
            // suggest transparent bevels, without a dark outside shadow.
            let bend = if clock { 1.5 * scale as f32 } else { 0. };
            let sx = x as f32 + pad as f32 + (right - left) * bend;
            let sy = y as f32 + pad as f32 + (downward - upward) * bend;
            for c in 0..3 {
                let tint = upper[c] + (lower[c] - upper[c]) * t;
                let tint = tint + (255. - tint) * lit * 0.68;
                let bg = f32::from(dest[index + c]);
                let refracted = sample(sx, sy, c);
                let glass = (refracted + (tint - refracted) * alpha) * (1. - 0.035 * shade);
                dest[index + c] = (bg + (glass - bg) * a).round().clamp(0., 255.) as u8;
            }
            // Scene is guaranteed opaque before glyph rendering.
        }
    }
    Some(())
}

fn draw_status(p: &mut Painter<'_>, l: &Layout, view: &LockScreenView, scale: u32) {
    // Minimal right-aligned status glyphs. No pill behind the whole group,
    // no fake keyboard locale, power button or unavailable hardware status.
    let mut right = l.width as f32 - 16.;
    let tf = Transform::from_scale(scale as f32, scale as f32);
    let ink = rgba(0xf7f8fa, 230);
    let faint = rgba(0xf7f8fa, 110);
    if let Some(connected) = view.network_connected {
        let cx = right - 7.;
        for (radius, yy) in [(6., 8.), (4., 11.), (2., 14.)] {
            let mut arc = PathBuilder::new();
            arc.move_to(cx - radius, yy + 1.);
            arc.quad_to(cx, yy - radius * 0.65, cx + radius, yy + 1.);
            if let Some(path) = arc.finish() {
                outlined(
                    p.pixmap_mut(),
                    &path,
                    if connected { ink } else { faint },
                    1.2,
                    tf,
                );
            }
        }
        if !connected {
            let mut slash = PathBuilder::new();
            slash.move_to(cx - 5., 6.);
            slash.line_to(cx + 5., 16.);
            if let Some(path) = slash.finish() {
                outlined(p.pixmap_mut(), &path, ink, 1.3, tf);
            }
        }
        right -= 25.;
    }
    if let Some(percent) = view.battery_percent {
        let percent = percent.min(100);
        let x = right - 19.;
        if let Some(body) = svg_rect(x, 7., 17., 9., 2.) {
            outlined(p.pixmap_mut(), &body, ink, 1., tf);
            if percent > 0
                && let Some(charge) =
                    svg_rect(x + 1.4, 8.5, 14.2 * f32::from(percent) / 100., 6., 1.)
            {
                filled(p.pixmap_mut(), &charge, ink, tf);
            }
        }
        if let Some(cap) = svg_rect(right - 1., 10., 1.8, 3., 0.7) {
            filled(p.pixmap_mut(), &cap, ink, tf);
        }
        let text = format!("{percent}%");
        let size = if l.width < 420 { 10. } else { 11. };
        let w = p.measure_weight(&text, size, TextWeight::Medium);
        p.text_over(
            &text,
            (x - w - 6., 15.),
            size,
            TextWeight::Medium,
            rgb(0xf7f8fa),
        );
        right = x - w - 16.;
    }
    if let Some(source) = view.input_source {
        let label = source.short_label();
        let size = if l.width < 420 { 10. } else { 11. };
        let w = p.measure_weight(label, size, TextWeight::Medium);
        if right - w > 6. {
            p.text_over(
                label,
                (right - w, 15.),
                size,
                TextWeight::Medium,
                rgb(0xf7f8fa),
            );
        }
    }
}

fn draw_avatar(p: &mut Painter<'_>, g: LockGeometry, scale: u32, dark: bool) -> Option<()> {
    if g.avatar_y < g.time_baseline + 10. {
        return Some(());
    }
    let s = g.avatar_size;
    let x = g.center_x - s * 0.5;
    let y = g.avatar_y;
    let tf = Transform::from_scale(scale as f32, scale as f32);
    let circle = svg_rect(x, y, s, s, s * 0.5)?;
    linear(
        p.pixmap_mut(),
        &circle,
        (x, y),
        (x + s, y + s),
        vec![
            stop(0., if dark { 0x8192a9 } else { 0xc1c9d8 }, 255),
            stop(1., if dark { 0x414e68 } else { 0x75869e }, 255),
        ],
        tf,
    );
    outlined(p.pixmap_mut(), &circle, rgba(0xffffff, 92), 0.8, tf);
    // A neutral Veyra identity mark, not the user's real photo/account.
    let mut mark = PathBuilder::new();
    mark.move_to(x + s * 0.25, y + s * 0.30);
    mark.line_to(x + s * 0.41, y + s * 0.30);
    mark.line_to(x + s * 0.50, y + s * 0.57);
    mark.line_to(x + s * 0.59, y + s * 0.30);
    mark.line_to(x + s * 0.75, y + s * 0.30);
    mark.line_to(x + s * 0.56, y + s * 0.73);
    mark.line_to(x + s * 0.44, y + s * 0.73);
    mark.close();
    filled(p.pixmap_mut(), &mark.finish()?, rgba(0xffffff, 245), tf);
    Some(())
}

fn auth_enabled(auth: SessionAuthView) -> bool {
    auth.mode != SessionAuthMode::Unavailable
        && !matches!(
            auth.feedback,
            SessionAuthFeedback::Verifying
                | SessionAuthFeedback::RateLimited
                | SessionAuthFeedback::ConfigurationError
        )
}

fn draw_password_field(
    p: &mut Painter<'_>,
    field: Rect,
    auth: SessionAuthView,
    scale: u32,
    name_size: f32,
) -> Option<()> {
    let tf = Transform::from_scale(scale as f32, scale as f32);
    let x = field.x as f32;
    let y = field.y as f32;
    let w = field.width as f32;
    let h = field.height as f32;
    let title_size = (name_size - 1.).clamp(9., 13.);
    p.text_over(
        "Пароль Veyra",
        (x + 2., y - 6.),
        title_size,
        TextWeight::Medium,
        rgb(0xf6f7fa),
    );
    let shape = svg_rect(x, y, w, h, h * 0.5)?;
    // Password mode only. The shell sees a bounded masked length and
    // status, never the contents of the actual input buffer.
    linear(
        p.pixmap_mut(),
        &shape,
        (x, y),
        (x, y + h),
        vec![stop(0., 0x10111b, 102), stop(1., 0x181d2b, 72)],
        tf,
    );
    let (color, alpha, stroke) = if auth.feedback == SessionAuthFeedback::Invalid {
        (0xf2a6a8, 240, 1.25)
    } else if auth.field_focused && auth_enabled(auth) {
        (0xc5e1ff, 240, 1.25)
    } else {
        (0xffffff, 100, 0.8)
    };
    outlined(p.pixmap_mut(), &shape, rgba(color, alpha), stroke, tf);
    if auth.masked_len == 0 {
        center_text(
            p,
            "Введите пароль",
            x + w * 0.5,
            y + h * 0.5 + 4.,
            title_size,
            TextWeight::Regular,
            w - 12.,
            rgb(0xcdd1dc),
            false,
        );
    } else {
        let visible = usize::from(auth.masked_len.min(20));
        let text = "•".repeat(visible);
        center_text(
            p,
            &text,
            x + w * 0.5,
            y + h * 0.5 + 4.,
            (name_size + 2.).min(16.),
            TextWeight::Medium,
            w - 14.,
            rgb(0xf8f8fa),
            false,
        );
    }
    Some(())
}

fn auth_notice(auth: SessionAuthView) -> (String, [u8; 3]) {
    if auth.mode == SessionAuthMode::Demo {
        return ("Системный сеанс не защищён".into(), rgb(0xe0e3eb));
    }
    if auth.mode == SessionAuthMode::Unavailable {
        return ("Авторизация Veyra недоступна".into(), rgb(0xffc3c3));
    }
    match auth.feedback {
        SessionAuthFeedback::Ready => {
            ("Только сеанс Veyra · не пароль Linux".into(), rgb(0xe0e3eb))
        }
        SessionAuthFeedback::Verifying => ("Проверка пароля Veyra…".into(), rgb(0xe0e3eb)),
        SessionAuthFeedback::Invalid => ("Неверный пароль Veyra".into(), rgb(0xffc3c3)),
        SessionAuthFeedback::RateLimited => (
            format!("Повторите через {} с", auth.retry_seconds.max(1)),
            rgb(0xffd5b1),
        ),
        SessionAuthFeedback::ConfigurationError => {
            ("Авторизация Veyra недоступна".into(), rgb(0xffc3c3))
        }
    }
}

/// An independent, fully opaque full-screen scene. The renderer must still
/// fail closed (black) on allocation/upload errors and omit client layers.
/// Background uses Veyra's existing wallpaper, never the reference image.
pub fn render_lock_screen(
    l: &Layout,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    view: &LockScreenView,
) -> Option<Layer> {
    if view.screen == SessionScreen::Desktop || scale == 0 {
        return None;
    }
    let mut p = Painter::new(l.width, l.height, scale, fonts)?;
    p.pixmap_mut().fill(rgba(0, 255));
    if view.screen == SessionScreen::Sleeping {
        return Some(Layer {
            pixmap: p.finish(),
            x: 0,
            y: 0,
        });
    }
    // Fill the full physical output by crop-to-cover (never stretch the
    // wallpaper aspect or read a previous client/desktop framebuffer).
    if let Some(source) = wallpaper(dark) {
        let (w, h) = (
            p.pixmap_mut().width() as f32,
            p.pixmap_mut().height() as f32,
        );
        let k = (w / source.width() as f32).max(h / source.height() as f32);
        let transform = Transform::from_row(
            k,
            0.,
            0.,
            k,
            (w - source.width() as f32 * k) * 0.5,
            (h - source.height() as f32 * k) * 0.5,
        );
        let paint = PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..Default::default()
        };
        p.pixmap_mut()
            .draw_pixmap(0, 0, source.as_ref(), &paint, transform, None);
    }
    // Gentle top and bottom quieting preserves the centered clock and user
    // over either wallpaper, without a modal card or heavy global blur.
    let (w, h) = (l.width as f32, l.height as f32);
    let tf = Transform::from_scale(scale as f32, scale as f32);
    if let Some(canvas) = svg_rect(0., 0., w, h, 0.) {
        linear(
            p.pixmap_mut(),
            &canvas,
            (0., 0.),
            (0., h),
            vec![
                stop(0., 0x10111b, 74),
                stop(0.26, 0x10111b, 48),
                stop(0.52, 0x10111b, 8),
                stop(0.78, 0x10111b, 34),
                stop(1., 0x10111b, 84),
            ],
            tf,
        );
    }
    let g = geometry(l);
    let white = rgb(if dark { 0xe9edf7 } else { 0xffe9d5 });
    if view.screen == SessionScreen::Ending {
        center_text(
            &mut p,
            "Завершение сеанса Veyra",
            g.center_x,
            h * 0.5,
            22.,
            TextWeight::Medium,
            (w - 20.).max(1.),
            white,
            true,
        );
        return Some(Layer {
            pixmap: p.finish(),
            x: 0,
            y: 0,
        });
    }
    draw_status(&mut p, l, view, scale);
    glass_text(
        &mut p,
        fonts,
        &view.date,
        g.center_x,
        g.date_baseline,
        g.date_size,
        TextWeight::Medium,
        (w - 20.).max(1.),
        scale,
        dark,
        false,
    )?;
    glass_text(
        &mut p,
        fonts,
        &view.time,
        g.center_x,
        g.time_baseline,
        g.time_size,
        TextWeight::SemiBold,
        (w - 20.).max(1.),
        scale,
        dark,
        true,
    )?;
    let demo = view.auth.mode == SessionAuthMode::Demo;
    let identity = if demo {
        "Демо-сеанс Veyra"
    } else {
        "Сеанс Veyra"
    };
    if let Some(button) = session_primary_button(l, view.screen) {
        let mut group = g;
        let field = if view.auth.mode == SessionAuthMode::Password {
            session_password_field(l, view.screen)
        } else {
            None
        };
        if let Some(field) = field {
            group.name_baseline = field.y as f32 - 22.;
            group.avatar_y = group.name_baseline - group.name_size - 6. - group.avatar_size;
        }
        draw_avatar(&mut p, group, scale, dark)?;
        center_text(
            &mut p,
            identity,
            group.center_x,
            group.name_baseline,
            group.name_size,
            TextWeight::SemiBold,
            (w - 16.).max(1.),
            rgb(0xffffff),
            true,
        );
        if let Some(field) = field {
            draw_password_field(&mut p, field, view.auth, scale, g.name_size)?;
        }
        if view.auth.mode == SessionAuthMode::Unavailable {
            // Invalid/unavailable configuration is fail-closed, not a
            // deceptive fallback to the unauthenticated demo button.
            let (notice, color) = auth_notice(view.auth);
            center_text(
                &mut p,
                &notice,
                g.center_x,
                button.y as f32 + button.height as f32 * 0.5 + 4.,
                g.name_size,
                TextWeight::Medium,
                (w - 12.).max(1.),
                color,
                true,
            );
            center_text(
                &mut p,
                "Проверьте конфигурацию Veyra",
                g.center_x,
                g.disclaimer_baseline,
                (g.name_size - 2.).max(9.),
                TextWeight::Regular,
                (w - 12.).max(1.),
                rgb(0xe0e3eb),
                true,
            );
            return Some(Layer {
                pixmap: p.finish(),
                x: 0,
                y: 0,
            });
        }
        let r = button.height as f32 * 0.5;
        let shape = svg_rect(
            button.x as f32,
            button.y as f32,
            button.width as f32,
            button.height as f32,
            r,
        )?;
        let enabled = auth_enabled(view.auth);
        let (coat_top, coat_bottom, stroke) = if !enabled {
            (24, 18, 65)
        } else if view.primary_pressed {
            (39, 31, 92)
        } else if view.primary_hovered || view.primary_focused {
            (86, 65, 145)
        } else {
            (61, 45, 104)
        };
        linear(
            p.pixmap_mut(),
            &shape,
            (button.x as f32, button.y as f32),
            (button.x as f32, button.y as f32 + button.height as f32),
            vec![
                stop(0., 0xffffff, coat_top),
                stop(1., 0x9aaac6, coat_bottom),
            ],
            tf,
        );
        outlined(p.pixmap_mut(), &shape, rgba(0xffffff, stroke), 0.8, tf);
        if view.primary_focused && enabled {
            // Keyboard focus is explicit: ring outside the same hit bounds,
            // without resizing or shifting the action.
            if let Some(ring) = svg_rect(
                button.x as f32 - 2.5,
                button.y as f32 - 2.5,
                button.width as f32 + 5.,
                button.height as f32 + 5.,
                r + 2.5,
            ) {
                outlined(p.pixmap_mut(), &ring, rgba(0xc5e1ff, 230), 1.5, tf);
            }
        }
        let label = if view.auth.feedback == SessionAuthFeedback::Verifying {
            "Проверка…"
        } else if view.auth.feedback == SessionAuthFeedback::RateLimited {
            "Подождите"
        } else if view.screen == SessionScreen::Login {
            "Войти"
        } else {
            "Разблокировать"
        };
        center_text(
            &mut p,
            label,
            g.center_x,
            button.y as f32 + button.height as f32 * 0.5 + 4.,
            (g.name_size + 1.).min(15.),
            TextWeight::Medium,
            button.width as f32 - 10.,
            rgb(if enabled { 0xffffff } else { 0xb1b6c2 }),
            true,
        );
        let (notice, color) = auth_notice(view.auth);
        center_text(
            &mut p,
            &notice,
            g.center_x,
            g.disclaimer_baseline,
            (g.name_size - 2.).max(9.),
            TextWeight::Regular,
            (w - 12.).max(1.),
            color,
            true,
        );
    } else {
        // Tiny outputs still identify the correct session mode.
        center_text(
            &mut p,
            identity,
            g.center_x,
            h * 0.82,
            g.name_size,
            TextWeight::Medium,
            (w - 8.).max(1.),
            rgb(0xffffff),
            true,
        );
    }
    Some(Layer {
        pixmap: p.finish(),
        x: 0,
        y: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn view(screen: SessionScreen) -> LockScreenView {
        LockScreenView {
            screen,
            date: "Среда, 23 декабря".into(),
            time: "14:44".into(),
            battery_percent: Some(78),
            network_connected: Some(true),
            ..LockScreenView::default()
        }
    }
    #[test]
    fn login_button_geometry_shared_and_in_bounds() {
        for (w, h) in [(390, 300), (500, 500), (1000, 670), (1408, 881)] {
            let l = Layout::new(w, h);
            let g = geometry(&l);
            let b = session_primary_button(&l, SessionScreen::Locked).unwrap();
            assert_eq!(b, session_primary_button(&l, SessionScreen::Login).unwrap());
            assert!(
                b.x >= 0
                    && b.y >= 0
                    && b.x + b.width as i32 <= w as i32
                    && b.y + b.height as i32 <= h as i32
            );
            assert!(b.contains(
                f64::from(b.x) + f64::from(b.width) * 0.5,
                f64::from(b.y) + f64::from(b.height) * 0.5
            ));
            assert!(g.date_baseline < g.time_baseline && g.time_baseline < g.name_baseline);
            assert!(
                g.name_baseline < b.y as f32
                    && g.disclaimer_baseline > (b.y + b.height as i32) as f32
            );
            for screen in [
                SessionScreen::Desktop,
                SessionScreen::Sleeping,
                SessionScreen::Ending,
            ] {
                assert!(session_primary_button(&l, screen).is_none());
            }
        }
    }
    #[test]
    fn translucent_clock_retains_backdrop_and_is_not_flat_opaque_ink() {
        let fonts = Fonts::load().unwrap();
        for scale in [1, 2] {
            let draw = |bg: u32| {
                let mut p = Painter::new(300, 140, scale, &fonts).unwrap();
                p.pixmap_mut().fill(rgba(bg, 255));
                glass_text(
                    &mut p,
                    &fonts,
                    "14:49",
                    150.,
                    100.,
                    90.,
                    TextWeight::SemiBold,
                    280.,
                    scale,
                    false,
                    true,
                )
                .unwrap();
                p.finish()
            };
            let a = draw(0x64584a);
            let b = draw(0x998772);
            let mut samples = std::collections::BTreeSet::new();
            let mut influenced = 0;
            for (p, q) in a.data().chunks_exact(4).zip(b.data().chunks_exact(4)) {
                assert_eq!(p[3], 255);
                if p[0] > 150 && p[1] > 140 {
                    samples.insert((p[0], p[1], p[2]));
                    if q[0] > p[0] {
                        influenced += 1;
                    }
                }
            }
            assert!(samples.len() > 16, "clock was flat opaque ink");
            assert!(
                influenced > 100,
                "wallpaper no longer contributes to numeral colour"
            );
        }
    }

    #[test]
    fn primary_feedback_changes_only_button_neighborhood() {
        let fonts = Fonts::load().unwrap();
        let l = Layout::new(390, 300);
        let bounds = session_primary_button(&l, SessionScreen::Locked).unwrap();
        for scale in [1, 2] {
            let base = view(SessionScreen::Locked);
            let a = render_lock_screen(&l, scale, false, &fonts, &base).unwrap();
            for (hover, press, focus) in [
                (true, false, false),
                (true, true, false),
                (false, false, true),
            ] {
                let mut updated = base.clone();
                updated.primary_hovered = hover;
                updated.primary_pressed = press;
                updated.primary_focused = focus;
                let b = render_lock_screen(&l, scale, false, &fonts, &updated).unwrap();
                let mut changed = 0;
                let w = a.pixmap.width() as usize;
                for (i, (p, q)) in a
                    .pixmap
                    .data()
                    .chunks_exact(4)
                    .zip(b.pixmap.data().chunks_exact(4))
                    .enumerate()
                {
                    if p != q {
                        changed += 1;
                        let x = (i % w) as i32 / scale as i32;
                        let y = (i / w) as i32 / scale as i32;
                        assert!(x >= bounds.x - 5 && x <= bounds.x + bounds.width as i32 + 5);
                        assert!(y >= bounds.y - 5 && y <= bounds.y + bounds.height as i32 + 5);
                    }
                }
                assert!(changed > 20);
                assert_eq!(session_primary_button(&l, updated.screen), Some(bounds));
            }
        }
    }

    #[test]
    fn lock_source_indicator_changes_only_status_pixels() {
        use veyra_ui::input_sources::Source;
        let fonts = Fonts::load().unwrap();
        let l = Layout::new(390, 300);
        for scale in [1, 2] {
            let mut v = view(SessionScreen::Locked);
            v.input_source = Some(Source::Us);
            let a = render_lock_screen(&l, scale, false, &fonts, &v).unwrap();
            v.input_source = Some(Source::Ru);
            let b = render_lock_screen(&l, scale, false, &fonts, &v).unwrap();
            let mut changed = 0;
            for (i, (p, q)) in a
                .pixmap
                .data()
                .chunks_exact(4)
                .zip(b.pixmap.data().chunks_exact(4))
                .enumerate()
            {
                if p != q {
                    changed += 1;
                    let y = i / a.pixmap.width() as usize;
                    assert!(y < 22 * scale as usize);
                }
            }
            assert!(changed > 0);
        }
    }

    #[test]
    fn secure_field_and_submit_are_distinct_fail_closed_states() {
        let fonts = Fonts::load().unwrap();
        for (width, height) in [(390, 300), (500, 500), (1000, 670)] {
            let layout = Layout::new(width, height);
            let button = session_primary_button(&layout, SessionScreen::Locked).unwrap();
            let field = session_password_field(&layout, SessionScreen::Locked).unwrap();
            assert!(field.x >= 0 && field.y >= 0 && field.x + field.width as i32 <= width as i32);
            assert!(field.y + (field.height as i32) < button.y);
            assert!(session_password_field(&layout, SessionScreen::Sleeping).is_none());
        }
        let layout = Layout::new(390, 300);
        for scale in [1, 2] {
            let mut auth = view(SessionScreen::Locked);
            let demo = render_lock_screen(&layout, scale, false, &fonts, &auth).unwrap();
            auth.auth = SessionAuthView {
                mode: SessionAuthMode::Password,
                field_focused: true,
                ..Default::default()
            };
            let ready = render_lock_screen(&layout, scale, false, &fonts, &auth).unwrap();
            assert_ne!(ready.pixmap.data(), demo.pixmap.data());
            auth.auth.masked_len = 8;
            let masked = render_lock_screen(&layout, scale, false, &fonts, &auth).unwrap();
            assert_ne!(masked.pixmap.data(), ready.pixmap.data());
            auth.auth.feedback = SessionAuthFeedback::Invalid;
            let invalid = render_lock_screen(&layout, scale, false, &fonts, &auth).unwrap();
            assert_ne!(invalid.pixmap.data(), masked.pixmap.data());
            auth.auth.feedback = SessionAuthFeedback::Verifying;
            assert!(!auth_enabled(auth.auth));
            let verifying = render_lock_screen(&layout, scale, false, &fonts, &auth).unwrap();
            assert_ne!(verifying.pixmap.data(), invalid.pixmap.data());
            auth.auth.mode = SessionAuthMode::Unavailable;
            let unavailable = render_lock_screen(&layout, scale, false, &fonts, &auth).unwrap();
            assert!(!auth_enabled(auth.auth));
            assert_ne!(unavailable.pixmap.data(), demo.pixmap.data());
            assert!(
                unavailable
                    .pixmap
                    .data()
                    .chunks_exact(4)
                    .all(|p| p[3] == 255)
            );
        }
    }

    #[test]
    fn lock_pixels_are_opaque_wallpaper_and_sleep_is_black() {
        let fonts = Fonts::load().unwrap();
        let l = Layout::new(390, 300);
        for dark in [false, true] {
            for scale in [1, 2] {
                let a = render_lock_screen(&l, scale, dark, &fonts, &view(SessionScreen::Locked))
                    .unwrap();
                assert_eq!(
                    (a.pixmap.width(), a.pixmap.height()),
                    (390 * scale, 300 * scale)
                );
                assert!(a.pixmap.data().chunks_exact(4).all(|p| p[3] == 255));
                assert!(a.pixmap.data().chunks_exact(4).any(|p| p[0] > 100));
                let mut changed = view(SessionScreen::Locked);
                changed.time = "14:45".into();
                let b = render_lock_screen(&l, scale, dark, &fonts, &changed).unwrap();
                assert_ne!(a.pixmap.data(), b.pixmap.data());
                let sleep =
                    render_lock_screen(&l, scale, dark, &fonts, &view(SessionScreen::Sleeping))
                        .unwrap();
                assert!(
                    sleep
                        .pixmap
                        .data()
                        .chunks_exact(4)
                        .all(|p| p == [0, 0, 0, 255])
                );
            }
        }
        assert!(render_lock_screen(&l, 1, false, &fonts, &view(SessionScreen::Desktop)).is_none());
    }
}
