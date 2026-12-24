use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, LineJoin, LinearGradient, Paint, Path, PathBuilder,
    Point, SpreadMode, Stroke, Transform,
};
use veyra_installer::{Choices, Disk, Keyboard, Language, Step, Zone, image::Phase};
use veyra_ui::{Box2, ChromeHit, Fonts, Ink, Painter, Pixmap, WindowLightState, rgb};

pub const BASE: (u32, u32) = (740, 548);
pub const LIVE_SIZE: (u32, u32) = (344, 176);
const KEYBOARD_TOP: f32 = 195.;
const KEYBOARD_PITCH: f32 = 29.;
const KEYBOARD_ROW: f32 = 28.;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Back,
    Next,
    Language(Language),
    Keyboard(Keyboard),
    AddKeyboard,
    RemoveKeyboard(Keyboard),
    TryLive,
    Zone(Zone),
    Disk(Disk),
    Username,
    Hostname,
    Password,

    Confirm,
    Finish,
}
impl Action {
    pub fn is_field(self) -> bool {
        matches!(self, Self::Username | Self::Hostname | Self::Password)
    }
}
#[derive(Clone, Copy)]
pub struct Target {
    pub action: Action,
    pub rect: Box2,
    pub enabled: bool,
}
pub struct Scene<'a> {
    pub choices: &'a Choices,
    pub physical: Option<&'a crate::offline::Candidate>,
    pub step: Step,
    pub phase: Option<Phase>,
    pub error: Option<&'a str>,
    pub dark: bool,
    pub size: (u32, u32),
    pub scale: u32,
    pub active: bool,
    pub maximized: bool,
    pub select_all: bool,
    pub password_len: usize,
    pub password_strength: u8,
    pub pending_keyboard: Option<Keyboard>,
    pub account_confirmed: bool,
    pub hover: Option<Action>,
    pub focus: Option<Action>,
    pub chrome: Option<ChromeHit>,
}
impl Scene<'_> {
    fn t<'a>(&self, r: &'a str, u: &'a str, e: &'a str) -> &'a str {
        self.choices.language.tr(r, u, e)
    }
    fn real(&self) -> bool { self.choices.disk == Some(Disk::Physical) }
    fn cx(&self) -> f32 {
        self.size.0 as f32 / 2.
    }
    fn top(&self) -> f32 {
        ((self.size.1 as f32 - 548.) / 2.).max(-12.)
    }
    fn footer(&self) -> f32 {
        self.size.1 as f32 - 52.
    }
    fn column(&self) -> (f32, f32) {
        let w = 440.;
        (self.cx() - w / 2., w)
    }
    fn disk_column(&self) -> (f32, f32) {
        let w = 570.;
        (self.cx() - w / 2., w)
    }
}
pub fn targets(s: &Scene<'_>) -> Vec<Target> {
    let mut v = vec![];
    let (x, w) = s.column();
    let top = s.top();
    let mut add = |action, rect, enabled| {
        v.push(Target {
            action,
            rect,
            enabled,
        })
    };
    match s.step {
        Step::Splash => add(Action::TryLive, Box2::at(24., s.footer(), 190., 32.), true),
        Step::Live => {
            add(
                Action::Next,
                Box2::at(24., 124., s.size.0 as f32 - 48., 34.),
                true,
            );
            return v;
        }
        Step::Welcome => {
            for (i, l) in Language::ALL.into_iter().enumerate() {
                add(
                    Action::Language(l),
                    Box2::at(x, 211. + top + i as f32 * 47., w, 44.),
                    true,
                );
            }
        }
        Step::Keyboard | Step::KeyboardExtra => {
            for (i, k) in Keyboard::ALL.into_iter().enumerate() {
                add(
                    Action::Keyboard(k),
                    Box2::at(
                        x,
                        KEYBOARD_TOP + top + i as f32 * KEYBOARD_PITCH,
                        w,
                        KEYBOARD_ROW,
                    ),
                    s.step == Step::Keyboard || !s.choices.keyboards.contains(&k),
                );
            }
        }
        Step::KeyboardOffer => {
            for (i, k) in s.choices.keyboards.iter().copied().enumerate().skip(1) {
                add(
                    Action::RemoveKeyboard(k),
                    Box2::at(x + w - 95., 201. + top + i as f32 * 35., 80., 32.),
                    true,
                );
            }
            if s.choices.keyboards.len() < veyra_installer::MAX_KEYBOARDS {
                add(
                    Action::AddKeyboard,
                    Box2::at(s.cx() - 112., 363. + top, 224., 34.),
                    true,
                );
            }
        }
        Step::Region => {
            for (i, z) in Zone::ALL.into_iter().enumerate() {
                add(
                    Action::Zone(z),
                    Box2::at(x, 211. + top + i as f32 * 47., w, 44.),
                    true,
                );
            }
        }
        Step::Disk => {
            let (dx, dw) = s.disk_column();
            let tw = (dw - 24.) / 3.;
            for (i, k) in (if s.physical.is_some() { [Disk::Physical, Disk::LiveMedia, Disk::Mounted] } else { Disk::ALL }).into_iter().enumerate() {
                add(
                    Action::Disk(k),
                    Box2::at(dx + i as f32 * (tw + 12.), 200. + top, tw, 164.),
                    k.enabled(),
                );
            }
        }
        Step::Account => {
            for (i, action) in [Action::Username, Action::Hostname, Action::Password]
                .into_iter()
                .enumerate()
            {
                add(
                    action,
                    Box2::at(x + 157., 201. + top + i as f32 * 47., w - 157., 35.),
                    true,
                );
            }
        }
        Step::Review => add(Action::Confirm, Box2::at(x, 403. + top, w, 43.), true),
        _ => {}
    }
    if s.step.back().is_some() {
        add(Action::Back, Box2::at(24., s.footer(), 120., 32.), true);
    }
    if matches!(s.step, Step::Done | Step::Failed) {
        add(
            Action::Finish,
            Box2::at(s.size.0 as f32 - 194., s.footer(), 170., 32.),
            true,
        );
    } else if s.step != Step::Installing {
        let nw = if s.step == Step::Splash { 190. } else { 170. };
        add(
            Action::Next,
            Box2::at(s.size.0 as f32 - 24. - nw, s.footer(), nw, 32.),
            s.step.next(s.choices).is_some()
                && (s.step != Step::KeyboardExtra
                    || s.pending_keyboard
                        .is_some_and(|k| !s.choices.keyboards.contains(&k)))
                && (s.step != Step::Review || s.account_confirmed),
        );
    }
    v
}
pub fn hit(s: &Scene<'_>, p: (f64, f64)) -> Option<Action> {
    targets(s)
        .into_iter()
        .find(|t| t.enabled && t.rect.contains(p))
        .map(|t| t.action)
}
fn theme(dark: bool, l: u32, d: u32) -> Ink {
    rgb(if dark { d } else { l })
}
fn color(hex: u32) -> Color {
    let [r, g, b] = rgb(hex);
    Color::from_rgba8(r, g, b, 255)
}
fn words(d: &Painter<'_>, text: &str, size: f32, w: f32, bold: bool) -> Vec<String> {
    let mut result = vec![];
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if d.measure(&candidate, size, bold) <= w {
                line = candidate;
            } else {
                if !line.is_empty() {
                    result.push(std::mem::take(&mut line));
                }
                if d.measure(word, size, bold) > w {
                    let mut chunks = d.wrap_chars(word, size, w);
                    line = chunks.pop().unwrap_or_default();
                    result.extend(chunks);
                } else {
                    line = word.to_owned();
                }
            }
        }
        result.push(line);
    }
    result
}
fn centered(
    d: &mut Painter<'_>,
    text: &str,
    cx: f32,
    y: f32,
    w: f32,
    size: f32,
    bold: bool,
    ink: Ink,
) {
    for (i, line) in words(d, text, size, w, bold).iter().take(3).enumerate() {
        d.center(line, cx, y + i as f32 * (size + 5.), size, bold, ink);
    }
}
fn wrap(d: &mut Painter<'_>, text: &str, x: f32, y: f32, w: f32, size: f32, ink: Ink) {
    for (i, line) in words(d, text, size, w, false).iter().take(4).enumerate() {
        d.text(line, x, y + i as f32 * (size + 5.), size, false, ink);
    }
}
fn gradient(
    d: &mut Painter<'_>,
    path: &Path,
    tr: Transform,
    from: Point,
    to: Point,
    stops: &[(f32, u32)],
) {
    let Some(shader) = LinearGradient::new(
        from,
        to,
        stops
            .iter()
            .map(|(p, c)| GradientStop::new(*p, color(*c)))
            .collect(),
        SpreadMode::Pad,
        Transform::identity(),
    ) else {
        return;
    };
    let paint = Paint {
        shader,
        anti_alias: true,
        ..Paint::default()
    };
    d.pixmap_mut()
        .fill_path(path, &paint, FillRule::Winding, tr, None);
}
fn capsule_path(r: Box2, radius: f32) -> Path {
    let (x, y, w, h) = (r.x, r.y, r.w, r.h);
    let q = radius.min(h / 2.).min(w / 2.);
    let mut p = PathBuilder::new();
    p.move_to(x + q, y);
    p.line_to(x + w - q, y);
    p.quad_to(x + w, y, x + w, y + q);
    p.line_to(x + w, y + h - q);
    p.quad_to(x + w, y + h, x + w - q, y + h);
    p.line_to(x + q, y + h);
    p.quad_to(x, y + h, x, y + h - q);
    p.line_to(x, y + q);
    p.quad_to(x, y, x + q, y);
    p.close();
    p.finish().unwrap()
}
fn stroke(d: &mut Painter<'_>, path: &Path, tr: Transform, ink: Ink, width: f32) {
    let mut paint = Paint::default();
    paint.set_color_rgba8(ink[0], ink[1], ink[2], 255);
    d.pixmap_mut().stroke_path(
        path,
        &paint,
        &Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        },
        tr,
        None,
    );
}
// The same original medallion is also used in the verified Dock tile.
fn hero(d: &mut Painter<'_>, s: &Scene<'_>, _fonts: &Fonts, ink: Ink, sub: Ink) {
    let cx = s.cx();
    let top = s.top();
    let x = cx - 128.;
    let y = 65. + top;
    let scale = s.scale as f32;
    if let Some(pix) = veyra_ui::installer_art::medallion(256 * s.scale) {
        d.pixmap_mut().draw_pixmap(
            (x * scale).round() as i32,
            (y * scale).round() as i32,
            pix.as_ref(),
            &tiny_skia::PixmapPaint::default(),
            Transform::identity(),
            None,
        );
    }
    d.center("Veyra OS", cx, 360. + top, 30., true, ink);
    centered(
        d,
        s.t(
            "Новый взгляд на рабочий стол",
            "Новий погляд на робочий стіл",
            "A new view of your desktop",
        ),
        cx,
        388. + top,
        550.,
        16.,
        false,
        sub,
    );
    centered(
        d,
        s.t(
            "Добро пожаловать в мастер установки",
            "Ласкаво просимо до майстра встановлення",
            "Welcome to the installation assistant",
        ),
        cx,
        416. + top,
        550.,
        13.,
        false,
        sub,
    );
}
fn glyph(d: &mut Painter<'_>, s: &Scene<'_>, cx: f32, y: f32, step: Step) {
    let a = rgb(0x0076f5);
    let light = theme(s.dark, 0xeaf3ff, 0x203b59);
    d.fill(Box2::at(cx - 22., y + 3., 44., 44.), 13., light);
    let tr = Transform::from_scale(s.scale as f32, s.scale as f32).pre_translate(cx - 15., y + 10.);
    let arc = |p: &mut PathBuilder, x, y, r| p.push_circle(x, y, r);
    let mut p = PathBuilder::new();
    match step {
        Step::Welcome => {
            arc(&mut p, 15., 15., 12.);
            p.move_to(3., 15.);
            p.line_to(27., 15.);
            p.move_to(15., 3.);
            p.cubic_to(6., 8., 6., 22., 15., 27.);
            p.cubic_to(24., 22., 24., 8., 15., 3.);
        }
        Step::Keyboard | Step::KeyboardOffer | Step::KeyboardExtra => {
            p.push_rect(tiny_skia::Rect::from_xywh(1., 6., 28., 19.).unwrap());
            for y in [11., 16.] {
                for x in [6., 12., 18., 24.] {
                    p.move_to(x, y);
                    p.line_to(x + 1., y);
                }
            }
            p.move_to(10., 21.);
            p.line_to(20., 21.);
        }
        Step::Region => {
            arc(&mut p, 15., 15., 12.);
            p.move_to(15., 7.);
            p.line_to(15., 15.);
            p.line_to(21., 19.);
        }
        Step::Disk => {
            p.push_rect(tiny_skia::Rect::from_xywh(3., 5., 24., 20.).unwrap());
            p.move_to(3., 19.);
            p.line_to(27., 19.);
            p.move_to(8., 22.);
            p.line_to(11., 22.);
        }
        Step::Account => {
            arc(&mut p, 15., 9., 5.5);
            p.move_to(4., 26.);
            p.cubic_to(4., 14., 26., 14., 26., 26.);
        }
        Step::Review => {
            p.push_rect(tiny_skia::Rect::from_xywh(5., 3., 20., 24.).unwrap());
            for y in [9., 15., 21.] {
                p.move_to(10., y);
                p.line_to(20., y);
            }
        }
        Step::Installing => {
            p.move_to(15., 3.);
            p.line_to(15., 19.);
            p.move_to(8., 13.);
            p.line_to(15., 20.);
            p.line_to(22., 13.);
            p.move_to(4., 21.);
            p.line_to(4., 27.);
            p.line_to(26., 27.);
            p.line_to(26., 21.);
        }
        Step::Done => {
            arc(&mut p, 15., 15., 12.);
            p.move_to(8., 15.);
            p.line_to(13., 20.);
            p.line_to(23., 10.);
        }
        Step::Failed => {
            arc(&mut p, 15., 15., 12.);
            p.move_to(15., 8.);
            p.line_to(15., 17.);
            p.move_to(15., 22.);
            p.line_to(15., 22.5);
        }
        Step::Splash | Step::Live => return,
    }
    if let Some(path) = p.finish() {
        stroke(d, &path, tr, a, 1.7);
    }
}
fn label(s: &Scene<'_>) -> (&'static str, &'static str) {
    match s.step {
        Step::Welcome => (
            s.t("Выберите язык", "Виберіть мову", "Choose your language"),
            s.t(
                "На этом языке будет работать мастер установки.",
                "Цією мовою працюватиме майстер встановлення.",
                "The installation assistant will use this language.",
            ),
        ),
        Step::Keyboard => (
            s.t(
                "Выберите раскладку",
                "Виберіть розкладку",
                "Choose a keyboard layout",
            ),
            s.t(
                "Выберите одну основную раскладку клавиатуры.",
                "Виберіть одну основну розкладку клавіатури.",
                "Choose your primary keyboard layout.",
            ),
        ),
        Step::KeyboardOffer if s.choices.keyboards.len() == veyra_installer::MAX_KEYBOARDS => (
            s.t(
                "Раскладки готовы",
                "Розкладки готові",
                "Keyboard layouts are ready",
            ),
            s.t(
                "Выбраны четыре раскладки. Основная будет первой.",
                "Вибрано чотири розкладки. Основна буде першою.",
                "Four layouts selected. The primary layout will be first.",
            ),
        ),
        Step::KeyboardOffer => (
            s.t(
                "Добавить ещё раскладку?",
                "Додати ще розкладку?",
                "Add another keyboard layout?",
            ),
            s.t(
                "Можно добавить дополнительные раскладки сейчас или позже.",
                "Можна додати інші розкладки зараз або пізніше.",
                "Add more layouts now or later.",
            ),
        ),
        Step::KeyboardExtra => (
            s.t(
                "Дополнительная раскладка",
                "Додаткова розкладка",
                "Additional keyboard layout",
            ),
            s.t(
                "Выберите ещё одну раскладку из доступных.",
                "Виберіть ще одну доступну розкладку.",
                "Choose one additional available layout.",
            ),
        ),
        Step::Region => (
            s.t("Часовой пояс", "Часовий пояс", "Time zone"),
            s.t(
                "Выберите регион для даты и времени.",
                "Виберіть регіон для дати й часу.",
                "Choose the region for date and time.",
            ),
        ),
        Step::Disk if s.physical.is_some() => (
            s.t("Диск установки","Диск встановлення","Installation disk"),
            s.t("Выберите пустой отдельный диск.","Оберіть порожній окремий диск.","Choose the blank separate disk."),
        ),
        Step::Disk => (
            s.t("Выберите диск", "Виберіть диск", "Select a disk"),
            s.t(
                "Выберите место для тестовой установки Veyra OS.",
                "Виберіть місце для тестового встановлення Veyra OS.",
                "Choose where to rehearse installing Veyra OS.",
            ),
        ),
        Step::Account => (
            s.t(
                "Настройте учётную запись",
                "Налаштуйте обліковий запис",
                "Set up your account",
            ),
            s.t(
                "Имя, компьютер и пароль будущей учётной записи.",
                "Ім’я, комп’ютер і пароль майбутнього облікового запису.",
                "Choose your username, computer name and password.",
            ),
        ),
        Step::Review if s.real() => (
            s.t("Готово к установке","Готово до встановлення","Ready to install"),
            s.t("Проверьте выбранный диск. Будут созданы разделы.","Перевірте диск. Будуть створені розділи.","Review the target disk. Partitions will be created."),
        ),
        Step::Review => (
            s.t(
                "Всё готово к проверке",
                "Усе готово до перевірки",
                "Ready to rehearse",
            ),
            s.t(
                "Проверьте настройки перед созданием тестового образа.",
                "Перевірте налаштування перед створенням тестового образу.",
                "Review your settings before creating the test image.",
            ),
        ),
        Step::Installing if s.real() => (
            s.t("Установка VeyraOS","Встановлення VeyraOS","Installing VeyraOS"),
            s.t("Не выключайте компьютер и не извлекайте USB.","Не вимикайте комп’ютер та не виймайте USB.","Do not power off or remove the USB."),
        ),
        Step::Installing => (
            s.t(
                "Подготовка образа",
                "Підготовка образу",
                "Preparing the image",
            ),
            s.t(
                "Операции выполняются только во временном файле.",
                "Операції виконуються лише в тимчасовому файлі.",
                "Operations are confined to a temporary file.",
            ),
        ),
        Step::Done if s.real() => (
            s.t("VeyraOS установлена","VeyraOS встановлено","VeyraOS installed"),
            s.t("Выключите ПК, извлеките USB и загрузитесь с диска.","Вимкніть ПК, витягніть USB і завантажтеся з диска.","Power off, remove USB and boot from the installed disk."),
        ),
        Step::Done => (
            s.t(
                "Проверка завершена",
                "Перевірку завершено",
                "Rehearsal complete",
            ),
            s.t(
                "Разметка GPT и файловые системы успешно проверены.",
                "Розмітку GPT та файлові системи успішно перевірено.",
                "GPT and filesystems successfully verified.",
            ),
        ),
        Step::Failed => (
            s.t(
                "Проверка остановлена",
                "Перевірку зупинено",
                "Rehearsal stopped",
            ),
            s.t(
                "Образ будет удалён. Данные ПК не изменены.",
                "Образ буде видалено. Дані ПК не змінено.",
                "The image will be removed. Host data is unchanged.",
            ),
        ),
        Step::Splash | Step::Live => ("", ""),
    }
}
pub fn render(s: &Scene<'_>, fonts: &Fonts) -> Option<Pixmap> {
    let (w, h) = (s.size.0 as f32, s.size.1 as f32);
    let cx = s.cx();
    let top = s.top();
    let (x, cw) = s.column();
    let mut d = Painter::new(s.size.0, s.size.1, s.scale, fonts)?;
    let ink = theme(s.dark, 0x202126, 0xf5f5f7);
    let sub = theme(s.dark, 0x676970, 0xb5b6bf);
    let bg = theme(s.dark, 0xfcfcfd, 0x232326);
    let card = theme(s.dark, 0xffffff, 0x2d2d31);
    let edge = theme(s.dark, 0xe1e1e5, 0x45454a);
    let sel = theme(s.dark, 0xe7f1ff, 0x233d5d);
    let accent = rgb(0x0076f5);
    // One uninterrupted surface, no rail or titlebar divider.
    d.fill(Box2::at(0., 0., w, h), 0., bg);
    if s.step == Step::Live {
        d.fill(Box2::at(0., 0., w, h), 0., bg);
        d.window_lights(WindowLightState {
            dark: s.dark,
            active: s.active,
            hover: s.chrome,
            maximized: false,
        });
        // Compact Live card can be dragged or closed, but not minimized or
        // maximized: keep the return route visible and avoid false affordances.
        for center in [42., 65.] {
            d.fill(
                Box2::at(center - 6.5, 19.5, 13., 13.),
                6.5,
                theme(s.dark, 0xd5d6da, 0x4d4e54),
            );
        }
        d.center("Veyra Live", cx, 30., 13., true, sub);
        d.center(
            s.t("Попробуйте Veyra OS", "Спробуйте Veyra OS", "Try Veyra OS"),
            cx,
            70.,
            20.,
            true,
            ink,
        );
        centered(
            &mut d,
            s.t(
                "Рабочий стол уже доступен. Диски не меняются.",
                "Робочий стіл уже доступний. Диски не змінюються.",
                "The desktop is ready. No disks are changed.",
            ),
            cx,
            94.,
            w - 38.,
            11.,
            false,
            sub,
        );
        let r = targets(s)[0].rect;
        d.fill(r, 16., accent);
        d.center(
            s.t(
                "Вернуться к установке",
                "Повернутися до встановлення",
                "Return to installer",
            ),
            cx,
            r.y + 22.,
            13.,
            true,
            rgb(0xffffff),
        );
        return d.finish_window();
    }
    if s.step != Step::Splash {
        d.center("Veyra Installer", cx, 30., 13., true, sub);
    }
    d.window_lights(WindowLightState {
        dark: s.dark,
        active: s.active,
        hover: s.chrome,
        maximized: s.maximized,
    });
    if s.step == Step::Splash {
        hero(&mut d, s, fonts, ink, sub);
    } else {
        glyph(&mut d, s, cx, 64. + top, s.step);
        let (title, subtitle) = label(s);
        d.center(title, cx, 150. + top, 25., true, ink);
        centered(&mut d, subtitle, cx, 176. + top, w - 70., 13., false, sub);
    }
    match s.step {
        Step::Welcome | Step::Region => {
            d.fill(Box2::at(x - 1., 210. + top, cw + 2., 140.), 11., edge);
            d.fill(Box2::at(x, 211. + top, cw, 138.), 10., card);
            if s.step == Step::Region {
                centered(
                    &mut d,
                    s.t(
                        "Эти параметры будут сохранены в плане установки.",
                        "Ці налаштування буде збережено в плані встановлення.",
                        "These preferences will be saved in the installation plan.",
                    ),
                    cx,
                    385. + top,
                    cw,
                    12.,
                    false,
                    sub,
                );
            }
        }
        Step::Keyboard | Step::KeyboardExtra => {
            let height = KEYBOARD_PITCH * (Keyboard::ALL.len() - 1) as f32 + KEYBOARD_ROW;
            d.fill(
                Box2::at(x - 1., KEYBOARD_TOP + top - 1., cw + 2., height + 2.),
                11.,
                edge,
            );
            d.fill(Box2::at(x, KEYBOARD_TOP + top, cw, height), 10., card);
            let detail = if s.step == Step::Keyboard {
                s.t(
                    "Эта раскладка будет основной.",
                    "Ця розкладка буде основною.",
                    "This will be your primary layout.",
                )
            } else {
                s.t(
                    "Уже добавленные раскладки недоступны для повторного выбора.",
                    "Уже додані розкладки недоступні для повторного вибору.",
                    "Previously added layouts cannot be selected again.",
                )
            };
            centered(&mut d, detail, cx, 446. + top, 570., 12., false, sub);
        }
        Step::KeyboardOffer => {
            for (i, k) in s.choices.keyboards.iter().enumerate() {
                let y = 201. + top + i as f32 * 35.;
                d.fill(Box2::at(x, y, cw, 32.), 8., card);
                d.text(k.name(), x + 13., y + 21., 13., i == 0, ink);
                if i == 0 {
                    let desc = s.t("Основная", "Основна", "Primary");
                    d.text(
                        desc,
                        x + cw - 14. - d.measure(desc, 12., false),
                        y + 21.,
                        12.,
                        false,
                        accent,
                    );
                }
            }
            centered(
                &mut d,
                s.t(
                    "Можно настроить до четырёх раскладок.",
                    "Можна налаштувати до чотирьох розкладок.",
                    "You can configure up to four layouts.",
                ),
                cx,
                429. + top,
                cw,
                12.,
                false,
                sub,
            );
        }
        Step::Disk => {
            centered(
                &mut d,
                if s.physical.is_some() { "GPT / UEFI · EFI 1 GiB · ext4" } else { s.t(
                    "GPT / UEFI · EFI 512 МиБ · ext4",
                    "GPT / UEFI · EFI 512 МіБ · ext4",
                    "GPT / UEFI · EFI 512 MiB · ext4",
                ) },
                cx,
                394. + top,
                570.,
                13.,
                true,
                ink,
            );
            centered(
                &mut d,
                if s.physical.is_some() { s.t("Только пустой отдельный диск. Существующие разделы защищены.","Тільки порожній окремий диск. Існуючі розділи захищено.","Only a blank separate disk. Existing partitions are protected.") } else { s.t(
                    "Доступен только временный файл. Реальные диски защищены.",
                    "Доступний лише тимчасовий файл. Реальні диски захищено.",
                    "Only a temporary file is available. Real disks are protected.",
                ) },
                cx,
                418. + top,
                570.,
                12.,
                false,
                sub,
            );
        }
        Step::Account => {
            let labels = [
                s.t("Имя пользователя", "Ім’я користувача", "Username"),
                s.t("Имя компьютера", "Ім’я комп’ютера", "Computer name"),
                s.t("Пароль", "Пароль", "Password"),
            ];
            for (i, label) in labels.into_iter().enumerate() {
                d.text(label, x, 223. + top + i as f32 * 47., 13., true, ink);
            }
            let (text, meter) = match s.password_strength {
                0 => (s.t("Без пароля", "Без пароля", "No password"), sub),
                1 => (
                    s.t("Слабый", "Слабкий", "Weak"),
                    theme(s.dark, 0xb84c42, 0xf89c92),
                ),
                2 => (
                    s.t("Средний", "Середній", "Fair"),
                    theme(s.dark, 0xb17820, 0xf1c36b),
                ),
                _ => (
                    s.t("Сильный", "Сильний", "Strong"),
                    theme(s.dark, 0x2d8c49, 0x9ed8ae),
                ),
            };
            let mx = x + 157.;
            let mw = cw - 157.;
            let seg = (mw - 8.) / 3.;
            for i in 0..3 {
                d.fill(
                    Box2::at(mx + i as f32 * (seg + 4.), 343. + top, seg, 5.),
                    2.5,
                    if i < s.password_strength as usize {
                        meter
                    } else {
                        edge
                    },
                );
            }
            d.text(text, mx, 365. + top, 12., true, meter);
            centered(
                &mut d,
                s.t(
                    "Пароль можно оставить пустым. Сложность — только подсказка.",
                    "Пароль можна залишити порожнім. Складність — лише підказка.",
                    "You can leave the password blank. Strength is advisory only.",
                ),
                cx,
                401. + top,
                cw,
                12.,
                false,
                sub,
            );
            centered(
                &mut d,
                if s.real() { s.t("Без пароля: локальный вход без sudo.","Без пароля: локальний вхід без sudo.","No password: local session without sudo.") } else { s.t(
                    "В тестовом режиме пароль не сохраняется.",
                    "У тестовому режимі пароль не зберігається.",
                    "In rehearsal mode the password is not saved.",
                ) },
                cx,
                423. + top,
                cw,
                11.,
                false,
                sub,
            );
        }
        Step::Review => {
            let labels = [
                (
                    s.t("Система", "Система", "System"),
                    "Veyra OS / Arch Linux".into(),
                ),
                (s.t("Диск", "Диск", "Disk"), if s.real(){s.physical.map(|d|d.label()).unwrap_or_default()}else{"Virtual 24 GiB · GPT".into()}),
                ("EFI / root", if s.real(){"1 GiB FAT32 / ext4".into()}else{"512 MiB FAT32 / ext4".into()}),
                (
                    s.t("Язык", "Мова", "Locale"),
                    s.choices.language.locale().into(),
                ),
                (
                    s.t("Раскладки", "Розкладки", "Layouts"),
                    s.choices.keyboard_list().to_uppercase().replace(",", " · "),
                ),
                (
                    s.t("Часовой пояс", "Часовий пояс", "Time zone"),
                    s.choices.zone.name().to_owned(),
                ),
                (
                    s.t("Пользователь", "Користувач", "Username"),
                    s.choices.username.clone(),
                ),
                (
                    s.t("Компьютер", "Комп’ютер", "Computer"),
                    s.choices.hostname.clone(),
                ),
                (
                    s.t("Пароль", "Пароль", "Password"),
                    if s.choices.password_requested {
                        (if s.real(){s.t("Указан · sudo","Вказано · sudo","Provided · sudo")}else{s.t("Указан (демо)", "Вказано (демо)", "Provided (demo)")})
                            .into()
                    } else {
                        s.t("Без пароля", "Без пароля", "No password").into()
                    },
                ),
            ];
            d.fill(Box2::at(x, 195. + top, cw, 196.), 12., card);
            for (i, (key, val)) in labels.iter().enumerate() {
                let y = 209. + top + i as f32 * 21.;
                d.text(key, x + 14., y, 12., false, sub);
                let at = (x + cw - 14. - d.measure(val, 12., false)).max(x + 125.);
                d.text(val, at, y, 12., false, ink);
                if i < labels.len() - 1 {
                    d.fill(Box2::at(x + 12., y + 7., cw - 24., 1.), 0., edge);
                }
            }
        }
        Step::Installing | Step::Done => {
            let done = s.step == Step::Done;
            let progress = s
                .phase
                .and_then(|p| Phase::ALL.iter().position(|&a| a == p))
                .unwrap_or(0);
            let labels = [
                s.t(
                    "Таблица разделов GPT",
                    "Таблиця розділів GPT",
                    "GPT partition table",
                ),
                s.t(
                    "Файловые системы FAT32 / ext4",
                    "Файлові системи FAT32 / ext4",
                    "FAT32 / ext4 filesystems",
                ),
                if s.real(){s.t("Копирование системы и загрузчик","Копіювання системи та завантажувач","System files and bootloader")}else{s.t(
                    "Тестовые данные и сборка образа",
                    "Тестові дані та збирання образу",
                    "Test data and image assembly",
                )},
                s.t(
                    "Независимая проверка",
                    "Незалежна перевірка",
                    "Independent verification",
                ),
            ];
            let ratio = if done {
                1.
            } else {
                (progress as f32 + 0.3) / 4.
            };
            d.fill(Box2::at(x, 213. + top, cw, 7.), 3.5, edge);
            d.fill(Box2::at(x, 213. + top, cw * ratio, 7.), 3.5, accent);
            for (i, label) in labels.iter().enumerate() {
                let y = 257. + top + i as f32 * 34.;
                let complete = done || i < progress;
                let current = !done && i == progress;
                d.fill(
                    Box2::at(x + 15., y - 13., 18., 18.),
                    9.,
                    if complete || current { accent } else { edge },
                );
                if complete {
                    d.center("✓", x + 24., y + 1., 12., true, rgb(0xffffff));
                } else if current {
                    d.fill(Box2::at(x + 21., y - 7., 6., 6.), 3., rgb(0xffffff));
                }
                d.text(
                    label,
                    x + 46.,
                    y,
                    13.,
                    false,
                    if complete || current { ink } else { sub },
                );
            }
            centered(&mut d,if s.real(){s.t("Автономная установка без сети.","Автономне встановлення без мережі.","Offline installation without network.")}else{s.t("Это ещё не загрузочная ОС: системные файлы и загрузчик будут добавлены в ISO.","Це ще не завантажувальна ОС: системні файли й завантажувач буде додано до ISO.","Not a bootable OS yet: the system payload and boot loader will be added with the ISO.")},cx,409.+top,cw,12.,false,sub);
        }
        Step::Failed => wrap(
            &mut d,
            s.error.unwrap_or("Unknown error"),
            x,
            231. + top,
            cw,
            13.,
            ink,
        ),
        _ => {}
    }
    for item in targets(s) {
        let r = item.rect;
        let hover = s.hover == Some(item.action);
        let focus = s.focus == Some(item.action);
        let selected = match item.action {
            Action::Language(l) => s.choices.language == l,
            Action::Keyboard(k) => {
                if s.step == Step::Keyboard {
                    s.choices.keyboards.first() == Some(&k)
                } else {
                    s.pending_keyboard == Some(k)
                }
            }
            Action::Zone(z) => s.choices.zone == z,
            Action::Disk(d) => s.choices.disk == Some(d),
            Action::Confirm => s.choices.confirmed,
            _ => false,
        };
        match item.action {
            Action::Back
            | Action::Next
            | Action::Finish
            | Action::TryLive
            | Action::AddKeyboard
            | Action::RemoveKeyboard(_) => {
                let primary = matches!(
                    item.action,
                    Action::Next | Action::Finish | Action::AddKeyboard
                );
                d.fill(
                    r,
                    16.,
                    if !item.enabled {
                        edge
                    } else if primary {
                        rgb(if hover { 0x0067da } else { 0x0076f5 })
                    } else if hover {
                        sel
                    } else {
                        theme(s.dark, 0xe7e8ec, 0x3b3c42)
                    },
                );
                if primary && item.enabled {
                    let path = capsule_path(r, 16.);
                    let transform = Transform::from_scale(s.scale as f32, s.scale as f32);
                    gradient(
                        &mut d,
                        &path,
                        transform,
                        Point::from_xy(r.x, r.y),
                        Point::from_xy(r.x, r.y + r.h),
                        if hover {
                            &[(0., 0x1684f6), (1., 0x0069e2)]
                        } else {
                            &[(0., 0x208bff), (1., 0x006fe9)]
                        },
                    );
                }
                let label = match item.action {
                    Action::Back => s.t("Назад", "Назад", "Back"),
                    Action::TryLive => s.t(
                        "Попробовать Veyra OS",
                        "Спробувати Veyra OS",
                        "Try Veyra OS",
                    ),
                    Action::AddKeyboard => {
                        s.t("Добавить раскладку", "Додати розкладку", "Add layout")
                    }
                    Action::RemoveKeyboard(_) => s.t("Удалить", "Видалити", "Remove"),
                    Action::Finish => s.t("Закрыть", "Закрити", "Close"),
                    Action::Next if s.step == Step::Splash => s.t(
                        "Установить Veyra OS",
                        "Встановити Veyra OS",
                        "Install Veyra OS",
                    ),
                    Action::Next
                        if s.step == Step::KeyboardOffer
                            && s.choices.keyboards.len() < veyra_installer::MAX_KEYBOARDS =>
                    {
                        s.t("Нет, продолжить", "Ні, продовжити", "No, continue")
                    }
                    Action::Next if s.step == Step::KeyboardOffer => {
                        s.t("Готово", "Готово", "Done")
                    }
                    Action::Next if s.step == Step::KeyboardExtra => {
                        s.t("Добавить", "Додати", "Add")
                    }
                    Action::Next if s.step == Step::Review && s.real() => s.t("Установить","Встановити","Install"),
                    Action::Next if s.step == Step::Review => {
                        s.t("Проверить образ", "Перевірити образ", "Rehearse")
                    }
                    _ => s.t("Продолжить", "Продовжити", "Continue"),
                };
                d.center(
                    label,
                    r.x + r.w / 2.,
                    r.y + 20.5,
                    13.,
                    true,
                    if primary && item.enabled {
                        rgb(0xffffff)
                    } else if !item.enabled {
                        sub
                    } else {
                        ink
                    },
                );
            }
            Action::Username | Action::Hostname | Action::Password => {
                d.fill(r, 8., if focus { accent } else { edge });
                d.fill(r.inset(1.5), 7., card);
                // Only masked bullet counts reach the renderer, never the secret.
                let full = match item.action {
                    Action::Username => s.choices.username.clone(),
                    Action::Hostname => s.choices.hostname.clone(),
                    Action::Password => "•".repeat(s.password_len),
                    _ => String::new(),
                };
                let mut val = full.as_str();
                while !val.is_empty() && d.measure(val, 14., false) > r.w - 27. {
                    val = &val[val.chars().next().unwrap().len_utf8()..];
                }
                let clipped = val.len() != full.len();
                let visible = if clipped {
                    format!("…{}", val)
                } else {
                    val.to_owned()
                };
                if focus && s.select_all {
                    let ww = d.measure(&visible, 14., false).max(1.).min(r.w - 20.);
                    d.fill(Box2::at(r.x + 9., r.y + 6., ww + 3., 23.), 3., sel);
                }
                if item.action == Action::Password && visible.is_empty() && !focus {
                    d.text(
                        s.t("Необязательно", "Необов’язково", "Optional"),
                        r.x + 11.,
                        r.y + 22.,
                        13.,
                        false,
                        sub,
                    );
                } else {
                    d.text(&visible, r.x + 11., r.y + 22., 14., false, ink);
                }

                if focus {
                    let end = (r.x + 11. + d.measure(&visible, 14., false)).min(r.x + r.w - 8.);
                    d.fill(Box2::at(end, r.y + 8., 1.5, 19.), 0., accent);
                }
            }
            Action::Confirm => {
                d.fill(
                    Box2::at(r.x, r.y + 8., 19., 19.),
                    5.,
                    if selected { accent } else { edge },
                );
                if selected {
                    d.center("✓", r.x + 9.5, r.y + 22., 13., true, rgb(0xffffff));
                } else {
                    d.fill(Box2::at(r.x + 1., r.y + 9., 17., 17.), 4., card);
                }
                wrap(
                    &mut d,
                    if s.real() { s.t("Подтверждаю разметку выбранного диска. Данные на нём будут уничтожены.","Підтверджую розмітку вибраного диска. Дані на ньому буде знищено.","I confirm partitioning the selected disk. Its data will be erased.") } else { s.t(
                        "Подтверждаю создание только тестового образа.",
                        "Підтверджую створення лише тестового образу.",
                        "I confirm creating the test image only.",
                    ) },
                    r.x + 30.,
                    r.y + 22.,
                    r.w - 30.,
                    12.,
                    ink,
                );
            }
            Action::Disk(k) => {
                d.fill(r, 13., if selected { accent } else { edge });
                d.fill(
                    r.inset(if selected { 2. } else { 1. }),
                    12.,
                    if selected || hover && item.enabled {
                        sel
                    } else {
                        card
                    },
                );
                let dc = r.x + r.w / 2.;
                let dy = r.y + 17.;
                let trim = if item.enabled {
                    theme(s.dark, 0x9fa6b6, 0x858c9c)
                } else {
                    theme(s.dark, 0xc3c5cb, 0x5e6067)
                };
                d.fill(Box2::at(dc - 29., dy, 58., 47.), 8., trim);
                d.fill(
                    Box2::at(dc - 27., dy + 2., 54., 33.),
                    6.,
                    theme(
                        s.dark,
                        if item.enabled { 0xe4e9f1 } else { 0xe0e1e5 },
                        if item.enabled { 0x666d7e } else { 0x505159 },
                    ),
                );
                d.fill(
                    Box2::at(dc - 27., dy + 36., 54., 9.),
                    3.,
                    theme(s.dark, 0xa2a7b3, 0x454955),
                );
                d.fill(
                    Box2::at(dc - 22., dy + 39., 5., 3.),
                    1.5,
                    if item.enabled { rgb(0x35c76d) } else { sub },
                );
                let physical_name = s.physical.map(|disk| disk.name.as_str()).unwrap_or("Unavailable");
                let physical_label = s.physical.map(|disk| format!("{:.1} GiB · GPT", disk.bytes as f64/veyra_installer::GIB as f64)).unwrap_or_default();
                let (name, desc, status) = match k {
                    Disk::Physical => (physical_name, physical_label.as_str(), s.t("Пустой диск","Порожній диск","Blank disk")),
                    Disk::Test => (
                        "Veyra Virtual Disk",
                        s.t(
                            "24 ГиБ · файл-образ",
                            "24 ГіБ · файл-образ",
                            "24 GiB · image file",
                        ),
                        s.t("Доступен", "Доступний", "Available"),
                    ),
                    Disk::LiveMedia => (
                        s.t("Live USB", "Live USB", "Live USB"),
                        s.t("Пример носителя", "Приклад носія", "Example media"),
                        s.t("Защищён", "Захищено", "Protected"),
                    ),
                    Disk::Mounted => (
                        s.t("Системный диск", "Системний диск", "System disk"),
                        s.t("Пример диска ПК", "Приклад диска ПК", "Example host disk"),
                        s.t("Защищён", "Захищено", "Protected"),
                    ),
                };
                centered(
                    &mut d,
                    name,
                    dc,
                    r.y + 84.,
                    r.w - 14.,
                    13.,
                    true,
                    if item.enabled { ink } else { sub },
                );
                centered(&mut d, desc, dc, r.y + 108., r.w - 14., 11., false, sub);
                d.fill(
                    Box2::at(dc - 51., r.y + 125., 102., 23.),
                    11.5,
                    if item.enabled {
                        theme(s.dark, 0xe5f5eb, 0x284536)
                    } else {
                        theme(s.dark, 0xededef, 0x393a3f)
                    },
                );
                d.center(
                    status,
                    dc,
                    r.y + 140.,
                    11.,
                    false,
                    if item.enabled {
                        theme(s.dark, 0x257a42, 0xa7e0b5)
                    } else {
                        sub
                    },
                );
            }
            Action::Language(_) | Action::Keyboard(_) | Action::Zone(_) => {
                // Identical list-row selection treatment across language,
                // keyboard (compact so all eight fit) and time zone.
                if selected || (hover && item.enabled) {
                    d.fill(
                        r.inset(3.),
                        8.,
                        if selected {
                            sel
                        } else {
                            theme(s.dark, 0xf0f1f3, 0x36373c)
                        },
                    );
                }
                let label = match item.action {
                    Action::Language(l) => l.name(),
                    Action::Keyboard(k) => k.name(),
                    Action::Zone(z) => z.name(),
                    _ => unreachable!(),
                };
                let baseline = r.y + r.h / 2. + 5.;
                d.text(
                    label,
                    r.x + 17.,
                    baseline,
                    14.,
                    selected,
                    if item.enabled { ink } else { sub },
                );
                if selected {
                    d.fill(
                        Box2::at(r.x + r.w - 37., r.y + (r.h - 20.) / 2., 20., 20.),
                        10.,
                        accent,
                    );
                    d.center("✓", r.x + r.w - 27., baseline, 12., true, rgb(0xffffff));
                } else if !item.enabled {
                    let desc = s.t("Добавлена", "Додано", "Added");
                    d.text(
                        desc,
                        r.x + r.w - 17. - d.measure(desc, 11., false),
                        baseline,
                        11.,
                        false,
                        sub,
                    );
                }
            }
        }
        if focus && !item.action.is_field() {
            d.fill(
                Box2::at(r.x + 5., r.y + 5., 2., (r.h - 10.).max(4.)),
                1.,
                accent,
            );
        }
    }
    // Quiet status, not a sidebar or navigation rail.
    if s.step != Step::Splash {
        let step = match s.step {
            Step::Welcome => 1,
            Step::Keyboard | Step::KeyboardOffer | Step::KeyboardExtra => 2,
            Step::Region => 3,
            Step::Disk => 4,
            Step::Account => 5,
            Step::Review => 6,
            _ => 7,
        };
        let status = s.t("Тестовый режим", "Тестовий режим", "Rehearsal mode");
        d.center(
            &format!("{step}/7  ·  {status}"),
            cx,
            h - 65.,
            11.,
            false,
            sub,
        );
    } else {
        d.center(
            s.t(
                "Тестовый режим · Диски ПК защищены",
                "Тестовий режим · Диски ПК захищено",
                "Rehearsal mode · Host disks protected",
            ),
            cx,
            h - 65.,
            11.,
            false,
            sub,
        );
    }
    d.finish_window()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn navigation_and_list_targets_fit_all_supported_sizes_and_steps() {
        let steps = [
            Step::Splash,
            Step::Welcome,
            Step::Keyboard,
            Step::KeyboardOffer,
            Step::KeyboardExtra,
            Step::Region,
            Step::Disk,
            Step::Account,
            Step::Review,
            Step::Installing,
            Step::Done,
            Step::Failed,
        ];
        let c = Choices::default();
        for size in [(660, 520), BASE, (1200, 900)] {
            for step in steps {
                let s = Scene {
                    choices: &c,
                    physical: None,
                    step,
                    phase: None,
                    error: None,
                    dark: false,
                    size,
                    scale: 1,
                    active: true,
                    maximized: false,
                    select_all: false,
                    password_len: 0,
                    password_strength: 0,
                    pending_keyboard: None,
                    account_confirmed: false,
                    hover: None,
                    focus: None,
                    chrome: None,
                };
                let items = targets(&s);
                if matches!(step, Step::Keyboard | Step::KeyboardExtra) {
                    let rows = items
                        .iter()
                        .filter(|t| matches!(t.action, Action::Keyboard(_)))
                        .collect::<Vec<_>>();
                    assert_eq!(rows.len(), 8);
                    assert!(
                        rows.iter()
                            .all(|r| r.rect.x == s.column().0 && r.rect.w == s.column().1)
                    );
                    assert!(
                        rows.windows(2)
                            .all(|pair| pair[1].rect.y - pair[0].rect.y == KEYBOARD_PITCH)
                    );
                }
                for (i, item) in items.iter().enumerate() {
                    let r = item.rect;
                    if matches!(item.action, Action::Back | Action::TryLive) {
                        assert_eq!(r.x, 24.);
                    }
                    if matches!(item.action, Action::Next | Action::Finish) {
                        assert_eq!(r.x + r.w, size.0 as f32 - 24.);
                    }
                    assert!(
                        r.x >= 0.
                            && r.y >= 53.
                            && r.x + r.w <= size.0 as f32
                            && r.y + r.h <= size.1 as f32,
                        "{step:?} {size:?}"
                    );
                    for j in &items[..i] {
                        let q = j.rect;
                        assert!(
                            r.x + r.w <= q.x
                                || q.x + q.w <= r.x
                                || r.y + r.h <= q.y
                                || q.y + q.h <= r.y,
                            "overlap {step:?} {size:?}"
                        );
                    }
                    assert_eq!(
                        hit(&s, ((r.x + r.w / 2.) as f64, (r.y + r.h / 2.) as f64)),
                        item.enabled.then_some(item.action)
                    );
                }
            }
        }
    }
}
