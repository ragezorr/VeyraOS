//! Bounded preferences and verified-source catalogue for one Veyra session.
//! The compositor creates the private directory and hands its path to Settings.
//! Neither side consults host settings or accepts a notification's display name as an ID.
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

pub const DIR_ENV: &str = "VEYRA_NOTIFICATION_DIR";
pub const MAX_SOURCES: usize = 64;
const MAX_BYTES: u64 = 24 * 1024;
const PREFS_MAGIC: &str = "VEYRA-NOTIFICATION-PREFS-1";
const SOURCES_MAGIC: &str = "VEYRA-NOTIFICATION-SOURCES-1";

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct DesktopId(String);

impl DesktopId {
    /// Exact case-sensitive ID supplied by the verified desktop-entry resolver.
    /// It already removed the filename extension; do not normalize again.
    pub fn parse(id: &str) -> Option<Self> {
        (!id.is_empty()
            && id.len() <= 120
            && id.as_bytes()[0].is_ascii_alphanumeric()
            && id
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'.' | b'_' | b'-')))
        .then(|| Self(id.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Source {
    pub id: DesktopId,
    pub name: String,
    pub badge_available: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Policy {
    pub allow: bool,
    pub desktop: bool,
    pub notification_center: bool,
    pub persistent: bool,
    pub group_by_app: bool,
    pub badge: bool,
    pub sound: bool,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            allow: true,
            desktop: true,
            notification_center: true,
            persistent: false,
            group_by_app: true,
            badge: true,
            sound: false,
        }
    }
}

impl Policy {
    fn bits(self) -> u8 {
        let settings = [
            self.allow,
            self.desktop,
            self.notification_center,
            self.persistent,
            self.group_by_app,
            self.badge,
            self.sound,
        ];
        settings
            .into_iter()
            .enumerate()
            .fold(0, |bits, (i, set)| bits | (u8::from(set) << i))
    }

    fn from_bits(bits: u8) -> Option<Self> {
        let on = |bit: u32| (bits & (1u8 << bit)) != 0;
        (bits < 128).then(|| Self {
            allow: on(0),
            desktop: on(1),
            notification_center: on(2),
            persistent: on(3),
            group_by_app: on(4),
            badge: on(5),
            sound: on(6),
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Preferences {
    pub show_previews: bool,
    overrides: BTreeMap<DesktopId, Policy>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            show_previews: true,
            overrides: BTreeMap::new(),
        }
    }
}

impl Preferences {
    pub fn policy(&self, id: &DesktopId) -> Policy {
        self.overrides.get(id).copied().unwrap_or_default()
    }

    pub fn for_app(&self, id: Option<&str>) -> Policy {
        id.and_then(DesktopId::parse)
            .map_or_else(Policy::default, |id| self.policy(&id))
    }
}

/// Handle to one known private session directory, not a host/user preference path.
#[derive(Clone, Debug)]
pub struct Session {
    root: PathBuf,
    prefs: PathBuf,
    sources: PathBuf,
    identity: (u64, u64, u32),
}

impl Session {
    pub fn from_env() -> io::Result<Option<Self>> {
        std::env::var_os(DIR_ENV)
            .map(|path| Self::new(Path::new(&path)))
            .transpose()
    }

    pub fn new(root: &Path) -> io::Result<Self> {
        if !root.is_absolute() || root.file_name().is_none() {
            return Err(invalid(
                "notification session requires an absolute private directory",
            ));
        }
        let meta = fs::symlink_metadata(root)?;
        // Veyra targets unprivileged Linux processes with /proc available.
        let uid = fs::metadata("/proc/self")?.uid();
        if !meta.is_dir()
            || meta.uid() != uid
            || meta.mode() & 0o777 != 0o700
            || root.canonicalize()? != root
        {
            return Err(invalid("notification session directory is not private"));
        }
        Ok(Self {
            root: root.to_owned(),
            prefs: root.join("preferences"),
            sources: root.join("sources"),
            identity: (meta.dev(), meta.ino(), meta.uid()),
        })
    }

    pub fn prefs_path(&self) -> &Path {
        &self.prefs
    }

    pub fn sources_path(&self) -> &Path {
        &self.sources
    }

    fn check_root(&self) -> io::Result<()> {
        let meta = fs::symlink_metadata(&self.root)?;
        if !meta.is_dir()
            || meta.mode() & 0o777 != 0o700
            || (meta.dev(), meta.ino(), meta.uid()) != self.identity
        {
            return Err(invalid("notification session directory changed"));
        }
        Ok(())
    }

    pub fn load_prefs(&self) -> io::Result<Preferences> {
        let Some(data) = self.read(self.prefs_path())? else {
            return Ok(Preferences::default());
        };
        let mut lines = data.lines();
        if lines.next() != Some(PREFS_MAGIC) {
            return Err(invalid("unknown notification preferences version"));
        }
        let show_previews = match lines.next() {
            Some("previews=1") => true,
            Some("previews=0") => false,
            _ => return Err(invalid("invalid notification preview preference")),
        };
        let mut overrides = BTreeMap::new();
        for line in lines {
            let (id, bits) = line
                .split_once('\t')
                .ok_or_else(|| invalid("invalid preference row"))?;
            let id =
                DesktopId::parse(id).ok_or_else(|| invalid("invalid notification desktop ID"))?;
            let policy = bits
                .parse::<u8>()
                .ok()
                .and_then(Policy::from_bits)
                .ok_or_else(|| invalid("invalid notification preference flags"))?;
            if overrides.insert(id, policy).is_some() || overrides.len() > MAX_SOURCES {
                return Err(invalid("duplicate or excessive notification preferences"));
            }
        }
        Ok(Preferences {
            show_previews,
            overrides,
        })
    }

    /// Change only the live, verified source selected by Settings.
    pub fn set_policy(&self, id: &DesktopId, policy: Policy) -> io::Result<Preferences> {
        let source = self
            .load_sources()?
            .into_iter()
            .find(|source| &source.id == id)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "notification source unavailable")
            })?;
        let mut current = self.load_prefs()?;
        let policy = if source.badge_available {
            policy
        } else {
            Policy {
                badge: current.policy(id).badge,
                ..policy
            }
        };
        if policy == Policy::default() {
            current.overrides.remove(id);
        } else if current.overrides.len() < MAX_SOURCES || current.overrides.contains_key(id) {
            current.overrides.insert(id.clone(), policy);
        } else {
            return Err(invalid("notification preferences are full"));
        }
        self.save_prefs(&current)?;
        Ok(current)
    }

    pub fn set_show_previews(&self, show: bool) -> io::Result<Preferences> {
        let mut current = self.load_prefs()?;
        current.show_previews = show;
        self.save_prefs(&current)?;
        Ok(current)
    }

    fn save_prefs(&self, prefs: &Preferences) -> io::Result<()> {
        let mut data = format!(
            "{PREFS_MAGIC}\npreviews={}\n",
            u8::from(prefs.show_previews)
        );
        for (id, policy) in &prefs.overrides {
            use std::fmt::Write as _;
            let _ = writeln!(data, "{}\t{}", id.as_str(), policy.bits());
        }
        self.publish(self.prefs_path(), data)
    }

    /// The caller must supply only sources positively matched by the compositor.
    pub fn publish_sources(&self, sources: &[Source]) -> io::Result<()> {
        let mut data = format!("{SOURCES_MAGIC}\n");
        let mut seen = BTreeMap::new();
        for source in sources {
            if seen.len() == MAX_SOURCES {
                break;
            }
            if seen.insert(&source.id, ()).is_some() {
                continue;
            }
            use std::fmt::Write as _;
            let name = clean_name(&source.name);
            let name = if name.is_empty() {
                source.id.as_str()
            } else {
                &name
            };
            let _ = writeln!(
                data,
                "{}\t{}\t{name}",
                source.id.as_str(),
                u8::from(source.badge_available)
            );
        }
        self.publish(self.sources_path(), data)
    }

    pub fn load_sources(&self) -> io::Result<Vec<Source>> {
        let Some(data) = self.read(self.sources_path())? else {
            return Ok(Vec::new());
        };
        let mut lines = data.lines();
        if lines.next() != Some(SOURCES_MAGIC) {
            return Err(invalid("unknown notification sources version"));
        }
        let mut sources: Vec<Source> = Vec::new();
        for line in lines {
            let mut fields = line.splitn(3, '\t');
            let id = fields
                .next()
                .and_then(DesktopId::parse)
                .ok_or_else(|| invalid("invalid notification source ID"))?;
            let badge_available = match fields.next() {
                Some("0") => false,
                Some("1") => true,
                _ => return Err(invalid("invalid notification source capabilities")),
            };
            let name = fields
                .next()
                .map(clean_name)
                .filter(|name| !name.is_empty())
                .ok_or_else(|| invalid("invalid notification source name"))?;
            if sources.len() >= MAX_SOURCES || sources.iter().any(|item| item.id == id) {
                return Err(invalid("duplicate or excessive notification sources"));
            }
            sources.push(Source {
                id,
                name,
                badge_available,
            });
        }
        Ok(sources)
    }

    /// Retain up to MAX_SOURCES positively observed apps for the life of the session.
    pub fn remember(&self, id: &str, name: &str, badge_available: bool) -> io::Result<()> {
        let id = DesktopId::parse(id).ok_or_else(|| invalid("invalid notification source ID"))?;
        let mut sources = self.load_sources()?;
        if let Some(source) = sources.iter_mut().find(|item| item.id == id) {
            if source.badge_available == badge_available {
                return Ok(());
            }
            source.badge_available = badge_available;
        } else if sources.len() < MAX_SOURCES {
            sources.push(Source {
                id,
                name: clean_name(name),
                badge_available,
            });
        } else {
            return Ok(());
        }
        self.publish_sources(&sources)
    }

    fn read(&self, path: &Path) -> io::Result<Option<String>> {
        self.check_root()?;
        let Some(meta) = self.check_file(path)? else {
            return Ok(None);
        };
        let file = File::open(path)?;
        let opened = file.metadata()?;
        if (opened.dev(), opened.ino()) != (meta.dev(), meta.ino()) {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "notification preferences changed during read",
            ));
        }
        let mut data = String::new();
        file.take(MAX_BYTES + 1).read_to_string(&mut data)?;
        if data.len() as u64 > MAX_BYTES {
            return Err(invalid("notification preferences exceed their size limit"));
        }
        Ok(Some(data))
    }

    fn check_file(&self, path: &Path) -> io::Result<Option<fs::Metadata>> {
        match fs::symlink_metadata(path) {
            Ok(meta)
                if meta.is_file()
                    && meta.uid() == self.identity.2
                    && meta.mode() & 0o777 == 0o600
                    && meta.nlink() == 1 =>
            {
                Ok(Some(meta))
            }
            Ok(_) => Err(invalid("notification session file is not private")),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err),
        }
    }

    fn publish(&self, path: &Path, data: String) -> io::Result<()> {
        self.check_root()?;
        self.check_file(path)?;
        if data.len() as u64 > MAX_BYTES {
            return Err(invalid("notification preferences exceed their size limit"));
        }
        let mut staged = tempfile::Builder::new()
            .prefix(".notify-")
            .tempfile_in(&self.root)?;
        staged.write_all(data.as_bytes())?;
        staged.persist(path).map_err(|err| err.error)?;
        Ok(())
    }
}

fn clean_name(name: &str) -> String {
    name.chars()
        .filter(|ch| {
            !ch.is_control()
                && !matches!(*ch,
        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(48)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn exact_ids_and_policy_round_trip() -> io::Result<()> {
        let temp = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let session = Session::new(temp.path())?;
        let notes = DesktopId::parse("local.veyra.Notes").unwrap();
        assert_eq!(notes.as_str(), "local.veyra.Notes");
        assert_ne!(
            DesktopId::parse("local.veyra.Notes.desktop"),
            Some(notes.clone())
        );
        assert_ne!(DesktopId::parse("local.veyra.notes"), Some(notes.clone()));
        for invalid in ["../sample", "My App", "", ".hidden", "line\nfeed", "аpp"] {
            assert!(DesktopId::parse(invalid).is_none());
        }
        assert!(session.set_policy(&notes, Policy::default()).is_err());
        session.remember(notes.as_str(), "Заметки\n\u{202e}", true)?;
        assert_eq!(session.load_sources()?[0].name, "Заметки");
        let policy = Policy {
            allow: false,
            desktop: false,
            notification_center: false,
            persistent: true,
            group_by_app: false,
            badge: false,
            sound: true,
        };
        session.set_policy(&notes, policy)?;
        session.set_show_previews(false)?;
        let prefs = session.load_prefs()?;
        assert!(!prefs.show_previews);
        assert_eq!(prefs.policy(&notes), policy);
        assert_eq!(prefs.for_app(Some("local.veyra.notes")), Policy::default());
        assert_eq!(
            prefs.for_app(Some("local.veyra.Notes.desktop")),
            Policy::default()
        );
        session.set_policy(&notes, Policy::default())?;
        assert_eq!(session.load_prefs()?.policy(&notes), Policy::default());
        assert_eq!(fs::metadata(session.prefs_path())?.mode() & 0o777, 0o600);
        Ok(())
    }

    #[test]
    fn rejects_links_permissive_modes_and_badge_for_nondock_source() -> io::Result<()> {
        let temp = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let session = Session::new(temp.path())?;
        let id = DesktopId::parse("org.example.Demo").unwrap();
        session.remember(id.as_str(), "Demo", false)?;
        session.set_policy(
            &id,
            Policy {
                badge: false,
                ..Policy::default()
            },
        )?;
        assert!(session.load_prefs()?.policy(&id).badge);
        fs::set_permissions(session.prefs_path(), fs::Permissions::from_mode(0o644))?;
        assert!(session.load_prefs().is_err());
        fs::remove_file(session.prefs_path())?;
        symlink(session.sources_path(), session.prefs_path())?;
        assert!(session.set_show_previews(false).is_err());
        assert_eq!(session.load_sources()?.len(), 1);
        Ok(())
    }
}
