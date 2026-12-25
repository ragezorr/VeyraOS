use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, LineJoin, LinearGradient, Paint, Path, PathBuilder,
    Point, SpreadMode, Stroke, Transform,
};
use veyra_installer::{Choices, Disk, Keyboard, Language, Step, Zone, image::Phase};
use veyra_ui::{Box2, ChromeHit, Fonts, Ink, Painter, Pixmap, WindowLightState, rgb};

pub const BASE: (u32, u32) = (740, 548);
pub const LIVE_SIZE: (u32, u32) = (344, 176);
pub const DISKS_PER_PAGE: usize = 4;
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
    PhysicalDisk(usize),
    DiskPagePrev,
    DiskPageNext,
    RefreshDisks,
    RefreshReadiness,
    RetryPreflight,
    ReturnToDisks,
    Restart,
    Username,
    Hostname,
    Password,
    PasswordRepeat,
    LayoutTest,
    CyclePasswordLayout,

    Confirm,
    Finish,
}
impl Action {
    pub fn is_field(self) -> bool {
        matches!(self, Self::Username | Self::Hostname | Self::Password | Self::PasswordRepeat | Self::LayoutTest)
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
    pub live: bool,
    pub disks: &'a [crate::offline::Candidate],
    pub disk_error: bool,
    pub readiness:Option<&'a crate::offline::Readiness>,
    pub readiness_loading:bool,
    pub disk_loading:bool,
    pub preflight_loading:bool,
    pub preflight_ok:bool,
    pub partition_summary:Option<&'a str>,
    pub preflight_error:Option<&'a str>,
    pub possibly_changed:bool,
    pub boot_entry:Option<bool>,
    pub restart_pending:bool,
    pub disk_page: usize,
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
    pub repeat_len:usize,
    pub passwords_match:bool,
    pub test_text:&'a str,
    pub input_layout_available:bool,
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
        Step::Splash => {
            add(Action::TryLive, Box2::at(24., s.footer(), 190., 32.), true);
            if s.live{add(Action::RefreshReadiness,Box2::at(s.cx()-69.,s.footer(),138.,32.),!s.readiness_loading);}
        },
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
            add(Action::LayoutTest,Box2::at(x,429.+top,w,25.),s.input_layout_available);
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
            if s.live {
                let first = s.disk_page * DISKS_PER_PAGE;
                for (i, disk) in s.disks.iter().enumerate().skip(first).take(DISKS_PER_PAGE) {
                    add(Action::PhysicalDisk(i), Box2::at(dx, 196. + top + (i-first) as f32 * 46., dw, 42.), disk.eligible());
                }
                add(Action::DiskPagePrev, Box2::at(dx, 390.+top, 44., 30.), s.disk_page>0);
                add(Action::DiskPageNext, Box2::at(dx+50., 390.+top, 44., 30.), first+DISKS_PER_PAGE<s.disks.len());
                add(Action::RefreshDisks, Box2::at(dx+dw-122., 390.+top, 122., 30.), !s.disk_loading);
            } else {
                let tw = (dw - 24.) / 3.;
                for (i,k) in Disk::ALL.into_iter().enumerate() {
                    add(Action::Disk(k), Box2::at(dx+i as f32*(tw+12.), 200.+top, tw,164.), k.enabled());
                }
            }
        }
        Step::Account => {
            for (i, action) in [Action::Username, Action::Hostname, Action::Password,Action::PasswordRepeat]
                .into_iter()
                .enumerate()
            {
                add(
                    action,
                    Box2::at(x + 157., 198. + top + i as f32 * 37., w - 157., 32.),
                    !matches!(action,Action::Password|Action::PasswordRepeat)||s.input_layout_available,
                );
            }
            add(Action::CyclePasswordLayout,Box2::at(x+w-112.,365.+top,112.,25.),s.choices.keyboards.len()>1);
        }
        Step::Review => {
            if s.real() && s.preflight_error.is_some(){add(Action::RetryPreflight,Box2::at(x,416.+top,w,30.),!s.preflight_loading);}
            else {add(Action::Confirm, Box2::at(x, 403. + top, w, 43.), !s.real()||s.preflight_ok);}
        },
        _ => {}
    }
    if s.step.back().is_some() {
        add(Action::Back, Box2::at(24., s.footer(), 120., 32.), true);
    }
    if s.step==Step::Done && s.real(){
        add(Action::Finish,Box2::at(24.,s.footer(),165.,32.),!s.restart_pending);
        add(Action::Restart,Box2::at(s.size.0 as f32-194.,s.footer(),170.,32.),!s.restart_pending);
    } else if matches!(s.step, Step::Done | Step::Failed) {
        if s.step==Step::Failed&&s.live{add(Action::ReturnToDisks,Box2::at(24.,s.footer(),165.,32.),true);}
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
                && (s.step!=Step::Splash || !s.live || s.readiness.is_some_and(|r|r.worker))
                && (s.step != Step::KeyboardExtra
                    || s.pending_keyboard
                        .is_some_and(|k| !s.choices.keyboards.contains(&k)))
                && (s.step != Step::Review || (s.account_confirmed && (!s.real()||s.preflight_ok)))
                && (s.step != Step::Account || (s.passwords_match&&(s.input_layout_available||s.password_len==0)))
                && (s.step != Step::Disk || !s.live || s.physical.is_some_and(|d|d.eligible())),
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
    if s.live {
        use crate::offline::Network;
        let known=s.readiness.as_ref();
        let (line,color)=if s.readiness_loading{(s.t("Проверяем готовность Live…","Перевіряємо готовність Live…","Checking Live readiness…"),sub)}
            else if known.is_some_and(|r|r.worker){(s.t("Служба установки готова","Служба встановлення готова","Installer service ready"),theme(s.dark,0x257a42,0xa7e0b5))}
            else{(s.t("Установка недоступна. Повторите проверку или попробуйте Live.","Встановлення недоступне. Повторіть перевірку або спробуйте Live.","Installer unavailable. Check again or try Live."),theme(s.dark,0xb84c42,0xf89c92))};
        centered(d,line,cx,416.+top,570.,12.,true,color);
        if let Some(r)=known{
            let network=match r.network{Network::Connected=>s.t("Сеть подключена","Мережа підключена","Network connected"),Network::Offline=>s.t("Без сети · offline","Без мережі · offline","Offline · optional"),Network::NoAdapter=>s.t("Нет сетевого адаптера","Немає мережевого адаптера","No network adapter"),Network::Unavailable=>s.t("Сеть не подтверждена","Мережу не підтверджено","Network unverified")};
            let audio=if r.audio{s.t("Звук готов","Звук готовий","Audio ready")}else{s.t("Звук не подтверждён","Звук не підтверджено","Audio unverified")};
            centered(d,&format!("{} · {}",network,audio),cx,438.+top,570.,11.,false,sub);
        }
    } else {
        centered(d,s.t("Добро пожаловать в мастер установки","Ласкаво просимо до майстра встановлення","Welcome to the installation assistant"),cx,416.+top,550.,13.,false,sub);
    }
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
        Step::Disk if s.live => (
            s.t("Диск установки","Диск встановлення","Installation disk"),
            s.t("Выберите накопитель для полной установки.","Оберіть накопичувач для повного встановлення.","Select a drive for a full installation."),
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
        Step::Failed if s.live => (
            s.t("Установка остановлена","Встановлення зупинено","Installation stopped"),
            if s.possibly_changed {s.t("Выбранный диск мог быть изменён. Установка не завершена.","Обраний диск міг бути змінений. Встановлення не завершено.","The selected drive may have changed. Installation is incomplete.")}
            else {s.t("Запись на диск не началась.","Запис на диск не почався.","No disk writes have begun.")},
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
            let _=detail; // Test field below shows actual selected XKB output.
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
        Step::Disk if s.live => {
            if s.disks.is_empty() {
                centered(&mut d, if s.disk_loading {s.t("Поиск накопителей…","Пошук накопичувачів…","Detecting drives…")} else if s.disk_error { s.t("Служба установщика недоступна. Обновите список.","Служба встановлювача недоступна. Оновіть список.","Installer service unavailable. Refresh the list.") } else { s.t("Накопители не обнаружены.","Накопичувачі не знайдено.","No drives detected.") },cx,275.+top,570.,15.,true,sub);
            }
            let (dx,_) = s.disk_column();
            let pages=s.disks.len().div_ceil(DISKS_PER_PAGE).max(1);
            d.text(&format!("{}/{}",s.disk_page+1,pages),dx+108.,410.+top,12.,false,sub);
            centered(&mut d,s.t("Все данные на выбранном диске будут удалены после подтверждения.","Усі дані на обраному диску буде видалено після підтвердження.","All data on the selected drive will be erased after confirmation."),cx,441.+top,570.,12.,true,theme(s.dark,0xb84c42,0xf89c92));
        }
        Step::Disk => {
            centered(&mut d,s.t("GPT / UEFI · EFI 512 МиБ · ext4","GPT / UEFI · EFI 512 МіБ · ext4","GPT / UEFI · EFI 512 MiB · ext4"),cx,394.+top,570.,13.,true,ink);
            centered(&mut d,s.t("Доступен только временный файл. Реальные диски защищены.","Доступний лише тимчасовий файл. Реальні диски захищено.","Only a temporary file is available. Real disks are protected."),cx,418.+top,570.,12.,false,sub);
        }
        Step::Account => {
            let labels = [
                s.t("Имя пользователя", "Ім’я користувача", "Username"),
                s.t("Имя компьютера", "Ім’я комп’ютера", "Computer name"),
                s.t("Пароль", "Пароль", "Password"),
                s.t("Повтор пароля","Повтор пароля","Repeat password"),
            ];
            for (i, label) in labels.into_iter().enumerate() {
                d.text(label, x, 218. + top + i as f32 * 37., 13., true, ink);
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
                    Box2::at(mx + i as f32 * (seg + 4.), 347. + top, seg, 5.),
                    2.5,
                    if i < s.password_strength as usize {
                        meter
                    } else {
                        edge
                    },
                );
            }
            d.text(text, mx, 365. + top, 12., true, meter);
            if !s.passwords_match{d.text(s.t("Пароли не совпадают","Паролі не збігаються","Passwords differ"),x,385.+top,11.,true,theme(s.dark,0xb84c42,0xf89c92));}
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
            let mut labels = vec![
                (
                    s.t("Система", "Система", "System"),
                    "Veyra OS / Arch Linux".into(),
                ),
                (s.t("Диск", "Диск", "Disk"), if s.real(){s.physical.map(|d|format!("{} · {} {}",d.label(),d.partitions,s.t("разд.","розд.","parts"))).unwrap_or_default()}else{"Virtual 24 GiB · GPT".into()}),
                ("EFI / root", if s.real(){s.physical.map(|d|format!("1 GiB FAT32 / {:.1} GiB ext4",d.bytes as f64/veyra_installer::GIB as f64-1.)).unwrap_or_default()}else{"512 MiB FAT32 / ext4".into()}),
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
            if s.real(){let details=match s.partition_summary{Some("empty")=>s.t("Нет разделов","Немає розділів","No partitions"),Some(d)=>d,None=>"…"};labels.insert(2,(s.t("Сейчас","Зараз","Current"),details.to_owned()));}
            d.fill(Box2::at(x, 195. + top, cw, 196.), 12., card);
            for (i, (key, val)) in labels.iter().enumerate() {
                let y = 208. + top + i as f32 * if s.real(){19.}else{21.};
                d.text(key, x + 14., y, 12., false, sub);
                let mut text=val.clone();let limit=cw-140.;while !text.is_empty()&&d.measure(&text,11.,false)>limit-8.{text.pop();}
                if text.len()<val.len(){text.push('…');}
                let at = (x + cw - 14. - d.measure(&text, 11., false)).max(x + 125.);
                d.text(&text, at, y, 11., false, ink);
                if i < labels.len() - 1 {
                    d.fill(Box2::at(x + 12., y + 7., cw - 24., 1.), 0., edge);
                }
            }
            if s.real(){
                let status=if s.preflight_loading {s.t("Проверка образа и условий…","Перевірка образу й умов…","Checking payload and requirements…")}
                    else if s.preflight_ok {s.t("Предварительная проверка пройдена","Попередню перевірку пройдено","Preflight passed")}
                    else {s.t("Проверка не пройдена. Проверьте параметры.","Перевірку не пройдено. Перевірте параметри.","Preflight failed. Check settings.")};
                let text=s.preflight_error.unwrap_or(status);
                centered(&mut d,text,cx,398.+top,570.,10.5,false,if s.preflight_error.is_some(){theme(s.dark,0xb84c42,0xf89c92)}else{sub});
            }
        }
        Step::Installing | Step::Done => {
            let done = s.step == Step::Done;
            let phases:&[Phase]=if s.real(){&Phase::LIVE}else{&Phase::ALL};
            let progress=s.phase.and_then(|p|phases.iter().position(|&a|a==p)).unwrap_or(0);
            let labels:Vec<&str>=phases.iter().map(|p|match p{
                Phase::Preflight=>s.t("Проверка условий и образа","Перевірка умов та образу","Preflight and payload"),
                Phase::Partition=>s.t("Таблица разделов GPT","Таблиця розділів GPT","GPT partition table"),
                Phase::Filesystems=>s.t("Файловые системы FAT32 / ext4","Файлові системи FAT32 / ext4","FAT32 / ext4 filesystems"),
                Phase::Fixture=>s.t("Тестовые данные и сборка образа","Тестові дані й образ","Test data and image assembly"),
                Phase::Copy=>s.t("Копирование системы","Копіювання системи","Copy system"),
                Phase::Configure=>s.t("Настройка системы и загрузчика","Налаштування системи й завантажувача","Configure system and bootloader"),
                Phase::Verify=>s.t("Независимая проверка","Незалежна перевірка","Independent verification"),
            }).collect();
            let ratio=if done{1.}else{progress as f32/phases.len() as f32};
            d.fill(Box2::at(x, 213. + top, cw, 7.), 3.5, edge);
            d.fill(Box2::at(x, 213. + top, cw * ratio, 7.), 3.5, accent);
            for (i, label) in labels.iter().enumerate() {
                let y = 245. + top + i as f32 * if s.real(){27.}else{34.};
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
            if s.real() && done {
                let message=if let Some(error)=s.error{error}else{match s.boot_entry{Some(true)=>s.t("Запись UEFI создана, порядок загрузки не изменён.","Запис UEFI створено, порядок завантаження не змінено.","UEFI entry created; boot order unchanged."),_=>s.t("Резервный EFI-загрузчик готов. Выберите установленный диск в меню UEFI.","Резервний EFI-завантажувач готовий. Оберіть встановлений диск у меню UEFI.","Fallback EFI ready. Select the installed disk in UEFI menu.")}};
                centered(&mut d,message,cx,409.+top,570.,12.,false,sub);
            }
            else {centered(&mut d,if s.real(){s.t("Автономная установка без сети.","Автономне встановлення без мережі.","Offline installation without network.")}else{s.t("Это ещё не загрузочная ОС: системные файлы и загрузчик будут добавлены в ISO.","Це ще не завантажувальна ОС: системні файли й завантажувач буде додано до ISO.","Not a bootable OS yet: the system payload and boot loader will be added with the ISO.")},cx,409.+top,cw,12.,false,sub);}
        }
        Step::Failed => {wrap(
            &mut d,
            s.error.unwrap_or("Unknown error"),
            x,
            231. + top,
            cw,
            13.,
            ink,
        );if s.live{centered(&mut d,"/run/veyra-install/install.log",cx,409.+top,570.,12.,false,sub);}},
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
            Action::PhysicalDisk(i) => s.disks.get(i).is_some_and(|d|s.physical==Some(d)),
            Action::Confirm => s.choices.confirmed,
            _ => false,
        };
        match item.action {
            Action::Back
            | Action::Next
            | Action::Finish
            | Action::TryLive
            | Action::AddKeyboard
            | Action::RemoveKeyboard(_)
            | Action::DiskPagePrev
            | Action::DiskPageNext
            | Action::RefreshDisks | Action::RefreshReadiness | Action::RetryPreflight | Action::ReturnToDisks | Action::Restart | Action::CyclePasswordLayout => {
                let primary = matches!(
                    item.action,
                    Action::Next | Action::Finish | Action::AddKeyboard | Action::Restart | Action::RetryPreflight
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
                    Action::DiskPagePrev => "‹",
                    Action::DiskPageNext => "›",
                    Action::RefreshDisks => s.t("Обновить", "Оновити", "Refresh"),
                    Action::RefreshReadiness => s.t("Проверить","Перевірити","Check again"),
                    Action::RetryPreflight => s.t("Повторить проверку","Повторити перевірку","Retry preflight"),
                    Action::ReturnToDisks => s.t("К выбору диска","До вибору диска","Select disk again"),
                    Action::CyclePasswordLayout=>s.choices.login_keyboard().name(),
                    Action::Restart => if s.restart_pending{s.t("Перезагрузка…","Перезавантаження…","Restarting…")}else{s.t("Перезагрузить","Перезавантажити","Restart")},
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
                    Action::Next if s.step == Step::Review && s.real() => s.t("Стереть и установить","Стерти й встановити","Erase and install"),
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
            Action::Username | Action::Hostname | Action::Password | Action::PasswordRepeat | Action::LayoutTest => {
                d.fill(r, 8., if focus { accent } else { edge });
                d.fill(r.inset(1.5), 7., card);
                // Only masked bullet counts reach the renderer, never the secret.
                let full = match item.action {
                    Action::Username => s.choices.username.clone(),
                    Action::Hostname => s.choices.hostname.clone(),
                    Action::Password => "•".repeat(s.password_len),
                    Action::PasswordRepeat=>"•".repeat(s.repeat_len),
                    Action::LayoutTest=>s.test_text.to_owned(),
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
                if item.action==Action::LayoutTest && visible.is_empty(){d.text(s.t("Проверьте раскладку здесь","Перевірте розкладку тут","Test keyboard here"),r.x+11.,r.y+17.,12.,false,sub);}
                else if matches!(item.action,Action::Password|Action::PasswordRepeat) && visible.is_empty() && !focus {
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
                    if s.real() { s.t("Подтверждаю полное стирание всех разделов и данных выбранного диска.","Підтверджую повне стирання всіх розділів і даних обраного диска.","I confirm erasing all partitions and data on the selected drive.") } else { s.t(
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
            Action::PhysicalDisk(i) => {
                let disk=&s.disks[i];
                d.fill(r,8.,if selected { accent } else { edge });
                d.fill(r.inset(if selected {2.}else{1.}),7.,if selected || hover&&item.enabled {sel}else{card});
                let status=match disk.status.as_str(){
                    "ready"=>s.t("Можно стереть","Можна стерти","Erase available"),
                    "usb"=>s.t("USB защищён","USB захищено","USB protected"),
                    "active"=>s.t("Активный диск","Активний диск","Active drive"),
                    "size"=>s.t("Недопустимый размер","Недопустимий розмір","Unsupported size"),
                    "identity"=>s.t("Нет идентификатора","Немає ідентифікатора","No stable identity"),
                    "signature"=>s.t("Неясная разметка","Неясна розмітка","Ambiguous signatures"),
                    "unsupported"=>s.t("Не поддерживается","Не підтримується","Unsupported"),
                    _=>s.t("Защищён","Захищено","Protected"),
                };
                let meta=format!("{} · {} {}",disk.label(),disk.partitions,s.t("разд.","розд.","partitions"));
                let model=words(&d,&disk.model,13.,r.w-210.,true).into_iter().next().unwrap_or_default();
                d.text(&model,r.x+13.,r.y+16.,13.,true,if item.enabled {ink}else{sub});
                d.text(&meta,r.x+13.,r.y+32.,11.,false,sub);
                d.text(status,r.x+r.w-13.-d.measure(status,11.,false),r.y+25.,11.,false,if item.enabled {accent}else{sub});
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
        let status = if s.live {s.t("Установка системы","Встановлення системи","System installation")}else{s.t("Тестовый режим", "Тестовий режим", "Rehearsal mode")};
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
            if s.live {s.t("Live · Установка только после подтверждения","Live · Встановлення лише після підтвердження","Live · Installation requires confirmation")}else{s.t("Тестовый режим · Диски ПК защищены","Тестовий режим · Диски ПК захищено","Rehearsal mode · Host disks protected")},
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
    fn live_inventory_never_falls_back_to_demo_and_pages_protected_drives() {
        use crate::offline::Candidate;
        let mut disks=vec![Candidate::parse("DISK sda 8039464960 2 usb 555342 -").unwrap()];
        for (i,name) in ["vda","vdb","vdc","vdd","vde"].into_iter().enumerate() {
            disks.push(Candidate::parse(&format!("DISK {name} 25769803776 1 ready 535344 {:064x}",i+1)).unwrap());
        }
        let mut c=Choices::default();
        let mut scene=Scene{choices:&c,physical:None,live:true,disks:&disks,disk_error:false,readiness:None,readiness_loading:false,disk_loading:false,preflight_loading:false,preflight_ok:false,partition_summary:None,preflight_error:None,possibly_changed:false,boot_entry:None,restart_pending:false,disk_page:0,step:Step::Disk,phase:None,error:None,dark:false,size:(660,520),scale:1,active:true,maximized:false,select_all:false,password_len:0,repeat_len:0,passwords_match:true,test_text:"",input_layout_available:true,password_strength:0,pending_keyboard:None,account_confirmed:false,hover:None,focus:None,chrome:None};
        let fonts=Fonts::load().unwrap();
        for (dark,scale) in [(false,1),(true,2)] {
            scene.dark=dark;scene.scale=scale;
            let frame=render(&scene,&fonts).expect("live disk list renders");
            assert_eq!(frame.width(),scene.size.0*scale);
            assert_eq!(frame.height(),scene.size.1*scale);
        }
        let targets1=targets(&scene);
        assert!(!targets1.iter().any(|t|matches!(t.action,Action::Disk(_))));
        assert!(!targets1.iter().find(|t|t.action==Action::PhysicalDisk(0)).unwrap().enabled);
        assert!(targets1.iter().find(|t|t.action==Action::DiskPageNext).unwrap().enabled);
        assert!(!targets1.iter().find(|t|t.action==Action::Next).unwrap().enabled);
        scene.disk_page=1;
        assert_eq!(targets(&scene).iter().filter(|t|matches!(t.action,Action::PhysicalDisk(_))).count(),2);
        scene.disks=&[];scene.disk_page=0;scene.disk_error=true;
        assert!(!targets(&scene).iter().any(|t|matches!(t.action,Action::Disk(_)|Action::PhysicalDisk(_))));
        assert!(!targets(&scene).iter().find(|t|t.action==Action::Next).unwrap().enabled);
        drop(scene);
        c.disk=Some(Disk::Physical);
        assert!(Step::Disk.next(&c).is_some());
    }
    #[test]
    fn live_welcome_ready_gates_install_not_try_or_offline() {
        use crate::offline::{Readiness,Network};
        let c=Choices::default();let mut scene=Scene{choices:&c,physical:None,live:true,disks:&[],disk_error:false,readiness:None,readiness_loading:true,disk_loading:false,preflight_loading:false,preflight_ok:false,partition_summary:None,preflight_error:None,possibly_changed:false,boot_entry:None,restart_pending:false,disk_page:0,step:Step::Splash,phase:None,error:None,dark:false,size:(660,520),scale:1,active:true,maximized:false,select_all:false,password_len:0,repeat_len:0,passwords_match:true,test_text:"",input_layout_available:true,password_strength:0,pending_keyboard:None,account_confirmed:false,hover:None,focus:None,chrome:None};
        let enabled=|s:&Scene<'_>,a|targets(s).iter().find(|t|t.action==a).unwrap().enabled;
        assert!(!enabled(&scene,Action::Next));assert!(enabled(&scene,Action::TryLive));assert!(!enabled(&scene,Action::RefreshReadiness));
        let unavailable=Readiness{worker:false,network:Network::Unavailable,audio:false};scene.readiness=Some(&unavailable);scene.readiness_loading=false;
        assert!(!enabled(&scene,Action::Next));assert!(enabled(&scene,Action::RefreshReadiness));
        let offline=Readiness{worker:true,network:Network::NoAdapter,audio:false};scene.readiness=Some(&offline);assert!(enabled(&scene,Action::Next));
        let fonts=Fonts::load().unwrap();for scale in [1,2]{for dark in [false,true]{scene.scale=scale;scene.dark=dark;assert!(render(&scene,&fonts).is_some());}}
        scene.live=false;scene.readiness=None;assert!(enabled(&scene,Action::Next));
    }
    #[test]
    fn review_gates_formatting_and_failure_is_truthful_both_languages() {
        use crate::offline::Candidate;
        let disk=Candidate::parse(&format!("DISK vda 25769803776 3 ready 535344 {}","a".repeat(64))).unwrap();
        let mut choices=Choices{disk:Some(Disk::Physical),confirmed:true,..Default::default()};
        for language in Language::ALL {choices.language=language;
            let mut scene=Scene{choices:&choices,physical:Some(&disk),live:true,disks:&[],disk_error:false,readiness:None,readiness_loading:false,disk_loading:false,preflight_loading:true,preflight_ok:false,partition_summary:None,preflight_error:None,possibly_changed:false,boot_entry:None,restart_pending:false,disk_page:0,step:Step::Review,phase:None,error:None,dark:false,size:BASE,scale:1,active:true,maximized:false,select_all:false,password_len:0,repeat_len:0,passwords_match:true,test_text:"",input_layout_available:true,password_strength:0,pending_keyboard:None,account_confirmed:true,hover:None,focus:None,chrome:None};
            assert!(targets(&scene).iter().filter(|t|matches!(t.action,Action::Next|Action::Confirm)).all(|t|!t.enabled));
            scene.preflight_loading=false;scene.preflight_ok=true;scene.partition_summary=Some("1: ext4 24.0 GiB");
            assert!(targets(&scene).iter().filter(|t|matches!(t.action,Action::Next|Action::Confirm)).all(|t|t.enabled));
            scene.step=Step::Failed;scene.possibly_changed=false;let safe=label(&scene).1;scene.possibly_changed=true;let changed=label(&scene).1;assert_ne!(safe,changed);
            let fonts=Fonts::load().unwrap();for scale in [1,2]{for dark in [false,true]{scene.scale=scale;scene.dark=dark;assert!(render(&scene,&fonts).is_some());}}
            scene.step=Step::Account;scene.passwords_match=false;assert!(!targets(&scene).iter().find(|t|t.action==Action::Next).unwrap().enabled);
        }
    }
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
                    live: false,
                    disks: &[],
                    disk_error: false,
                    readiness:None,readiness_loading:false,
                    disk_loading:false,preflight_loading:false,preflight_ok:false,partition_summary:None,preflight_error:None,possibly_changed:false,boot_entry:None,restart_pending:false,
                    disk_page: 0,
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
                    repeat_len:0,passwords_match:true,test_text:"",input_layout_available:true,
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
