//! Installer plan + private regular-file rehearsal. Never opens /dev or mounts.
pub mod image;
pub mod discovery;

pub const SECTOR: u64 = 512;
pub const MIB: u64 = 1024 * 1024;
pub const GIB: u64 = 1024 * MIB;
pub const MIN_DISK: u64 = 16 * GIB;
pub const TEST_DISK_BYTES: u64 = 24 * GIB;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Russian,
    Ukrainian,
    English,
}
impl Language {
    pub const ALL: [Self; 3] = [Self::Russian, Self::Ukrainian, Self::English];
    pub fn name(self) -> &'static str {
        match self {
            Self::Russian => "Русский",
            Self::Ukrainian => "Українська",
            Self::English => "English",
        }
    }
    pub fn locale(self) -> &'static str {
        match self {
            Self::Russian => "ru_RU.UTF-8",
            Self::Ukrainian => "uk_UA.UTF-8",
            Self::English => "en_US.UTF-8",
        }
    }
    pub fn tr<'a>(self, ru: &'a str, uk: &'a str, en: &'a str) -> &'a str {
        match self {
            Self::Russian => ru,
            Self::Ukrainian => uk,
            Self::English => en,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keyboard {
    Us,
    Ru,
    Ua,
    Pl,
    De,
    Fr,
    Es,
    It,
}
impl Keyboard {
    pub const ALL: [Self; 8] = [
        Self::Us,
        Self::Ru,
        Self::Ua,
        Self::Pl,
        Self::De,
        Self::Fr,
        Self::Es,
        Self::It,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Us => "English (US)",
            Self::Ru => "Русский",
            Self::Ua => "Українська",
            Self::Pl => "Polski",
            Self::De => "Deutsch",
            Self::Fr => "Français",
            Self::Es => "Español",
            Self::It => "Italiano",
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::Us => "us",
            Self::Ru => "ru",
            Self::Ua => "ua",
            Self::Pl => "pl",
            Self::De => "de",
            Self::Fr => "fr",
            Self::Es => "es",
            Self::It => "it",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Kyiv,
    Warsaw,
    Utc,
}
impl Zone {
    pub const ALL: [Self; 3] = [Self::Kyiv, Self::Warsaw, Self::Utc];
    pub fn name(self) -> &'static str {
        match self {
            Self::Kyiv => "Europe/Kyiv",
            Self::Warsaw => "Europe/Warsaw",
            Self::Utc => "UTC",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disk {
    Test,
    Physical,
    LiveMedia,
    Mounted,
}
impl Disk {
    pub const ALL: [Self; 3] = [Self::Test, Self::LiveMedia, Self::Mounted];
    pub fn enabled(self) -> bool {
        matches!(self, Self::Test | Self::Physical)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choices {
    pub language: Language,
    pub keyboards: Vec<Keyboard>,
    pub zone: Zone,
    pub disk: Option<Disk>,
    pub username: String,
    pub hostname: String,
    pub confirmed: bool,
    pub password_requested: bool,
    pub login_keyboard:Option<Keyboard>,
}
impl Default for Choices {
    fn default() -> Self {
        Self {
            language: Language::Russian,
            keyboards: vec![Keyboard::Us],
            zone: Zone::Kyiv,
            disk: None,
            username: "veyra".into(),
            hostname: "veyra-pc".into(),
            confirmed: false,
            password_requested: false,
            login_keyboard:None,
        }
    }
}
pub const MAX_KEYBOARDS: usize = 4;
impl Choices {
    pub fn login_keyboard(&self)->Keyboard{self.login_keyboard.filter(|k|self.keyboards.contains(k)).unwrap_or_else(||self.keyboards.first().copied().unwrap_or(Keyboard::Us))}
    pub fn valid_keyboards(&self) -> bool {
        (1..=MAX_KEYBOARDS).contains(&self.keyboards.len())
            && self
                .keyboards
                .iter()
                .enumerate()
                .all(|(i, k)| !self.keyboards[..i].contains(k))
    }
    pub fn can_toggle_keyboard(&self, k: Keyboard) -> bool {
        if self.keyboards.contains(&k) {
            self.keyboards.len() > 1
        } else {
            self.keyboards.len() < MAX_KEYBOARDS
        }
    }
    pub fn toggle_keyboard(&mut self, k: Keyboard) -> bool {
        if !self.can_toggle_keyboard(k) {
            return false;
        }
        if let Some(i) = self.keyboards.iter().position(|&a| a == k) {
            self.keyboards.remove(i);
        } else {
            self.keyboards.push(k);
        }
        self.confirmed = false;
        true
    }
    pub fn make_primary(&mut self, k: Keyboard) -> bool {
        let Some(i) = self.keyboards.iter().position(|&a| a == k) else {
            return false;
        };
        self.keyboards.remove(i);
        self.keyboards.insert(0, k);
        self.confirmed = false;
        true
    }
    pub fn select_primary(&mut self, k: Keyboard) {
        if self.keyboards.first() != Some(&k) {
            self.keyboards = vec![k];
            self.confirmed = false;
        }
    }
    pub fn add_secondary(&mut self, k: Keyboard) -> bool {
        if self.keyboards.contains(&k) || self.keyboards.len() >= MAX_KEYBOARDS {
            return false;
        }
        self.keyboards.push(k);
        self.confirmed = false;
        true
    }
    pub fn remove_secondary(&mut self, k: Keyboard) -> bool {
        if self.keyboards.first() == Some(&k) {
            return false;
        }
        let Some(i) = self.keyboards.iter().position(|&x| x == k) else {
            return false;
        };
        self.keyboards.remove(i);
        self.confirmed = false;
        true
    }
    pub fn keyboard_list(&self) -> String {
        self.keyboards
            .iter()
            .map(|k| k.id())
            .collect::<Vec<_>>()
            .join(",")
    }
}
pub fn valid_username(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=32).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(*c, b'-' | b'_'))
        && !matches!(
            s,
            "root" | "daemon" | "bin" | "sys" | "nobody" | "wheel" | "admin" | "seatd" | "systemd" | "dbus"
        )
}
pub fn valid_hostname(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=63).contains(&b.len())
        && b[0].is_ascii_alphanumeric()
        && b[b.len() - 1].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Partition {
    pub start: u64,
    pub sectors: u64,
}
impl Partition {
    pub fn offset(self) -> u64 {
        self.start * SECTOR
    }
    pub fn bytes(self) -> u64 {
        self.sectors * SECTOR
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub bytes: u64,
    pub esp: Partition,
    pub root: Partition,
    pub locale: &'static str,
    pub keyboard: &'static str,
    pub keyboards: String,
    pub zone: &'static str,
    pub username: String,
    pub hostname: String,
    pub password_requested: bool,
}
impl Plan {
    pub fn from_choices(c: &Choices) -> Result<Self, &'static str> {
        if c.disk != Some(Disk::Test) {
            return Err("Only the disposable virtual disk is eligible");
        }
        if !valid_username(&c.username) || !valid_hostname(&c.hostname) {
            return Err("Invalid account or host name");
        }
        if !c.valid_keyboards() {
            return Err("Invalid keyboard selection");
        }
        if !c.confirmed {
            return Err("Confirmation is required");
        }
        Self::layout(TEST_DISK_BYTES, c)
    }
    fn layout(bytes: u64, c: &Choices) -> Result<Self, &'static str> {
        if bytes < MIN_DISK || bytes % SECTOR != 0 || bytes > 64 * GIB {
            return Err("Unsupported disk capacity");
        }
        let esp = Partition {
            start: MIB / SECTOR,
            sectors: 512 * MIB / SECTOR,
        };
        let start = esp.start + esp.sectors;
        // End aligned down to 1MiB; leave a whole MiB for backup GPT.
        let end = (bytes / MIB - 1) * (MIB / SECTOR);
        let root = Partition {
            start,
            sectors: end.checked_sub(start).ok_or("disk too small")?,
        };
        Ok(Self {
            bytes,
            esp,
            root,
            locale: c.language.locale(),
            keyboard: c.keyboards.first().ok_or("No keyboard")?.id(),
            keyboards: c.keyboard_list(),
            zone: c.zone.name(),
            username: c.username.clone(),
            hostname: c.hostname.clone(),
            password_requested: c.password_requested,
        })
    }
    pub fn gpt_script(&self) -> String {
        format!(
            "label: gpt\nunit: sectors\nstart={}, size={}, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B, name=\"VEYRA-EFI\"\nstart={}, size={}, type=0FC63DAF-8483-4772-8E79-3D69D8477DE4, name=\"VEYRA-ROOT\"\n",
            self.esp.start, self.esp.sectors, self.root.start, self.root.sectors
        )
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Splash,
    Live,
    Welcome,
    Keyboard,
    KeyboardOffer,
    KeyboardExtra,
    Region,
    Disk,
    Account,
    Review,
    Installing,
    Done,
    Failed,
}
impl Step {
    pub fn next(self, c: &Choices) -> Option<Self> {
        Some(match self {
            Self::Splash => Self::Welcome,
            Self::Live => Self::Splash,
            Self::Welcome => Self::Keyboard,
            Self::Keyboard if c.valid_keyboards() => Self::KeyboardOffer,
            Self::KeyboardOffer if c.valid_keyboards() => Self::Region,
            Self::KeyboardExtra if c.valid_keyboards() && c.keyboards.len() < MAX_KEYBOARDS => {
                Self::KeyboardOffer
            }
            Self::Region => Self::Disk,
            Self::Disk if matches!(c.disk, Some(Disk::Test | Disk::Physical)) => Self::Account,
            Self::Account if valid_username(&c.username) && valid_hostname(&c.hostname) => {
                Self::Review
            }
            Self::Review if Plan::from_choices(c).is_ok() ||
            (c.disk == Some(Disk::Physical) && c.confirmed && c.valid_keyboards()
            && valid_username(&c.username) && valid_hostname(&c.hostname)) => Self::Installing,
            _ => return None,
        })
    }
    pub fn back(self) -> Option<Self> {
        Some(match self {
            Self::Welcome => Self::Splash,
            Self::Keyboard => Self::Welcome,
            Self::KeyboardOffer => Self::Keyboard,
            Self::KeyboardExtra => Self::KeyboardOffer,
            Self::Region => Self::KeyboardOffer,
            Self::Disk => Self::Region,
            Self::Account => Self::Disk,
            Self::Review => Self::Account,
            _ => return None,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn permitted() -> Choices {
        Choices {
            disk: Some(Disk::Test),
            confirmed: true,
            ..Choices::default()
        }
    }
    #[test]
    fn confirmation_required_and_protected_disks_never_eligible() {
        let mut c = Choices::default();
        assert!(Plan::from_choices(&c).is_err());
        c.confirmed = true;
        for d in [Disk::LiveMedia, Disk::Mounted] {
            c.disk = Some(d);
            assert!(Plan::from_choices(&c).is_err());
            assert!(Step::Disk.next(&c).is_none());
        }
        c.disk = Some(Disk::Test);
        c.confirmed = false;
        assert!(Plan::from_choices(&c).is_err());
    }
    #[test]
    fn layout_alignment_and_no_overlap() {
        let p = Plan::from_choices(&permitted()).unwrap();
        assert_eq!(p.esp.start, 2048);
        assert_eq!(p.esp.bytes(), 512 * MIB);
        assert_eq!(p.esp.start + p.esp.sectors, p.root.start);
        assert_eq!(p.root.offset() % MIB, 0);
        assert_eq!(p.root.offset() + p.root.bytes() + MIB, p.bytes);
    }
    #[test]
    fn rejects_bad_capacities_and_identifiers() {
        let mut c = permitted();
        assert!(Plan::layout(4 * GIB, &c).is_err());
        assert!(Plan::layout(u64::MAX, &c).is_err());
        for s in ["", "root", "abc;touch", "../evil", "-x", "A", "a b"] {
            c.username = s.into();
            assert!(Plan::from_choices(&c).is_err(), "{s}");
        }
        assert!(!valid_hostname("host-"));
        assert!(!valid_hostname("host\n"));
        assert!(valid_hostname("veyra-pc"));
    }
    #[test]
    fn steps_never_skip() {
        let c = permitted();
        assert_eq!(Step::Splash.next(&c), Some(Step::Welcome));
        assert_eq!(Step::Welcome.next(&c), Some(Step::Keyboard));
        assert_eq!(Step::Keyboard.next(&c), Some(Step::KeyboardOffer));
        assert_eq!(Step::KeyboardOffer.next(&c), Some(Step::Region));
        assert_eq!(Step::Region.back(), Some(Step::KeyboardOffer));
        assert_eq!(Step::Welcome.back(), Some(Step::Splash));
        assert_eq!(Step::Review.next(&c), Some(Step::Installing));
        assert_eq!(Step::Installing.next(&c), None);
        assert_eq!(Step::Installing.back(), None);
    }
    #[test]
    fn keyboard_order_primary_and_bounds() {
        let mut c = permitted();
        assert!(!c.toggle_keyboard(Keyboard::Us));
        assert!(c.toggle_keyboard(Keyboard::Ru));
        assert!(c.toggle_keyboard(Keyboard::Ua));
        assert!(c.make_primary(Keyboard::Ua));
        assert!(c.toggle_keyboard(Keyboard::De));
        assert!(!c.toggle_keyboard(Keyboard::Fr));
        assert!(!c.make_primary(Keyboard::Fr));
        c.confirmed = true;
        let p = Plan::from_choices(&c).unwrap();
        assert_eq!(p.keyboard, "ua");
        assert_eq!(p.keyboards, "ua,us,ru,de");
        assert!(c.toggle_keyboard(Keyboard::Ua));
        assert_eq!(c.keyboards[0], Keyboard::Us);
        c.keyboards = vec![Keyboard::Us, Keyboard::Us];
        c.confirmed = true;
        assert!(Plan::from_choices(&c).is_err());
        assert!(Step::Keyboard.next(&c).is_none());
        c.keyboards.clear();
        assert!(Plan::from_choices(&c).is_err());
    }
    #[test]
    fn primary_then_optional_secondary_sequence() {
        let mut c = Choices::default();
        c.select_primary(Keyboard::Ru);
        assert_eq!(c.keyboards, vec![Keyboard::Ru]);
        assert!(!c.add_secondary(Keyboard::Ru));
        assert!(c.add_secondary(Keyboard::Us));
        assert!(c.add_secondary(Keyboard::Ua));
        assert!(c.remove_secondary(Keyboard::Us));
        assert!(!c.remove_secondary(Keyboard::Ru));
        c.select_primary(Keyboard::Ru);
        assert_eq!(c.keyboards, vec![Keyboard::Ru, Keyboard::Ua]);
        c.select_primary(Keyboard::De);
        assert_eq!(c.keyboards, vec![Keyboard::De]);
    }
    #[test]
    fn locale_and_keyboard_independent() {
        let mut c = permitted();
        c.language = Language::Ukrainian;
        c.keyboards = vec![Keyboard::Us];
        let p = Plan::from_choices(&c).unwrap();
        assert_eq!(p.locale, "uk_UA.UTF-8");
        assert_eq!(p.keyboard, "us");
    }
}
