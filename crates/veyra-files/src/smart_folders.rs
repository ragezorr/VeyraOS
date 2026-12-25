//! Named, saved queries. Only metadata is persisted; opening a record resolves
//! its exact observed home directory and starts the normal bounded search.
use super::{component, open_directory, status, Directory, Outcome};
use super::recursive_search::{self as search, Kind, Query, SearchScope};
use std::{collections::HashSet,ffi::{CStr,CString,OsString},fs::File,io::{self,Read,Write},
    os::{fd::{AsRawFd,FromRawFd},unix::{ffi::{OsStrExt,OsStringExt},fs::MetadataExt}},
    path::{Component,Path,PathBuf}};

const HEADER:&[u8]=b"VEYRA-SMART-1\0";
const DATA:&CStr=c"smart-folders.v1";
const LOCK:&CStr=c"smart-folders.lock";
const MAX_RECORDS:usize=16;
const MAX_NAME:usize=80;
const MAX_PARTS:usize=48;
const MAX_PATH:usize=4096;
const MAX_BYTES:usize=128*1024;
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
struct Proof{device:u64,inode:u64,birth:i64,ns:u32}
fn proof(file:&File)->Result<Proof,Outcome>{
    let meta=file.metadata().map_err(|e|status(&e))?;
    if !meta.is_dir(){return Err(Outcome::Refused);}
    let mut st:libc::statx=unsafe{std::mem::zeroed()};
    if unsafe{libc::statx(file.as_raw_fd(),c"".as_ptr(),libc::AT_EMPTY_PATH|libc::AT_SYMLINK_NOFOLLOW,
        libc::STATX_BTIME,&mut st)}!=0||st.stx_mask&libc::STATX_BTIME==0||st.stx_btime.tv_nsec>=1_000_000_000{
        return Err(Outcome::Unsupported);
    }
    Ok(Proof{device:meta.dev(),inode:meta.ino(),birth:st.stx_btime.tv_sec,ns:st.stx_btime.tv_nsec})
}
fn mount(fd:&File)->Result<u64,Outcome>{crate::storage::mount_id(fd,libc::STATX_MNT_ID_UNIQUE).map_err(|_|Outcome::Unsupported)}
fn private_path(root:&Path)->bool{
    root.is_absolute()&&root!=Path::new("/")&&root.as_os_str().as_bytes().len()<=MAX_PATH
        && !["/proc","/sys","/dev","/run","/boot","/efi"].iter().any(|p|root.starts_with(p))
}
fn validate_name(name:&str)->Result<(),Outcome>{
    if name.is_empty()||name.len()>MAX_NAME||name.trim()!=name||name.chars().any(|c|c.is_control()){
        return Err(Outcome::InvalidName);}
    Ok(())
}
fn validate_parts(parts:&[OsString])->Result<(),Outcome>{
    if parts.len()>MAX_PARTS||parts.iter().map(|p|p.as_bytes().len()+1).sum::<usize>()>MAX_PATH{return Err(Outcome::Refused);}
    for part in parts{component(part)?;}
    Ok(())
}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct Saved{
    id:[u8;16],
    generation:[u8;16],
    name:String,
    parts:Vec<OsString>,
    scope:Proof,
    query:Query
}
impl Saved{
    pub fn id(&self)->[u8;16]{self.id}
    pub fn name(&self)->&str{&self.name}
    pub fn parts(&self)->&[OsString]{&self.parts}
    pub fn query(&self)->&Query{&self.query}
}
pub struct Store{
    root:PathBuf,
    root_proof:Proof,
    config:PathBuf,
    dir:File,
    dir_proof:Proof,
    entries:Vec<Saved>,
}
fn err(message:&'static str)->io::Error{io::Error::other(message)}
fn open_at(parent:&File,name:&CStr,flags:i32,mode:u32)->io::Result<File>{
    let fd=unsafe{libc::openat(parent.as_raw_fd(),name.as_ptr(),flags|libc::O_NOFOLLOW|libc::O_CLOEXEC,mode)};
    if fd<0{return Err(io::Error::last_os_error());}
    Ok(unsafe{File::from_raw_fd(fd)})
}
fn own_dir(fd:&File,private:bool)->io::Result<()>{
    let m=fd.metadata()?;
    if !m.is_dir()||m.uid()!=unsafe{libc::geteuid()}
        ||if private{m.mode()&0o7777!=0o700}else{m.mode()&0o022!=0}{
        return Err(err("untrusted smart folder config"));
    }
    Ok(())
}
fn own_file(fd:&File)->io::Result<()>{
    let m=fd.metadata()?;
    if !m.is_file()||m.uid()!=unsafe{libc::geteuid()}||m.mode()&0o7777!=0o600||m.nlink()!=1{
        return Err(err("untrusted smart folder records"));
    }
    Ok(())
}
fn config_child(parent:&File,name:&CStr,create:bool)->io::Result<File>{
    let flags=libc::O_RDONLY|libc::O_DIRECTORY|libc::O_NONBLOCK;
    match open_at(parent,name,flags,0){
        Err(e) if create&&e.kind()==io::ErrorKind::NotFound=>{
            own_dir(parent,false)?;
            if unsafe{libc::mkdirat(parent.as_raw_fd(),name.as_ptr(),0o700)}!=0{
                let e=io::Error::last_os_error();if e.kind()!=io::ErrorKind::AlreadyExists{return Err(e);}
            }
            open_at(parent,name,flags,0)
        }
        r=>r
    }
}
fn config_dir(path:&Path,create:bool)->io::Result<File>{
    if !path.is_absolute(){return Err(err("relative config path"));}
    let mut dir=File::open("/")?;
    for part in path.components().skip(1){
        let Component::Normal(name)=part else{return Err(err("bad config path"));};
        let name=CString::new(name.as_bytes()).map_err(|_|err("bad config name"))?;
        dir=config_child(&dir,&name,create)?;
    }
    own_dir(&dir,false)?;
    let dir=config_child(&dir,c"veyra-files",create)?;
    own_dir(&dir,true)?;Ok(dir)
}
fn random()->Result<[u8;16],Outcome>{
    let mut id=[0;16];if unsafe{libc::getrandom(id.as_mut_ptr().cast(),id.len(),0)}!=id.len() as isize||id==[0;16]{
        return Err(Outcome::Failed);
    }Ok(id)
}
fn kind_byte(kind:Kind)->u8{match kind{Kind::Any=>0,Kind::File=>1,Kind::Folder=>2,Kind::Image=>3,Kind::Document=>4,Kind::Audio=>5,Kind::Video=>6,Kind::Archive=>7,Kind::Code=>8,Kind::Executable=>9}}
fn byte_kind(value:u8)->io::Result<Kind>{Ok(match value{0=>Kind::Any,1=>Kind::File,2=>Kind::Folder,3=>Kind::Image,4=>Kind::Document,5=>Kind::Audio,6=>Kind::Video,7=>Kind::Archive,8=>Kind::Code,9=>Kind::Executable,_=>return Err(err("bad kind"))})}
fn put_blob(out:&mut Vec<u8>,bytes:&[u8]){out.extend((bytes.len() as u32).to_le_bytes());out.extend(bytes);}
fn put_proof(out:&mut Vec<u8>,p:Proof){out.extend(p.device.to_le_bytes());out.extend(p.inode.to_le_bytes());out.extend(p.birth.to_le_bytes());out.extend(p.ns.to_le_bytes());}
fn put_option(out:&mut Vec<u8>,value:Option<[u8;8]>){out.push(u8::from(value.is_some()));if let Some(v)=value{out.extend(v);}}
fn encode(root:&Path,root_proof:Proof,entries:&[Saved])->io::Result<Vec<u8>>{
    if entries.len()>MAX_RECORDS{return Err(err("too many smart folders"));}
    let mut out=HEADER.to_vec();
    put_blob(&mut out,root.as_os_str().as_bytes());put_proof(&mut out,root_proof);
    out.push(entries.len() as u8);
    for entry in entries{
        validate_name(&entry.name).map_err(|_|err("bad name"))?;
        validate_parts(&entry.parts).map_err(|_|err("bad path"))?;
        entry.query.validate().map_err(|_|err("bad query"))?;
        out.extend(entry.id);out.extend(entry.generation);put_blob(&mut out,entry.name.as_bytes());
        out.push(entry.parts.len() as u8);for p in &entry.parts{put_blob(&mut out,p.as_bytes());}
        put_proof(&mut out,entry.scope);put_blob(&mut out,entry.query.name.as_bytes());
        out.push(kind_byte(entry.query.kind));
        put_option(&mut out,entry.query.min_size.map(u64::to_le_bytes));put_option(&mut out,entry.query.max_size.map(u64::to_le_bytes));
        put_option(&mut out,entry.query.modified_after.map(i64::to_le_bytes));put_option(&mut out,entry.query.modified_before.map(i64::to_le_bytes));
        out.push(entry.query.include_hidden.into());
    }
    if out.len()>MAX_BYTES{return Err(err("smart store too big"));}Ok(out)
}
struct Reader<'a>{data:&'a [u8],at:usize}
impl<'a> Reader<'a>{
    fn take(&mut self,n:usize)->io::Result<&'a [u8]>{
        let end=self.at.checked_add(n).ok_or_else(||err("overflow"))?;
        let result=self.data.get(self.at..end).ok_or_else(||err("truncated data"))?;
        self.at=end;Ok(result)
    }
    fn fixed<const N:usize>(&mut self)->io::Result<[u8;N]>{Ok(self.take(N)?.try_into().unwrap())}
    fn byte(&mut self)->io::Result<u8>{Ok(self.fixed::<1>()?[0])}
    fn boolean(&mut self)->io::Result<bool>{match self.byte()?{0=>Ok(false),1=>Ok(true),_=>Err(err("bad boolean"))}}
    fn blob(&mut self,max:usize)->io::Result<&'a [u8]>{let n=u32::from_le_bytes(self.fixed()?) as usize;if n>max{return Err(err("oversize record"));}self.take(n)}
    fn string(&mut self,max:usize)->io::Result<String>{String::from_utf8(self.blob(max)?.to_vec()).map_err(|_|err("bad UTF-8"))}
    fn proof(&mut self)->io::Result<Proof>{
        let v=Proof{device:u64::from_le_bytes(self.fixed()?),inode:u64::from_le_bytes(self.fixed()?),birth:i64::from_le_bytes(self.fixed()?),ns:u32::from_le_bytes(self.fixed()?)};
        if v.ns>=1_000_000_000||v.inode==0{return Err(err("bad proof"));}Ok(v)
    }
    fn option(&mut self)->io::Result<Option<[u8;8]>>{if self.boolean()?{Ok(Some(self.fixed()?))}else{Ok(None)}}
}
fn parse(data:&[u8],root:&Path,root_proof:Proof)->io::Result<Vec<Saved>>{
    let mut r=Reader{data,at:0};
    if r.take(HEADER.len())?!=HEADER||r.blob(MAX_PATH)?!=root.as_os_str().as_bytes()||r.proof()?!=root_proof{ return Err(err("wrong smart folder scope")); }
    let n=r.byte()? as usize;if n>MAX_RECORDS{return Err(err("too many saved searches"));}
    let mut entries=Vec::with_capacity(n);let mut names=HashSet::new();let mut ids=HashSet::new();
    for _ in 0..n{
        let id=r.fixed()?;let generation=r.fixed()?;let name=r.string(MAX_NAME)?;
        if id==[0;16]||generation==[0;16]||!names.insert(name.to_lowercase())||!ids.insert(id){return Err(err("duplicate records"));}
        validate_name(&name).map_err(|_|err("bad name"))?;
        let count=r.byte()? as usize;if count>MAX_PARTS{return Err(err("deep path"));}
        let mut parts=Vec::with_capacity(count);for _ in 0..count{parts.push(OsString::from_vec(r.blob(255)?.to_vec()));}
        validate_parts(&parts).map_err(|_|err("bad path"))?;
        let scope=r.proof()?;
        let query=Query{name:r.string(512)?,kind:byte_kind(r.byte()?)?,
            min_size:r.option()?.map(u64::from_le_bytes),max_size:r.option()?.map(u64::from_le_bytes),
            modified_after:r.option()?.map(i64::from_le_bytes),modified_before:r.option()?.map(i64::from_le_bytes),
            include_hidden:r.boolean()?};
        query.validate().map_err(|_|err("bad query"))?;
        entries.push(Saved{id,generation,name,parts,scope,query});
    }
    if r.at!=data.len(){return Err(err("trailing records"));}Ok(entries)
}
fn read(dir:&File,root:&Path,root_proof:Proof)->io::Result<Vec<Saved>>{
    let fd=match open_at(dir,DATA,libc::O_RDONLY|libc::O_NONBLOCK,0){Ok(f)=>f,Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(Vec::new()),Err(e)=>return Err(e)};
    own_file(&fd)?;let mut data=Vec::new();fd.take(MAX_BYTES as u64+1).read_to_end(&mut data)?;
    if data.len()>MAX_BYTES{return Err(err("overlarge smart folder store"));}parse(&data,root,root_proof)
}
struct Lock(File);
impl Drop for Lock{fn drop(&mut self){unsafe{libc::flock(self.0.as_raw_fd(),libc::LOCK_UN);}}}
impl Store{
    pub fn from_environment(root:&Path)->Option<Self>{
        let config=std::env::var_os("XDG_CONFIG_HOME").filter(|v|!v.is_empty()).map(PathBuf::from)
            .or_else(||std::env::var_os("HOME").map(|h|PathBuf::from(h).join(".config")))?;
        Self::at(root,&config).ok()
    }
    pub fn at(root:&Path,config:&Path)->Result<Self,Outcome>{
        if !private_path(root){return Err(Outcome::Refused);}
        let root_proof=proof(&open_directory(root,&[])?)?;
        let dir=config_dir(config,true).map_err(|e|status(&e))?;
        let dir_proof=proof(&dir)?;
        let entries=read(&dir,root,root_proof).map_err(|e|status(&e))?;
        Ok(Self{root:root.into(),root_proof,config:config.into(),dir,dir_proof,entries})
    }
    pub fn entries(&self)->&[Saved]{&self.entries}
    fn verify_config(&self)->Result<(),Outcome>{
        own_dir(&self.dir,true).map_err(|e|status(&e))?;
        let visible=config_dir(&self.config,false).map_err(|e|status(&e))?;
        if proof(&visible)?!=self.dir_proof||mount(&visible)?!=mount(&self.dir)?{return Err(Outcome::DirectoryChanged);}Ok(())
    }
    fn root_fd(&self)->Result<File,Outcome>{
        let fd=open_directory(&self.root,&[])?;
        if proof(&fd)?!=self.root_proof{return Err(Outcome::DirectoryChanged);}Ok(fd)
    }
    fn scope_fd(&self,parts:&[OsString])->Result<File,Outcome>{
        validate_parts(parts)?;let mut fd=self.root_fd()?;let expected_mount=mount(&fd)?;
        for part in parts{
            // NO_XDEV checks same-device bind mounts too; no symlinks.
            let name=component(part)?;let mut how:libc::open_how=unsafe{std::mem::zeroed()};
            how.flags=(libc::O_PATH|libc::O_DIRECTORY|libc::O_CLOEXEC|libc::O_NOFOLLOW) as u64;
            how.resolve=libc::RESOLVE_BENEATH|libc::RESOLVE_NO_XDEV|libc::RESOLVE_NO_SYMLINKS|libc::RESOLVE_NO_MAGICLINKS;
            let child=unsafe{libc::syscall(libc::SYS_openat2,fd.as_raw_fd(),name.as_ptr(),&how,std::mem::size_of::<libc::open_how>())};
            if child<0{return Err(status(&io::Error::last_os_error()));}
            fd=unsafe{File::from_raw_fd(child as i32)};
            if mount(&fd)?!=expected_mount{return Err(Outcome::CrossDevice);}
        }Ok(fd)
    }
    pub fn refresh(&mut self)->Result<(),Outcome>{
        self.root_fd()?;self.verify_config()?;
        self.entries=read(&self.dir,&self.root,self.root_proof).map_err(|e|status(&e))?;
        Ok(())
    }
    fn edit(&mut self,change:impl FnOnce(&mut Vec<Saved>)->Result<(),Outcome>)->Result<(),Outcome>{
        self.root_fd()?;self.verify_config()?;
        let lock=open_at(&self.dir,LOCK,libc::O_CREAT|libc::O_RDWR|libc::O_NONBLOCK,0o600).map_err(|e|status(&e))?;
        own_file(&lock).map_err(|e|status(&e))?;
        if unsafe{libc::flock(lock.as_raw_fd(),libc::LOCK_EX|libc::LOCK_NB)}!=0{
            let e=io::Error::last_os_error();return Err(if e.raw_os_error()==Some(libc::EWOULDBLOCK){Outcome::Busy}else{status(&e)});
        }
        let _guard=Lock(lock);
        let old=read(&self.dir,&self.root,self.root_proof).map_err(|e|status(&e))?;
        let mut entries=old.clone();change(&mut entries)?;
        if entries.len()>MAX_RECORDS{return Err(Outcome::Refused);}
        self.root_fd()?;self.verify_config()?;
        let data=encode(&self.root,self.root_proof,&entries).map_err(|e|status(&e))?;
        let temp=CString::new(format!(".smart-{:032x}.tmp",u128::from_ne_bytes(random()?))).unwrap();
        let mut f=open_at(&self.dir,&temp,libc::O_CREAT|libc::O_EXCL|libc::O_WRONLY,0o600).map_err(|e|status(&e))?;
        let result=(||{
            own_file(&f).map_err(|e|status(&e))?;
            f.write_all(&data).and_then(|_|f.sync_all()).map_err(|e|status(&e))?;
            self.verify_config()?;self.root_fd()?;
            if read(&self.dir,&self.root,self.root_proof).map_err(|e|status(&e))?!=old{return Err(Outcome::SourceChanged);}
            if unsafe{libc::renameat(self.dir.as_raw_fd(),temp.as_ptr(),self.dir.as_raw_fd(),DATA.as_ptr())}!=0{return Err(status(&io::Error::last_os_error()));}
            self.dir.sync_all().map_err(|_|Outcome::NeedsVerification)?;
            self.verify_config().map_err(|_|Outcome::NeedsVerification)
        })();
        if result.is_err(){unsafe{libc::unlinkat(self.dir.as_raw_fd(),temp.as_ptr(),0);}}
        result?;self.entries=entries;Ok(())
    }
    /// Save a validated search only for the currently observed home directory.
    pub fn save(&mut self,name:&str,scope:&SearchScope,query:Query,replace:Option<&Saved>)->Result<Saved,Outcome>{
        validate_name(name)?;query.validate()?;
        if scope.is_volume()||scope.directory().root!=self.root{return Err(Outcome::Refused);}
        let d=scope.directory();
        let verified=d.verified_fd()?;let scoped=self.scope_fd(&d.parts)?;
        let observed=proof(&verified)?;
        if proof(&scoped)?!=observed||mount(&verified)?!=mount(&scoped)?{return Err(Outcome::DirectoryChanged);}
        // Editing a stale or different scope is never an implicit rebind.
        if let Some(previous)=replace{
            self.resolve(previous)?;
            if previous.parts!=d.parts||previous.scope!=observed{return Err(Outcome::DirectoryChanged);}
        }
        let id=if let Some(previous)=replace{previous.id}else{random()?};
        let new=Saved{id,generation:random()?,name:name.into(),parts:d.parts.clone(),scope:observed,query};
        let copy=new.clone();
        self.edit(|entries|{
            if entries.iter().any(|e|e.id!=id&&e.name.to_lowercase()==name.to_lowercase()){return Err(Outcome::AlreadyExists);}
            if let Some(previous)=replace{
                let slot=entries.iter_mut().find(|e|*e==previous).ok_or(Outcome::SourceChanged)?;
                *slot=copy;Ok(())
            }else{entries.push(copy);Ok(())}
        })?;
        Ok(new)
    }
    pub fn remove(&mut self,saved:&Saved)->Result<(),Outcome>{
        self.edit(|entries|{
            let n=entries.len();entries.retain(|e|e!=saved);
            if n==entries.len(){return Err(Outcome::SourceChanged);}Ok(())
        })
    }
    /// No pathname becomes authority: record generation and birth identity
    /// must match before creating a new exact runtime SearchScope.
    pub fn resolve(&self,saved:&Saved)->Result<SearchScope,Outcome>{
        self.verify_config()?;
        if !read(&self.dir,&self.root,self.root_proof).map_err(|e|status(&e))?.contains(saved){return Err(Outcome::SourceChanged);}
        let fd=self.scope_fd(&saved.parts)?;
        if proof(&fd)?!=saved.scope{return Err(Outcome::DirectoryChanged);}
        let observed=Directory::observed(self.root.clone(),saved.parts.clone(),&fd.metadata().map_err(|e|status(&e))?)?;
        SearchScope::observe(observed,None)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn fixture()->(tempfile::TempDir,PathBuf,PathBuf,SearchScope){
        let temp=tempfile::tempdir().unwrap();let root=temp.path().join("home");let config=temp.path().join("config");
        std::fs::create_dir(&root).unwrap();std::fs::create_dir(&config).unwrap();
        std::fs::create_dir(root.join("scope")).unwrap();
        let d=Directory::inspect(root.clone(),vec!["scope".into()]).unwrap();
        let scope=SearchScope::observe(d,None).unwrap();(temp,root,config,scope)
    }
    #[test] fn roundtrip_restart_exact_query_and_no_data_touch(){
        let (_tmp,root,config,scope)=fixture();std::fs::write(root.join("scope/a.txt"),b"payload").unwrap();
        let before=std::fs::metadata(root.join("scope/a.txt")).unwrap();
        let mut store=Store::at(&root,&config).unwrap();
        let mut q=Query::named("a");q.kind=Kind::Document;q.min_size=Some(1);q.max_size=Some(4096);q.modified_after=Some(123);q.modified_before=Some(456);q.include_hidden=true;
        let saved=store.save("Документы",&scope,q.clone(),None).unwrap();
        drop(store);
        let mut reopened=Store::at(&root,&config).unwrap();assert_eq!(reopened.entries(),&[saved.clone()]);
        assert_eq!(reopened.resolve(&saved).unwrap(),scope);assert_eq!(saved.query(),&q);
        assert_eq!(std::fs::metadata(config.join("veyra-files/smart-folders.v1")).unwrap().mode()&0o7777,0o600);
        reopened.remove(&saved).unwrap();
        assert_eq!(std::fs::read(root.join("scope/a.txt")).unwrap(),b"payload");
        assert_eq!(std::fs::metadata(root.join("scope/a.txt")).unwrap().ino(),before.ino());
    }
    #[test] fn stale_scope_and_generation_never_rebind(){
        let (_tmp,root,config,scope)=fixture();let mut store=Store::at(&root,&config).unwrap();
        let old=store.save("Saved",&scope,Query::named("old"),None).unwrap();
        let mut other=Store::at(&root,&config).unwrap();let edited=other.save("Edited",&scope,Query::named("new"),Some(&old)).unwrap();
        assert_eq!(old.id(),edited.id());assert_ne!(old,edited);
        assert!(store.resolve(&old).is_err());assert!(store.remove(&old).is_err());
        store.refresh().unwrap();assert_eq!(store.entries(),&[edited.clone()]);
        std::fs::rename(root.join("scope"),root.join("moved")).unwrap();std::fs::create_dir(root.join("scope")).unwrap();
        assert!(store.resolve(&edited).is_err());assert!(store.save("Edited",&scope,Query::named("x"),Some(&edited)).is_err());
        store.remove(&edited).unwrap();assert!(root.join("scope").is_dir());assert!(root.join("moved").is_dir());
    }
    #[test] fn no_empty_duplicate_or_tampered_records(){
        let (_tmp,root,config,scope)=fixture();let mut s=Store::at(&root,&config).unwrap();
        assert!(s.save(" ",&scope,Query::named("x"),None).is_err());assert!(s.save("A",&scope,Query::default(),None).is_err());
        let saved=s.save("A",&scope,Query::named("x"),None).unwrap();
        assert!(s.save("a",&scope,Query::named("y"),None).is_err());
        let data=config.join("veyra-files/smart-folders.v1");std::fs::write(&data,b"bad").unwrap();
        assert!(s.resolve(&saved).is_err());assert!(s.remove(&saved).is_err());assert_eq!(std::fs::read(data).unwrap(),b"bad");
    }
}
