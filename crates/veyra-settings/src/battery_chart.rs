//! Actual recorded battery history. The native chart uses measured macOS 27
//! card/segment/chart geometry, never imports Apple's energy or usage data.
//! A missing interval is blank, including when sources are unavailable.
use crate::{
    battery_history::{BatteryHistory, HistoryPeriod, HistorySeries, HistorySource, HistoryStatus},
    hardware_data::BatteryState,
    view::{self, Hit},
};
use veyra_ui::{Box2, ChromePalette, Painter, TextWeight, theme_color};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Bin {
    sum: i128,
    count: u32,
    charging: bool,
}
impl Bin {
    fn mean(self) -> f32 {
        self.sum as f32 / self.count as f32 / 1000.
    }
}

fn series(history: &BatteryHistory, period: HistoryPeriod) -> (&HistorySeries, &HistorySeries) {
    match period {
        HistoryPeriod::Day => (&history.charge_24h, &history.rate_24h),
        HistoryPeriod::TenDays => (&history.charge_10d, &history.rate_10d),
    }
}
fn bins(period: HistoryPeriod) -> usize {
    match period {
        HistoryPeriod::Day => 96,
        HistoryPeriod::TenDays => 10,
    }
}

/// Nonempty bins average actual samples. A valid zero is represented by a
/// Some(Bin), not mistaken for an absent measurement. No interpolation.
fn aggregate(s: &HistorySeries, count: usize, charge: bool) -> Vec<Option<Bin>> {
    let mut result = vec![None; count];
    if s.status != HistoryStatus::Present || s.end <= s.start || count == 0 {
        return result;
    }
    for point in &s.points {
        if point.timestamp < s.start || point.timestamp > s.end {
            continue;
        }
        if charge && !(0..=100_000).contains(&point.value_milli) {
            continue;
        }
        let index = (((u128::from(point.timestamp - s.start) * count as u128)
            / u128::from(s.end - s.start)) as usize)
            .min(count - 1);
        let item = result[index].get_or_insert(Bin {
            sum: 0,
            count: 0,
            charging: false,
        });
        item.sum += i128::from(point.value_milli);
        item.count = item.count.saturating_add(1);
        item.charging |= point.state == BatteryState::Charging;
    }
    result
}
fn source_label(s: &HistorySeries) -> &'static str {
    match s.source {
        HistorySource::UPower => "Данные UPower",
        HistorySource::Veyra => "Данные, собранные Veyra",
        HistorySource::Fixture => "Тестовые данные",
        HistorySource::Unavailable => "Источник истории недоступен",
    }
}
fn status_label(s: &HistorySeries) -> &'static str {
    match s.status {
        HistoryStatus::Absent => "Аккумулятор не обнаружен",
        HistoryStatus::Empty => "Нет записей за выбранный период",
        HistoryStatus::Unavailable => "История аккумулятора недоступна",
        HistoryStatus::Present => "Нет записей за выбранный период",
    }
}
pub(crate) fn height(history: &BatteryHistory, period: HistoryPeriod) -> f32 {
    let (_, rate) = series(history, period);
    if rate.status == HistoryStatus::Present && !rate.points.is_empty() {
        398.
    } else {
        244.
    }
}
pub(crate) fn segment_bounds(b: Box2) -> [Box2; 2] {
    let w = (b.w - 20.).max(2.);
    [
        Box2::at(b.x + 10., b.y + 9., w / 2., 24.),
        Box2::at(b.x + 10. + w / 2., b.y + 9., w / 2., 24.),
    ]
}

fn local_tick(timestamp: u64, period: HistoryPeriod) -> String {
    let Ok(t) = libc::time_t::try_from(timestamp) else {
        return "—".into();
    };
    let mut result = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: both pointers live for the call; only initialize on success.
    let result = unsafe {
        if libc::localtime_r(&t, result.as_mut_ptr()).is_null() {
            return "—".into();
        }
        result.assume_init()
    };
    match period {
        HistoryPeriod::Day => format!("{:02}:{:02}", result.tm_hour, result.tm_min),
        HistoryPeriod::TenDays => format!("{:02}.{:02}", result.tm_mday, result.tm_mon + 1),
    }
}

#[allow(clippy::too_many_arguments)]
fn chart(
    p: &mut Painter<'_>,
    card: Box2,
    top: f32,
    s: &HistorySeries,
    period: HistoryPeriod,
    charge: bool,
    loading: bool,
    dark: bool,
    palette: ChromePalette,
) {
    let chart = Box2::at(card.x + 10., top, (card.w - 52.).max(45.), 91.);
    let data = aggregate(s, bins(period), charge);
    let has_values = data.iter().any(Option::is_some);
    let grid = theme_color(dark, 0xe4e5e8, 0x505158);
    let bar = theme_color(dark, 0x31b754, 0x38bf62);
    let rate_bar = theme_color(dark, 0x3688e9, 0x6ab2ff);
    let min = if charge {
        0.
    } else {
        data.iter()
            .flatten()
            .map(|v| v.mean())
            .fold(0_f32, f32::min)
    };
    let mut max = if charge {
        100.
    } else {
        data.iter()
            .flatten()
            .map(|v| v.mean())
            .fold(0_f32, f32::max)
    };
    if max <= min {
        max = min + 1.;
    }
    let project = |v: f32| chart.y + chart.h * (1. - ((v - min) / (max - min)).clamp(0., 1.));
    let axis_x = chart.x + chart.w + 6.;
    for (i, value) in [max, (max + min) / 2., min].into_iter().enumerate() {
        let y = chart.y + chart.h * i as f32 / 2.;
        p.fill(Box2::at(chart.x, y, chart.w, 1.), 0., grid);
        let label = if charge {
            format!("{value:.0}%")
        } else {
            format!("{value:.1}")
        };
        p.text(&label, axis_x, y + 3., 10., false, palette.muted);
    }
    // Actual sampled values only; no interpolated continuous line, no
    // carry-forward into gaps. The zero-height marker records a real 0.
    let step = chart.w / data.len().max(1) as f32;
    for (i, item) in data.into_iter().enumerate() {
        let Some(item) = item else { continue };
        let x = chart.x + i as f32 * step + step * 0.12;
        let width = (step * 0.76).max(1.);
        let baseline = project(0.);
        let value = project(item.mean());
        let y = baseline.min(value);
        p.fill(
            Box2::at(
                x,
                y.min(chart.y + chart.h - 1.),
                width,
                (baseline - value).abs().max(1.),
            ),
            width.min(3.) / 2.,
            if charge { bar } else { rate_bar },
        );
        if charge && item.charging {
            p.fill(Box2::at(x, chart.y + chart.h + 7., width, 2.), 1., bar);
        }
    }
    if !has_values {
        let msg = if loading {
            "Получение записей…"
        } else {
            status_label(s)
        };
        let fitted = view::fitted_text(p, msg, 12., TextWeight::Regular, chart.w - 10.);
        p.center(
            &fitted,
            chart.x + chart.w / 2.,
            chart.y + chart.h / 2. + 5.,
            12.,
            false,
            palette.muted,
        );
    }
    if s.end > s.start {
        let ticks = if chart.w < 360. { 5 } else { 8 };
        for i in 0..ticks {
            let fraction = i as f32 / (ticks - 1) as f32;
            let ts = s.start + ((s.end - s.start) as f64 * f64::from(fraction)) as u64;
            let label = local_tick(ts, period);
            let width = p.measure(&label, 10., false);
            let center = (chart.x + chart.w * fraction)
                .clamp(chart.x + width / 2., chart.x + chart.w - width / 2.);
            p.center(
                &label,
                center,
                chart.y + chart.h + 24.,
                10.,
                false,
                palette.muted,
            );
        }
    }
}

pub(crate) fn draw(
    p: &mut Painter<'_>,
    b: Box2,
    history: &BatteryHistory,
    period: HistoryPeriod,
    loading: bool,
    dark: bool,
) {
    let palette = ChromePalette::new(dark);
    p.fill(b, 9., palette.rule);
    p.fill(b.inset(1.), 8., palette.card);
    let segments = segment_bounds(b);
    p.fill(
        Box2::at(
            segments[0].x,
            segments[0].y,
            segments[0].w + segments[1].w,
            24.,
        ),
        6.,
        theme_color(dark, 0xe4e4e8, 0x38393d),
    );
    for (kind, label, g) in [
        (HistoryPeriod::Day, "Последние 24 часа", segments[0]),
        (HistoryPeriod::TenDays, "Последние 10 дней", segments[1]),
    ] {
        if kind == period {
            p.fill(g.inset(1.), 5., theme_color(dark, 0xffffff, 0x57595e));
        }
        p.center(
            label,
            g.x + g.w / 2.,
            g.y + 16.,
            11.5,
            kind == period,
            palette.ink,
        );
    }
    let (charge, rate) = series(history, period);
    p.text_weight(
        "История аккумулятора",
        b.x + 12.,
        b.y + 49.,
        13.,
        TextWeight::SemiBold,
        palette.ink,
    );
    p.text(
        if loading {
            "Получение записей…"
        } else {
            source_label(charge)
        },
        b.x + 12.,
        b.y + 66.,
        11.,
        false,
        palette.muted,
    );
    p.fill(
        Box2::at(b.x + 10., b.y + 78., (b.w - 20.).max(0.), 1.),
        0.,
        palette.rule,
    );
    p.text_weight(
        "Средний заряд, %",
        b.x + 10.,
        b.y + 95.,
        12.,
        TextWeight::SemiBold,
        palette.ink,
    );
    chart(
        p,
        b,
        b.y + 111.,
        charge,
        period,
        true,
        loading,
        dark,
        palette,
    );
    // The label explains the period aggregation, not claimed Apple energy usage.
    let detail = match period {
        HistoryPeriod::Day => "15-минутные интервалы · пропуски не заполнены",
        HistoryPeriod::TenDays => "24-часовые интервалы · пропуски не заполнены",
    };
    let detail = view::fitted_text(p, detail, 10., TextWeight::Regular, b.w - 20.);
    p.text(&detail, b.x + 10., b.y + 238., 10., false, palette.muted);
    if rate.status == HistoryStatus::Present && !rate.points.is_empty() {
        p.fill(
            Box2::at(b.x + 10., b.y + 250., (b.w - 20.).max(0.), 1.),
            0.,
            palette.rule,
        );
        let label = if rate.source != charge.source {
            format!("Мощность, Вт · {}", source_label(rate))
        } else {
            "Мощность, Вт".into()
        };
        let label = view::fitted_text(p, &label, 12., TextWeight::SemiBold, b.w - 20.);
        p.text_weight(
            &label,
            b.x + 10.,
            b.y + 267.,
            12.,
            TextWeight::SemiBold,
            palette.ink,
        );
        chart(
            p,
            b,
            b.y + 274.,
            rate,
            period,
            false,
            loading,
            dark,
            palette,
        );
    }
}

pub(crate) fn actions(b: Box2) -> [(Hit, Box2); 2] {
    let seg = segment_bounds(b);
    [
        (Hit::BatteryPeriod(HistoryPeriod::Day), seg[0]),
        (Hit::BatteryPeriod(HistoryPeriod::TenDays), seg[1]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::battery_history::HistoryPoint;
    #[test]
    fn gap_pixels_remain_unfilled_at_both_native_scales() {
        let history = HistorySeries {
            status: HistoryStatus::Present,
            source: HistorySource::Fixture,
            start: 100,
            end: 200,
            points: vec![HistoryPoint {
                timestamp: 125,
                value_milli: 50_000,
                state: BatteryState::Charging,
            }],
        };
        let fonts = veyra_ui::Fonts::load().unwrap();
        for dark in [false, true] {
            let palette = ChromePalette::new(dark);
            for scale in [1, 2] {
                let mut p = Painter::new(492, 244, scale, &fonts).unwrap();
                let card = Box2::at(0., 0., 492., 244.);
                p.fill(card, 0., palette.card);
                chart(
                    &mut p,
                    card,
                    111.,
                    &history,
                    HistoryPeriod::TenDays,
                    true,
                    false,
                    dark,
                    palette,
                );
                let image = p.finish();
                let pixel = |x: u32, y: u32| {
                    let c = image.pixel(x * scale, y * scale).unwrap();
                    [c.red(), c.green(), c.blue()]
                };
                assert_eq!(pixel(120, 190), theme_color(dark, 0x31b754, 0x38bf62));
                assert_eq!(pixel(164, 190), palette.card);
            }
        }
    }

    #[test]
    fn actual_zero_and_gaps_are_distinct_and_only_real_samples_average() {
        let s = HistorySeries {
            status: HistoryStatus::Present,
            source: HistorySource::Veyra,
            start: 100,
            end: 200,
            points: vec![
                HistoryPoint {
                    timestamp: 102,
                    value_milli: 0,
                    state: BatteryState::Discharging,
                },
                HistoryPoint {
                    timestamp: 121,
                    value_milli: 20_000,
                    state: BatteryState::Charging,
                },
                HistoryPoint {
                    timestamp: 125,
                    value_milli: 40_000,
                    state: BatteryState::Charging,
                },
                HistoryPoint {
                    timestamp: 200,
                    value_milli: 90_000,
                    state: BatteryState::Discharging,
                },
                HistoryPoint {
                    timestamp: 201,
                    value_milli: 95_000,
                    state: BatteryState::Discharging,
                },
            ],
        };
        let b = aggregate(&s, 10, true);
        assert_eq!(b[0].unwrap().mean(), 0.);
        assert!(b[1].is_none());
        assert_eq!(b[2].unwrap().mean(), 30.);
        assert!(b[2].unwrap().charging);
        assert!(b[3..9].iter().all(Option::is_none));
        assert_eq!(b[9].unwrap().mean(), 90.);
    }
}
