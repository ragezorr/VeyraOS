//! Private, bounded home-folder bookmarks. A bookmark describes a previously
//! observed directory, not authority to follow a path or cross mounts.
use super::{component, open_child, open_directory, status, Directory, FileStamp, Outcome, Source};
use std::{
    collections::HashSet,
    ffi::{CStr, CString, OsStr, OsString},
    fs::File,
    io::{self, Read, Write},
    os::{fd::{AsRawFd, FromRawFd}, unix::{ffi::{OsStrExt, OsStringExt}, fs::MetadataExt}},
    path::{Component, Path, PathBuf},
};

const HEADER: &str = "VEYRA-FILES-FAVORITES-1";
const DATA: &CStr = c"favorites.v1";
const LOCK: &CStr = c"favorites.lock";
// Explicit unlock matters when a concurrent crash-test fork has inherited
// the same open-file description. Closing this process's fd alone does not
// necessarily release the flock until that inherited fd is gone.
struct ExclusiveLock(File);
impl Drop for ExclusiveLock {
    fn drop(&mut self) {
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN); }
    }
}
const MAX_RECORDS: usize = 8;
const MAX_PATH: usize = 4096;
const MAX_DEPTH: usize = 24;
const MAX_BYTES: usize = 96 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Proof {
    dev: u64,
    inode: u64,
    birth: i64,
    birth_ns: u32,
}
fn proof(fd: &File) -> Result<Proof, Outcome> {
    let meta = fd.metadata().map_err(|e|status(&e))?;
    if !meta.is_dir() { return Err(Outcome::Refused); }
    let mut x: libc::statx = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statx(fd.as_raw_fd(), c"".as_ptr(),
        libc::AT_EMPTY_PATH | libc::AT_SYMLINK_NOFOLLOW,
        libc::STATX_BTIME, &mut x) };
    if rc != 0 || x.stx_mask & libc::STATX_BTIME == 0 || x.stx_btime.tv_nsec >= 1_000_000_000 {
        // dev+inode alone cannot identify an object across launches: inode
        // reuse can rebind a removed favorite to a wholly different folder.
        return Err(Outcome::Unsupported);
    }
    Ok(Proof { dev:meta.dev(), inode:meta.ino(), birth:x.stx_btime.tv_sec, birth_ns:x.stx_btime.tv_nsec })
}
fn mount(fd:&File)->Result<u64,Outcome> {
    crate::storage::mount_id(fd,libc::STATX_MNT_ID_UNIQUE).map_err(|_|Outcome::Unsupported)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Favorite { parts: Vec<OsString>, proof: Proof, id: [u8;16] }
impl Favorite {
    pub fn parts(&self)->&[OsString] { &self.parts }
    pub fn name(&self)->&OsStr { self.parts.last().expect("validated non-root bookmark") }
}

pub struct Store {
    root: PathBuf,
    root_proof: Option<Proof>,
    dir: Option<File>,
    entries: Vec<Favorite>,
}
fn error(text:&'static str)->io::Error {io::Error::other(text)}
fn open_at(parent:&File,name:&CStr,flags:i32,mode:u32)->io::Result<File> {
    let fd=unsafe{libc::openat(parent.as_raw_fd(),name.as_ptr(),flags|libc::O_NOFOLLOW|libc::O_CLOEXEC,mode)};
    if fd<0 {return Err(io::Error::last_os_error());}
    Ok(unsafe{File::from_raw_fd(fd)})
}
fn own_dir(fd:&File,private:bool)->io::Result<()> {
    let meta=fd.metadata()?;
    if !meta.is_dir() || meta.uid()!=unsafe{libc::geteuid()}
        || if private {meta.mode()&0o7777!=0o700} else {meta.mode()&0o022!=0} {
        return Err(error("untrusted favorite directory"));
    }
    Ok(())
}
fn own_file(fd:&File)->io::Result<()> {
    let meta=fd.metadata()?;
    if !meta.is_file() || meta.uid()!=unsafe{libc::geteuid()} || meta.mode()&0o7777!=0o600 || meta.nlink()!=1 {
        return Err(error("untrusted favorite file"));
    }
    Ok(())
}
fn config_directory(parent:&File,name:&CStr)->io::Result<File> {
    let flags=libc::O_RDONLY|libc::O_DIRECTORY|libc::O_NONBLOCK;
    match open_at(parent,name,flags,0) {
        Ok(dir)=>Ok(dir),
        Err(e) if e.kind()==io::ErrorKind::NotFound=>{
            own_dir(parent,false)?;
            if unsafe{libc::mkdirat(parent.as_raw_fd(),name.as_ptr(),0o700)}!=0 {
                let e=io::Error::last_os_error();
                if e.kind()!=io::ErrorKind::AlreadyExists{return Err(e);}
            }
            open_at(parent,name,flags,0)
        }
        Err(e)=>Err(e),
    }
}
fn private_config(path:&Path)->io::Result<File> {
    if !path.is_absolute(){return Err(error("relative config path"));}
    let mut dir=File::open("/")?;
    for part in path.components().skip(1){
        let Component::Normal(name)=part else{return Err(error("bad config path"));};
        let name=CString::new(name.as_bytes()).map_err(|_|error("bad config path"))?;
        dir=config_directory(&dir,&name)?;
    }
    own_dir(&dir,false)?;
    let dir=config_directory(&dir,c"veyra-files")?;
    own_dir(&dir,true)?;
    Ok(dir)
}
fn raw_parts(parts:&[OsString])->Result<Vec<u8>,Outcome>{
    if parts.is_empty()||parts.len()>MAX_DEPTH{return Err(Outcome::Refused);}
    let mut bytes=Vec::new();
    for part in parts {
        component(part)?;
        if !bytes.is_empty(){bytes.push(b'/');}
        bytes.extend_from_slice(part.as_bytes());
        if bytes.len()>MAX_PATH{return Err(Outcome::Refused);}
    }
    Ok(bytes)
}
fn decode_hex(text:&str)->io::Result<Vec<u8>> {
    if text.is_empty()||text.len()>MAX_PATH*2||text.len()%2!=0{return Err(error("bad path encoding"));}
    fn digit(b:u8)->io::Result<u8>{
        match b {
            b'0'..=b'9'=>Ok(b-b'0'),b'a'..=b'f'=>Ok(b-b'a'+10),_=>Err(error("bad path hex"))
        }
    }
    text.as_bytes().chunks_exact(2).map(|p|Ok((digit(p[0])?<<4)|digit(p[1])?)).collect()
}
fn parse_proof<'a>(fields:&mut impl Iterator<Item=&'a str>)->io::Result<Proof>{
    fn number<T:std::str::FromStr>(s:Option<&str>)->io::Result<T>{
        s.ok_or_else(||error("missing identity"))?.parse::<T>().map_err(|_|error("bad identity"))
    }
    let proof=Proof{dev:number(fields.next())?,inode:number(fields.next())?,birth:number(fields.next())?,birth_ns:number(fields.next())?};
    if proof.inode==0||proof.birth_ns>=1_000_000_000{return Err(error("bad identity"));}
    Ok(proof)
}
fn hex(bytes:&[u8])->String{
    use std::fmt::Write as _;
    let mut out=String::with_capacity(bytes.len()*2);
    for b in bytes{let _=write!(&mut out,"{b:02x}");}
    out
}
fn format_proof(p:Proof)->String{format!("{} {} {} {}",p.dev,p.inode,p.birth,p.birth_ns)}
fn parse(data:&[u8],root:&Path,root_proof:Proof)->io::Result<Vec<Favorite>> {
    let utf8=std::str::from_utf8(data).map_err(|_|error("invalid favorite data"))?;
    let mut lines=utf8.lines();
    if lines.next()!=Some(HEADER){return Err(error("bad favorite header"));}
    let mut f=lines.next().ok_or_else(||error("missing scope"))?.split_ascii_whitespace();
    let root_bytes=decode_hex(f.next().ok_or_else(||error("missing scope"))?)?;
    let observed=parse_proof(&mut f)?;
    if f.next().is_some()||root_bytes!=root.as_os_str().as_bytes()||observed!=root_proof{return Err(error("favorite scope changed"));}
    let mut entries=Vec::new();
    let mut seen=HashSet::new();
    for line in lines {
        if entries.len()>=MAX_RECORDS{return Err(error("too many favorites"));}
        let mut f=line.split_ascii_whitespace();
        let bytes=decode_hex(f.next().ok_or_else(||error("missing favorite path"))?)?;
        let parts:Vec<_>=bytes.split(|b|*b==b'/').map(|p|OsString::from_vec(p.to_vec())).collect();
        if raw_parts(&parts).map_err(|_|error("bad favorite path"))?!=bytes||!seen.insert(parts.clone()){
            return Err(error("invalid/duplicate favorite path"));
        }
        let proof=parse_proof(&mut f)?;
        let id: [u8;16] = decode_hex(f.next().ok_or_else(||error("missing favorite generation"))?)?
            .try_into().map_err(|_|error("bad favorite generation"))?;
        if f.next().is_some(){return Err(error("malformed favorite"));}
        entries.push(Favorite{parts,proof,id});
    }
    Ok(entries)
}
fn encode(root:&Path,root_proof:Proof,entries:&[Favorite])->io::Result<Vec<u8>>{
    use std::fmt::Write as _;
    let mut out=format!("{HEADER}\n{} {}\n",hex(root.as_os_str().as_bytes()),format_proof(root_proof));
    for entry in entries {
        let path=raw_parts(&entry.parts).map_err(|_|error("bad favorite path"))?;
        let _=writeln!(&mut out,"{} {} {}",hex(&path),format_proof(entry.proof),hex(&entry.id));
    }
    if out.len()>MAX_BYTES{return Err(error("favorite store too large"));}
    Ok(out.into_bytes())
}
fn read(dir:&File,root:&Path,root_proof:Proof)->io::Result<Vec<Favorite>>{
    let fd=match open_at(dir,DATA,libc::O_RDONLY|libc::O_NONBLOCK,0){
        Ok(fd)=>fd,
        Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(Vec::new()),
        Err(e)=>return Err(e),
    };
    own_file(&fd)?;
    if fd.metadata()?.len()>MAX_BYTES as u64{return Err(error("favorite store too large"));}
    let mut bytes=Vec::new();
    fd.take(MAX_BYTES as u64+1).read_to_end(&mut bytes)?;
    if bytes.len()>MAX_BYTES{return Err(error("favorite store too large"));}
    parse(&bytes,root,root_proof)
}
fn publish(dir:&File,root:&Path,root_proof:Proof,entries:&[Favorite])->io::Result<()>{
    let data=encode(root,root_proof,entries)?;
    let mut nonce=[0u8;16];
    if unsafe{libc::getrandom(nonce.as_mut_ptr().cast(),nonce.len(),0)}!=nonce.len() as isize {
        return Err(error("favorite nonce unavailable"));
    }
    let name=CString::new(format!(".favorites-{:032x}.tmp",u128::from_ne_bytes(nonce))).unwrap();
    let mut fd=open_at(dir,&name,libc::O_WRONLY|libc::O_CREAT|libc::O_EXCL,0o600)?;
    let result=(||{
        own_file(&fd)?;
        fd.write_all(&data)?;
        fd.sync_all()?;
        // Never overwrite malformed, linked or wrong-scope records.
        read(dir,root,root_proof)?;
        if unsafe{libc::renameat(dir.as_raw_fd(),name.as_ptr(),dir.as_raw_fd(),DATA.as_ptr())}!=0 {
            return Err(io::Error::last_os_error());
        }
        dir.sync_all()
    })();
    if result.is_err(){unsafe{libc::unlinkat(dir.as_raw_fd(),name.as_ptr(),0);}}
    result
}

fn move_at_gap(entries:&mut Vec<Favorite>,index:usize,gap:usize)->Result<(),Outcome>{
    if index>=entries.len()||gap>entries.len(){return Err(Outcome::Refused);}
    // Removing an item before the gap shifts that gap left by one.
    let destination=gap-usize::from(index<gap);
    if index!=destination{let entry=entries.remove(index);entries.insert(destination,entry);}
    Ok(())
}

impl Store {
    pub fn from_environment(root:&Path)->Self {
        let config=std::env::var_os("XDG_CONFIG_HOME").filter(|p|!p.is_empty()).map(PathBuf::from)
            .or_else(||std::env::var_os("HOME").map(|p|PathBuf::from(p).join(".config")));
        config.and_then(|p|Self::at(root,&p).ok()).unwrap_or(Self{root:root.into(),root_proof:None,dir:None,entries:Vec::new()})
    }
    pub fn at(root:&Path,config:&Path)->Result<Self,Outcome>{
        // A system root is never Favorites' scope.
        if root==Path::new("/")||root.as_os_str().as_bytes().len()>MAX_PATH{return Err(Outcome::Refused);}
        let root_fd=open_directory(root,&[])?;
        let root_proof=proof(&root_fd)?;
        let dir=private_config(config).map_err(|e|status(&e))?;
        let entries=read(&dir,root,root_proof).map_err(|e|status(&e))?;
        Ok(Self{root:root.into(),root_proof:Some(root_proof),dir:Some(dir),entries})
    }
    pub fn entries(&self)->&[Favorite]{&self.entries}
    pub fn enabled(&self)->bool{self.dir.is_some()}
    fn root_fd(&self)->Result<File,Outcome>{
        let expected=self.root_proof.ok_or(Outcome::Unsupported)?;
        let fd=open_directory(&self.root,&[])?;
        if proof(&fd)?!=expected{return Err(Outcome::DirectoryChanged);}
        Ok(fd)
    }
    fn scoped_directory(&self,parts:&[OsString])->Result<File,Outcome>{
        raw_parts(parts)?;
        let mut fd=self.root_fd()?;
        let m=mount(&fd)?;
        for part in parts {
            fd=open_child(&fd,&component(part)?,libc::O_PATH|libc::O_DIRECTORY).map_err(|e|status(&e))?;
            if mount(&fd)?!=m{return Err(Outcome::CrossDevice);}
        }
        Ok(fd)
    }
    pub fn refresh(&mut self)->Result<(),Outcome>{
        self.root_fd()?;
        let dir=self.dir.as_ref().ok_or(Outcome::Unsupported)?;
        let root_proof=self.root_proof.ok_or(Outcome::Unsupported)?;
        self.entries=read(dir,&self.root,root_proof).map_err(|e|status(&e))?;
        Ok(())
    }
    fn edit(&mut self,change:impl FnOnce(&mut Vec<Favorite>)->Result<(),Outcome>)->Result<(),Outcome>{
        self.root_fd()?;
        let dir=self.dir.as_ref().ok_or(Outcome::Unsupported)?;
        let root_proof=self.root_proof.ok_or(Outcome::Unsupported)?;
        let lock=open_at(dir,LOCK,libc::O_CREAT|libc::O_RDWR|libc::O_NONBLOCK,0o600).map_err(|e|status(&e))?;
        own_file(&lock).map_err(|e|status(&e))?;
        if unsafe{libc::flock(lock.as_raw_fd(),libc::LOCK_EX|libc::LOCK_NB)}!=0 {
            let e=io::Error::last_os_error();
            return Err(if e.raw_os_error()==Some(libc::EWOULDBLOCK){Outcome::Busy}else{status(&e)});
        }
        let _guard=ExclusiveLock(lock);
        let mut entries=read(dir,&self.root,root_proof).map_err(|e|status(&e))?;
        let old=entries.clone();
        change(&mut entries)?;
        if entries.len()>MAX_RECORDS{return Err(Outcome::Refused);}
        self.root_fd()?;
        if entries!=old {publish(dir,&self.root,root_proof,&entries).map_err(|e|status(&e))?;}
        self.entries=entries;
        Ok(())
    }
    fn folder_record(&self,directory:&Directory,source:&Source)->Result<Favorite,Outcome>{
        if directory.root!=self.root || directory.identity!=source.parent || !source.can_copy_folder(){return Err(Outcome::Refused);}
        let parent=directory.verified_fd()?;
        let fd=open_child(&parent,&component(source.key())?,libc::O_PATH|libc::O_DIRECTORY).map_err(|e|status(&e))?;
        if FileStamp::regular_or_folder(&fd.metadata().map_err(|e|status(&e))?)?!=source.stamp{return Err(Outcome::SourceChanged);}
        let mut parts=directory.parts.clone();
        parts.push(source.key().to_os_string());
        let scoped=self.scoped_directory(&parts)?;
        let identity=proof(&fd)?;
        if proof(&scoped)?!=identity || mount(&fd)?!=mount(&scoped)?{return Err(Outcome::DirectoryChanged);}
        let mut id=[0u8;16];
        if unsafe{libc::getrandom(id.as_mut_ptr().cast(),id.len(),0)}!=id.len() as isize{return Err(Outcome::Failed);}
        Ok(Favorite{parts,proof:identity,id})
    }
    /// Pin precisely the observed selected directory; metadata changes since
    /// listing are handled as a stale source, never by rebinding the bookmark.
    pub fn pin(&mut self,directory:&Directory,source:&Source)->Result<(),Outcome>{
        let record=self.folder_record(directory,source)?;
        self.edit(move |entries|{
            if let Some(existing)=entries.iter().find(|v|v.parts==record.parts) {
                if existing.proof==record.proof{return Ok(());}
                // A stale record must be removed explicitly before pinning
                // the different folder currently occupying its pathname.
                return Err(Outcome::SourceChanged);
            }
            if entries.len()>=MAX_RECORDS{return Err(Outcome::Refused);}
            entries.push(record);Ok(())
        })
    }
    /// A gap is a position in the *displayed pre-drop list*: 0 before
    /// the first bookmark, len after the last. No indexes are reinterpreted
    /// against a newer list under the lock. Dragging a folder that is already
    /// pinned moves the same record rather than creating a duplicate.
    pub fn pin_at_observed(&mut self,directory:&Directory,source:&Source,observed:&[Favorite],gap:usize)->Result<(),Outcome>{
        let record=self.folder_record(directory,source)?;
        self.edit(move |entries|{
            if entries.as_slice()!=observed{return Err(Outcome::SourceChanged);}
            if gap>entries.len(){return Err(Outcome::Refused);}
            if let Some(index)=entries.iter().position(|v|v.parts==record.parts){
                if entries[index].proof!=record.proof{return Err(Outcome::SourceChanged);}
                return move_at_gap(entries,index,gap);
            }
            if entries.len()>=MAX_RECORDS{return Err(Outcome::Refused);}
            entries.insert(gap,record);Ok(())
        })
    }
    /// Reorder the exact captured shortcut; its pathname is never opened,
    /// and a concurrently inserted, removed or reordered pin cancels the drag.
    /// Reordering changes only the private bookmark list, not source files.
    pub fn reorder_observed(&mut self,favorite:&Favorite,observed:&[Favorite],gap:usize)->Result<(),Outcome>{
        self.edit(|entries|{
            if entries.as_slice()!=observed{return Err(Outcome::SourceChanged);}
            let index=entries.iter().position(|v|v==favorite).ok_or(Outcome::SourceChanged)?;
            move_at_gap(entries,index,gap)
        })
    }
    /// Remove only the bookmark, not the directory. Allow removing stale
    /// entries while still verifying the private store's exact home scope.
    pub fn unpin(&mut self,parts:&[OsString])->Result<(),Outcome>{
        raw_parts(parts)?;
        // Match the captured identity too: another Files window must not
        // remove a new pin that replaced this name after it was displayed.
        let observed=self.entries.iter().find(|v|v.parts==parts).cloned().ok_or(Outcome::Unchanged)?;
        self.unpin_observed(&observed)
    }
    /// Use the exact record captured when a modal was opened, not its row index
    /// or path resolved against a newer list after a concurrent window update.
    pub fn unpin_observed(&mut self,observed:&Favorite)->Result<(),Outcome>{
        self.edit(|entries|{
            let n=entries.len();
            entries.retain(|v|v!=observed);
            if entries.len()==n{return Err(Outcome::SourceChanged);}
            Ok(())
        })
    }
    pub fn resolve_observed(&self,parts:&[OsString])->Result<Directory,Outcome>{
        let entry=self.entries.iter().find(|v|v.parts==parts).ok_or(Outcome::Refused)?;
        self.resolve_favorite_observed(entry)
    }
    pub fn resolve_favorite_observed(&self,entry:&Favorite)->Result<Directory,Outcome>{
        // An old modal must not open a pin erased/replaced while open.
        let dir=self.dir.as_ref().ok_or(Outcome::Unsupported)?;
        let root_proof=self.root_proof.ok_or(Outcome::Unsupported)?;
        let current=read(dir,&self.root,root_proof).map_err(|e|status(&e))?;
        if !current.iter().any(|v|v==entry){return Err(Outcome::SourceChanged);}
        let fd=self.scoped_directory(&entry.parts)?;
        if proof(&fd)?!=entry.proof{return Err(Outcome::DirectoryChanged);}
        Directory::observed(self.root.clone(),entry.parts.clone(),&fd.metadata().map_err(|e|status(&e))?)
    }
    pub fn resolve(&self,parts:&[OsString])->Result<Vec<OsString>,Outcome>{
        self.resolve_observed(parts)?;
        Ok(parts.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs,os::unix::fs::{PermissionsExt,symlink}};
    struct Setup { _temp:tempfile::TempDir, root:PathBuf, config:PathBuf }
    impl Setup {
        fn new()->Self{
            let temp=tempfile::tempdir().unwrap();
            let root=temp.path().join("home");let config=temp.path().join("config");
            fs::create_dir(&root).unwrap();fs::create_dir(&config).unwrap();
            fs::set_permissions(&root,fs::Permissions::from_mode(0o700)).unwrap();
            fs::set_permissions(&config,fs::Permissions::from_mode(0o700)).unwrap();
            Self{_temp:temp,root,config}
        }
        fn store(&self)->Store{Store::at(&self.root,&self.config).unwrap()}
        fn observe(&self,parts:&[OsString],name:&OsStr)->(Directory,Source){
            let dir=Directory::inspect(self.root.clone(),parts.to_vec()).unwrap();
            let p=parts.iter().fold(self.root.clone(),|p,x|p.join(x)).join(name);
            let source=Source::in_directory(&dir,name.to_os_string(),&fs::symlink_metadata(p).unwrap()).unwrap();
            (dir,source)
        }
        fn pin(&self,store:&mut Store,name:&OsStr){
            let (directory,source)=self.observe(&[],name);
            store.pin(&directory,&source).unwrap();
        }
    }
    #[test]
    fn favorite_persists_and_directory_content_changes_do_not_rebind(){
        let t=Setup::new();
        let raw=OsString::from_vec(b"folder\xff".to_vec());
        fs::create_dir(t.root.join(&raw)).unwrap();
        let mut s=t.store();
        t.pin(&mut s,&raw);
        t.pin(&mut s,&raw);
        assert_eq!(s.entries().len(),1);
        fs::write(t.root.join(&raw).join("child"),b"preserved").unwrap();
        let mut s=t.store();assert_eq!(s.entries()[0].name(),raw.as_os_str());
        assert_eq!(s.resolve(&[raw.clone()]).unwrap(),vec![raw.clone()]);
        s.unpin(&[raw.clone()]).unwrap();
        assert!(t.store().entries().is_empty());
        assert_eq!(fs::read(t.root.join(raw).join("child")).unwrap(),b"preserved");
        let p=t.config.join("veyra-files/favorites.v1");
        assert_eq!(fs::metadata(p).unwrap().mode()&0o7777,0o600);
    }
    #[test]
    fn removed_renamed_and_replaced_folders_never_rebind(){
        let t=Setup::new();fs::create_dir(t.root.join("a")).unwrap();
        let mut s=t.store();t.pin(&mut s,OsStr::new("a"));
        fs::rename(t.root.join("a"),t.root.join("old")).unwrap();
        assert!(s.resolve(&["a".into()]).is_err());
        fs::create_dir(t.root.join("a")).unwrap();
        assert_eq!(s.resolve(&["a".into()]),Err(Outcome::DirectoryChanged));
        assert_eq!(t.store().resolve(&["a".into()]),Err(Outcome::DirectoryChanged));
        let (dir,source)=t.observe(&[],OsStr::new("a"));
        assert_eq!(s.pin(&dir,&source),Err(Outcome::SourceChanged));
        s.unpin(&["a".into()]).unwrap();s.pin(&dir,&source).unwrap();
        assert!(s.resolve(&["a".into()]).is_ok());
    }
    #[test]
    fn stale_source_symlink_and_outside_directory_rejected(){
        let t=Setup::new();let mut s=t.store();
        fs::create_dir(t.root.join("a")).unwrap();
        let (dir,source)=t.observe(&[],OsStr::new("a"));
        fs::rename(t.root.join("a"),t.root.join("old")).unwrap();
        symlink(t.root.join("old"),t.root.join("a")).unwrap();
        assert!(s.pin(&dir,&source).is_err());
        let other=Setup::new();fs::create_dir(other.root.join("a")).unwrap();
        let (dir,source)=other.observe(&[],OsStr::new("a"));
        assert_eq!(s.pin(&dir,&source),Err(Outcome::Refused));
        assert!(s.entries().is_empty());
    }
    #[test]
    fn merge_concurrent_windows_and_prevent_stale_removal(){
        let t=Setup::new();
        fs::create_dir(t.root.join("a")).unwrap();fs::create_dir(t.root.join("b")).unwrap();
        let mut x=t.store();let mut y=t.store();
        t.pin(&mut x,OsStr::new("a"));t.pin(&mut y,OsStr::new("b"));
        assert_eq!(y.entries().len(),2);
        x.refresh().unwrap();assert_eq!(x.entries(),y.entries());
        y.unpin(&["a".into()]).unwrap();
        fs::rename(t.root.join("a"),t.root.join("old")).unwrap();fs::create_dir(t.root.join("a")).unwrap();
        t.pin(&mut y,OsStr::new("a"));
        assert_eq!(x.unpin(&["a".into()]),Err(Outcome::SourceChanged));
        assert_eq!(t.store().entries().len(),2);
    }
    #[test]
    fn modal_observation_cannot_remove_a_repin_of_same_folder(){
        let t=Setup::new();fs::create_dir(t.root.join("a")).unwrap();
        let mut x=t.store();let mut y=t.store();
        t.pin(&mut x,OsStr::new("a"));y.refresh().unwrap();
        let captured=x.entries()[0].clone();
        y.unpin(&["a".into()]).unwrap();t.pin(&mut y,OsStr::new("a"));
        x.refresh().unwrap();
        assert_eq!(x.unpin_observed(&captured),Err(Outcome::SourceChanged));
        assert_eq!(x.resolve_favorite_observed(&captured),Err(Outcome::SourceChanged));
        assert!(x.resolve(&["a".into()]).is_ok());
    }
    #[test]
    fn malformed_or_linked_store_not_overwritten(){
        let t=Setup::new();fs::create_dir(t.root.join("a")).unwrap();
        let mut s=t.store();t.pin(&mut s,OsStr::new("a"));
        let p=t.config.join("veyra-files/favorites.v1");fs::write(&p,b"invalid").unwrap();
        assert!(s.unpin(&["a".into()]).is_err());assert_eq!(fs::read(&p).unwrap(),b"invalid");
        fs::remove_file(&p).unwrap();
        let external=t.root.join("external");fs::write(&external,b"outside").unwrap();
        symlink(&external,&p).unwrap();
        assert!(s.unpin(&["a".into()]).is_err());assert_eq!(fs::read(&external).unwrap(),b"outside");
    }
    #[test]
    fn bookmark_scope_cannot_be_replaced(){
        let t=Setup::new();fs::create_dir(t.root.join("a")).unwrap();
        let mut s=t.store();t.pin(&mut s,OsStr::new("a"));
        fs::rename(&t.root,t.root.with_file_name("old-home")).unwrap();
        fs::create_dir(&t.root).unwrap();fs::create_dir(t.root.join("a")).unwrap();
        assert_eq!(s.resolve(&["a".into()]),Err(Outcome::DirectoryChanged));
        assert!(Store::at(&t.root,&t.config).is_err());
    }
    fn names(store:&Store)->Vec<String>{store.entries().iter().map(|v|v.name().to_string_lossy().into_owned()).collect()}
    #[test]
    fn observed_pin_and_reorder_persist_without_moving_folders(){
        let t=Setup::new();
        for n in ["a","b","c"]{
            fs::create_dir(t.root.join(n)).unwrap();fs::write(t.root.join(n).join("child"),n).unwrap();
        }
        let inode=fs::metadata(t.root.join("b")).unwrap().ino();
        let payload=fs::metadata(t.root.join("b/child")).unwrap().ino();
        let mut s=t.store();t.pin(&mut s,OsStr::new("a"));t.pin(&mut s,OsStr::new("c"));
        let (dir,source)=t.observe(&[],OsStr::new("b"));
        let snapshot=s.entries().to_vec();
        s.pin_at_observed(&dir,&source,&snapshot,1).unwrap();
        assert_eq!(names(&s),["a","b","c"]);
        let captured=s.entries()[1].clone();
        let snapshot=s.entries().to_vec();
        s.reorder_observed(&captured,&snapshot,3).unwrap();
        assert_eq!(names(&s),["a","c","b"]);
        let snapshot=s.entries().to_vec();
        s.reorder_observed(&captured,&snapshot,0).unwrap();
        assert_eq!(names(&s),["b","a","c"]);
        // Dragging an already pinned folder preserves its exact generation.
        let snapshot=s.entries().to_vec();
        s.pin_at_observed(&dir,&source,&snapshot,2).unwrap();
        assert_eq!(names(&s),["a","b","c"]);
        assert_eq!(s.entries()[1],captured);
        let snapshot=s.entries().to_vec();
        s.reorder_observed(&captured,&snapshot,2).unwrap(); // adjacent gap is no-op
        assert_eq!(names(&t.store()),["a","b","c"]);
        assert_eq!(t.store().entries(),s.entries());
        assert_eq!(fs::metadata(t.root.join("b")).unwrap().ino(),inode);
        assert_eq!(fs::metadata(t.root.join("b/child")).unwrap().ino(),payload);
        for n in ["a","b","c"]{assert_eq!(fs::read(t.root.join(n).join("child")).unwrap(),n.as_bytes());}
    }
    #[test]
    fn stale_order_and_repin_cannot_reinterpret_gap_or_change_records(){
        let t=Setup::new();
        for n in ["a","b","c"]{fs::create_dir(t.root.join(n)).unwrap();}
        let mut x=t.store();t.pin(&mut x,OsStr::new("a"));t.pin(&mut x,OsStr::new("b"));
        let snapshot=x.entries().to_vec();
        let mut y=t.store();t.pin(&mut y,OsStr::new("c"));
        let (dir,source)=t.observe(&[],OsStr::new("c"));
        assert_eq!(x.pin_at_observed(&dir,&source,&snapshot,0),Err(Outcome::SourceChanged));
        assert_eq!(x.reorder_observed(&snapshot[1],&snapshot,0),Err(Outcome::SourceChanged));
        y.unpin(&["a".into()]).unwrap();t.pin(&mut y,OsStr::new("a"));
        let current=y.entries().to_vec();
        assert_eq!(y.reorder_observed(&snapshot[0],&current,0),Err(Outcome::SourceChanged));
        assert_eq!(y.reorder_observed(&current[0],&current,4),Err(Outcome::Refused));
        assert_eq!(t.store().entries(),current);
    }
    #[test]
    fn observed_drag_rejects_replaced_source_and_busy_lock(){
        let t=Setup::new();for n in ["a","b"]{fs::create_dir(t.root.join(n)).unwrap();}
        let mut s=t.store();t.pin(&mut s,OsStr::new("a"));
        let snap=s.entries().to_vec();let (dir,source)=t.observe(&[],OsStr::new("b"));
        fs::rename(t.root.join("b"),t.root.join("original-b")).unwrap();fs::create_dir(t.root.join("b")).unwrap();
        assert!(s.pin_at_observed(&dir,&source,&snap,0).is_err());
        assert_eq!(names(&t.store()),["a"]);
        let (dir,source)=t.observe(&[],OsStr::new("b"));
        let lock=open_at(s.dir.as_ref().unwrap(),LOCK,libc::O_RDWR,0).unwrap();
        assert_eq!(unsafe{libc::flock(lock.as_raw_fd(),libc::LOCK_EX|libc::LOCK_NB)},0);
        assert_eq!(s.pin_at_observed(&dir,&source,&snap,0),Err(Outcome::Busy));
        assert_eq!(s.reorder_observed(&snap[0],&snap,1),Err(Outcome::Busy));
        drop(ExclusiveLock(lock));
        assert_eq!(t.store().entries(),snap);
    }
    #[test]
    fn capacity_and_lock_refuse_without_eviction(){
        let t=Setup::new();let mut s=t.store();
        for n in 0..MAX_RECORDS{
            let name=OsString::from(n.to_string());fs::create_dir(t.root.join(&name)).unwrap();t.pin(&mut s,&name);
        }
        fs::create_dir(t.root.join("extra")).unwrap();
        let (dir,source)=t.observe(&[],OsStr::new("extra"));
        assert_eq!(s.pin(&dir,&source),Err(Outcome::Refused));
        assert_eq!(t.store().entries().len(),MAX_RECORDS);
        let lock=open_at(s.dir.as_ref().unwrap(),LOCK,libc::O_RDWR,0).unwrap();
        assert_eq!(unsafe{libc::flock(lock.as_raw_fd(),libc::LOCK_EX|libc::LOCK_NB)},0);
        assert_eq!(s.unpin(&["0".into()]),Err(Outcome::Busy));
        let inherited=lock.try_clone().unwrap();
        // Simulate another process inheriting this open-file description.
        // Explicit unlock must succeed even while the duplicate stays alive.
        drop(ExclusiveLock(lock));
        let other=open_at(s.dir.as_ref().unwrap(),LOCK,libc::O_RDWR,0).unwrap();
        assert_eq!(unsafe{libc::flock(other.as_raw_fd(),libc::LOCK_EX|libc::LOCK_NB)},0);
        drop(ExclusiveLock(other));
        s.unpin(&["0".into()]).unwrap();
        drop(inherited);
    }
}
