//! Separate client-decorated xdg_toplevel for a running batch copy. Its
//! close control hides only this surface; Stop belongs to the group.
use crate::view;
use smithay_client_toolkit::shell::xdg::window::Window;
use veyra_ui::{Box2, ChromePalette, Fonts, Painter, Pixmap, rgb};

pub const APP_ID: &str = "local.veyra.Files.Progress";
pub const SIZE: (u32, u32) = (405, 84);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hit {
    Close,
    Stop,
    Drag,
}

pub struct Surface {
    pub window: Window,
    pub size: (u32, u32),
    pub scale: u32,
    pub configured: bool,
    pub dirty: bool,
    pub announced: bool,
    pub hover: Option<Hit>,
    pub pressed: Option<Hit>,
}

impl Surface {
    pub fn new(window: Window, scale: u32) -> Self {
        Self {
            window,
            size: SIZE,
            scale,
            configured: false,
            dirty: true,
            announced: false,
            hover: None,
            pressed: None,
        }
    }
}

pub struct Snapshot<'a> {
    pub destination: &'a str,
    pub current_file: &'a str,
    pub artwork: view::EntryArtwork,
    pub completed: usize,
    pub total: usize,
    pub bytes: u64,
    pub total_bytes: u64,
    pub stopping: bool,
}

fn close_bounds() -> Box2 {
    Box2::at(6., 6., 20., 20.)
}

fn stop_bounds(size: (u32, u32)) -> Box2 {
    Box2::at(size.0 as f32 - 29., 46., 20., 20.)
}

pub fn hit(size: (u32, u32), point: (f64, f64)) -> Option<Hit> {
    if close_bounds().contains(point) {
        Some(Hit::Close)
    } else if stop_bounds(size).contains(point) {
        Some(Hit::Stop)
    } else if Box2::at(0., 0., size.0 as f32, 27.).contains(point) {
        Some(Hit::Drag)
    } else {
        None
    }
}

fn amount(bytes: u64) -> String {
    if bytes < 1_000 {
        format!("{bytes} Б")
    } else if bytes < 1_000_000 {
        format!("{:.1} КБ", bytes as f64 / 1_000.)
    } else {
        format!("{:.1} МБ", bytes as f64 / 1_000_000.)
    }
}

pub fn render(surface: &Surface, data: Snapshot<'_>, dark: bool, fonts: &Fonts) -> Option<Pixmap> {
    let (w, h) = surface.size;
    let scale = surface.scale;
    let mut p = Painter::new(w, h, scale, fonts)?;
    let pal = ChromePalette::new(dark);
    let shell = Box2::at(0., 0., w as f32, h as f32);
    if dark {
        // Measured only on the December Finder progress surface, not a
        // global Veyra tint and not an assertion about every macOS backdrop.
        p.fill(shell, 13., rgb(0x292624));
    } else {
        p.fill(shell, 13., pal.rail_edge);
        p.fill(shell.inset(1.), 12., pal.surface);
    }
    p.close_light_at(16., 16., dark, surface.hover == Some(Hit::Close));
    view::paint_progress_icon(
        &mut p,
        Box2::at(20., 43., 29., 26.),
        data.artwork,
        scale,
        dark,
    );
    let x = 62.;
    let stop = stop_bounds(surface.size);
    let available = (stop.x - x - 5.).max(1.);
    let header = if data.stopping {
        "Остановка после текущего файла…".to_owned()
    } else if data.total == 1 && !data.current_file.is_empty() {
        let dest = view::clip_text(&p, data.destination, 12., available * 0.37, false);
        let suffix = format!("» в «{dest}»");
        let prefix = "Копирование «";
        let max_name = available - p.measure(prefix, 12., false) - p.measure(&suffix, 12., false);
        let name = view::clip_text(&p, data.current_file, 12., max_name, false);
        format!("{prefix}{name}{suffix}")
    } else {
        format!(
            "Копирование {} объектов в «{}»",
            data.total, data.destination
        )
    };
    let header = view::clip_text(&p, &header, 12., available, false);
    p.text(
        &header,
        x,
        45.,
        12.,
        false,
        if dark { rgb(0xdedede) } else { pal.ink },
    );
    let track = Box2::at(x, 52., available, 6.);
    p.fill(track, 3., rgb(if dark { 0x3a3736 } else { 0xd4d6d9 }));
    let fraction = if data.total_bytes > 0 {
        data.bytes as f64 / data.total_bytes as f64
    } else {
        data.completed as f64 / data.total.max(1) as f64
    }
    .clamp(0., 1.) as f32;
    if fraction > 0. {
        p.fill(
            Box2::at(track.x, track.y, track.w * fraction, track.h),
            3.,
            rgb(if dark { 0x007aff } else { 0x2781e7 }),
        );
    }
    let stop_hover = surface.hover == Some(Hit::Stop) && !data.stopping;
    p.fill(
        Box2::at(stop.x + 3., stop.y + 3., 14., 14.),
        7.,
        rgb(match (dark, stop_hover) {
            (true, true) => 0x9296a0,
            (true, false) => 0x969493,
            (false, true) => 0x9da0a7,
            (false, false) => 0xb5b7bd,
        }),
    );
    p.center("×", stop.x + 10., stop.y + 13., 10., true, rgb(0xffffff));
    let summary = format!(
        "{} из {}",
        amount(data.bytes.min(data.total_bytes)),
        amount(data.total_bytes),
    );
    let summary = view::clip_text(&p, &summary, 11., available, false);
    p.text(
        &summary,
        x,
        77.,
        11.,
        false,
        if dark { rgb(0x9f9d9c) } else { pal.muted },
    );
    Some(p.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_and_stop_are_distinct_and_amount_is_measured() {
        assert_eq!(hit(SIZE, (16., 16.)), Some(Hit::Close));
        assert_eq!(hit(SIZE, (386., 56.)), Some(Hit::Stop));
        assert_eq!(hit(SIZE, (200., 15.)), Some(Hit::Drag));
        assert_eq!(hit(SIZE, (200., 70.)), None);
        assert_eq!(amount(0), "0 Б");
        assert_eq!(amount(1_500_000), "1.5 МБ");
    }
}
