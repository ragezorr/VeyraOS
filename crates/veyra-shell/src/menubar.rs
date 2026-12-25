//! Direct Tiny-Skia V41 menubar artwork. The status glyphs have no inputs here.
use super::{BarBattery, BarState, Layer, Layout, Rect, path, svg_rect};
use crate::{App, AppMenuKind};
use tiny_skia::{
    BlendMode, Color, FillRule, LineCap, LineJoin, Mask, Paint, Path, PathBuilder, PixmapPaint,
    Rect as SkRect, Stroke, Transform,
};
use veyra_ui::input_sources::Source;
use veyra_ui::{Fonts, Painter, Pixmap, TextWeight, rgb};

mod svg {
    include!(concat!(env!("OUT_DIR"), "/menubar_svg.rs"));
}

#[derive(Clone, Copy)]
enum Glyph {
    Brand,
    Battery(BarBattery),
    Wifi,
    Search,
    Control,
}

struct GlyphPaint<'a> {
    pix: &'a mut Pixmap,
    transform: Transform,
}
impl GlyphPaint<'_> {
    fn color(&self, alpha: u8) -> Paint<'static> {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(255, 255, 255, alpha));
        paint
    }
    fn fill(&mut self, shape: Option<Path>, alpha: u8, mask: Option<&Mask>) {
        if let Some(shape) = shape {
            self.pix.fill_path(
                &shape,
                &self.color(alpha),
                FillRule::EvenOdd,
                self.transform,
                mask,
            );
        }
    }
    fn stroke(&mut self, shape: Option<Path>, width: f32) {
        if let Some(shape) = shape {
            self.pix.stroke_path(
                &shape,
                &self.color(255),
                &Stroke {
                    width,
                    line_cap: LineCap::Round,
                    ..Stroke::default()
                },
                self.transform,
                None,
            );
        }
    }
    fn draw(&mut self, glyph: Glyph, topbar: bool) {
        match glyph {
            Glyph::Brand => self.fill(svg::brand_mark(), 255, None),
            Glyph::Battery(b) => {
                // Golden Gate uses a fuller, rounder edge-to-edge capsule in
                // the menu bar. Keep the pre-existing compact popup artwork.
                let outline = if topbar {
                    let (x, y, w, h) = svg::BATTERY_FILL;
                    svg_rect(x, y, w, h, 3.8)
                } else {
                    svg::battery_body()
                };
                self.fill(outline.clone(), 112, None);
                if let (Some(mut mask), Some(outline)) =
                    (Mask::new(self.pix.width(), self.pix.height()), outline)
                {
                    mask.fill_path(&outline, FillRule::Winding, true, self.transform);
                    let percent = f32::from(b.percent.min(100));
                    let (x, y, w, h) = svg::BATTERY_FILL;
                    let fill =
                        SkRect::from_xywh(x, y, w * percent / 100., h).map(PathBuilder::from_rect);
                    self.fill(fill, 255, Some(&mask));
                }
                self.fill(svg::battery_terminal(), 166, None);
                let bolt: fn() -> Option<Path> = if topbar {
                    svg::battery_topbar_charge_bolt
                } else {
                    svg::battery_charge_bolt
                };
                if let Some(bolt) = b.charging.then(bolt).flatten() {
                    // Clear room for the bolt, then fill its center in the same ink.
                    // This produces the transparent outline seen on the powered Mac.
                    let mut erase = self.color(255);
                    erase.blend_mode = BlendMode::DestinationOut;
                    self.pix.stroke_path(
                        &bolt,
                        &erase,
                        &Stroke {
                            width: if topbar {
                                svg::BATTERY_TOPBAR_CHARGE_BOLT_STROKE
                            } else {
                                svg::BATTERY_CHARGE_BOLT_STROKE
                            },
                            line_join: LineJoin::Round,
                            ..Stroke::default()
                        },
                        self.transform,
                        None,
                    );
                    self.pix.fill_path(
                        &bolt,
                        &self.color(255),
                        FillRule::Winding,
                        self.transform,
                        None,
                    );
                }
            }
            Glyph::Wifi => {
                self.stroke(svg::wifi_bands(), svg::WIFI_BANDS_STROKE);
                self.fill(
                    if topbar {
                        svg::wifi_topbar_point()
                    } else {
                        svg::wifi_point()
                    },
                    255,
                    None,
                );
            }
            Glyph::Search => {
                self.stroke(svg::search_lens(), svg::SEARCH_LENS_STROKE);
                self.stroke(svg::search_handle(), svg::SEARCH_HANDLE_STROKE);
            }
            Glyph::Control => {
                if topbar {
                    self.stroke(
                        svg::control_topbar_upper(),
                        svg::CONTROL_TOPBAR_UPPER_STROKE,
                    );
                    self.fill(svg::control_topbar_upper_knob(), 255, None);
                } else {
                    self.stroke(svg::control_upper(), svg::CONTROL_UPPER_STROKE);
                    self.fill(svg::control_upper_knob(), 255, None);
                }
                let mut paired = PathBuilder::new();
                if let Some(lower) = if topbar {
                    svg::control_topbar_lower()
                } else {
                    svg::control_lower()
                } {
                    paired.push_path(&lower);
                }
                if let Some(hole) = if topbar {
                    svg::control_topbar_lower_hole()
                } else {
                    svg::control_lower_hole()
                } {
                    paired.push_path(&hole);
                }
                self.fill(paired.finish(), 255, None);
            }
        }
    }
}
impl Glyph {
    fn draw(self, pix: &mut Pixmap, cx: f32, cy: f32, scale: u32) {
        let (w, h, (vw, vh)) = match self {
            Self::Brand => (14., 14., svg::BRAND_VIEW),
            Self::Battery(_) => (25., 15., svg::BATTERY_VIEW),
            Self::Wifi => (18., 14., svg::WIFI_VIEW),
            Self::Search => (14.5, 14.5, svg::SEARCH_VIEW),
            Self::Control => (15., 15., svg::CONTROL_VIEW),
        };
        let k = scale as f32;
        GlyphPaint {
            pix,
            transform: Transform::from_row(
                w / vw * k,
                0.,
                0.,
                h / vh * k,
                (cx - w / 2.) * k,
                (cy - h / 2.) * k,
            ),
        }
        .draw(self, true);
    }
}

/// Popovers reuse the same authored SVG paths, with their own tint/scale.
#[cfg(test)] // old reference compositor for canonical shared Wi-Fi raster regression
pub(super) fn paint_popup_wifi(pix: &mut Pixmap, center: (f32, f32), scale: u32) {
    paint_popup_icon(pix, center, scale, Glyph::Wifi, (14., 10.7), rgb(0xffffff));
}

pub(super) fn paint_popup_battery(
    pix: &mut Pixmap,
    center: (f32, f32),
    scale: u32,
    state: BarBattery,
    ink: [u8; 3],
) {
    paint_popup_icon(
        pix,
        center,
        scale,
        Glyph::Battery(state),
        (20., 20. * svg::BATTERY_VIEW.1 / svg::BATTERY_VIEW.0),
        ink,
    );
}

fn paint_popup_icon(pix:&mut Pixmap,center:(f32,f32),scale:u32,glyph:Glyph,size:(f32,f32),ink:[u8;3]){
    paint_icon_variant(pix,center,scale,glyph,size,ink,false);
}
// Lock-screen status uses the audited menubar's exact paths at the smaller
// secure-screen optical size. Isolate charging cutout in a miniature pixmap.
pub(super) fn paint_secure_wifi(pix:&mut Pixmap,center:(f32,f32),scale:u32){
    paint_icon_variant(pix,(center.0,center.1+0.5),scale,Glyph::Wifi,(16.7,13.),rgb(0xffffff),true);
}
pub(super) fn paint_secure_battery(pix:&mut Pixmap,center:(f32,f32),scale:u32,state:BarBattery){
    paint_icon_variant(pix,center,scale,Glyph::Battery(state),(21.,14.),rgb(0xffffff),true);
}
/// A common status highlight coat: the desktop renders it under glyphs
/// on a transparent bar, the secure screen over its opaque wallpaper.
fn status_selection_ink(dark_ink:bool)->Color {
    if dark_ink {Color::from_rgba8(28,32,39,31)}
    else {Color::from_rgba8(250,249,255,31)}
}

/// Same compact bar rhythm and hit bounds for drawing and pointer input.
pub fn secure_power_cell(layout:&Layout)->Rect {
    let bar=layout.bar();
    Rect {x:bar.width.saturating_sub(37) as i32,y:1,width:28.min(bar.width),height:bar.height.saturating_sub(2)}
}
pub fn paint_secure_power_status(pix:&mut Pixmap,layout:&Layout,scale:u32,highlighted:bool){
    let cell=secure_power_cell(layout);
    if cell.height<14||cell.width<14{return}
    let (cx,cy)=(cell.x as f32+cell.width as f32*0.5,cell.y as f32+cell.height as f32*0.5);
    if highlighted {
        if let Some(capsule)=svg_rect(cell.x as f32,cell.y as f32,cell.width as f32,cell.height as f32,cell.height as f32*0.5){
            let mut paint=Paint::default();paint.set_color(status_selection_ink(false));
            pix.fill_path(&capsule,&paint,FillRule::Winding,Transform::from_scale(scale as f32,scale as f32),None);
        }
    }
    // Power is circular; the 13 px authored outline has the same optical
    // height as the rectangular 21x14 battery and 16x12.5 Wi-Fi masks.
    veyra_ui::icons::draw_icon(pix,veyra_ui::Icon::Power,veyra_ui::Box2::at(cx-6.5,cy-6.5,13.,13.),[255,255,255,255],scale);
}
fn paint_icon_variant(
    pix:&mut Pixmap,center:(f32,f32),scale:u32,glyph:Glyph,size:(f32,f32),ink:[u8;3],topbar:bool,
){
    let k = scale as f32;
    let (w, h) = (size.0 * k, size.1 * k);
    let (vw, vh) = match glyph {
        Glyph::Wifi => svg::WIFI_VIEW,
        Glyph::Battery(_) => svg::BATTERY_VIEW,
        _ => return,
    };
    // Allocate only a miniature layer: charging clearance must never erase
    // pixels from the popover material behind the battery.
    let Some(mut icon) = Pixmap::new((w + 2.).ceil() as u32, (h + 2.).ceil() as u32) else {
        return;
    };
    let x = center.0 * k - w / 2.;
    let y = center.1 * k - h / 2.;
    GlyphPaint {
        pix: &mut icon,
        transform: Transform::from_row(w / vw, 0., 0., h / vh, x.fract(), y.fract()),
    }
    .draw(glyph,topbar);
    for px in icon.data_mut().chunks_exact_mut(4) {
        for i in 0..3 {
            px[i] = ((u16::from(ink[i]) * u16::from(px[3]) + 127) / 255) as u8;
        }
    }
    pix.draw_pixmap(
        x.floor() as i32,
        y.floor() as i32,
        icon.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
}

pub fn render_bar_with_state(
    layout: &Layout,
    scale: u32,
    _dark: bool,
    fonts: &Fonts,
    state: BarState<'_>,
) -> Option<Layer> {
    render_bar_with_contrast(layout, scale, _dark, fonts, state, rgb(0xffffff))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatusPopup {
    Battery,
    InputSource,
    Wifi,
    Control,
    Spotlight,
    Notifications,
    NotificationBanner,
    AppMenu(AppMenuKind),
}
impl StatusPopup {
    const fn cell_index(self) -> Option<usize> {
        match self {
            Self::Battery => Some(3),
            Self::Wifi => Some(2),
            Self::Control => Some(0),
            Self::Spotlight => Some(1),
            Self::InputSource
            | Self::Notifications
            | Self::NotificationBanner
            | Self::AppMenu(_) => None,
        }
    }
}

struct StatusLayout<'a> {
    date: &'a str,
    time: &'a str,
    clock_size: f32,
    date_x: f32,
    time_x: f32,
    clock_cell: Option<(f32, f32)>,
    cells: [(Option<Glyph>, f32, f32); 4],
    input_cell: Option<(Source, f32, f32)>,
    left: f32,
    edge: f32,
}

impl<'a> StatusLayout<'a> {
    fn new(r: Rect, measure: &Painter<'_>, state: BarState<'a>) -> Self {
        let w = r.width;
        let left = if w <= 375 { 7. } else { 13. };
        let right = if w <= 375 { 7. } else { 11. };
        let clock_size = if w <= 430 { 11. } else { 12. };
        let clock_pad = if w <= 430 { 5. } else { 8. };
        let clock_margin = if w <= 430 { 0. } else { 3. };
        // Golden Gate's normal desktop status center pitch is 40.5pt.
        // Alternate integral 40/41pt cells so the exact half-point visual
        // pitch and integer, disjoint input boundaries coexist. Keep the
        // previous compact budget instead of crowding out application menus.
        let desktop_spacing = w > 560;
        let slot = match w {
            0..=375 => 21.,
            376..=430 => 23.,
            431..=510 => 25.,
            511..=560 => 33.,
            _ => 41.,
        };
        let batt_slot = match w {
            0..=375 => 25.,
            376..=430 => 26.,
            431..=510 => 28.,
            511..=560 => 37.,
            _ => 40.,
        };
        let mut edge = w as f32 - right;
        let clock_right = edge;
        let date = if w > 560 { state.clock_date } else { "" };
        let time = if w >= 150 { state.clock_time } else { "" };
        let gap = if date.is_empty() || time.is_empty() {
            0.
        } else {
            measure.measure_weight("  ", clock_size, TextWeight::Medium)
        };
        let date_width = measure.measure_weight(date, clock_size, TextWeight::Medium);
        let time_width = measure.measure_weight(time, clock_size, TextWeight::Medium);
        let clock_w = date_width + gap + time_width;
        let date_x = edge - clock_pad - clock_w;
        let time_x = date_x + date_width + gap;
        if clock_w > 0. {
            edge -= clock_pad * 2. + clock_margin + clock_w;
        }
        // The input indicator sits immediately to the left of the existing
        // status symbols (beside battery when available), as in the login
        // reference. Reserve its small cell first on compact outputs.
        let input_width = state
            .input_source
            .map(|_| {
                if desktop_spacing {
                    return 41.;
                }
                let max_label = Source::ALL
                    .iter()
                    .map(|source| {
                        measure.measure_weight(source.short_label(), clock_size, TextWeight::Medium)
                    })
                    .fold(0_f32, f32::max);
                (max_label + 12.).ceil().clamp(24., 36.)
            })
            .filter(|width| edge.floor() - *width > left + 24.)
            .unwrap_or(0.);
        // A shared integer boundary cannot be included in two rounded hit
        // rectangles, even when the optional input indicator is hidden.
        edge = edge.floor();
        let cells = [
            (Some(Glyph::Control), slot),
            (
                Some(Glyph::Search),
                if desktop_spacing { 40. } else { slot },
            ),
            (Some(Glyph::Wifi), slot),
            (state.battery.map(Glyph::Battery), batt_slot),
        ]
        .map(|(glyph, width)| {
            if glyph.is_some() && edge - width > left + 24. + input_width {
                edge -= width;
                (glyph, edge, width)
            } else {
                (None, 0., 0.)
            }
        });
        let input_cell = state
            .input_source
            .filter(|_| input_width > 0.)
            .map(|source| {
                edge -= input_width;
                (source, edge, input_width)
            });
        Self {
            date,
            time,
            clock_size,
            date_x,
            time_x,
            clock_cell: (clock_w > 0.).then_some((date_x - clock_pad, clock_right)),
            cells,
            input_cell,
            left,
            edge,
        }
    }

    fn popup_cell(&self, height: u32, popup: StatusPopup) -> Option<Rect> {
        let (left, right) = if popup == StatusPopup::InputSource {
            let (_, left, width) = self.input_cell?;
            (left, left + width)
        } else if let Some(index) = popup.cell_index() {
            let (glyph, left, width) = self.cells[index];
            glyph?;
            (left, left + width)
        } else {
            self.clock_cell?
        };
        let x = left.floor().max(0.) as i32;
        Some(Rect {
            x,
            y: 1,
            width: (right.ceil() as u32).saturating_sub(x as u32),
            height: height.saturating_sub(2),
        })
    }

    /// Selected decorations are separate from disjoint hit rectangles. At
    /// normal desktop widths the Mac pill extends a few points into the
    /// empty inter-glyph gap, never reaching a neighboring glyph. Compact
    /// outputs instead keep each pill inside its own cell.
    fn selected_pill(&self, bar: Rect, popup: StatusPopup) -> Option<(f32, f32, f32, f32)> {
        let cell = self.popup_cell(bar.height, popup)?;
        let width: f32 = match popup {
            StatusPopup::Battery | StatusPopup::Control => 46.,
            StatusPopup::Wifi | StatusPopup::Spotlight => 42.,
            StatusPopup::InputSource => 44.,
            // Notification banners are not a selected menu; keep the clock
            // selection's existing independent decoration and app menu style.
            StatusPopup::Notifications
            | StatusPopup::NotificationBanner
            | StatusPopup::AppMenu(_) => return None,
        };
        let width = if bar.width > 560 {
            width
        } else {
            width.min(cell.width as f32)
        };
        let height = 23_f32.min(bar.height.saturating_sub(2) as f32);
        let cx = cell.x as f32 + cell.width as f32 * 0.5;
        let cy = bar.height as f32 * 0.5;
        Some((cx - width * 0.5, cy - height * 0.5, width, height))
    }
}

// Exact selection raster bounds for popup regression tests; not a second
// input geometry API. A decorative desktop fringe can extend into empty gap.
#[cfg(test)]
pub(super) fn status_selection_bounds(
    layout: &Layout,
    fonts: &Fonts,
    state: BarState<'_>,
    popup: StatusPopup,
) -> Option<Rect> {
    let bar = layout.bar();
    let measure = Painter::new(1, 1, 1, fonts)?;
    let (x, y, w, h) = StatusLayout::new(bar, &measure, state).selected_pill(bar, popup)?;
    Some(Rect {
        x: x.floor() as i32,
        y: y.floor() as i32,
        width: ((x + w).ceil() - x.floor()) as u32,
        height: ((y + h).ceil() - y.floor()) as u32,
    })
}

pub const APP_MENU_KINDS: [AppMenuKind; 7] = [
    AppMenuKind::File,
    AppMenuKind::System,
    AppMenuKind::App,
    AppMenuKind::View,
    AppMenuKind::Go,
    AppMenuKind::Window,
    AppMenuKind::Help,
];

pub const fn app_menu_slot(kind: AppMenuKind) -> usize {
    match kind {
        AppMenuKind::File => 0,
        AppMenuKind::System => 1,
        AppMenuKind::App => 2,
        AppMenuKind::View => 3,
        AppMenuKind::Go => 4,
        AppMenuKind::Window => 5,
        AppMenuKind::Help => 6,
    }
}

// Paint and input share this position pass and the visible app name.

fn application_menu_labels(
    bar: Rect,
    measure: &Painter<'_>,
    state: BarState<'_>,
    status: &StatusLayout<'_>,
    mut visit: impl FnMut(AppMenuKind, &str, bool, f32, f32, f32, f32),
) {
    let w = bar.width;
    let menu_size = if w <= 430 { 12. } else { 12.5 };
    let menu_pad = if w <= 430 { 5. } else { 9. };
    let app = match state.active_app {
        Some(App::Files) => "Файлы",
        Some(App::Settings) => "Настройки",
        Some(App::Notes) => "Заметки",
        Some(App::Monitor) => "Монитор системы",
        None => "Рабочий стол",
    };
    let mut x = status.left + 26.;
    for (kind, label, bold, minimum_width) in [
        (AppMenuKind::App, app, true, 0),
        (AppMenuKind::File, "Файл", false, 376),
        (AppMenuKind::View, "Вид", false, 0),
        (AppMenuKind::Go, "Переход", false, 431),
        (AppMenuKind::Window, "Окно", false, 511),
        (AppMenuKind::Help, "Справка", false, 671),
    ] {
        if w < minimum_width {
            continue;
        }
        let label_x = x + menu_pad;
        let width_adjustment = if w > 560 && bold { 4. } else { 0. };
        let label_width = measure.measure(label, menu_size, bold);
        let next = label_x + label_width + menu_pad + width_adjustment;
        if next > status.edge - 3. {
            continue;
        }
        visit(kind, label, bold, menu_size, label_x, x, next);
        x = next + 2.;
    }
}

fn app_trigger_rect(bar: Rect, left: f32, right: f32) -> Rect {
    Rect {
        x: bar.x + left.round() as i32,
        y: bar.y + (bar.height.saturating_sub(22) / 2) as i32,
        width: (right.round() - left.round()).max(0.) as u32,
        height: 22,
    }
}

fn brand_trigger_rect(bar: Rect, left: f32) -> Rect {
    app_trigger_rect(bar, left - 2., left + 22.)
}

pub fn bar_app_menu_anchors(
    layout: &Layout,
    scale: u32,
    fonts: &Fonts,
    state: BarState<'_>,
) -> [Option<Rect>; APP_MENU_KINDS.len()] {
    let mut triggers = [None; APP_MENU_KINDS.len()];
    let bar = layout.bar();
    if bar.height < 22 || bar.width < 38 {
        return triggers;
    }
    let Some(measure) = Painter::new(1, 1, scale, fonts) else {
        return triggers;
    };
    let status = StatusLayout::new(bar, &measure, state);
    triggers[app_menu_slot(AppMenuKind::System)] = Some(brand_trigger_rect(bar, status.left));
    application_menu_labels(
        bar,
        &measure,
        state,
        &status,
        |kind, _, _, _, _, left, right| {
            triggers[app_menu_slot(kind)] = Some(app_trigger_rect(bar, left, right));
        },
    );
    triggers
}

pub fn bar_file_menu_bounds(
    layout: &Layout,
    scale: u32,
    fonts: &Fonts,
    state: BarState<'_>,
) -> Option<Rect> {
    bar_app_menu_anchors(layout, scale, fonts, state)[app_menu_slot(AppMenuKind::File)]
}

/// The visible (and clickable) battery cell, matching the native glyph layout.
pub fn bar_battery_bounds(
    layout: &Layout,
    _scale: u32,
    fonts: &Fonts,
    state: BarState<'_>,
) -> Option<Rect> {
    let r = layout.bar();
    if r.height < 20 || r.width < 24 || state.battery.is_none() {
        return None;
    }
    let measure = Painter::new(1, 1, 1, fonts)?;
    StatusLayout::new(r, &measure, state).popup_cell(r.height, StatusPopup::Battery)
}

/// Measured, non-overlapping input-source anchor, present only if the
/// compositor supplies a real active source and the status bar has room.
pub fn bar_input_source_bounds(
    layout: &Layout,
    _scale: u32,
    fonts: &Fonts,
    state: BarState<'_>,
) -> Option<Rect> {
    let r = layout.bar();
    if r.height < 20 || r.width < 24 || state.input_source.is_none() {
        return None;
    }
    let measure = Painter::new(1, 1, 1, fonts)?;
    StatusLayout::new(r, &measure, state).popup_cell(r.height, StatusPopup::InputSource)
}

/// The same cell used by the painted Wi-Fi glyph.
pub fn bar_wifi_bounds(
    layout: &Layout,
    _scale: u32,
    fonts: &Fonts,
    state: BarState<'_>,
) -> Option<Rect> {
    let r = layout.bar();
    if r.height < 20 || r.width < 24 {
        return None;
    }
    let measure = Painter::new(1, 1, 1, fonts)?;
    StatusLayout::new(r, &measure, state).popup_cell(r.height, StatusPopup::Wifi)
}

/// The clickable Control Center cell shares its coordinates with the painted glyph.
pub fn bar_control_bounds(
    layout: &Layout,
    _scale: u32,
    fonts: &Fonts,
    state: BarState<'_>,
) -> Option<Rect> {
    let r = layout.bar();
    if r.height < 20 || r.width < 24 {
        return None;
    }
    let measure = Painter::new(1, 1, 1, fonts)?;
    StatusLayout::new(r, &measure, state).popup_cell(r.height, StatusPopup::Control)
}

/// Click target for Spotlight uses the same cell as its magnifier.
pub fn bar_spotlight_bounds(
    layout: &Layout,
    _scale: u32,
    fonts: &Fonts,
    state: BarState<'_>,
) -> Option<Rect> {
    let r = layout.bar();
    if r.height < 20 || r.width < 24 {
        return None;
    }
    let measure = Painter::new(1, 1, 1, fonts)?;
    StatusLayout::new(r, &measure, state).popup_cell(r.height, StatusPopup::Spotlight)
}

/// Click target derived from measured date and time, including their padding.
pub fn bar_clock_bounds(
    layout: &Layout,
    _scale: u32,
    fonts: &Fonts,
    state: BarState<'_>,
) -> Option<Rect> {
    let r = layout.bar();
    if r.height < 20 {
        return None;
    }
    let measure = Painter::new(1, 1, 1, fonts)?;
    StatusLayout::new(r, &measure, state).popup_cell(r.height, StatusPopup::Notifications)
}

/// Use the same foreground ink for every menu-bar label and glyph.
/// The shell adds no shadow, stroke, pill, or background.
pub fn render_bar_with_contrast(
    layout: &Layout,
    scale: u32,
    _dark: bool,
    fonts: &Fonts,
    state: BarState<'_>,
    foreground: [u8; 3],
) -> Option<Layer> {
    render_bar_with_battery_popup(layout, scale, _dark, fonts, state, foreground, false)
}

/// Render battery's selected capsule only while its popup is open.
pub fn render_bar_with_battery_popup(
    layout: &Layout,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    state: BarState<'_>,
    foreground: [u8; 3],
    battery_open: bool,
) -> Option<Layer> {
    render_bar_with_status_popup(
        layout,
        scale,
        dark,
        fonts,
        state,
        foreground,
        battery_open.then_some(StatusPopup::Battery),
    )
}

pub fn render_bar_with_status_popup(
    layout: &Layout,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    state: BarState<'_>,
    foreground: [u8; 3],
    open: Option<StatusPopup>,
) -> Option<Layer> {
    let r = layout.bar();
    let mut p = Painter::new(r.width, r.height, scale, fonts)?;
    if r.height < 20 || r.width < 24 {
        return Some(Layer {
            pixmap: p.finish(),
            x: r.x,
            y: r.y,
        });
    }
    // Painter::text is also used on opaque windows and writes opaque glyph edges.
    // Render white into a separate clear mask; red is actual glyph coverage.
    let mut mask = Painter::new(r.width, r.height, scale, fonts)?;
    let status = StatusLayout::new(r, &p, state);
    let left = status.left;
    let cy = r.height as f32 * 0.5;
    let baseline = cy + 4.35;
    for (label, x) in [(status.date, status.date_x), (status.time, status.time_x)] {
        if !label.is_empty() {
            mask.text_weight(
                label,
                x,
                baseline,
                status.clock_size,
                TextWeight::Medium,
                rgb(0xffffff),
            );
        }
    }
    for (glyph, cell_x, width) in status.cells {
        if let Some(glyph) = glyph {
            glyph.draw(p.pixmap_mut(), cell_x + width * 0.5, cy, scale);
        }
    }
    Glyph::Brand.draw(p.pixmap_mut(), left + 9., cy, scale);
    let open_menu = if let Some(StatusPopup::AppMenu(kind)) = open {
        Some(kind)
    } else {
        None
    };
    let mut menu_trigger =
        (open_menu == Some(AppMenuKind::System)).then(|| brand_trigger_rect(r, left));
    application_menu_labels(
        r,
        &p,
        state,
        &status,
        |kind, label, bold, size, x, left, right| {
            mask.text(label, x, baseline, size, bold, rgb(0xffffff));
            if Some(kind) == open_menu {
                menu_trigger = Some(app_trigger_rect(r, left, right));
            }
        },
    );
    let mask = mask.finish();
    for (mask, out) in mask
        .data()
        .chunks_exact(4)
        .zip(p.pixmap_mut().data_mut().chunks_exact_mut(4))
    {
        let text_alpha = u16::from(mask[0]);
        let inv = 255 - text_alpha;
        let alpha = text_alpha + (u16::from(out[3]) * inv + 127) / 255;
        for i in 0..3 {
            out[i] = ((u16::from(foreground[i]) * alpha + 127) / 255) as u8;
        }
        out[3] = alpha as u8;
    }
    if let Some((source, cell_x, width)) = status.input_cell {
        crate::input_menu::paint_bar_input_badge(
            &mut p,
            source,
            cell_x + width * 0.5,
            cy,
            foreground,
            crate::input_menu::input_badge_ink(foreground),
        );
    }
    if open_menu.is_some() {
        if let Some(cell) = menu_trigger
            && let Some(capsule) = svg_rect(
                (cell.x - r.x) as f32,
                (cell.y - r.y) as f32 + 1.,
                cell.width as f32,
                cell.height as f32 - 2.,
                10.,
            )
        {
            let mut paint = Paint::default();
            paint.set_color(if dark {
                Color::from_rgba8(249, 246, 255, 52)
            } else {
                Color::from_rgba8(255, 254, 252, 61)
            });
            paint.blend_mode = BlendMode::DestinationOver;
            p.pixmap_mut().fill_path(
                &capsule,
                &paint,
                FillRule::Winding,
                Transform::from_scale(scale as f32, scale as f32),
                None,
            );
        }
    } else if let Some(open) = open {
        if let Some((x, y, w, h)) = status.selected_pill(r, open) {
            if let Some(capsule) = svg_rect(x, y, w, h, h * 0.5) {
                let mut paint = Paint::default();
                let dark_ink = foreground.iter().copied().max().unwrap_or(0) < 128;
                // Genuine dark Mac capture #1f1f1f -> #3a3a3a is ~12%
                // white. Invert the coat on a light backdrop, independently
                // of the global dark appearance switch.
                paint.set_color(status_selection_ink(dark_ink));
                paint.blend_mode = BlendMode::DestinationOver;
                p.pixmap_mut().fill_path(
                    &capsule,
                    &paint,
                    FillRule::Winding,
                    Transform::from_scale(scale as f32, scale as f32),
                    None,
                );
            }
        } else if open == StatusPopup::Notifications {
            if let Some(clock) = status.popup_cell(r.height, open) {
                if let Some(capsule) = svg_rect(
                    clock.x as f32 + 1.,
                    2.,
                    clock.width as f32 - 2.,
                    clock.height as f32 - 2.,
                    12.,
                ) {
                    let mut paint = Paint::default();
                    let dark_ink = foreground.iter().copied().max().unwrap_or(0) < 128;
                    let a = if dark { 52 } else { 61 };
                    paint.set_color(if dark_ink {
                        Color::from_rgba8(28, 32, 39, a)
                    } else {
                        Color::from_rgba8(250, 249, 255, a)
                    });
                    paint.blend_mode = BlendMode::DestinationOver;
                    p.pixmap_mut().fill_path(
                        &capsule,
                        &paint,
                        FillRule::Winding,
                        Transform::from_scale(scale as f32, scale as f32),
                        None,
                    );
                }
            }
        }
    }
    Some(Layer {
        pixmap: p.finish(),
        x: r.x,
        y: r.y,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secure_status_glyphs_share_optical_axis_and_topbar_coat(){
        let layout=Layout::new(320,300);let cell=secure_power_cell(&layout);let cy=12.5;
        for scale in [1,2]{
            let mut p=Pixmap::new(320*scale,25*scale).unwrap();
            crate::control_popup::paint_secure_keyboard(&mut p,veyra_ui::Box2::at(12.75,cy-7.25,14.5,14.5),scale);
            paint_secure_battery(&mut p,(55.,cy),scale,BarBattery{percent:100,charging:false});
            paint_secure_wifi(&mut p,(90.,cy),scale);
            paint_secure_power_status(&mut p,&layout,scale,false);
            let mut centers=vec![];
            for (x1,x2) in [(10,30),(42,68),(79,101),(cell.x as u32,cell.x as u32+cell.width)]{
                let mut ymin=25*scale;let mut ymax=0;let mut seen=false;
                for y in 0..25*scale {for x in x1*scale..x2*scale{
                    if p.data()[((y*p.width()+x)*4+3) as usize]>=96{
                        seen=true;ymin=ymin.min(y);ymax=ymax.max(y);
                    }
                }}
                assert!(seen);
                let height=(ymax-ymin+1) as f32/scale as f32;
                let center=(ymin+ymax+1) as f32/(2.*scale as f32);
                eprintln!("secure glyph scale={scale} height={height} center={center}");
                assert!((10. ..=12.).contains(&height),"optical height {height}");
                assert!((center-cy).abs()<=1.5,"optical center {center}");
                centers.push(center);
            }
            let spread=centers.iter().copied().fold(0.,f32::max)-centers.iter().copied().fold(25.,f32::min);
            assert!(spread<=1.,"axis spread {spread}");
            p.fill(Color::from_rgba8(100,100,100,255));
            let mut q=p.clone();
            paint_secure_power_status(&mut p,&layout,scale,false);
            paint_secure_power_status(&mut q,&layout,scale,true);
            let point=((12*scale*p.width()+(cell.x as u32+4)*scale)*4) as usize;
            // Exact shared 31/255 coat, no opaque gray custom block.
            assert_eq!(p.data()[point],100);
            assert!((117..=120).contains(&q.data()[point]));
            for (i,(a,b)) in p.data().chunks_exact(4).zip(q.data().chunks_exact(4)).enumerate(){
                if a!=b{
                    let x=(i%p.width() as usize) as u32/scale;let y=(i/p.width() as usize) as u32/scale;
                    assert!(x>=cell.x as u32&&x<cell.x as u32+cell.width&&y>=1&&y<24);
                }
            }
        }
    }
    #[test]
    fn golden_gate_status_pitch_and_selected_pill_keep_disjoint_hits() {
        let fonts = Fonts::load().unwrap();
        let state = BarState {
            active_app: Some(App::Files),
            battery: Some(BarBattery {
                percent: 74,
                charging: true,
            }),
            clock_time: "12:34",
            clock_date: "23 декабря",
            input_source: Some(Source::Us),
        };
        let glyphs: [(StatusPopup, f32, f32); 5] = [
            (StatusPopup::InputSource, 44., 20.),
            (StatusPopup::Battery, 46., 25.),
            (StatusPopup::Wifi, 42., 18.),
            (StatusPopup::Spotlight, 42., 14.5),
            (StatusPopup::Control, 46., 15.),
        ];
        for width in [240, 390, 560, 561, 1000, 1408] {
            let layout = Layout::new(width, 670);
            let bar = layout.bar();
            let measure = Painter::new(1, 1, 1, &fonts).unwrap();
            let status = StatusLayout::new(bar, &measure, state);
            let cells: Vec<_> = glyphs
                .iter()
                .filter_map(|&(kind, selected, glyph)| {
                    status
                        .popup_cell(bar.height, kind)
                        .map(|r| (kind, selected, glyph, r))
                })
                .collect();
            for pair in cells.windows(2) {
                let a = pair[0].3;
                let b = pair[1].3;
                assert!(a.x + a.width as i32 <= b.x);
                if width > 560 {
                    let pitch = (b.x - a.x) as f32 + (b.width as f32 - a.width as f32) * 0.5;
                    assert_eq!(pitch, 40.5);
                }
            }
            for &(kind, selected, _, cell) in &cells {
                let (x, y, w, h) = status.selected_pill(bar, kind).unwrap();
                assert_eq!(
                    w,
                    if width > 560 {
                        selected
                    } else {
                        selected.min(cell.width as f32)
                    }
                );
                assert_eq!((y, h), (1., 23.));
                assert_eq!(x + w * 0.5, cell.x as f32 + cell.width as f32 * 0.5);
                for &(other, _, glyph, neighbor) in &cells {
                    if other != kind {
                        let cx = neighbor.x as f32 + neighbor.width as f32 * 0.5;
                        assert!(x + w <= cx - glyph * 0.5 || x >= cx + glyph * 0.5);
                    }
                }
                for scale in [1, 2] {
                    for ink in [rgb(0x202227), rgb(0xffffff)] {
                        let dark = ink[0] > 128;
                        let render = |open| {
                            render_bar_with_status_popup(
                                &layout, scale, dark, &fonts, state, ink, open,
                            )
                            .unwrap()
                            .pixmap
                        };
                        let before = render(None);
                        let after = render(Some(kind));
                        let mut flat_coat = 0;
                        let mut changed = 0;
                        let k = scale as f32;
                        for (i, (a, b)) in before
                            .data()
                            .chunks_exact(4)
                            .zip(after.data().chunks_exact(4))
                            .enumerate()
                        {
                            let px = (i as u32 % before.width()) as f32 / k;
                            let py = (i as u32 / before.width()) as f32 / k;
                            if a == b {
                                continue;
                            }
                            changed += 1;
                            assert!(
                                px >= x.floor() && px < (x + w).ceil() && py >= y && py < y + h
                            );
                            if a[3] == 0 {
                                assert!(
                                    b[3] <= 31,
                                    "selection coat must not acquire an opaque rim"
                                );
                                flat_coat += usize::from(b[3] == 31);
                            }
                            if a[3] == 255 {
                                panic!("opaque foreground changed");
                            }
                        }
                        assert!(changed > 90 && flat_coat > 0);
                    }
                }
            }
        }
    }

    #[test]
    fn input_source_geometry_and_monochrome_pixels_are_shared_at_both_scales() {
        let fonts = Fonts::load().unwrap();
        let hidden = BarState {
            active_app: Some(App::Files),
            battery: Some(BarBattery {
                percent: 77,
                charging: false,
            }),
            clock_time: "14:52",
            clock_date: "23 декабря",
            input_source: None,
        };
        for width in [240, 390, 500, 1000, 1408] {
            let l = Layout::new(width, 670);
            assert!(bar_input_source_bounds(&l, 1, &fonts, hidden).is_none());
            let visible = BarState {
                input_source: Some(Source::Ru),
                ..hidden
            };
            let target = bar_input_source_bounds(&l, 1, &fonts, visible).unwrap();
            assert_eq!(
                Some(target),
                bar_input_source_bounds(&l, 2, &fonts, visible)
            );
            assert_eq!(
                Some(target),
                bar_input_source_bounds(
                    &l,
                    1,
                    &fonts,
                    BarState {
                        input_source: Some(Source::Ua),
                        ..visible
                    }
                )
            );
            let others = [
                bar_battery_bounds(&l, 1, &fonts, visible),
                bar_wifi_bounds(&l, 1, &fonts, visible),
                bar_spotlight_bounds(&l, 1, &fonts, visible),
                bar_control_bounds(&l, 1, &fonts, visible),
                bar_clock_bounds(&l, 1, &fonts, visible),
            ];
            for r in others.into_iter().flatten().chain(
                bar_app_menu_anchors(&l, 1, &fonts, visible)
                    .into_iter()
                    .flatten(),
            ) {
                assert!(target.x + target.width as i32 <= r.x || r.x + r.width as i32 <= target.x);
            }
            for scale in [1, 2] {
                for dark in [false, true] {
                    let ink = if dark { rgb(0xffffff) } else { rgb(0x202227) };
                    let a =
                        render_bar_with_contrast(&l, scale, dark, &fonts, visible, ink).unwrap();
                    let b = render_bar_with_contrast(
                        &l,
                        scale,
                        dark,
                        &fonts,
                        BarState {
                            input_source: Some(Source::Ua),
                            ..visible
                        },
                        ink,
                    )
                    .unwrap();
                    assert_ne!(a.pixmap.data(), b.pixmap.data());
                    let mut fill = 0;
                    let mut letters = 0;
                    let inverse = crate::input_menu::input_badge_ink(ink);
                    for (i, (ap, bp)) in a
                        .pixmap
                        .data()
                        .chunks_exact(4)
                        .zip(b.pixmap.data().chunks_exact(4))
                        .enumerate()
                    {
                        let x = (i % a.pixmap.width() as usize) as u32;
                        let y = (i / a.pixmap.width() as usize) as u32;
                        let lx = (f64::from(x) + 0.5) / f64::from(scale);
                        let ly = (f64::from(y) + 0.5) / f64::from(scale);
                        if !target.contains(lx, ly) {
                            assert_eq!(
                                ap, bp,
                                "source switch changed pixels outside the stable cell"
                            );
                            continue;
                        }
                        assert!(ap[..3].iter().all(|c| *c <= ap[3]));
                        if ap[3] == 255 {
                            fill += usize::from(ap[..3] == ink);
                            letters += usize::from(
                                (0..3)
                                    .map(|c| i32::from(ap[c]).abs_diff(i32::from(ink[c])))
                                    .sum::<u32>()
                                    > 180,
                            );
                            // Two complementary neutral inks and their AA blends,
                            // not colorful flags. Check both actual endpoints.
                            for c in 0..3 {
                                assert!(
                                    (ink[c].min(inverse[c])..=ink[c].max(inverse[c]))
                                        .contains(&ap[c])
                                );
                            }
                        }
                    }
                    assert!(fill > 20 * scale as usize * scale as usize);
                    assert!(letters > 0, "badge needs actual inverse letter pixels");
                }
            }
        }
    }

    #[test]
    fn application_menu_anchors_are_unique_at_desktop_and_compact_widths() {
        let Ok(fonts) = Fonts::load() else { return };
        let state = BarState {
            active_app: Some(App::Files),
            battery: Some(BarBattery {
                percent: 74,
                charging: false,
            }),
            clock_date: "пн, 21 дек.",
            clock_time: "12:34",
            input_source: None,
        };
        let desktop = bar_app_menu_anchors(&Layout::new(1000, 670), 1, &fonts, state);
        let ordered = [
            AppMenuKind::System,
            AppMenuKind::App,
            AppMenuKind::File,
            AppMenuKind::View,
            AppMenuKind::Go,
            AppMenuKind::Window,
            AppMenuKind::Help,
        ]
        .map(|kind| desktop[app_menu_slot(kind)].unwrap());
        assert!(
            ordered
                .windows(2)
                .all(|p| p[0].x + p[0].width as i32 <= p[1].x)
        );
        assert_eq!(
            desktop,
            bar_app_menu_anchors(&Layout::new(1000, 670), 2, &fonts, state)
        );
        let compact = bar_app_menu_anchors(&Layout::new(390, 670), 1, &fonts, state);
        for (i, kind) in APP_MENU_KINDS.into_iter().enumerate() {
            assert_eq!(
                compact[i].is_some(),
                matches!(
                    kind,
                    AppMenuKind::System | AppMenuKind::App | AppMenuKind::File | AppMenuKind::View
                )
            );
        }
    }

    #[test]
    fn charging_tips_project_past_the_case_without_clipping() {
        let (_, view_height) = svg::BATTERY_VIEW;
        let (_, body_y, _, body_h) = svg::BATTERY_FILL;
        for bolt in [
            svg::battery_charge_bolt(),
            svg::battery_topbar_charge_bolt(),
        ] {
            let bounds = bolt.unwrap().compute_tight_bounds().unwrap();
            assert!(bounds.top() >= 0. && bounds.bottom() <= view_height);
            assert!(bounds.top() <= body_y - 0.55);
            assert!(bounds.bottom() >= body_y + body_h + 0.55);
        }
    }

    #[test]
    fn popup_battery_outline_never_erases_the_card() {
        let mut card = Pixmap::new(48, 32).unwrap();
        card.fill(Color::from_rgba8(221, 232, 245, 255));
        let baseline = card.clone();
        paint_popup_battery(
            &mut card,
            (24., 16.),
            1,
            BarBattery {
                percent: 100,
                charging: true,
            },
            [40, 50, 70],
        );
        assert!(card.data().chunks_exact(4).all(|p| p[3] == 255));
        assert_ne!(card.data(), baseline.data());
        assert_eq!(card.pixel(2, 2), baseline.pixel(2, 2));
    }
    #[test]
    fn compiled_svg_glyphs_have_ink_at_1x_and_2x_and_fit_original_slots() {
        for glyph in [
            Glyph::Brand,
            Glyph::Battery(BarBattery {
                percent: 74,
                charging: true,
            }),
            Glyph::Wifi,
            Glyph::Search,
            Glyph::Control,
        ] {
            for scale in [1, 2] {
                let side = 32 * scale;
                let mut pix = Pixmap::new(side, side).unwrap();
                glyph.draw(&mut pix, 16., 16., scale);
                let mut ink = 0;
                for (i, px) in pix.data().chunks_exact(4).enumerate() {
                    if px[3] > 0 {
                        ink += 1;
                        let x = (i as u32 % side) / scale;
                        let y = (i as u32 / side) / scale;
                        assert!((3..29).contains(&x));
                        assert!((8..24).contains(&y));
                    }
                }
                assert!(ink > 20 * scale * scale);
            }
        }
    }

    /// Measure raster ink, not SVG viewBox or selected hit capsule. A common
    /// optical center and 12–14pt silhouette preserve the distinct proportions.
    #[test]
    fn status_glyphs_have_centered_optical_envelopes_at_both_scales() {
        let fonts = Fonts::load().unwrap();
        for scale in [1, 2] {
            let k = scale as f32;
            let side = 32 * scale;
            for (name, glyph, expected_w, expected_h) in [
                (
                    "battery-charging",
                    Glyph::Battery(BarBattery {
                        percent: 100,
                        charging: true,
                    }),
                    23.,
                    13.,
                ),
                (
                    "battery-full",
                    Glyph::Battery(BarBattery {
                        percent: 100,
                        charging: false,
                    }),
                    22.,
                    12.,
                ),
                ("wifi", Glyph::Wifi, 17., 12.),
                ("spotlight", Glyph::Search, 13., 13.),
                ("control", Glyph::Control, 14., 13.),
            ] {
                let mut pix = Pixmap::new(side, side).unwrap();
                glyph.draw(&mut pix, 16., 16., scale);
                let bbox = |threshold| {
                    let mut min = (side, side);
                    let mut max = (0, 0);
                    for (i, px) in pix.data().chunks_exact(4).enumerate() {
                        if px[3] > threshold {
                            let x = i as u32 % side;
                            let y = i as u32 / side;
                            min = (min.0.min(x), min.1.min(y));
                            max = (max.0.max(x), max.1.max(y));
                        }
                    }
                    (
                        (max.0 + 1 - min.0) as f32 / k,
                        (max.1 + 1 - min.1) as f32 / k,
                        (max.0 + 1 + min.0) as f32 / (2. * k),
                        (max.1 + 1 + min.1) as f32 / (2. * k),
                    )
                };
                // At 1× the narrow pointed charging-bolt apex has only
                // fractional coverage. Keep the strict opaque 2× check, and
                // use the visibly antialiased silhouette at 1×.
                let charging_at_1x = scale == 1 && matches!(glyph, Glyph::Battery(b) if b.charging);
                let threshold = if charging_at_1x { 100 } else { 180 };
                let (w, h, cx, cy) = bbox(threshold);
                eprintln!(
                    "{name} scale={scale}: ink180={:?} ink100={:?} bounds={:?}",
                    bbox(180),
                    bbox(100),
                    bbox(0)
                );
                assert!(
                    (w - expected_w).abs() <= 2.,
                    "{name} {scale}×: {w} vs {expected_w}"
                );
                assert!(
                    (h - expected_h).abs() <= 1.5,
                    "{name} {scale}×: {h} vs {expected_h}"
                );
                // Battery's terminal is lower-opacity and intentionally asymmetric.
                assert!(
                    (cx - 16.).abs() <= 1.5 && (cy - 16.).abs() <= 1.,
                    "{cx}, {cy}"
                );
                let (w, h, _, _) = bbox(0);
                if charging_at_1x {
                    assert!((13. ..=15.).contains(&h));
                }
                assert!(
                    w <= if matches!(glyph, Glyph::Battery(_)) {
                        26.
                    } else {
                        19.
                    }
                );
            }
            let mut p = Painter::new(32, 32, scale, &fonts).unwrap();
            crate::input_menu::paint_bar_input_badge(
                &mut p,
                Source::Ua,
                16.,
                16.,
                rgb(0xffffff),
                rgb(0x202227),
            );
            let pix = p.finish();
            for (i, px) in pix.data().chunks_exact(4).enumerate() {
                if px[3] > 0 {
                    let x = (i as u32 % side) as f32 / k;
                    let y = (i as u32 / side) as f32 / k;
                    assert!((6. ..26.).contains(&x) && (9. ..23.).contains(&y));
                }
            }
        }
    }

    /// Native Retina silhouettes: match the measured component weights,
    /// rather than growing whole glyph boxes or modifying popup assets.
    #[test]
    fn golden_gate_topbar_component_weights_match_reference_shapes() {
        let component_areas = |glyph: Glyph| {
            let side = 64usize;
            let mut pix = Pixmap::new(side as u32, side as u32).unwrap();
            glyph.draw(&mut pix, 16., 16., 2);
            let mut remaining: Vec<bool> = pix.data().chunks_exact(4).map(|p| p[3] > 180).collect();
            let mut parts = Vec::new();
            for seed in 0..remaining.len() {
                if !remaining[seed] {
                    continue;
                }
                remaining[seed] = false;
                let mut stack = vec![seed];
                let mut count = 0;
                while let Some(i) = stack.pop() {
                    count += 1;
                    let x = i % side;
                    let y = i / side;
                    for next in [
                        (x > 0).then(|| i - 1),
                        (x + 1 < side).then(|| i + 1),
                        (y > 0).then(|| i - side),
                        (y + 1 < side).then(|| i + side),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        if remaining[next] {
                            remaining[next] = false;
                            stack.push(next);
                        }
                    }
                }
                if count > 4 {
                    parts.push(count as f32 * 0.25);
                }
            }
            parts.sort_by(f32::total_cmp);
            parts
        };
        let battery = component_areas(Glyph::Battery(BarBattery {
            percent: 100,
            charging: true,
        }));
        let wifi = component_areas(Glyph::Wifi);
        let control = component_areas(Glyph::Control);
        eprintln!("components at 2×: battery={battery:?}, wifi={wifi:?}, control={control:?}");
        assert_eq!(battery.len(), 3, "full charging case and isolated bolt");
        assert!(
            (33. ..=43.).contains(&battery[0]),
            "central bolt should be ~38pt²"
        );
        assert!((70. ..=100.).contains(&battery[1]) && (70. ..=100.).contains(&battery[2]));
        assert_eq!(wifi.len(), 3, "two arcs and separate rounded dot");
        assert!((7. ..=10.5).contains(&wifi[0]), "dot should be ~9pt²");
        assert!((18. ..=25.).contains(&wifi[1]) && (29. ..=38.).contains(&wifi[2]));
        assert_eq!(
            control.len(),
            3,
            "upper knob must remain separated from outline"
        );
        assert!(
            (11. ..=15.).contains(&control[0]),
            "upper knob should be ~12pt²"
        );
        assert!(
            (26. ..=34.).contains(&control[1]),
            "upper outline should be ~30pt²"
        );
        assert!(
            (43. ..=53.).contains(&control[2]),
            "lower switch should be ~48pt²"
        );
    }

    #[test]
    fn complete_bar_uses_one_unshadowed_ink_and_bolt_has_a_clearance() {
        let Ok(fonts) = Fonts::load() else { return };
        let l = Layout::new(1000, 670);
        for (dark, ink, scale) in [(false, [22u8, 32, 42], 1), (true, [245, 246, 247], 2)] {
            let state = BarState {
                clock_date: "Вт, 22 дек.",
                clock_time: "10:46",
                battery: Some(BarBattery {
                    percent: 80,
                    charging: false,
                }),
                ..BarState::default()
            };
            let base = render_bar_with_contrast(&l, scale, dark, &fonts, state, ink)
                .unwrap()
                .pixmap;
            let charging = BarState {
                battery: Some(BarBattery {
                    percent: 80,
                    charging: true,
                }),
                ..state
            };
            let charged = render_bar_with_contrast(&l, scale, dark, &fonts, charging, ink)
                .unwrap()
                .pixmap;
            // At 1× a subpixel gap remains antialiased. At 2× it has
            // nearly clear pixels as well as an antialiased edge.
            let max_gap_alpha = if scale == 1 { 155 } else { 50 };
            let mut transparent_cutout = 0;
            let mut alpha_edges = 0;
            let mut protrusion = 0;
            for (a, b) in base
                .data()
                .chunks_exact(4)
                .zip(charged.data().chunks_exact(4))
            {
                let alpha = b[3];
                assert!((0..3).all(|i| b[i] == ((u16::from(ink[i])*u16::from(alpha)+127)/255) as u8));
                if a[3] < 40 && b[3] > 20 {
                    protrusion += 1;
                }
                if a[3] > 224 && b[3] < max_gap_alpha {
                    transparent_cutout += 1;
                }
                if a[3] == 255 && (20..224).contains(&b[3]) {
                    alpha_edges += 1;
                }
            }
            assert!(
                transparent_cutout > 2,
                "bolt is outlined by a see-through gap"
            );
            assert!(
                alpha_edges >= 4,
                "bolt's transparent outline has antialiasing"
            );
            if scale == 2 {
                assert!(
                    protrusion > 0,
                    "filled bolt tips cross the capsule edge at 2×"
                );
            }
        }
    }

    #[test]
    fn real_bar_draws_only_ink_and_hides_date_on_compact_width() {
        let Ok(fonts) = Fonts::load() else { return };
        let state = BarState {
            active_app: Some(App::Files),
            battery: Some(BarBattery {
                percent: 25,
                charging: false,
            }),
            clock_date: "Вт, 22 дек.",
            clock_time: "10:26",
            input_source: None,
        };
        let full = Layout::new(1000, 670);
        let compact = Layout::new(390, 500);
        for dark in [false, true] {
            let first = render_bar_with_state(&full, 1, dark, &fonts, state)
                .unwrap()
                .pixmap;
            assert_eq!(first.height(), 25);
            assert!(
                first
                    .data()
                    .chunks_exact(4000)
                    .all(|row| row[500 * 4..501 * 4] == [0, 0, 0, 0])
            );
            assert!(
                first
                    .data()
                    .chunks_exact(4)
                    .any(|p| p == [255, 255, 255, 255])
            );
            assert!(
                first
                    .data()
                    .chunks_exact(4)
                    .all(|p| p[..3].iter().all(|c| *c <= p[3]))
            );
            let charged = BarState {
                battery: Some(BarBattery {
                    percent: 80,
                    charging: true,
                }),
                ..state
            };
            let second = render_bar_with_state(&full, 1, dark, &fonts, charged)
                .unwrap()
                .pixmap;
            assert_eq!(first.data().len(), second.data().len());
            assert!(
                first
                    .data()
                    .chunks_exact(4000)
                    .zip(second.data().chunks_exact(4000))
                    .all(|(a, b)| a[..600 * 4] == b[..600 * 4])
            );
            assert_ne!(first.data(), second.data());
            let short = render_bar_with_state(&compact, 1, dark, &fonts, state)
                .unwrap()
                .pixmap;
            let no_date = BarState {
                clock_date: "",
                ..state
            };
            assert_eq!(
                short.data(),
                render_bar_with_state(&compact, 1, dark, &fonts, no_date)
                    .unwrap()
                    .pixmap
                    .data()
            );
        }
    }
}
