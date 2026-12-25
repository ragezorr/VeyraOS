//! User-owned, private Finder tags. Keys are opaque filesystem identities,
//! never paths or operation authority. Linux export handles (with generations)
//! and birth times prevent labels being inherited by a substituted entry.
use super::{Directory, Source, FileStamp, Outcome, component, open_directory, open_child, status};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{CStr, CString},
    fs::File,
    io::{self, Read, Write},
    os::{fd::{AsRawFd, FromRawFd}, unix::{ffi::OsStrExt, fs::MetadataExt}},
    path::{Component, Path, PathBuf},
};

const MAGIC: &str = "VEYRA-FILES-TAGS-1";
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_RECORDS: usize = 8192;
const MAX_HANDLE: usize = 128;
const MAX_IDENTITY: usize = 176;
const MAX_LIST: usize = 16_384;
const MAX_SET: usize = 64;
const DATA: &CStr = c"tags.v1";
const LOCK: &CStr = c"tags.lock";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
#[repr(u8)]
pub enum TagColor {
    Red, Orange, Yellow, Green, Blue, Purple, Gray,
}
impl TagColor {
    pub const ALL: [Self; 7] = [Self::Red, Self::Orange, Self::Yellow, Self::Green,
        Self::Blue, Self::Purple, Self::Gray];
    pub const fn label(self) -> &'static str {
        match self {
            Self::Red => "Красный", Self::Orange => "Оранжевый", Self::Yellow => "Жёлтый",
            Self::Green => "Зелёный", Self::Blue => "Синий", Self::Purple => "Фиолетовый", Self::Gray => "Серый",
        }
    }
    pub const fn rgb(self) -> [u8;3] {
        match self {
            Self::Red => [255, 88, 82], Self::Orange => [255, 155, 58], Self::Yellow => [245, 203, 48],
            Self::Green => [79, 194, 93], Self::Blue => [76, 155, 244], Self::Purple => [177, 114, 224],
            Self::Gray => [149, 150, 158],
        }
    }
    const fn bit(self) -> u8 {1 << self as u8}
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Key {
    inode: u64,
    scope: Vec<u8>,
    file: Vec<u8>,
}
type Records = BTreeMap<Key, u8>;

#[path = "tags_collection.rs"]
mod collection;
pub use collection::{CollectionWorker, CollectionReply, TaggedHit};

pub struct Tags {
    root: Option<PathBuf>,
    config: Option<File>,
    config_path: Option<PathBuf>,
    values: Records,
    candidates: BTreeSet<u64>,
}

fn error(message: &'static str) -> io::Error {io::Error::other(message)}
fn open_at(parent: &File, name: &CStr, flags: i32, mode: u32) -> io::Result<File> {
    let fd = unsafe {libc::openat(parent.as_raw_fd(), name.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_CLOEXEC, mode)};
    if fd < 0 {return Err(io::Error::last_os_error());}
    Ok(unsafe {File::from_raw_fd(fd)})
}
fn own_dir(dir: &File, private: bool) -> io::Result<()> {
    let meta = dir.metadata()?;
    if !meta.is_dir() || meta.uid()!=unsafe {libc::geteuid()} ||
        (if private {meta.mode() & 0o7777 != 0o700} else {meta.mode() & 0o022 != 0}) {
        return Err(error("untrusted tag directory"));
    }
    Ok(())
}
fn own_file(file: &File) -> io::Result<()> {
    let meta=file.metadata()?;
    if !meta.is_file() || meta.uid()!=unsafe{libc::geteuid()} || meta.mode()&0o7777!=0o600 || meta.nlink()!=1 {
        return Err(error("untrusted tag file"));
    }
    Ok(())
}
fn open_dir(parent:&File,name:&CStr)->io::Result<File> {
    let flags=libc::O_RDONLY|libc::O_DIRECTORY|libc::O_NONBLOCK;
    match open_at(parent,name,flags,0) {
        Ok(dir)=>Ok(dir),
        Err(e) if e.kind()==io::ErrorKind::NotFound=>{
            own_dir(parent,false)?;
            let rc=unsafe{libc::mkdirat(parent.as_raw_fd(),name.as_ptr(),0o700)};
            if rc!=0 && io::Error::last_os_error().kind()!=io::ErrorKind::AlreadyExists {
                return Err(io::Error::last_os_error());
            }
            open_at(parent,name,flags,0)
        }
        Err(e)=>Err(e),
    }
}
fn config_dir(path:&Path)->io::Result<File> {
    if !path.is_absolute(){return Err(error("relative tag config"));}
    let mut dir=File::open("/")?;
    for part in path.components().skip(1) {
        let Component::Normal(name)=part else{return Err(error("invalid tag config"));};
        let name=CString::new(name.as_bytes()).map_err(|_|error("invalid config component"))?;
        dir=open_dir(&dir,&name)?;
    }
    own_dir(&dir,false)?;
    let dir=open_dir(&dir,c"veyra-files")?;
    own_dir(&dir,true)?;
    Ok(dir)
}
fn hex(raw:&[u8])->String {
    use std::fmt::Write as _;
    let mut result=String::with_capacity(raw.len()*2);
    for n in raw {let _=write!(result,"{n:02x}");}
    result
}
fn decode(text:&str)->io::Result<Vec<u8>> {
    if text.is_empty() || text.len()%2!=0 || text.len()>MAX_IDENTITY*2 {return Err(error("invalid tag key length"));}
    text.as_bytes().chunks_exact(2).map(|pair| {
        let a=(pair[0] as char).to_digit(16).ok_or_else(||error("bad tag key"))?;
        let b=(pair[1] as char).to_digit(16).ok_or_else(||error("bad tag key"))?;
        Ok((a*16+b)as u8)
    }).collect()
}
fn deserialize(bytes:&[u8])->io::Result<Records>{
    let text=std::str::from_utf8(bytes).map_err(|_|error("bad tag encoding"))?;
    let mut lines=text.lines();
    if lines.next()!=Some(MAGIC){return Err(error("bad tag header"));}
    let mut values=Records::new();
    for line in lines {
        if values.len()>=MAX_RECORDS{return Err(error("too many tags"));}
        let mut f=line.split_ascii_whitespace();
        let inode=f.next().ok_or_else(||error("missing inode"))?.parse::<u64>().map_err(|_|error("bad inode"))?;
        let scope=decode(f.next().ok_or_else(||error("missing scope"))?)?;
        let file=decode(f.next().ok_or_else(||error("missing file"))?)?;
        let mask=u8::from_str_radix(f.next().ok_or_else(||error("missing colors"))?,16).map_err(|_|error("bad mask"))?;
        if mask==0 || mask&0x80!=0 || f.next().is_some() ||
            values.insert(Key{inode,scope,file},mask).is_some() {return Err(error("malformed duplicate tag"));}
    }
    Ok(values)
}
fn read_values(dir:&File)->io::Result<Records>{
    let file=match open_at(dir,DATA,libc::O_RDONLY|libc::O_NONBLOCK,0){
        Ok(v)=>v,
        Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(Records::new()),
        Err(e)=>return Err(e)
    };
    own_file(&file)?;
    if file.metadata()?.len()>MAX_BYTES as u64{return Err(error("large tag store"));}
    let mut bytes=Vec::new();
    file.take(MAX_BYTES as u64+1).read_to_end(&mut bytes)?;
    if bytes.len()>MAX_BYTES{return Err(error("large tag store"));}
    deserialize(&bytes)
}
fn serialize(values:&Records)->io::Result<Vec<u8>>{
    use std::fmt::Write as _;
    if values.len()>MAX_RECORDS{return Err(error("too many tags"));}
    let mut data=format!("{MAGIC}\n");
    for (key,mask) in values {
        let _=writeln!(&mut data,"{} {} {} {:02x}",key.inode,hex(&key.scope),hex(&key.file),mask);
        if data.len()>MAX_BYTES{return Err(error("large tag store"));}
    }
    Ok(data.into_bytes())
}
fn save(dir:&File,values:&Records)->io::Result<()>{
    let bytes=serialize(values)?;
    let mut nonce=[0u8;16];
    if unsafe{libc::getrandom(nonce.as_mut_ptr().cast(),nonce.len(),0)}!=nonce.len() as isize {
        return Err(error("tag nonce unavailable"));
    }
    let name=CString::new(format!(".tags-{}.tmp",hex(&nonce))).unwrap();
    let mut file=open_at(dir,&name,libc::O_WRONLY|libc::O_CREAT|libc::O_EXCL,0o600)?;
    let result=(||{
        own_file(&file)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        // Refuse to overwrite a malformed or untrusted existing store.
        read_values(dir)?;
        if unsafe {libc::renameat(dir.as_raw_fd(),name.as_ptr(),dir.as_raw_fd(),DATA.as_ptr())}!=0 {
            return Err(io::Error::last_os_error());
        }
        dir.sync_all()
    })();
    if result.is_err(){unsafe{libc::unlinkat(dir.as_raw_fd(),name.as_ptr(),0);}}
    result
}
/// Explicitly unlock before closing: another test or process may fork while
/// our descriptor is live, retaining a reference to the open file description.
struct Lock(File);
impl Lock {
    fn acquire(file:File)->Result<Self,Outcome>{
        if unsafe{libc::flock(file.as_raw_fd(),libc::LOCK_EX|libc::LOCK_NB)}!=0 {
            return Err(map_error(io::Error::last_os_error()));
        }
        Ok(Self(file))
    }
}
impl Drop for Lock {
    fn drop(&mut self){unsafe{libc::flock(self.0.as_raw_fd(),libc::LOCK_UN);}}
}
fn current_config(path:&Path,expected:&File)->Result<(),Outcome>{
    own_dir(expected,true).map_err(map_error)?;
    let now=open_directory(path,&["veyra-files".into()])?;
    own_dir(&now,true).map_err(map_error)?;
    if super::Identity::of(&now.metadata().map_err(map_error)?)!=
        super::Identity::of(&expected.metadata().map_err(map_error)?){
        return Err(Outcome::DirectoryChanged);
    }
    Ok(())
}
fn map_error(err:io::Error)->Outcome{
    if err.kind()==io::ErrorKind::WouldBlock {Outcome::Busy} else {status(&err)}
}

/// Linux name_to_handle_at output is stable across renames and carries an
/// inode generation on supported filesystems. Never turn a saved handle into
/// a path, use open_by_handle_at, or weaken failed handle observations.
#[repr(C)]
struct Handle {bytes:u32, kind:i32, data:[u8;MAX_HANDLE]}
fn identity(pin:&File)->Result<Vec<u8>,Outcome>{
    let mut handle=Handle{bytes:MAX_HANDLE as u32,kind:0,data:[0;MAX_HANDLE]};
    let mut mount=0i32;
    let rc=unsafe{libc::name_to_handle_at(pin.as_raw_fd(),c"".as_ptr(),
        (&mut handle as *mut Handle).cast(),&mut mount,libc::AT_EMPTY_PATH)};
    if rc!=0 {return Err(status(&io::Error::last_os_error()));}
    if handle.bytes==0||handle.bytes as usize>MAX_HANDLE||handle.kind<=0{return Err(Outcome::Unsupported);}
    let mut sx:libc::statx=unsafe{std::mem::zeroed()};
    let rc=unsafe{libc::statx(pin.as_raw_fd(),c"".as_ptr(),libc::AT_EMPTY_PATH|libc::AT_NO_AUTOMOUNT,
        libc::STATX_BTIME|libc::STATX_TYPE,&mut sx)};
    if rc!=0 || sx.stx_mask & (libc::STATX_BTIME|libc::STATX_TYPE)!=(libc::STATX_BTIME|libc::STATX_TYPE) {
        return Err(Outcome::Unsupported);
    }
    let mut fs:libc::statfs=unsafe{std::mem::zeroed()};
    if unsafe{libc::fstatfs(pin.as_raw_fd(),&mut fs)}!=0{return Err(Outcome::Unsupported);}
    // f_fsid is an opaque 8-byte filesystem identifier from the kernel. It
    // is only an additional discriminator; handle + birth time are required.
    let fsid=unsafe{std::slice::from_raw_parts((&fs.f_fsid as *const libc::fsid_t).cast::<u8>(),std::mem::size_of::<libc::fsid_t>())};
    if fsid.iter().all(|b|*b==0){return Err(Outcome::Unsupported);}
    let mut result=Vec::with_capacity(MAX_IDENTITY);
    result.extend_from_slice(&fsid);
    result.extend_from_slice(&(fs.f_type as i64).to_le_bytes());
    result.extend_from_slice(&(sx.stx_mode & libc::S_IFMT as u16).to_le_bytes());
    result.extend_from_slice(&sx.stx_btime.tv_sec.to_le_bytes());
    result.extend_from_slice(&sx.stx_btime.tv_nsec.to_le_bytes());
    result.extend_from_slice(&handle.kind.to_le_bytes());
    result.extend_from_slice(&handle.data[..handle.bytes as usize]);
    Ok(result)
}

struct Resolved {
    parent: File,
    scope: Vec<u8>,
    mount: u64,
    device: u64,
}
fn mount(pin:&File)->Result<u64,Outcome>{
    crate::storage::mount_id(pin,libc::STATX_MNT_ID_UNIQUE).map_err(map_error)
}
fn parent(root:&Path,directory:&Directory)->Result<Resolved,Outcome>{
    if directory.root!=root{return Err(Outcome::Refused);}
    let mut pin=open_directory(root,&[])?;
    let meta=pin.metadata().map_err(map_error)?;
    if meta.uid()!=unsafe{libc::geteuid()} || !meta.is_dir(){return Err(Outcome::Refused);}
    let mount_id=mount(&pin)?;
    let scope=identity(&pin)?;
    let device=meta.dev();
    for part in &directory.parts {
        pin=open_child(&pin,&component(part)?,libc::O_PATH|libc::O_DIRECTORY).map_err(map_error)?;
        let m=pin.metadata().map_err(map_error)?;
        if mount(&pin)?!=mount_id || m.dev()!=device{return Err(Outcome::CrossDevice);}
    }
    if super::Identity::of(&pin.metadata().map_err(map_error)?)!=directory.identity{return Err(Outcome::DirectoryChanged);}
    Ok(Resolved{parent:pin,scope,mount:mount_id,device})
}
fn object(resolved:&Resolved,directory:&Directory,source:&Source)->Result<(Key,File),Outcome>{
    if source.parent!=directory.identity{return Err(Outcome::SourceChanged);}
    let pin=open_child(&resolved.parent,&component(source.key())?,libc::O_PATH)
        .map_err(|e|if e.kind()==io::ErrorKind::NotFound{Outcome::SourceChanged}else{map_error(e)})?;
    let meta=pin.metadata().map_err(map_error)?;
    if FileStamp::regular_or_folder(&meta)?!=source.stamp{return Err(Outcome::SourceChanged);}
    if meta.uid()!=unsafe{libc::geteuid()} || (meta.is_file() && meta.nlink()!=1){return Err(Outcome::Refused);}
    if mount(&pin)?!=resolved.mount||meta.dev()!=resolved.device{return Err(Outcome::CrossDevice);}
    let key=Key{inode:meta.ino(),scope:resolved.scope.clone(),file:identity(&pin)?};
    Ok((key,pin))
}

impl Tags {
    pub fn disabled()->Self{Self{root:None,config:None,config_path:None,values:Records::new(),candidates:BTreeSet::new()}}
    pub fn from_environment()->Self{
        let root=std::env::var_os("VEYRA_FILES_START_DIR").or_else(||std::env::var_os("HOME")).map(PathBuf::from);
        let path=std::env::var_os("XDG_CONFIG_HOME").filter(|p|!p.is_empty()).map(PathBuf::from)
            .or_else(||std::env::var_os("HOME").map(|p|PathBuf::from(p).join(".config")));
        root.zip(path).and_then(|(root,path)|Self::at(&path,&root).ok()).unwrap_or_else(Self::disabled)
    }
    pub fn at(config:&Path,root:&Path)->io::Result<Self>{
        if !root.is_absolute(){return Err(error("relative tag root"));}
        let config_path=config.to_path_buf();
        let config=config_dir(config)?;
        let values=read_values(&config)?;
        let candidates=values.keys().map(|k|k.inode).collect();
        Ok(Self{root:Some(root.into()),config:Some(config),config_path:Some(config_path),values,candidates})
    }
    pub fn enabled(&self)->bool{self.root.is_some()&&self.config.is_some()}
    pub fn reload(&mut self)->Result<(),Outcome>{
        let dir=self.config.as_ref().ok_or(Outcome::Unsupported)?;
        let path=self.config_path.as_ref().ok_or(Outcome::Unsupported)?;
        match current_config(path,dir).and_then(|()|read_values(dir).map_err(map_error)) {
            Ok(values)=>{self.candidates=values.keys().map(|k|k.inode).collect();self.values=values;Ok(())}
            Err(e)=>{self.values.clear();self.candidates.clear();Err(e)}
        }
    }
    pub fn colors(&self,directory:&Directory,sources:&[Source])->Result<Vec<Vec<TagColor>>,Outcome>{
        if sources.len()>MAX_LIST{return Err(Outcome::Refused);}
        let root=self.root.as_ref().ok_or(Outcome::Unsupported)?;
        if &directory.root!=root{return Err(Outcome::Refused);}
        if self.values.is_empty()||!sources.iter().any(|s|self.candidates.contains(&s.stamp.identity.ino)){
            return Ok(vec![vec![];sources.len()]);
        }
        let resolved=parent(root,directory)?;
        let colors=sources.iter().map(|source|{
            if !self.candidates.contains(&source.stamp.identity.ino){return vec![];}
            let mask=object(&resolved,directory,source).ok().and_then(|(key,_)|self.values.get(&key)).copied().unwrap_or(0);
            TagColor::ALL.into_iter().filter(|color|mask&color.bit()!=0).collect()
        }).collect();
        Ok(colors)
    }
    /// The masks are exact for this observed selection: bitwise intersection
    /// for common colors and union for mixed colors. No unsupported object is
    /// treated as merely untagged. Read the current atomic database, not the
    /// frame cache, so menu colors represent the selection at opening.
    pub fn selection_masks(&self,directory:&Directory,sources:&[Source])->Result<(u8,u8),Outcome>{
        if !(1..=MAX_SET).contains(&sources.len()){return Err(Outcome::Refused);}
        let dir=self.config.as_ref().ok_or(Outcome::Unsupported)?;
        let root=self.root.as_ref().ok_or(Outcome::Unsupported)?;
        let config_path=self.config_path.as_ref().ok_or(Outcome::Unsupported)?;
        current_config(config_path,dir)?;
        let values=read_values(dir).map_err(map_error)?;
        let resolved=parent(root,directory)?;
        let mut seen=BTreeSet::new();
        let mut all=0x7f;
        let mut any=0;
        for source in sources {
            let (key,_pin)=object(&resolved,directory,source)?;
            if !seen.insert(key.clone()){return Err(Outcome::Refused);}
            let mask=values.get(&key).copied().unwrap_or(0);
            all &= mask;
            any |= mask;
        }
        current_config(config_path,dir)?;
        Ok((all,any))
    }
    /// Batch changes are purely to the private database. A stale selected
    /// object or duplicate selected identity aborts before publication.
    pub fn set(&mut self,directory:&Directory,sources:&[Source],color:TagColor,enabled:bool)->Result<(),Outcome>{
        if !(1..=MAX_SET).contains(&sources.len()){return Err(Outcome::Refused);}
        let dir=self.config.as_ref().ok_or(Outcome::Unsupported)?;
        let root=self.root.as_ref().ok_or(Outcome::Unsupported)?;
        let config_path=self.config_path.as_ref().ok_or(Outcome::Unsupported)?;
        current_config(config_path,dir)?;
        let lock=open_at(dir,LOCK,libc::O_RDWR|libc::O_CREAT|libc::O_NONBLOCK,0o600).map_err(map_error)?;
        own_file(&lock).map_err(map_error)?;
        let _guard=Lock::acquire(lock)?;
        let mut values=read_values(dir).map_err(map_error)?;
        let resolved=parent(root,directory)?;
        let mut keys=BTreeSet::new();
        let mut pins=Vec::with_capacity(sources.len());
        for source in sources {
            let (key,pin)=object(&resolved,directory,source)?;
            if !keys.insert(key.clone()){return Err(Outcome::Refused);}
            pins.push((key,pin));
        }
        // Reopen the displayed parent + names just before commit. If a race
        // occurs after this boundary, only the original opaque identity can
        // receive the label, never the new path occupant.
        let resolved_again=parent(root,directory)?;
        for (source,(expected,pin)) in sources.iter().zip(pins.iter()){
            let (actual,_)=object(&resolved_again,directory,source)?;
            if &actual!=expected||identity(pin)?!=expected.file{return Err(Outcome::SourceChanged);}
        }
        for key in keys {
            let value=values.entry(key.clone()).or_default();
            if enabled{*value|=color.bit();} else{*value&=!color.bit();}
            if *value==0{values.remove(&key);}
        }
        current_config(config_path,dir)?;
        save(dir,&values).map_err(map_error)?;
        if current_config(config_path,dir).is_err() {
            self.values.clear();self.candidates.clear();
            return Err(Outcome::NeedsVerification);
        }
        self.candidates=values.keys().map(|k|k.inode).collect();
        self.values=values;
        Ok(())
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use std::{fs,ffi::{OsStr,OsString},os::unix::{ffi::OsStringExt,fs::{PermissionsExt,symlink}}};
    struct Fixture { _temp:tempfile::TempDir,config:PathBuf,root:PathBuf }
    impl Fixture{
        fn new()->io::Result<Self>{
            let temp=tempfile::tempdir()?;
            let config=temp.path().join("config");
            let root=temp.path().join("home");
            fs::create_dir(&config)?;
            fs::create_dir(&root)?;
            Ok(Self{_temp:temp,config,root})
        }
        fn tags(&self)->Tags{Tags::at(&self.config,&self.root).expect("private tag store")}
        fn observe(&self,parts:&[&str],name:&OsStr)->(Directory,Source){
            let parts:Vec<OsString>=parts.iter().map(OsString::from).collect();
            let d=Directory::inspect(self.root.clone(),parts.clone()).unwrap();
            let mut path=self.root.clone();path.extend(parts);path.push(name);
            let s=Source::in_directory(&d,name.to_os_string(),&fs::symlink_metadata(path).unwrap()).unwrap();
            (d,s)
        }
        fn store(&self)->PathBuf{self.config.join("veyra-files/tags.v1")}
    }

    #[test]
    fn tags_survive_restart_rename_and_edit_without_touching_file()->io::Result<()>{
        let t=Fixture::new()?;
        let raw=OsString::from_vec(vec![b'f',0xff,b'o']);
        let old=t.root.join(&raw);
        fs::write(&old,b"exact content")?;
        let before=fs::metadata(&old)?;
        let (directory,source)=t.observe(&[],&raw);
        let mut tags=t.tags();
        assert!(tags.enabled());
        assert_eq!(tags.colors(&directory,&[source.clone()]),Ok(vec![vec![]]));
        assert_eq!(tags.set(&directory,&[source.clone()],TagColor::Blue,true),Ok(()));
        assert_eq!(tags.set(&directory,&[source.clone()],TagColor::Purple,true),Ok(()));
        let after=fs::metadata(&old)?;
        assert_eq!((before.ino(),before.len(),before.mode(),before.ctime(),before.ctime_nsec()),(after.ino(),after.len(),after.mode(),after.ctime(),after.ctime_nsec()));
        assert_eq!(fs::read(&old)?,b"exact content");
        assert_eq!(fs::metadata(t.store())?.mode()&0o7777,0o600);
        assert_eq!(fs::metadata(t.store().parent().unwrap())?.mode()&0o7777,0o700);
        assert_eq!(t.tags().colors(&directory,&[source]),Ok(vec![vec![TagColor::Blue,TagColor::Purple]]));
        fs::create_dir(t.root.join("sub"))?;
        fs::rename(&old,t.root.join("sub/renamed"))?;
        fs::write(t.root.join("sub/renamed"),b"updated content")?;
        let (directory,source)=t.observe(&["sub"],OsStr::new("renamed"));
        let mut reopened=t.tags();
        assert_eq!(reopened.colors(&directory,&[source.clone()]),Ok(vec![vec![TagColor::Blue,TagColor::Purple]]));
        reopened.set(&directory,&[source.clone()],TagColor::Blue,false).unwrap();
        assert_eq!(t.tags().colors(&directory,&[source.clone()]),Ok(vec![vec![TagColor::Purple]]));
        reopened.set(&directory,&[source.clone()],TagColor::Purple,false).unwrap();
        assert_eq!(t.tags().colors(&directory,&[source]),Ok(vec![vec![]]));
        assert!(read_values(reopened.config.as_ref().unwrap())?.is_empty());
        Ok(())
    }
    #[test]
    fn folder_tags_follow_identity_not_new_path_occupant()->io::Result<()>{
        let t=Fixture::new()?;
        fs::create_dir(t.root.join("old-folder"))?;
        fs::write(t.root.join("old-folder/child"),b"original")?;
        let (d,s)=t.observe(&[],OsStr::new("old-folder"));
        let mut tags=t.tags();
        tags.set(&d,&[s.clone()],TagColor::Green,true).unwrap();
        fs::rename(t.root.join("old-folder"),t.root.join("renamed-folder"))?;
        fs::create_dir(t.root.join("old-folder"))?;
        assert_eq!(tags.set(&d,&[s],TagColor::Red,true),Err(Outcome::SourceChanged));
        let (d,old)=t.observe(&[],OsStr::new("old-folder"));
        let (_,renamed)=t.observe(&[],OsStr::new("renamed-folder"));
        assert_eq!(tags.colors(&d,&[old,renamed]),Ok(vec![vec![],vec![TagColor::Green]]));
        assert_eq!(fs::read(t.root.join("renamed-folder/child"))?,b"original");
        Ok(())
    }
    #[test]
    fn stale_batch_replacement_and_hardlink_refuse_without_partial_write()->io::Result<()>{
        let t=Fixture::new()?;
        fs::write(t.root.join("a"),b"first")?;
        fs::write(t.root.join("b"),b"second")?;
        let (d,a)=t.observe(&[],OsStr::new("a"));
        let (_,b)=t.observe(&[],OsStr::new("b"));
        let mut tags=t.tags();
        tags.set(&d,&[a.clone(),b.clone()],TagColor::Yellow,true).unwrap();
        fs::rename(t.root.join("b"),t.root.join("b-original"))?;
        fs::write(t.root.join("b"),b"replacement")?;
        let snapshot=fs::read(t.store())?;
        assert_eq!(tags.set(&d,&[a.clone(),b],TagColor::Red,true),Err(Outcome::SourceChanged));
        assert_eq!(fs::read(t.store())?,snapshot);
        let (_,b)=t.observe(&[],OsStr::new("b"));
        assert_eq!(tags.colors(&d,&[a.clone(),b]),Ok(vec![vec![TagColor::Yellow],vec![]]));
        assert_eq!(tags.set(&d,&[a.clone(),a],TagColor::Red,true),Err(Outcome::Refused));
        fs::hard_link(t.root.join("a"),t.root.join("a-link"))?;
        let (_,a)=t.observe(&[],OsStr::new("a"));
        assert_eq!(tags.set(&d,&[a],TagColor::Red,true),Err(Outcome::Refused));
        fs::remove_file(t.root.join("b"))?;
        symlink(t.root.join("a"),t.root.join("b"))?;
        assert_eq!(fs::read(t.store())?,snapshot);
        Ok(())
    }
    #[test]
    fn multiple_windows_merge_and_reload_and_lock_contention()->io::Result<()>{
        let t=Fixture::new()?;
        fs::write(t.root.join("a"),b"a")?;
        let (d,a)=t.observe(&[],OsStr::new("a"));
        let mut x=t.tags();let mut y=t.tags();
        x.set(&d,&[a.clone()],TagColor::Red,true).unwrap();
        y.set(&d,&[a.clone()],TagColor::Gray,true).unwrap();
        x.reload().unwrap();
        assert_eq!(x.colors(&d,&[a.clone()]),Ok(vec![vec![TagColor::Red,TagColor::Gray]]));
        let file=open_at(x.config.as_ref().unwrap(),LOCK,libc::O_RDWR|libc::O_NONBLOCK,0)?;
        let _lock=Lock::acquire(file).ok().expect("test lock");
        assert_eq!(y.set(&d,&[a],TagColor::Orange,true),Err(Outcome::Busy));
        Ok(())
    }
    #[test]
    fn corrupted_or_unsafe_store_is_never_replaced()->io::Result<()>{
        let t=Fixture::new()?;
        fs::write(t.root.join("a"),b"a")?;
        let (d,a)=t.observe(&[],OsStr::new("a"));
        let mut tags=t.tags();
        tags.set(&d,&[a.clone()],TagColor::Red,true).unwrap();
        fs::write(t.store(),b"corrupt header")?;
        assert!(tags.reload().is_err());
        assert_eq!(tags.colors(&d,&[a.clone()]),Ok(vec![vec![]]));
        assert!(tags.set(&d,&[a.clone()],TagColor::Blue,true).is_err());
        assert_eq!(fs::read(t.store())?,b"corrupt header");
        fs::remove_file(t.store())?;
        let other=t.config.join("external-file");
        fs::write(&other,b"external")?;
        symlink(&other,t.store())?;
        assert!(tags.set(&d,&[a.clone()],TagColor::Blue,true).is_err());
        assert_eq!(fs::read(other)?,b"external");
        fs::remove_file(t.store())?;
        fs::write(t.store(),format!("{MAGIC}\n"))?;
        fs::set_permissions(t.store(),fs::Permissions::from_mode(0o644))?;
        assert!(Tags::at(&t.config,&t.root).is_err());
        assert!(tags.set(&d,&[a],TagColor::Blue,true).is_err());
        Ok(())
    }
    #[test]
    fn scope_replacement_symlink_directory_and_other_root_refused()->io::Result<()>{
        let t=Fixture::new()?;
        fs::create_dir(t.root.join("sub"))?;
        fs::write(t.root.join("sub/a"),b"a")?;
        let (d,a)=t.observe(&["sub"],OsStr::new("a"));
        let mut tags=t.tags();
        tags.set(&d,&[a.clone()],TagColor::Orange,true).unwrap();
        let original=fs::read(t.store())?;
        fs::rename(t.root.join("sub"),t.root.join("old"))?;
        symlink(t.root.join("old"),t.root.join("sub"))?;
        assert!(tags.set(&d,&[a.clone()],TagColor::Purple,true).is_err());
        assert!(tags.colors(&d,&[a]).is_err());
        fs::create_dir(t._temp.path().join("foreign"))?;
        let foreign=t._temp.path().join("foreign");
        fs::write(foreign.join("a"),b"outside")?;
        let foreign_dir=Directory::inspect(foreign.clone(),vec![]).unwrap();
        let foreign_source=Source::in_directory(&foreign_dir,"a".into(),&fs::metadata(foreign.join("a"))?).unwrap();
        assert_eq!(tags.set(&foreign_dir,&[foreign_source],TagColor::Green,true),Err(Outcome::Refused));
        assert_eq!(fs::read(t.store())?,original);
        Ok(())
    }
    #[test]
    fn replaced_private_metadata_directory_refuses_old_descriptor()->io::Result<()>{
        let t=Fixture::new()?;
        fs::write(t.root.join("a"),b"a")?;
        let (d,a)=t.observe(&[],OsStr::new("a"));
        let mut tags=t.tags();
        tags.set(&d,&[a.clone()],TagColor::Red,true).unwrap();
        let old=t.config.join("veyra-files.old");
        fs::rename(t.config.join("veyra-files"),&old)?;
        fs::create_dir(t.config.join("veyra-files"))?;
        fs::set_permissions(t.config.join("veyra-files"),fs::Permissions::from_mode(0o700))?;
        let snapshot=fs::read(old.join("tags.v1"))?;
        assert_eq!(tags.reload(),Err(Outcome::DirectoryChanged));
        assert_eq!(tags.colors(&d,&[a.clone()]),Ok(vec![vec![]]));
        assert_eq!(tags.set(&d,&[a],TagColor::Blue,true),Err(Outcome::DirectoryChanged));
        assert_eq!(fs::read(old.join("tags.v1"))?,snapshot);
        assert!(!t.store().exists());
        Ok(())
    }
    #[test]
    fn store_parser_rejects_duplicates_and_invalid_mask_and_size(){
        let key="1 aa bb 01";
        assert!(deserialize(format!("{MAGIC}\n{key}\n{key}\n").as_bytes()).is_err());
        assert!(deserialize(format!("{MAGIC}\n1 aa bb 80\n").as_bytes()).is_err());
        assert!(deserialize(format!("{MAGIC}\n1 aa bb 00\n").as_bytes()).is_err());
        assert!(deserialize(format!("{MAGIC}\n1 a bb 01\n").as_bytes()).is_err());
    }
}
