//! The Apple macOS 27 Activity Monitor guide's Energy-table detail is a
//! structural reference (alternating rows, numeric columns and grouped footer),
//! not a pixel reference for this Linux view or its dark appearance. Only real
//! counters are drawn. In particular a single sample is not a history graph.
use crate::{
    history::{Kind, Plot},
    metrics::{Snapshot, Sort},
};
use std::borrow::Cow;
use veyra_ui::{
    Box2, ChromePalette, Fonts, HEADER_HEIGHT, Icon, Ink, Painter, Pixmap, TextWeight,
    WindowLightState, theme_color,
};

const TABLE_TOP: u32 = HEADER_HEIGHT as u32;
const COL_HEAD: u32 = 26;
const ROW: u32 = 22;
const FOOTER: u32 = 77;
const PAD: f32 = 14.;
const NAME_INSET: f32 = 19.;

pub(crate) fn rows_visible(height: u32) -> usize {
    (height.saturating_sub(TABLE_TOP + COL_HEAD + FOOTER) / ROW) as usize
}

struct Grid {
    // Logical column boundaries, excluding a reserved margin for the scroll thumb.
    x: [f32; 5],
}
impl Grid {
    fn new(width: u32) -> Self {
        let end = (width as f32 - PAD).max(0.);
        let pid = (end * 0.14).clamp(66., 105.);
        let memory = (end * 0.24).clamp(103., 174.);
        let cpu = (end * 0.16).clamp(72., 116.);
        Self {
            x: [
                0.,
                (end - pid - memory - cpu).max(0.),
                (end - pid - memory).max(0.),
                (end - pid).max(0.),
                end,
            ],
        }
    }
    fn header(&self, i: usize) -> Box2 {
        Box2::at(
            self.x[i],
            TABLE_TOP as f32,
            self.x[i + 1] - self.x[i],
            COL_HEAD as f32,
        )
    }
}
pub(crate) fn sort_hit(point: (f64, f64), size: (u32, u32)) -> Option<Sort> {
    if !point.0.is_finite() || !point.1.is_finite() || point.1 >= f64::from(size.1) {
        return None;
    }
    let g = Grid::new(size.0);
    [(1, Sort::Cpu), (2, Sort::Memory)]
        .into_iter()
        .find(|(i, _)| g.header(*i).contains(point))
        .map(|(_, s)| s)
}
fn num(n: f64) -> String {
    format!("{n:.1}").replace('.', ",")
}
fn pct(value: Option<f64>) -> Option<String> {
    value
        .filter(|v| v.is_finite() && (0. ..=100.).contains(v))
        .map(|v| format!("{} %", num(v)))
}
fn bytes(n: u64) -> String {
    const K: u64 = 1024;
    if n == 0 {
        "0 Б".into()
    } else if n < K {
        format!("{n} Б")
    } else if n < K * K {
        format!("{} КиБ", n / K)
    } else if n < K * K * K {
        format!("{} МиБ", num(n as f64 / (K * K) as f64))
    } else {
        format!("{} ГиБ", num(n as f64 / (K * K * K) as f64))
    }
}
fn fit<'s>(d: &Painter<'_>, s: &'s str, max: f32, size: f32) -> Cow<'s, str> {
    if d.measure(s, size, false) <= max {
        return Cow::Borrowed(s);
    }
    let budget = max - d.measure("…", size, false);
    if budget <= 0. {
        return Cow::Borrowed("");
    }
    // Process names are bounded by the collector. Keep Unicode scalar boundaries.
    let boundaries: Vec<_> = s.char_indices().map(|(i, _)| i).collect();
    let keep = boundaries.partition_point(|&i| d.measure(&s[..i], size, false) <= budget);
    Cow::Owned(format!("{}…", &s[..boundaries[keep.saturating_sub(1)]]))
}
fn right(d: &mut Painter<'_>, s: &str, x: f32, y: f32, size: f32, ink: Ink) {
    let w = d.measure(s, size, false);
    d.text(s, x - w, y, size, false, ink);
}

/// Each mark is a real observation. A genuine zero is a short tick; missing
/// samples paint nothing at all. Time runs left to right on a fixed 60s axis.
fn spark(d: &mut Painter<'_>, plot: Plot<'_>, kind: Kind, r: Box2, dark: bool) {
    let bw = (r.w / 30. * 0.68).clamp(1.4, 6.);
    let ink = theme_color(dark, 0x278ac3, 0x65b9ed);
    for (x, value) in plot.samples(kind) {
        let h = (r.h * value).max(1.2);
        d.fill(
            Box2::at(r.x + (r.w - bw) * x, r.y + r.h - h, bw, h),
            0.65,
            ink,
        );
    }
}

fn footer(
    d: &mut Painter<'_>,
    size: (u32, u32),
    s: &Snapshot,
    plot: Plot<'_>,
    p: ChromePalette,
    dark: bool,
) {
    let w = size.0 as f32;
    let top = size.1.saturating_sub(FOOTER) as f32;
    d.fill(Box2::at(0., top, w, FOOTER as f32), 0., p.surface);
    d.fill(Box2::at(0., top, w, 1.), 0., p.rule);
    let group = Box2::at(PAD, top + 5., w - 2. * PAD, 58.);
    d.fill(group, 5., p.rule);
    d.fill(group.inset(1.), 4., theme_color(dark, 0xffffff, 0x26272b));
    let cw = group.w / 3.;
    let cpu = pct(s.cpu);
    let mem = s
        .ram_used
        .zip(s.ram_total)
        .filter(|(used, total)| *total > 0 && used <= total);
    let ram = mem.map(|(used, total)| {
        let gib = 1024_f64.powi(3);
        if total >= (1u64 << 30) {
            format!(
                "{} / {} ГиБ",
                num(used as f64 / gib),
                num(total as f64 / gib)
            )
        } else {
            format!("{} / {}", bytes(used), bytes(total))
        }
    });
    let gpu = s.gpu.filter(|v| *v <= 100).map(|v| format!("{v} %"));
    for (idx, (label, value, kind)) in [
        ("Загрузка ЦП", cpu, Kind::Cpu),
        ("ОЗУ: занято / всего", ram, Kind::Ram),
        ("Загрузка GPU", gpu, Kind::Gpu),
    ]
    .into_iter()
    .enumerate()
    {
        let x = group.x + idx as f32 * cw;
        if idx != 0 {
            d.fill(Box2::at(x, group.y + 1., 1., group.h - 2.), 0., p.rule);
        }
        let center = x + cw * 0.5;
        d.center(label, center, group.y + 13., 11., true, p.muted);
        let val = value.as_deref().unwrap_or("Нет данных");
        let size = if d.measure(val, 13., false) > cw - 12. {
            11.
        } else {
            13.
        };
        let val = fit(d, val, cw - 10., size);
        d.center(
            &val,
            center,
            group.y + 28.,
            size,
            false,
            if value.is_some() { p.ink } else { p.muted },
        );
        let panel = Box2::at(x + 8., group.y + 32., cw - 16., 22.);
        spark(d, plot, kind, panel, dark);
    }
    d.center(
        "Последние 60 с  ·  Шкала 0–100 %",
        w * 0.5,
        top + 74.,
        10.,
        false,
        p.muted,
    );
}

pub(crate) fn render(
    size: (u32, u32),
    scale: u32,
    fonts: &Fonts,
    lights: WindowLightState,
    snap: &Snapshot,
    plot: Plot<'_>,
    (offset, sort): (usize, Sort),
) -> Option<Pixmap> {
    // Reject hostile/unconfigured surface sizes before allocating two ARGB planes.
    let (width, height) = (size.0.checked_mul(scale)?, size.1.checked_mul(scale)?);
    if !(1..=4).contains(&scale)
        || size.0 < 320
        || size.1 < 180
        || u64::from(width) * u64::from(height) > 16_777_216
    {
        return None;
    }
    let dark = lights.dark;
    let p = ChromePalette::new(dark);
    let (w, h) = (size.0 as f32, size.1 as f32);
    let mut d = Painter::new(size.0, size.1, scale, fonts)?;
    d.window_chrome(p, 0.);
    d.window_lights(lights);
    d.window_title("Монитор системы", 84., p);
    let state = if snap.limited {
        format!("Считано: {} · неполная выборка", snap.rows.len())
    } else {
        format!("Считано: {}", snap.rows.len())
    };
    let meta = fit(&d, &state, w - 212. - PAD, 11.);
    right(&mut d, &meta, w - PAD, 32., 11., p.muted);

    let g = Grid::new(size.0);
    let top = TABLE_TOP as f32;
    let rows_top = (TABLE_TOP + COL_HEAD) as f32;
    let floor = h - FOOTER as f32;
    let paper = theme_color(dark, 0xffffff, 0x1e1f23);
    let stripe = theme_color(dark, 0xf5f5f6, 0x27282c);
    d.fill(Box2::at(0., top, w, floor - top), 0., paper);
    d.fill(Box2::at(0., rows_top - 1., w, 1.), 0., p.rule);
    for (i, title) in ["Имя процесса", "% ЦП", "Память", "PID"]
        .into_iter()
        .enumerate()
    {
        let active = matches!((sort, i), (Sort::Cpu, 1) | (Sort::Memory, 2));
        let wt = if active {
            TextWeight::SemiBold
        } else {
            TextWeight::Medium
        };
        if i > 0 {
            d.fill(
                Box2::at(g.x[i], top + 5., 1., COL_HEAD as f32 - 11.),
                0.,
                p.rule,
            );
        }
        let reserve = if active { 15. } else { 0. };
        let x = if i == 0 {
            NAME_INSET
        } else {
            g.x[i + 1] - 8. - reserve - d.measure_weight(title, 12., wt)
        };
        d.text_weight(
            title,
            x,
            top + 17.,
            12.,
            wt,
            if active { p.ink } else { p.muted },
        );
        if active {
            d.icon(
                Icon::ChevronDown,
                Box2::at(g.x[i + 1] - 18., top + 8., 10., 10.),
                [p.muted[0], p.muted[1], p.muted[2], 255],
            );
        }
    }
    let count = rows_visible(size.1);
    let start = offset.min(snap.rows.len().saturating_sub(count));
    for (row, proc) in snap.rows.iter().skip(start).take(count).enumerate() {
        let y = rows_top + (row * ROW as usize) as f32;
        if (start + row) % 2 == 1 {
            d.fill(Box2::at(0., y, w, ROW as f32), 0., stripe);
        }
        let baseline = y + 15.5;
        let name = fit(&d, &proc.name, (g.x[1] - NAME_INSET - 8.).max(0.), 12.);
        d.text(&name, NAME_INSET, baseline, 12., false, p.ink);
        let cpu = pct(proc.cpu);
        let cpu = cpu
            .as_deref()
            .and_then(|s| s.strip_suffix(" %"))
            .unwrap_or("—");
        right(&mut d, cpu, g.x[2] - 8., baseline, 12., p.ink);
        right(&mut d, &bytes(proc.rss), g.x[3] - 8., baseline, 12., p.ink);
        right(
            &mut d,
            &proc.pid.to_string(),
            g.x[4] - 8.,
            baseline,
            12.,
            p.ink,
        );
    }
    if snap.rows.is_empty() {
        d.center(
            "Нет доступных процессов",
            w / 2.,
            (rows_top + floor) / 2. + 4.,
            13.,
            false,
            p.muted,
        );
    } else if snap.rows.len() > count && count > 0 {
        let track = floor - rows_top - 6.;
        let lane = (track * count as f32 / snap.rows.len() as f32).clamp(14., track);
        let loc = start as f32 / (snap.rows.len() - count) as f32;
        d.fill(
            Box2::at(w - 7., rows_top + 3. + (track - lane) * loc, 4., lane),
            2.,
            theme_color(dark, 0xb9babe, 0x65666b),
        );
    }
    footer(&mut d, size, snap, plot, p, dark);
    d.finish_window()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::Process;
    #[test]
    fn header_hit_and_draw_share_geometry_in_both_window_sizes() {
        for size in [(430, 300), (700, 448)] {
            let g = Grid::new(size.0);
            for (i, expected) in [None, Some(Sort::Cpu), Some(Sort::Memory), None]
                .into_iter()
                .enumerate()
            {
                let x = f64::from((g.x[i] + g.x[i + 1]) / 2.);
                assert_eq!(sort_hit((x, 60.), size), expected);
                for y in [20., 79., 100., 299.] {
                    assert_eq!(sort_hit((x, y), size), None);
                }
            }
            assert_eq!(sort_hit((f64::NAN, 60.), size), None);
        }
        assert_eq!(rows_visible(448), 13);
        assert_eq!(rows_visible(300), 6);
    }
    #[test]
    fn absent_invalid_and_real_zero_are_distinct() {
        assert_eq!(pct(None), None);
        assert_eq!(pct(Some(f64::NAN)), None);
        assert_eq!(pct(Some(-1.)), None);
        assert_eq!(pct(Some(0.)).as_deref(), Some("0,0 %"));
        assert_eq!(bytes(0), "0 Б");
        assert_eq!(bytes(2 << 20), "2,0 МиБ");
    }
    #[test]
    fn actual_two_scale_render_preserves_alpha_and_does_not_paint_offscreen_names() {
        let fonts = Fonts::load().unwrap();
        for dark in [false, true] {
            for scale in [1, 2] {
                let lights = WindowLightState {
                    dark,
                    active: true,
                    hover: None,
                    maximized: false,
                };
                let size = (430, 300);
                let mut s = Snapshot {
                    rows: (0..10)
                        .map(|i| Process {
                            pid: 100 + i,
                            name: format!("Программа {i}"),
                            cpu: Some(f64::from(i)),
                            rss: 16 << 20,
                        })
                        .collect(),
                    ..Default::default()
                };
                let history = crate::history::History::default();
                let plot = history.view(None);
                let first = render(size, scale, &fonts, lights, &s, plot, (0, Sort::Cpu)).unwrap();
                assert_eq!(
                    (first.width(), first.height()),
                    (size.0 * scale, size.1 * scale)
                );
                assert_eq!(first.pixel(0, 0).unwrap().alpha(), 0);
                s.rows[9].name = "имя вне окна теста".into();
                assert_eq!(
                    first.data(),
                    render(size, scale, &fonts, lights, &s, plot, (0, Sort::Cpu))
                        .unwrap()
                        .data()
                );
                let end = render(
                    size,
                    scale,
                    &fonts,
                    lights,
                    &s,
                    plot,
                    (usize::MAX, Sort::Memory),
                )
                .unwrap();
                assert_ne!(first.data(), end.data());
            }
        }
    }
}

#[cfg(test)]
mod plot_tests {
    use super::*;
    use crate::history::History;
    use std::time::Duration;
    #[test]
    fn real_zeros_stay_drawable_and_missing_columns_have_no_ink_at_either_scale() {
        let fonts = Fonts::load().unwrap();
        for dark in [false, true] {
            for scale in [1, 2] {
                let mut history = History::default();
                let t = |s| Duration::from_secs(s);
                for (sec, value) in [(0, Some(0)), (2, None), (4, Some(90))] {
                    history.record(&Snapshot {
                        observed: Some(t(sec)),
                        gpu: value,
                        gpu_source: value.map(|_| (0, 12, 4)),
                        ..Default::default()
                    });
                }
                let mut d = Painter::new(240, 40, scale, &fonts).unwrap();
                spark(
                    &mut d,
                    history.view(Some(t(60))),
                    Kind::Gpu,
                    Box2::at(10., 5., 210., 24.),
                    dark,
                );
                let q = d.finish();
                let alpha = |x: usize| {
                    (0..q.height() as usize)
                        .any(|y| q.data()[(y * q.width() as usize + x) * 4 + 3] > 0)
                };
                let s = scale as usize;
                assert!(alpha(11 * s), "real zero should be visible");
                assert!(
                    !alpha(17 * s),
                    "the missing sample is not a connecting line or zero"
                );
                assert!(alpha(25 * s));
                assert!(!alpha(110 * s));
            }
        }
    }
}
