//! Native Settings system pages. V41 controls use measured shared artwork.
//! Live controls only emit bounded broker intents; readback is authoritative.
use crate::{
    battery_chart, display_arrangement as arrangement,
    control_client::{ControlHit, ControlTarget, DeviceDirection, DeviceKey},
    hardware_data::{Availability, BatteryState},
    network_data::{BluetoothState, WifiState},
    view::{self, Glyph, Hit, Page, Scene, SliderGlyph},
};
use veyra_ui::{
    Box2, ChromePalette, Fonts, Icon, Ink, Painter, TextWeight,
    controls::{self, SliderGeometry},
    display_ipc::{DisplayMode, DisplayRequest, DisplayStatus},
    network_ipc::{BluetoothAction, RadioAction, RadioKind, RadioState, WifiAction, WifiSecurity},
    rgb, theme_color,
};

const UNAVAILABLE: &str = "Недоступно";

#[derive(Clone, Copy)]
enum Art {
    None,
    Page(Page),
    Symbol(Glyph),
}
#[derive(Clone)]
enum Value {
    Text(String),
    Toggle(Option<bool>, String),
    Range(Option<u16>, SliderGlyph, String, ControlTarget),
    Mute(Option<bool>, DeviceDirection, String),
    Device(DeviceDirection, DeviceKey, bool),
    SoundDirection,
    TableHeader,
    RadioRow {
        action: Option<RadioAction>,
        button: &'static str,
        secure: bool,
        signal: Option<u8>,
        connected: bool,
    },
    DisplaySelect(u32,bool),
    DisplayAction { request: DisplayRequest, button: &'static str },
    Link(Page),
}
struct RadioRowStatus {
    secure: bool,
    signal: Option<u8>,
    connected: bool,
}
#[derive(Clone)]
struct Row {
    title: String,
    sub: Option<String>,
    art: Art,
    value: Value,
    height: f32,
    strong: bool,
}
impl Row {
    fn text(title: impl Into<String>, value: impl Into<String>, h: f32) -> Self {
        Self {
            title: title.into(),
            sub: None,
            art: Art::None,
            value: Value::Text(value.into()),
            height: h,
            strong: true,
        }
    }
    fn with_art(mut self, art: Art) -> Self {
        self.art = art;
        self
    }
    fn link(page: Page) -> Self {
        Self {
            title: page.title().into(),
            sub: None,
            art: Art::Page(page),
            value: Value::Link(page),
            height: 38.,
            strong: false,
        }
    }
    fn toggle(page: Page, sub: String, state: Option<bool>, fallback: String) -> Self {
        Self {
            title: page.title().into(),
            sub: Some(sub),
            art: Art::Page(page),
            value: Value::Toggle(state, fallback),
            height: 48.,
            strong: true,
        }
    }
    fn range(
        title: &str,
        value: Option<u16>,
        symbol: SliderGlyph,
        fallback: String,
        target: ControlTarget,
    ) -> Self {
        Self {
            title: title.into(),
            sub: None,
            art: Art::None,
            value: Value::Range(value, symbol, fallback, target),
            height: if target == ControlTarget::Brightness {
                36.
            } else {
                34.
            },
            strong: false,
        }
    }
    fn mute(
        title: &str,
        value: Option<bool>,
        direction: DeviceDirection,
        fallback: String,
    ) -> Self {
        let mut row = Self::text(title, "", 26.);
        row.strong = false;
        row.value = Value::Mute(value, direction, fallback);
        row
    }
    fn sound_direction() -> Self {
        let mut row = Self::text("", "", 44.);
        row.value = Value::SoundDirection;
        row
    }
    fn radio(
        title: &str,
        sub: String,
        page: Page,
        action: Option<RadioAction>,
        button: &'static str,
        height: f32,
        status: RadioRowStatus,
    ) -> Self {
        let RadioRowStatus {
            secure,
            signal,
            connected,
        } = status;
        Self {
            title: title.into(),
            sub: Some(sub),
            art: if page == Page::Wifi {
                Art::None
            } else {
                Art::Symbol(Glyph::Bluetooth)
            },
            value: Value::RadioRow {
                action,
                button,
                secure,
                signal,
                connected,
            },
            height,
            strong: false,
        }
    }
    fn display_action(title: impl Into<String>, request: DisplayRequest, button: &'static str) -> Self {
        let mut row=Self::text(title,"",38.);
        row.strong=false;
        row.value=Value::DisplayAction {request,button};
        row
    }
    fn table_header() -> Self {
        let mut row = Self::text("Имя", "", 28.);
        row.value = Value::TableHeader;
        row
    }
    fn device(name: &str, direction: DeviceDirection, token: DeviceKey, selected: bool) -> Self {
        let mut row = Self::text(name, "", 24.);
        row.strong = false;
        row.value = Value::Device(direction, token, selected);
        row
    }
}
enum Block {
    Hero,
    Group(Vec<Row>),
    NativeGroup(Vec<Row>),
    NativeHeading(String),
    Section(String, bool),
    RadioSection(String, RadioAction, &'static str),
    History(f32),
    Arrangement,
    Hint(String),
    Status(String),
    Gap(f32),
}
fn val(value: Option<&str>) -> String {
    value
        .filter(|s| !s.is_empty())
        .unwrap_or(UNAVAILABLE)
        .to_owned()
}
fn percent(value: Option<u16>) -> String {
    value.map_or_else(|| UNAVAILABLE.into(), |x| format!("{x}%"))
}
fn availability(value: Availability, absent: &str) -> String {
    match value {
        Availability::Unavailable => UNAVAILABLE.into(),
        Availability::Absent => absent.into(),
        Availability::Present => "Данные недоступны".into(),
    }
}

fn wifi_state(state: WifiState) -> &'static str {
    match state {
        WifiState::Connected => "Подключено",
        WifiState::Connecting => "Подключение",
        WifiState::Disconnected => "Не подключено",
        WifiState::Disabled => "Выключен",
        WifiState::HardwareBlocked => "Заблокирован устройством",
        WifiState::NoAdapter => "Нет адаптера",
        WifiState::Unavailable => "Адаптер недоступен",
        WifiState::Unknown | WifiState::ServiceUnavailable => UNAVAILABLE,
    }
}
fn bluetooth_state(state: BluetoothState) -> &'static str {
    match state {
        BluetoothState::On => "Включён",
        BluetoothState::Off => "Выключен",
        BluetoothState::Mixed => "Разное состояние адаптеров",
        BluetoothState::NoAdapter => "Нет адаптера",
        BluetoothState::Unknown | BluetoothState::ServiceUnavailable => UNAVAILABLE,
    }
}
fn battery_state(state: Option<BatteryState>) -> &'static str {
    match state {
        Some(BatteryState::Charging) => "Заряжается",
        Some(BatteryState::Discharging) => "Разряжается",
        Some(BatteryState::Full) => "Полностью заряжен",
        Some(BatteryState::NotCharging) => "Не заряжается",
        Some(BatteryState::Empty) => "Разряжен",
        Some(BatteryState::PendingCharge) => "Ожидает зарядки",
        Some(BatteryState::PendingDischarge) => "Ожидает разрядки",
        Some(BatteryState::Unknown) | None => UNAVAILABLE,
    }
}
fn radio_state(state: RadioState) -> &'static str {
    match state {
        RadioState::Connected => "Подключено",
        RadioState::Connecting => "Подключение",
        RadioState::Disconnected => "Не подключено",
        RadioState::Disabled => "Выключен",
        RadioState::HardwareBlocked => "Заблокирован устройством",
        RadioState::NoAdapter => "Нет адаптера",
        RadioState::ServiceUnavailable | RadioState::Unknown => UNAVAILABLE,
    }
}
fn radio_power(page: Page, on: bool) -> Option<RadioAction> {
    match page {
        Page::Wifi => Some(RadioAction::Wifi(WifiAction::Power(!on))),
        Page::Bluetooth => Some(RadioAction::Bluetooth(BluetoothAction::Power(!on))),
        _ => None,
    }
}
fn radio_has_action(scene: &Scene<'_>, page: Page) -> bool {
    let radio = &scene.control.radio;
    let allowed = |a| scene.control.can_radio(a);
    match page {
        Page::Wifi => {
            let w = &radio.wifi;
            w.enabled
                .and_then(|v| radio_power(page, v))
                .is_some_and(allowed)
                || allowed(RadioAction::Wifi(WifiAction::Scan))
                || allowed(RadioAction::Wifi(WifiAction::Disconnect))
                || w.networks.as_ref().is_some_and(|rows| {
                    rows.iter()
                        .any(|d| allowed(RadioAction::Wifi(WifiAction::Join(d.key))))
                })
        }
        Page::Bluetooth => {
            let b = &radio.bluetooth;
            b.enabled
                .and_then(|v| radio_power(page, v))
                .is_some_and(allowed)
                || allowed(RadioAction::Bluetooth(BluetoothAction::Scan))
                || b.devices.as_ref().is_some_and(|rows| {
                    rows.iter().any(|d| {
                        [
                            BluetoothAction::Pair(d.key),
                            BluetoothAction::Connect(d.key),
                            BluetoothAction::Disconnect(d.key),
                        ]
                        .into_iter()
                        .any(|a| allowed(RadioAction::Bluetooth(a)))
                    })
                })
        }
        _ => false,
    }
}
fn radio_note(scene: &Scene<'_>, page: Page) -> String {
    let radio = &scene.control.radio;
    if radio.failed.is_some() {
        return "Не удалось подтвердить изменение. Показано последнее подтверждённое состояние."
            .into();
    }
    if let Some(kind) = radio.pending {
        return match kind {
            RadioKind::WifiScan => "Поиск сетей… Показан последний подтверждённый список.",
            RadioKind::BluetoothScan => "Поиск устройств… Показан последний подтверждённый список.",
            RadioKind::BluetoothPair => "Сопряжение… Дождитесь подтверждения.",
            _ => "Применение… Показано последнее подтверждённое состояние.",
        }
        .into();
    }
    if !scene.control.connected {
        return "Показано последнее подтверждённое состояние. Управление пока недоступно.".into();
    }
    if !radio_has_action(scene, page) {
        return "Управление в этом сеансе недоступно. Показаны только полученные сведения.".into();
    }
    match page {
        Page::Wifi => "Для поиска новых сетей нажмите «Найти сети».".into(),
        Page::Bluetooth => "Для поиска устройств рядом нажмите «Найти».".into(),
        _ => String::new(),
    }
}
fn live_wifi_blocks(scene: &Scene<'_>) -> Vec<Block> {
    let wifi = &scene.control.radio.wifi;
    let state = radio_state(wifi.state);
    let current = wifi.networks.as_ref().and_then(|rows| {
        rows.iter()
            .find(|d| d.active && Some(d.key) == wifi.current)
    });
    let mut primary = vec![Row::toggle(
        Page::Wifi,
        if current.is_some() {
            "Беспроводная сеть".into()
        } else {
            state.to_owned()
        },
        wifi.enabled,
        state.into(),
    )];
    let mut known = Vec::new();
    let mut other = Vec::new();
    if let Some(networks) = &wifi.networks {
        for n in networks {
            let signal = n.signal.map(|s| format!(" · {s}%")).unwrap_or_default();
            let is_current = current.is_some_and(|c| c.key == n.key);
            let (meta, action, button) = if is_current {
                (
                    "Подключено",
                    Some(RadioAction::Wifi(WifiAction::Disconnect)),
                    "Отключить…",
                )
            } else if n.active {
                ("Подключено", None, "")
            } else if !n.joinable {
                ("Подключение недоступно", None, "")
            } else if n.saved {
                (
                    "Известная сеть",
                    Some(RadioAction::Wifi(WifiAction::Join(n.key))),
                    "Подключить",
                )
            } else {
                match n.security {
                    WifiSecurity::Open => (
                        "Открытая сеть",
                        Some(RadioAction::Wifi(WifiAction::Join(n.key))),
                        "Подключить",
                    ),
                    WifiSecurity::Personal => (
                        "Защищённая сеть",
                        Some(RadioAction::Wifi(WifiAction::Join(n.key))),
                        "Подключить…",
                    ),
                    WifiSecurity::Unsupported => ("Не поддерживается", None, ""),
                }
            };
            let row = Row::radio(
                &n.label,
                format!("{meta}{signal}"),
                Page::Wifi,
                action,
                button,
                if is_current { 46. } else { 39. },
                RadioRowStatus {
                    secure: n.security == WifiSecurity::Personal,
                    signal: n.signal,
                    connected: n.active,
                },
            );
            if is_current {
                primary.push(row);
            } else if n.saved {
                known.push(row);
            } else {
                other.push(row);
            }
        }
    }
    // Keep the verified active connection in the masthead card. Saved
    // and newly discovered networks share separate cards, as in macOS
    // 27.2.1. Do not invent the Mac's Details menu/privacy warning.
    let mut blocks = vec![Block::Group(primary)];
    if !known.is_empty() {
        blocks.extend([
            Block::Gap(15.),
            Block::NativeHeading("Известные сети".into()),
            Block::Group(known),
        ]);
    }
    if other.is_empty() {
        other.push(Row::text(
            if wifi.networks.is_some() {
                "Нет других доступных сетей"
            } else {
                "Сети недоступны"
            },
            "",
            39.,
        ));
    }
    blocks.extend([
        Block::Gap(15.),
        Block::RadioSection(
            "Другие сети".into(),
            RadioAction::Wifi(WifiAction::Scan),
            "Найти сети",
        ),
        Block::Group(other),
        Block::Gap(10.),
        Block::Hint(radio_note(scene, Page::Wifi)),
    ]);
    blocks
}
fn live_bluetooth_blocks(scene: &Scene<'_>) -> Vec<Block> {
    let bt = &scene.control.radio.bluetooth;
    let state = radio_state(bt.state);
    let mut known = Vec::new();
    let mut nearby = Vec::new();
    if let Some(rows) = &bt.devices {
        for d in rows {
            let (meta, action, button) = if d.connected {
                (
                    "Подключено",
                    Some(RadioAction::Bluetooth(BluetoothAction::Disconnect(d.key))),
                    "Отключить…",
                )
            } else if d.paired {
                (
                    "Сопряжено",
                    Some(RadioAction::Bluetooth(BluetoothAction::Connect(d.key))),
                    "Подключить",
                )
            } else if d.pairable {
                (
                    "Доступно для сопряжения",
                    Some(RadioAction::Bluetooth(BluetoothAction::Pair(d.key))),
                    "Сопряжение…",
                )
            } else {
                ("Сопряжение недоступно", None, "")
            };
            let row = Row::radio(
                &d.label,
                meta.into(),
                Page::Bluetooth,
                action,
                button,
                50.,
                RadioRowStatus {
                    secure: false,
                    signal: None,
                    connected: d.connected,
                },
            );
            if d.paired || d.connected {
                known.push(row)
            } else {
                nearby.push(row)
            }
        }
    }
    if known.is_empty() {
        known.push(Row::text(
            "Устройства",
            if bt.devices.is_some() {
                "Нет сопряжённых"
            } else {
                UNAVAILABLE
            },
            39.,
        ));
    }
    if nearby.is_empty() {
        nearby.push(Row::text(
            "Устройства",
            if bt.devices.is_some() {
                "Нет обнаруженных"
            } else {
                UNAVAILABLE
            },
            39.,
        ));
    }
    vec![
        Block::Group(vec![Row::toggle(
            Page::Bluetooth,
            state.into(),
            bt.enabled,
            state.into(),
        )]),
        Block::Gap(10.),
        Block::Section("Мои устройства".into(), true),
        Block::Gap(5.),
        Block::Group(known),
        Block::Gap(10.),
        Block::RadioSection(
            "Устройства рядом".into(),
            RadioAction::Bluetooth(BluetoothAction::Scan),
            "Найти",
        ),
        Block::Group(nearby),
        Block::Gap(10.),
        Block::Hint(radio_note(scene, Page::Bluetooth)),
    ]
}
/// Original macOS sliders have no transient status row during a normal drag.
/// Only genuinely amplified readback needs a textual exception, because the
/// displayed slider intentionally stops at 100. This stays in the fixed footer.
fn amplified_readback(scene: &Scene<'_>) -> Option<String> {
    if scene.page != Page::Sound {
        return None;
    }
    let endpoint = match scene.sound_direction {
        DeviceDirection::Output => scene.system.hardware.audio.output.as_ref(),
        DeviceDirection::Input => scene.system.hardware.audio.input.as_ref(),
    }?;
    let value = endpoint.volume_percent?;
    (value > 100).then(|| format!("Подтверждено: {value}% · Усиление"))
}
/// Footer reflects the actual authenticated capabilities of this page, not
/// every Settings page's former read-only probe. Normal slider interaction
/// remains visually silent like the original; exceptional status uses this
/// fixed-height footer without shifting the controls.
fn refresh_status(scene: &Scene<'_>) -> &'static str {
    if matches!(scene.page, Page::Wifi | Page::Bluetooth) && scene.control.radio_authoritative {
        let radio = &scene.control.radio;
        if radio.failed.is_some() {
            return "Состояние не подтверждено";
        }
        if radio.pending.is_some() {
            return "Применение…";
        }
        if !scene.control.connected {
            return "Последнее подтверждённое состояние";
        }
        let observed = match scene.page {
            Page::Wifi => radio.wifi.enabled.is_some() || radio.wifi.networks.is_some(),
            Page::Bluetooth => {
                radio.bluetooth.enabled.is_some() || radio.bluetooth.devices.is_some()
            }
            _ => false,
        };
        return if radio_has_action(scene, scene.page) || observed {
            ""
        } else {
            "Данные недоступны"
        };
    }
    let control_page = matches!(scene.page, Page::Sound | Page::Display);
    if control_page {
        if scene.control.failed {
            return "Состояние не подтверждено";
        }
        if scene.control.drag.is_some() || scene.control.pending.is_some() || scene.control.busy {
            return "";
        }
        let capable = match scene.page {
            Page::Sound => {
                let endpoint = scene.control.endpoint(scene.sound_direction);
                endpoint.volume_writable || endpoint.mute_writable || endpoint.device_writable
            }
            Page::Display => scene.control.brightness_writable,
            _ => false,
        };
        if scene.control.connected && capable {
            return "";
        }
    }
    if scene.system.loading && !scene.system.refreshed {
        "Получение сведений…"
    } else if scene.system.refreshed || (control_page && scene.control.connected) {
        ""
    } else {
        "Данные недоступны"
    }
}
fn mode_label(mode: &DisplayMode) -> String {
    if mode.refresh_mhz==0 {return format!("{} × {} · Частота неизвестна",mode.width,mode.height);}
    let rate=if mode.refresh_mhz%1000==0 {format!("{}",mode.refresh_mhz/1000)}
        else {format!("{:.2}",f64::from(mode.refresh_mhz)/1000.)};
    format!("{} × {} · {rate} Гц",mode.width,mode.height)
}
fn display_blocks(scene:&Scene<'_>)->Option<Vec<Block>> {
    let display=&scene.control.display;
    let catalog=display.catalog.as_ref()?;
    let current=catalog.current;
    let mut blocks=Vec::new();
    if let Some(trial)=display.trial.as_ref() {
        blocks.push(Block::NativeHeading("Подтвердить изменения".into()));
        blocks.push(Block::NativeGroup(vec![
            Row::text("Автоматический возврат",format!("{} сек.",trial.seconds),38.),
            Row::display_action("Новые параметры",DisplayRequest::Keep{token:trial.token},"Оставить"),
            Row::display_action("Прежние параметры",DisplayRequest::Revert{token:trial.token},"Вернуть"),
        ]));
        blocks.push(Block::Hint("Если изображение пропало, ничего не нажимайте. Прежние настройки вернутся автоматически.".into()));
        blocks.push(Block::Gap(10.));
    } else {
        let status=match display.status {
            DisplayStatus::Confirmed=>Some("Параметры подтверждены"),
            DisplayStatus::Reverted=>Some("Прежние параметры восстановлены"),
            DisplayStatus::Failed=>Some("Не удалось применить параметры"),
            DisplayStatus::Unavailable=>Some("Управление дисплеями недоступно"),
            _=>None,
        };
        if let Some(status)=status {
            blocks.push(Block::Hint(status.into()));
            blocks.push(Block::Gap(8.));
        }
    }
    if catalog.layout.is_some() {
        blocks.push(Block::NativeHeading("Расположение дисплеев".into()));
        blocks.push(Block::Arrangement);
        blocks.push(Block::Hint(if catalog.extended {"Выберите экран. Перетащите его к соседнему экрану, чтобы изменить расположение."} else {"Выберите экран, чтобы изменить его параметры."}.into()));
        blocks.push(Block::Gap(8.));
    }
    blocks.push(Block::NativeHeading("Подключённые дисплеи".into()));
    let heads=catalog.heads.iter().map(|head|{
        let role=if head.primary&&head.active {"Основной"}
            else if head.active&&head.current.is_some()&&catalog.extended {"Расширение"}
            else if head.active&&head.current.is_some()&&current.is_some()&&catalog.heads.iter().any(|h|h.primary&&h.active) {"Дублирование"}
            else if head.active {"Активен"}
            else if catalog.writable {"Не используется"}
            else {"Подключён"};
        let mode=head.current.and_then(|id|head.modes.iter().find(|m|m.id==id))
            .map_or_else(||"Текущий режим неизвестен".into(),mode_label);
        let mut row=Row::text(head.label.clone(),role,48.);
        row.art=Art::Page(Page::Display);
        row.sub=Some(mode);
        if catalog.layout.is_some() && head.active && catalog.writable {
            let selected=arrangement::selected(catalog,scene.display_selected).is_some_and(|p|p.config.output==head.id);
            row.sub=Some(format!("{role} · {}",row.sub.as_deref().unwrap_or("")));
            row.value=Value::DisplaySelect(head.id,selected);
        }
        row
    }).collect::<Vec<_>>();
    blocks.push(Block::NativeGroup(if heads.is_empty() {
        vec![Row::text("Дисплеи","Не обнаружены",39.)]
    } else {heads}));
    blocks.push(Block::Gap(10.));
    let brightness=scene.system.hardware.brightness.map(|b|u16::from(b.percent));
    blocks.push(Block::NativeGroup(vec![Row::range("Яркость",brightness,SliderGlyph::Sun,
        availability(scene.system.hardware.brightness_availability,"Нет подсветки"),ControlTarget::Brightness)]));
    blocks.push(Block::Gap(10.));
    if let Some(layout)=catalog.layout {
        if let Some(p)=arrangement::selected(catalog,scene.display_selected) {
            let config=p.config;
            if let Some(head)=catalog.heads.iter().find(|h|h.id==config.output){
                let action=|title:String, proposed:Option<veyra_ui::display_ipc::DisplayLayout>, label:&'static str| {
                    proposed.filter(|l|*l!=layout && catalog.writable).map_or_else(
                        ||Row::text(title.clone(),"Недоступно",38.),
                        |l|Row::display_action(title.clone(),DisplayRequest::ApplyLayout{topology:catalog.topology,layout:l},label))
                };
                blocks.push(Block::NativeHeading(format!("Параметры: {}",head.label)));
                let mut rows=vec![Row::text("Роль",if config.output==layout.primary {"Основной"} else if layout.extended {"Расширение"} else {"Дублирование"},39.)];
                if config.output!=layout.primary && catalog.writable {
                    rows.push(action("Основной дисплей".into(),arrangement::primary(catalog,config.output),"Назначить"));
                }
                if arrangement::placements(layout).count()>1 {
                    rows.push(action(if layout.extended {"Дублировать дисплеи"}else{"Расширить рабочий стол"}.into(),
                        arrangement::set_extended(catalog,!layout.extended),"Проверить"));
                }
                blocks.push(Block::NativeGroup(rows));blocks.push(Block::Gap(10.));
                blocks.push(Block::NativeHeading("Разрешение и частота".into()));
                blocks.push(Block::NativeGroup(head.modes.iter().map(|mode|{
                    if mode.id==config.mode {Row::text(mode_label(mode),"Текущий",38.)}
                    else {action(mode_label(mode),arrangement::config(catalog,veyra_ui::display_ipc::DisplayConfig{mode:mode.id,..config}),"Проверить")}
                }).collect()));
                blocks.push(Block::Gap(10.));
                blocks.push(Block::NativeHeading("Масштаб интерфейса".into()));
                blocks.push(Block::NativeGroup(veyra_ui::display_ipc::SCALES.into_iter().map(|scale|{
                    if scale==config.scale_percent {Row::text(format!("{scale}%"),"Текущий",38.)}
                    else {action(format!("{scale}%"),arrangement::config(catalog,veyra_ui::display_ipc::DisplayConfig{scale_percent:scale,..config}),"Проверить")}
                }).collect()));
                blocks.push(Block::Gap(8.));
                blocks.push(Block::Hint("Изменения всех дисплеев требуют подтверждения.".into()));
            }
        }
        if !catalog.writable || !scene.control.connected {
            blocks.push(Block::Hint("Параметры дисплеев доступны только для чтения в этом сеансе.".into()));
        }
        return Some(blocks);
    }
    if let Some(config)=current {
        if let Some(head)=catalog.heads.iter().find(|head|head.id==config.output && head.primary) {
            if let Some(mode)=head.modes.iter().find(|m|m.id==config.mode) {
                let logical=|x:u16| (f64::from(x)*100./f64::from(config.scale_percent.max(1))).round() as u32;
                blocks.push(Block::NativeHeading("Параметры основного дисплея".into()));
                blocks.push(Block::NativeGroup(vec![
                    Row::text("Разрешение",format!("{} × {}",mode.width,mode.height),39.),
                    Row::text("Рабочая область",format!("{} × {}",logical(mode.width),logical(mode.height)),39.),
                    Row::text("Частота обновления",if mode.refresh_mhz==0 {UNAVAILABLE.into()}else{format!("{:.2} Гц",f64::from(mode.refresh_mhz)/1000.)},39.),
                    Row::text("Масштаб",format!("{}%",config.scale_percent),39.),
                ]));
                blocks.push(Block::Gap(10.));
            }
            blocks.push(Block::NativeHeading("Разрешение и частота".into()));
            let modes=head.modes.iter().map(|mode|{
                let current_mode=mode.id==config.mode;
                let label=mode_label(mode);
                if current_mode {
                    Row::text(label,"Текущий",38.)
                } else if catalog.writable {
                    Row::display_action(label,DisplayRequest::Apply {
                        topology:catalog.topology,
                        config: veyra_ui::display_ipc::DisplayConfig {mode:mode.id,..config},
                    },"Проверить")
                } else {
                    Row::text(label,if mode.preferred {"Рекомендовано"} else{""},38.)
                }
            }).collect::<Vec<_>>();
            if !modes.is_empty() {blocks.push(Block::NativeGroup(modes));blocks.push(Block::Gap(10.));}
            if catalog.writable {
                blocks.push(Block::NativeHeading("Масштаб интерфейса".into()));
                blocks.push(Block::NativeGroup(veyra_ui::display_ipc::SCALES.into_iter().map(|scale|{
                    if scale==config.scale_percent {
                        Row::text(format!("{scale}%"),"Текущий",38.)
                    }else{
                        Row::display_action(format!("{scale}%"),DisplayRequest::Apply {
                            topology:catalog.topology,
                            config: veyra_ui::display_ipc::DisplayConfig {scale_percent:scale,..config},
                        },"Проверить")
                    }
                }).collect()));
                blocks.push(Block::Gap(8.));
                blocks.push(Block::Hint(if catalog.extended {
                    "Изменения основного дисплея требуют подтверждения. Дополнительные дисплеи расширяют рабочий стол. Настройка их режимов пока недоступна."
                } else if catalog.heads.iter().filter(|h|h.active&&h.current.is_some()).count()>1 {
                    "Изменения основного дисплея требуют подтверждения. Дополнительные активные дисплеи дублируют изображение."
                } else {
                    "Изменения основного дисплея требуют подтверждения."
                }.into()));
            }
        }
    }
    if current.is_none() {
        // Sysfs inventory in a nested session can advertise dimensions but
        // cannot reveal refresh timings, active KMS mode or primary display.
        // Keep its rows separate from Veyra's observed Wayland window output.
        for head in &catalog.heads {
            if head.modes.is_empty() {continue;}
            blocks.push(Block::NativeHeading(format!("Режимы: {}",head.label)));
            blocks.push(Block::NativeGroup(head.modes.iter().map(|mode|
                Row::text(mode_label(mode),if mode.preferred {"Рекомендовано"}else{""},38.)
            ).collect()));
            blocks.push(Block::Gap(8.));
        }
        let output=&scene.system.output;
        let dimensions=|size:Option<(u32,u32)>| size.map_or_else(||UNAVAILABLE.into(),|(w,h)|format!("{w} × {h}"));
        blocks.push(Block::NativeHeading("Окно Veyra".into()));
        blocks.push(Block::NativeGroup(vec![
            Row::text("Рабочая область",dimensions(output.logical_size),39.),
            Row::text("Размер буфера экрана",dimensions(output.pixel_size),39.),
            Row::text("Масштаб окна",output.scale.map_or_else(||UNAVAILABLE.into(),|v|format!("{v}×")),39.),
            Row::text("Частота окна",output.refresh_millihz.map_or_else(||UNAVAILABLE.into(),|v|format!("{:.2} Гц",f64::from(v)/1000.)),39.),
        ]));
        blocks.push(Block::Gap(8.));
    }
    if !catalog.writable || !scene.control.connected {
        blocks.push(Block::Hint("Физические режимы доступны только для чтения в этом сеансе. Параметры окна Veyra не являются параметрами физического монитора.".into()));
    }
    Some(blocks)
}

fn blocks(scene: &Scene<'_>) -> Vec<Block> {
    let s = scene.system;
    let mut result = match scene.page {
        Page::General => {
            let about = &s.hardware.about;
            // V41 two primary rows and the actual desktop links retain
            // their positions. Additional read-only fields follow below.
            vec![
                Block::Hero,
                Block::Group(vec![
                    Row::text("Система", val(about.os_name.as_deref()), 36.),
                    Row::text("Версия Veyra", env!("CARGO_PKG_VERSION"), 36.),
                ]),
                Block::Gap(12.),
                Block::Section("Рабочий стол".into(), true),
                Block::Gap(5.),
                Block::Group(
                    [Page::Appearance, Page::Display, Page::Sound, Page::Dock]
                        .into_iter()
                        .map(Row::link)
                        .collect(),
                ),
                Block::Gap(12.),
                Block::Section("Об устройстве".into(), true),
                Block::Gap(5.),
                Block::Group(vec![
                    Row::text("Ядро", val(about.kernel.as_deref()), 36.),
                    Row::text("Архитектура", val(about.architecture.as_deref()), 36.),
                    Row::text("Модель", val(about.device_model.as_deref()), 36.),
                ]),
            ]
        }
        Page::Wifi if scene.control.radio_authoritative => live_wifi_blocks(scene),
        Page::Wifi => {
            let wifi = &s.network.wifi;
            let state = wifi_state(wifi.state);
            let status = if let Some(ssid) = &wifi.connected_ssid {
                format!("Подключено · {ssid}")
            } else {
                state.to_owned()
            };
            let mut rows = Vec::new();
            match &wifi.cached_networks {
                Some(networks) if !networks.is_empty() => {
                    for network in networks.iter().take(16) {
                        let signal = network.signal.map(|v| format!("{v}%"));
                        let value = match (network.active, signal) {
                            (true, Some(sig)) => format!("Подключено · {sig}"),
                            (true, None) => "Подключено".into(),
                            (false, Some(sig)) => sig,
                            (false, None) => "Сигнал недоступен".into(),
                        };
                        rows.push(
                            Row::text(&network.ssid, value, 39.).with_art(Art::Symbol(Glyph::Wifi)),
                        );
                    }
                }
                Some(_) => rows.push(Row::text("Сети", "Нет в кэше", 39.)),
                None => rows.push(Row::text("Сети", UNAVAILABLE, 39.)),
            }
            let note = if wifi.cached_truncated {
                "Показаны до 16 сетей из существующего кэша. Сканирование, подключение и изменения отключены."
            } else {
                "Показаны ранее обнаруженные сети. Сканирование и подключение не выполняются. Только чтение."
            };
            vec![
                Block::Group(vec![Row::toggle(
                    Page::Wifi,
                    status,
                    wifi.enabled,
                    state.into(),
                )]),
                Block::Gap(10.),
                Block::RadioSection(
                    "Сети из кэша".into(),
                    RadioAction::Wifi(WifiAction::Scan),
                    "Найти сети",
                ),
                Block::Group(rows),
                Block::Gap(10.),
                Block::Hint(note.into()),
            ]
        }
        Page::Bluetooth if scene.control.radio_authoritative => live_bluetooth_blocks(scene),
        Page::Bluetooth => {
            let bluetooth = &s.network.bluetooth;
            let state = bluetooth_state(bluetooth.state);
            let count = bluetooth.connected_count;
            let value = match count {
                Some(0) => "Нет подключённых".into(),
                Some(n) => format!("Подключено: {n}"),
                None => {
                    if bluetooth.state == BluetoothState::Off {
                        "Выключен".into()
                    } else {
                        UNAVAILABLE.into()
                    }
                }
            };
            let mut rows = vec![Row::text("Устройства", value, 39.)];
            if let Some(names) = &bluetooth.connected_devices {
                for name in names.iter().take(16) {
                    rows.push(
                        Row::text(name, "Подключено", 39.).with_art(Art::Symbol(Glyph::Bluetooth)),
                    );
                }
                if let Some(n) = count.filter(|n| *n > names.len()) {
                    rows.push(Row::text(
                        "Имя недоступно",
                        format!("Устройств: {}", n - names.len()),
                        39.,
                    ));
                }
            }
            vec![Block::Group(vec![Row::toggle(Page::Bluetooth,state.into(),bluetooth.enabled,state.into())]),
                Block::Gap(10.),Block::RadioSection("Подключённые устройства".into(),RadioAction::Bluetooth(BluetoothAction::Scan),"Найти"),Block::Group(rows),Block::Gap(10.),
                Block::Hint("Показаны сведения о подключённых устройствах. Поиск и подключение не выполняются. Только чтение.".into())]
        }
        Page::Display if scene.control.display.catalog.is_some() => display_blocks(scene).unwrap_or_default(),
        Page::Display => {
            let output = &s.output;
            let logical = if output.logical_derived {
                "Рабочая область (расчёт)"
            } else {
                "Рабочая область"
            };
            let dimensions = |size: Option<(u32, u32)>| {
                size.map_or_else(|| UNAVAILABLE.into(), |(w, h)| format!("{w} × {h}"))
            };
            let refresh = output.refresh_millihz.map_or_else(
                || UNAVAILABLE.into(),
                |v| {
                    if v % 1000 == 0 {
                        format!("{} Гц", v / 1000)
                    } else {
                        format!("{:.2} Гц", f64::from(v) / 1000.)
                    }
                },
            );
            let brightness = s.hardware.brightness.map(|b| u16::from(b.percent));
            vec![
                Block::NativeHeading("Экран Veyra".into()),
                Block::NativeGroup(vec![
                    Row::text(logical,dimensions(output.logical_size),39.),
                    Row::text("Размер буфера экрана",dimensions(output.pixel_size),39.),
                    Row::text("Масштаб",output.scale.map_or_else(||UNAVAILABLE.into(),|v|format!("{v}×")),39.),
                    Row::text("Частота обновления",refresh,39.),
                ]),
                Block::Gap(10.),Block::Hint("Параметры относятся к окну Veyra, не к физическим мониторам. Управление физическими дисплеями недоступно во вложенном сеансе.".into()),
                Block::Gap(10.),
                Block::NativeGroup(vec![Row::range("Яркость",brightness,SliderGlyph::Sun,
                    availability(s.hardware.brightness_availability,"Нет подсветки"),ControlTarget::Brightness)]),
                Block::Gap(10.),
            ]
        }
        Page::Sound => {
            let audio = &s.hardware.audio;
            let direction = scene.sound_direction;
            let (endpoint, state, target, volume_title, mute_title) = match direction {
                DeviceDirection::Output => (
                    audio.output.as_ref(),
                    audio.output_availability,
                    ControlTarget::OutputVolume,
                    "Громкость вывода",
                    "Без звука",
                ),
                DeviceDirection::Input => (
                    audio.input.as_ref(),
                    audio.input_availability,
                    ControlTarget::InputVolume,
                    "Громкость ввода",
                    "Микрофон выключен",
                ),
            };
            let control = scene.control.endpoint(direction);
            let fallback = availability(state, "Нет устройства");
            let mut devices = vec![Row::sound_direction()];
            if control.devices.is_empty() {
                if control.devices_available {
                    devices.push(Row::text("Устройства", "Нет доступных устройств", 39.));
                } else {
                    devices.push(Row::text(
                        "Текущее устройство",
                        endpoint.map_or_else(|| fallback.clone(), |v| val(v.name.as_deref())),
                        39.,
                    ));
                }
            } else {
                devices.push(Row::table_header());
                for d in &control.devices {
                    devices.push(Row::device(
                        &d.name,
                        direction,
                        d.token,
                        control.selected == Some(d.token),
                    ));
                }
            }
            let value = endpoint.and_then(|v| v.volume_percent);
            let symbol = match direction {
                DeviceDirection::Output => SliderGlyph::Speaker,
                DeviceDirection::Input => SliderGlyph::Microphone,
            };
            vec![
                // Released macOS 27 places the actual Output/Input table
                // above the volume control, with mute right-aligned below.
                Block::NativeHeading("Вывод и ввод".into()),
                Block::NativeGroup(devices),
                Block::Gap(10.),
                Block::NativeGroup(vec![
                    Row::range(volume_title, value, symbol, fallback.clone(), target),
                    Row::mute(
                        mute_title,
                        endpoint.and_then(|v| v.muted),
                        direction,
                        fallback,
                    ),
                ]),
                Block::Gap(10.),
            ]
        }
        Page::Battery => {
            let battery = s.hardware.battery;
            let status = if battery.is_some() {
                battery_state(battery.and_then(|v| v.state)).to_owned()
            } else {
                availability(s.hardware.battery_availability, "Нет аккумулятора")
            };
            let mut rows = vec![
                Row::text(
                    "Заряд аккумулятора",
                    percent(battery.and_then(|v| v.percent).map(u16::from)),
                    39.,
                )
                .with_art(Art::Page(Page::Battery)),
            ];
            if battery.is_none() {
                rows[0].value = Value::Text(status.clone());
            }
            let source: String = battery.and_then(|b| b.plugged).map_or_else(
                || UNAVAILABLE.into(),
                |plugged| {
                    if plugged {
                        "От сети".into()
                    } else {
                        "От аккумулятора".into()
                    }
                },
            );
            vec![
                // Released macOS 27 reference uses short rounded rows
                // grouped beneath the header. Unsupported energy modes,
                // battery health and fabricated history are deliberately
                // absent: expose only verified charge/power information.
                Block::Group(rows),Block::Gap(10.),
                Block::Group(vec![Row::text("Состояние",status,39.),Row::text("Источник питания",source,39.)]),
                Block::Gap(10.),Block::History(battery_chart::height(&s.battery_history,scene.battery_period)),
                Block::Gap(10.),Block::Hint("Состояние здоровья аккумулятора, режим питания и расход энергии недоступны. Графики показывают только доступные фактические записи.".into()),
            ]
        }
        _ => Vec::new(),
    };
    // The page and device broker refresh automatically. Show only genuine
    // exceptional/readback messages, never a development refresh control.
    if scene.page != Page::General {
        let status = refresh_status(scene);
        let message = if status.is_empty() {
            amplified_readback(scene)
        } else {
            Some(status.to_owned())
        };
        // Reserve one small text line to avoid jumping content while a
        // slider is dragged or an asynchronous readback arrives.
        result.push(Block::Status(message.unwrap_or_default()));
    }
    result.push(Block::Gap(16.));
    result
}

fn wrap_lines(text: &str, size: f32, width: f32) -> Vec<String> {
    if text.is_empty() || width <= 0. {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let candidate = if current.is_empty() {
            word.to_owned()
        } else {
            format!("{current} {word}")
        };
        if Fonts::bundled_regular_width(&candidate, size) <= width || current.is_empty() {
            current = candidate;
        } else {
            lines.push(std::mem::take(&mut current));
            current = word.to_owned();
        }
        if lines.len() >= 5 {
            break;
        }
    }
    if !current.is_empty() && lines.len() < 5 {
        lines.push(current);
    }
    lines
}
/// y is the baseline of first line, exact font metrics bound each line.
pub(crate) fn draw_wrapped(
    p: &mut Painter<'_>,
    text: &str,
    x: f32,
    y: f32,
    width: f32,
    size: f32,
    ink: Ink,
) {
    for (i, line) in wrap_lines(text, size, width).into_iter().enumerate() {
        let line = view::fitted_text(p, &line, size, TextWeight::Regular, width);
        p.text(&line, x, y + i as f32 * size * 1.4, size, false, ink);
    }
}
fn height(block: &Block, width: f32, compact: bool) -> f32 {
    match block {
        Block::Hero => {
            if compact {
                123.
            } else {
                139.
            }
        }
        Block::Group(rows) | Block::NativeGroup(rows) => {
            2. + rows.iter().map(|row| row.height).sum::<f32>()
        }
        Block::NativeHeading(_) => 23.,
        Block::Section(_, strong) => {
            if *strong {
                15.
            } else {
                17.
            }
        }
        Block::RadioSection(..) => 29.,
        Block::History(height) => *height,
        Block::Arrangement=>arrangement::HEIGHT,
        Block::Hint(text) => wrap_lines(text, 11.5, (width - 4.).max(1.)).len() as f32 * 16.1,
        Block::Status(_) => 18.,
        Block::Gap(n) => *n,
    }
}
pub(crate) fn content_height(scene: &Scene<'_>, width: f32, compact: bool) -> f32 {
    blocks(scene)
        .iter()
        .map(|block| height(block, width, compact))
        .sum()
}
fn slider_geometry(r: Box2, target: ControlTarget) -> SliderGeometry {
    // Verified macOS 27.3 Sound 205px rail, 27.2.1 Display 198px.
    // Both endpoint icons outside rail; compact adapts only length.
    let max = if target == ControlTarget::Brightness {
        198.
    } else {
        205.
    };
    let width = (r.w - 175.).clamp(36., max);
    SliderGeometry::new(Box2::at(
        r.x + r.w - 35. - width,
        r.y + (r.h - controls::SLIDER_HEIGHT) / 2.,
        width,
        controls::SLIDER_HEIGHT,
    ))
}
fn mute_bounds(r: Box2, title: &str) -> Box2 {
    let text = Fonts::bundled_regular_width(title, 13.).min((r.w - 40.).max(0.));
    Box2::at(
        r.x + r.w - 10. - text - 6. - 16.,
        r.y + (r.h - 16.) / 2.,
        16.,
        16.,
    )
}
fn sound_segments(r: Box2) -> [Box2; 2] {
    let x = r.x + 10.;
    let y = r.y + (r.h - 24.) / 2.;
    let w = (r.w - 20.).max(2.);
    [
        Box2::at(x, y, w / 2., 24.),
        Box2::at(x + w / 2., y, w / 2., 24.),
    ]
}
fn proposed_value(target: ControlTarget, percent: u8) -> u8 {
    if target == ControlTarget::Brightness {
        percent.max(5)
    } else {
        percent
    }
}

fn radio_button(r: Box2) -> Box2 {
    Box2::at(r.x + r.w - 112., r.y + (r.h - 24.) / 2., 102., 24.)
}
fn section_button(width: f32, y: f32) -> Box2 {
    Box2::at((width - 108.).max(2.), y, 106., 24.)
}

pub(crate) fn action_bounds(scene: &Scene<'_>, width: f32, compact: bool) -> Vec<(Hit, Box2)> {
    let mut actions = Vec::new();
    let mut y = 0.;
    for block in blocks(scene) {
        let h = height(&block, width, compact);
        match block {
            Block::Group(rows) | Block::NativeGroup(rows) => {
                let mut row_y = y + 1.;
                for row in rows {
                    let r = Box2::at(1., row_y, (width - 2.).max(0.), row.height);
                    match row.value {
                        Value::Toggle(Some(on), _) => {
                            if let Some(action) = radio_power(scene.page, on)
                                && scene.control.can_radio(action)
                            {
                                actions.push((Hit::Radio(action), controls::switch_hit_in_row(r, 10.)));
                            }
                        }
                        Value::RadioRow {
                            action: Some(action),
                            ..
                        } if scene.control.can_radio(action) => {
                            actions.push((Hit::Radio(action), radio_button(r)));
                        }
                        Value::DisplaySelect(id,_) if scene.control.display.trial.is_none() && !scene.control.busy => actions.push((Hit::DisplaySelect(id),r)),
                        Value::DisplayAction{request,..} if scene.control.can_display(request) => {
                            actions.push((Hit::Display(request),radio_button(r)));
                        }
                        Value::Link(page) => actions.push((Hit::Page(page), r)),
                        Value::Range(Some(value), _, _, target)
                            if scene.control.can_set(target) =>
                        {
                            let g = slider_geometry(r, target);
                            actions.push((
                                Hit::Control(ControlHit::Slider(
                                    target,
                                    proposed_value(target, value.min(100) as u8),
                                )),
                                g.hit_bounds(r.h),
                            ));
                        }
                        Value::Mute(Some(muted), direction, _)
                            if scene.control.can_mute(direction) =>
                        {
                            actions.push((
                                Hit::Control(ControlHit::Mute(direction, !muted)),
                                mute_bounds(r, &row.title),
                            ));
                        }
                        Value::Device(direction, token, false)
                            if scene.control.can_select(direction, token) =>
                        {
                            actions.push((Hit::Control(ControlHit::Device(direction, token)), r));
                        }
                        Value::SoundDirection => {
                            for (direction, b) in [DeviceDirection::Output, DeviceDirection::Input]
                                .into_iter()
                                .zip(sound_segments(r))
                            {
                                actions.push((Hit::SoundDirection(direction), b));
                            }
                        }
                        _ => {}
                    }
                    row_y += row.height;
                }
            }
            Block::RadioSection(_, action, _) if scene.control.can_radio(action) => {
                actions.push((Hit::Radio(action), section_button(width, y)));
            }
            Block::Arrangement if scene.control.display.trial.is_none() && !scene.control.busy => {
                if let Some(c)=scene.control.display.catalog.as_ref().filter(|c|c.writable) {
                    if let Some(l)=c.layout{
                        for (id,mut b) in arrangement::diagram(c,l,width).1 {
                            b.y+=y;actions.push((Hit::DisplayMonitor(id),b));
                        }
                    }
                }
            }
            Block::History(_) => actions.extend(battery_chart::actions(Box2::at(0., y, width, h))),
            _ => {}
        }
        y += h;
    }
    actions
}
pub(crate) fn hit(scene: &Scene<'_>, width: f32, compact: bool, point: (f64, f64)) -> Option<Hit> {
    for (action, b) in action_bounds(scene, width, compact) {
        if !b.contains(point) {
            continue;
        }
        if let Hit::Control(ControlHit::Slider(target, _)) = action {
            let value = SliderGeometry::new(b).percent_at(point.0)?;
            return Some(Hit::Control(ControlHit::Slider(
                target,
                proposed_value(target, value),
            )));
        }
        return Some(action);
    }
    None
}
pub(crate) fn control_value(
    scene: &Scene<'_>,
    width: f32,
    compact: bool,
    target: ControlTarget,
    point: (f64, f64),
) -> Option<u8> {
    // Drag remains tied to its original visible value row; x overshoot
    // clamps to endpoints, crossing another row cannot change a device.
    let mut y = 0.;
    for block in blocks(scene) {
        let h = height(&block, width, compact);
        if let Block::Group(rows) | Block::NativeGroup(rows) = block {
            let mut row_y = y + 1.;
            for row in rows {
                let r = Box2::at(1., row_y, (width - 2.).max(0.), row.height);
                if let Value::Range(Some(_), _, _, row_target) = row.value
                    && row_target == target
                    && scene.control.can_set(target)
                    && point.1 >= f64::from(row_y)
                    && point.1 < f64::from(row_y + row.height)
                {
                    return slider_geometry(r, target)
                        .percent_at(point.0)
                        .map(|v| proposed_value(target, v));
                }
                row_y += row.height;
            }
        }
        y += h;
    }
    None
}
fn status_switch(p: &mut Painter<'_>, r: Box2, on: bool, enabled: bool, dark: bool) {
    controls::settings_switch_large(
        p,
        controls::switch_in_row(r, 10.),
        on,
        enabled,
        dark,
        view::pane_palette(dark).card,
    );
}
fn radio_action_button(
    p: &mut Painter<'_>,
    b: Box2,
    label: &str,
    enabled: bool,
    hovered: bool,
    dark: bool,
) {
    let palette = view::pane_palette(dark);
    view::settings_button(p, b, dark, enabled, hovered);
    let text = view::fitted_text(p, label, 11.5, TextWeight::Regular, b.w - 8.);
    p.center(
        &text,
        b.x + b.w / 2.,
        b.y + 16.,
        11.5,
        false,
        if enabled { palette.ink } else { palette.muted },
    );
}
#[allow(clippy::too_many_arguments)] // Explicit logical row, status data and theme geometry.
fn draw_range(
    p: &mut Painter<'_>,
    r: Box2,
    label: &str,
    value: Option<u16>,
    symbol: SliderGlyph,
    fallback: &str,
    target: ControlTarget,
    scene: &Scene<'_>,
    scale: u32,
    dark: bool,
    palette: ChromePalette,
) {
    if let Some(percent) = value {
        let g = slider_geometry(r, target);
        let icon_left = g.bounds.x - 17.;
        let label = view::fitted_text(
            p,
            label,
            13.,
            TextWeight::Regular,
            (icon_left - r.x - 15.).max(0.),
        );
        let cy = r.y + r.h / 2.;
        p.text(&label, r.x + 10., cy + 4.5, 13., false, palette.ink);
        let icon = theme_color(dark, 0x797979, 0xb3b3b3);
        view::slider_glyph(
            p,
            symbol,
            Box2::at(icon_left, cy - 7., 14., 14.),
            false,
            scale,
            icon,
        );
        view::slider_glyph(
            p,
            symbol,
            Box2::at(g.bounds.x + g.bounds.w + 6., cy - 9., 18., 18.),
            true,
            scale,
            icon,
        );
        // Follow pointer proposal immediately; never replace the sampled
        // hardware value; normal interaction stays visually quiet.
        let preview = scene
            .control
            .drag
            .filter(|(kind, _)| *kind == target)
            .map(|(_, v)| v);
        let shown = preview.unwrap_or(percent.min(100) as u8);
        controls::settings_slider(
            p,
            g,
            shown,
            scene.control.can_set(target) || preview.is_some(),
            target != ControlTarget::Brightness,
            dark,
            palette.card,
        );
        if scene.slider_focus==Some(target) && (scene.control.can_set(target) || preview.is_some()) {
            controls::settings_focus_ring(p,g.bounds,8.,dark);
        }
    } else {
        draw_text_row(p, r, label, fallback, None, 10., false, palette);
    }
}

#[allow(clippy::too_many_arguments)] // Shared row typography and its two clipping columns.
fn draw_text_row(
    p: &mut Painter<'_>,
    r: Box2,
    label: &str,
    value: &str,
    sub: Option<&str>,
    left: f32,
    strong: bool,
    palette: ChromePalette,
) {
    let max_value = (r.w * 0.48).max(42.);
    let value = view::fitted_text(p, value, 11., TextWeight::Regular, max_value);
    let vw = p.measure(&value, 11., false);
    let weight = if strong {
        TextWeight::SemiBold
    } else {
        TextWeight::Regular
    };
    let x = r.x + left;
    let title = view::fitted_text(p, label, 13., weight, (r.x + r.w - 20. - vw - x).max(0.));
    let center = r.y + r.h / 2.;
    p.text_weight(
        &title,
        x,
        center + if sub.is_some() { -4. } else { 4.5 },
        13.,
        weight,
        palette.ink,
    );
    if let Some(sub) = sub {
        let sub = view::fitted_text(
            p,
            sub,
            11.,
            TextWeight::Regular,
            (r.x + r.w - 20. - vw - x).max(0.),
        );
        p.text(&sub, x, center + 13., 11., false, palette.muted);
    }
    if !value.is_empty() {
        p.text(
            &value,
            r.x + r.w - 10. - vw,
            center + 3.5,
            11.,
            false,
            palette.muted,
        );
    }
}
#[allow(clippy::too_many_arguments)] // Native table bottom corner must follow actual last row.
fn draw_row(
    p: &mut Painter<'_>,
    r: Box2,
    row: &Row,
    scene: &Scene<'_>,
    scale: u32,
    dark: bool,
    palette: ChromePalette,
    last_native: bool,
    stripe: bool,
) {
    if matches!(row.value,Value::DisplaySelect(_,true)) {
        p.fill(Box2::at(r.x+4.,r.y+3.,r.w-8.,r.h-6.),7.,theme_color(dark,0xd5e9ff,0x244765));
    }
    let left = match row.art {
        Art::None => 10.,
        Art::Page(page) => {
            let primary = matches!(row.value, Value::Toggle(..));
            let side = if primary { 26. } else { 19. };
            view::page_icon(
                p,
                page,
                Box2::at(r.x + 10., r.y + (r.h - side) / 2., side, side),
                scale,
            );
            if primary { 47. } else { 39. }
        }
        Art::Symbol(symbol) => {
            view::glyph(
                p,
                symbol,
                Box2::at(r.x + 10., r.y + (r.h - 15.) / 2., 15., 15.),
                scale,
                palette.muted,
                1.7,
            );
            35.
        }
    };
    match &row.value {
        Value::Text(value) => draw_text_row(
            p,
            r,
            &row.title,
            value,
            row.sub.as_deref(),
            left,
            row.strong
                && (scene.page == Page::General
                    || (matches!(scene.page, Page::Wifi | Page::Bluetooth)
                        && !scene.control.radio_authoritative)),
            palette,
        ),
        Value::Toggle(on, fallback) => {
            if let Some(on) = on {
                let x = r.x + left;
                let title = view::fitted_text(
                    p,
                    &row.title,
                    13.,
                    TextWeight::Regular,
                    (r.w - left - 65.).max(0.),
                );
                p.text(&title, x, r.y + 19., 13., false, palette.ink);
                if let Some(sub) = &row.sub {
                    let text = view::fitted_text(
                        p,
                        sub,
                        11.,
                        TextWeight::Regular,
                        (r.w - left - 65.).max(0.),
                    );
                    p.text(&text, x, r.y + 36., 11., false, palette.muted);
                }
                let enabled = radio_power(scene.page, *on)
                    .is_some_and(|action| scene.control.can_radio(action));
                status_switch(p, r, *on, enabled, dark);
            } else {
                draw_text_row(
                    p,
                    r,
                    &row.title,
                    fallback,
                    row.sub.as_deref(),
                    left,
                    true,
                    palette,
                );
            }
        }
        Value::Range(value, symbol, fallback, target) => draw_range(
            p, r, &row.title, *value, *symbol, fallback, *target, scene, scale, dark, palette,
        ),
        Value::Mute(value, direction, fallback) => {
            if let Some(muted) = value {
                let b = mute_bounds(r, &row.title);
                let enabled = scene.control.can_mute(*direction);
                let title = view::fitted_text(
                    p,
                    &row.title,
                    13.,
                    TextWeight::Regular,
                    (r.x + r.w - 10. - (b.x + b.w + 6.)).max(0.),
                );
                p.text(
                    &title,
                    b.x + b.w + 6.,
                    r.y + r.h / 2. + 4.5,
                    13.,
                    false,
                    palette.ink,
                );
                controls::settings_checkbox(p, b, *muted, enabled, dark, palette.card);
            } else {
                draw_text_row(p, r, &row.title, fallback, None, 10., false, palette);
            }
        }
        Value::SoundDirection => {
            let seg = sound_segments(r);
            let outer = Box2::at(seg[0].x, seg[0].y, seg[0].w + seg[1].w, seg[0].h);
            p.fill(outer, 6., theme_color(dark, 0xe1e1e1, 0x424347));
            for (direction, title, b) in [
                (DeviceDirection::Output, "Вывод", seg[0]),
                (DeviceDirection::Input, "Ввод", seg[1]),
            ] {
                if direction == scene.sound_direction {
                    p.fill(b, 6., theme_color(dark, 0x3175ef, 0x3279eb));
                }
                p.center(
                    title,
                    b.x + b.w / 2.,
                    b.y + b.h / 2. + 4.,
                    12.,
                    direction == scene.sound_direction,
                    if direction == scene.sound_direction {
                        rgb(0xffffff)
                    } else {
                        palette.ink
                    },
                );
            }
        }
        Value::RadioRow {
            action,
            button,
            secure,
            signal,
            connected,
        } => {
            let bound = radio_button(r);
            let mut end = if action.is_some() {
                bound.x - 8.
            } else {
                r.x + r.w - 10.
            };
            let cy = r.y + r.h / 2.;
            // Right-side security and strength match released Wi-Fi lists.
            // Partial arcs correspond only to an observed percentage; no
            // indicator at all when signal is unavailable.
            if let Some(signal) = signal {
                end -= 18.;
                let icon = if *signal < 34 {
                    Icon::WifiLow
                } else if *signal < 67 {
                    Icon::WifiMedium
                } else {
                    Icon::Wifi
                };
                let ink = palette.ink;
                p.icon(
                    icon,
                    Box2::at(end, cy - 7., 14., 14.),
                    [ink[0], ink[1], ink[2], 255],
                );
                end -= 5.;
            }
            if *secure {
                end -= 16.;
                view::glyph(
                    p,
                    Glyph::Lock,
                    Box2::at(end, cy - 7., 14., 14.),
                    scale,
                    palette.ink,
                    1.7,
                );
                end -= 5.;
            }
            let x = r.x + left;
            let name =
                view::fitted_text(p, &row.title, 13., TextWeight::Regular, (end - x).max(0.));
            p.text(&name, x, cy - 2., 13., false, palette.ink);
            if let Some(sub) = &row.sub {
                let tx = if *connected {
                    p.fill(Box2::at(x, cy + 5., 8., 8.), 4., rgb(0x30bf58));
                    x + 12.
                } else {
                    x
                };
                let detail =
                    view::fitted_text(p, sub, 11., TextWeight::Regular, (end - tx).max(0.));
                p.text(&detail, tx, cy + 12., 11., false, palette.muted);
            }
            if let Some(action) = action {
                radio_action_button(
                    p,
                    bound,
                    button,
                    scene.control.can_radio(*action),
                    scene.hover == Some(Hit::Radio(*action)),
                    dark,
                );
            }
        }
        Value::DisplaySelect(_,selected) => {
            draw_text_row(p,r,&row.title,if *selected {"Выбран"} else {"Выбрать"},row.sub.as_deref(),left,false,palette);
        }
        Value::DisplayAction{request,button} => {
            let bound=radio_button(r);
            let label=view::fitted_text(p,&row.title,13.,TextWeight::Regular,(bound.x-r.x-left-8.).max(0.));
            p.text(&label,r.x+left,r.y+r.h*0.5+4.5,13.,false,palette.ink);
            radio_action_button(p,bound,button,scene.control.can_display(*request),
                scene.hover==Some(Hit::Display(*request)),dark);
        }
        Value::TableHeader => {
            p.fill(r, 0., theme_color(dark, 0xededed, 0x343235));
            p.text(
                "Имя",
                r.x + 10.,
                r.y + r.h / 2. + 4.,
                11.5,
                false,
                palette.ink,
            );
        }
        Value::Device(direction, token, selected) => {
            let writable = scene.control.can_select(*direction, *token);
            // The current default device isn't necessarily a focused table
            // selection. Real macOS shows it in a quiet neutral row; a blue
            // highlight is for explicit table keyboard focus, which Veyra
            // does not pretend to have.
            let fill = if *selected {
                Some(theme_color(dark, 0xdddddd, 0x555356))
            } else if writable
                && scene.hover == Some(Hit::Control(ControlHit::Device(*direction, *token)))
            {
                Some(theme_color(dark, 0xe4e4e4, 0x3a383b))
            } else if stripe {
                Some(theme_color(dark, 0xededed, 0x2f2d30))
            } else {
                None
            };
            if let Some(fill) = fill {
                if last_native {
                    p.fill(r, 11., fill);
                    p.fill(Box2::at(r.x, r.y, r.w, r.h / 2.), 0., fill);
                } else {
                    p.fill(r, 0., fill);
                }
            }
            let title =
                view::fitted_text(p, &row.title, 13., TextWeight::Regular, (r.w - 20.).max(0.));
            p.text(
                &title,
                r.x + 10.,
                r.y + r.h / 2. + 4.5,
                13.,
                false,
                palette.ink,
            );
        }
        Value::Link(page) => {
            if scene.hover == Some(Hit::Page(*page)) {
                p.fill(r, 7., theme_color(dark, 0xf0f1f3, 0x383a3e));
                if let Art::Page(page) = row.art {
                    view::page_icon(
                        p,
                        page,
                        Box2::at(r.x + 10., r.y + (r.h - 19.) / 2., 19., 19.),
                        scale,
                    );
                }
            }
            let title = view::fitted_text(
                p,
                &row.title,
                13.,
                TextWeight::Medium,
                (r.w - left - 30.).max(0.),
            );
            p.text_weight(
                &title,
                r.x + left,
                r.y + r.h / 2. + 4.5,
                13.,
                TextWeight::Medium,
                palette.ink,
            );
            view::glyph(
                p,
                Glyph::Forward,
                Box2::at(r.x + r.w - 24., r.y + (r.h - 13.) / 2., 13., 13.),
                scale,
                palette.muted,
                1.7,
            );
        }
    }
}
pub(crate) fn draw(
    p: &mut Painter<'_>,
    scene: &Scene<'_>,
    width: f32,
    compact: bool,
    scale: u32,
    scroll: f32,
    dark: bool,
) {
    let palette = view::pane_palette(dark);
    let mut y = -scroll;
    for block in blocks(scene) {
        let h = height(&block, width, compact);
        match &block {
            Block::Hero => {
                let top = y + if compact { 9. } else { 18. };
                // Actual macOS General has its category tile in a neutral
                // hero card. Preserve V41's hero bounds/baselines.
                view::settings_card(
                    p,
                    Box2::at(0., y, width, h - if compact { 4. } else { 10. }),
                    dark,
                );
                view::page_icon(
                    p,
                    Page::General,
                    Box2::at((width - 42.) / 2., top, 42., 42.),
                    scale,
                );
                p.center("Основные", width / 2., top + 66., 17., true, palette.ink);
                let text = "Сведения о Veyra и основные параметры рабочего стола.";
                let max = width.min(250.);
                for (i, line) in wrap_lines(text, 11.5, max).into_iter().enumerate() {
                    p.center(
                        &line,
                        width / 2.,
                        top + 86. + i as f32 * 16.,
                        11.5,
                        false,
                        palette.muted,
                    );
                }
            }
            Block::Group(rows) => {
                view::settings_card(p, Box2::at(0., y, width, h), dark);
                let mut row_y = y + 1.;
                for (i, row) in rows.iter().enumerate() {
                    let r = Box2::at(1., row_y, (width - 2.).max(0.), row.height);
                    if i > 0 {
                        p.fill(
                            Box2::at(r.x + 9., r.y, (r.w - 18.).max(0.), 1.),
                            0.,
                            palette.rule,
                        );
                    }
                    draw_row(p, r, row, scene, scale, dark, palette, false, false);
                    row_y += row.height;
                }
            }
            Block::NativeHeading(text) => {
                p.text_weight(text, 10., y + 15., 13., TextWeight::SemiBold, palette.ink);
            }
            Block::NativeGroup(rows) => {
                let b = Box2::at(0., y, width, h);
                let native = palette;
                view::settings_card(p, b, dark);
                let mut row_y = y + 1.;
                for (i, row) in rows.iter().enumerate() {
                    let r = Box2::at(1., row_y, (width - 2.).max(0.), row.height);
                    if i > 0 && !matches!(row.value, Value::Mute(..) | Value::Device(..)) {
                        p.fill(
                            Box2::at(r.x + 9., r.y, (r.w - 18.).max(0.), 1.),
                            0.,
                            native.rule,
                        );
                    }
                    draw_row(
                        p,
                        r,
                        row,
                        scene,
                        scale,
                        dark,
                        native,
                        i + 1 == rows.len(),
                        i % 2 != 0,
                    );
                    row_y += row.height;
                }
            }
            Block::Section(text, strong) => {
                p.text_weight(
                    text,
                    if *strong { 10. } else { 0. },
                    y + if *strong { 12.5 } else { 13. },
                    if *strong { 12.5 } else { 13. },
                    if *strong {
                        TextWeight::SemiBold
                    } else {
                        TextWeight::Regular
                    },
                    palette.ink,
                );
            }
            Block::RadioSection(title, action, label) => {
                let b = section_button(width, y);
                let title =
                    view::fitted_text(p, title, 13., TextWeight::SemiBold, (b.x - 18.).max(0.));
                p.text_weight(&title, 10., y + 16., 13., TextWeight::SemiBold, palette.ink);
                let pending = scene.control.radio.pending == Some(action.kind());
                radio_action_button(
                    p,
                    b,
                    if pending { "Поиск…" } else { label },
                    scene.control.can_radio(*action),
                    scene.hover == Some(Hit::Radio(*action)),
                    dark,
                );
            }
            Block::Arrangement => {
                if let Some(c)=scene.control.display.catalog.as_ref(){
                    if let Some(l)=scene.display_preview.or(c.layout){
                        view::settings_card(p,Box2::at(0.,y,width,h),dark);
                        let selected=arrangement::selected(c,scene.display_selected).map(|p|p.config.output);
                        for(id,mut b) in arrangement::diagram(c,l,width).1{
                            b.y+=y;
                            let chosen=selected==Some(id);
                            p.fill(b,5.,theme_color(dark,if chosen{0x007aff}else{0x97a9bd},if chosen{0x3478d9}else{0x536775}));
                            let inner=Box2::at(b.x+3.,b.y+3.,(b.w-6.).max(1.),(b.h-6.).max(1.));
                            p.fill(inner,3.,theme_color(dark,if chosen{0xcbe4ff}else{0xe2e9f0},if chosen{0x254b77}else{0x354658}));
                            if id==l.primary {p.fill(Box2::at(inner.x+2.,inner.y+2.,(inner.w-4.).max(1.),4.),1.,theme_color(dark,0xffffff,0xe2e7f0));}
                            let name=c.heads.iter().find(|head|head.id==id).map(|head|head.label.as_str()).unwrap_or("");
                            if b.h>=24. && b.w>=30. {
                                let text=view::fitted_text(p,name,10.,TextWeight::Regular,(b.w-8.).max(0.));
                                p.center(&text,b.x+b.w/2.,b.y+b.h/2.+4.,10.,false,palette.ink);
                            }
                        }
                    }
                }
            }
            Block::History(_) => {
                battery_chart::draw(
                    p,
                    Box2::at(0., y, width, h),
                    &scene.system.battery_history,
                    scene.battery_period,
                    scene.system.loading,
                    dark,
                );
            }
            Block::Hint(text) => draw_wrapped(
                p,
                text,
                2.,
                y + 12.,
                (width - 4.).max(0.),
                11.5,
                palette.muted,
            ),
            Block::Status(text) => {
                if !text.is_empty() {
                    let text = view::fitted_text(p, text, 11., TextWeight::Regular, (width - 4.).max(0.));
                    p.text(&text, 2., y + 13., 11., false, palette.muted);
                }
            }
            Block::Gap(_) => {}
        }
        y += h;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    static TEST_CONTROL: std::sync::OnceLock<crate::control_client::ControlState> =
        std::sync::OnceLock::new();
    use crate::{system_data::SystemSnapshot, view::Theme};
    fn scene(s: &SystemSnapshot, page: Page) -> Scene<'_> {
        Scene {
            display_selected:None,display_preview:None,
            panel: None,
            dock: Default::default(),
            keyboard: Default::default(),
            page,
            query: "",
            search_focused: false,
            can_back: false,
            can_forward: false,
            sidebar_scroll: 0.,
            content_scroll: 0.,
            system: s,
            control: TEST_CONTROL.get_or_init(Default::default),
            sound_direction: DeviceDirection::Output,
            slider_focus: None,
            radio_dialog: None,
            battery_period: crate::battery_history::HistoryPeriod::Day,
            theme: Theme::Light,
            focus: None,
            hover: None,
            theme_error: false,
            window_active: true,
            maximized: false,
        }
    }
    fn display_control(writable:bool)->crate::control_client::ControlState {
        use veyra_ui::display_ipc::*;
        crate::control_client::ControlState{
            connected:true,brightness_writable:true,
            display:DisplayState{catalog:Some(DisplayCatalog{
                topology:7, writable,extended:false,layout:None,
                heads:vec![
                    DisplayHead{id:1,label:"Test panel".into(),active:true,primary:true,current:Some(1),
                        modes:vec![DisplayMode{id:1,width:1920,height:1080,refresh_mhz:60000,preferred:true},
                            DisplayMode{id:2,width:1920,height:1080,refresh_mhz:75000,preferred:false}]},
                    DisplayHead{id:2,label:"Test mirror".into(),active:true,primary:false,current:Some(1),
                        modes:vec![DisplayMode{id:1,width:1280,height:720,refresh_mhz:60000,preferred:true}]}
                ],current:Some(DisplayConfig{output:1,mode:1,scale_percent:100})
            }),status:DisplayStatus::Idle,trial:None},
            ..Default::default()
        }
    }
    #[test]
    fn display_modes_scaling_and_trial_controls_share_exact_bounds() {
        use veyra_ui::display_ipc::*;
        let mut snapshot=SystemSnapshot::default();
        snapshot.hardware.brightness=Some(crate::hardware_data::BrightnessData{percent:65});
        let control=display_control(true);
        let mut view=scene(&snapshot,Page::Display);view.control=&control;
        let mode=Hit::Display(DisplayRequest::Apply{topology:7,config:DisplayConfig{output:1,mode:2,scale_percent:100}});
        let scale=Hit::Display(DisplayRequest::Apply{topology:7,config:DisplayConfig{output:1,mode:1,scale_percent:125}});
        for width in [260.,492.] {
            let compact=width<400.;
            let actions=action_bounds(&view,width,compact);
            for target in [mode,scale] {
                let (_,bounds)=actions.iter().find(|(h,_)|*h==target).expect("actual display action");
                assert!(bounds.x>=0.&&bounds.w>0.&&bounds.x+bounds.w<=width);
                assert_eq!(hit(&view,width,compact,(f64::from(bounds.x+bounds.w/2.),f64::from(bounds.y+bounds.h/2.))),Some(target));
            }
            assert!(!actions.iter().any(|(h,_)|matches!(h,Hit::Display(DisplayRequest::Apply{config,..}) if config.output!=1)));
            assert!(actions.iter().any(|(h,_)|matches!(h,Hit::Control(ControlHit::Slider(ControlTarget::Brightness,_)))));
        }
        let mut trial=display_control(true);
        trial.display.status=DisplayStatus::Applied;
        trial.display.trial=Some(DisplayTrial{token:19,seconds:10});
        view.control=&trial;
        let actions=action_bounds(&view,260.,true);
        let writes=actions.iter().filter_map(|(h,_)|match h{Hit::Display(d)=>Some(*d),_=>None}).collect::<Vec<_>>();
        assert_eq!(writes,vec![DisplayRequest::Keep{token:19},DisplayRequest::Revert{token:19}]);
        assert!(!actions.iter().any(|(h,_)|matches!(h,Hit::Control(_))));
        assert!(actions.iter().filter(|(h,_)|matches!(h,Hit::Display(_))).all(|(_,b)|b.y<160.));
    }
    #[test]
    fn display_extended_label_without_fake_secondary_controls() {
        let snapshot=SystemSnapshot::default();
        let mut control=display_control(true);
        control.display.catalog.as_mut().unwrap().extended=true;
        let mut view=scene(&snapshot,Page::Display);view.control=&control;
        let groups=display_blocks(&view).unwrap();
        let rows=groups.iter().filter_map(|b|match b{Block::NativeGroup(rows)=>Some(rows),_=>None}).flatten().collect::<Vec<_>>();
        assert!(rows.iter().any(|r|r.title=="Test mirror"&&matches!(&r.value,Value::Text(v) if v=="Расширение")));
        assert!(!rows.iter().any(|r|matches!(&r.value,Value::Text(v) if v=="Дублирование")));
        assert!(groups.iter().any(|b|matches!(b,Block::Hint(v) if v.contains("расширяют рабочий стол")&&v.contains("Настройка их режимов пока недоступна"))));
        assert!(!action_bounds(&view,260.,true).iter().any(|(h,_)|matches!(h,Hit::Display(DisplayRequest::Apply{config,..}) if config.output!=1)));
    }
    #[test]
    fn full_layout_diagram_selects_secondary_and_only_actual_layout_requests() {
        use veyra_ui::display_ipc::*;
        let snapshot=SystemSnapshot::default();
        let mut control=display_control(true);
        let c=control.display.catalog.as_mut().unwrap();
        c.extended=true;
        let mut placements=[None;MAX_HEADS];
        placements[0]=Some(DisplayPlacement{config:c.current.unwrap(),x:0,y:0});
        placements[1]=Some(DisplayPlacement{config:DisplayConfig{output:2,mode:1,scale_percent:100},x:1920,y:0});
        c.layout=Some(DisplayLayout{primary:1,extended:true,placements});
        assert!(c.valid());
        let mut view=scene(&snapshot,Page::Display);view.control=&control;view.display_selected=Some(2);
        for width in [260.,492.]{
            let compact=width<400.;
            let actions=action_bounds(&view,width,compact);
            assert!(actions.iter().any(|(h,b)|*h==Hit::DisplayMonitor(2)&&b.w>0.));
            assert!(actions.iter().any(|(h,_)|*h==Hit::DisplaySelect(2)));
            assert!(actions.iter().any(|(h,_)|matches!(h,Hit::Display(DisplayRequest::ApplyLayout{layout,..}) if layout.primary==2)));
            assert!(actions.iter().any(|(h,_)|matches!(h,Hit::Display(DisplayRequest::ApplyLayout{layout,..}) if !layout.extended)));
            assert!(!actions.iter().any(|(h,_)|matches!(h,Hit::Display(DisplayRequest::Apply{..}))));
            for(h,b) in actions.iter().filter(|(h,_)|matches!(h,Hit::Display(_)|Hit::DisplayMonitor(_)|Hit::DisplaySelect(_))){
                assert_eq!(hit(&view,width,compact,(f64::from(b.x+b.w/2.),f64::from(b.y+b.h/2.))),Some(*h));
            }
        }
    }
    #[test]
    fn display_read_only_never_exposes_mutating_hits() {
        let snapshot=SystemSnapshot::default();
        let control=display_control(false);
        let mut view=scene(&snapshot,Page::Display);view.control=&control;
        assert!(!action_bounds(&view,492.,false).iter().any(|(h,_)|matches!(h,Hit::Display(_))));
        assert_ne!(mode_label(&control.display.catalog.as_ref().unwrap().heads[0].modes[0]),
                   mode_label(&control.display.catalog.as_ref().unwrap().heads[0].modes[1]));
        let mut observed=display_control(false);
        let catalog=observed.display.catalog.as_mut().unwrap();
        catalog.current=None;
        for head in &mut catalog.heads {
            head.primary=false;head.current=None;
            for mode in &mut head.modes {mode.refresh_mhz=0;}
        }
        view.control=&observed;
        let groups=display_blocks(&view).unwrap();
        assert!(groups.iter().any(|b| matches!(b,Block::NativeHeading(v) if v=="Окно Veyra")));
        let all=groups.iter().filter_map(|b|match b{Block::NativeGroup(rows)=>Some(rows),_=>None}).flatten().collect::<Vec<_>>();
        assert!(all.iter().any(|r|r.title.contains("Частота неизвестна")));
        assert!(!all.iter().any(|r|matches!(&r.value,Value::Text(v) if v=="Дублирование")));
        for width in [260.,492.] {
            assert!(content_height(&view,width,width<400.).is_finite());
        }
    }

    #[test]
    fn footer_reports_current_direction_capability_pending_and_ack() {
        use crate::control_client::{ControlState, EndpointControl};
        let snapshot = SystemSnapshot {
            refreshed: true,
            ..Default::default()
        };
        let mut control = ControlState {
            connected: true,
            output: EndpointControl {
                volume_writable: true,
                ..Default::default()
            },
            brightness_writable: true,
            ..Default::default()
        };
        control.radio_authoritative = true;
        control.radio.wifi.enabled = Some(true);
        let status = |control: &ControlState, page, direction| {
            let mut s = scene(&snapshot, page);
            s.control = control;
            s.sound_direction = direction;
            refresh_status(&s)
        };
        assert_eq!(status(&control, Page::Sound, DeviceDirection::Output), "");
        assert_eq!(
            status(&control, Page::Sound, DeviceDirection::Input),
            ""
        );
        assert_eq!(status(&control, Page::Display, DeviceDirection::Output), "");
        assert_eq!(
            status(&control, Page::Wifi, DeviceDirection::Output),
            ""
        );
        control.pending = Some(ControlHit::Slider(ControlTarget::OutputVolume, 50));
        assert_eq!(status(&control, Page::Sound, DeviceDirection::Output), "");
        control.pending = None;
        control.busy = true;
        control.failed = true;
        assert_eq!(
            status(&control, Page::Sound, DeviceDirection::Output),
            "Состояние не подтверждено"
        );
        control.busy = false;
        control.failed = false;
        assert_eq!(status(&control, Page::Sound, DeviceDirection::Output), "");
        control.connected = false;
        assert_eq!(
            status(&control, Page::Sound, DeviceDirection::Output),
            ""
        );
    }

    #[test]
    fn radio_bounds_only_offer_verified_available_actions() {
        use crate::control_client::ControlState;
        use veyra_ui::network_ipc::{
            NetworkKey, RadioSnapshot, WifiCapabilities, WifiNetwork, WifiSnapshot,
        };
        let snapshot = SystemSnapshot::default();
        let connected = NetworkKey(1);
        let personal = NetworkKey(2);
        let unsupported = NetworkKey(3);
        let mut control = ControlState {
            connected: true,
            radio_authoritative: true,
            radio: RadioSnapshot {
                wifi: WifiSnapshot {
                    enabled: Some(true),
                    state: RadioState::Connected,
                    current: Some(connected),
                    networks: Some(vec![
                        WifiNetwork {
                            key: connected,
                            label: "Fixture active".into(),
                            signal: Some(72),
                            security: WifiSecurity::Personal,
                            saved: true,
                            active: true,
                            joinable: true,
                        },
                        WifiNetwork {
                            key: personal,
                            label: "Fixture protected".into(),
                            signal: Some(53),
                            security: WifiSecurity::Personal,
                            saved: false,
                            active: false,
                            joinable: true,
                        },
                        WifiNetwork {
                            key: unsupported,
                            label: "Fixture unsupported".into(),
                            signal: None,
                            security: WifiSecurity::Unsupported,
                            saved: false,
                            active: false,
                            joinable: false,
                        },
                    ]),
                    capabilities: WifiCapabilities {
                        power: true,
                        scan: true,
                        join: true,
                        disconnect: true,
                        remember: false,
                    },
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let mut s = scene(&snapshot, Page::Wifi);
        s.control = &control;
        let actions = action_bounds(&s, 492., false);
        for action in [
            WifiAction::Power(false),
            WifiAction::Scan,
            WifiAction::Disconnect,
            WifiAction::Join(personal),
        ] {
            let h = Hit::Radio(RadioAction::Wifi(action));
            let (_, b) = actions.iter().find(|(hit, _)| *hit == h).unwrap();
            assert_eq!(
                hit(
                    &s,
                    492.,
                    false,
                    (f64::from(b.x + b.w / 2.), f64::from(b.y + b.h / 2.))
                ),
                Some(h)
            );
        }
        assert!(
            !actions
                .iter()
                .any(|(h, _)| *h == Hit::Radio(RadioAction::Wifi(WifiAction::Join(unsupported))))
        );
        assert_eq!(refresh_status(&s), "");
        control.radio.pending = Some(RadioKind::WifiScan);
        let mut s = scene(&snapshot, Page::Wifi);
        s.control = &control;
        assert!(
            !action_bounds(&s, 492., false)
                .iter()
                .any(|(h, _)| matches!(h, Hit::Radio(_)))
        );
        assert_eq!(refresh_status(&s), "Применение…");
        control.radio.pending = None;
        control.connected = false;
        let mut s = scene(&snapshot, Page::Wifi);
        s.control = &control;
        assert!(
            !action_bounds(&s, 492., false)
                .iter()
                .any(|(h, _)| matches!(h, Hit::Radio(_)))
        );
    }

    #[test]
    fn unavailable_snapshot_never_creates_fake_controls() {
        let s = SystemSnapshot::default();
        let wifi = scene(&s, Page::Wifi);
        let b = blocks(&wifi);
        let Block::Group(rows) = &b[0] else { panic!() };
        assert!(matches!(rows[0].value, Value::Toggle(None, _)));
        assert!(hit(&wifi, 492., false, (450., 24.)).is_none());
        let battery = scene(&s, Page::Battery);
        let b = blocks(&battery);
        let Block::Group(rows) = &b[0] else { panic!() };
        assert!(matches!(&rows[0].value,Value::Text(value) if value==UNAVAILABLE));
    }
    #[test]
    fn live_sound_hits_match_actual_row_geometry_and_capabilities() {
        use crate::control_client::{ControlState, DeviceChoice, EndpointControl};
        use crate::hardware_data::{AudioEndpoint, BrightnessData};
        let mut snapshot = SystemSnapshot::default();
        snapshot.hardware.audio.output = Some(AudioEndpoint {
            name: Some("Fixture speaker".into()),
            volume_percent: Some(55),
            muted: Some(false),
        });
        snapshot.hardware.audio.input = Some(AudioEndpoint {
            name: Some("Fixture microphone".into()),
            volume_percent: Some(32),
            muted: Some(true),
        });
        snapshot.hardware.brightness = Some(BrightnessData { percent: 72 });
        let first = DeviceKey { id: 1, serial: 100 };
        let other = DeviceKey { id: 2, serial: 101 };
        let mut control = ControlState {
            connected: true,
            output: EndpointControl {
                volume_writable: true,
                mute_writable: true,
                device_writable: true,
                selected: Some(first),
                devices_available: true,
                devices: vec![
                    DeviceChoice {
                        token: first,
                        name: "Fixture speaker".into(),
                    },
                    DeviceChoice {
                        token: other,
                        name: "Second fixture speaker".into(),
                    },
                ],
            },
            input: EndpointControl {
                volume_writable: true,
                mute_writable: true,
                ..Default::default()
            },
            brightness_writable: true,
            ..Default::default()
        };
        let mut s = scene(&snapshot, Page::Sound);
        s.control = &control;
        for width in [356., 492.] {
            let actions = action_bounds(&s, width, width < 400.);
            let (_, slider) = actions
                .iter()
                .find(|(h, _)| {
                    matches!(
                        h,
                        Hit::Control(ControlHit::Slider(ControlTarget::OutputVolume, _))
                    )
                })
                .unwrap();
            let (_, direction) = actions
                .iter()
                .find(|(h, _)| *h == Hit::SoundDirection(DeviceDirection::Output))
                .unwrap();
            let (_, mute) = actions
                .iter()
                .find(|(h, _)| *h == Hit::Control(ControlHit::Mute(DeviceDirection::Output, true)))
                .unwrap();
            assert!(direction.y + direction.h < slider.y && mute.y > slider.y + slider.h);
            assert_eq!(slider.h, 24.);
            if width >= 492. {
                assert_eq!(slider.w, 205.);
            } else {
                assert!(slider.w < 205.);
            }
            for percent in [0, 25, 55, 100] {
                let g = SliderGeometry::new(*slider);
                let point = (
                    f64::from(g.thumb_center(percent)),
                    f64::from(slider.y + slider.h / 2.),
                );
                assert_eq!(
                    hit(&s, width, width < 400., point),
                    Some(Hit::Control(ControlHit::Slider(
                        ControlTarget::OutputVolume,
                        percent
                    )))
                );
                assert_eq!(
                    control_value(&s, width, width < 400., ControlTarget::OutputVolume, point),
                    Some(percent)
                );
                // Additional 4pt vertically on either side of visual knob,
                // same exact percent and no adjacent-row dispatch.
                assert_eq!(
                    hit(&s,width,width<400.,(point.0,f64::from(slider.y+0.5))),
                    Some(Hit::Control(ControlHit::Slider(ControlTarget::OutputVolume,percent)))
                );
            }
            assert!(
                actions
                    .iter()
                    .any(|(h, _)| *h == Hit::SoundDirection(DeviceDirection::Input))
            );
            assert!(
                actions
                    .iter()
                    .any(|(h, _)| *h
                        == Hit::Control(ControlHit::Mute(DeviceDirection::Output, true)))
            );
            assert!(actions.iter().any(
                |(h, _)| *h == Hit::Control(ControlHit::Device(DeviceDirection::Output, other))
            ));
            assert!(!actions.iter().any(
                |(h, _)| *h == Hit::Control(ControlHit::Device(DeviceDirection::Output, first))
            ));
            assert!(
                control_value(
                    &s,
                    width,
                    width < 400.,
                    ControlTarget::InputVolume,
                    (0., 0.)
                )
                .is_none()
            );
        }
        s.sound_direction = DeviceDirection::Input;
        let actions = action_bounds(&s, 492., false);
        assert!(
            actions
                .iter()
                .any(|(h, _)| *h == Hit::Control(ControlHit::Mute(DeviceDirection::Input, false)))
        );
        assert!(!actions.iter().any(|(h, _)| matches!(
            h,
            Hit::Control(ControlHit::Slider(ControlTarget::OutputVolume, _))
        )));
        let mut s = scene(&snapshot, Page::Display);
        s.control = &control;
        let (_, slider) = action_bounds(&s, 492., false)
            .into_iter()
            .find(|(h, _)| {
                matches!(
                    h,
                    Hit::Control(ControlHit::Slider(ControlTarget::Brightness, _))
                )
            })
            .unwrap();
        assert_eq!(
            control_value(
                &s,
                492.,
                false,
                ControlTarget::Brightness,
                (-100., f64::from(slider.y + 8.))
            ),
            Some(5)
        );
        control.busy = true;
        let mut s = scene(&snapshot, Page::Sound);
        s.control = &control;
        assert!(
            !action_bounds(&s, 492., false)
                .iter()
                .any(|(h, _)| matches!(h, Hit::Control(_)))
        );
        assert!(
            action_bounds(&s, 492., false)
                .iter()
                .any(|(h, _)| *h == Hit::SoundDirection(DeviceDirection::Input))
        );
    }

    #[test]
    fn released_slider_follows_proposal_but_keeps_confirmed_value() {
        use crate::control_client::ControlState;
        let snapshot = SystemSnapshot::default();
        let control = ControlState {
            drag: Some((ControlTarget::OutputVolume, 75)),
            busy: true,
            ..Default::default()
        };
        let mut scene = scene(&snapshot, Page::Sound);
        scene.control = &control;
        assert_eq!(refresh_status(&scene), "");
        let idle = self::scene(&snapshot, Page::Sound);
        assert_eq!(
            content_height(&scene, 492., false),
            content_height(&idle, 492., false)
        );
        let fonts = Fonts::load().unwrap();
        let row = Box2::at(1., 1., 490., 34.);
        let geometry = slider_geometry(row, ControlTarget::OutputVolume);
        for scale in [1, 2] {
            for dark in [false, true] {
                let palette = view::pane_palette(dark);
                let mut p = Painter::new(492, 36, scale, &fonts).unwrap();
                p.fill(Box2::at(0., 0., 492., 36.), 0., palette.card);
                draw_range(
                    &mut p,
                    row,
                    "Громкость вывода",
                    Some(55),
                    SliderGlyph::Speaker,
                    "Недоступно",
                    ControlTarget::OutputVolume,
                    &scene,
                    scale,
                    dark,
                    palette,
                );
                let image = p.finish();
                let color = |x: f32| {
                    let c = image
                        .pixel((x * scale as f32).round() as u32, 18 * scale)
                        .unwrap();
                    [c.red(), c.green(), c.blue()]
                };
                assert_eq!(
                    color(geometry.thumb_center(75)),
                    theme_color(dark, 0xffffff, 0xe2e2e2)
                );
                assert_eq!(
                    color(geometry.thumb_center(55)),
                    controls::settings_control_accent(dark)
                );
            }
        }
    }

    #[test]
    fn system_pages_have_no_debug_footer_and_keep_exceptional_status() {
        for snapshot in [
            SystemSnapshot::default(),
            SystemSnapshot { loading: true, ..Default::default() },
            SystemSnapshot { refreshed: true, ..Default::default() },
            SystemSnapshot { loading: true, refreshed: true, ..Default::default() },
        ] {
            let general = scene(&snapshot, Page::General);
            assert!(blocks(&general).iter().all(|b| !matches!(b, Block::Hint(_) | Block::Status(_))));
            for page in [Page::Wifi, Page::Bluetooth, Page::Display, Page::Sound, Page::Battery] {
                let device = scene(&snapshot, page);
                // No generic read-only label, no loading flash after first observation.
                if snapshot.refreshed {
                    assert_eq!(refresh_status(&device), "");
                }
                for width in [356., 492.] {
                    assert!(content_height(&device, width, width < 400.).is_finite());
                }
            }
        }
        let missing = SystemSnapshot::default();
        assert!(blocks(&scene(&missing, Page::Sound)).iter()
            .any(|b| matches!(b, Block::Status(text) if text == "Данные недоступны")));
    }
    #[test]
    fn native_cards_have_inset_hairline_and_no_outside_frame_both_scales() {
        let snapshot = SystemSnapshot::default();
        let fonts = Fonts::load().unwrap();
        let scene = scene(&snapshot, Page::General);
        for dark in [false, true] {
            for scale in [1, 2] {
                let palette = view::pane_palette(dark);
                let mut p = Painter::new(492, 470, scale, &fonts).unwrap();
                p.fill(Box2::at(0., 0., 492., 470.), 0., palette.surface);
                draw(&mut p, &scene, 492., false, scale, 0., dark);
                let image = p.finish();
                let pix = |x: u32, y: u32| {
                    let c = image.pixel(x * scale, y * scale).unwrap();
                    [c.red(), c.green(), c.blue()]
                };
                // First real General two-row group begins at y139. Its
                // 36px row height and y176 separator are unchanged.
                assert_eq!(pix(2, 160), palette.card);
                assert_eq!(pix(4, 176), palette.card);
                assert_eq!(pix(240, 176), palette.rule);
                assert_eq!(pix(0, 139), palette.surface);
            }
        }
    }
    #[test]
    fn wifi_current_saved_and_other_groups_use_actual_records_once() {
        use crate::control_client::ControlState;
        use veyra_ui::network_ipc::{
            NetworkKey, RadioSnapshot, WifiCapabilities, WifiNetwork, WifiSnapshot,
        };
        let snapshot = SystemSnapshot::default();
        let row = |id, label: &str, saved, active| WifiNetwork {
            key: NetworkKey(id),
            label: label.into(),
            signal: Some(65),
            security: WifiSecurity::Personal,
            saved,
            active,
            joinable: true,
        };
        let control = ControlState {
            connected: true,
            radio_authoritative: true,
            radio: RadioSnapshot {
                wifi: WifiSnapshot {
                    enabled: Some(true),
                    state: RadioState::Connected,
                    current: Some(NetworkKey(1)),
                    networks: Some(vec![
                        row(1, "Fixture current", true, true),
                        row(2, "Fixture known", true, false),
                        row(3, "Fixture other", false, false),
                    ]),
                    capabilities: WifiCapabilities {
                        power: true,
                        scan: true,
                        join: true,
                        disconnect: true,
                        remember: false,
                    },
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let mut scene = scene(&snapshot, Page::Wifi);
        scene.control = &control;
        let blocks = live_wifi_blocks(&scene);
        let groups: Vec<_> = blocks
            .iter()
            .filter_map(|block| {
                if let Block::Group(rows) = block {
                    Some(rows)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].len(), 2);
        assert_eq!(groups[0][1].title, "Fixture current");
        assert_eq!(groups[1][0].title, "Fixture known");
        assert_eq!(groups[2][0].title, "Fixture other");
        for width in [280., 492.] {
            let actions = action_bounds(&scene, width, width < 400.);
            let count = |a| actions.iter().filter(|(h, _)| *h == Hit::Radio(a)).count();
            assert_eq!(count(RadioAction::Wifi(WifiAction::Disconnect)), 1);
            assert_eq!(count(RadioAction::Wifi(WifiAction::Join(NetworkKey(2)))), 1);
            assert_eq!(count(RadioAction::Wifi(WifiAction::Join(NetworkKey(3)))), 1);
            assert_eq!(count(RadioAction::Wifi(WifiAction::Scan)), 1);
        }
    }
    #[test]
    fn sound_default_device_uses_neutral_not_unfocused_accent() {
        use crate::control_client::{ControlState, DeviceChoice, EndpointControl};
        use crate::hardware_data::AudioEndpoint;
        let mut snapshot = SystemSnapshot::default();
        snapshot.hardware.audio.output = Some(AudioEndpoint {
            name: Some("Fixture".into()),
            volume_percent: Some(46),
            muted: Some(false),
        });
        let key = DeviceKey { id: 7, serial: 9 };
        let control = ControlState {
            connected: true,
            output: EndpointControl {
                selected: Some(key),
                devices: vec![DeviceChoice {
                    name: "Fixture".into(),
                    token: key,
                }],
                devices_available: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut scene = scene(&snapshot, Page::Sound);
        scene.control = &control;
        let fonts = Fonts::load().unwrap();
        for dark in [false, true] {
            for scale in [1, 2] {
                let mut p = Painter::new(492, 240, scale, &fonts).unwrap();
                p.fill(
                    Box2::at(0., 0., 492., 240.),
                    0.,
                    view::pane_palette(dark).surface,
                );
                draw(&mut p, &scene, 492., false, scale, 0., dark);
                let im = p.finish();
                // Heading23, group top+1, segment44, header28, selected24.
                let pixel = im.pixel(240 * scale, 106 * scale).unwrap();
                assert_eq!(
                    [pixel.red(), pixel.green(), pixel.blue()],
                    theme_color(dark, 0xdddddd, 0x555356)
                );
            }
        }
    }
    #[test]
    fn all_live_pages_have_finite_responsive_heights() {
        let s = SystemSnapshot::default();
        for page in [
            Page::Wifi,
            Page::Bluetooth,
            Page::General,
            Page::Display,
            Page::Sound,
            Page::Battery,
        ] {
            let scene = scene(&s, page);
            for width in [356., 492.] {
                let h = content_height(&scene, width, width < 400.);
                assert!(h.is_finite() && h > 100. && h < 1200.);
            }
        }
    }
}
