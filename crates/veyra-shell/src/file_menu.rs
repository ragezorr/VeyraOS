//! Native visual port of the V41 left top-bar menus. The caller owns all
//! commands and the optical backdrop; this module carries no menu actions.
use crate::{ControlGlassTile, Layer, Layout, Rect, filled, outlined, path, rgba, svg_rect};
use crate::status_popup_surface::{DARK_MENU_COAT,DARK_MENU_OPACITY,DARK_MENU_PRIMARY,
    DARK_MENU_SECONDARY,DARK_MENU_DISABLED,DARK_MENU_RULE,DARK_MENU_RULE_ALPHA,DARK_MENU_EDGE,DARK_MENU_EDGE_ALPHA};

use tiny_skia::Transform;
use veyra_ui::{Fonts, Painter, Pixmap, rgb};

const ROW_HEIGHT: u32 = 23;
const INSET: u32 = 5;
const SEPARATOR_HEIGHT: u32 = 9;
const SAFE: f32 = 5.;
const SHADOW_MARGIN: i32 = 34;
pub const WINDOW_COPY_PROGRESS_ROW: usize = 3;
pub const WINDOW_MINIMIZE_ROW: usize = 0;
pub const WINDOW_TOGGLE_MAXIMIZED_ROW: usize = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileMenuItem {
    Open,
    Preview,
    Search,
    NewFolder,
    Rename,
}
impl FileMenuItem {
    const ALL: [Self; 3] = [Self::Open, Self::Preview, Self::Search];
}

/// Authoritative permission state for the live Files menu commands.
/// `None` at the call site retains the original, three-row V41 menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileMenuAvailability {
    pub new_folder: bool,
    pub rename: bool,
    pub show_copy_progress: bool,
}

pub fn file_menu_item(index: usize, files_active: bool) -> Option<FileMenuItem> {
    use FileMenuItem as Item;
    if !files_active {
        return Item::ALL.get(index).copied();
    }
    match index {
        0 => Some(Item::NewFolder),
        1 => Some(Item::Open),
        3 => Some(Item::Rename),
        4 => Some(Item::Preview),
        5 => Some(Item::Search),
        _ => None,
    }
}

fn file_row_enabled(kind: AppMenuKind, file: Option<FileMenuAvailability>, i: usize) -> bool {
    if let (AppMenuKind::File, Some(file)) = (kind, file) {
        match file_menu_item(i, true) {
            Some(FileMenuItem::NewFolder) => file.new_folder,
            Some(FileMenuItem::Rename) => file.rename,
            _ => true,
        }
    } else {
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppMenuKind {
    System,
    App,
    File,
    View,
    Go,
    Window,
    Help,
}

/// Painter input is separate from the measured model; entries are non-operational
/// until a caller selects a policy. Indices follow the original DOM order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AppMenuPaint {
    pub hovered: Option<usize>,
    pub adaptive_rim: bool,
    pub window_commands_disabled: bool,
    pub file_actions: Option<FileMenuAvailability>,
}

#[derive(Clone, Copy)]
enum MenuEntry {
    Item {
        label: &'static str,
        shortcut: &'static str,
        checked: bool,
    },
    Separator,
}

const fn entry(label: &'static str) -> MenuEntry {
    MenuEntry::Item {
        label,
        shortcut: "",
        checked: false,
    }
}

const fn checked(label: &'static str) -> MenuEntry {
    MenuEntry::Item {
        label,
        shortcut: "",
        checked: true,
    }
}

const fn shortcut(label: &'static str, shortcut: &'static str) -> MenuEntry {
    MenuEntry::Item {
        label,
        shortcut,
        checked: false,
    }
}

impl MenuEntry {
    fn height(self) -> u32 {
        match self {
            Self::Item { .. } => ROW_HEIGHT,
            Self::Separator => SEPARATOR_HEIGHT,
        }
    }
}

impl AppMenuKind {
    fn entries(self, actions: Option<FileMenuAvailability>) -> &'static [MenuEntry] {
        use MenuEntry::Separator;
        match self {
            Self::System => {
                const {
                    &[
                        entry("О Veyra"),
                        Separator,
                        entry("Настройки…"),
                        entry("Пункт управления"),
                        Separator,
                        entry("Сон"),
                        entry("Перезагрузить…"),
                        entry("Выключить…"),
                        Separator,
                        shortcut("Заблокировать экран", "Ctrl+Super+Q"),
                        shortcut("Выйти…", "Shift+Super+Q"),
                    ]
                }
            }
            Self::App => {
                const {
                    &[
                        entry("Открыть Файлы"),
                        entry("Свернуть окно"),
                        entry("Закрыть окно"),
                    ]
                }
            }
            Self::File if actions.is_some() => {
                const {
                    &[
                        shortcut("Новая папка", "Super+Shift+N"),
                        entry("Открыть выбранное"),
                        Separator,
                        entry("Переименовать"),
                        shortcut("Предпросмотр", "Пробел"),
                        shortcut("Поиск в папке", "Ctrl+K"),
                    ]
                }
            }
            Self::File => {
                const {
                    &[
                        entry("Открыть выбранное"),
                        shortcut("Предпросмотр", "Пробел"),
                        shortcut("Поиск в папке", "Ctrl+K"),
                    ]
                }
            }
            // V41 opens Files in icon view, with panel optics enabled.
            Self::View => {
                const {
                    &[
                        entry("Списком"),
                        checked("Значками"),
                        Separator,
                        entry("Развернуть / восстановить"),
                        entry("Сравнить преломление Dock"),
                        checked("Преломление панелей"),
                    ]
                }
            }
            Self::Go => {
                const {
                    &[
                        entry("Домашняя папка"),
                        entry("Документы"),
                        entry("Загрузки"),
                    ]
                }
            }
            Self::Window if actions.is_some_and(|actions| actions.show_copy_progress) => {
                const {
                    &[
                        entry("Свернуть"),
                        entry("Развернуть / восстановить"),
                        Separator,
                        entry("Показать ход копирования"),
                    ]
                }
            }
            Self::Window => {
                const {
                    &[entry("Свернуть"), entry("Развернуть / восстановить")]
                }
            }
            Self::Help => {
                const {
                    &[entry("Управление с клавиатуры"), entry("О макете AstraOS")]
                }
            }
        }
    }

    fn width(self, files_active: bool) -> f32 {
        match self {
            // The new real shortcut needs a separate reserved text column.
            // V41's original three-row File menu remains precisely its old width.
            // Golden Gate Apple menu reference, 568 physical pixels at 2×;
            // retain the native width, but omit unavailable host services.
            Self::System => 284.,
            Self::File if files_active => 218.,
            Self::File => 192. + 11. / 64.,
            Self::View => 228. + 9. / 16.,
            Self::Window => 213. + 3. / 32.,
            Self::Help => 209. + 7. / 64.,
            _ => 190.,
        }
    }
}

/// V41 clamps at 5 CSS px in both dimensions and flips above the trigger
/// if there is usable space. The anchor is the whole topbar button.
pub fn app_menu_bounds(layout: &Layout, anchor: Rect, kind: AppMenuKind) -> Option<Rect> {
    app_menu_bounds_with_file_actions(layout, anchor, kind, None)
}

pub fn app_menu_bounds_with_file_actions(
    layout: &Layout,
    anchor: Rect,
    kind: AppMenuKind,
    file_actions: Option<FileMenuAvailability>,
) -> Option<Rect> {
    let p = menu_geometry(layout, anchor, kind, false, file_actions)?;
    let (x, y) = (p.x.floor() as i32, p.y.floor() as i32);
    Some(Rect {
        x,
        y,
        width: ((p.x + p.width).ceil() as i32 - x) as u32,
        height: ((p.y + p.height).ceil() as i32 - y) as u32,
    })
}

pub fn file_menu_bounds(layout: &Layout, anchor: Rect) -> Option<Rect> {
    app_menu_bounds(layout, anchor, AppMenuKind::File)
}

/// Optical sampling is clipped to the pane surface; cast shadows are outside.
pub fn app_menu_patch(
    layout: &Layout,
    anchor: Rect,
    kind: AppMenuKind,
    dark: bool,
) -> Option<ControlGlassTile> {
    app_menu_patch_with_file_actions(layout, anchor, kind, dark, None)
}

pub fn app_menu_patch_with_file_actions(
    layout: &Layout,
    anchor: Rect,
    kind: AppMenuKind,
    dark: bool,
    file_actions: Option<FileMenuAvailability>,
) -> Option<ControlGlassTile> {
    let mut p = menu_geometry(layout, anchor, kind, dark, file_actions)?;
    // Blink snaps the CSS border box before device scaling: DOM y=25.5
    // paints at y=26 (row 52 at DPR 2). The CPU coat and GPU optical
    // aperture share this patch, while hit testing and text stay fractional.
    p.y = p.y.round();
    Some(p)
}

pub fn file_menu_patch(layout: &Layout, anchor: Rect, dark: bool) -> Option<ControlGlassTile> {
    app_menu_patch(layout, anchor, AppMenuKind::File, dark)
}

fn menu_geometry(
    layout: &Layout,
    anchor: Rect,
    kind: AppMenuKind,
    dark: bool,
    actions: Option<FileMenuAvailability>,
) -> Option<ControlGlassTile> {
    let bar = layout.bar();
    let w = bar.width as f32;
    let h = layout.height as f32;
    if w <= 2. * SAFE || h <= 2. * SAFE || anchor.width == 0 || anchor.height == 0 {
        return None;
    }
    let menu_w = kind.width(actions.is_some()).min(w - 2. * SAFE);
    let body_height: u32 = kind
        .entries(actions)
        .iter()
        .map(|entry| entry.height())
        .sum();
    let menu_h = ((body_height + 2 * INSET) as f32).min(h - 2. * SAFE);
    // The 22 px topbar control is vertically centered in 25 logical pixels;
    // its integer interaction extent may be rounded, but the CSS anchor isn't.
    let anchor_top = if bar.height == 25 && (1..=2).contains(&anchor.y) && anchor.height == 22 {
        1.5
    } else {
        anchor.y as f32
    };
    let below = anchor_top + anchor.height as f32 + 2.;
    let above = anchor_top - menu_h - 2.;
    let top = if below + menu_h <= h - SAFE || above < SAFE {
        below
    } else {
        above
    };
    Some(ControlGlassTile {
        x: (anchor.x as f32).clamp(SAFE, w - menu_w - SAFE),
        y: top.clamp(SAFE, h - menu_h - SAFE),
        width: menu_w,
        height: menu_h,
        radius: if dark { 13. } else { 11. },
    })
}

fn menu_rows(
    p: ControlGlassTile,
    kind: AppMenuKind,
    actions: Option<FileMenuAvailability>,
) -> impl Iterator<Item = (usize, MenuEntry, ControlGlassTile)> {
    let inset = INSET as f32;
    let mut off = inset;
    kind.entries(actions)
        .iter()
        .copied()
        .enumerate()
        .filter_map(move |(i, entry)| {
            let height = entry.height() as f32;
            let y = p.y + off;
            off += height;
            (off + inset <= p.height && p.width > 2. * inset).then_some((
                i,
                entry,
                ControlGlassTile {
                    x: p.x + inset,
                    y,
                    width: p.width - 2. * inset,
                    height,
                    radius: 5.,
                },
            ))
        })
}

/// Returns the zero-based entry index in the authored model, including
/// separators in the numbering. Separator pixels cannot be selected.
pub fn app_menu_hit(
    layout: &Layout,
    anchor: Rect,
    kind: AppMenuKind,
    x: f64,
    y: f64,
) -> Option<usize> {
    app_menu_hit_with_file_actions(layout, anchor, kind, x, y, None)
}

pub fn app_menu_hit_with_file_actions(
    layout: &Layout,
    anchor: Rect,
    kind: AppMenuKind,
    x: f64,
    y: f64,
    file_actions: Option<FileMenuAvailability>,
) -> Option<usize> {
    let p = menu_geometry(layout, anchor, kind, false, file_actions)?;
    menu_rows(p, kind, file_actions).find_map(|(index, entry, r)| {
        (matches!(entry, MenuEntry::Item { .. })
            && file_row_enabled(kind, file_actions, index)
            && x >= f64::from(r.x)
            && x < f64::from(r.x + r.width)
            && y >= f64::from(r.y)
            && y < f64::from(r.y + r.height))
        .then_some(index)
    })
}

/// Actual row bounds used by native System menu input traces; separators are
/// never actionable or returned as rows. The menu model is the only authority.
pub fn session_menu_row_bounds(layout: &Layout, anchor: Rect, index: usize) -> Option<Rect> {
    let geometry=menu_geometry(layout,anchor,AppMenuKind::System,false,None)?;
    menu_rows(geometry,AppMenuKind::System,None).find_map(|(i,entry,row)| {
        (i==index && matches!(entry,MenuEntry::Item{..})).then(|| Rect{x:row.x.round() as i32,y:row.y.round() as i32,width:row.width.round() as u32,height:row.height.round() as u32})
    })
}

pub fn file_menu_hit(layout: &Layout, anchor: Rect, x: f64, y: f64) -> Option<FileMenuItem> {
    app_menu_hit(layout, anchor, AppMenuKind::File, x, y).and_then(|i| file_menu_item(i, false))
}

fn distance(x: f32, y: f32, w: f32, h: f32, radius: f32) -> f32 {
    let dx = (x - w * 0.5).abs() - (w * 0.5 - radius);
    let dy = (y - h * 0.5).abs() - (h * 0.5 - radius);
    dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - radius
}

/// Coverage of a circular/edge mask convolved with a Gaussian, using the
/// normal integral on the rounded rectangle's signed distance field.
fn blurred_edge(d: f32, sigma: f32) -> f32 {
    let x = (d / sigma).abs();
    let t = (1. + 0.2316419 * x).recip();
    let tail = (-0.5 * x * x).exp()
        * 0.3989423
        * t
        * (0.31938153 + t * (-0.35656378 + t * (1.781478 + t * (-1.821256 + t * 1.3302745))));
    if d < 0. { 1. - tail } else { tail }
}

fn over(dst: &mut [u8], color: u32, alpha: f32) {
    let [r, g, b] = rgb(color);
    let a = alpha.clamp(0., 1.);
    for (component, value) in dst.iter_mut().zip([r, g, b, 255]) {
        *component = (f32::from(value) * a + f32::from(*component) * (1. - a)).round() as u8;
    }
}

fn panel_chrome(pix: &mut Pixmap, p: ControlGlassTile, scale: u32, dark: bool, adaptive_rim: bool) {
    let k = scale as f32;
    let stride = pix.width() as usize;
    let (w, h) = (p.width, p.height);
    let r = p.radius.min(w * 0.5).min(h * 0.5);
    let (fill, fill_a) = if dark {
        (DARK_MENU_COAT, f32::from(DARK_MENU_OPACITY)/255.)
    } else {
        (0xf8f9fb, 0.79)
    };
    for (i, px) in pix.data_mut().chunks_exact_mut(4).enumerate() {
        let x = ((i % stride) as f32 + 0.5) / k - p.x;
        let y = ((i / stride) as f32 + 0.5) / k - p.y;
        let sdf = |offset: f32| distance(x, y - offset, w, h, r);
        let coverage = |d: f32| (0.5 - d * k).clamp(0., 1.);
        let d = sdf(0.);
        let outer = coverage(d);
        if outer < 1. {
            if dark {
                over(
                    px,
                    0x000000,
                    (1. - outer) * 0.17 * blurred_edge(sdf(5.), 7.5),
                );
                // Keep the exterior keyline thin and much quieter than
                // the authored V41 border; the soft cast shadow is unchanged.
                let exterior = if adaptive_rim {
                    0.11 * (coverage(d - 0.5) - outer).max(0.)
                } else {
                    (1. - outer) * 0.18 * coverage(d - 1.)
                };
                over(px, 0x0c1116, exterior);
            } else {
                over(
                    px,
                    0x0e131c,
                    (1. - outer) * 0.17 * blurred_edge(sdf(6.), 8.5),
                );
                over(
                    px,
                    0x0e131c,
                    (1. - outer) * 0.12 * blurred_edge(sdf(1.), 1.5),
                );
            }
        }
        if outer <= 0. {
            continue;
        }
        over(px, fill, fill_a * outer);
        if !dark {
            // The highlight belongs to the padding box, not under the
            // 1px border: Blink paints these as consecutive solid bands.
            let padding = coverage(d + 1.);
            let padding_shifted = coverage(sdf(1.) + 1.);
            over(px, 0xffffff, 0.58 * (padding - padding_shifted).max(0.));
        }
        // The old adaptive rim is underneath the dense graphite coat.
        // A small neutral contact edge remains visible, weaker on the
        // already-lit path, with no colored V41 seam on warm wallpapers.
        let mut rim = (0x363942, 0.24);
        if dark {
            let direction=if y.min(h-y)<x.min(w-x){1.0}else{0.72};
            let a=f32::from(DARK_MENU_EDGE_ALPHA)/255.*direction;
            rim=(DARK_MENU_EDGE,if adaptive_rim{a*0.68}else{a});
        }
        over(px, rim.0, rim.1 * (outer - coverage(d + 1.)).max(0.));
    }
}

fn apply_menu_ink(
    pix: &mut Pixmap,
    mask: Pixmap,
    text_color: u32,
    dark_text_shadow: bool,
    k: usize,
) {
    let stride = pix.width() as usize;
    let height = pix.height() as usize;
    let alpha_at = |x: isize, y: isize| {
        if x >= 0 && y >= 0 && x < stride as isize && y < height as isize {
            f32::from(mask.data()[(y as usize * stride + x as usize) * 4]) / 255.
        } else {
            0.
        }
    };
    for (i, px) in pix.data_mut().chunks_exact_mut(4).enumerate() {
        let x = (i % stride) as isize;
        let y = (i / stride) as isize;
        if dark_text_shadow {
            let k = k as f32;
            let norm = |px: f32| (px * k).round() as isize;
            let blur = |dy: f32, spread: f32| {
                let r = norm(spread);
                let y = y - norm(dy);
                (4. * alpha_at(x, y)
                    + 2. * (alpha_at(x - r, y)
                        + alpha_at(x + r, y)
                        + alpha_at(x, y - r)
                        + alpha_at(x, y + r))
                    + alpha_at(x - r, y - r)
                    + alpha_at(x - r, y + r)
                    + alpha_at(x + r, y - r)
                    + alpha_at(x + r, y + r))
                    / 16.
            };
            over(px, 0x13121a, 0.44 * blur(1., 1.));
            over(px, 0x13121a, 0.70 * blur(0., 0.5));
        }
        over(px, text_color, alpha_at(x, y));
    }
}

/// Draw the pane/rows/text in full logical coordinates, over the caller's
/// sampled backdrop. `hovered` is the highlighted (pointer or focus) row.
pub fn render_file_menu(
    layout: &Layout,
    anchor: Rect,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    hovered: Option<FileMenuItem>,
) -> Option<Layer> {
    render_file_menu_with_glass(layout, anchor, scale, dark, fonts, hovered, false)
}

/// Skip the static dark inner rim only after an adaptive GLES rim was drawn.
/// The light coat, text, hover and shadow do not depend on this optical path.
pub fn render_file_menu_with_glass(
    layout: &Layout,
    anchor: Rect,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    hovered: Option<FileMenuItem>,
    adaptive_rim: bool,
) -> Option<Layer> {
    render_app_menu(
        layout,
        anchor,
        scale,
        dark,
        fonts,
        AppMenuKind::File,
        AppMenuPaint {
            hovered: hovered.and_then(|item| FileMenuItem::ALL.iter().position(|&i| i == item)),
            adaptive_rim,
            window_commands_disabled: false,
            file_actions: None,
        },
    )
}

/// Draw a V41 app menu in the same optical style as File without dispatching
/// any model actions. Selection follows the hit-test model indices.
pub fn render_app_menu(
    layout: &Layout,
    anchor: Rect,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    kind: AppMenuKind,
    state: AppMenuPaint,
) -> Option<Layer> {
    let bounds = app_menu_bounds_with_file_actions(layout, anchor, kind, state.file_actions)?;
    let mut patch =
        app_menu_patch_with_file_actions(layout, anchor, kind, dark, state.file_actions)?;
    let x = bounds.x - SHADOW_MARGIN;
    let y = bounds.y - SHADOW_MARGIN;
    patch.x -= x as f32;
    patch.y -= y as f32;
    let mut rows = menu_geometry(layout, anchor, kind, dark, state.file_actions)?;
    rows.x -= x as f32;
    rows.y -= y as f32;
    let w = bounds.width + SHADOW_MARGIN as u32 * 2;
    let h = bounds.height + SHADOW_MARGIN as u32 * 2;
    let mut canvas = Painter::new(w, h, scale, fonts)?;
    let pix = canvas.pixmap_mut();
    panel_chrome(pix, patch, scale, dark, state.adaptive_rim);
    let mut labels = Painter::new(w, h, scale, fonts)?;
    let mut shortcuts = Painter::new(w, h, scale, fonts)?;
    let mut selection = Painter::new(w, h, scale, fonts)?;
    let window_commands_disabled = kind == AppMenuKind::Window && state.window_commands_disabled;
    let mut disabled = if window_commands_disabled
        || (kind == AppMenuKind::File
            && state
                .file_actions
                .is_some_and(|f| !f.new_folder || !f.rename))
    {
        Some(Painter::new(w, h, scale, fonts)?)
    } else {
        None
    };
    let tf = Transform::from_scale(scale as f32, scale as f32);
    for (i, entry, row) in menu_rows(rows, kind, state.file_actions) {
        let (rx, ry) = (row.x, row.y);
        let rw = row.width;
        let MenuEntry::Item {
            label,
            shortcut,
            checked,
        } = entry
        else {
            // V41 uses a 1px horizontal rule with 4px vertical/5px inline margins.
            let (ink, opacity) = if dark { (DARK_MENU_RULE, DARK_MENU_RULE_ALPHA) } else { (0x43454c, 46) };
            if rw > 10. {
                filled(
                    pix,
                    &svg_rect(rx + 5., (ry + 4.).round(), rw - 10., 1., 0.)?,
                    rgba(ink, opacity),
                    tf,
                );
            }
            continue;
        };
        if !file_row_enabled(kind, state.file_actions, i)
            || (window_commands_disabled
                && matches!(i, WINDOW_MINIMIZE_ROW | WINDOW_TOGGLE_MAXIMIZED_ROW))
        {
            let muted = disabled.as_mut().expect("disabled menu label layer");
            muted.text(label, rx + 22., ry + 16., 13., false, rgb(0xffffff));
            if !shortcut.is_empty() {
                let end = rx + rw - 7.;
                let advance = muted.measure(shortcut, 11., false);
                muted.text(shortcut, end - advance, ry + 15., 11., false, rgb(0xffffff));
            }
            continue;
        }
        let is_hovered = state.hovered == Some(i);
        if is_hovered {
            filled(
                pix,
                &svg_rect(rx, ry, rw, row.height, row.radius)?,
                rgba(0x086bd6, 255),
                tf,
            );
        }
        let label_ink = if is_hovered {
            &mut selection
        } else {
            &mut labels
        };
        label_ink.text(label, rx + 22., ry + 16., 13., false, rgb(0xffffff));
        if checked {
            use veyra_ui::TextWeight;
            let width = label_ink.measure_weight("✓", 11., TextWeight::SemiBold);
            label_ink.text_weight(
                "✓",
                rx + 10. - width / 2.,
                ry + 15.,
                11.,
                TextWeight::SemiBold,
                rgb(0xffffff),
            );
        }
        if !shortcut.is_empty() {
            let shortcut_ink = if is_hovered {
                &mut selection
            } else {
                &mut shortcuts
            };
            let end = rx + rw - 7.;
            let advance = shortcut_ink.measure(shortcut, 11., false);
            shortcut_ink.text(shortcut, end - advance, ry + 15., 11., false, rgb(0xffffff));
        }
    }
    let (label_ink, secondary_ink) = if dark {
        (DARK_MENU_PRIMARY, DARK_MENU_SECONDARY)
    } else {
        (0x202227, 0x5d6169)
    };
    // High-contrast graphite removes the need for the legacy doubled
    // text shadow. Keep original glyph positions, sizes and masks.
    apply_menu_ink(pix, labels.finish(), label_ink, false, scale as usize);
    apply_menu_ink(pix, shortcuts.finish(), secondary_ink, false, scale as usize);
    apply_menu_ink(pix, selection.finish(), 0xffffff, false, scale as usize);
    if let Some(disabled) = disabled {
        apply_menu_ink(
            pix,
            disabled.finish(),
            if dark { DARK_MENU_DISABLED } else { 0x888a91 },
            false,
            scale as usize,
        );
    }
    Some(Layer {
        pixmap: canvas.finish(),
        x,
        y,
    })
}

/// Context-menu choices are visual identifiers only; this crate never
/// dispatches commands or accesses the selected file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileContextMenuItem {
    Open,
    RevealInFolder,
    OpenWith,
    Preview,
    Properties,
    IconView,
    ListView,
    FolderSearch,
    NewFolder,
    Rename,
    Copy,
    Paste,
    Move,
    Trash,
    Restore,
    EmptyTrash,
    RecursiveSearch,
    Tags,
    TagColor(u8),
    Favorite,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileContextMenuKind {
    File,
    Collection,
    Folder,
    Trash,
    TrashBlankGrid,
    TrashBlankList,
    BlankGrid,
    BlankList,
}

impl FileContextMenuKind {
    fn rows(self) -> &'static [(FileContextMenuItem, &'static str, u32)] {
        use FileContextMenuItem as Item;
        match self {
            Self::File => &[
                (Item::Open, "Открыть", 5),
                (Item::Preview, "Быстрый просмотр", 27),
                (Item::Rename, "Переименовать", 58),
                (Item::Properties, "Свойства", 80),
                (Item::Copy, "Копировать", 102),
                (Item::Trash, "В корзину", 124),
                (Item::Tags, "Теги…", 179),
                (Item::OpenWith, "Открыть с помощью…", 201),
            ],
            Self::Folder => &[
                (Item::Open, "Открыть", 5),
                (Item::Rename, "Переименовать", 36),
                (Item::Properties, "Свойства", 58),
                (Item::Copy, "Копировать", 80),
                (Item::Trash, "В корзину", 102),
                (Item::Tags, "Теги…", 157),
                (Item::Favorite, "Избранное…", 179),
            ],
            Self::Collection => &[(Item::Open,"Открыть",5),(Item::Preview,"Быстрый просмотр",27),(Item::RevealInFolder,"Показать в папке",58)],
            Self::Trash => &[(Item::Restore, "Возвратить", 5)],
            Self::TrashBlankGrid | Self::TrashBlankList => &[
                (Item::IconView, "Значками", 5),
                (Item::ListView, "Списком", 27),
                (Item::FolderSearch, "Поиск в папке", 58),
                (Item::EmptyTrash, "Очистить корзину…", 89),
            ],
            Self::BlankGrid | Self::BlankList => &[
                (Item::NewFolder, "Новая папка", 5),
                (Item::IconView, "Значками", 36),
                (Item::ListView, "Списком", 58),
                (Item::FolderSearch, "Поиск в папке", 89),
                (Item::Paste, "Вставить", 111),
                (Item::Move, "Переместить сюда", 133),
                (Item::RecursiveSearch, "Расширенный поиск", 164),
            ],
        }
    }

    pub fn item_index(self, item: FileContextMenuItem) -> Option<usize> {
        let item=if matches!(item,FileContextMenuItem::TagColor(_)){FileContextMenuItem::Tags}else{item};
        self.rows()
            .iter()
            .position(|&(candidate, _, _)| candidate == item)
    }

    const fn is_checked(self, item: FileContextMenuItem) -> bool {
        matches!(
            (self, item),
            (
                Self::BlankGrid | Self::TrashBlankGrid,
                FileContextMenuItem::IconView
            ) | (
                Self::BlankList | Self::TrashBlankList,
                FileContextMenuItem::ListView
            )
        )
    }

    const fn separators(self) -> &'static [u32] {
        match self {
            Self::File => &[53, 150],
            Self::Folder => &[31, 128],
            Self::Trash => &[],
            Self::Collection => &[53],
            Self::TrashBlankGrid | Self::TrashBlankList => &[53, 84],
            Self::BlankGrid | Self::BlankList => &[31, 84, 159],
        }
    }

    const fn height(self) -> u32 {
        match self {
            Self::File => 228,
            Self::Folder => 206,
            Self::Trash => 32,
            Self::Collection => 85,
            Self::TrashBlankGrid | Self::TrashBlankList => 116,
            Self::BlankGrid | Self::BlankList => 191,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FileContextMenuOptics {
    /// Standard deviation from the V41 CSS blur(), in logical pixels.
    pub blur_px: f32,
    pub saturation: f32,
    pub brightness: f32,
}

pub const fn file_context_menu_optics(dark: bool) -> FileContextMenuOptics {
    if dark {
        FileContextMenuOptics {
            blur_px: 22.,
            saturation: 1.2,
            brightness: 0.83,
        }
    } else {
        FileContextMenuOptics {
            blur_px: 17.,
            saturation: 1.23,
            brightness: 1.06,
        }
    }
}

const CONTEXT_WIDTH: u32 = 184;
const CONTEXT_ROW_HEIGHT: u32 = 22;
const CONTEXT_GUTTER: i32 = 7;

/// Right-click anchor is in client logical pixels. Preserve the browser's
/// pointer placement, inward 7px clamp, and rounded integer CSS origin.
pub fn file_context_menu_bounds(layout: &Layout, x: f64, y: f64) -> Option<Rect> {
    files_context_menu_bounds(layout, FileContextMenuKind::File, x, y)
}

pub fn files_context_menu_bounds(
    layout: &Layout,
    kind: FileContextMenuKind,
    x: f64,
    y: f64,
) -> Option<Rect> {
    let (w, h) = (layout.bar().width as i32, layout.height as i32);
    let pad = CONTEXT_GUTTER;
    if !x.is_finite() || !y.is_finite() || w <= 2 * pad || h <= 2 * pad {
        return None;
    }
    let width = CONTEXT_WIDTH.min((w - 2 * pad) as u32);
    let height = kind.height().min((h - 2 * pad) as u32);
    Some(Rect {
        x: x.clamp(f64::from(pad), f64::from(w - width as i32 - pad))
            .round() as i32,
        y: y.clamp(f64::from(pad), f64::from(h - height as i32 - pad))
            .round() as i32,
        width,
        height,
    })
}

/// Exact rounded clip of the locally filtered surface in client coordinates.
pub fn file_context_menu_patch(layout: &Layout, x: f64, y: f64) -> Option<ControlGlassTile> {
    files_context_menu_patch(layout, FileContextMenuKind::File, x, y)
}

pub fn files_context_menu_patch(
    layout: &Layout,
    kind: FileContextMenuKind,
    x: f64,
    y: f64,
) -> Option<ControlGlassTile> {
    let b = files_context_menu_bounds(layout, kind, x, y)?;
    Some(ControlGlassTile {
        x: b.x as f32,
        y: b.y as f32,
        width: b.width as f32,
        height: b.height as f32,
        radius: 11.,
    })
}

const CONTEXT_TAG_PALETTE:[(u32,&str);7]=[
    (0xff5852,"Красный"),(0xff9b3a,"Оранжевый"),(0xf5cb30,"Жёлтый"),(0x4fc25d,"Зелёный"),
    (0x4c9bf4,"Синий"),(0xb172e0,"Фиолетовый"),(0x95969e,"Серый"),
];
fn context_vscale(b:Rect,kind:FileContextMenuKind)->f32{(b.height as f32/kind.height() as f32).min(1.)}
fn tag_cells(b:Rect,kind:FileContextMenuKind)->Option<[Rect;7]>{
    let offset=match kind{FileContextMenuKind::File=>155,FileContextMenuKind::Folder=>133,_=>return None};
    if b.width<168||b.height<80{return None;}
    let v=context_vscale(b,kind);
    let left=b.x+(b.width as i32-7*23)/2;
    Some(std::array::from_fn(|i|Rect{x:left+i as i32*23,y:b.y+(offset as f32*v).round() as i32,width:23,height:(24.*v).floor() as u32}))
}
fn context_row(b: Rect,kind:FileContextMenuKind, offset: u32) -> Option<Rect> {
    let v=context_vscale(b,kind);let offset=(offset as f32*v).round() as u32;let row_h=(CONTEXT_ROW_HEIGHT as f32*v).floor() as u32;
    (b.height >= offset + row_h + 2 && b.width > 2 * INSET).then(|| Rect {
        x: b.x + INSET as i32,
        y: b.y + offset as i32,
        width: b.width - 2 * INSET,
        height: row_h,
    })
}

pub fn file_context_menu_hit(
    layout: &Layout,
    anchor_x: f64,
    anchor_y: f64,
    x: f64,
    y: f64,
) -> Option<FileContextMenuItem> {
    files_context_menu_hit(
        layout,
        FileContextMenuKind::File,
        (anchor_x, anchor_y),
        (x, y),
    )
}

pub fn files_context_menu_hit(
    layout: &Layout,
    kind: FileContextMenuKind,
    anchor: (f64, f64),
    point: (f64, f64),
) -> Option<FileContextMenuItem> {
    files_context_menu_hit_with_clipboard(layout, kind, anchor, point, true)
}

fn clipboard_item(item: FileContextMenuItem) -> bool {
    matches!(
        item,
        FileContextMenuItem::Copy | FileContextMenuItem::Paste | FileContextMenuItem::Move
    )
}

pub fn files_context_menu_hit_with_clipboard(
    layout: &Layout,
    kind: FileContextMenuKind,
    anchor: (f64, f64),
    point: (f64, f64),
    clipboard_enabled: bool,
) -> Option<FileContextMenuItem> {
    files_context_menu_hit_with_selection(layout, kind, anchor, point, clipboard_enabled, false)
}

#[derive(Clone, Copy)]
pub struct FileContextMenuRights {
    pub clipboard_enabled: bool,
    pub move_enabled: bool,
    pub trash_enabled: bool,
    pub multi_selection: bool,
    pub batch_copy: bool,
    pub batch_rename_enabled: bool,
    pub recursive_search_enabled: bool,
    pub empty_trash_enabled: bool,
    pub tags_enabled: bool,
    pub open_with_enabled:bool,
    pub favorite_enabled: bool,
}

fn context_item_enabled(
    kind: FileContextMenuKind,
    item: FileContextMenuItem,
    rights: FileContextMenuRights,
) -> bool {
    let clipboard_command = clipboard_item(item);
    // All scoped/action-specific rights must be identical for hit testing and
    // drawing. Renderer never infers availability from a decorative row.
    use FileContextMenuItem as Item;
    use FileContextMenuKind as Kind;
    if kind==Kind::Collection{return !rights.multi_selection&&matches!(item,Item::Open|Item::Preview|Item::RevealInFolder);}
    match item {
        Item::OpenWith=>return rights.open_with_enabled&&!rights.multi_selection&&kind==Kind::File,
        Item::EmptyTrash => return rights.empty_trash_enabled
            && matches!(kind, Kind::TrashBlankGrid | Kind::TrashBlankList),
        Item::RecursiveSearch => return rights.recursive_search_enabled
            && matches!(kind, Kind::BlankGrid | Kind::BlankList),
        Item::Tags | Item::TagColor(0..=6) => return rights.tags_enabled
            && matches!(kind, Kind::File | Kind::Folder),
        Item::Favorite => return rights.favorite_enabled && !rights.multi_selection
            && kind == Kind::Folder,
        Item::Rename if rights.multi_selection => return rights.batch_rename_enabled
            && matches!(kind, Kind::File | Kind::Folder),
        _ => {}
    }
    if rights.multi_selection
        && rights.trash_enabled
        && matches!(
            (kind, item),
            (FileContextMenuKind::File, FileContextMenuItem::Trash)
                | (FileContextMenuKind::Trash, FileContextMenuItem::Restore)
        )
    {
        return true;
    }
    if rights.multi_selection
        && rights.batch_copy
        && rights.clipboard_enabled
        && kind == FileContextMenuKind::File
        && item == FileContextMenuItem::Copy
    {
        return true;
    }
    if rights.multi_selection
        && (clipboard_command
            || matches!(
                kind,
                FileContextMenuKind::File
                    | FileContextMenuKind::Folder
                    | FileContextMenuKind::Trash
            ))
    {
        return false;
    }
    match item {
        FileContextMenuItem::Move => rights.clipboard_enabled && rights.move_enabled,
        FileContextMenuItem::Trash | FileContextMenuItem::Restore => rights.trash_enabled,
        _ => rights.clipboard_enabled || !clipboard_command,
    }
}

pub fn files_context_menu_hit_with_selection(
    layout: &Layout,
    kind: FileContextMenuKind,
    anchor: (f64, f64),
    point: (f64, f64),
    clipboard_enabled: bool,
    multi_selection: bool,
) -> Option<FileContextMenuItem> {
    files_context_menu_hit_with_clipboard_kind(
        layout,
        kind,
        anchor,
        point,
        clipboard_enabled,
        clipboard_enabled,
        multi_selection,
    )
}

/// A remembered folder may be copied again but never moved by this release.
pub fn files_context_menu_hit_with_clipboard_kind(
    layout: &Layout,
    kind: FileContextMenuKind,
    anchor: (f64, f64),
    point: (f64, f64),
    clipboard_enabled: bool,
    move_enabled: bool,
    multi_selection: bool,
) -> Option<FileContextMenuItem> {
    files_context_menu_hit_with_rights(
        layout,
        kind,
        anchor,
        point,
        FileContextMenuRights {
            clipboard_enabled,
            move_enabled,
            trash_enabled: !multi_selection,
            multi_selection,
            batch_copy: false,
            batch_rename_enabled: false,
            recursive_search_enabled: true,
            empty_trash_enabled: true,
            tags_enabled: true,open_with_enabled:true,
            favorite_enabled: true,
        },
    )
}

pub fn files_context_menu_hit_with_rights(
    layout: &Layout,
    kind: FileContextMenuKind,
    anchor: (f64, f64),
    point: (f64, f64),
    rights: FileContextMenuRights,
) -> Option<FileContextMenuItem> {
    let b = files_context_menu_bounds(layout, kind, anchor.0, anchor.1)?;
    if context_item_enabled(kind,FileContextMenuItem::Tags,rights)
        && let Some(cells)=tag_cells(b,kind)
        && let Some(i)=cells.iter().position(|r|r.contains(point.0,point.1)){
        return Some(FileContextMenuItem::TagColor(i as u8));
    }
    kind.rows().iter().find_map(|&(item, _, offset)| {
        (context_item_enabled(kind, item, rights)
            && context_row(b,kind,offset)?.contains(point.0, point.1))
        .then_some(item)
    })
}

fn context_chrome(
    pix: &mut Pixmap,
    p: ControlGlassTile,
    scale: u32,
    dark: bool,
    live_backdrop: bool,
) {
    let k = scale as f32;
    let width = pix.width() as usize;
    let (w, h) = (p.width, p.height);
    let r = p.radius.min(w / 2.).min(h / 2.);
    let (fill, fill_alpha) = match (dark, live_backdrop) {
        (false, true) => (0xf3f7fc, 0.68),
        (true, true) => (0x1f2229, 0.69),
        (false, false) => (0xf0f4f8, 1.),
        (true, false) => (0x292c34, 1.),
    };
    let (shadow, big_alpha, big_y, big_sigma, tiny_alpha, tiny_sigma, inset_alpha) = if dark {
        (0x000000, 0.29, 6., 8.5, 0.19, 1.5, 0.07)
    } else {
        (0x101a28, 0.13, 4., 6., 0.09, 1., 0.35)
    };
    for (i, px) in pix.data_mut().chunks_exact_mut(4).enumerate() {
        let x = ((i % width) as f32 + 0.5) / k - p.x;
        let y = ((i / width) as f32 + 0.5) / k - p.y;
        let sdf = |offset: f32| distance(x, y - offset, w, h, r);
        let coverage = |d: f32| (0.5 - d * k).clamp(0., 1.);
        let d = sdf(0.);
        let outer = coverage(d);
        if outer < 1. {
            over(
                px,
                shadow,
                (1. - outer) * big_alpha * blurred_edge(sdf(big_y), big_sigma),
            );
            over(
                px,
                shadow,
                (1. - outer) * tiny_alpha * blurred_edge(sdf(1.), tiny_sigma),
            );
        }
        if outer <= 0. {
            continue;
        }
        over(px, fill, fill_alpha * outer);
        let padding = coverage(d + 1.);
        over(
            px,
            0xffffff,
            inset_alpha * (padding - coverage(sdf(1.) + 1.)).max(0.),
        );
        let (edge, alpha) = if dark {
            let edges = [
                (y, 0xeaf1fc, 0.25),
                (w - x, 0xe0eaf9, 0.17),
                (h - y, 0xdde6f5, 0.13),
                (x, 0xe0eaf9, 0.17),
            ];
            let (_, c, a) = edges
                .into_iter()
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .unwrap();
            (c, a)
        } else {
            (0x374353, 0.18)
        };
        over(px, edge, alpha * (outer - padding).max(0.));
    }
}

/// V41's browser fallback check is taller and lighter than Inter U+2713.
/// Reproduce that narrow, steep silhouette only in Files context radios.
/// The center stays fixed at x164.5 in a 184px menu; y is relative to its row.
fn context_check(pix: &mut Pixmap, cx: f32, row_y: f32, tf: Transform) -> Option<()> {
    let stroke = path(|p| {
        p.move_to(cx - 3.25, row_y + 10.75);
        p.line_to(cx - 0.6, row_y + 14.15);
        p.line_to(cx + 0.15, row_y + 12.5);
        p.line_to(cx + 0.75, row_y + 11.25);
        p.line_to(cx + 1.75, row_y + 9.25);
        p.line_to(cx + 3.25, row_y + 7.25);
    })?;
    outlined(pix, &stroke, rgba(0xffffff, 255), 0.82, tf);
    Some(())
}

/// Native file-only RMB overlay. If the caller can sample the client scene,
/// paint its optical patch first, then composite this premultiplied layer.
/// For unsupported backdrops use `live_backdrop=false` for an opaque pane.
pub fn render_file_context_menu(
    layout: &Layout,
    anchor: (f64, f64),
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    hovered: Option<FileContextMenuItem>,
    live_backdrop: bool,
) -> Option<Layer> {
    render_files_context_menu(
        layout,
        anchor,
        scale,
        dark,
        fonts,
        FileContextMenuKind::File,
        FileContextMenuPaint {
            tag_mask:0,tag_mixed_mask:0,
            hovered,
            live_backdrop,
            trash_enabled: true,
            clipboard_enabled: true,
            move_enabled: true,
            multi_selection: false,
            batch_copy: false,
            batch_rename_enabled: false,
            recursive_search_enabled: true,
            empty_trash_enabled: true,
            tags_enabled: true,open_with_enabled:true,
            favorite_enabled: true,
        },
    )
}

#[derive(Clone, Copy)]
pub struct FileContextMenuPaint {
    pub hovered: Option<FileContextMenuItem>,
    pub live_backdrop: bool,
    pub clipboard_enabled: bool,
    pub move_enabled: bool,
    pub multi_selection: bool,
    pub batch_copy: bool,
    pub batch_rename_enabled: bool,
    pub recursive_search_enabled: bool,
    pub empty_trash_enabled: bool,
    pub tags_enabled: bool,
    pub open_with_enabled:bool,
    pub favorite_enabled: bool,
    pub trash_enabled: bool,
    pub tag_mask:u8,
    pub tag_mixed_mask:u8,
}

pub fn render_files_context_menu(
    layout: &Layout,
    anchor: (f64, f64),
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    kind: FileContextMenuKind,
    paint: FileContextMenuPaint,
) -> Option<Layer> {
    let bounds = files_context_menu_bounds(layout, kind, anchor.0, anchor.1)?;
    let mut patch = files_context_menu_patch(layout, kind, anchor.0, anchor.1)?;
    let x = bounds.x - SHADOW_MARGIN;
    let y = bounds.y - SHADOW_MARGIN;
    patch.x -= x as f32;
    patch.y -= y as f32;
    let w = bounds.width + SHADOW_MARGIN as u32 * 2;
    let h = bounds.height + SHADOW_MARGIN as u32 * 2;
    let mut canvas = Painter::new(w, h, scale, fonts)?;
    let pix = canvas.pixmap_mut();
    let tf = Transform::from_scale(scale as f32, scale as f32);
    context_chrome(pix, patch, scale, dark, paint.live_backdrop);
    let mut labels = Painter::new(w, h, scale, fonts)?;
    let mut selection = Painter::new(w, h, scale, fonts)?;
    let enabled = |item| {
        context_item_enabled(
            kind,
            item,
            FileContextMenuRights {
                clipboard_enabled: paint.clipboard_enabled,
                move_enabled: paint.move_enabled,
                trash_enabled: paint.trash_enabled,
                multi_selection: paint.multi_selection,
                batch_copy: paint.batch_copy,
                batch_rename_enabled: paint.batch_rename_enabled,
                recursive_search_enabled: paint.recursive_search_enabled,
                empty_trash_enabled: paint.empty_trash_enabled,
                tags_enabled: paint.tags_enabled,
                open_with_enabled:paint.open_with_enabled,
                favorite_enabled: paint.favorite_enabled,
            },
        )
    };
    let mut muted = if kind.rows().iter().any(|&(item, _, _)| !enabled(item)) {
        Some(Painter::new(w, h, scale, fonts)?)
    } else {
        None
    };
    for &separator in kind.separators() {
        if bounds.width <= 2 * (INSET + 6) || bounds.height <= separator + 2 {
            continue;
        }
        let (rule, alpha) = if dark { (0xebeff9, 43) } else { (0x374353, 36) };
        filled(
            pix,
            &svg_rect(
                patch.x + 11.,
                patch.y + separator as f32*context_vscale(bounds,kind),
                patch.width - 22.,
                1.,
                0.,
            )?,
            rgba(rule, alpha),
            tf,
        );
    }
    if let Some(cells)=tag_cells(bounds,kind){
        let available=enabled(FileContextMenuItem::Tags);
        for (i,cell) in cells.iter().enumerate(){
            let cx=(cell.x-x) as f32+cell.width as f32/2.;
            let cy=(cell.y-y) as f32+cell.height as f32/2.;
            let active=paint.tag_mask&(1<<i)!=0;
            let mixed=paint.tag_mixed_mask&(1<<i)!=0;
            let hover=available&&paint.hovered==Some(FileContextMenuItem::TagColor(i as u8));
            if active||mixed||hover {
                filled(pix,&svg_rect(cx-10.,cy-10.,20.,20.,10.)?,rgba(
                    if active||mixed {CONTEXT_TAG_PALETTE[i].0}else if dark{0xd0d3da}else{0x6b7380},if available{255}else{90}),tf);
                filled(pix,&svg_rect(cx-8.5,cy-8.5,17.,17.,8.5)?,rgba(if dark{0x30343c}else{0xf2f4f7},255),tf);
            }
            filled(pix,&svg_rect(cx-7.,cy-7.,14.,14.,7.)?,rgba(CONTEXT_TAG_PALETTE[i].0,if available{255}else{90}),tf);
            if mixed{filled(pix,&svg_rect(cx-4.,cy-1.,8.,2.,1.)?,rgba(0xffffff,255),tf);}
        }
    }
    for &(item, label, offset) in kind.rows() {
        let label = if item==FileContextMenuItem::Tags {
            if let Some(FileContextMenuItem::TagColor(i))=paint.hovered{
                CONTEXT_TAG_PALETTE.get(i as usize).map_or(label,|v|v.1)
            }else{label}
        }else if item == FileContextMenuItem::Rename && paint.multi_selection {
            "Переименовать…"
        } else { label };
        let Some(r) = context_row(bounds,kind,offset) else {
            continue;
        };
        let rx = (r.x - x) as f32;
        let ry = (r.y - y) as f32;
        if !enabled(item)
            && let Some(muted) = &mut muted
        {
            muted.text(label, rx + 8., ry + 15.5, 13., false, rgb(0xffffff));
            continue;
        }
        let selected = paint.hovered == Some(item);
        if selected {
            filled(
                pix,
                &svg_rect(rx, ry, r.width as f32, r.height as f32, 5.)?,
                rgba(if dark { 0x1269d5 } else { 0x0868d6 }, 255),
                tf,
            );
        }
        let m = if selected {
            &mut selection
        } else {
            &mut labels
        };
        m.text(label, rx + 8., ry + 15.5, 13., false, rgb(0xffffff));
        if kind.is_checked(item) {
            context_check(m.pixmap_mut(), rx + r.width as f32 - 14.5, ry, tf)?;
        }
    }
    apply_menu_ink(
        pix,
        labels.finish(),
        if dark { 0xf8f9fd } else { 0x202227 },
        false,
        scale as usize,
    );
    apply_menu_ink(pix, selection.finish(), 0xffffff, false, scale as usize);
    if let Some(muted) = muted {
        apply_menu_ink(
            pix,
            muted.finish(),
            if dark { 0xa0a2a9 } else { 0x888a91 },
            false,
            scale as usize,
        );
    }
    Some(Layer {
        pixmap: canvas.finish(),
        x,
        y,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_menu_adds_only_the_active_hidden_copy_row() {
        let layout = Layout::new(1000, 670);
        let anchor = Rect {
            x: 284,
            y: 1,
            width: 52,
            height: 22,
        };
        let kind = AppMenuKind::Window;
        let model = FileMenuAvailability {
            show_copy_progress: true,
            ..Default::default()
        };
        let base = app_menu_bounds(&layout, anchor, kind).unwrap();
        let with_copy =
            app_menu_bounds_with_file_actions(&layout, anchor, kind, Some(model)).unwrap();
        assert_eq!(
            app_menu_bounds_with_file_actions(&layout, anchor, kind, Some(Default::default())),
            Some(base)
        );
        assert_eq!(
            (base.x, base.y, base.width, with_copy.height - base.height),
            (
                with_copy.x,
                with_copy.y,
                with_copy.width,
                ROW_HEIGHT + SEPARATOR_HEIGHT
            )
        );
        let point =
            |y, actions| app_menu_hit_with_file_actions(&layout, anchor, kind, 330., y, actions);
        assert_eq!(point(40., Some(model)), Some(0));
        assert_eq!(point(62., Some(model)), Some(1));
        assert_eq!(point(80., Some(model)), None);
        assert_eq!(point(98., Some(model)), Some(WINDOW_COPY_PROGRESS_ROW));
        assert_eq!(point(98., None), None);
        let Ok(fonts) = Fonts::load() else { return };
        let p = Painter::new(1, 1, 1, &fonts).unwrap();
        assert!(
            p.measure("Показать ход копирования", 13., false) + 22. + 7. + 2. * INSET as f32
                <= 213. + 3. / 32.
        );
        for dark in [false, true] {
            let draw = |hovered, file_actions, window_commands_disabled| {
                render_app_menu(
                    &layout,
                    anchor,
                    1,
                    dark,
                    &fonts,
                    kind,
                    AppMenuPaint {
                        hovered,
                        adaptive_rim: dark,
                        window_commands_disabled,
                        file_actions,
                    },
                )
                .unwrap()
            };
            assert_eq!(
                draw(None, None, false).pixmap.data(),
                draw(None, Some(Default::default()), false).pixmap.data()
            );
            assert_ne!(
                draw(None, Some(model), false).pixmap.data(),
                draw(Some(WINDOW_COPY_PROGRESS_ROW), Some(model), false)
                    .pixmap
                    .data()
            );
            let disabled = draw(None, None, true);
            assert_ne!(
                disabled.pixmap.data(),
                draw(None, None, false).pixmap.data()
            );
            for row in [WINDOW_MINIMIZE_ROW, WINDOW_TOGGLE_MAXIMIZED_ROW] {
                assert_eq!(
                    disabled.pixmap.data(),
                    draw(Some(row), None, true).pixmap.data(),
                    "unavailable window commands must not show a hover state",
                );
            }
        }
    }

    #[test]
    fn active_file_menu_models_live_rows_and_no_disabled_hits() {
        let Ok(fonts) = Fonts::load() else { return };
        let layout = Layout::new(1000, 670);
        let anchor = Rect {
            x: 105,
            y: 1,
            width: 51,
            height: 22,
        };
        let kind = AppMenuKind::File;
        let active = FileMenuAvailability {
            new_folder: true,
            rename: false,
            show_copy_progress: false,
        };
        assert_eq!(app_menu_bounds(&layout, anchor, kind).unwrap().height, 80);
        assert_eq!(
            app_menu_bounds_with_file_actions(&layout, anchor, kind, Some(active))
                .unwrap()
                .height,
            135
        );
        assert_eq!(
            app_menu_bounds_with_file_actions(&layout, anchor, kind, Some(active))
                .unwrap()
                .width,
            218
        );
        let p = Painter::new(1, 1, 1, &fonts).unwrap();
        assert!(
            218. - 2. * INSET as f32
                - 22.
                - 7.
                - p.measure("Новая папка", 13., false)
                - p.measure("Super+Shift+N", 11., false)
                >= 14.
        );
        let hit = |y| app_menu_hit_with_file_actions(&layout, anchor, kind, 150., y, Some(active));
        assert_eq!(hit(40.), Some(0));
        assert_eq!(hit(63.), Some(1));
        assert_eq!(hit(80.), None);
        assert_eq!(hit(93.), None);
        assert_eq!(hit(115.), Some(4));
        assert_eq!(hit(145.), Some(5));
        assert_eq!(file_menu_item(0, true), Some(FileMenuItem::NewFolder));
        assert_eq!(file_menu_item(2, true), None);
        assert_eq!(file_menu_item(3, true), Some(FileMenuItem::Rename));
        assert_eq!(file_menu_item(0, false), Some(FileMenuItem::Open));
        for dark in [false, true] {
            for scale in [1, 2] {
                let draw = |hovered, state| {
                    render_app_menu(
                        &layout,
                        anchor,
                        scale,
                        dark,
                        &fonts,
                        kind,
                        AppMenuPaint {
                            hovered,
                            adaptive_rim: dark,
                            window_commands_disabled: false,
                            file_actions: Some(state),
                        },
                    )
                    .unwrap()
                };
                let rest = draw(None, active);
                assert_eq!(
                    rest.pixmap.data(),
                    draw(Some(3), active).pixmap.data(),
                    "disabled hover must be a no-op"
                );
                let enabled = FileMenuAvailability {
                    rename: true,
                    ..active
                };
                assert_ne!(
                    rest.pixmap.data(),
                    draw(None, enabled).pixmap.data(),
                    "disabled row is visibly muted"
                );
                assert_ne!(
                    rest.pixmap.data(),
                    draw(Some(0), active).pixmap.data(),
                    "create is interactive"
                );
            }
        }
    }

    #[test]
    fn reference_rows_hit_only_their_23_px_pills() {
        let layout = Layout::new(1000, 670);
        let anchor = Rect {
            x: 96,
            y: 2,
            width: 38,
            height: 22,
        };
        let b = file_menu_bounds(&layout, anchor).unwrap();
        assert_eq!(
            b,
            Rect {
                x: 96,
                y: 25,
                width: 193,
                height: 80
            }
        );
        assert_eq!(file_menu_patch(&layout, anchor, false).unwrap().radius, 11.);
        assert_eq!(file_menu_patch(&layout, anchor, true).unwrap().radius, 13.);
        assert_eq!(
            file_menu_hit(&layout, anchor, 126., 31.5),
            Some(FileMenuItem::Open)
        );
        assert_eq!(
            file_menu_hit(&layout, anchor, 126., 54.5),
            Some(FileMenuItem::Preview)
        );
        assert_eq!(
            file_menu_hit(&layout, anchor, 126., 77.5),
            Some(FileMenuItem::Search)
        );
        assert_eq!(file_menu_hit(&layout, anchor, 126., 100.5), None);
        assert_eq!(file_menu_hit(&layout, anchor, 100., 57.), None);
    }

    #[test]
    fn render_paints_only_the_selected_pill_at_both_scales() {
        let Ok(fonts) = Fonts::load() else { return };
        let layout = Layout::new(1000, 670);
        let anchor = Rect {
            x: 105,
            y: 1,
            width: 51,
            height: 22,
        };
        for dark in [false, true] {
            for scale in [1, 2] {
                let open = render_file_menu(&layout, anchor, scale, dark, &fonts, None).unwrap();
                let selected = render_file_menu(
                    &layout,
                    anchor,
                    scale,
                    dark,
                    &fonts,
                    Some(FileMenuItem::Preview),
                )
                .unwrap();
                let sample = |layer: &Layer, x: i32, y: i32| {
                    let x = (x - layer.x) as u32 * scale;
                    let y = (y - layer.y) as u32 * scale;
                    layer.pixmap.pixel(x, y).unwrap()
                };
                assert_eq!(sample(&open, 115, 40), sample(&selected, 115, 40));
                let highlight = sample(&selected, 115, 65);
                assert_eq!(
                    [
                        highlight.red(),
                        highlight.green(),
                        highlight.blue(),
                        highlight.alpha()
                    ],
                    [8, 107, 214, 255]
                );
                assert_ne!(sample(&open, 115, 65), highlight);
            }
        }
    }

    #[test]
    fn chrome_snaps_to_logical_pixels_before_device_scale() {
        let Ok(fonts) = Fonts::load() else { return };
        let layout = Layout::new(1000, 670);
        let anchor = Rect {
            x: 105,
            y: 1,
            width: 51,
            height: 22,
        };
        for dark in [false, true] {
            let aperture = file_menu_patch(&layout, anchor, dark).unwrap();
            assert_eq!((aperture.y, aperture.y + aperture.height), (26., 105.));
            for scale in [1, 2] {
                let layer = render_file_menu(&layout, anchor, scale, dark, &fonts, None).unwrap();
                let k = scale as i32;
                let edge = |row: i32| {
                    layer
                        .pixmap
                        .pixel(((200 - layer.x) * k) as u32, (row - layer.y * k) as u32)
                        .unwrap()
                };
                for strip in [26 * k, 104 * k] {
                    let rim = edge(strip);
                    for sub in 1..k {
                        assert_eq!(edge(strip + sub), rim);
                    }
                    assert_ne!(edge(strip - 1), rim);
                    assert_ne!(edge(strip + k), rim);
                }
                if !dark {
                    let inset = edge(27 * k);
                    assert!(inset.red() > edge(28 * k).red());
                    assert!(inset.red() > edge(26 * k).red());
                }
            }
        }
    }

    #[test]
    fn adaptive_rim_never_double_paints_dark_border_or_changes_light() {
        let Ok(fonts) = Fonts::load() else { return };
        let layout = Layout::new(1000, 670);
        let anchor = Rect {
            x: 105,
            y: 1,
            width: 51,
            height: 22,
        };
        for scale in [1, 2] {
            let draw = |dark, adaptive| {
                render_file_menu_with_glass(&layout, anchor, scale, dark, &fonts, None, adaptive)
                    .unwrap()
            };
            let sample = |layer: &Layer, x: i32, y: i32| {
                layer
                    .pixmap
                    .pixel((x - layer.x) as u32 * scale, (y - layer.y) as u32 * scale)
                    .unwrap()
            };
            let light = draw(false, false);
            assert_eq!(light.pixmap.data(), draw(false, true).pixmap.data());
            let fallback = draw(true, false);
            let adapted = draw(true, true);
            assert!(sample(&fallback, 200, 26).alpha() > sample(&adapted, 200, 26).alpha());
            assert!(sample(&fallback, 200, 25).alpha() > sample(&adapted, 200, 25).alpha());
            assert_eq!(sample(&fallback, 200, 28), sample(&adapted, 200, 28));
            assert!(sample(&fallback, 200, 105).alpha() > sample(&adapted, 200, 105).alpha());
        }
    }

    #[test]
    fn every_left_menu_uses_the_measured_chromium_extent() {
        let layout = Layout::new(1000, 670);
        let anchor = Rect {
            x: 13,
            y: 1,
            width: 24,
            height: 22,
        };
        for (kind, width, height) in [
            (AppMenuKind::System, 284., 221.),
            (AppMenuKind::App, 190., 79.),
            (AppMenuKind::File, 192. + 11. / 64., 79.),
            (AppMenuKind::View, 228.5625, 134.),
            (AppMenuKind::Go, 190., 79.),
            (AppMenuKind::Window, 213.09375, 56.),
            (AppMenuKind::Help, 209. + 7. / 64., 56.),
        ] {
            for dark in [false, true] {
                let patch = app_menu_patch(&layout, anchor, kind, dark).unwrap();
                assert_eq!(
                    (patch.x, patch.y, patch.width, patch.height),
                    (13., 26., width, height)
                );
                assert_eq!(patch.radius, if dark { 13. } else { 11. });
            }
        }
    }

    #[test]
    fn view_divider_leaves_hit_index_and_matches_pill_and_check_paint() {
        let Ok(fonts) = Fonts::load() else { return };
        let layout = Layout::new(390, 670);
        let anchor = Rect {
            x: 139,
            y: 1,
            width: 41,
            height: 22,
        };
        let kind = AppMenuKind::View;
        let at = |y| app_menu_hit(&layout, anchor, kind, 150., y);
        assert_eq!(at(53.), Some(0));
        assert_eq!(at(54.), Some(1));
        assert_eq!(at(80.5), None);
        assert_eq!(at(85.5), Some(3));
        for scale in [1, 2] {
            for dark in [false, true] {
                let render = |hovered| {
                    render_app_menu(
                        &layout,
                        anchor,
                        scale,
                        dark,
                        &fonts,
                        kind,
                        AppMenuPaint {
                            hovered,
                            adaptive_rim: dark,
                            window_commands_disabled: false,
                            file_actions: None,
                        },
                    )
                    .unwrap()
                };
                let rest = render(None);
                assert_eq!(rest.pixmap.data(), render(Some(2)).pixmap.data());
                let color = |layer: &Layer, x: i32, y: i32| {
                    layer
                        .pixmap
                        .pixel((x - layer.x) as u32 * scale, (y - layer.y) as u32 * scale)
                        .unwrap()
                };
                let checked_row = render(Some(1));
                assert_ne!(color(&rest, 150, 63), color(&checked_row, 150, 63));
                assert_ne!(color(&rest, 245, 81), color(&rest, 245, 80));
                let check_has_ink = (149..162)
                    .any(|x| (58..72).any(|y| color(&rest, x, y) != color(&rest, 166, y)));
                assert!(check_has_ink);
            }
        }
    }

    #[test]
    fn multi_context_mutes_single_object_commands_without_enlarging_the_menu() {
        use FileContextMenuItem as Item;
        use FileContextMenuKind as Kind;
        let Ok(fonts) = Fonts::load() else { return };
        let layout = Layout::new(720, 480);
        let anchor = (182., 160.);
        for kind in [Kind::File, Kind::Folder, Kind::BlankGrid, Kind::BlankList] {
            let b = files_context_menu_bounds(&layout, kind, anchor.0, anchor.1).unwrap();
            for &(item, _, offset) in kind.rows() {
                let p = (220., f64::from(b.y) + f64::from(offset) + 11.);
                let disabled = (matches!(kind, Kind::File | Kind::Folder) && item!=Item::Tags)
                    || matches!(item, Item::Paste | Item::Move);
                assert_eq!(
                    files_context_menu_hit_with_selection(&layout, kind, anchor, p, true, true),
                    (!disabled).then_some(item)
                );
                assert_eq!(
                    files_context_menu_hit_with_selection(&layout, kind, anchor, p, true, false),
                    Some(item)
                );
            }
            let representative = match kind {
                Kind::File => Item::Rename,
                Kind::Folder => Item::Properties,
                _ => Item::Move,
            };
            for dark in [false, true] {
                for scale in [1, 2] {
                    let render = |hovered, multi_selection| {
                        render_files_context_menu(
                            &layout,
                            anchor,
                            scale,
                            dark,
                            &fonts,
                            kind,
                            FileContextMenuPaint {
            tag_mask:0,tag_mixed_mask:0,
                                hovered,
                                live_backdrop: true,
                                trash_enabled: true,
                                clipboard_enabled: true,
                                move_enabled: true,
                                multi_selection,
                                batch_copy: false,
                                batch_rename_enabled: false,
                                recursive_search_enabled: true,
                                empty_trash_enabled: true,
                                tags_enabled: true,open_with_enabled:true,
                                favorite_enabled: true,
                            },
                        )
                        .unwrap()
                    };
                    let actual = render(None, true);
                    let forced_hover = render(Some(representative), true);
                    let ordinary_hover = render(Some(representative), false);
                    assert_eq!(
                        (
                            actual.x,
                            actual.y,
                            actual.pixmap.width(),
                            actual.pixmap.height()
                        ),
                        (
                            ordinary_hover.x,
                            ordinary_hover.y,
                            ordinary_hover.pixmap.width(),
                            ordinary_hover.pixmap.height()
                        )
                    );
                    assert_eq!(actual.pixmap.data(), forced_hover.pixmap.data());
                    assert_ne!(actual.pixmap.data(), ordinary_hover.pixmap.data());
                }
            }
        }
    }

    #[test]
    fn clipboard_context_disabled_row_is_muted_and_has_no_hit() {
        use FileContextMenuItem as Item;
        use FileContextMenuKind as Kind;
        let Ok(fonts) = Fonts::load() else { return };
        let layout = Layout::new(720, 480);
        let anchor = (182., 160.);
        let p = Painter::new(1, 1, 1, &fonts).unwrap();
        assert!(
            p.measure("Переместить сюда", 13., false) < (CONTEXT_WIDTH - 2 * INSET - 16) as f32
        );
        for (kind, item, offset) in [
            (Kind::File, Item::Copy, 102),
            (Kind::BlankGrid, Item::Paste, 111),
            (Kind::BlankList, Item::Paste, 111),
            (Kind::BlankGrid, Item::Move, 133),
            (Kind::BlankList, Item::Move, 133),
        ] {
            let point = (220., 171. + f64::from(offset));
            assert_eq!(
                files_context_menu_hit_with_clipboard(&layout, kind, anchor, point, false),
                None
            );
            assert_eq!(
                files_context_menu_hit_with_clipboard(&layout, kind, anchor, point, true),
                Some(item)
            );
            let other = if kind == Kind::File {
                Item::Open
            } else {
                Item::NewFolder
            };
            assert_eq!(
                files_context_menu_hit_with_clipboard(&layout, kind, anchor, (220., 176.), false),
                Some(other)
            );
            assert_eq!(
                files_context_menu_bounds(&layout, kind, anchor.0, anchor.1)
                    .unwrap()
                    .width,
                184
            );
            for dark in [false, true] {
                for scale in [1, 2] {
                    let paint = |hovered, clipboard_enabled| {
                        render_files_context_menu(
                            &layout,
                            anchor,
                            scale,
                            dark,
                            &fonts,
                            kind,
                            FileContextMenuPaint {
            tag_mask:0,tag_mixed_mask:0,
                                hovered,
                                live_backdrop: true,
                                trash_enabled: true,
                                clipboard_enabled,
                                move_enabled: clipboard_enabled,
                                multi_selection: false,
                                batch_copy: false,
                                batch_rename_enabled: false,
                                recursive_search_enabled: true,
                                empty_trash_enabled: true,
                                tags_enabled: true,open_with_enabled:true,
                                favorite_enabled: true,
                            },
                        )
                        .unwrap()
                    };
                    let muted = paint(None, false);
                    assert_eq!(muted.pixmap.data(), paint(Some(item), false).pixmap.data());
                    assert_ne!(muted.pixmap.data(), paint(None, true).pixmap.data());
                    assert_ne!(
                        paint(None, true).pixmap.data(),
                        paint(Some(item), true).pixmap.data()
                    );
                }
            }
        }
        assert_eq!(Kind::Folder.item_index(Item::Copy), Some(3));
        assert_eq!(Kind::Folder.item_index(Item::Paste), None);
        assert_eq!(Kind::Folder.item_index(Item::Move), None);
        assert_eq!(Kind::File.item_index(Item::Move), None);
    }

    #[test]
    fn folder_clipboard_keeps_copy_and_paste_but_disables_move() {
        use FileContextMenuItem as Item;
        use FileContextMenuKind as Kind;
        let layout = Layout::new(708, 413);
        let anchor = (250., 130.);
        let hit = |kind, offset, can_copy_paste, can_move, multi| {
            files_context_menu_hit_with_clipboard_kind(
                &layout,
                kind,
                anchor,
                (300., 130. + offset),
                can_copy_paste,
                can_move,
                multi,
            )
        };
        assert_eq!(hit(Kind::Folder, 91., true, false, false), Some(Item::Copy));
        assert_eq!(hit(Kind::Folder, 91., true, false, true), None);
        for kind in [Kind::BlankGrid, Kind::BlankList] {
            assert_eq!(hit(kind, 122., true, false, false), Some(Item::Paste));
            assert_eq!(hit(kind, 144., true, false, false), None);
            assert_eq!(hit(kind, 144., true, true, false), Some(Item::Move));
            assert_eq!(hit(kind, 122., true, false, true), None);
        }
    }

    #[test]
    fn trash_context_has_only_explicit_authorized_single_or_group_commands() {
        use FileContextMenuItem as Item;
        use FileContextMenuKind as Kind;
        let layout = Layout::new(708, 413);
        let anchor = (250., 130.);
        let single = FileContextMenuRights {
            clipboard_enabled: true,
            move_enabled: false,
            trash_enabled: true,
            multi_selection: false,
            batch_copy: false,
            batch_rename_enabled: false,
            recursive_search_enabled: true,
            empty_trash_enabled: true,
            tags_enabled: true,open_with_enabled:true,
            favorite_enabled: true,
        };
        let hit = |kind, offset, rights| {
            files_context_menu_hit_with_rights(&layout, kind, anchor, (300., 130. + offset), rights)
        };
        for kind in [Kind::TrashBlankGrid, Kind::TrashBlankList] {
            assert_eq!(kind.height(), 116);
            assert_eq!(hit(kind, 16., single), Some(Item::IconView));
            assert_eq!(hit(kind, 38., single), Some(Item::ListView));
            assert_eq!(hit(kind, 53., single), None);
            assert_eq!(hit(kind, 69., single), Some(Item::FolderSearch));
            assert_eq!(kind.item_index(Item::Paste), None);
            assert_eq!(kind.item_index(Item::NewFolder), None);
        }
        assert_eq!(Kind::Trash.rows().len(), 1);
        assert_eq!(hit(Kind::Trash, 16., single), Some(Item::Restore));
        assert_eq!(hit(Kind::File, 135., single), Some(Item::Trash));
        assert_eq!(hit(Kind::Folder, 113., single), Some(Item::Trash));
        assert_eq!(
            hit(
                Kind::File,
                135.,
                FileContextMenuRights {
                    multi_selection: true,
                    ..single
                }
            ),
            Some(Item::Trash)
        );
        assert_eq!(
            hit(
                Kind::Trash,
                16.,
                FileContextMenuRights {
                    multi_selection: true,
                    ..single
                }
            ),
            Some(Item::Restore)
        );
        assert_eq!(
            hit(
                Kind::Trash,
                16.,
                FileContextMenuRights {
                    trash_enabled: false,
                    ..single
                }
            ),
            None
        );
    }

    #[test]
    fn tag_palette_seven_independent_hits_and_disabled_rights(){
        let layout=Layout::new(380,230);
        let anchor=(378.,228.);
        let rights=FileContextMenuRights{clipboard_enabled:true,move_enabled:true,trash_enabled:true,
            multi_selection:false,batch_copy:false,batch_rename_enabled:false,recursive_search_enabled:true,
            empty_trash_enabled:true,tags_enabled:true,open_with_enabled:true,favorite_enabled:true};
        for kind in [FileContextMenuKind::File,FileContextMenuKind::Folder]{
            let b=files_context_menu_bounds(&layout,kind,anchor.0,anchor.1).unwrap();
            for (i,r) in tag_cells(b,kind).unwrap().iter().enumerate(){
                let point=(f64::from(r.x)+11.,f64::from(r.y)+12.);
                assert_eq!(files_context_menu_hit_with_rights(&layout,kind,anchor,point,rights),Some(FileContextMenuItem::TagColor(i as u8)));
                assert_eq!(files_context_menu_hit_with_rights(&layout,kind,anchor,point,FileContextMenuRights{tags_enabled:false,open_with_enabled:false,..rights}),None);
                assert_eq!(files_context_menu_hit_with_rights(&layout,kind,anchor,point,FileContextMenuRights{multi_selection:true,..rights}),Some(FileContextMenuItem::TagColor(i as u8)));
            }
        }
    }
    #[test]
    fn scoped_context_actions_fit_minimum_client_and_mute_disabled_hover() {
        use FileContextMenuItem as Item;
        use FileContextMenuKind as Kind;
        let layout = Layout::new(380, 230);
        let anchor = (378., 228.);
        let rights = FileContextMenuRights {
            clipboard_enabled: true, move_enabled: true, trash_enabled: true,
            multi_selection: false, batch_copy: false, batch_rename_enabled: false,
            recursive_search_enabled: true, empty_trash_enabled: true,
            tags_enabled: true,open_with_enabled:true, favorite_enabled: true,
        };
        let cases = [
            (Kind::Folder, Item::Trash, 113., FileContextMenuRights{trash_enabled:false,..rights}),
            (Kind::TrashBlankGrid, Item::EmptyTrash, 100., FileContextMenuRights{empty_trash_enabled:false,..rights}),
            (Kind::TrashBlankList, Item::EmptyTrash, 100., FileContextMenuRights{empty_trash_enabled:false,..rights}),
            (Kind::BlankGrid, Item::RecursiveSearch, 175., FileContextMenuRights{recursive_search_enabled:false,..rights}),
            (Kind::BlankList, Item::RecursiveSearch, 175., FileContextMenuRights{recursive_search_enabled:false,..rights}),
            (Kind::File, Item::OpenWith, 212., FileContextMenuRights{open_with_enabled:false,..rights}),
            (Kind::File, Item::Tags, 190., FileContextMenuRights{tags_enabled:false,open_with_enabled:false,..rights}),
            (Kind::Folder, Item::Tags, 168., FileContextMenuRights{tags_enabled:false,open_with_enabled:false,..rights}),
            (Kind::Folder, Item::Favorite, 190., FileContextMenuRights{favorite_enabled:false,..rights}),
        ];
        let Ok(fonts) = Fonts::load() else { return };
        let p = Painter::new(1, 1, 1, &fonts).unwrap();
        for (kind, item, offset, denied) in cases {
            let b=files_context_menu_bounds(&layout,kind,anchor.0,anchor.1).unwrap();
            assert_eq!(b.x+b.width as i32,373);
            assert_eq!(b.y+b.height as i32,223);
            let point=(b.x as f64+20.,b.y as f64+offset*f64::from(context_vscale(b,kind)));
            assert_eq!(files_context_menu_hit_with_rights(&layout,kind,anchor,point,rights),Some(item));
            assert_eq!(files_context_menu_hit_with_rights(&layout,kind,anchor,point,denied),None);
            let label=kind.rows().iter().find(|row|row.0==item).unwrap().1;
            assert!(p.measure(label,13.,false) < (CONTEXT_WIDTH-2*INSET-16) as f32, "{label}");
            for dark in [false,true] {
                for scale in [1,2] {
                    let draw=|rights:FileContextMenuRights,hovered|render_files_context_menu(
                        &layout,anchor,scale,dark,&fonts,kind,FileContextMenuPaint {
            tag_mask:0,tag_mixed_mask:0,
                            hovered, live_backdrop:true, clipboard_enabled:rights.clipboard_enabled,
                            move_enabled:rights.move_enabled, trash_enabled:rights.trash_enabled,
                            multi_selection:rights.multi_selection,batch_copy:rights.batch_copy,
                            batch_rename_enabled:rights.batch_rename_enabled,
                            recursive_search_enabled:rights.recursive_search_enabled,
                            empty_trash_enabled:rights.empty_trash_enabled,tags_enabled:rights.tags_enabled,open_with_enabled:rights.open_with_enabled,
                            favorite_enabled:rights.favorite_enabled,
                        }
                    ).unwrap().pixmap;
                    assert_eq!(draw(denied,None).data(),draw(denied,Some(item)).data());
                    assert_ne!(draw(rights,None).data(),draw(rights,Some(item)).data());
                }
            }
        }
        for (kind,offset) in [(Kind::File,69.),(Kind::Folder,47.)] {
            let b=files_context_menu_bounds(&layout,kind,anchor.0,anchor.1).unwrap();
            let point=(b.x as f64+20.,b.y as f64+offset*f64::from(context_vscale(b,kind)));
            let multi=FileContextMenuRights{multi_selection:true,..rights};
            assert_eq!(files_context_menu_hit_with_rights(&layout,kind,anchor,point,multi),None);
            assert_eq!(files_context_menu_hit_with_rights(&layout,kind,anchor,point,
                FileContextMenuRights{batch_rename_enabled:true,..multi}),Some(Item::Rename));
            assert!(context_item_enabled(kind,Item::Tags,multi));
            assert!(!context_item_enabled(kind,Item::Favorite,multi));
            if kind==Kind::Folder {assert!(!context_item_enabled(kind,Item::Trash,multi));}
        }
    }

    #[test]
    fn regular_file_context_anchors_clamps_and_excludes_separator() {
        let layout = Layout::new(720, 480);
        let p = file_context_menu_patch(&layout, 182.3, 160.6).unwrap();
        assert_eq!(
            (p.x, p.y, p.width, p.height, p.radius),
            (182., 161., 184., 228., 11.)
        );
        let b = file_context_menu_bounds(&layout, 715., 475.).unwrap();
        assert_eq!((b.x, b.y), (529, 245));
        assert!(file_context_menu_bounds(&layout, f64::NAN, 180.).is_none());
        let hit = |y| file_context_menu_hit(&layout, 182.3, 160.6, 208., y);
        assert_eq!(hit(168.), Some(FileContextMenuItem::Open));
        assert_eq!(hit(192.), Some(FileContextMenuItem::Preview));
        assert_eq!(hit(214.), None);
        assert_eq!(hit(222.), Some(FileContextMenuItem::Rename));
        assert_eq!(hit(248.), Some(FileContextMenuItem::Properties));
        assert_eq!(hit(273.), Some(FileContextMenuItem::Copy));
        assert_eq!(hit(294.), Some(FileContextMenuItem::Trash));
        assert_eq!(hit(310.), None);
    }

    #[test]
    fn folder_and_blank_menus_share_layout_but_have_distinct_entries() {
        use FileContextMenuItem as Item;
        use FileContextMenuKind as Kind;
        let layout = Layout::new(390, 310);
        let anchor = (375., 270.);
        for (kind, height) in [
            (Kind::Folder, 206),
            (Kind::BlankGrid, 191),
            (Kind::BlankList, 191),
        ] {
            let b = files_context_menu_bounds(&layout, kind, anchor.0, anchor.1).unwrap();
            assert_eq!(
                (b.x, b.y, b.width, b.height),
                (199, 303 - height as i32, 184, height)
            );
            let hit = |offset| {
                files_context_menu_hit(&layout, kind, anchor, (250., f64::from(b.y) + offset))
            };
            for &separator in kind.separators() {
                assert_eq!(hit(f64::from(separator)), None);
            }
            if kind == Kind::Folder {
                assert_eq!(hit(16.), Some(Item::Open));
                assert_eq!(hit(47.), Some(Item::Rename));
                assert_eq!(hit(69.), Some(Item::Properties));
                assert_eq!(kind.item_index(Item::Properties), Some(2));
                assert_eq!(kind.item_index(Item::Preview), None);
            } else {
                assert_eq!(hit(16.), Some(Item::NewFolder));
                assert_eq!(hit(47.), Some(Item::IconView));
                assert_eq!(hit(69.), Some(Item::ListView));
                assert_eq!(hit(100.), Some(Item::FolderSearch));
                assert_eq!(hit(122.), Some(Item::Paste));
                assert_eq!(hit(144.), Some(Item::Move));
                assert_eq!(kind.is_checked(Item::IconView), kind == Kind::BlankGrid);
                assert_eq!(kind.is_checked(Item::ListView), kind == Kind::BlankList);
            }
        }
    }

    #[test]
    fn blank_view_check_moves_between_rows_at_native_dpr() {
        use FileContextMenuKind as Kind;
        let Ok(fonts) = Fonts::load() else { return };
        let layout = Layout::new(720, 480);
        for scale in [1, 2] {
            for dark in [false, true] {
                let draw = |kind| {
                    render_files_context_menu(
                        &layout,
                        (182., 160.),
                        scale,
                        dark,
                        &fonts,
                        kind,
                        FileContextMenuPaint {
            tag_mask:0,tag_mixed_mask:0,
                            hovered: None,
                            live_backdrop: true,
                            trash_enabled: true,
                            clipboard_enabled: true,
                            move_enabled: true,
                            multi_selection: false,
                            batch_copy: false,
                            batch_rename_enabled: false,
                            recursive_search_enabled: true,
                            empty_trash_enabled: true,
                            tags_enabled: true,open_with_enabled:true,
                            favorite_enabled: true,
                        },
                    )
                    .unwrap()
                };
                let grid = draw(Kind::BlankGrid);
                let list = draw(Kind::BlankList);
                for y in 160..320 {
                    for x in 182..366 {
                        if (340..353).contains(&x)
                            && ((202..212).contains(&y) || (224..234).contains(&y))
                        {
                            continue;
                        }
                        let at = |im: &Layer| {
                            im.pixmap
                                .pixel((x - im.x) as u32 * scale, (y - im.y) as u32 * scale)
                                .unwrap()
                        };
                        assert_eq!(at(&grid), at(&list), "{x} {y}");
                    }
                }
                assert_ne!(grid.pixmap.data(), list.pixmap.data());
            }
        }
    }

    #[test]
    fn file_context_has_native_lenses_hover_and_opaque_fallback() {
        let Ok(fonts) = Fonts::load() else { return };
        let layout = Layout::new(720, 480);
        for dark in [false, true] {
            assert_eq!(
                file_context_menu_optics(dark).blur_px,
                if dark { 22. } else { 17. }
            );
            for scale in [1, 2] {
                let draw = |hovered, live| {
                    render_file_context_menu(
                        &layout,
                        (182., 160.),
                        scale,
                        dark,
                        &fonts,
                        hovered,
                        live,
                    )
                    .unwrap()
                };
                let sample = |layer: &Layer, x: i32, y: i32| {
                    layer
                        .pixmap
                        .pixel((x - layer.x) as u32 * scale, (y - layer.y) as u32 * scale)
                        .unwrap()
                };
                let rest = draw(None, true);
                let fallback = draw(None, false);
                let hover = draw(Some(FileContextMenuItem::Preview), true);
                assert_eq!(sample(&fallback, 342, 193).alpha(), 255);
                assert!(sample(&rest, 342, 193).alpha() < 255);
                let p = sample(&hover, 342, 193);
                assert_eq!(
                    [p.red(), p.green(), p.blue(), p.alpha()],
                    if dark {
                        [18, 105, 213, 255]
                    } else {
                        [8, 104, 214, 255]
                    }
                );
                assert_eq!(sample(&rest, 342, 173), sample(&hover, 342, 173));
                assert_eq!(sample(&rest, 342, 213), sample(&hover, 342, 213));
                assert_ne!(sample(&rest, 342, 212), sample(&rest, 342, 213));
            }
        }
    }

    #[test]
    fn placement_flips_above_only_when_it_fits_and_clamps_right() {
        let layout = Layout::new(390, 100);
        let anchor = Rect {
            x: 372,
            y: 90,
            width: 18,
            height: 4,
        };
        assert_eq!(
            file_menu_bounds(&layout, anchor).unwrap(),
            Rect {
                x: 192,
                y: 9,
                width: 193,
                height: 79
            }
        );
    }
}
