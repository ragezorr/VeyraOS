//! Bounded native Downloads stack grid. Apple documents fan/grid/list views;
//! this implementation is the grid variant, reusing Veyra's Dock glass shell.
use crate::{ControlGlassTile, Fonts, Layer, Layout, Rect, dock_menu::stack_background};
use veyra_ui::{
    Box2, TextWeight,
    file_art::{FileArt, paint_file_art},
    rgb,
};

pub const MAX_DOWNLOAD_TILES: usize = 12;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadTile {
    pub label: String,
    pub art: FileArt,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadsStatus {
    Loading,
    Ready,
    Missing,
    Unavailable,
    Opening,
    OpenFailed,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadsView {
    pub anchor: Rect,
    pub tiles: Vec<DownloadTile>,
    pub status: DownloadsStatus,
    pub truncated: bool,
    pub hovered: Option<usize>,
}
const INSET: i32 = 8;
const HEADER: i32 = 37;
const FOOTER: i32 = 38;
const TILE: i32 = 84;
const CELL_W: i32 = 82;
struct Grid {
    body: Rect,
    cols: usize,
    count: usize,
    tail: f32,
    cell_w: i32,
}
impl Grid {
    fn new(l: &Layout, v: &DownloadsView) -> Option<Self> {
        let w = l.bar().width as i32;
        // The anchor comes from the actual presented icon, including size/hover settings.
        // Do not reconstruct a default Dock tray in the renderer-only layout.
        let lip = v.anchor.y - 4;
        let avail = lip - 13 - l.bar().height as i32 - 8;
        if w < 140 || avail < HEADER + FOOTER + 32 {
            return None;
        }
        let cols = ((w - 2 * INSET - 20) / CELL_W).clamp(1, 4) as usize;
        let max_rows = ((avail - HEADER - FOOTER) / TILE).max(0) as usize;
        let count = v.tiles.len().min(MAX_DOWNLOAD_TILES).min(cols * max_rows);
        let rows = count.div_ceil(cols);
        let width = (cols as i32 * CELL_W + 20).min(w - 2 * INSET).max(128);
        let height = HEADER + FOOTER + if rows == 0 { 32 } else { rows as i32 * TILE };
        let center = v.anchor.x as f32 + v.anchor.width as f32 * 0.5;
        let x = (center - width as f32 * 0.5).round() as i32;
        let x = x.clamp(INSET, w - INSET - width);
        let y = lip - 13 - height;
        let tail = center.clamp(x as f32 + 20., (x + width) as f32 - 20.);
        Some(Self {
            body: Rect {
                x,
                y,
                width: width as u32,
                height: height as u32,
            },
            cols,
            count,
            tail,
            cell_w: (width - 20) / cols as i32,
        })
    }
    fn cell(&self, index: usize) -> Option<Rect> {
        if index < self.count {
            Some(Rect {
                x: self.body.x + 10 + (index % self.cols) as i32 * self.cell_w,
                y: self.body.y + HEADER + (index / self.cols) as i32 * TILE,
                width: self.cell_w as u32,
                height: TILE as u32,
            })
        } else {
            None
        }
    }
    fn footer(&self) -> Rect {
        Rect {
            x: self.body.x + 8,
            y: self.body.y + self.body.height as i32 - FOOTER,
            width: self.body.width - 16,
            height: FOOTER as u32 - 4,
        }
    }
}
pub fn downloads_bounds(l: &Layout, v: &DownloadsView) -> Option<Rect> {
    Some(Grid::new(l, v)?.body)
}
pub fn downloads_tail_x(l: &Layout, v: &DownloadsView) -> Option<f32> {
    Some(Grid::new(l, v)?.tail)
}
pub fn downloads_patch(l: &Layout, v: &DownloadsView) -> Option<ControlGlassTile> {
    let g = Grid::new(l, v)?;
    Some(ControlGlassTile {
        x: g.body.x as f32,
        y: g.body.y as f32,
        width: g.body.width as f32,
        height: g.body.height as f32,
        radius: 14.,
    })
}
/// Index MAX_DOWNLOAD_TILES always identifies the Open in Files footer.
pub fn downloads_cell(l: &Layout, v: &DownloadsView, index: usize) -> Option<Rect> {
    let g = Grid::new(l, v)?;
    if index == MAX_DOWNLOAD_TILES {
        Some(g.footer())
    } else {
        g.cell(index)
    }
}
pub fn downloads_hit(l: &Layout, v: &DownloadsView, x: f64, y: f64) -> Option<usize> {
    let g = Grid::new(l, v)?;
    if g.footer().contains(x, y) {
        return Some(MAX_DOWNLOAD_TILES);
    }
    (0..g.count).find(|i| g.cell(*i).is_some_and(|r| r.contains(x, y)))
}
pub fn downloads_step(l: &Layout, v: &DownloadsView, dx: i32, dy: i32) -> Option<usize> {
    let g = Grid::new(l, v)?;
    if g.count == 0 {
        return Some(MAX_DOWNLOAD_TILES);
    }
    let n = v.hovered.unwrap_or(MAX_DOWNLOAD_TILES);
    if n == MAX_DOWNLOAD_TILES {
        return Some(if dy < 0 { g.count - 1 } else { 0 });
    }
    let next = n as i32 + dx + dy * g.cols as i32;
    if next < 0 {
        Some(MAX_DOWNLOAD_TILES)
    } else if next as usize >= g.count {
        Some(MAX_DOWNLOAD_TILES)
    } else {
        Some(next as usize)
    }
}
fn fit(text: &str, width: f32, size: f32, fonts: &Fonts) -> String {
    if fonts.text_width(text, size, TextWeight::Regular) <= width {
        return text.to_owned();
    }
    let mut s = String::new();
    for ch in text.chars() {
        let next = format!("{s}{ch}…");
        if fonts.text_width(&next, size, TextWeight::Regular) > width {
            break;
        }
        s.push(ch)
    }
    s.push('…');
    s
}
pub fn render_downloads(
    l: &Layout,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    v: &DownloadsView,
    live: bool,
) -> Option<Layer> {
    let g = Grid::new(l, v)?;
    let b = g.body;
    let (mut p, pad) = stack_background(b, g.tail, scale, dark, fonts, live)?;
    let ink = rgb(if dark { 0xf4f4f6 } else { 0x23252b });
    let muted = rgb(if dark { 0xe0e3ed } else { 0x565b66 });
    let accent = rgb(0x0876f8);
    let local = |r: Rect| {
        Box2::at(
            r.x as f32 - b.x as f32 + pad,
            r.y as f32 - b.y as f32 + pad,
            r.width as f32,
            r.height as f32,
        )
    };
    let title = match (g.count, v.status) {
        (n, DownloadsStatus::Opening) if n > 0 => "Открытие…",
        (n, DownloadsStatus::OpenFailed) if n > 0 => "Не удалось открыть",
        _ => "Загрузки",
    };
    let title = fit(title, b.width as f32 - 16., 16., fonts);
    p.center(
        &title,
        b.width as f32 * 0.5 + pad,
        pad + 25.,
        16.,
        true,
        ink,
    );
    if g.count == 0 {
        let msg = match v.status {
            DownloadsStatus::Loading => "Загрузка…",
            DownloadsStatus::Missing => "Папка не найдена",
            DownloadsStatus::Unavailable => "Папка недоступна",
            DownloadsStatus::Opening => "Открытие…",
            DownloadsStatus::OpenFailed => "Не удалось открыть",
            DownloadsStatus::Ready => "Нет файлов",
        };
        p.center(
            msg,
            b.width as f32 * 0.5 + pad,
            pad + HEADER as f32 + 18.,
            12.,
            false,
            muted,
        );
    }
    for (i, tile) in v.tiles.iter().take(g.count).enumerate() {
        let r = local(g.cell(i)?);
        let selected = v.hovered == Some(i);
        if selected {
            p.fill(r.inset(2.), 8., accent)
        }
        let art = Box2::at(r.x + (r.w - 48.) * 0.5, r.y + 4., 48., 48.);
        if !paint_file_art(p.pixmap_mut(), art, scale, dark, tile.art) {
            match tile.art {
                FileArt::Folder(_) => {
                    p.fill(
                        Box2::at(art.x + 3., art.y + 10., 22., 11.),
                        3.,
                        rgb(0x408bc2),
                    );
                    p.fill(
                        Box2::at(art.x + 3., art.y + 17., 42., 29.),
                        5.,
                        rgb(0x70c6ec),
                    );
                }
                _ => {
                    p.fill(art.inset(7.), 5., rgb(0xe9edf3));
                    for k in 0..3 {
                        p.fill(
                            Box2::at(art.x + 13., art.y + 17. + k as f32 * 6., 22., 2.),
                            1.,
                            rgb(0x939dab),
                        );
                    }
                }
            }
        }
        let label = fit(&tile.label, r.w - 8., 11., fonts);
        p.center(
            &label,
            r.x + r.w * 0.5,
            r.y + 66.,
            11.,
            false,
            if selected { rgb(0xffffff) } else { ink },
        );
    }
    let r = local(g.footer());
    let selected = v.hovered == Some(MAX_DOWNLOAD_TILES);
    if selected {
        p.fill(r, 7., accent)
    } else {
        p.fill(Box2::at(r.x + 6., r.y, r.w - 12., 1.), 0., muted)
    }
    let more = v.truncated || g.count < v.tiles.len();
    let label = if more {
        "Открыть все в Файлах →"
    } else {
        "Открыть в Файлах →"
    };
    let label = fit(label, r.w - 10., 13., fonts);
    p.center(
        &label,
        r.x + r.w * 0.5,
        r.y + 21.,
        13.,
        false,
        if selected { rgb(0xffffff) } else { ink },
    );
    Some(Layer {
        pixmap: p.finish(),
        x: b.x - pad as i32,
        y: b.y - pad as i32,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grid_is_bounded_and_reachable_at_real_scales() {
        let f = Fonts::load().unwrap();
        for width in [390, 1000] {
            let l = Layout::new(width, 670);
            let v = DownloadsView {
                anchor: Rect {
                    x: width as i32 - 60,
                    y: 600,
                    width: 42,
                    height: 42,
                },
                tiles: (0..20)
                    .map(|n| DownloadTile {
                        label: format!("Файл {n} очень длинный.txt"),
                        art: FileArt::Text,
                    })
                    .collect(),
                status: DownloadsStatus::Ready,
                truncated: true,
                hovered: Some(0),
            };
            let b = downloads_bounds(&l, &v).unwrap();
            assert!(b.x >= 0 && b.x + b.width as i32 <= width as i32);
            for i in 0..=MAX_DOWNLOAD_TILES {
                if let Some(r) = downloads_cell(&l, &v, i) {
                    assert_eq!(
                        downloads_hit(
                            &l,
                            &v,
                            (r.x + r.width as i32 / 2) as f64,
                            (r.y + r.height as i32 / 2) as f64
                        ),
                        Some(i)
                    )
                }
            }
            for scale in [1, 2] {
                for dark in [false, true] {
                    let layer = render_downloads(&l, scale, dark, &f, &v, false).unwrap();
                    assert_eq!(layer.pixmap.width() % scale, 0);
                    assert!(layer.pixmap.data().iter().any(|x| *x > 0));
                }
            }
        }
    }
}
