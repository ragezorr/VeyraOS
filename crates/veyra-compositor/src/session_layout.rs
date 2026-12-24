//! Versioned session layout, not a launcher. Only topology and four known
//! app slots can be represented. There is no command, filename or document field.
use crate::{dock_persistence as fsops, spaces::MAX_SPACES};
use std::{
    fs::{File, Permissions},
    io::{self, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, PermissionsExt},
    },
    path::PathBuf,
};
const LIMIT: usize = 1024;
const FILE: &std::ffi::CStr = c"session-layout-v1";
const APPS: [&str; 4] = ["files", "notes", "settings", "monitor"];
fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid session geometry")
}
pub(super) fn valid_spaces(ids: &[u64], active: u64, high: u64) -> bool {
    !ids.is_empty()
        && ids.len() <= MAX_SPACES
        && ids[0] != 0
        && ids.windows(2).all(|x| x[0] < x[1])
        && ids.contains(&active)
        && ids.last().is_some_and(|last| *last <= high)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Key {
    Files,
    Notes,
    Settings,
    Monitor,
}
impl Key {
    pub(super) const ALL: [Self; 4] = [Self::Files, Self::Notes, Self::Settings, Self::Monitor];
    fn parse(s: &str) -> Option<Self> {
        APPS.iter().position(|x| *x == s).map(|i| Self::ALL[i])
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Place {
    pub desk: u64,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
impl Place {
    fn valid(self) -> bool {
        (-65536..=65536).contains(&self.x)
            && (-65536..=65536).contains(&self.y)
            && (1..=4000).contains(&self.w)
            && (1..=3000).contains(&self.h)
    }
    /// Logical window-geometry coordinates. Only an actual measured work
    /// rectangle is used. Clients whose minima exceed it keep their normal,
    /// valid size with the titlebar anchored at the accessible upper left.
    pub(super) fn fit(self, work: (i32, i32, i32, i32), min: (i32, i32), max: (i32, i32)) -> Self {
        let (l, t, w, h) = work;
        fn dim(old: i32, available: i32, min: i32, max: i32) -> i32 {
            let ceiling = if max > 0 { max } else { i32::MAX };
            old.min(available.max(1))
                .clamp(min.max(1).min(ceiling), ceiling)
        }
        let width = dim(self.w, w, min.0, max.0);
        let height = dim(self.h, h, min.1, max.1);
        Self {
            x: self
                .x
                .clamp(l, l.saturating_add(w.saturating_sub(width).max(0))),
            y: self
                .y
                .clamp(t, t.saturating_add(h.saturating_sub(height).max(0))),
            w: width,
            h: height,
            ..self
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Layout {
    pub desks: Vec<u64>,
    pub active: u64,
    pub high: u64,
    pub apps: [Option<Place>; 4],
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            desks: vec![1],
            active: 1,
            high: 1,
            apps: [None; 4],
        }
    }
}
impl Layout {
    fn valid(&self) -> bool {
        valid_spaces(&self.desks, self.active, self.high)
            && self
                .apps
                .iter()
                .flatten()
                .all(|r| r.valid() && self.desks.contains(&r.desk))
    }
    fn encode(&self) -> io::Result<String> {
        use std::fmt::Write as _;
        if !self.valid() {
            return Err(bad());
        }
        let mut out = format!("VEYRA-SESSION-1\nspaces {} {}", self.active, self.high);
        for n in &self.desks {
            let _ = write!(out, " {n}");
        }
        out.push('\n');
        for (idx, p) in self.apps.iter().enumerate() {
            if let Some(p) = p {
                let _ = writeln!(
                    out,
                    "app {} {} {} {} {} {}",
                    APPS[idx], p.desk, p.x, p.y, p.w, p.h
                );
            }
        }
        Ok(out)
    }
    fn decode(raw: &[u8]) -> io::Result<Self> {
        if raw.len() > LIMIT || !raw.ends_with(b"\n") {
            return Err(bad());
        }
        let mut lines = std::str::from_utf8(raw)
            .map_err(|_| bad())?
            .split_terminator('\n');
        if lines.next() != Some("VEYRA-SESSION-1") {
            return Err(bad());
        }
        let mut cols = lines.next().ok_or_else(bad)?.split(' ');
        if cols.next() != Some("spaces") {
            return Err(bad());
        }
        let mut next = || {
            cols.next()
                .ok_or_else(bad)?
                .parse::<u64>()
                .map_err(|_| bad())
        };
        let active = next()?;
        let high = next()?;
        let desks = cols
            .map(|s| s.parse().map_err(|_| bad()))
            .collect::<io::Result<Vec<_>>>()?;
        let mut out = Self {
            desks,
            active,
            high,
            apps: [None; 4],
        };
        for line in lines {
            let f: Vec<_> = line.split(' ').collect();
            let ["app", name, desk, x, y, w, h] = f.as_slice() else {
                return Err(bad());
            };
            let slot = &mut out.apps[Key::parse(name).ok_or_else(bad)? as usize];
            if slot.is_some() {
                return Err(bad());
            }
            let num = |s: &str| s.parse::<i32>().map_err(|_| bad());
            *slot = Some(Place {
                desk: desk.parse().map_err(|_| bad())?,
                x: num(x)?,
                y: num(y)?,
                w: num(w)?,
                h: num(h)?,
            });
        }
        // Canonical equality rejects alternative spellings, whitespace and
        // duplicate/unknown fields instead of rewriting a foreign format.
        if out.encode()?.as_bytes() != raw {
            return Err(bad());
        }
        Ok(out)
    }
}
pub(super) struct Store {
    base: PathBuf,
    home_local: Option<PathBuf>,
    fixture: bool,
    original: Option<(Vec<u8>, fsops::Stamp)>,
}
impl Store {
    pub(super) fn load() -> io::Result<Option<(Self, Layout)>> {
        let fixture =
            std::env::var_os("VEYRA_TEST_XVFB").as_deref() == Some(std::ffi::OsStr::new("1"));
        let (base, local) =
            if let Some(base) = std::env::var_os("XDG_STATE_HOME").filter(|x| !x.is_empty()) {
                (PathBuf::from(base), None)
            } else if fixture {
                return Ok(None);
            } else if let Some(home) = std::env::var_os("HOME").filter(|x| !x.is_empty()) {
                let local = PathBuf::from(home).join(".local");
                (local.join("state"), Some(local))
            } else {
                return Ok(None);
            };
        if !fsops::absolute_path(&base) {
            return Err(bad());
        }
        if fixture && !fsops::isolated_fixture(&base) {
            return Ok(None);
        }
        Self::open(base, local, fixture).map(Some)
    }
    fn open(
        base: PathBuf,
        home_local: Option<PathBuf>,
        fixture: bool,
    ) -> io::Result<(Self, Layout)> {
        let mut store = Self {
            base,
            home_local,
            fixture,
            original: None,
        };
        if let Some(dir) = store.dir(false)? {
            store.original = fsops::read_private_at(&dir, FILE, LIMIT)?;
        }
        let layout = store
            .original
            .as_ref()
            .map(|(bytes, _)| Layout::decode(bytes))
            .transpose()?
            .unwrap_or_default();
        Ok((store, layout))
    }
    fn dir(&self, create: bool) -> io::Result<Option<File>> {
        let parent = self.base.parent().ok_or_else(bad)?;
        if create && self.home_local.as_deref() == Some(parent) {
            let home = fsops::open_ancestors(parent.parent().ok_or_else(bad)?)?;
            if home.metadata()?.uid() != fsops::uid() {
                return Err(bad());
            }
            fsops::ensure_directory(&home, c".local", true)?;
        }
        let enclosing = match fsops::open_ancestors(parent) {
            Ok(f) => f,
            Err(e) if !create && e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let name = fsops::c_name(self.base.file_name().ok_or_else(bad)?)?;
        let Some(base) = fsops::ensure_directory(&enclosing, &name, create && !self.fixture)?
        else {
            return Ok(None);
        };
        fsops::check_dir_ancestor(&base, &self.base)?;
        let m = base.metadata()?;
        if m.uid() != fsops::uid() || self.fixture && m.mode() & 0o7777 != 0o700 {
            return Err(bad());
        }
        let Some(dir) = fsops::ensure_directory(&base, c"veyra", create)? else {
            return Ok(None);
        };
        let m = dir.metadata()?;
        if m.uid() != fsops::uid() || m.mode() & 0o7777 != 0o700 {
            return Err(bad());
        }
        Ok(Some(dir))
    }
    pub(super) fn save(&self, l: &Layout) -> io::Result<()> {
        let data = l.encode()?;
        if self.original.as_ref().map(|x| x.0.as_slice()) == Some(data.as_bytes())
            || self.original.is_none() && l == &Layout::default()
        {
            return Ok(());
        }
        let dir = self.dir(true)?.ok_or_else(bad)?;
        // SAFETY: a single advisory nonblocking lock on our pinned directory;
        // dropping the descriptor releases it, including on all error paths.
        if unsafe { libc::flock(dir.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let compare = || -> io::Result<()> {
            if fsops::read_private_at(&dir, FILE, LIMIT)? != self.original {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "session layout changed concurrently",
                ));
            }
            Ok(())
        };
        compare()?;
        let here = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()));
        let mut tmp = tempfile::Builder::new()
            .prefix(".session-layout-")
            .tempfile_in(&here)?;
        tmp.as_file()
            .set_permissions(Permissions::from_mode(0o600))?;
        tmp.write_all(data.as_bytes())?;
        tmp.as_file().sync_all()?;
        compare()?;
        let target = here.join("session-layout-v1");
        match self.original {
            None => tmp.persist_noclobber(target),
            Some(_) => tmp.persist(target),
        }
        .map_err(|e| e.error)?;
        dir.sync_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn populated() -> Layout {
        let mut l = Layout {
            desks: vec![1, 3],
            active: 3,
            high: 9,
            ..Default::default()
        };
        l.apps[0] = Some(Place {
            desk: 1,
            x: 900,
            y: 700,
            w: 708,
            h: 413,
        });
        l
    }
    #[test]
    fn parser_accepts_only_bounded_known_metadata() {
        let l = populated();
        let raw = l.encode().unwrap();
        assert_eq!(Layout::decode(raw.as_bytes()).unwrap(), l);
        for s in [
            raw.replace("files", "other"),
            raw.replace("spaces 3", "spaces 7"),
            raw.replace(" 9 ", " 2 "),
            raw.replace("1 3\n", "1 1 3\n"),
            raw.replace("708", "2147483647"),
            raw.replace("files", "../files"),
            raw.replace("1\nspaces", "2\nspaces"),
            raw.clone() + "path document\n",
        ] {
            assert!(Layout::decode(s.as_bytes()).is_err());
        }
    }
    #[test]
    fn bounds_fit_topbar_dock_and_small_outputs() {
        let p = populated().apps[0].unwrap();
        let fit = p.fit((0, 25, 430, 290), (380, 230), (0, 0));
        assert_eq!((fit.x, fit.y, fit.w, fit.h), (0, 25, 430, 290));
        let tiny = p.fit((0, 25, 300, 190), (380, 230), (0, 0));
        assert_eq!((tiny.x, tiny.y, tiny.w, tiny.h), (0, 25, 380, 230));
    }
    #[test]
    fn private_atomic_roundtrip_and_lost_update_guard() {
        let t = tempfile::tempdir().unwrap();
        let base = t.path().join("state");
        let (a, _) = Store::open(base.clone(), None, false).unwrap();
        let (b, _) = Store::open(base.clone(), None, false).unwrap();
        a.save(&populated()).unwrap();
        let (c, l) = Store::open(base.clone(), None, false).unwrap();
        assert_eq!(l, populated());
        let mut next = l;
        next.active = 1;
        assert!(b.save(&next).is_err());
        assert_eq!(
            Store::open(base.clone(), None, false).unwrap().1,
            populated()
        );
        let target = base.join("veyra/session-layout-v1");
        std::fs::write(&target, b"broken").unwrap();
        assert!(c.save(&next).is_err());
        assert!(Store::open(base, None, false).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"broken");
    }
    #[test]
    fn symlink_or_nonprivate_state_is_never_followed() {
        use std::os::unix::fs::symlink;
        let t = tempfile::tempdir().unwrap();
        let base = t.path().join("state");
        let (s, _) = Store::open(base.clone(), None, false).unwrap();
        s.save(&populated()).unwrap();
        let target = base.join("veyra/session-layout-v1");
        let other = t.path().join("other");
        std::fs::rename(&target, &other).unwrap();
        symlink(&other, &target).unwrap();
        assert!(Store::open(base.clone(), None, false).is_err());
        assert!(
            std::fs::symlink_metadata(&target)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        std::fs::remove_file(&target).unwrap();
        std::fs::rename(&other, &target).unwrap();
        std::fs::set_permissions(&target, Permissions::from_mode(0o644)).unwrap();
        assert!(Store::open(base, None, false).is_err());
    }
}
