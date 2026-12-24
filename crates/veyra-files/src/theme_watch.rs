//! Watch a session file via its parent so atomic renames leave the watch intact.
use std::{
    ffi::CString,
    fs::File,
    io::{self, Read},
    os::{
        fd::{AsFd, FromRawFd},
        unix::ffi::OsStrExt,
    },
};

pub(crate) struct ThemeWatch {
    fd: File,
    name: Vec<u8>,
}

impl ThemeWatch {
    pub fn start() -> io::Result<Option<Self>> {
        let Some(path) = veyra_ui::theme::session_file()? else {
            return Ok(None);
        };
        Self::for_path(&path).map(Some)
    }

    fn for_path(path: &std::path::Path) -> io::Result<Self> {
        let name = path
            .file_name()
            .filter(|_| path.is_absolute())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "need absolute session theme file",
                )
            })?;
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("missing theme parent"))?;
        let parent = CString::new(parent.as_os_str().as_bytes())?;
        // inotify owns the newly created descriptor and does not block on read.
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = unsafe { File::from_raw_fd(fd) };
        use std::os::fd::AsRawFd;
        let watch = unsafe {
            libc::inotify_add_watch(
                fd.as_raw_fd(),
                parent.as_ptr(),
                libc::IN_MOVED_TO
                    | libc::IN_CLOSE_WRITE
                    | libc::IN_DELETE
                    | libc::IN_MOVED_FROM
                    | libc::IN_DELETE_SELF
                    | libc::IN_MOVE_SELF
                    | libc::IN_ONLYDIR,
            )
        };
        if watch < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            fd,
            name: name.as_bytes().to_vec(),
        })
    }

    pub fn fd(&self) -> impl AsFd + '_ {
        &self.fd
    }

    pub fn changed(&mut self) -> io::Result<bool> {
        let mut changed = false;
        let mut block = [0u8; 4096];
        loop {
            match self.fd.read(&mut block) {
                Ok(0) => return Err(io::Error::other("session theme watch closed")),
                Ok(n) => {
                    let mut rest = &block[..n];
                    while rest.len() >= 16 {
                        let mask = u32::from_ne_bytes(rest[4..8].try_into().unwrap());
                        let len = u32::from_ne_bytes(rest[12..16].try_into().unwrap()) as usize;
                        let Some(event) = rest.get(16..).and_then(|bs| bs.get(..len)) else {
                            return Err(io::Error::other("invalid session theme watch event"));
                        };
                        if mask & (libc::IN_IGNORED | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF)
                            != 0
                        {
                            return Err(io::Error::other("session theme directory removed"));
                        }
                        let name = event.split(|&b| b == 0).next().unwrap_or_default();
                        changed |= mask & libc::IN_Q_OVERFLOW != 0 || name == self.name;
                        rest = &rest[16 + len..];
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => return Ok(changed),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn sees_repeated_atomic_replacement_but_not_other_files() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("theme");
        let mut watch = ThemeWatch::for_path(&path)?;
        std::fs::write(dir.path().join("other"), "unrelated")?;
        assert!(!watch.changed()?);
        for value in ["light", "dark", "auto"] {
            let mut temp = tempfile::NamedTempFile::new_in(dir.path())?;
            writeln!(temp, "{value}")?;
            temp.persist(&path)?;
            assert!(watch.changed()?, "missed atomic replacement to {value}");
            assert!(!watch.changed()?, "event not drained");
        }
        Ok(())
    }
}
