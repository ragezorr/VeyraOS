//! Optional choice shared only by apps launched with the same private session file.
//! The launcher creates and removes the private parent directory. This module
//! does not consult or modify host settings, global desktop configuration, or
//! application preferences outside that file.
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

pub const FILE_ENV: &str = "VEYRA_SESSION_THEME_FILE";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeChoice {
    Light,
    Dark,
    Auto,
}

impl ThemeChoice {
    pub const ALL: [Self; 3] = [Self::Light, Self::Dark, Self::Auto];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::Auto => "auto",
        }
    }

    pub fn step(self, delta: i32) -> Self {
        Self::ALL[(self as i32 + delta.rem_euclid(3)).rem_euclid(3) as usize]
    }
}

/// The absolute session path, or None if launched without a shared session.
pub fn session_file() -> io::Result<Option<PathBuf>> {
    checked_path(std::env::var_os(FILE_ENV).map(PathBuf::from))
}

fn checked_path(path: Option<PathBuf>) -> io::Result<Option<PathBuf>> {
    match path {
        Some(path) if !path.is_absolute() || path.file_name().is_none() => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "VEYRA_SESSION_THEME_FILE must name an absolute file path",
        )),
        path => Ok(path),
    }
}

/// Read the current choice. An unconfigured or not-yet-created session has none.
pub fn load() -> io::Result<Option<ThemeChoice>> {
    match session_file()? {
        Some(path) => load_file(&path),
        None => Ok(None),
    }
}

fn load_file(path: &Path) -> io::Result<Option<ThemeChoice>> {
    if !existing_regular_file(path)? {
        return Ok(None);
    }
    // The whole wire format is at most six bytes. Never buffer arbitrary file contents.
    let mut bytes = Vec::with_capacity(8);
    let file = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    file.take(8).read_to_end(&mut bytes)?;
    match bytes.as_slice() {
        b"light" | b"light\n" => Ok(Some(ThemeChoice::Light)),
        b"dark" | b"dark\n" => Ok(Some(ThemeChoice::Dark)),
        b"auto" | b"auto\n" => Ok(Some(ThemeChoice::Auto)),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid Veyra session theme choice",
        )),
    }
}

/// Publish a complete choice using an atomic rename in the private parent.
/// With no session environment this is intentionally a no-op.
pub fn store(choice: ThemeChoice) -> io::Result<()> {
    match session_file()? {
        Some(path) => store_file(&path, choice),
        None => Ok(()),
    }
}

fn store_file(path: &Path, choice: ThemeChoice) -> io::Result<()> {
    existing_regular_file(path)?;
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "theme file has no parent"))?;
    let mut staged = tempfile::Builder::new()
        .prefix(".veyra-theme-")
        .tempfile_in(parent)?;
    writeln!(staged, "{}", choice.name())?;
    staged.persist(path).map_err(|err| err.error)?;
    Ok(())
}

fn existing_regular_file(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => Ok(true),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Veyra session theme path is not a regular file",
        )),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

/// Auto uses an inherited hint; it does not read or change desktop preferences.
pub fn is_dark(choice: ThemeChoice) -> bool {
    match choice {
        ThemeChoice::Light => false,
        ThemeChoice::Dark => true,
        ThemeChoice::Auto => match std::env::var("VEYRA_SYSTEM_THEME").as_deref() {
            Ok("dark") => true,
            Ok("light") => false,
            _ => {
                std::env::var("GTK_THEME").is_ok_and(|v| v.to_ascii_lowercase().ends_with(":dark"))
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, symlink};

    #[test]
    fn publishes_only_complete_choices_and_replaces_inode() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("theme");
        assert_eq!(load_file(&path)?, None);
        store_file(&path, ThemeChoice::Light)?;
        let old = File::open(&path)?;
        for choice in ThemeChoice::ALL {
            store_file(&path, choice)?;
            assert_eq!(fs::read_to_string(&path)?, format!("{}\n", choice.name()));
            assert_eq!(load_file(&path)?, Some(choice));
            assert_eq!(fs::metadata(&path)?.mode() & 0o777, 0o600);
        }
        assert_ne!(old.metadata()?.ino(), fs::metadata(&path)?.ino());
        let mut previous = String::new();
        (&old).read_to_string(&mut previous)?;
        assert_eq!(previous, "light\n");
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn rejects_malformed_and_unsafe_path_types_without_writes() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("theme");
        assert!(checked_path(None)?.is_none());
        assert_eq!(
            checked_path(Some(PathBuf::from("relative")))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        fs::write(&path, b"dark\nlight\n")?;
        assert_eq!(
            load_file(&path).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let link = dir.path().join("link");
        symlink(&path, &link)?;
        assert_eq!(
            load_file(&link).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            store_file(&link, ThemeChoice::Auto).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(fs::read(&path)?, b"dark\nlight\n");
        assert_eq!(
            store_file(&dir.path().join("missing/theme"), ThemeChoice::Auto)
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        assert!(!is_dark(ThemeChoice::Light));
        assert!(is_dark(ThemeChoice::Dark));
        Ok(())
    }
}
