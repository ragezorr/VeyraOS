//! Dock menus measured against the macOS 27 release. The compositor supplies
//! real actions and ownership; a rendered label is never an action identity.
use crate::{
    App, ControlGlassTile, DockTarget, Layer, Layout, MAX_EXTERNAL_DOCK_SLOTS, Rect, filled, path,
    rgba, svg_rect,
};
use tiny_skia::{
    FillRule, LineCap, LineJoin, LinearGradient, Mask, Paint, Point, SpreadMode, Stroke, Transform,
};
use veyra_ui::{Fonts, Painter, TextWeight, rgb};

pub const MAX_DOCK_MENU_ROWS: usize = 12;
/// Full allocation, including antialiasing, of the joined macOS Dock tip.
pub const DOCK_MENU_TAIL_HEIGHT: u32 = 10;
const WIDTH_CAP: i32 = 320;
const MIN_WIDTH: i32 = 68;
const PAD: i32 = 5;
const ROW: i32 = 24;
const SEPARATOR: i32 = 11;
const RADIUS: f32 = 14.;
const TIP_SPAN: f32 = 14.;
const TIP_INSET: f64 = 27.;
const DOCK_GAP: i32 = 3;
const SUBMENU_OVERLAP: i32 = 6;
const SCREEN_INSET: i32 = 7;
const TEXT_INSET: f32 = 16.;
const MARK_GUTTER: f32 = 14.5;
const ARROW_RESERVE: f32 = 32.;
const SHADOW_PAD: i32 = 16;
const FONT_SIZE: f32 = 13.;
const MAX_LABEL_CHARS: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DockMenuItem {
    pub label: String,
    pub enabled: bool,
    pub checked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DockMenuRow {
    Item(DockMenuItem),
    Submenu(DockMenuItem),
    Separator,
}

impl DockMenuRow {
    fn item(&self) -> Option<&DockMenuItem> {
        match self {
            Self::Item(item) | Self::Submenu(item) => Some(item),
            Self::Separator => None,
        }
    }

    fn height(&self) -> i32 {
        if self.item().is_some() {
            ROW
        } else {
            SEPARATOR
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DockMenuSubmenu {
    /// Original row index in the parent menu.
    pub parent: usize,
    pub rows: Vec<DockMenuRow>,
    pub hovered: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DockMenuView {
    /// Presented logical rectangle of the icon art, not the pointer itself.
    pub anchor: Rect,
    pub rows: Vec<DockMenuRow>,
    pub hovered: Option<usize>,
    pub submenu: Option<DockMenuSubmenu>,
}

impl Layout {
    /// Actual presented icon art pose, excluding the padded hit cell.
    pub fn dock_menu_anchor(
        &self,
        target: DockTarget,
        native: [f32; App::COUNT],
        extra: [f32; MAX_EXTERNAL_DOCK_SLOTS],
    ) -> Option<Rect> {
        let (_, icons, externals) = self.dock_pose_with_external(native, extra);
        let art = match target {
            DockTarget::Native(app) if self.dock_apps().contains(&app) => icons[app as usize],
            DockTarget::External(index) if index < self.external_count() => externals[index],
            DockTarget::System(item) => self.system_pose(
                item,
                self.visual_tray_precise_with_external(native, extra),
                self.fit_growth(native, extra),
            )?,
            DockTarget::Thumbnail(app) => {
                self.right_slot_pose(
                    app as usize,
                    self.visual_tray_precise_with_external(native, extra),
                    self.fit_growth(native, extra),
                )?
                .1
            }
            _ => return None,
        };
        if !art.center.is_finite() || !art.top.is_finite() || !art.size.is_finite() || art.size < 1.
        {
            return None;
        }
        let side = art.size.round() as u32;
        Some(Rect {
            x: (art.center - side as f32 * 0.5).round() as i32,
            y: art.top.round() as i32,
            width: side,
            height: side,
        })
    }
}

#[derive(Clone, Copy)]
struct Geometry {
    body: Rect,
    tail_x: Option<f32>,
    visible_rows: usize,
    text_inset: f32,
    arrow_column: bool,
}

fn clean_label(raw: &str) -> (String, bool) {
    let mut input = raw.chars();
    let mut label = String::new();
    let mut space = false;
    for ch in input.by_ref().take(MAX_LABEL_CHARS) {
        if ch.is_whitespace() {
            space = !label.is_empty();
            continue;
        }
        if ch.is_control()
            || matches!(
                ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
            )
        {
            continue;
        }
        if space {
            label.push(' ');
            space = false;
        }
        label.push(ch);
    }
    (label, input.next().is_some())
}

impl Geometry {
    fn measure(rows: &[DockMenuRow], max_width: i32, max_height: i32) -> Option<Self> {
        if max_width < MIN_WIDTH || max_height < 2 * PAD + ROW {
            return None;
        }
        let mut height = 2 * PAD;
        let mut last_item = None;
        for (index, row) in rows.iter().take(MAX_DOCK_MENU_ROWS).enumerate() {
            height += row.height();
            if height > max_height {
                break;
            }
            if row.item().is_some() {
                last_item = Some((index + 1, height));
            }
        }
        let (visible_rows, height) = last_item?;
        let rows = &rows[..visible_rows];
        let arrow_column = rows.iter().any(|r| matches!(r, DockMenuRow::Submenu(_)));
        let mark = rows.iter().filter_map(DockMenuRow::item).any(|i| i.checked);
        let text_inset = TEXT_INSET + if mark { MARK_GUTTER } else { 0. };
        let max_label = rows
            .iter()
            .filter_map(DockMenuRow::item)
            .fold(0_f32, |largest, item| {
                let (label, _) = clean_label(&item.label);
                largest.max(Fonts::bundled_regular_width(&label, FONT_SIZE))
            });
        let width =
            (text_inset + max_label + TEXT_INSET + if arrow_column { ARROW_RESERVE } else { 0. })
                .ceil() as i32;
        let width = width.clamp(MIN_WIDTH, max_width.min(WIDTH_CAP));
        Some(Self {
            body: Rect {
                x: 0,
                y: 0,
                width: width as u32,
                height: height as u32,
            },
            tail_x: None,
            visible_rows,
            text_inset,
            arrow_column,
        })
    }

    fn main(layout: &Layout, menu: &DockMenuView) -> Option<Self> {
        let (w, h) = (
            i32::try_from(layout.width).ok()?,
            i32::try_from(layout.height).ok()?,
        );
        let mut width_budget = w - 2 * SCREEN_INSET;
        if (341..=430).contains(&w)
            && menu
                .rows
                .iter()
                .take(MAX_DOCK_MENU_ROWS)
                .any(|r| matches!(r, DockMenuRow::Submenu(_)))
        {
            // A compact preview still leaves a useful side for the child;
            // long title text elides without moving the parent upon opening.
            width_budget -= 112;
        }
        let mut g = Self::measure(&menu.rows, width_budget, h - 2 * SCREEN_INSET)?;
        let (width, height) = (g.body.width as i32, g.body.height as i32);
        let center = f64::from(menu.anchor.x) + f64::from(menu.anchor.width) * 0.5;
        if !(0. ..f64::from(w)).contains(&center)
            || !(0..h).contains(&menu.anchor.y)
            || menu.anchor.width == 0
            || menu.anchor.height == 0
        {
            return None;
        }
        g.body.x = (center - TIP_INSET)
            .round()
            .clamp(f64::from(SCREEN_INSET), f64::from(w - width - SCREEN_INSET))
            as i32;
        // Ordinary Golden Gate menus sit just over the Dock's upper lip.
        // An already magnified Veyra icon can extend above that lip; in that
        // case use its raised top so the menu does not eclipse the icon.
        let lip = layout.dock().y.min(menu.anchor.y);
        let preferred = lip - DOCK_GAP - DOCK_MENU_TAIL_HEIGHT as i32 - height;
        if preferred >= SCREEN_INSET {
            g.body.y = preferred;
            let local = (center as f32 - g.body.x as f32).clamp(TIP_SPAN, width as f32 - TIP_SPAN);
            g.tail_x = Some(g.body.x as f32 + local);
        } else {
            let below =
                i64::from(menu.anchor.y) + i64::from(menu.anchor.height) + i64::from(DOCK_GAP);
            g.body.y = below.clamp(
                i64::from(SCREEN_INSET),
                i64::from(h - height - SCREEN_INSET),
            ) as i32;
        }
        Some(g)
    }

    fn submenu(layout: &Layout, view: &DockMenuView) -> Option<Self> {
        let child = view.submenu.as_ref()?;
        let main = Self::main(layout, view)?;
        let parent = main
            .rows(&view.rows)
            .find_map(|(index, row, rect)| match row {
                DockMenuRow::Submenu(item) if item.enabled && index == child.parent => Some(rect),
                _ => None,
            })?;
        let (w, h) = (layout.width as i32, layout.height as i32);
        let mut g = Self::measure(&child.rows, w - 2 * SCREEN_INSET, h - 2 * SCREEN_INSET)?;
        let right = main.body.x + main.body.width as i32;
        let left_room = main.body.x - SCREEN_INSET + SUBMENU_OVERLAP;
        let right_room = w - SCREEN_INSET - right + SUBMENU_OVERLAP;
        let room = left_room.max(right_room);
        if room >= MIN_WIDTH && (g.body.width as i32) > room {
            g.body.width = room as u32;
        }
        let (cw, ch) = (g.body.width as i32, g.body.height as i32);
        // Golden Gate's child overlaps the parent's edge by 6 logical px
        // on either side, rather than floating across a pointer gap.
        let desired_x = if right_room >= cw || (left_room < cw && right_room >= left_room) {
            right - SUBMENU_OVERLAP
        } else {
            main.body.x - cw + SUBMENU_OVERLAP
        };
        g.body.x = desired_x.clamp(SCREEN_INSET, w - cw - SCREEN_INSET);
        let safe_bottom = layout.dock().y.min(view.anchor.y) - SCREEN_INSET;
        let y_max = if safe_bottom >= ch + SCREEN_INSET {
            safe_bottom - ch
        } else {
            h - ch - SCREEN_INSET
        };
        g.body.y = (parent.y - PAD).clamp(SCREEN_INSET, y_max);
        Some(g)
    }

    fn rows(self, rows: &[DockMenuRow]) -> impl Iterator<Item = (usize, &DockMenuRow, Rect)> {
        let mut top = self.body.y + PAD;
        rows.iter()
            .take(self.visible_rows)
            .enumerate()
            .map(move |(index, row)| {
                let rect = Rect {
                    x: self.body.x + PAD,
                    y: top,
                    width: self.body.width - 2 * PAD as u32,
                    height: row.height() as u32,
                };
                top += row.height();
                (index, row, rect)
            })
    }

    fn patch(self) -> ControlGlassTile {
        ControlGlassTile {
            x: self.body.x as f32,
            y: self.body.y as f32,
            width: self.body.width as f32,
            height: self.body.height as f32,
            radius: RADIUS,
        }
    }
}

pub fn dock_menu_bounds(layout: &Layout, menu: &DockMenuView) -> Option<Rect> {
    Some(Geometry::main(layout, menu)?.body)
}

pub fn dock_menu_tail_x(layout: &Layout, menu: &DockMenuView) -> Option<f32> {
    Geometry::main(layout, menu)?.tail_x
}

pub fn dock_menu_patch(layout: &Layout, menu: &DockMenuView) -> Option<ControlGlassTile> {
    Some(Geometry::main(layout, menu)?.patch())
}

pub fn dock_submenu_bounds(layout: &Layout, menu: &DockMenuView) -> Option<Rect> {
    Some(Geometry::submenu(layout, menu)?.body)
}

pub fn dock_submenu_patch(layout: &Layout, menu: &DockMenuView) -> Option<ControlGlassTile> {
    Some(Geometry::submenu(layout, menu)?.patch())
}

fn row_hit(g: Geometry, rows: &[DockMenuRow], point: (f64, f64)) -> Option<usize> {
    g.rows(rows).find_map(|(index, row, rect)| {
        (row.item().is_some_and(|i| i.enabled) && rect.contains(point.0, point.1)).then_some(index)
    })
}

fn row_bounds(g: Geometry, rows: &[DockMenuRow], index: usize) -> Option<Rect> {
    g.rows(rows).find_map(|(i, row, rect)| {
        (i == index && row.item().is_some_and(|item| item.enabled)).then_some(rect)
    })
}

pub fn dock_menu_hit(layout: &Layout, menu: &DockMenuView, x: f64, y: f64) -> Option<usize> {
    row_hit(Geometry::main(layout, menu)?, &menu.rows, (x, y))
}

pub fn dock_submenu_hit(layout: &Layout, menu: &DockMenuView, x: f64, y: f64) -> Option<usize> {
    row_hit(
        Geometry::submenu(layout, menu)?,
        &menu.submenu.as_ref()?.rows,
        (x, y),
    )
}

pub fn dock_menu_row_bounds(layout: &Layout, menu: &DockMenuView, index: usize) -> Option<Rect> {
    row_bounds(Geometry::main(layout, menu)?, &menu.rows, index)
}

pub fn dock_submenu_row_bounds(layout: &Layout, menu: &DockMenuView, index: usize) -> Option<Rect> {
    row_bounds(
        Geometry::submenu(layout, menu)?,
        &menu.submenu.as_ref()?.rows,
        index,
    )
}

fn joined_shape(g: Geometry) -> Option<tiny_skia::Path> {
    let (w, h) = (g.body.width as f32, g.body.height as f32);
    let tip = g.tail_x.map(|t| t - g.body.x as f32);
    let r = RADIUS.min(w * 0.5).min(h * 0.5);
    let bottom_l = tip.map_or(r, |t| r.min((t - TIP_SPAN).max(0.)));
    let bottom_r = tip.map_or(r, |t| r.min((w - t - TIP_SPAN).max(0.)));
    // Fit to the silhouette of the Retina release PNG: a wide rounded
    // shoulder, near-linear slope, then rounded tip at h+9.7 logical px.
    path(|p| {
        p.move_to(r, 0.);
        p.line_to(w - r, 0.);
        p.quad_to(w, 0., w, r);
        p.line_to(w, h - bottom_r);
        p.quad_to(w, h, w - bottom_r, h);
        if let Some(t) = tip {
            p.line_to(t + TIP_SPAN, h);
            p.quad_to(t + 10.4, h, t + 8.3, h + 2.1);
            p.line_to(t + 3.35, h + 8.3);
            p.quad_to(t, h + 11.1, t - 3.35, h + 8.3);
            p.line_to(t - 8.3, h + 2.1);
            p.quad_to(t - 10.4, h, t - TIP_SPAN, h);
        }
        p.line_to(bottom_l, h);
        p.quad_to(0., h, 0., h - bottom_l);
        p.line_to(0., r);
        p.quad_to(0., 0., r, 0.);
        p.close();
    })
}

fn fitted_label(label: &str, width: f32, draw: &Painter<'_>) -> String {
    let (mut clean, was_cut) = clean_label(label);
    let measure = |s: &str| draw.measure(s, FONT_SIZE, false);
    if clean.is_empty() || (!was_cut && measure(&clean) <= width) {
        return clean;
    }
    if measure("…") > width {
        return String::new();
    }
    clean.push('…');
    while measure(&clean) > width {
        clean.pop();
        clean.pop();
        clean.truncate(clean.trim_end().len());
        clean.push('…');
    }
    clean
}

fn blur_line(src: &[u8], out: &mut [u8], len: usize, stride: usize, radius: usize) {
    let mut sum = src
        .iter()
        .step_by(stride)
        .take((radius + 1).min(len))
        .map(|&a| u32::from(a))
        .sum::<u32>();
    let n = (radius * 2 + 1) as u32;
    for i in 0..len {
        out[i * stride] = ((sum + n / 2) / n) as u8;
        if i >= radius {
            sum -= u32::from(src[(i - radius) * stride]);
        }
        if i + radius + 1 < len {
            sum += u32::from(src[(i + radius + 1) * stride]);
        }
    }
}

pub(super) fn blur_alpha(data: &mut [u8], w: usize, h: usize, radii: &[usize]) {
    let mut tmp = vec![0; data.len()];
    for &radius in radii {
        for y in 0..h {
            let offset = y * w;
            blur_line(&data[offset..], &mut tmp[offset..], w, 1, radius);
        }
        for x in 0..w {
            blur_line(&tmp[x..], &mut data[x..], h, w, radius);
        }
    }
}

fn paint_shell(
    canvas: &mut Painter<'_>,
    shape: &tiny_skia::Path,
    scale: u32,
    dark: bool,
    live_backdrop: bool,
) -> Option<()> {
    let pix = canvas.pixmap_mut();
    let w = pix.width() as usize;
    let h = pix.height() as usize;
    let tf = Transform::from_row(
        scale as f32,
        0.,
        0.,
        scale as f32,
        (SHADOW_PAD as u32 * scale) as f32,
        (SHADOW_PAD as u32 * scale) as f32,
    );
    let mut mask = Mask::new(pix.width(), pix.height())?;
    mask.fill_path(shape, FillRule::Winding, true, tf);
    let mut broad = mask.data().to_vec();
    let mut contact = broad.clone();
    let s = scale as usize;
    blur_alpha(&mut broad, w, h, &[3 * s, 4 * s, 4 * s]);
    blur_alpha(&mut contact, w, h, &[s, s]);
    for (i, pixel) in pix.data_mut().chunks_exact_mut(4).enumerate() {
        let y = i / w;
        let sample = |data: &[u8], offset: usize| {
            if y >= offset {
                f32::from(data[i - offset * w]) / 255.
            } else {
                0.
            }
        };
        let outside = 1. - f32::from(mask.data()[i]) / 255.;
        let a = (sample(&broad, 3 * s) * if dark { 0.40 } else { 0.28 }
            + sample(&contact, s) * if dark { 0.24 } else { 0.20 })
            * outside;
        pixel[3] = (a * 255.).round() as u8;
    }
    let (top, bottom, alpha) = match (dark, live_backdrop) {
        (false, true) => (0xf9fafc, 0xf9fafc, 179),
        (true, true) => (0x69717d, 0x5a626e, 82),
        (false, false) => (0xf5f7fa, 0xf2f5f8, 255),
        (true, false) => (0x4b515c, 0x454b57, 255),
    };
    let mut paint = Paint {
        shader: LinearGradient::new(
            Point::from_xy(0., 0.),
            Point::from_xy(0., shape.bounds().height()),
            vec![crate::stop(0., top, alpha), crate::stop(1., bottom, alpha)],
            SpreadMode::Pad,
            Transform::identity(),
        )?,
        anti_alias: true,
        ..Paint::default()
    };
    pix.fill_path(shape, &paint, FillRule::Winding, tf, None);
    paint.anti_alias = true;
    paint.set_color(if dark {
        rgba(0xeaf1fc, 46)
    } else {
        rgba(0xffffff, 116)
    });
    let stroke = Stroke {
        width: 1.6,
        ..Stroke::default()
    };
    pix.stroke_path(shape, &paint, &stroke, tf, Some(&mask));
    paint.set_color(if dark {
        rgba(0x0c121d, 48)
    } else {
        rgba(0x1b2430, 63)
    });
    let mut outer = mask;
    outer.invert();
    pix.stroke_path(
        shape,
        &paint,
        &Stroke {
            width: 1.,
            ..Stroke::default()
        },
        tf,
        Some(&outer),
    );
    Some(())
}

/// Shared Dock popup shell, including the measured joined tip and shadow.
/// Stack contents are a separate painter on top of this material.
pub(super) fn stack_background<'a>(body: Rect, tail_x: f32, scale: u32, dark: bool, fonts: &'a Fonts, live_backdrop: bool) -> Option<(Painter<'a>, f32)> {
    let g = Geometry { body, tail_x: Some(tail_x), visible_rows: 0, text_inset: 0., arrow_column: false };
    let shadow = SHADOW_PAD as u32 * 2;
    let mut draw = Painter::new(body.width + shadow, body.height + DOCK_MENU_TAIL_HEIGHT + shadow, scale, fonts)?;
    paint_shell(&mut draw, &joined_shape(g)?, scale, dark, live_backdrop)?;
    Some((draw, SHADOW_PAD as f32))
}

#[derive(Clone, Copy)]
struct MenuPaint {
    dark: bool,
    live_backdrop: bool,
    hovered: Option<usize>,
    child_open: Option<usize>,
}

fn render_panel(
    g: Geometry,
    rows: &[DockMenuRow],
    scale: u32,
    fonts: &Fonts,
    paint: MenuPaint,
) -> Option<Layer> {
    let b = g.body;
    let extra = if g.tail_x.is_some() {
        DOCK_MENU_TAIL_HEIGHT
    } else {
        0
    };
    let shadow = SHADOW_PAD as u32 * 2;
    let mut draw = Painter::new(b.width + shadow, b.height + extra + shadow, scale, fonts)?;
    let transform = Transform::from_scale(scale as f32, scale as f32);
    let shape = joined_shape(g)?;
    paint_shell(&mut draw, &shape, scale, paint.dark, paint.live_backdrop)?;

    let (ink, muted, blue, rule, rule_alpha) = if paint.dark {
        (0xf5f5f7, 0x9599a4, 0x0876f8, 0xe8eef9, 35)
    } else {
        (0x242425, 0x88898b, 0x006cf3, 0x4c5661, 49)
    };
    for (index, row, rect) in g.rows(rows) {
        let bx = SHADOW_PAD as f32;
        let rx = bx + (rect.x - b.x) as f32;
        let ry = bx + (rect.y - b.y) as f32;
        let rw = rect.width as f32;
        let Some(item) = row.item() else {
            filled(
                draw.pixmap_mut(),
                &svg_rect(
                    bx + g.text_inset,
                    ry + 5.,
                    b.width as f32 - g.text_inset - TEXT_INSET,
                    1.,
                    0.,
                )?,
                rgba(rule, rule_alpha),
                transform,
            );
            continue;
        };
        let open_parent = item.enabled && paint.child_open == Some(index);
        let selected = item.enabled && paint.hovered == Some(index);
        let color = if selected {
            0xffffff
        } else if item.enabled {
            ink
        } else {
            muted
        };
        if selected || open_parent {
            let selection = if selected {
                rgba(blue, 255)
            } else if paint.dark {
                rgba(0xffffff, 31)
            } else {
                rgba(0x0d1826, 36)
            };
            filled(
                draw.pixmap_mut(),
                &svg_rect(rx, ry, rw, ROW as f32, 7.)?,
                selection,
                transform,
            );
        }
        let right = if g.arrow_column {
            TEXT_INSET + ARROW_RESERVE
        } else {
            TEXT_INSET
        };
        let title = fitted_label(&item.label, b.width as f32 - g.text_inset - right, &draw);
        draw.text_over(
            &title,
            (bx + g.text_inset, ry + 16.5),
            FONT_SIZE,
            TextWeight::Regular,
            rgb(color),
        );

        let is_disclosure = matches!(row, DockMenuRow::Submenu(_));
        for mark in [item.checked, is_disclosure].into_iter().enumerate() {
            let (which, show) = mark;
            if !show {
                continue;
            }
            let glyph = path(|p| {
                if which == 0 {
                    let x = bx + 13.5;
                    p.move_to(x + 0.4, ry + 12.5);
                    p.line_to(x + 3.0, ry + 15.3);
                    p.line_to(x + 8.4, ry + 7.9);
                } else {
                    let x = bx + b.width as f32 - 23.;
                    p.move_to(x - 2., ry + 8.);
                    p.line_to(x + 2., ry + 12.);
                    p.line_to(x - 2., ry + 16.);
                }
            })?;
            let mut brush = Paint {
                anti_alias: true,
                ..Paint::default()
            };
            brush.set_color(rgba(color, 255));
            draw.pixmap_mut().stroke_path(
                &glyph,
                &brush,
                &Stroke {
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    width: 1.55,
                    ..Stroke::default()
                },
                transform,
                None,
            );
        }
    }
    Some(Layer {
        pixmap: draw.finish(),
        x: b.x - SHADOW_PAD,
        y: b.y - SHADOW_PAD,
    })
}

pub fn render_dock_menu(
    layout: &Layout,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    menu: &DockMenuView,
    live_backdrop: bool,
) -> Option<Layer> {
    let child_open =
        Geometry::submenu(layout, menu).and_then(|_| menu.submenu.as_ref().map(|v| v.parent));
    render_panel(
        Geometry::main(layout, menu)?,
        &menu.rows,
        scale,
        fonts,
        MenuPaint {
            dark,
            live_backdrop,
            hovered: menu.hovered.filter(|hovered| {
                Some(*hovered) != child_open
                    || menu
                        .submenu
                        .as_ref()
                        .is_none_or(|sub| sub.hovered.is_none())
            }),
            child_open,
        },
    )
}

pub fn render_dock_submenu(
    layout: &Layout,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    menu: &DockMenuView,
    live_backdrop: bool,
) -> Option<Layer> {
    let sub = menu.submenu.as_ref()?;
    render_panel(
        Geometry::submenu(layout, menu)?,
        &sub.rows,
        scale,
        fonts,
        MenuPaint {
            dark,
            live_backdrop,
            hovered: sub.hovered,
            child_open: None,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(label: &str) -> DockMenuItem {
        DockMenuItem {
            label: label.into(),
            enabled: true,
            checked: false,
        }
    }

    fn main() -> DockMenuView {
        DockMenuView {
            anchor: Rect {
                x: 566,
                y: 619,
                width: 36,
                height: 36,
            },
            rows: vec![
                DockMenuRow::Submenu(item("Options")),
                DockMenuRow::Separator,
                DockMenuRow::Item(item("Open")),
            ],
            hovered: None,
            submenu: None,
        }
    }

    fn child(parent: usize) -> DockMenuSubmenu {
        DockMenuSubmenu {
            parent,
            rows: vec![
                DockMenuRow::Item(item("Remove from Dock")),
                DockMenuRow::Item(item("Open at Login")),
                DockMenuRow::Item(item("Show in Finder")),
            ],
            hovered: None,
        }
    }

    #[test]
    fn ordinary_golden_gate_rows_and_anchor_measured_at_2x() {
        let l = Layout::new(1000, 670);
        let menu = main();
        let b = dock_menu_bounds(&l, &menu).unwrap();
        assert!((107..=115).contains(&b.width)); // SF Pro width in video ~111
        assert_eq!(b.height, 69);
        assert_eq!(b.x, 557); // icon center 584, tip 27 logical from left
        assert_eq!(dock_menu_tail_x(&l, &menu), Some(584.));
        assert_eq!(
            b.y + b.height as i32 + DOCK_MENU_TAIL_HEIGHT as i32 + DOCK_GAP,
            l.dock().y
        );
        let first = dock_menu_row_bounds(&l, &menu, 0).unwrap();
        let open = dock_menu_row_bounds(&l, &menu, 2).unwrap();
        assert_eq!(first.height, 24);
        assert_eq!(first.y - b.y, 5);
        assert_eq!(open.y - first.y, 35);
        assert_eq!(dock_menu_hit(&l, &menu, 600., (open.y + 2) as f64), Some(2));
        assert_eq!(dock_menu_hit(&l, &menu, 600., (first.y + 24) as f64), None);
        assert_eq!(dock_menu_hit(&l, &menu, 584., (b.y + 78) as f64), None);
    }

    #[test]
    fn compact_submenu_remains_reachable_and_does_not_move_parent() {
        for w in [1000, 390] {
            let l = Layout::new(w, 670);
            let mut menu = main();
            menu.anchor.x = w as i32 - 115;
            let original = dock_menu_bounds(&l, &menu).unwrap();
            menu.submenu = Some(child(0));
            assert_eq!(dock_menu_bounds(&l, &menu), Some(original));
            let b = dock_submenu_bounds(&l, &menu).unwrap();
            assert_eq!(b.x + b.width as i32, original.x + SUBMENU_OVERLAP);
            assert!(b.x >= 7);
            assert_eq!(b.height, 82);
            assert!(b.y + b.height as i32 <= l.dock().y - 7);
            assert_eq!(dock_submenu_patch(&l, &menu).unwrap().radius, 14.);
            for index in 0..3 {
                let item = dock_submenu_row_bounds(&l, &menu, index).unwrap();
                assert_eq!(
                    dock_submenu_hit(&l, &menu, (item.x + 2) as f64, (item.y + 2) as f64),
                    Some(index)
                );
            }
            menu.submenu.as_mut().unwrap().parent = 1; // separator cannot own a submenu
            assert!(dock_submenu_bounds(&l, &menu).is_none());
        }
    }

    #[test]
    fn russian_width_fits_compact_routes_and_only_real_visible_rows_can_activate() {
        let l = Layout::new(390, 200);
        let mut menu = main();
        menu.anchor = Rect {
            x: 235,
            y: 156,
            width: 27,
            height: 27,
        };
        menu.rows.push(DockMenuRow::Item(item(
            &"Длинное название окна ".repeat(100),
        )));
        for i in 0..19 {
            menu.rows
                .push(DockMenuRow::Item(item(&format!("Окно {i}"))));
        }
        let DockMenuRow::Item(open) = &mut menu.rows[2] else {
            unreachable!()
        };
        open.enabled = false;
        assert!(dock_menu_row_bounds(&l, &menu, 1).is_none());
        assert!(dock_menu_row_bounds(&l, &menu, 2).is_none());
        assert!(dock_menu_row_bounds(&l, &menu, 12).is_none());
        let b = dock_menu_bounds(&l, &menu).unwrap();
        assert!(b.width > 178 && b.width <= 264);
        assert!(b.x >= 7 && b.y >= 7);
        assert!(b.y + b.height as i32 <= 193);
        assert!(dock_menu_hit(&l, &menu, f64::NAN, 10.).is_none());
        let (label, cut) = clean_label("  Бле\u{202e}ндер \n Scene");
        assert_eq!(label, "Блендер Scene");
        assert!(!cut);
    }

    #[test]
    fn native_art_is_aligned_through_actual_pose() {
        let l = Layout::new(390, 670).with_external_count(1);
        let app = DockTarget::Native(App::Files);
        let a = l.dock_menu_anchor(app, [1.; App::COUNT], [1.; 4]).unwrap();
        assert_eq!(a.width, 27);
        assert_ne!(a.width, l.icon(App::Files).width);
        let mut factors = [1.; App::COUNT];
        factors[App::Files as usize] = 1.55;
        let b = l.dock_menu_anchor(app, factors, [1.; 4]).unwrap();
        assert!(b.y < a.y && b.width > a.width);
        assert!(
            l.dock_menu_anchor(DockTarget::External(1), factors, [1.; 4])
                .is_none()
        );
    }

    #[test]
    fn optics_preserve_one_tail_and_real_submenu_both_themes_true_scales() {
        let fonts = Fonts::load().unwrap();
        let l = Layout::new(1000, 670);
        for scale in [1, 2] {
            for dark in [true, false] {
                let mut menu = main();
                let b = dock_menu_bounds(&l, &menu).unwrap();
                let plain = render_dock_menu(&l, scale, dark, &fonts, &menu, true).unwrap();
                let pixel = |layer: &Layer, x: i32, y: i32| {
                    layer
                        .pixmap
                        .pixel(
                            ((x - layer.x) as u32) * scale,
                            ((y - layer.y) as u32) * scale,
                        )
                        .unwrap()
                };
                let y = b.y + 16;
                let x = b.x + 95;
                assert_eq!(
                    plain.pixmap.height(),
                    (69 + DOCK_MENU_TAIL_HEIGHT + 32) * scale
                );
                assert_eq!(pixel(&plain, x, y).alpha(), if dark { 82 } else { 179 });
                let tail = dock_menu_tail_x(&l, &menu).unwrap() as i32;
                let tail_y = b.y + b.height as i32 + 5;
                assert!(pixel(&plain, tail, tail_y).alpha() >= if dark { 81 } else { 178 });
                assert!(pixel(&plain, x, tail_y).alpha() < 60); // shadow, not a second pane
                assert!(pixel(&plain, b.x - 3, y).alpha() > 0); // diffuse outside shadow
                menu.hovered = Some(0);
                let selected = render_dock_menu(&l, scale, dark, &fonts, &menu, true).unwrap();
                let chosen = pixel(&selected, x, y);
                assert_eq!(chosen.alpha(), 255);
                assert!(chosen.blue() > chosen.red().saturating_add(128));
                menu.submenu = Some(child(0));
                let still_parent = render_dock_menu(&l, scale, dark, &fonts, &menu, true).unwrap();
                assert_eq!(pixel(&still_parent, x, y), chosen);
                menu.submenu.as_mut().unwrap().hovered = Some(0);
                let open = render_dock_menu(&l, scale, dark, &fonts, &menu, true).unwrap();
                let marked = pixel(&open, x, y);
                assert!(marked.alpha() < 255);
                let sub = render_dock_submenu(&l, scale, dark, &fonts, &menu, true).unwrap();
                assert_eq!(sub.pixmap.height(), (82 + 32) * scale);
            }
        }
    }
}
