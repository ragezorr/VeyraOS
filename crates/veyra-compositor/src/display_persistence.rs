//! Durable per-user connector layout. Wire IDs are valid only for a live
//! compositor generation; the file stores labels and exact mode timings.
//! The caller owns the installed-session policy and must save only after
//! the requested layout has actually been presented and explicitly kept.
use crate::dock_persistence::{
    absolute_path, c_name, check_dir_ancestor, ensure_directory, isolated_fixture,
    open_ancestors, read_private_at, uid,
};
use std::{
    collections::BTreeMap,
    ffi::{CStr, OsStr},
    fs::{File, Permissions},
    io::{self, Write},
    os::{fd::AsRawFd, unix::fs::{MetadataExt, PermissionsExt}},
    path::PathBuf,
};
use veyra_ui::display_ipc::{
    DisplayCatalog, DisplayConfig, DisplayLayout, DisplayPlacement, MAX_HEADS, MAX_LABEL, MAX_LAYOUT_COORD, SCALES,
};

const MAGIC: &str = "VEYRA-DISPLAY-LAYOUT-1";
const SUBDIR: &CStr = c"veyra";
const FILENAME: &CStr = c"display-layout";
const MAX_BYTES: usize = 4096;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn denied(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SavedPlacement {
    primary: bool,
    width: u16,
    height: u16,
    refresh_mhz: u32,
    scale: u16,
    x: i32,
    y: i32,
}

#[derive(Debug, PartialEq, Eq)]
struct SavedLayout {
    extended: bool,
    // Inactive connected connectors are retained too: a changed topology
    // must fall back to current preferred modes, not partially restore.
    heads: BTreeMap<String, Option<SavedPlacement>>,
}

fn valid_label(label: &str) -> bool {
    !label.is_empty() && label.len() <= MAX_LABEL && !label.chars().any(char::is_control)
}

fn hex_label(label: &str) -> String {
    let mut hex = String::with_capacity(label.len() * 2);
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    for &b in label.as_bytes() {
        hex.push(DIGITS[(b >> 4) as usize] as char);
        hex.push(DIGITS[(b & 15) as usize] as char);
    }
    hex
}

fn parse_label(text: &str) -> Option<String> {
    if text.is_empty() || text.len() % 2 != 0 || text.len() > MAX_LABEL * 2 {
        return None;
    }
    fn digit(c: u8) -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            _ => None,
        }
    }
    let mut bytes = Vec::with_capacity(text.len() / 2);
    for pair in text.as_bytes().chunks_exact(2) {
        bytes.push((digit(pair[0])? << 4) | digit(pair[1])?);
    }
    let label = String::from_utf8(bytes).ok()?;
    valid_label(&label).then_some(label)
}
fn number<T: std::str::FromStr + ToString>(text: &str) -> Option<T> {
    let number: T = text.parse().ok()?;
    (number.to_string() == text).then_some(number)
}
fn boolean(text: &str) -> Option<bool> {
    match text {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

impl SavedLayout {
    fn from_catalog(catalog: &DisplayCatalog) -> Option<Self> {
        let layout = catalog.layout?;
        if !catalog.valid() || !catalog.accepts_layout(layout) || catalog.extended != layout.extended {
            return None;
        }
        let mut heads = BTreeMap::new();
        for head in &catalog.heads {
            if !valid_label(&head.label) {
                return None;
            }
            let saved = if head.active {
                let placement = layout.get(head.id)?;
                // Require the scanout-confirmed mode and primary. Also reject
                // multiple modes with identical persisted timing so that
                // startup would not silently pick the wrong advertised ID.
                if head.current != Some(placement.config.mode)
                    || head.primary != (head.id == layout.primary)
                {
                    return None;
                }
                let mode = head.modes.iter().find(|m| m.id == placement.config.mode)?;
                if head.modes.iter().filter(|m|
                    (m.width, m.height, m.refresh_mhz) == (mode.width, mode.height, mode.refresh_mhz)
                ).count() != 1 {
                    return None;
                }
                Some(SavedPlacement {
                    primary: head.primary, width: mode.width, height: mode.height,
                    refresh_mhz: mode.refresh_mhz, scale: placement.config.scale_percent,
                    x: placement.x, y: placement.y,
                })
            } else {
                if head.primary || layout.get(head.id).is_some() {
                    return None;
                }
                None
            };
            if heads.insert(head.label.clone(), saved).is_some() {
                return None;
            }
        }
        let saved = Self { extended: layout.extended, heads };
        saved.valid().then_some(saved)
    }

    fn valid(&self) -> bool {
        let active: Vec<_> = self.heads.values().flatten().collect();
        !self.heads.is_empty() && self.heads.len() <= MAX_HEADS
            && self.heads.keys().all(|label|valid_label(label))
            && active.iter().filter(|p|p.primary).count() == 1
            && (!self.extended || active.len() >= 2)
            && active.iter().all(|p| {
                p.width > 0 && p.height > 0 && p.refresh_mhz > 0 && p.refresh_mhz <= 1_000_000
                    && SCALES.contains(&p.scale)
                    && (-MAX_LAYOUT_COORD..=MAX_LAYOUT_COORD).contains(&p.x)
                    && (-MAX_LAYOUT_COORD..=MAX_LAYOUT_COORD).contains(&p.y)
                    && (!p.primary && self.extended || p.x == 0 && p.y == 0)
            })
    }

    fn encode(&self) -> io::Result<Vec<u8>> {
        if !self.valid() { return Err(invalid("invalid saved display layout")); }
        use std::fmt::Write as _;
        let mut text = format!("{MAGIC}\n{}\n{}\n", u8::from(self.extended), self.heads.len());
        for (label, saved) in &self.heads {
            let label = hex_label(label);
            if let Some(p) = saved {
                writeln!(&mut text,"{label}\t1\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                    u8::from(p.primary), p.width, p.height, p.refresh_mhz, p.scale, p.x, p.y).unwrap();
            } else {
                writeln!(&mut text,"{label}\t0").unwrap();
            }
        }
        if text.len() > MAX_BYTES { return Err(invalid("saved display layout too large")); }
        Ok(text.into_bytes())
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_BYTES || !bytes.ends_with(b"\n") || bytes.contains(&b'\r') {
            return None;
        }
        let text = std::str::from_utf8(bytes).ok()?;
        let mut lines = text.split_terminator('\n');
        if lines.next()? != MAGIC { return None; }
        let extended = boolean(lines.next()?)?;
        let expected: usize = number(lines.next()?)?;
        if expected == 0 || expected > MAX_HEADS { return None; }
        let mut heads = BTreeMap::new();
        for row in lines {
            if heads.len() == expected { return None; }
            let mut fields = row.split('\t');
            let label = parse_label(fields.next()?)?;
            let active = boolean(fields.next()?)?;
            let saved = if active {
                Some(SavedPlacement {
                    primary: boolean(fields.next()?)?,
                    width: number(fields.next()?)?,
                    height: number(fields.next()?)?,
                    refresh_mhz: number(fields.next()?)?,
                    scale: number(fields.next()?)?,
                    x: number(fields.next()?)?,
                    y: number(fields.next()?)?,
                })
            } else {
                None
            };
            if fields.next().is_some() || heads.insert(label, saved).is_some() {
                return None;
            }
        }
        if heads.len() != expected { return None; }
        let saved = Self { extended, heads };
        saved.valid().then_some(saved)
    }

    fn match_catalog(&self, catalog: &DisplayCatalog) -> Option<DisplayLayout> {
        // Do not try to activate previously inactive heads or disable new heads.
        // Require a fully observed current inventory and a backend that exposes
        // the transactional multi-display configuration capability.
        if !self.valid() || !catalog.valid() || !catalog.writable || catalog.layout.is_none()
            || catalog.heads.len() != self.heads.len()
        {
            return None;
        }
        let mut primary = 0;
        let mut placements = [None; MAX_HEADS];
        let mut count = 0;
        let mut labels = std::collections::BTreeSet::new();
        for head in &catalog.heads {
            if !labels.insert(&head.label) { return None; }
            let saved = self.heads.get(&head.label)?;
            if saved.is_some() != head.active { return None; }
            let Some(p) = saved else {continue};
            let mut matches = head.modes.iter().filter(|m|
                (m.width,m.height,m.refresh_mhz)==(p.width,p.height,p.refresh_mhz)
            );
            let mode = matches.next()?;
            if matches.next().is_some() { return None; }
            if p.primary { primary = head.id; }
            placements[count] = Some(DisplayPlacement {
                config: DisplayConfig { output: head.id, mode: mode.id, scale_percent: p.scale },
                x: p.x, y: p.y,
            });
            count += 1;
        }
        let layout = DisplayLayout { primary, extended: self.extended, placements };
        // The live catalogue is authoritative for all constraints; no partial
        // restoration even if just one saved mode/scale no longer works.
        catalog.accepts_layout(layout).then_some(layout)
    }
}

struct Store { base: PathBuf, fixture: bool }
impl Store {
    fn from_env() -> io::Result<Option<Self>> {
        let fixture = std::env::var_os("VEYRA_TEST_XVFB").as_deref() == Some(OsStr::new("1"));
        let base = if let Some(path) = std::env::var_os("XDG_CONFIG_HOME").filter(|v|!v.is_empty()) {
            PathBuf::from(path)
        } else if fixture {
            return Ok(None);
        } else {
            let Some(home)=std::env::var_os("HOME").filter(|v|!v.is_empty()).map(PathBuf::from) else {
                return Ok(None);
            };
            if !absolute_path(&home) { return Err(denied("invalid display config HOME")); }
            home.join(".config")
        };
        if !absolute_path(&base) { return Err(denied("invalid display config path")); }
        if fixture && !isolated_fixture(&base) { return Ok(None); }
        Ok(Some(Self { base, fixture }))
    }

    fn directory(&self, create: bool) -> io::Result<Option<File>> {
        let name = c_name(self.base.file_name().ok_or_else(||invalid("invalid display config basename"))?)?;
        let Some(parent_path) = self.base.parent() else {return Err(invalid("invalid display config parent"))};
        let parent = match open_ancestors(parent_path) {
            Ok(dir) => dir,
            Err(err) if !create && err.kind()==io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };
        let Some(base) = ensure_directory(&parent, &name, create && !self.fixture)? else {return Ok(None)};
        check_dir_ancestor(&base,&self.base)?;
        let meta=base.metadata()?;
        if meta.uid()!=uid() || self.fixture && meta.mode()&0o7777!=0o700 {
            return Err(denied("display configuration base not owned by this user"));
        }
        let Some(dir)=ensure_directory(&base,SUBDIR,create)? else {return Ok(None)};
        let meta=dir.metadata()?;
        if meta.uid()!=uid() || meta.mode()&0o7777!=0o700 {
            return Err(denied("display configuration directory not private"));
        }
        Ok(Some(dir))
    }

    fn load(&self, catalog: &DisplayCatalog) -> io::Result<Option<DisplayLayout>> {
        let Some(dir)=self.directory(false)? else {return Ok(None)};
        let value=read_private_at(&dir,FILENAME,MAX_BYTES);
        let value=match value {
            Err(e) if e.kind()==io::ErrorKind::WouldBlock => read_private_at(&dir,FILENAME,MAX_BYTES),
            other => other,
        }?;
        Ok(value.and_then(|(data,_)|SavedLayout::decode(&data)).and_then(|saved|saved.match_catalog(catalog)))
    }

    fn save(&self, catalog:&DisplayCatalog) -> io::Result<()> {
        // Validate first; invalid requests may not create a directory or file.
        let data=SavedLayout::from_catalog(catalog).ok_or_else(||invalid("unconfirmed or ambiguous display configuration"))?.encode()?;
        let dir=self.directory(true)?.ok_or_else(||denied("display configuration directory unavailable"))?;
        if unsafe{libc::flock(dir.as_raw_fd(),libc::LOCK_EX|libc::LOCK_NB)}<0 {
            return Err(io::Error::last_os_error());
        }
        let before=read_private_at(&dir,FILENAME,MAX_BYTES)?;
        if before.as_ref().is_some_and(|(old,_)|*old==data) {return Ok(())}
        let here=PathBuf::from(format!("/proc/self/fd/{}",dir.as_raw_fd()));
        let target=here.join("display-layout");
        let mut staged=tempfile::Builder::new().prefix(".display-layout-").tempfile_in(&here)?;
        staged.as_file().set_permissions(Permissions::from_mode(0o600))?;
        staged.write_all(&data)?;
        staged.as_file().sync_all()?;
        if read_private_at(&dir,FILENAME,MAX_BYTES)?!=before {
            return Err(io::Error::new(io::ErrorKind::WouldBlock,"display layout changed concurrently"));
        }
        if before.is_none() {
            staged.persist_noclobber(&target)
        } else {
            staged.persist(&target)
        }.map_err(|failure|failure.error)?;
        dir.sync_all()?;
        Ok(())
    }
}

/// Only call at installed session startup, after current native output
/// inventory is complete; errors are safe-default fallback and never writes.
pub(crate) fn load(catalog:&DisplayCatalog)->Option<DisplayLayout> {
    match Store::from_env().and_then(|store|match store {
        Some(store)=>store.load(catalog), None=>Ok(None)
    }) {
        Ok(layout)=>layout,
        Err(e)=>{eprintln!("display layout not restored: {e}");None}
    }
}
/// Only call after Keep confirms every native scanout, never during a trial.
pub(crate) fn save(catalog:&DisplayCatalog)->io::Result<()> {
    Store::from_env()?.ok_or_else(||denied("display configuration storage unavailable"))?.save(catalog)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use veyra_ui::display_ipc::{DisplayHead,DisplayMode};

    fn mode(id:u32,width:u16,height:u16,refresh_mhz:u32)->DisplayMode {
        DisplayMode{id,width,height,refresh_mhz,preferred:true}
    }
    fn place(output:u32,mode:u32,scale_percent:u16,x:i32,y:i32)->DisplayPlacement {
        DisplayPlacement{config:DisplayConfig{output,mode,scale_percent},x,y}
    }
    fn layout(primary:u32,extended:bool,first:DisplayPlacement,second:DisplayPlacement)->DisplayLayout {
        let mut placements=[None;MAX_HEADS];
        placements[0]=Some(first);placements[1]=Some(second);
        DisplayLayout{primary,extended,placements}
    }
    fn original()->DisplayCatalog {
        let a=place(1,11,125,0,0);
        let b=place(2,22,100,1536,0);
        DisplayCatalog{
            topology:1,writable:true,extended:true,
            current:Some(a.config),layout:Some(layout(1,true,a,b)),
            heads:vec![
                DisplayHead{id:1,label:"eDP-1".into(),primary:true,active:true,
                    modes:vec![mode(11,1920,1080,60000),mode(12,1920,1080,59940)],current:Some(11)},
                DisplayHead{id:2,label:"HDMI-A-1".into(),primary:false,active:true,
                    modes:vec![mode(22,1280,1024,75000)],current:Some(22)},
                DisplayHead{id:3,label:"DP-3 подключён".into(),primary:false,active:false,
                    modes:vec![],current:None},
            ],
        }
    }
    fn restarted()->DisplayCatalog {
        // Same connectors and modes, new IDs, default arrangement and
        // selected primary. 59.94 Hz is advertised but not the saved mode.
        let a=place(51,102,100,1280,0);
        let b=place(50,201,100,0,0);
        DisplayCatalog{
            topology:99,writable:true,extended:true,current:Some(b.config),
            layout:Some(layout(50,true,b,a)),
            heads:vec![
                DisplayHead{id:50,label:"HDMI-A-1".into(),primary:true,active:true,
                    modes:vec![mode(201,1280,1024,75000)],current:Some(201)},
                DisplayHead{id:52,label:"DP-3 подключён".into(),primary:false,active:false,
                    modes:vec![],current:None},
                DisplayHead{id:51,label:"eDP-1".into(),primary:false,active:true,
                    modes:vec![mode(101,1920,1080,60000),mode(102,1920,1080,59940)],current:Some(102)},
            ],
        }
    }

    fn scratch()->(tempfile::TempDir,Store) {
        let scratch=tempfile::tempdir().unwrap();
        let base=scratch.path().join("config");
        (scratch,Store{base,fixture:false})
    }

    #[test]
    fn exact_label_and_timing_remap_across_restart() {
        let original=original();let restarted=restarted();
        assert!(original.valid());assert!(restarted.valid());
        let saved=SavedLayout::from_catalog(&original).unwrap();
        let wire=saved.encode().unwrap();
        assert_eq!(SavedLayout::decode(&wire).unwrap(),saved);
        let remapped=saved.match_catalog(&restarted).unwrap();
        assert_eq!(remapped.primary,51);
        assert!(remapped.extended);
        assert_eq!(remapped.get(51),Some(place(51,101,125,0,0)));
        assert_eq!(remapped.get(50),Some(place(50,201,100,1536,0)));
        assert_eq!(remapped.entries().count(),2);
    }

    #[test]
    fn no_restore_on_stale_topology_ambiguous_modes_or_missing_capability() {
        let saved=SavedLayout::from_catalog(&original()).unwrap();
        let mut c=restarted();c.heads.remove(1);assert!(c.valid());
        assert!(saved.match_catalog(&c).is_none());
        let mut c=restarted();c.heads[1].label="DP-4".into();assert!(c.valid());
        assert!(saved.match_catalog(&c).is_none());
        let mut c=restarted();c.heads[2].modes.remove(0);assert!(c.valid());
        assert!(saved.match_catalog(&c).is_none());
        let mut c=restarted();c.heads[2].modes.push(mode(103,1920,1080,60000));assert!(c.valid());
        assert!(saved.match_catalog(&c).is_none());
        let mut c=restarted();c.heads[1].label=c.heads[0].label.clone();assert!(c.valid());
        assert!(saved.match_catalog(&c).is_none());
        let mut c=restarted();c.writable=false;assert!(c.valid());
        assert!(saved.match_catalog(&c).is_none());
        let mut c=restarted();c.layout=None;assert!(c.valid());
        assert!(saved.match_catalog(&c).is_none());
    }

    #[test]
    fn parser_strictly_bounded() {
        let saved=SavedLayout::from_catalog(&original()).unwrap();
        let wire=saved.encode().unwrap();
        for n in 0..wire.len(){assert!(SavedLayout::decode(&wire[..n]).is_none(), "prefix accepted at {n}");}
        for invalid in [
            format!("{MAGIC}\n1\n1\n00\t1\t1\t1920\t1080\t60000\t100\t0\t0\n"),
            format!("{MAGIC}\n0\n2\n65\t1\t1\t1920\t1080\t60000\t100\t0\t0\n65\t0\n"),
            format!("{MAGIC}\n0\n1\n65\t1\t1\t1920\t1080\t060000\t100\t0\t0\n"),
            format!("{MAGIC}\n0\n1\n65\t1\t1\t1920\t1080\t60000\t101\t0\t0\n"),
            format!("{MAGIC}\n0\n1\n65\t1\t1\t1920\t1080\t60000\t100\t-0\t0\n"),
            format!("{MAGIC}\n0\n1\n65\t1\t1\t1920\t1080\t60000\t100\t0\t0\textra\n"),
            format!("{MAGIC}\n1\n1\n65\t0\n"),
        ] {assert!(SavedLayout::decode(invalid.as_bytes()).is_none(),"{invalid:?}");}
        assert!(SavedLayout::decode(&vec![b'X';MAX_BYTES+1]).is_none());
    }

    #[test]
    fn atomic_save_private_and_invalid_does_not_destroy_prior_file() {
        let (_scratch,store)=scratch();
        assert!(store.load(&original()).unwrap().is_none());
        assert!(!store.base.exists());
        store.save(&original()).unwrap();
        let target=store.base.join("veyra/display-layout");
        let dir=target.parent().unwrap();
        let bytes=std::fs::read(&target).unwrap();
        let metadata=std::fs::metadata(&target).unwrap();
        assert_eq!(metadata.mode()&0o7777,0o600);
        assert_eq!(metadata.uid(),uid());assert_eq!(metadata.nlink(),1);
        assert_eq!(std::fs::metadata(dir).unwrap().mode()&0o7777,0o700);
        assert!(store.load(&restarted()).unwrap().is_some());
        // Same contents are not rewritten. Invalid candidates cannot
        // replace or truncate the prior confirmed configuration.
        store.save(&original()).unwrap();
        assert_eq!(std::fs::metadata(&target).unwrap().ino(),metadata.ino());
        let mut bad=original();bad.heads[1].current=None;
        assert!(store.save(&bad).is_err());
        assert_eq!(std::fs::read(&target).unwrap(),bytes);
        let mut replacement=original();let a=place(1,11,125,0,0);let b=place(2,22,100,0,0);
        replacement.extended=false;replacement.layout=Some(layout(1,false,a,b));
        assert!(replacement.valid());
        store.save(&replacement).unwrap();
        let after=store.load(&restarted()).unwrap().unwrap();
        assert!(!after.extended);assert_eq!(after.get(50).unwrap().x,0);
        assert_ne!(std::fs::metadata(&target).unwrap().ino(),metadata.ino());
        assert_eq!(std::fs::read_dir(dir).unwrap().count(),1);
    }

    #[test]
    fn corrupt_file_safe_fallback_and_unsafe_links_refused() {
        let (scratch,store)=scratch();
        store.save(&original()).unwrap();
        let target=store.base.join("veyra/display-layout");
        std::fs::write(&target,b"corrupt but private\n").unwrap();
        assert!(store.load(&restarted()).unwrap().is_none());
        store.save(&original()).unwrap();
        std::fs::set_permissions(&target,Permissions::from_mode(0o644)).unwrap();
        assert!(store.load(&restarted()).is_err());
        assert!(store.save(&original()).is_err());
        std::fs::remove_file(&target).unwrap();
        let outside=scratch.path().join("outside");
        std::fs::write(&outside,b"not display data").unwrap();
        std::fs::set_permissions(&outside,Permissions::from_mode(0o600)).unwrap();
        symlink(&outside,&target).unwrap();
        assert!(store.load(&restarted()).is_err());assert!(store.save(&original()).is_err());
        assert_eq!(std::fs::read(&outside).unwrap(),b"not display data");
        std::fs::remove_file(&target).unwrap();
        std::fs::hard_link(&outside,&target).unwrap();
        assert!(store.load(&restarted()).is_err());assert!(store.save(&original()).is_err());
        assert_eq!(std::fs::read(&outside).unwrap(),b"not display data");
    }

    #[test]
    fn refuses_symlinked_and_nonprivate_configuration_directories() {
        let (scratch,store)=scratch();
        let outside=scratch.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        symlink(&outside,&store.base).unwrap();
        assert!(store.save(&original()).is_err());
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(),0);
        std::fs::remove_file(&store.base).unwrap();
        store.save(&original()).unwrap();
        std::fs::set_permissions(store.base.join("veyra"),Permissions::from_mode(0o755)).unwrap();
        assert!(store.load(&restarted()).is_err());assert!(store.save(&original()).is_err());
    }
}
