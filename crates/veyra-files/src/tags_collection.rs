//! Bounded, asynchronous, metadata-only collection of actual tagged items.
//! Stored export handles never become paths; traverse the authorized root and
//! compare exact freshly observed identities to tag records. No mount crossing.
use super::*;
use std::{
    ffi::{OsStr, OsString},
    os::unix::net::UnixStream,
    sync::{Arc, Condvar, Mutex, MutexGuard, atomic::{AtomicBool, AtomicU64, Ordering}},
    thread,
    time::{Duration, Instant},
};

const MAX_VISITED: usize = 50_000;
const MAX_HITS: usize = 2_048;
const MAX_DEPTH: usize = 32;
const TIME_BUDGET: Duration = Duration::from_secs(4);

fn reserved(name:&OsStr)->bool{
    let n=name.as_bytes();
    n.starts_with(b".veyra-")||n.starts_with(b".Trash")||n==b".storage-fixtures"
}

/// Every relative walk step explicitly prohibits mount transitions, magic links
/// and symlinks; check unique mount ID as defense in depth.
fn confined(parent:&File,name:&OsStr,directory:bool)->io::Result<File>{
    let name=component(name).map_err(|_|io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut how:libc::open_how=unsafe{std::mem::zeroed()};
    how.flags=(libc::O_PATH|libc::O_CLOEXEC|libc::O_NOFOLLOW|if directory{libc::O_DIRECTORY}else{0})as u64;
    how.resolve=libc::RESOLVE_BENEATH|libc::RESOLVE_NO_MAGICLINKS|libc::RESOLVE_NO_SYMLINKS|libc::RESOLVE_NO_XDEV;
    let fd=unsafe{libc::syscall(libc::SYS_openat2,parent.as_raw_fd(),name.as_ptr(),&how,std::mem::size_of::<libc::open_how>())};
    if fd<0{return Err(io::Error::last_os_error());}
    Ok(unsafe{File::from_raw_fd(fd as i32)})
}
fn same_root(path:&Path,scope:&[u8],mount_id:u64)->Result<(),Outcome>{
    let pin=open_directory(path,&[])?;
    if mount(&pin)?!=mount_id||identity(&pin)?!=scope{return Err(Outcome::DirectoryChanged);}
    Ok(())
}
fn pin_relative(root:&File,parts:&[OsString],mount_id:u64)->Result<File,Outcome>{
    if parts.len()>MAX_DEPTH{return Err(Outcome::Refused);}
    let mut pin=root.try_clone().map_err(map_error)?;
    for name in parts {
        if reserved(name){return Err(Outcome::Refused);}
        pin=confined(&pin,name,true).map_err(map_error)?;
        if mount(&pin)?!=mount_id{return Err(Outcome::DirectoryChanged);}
    }
    Ok(pin)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TaggedHit {
    pub parent: Directory,
    pub source: Source,
    key: Key,
}
impl TaggedHit {
    pub fn parent_parts(&self)->&[OsString]{&self.parent.parts}
    /// Reopen the raw observed parent + source, compare exact original key
    /// and current color. Never open a substitute after a name is reused.
    pub fn revalidate(&self,tags:&Tags,color:TagColor)->Result<(Directory,Source),Outcome>{
        let root=tags.root.as_ref().ok_or(Outcome::Unsupported)?;
        let config_path=tags.config_path.as_ref().ok_or(Outcome::Unsupported)?;
        let dir=tags.config.as_ref().ok_or(Outcome::Unsupported)?;
        current_config(config_path,dir)?;
        let values=read_values(dir).map_err(map_error)?;
        if values.get(&self.key).is_none_or(|mask|mask&color.bit()==0){return Err(Outcome::SourceChanged);}
        if self.parent.parts.iter().any(|part|reserved(part))||reserved(self.source.key()){return Err(Outcome::Refused);}
        let resolved=parent(root,&self.parent)?;
        let (key,_pin)=object(&resolved,&self.parent,&self.source)?;
        if key!=self.key{return Err(Outcome::SourceChanged);}
        current_config(config_path,dir)?;
        Ok((self.parent.clone(),self.source.clone()))
    }
}
#[derive(Clone,Debug)]
pub struct CollectionReply{
    pub generation:u64,
    pub color:TagColor,
    pub hits:Vec<TaggedHit>,
    pub partial:bool,
    pub outcome:Option<Outcome>,
    pub visited:usize,
}

struct Job {
    generation:u64,
    root:PathBuf,
    config_path:PathBuf,
    config:File,
    color:TagColor,
}
#[derive(Clone,Copy)]
struct Limits{visited:usize,hits:usize,depth:usize,budget:Duration}
impl Default for Limits {
    fn default()->Self{Self{visited:MAX_VISITED,hits:MAX_HITS,depth:MAX_DEPTH,budget:TIME_BUDGET}}
}
struct Walk<'a,F:Fn()->bool>{
    root:&'a File,
    root_path:&'a Path,
    scope:&'a [u8],
    mount:u64,
    device:u64,
    keys:BTreeSet<Key>,
    candidates:BTreeSet<u64>,
    limits:Limits,
    start:Instant,
    live:&'a F,
    visited:usize,
    len:usize,
    hits:Vec<TaggedHit>,
    partial:bool,
}
impl<F:Fn()->bool> Walk<'_,F>{
    fn stop(&mut self)->bool{
        if !(self.live)(){return true;}
        if self.visited>=self.limits.visited||self.hits.len()>=self.limits.hits||self.start.elapsed()>=self.limits.budget{
            self.partial=true;return true;
        }
        false
    }
    fn walk(&mut self,pin:&File,parts:&mut Vec<OsString>)->Result<(),Outcome>{
        if self.hits.len()==self.len||self.stop(){return Ok(());}
        let before=pin.metadata().map_err(map_error)?;
        let dir=Directory::observed(self.root_path.to_owned(),parts.clone(),&before)?;
        let before_stamp=FileStamp::regular_or_folder(&before)?;
        let start=self.hits.len();
        let read=match std::fs::read_dir(format!("/proc/self/fd/{}",pin.as_raw_fd())){
            Ok(r)=>r,Err(_)=>{self.partial=true;return Ok(());}
        };
        for entry in read{
            if self.hits.len()==self.len||self.stop(){break;}
            self.visited+=1;
            let Ok(entry)=entry else{self.partial=true;continue;};
            let name=entry.file_name();
            if reserved(&name){continue;}
            let child=match confined(pin,&name,false){
                Ok(v)=>v,
                Err(e)=>{
                    match e.raw_os_error(){
                        Some(libc::EXDEV|libc::ELOOP)=>(),
                        Some(libc::ENOSYS|libc::EINVAL|libc::EOPNOTSUPP)=>return Err(Outcome::Unsupported),
                        _=>self.partial=true,
                    }
                    continue;
                }
            };
            let Ok(meta)=child.metadata()else{self.partial=true;continue;};
            if (!meta.is_file()&&!meta.is_dir())||meta.dev()!=self.device||mount(&child)?!=self.mount{continue;}
            // Only candidate inodes require exact export-handle generation AND
            // birth-time check. Metadata-only traversal for untagged objects.
            if self.candidates.contains(&meta.ino())&&meta.uid()==unsafe{libc::geteuid()}&&(!meta.is_file()||meta.nlink()==1){
                match identity(&child){
                    Ok(file)=>{
                        let key=Key{inode:meta.ino(),scope:self.scope.to_vec(),file};
                        if self.keys.contains(&key)&&!self.hits.iter().any(|h|h.key==key){
                            let source=Source::in_directory(&dir,name.clone(),&meta)?;
                            self.hits.push(TaggedHit{parent:dir.clone(),source,key});
                        }
                    }
                    Err(_)=>self.partial=true,
                }
            }
            if meta.is_dir(){
                if parts.len()>=self.limits.depth {self.partial=true;continue;}
                parts.push(name);
                let visible=pin_relative(self.root,parts,self.mount).and_then(|p|p.metadata().map_err(map_error))
                    .is_ok_and(|m|super::super::Identity::of(&m)==super::super::Identity::of(&meta));
                if visible{self.walk(&child,parts)?;}else{self.partial=true;}
                parts.pop();
            }
        }
        // Never publish results under an invisible or substituted parent.
        let after=pin_relative(self.root,parts,self.mount).and_then(|p|p.metadata().map_err(map_error))
            .and_then(|m|FileStamp::regular_or_folder(&m)).ok();
        if after.is_none_or(|stamp|stamp.identity!=before_stamp.identity){
            self.hits.truncate(start);self.partial=true;
        }else if after!=Some(before_stamp){self.partial=true;}
        Ok(())
    }
}
fn run<F:Fn()->bool>(job:Job,limits:Limits,live:&F)->Option<CollectionReply>{
    if !live(){return None;}
    let mut reply=CollectionReply{generation:job.generation,color:job.color,hits:vec![],partial:false,outcome:None,visited:0};
    let result=(||{
        // Protected system trees are not searchable by this feature even if
        // a caller somehow supplies a manually constructed Tags root.
        if job.root==Path::new("/")||["/proc","/sys","/dev","/run","/boot","/efi"].iter().any(|p|job.root.starts_with(p)){return Err(Outcome::Refused);}
        current_config(&job.config_path,&job.config)?;
        let values=read_values(&job.config).map_err(map_error)?;
        let pin=open_directory(&job.root,&[])?;
        let meta=pin.metadata().map_err(map_error)?;
        if !meta.is_dir()||meta.uid()!=unsafe{libc::geteuid()}{return Err(Outcome::Refused);}
        let scope=identity(&pin)?;
        let mount_id=mount(&pin)?;
        let keys:BTreeSet<_>=values.into_iter().filter(|(k,mask)|k.scope==scope&&mask&job.color.bit()!=0).map(|(k,_)|k).collect();
        if keys.is_empty(){return Ok(());}
        let candidates=keys.iter().map(|k|k.inode).collect();
        let len=keys.len();
        let mut walk=Walk{root:&pin,root_path:&job.root,scope:&scope,mount:mount_id,device:meta.dev(),keys,candidates,limits,start:Instant::now(),
            live,visited:0,len,hits:vec![],partial:false};
        walk.walk(&pin,&mut vec![])?;
        if !live(){return Ok(());}
        same_root(&job.root,&scope,mount_id)?;
        current_config(&job.config_path,&job.config)?;
        // If another window altered tag records during scanning, remove
        // no-longer-tagged hits and flag incomplete rather than pretending
        // a stale snapshot is still comprehensive.
        let latest=read_values(&job.config).map_err(map_error)?;
        let latest_keys:BTreeSet<_>=latest.into_iter().filter(|(k,mask)|k.scope==scope&&mask&job.color.bit()!=0).map(|(k,_)|k).collect();
        if latest_keys!=walk.keys {walk.partial=true;walk.hits.retain(|h|latest_keys.contains(&h.key));}
        walk.hits.sort_by(|a,b|a.parent.parts.cmp(&b.parent.parts).then_with(||a.source.key().cmp(b.source.key())));
        reply.hits=walk.hits;
        reply.partial=walk.partial;
        reply.visited=walk.visited;
        Ok(())
    })();
    if let Err(outcome)=result{reply.outcome=Some(outcome);reply.hits.clear();}
    live().then_some(reply)
}

#[derive(Default)]
struct Queue{job:Option<Job>,reply:Option<CollectionReply>}
#[derive(Default)]
struct Shared{queue:Mutex<Queue>,wake:Condvar,generation:AtomicU64,closed:AtomicBool}
impl Shared{
    fn lock(&self)->io::Result<MutexGuard<'_,Queue>>{self.queue.lock().map_err(|_|error("tag collection worker poisoned"))}
    fn advance(&self)->Result<u64,Outcome>{self.generation.try_update(Ordering::AcqRel,Ordering::Acquire,|g|g.checked_add(1)).map(|g|g+1).map_err(|_|Outcome::Refused)}
    fn current(&self,generation:u64)->bool{!self.closed.load(Ordering::Acquire)&&self.generation.load(Ordering::Acquire)==generation}
}
/// One replaceable worker per window. Coalesced wake fd; no polling or
/// filesystem traversal in paint/hit testing and no unbounded worker queue.
pub struct CollectionWorker{door:UnixStream,shared:Arc<Shared>}
impl CollectionWorker{
    pub fn start()->io::Result<Self>{
        let (door,mut bell)=UnixStream::pair()?;
        door.set_nonblocking(true)?;bell.set_nonblocking(true)?;
        let shared=Arc::new(Shared::default());
        let state=shared.clone();
        thread::Builder::new().name("veyra-tag-collection".into()).spawn(move||loop{
            let job={
                let Ok(q)=state.lock()else{return;};
                let Ok(mut q)=state.wake.wait_while(q,|q|q.job.is_none()&&!state.closed.load(Ordering::Acquire))else{return;};
                if state.closed.load(Ordering::Acquire){return;}
                let Some(job)=q.job.take()else{continue;};job
            };
            let generation=job.generation;
            if let Some(reply)=run(job,Limits::default(),&||state.current(generation)){
                let Ok(mut q)=state.lock()else{return;};
                if state.current(generation){q.reply=Some(reply);let _=bell.write(&[1]);}
            }
        })?;
        Ok(Self{door,shared})
    }
    pub fn fd(&self)->i32{self.door.as_raw_fd()}
    pub fn request(&self,tags:&Tags,color:TagColor)->Result<u64,Outcome>{
        let root=tags.root.clone().ok_or(Outcome::Unsupported)?;
        let config_path=tags.config_path.clone().ok_or(Outcome::Unsupported)?;
        let config=tags.config.as_ref().ok_or(Outcome::Unsupported)?.try_clone().map_err(map_error)?;
        let mut q=self.shared.lock().map_err(map_error)?;
        let generation=self.shared.advance()?;
        q.reply=None;q.job=Some(Job{generation,root,config_path,config,color});
        self.shared.wake.notify_one();
        Ok(generation)
    }
    pub fn cancel(&self){if let Ok(mut q)=self.shared.lock(){let _=self.shared.advance();q.job=None;q.reply=None;}}
    pub fn take(&mut self)->Option<CollectionReply>{
        let mut bytes=[0;128];while self.door.read(&mut bytes).is_ok_and(|n|n>0){}
        let mut q=self.shared.lock().ok()?;
        q.reply.take().filter(|r|self.shared.current(r.generation))
    }
}
impl Drop for CollectionWorker{
    fn drop(&mut self){
        if let Ok(mut q)=self.shared.lock(){self.shared.closed.store(true,Ordering::Release);q.job=None;q.reply=None;self.shared.wake.notify_one();}
        else{self.shared.closed.store(true,Ordering::Release);self.shared.wake.notify_one();}
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use std::{fs,os::unix::{ffi::OsStringExt,fs::symlink}};
    struct Fixture{_tmp:tempfile::TempDir,root:PathBuf,tags:Tags}
    impl Fixture{
        fn new()->Self{
            let tmp=tempfile::tempdir().unwrap();let root=tmp.path().join("home");let config=tmp.path().join("config");
            fs::create_dir(&root).unwrap();fs::create_dir(&config).unwrap();
            let tags=Tags::at(&config,&root).unwrap();Self{_tmp:tmp,root,tags}
        }
        fn observe(&self,parts:&[&str],name:&OsStr)->(Directory,Source){
            let parts:Vec<OsString>=parts.iter().map(OsString::from).collect();
            let dir=Directory::inspect(self.root.clone(),parts.clone()).unwrap();
            let mut path=self.root.clone();path.extend(&parts);path.push(name);
            let source=Source::in_directory(&dir,name.to_owned(),&fs::symlink_metadata(path).unwrap()).unwrap();
            (dir,source)
        }
        fn set(&mut self,parts:&[&str],name:&OsStr,color:TagColor){
            let (d,s)=self.observe(parts,name);self.tags.set(&d,&[s],color,true).unwrap();
        }
        fn run(&self,color:TagColor,limits:Limits)->CollectionReply{
            run(Job{generation:1,root:self.root.clone(),config_path:self.tags.config_path.clone().unwrap(),
                config:self.tags.config.as_ref().unwrap().try_clone().unwrap(),color},limits,&||true).unwrap()
        }
    }
    #[test]
    fn recursive_tags_survive_rename_and_reject_replacement_and_removed_color(){
        let mut f=Fixture::new();fs::create_dir(f.root.join("A")).unwrap();fs::create_dir(f.root.join("B")).unwrap();
        fs::write(f.root.join("A/one"),b"real").unwrap();fs::write(f.root.join("B/two"),b"other").unwrap();
        f.set(&["A"],OsStr::new("one"),TagColor::Red);f.set(&["B"],OsStr::new("two"),TagColor::Blue);
        f.set(&[],OsStr::new("A"),TagColor::Red);
        fs::rename(f.root.join("A/one"),f.root.join("B/moved")).unwrap();fs::write(f.root.join("A/one"),b"substitute").unwrap();
        let r=f.run(TagColor::Red,Limits::default());assert_eq!(r.outcome,None);assert_eq!(r.hits.len(),2);assert!(!r.partial);
        let h=r.hits.iter().find(|h|h.source.key()==OsStr::new("moved")).unwrap();
        assert_eq!(h.parent_parts(),&[OsString::from("B")]);assert!(h.revalidate(&f.tags,TagColor::Red).is_ok());
        assert!(!r.hits.iter().any(|h|h.source.key()==OsStr::new("one")));
        let (d,s)=f.observe(&["B"],OsStr::new("moved"));f.tags.set(&d,&[s],TagColor::Red,false).unwrap();
        assert_eq!(h.revalidate(&f.tags,TagColor::Red),Err(Outcome::SourceChanged));
    }
    #[test]
    fn exact_selection_masks_and_atomic_mixed_assignment(){
        let mut f=Fixture::new();fs::write(f.root.join("a"),b"a").unwrap();fs::write(f.root.join("b"),b"b").unwrap();
        f.set(&[],OsStr::new("a"),TagColor::Red);f.set(&[],OsStr::new("a"),TagColor::Blue);f.set(&[],OsStr::new("b"),TagColor::Red);
        let (d,a)=f.observe(&[],OsStr::new("a"));let (_,b)=f.observe(&[],OsStr::new("b"));let selection=[a,b];
        assert_eq!(f.tags.selection_masks(&d,&selection),Ok((1,17)));
        f.tags.set(&d,&selection,TagColor::Blue,true).unwrap();assert_eq!(f.tags.selection_masks(&d,&selection),Ok((17,17)));
        fs::rename(f.root.join("b"),f.root.join("old-b")).unwrap();fs::write(f.root.join("b"),b"new").unwrap();
        assert_eq!(f.tags.selection_masks(&d,&selection),Err(Outcome::SourceChanged));
        assert_eq!(f.tags.set(&d,&selection,TagColor::Blue,false),Err(Outcome::SourceChanged));
        let (_,a)=f.observe(&[],OsStr::new("a"));assert_eq!(f.tags.selection_masks(&d,&[a]),Ok((17,17)));
    }
    #[test]
    fn raw_names_hidden_and_limits_without_following_links(){
        let mut f=Fixture::new();fs::create_dir(f.root.join("dir")).unwrap();
        let name=OsString::from_vec(vec![b'.',b'x',0xff]);fs::write(f.root.join("dir").join(&name),b"tag").unwrap();
        f.set(&["dir"],&name,TagColor::Green);
        symlink(f.root.join("dir"),f.root.join("alias")).unwrap();
        let r=f.run(TagColor::Green,Limits::default());assert_eq!(r.hits.len(),1);assert_eq!(r.hits[0].source.key(),name.as_os_str());
        assert_eq!(r.hits[0].parent_parts(),&[OsString::from("dir")]);
        let r=f.run(TagColor::Green,Limits{visited:1,..Limits::default()});assert!(r.partial);assert!(r.hits.len()<=1);
    }
    #[test]
    fn worker_uses_latest_generation_and_cancel(){
        let mut f=Fixture::new();fs::write(f.root.join("a"),b"a").unwrap();f.set(&[],OsStr::new("a"),TagColor::Red);
        let mut w=CollectionWorker::start().unwrap();let old=w.request(&f.tags,TagColor::Red).unwrap();w.cancel();
        let current=w.request(&f.tags,TagColor::Red).unwrap();assert!(current>old);
        let end=Instant::now()+Duration::from_secs(3);let r=loop{if let Some(r)=w.take(){break r;}assert!(Instant::now()<end);thread::sleep(Duration::from_millis(5));};
        assert_eq!(r.generation,current);assert_eq!(r.hits.len(),1);
        w.cancel();assert!(w.take().is_none());
    }
}
