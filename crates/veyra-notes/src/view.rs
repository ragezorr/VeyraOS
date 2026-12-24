use tiny_skia::Pixmap;
use veyra_ui::{Box2, ChromePalette, Fonts, HEADER_HEIGHT, Painter, WindowLightState, rgb};

pub(crate) const DEFAULT_NOTE: &str =
    "Рабочий стол\n\nПервая заметка Veyra.\nВведите текст и нажмите Ctrl+S, чтобы сохранить.\n\n";

pub(crate) struct Scene<'a> {
    pub size: (u32, u32),
    pub scale: u32,
    pub fonts: &'a Fonts,
    pub text: &'a str,
    pub dark: bool,
    pub focused: bool,
    pub select_all: bool,
    pub lights: WindowLightState,
    pub unsaved: bool,
    pub save_failed: bool,
}

pub(crate) fn render(s: Scene<'_>) -> Option<Pixmap> {
    let (w, h) = (s.size.0 as f32, s.size.1 as f32);
    let p = ChromePalette::new(s.dark);
    let mut draw = Painter::new(s.size.0, s.size.1, s.scale, s.fonts)?;
    draw.window_chrome(p, 0.0);
    draw.window_title("Заметки", 77.0, p);
    draw.window_lights(s.lights);
    let tag = if s.save_failed {
        "Ошибка сохранения"
    } else if s.unsaved {
        "Не сохранено · Ctrl+S"
    } else {
        "Одна заметка"
    };
    draw.text(
        tag,
        w - 14.0 - draw.measure(tag, 11.0, false),
        33.0,
        11.0,
        false,
        p.muted,
    );

    let gutter = 21.0;
    let line_height = 21.0;
    let baseline = HEADER_HEIGHT + 32.0;
    let max_width = (w - 2.0 * gutter).max(15.0);
    let capacity = (((h - baseline - 14.0) / line_height).floor() as usize) + 1;
    // The editor uses an end-of-note caret; wrap by measured glyphs and keep the
    // tail visible without splitting UTF-8. Bound work to the potentially visible
    // suffix even with a large note.
    let max_chars = capacity.saturating_mul(400);
    let tail = s
        .text
        .char_indices()
        .rev()
        .nth(max_chars)
        .map_or(0, |(i, c)| i + c.len_utf8());
    let lines = draw.wrap_chars(&s.text[tail..], 14.0, max_width);
    let start = lines.len().saturating_sub(capacity);
    for (i, line) in lines[start..].iter().enumerate() {
        let y = baseline + i as f32 * line_height;
        let line_width = draw.measure(line, 14.0, false);
        if s.select_all && s.focused {
            draw.fill(
                Box2::at(gutter, y - 14.0, line_width.max(5.0), 18.0),
                2.0,
                if s.dark { rgb(0x264c78) } else { rgb(0xbfdfff) },
            );
        }
        draw.text(line, gutter, y, 14.0, false, p.ink);
        if s.focused && !s.select_all && i + start + 1 == lines.len() {
            let tip = (gutter + line_width).min(w - gutter + 2.0);
            draw.fill(Box2::at(tip, y - 14.0, 1.0, 17.0), 0.0, rgb(0x2a83ec));
        }
    }
    draw.finish_window()
}
