//! Native endpoints for two packaged browsers. No user-provided executable,
//! wrapper configuration or launch arguments are ever evaluated here.
use super::{Fingerprint, Launch, checked_executable, native_elf, owner};
use std::{
    env,
    ffi::OsString,
    fs, io,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Component, Path, PathBuf},
    process::Command,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Browser {
    Firefox,
    Chrome,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct BrowserPlan {
    kind: Browser,
    // Remember the actual packaged entry point as well as the ELF. A change
    // to either invalidates previously saved search results before launch.
    declared: Fingerprint,
}

impl Browser {
    pub(super) fn for_entry(path: &Path) -> Option<Self> {
        if path == Path::new("/usr/share/applications/firefox.desktop") {
            Some(Self::Firefox)
        } else if path == Path::new("/usr/share/applications/google-chrome.desktop") {
            Some(Self::Chrome)
        } else {
            None
        }
    }

    fn names(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Firefox => (
                "/usr/lib/firefox/firefox",
                "/usr/lib/firefox/firefox",
                "firefox",
            ),
            Self::Chrome => (
                "/usr/bin/google-chrome-stable",
                "/opt/google/chrome/chrome",
                "google-chrome",
            ),
        }
    }

    pub(super) fn resolve(
        self,
        words: &[(String, bool)],
    ) -> Option<(PathBuf, Fingerprint, BrowserPlan)> {
        let (entry, elf, _) = self.names();
        // Accept only the no-input main application command. Never discard flags
        // or re-purpose an unknown wrapper when a package's launch contract changes.
        if !matches!(words, [(p, _)] if p == entry)
            && !matches!(words, [(p,_),(arg,false)] if p == entry && matches!(arg.as_str(), "%u"|"%U"|"%f"|"%F"))
        {
            return None;
        }
        let (decl, declared) = checked_executable(entry, Some(Path::new(elf)))?;
        if decl != Path::new(entry) {
            return None;
        }
        let (program, fingerprint) = if entry == elf {
            (decl, declared.clone())
        } else {
            checked_executable(elf, None)?
        };
        if program != Path::new(elf)
            || !native_elf(&Launch {
                browser: None,
                program: program.clone(),
                fingerprint: fingerprint.clone(),
                argv: vec![],
            })
        {
            return None;
        }
        Some((
            program,
            fingerprint,
            BrowserPlan {
                kind: self,
                declared,
            },
        ))
    }
}

fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "invalid Veyra browser data directory",
    )
}

fn valid_path(p: &Path) -> bool {
    p.is_absolute()
        && p.file_name().is_some()
        && p.components()
            .all(|x| matches!(x, Component::RootDir | Component::Normal(_)))
}

fn safe_ancestry(p: &Path) -> io::Result<()> {
    let uid = owner();
    for a in p.ancestors() {
        let m = fs::symlink_metadata(a)?;
        let sticky = m.uid() == 0
            && m.mode() & 0o1000 != 0
            && matches!(a.to_str(), Some("/tmp" | "/var/tmp"));
        if !m.is_dir() || (m.uid() != 0 && m.uid() != uid) || (m.mode() & 0o022 != 0 && !sticky) {
            return Err(denied());
        }
    }
    Ok(())
}

// Only create a fixed leaf below a previously checked directory. Never chmod an
// existing directory, traverse a symlink or accept a shared browser profile.
fn ensure(p: &Path, private: bool) -> io::Result<()> {
    let parent = p.parent().ok_or_else(denied)?;
    safe_ancestry(parent)?;
    match fs::DirBuilder::new().mode(0o700).create(p) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    };
    let m = fs::symlink_metadata(p)?;
    if !m.is_dir() || m.uid() != owner() || m.mode() & (if private { 0o077 } else { 0o022 }) != 0 {
        return Err(denied());
    }
    Ok(())
}

fn data_home(xdg: Option<OsString>, home: Option<OsString>) -> io::Result<PathBuf> {
    if let Some(xdg) = xdg.filter(|s| !s.is_empty()) {
        let data = PathBuf::from(xdg);
        if !valid_path(&data) {
            return Err(denied());
        }
        ensure(&data, false)?;
        return Ok(data);
    }
    let home = PathBuf::from(home.ok_or_else(denied)?);
    if !valid_path(&home) {
        return Err(denied());
    }
    let local = home.join(".local");
    ensure(&local, false)?;
    let data = local.join("share");
    ensure(&data, false)?;
    Ok(data)
}

fn profile(data: &Path, browser: Browser) -> io::Result<PathBuf> {
    let veyra = data.join("veyra");
    ensure(&veyra, false)?;
    let node = veyra.join("browser-profiles");
    ensure(&node, true)?;
    let path = node.join(browser.names().2);
    ensure(&path, true)?;
    Ok(path)
}

impl BrowserPlan {
    pub(super) fn configure(&self, cmd: &mut Command) -> io::Result<()> {
        let data = data_home(env::var_os("XDG_DATA_HOME"), env::var_os("HOME"))?;
        let p = profile(&data, self.kind)?;
        configure(self.kind, cmd, &p);
        Ok(())
    }
}

fn configure(browser: Browser, cmd: &mut Command, p: &Path) {
    match browser {
        Browser::Firefox => {
            cmd.args(["--no-remote", "--profile"]).arg(p);
        }
        Browser::Chrome => {
            let mut arg = OsString::from("--user-data-dir=");
            arg.push(p);
            cmd.arg("--ozone-platform=wayland")
                .arg(arg)
                .arg("--no-first-run")
                .arg("--no-default-browser-check")
                .env_remove("CHROME_USER_DATA_DIR")
                .env_remove("CHROME_WRAPPER");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        ffi::OsStr,
        os::unix::fs::{PermissionsExt, symlink},
    };

    #[test]
    fn only_exact_packaged_desktop_can_select_the_endpoint() {
        assert_eq!(
            Browser::for_entry(Path::new("/usr/share/applications/firefox.desktop")),
            Some(Browser::Firefox)
        );
        for path in [
            "/usr/local/share/applications/firefox.desktop",
            "/home/user/.local/share/applications/google-chrome.desktop",
            "/usr/share/applications/x/google-chrome.desktop",
            "/usr/share/applications/google-chrome-beta.desktop",
        ] {
            assert!(Browser::for_entry(Path::new(path)).is_none());
        }
        assert!(
            Browser::Chrome
                .resolve(&[
                    ("/usr/bin/google-chrome-stable".into(), false),
                    ("--incognito".into(), false)
                ])
                .is_none()
        );
        assert!(
            Browser::Firefox
                .resolve(&[("/usr/bin/firefox".into(), false)])
                .is_none()
        );
        assert!(
            Browser::Chrome
                .resolve(&[("/opt/google/chrome/chrome".into(), false)])
                .is_none()
        );
    }
    #[test]
    fn profiles_are_owner_private_distinct_and_do_not_redirect() {
        let tmp = tempfile::tempdir().unwrap();
        let data = data_home(Some(tmp.path().join("data").into()), None).unwrap();
        let a = profile(&data, Browser::Firefox).unwrap();
        let b = profile(&data, Browser::Chrome).unwrap();
        assert_ne!(a, b);
        assert_eq!(fs::metadata(&a).unwrap().mode() & 0o777, 0o700);
        assert_eq!(a, profile(&data, Browser::Firefox).unwrap());
        fs::remove_dir(&a).unwrap();
        symlink(tmp.path(), &a).unwrap();
        assert!(profile(&data, Browser::Firefox).is_err());
        fs::set_permissions(&b, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(profile(&data, Browser::Chrome).is_err());
        assert!(data_home(Some("relative".into()), Some(tmp.path().into())).is_err());
    }
    #[test]
    fn private_profile_is_one_literal_argument_and_not_host_default() {
        let p = Path::new("/tmp/example profile");
        for kind in [Browser::Firefox, Browser::Chrome] {
            let mut cmd = Command::new("/unused");
            configure(kind, &mut cmd, p);
            let args = cmd.get_args().collect::<Vec<_>>();
            match kind {
                Browser::Firefox => assert_eq!(
                    args,
                    ["--no-remote", "--profile", p.to_str().unwrap()].map(OsStr::new)
                ),
                Browser::Chrome => assert_eq!(
                    args,
                    [
                        "--ozone-platform=wayland",
                        "--user-data-dir=/tmp/example profile",
                        "--no-first-run",
                        "--no-default-browser-check"
                    ]
                    .map(OsStr::new)
                ),
            };
        }
    }

    // Explicit probe: a generic builder need not have these browsers installed.
    // Uses the same trusted catalogue, revalidation and pinned-entry lookup as
    // Spotlight and Dock; no profile is created and no application is started.
    #[test]
    #[ignore = "requires installed Arch Firefox and Google Chrome on the host"]
    fn installed_browsers_resolve_to_pinnable_native_elf() {
        let catalog = super::super::Catalog::discover(None, || false);
        for (id, elf) in [
            ("firefox", "/usr/lib/firefox/firefox"),
            ("google-chrome", "/opt/google/chrome/chrome"),
        ] {
            let searched = catalog
                .search(id, || false)
                .into_iter()
                .find(|s| s.entry.id() == id)
                .unwrap()
                .entry;
            let pinned = catalog.pinned(id).unwrap();
            assert_eq!(searched, pinned);
            pinned.revalidate().unwrap();
            let launch = pinned.launch.unwrap();
            assert_eq!(launch.program, Path::new(elf));
            assert!(native_elf(&launch));
            assert!(launch.browser.is_some());
        }
    }
}
