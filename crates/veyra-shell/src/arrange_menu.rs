//! Compact green-button arrangement popover. Geometry is shared by paint and hit testing.
use crate::{Layer, Rect};
use tiny_skia::{
    FillRule, GradientStop, LinearGradient, Paint, PathBuilder, Point, SpreadMode, Stroke,
    Transform,
};
use veyra_ui::{Box2, Fonts, Painter, TextWeight, rgb};

const W: u32 = 144;
const H: u32 = 155;
const PAD: i32 = 16;
const R: f32 = 13.;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArrangeCell {
    Left,
    Right,
    Fill,
    Restore,
}

impl ArrangeCell {
    pub const fn index(self) -> usize {
        match self {
            Self::Left => 0,
            Self::Right => 1,
            Self::Fill => 2,
            Self::Restore => 3,
        }
    }
}

const CELLS: [ArrangeCell; 4] = [
    ArrangeCell::Left,
    ArrangeCell::Right,
    ArrangeCell::Fill,
    ArrangeCell::Restore,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ArrangeMenu {
    pub body: Rect,
    pub green: (i32, i32),
    pub enabled: [bool; 4],
    pub hover: Option<ArrangeCell>,
    above: bool,
}

impl ArrangeMenu {
    pub fn new(
        green: (i32, i32),
        extent: (i32, i32),
        top: i32,
        enabled: [bool; 4],
    ) -> Option<Self> {
        let (gx, gy) = green;
        let below = gy + 20;
        let above = below + H as i32 + 3 > extent.1;
        let y = if above { gy - 20 - H as i32 } else { below };
        // Flip above a low window instead of covering its actual button.
        if extent.0 < W as i32 + 8
            || y < top + 2
            || (!above && y - 10 < top)
            || gx < 12
            || gx >= extent.0 - 12
        {
            return None;
        }
        let x = (gx - 27).clamp(4, extent.0 - W as i32 - 4);
        // Preserve a valid rounded path and a nib directed at the actual button.
        if gx - x < 15 || gx - x > W as i32 - 15 {
            return None;
        }
        Some(Self {
            body: Rect {
                x,
                y,
                width: W,
                height: H,
            },
            green,
            enabled,
            hover: None,
            above,
        })
    }

    pub fn on_green(self, x: f64, y: f64) -> bool {
        (x - f64::from(self.green.0)).hypot(y - f64::from(self.green.1)) <= 8.
    }

    pub fn bridge(self, x: f64, y: f64) -> bool {
        let (gx, gy) = self.green;
        let y0 = f64::from(gy + if self.above { -4 } else { 4 });
        let y1 = f64::from(self.body.y + if self.above { H as i32 } else { 0 });
        let t = (y - y0) / (y1 - y0);
        if !(0. ..1.).contains(&t) {
            return false;
        }
        let left = f64::from(gx - 7) * (1. - t) + f64::from(self.body.x) * t;
        let right =
            f64::from(gx + 7) * (1. - t) + f64::from(self.body.x + self.body.width as i32) * t;
        (left..right).contains(&x)
    }

    pub fn covers(self, x: f64, y: f64) -> bool {
        self.body.contains(x, y) || self.bridge(x, y)
    }

    pub fn cell(self, x: f64, y: f64) -> Option<ArrangeCell> {
        CELLS
            .into_iter()
            .find(|cell| self.enabled[cell.index()] && self.bounds(*cell).contains(x, y))
    }

    fn bounds(self, cell: ArrangeCell) -> Rect {
        let i = cell.index();
        Rect {
            x: self.body.x + 17 + (i % 2) as i32 * 59,
            y: self.body.y + 33 + (i / 2) as i32 * 79,
            width: 50,
            height: 36,
        }
    }
}

pub fn paint_arrange_menu(
    menu: ArrangeMenu,
    scale: u32,
    dark: bool,
    fonts: &Fonts,
    glass: bool,
) -> Option<Layer> {
    let mut p = Painter::new(W + 2 * PAD as u32, H + 2 * PAD as u32, scale, fonts)?;
    let outer_x = menu.body.x - PAD;
    let outer_y = menu.body.y - PAD;
    let inset = PAD as f32;
    let w = W as f32;
    let h = H as f32;
    let needle = (menu.green.0 - menu.body.x) as f32 + inset;
    let mut b = PathBuilder::new();
    b.move_to(inset + R, inset);
    if !menu.above {
        b.line_to(needle - 12., inset);
        b.cubic_to(
            needle - 7.,
            inset,
            needle - 5.,
            inset - 10.,
            needle,
            inset - 10.,
        );
        b.cubic_to(
            needle + 5.,
            inset - 10.,
            needle + 7.,
            inset,
            needle + 12.,
            inset,
        );
    }
    b.line_to(inset + w - R, inset);
    b.quad_to(inset + w, inset, inset + w, inset + R);
    b.line_to(inset + w, inset + h - R);
    b.quad_to(inset + w, inset + h, inset + w - R, inset + h);
    if menu.above {
        let bottom = inset + h;
        b.line_to(needle + 12., bottom);
        b.cubic_to(
            needle + 7.,
            bottom,
            needle + 5.,
            bottom + 10.,
            needle,
            bottom + 10.,
        );
        b.cubic_to(
            needle - 5.,
            bottom + 10.,
            needle - 7.,
            bottom,
            needle - 12.,
            bottom,
        );
    }
    b.line_to(inset + R, inset + h);
    b.quad_to(inset, inset + h, inset, inset + h - R);
    b.line_to(inset, inset + R);
    b.quad_to(inset, inset, inset + R, inset);
    b.close();
    let path = b.finish()?;
    let tx = Transform::from_scale(scale as f32, scale as f32);
    // One soft premultiplied shadow, rather than overlapping translucent bands.
    let im = p.pixmap_mut();
    let stride = im.width() as usize;
    for (i, rgba) in im.data_mut().chunks_exact_mut(4).enumerate() {
        let x = (i % stride) as f32 / scale as f32 - inset;
        let y = (i / stride) as f32 / scale as f32 - inset;
        let dx = (x - w / 2.).abs() - (w / 2. - R);
        let distance = |shift: f32| {
            let dy = (y - shift - h / 2.).abs() - (h / 2. - R);
            dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - R
        };
        let edge = distance(0.);
        rgba[3] = if dark {
            let mask = (edge / 3.).clamp(0., 1.);
            ((-0.028 * distance(2.).max(0.).powi(2)).exp() * mask * mask * 82.) as u8
        } else if edge >= 0. {
            // Start at the edge and only fade outward. A delayed, offset
            // shadow creates an apparent bright shelf between rim and shadow.
            ((-0.043 * edge.powi(2)).exp() * 25.) as u8
        } else {
            0
        };
    }
    let (hi, lo, edge, label, ink, rule, selected) = if dark {
        (
            0x3d3e40, 0x303134, 0x75767a, 0xbababe, 0xe7e7e9, 0x616164, 0x3478ef,
        )
    } else {
        (
            0xf4fafb, 0xfbfbfc, 0x9ea5a9, 0x747a7d, 0x242629, 0xd2d5d7, 0x3073ed,
        )
    };
    let mut paint = Paint::default();
    let (alpha_hi, alpha_lo) = if glass {
        if dark { (211, 220) } else { (221, 230) }
    } else {
        (248, 250)
    };
    paint.shader = LinearGradient::new(
        Point::from_xy(0., inset),
        Point::from_xy(0., inset + h),
        vec![
            GradientStop::new(0., crate::rgba(hi, alpha_hi)),
            GradientStop::new(1., crate::rgba(lo, alpha_lo)),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )?;
    p.pixmap_mut()
        .fill_path(&path, &paint, FillRule::Winding, tx, None);
    paint.set_color(crate::rgba(edge, if dark { 230 } else { 134 }));
    p.pixmap_mut().stroke_path(
        &path,
        &paint,
        &Stroke {
            width: 0.7,
            ..Stroke::default()
        },
        tx,
        None,
    );
    let (x, y) = (inset, inset);
    p.fill(Box2::at(x + 16., y + 78.5, w - 32., 0.8), 0., rgb(rule));
    if dark {
        p.text("Размер и позиция", x + 16., y + 23.5, 11., true, rgb(label));
        p.text(
            "Заполнить и вернуть",
            x + 16.,
            y + 102.5,
            10.5,
            true,
            rgb(label),
        );
    } else {
        // Align both section labels to a single baseline grid and weight.
        for (title, baseline) in [("Размер и позиция", 23.), ("Заполнить и вернуть", 102.)]
        {
            p.text_over(
                title,
                (x + 16., y + baseline),
                11.,
                TextWeight::Regular,
                rgb(label),
            );
        }
    }
    for cell in CELLS {
        if cell == ArrangeCell::Restore && !menu.enabled[cell.index()] {
            continue;
        }
        let r = menu.bounds(cell);
        let x = (r.x - outer_x) as f32;
        let y = (r.y - outer_y) as f32;
        let hover = menu.hover == Some(cell);
        if hover {
            p.fill(Box2::at(x, y, 50., 36.), 7., rgb(selected));
        }
        let color = rgb(if hover {
            0xffffff
        } else if menu.enabled[cell.index()] {
            ink
        } else {
            label
        });
        let border = Box2::at(x + 13., y + 8.5, 24., 19.);
        p.fill(border, 2.6, color);
        // Match the backdrop of the icon's hole to the containing card.
        let field = rgb(if hover {
            selected
        } else {
            if dark {
                if y < 90. { 0x393a3c } else { 0x333437 }
            } else if y < 90. {
                0xf8fbfc
            } else {
                0xfbfcfd
            }
        });
        p.fill(border.inset(1.7), 1., field);
        let inner = match cell {
            ArrangeCell::Left => Box2::at(border.x + 3.2, border.y + 3.2, 8.2, 12.6),
            ArrangeCell::Right => Box2::at(border.x + 12.6, border.y + 3.2, 8.2, 12.6),
            ArrangeCell::Fill => Box2::at(border.x + 3.2, border.y + 3.2, 17.6, 12.6),
            ArrangeCell::Restore => Box2::at(border.x + 6., border.y + 5., 12., 9.),
        };
        p.fill(inner, 1.1, color);
    }
    Some(Layer {
        pixmap: p.finish(),
        x: outer_x,
        y: outer_y,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn popup_geometry_shared_for_paint_and_hover() {
        let m = ArrangeMenu::new((95, 60), (1000, 670), 25, [true, true, true, false]).unwrap();
        assert_eq!(
            m.body,
            Rect {
                x: 68,
                y: 80,
                width: 144,
                height: 155
            }
        );
        assert!(m.on_green(95., 60.));
        assert!(m.bridge(95., 73.));
        assert!(!m.bridge(125., 62.));
        assert_eq!(m.cell(110., 131.), Some(ArrangeCell::Left));
        assert_eq!(m.cell(169., 210.), None);
        let low = ArrangeMenu::new((95, 600), (1000, 670), 25, [true; 4]).unwrap();
        assert_eq!(low.body.y, 425);
        assert!(low.bridge(95., 586.));
        assert!(!low.bridge(95., 612.));
    }
}
