//! XDG storage for one explicitly saved note.
use std::{
    env, fs,
    io::{self, Read, Write},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

pub(crate) const LIMIT: usize = 64 * 1024;

fn path() -> io::Result<PathBuf> {
    let absolute = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let data = absolute("XDG_DATA_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/share")))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "no absolute XDG data directory or HOME",
            )
        })?;
    Ok(data.join("veyra").join("notes").join("note.txt"))
}

fn load_from(path: &Path) -> io::Result<Option<String>> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let mut buf = Vec::new();
    file.take((LIMIT + 1) as u64).read_to_end(&mut buf)?;
    if buf.len() > LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "note exceeds 64 KiB",
        ));
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

fn save_to(path: &Path, text: &str) -> io::Result<()> {
    if text.len() > LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "note exceeds 64 KiB",
        ));
    }
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing note directory"))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(text.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|err| err.error)?;
    fs::File::open(dir)?.sync_all()
}

pub(crate) fn load() -> io::Result<Option<String>> {
    load_from(&path()?)
}

pub(crate) fn save(text: &str) -> io::Result<()> {
    save_to(&path()?, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_previous_note_on_oversize_save() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let p = dir.path().join("private").join("note.txt");
        assert_eq!(load_from(&p)?, None);
        save_to(&p, "Заметка\n")?;
        assert_eq!(load_from(&p)?.as_deref(), Some("Заметка\n"));
        assert!(save_to(&p, &"x".repeat(LIMIT + 1)).is_err());
        assert_eq!(load_from(&p)?.as_deref(), Some("Заметка\n"));
        save_to(&p, "")?;
        assert_eq!(load_from(&p)?.as_deref(), Some(""));
        assert_eq!(fs::read_dir(p.parent().unwrap())?.count(), 1);
        Ok(())
    }

    #[test]
    fn rejects_corrupt_data() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let p = dir.path().join("note.txt");
        fs::write(&p, [0xff])?;
        assert_eq!(
            load_from(&p).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        fs::write(&p, vec![b'x'; LIMIT + 1])?;
        assert_eq!(
            load_from(&p).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        Ok(())
    }
}
