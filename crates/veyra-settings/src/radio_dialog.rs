//! Explicit local authorization and one-time pairing challenges.
//! No input text is given to renderer, Debug, logs, argv, or clipboard.
use crate::radio_view::{RadioDialogIcon, RadioDialogView, RadioFieldView};
use veyra_ui::network_ipc::{
    BluetoothAction, NetworkKey, PairPrompt, PairPromptKind, PairResponse, RadioAction,
    RadioSnapshot, Secret, WifiAction,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputKind {
    Wifi,
    Pin,
    Passkey,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    Action(RadioAction),
    Pair(u64),
}
pub(crate) struct Dialog {
    pub purpose: Purpose,
    pub generation: u64,
    pub view: RadioDialogView,
    kind: Option<InputKind>,
    secret: Secret,
}
impl Dialog {
    pub fn action(action: RadioAction, generation: u64, radio: &RadioSnapshot) -> Option<Self> {
        let secret = action.requires_secret(radio);
        let remember=matches!(action,RadioAction::Wifi(WifiAction::Join(key)) if RadioAction::Wifi(WifiAction::RememberJoin(key)).available(radio));
        if !action.requires_confirmation(radio) && !secret && !remember {
            return None;
        }
        let (icon, title, message, confirm) = match action {
            RadioAction::Wifi(WifiAction::Power(false)) => (
                RadioDialogIcon::Wifi,
                "Выключить Wi-Fi?",
                "Текущее сетевое соединение будет разорвано.".to_owned(),
                "Выключить",
            ),
            RadioAction::Wifi(WifiAction::Disconnect) => (
                RadioDialogIcon::Wifi,
                "Отключиться от сети?",
                "Текущее сетевое соединение будет разорвано.".into(),
                "Отключить",
            ),
            RadioAction::Wifi(WifiAction::Join(key)) => {
                let label = radio
                    .wifi
                    .networks
                    .as_ref()?
                    .iter()
                    .find(|n| n.key == key)?
                    .label
                    .as_str();
                let info = if secret {
                    if action.requires_confirmation(radio) {
                        format!(
                            "Текущее соединение может быть разорвано. Введите пароль для сети «{label}»."
                        )
                    } else {
                        format!("Введите пароль для сети «{label}».")
                    }
                } else {
                    format!(
                        "Подключиться к сети «{label}»? Текущее соединение может быть разорвано."
                    )
                };
                (
                    RadioDialogIcon::Wifi,
                    "Подключение к Wi-Fi",
                    info,
                    "Подключить",
                )
            }
            RadioAction::Bluetooth(BluetoothAction::Power(false)) => (
                RadioDialogIcon::Bluetooth,
                "Выключить Bluetooth?",
                "Подключённые Bluetooth-устройства будут отключены.".into(),
                "Выключить",
            ),
            RadioAction::Bluetooth(BluetoothAction::Pair(key)) => (
                RadioDialogIcon::Bluetooth,
                "Сопряжение Bluetooth",
                format!(
                    "Создать пару с устройством «{}»? Если потребуется, подтвердите код или введите PIN.",
                    bt_label(radio, key)?
                ),
                "Создать пару",
            ),
            RadioAction::Bluetooth(BluetoothAction::Disconnect(key)) => (
                RadioDialogIcon::Bluetooth,
                "Отключить устройство?",
                format!("Устройство «{}» будет отключено.", bt_label(radio, key)?),
                "Отключить",
            ),
            _ => return None,
        };
        let kind = secret.then_some(InputKind::Wifi);
        let mut dialog=Self::new(
            Purpose::Action(action),
            generation,
            icon,
            title,
            message,
            kind,
            None,
            confirm,
        );
        if remember {dialog.view.remember=Some(false);}
        Some(dialog)
    }
    pub fn prompt(prompt: &PairPrompt, generation: u64, radio: &RadioSnapshot) -> Option<Self> {
        let label = bt_label(radio, prompt.device)?;
        let (message, kind, code, confirm) = match &prompt.kind {
            PairPromptKind::EnterPin => (
                format!("Введите PIN-код, показанный устройством «{label}»."),
                Some(InputKind::Pin),
                None,
                "Продолжить",
            ),
            PairPromptKind::EnterPasskey => (
                format!("Введите шестизначный код устройства «{label}»."),
                Some(InputKind::Passkey),
                None,
                "Продолжить",
            ),
            PairPromptKind::ConfirmPasskey(code) => (
                format!("Убедитесь, что на устройстве «{label}» показан такой же код."),
                None,
                Some(format!("{code:06}")),
                "Подтвердить",
            ),
            PairPromptKind::ConfirmDevice => (
                format!("Разрешить сопряжение с устройством «{label}»?"),
                None,
                None,
                "Подтвердить",
            ),
            PairPromptKind::DisplayPasskey(code) => (
                format!("Введите этот код на устройстве «{label}». Затем нажмите «Готово»."),
                None,
                Some(format!("{code:06}")),
                "Готово",
            ),
            PairPromptKind::DisplayPin(pin) => (
                format!("Введите этот PIN на устройстве «{label}». Затем нажмите «Готово»."),
                None,
                Some(pin.clone()),
                "Готово",
            ),
        };
        Some(Self::new(
            Purpose::Pair(prompt.token),
            generation,
            RadioDialogIcon::Bluetooth,
            "Сопряжение Bluetooth",
            message,
            kind,
            code,
            confirm,
        ))
    }
    #[allow(clippy::too_many_arguments)]
    fn new(
        purpose: Purpose,
        generation: u64,
        icon: RadioDialogIcon,
        title: &str,
        message: String,
        kind: Option<InputKind>,
        code: Option<String>,
        confirm: &'static str,
    ) -> Self {
        let field = kind.map(|kind| RadioFieldView {
            label: match kind {
                InputKind::Wifi => "Пароль",
                InputKind::Pin => "PIN-код",
                InputKind::Passkey => "Код",
            },
            focused: true,
            masked_len: 0,
        });
        Self {
            purpose,
            generation,
            kind,
            secret: Secret::default(),
            view: RadioDialogView {
                icon,
                title: title.into(),
                message,
                field,
                code,
                confirm_label: Some(confirm),
                cancel_label: "Отмена",
                can_submit: kind.is_none(),
                remember:None,
                remember_focused:false,
            },
        }
    }
    pub fn submission_action(&self,action:RadioAction)->RadioAction {
        match (action,self.view.remember) {
            (RadioAction::Wifi(WifiAction::Join(key)),Some(true))=>RadioAction::Wifi(WifiAction::RememberJoin(key)),
            _=>action,
        }
    }
    pub fn remember_focus(&mut self,focused:bool){
        if self.view.remember.is_none(){return;}
        self.view.remember_focused=focused;
        if let Some(field)=self.view.field.as_mut(){field.focused=!focused;}
    }
    pub fn toggle_remember(&mut self){
        if let Some(value)=self.view.remember.as_mut(){*value=!*value;}
    }
    pub fn input(&mut self, text: &str) {
        if self.view.remember_focused{return;}
        let Some(kind) = self.kind else {
            return;
        };
        for c in text.chars() {
            let allowed = match kind {
                InputKind::Wifi => !c.is_control(),
                InputKind::Pin => self.secret.len() < 16 && c.is_ascii_alphanumeric(),
                InputKind::Passkey => self.secret.len() < 6 && c.is_ascii_digit(),
            };
            if allowed {
                self.secret.push(c);
            }
        }
        self.refresh();
    }
    pub fn backspace(&mut self) {
        if self.view.remember_focused{return;}
        self.secret.pop();
        self.refresh();
    }
    pub fn clear(&mut self) {
        if self.view.remember_focused{return;}
        self.secret.clear();
        self.refresh();
    }
    fn refresh(&mut self) {
        if let Some(field) = self.view.field.as_mut() {
            field.masked_len = self.secret.masked_len();
        }
        self.view.can_submit = match self.kind {
            None => true,
            Some(InputKind::Passkey) => self.secret.len() == 6,
            Some(InputKind::Wifi | InputKind::Pin) => !self.secret.is_empty(),
        };
    }
    pub fn take_secret(&mut self) -> Option<Secret> {
        self.kind.map(|_| std::mem::take(&mut self.secret))
    }
    pub fn response(&mut self, accepted: bool) -> Option<PairResponse> {
        let Purpose::Pair(token) = self.purpose else {
            return None;
        };
        Some(PairResponse {
            token,
            accepted,
            secret: if accepted { self.take_secret() } else { None },
        })
    }
}
impl Drop for Dialog {
    fn drop(&mut self) {
        if let Some(code) = &mut self.view.code {
            // SAFETY: wiping replaces UTF-8 bytes by valid ASCII NUL bytes;
            // the transient code is discarded immediately afterward.
            veyra_ui::network_ipc::wipe(unsafe { code.as_mut_vec() });
        }
    }
}
fn bt_label(radio: &RadioSnapshot, key: NetworkKey) -> Option<&str> {
    radio
        .bluetooth
        .devices
        .as_ref()?
        .iter()
        .find(|device| device.key == key)
        .map(|d| d.label.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use veyra_ui::network_ipc::{BluetoothDevice, BluetoothSnapshot};
    fn state() -> RadioSnapshot {
        RadioSnapshot {
            bluetooth: BluetoothSnapshot {
                devices: Some(vec![BluetoothDevice {
                    key: NetworkKey(1),
                    label: "QA Device".into(),
                    paired: false,
                    connected: false,
                    pairable: true,
                    connectable: false,
                }]),
                ..Default::default()
            },
            ..Default::default()
        }
    }
    #[test]
    fn remember_checkbox_defaults_off_and_only_for_new_authorized_network(){
        use veyra_ui::network_ipc::{NetworkKey,WifiNetwork,WifiSecurity,WifiSnapshot,WifiCapabilities,RadioState};
        let key=NetworkKey(4);
        let action=RadioAction::Wifi(WifiAction::Join(key));
        let mut r=RadioSnapshot{wifi:WifiSnapshot{
            enabled:Some(true),state:RadioState::Disconnected,current:None,
            networks:Some(vec![WifiNetwork{key,label:"QA Open".into(),signal:Some(80),
                security:WifiSecurity::Open,saved:false,active:false,joinable:true}]),
            capabilities:WifiCapabilities{join:true,remember:true,..Default::default()},
        },..Default::default()};
        let mut dialog=Dialog::action(action,3,&r).unwrap();
        assert_eq!(dialog.view.remember,Some(false));
        assert_eq!(dialog.submission_action(action),action);
        dialog.toggle_remember();
        assert_eq!(dialog.submission_action(action),RadioAction::Wifi(WifiAction::RememberJoin(key)));
        dialog.toggle_remember();
        assert_eq!(dialog.submission_action(action),action);
        r.wifi.capabilities.remember=false;
        assert!(Dialog::action(action,3,&r).is_none());
        r.wifi.capabilities.remember=true;
        r.wifi.networks.as_mut().unwrap()[0].saved=true;
        assert!(Dialog::action(action,3,&r).is_none());
    }
    #[test]
    fn protected_join_warns_before_active_link_is_disrupted() {
        use veyra_ui::network_ipc::{
            RadioState, WifiCapabilities, WifiNetwork, WifiSecurity, WifiSnapshot,
        };
        let state = RadioSnapshot {
            wifi: WifiSnapshot {
                enabled: Some(true),
                state: RadioState::Connected,
                current: Some(NetworkKey(9)),
                networks: Some(vec![WifiNetwork {
                    key: NetworkKey(1),
                    label: "QA Network".into(),
                    signal: Some(95),
                    security: WifiSecurity::Personal,
                    saved: false,
                    active: false,
                    joinable: true,
                }]),
                capabilities: WifiCapabilities {
                    join: true,
                    ..Default::default()
                },
            },
            ..Default::default()
        };
        let action = RadioAction::Wifi(WifiAction::Join(NetworkKey(1)));
        let dialog = Dialog::action(action, 2, &state).unwrap();
        assert!(
            dialog
                .view
                .message
                .contains("Текущее соединение может быть разорвано")
        );
        assert!(dialog.view.field.is_some() && !dialog.view.can_submit);
    }
    #[test]
    fn passkey_only_six_digits_and_no_secret_in_view() {
        let p = PairPrompt {
            token: 1,
            device: NetworkKey(1),
            kind: PairPromptKind::EnterPasskey,
        };
        let mut d = Dialog::prompt(&p, 3, &state()).unwrap();
        d.input("a1234");
        assert_eq!(d.view.field.as_ref().unwrap().masked_len, 4);
        assert!(!d.view.can_submit);
        assert!(d.view.code.is_none());
        d.input("56x7");
        assert_eq!(d.view.field.as_ref().unwrap().masked_len, 6);
        assert!(d.view.can_submit);
        assert!(d.response(true).unwrap().valid_for(&p));
    }
    #[test]
    fn compare_requires_explicit_submit_and_cancel_sends_no_secret() {
        let p = PairPrompt {
            token: 2,
            device: NetworkKey(1),
            kind: PairPromptKind::ConfirmPasskey(123),
        };
        let mut d = Dialog::prompt(&p, 4, &state()).unwrap();
        assert_eq!(d.view.code.as_deref(), Some("000123"));
        let answer = d.response(false).unwrap();
        assert!(!answer.accepted && answer.secret.is_none());
        assert!(answer.valid_for(&p));
    }
}
