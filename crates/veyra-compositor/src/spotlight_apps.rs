//! Bounded installed application catalogue and explicit nested-session launch.
//! A search string is never an executable or an argument.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, Metadata, OpenOptions},
    io::{self, Read},
    os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
    process::{Child, Command, Stdio},
};

mod packaged_browser;
use packaged_browser::BrowserPlan;

const SYSTEM_DIRS: &[&str] = &["/usr/local/share/applications", "/usr/share/applications"];
const BINARY_DIRS: &[&str] = &["/usr/local/bin", "/usr/bin"];
const MAX_SCAN: usize = 768;
const MAX_FILE: usize = 96 * 1024;
const MAX_TOTAL: usize = 8 * 1024 * 1024;
const MAX_RESULTS: usize = 6;
const MAX_DEPTH: usize = 3;
const APP: &str = "Приложение";
const UNAVAILABLE: &str = "Приложение · Запуск недоступен";

#[derive(Clone, Debug, Eq, PartialEq)]
struct Fingerprint {
    device: u64,
    inode: u64,
    size: u64,
    mode: u32,
    uid: u32,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl From<&Metadata> for Fingerprint {
    fn from(meta: &Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            size: meta.len(),
            mode: meta.mode(),
            uid: meta.uid(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Launch {
    browser: Option<Box<BrowserPlan>>,
    program: PathBuf,
    fingerprint: Fingerprint,
    argv: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct AppEntry {
    bundled_installer: bool,
    id: String,
    name: String,
    icon: Option<String>,
    pin_launch: bool,
    path: PathBuf,
    root: PathBuf,
    fixture: bool,
    fingerprint: Fingerprint,
    launch: Option<Launch>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct AppMatch {
    pub name: String,
    pub subtitle: String,
    pub entry: AppEntry,
}

struct Candidate {
    result: AppMatch,
    haystack: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct LaunchRecord {
    pub desktop_id: String,
    pub pid: u32,
    pub start_time: u64,
    pub executable: PathBuf,
    pub exe_dev: u64,
    pub exe_ino: u64,
}

/// Linux process generation: the start ticks are field 22. Use the last
/// closing parenthesis, since the comm field may contain spaces or ')'.
pub(crate) fn process_start_time(pid: u32) -> io::Result<u64> {
    let path = format!("/proc/{pid}/stat");
    let mut raw = Vec::new();
    fs::File::open(path)?.take(4096).read_to_end(&mut raw)?;
    let pos = raw.iter().rposition(|c| *c == b')');
    let start = pos
        .and_then(|i| raw.get(i + 1..))
        .and_then(|fields| {
            fields
                .split(u8::is_ascii_whitespace)
                .filter(|s| !s.is_empty())
                .nth(19)
        })
        .and_then(|field| std::str::from_utf8(field).ok())
        .and_then(|ticks| ticks.parse().ok());
    start.ok_or_else(|| error(io::ErrorKind::InvalidData, "invalid process start time"))
}

fn owner() -> u32 {
    // SAFETY: geteuid has no inputs or memory effects.
    unsafe { libc::geteuid() }
}

fn error(kind: io::ErrorKind, message: &'static str) -> io::Error {
    io::Error::new(kind, message)
}

fn private(meta: &Metadata, uid: u32) -> bool {
    meta.uid() == uid && meta.mode() & 0o022 == 0
}

fn checked_dir(path: &Path, uid: u32) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && private(&m, uid))
}

fn trusted_system_dir(path: &Path) -> bool {
    path.is_absolute() && path.ancestors().all(|p| checked_dir(p, 0))
}

fn trusted_below(root: &Path, path: &Path, uid: u32) -> bool {
    if path.strip_prefix(root).ok().is_none_or(|tail| {
        tail.components()
            .any(|part| !matches!(part, Component::Normal(_)))
    }) {
        return false;
    }
    path.ancestors()
        .take_while(|ancestor| *ancestor != root)
        .all(|part| checked_dir(part, uid))
        && checked_dir(root, uid)
}

fn fixture_allowed(root: &Path) -> bool {
    cfg!(debug_assertions)
        && std::env::var("VEYRA_TEST_XVFB").as_deref() == Ok("1")
        && std::env::var_os("DISPLAY").is_some()
        && std::env::var_os("WAYLAND_DISPLAY").is_none()
        && std::env::var_os("WAYLAND_SOCKET").is_none()
        && std::env::var_os("VEYRA_SPOTLIGHT_TEST_APPS").as_deref() == Some(root.as_os_str())
        && root.is_absolute()
        && fs::canonicalize(root).is_ok_and(|resolved| resolved == root)
        && fs::symlink_metadata(root)
            .is_ok_and(|m| m.is_dir() && m.uid() == owner() && m.mode() & 0o077 == 0)
}

fn read_entry(path: &Path, uid: u32, budget: usize) -> io::Result<(String, Fingerprint)> {
    // O_NONBLOCK prevents an invalid special file from blocking before fstat.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    let limit = MAX_FILE.min(budget);
    if !meta.is_file() || !private(&meta, uid) || meta.len() > limit as u64 {
        return Err(error(io::ErrorKind::InvalidData, "invalid desktop entry"));
    }
    let expected = Fingerprint::from(&meta);
    let mut text = String::new();
    (&file).take((limit + 1) as u64).read_to_string(&mut text)?;
    if text.len() > limit || expected != Fingerprint::from(&file.metadata()?) {
        return Err(error(io::ErrorKind::InvalidData, "desktop entry changed"));
    }
    Ok((text, expected))
}

fn canonical_token(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 96
        && !text.starts_with('.')
        && !text.contains("..")
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

fn desktop_id(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?.to_str()?;
    let identity = relative.strip_suffix(".desktop")?;
    if identity.split('/').any(|part| !canonical_token(part)) {
        return None;
    }
    let canonical = identity.replace('/', "-");
    canonical_token(&canonical).then_some(canonical)
}

fn paths(
    root: &Path,
    dir: &Path,
    uid: u32,
    depth: usize,
    budget: &mut usize,
    out: &mut Vec<(String, PathBuf)>,
    cancelled: &impl Fn() -> bool,
) {
    if depth > MAX_DEPTH || *budget == 0 || cancelled() || !trusted_below(root, dir, uid) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut directories = Vec::new();
    for entry in entries {
        if *budget == 0 || cancelled() {
            break;
        }
        *budget -= 1;
        let Ok(entry) = entry else { continue };
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_file() {
            if let Some(id) = desktop_id(root, &path) {
                out.push((id, path));
            }
        } else if kind.is_dir()
            && entry
                .file_name()
                .to_str()
                .is_some_and(|name| !name.starts_with('.'))
        {
            directories.push(path);
        }
    }
    directories.sort_unstable();
    for child in directories {
        paths(root, &child, uid, depth + 1, budget, out, cancelled);
    }
}

fn fields(text: &str) -> Option<BTreeMap<&str, &str>> {
    let mut active = false;
    let mut values = BTreeMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            if active {
                break; // Ignore secondary groups including Desktop Action.
            }
            active = line == "[Desktop Entry]";
            continue;
        }
        if !active {
            continue;
        }
        let (key, value) = line.split_once('=')?;
        // The Arch Chrome entry repeats this legacy X11 window hint with
        // different capitalization. It is not used for display, visibility,
        // execution or identity on Wayland. Never resolve duplicates of Exec
        // (or any other field we actually consume) by choosing first or last.
        if key == "StartupWMClass" {
            continue;
        }
        if key.is_empty() || values.insert(key, value).is_some() {
            return None;
        }
    }
    active.then_some(values)
}

fn unescape(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            out.push(match chars.next()? {
                's' => ' ',
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                '\\' => '\\',
                ';' => ';',
                _ => return None,
            });
        } else {
            out.push(c);
        }
    }
    Some(out)
}

fn clean_label(text: &str, chars: usize) -> Option<String> {
    let s = unescape(text)?;
    let s = s.trim();
    if s.is_empty()
        || s.chars().any(|ch| {
            ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return None;
    }
    Some(s.chars().take(chars).collect())
}

fn local_field(values: &BTreeMap<&str, &str>, name: &str, chars: usize) -> Option<String> {
    values
        .get(format!("{name}[ru_RU]").as_str())
        .or_else(|| values.get(format!("{name}[ru]").as_str()))
        .and_then(|s| clean_label(s, chars))
        .or_else(|| values.get(name).and_then(|s| clean_label(s, chars)))
}

fn enabled(values: &BTreeMap<&str, &str>, name: &str) -> Option<bool> {
    match values.get(name).copied() {
        None | Some("false") => Some(false),
        Some("true") => Some(true),
        _ => None,
    }
}

fn visible_desktop(values: &BTreeMap<&str, &str>) -> bool {
    // This is Veyra, not the host desktop inherited by the nested process.
    let has_veyra = |list: &&str| list.split(';').any(|name| name == "Veyra");
    !values.get("NotShowIn").is_some_and(has_veyra)
        && values.get("OnlyShowIn").is_none_or(has_veyra)
}

fn executable(name: &str) -> Option<(PathBuf, Fingerprint)> {
    checked_executable(name, None)
}

fn checked_executable(
    name: &str,
    exact_package_elf: Option<&Path>,
) -> Option<(PathBuf, Fingerprint)> {
    let path = Path::new(name);
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        if !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
        {
            return None;
        }
        BINARY_DIRS
            .iter()
            .map(|dir| Path::new(dir).join(name))
            .find(|p| p.exists())?
    };
    if path
        .components()
        .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
        || !path.parent().is_some_and(trusted_system_dir)
    {
        return None;
    }
    let canonical = fs::canonicalize(path).ok()?;
    let path = canonical.as_path();
    if !(BINARY_DIRS.iter().any(|dir| path.starts_with(dir))
        || path.starts_with("/opt")
        || exact_package_elf == Some(path))
        || !path.parent().is_some_and(trusted_system_dir)
    {
        return None;
    }
    let m = fs::symlink_metadata(path).ok()?;
    (m.is_file() && private(&m, 0) && m.mode() & 0o111 != 0 && m.mode() & 0o6000 == 0)
        .then(|| (canonical, Fingerprint::from(&m)))
}

fn native_elf(launch: &Launch) -> bool {
    let Ok(file) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&launch.program)
    else {
        return false;
    };
    let mut magic = [0; 4];
    file.metadata()
        .is_ok_and(|meta| meta.is_file() && Fingerprint::from(&meta) == launch.fingerprint)
        && (&file).read_exact(&mut magic).is_ok()
        && magic == *b"\x7fELF"
}

fn words(input: &str) -> Option<Vec<(String, bool)>> {
    if input.len() > 4096 {
        return None;
    }
    let unescaped = unescape(input)?;
    let mut chars = unescaped.chars().peekable();
    let mut result = Vec::new();
    while let Some(first) = chars.next() {
        if matches!(first, ' ' | '\t') {
            continue;
        }
        let quoted = first == '"';
        let mut word = String::new();
        if !quoted {
            if invalid_unquoted(first) {
                return None;
            }
            word.push(first);
        }
        loop {
            let next = chars.peek().copied();
            if quoted {
                match chars.next()? {
                    '"' => {
                        if chars.peek().is_some_and(|c| !matches!(c, ' ' | '\t')) {
                            return None;
                        }
                        break;
                    }
                    '\\' => match chars.next()? {
                        c @ ('"' | '`' | '$' | '\\') => word.push(c),
                        _ => return None,
                    },
                    c if !c.is_control() && !matches!(c, '`' | '$') => word.push(c),
                    _ => return None,
                }
            } else {
                match next {
                    None | Some(' ' | '\t') => break,
                    Some(c) if !invalid_unquoted(c) => {
                        word.push(c);
                        chars.next();
                    }
                    _ => return None,
                }
            }
        }
        result.push((word, quoted));
        if result.len() > 48 {
            return None;
        }
    }
    (!result.is_empty()).then_some(result)
}

fn invalid_unquoted(c: char) -> bool {
    c.is_control() || r#""'\><~|&;$*?#()`"#.contains(c)
}

#[cfg(debug_assertions)]
pub(crate) fn dock_fixture_root(root: &Path) -> bool {
    std::env::var("VEYRA_DOCK_TEST_CLIENT").as_deref() == Ok("1")
        && root.parent() == Some(Path::new("/tmp"))
        && root
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|name| name.starts_with("veyra-dock-catalog."))
        && fixture_allowed(root)
        && std::env::var("DISPLAY").ok().and_then(|d| {
            let value = d.strip_prefix(':')?;
            let (number, screen) = value.split_once('.').unwrap_or((value, "0"));
            Some(
                [number, screen].into_iter().all(|n| {
                    !n.is_empty() && n.len() <= 6 && n.bytes().all(|b| b.is_ascii_digit())
                }),
            )
        }) == Some(true)
}

#[cfg(not(debug_assertions))]
fn dock_fixture_root(_: &Path) -> bool {
    false
}

#[cfg(debug_assertions)]
fn dock_test_program(parent: &Path, executable: &str) -> Option<(PathBuf, Fingerprint)> {
    let program = Path::new(executable);
    if !dock_fixture_root(parent)
        || program.parent() != Some(parent)
        || !matches!(
            program.file_name()?.to_str()?,
            "veyra-dock-test-client"
                | "veyra-dock-test-client-2"
                | "veyra-dock-test-client-3"
                | "veyra-dock-test-client-4"
                | "veyra-dock-test-client-5"
        )
    {
        return None;
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(program)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file()
        || meta.uid() != owner()
        || meta.mode() & 0o7777 != 0o700
        || meta.nlink() != 1
        || meta.len() > 4 * 1024 * 1024
    {
        return None;
    }
    let mut magic = [0; 4];
    (&file).read_exact(&mut magic).ok()?;
    if magic != *b"\x7fELF" {
        return None;
    }
    Some((program.to_owned(), Fingerprint::from(&meta)))
}

#[cfg(debug_assertions)]
pub(crate) fn dock_fixture_executable(root: &Path, path: &Path) -> bool {
    path.to_str()
        .and_then(|name| dock_test_program(root, name))
        .is_some()
}

#[cfg(not(debug_assertions))]
fn dock_test_program(_: &Path, _: &str) -> Option<(PathBuf, Fingerprint)> {
    None
}

fn launch_plan(
    values: &BTreeMap<&str, &str>,
    name: &str,
    path: &Path,
    fixture: bool,
) -> Option<Launch> {
    if enabled(values, "DBusActivatable")?
        || enabled(values, "Terminal")?
        || values.get("Path").is_some_and(|p| !p.is_empty())
    {
        return None;
    }
    let cmd = words(values.get("Exec")?)?;
    let first = &cmd[0].0;
    if first.is_empty() || first.contains(['=', '%']) {
        return None;
    }
    // Only the main entry of the exact system package can select these native
    // endpoints. Never interpret a script or use a title/icon/app_id as identity.
    let browser = (!fixture)
        .then(|| packaged_browser::Browser::for_entry(path))
        .flatten();
    let (program, fingerprint, browser) = if let Some(browser) = browser {
        let (p, f, plan) = browser.resolve(&cmd)?;
        (p, f, Some(Box::new(plan)))
    } else {
        let (program, fingerprint) = if fixture {
            if cmd.len() != 1 {
                return None;
            }
            if first == "/usr/bin/true" {
                executable(first)?
            } else {
                dock_test_program(path.parent()?, first)?
            }
        } else {
            executable(first)?
        };
        (program, fingerprint, None)
    };
    // Generic interpreters/wrappers are not part of this launch subset, even
    // when mentioned by a packaged file. No shell or D-Bus activation.
    let blocked = [
        "sh",
        "bash",
        "dash",
        "ash",
        "zsh",
        "fish",
        "ksh",
        "csh",
        "tcsh",
        "busybox",
        "env",
        "sudo",
        "pkexec",
        "su",
        "runuser",
        "systemd-run",
        "gio",
        "xdg-open",
        "busctl",
        "dbus-send",
        "flatpak",
        "snap",
        "login",
        "setsid",
        "nohup",
        "make",
    ];
    let leaf = |s: &Path| {
        s.file_name().and_then(|s| s.to_str()).is_some_and(|s| {
            blocked.contains(&s)
                || ["python", "perl", "ruby", "node", "php", "lua"]
                    .iter()
                    .any(|prefix| {
                        s == *prefix
                            || s.strip_prefix(prefix).is_some_and(|v| {
                                !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                            })
                    })
        })
    };
    if leaf(Path::new(first)) || leaf(&program) {
        return None;
    }
    let mut argv = Vec::new();
    let mut file_codes = 0;
    for (arg, quoted) in cmd.iter().skip(1) {
        match arg.as_str() {
            "%f" | "%F" | "%u" | "%U" if !quoted => {
                file_codes += 1;
                if file_codes > 1 {
                    return None;
                }
            }
            "%d" | "%D" | "%n" | "%N" | "%v" | "%m" if !quoted => {}
            "%i" if !quoted => {
                if let Some(icon) = values.get("Icon").and_then(|v| clean_label(v, 240)) {
                    argv.push("--icon".into());
                    argv.push(icon);
                }
            }
            "%c" if !quoted => argv.push(name.to_owned()),
            "%k" if !quoted => argv.push(path.to_str()?.to_owned()),
            _ => {
                let mut output = String::new();
                let mut chars = arg.chars();
                while let Some(ch) = chars.next() {
                    if ch == '%' && chars.next()? != '%' {
                        return None;
                    }
                    output.push(ch);
                }
                argv.push(output);
            }
        }
    }
    Some(Launch {
        browser,
        program,
        fingerprint,
        argv,
    })
}

fn normalized(text: &str) -> String {
    text.trim().to_lowercase().replace('ё', "е")
}

fn candidate(
    text: &str,
    path: PathBuf,
    root: PathBuf,
    fixture: bool,
    fingerprint: Fingerprint,
) -> Option<Candidate> {
    let values = fields(text)?;
    if values.get("Type") != Some(&"Application")
        || enabled(&values, "Hidden")?
        || enabled(&values, "NoDisplay")?
        || !visible_desktop(&values)
        || values
            .get("TryExec")
            .is_some_and(|p| unescape(p).and_then(|p| executable(&p)).is_none())
    {
        return None;
    }
    // The base name is required by the desktop-entry specification.
    let base = values.get("Name").and_then(|s| clean_label(s, 120))?;
    let name = local_field(&values, "Name", 120).unwrap_or_else(|| base.clone());
    let generic = local_field(&values, "GenericName", 160).unwrap_or_default();
    let comment = local_field(&values, "Comment", 240).unwrap_or_default();
    let keywords = local_field(&values, "Keywords", 240).unwrap_or_default();
    let id = desktop_id(&root, &path)?;
    let launch = launch_plan(&values, &name, &path, fixture);
    let pin_launch = launch.as_ref().is_some_and(|launch| {
        path.parent() == Some(root.as_path())
            && if fixture {
                launch.program != Path::new("/usr/bin/true")
            } else {
                native_elf(launch)
            }
    });
    let icon = (!fixture || pin_launch && dock_fixture_root(&root))
        .then(|| {
            values
                .get("Icon")
                .copied()
                .filter(|icon| canonical_token(icon))
                .map(str::to_owned)
        })
        .flatten();
    let haystack = normalized(&format!(
        "{name} {base} {generic} {comment} {keywords} {id}"
    ));
    Some(Candidate {
        result: AppMatch {
            name: name.clone(),
            subtitle: if launch.is_some() { APP } else { UNAVAILABLE }.into(),
            entry: AppEntry {
                bundled_installer:false,
                id,
                name,
                icon,
                pin_launch,
                path,
                root,
                fixture,
                fingerprint,
                launch,
            },
        },
        haystack,
    })
}

/// Bounded immutable snapshot shared by incremental Spotlight queries and Dock restoration.
#[derive(Default)]
pub(crate) struct Catalog {
    entries: Vec<Candidate>,
}

impl Catalog {
    pub(crate) fn discover(fixture_dir: Option<&Path>, cancelled: impl Fn() -> bool) -> Self {
        if let Some(root) = fixture_dir {
            return if fixture_allowed(root) {
                Self::scan(&[root], true, &cancelled)
            } else {
                Self::default()
            };
        }
        if std::env::var("VEYRA_TEST_XVFB").as_deref() == Ok("1") {
            return Self::default();
        }
        let roots = SYSTEM_DIRS.iter().map(Path::new).collect::<Vec<_>>();
        Self::scan(&roots, false, &cancelled)
    }

    /// Explicit installer sessions only. This entry cannot be pinned or
    /// supplied by a user-controlled desktop file.
    pub(crate) fn add_installer(&mut self){
        if let Ok(entry)=AppEntry::bundled_installer(){
            self.entries.retain(|c|c.result.entry.id()!=entry.id());
            self.entries.push(Candidate{haystack:normalized("Veyra Installer Veyra OS установка установщик install installer live"),result:AppMatch{name:entry.name.clone(),subtitle:"Установщик системы".into(),entry}});
        }
    }
    fn scan(roots: &[&Path], fixture: bool, cancelled: &impl Fn() -> bool) -> Self {
        let uid = if fixture { owner() } else { 0 };
        let mut items = Vec::new();
        let mut seen = BTreeSet::new();
        let mut budget = MAX_SCAN;
        let mut byte_budget = MAX_TOTAL;
        for root in roots {
            if !fixture && !trusted_system_dir(root) {
                continue;
            }
            let mut entries = Vec::new();
            paths(root, root, uid, 0, &mut budget, &mut entries, cancelled);
            entries.sort_unstable();
            for (id, path) in entries {
                if cancelled() {
                    return Self::default();
                }
                if byte_budget == 0 {
                    break;
                }
                if seen.contains(&id) || !trusted_below(root, path.parent().unwrap_or(root), uid) {
                    continue;
                }
                let Ok((text, fingerprint)) = read_entry(&path, uid, byte_budget) else {
                    continue;
                };
                byte_budget = byte_budget.saturating_sub(text.len());
                // A trusted higher-priority entry, including Hidden, owns this ID.
                seen.insert(id);
                if let Some(item) = candidate(&text, path, root.to_path_buf(), fixture, fingerprint)
                {
                    items.push(item);
                }
            }
        }
        Self { entries: items }
    }

    pub(crate) fn search(&self, query: &str, cancelled: impl Fn() -> bool) -> Vec<AppMatch> {
        let q = normalized(query);
        if q.is_empty() || q.len() > 512 || cancelled() {
            return Vec::new();
        }
        let terms = q.split_whitespace().collect::<Vec<_>>();
        let mut matches = Vec::new();
        for item in &self.entries {
            if cancelled() {
                return Vec::new();
            }
            if terms.iter().all(|word| item.haystack.contains(word)) {
                let key = normalized(&item.result.name);
                let id = item.result.entry.id();
                let rank = if id == query.trim() || key == q {
                    0
                } else if key.starts_with(&q) || id.to_ascii_lowercase().starts_with(&q) {
                    1
                } else if key.contains(&q) {
                    2
                } else {
                    3
                };
                matches.push((rank, key, &item.result));
            }
        }
        matches.sort_by(|a, b| (&a.0, &a.1, &a.2.entry.path).cmp(&(&b.0, &b.1, &b.2.entry.path)));
        matches
            .into_iter()
            .take(MAX_RESULTS)
            .map(|(_, _, app)| app.clone())
            .collect()
    }

    pub(crate) fn pinned(&self, id: &str) -> Option<AppEntry> {
        self.entries
            .iter()
            .find(|item| item.result.entry.id == id && item.result.entry.pinnable())
            .map(|item| item.result.entry.clone())
    }
}

#[cfg(test)]
pub(crate) fn search(
    query: &str,
    cancelled: impl Fn() -> bool,
    fixture_dir: Option<&Path>,
) -> Vec<AppMatch> {
    Catalog::discover(fixture_dir, &cancelled).search(query, cancelled)
}

#[cfg(test)]
fn catalogue(
    query: &str,
    roots: &[&Path],
    fixture: bool,
    cancelled: &impl Fn() -> bool,
) -> Vec<AppMatch> {
    Catalog::scan(roots, fixture, cancelled).search(query, cancelled)
}

impl AppEntry {
    /// Resolve only the verified sibling of this exact compositor executable,
    /// never an environment-supplied path, PATH lookup, or advertised app_id.
    pub(crate) fn bundled_installer()->io::Result<Self>{
        let exe=std::env::current_exe()?.canonicalize()?;
        let root=exe.parent().ok_or_else(||error(io::ErrorKind::InvalidData,"missing compositor parent"))?.to_owned();
        let program=root.join("veyra-installer");
        let m=fs::symlink_metadata(&program)?;
        if !m.is_file()||!(m.uid()==owner()||m.uid()==0)||m.mode()&0o022!=0||m.mode()&0o111==0||m.mode()&0o6000!=0 {
            return Err(error(io::ErrorKind::PermissionDenied,"untrusted bundled installer"));
        }
        let fingerprint=Fingerprint::from(&m);
        let launch=Launch{browser:None,program:program.clone(),fingerprint:fingerprint.clone(),argv:vec![]};
        if !native_elf(&launch){return Err(error(io::ErrorKind::InvalidData,"invalid bundled installer executable"));}
        Ok(Self{bundled_installer:true,id:"local.veyra.Installer".into(),name:"Veyra Installer".into(),icon:None,pin_launch:false,path:program,root,fixture:false,fingerprint,launch:Some(launch)})
    }
    pub(crate) fn is_bundled_installer(&self)->bool{self.bundled_installer}
    pub(crate) fn trackable(&self)->bool{self.pinnable()||self.bundled_installer&&self.launchable()}
    pub(crate) fn id(&self) -> &str {
        &self.id
    }
    pub(crate) fn name(&self) -> &str {
        &self.name
    }
    pub(crate) fn launchable(&self) -> bool {
        self.launch.is_some()
    }
    pub(crate) fn pinnable(&self) -> bool {
        self.pin_launch
            && self.launchable()
            && !veyra_shell::App::ALL
                .iter()
                .any(|app| app.app_id() == self.id)
    }

    /// Exact installed application identity for the optional local Blender
    /// artwork, not a label/substring or an untrusted Wayland app hint.
    pub(crate) fn verified_blender(&self) -> bool {
        !self.fixture
            && self.id == "blender"
            && self.path == Path::new("/usr/share/applications/blender.desktop")
            && self.launch.as_ref().is_some_and(|launch| {
                launch.program == Path::new("/usr/bin/blender") && native_elf(launch)
            })
            && self.revalidate().is_ok()
    }

    /// Recheck that trusted metadata still describes this exact entry and basename.
    pub(crate) fn icon_candidate(&self) -> Option<String> {
        let icon = self.icon.as_ref()?;
        self.revalidate().ok()?;
        Some(icon.clone())
    }

    pub(crate) fn revalidate(&self) -> io::Result<()> {
        if self.bundled_installer{return if Self::bundled_installer().as_ref().is_ok_and(|entry|entry==self){Ok(())}else{Err(error(io::ErrorKind::PermissionDenied,"bundled installer changed"))};}
        let uid = if self.fixture { owner() } else { 0 };
        let ok = if self.fixture {
            fixture_allowed(&self.root)
        } else {
            std::env::var("VEYRA_TEST_XVFB").as_deref() != Ok("1")
                && SYSTEM_DIRS.iter().any(|root| self.root == Path::new(root))
                && trusted_system_dir(&self.root)
        };
        if !ok
            || !self
                .path
                .parent()
                .is_some_and(|parent| trusted_below(&self.root, parent, uid))
        {
            return Err(error(
                io::ErrorKind::PermissionDenied,
                "untrusted desktop entry",
            ));
        }
        if !self.fixture && self.path.parent() == Some(self.root.as_path()) {
            for root in SYSTEM_DIRS
                .iter()
                .map(Path::new)
                .take_while(|root| *root != self.root)
            {
                if trusted_system_dir(root)
                    && read_entry(&root.join(format!("{}.desktop", self.id)), uid, MAX_FILE).is_ok()
                {
                    return Err(error(
                        io::ErrorKind::NotFound,
                        "desktop entry was superseded",
                    ));
                }
            }
        }
        let (text, fingerprint) = read_entry(&self.path, uid, MAX_FILE)?;
        let current = candidate(
            &text,
            self.path.clone(),
            self.root.clone(),
            self.fixture,
            fingerprint,
        );
        if current.as_ref().is_none_or(|now| &now.result.entry != self) {
            return Err(error(io::ErrorKind::NotFound, "desktop entry is stale"));
        }
        Ok(())
    }

    pub(crate) fn open_recorded(
        &self,
        nested_socket: &Path,
        cancelled: impl Fn() -> bool,
    ) -> io::Result<(Child, LaunchRecord)> {
        if cancelled() {
            return Err(error(
                io::ErrorKind::Interrupted,
                "application launch cancelled",
            ));
        }
        let private_bus = crate::notification_service::verified_launch_bus_address();
        self.revalidate()?;
        let launch = self.launch.as_ref().ok_or_else(|| {
            error(
                io::ErrorKind::Unsupported,
                "desktop entry is outside the nested launch subset",
            )
        })?;
        if !nested_socket.is_absolute()
            || !nested_socket
                .parent()
                .is_some_and(|parent| checked_dir(parent, owner()))
            || !fs::symlink_metadata(nested_socket)
                .is_ok_and(|meta| meta.file_type().is_socket() && meta.uid() == owner())
        {
            return Err(error(
                io::ErrorKind::PermissionDenied,
                "invalid nested Wayland socket",
            ));
        }
        if cancelled() {
            return Err(error(
                io::ErrorKind::Interrupted,
                "application launch cancelled",
            ));
        }
        let mut cmd = command(launch, nested_socket, private_bus.as_deref());
        if self.bundled_installer{
            // Internal Veyra client only: inherit the isolated appearance
            // and trace, never the host DISPLAY, WAYLAND_DEBUG, or host bus.
            if let Some(path)=std::env::var_os("VEYRA_SESSION_THEME_FILE"){cmd.env("VEYRA_SESSION_THEME_FILE",path);}
            cmd.env("VEYRA_INSTALLER_TRACE","1").stdout(Stdio::inherit()).stderr(Stdio::inherit());
        }
        if let Some(plan) = &launch.browser {
            plan.configure(&mut cmd)?;
        }
        if cancelled() {
            return Err(error(
                io::ErrorKind::Interrupted,
                "application launch cancelled",
            ));
        }
        let mut child = cmd.spawn()?;
        let pid = child.id();
        let start_time = match process_start_time(pid) {
            Ok(value) => value,
            Err(err) => {
                // Do not leave a process running without trackable identity.
                let _ = child.kill();
                let _ = child.wait();
                return Err(err);
            }
        };
        Ok((
            child,
            LaunchRecord {
                desktop_id: self.id.clone(),
                pid,
                start_time,
                executable: launch.program.clone(),
                exe_dev: launch.fingerprint.device,
                exe_ino: launch.fingerprint.inode,
            },
        ))
    }
}

fn command(launch: &Launch, nested_socket: &Path, isolated_bus: Option<&str>) -> Command {
    let mut command = Command::new(&launch.program);
    command
        .args(&launch.argv)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("XAUTHORITY")
        .env_remove("DESKTOP_STARTUP_ID")
        .env_remove("XDG_ACTIVATION_TOKEN")
        .env_remove("VEYRA_FILES_MENU_FD")
        .env_remove(veyra_ui::system_control_ipc::FD_ENV)
        .env_remove("LD_PRELOAD")
        .env_remove("LD_LIBRARY_PATH")
        .env_remove("WAYLAND_DEBUG")
        .env_remove("DBUS_STARTER_ADDRESS")
        .env_remove("DBUS_STARTER_BUS_TYPE")
        .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/dev/null")
        .env_remove("SESSION_MANAGER")
        .env_remove("VEYRA_SESSION_THEME_FILE")
        .env_remove(veyra_ui::local_app_icons::DIR_ENV)
        .env_remove(veyra_ui::local_app_icons::TRACE_ENV)
        .env_remove(veyra_ui::colloid_icons::DIR_ENV)
        .env_remove("VEYRA_NOTIFICATION_DIR")
        .env_remove("VEYRA_NOTIFICATION_BUS_DIR")
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            isolated_bus.unwrap_or("unix:path=/dev/null"),
        )
        .env("PATH", "/usr/local/bin:/usr/bin")
        .env("WAYLAND_DISPLAY", nested_socket)
        .env("XDG_CURRENT_DESKTOP", "Veyra")
        .env("XDG_SESSION_TYPE", "wayland")
        .env("GDK_BACKEND", "wayland")
        .env("QT_QPA_PLATFORM", "wayland")
        .env("SDL_VIDEODRIVER", "wayland")
        .env("MOZ_ENABLE_WAYLAND", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

/// Synthetic immutable metadata for Dock policy tests. The out-of-scope
/// fixture cannot revalidate, resolve to artwork, or launch a process.
#[cfg(test)]
pub(crate) fn test_pinnable_entry(id: &str, version: u64) -> AppEntry {
    assert!(canonical_token(id));
    let root = PathBuf::from("/veyra-nonexistent-test-fixtures");
    let fingerprint = Fingerprint {
        device: 0,
        inode: version,
        size: 0,
        mode: 0,
        uid: 0,
        modified: (0, 0),
        changed: (0, 0),
    };
    AppEntry {
        bundled_installer:false,
        id: id.to_owned(),
        name: id.to_owned(),
        icon: None,
        pin_launch: true,
        path: root.join(format!("{id}.desktop")),
        root,
        fixture: true,
        fingerprint: fingerprint.clone(),
        launch: Some(Launch {
            browser: None,
            program: PathBuf::from("/veyra-nonexistent-test-fixtures/client"),
            fingerprint,
            argv: Vec::new(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::os::unix::fs::symlink;

    fn entry(dir: &Path, filename: &str, name: &str, additional: &str) -> PathBuf {
        let path = dir.join(filename);
        fs::write(
            &path,
            format!("[Desktop Entry]\nType=Application\nName={name}\n{additional}\n"),
        )
        .unwrap();
        path
    }

    #[test]
    fn ignored_x11_hints_do_not_hide_valid_apps_or_override_launch_fields() {
        let base = "[Desktop Entry]\nType=Application\nName=App\nExec=browser %U\nStartupWMClass=Browser\nStartupWMClass=browser\n";
        assert_eq!(fields(base).unwrap().get("Exec"), Some(&"browser %U"));
        for repeated in ["Exec=other", "Type=Application", "Name=Other"] {
            assert!(fields(&format!("{base}{repeated}\n")).is_none());
        }
    }

    #[test]
    fn strict_exec_tokens_preserve_quoted_arguments_without_a_shell() {
        let input = r#"viewer "file name" --literal=100%% "a\\\\b" %F"#;
        assert_eq!(
            words(input).unwrap(),
            vec![
                ("viewer".into(), false),
                ("file name".into(), true),
                ("--literal=100%%".into(), false),
                (r"a\b".into(), true),
                ("%F".into(), false),
            ]
        );
        for invalid in [
            "viewer ; other",
            "viewer `other`",
            "viewer \"not-closed",
            "viewer abc\"part\"",
            "viewer \"thing\"joined",
            "viewer &",
            "viewer \"$HOME\"",
        ] {
            assert!(words(invalid).is_none(), "{invalid}");
        }
    }

    #[test]
    fn catalogue_applies_metadata_localization_precedence_and_scope() {
        let fixture = tempfile::tempdir().unwrap();
        let hi = fixture.path().join("hi");
        let lo = fixture.path().join("lo");
        fs::create_dir_all(hi.join("org")).unwrap();
        fs::create_dir(&lo).unwrap();
        entry(
            &hi.join("org"),
            "tool.desktop",
            "QA Editor",
            "Name[ru]=Редактор Ёж\nExec=/usr/bin/true",
        );
        entry(
            &lo,
            "org-tool.desktop",
            "QA duplicate",
            "Exec=/usr/bin/true",
        );
        entry(
            &hi,
            "shadow.desktop",
            "QA suppressed",
            "Hidden=true\nExec=/usr/bin/true",
        );
        entry(&lo, "shadow.desktop", "QA masked", "Exec=/usr/bin/true");
        entry(
            &lo,
            "nodisplay.desktop",
            "QA NoDisplay",
            "NoDisplay=true\nExec=/usr/bin/true",
        );
        entry(
            &lo,
            "only.desktop",
            "QA Other desktop",
            "OnlyShowIn=GNOME;KDE;\nExec=/usr/bin/true",
        );
        entry(
            &lo,
            "not.desktop",
            "QA Not Veyra",
            "NotShowIn=Veyra;\nExec=/usr/bin/true",
        );
        entry(
            &lo,
            "missing.desktop",
            "QA Missing",
            "TryExec=/usr/bin/veyra-definitely-absent-test\nExec=/usr/bin/true",
        );
        entry(
            &lo,
            "terminal.desktop",
            "QA Terminal",
            "Terminal=true\nExec=/usr/bin/true",
        );
        entry(
            &lo,
            "dbus.desktop",
            "QA D-Bus",
            "DBusActivatable=true\nExec=/usr/bin/true",
        );
        let outside = entry(
            fixture.path(),
            "outside.desktop",
            "QA Outside",
            "Exec=/usr/bin/true",
        );
        symlink(outside, lo.join("link.desktop")).unwrap();
        let roots = [hi.as_path(), lo.as_path()];
        let results = catalogue("qa", &roots, true, &|| false);
        assert_eq!(
            results.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["QA D-Bus", "QA Terminal", "Редактор Ёж"]
        );
        assert!(results[..2].iter().all(|r| r.entry.launch.is_none()));
        assert_eq!(
            results[2].entry.launch.as_ref().unwrap().program,
            Path::new("/usr/bin/true")
        );
        assert_eq!(catalogue("еж", &roots, true, &|| false).len(), 1);
        assert!(catalogue("qa", &roots, true, &|| true).is_empty());
        assert!(catalogue("", &roots, true, &|| false).is_empty());
    }

    #[test]
    fn catalog_distinguishes_exact_ids_and_bounds_reusable_ranked_results() {
        let root = tempfile::tempdir().unwrap();
        entry(
            root.path(),
            "org.example.desktop",
            "QA app",
            "Exec=/usr/bin/true",
        );
        entry(
            root.path(),
            "org.example.desktop.desktop",
            "QA other",
            "Exec=/usr/bin/true",
        );
        for i in 0..10 {
            entry(
                root.path(),
                &format!("qa-{i}.desktop"),
                &format!("QA spare {i}"),
                "Exec=/usr/bin/true",
            );
        }
        let snapshot = Catalog::scan(&[root.path()], true, &|| false);
        let a = snapshot.search("app", || false).pop().unwrap().entry;
        let b = snapshot.search("other", || false).pop().unwrap().entry;
        assert_eq!(a.id(), "org.example");
        assert_eq!(b.id(), "org.example.desktop");
        assert_eq!(b.name(), "QA other");
        assert!(b.launchable());
        assert!(!b.pinnable());
        assert_eq!(snapshot.search("qa", || false).len(), MAX_RESULTS);
        assert_eq!(
            snapshot.search("org.example.desktop", || false)[0]
                .entry
                .id(),
            "org.example.desktop"
        );
        assert!(snapshot.pinned(a.id()).is_none());
        assert!(process_start_time(std::process::id()).is_ok());
    }

    #[test]
    fn stale_entry_and_changed_invocation_are_distinguishable() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let p = entry(root, "app.desktop", "Catalogue Test", "Exec=/usr/bin/true");
        let old = catalogue("test", &[root], true, &|| false)
            .pop()
            .unwrap()
            .entry;
        fs::write(
            &p,
            "[Desktop Entry]\nName=Catalogue Test\nType=Application\nExec=/usr/bin/true --extra\n",
        )
        .unwrap();
        let new = catalogue("test", &[root], true, &|| false)
            .pop()
            .unwrap()
            .entry;
        assert!(old.launch.is_some());
        assert!(new.launch.is_none());
        assert_ne!(old, new);
    }

    #[test]
    fn direct_launch_uses_system_exec_and_removes_outer_display() {
        let entry = Path::new("/usr/share/applications/test.desktop");
        let keys = BTreeMap::from([("Exec", "/usr/bin/true %f %c %%")]);
        let launch = launch_plan(&keys, "QA Name", entry, false).unwrap();
        assert_eq!(launch.program, Path::new("/usr/bin/true"));
        assert_eq!(launch.argv, ["QA Name", "%"]);
        let cmd = command(&launch, Path::new("/tmp/veyra-private/wayland"), None);
        let env: BTreeMap<&OsStr, Option<&OsStr>> = cmd.get_envs().collect();
        assert_eq!(
            env.get(OsStr::new("WAYLAND_DISPLAY")),
            Some(&Some(OsStr::new("/tmp/veyra-private/wayland")))
        );
        assert_eq!(env.get(OsStr::new("DISPLAY")), Some(&None));
        assert_eq!(env.get(OsStr::new("WAYLAND_SOCKET")), Some(&None));
        assert_eq!(
            env.get(OsStr::new("DBUS_SESSION_BUS_ADDRESS")),
            Some(&Some(OsStr::new("unix:path=/dev/null")))
        );
        assert_eq!(
            env.get(OsStr::new("GDK_BACKEND")),
            Some(&Some(OsStr::new("wayland")))
        );
        assert_eq!(
            env.get(OsStr::new("DBUS_SYSTEM_BUS_ADDRESS")),
            Some(&Some(OsStr::new("unix:path=/dev/null")))
        );
        for unsupported in [
            "env /usr/bin/true",
            "/usr/bin/bash --version",
            "/usr/bin/true %Z",
            "/usr/bin/true %f %F",
            "/usr/bin/true \"%u\"",
            "/tmp/script",
        ] {
            assert!(
                launch_plan(&BTreeMap::from([("Exec", unsupported)]), "QA", entry, false).is_none()
            );
        }
    }
}
