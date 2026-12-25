//! Explicit, verified copy between Files locations. A named private staging
//! directory permits FAT/exFAT as well as Linux filesystems without
//! O_TMPFILE. No existing destination is replaced. Explicit
//! moves use the separate recoverable quarantine transaction.
use super::*;
use crate::storage::{self, Volume};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};

#[path = "volume_move.rs"]
mod volume_move;

const MAX_NODES: usize = 65_536;
const MAX_DEPTH: usize = 48;
const CHUNK: usize = 256 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Endpoint {
    directory: Directory,
    volume: Option<Volume>,
    mount: u64,
}
impl Endpoint {
    pub fn observe(directory: Directory, volume: Option<Volume>) -> Result<Self, Outcome> {
        let fd = if let Some(v) = &volume {
            if !v.transfer_allowed(false) { return Err(Outcome::Refused); }
            v.pin(&directory.parts).map_err(|_| Outcome::DirectoryChanged)?
        } else { directory.verified_fd()? };
        if Identity::of(&fd.metadata().map_err(|e|status(&e))?) != directory.identity {
            return Err(Outcome::DirectoryChanged);
        }
        let mount = storage::mount_id(&fd, libc::STATX_MNT_ID_UNIQUE).map_err(|_|Outcome::Unsupported)?;
        Ok(Self { directory, volume, mount })
    }
    pub fn is_volume(&self) -> bool { self.volume.is_some() }
    pub fn writable_hint(&self) -> bool { self.volume.as_ref().is_none_or(|v| v.writable) }
    pub fn directory(&self) -> &Directory { &self.directory }
    fn path(&self) -> PathBuf {
        let mut path = self.directory.root.clone(); path.extend(&self.directory.parts); path
    }
    fn pin(&self, writing: bool) -> Result<File, Outcome> {
        let fd = if let Some(v) = &self.volume {
            if !v.transfer_allowed(writing) { return Err(Outcome::Refused); }
            v.pin(&self.directory.parts).map_err(|_|Outcome::DirectoryChanged)?
        } else { self.directory.verified_fd()? };
        if Identity::of(&fd.metadata().map_err(|e|status(&e))?) != self.directory.identity
            || storage::mount_id(&fd,libc::STATX_MNT_ID_UNIQUE).ok()!=Some(self.mount) {
            return Err(Outcome::DirectoryChanged);
        }
        Ok(fd)
    }
}

#[derive(Clone)]
pub struct Clipboard {
    pub endpoint: Endpoint,
    pub sources: Vec<Source>,
    pub cut: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure { File(Outcome), NoSpace, Cancelled, RecoveryRequired }
impl From<Outcome> for Failure { fn from(o:Outcome)->Self { Self::File(o) } }
fn write_failure(error: io::Error) -> Failure {
    if matches!(error.raw_os_error(), Some(libc::ENOSPC | libc::EDQUOT)) {
        Failure::NoSpace
    } else { status(&error).into() }
}
#[derive(Clone, Debug)]
pub struct ResultSummary {
    /// Confirmed durable destination publications (copies or moves).
    pub copied: usize,
    /// Confirmed source removals, only for an explicit move.
    pub moved: usize,
    pub moving: bool,
    /// Items explicitly skipped after a real destination conflict.
    pub skipped: usize,
    /// Items successfully published using a Keep Both name.
    pub kept_both: usize,
    pub total: usize,
    pub failure: Option<Failure>,
    /// A visible, never automatically purged recovery directory. If present,
    /// direct the user to this exact location; copied/moved counts may differ.
    pub recovery: Option<PathBuf>,
}

#[derive(Default)]
struct Progress {
    cancel: AtomicBool,
    bytes: AtomicU64,
    completed: AtomicUsize,
}
impl Progress {
    fn check(&self) -> Result<(),Failure> {
        if self.cancel.load(Ordering::Acquire) { Err(Failure::Cancelled) } else { Ok(()) }
    }
}
/// No Replace choice is deliberately available for cross-volume transfers.
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum ConflictChoice { KeepBoth, Skip, Stop }
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct Conflict {
    pub id:u64,
    pub name:OsString,
    /// One-based item index in the original selection.
    pub position:usize,
    pub total:usize,
    pub moving:bool,
}
pub struct Worker {
    door: UnixStream,
    requests: mpsc::SyncSender<(Clipboard,Endpoint,bool)>,
    results: mpsc::Receiver<ResultSummary>,
    conflicts:mpsc::Receiver<Conflict>,
    decisions:mpsc::SyncSender<(u64,ConflictChoice)>,
    /// Nonzero only for the currently presented, unresolved conflict.
    pending:Arc<AtomicU64>,
    busy:AtomicBool,
    progress: Arc<Progress>,
}
impl Worker {
    pub fn start() -> io::Result<Self> {
        let (door,mut bell)=UnixStream::pair()?;
        door.set_nonblocking(true)?;bell.set_nonblocking(true)?;
        let (send,receive)=mpsc::sync_channel::<(Clipboard,Endpoint,bool)>(1);
        let (reply,results)=mpsc::sync_channel(1);
        let (notify,conflicts)=mpsc::sync_channel::<Conflict>(1);
        let (decisions,choose)=mpsc::sync_channel::<(u64,ConflictChoice)>(1);
        let progress=Arc::new(Progress::default());
        let pending=Arc::new(AtomicU64::new(0));
        let p=progress.clone();let worker_pending=pending.clone();
        thread::Builder::new().name("veyra-volume-copy".into()).spawn(move|| {
            let mut next=0u64;
            while let Ok((sources,target,interactive))=receive.recv() {
                let result=copy_batch_with_conflicts(&sources,&target,&p,|source,position|{
                    if !interactive{return Ok(None);}
                    p.check()?;
                    next=next.checked_add(1).ok_or(Outcome::Failed)?;
                    let id=next;
                    // A cancellation could leave its prior decision queued.
                    // Drain it before presenting any new identity.
                    while choose.try_recv().is_ok(){}
                    worker_pending.store(id,Ordering::Release);
                    if notify.try_send(Conflict{id,name:source.key().to_os_string(),position,
                        total:sources.sources.len(),moving:sources.cut}).is_err(){
                        worker_pending.store(0,Ordering::Release);
                        return Err(Failure::Cancelled);
                    }
                    let _=bell.write(&[1]);
                    let decision=loop {
                        if let Err(e)=p.check(){break Err(e);}
                        match choose.recv_timeout(Duration::from_millis(40)){
                            Ok((stale,_)) if stale!=id=>continue,
                            Ok((_,choice))=>break Ok(Some(choice)),
                            Err(mpsc::RecvTimeoutError::Timeout)=>continue,
                            Err(mpsc::RecvTimeoutError::Disconnected)=>break Err(Failure::Cancelled),
                        }
                    };
                    worker_pending.store(0,Ordering::Release);
                    decision
                });
                worker_pending.store(0,Ordering::Release);
                if reply.send(result).is_err() { break; }
                let _=bell.write(&[1]);
            }
        })?;
        Ok(Self {door,requests:send,results,conflicts,decisions,pending,busy:AtomicBool::new(false),progress})
    }
    pub fn fd(&self)->i32 {self.door.as_raw_fd()}
    /// Legacy callers retain fail-on-conflict behavior.
    pub fn request(&self, sources:Clipboard, target:Endpoint)->bool {self.queue(sources,target,false)}
    /// Ask for an explicit decision only for the conflicting item; no
    /// different object may inherit the user's choice.
    pub fn request_interactive(&self,sources:Clipboard,target:Endpoint)->bool{
        self.queue(sources,target,true)
    }
    fn queue(&self,sources:Clipboard,target:Endpoint,interactive:bool)->bool{
        if self.busy.swap(true,Ordering::AcqRel){return false;}
        self.progress.cancel.store(false,Ordering::Release);
        self.progress.bytes.store(0,Ordering::Release);
        self.progress.completed.store(0,Ordering::Release);
        if self.requests.try_send((sources,target,interactive)).is_ok(){true}
        else{self.busy.store(false,Ordering::Release);false}
    }
    pub fn cancel(&self) {self.progress.cancel.store(true,Ordering::Release);}
    pub fn progress(&self)->(u64,usize) {
        (self.progress.bytes.load(Ordering::Acquire),self.progress.completed.load(Ordering::Acquire))
    }
    /// Shares fd() with take(). Consume both on a readable notification.
    /// A decision is accepted only for the current item and only once.
    pub fn take_conflict(&self)->Option<Conflict>{
        let event=self.conflicts.try_recv().ok()?;
        (self.pending.load(Ordering::Acquire)==event.id&&!self.progress.cancel.load(Ordering::Acquire)).then_some(event)
    }
    pub fn resolve(&self,id:u64,choice:ConflictChoice)->bool{
        if id==0||self.progress.cancel.load(Ordering::Acquire)||
            self.pending.compare_exchange(id,0,Ordering::AcqRel,Ordering::Acquire).is_err(){return false;}
        if self.decisions.try_send((id,choice)).is_ok(){true}
        else{self.cancel();false}
    }
    pub fn take(&mut self)->Option<ResultSummary> {
        let mut buf=[0u8;32];while self.door.read(&mut buf).is_ok_and(|n|n>0){}
        let result=self.results.try_recv().ok()?;
        // Drop any cancelled event before permitting a fresh operation.
        while self.conflicts.try_recv().is_ok(){}
        self.busy.store(false,Ordering::Release);
        Some(result)
    }
}
impl Drop for Worker {
    fn drop(&mut self){self.cancel();}
}
fn copy_batch(clip:&Clipboard,target:&Endpoint,p:&Progress)->ResultSummary {
    copy_batch_with_conflicts(clip,target,p,|_,_|Ok(None))
}
fn copy_batch_with_conflicts(
    clip:&Clipboard,target:&Endpoint,p:&Progress,
    mut choose:impl FnMut(&Source,usize)->Result<Option<ConflictChoice>,Failure>,
)->ResultSummary {
    let total=clip.sources.len();
    let mut result=ResultSummary {copied:0,moved:0,moving:clip.cut,skipped:0,kept_both:0,total,failure:None,recovery:None};
    if total==0 || total>64 || clip.endpoint.directory==target.directory
        || (!clip.endpoint.is_volume() && !target.is_volume() && clip.endpoint.mount==target.mount) {
        result.failure=Some(Failure::File(Outcome::Refused));return result;
    }
    // Preflight aliases, duplicates and destination-inside-source before
    // *any* item can publish.
    let mut keys=HashSet::new();
    for source in &clip.sources {
        if !source.can_drag() || !keys.insert(source.key())
            || source.parent!=clip.endpoint.directory.identity
            || (source.can_copy_folder() && target.path().starts_with(clip.endpoint.path().join(source.key()))) {
            result.failure=Some(Failure::File(Outcome::Refused));return result;
        }
    }
    if clip.cut {
        // A read-only source cannot be moved. Validate every exact source
        // inode before any copy when this is a move batch.
        if let Err(e)=volume_move::preflight(&clip.endpoint,target,&clip.sources,p) {
            result.failure=Some(e);return result;
        }
    }
    'items: for (index,source) in clip.sources.iter().enumerate() {
        let mut destination=source.key().to_os_string();
        let mut keep_both=false;
        let mut attempt=0usize;
        loop {
            if let Err(e)=p.check(){result.failure=Some(e);break 'items;}
            // Detect existing objects (including symlinks) before allocating
            // a stage or reading an entire folder. Commit still uses
            // RENAME_NOREPLACE and verifies both scopes and all contents.
            let occupied=destination_occupied(target,&destination);
            let mut conflict=false;
            match occupied {
                Ok(true)=>conflict=true,
                Err(e)=>{result.failure=Some(e.into());break 'items;}
                Ok(false)=>{
                    if clip.cut {
                        let item=volume_move::move_one_named(&clip.endpoint,source,target,&destination,p);
                        result.copied+=usize::from(item.copied);
                        result.moved+=usize::from(item.moved);
                        if item.recovery.is_some(){result.recovery=item.recovery;}
                        if item.failure==Some(Outcome::AlreadyExists.into())&&!item.copied&&result.recovery.is_none(){
                            conflict=true;
                        }else if item.failure.is_some()||result.recovery.is_some(){
                            result.failure=item.failure;
                            break 'items;
                        }
                    }else{
                        match copy_one_receipt(&clip.endpoint,source,target,&destination,p,||{}) {
                            Ok(_)=>result.copied+=1,
                            Err(Failure::File(Outcome::AlreadyExists))=>conflict=true,
                            Err(e)=>{result.failure=Some(e);break 'items;}
                        }
                    }
                }
            }
            if !conflict {
                result.kept_both+=usize::from(keep_both);
                p.completed.store(if clip.cut{result.moved}else{result.copied},Ordering::Release);
                continue 'items;
            }
            if !keep_both{
                match choose(source,index+1){
                    Ok(Some(ConflictChoice::Skip))=>{result.skipped+=1;continue 'items;}
                    Ok(Some(ConflictChoice::KeepBoth))=>keep_both=true,
                    Ok(Some(ConflictChoice::Stop))=>{result.failure=Some(Failure::Cancelled);break 'items;}
                    Ok(None)=>{result.failure=Some(Outcome::AlreadyExists.into());break 'items;}
                    Err(e)=>{result.failure=Some(e);break 'items;}
                }
            }
            // Bounded retries against late races. Never take a name another
            // selected item already owns, and never replace any entry.
            loop{
                attempt+=1;
                if attempt>MAX_KEEP_BOTH{result.failure=Some(Outcome::NameExhausted.into());break 'items;}
                match keep_both_name(source.key(),attempt){
                    Ok(name) if keys.contains(name.as_os_str())=>continue,
                    Ok(name)=>{destination=name;break;}
                    Err(e)=>{result.failure=Some(e.into());break 'items;}
                }
            }
        }
    }
    result
}
fn destination_occupied(target:&Endpoint,name:&OsStr)->Result<bool,Outcome>{
    let parent=target.pin(true)?;
    let key=component(name)?;
    match open_child(&parent,&key,libc::O_PATH){
        Ok(_)=>Ok(true),
        Err(e) if e.raw_os_error()==Some(libc::ENOENT)=>Ok(false),
        Err(e)=>Err(status(&e)),
    }
}

fn confined(parent:&File,name:&OsStr,flags:i32,mode:u32)->Result<File,Outcome> {
    let raw=component(name)?;
    let mut how:libc::open_how=unsafe{std::mem::zeroed()};
    how.flags=(flags|libc::O_NOFOLLOW|libc::O_CLOEXEC) as u64;
    how.mode=mode as u64;
    how.resolve=libc::RESOLVE_BENEATH|libc::RESOLVE_NO_SYMLINKS|libc::RESOLVE_NO_MAGICLINKS|libc::RESOLVE_NO_XDEV;
    let fd=unsafe{libc::syscall(libc::SYS_openat2,parent.as_raw_fd(),raw.as_ptr(),&how,std::mem::size_of::<libc::open_how>())};
    if fd<0 {return Err(status(&io::Error::last_os_error()));}
    Ok(unsafe{File::from_raw_fd(fd as i32)})
}
fn read_pin(fd:&File)->Result<File,Outcome> {
    let path=format!("/proc/self/fd/{}",fd.as_raw_fd());
    match OpenOptions::new().read(true).custom_flags(libc::O_NOATIME|libc::O_CLOEXEC).open(&path) {
        Ok(f)=>Ok(f),
        Err(e) if matches!(e.raw_os_error(),Some(libc::EPERM|libc::EINVAL|libc::EOPNOTSUPP))=>File::open(path).map_err(|e|status(&e)),
        Err(e)=>Err(status(&e)),
    }
}
fn stamp(fd:&File)->Result<FileStamp,Outcome> {
    FileStamp::regular_or_folder(&fd.metadata().map_err(|e|status(&e))?)
}
fn names(fd:&File)->Result<Vec<OsString>,Outcome> {
    let mut names=Vec::new();
    for item in std::fs::read_dir(format!("/proc/self/fd/{}",fd.as_raw_fd())).map_err(|e|status(&e))? {
        let e=item.map_err(|e|status(&e))?;
        if names.len()>=MAX_NODES {return Err(Outcome::Refused);}
        let name=e.file_name();
        // The transfer cannot copy our own incomplete transactions, links
        // or special files. Refuse the whole tree, never silently omit data.
        if name.as_bytes().starts_with(b".veyra-") {return Err(Outcome::Refused);}
        component(&name)?;
        names.push(name);
    }
    names.sort();Ok(names)
}
fn mkdir_at(parent:&File,name:&OsStr)->Result<(),Outcome> {
    let name=component(name)?;
    if unsafe{libc::mkdirat(parent.as_raw_fd(),name.as_ptr(),0o700)}!=0 {
        return Err(status(&io::Error::last_os_error()));
    }Ok(())
}
fn sync_dir(dir:&File)->Result<(),Outcome> {
    read_pin(dir)?.sync_all().map_err(|e|status(&e))
}
type Manifest=BTreeMap<Vec<OsString>,FileStamp>;
fn scan(fd:&File,relative:&mut Vec<OsString>,manifest:&mut Manifest,p:&Progress)->Result<(),Failure> {
    p.check()?;
    if manifest.len()>=MAX_NODES||relative.len()>MAX_DEPTH {return Err(Outcome::Refused.into());}
    let before=stamp(fd)?;
    manifest.insert(relative.clone(),before);
    if before.mode_type==libc::S_IFDIR {
        for key in names(fd)? {
            let child=confined(fd,&key,libc::O_PATH,0)?;
            relative.push(key);
            scan(&child,relative,manifest,p)?;
            relative.pop();
        }
    }
    if stamp(fd)?!=before {return Err(Outcome::SourceChanged.into());}
    Ok(())
}
struct Stage {
    parent:File,
    dir:File,
    name:OsString,
    id:Identity,
    created:Vec<(Vec<OsString>,Identity,bool)>,
    published:bool,
}
impl Stage {
    fn new(parent:&File)->Result<Self,Outcome> {
        for _ in 0..12 {
            let mut entropy=[0u8;16];
            if unsafe {libc::getrandom(entropy.as_mut_ptr().cast(),entropy.len(),0)}!=entropy.len() as isize {
                return Err(Outcome::Failed);
            }
            let name:OsString=format!(".veyra-transfer-{:032x}",u128::from_ne_bytes(entropy)).into();
            match mkdir_at(parent,&name) {
                Ok(())=>{
                    let dir=confined(parent,&name,libc::O_PATH|libc::O_DIRECTORY,0)?;
                    let id=Identity::of(&dir.metadata().map_err(|e|status(&e))?);
                    return Ok(Self {parent:parent.try_clone().map_err(|e|status(&e))?,dir,name,id,created:Vec::new(),published:false});
                }
                Err(Outcome::AlreadyExists)=>continue,
                Err(e)=>return Err(e),
            }
        }
        Err(Outcome::NameExhausted)
    }
    fn verified(&self)->Result<(),Outcome> {
        let now=confined(&self.parent,&self.name,libc::O_PATH|libc::O_DIRECTORY,0)?;
        if Identity::of(&now.metadata().map_err(|e|status(&e))?)!=self.id {return Err(Outcome::DirectoryChanged);}
        Ok(())
    }
    fn record(&mut self,relative:Vec<OsString>,fd:&File,folder:bool)->Result<(),Outcome> {
        let id=Identity::of(&fd.metadata().map_err(|e|status(&e))?);
        self.created.push((relative,id,folder));Ok(())
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        // Best effort only on exactly-created, still matching staging
        // entries. Never recurse into a replacement or delete unknown data.
        if self.verified().is_err() {return;}
        if !self.published {
            let ledger: std::collections::HashMap<_,_> = self.created.iter()
                .map(|(path,id,folder)|(path.as_slice(),(*id,*folder))).collect();
            for (path,id,folder) in self.created.iter().rev() {
                let Some((name,parents))=path.split_last() else {continue;};
                let Ok(mut parent)=self.dir.try_clone() else {continue;};
                let mut safe=true;
                for (i,key) in parents.iter().enumerate() {
                    let Ok(next)=confined(&parent,key,libc::O_PATH|libc::O_DIRECTORY,0) else {safe=false;break;};
                    let Some((expected,true))=ledger.get(&parents[..=i]) else {safe=false;break;};
                    if next.metadata().ok().map(|m|Identity::of(&m))!=Some(*expected) {safe=false;break;}
                    parent=next;
                }
                if !safe {continue;}
                let Ok(current)=confined(&parent,name,libc::O_PATH,0) else {continue;};
                let Ok(meta)=current.metadata() else {continue;};
                if Identity::of(&meta)!=*id || meta.is_dir()!=*folder || (!*folder && !meta.is_file()) {continue;}
                if let Ok(key)=component(name) {
                    // Only an inode in our private staging directory is
                    // eligible; no original source or published name.
                    unsafe{libc::unlinkat(parent.as_raw_fd(),key.as_ptr(),if *folder {libc::AT_REMOVEDIR}else{0});}
                }
            }
        }
        if self.verified().is_ok() {
            if let Ok(key)=component(&self.name) {
                unsafe{libc::unlinkat(self.parent.as_raw_fd(),key.as_ptr(),libc::AT_REMOVEDIR);}
            }
        }
    }
}
fn copy_node(src:&File,parent:&File,name:&OsStr,path:&mut Vec<OsString>,stage:&mut Stage,
             source_manifest:&mut Manifest,dest_manifest:&mut Manifest,p:&Progress)->Result<Option<[u8;32]>,Failure> {
    p.check()?;
    if path.len()>MAX_DEPTH || source_manifest.len()>=MAX_NODES {return Err(Outcome::Refused.into());}
    let before=stamp(src)?;
    source_manifest.insert(path.clone(),before);
    let (output,digest)=match before.mode_type {
        libc::S_IFDIR=>{
            mkdir_at(parent,name)?;
            let out=confined(parent,name,libc::O_PATH|libc::O_DIRECTORY,0)?;
            stage.record(path.clone(),&out,true)?;
            for key in names(src)? {
                let sub=confined(src,&key,libc::O_PATH,0)?;
                path.push(key.clone());
                copy_node(&sub,&out,&key,path,stage,source_manifest,dest_manifest,p)?;
                path.pop();
            }
            sync_dir(&out)?;
            (out,None)
        }
        libc::S_IFREG=>{
            let mut out=confined(parent,name,libc::O_CREAT|libc::O_EXCL|libc::O_RDWR,0o600)?;
            stage.record(path.clone(),&out,false)?;
            let mut input=read_pin(src)?;
            let mut hash=Sha256::new();
            let mut left=before.len;
            let mut buf=vec![0u8;CHUNK];
            while left>0 {
                p.check()?;
                let n=left.min(buf.len() as u64) as usize;
                input.read_exact(&mut buf[..n]).map_err(|e|if e.kind()==io::ErrorKind::UnexpectedEof {Outcome::SourceChanged}else{status(&e)})?;
                out.write_all(&buf[..n]).map_err(write_failure)?;
                hash.update(&buf[..n]);
                left-=n as u64;
                p.bytes.fetch_add(n as u64,Ordering::Relaxed);
            }
            out.sync_all().map_err(write_failure)?;
            use std::io::{Seek,SeekFrom};
            out.seek(SeekFrom::Start(0)).map_err(|e|status(&e))?;
            let mut verify=Sha256::new();
            let mut remaining=before.len;
            while remaining>0 {
                p.check()?;
                let n=remaining.min(buf.len() as u64) as usize;
                out.read_exact(&mut buf[..n]).map_err(|e|status(&e))?;
                verify.update(&buf[..n]);
                remaining-=n as u64;
            }
            let hash:[u8;32]=hash.finalize().into();
            let verified:[u8;32]=verify.finalize().into();
            if out.metadata().map_err(|e|status(&e))?.len()!=before.len || hash!=verified {
                return Err(Outcome::NeedsVerification.into());
            }
            (out,Some(hash))
        }
        _=>return Err(Outcome::Refused.into()),
    };
    if stamp(src)?!=before {return Err(Outcome::SourceChanged.into());}
    dest_manifest.insert(path.clone(),stamp(&output)?);
    Ok(digest)
}
struct CopyReceipt {
    published: FileStamp,
    digest: Option<[u8;32]>,
}
fn copy_one(from:&Endpoint,source:&Source,to:&Endpoint,p:&Progress,before_publish:impl FnOnce())->Result<(),Failure> {
    copy_one_receipt(from,source,to,source.key(),p,before_publish).map(|_|())
}
fn copy_one_receipt(from:&Endpoint,source:&Source,to:&Endpoint,destination:&OsStr,p:&Progress,before_publish:impl FnOnce())->Result<CopyReceipt,Failure> {
    p.check()?;
    if !source.can_drag() || source.parent!=from.directory.identity || from.directory.identity==to.directory.identity {
        return Err(Outcome::Refused.into());
    }
    let start=from.pin(false)?;
    let src=confined(&start,source.key(),libc::O_PATH,0)?;
    if stamp(&src)?!=source.stamp {return Err(Outcome::SourceChanged.into());}
    let parent=to.pin(true)?;
    // Check the exact visible destination before allocating any stage.
    let key=component(destination)?;
    match open_child(&parent,&key,libc::O_PATH) {
        Ok(_)=>return Err(Outcome::AlreadyExists.into()),
        Err(e) if e.raw_os_error()==Some(libc::ENOENT)=>{},
        Err(e)=>return Err(status(&e).into()),
    }
    let mut stage=Stage::new(&parent)?;
    let stage_parent=stage.dir.try_clone().map_err(|e|status(&e))?;
    let payload:OsString="payload".into();
    let mut sm=Manifest::new();let mut dm=Manifest::new();
    // Root paths in manifests use payload, independent of destination name.
    let digest=copy_node(&src,&stage_parent,&payload,&mut vec![payload.clone()],&mut stage,&mut sm,&mut dm,p)?;
    sync_dir(&stage.dir)?;
    before_publish();
    p.check()?;
    let source_now=confined(&from.pin(false)?,source.key(),libc::O_PATH,0)?;
    let mut observed=Manifest::new();
    scan(&source_now,&mut vec![payload.clone()],&mut observed,p)?;
    if observed!=sm {return Err(Outcome::SourceChanged.into());}
    let target_now=to.pin(true)?;
    stage.verified()?;
    let output=confined(&stage.dir,&payload,libc::O_PATH,0)?;
    observed.clear();
    scan(&output,&mut vec![payload.clone()],&mut observed,p)?;
    if observed!=dm {return Err(Outcome::NeedsVerification.into());}
    p.check()?;
    // Commit only after all content and both location identities verify.
    rename_no_replace_between(&stage.dir,&component(&payload)?,&target_now,&key)?;
    stage.published=true;
    // After publication never remove or replace the destination, even when
    // durability/identity cannot be confirmed. The source is always intact.
    let check=confined(&to.pin(true).map_err(|_|Outcome::NeedsVerification)?,destination,libc::O_PATH,0)
        .map_err(|_|Outcome::NeedsVerification)?;
    if Identity::of(&check.metadata().map_err(|_|Outcome::NeedsVerification)?)
        !=Identity::of(&output.metadata().map_err(|_|Outcome::NeedsVerification)?) {
        return Err(Outcome::NeedsVerification.into());
    }
    sync_dir(&target_now).map_err(|_|Outcome::NeedsVerification)?;
    // Rename changes ctime, so observe the exact published inode after
    // flushing the parent. A move will reverify its digest and stamp.
    let published=stamp(&check).map_err(|_|Outcome::NeedsVerification)?;
    Ok(CopyReceipt {published,digest})
}

#[cfg(test)]
mod tests {
    use super::*;
    fn endpoint(path:&Path)->Endpoint {
        Endpoint::observe(Directory::inspect(path.to_owned(),vec![]).unwrap(),None).unwrap()
    }
    fn source(ep:&Endpoint,name:&str)->Source {
        Source::in_directory(ep.directory(),name.into(),&std::fs::symlink_metadata(ep.path().join(name)).unwrap()).unwrap()
    }
    fn distinct()->(tempfile::TempDir,tempfile::TempDir) {
        let from=tempfile::tempdir_in("/tmp").unwrap();
        let to=tempfile::tempdir_in("/dev/shm").unwrap();
        assert_ne!(from.path().metadata().unwrap().dev(),to.path().metadata().unwrap().dev(),"need distinct scratch filesystems");
        (from,to)
    }
    #[test]
    fn cross_mount_file_folder_and_no_overwrite() {
        let (a,b)=distinct();
        std::fs::write(a.path().join("image.bin"),vec![43u8;1024*1024+5]).unwrap();
        std::fs::create_dir(a.path().join("tree")).unwrap();
        std::fs::create_dir(a.path().join("tree/sub")).unwrap();
        std::fs::write(a.path().join("tree/sub/readme"),"payload").unwrap();
        let (from,to)=(endpoint(a.path()),endpoint(b.path()));
        let p=Progress::default();
        let result=copy_batch(&Clipboard{endpoint:from.clone(),sources:vec![source(&from,"image.bin"),source(&from,"tree")],cut:false},&to,&p);
        assert_eq!(result.copied,2);assert!(result.failure.is_none());
        assert_eq!(std::fs::read(a.path().join("image.bin")).unwrap(),std::fs::read(b.path().join("image.bin")).unwrap());
        assert_eq!(std::fs::read(b.path().join("tree/sub/readme")).unwrap(),b"payload");
        assert!(a.path().join("tree/sub/readme").exists());
        assert_eq!(copy_one(&from,&source(&from,"image.bin"),&to,&p,||{}),Err(Outcome::AlreadyExists.into()));
        assert_eq!(std::fs::read_dir(b.path()).unwrap().count(),2);
    }
    #[test]
    #[ignore = "manual >256 MiB streaming copy on disposable local directories"]
    fn large_file_streams_above_legacy_batch_limit() {
        let tmp=tempfile::tempdir_in("/tmp").unwrap();
        let a=tmp.path().join("from");
        let b=tmp.path().join("to");
        std::fs::create_dir(&a).unwrap();std::fs::create_dir(&b).unwrap();
        let size=257*1024*1024+17;
        let mut f=std::fs::File::create(a.join("large.bin")).unwrap();
        f.set_len(size).unwrap();
        use std::io::{Seek,SeekFrom};
        f.seek(SeekFrom::End(-5)).unwrap();f.write_all(b"TAIL!").unwrap();f.sync_all().unwrap();
        drop(f);
        let (from,to)=(endpoint(&a),endpoint(&b));
        let p=Progress::default();
        let start=Instant::now();
        copy_one(&from,&source(&from,"large.bin"),&to,&p,||{}).unwrap();
        assert_eq!(std::fs::metadata(b.join("large.bin")).unwrap().len(),size);
        let mut g=std::fs::File::open(b.join("large.bin")).unwrap();
        g.seek(SeekFrom::End(-5)).unwrap();let mut tail=[0;5];g.read_exact(&mut tail).unwrap();
        assert_eq!(&tail,b"TAIL!");
        assert_eq!(p.bytes.load(Ordering::Relaxed),size);
        println!("PASS {} bytes copied/verified in {:.2}s",size,start.elapsed().as_secs_f64());
    }

    #[test]
    fn keep_both_skips_reserved_suffixes_and_skip_stop_preserve_all_originals(){
        let (a,b)=distinct();
        for (name,data) in [("a.txt",b"first".as_slice()),("a copy 2.txt",b"queued"),("skip",b"skip"),("stop",b"stop"),("last",b"last")]{
            std::fs::write(a.path().join(name),data).unwrap();
        }
        for name in ["a.txt","a copy.txt","skip","stop"]{
            std::fs::write(b.path().join(name),b"destination untouched").unwrap();
        }
        let (from,to)=(endpoint(a.path()),endpoint(b.path()));
        let clip=Clipboard{endpoint:from.clone(),sources:["a.txt","a copy 2.txt","skip","stop","last"].iter().map(|n|source(&from,n)).collect(),cut:false};
        let mut offered=Vec::new();
        let r=copy_batch_with_conflicts(&clip,&to,&Progress::default(),|s,position|{
            offered.push((s.key().to_os_string(),position));
            Ok(Some(match position{1=>ConflictChoice::KeepBoth,3=>ConflictChoice::Skip,4=>ConflictChoice::Stop,_=>panic!("unexpected conflict")}))
        });
        assert_eq!((r.copied,r.moved,r.skipped,r.kept_both,r.total,r.failure),(2,0,1,1,5,Some(Failure::Cancelled)));
        assert_eq!(offered,vec![(OsString::from("a.txt"),1),(OsString::from("skip"),3),(OsString::from("stop"),4)]);
        assert_eq!(std::fs::read(b.path().join("a copy 3.txt")).unwrap(),b"first");
        assert_eq!(std::fs::read(b.path().join("a copy 2.txt")).unwrap(),b"queued");
        for name in ["a.txt","a copy.txt","skip","stop"]{assert_eq!(std::fs::read(b.path().join(name)).unwrap(),b"destination untouched");}
        assert!(!b.path().join("last").exists());
        assert_eq!(std::fs::read_dir(a.path()).unwrap().count(),5);
    }

    #[test]
    fn renamed_move_preserves_file_and_folder_bytes_mode_mtime_and_existing_collision(){
        use std::os::unix::fs::PermissionsExt;
        let (a,b)=distinct();
        std::fs::write(a.path().join("a.bin"),b"original").unwrap();
        std::fs::create_dir_all(a.path().join("Folder/sub")).unwrap();
        std::fs::write(a.path().join("Folder/sub/child"),b"nested").unwrap();
        std::fs::write(b.path().join("a.bin"),b"occupied file").unwrap();
        std::fs::create_dir(b.path().join("Folder")).unwrap();
        std::fs::write(b.path().join("Folder/old"),b"occupied folder").unwrap();
        std::fs::set_permissions(a.path().join("a.bin"),std::fs::Permissions::from_mode(0o640)).unwrap();
        std::fs::set_permissions(a.path().join("Folder/sub"),std::fs::Permissions::from_mode(0o750)).unwrap();
        let expected_file=a.path().join("a.bin").metadata().unwrap();
        let expected_sub=a.path().join("Folder/sub").metadata().unwrap();
        let (from,to)=(endpoint(a.path()),endpoint(b.path()));
        let r=copy_batch_with_conflicts(&Clipboard{endpoint:from.clone(),sources:vec![source(&from,"a.bin"),source(&from,"Folder")],cut:true},&to,&Progress::default(),|_,_|Ok(Some(ConflictChoice::KeepBoth)));
        assert_eq!((r.copied,r.moved,r.kept_both,r.failure,r.recovery),(2,2,2,None,None));
        assert_eq!(std::fs::read_dir(a.path()).unwrap().count(),0);
        assert_eq!(std::fs::read(b.path().join("a.bin")).unwrap(),b"occupied file");
        assert_eq!(std::fs::read(b.path().join("a copy.bin")).unwrap(),b"original");
        assert_eq!(std::fs::read(b.path().join("Folder/old")).unwrap(),b"occupied folder");
        assert_eq!(std::fs::read(b.path().join("Folder copy/sub/child")).unwrap(),b"nested");
        for (rel,want) in [("a copy.bin",expected_file),("Folder copy/sub",expected_sub)]{
            let got=b.path().join(rel).metadata().unwrap();
            assert_eq!((got.mode()&0o777,got.mtime(),got.mtime_nsec()),(want.mode()&0o777,want.mtime(),want.mtime_nsec()));
        }
    }

    #[test]
    fn exhausted_suffixes_and_source_replacement_after_confirmation_fail_closed(){
        let (a,b)=distinct();
        std::fs::write(a.path().join("x"),b"selected").unwrap();
        std::fs::write(b.path().join("x"),b"occupied").unwrap();
        for i in 1..=MAX_KEEP_BOTH{std::fs::write(b.path().join(keep_both_name(OsStr::new("x"),i).unwrap()),b"occupied").unwrap();}
        let (from,to)=(endpoint(a.path()),endpoint(b.path()));
        let clip=Clipboard{endpoint:from.clone(),sources:vec![source(&from,"x")],cut:false};
        let r=copy_batch_with_conflicts(&clip,&to,&Progress::default(),|_,_|Ok(Some(ConflictChoice::KeepBoth)));
        assert_eq!((r.copied,r.failure),(0,Some(Outcome::NameExhausted.into())));
        assert_eq!(std::fs::read(a.path().join("x")).unwrap(),b"selected");
        std::fs::remove_file(b.path().join("x copy")).unwrap();
        let r=copy_batch_with_conflicts(&clip,&to,&Progress::default(),|_,_|{
            std::fs::rename(a.path().join("x"),a.path().join("original")).unwrap();
            std::fs::write(a.path().join("x"),b"replacement").unwrap();
            Ok(Some(ConflictChoice::KeepBoth))
        });
        assert_eq!((r.copied,r.failure),(0,Some(Outcome::SourceChanged.into())));
        assert!(!b.path().join("x copy").exists());
        assert_eq!(std::fs::read(a.path().join("original")).unwrap(),b"selected");
        assert_eq!(std::fs::read(a.path().join("x")).unwrap(),b"replacement");
        assert_eq!(std::fs::read(b.path().join("x")).unwrap(),b"occupied");
    }

    #[test]
    fn raw_keep_both_name_ignores_occupied_symlink_and_revalidates_parent(){
        use std::os::unix::ffi::OsStringExt;
        let (a,b)=distinct();
        let raw=OsString::from_vec(b"x\xff.bin".to_vec());
        std::fs::write(a.path().join(&raw),b"raw path bytes").unwrap();
        let dest=b.path().join("parent");
        std::fs::create_dir(&dest).unwrap();
        std::fs::write(b.path().join("protected"),b"unrelated file").unwrap();
        std::os::unix::fs::symlink("../protected",dest.join(&raw)).unwrap();
        let (from,to)=(endpoint(a.path()),endpoint(&dest));
        let src=Source::in_directory(from.directory(),raw.clone(),&std::fs::symlink_metadata(a.path().join(&raw)).unwrap()).unwrap();
        let clip=Clipboard{endpoint:from,sources:vec![src],cut:false};
        let r=copy_batch_with_conflicts(&clip,&to,&Progress::default(),|_,_|Ok(Some(ConflictChoice::KeepBoth)));
        let renamed=OsString::from_vec(b"x\xff copy.bin".to_vec());
        assert_eq!((r.copied,r.kept_both,r.failure),(1,1,None));
        assert_eq!(std::fs::read(dest.join(&renamed)).unwrap(),b"raw path bytes");
        assert_eq!(std::fs::read_link(dest.join(&raw)).unwrap(),PathBuf::from("../protected"));
        assert_eq!(std::fs::read(b.path().join("protected")).unwrap(),b"unrelated file");
        // A stale menu cannot use the newly substituted target directory.
        let r=copy_batch_with_conflicts(&clip,&to,&Progress::default(),|_,_|{
            std::fs::rename(&dest,b.path().join("old")).unwrap();
            std::fs::create_dir(&dest).unwrap();
            Ok(Some(ConflictChoice::KeepBoth))
        });
        assert_eq!((r.copied,r.failure),(0,Some(Outcome::DirectoryChanged.into())));
        assert_eq!(std::fs::read_dir(&dest).unwrap().count(),0);
        assert_eq!(std::fs::read(b.path().join("old").join(&renamed)).unwrap(),b"raw path bytes");
        assert_eq!(std::fs::read(a.path().join(&raw)).unwrap(),b"raw path bytes");
    }

    #[test]
    fn interactive_worker_accepts_only_current_conflict_and_cancel_unblocks(){
        let (a,b)=distinct();
        for name in ["a","b"]{std::fs::write(a.path().join(name),b"source").unwrap();std::fs::write(b.path().join(name),b"occupied").unwrap();}
        let (from,to)=(endpoint(a.path()),endpoint(b.path()));
        let clip=Clipboard{endpoint:from.clone(),sources:vec![source(&from,"a"),source(&from,"b")],cut:false};
        let mut worker=Worker::start().unwrap();
        fn conflict(worker:&mut Worker)->Conflict{
            let until=Instant::now()+Duration::from_secs(5);
            loop{
                if let Some(c)=worker.take_conflict(){return c;}
                assert!(worker.take().is_none(),"unexpected early result");
                assert!(Instant::now()<until,"worker did not surface conflict");
                thread::sleep(Duration::from_millis(5));
            }
        }
        fn final_result(worker:&mut Worker)->ResultSummary{
            let until=Instant::now()+Duration::from_secs(5);
            loop{
                if let Some(r)=worker.take(){return r;}
                assert!(Instant::now()<until,"worker remained blocked");
                thread::sleep(Duration::from_millis(5));
            }
        }
        assert!(worker.request_interactive(clip.clone(),to.clone()));
        let first=conflict(&mut worker);
        assert_eq!((first.position,first.name.as_os_str()),(1,OsStr::new("a")));
        assert!(!worker.request_interactive(clip.clone(),to.clone()));
        assert!(!worker.resolve(first.id+1,ConflictChoice::KeepBoth));
        assert!(worker.resolve(first.id,ConflictChoice::KeepBoth));
        assert!(!worker.resolve(first.id,ConflictChoice::Skip));
        let second=conflict(&mut worker);
        assert_eq!(second.position,2);
        assert_ne!(second.id,first.id);
        assert!(!worker.resolve(first.id,ConflictChoice::Stop));
        worker.cancel();
        let r=final_result(&mut worker);
        assert_eq!((r.copied,r.kept_both,r.skipped,r.failure),(1,1,0,Some(Failure::Cancelled)));
        assert_eq!(std::fs::read(b.path().join("a copy")).unwrap(),b"source");
        assert_eq!(std::fs::read(b.path().join("a")).unwrap(),b"occupied");
        assert_eq!(std::fs::read(b.path().join("b")).unwrap(),b"occupied");
        assert!(worker.request_interactive(clip,to));
        let third=conflict(&mut worker);
        assert!(worker.resolve(third.id,ConflictChoice::Skip));
        let fourth=conflict(&mut worker);
        assert!(worker.resolve(fourth.id,ConflictChoice::Skip));
        let r=final_result(&mut worker);
        assert_eq!((r.copied,r.skipped,r.failure),(0,2,None));
    }

    #[test]
    fn real_permission_failure_leaves_source_and_destination_unchanged() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 { return; }
        let (a,b)=distinct();
        std::fs::write(a.path().join("item"),b"keep original").unwrap();
        let (from,to)=(endpoint(a.path()),endpoint(b.path()));
        std::fs::set_permissions(b.path(),std::fs::Permissions::from_mode(0o500)).unwrap();
        let result=copy_one(&from,&source(&from,"item"),&to,&Progress::default(),||{});
        std::fs::set_permissions(b.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(result,Err(Outcome::PermissionDenied.into()));
        assert_eq!(std::fs::read_dir(b.path()).unwrap().count(),0);
        assert_eq!(std::fs::read(a.path().join("item")).unwrap(),b"keep original");
        assert_eq!(write_failure(io::Error::from_raw_os_error(libc::ENOSPC)),Failure::NoSpace);
    }

    #[test]
    fn replaced_destination_directory_is_never_used() {
        let (a,b)=distinct();
        std::fs::write(a.path().join("item"),b"original").unwrap();
        let dest=b.path().join("target");
        std::fs::create_dir(&dest).unwrap();
        let (from,to)=(endpoint(a.path()),endpoint(&dest));
        let p=Progress::default();
        assert_eq!(copy_one(&from,&source(&from,"item"),&to,&p,|| {
            std::fs::rename(&dest,b.path().join("old")).unwrap();
            std::fs::create_dir(&dest).unwrap();
        }),Err(Outcome::DirectoryChanged.into()));
        assert_eq!(std::fs::read_dir(&dest).unwrap().count(),0);
        assert_eq!(std::fs::read_dir(b.path().join("old")).unwrap().count(),0);
        assert_eq!(std::fs::read(a.path().join("item")).unwrap(),b"original");
    }

    #[test]
    fn mutation_collision_cancellation_and_links_never_publish_partial() {
        let (a,b)=distinct();
        std::fs::write(a.path().join("a"),b"original").unwrap();
        let (from,to)=(endpoint(a.path()),endpoint(b.path()));
        let selected=source(&from,"a");
        let p=Progress::default();
        assert_eq!(copy_one(&from,&selected,&to,&p,||{std::fs::write(a.path().join("a"),b"changed!").unwrap();}),Err(Outcome::SourceChanged.into()));
        assert!(!b.path().join("a").exists());
        assert_eq!(std::fs::read_dir(b.path()).unwrap().count(),0);
        let selected=source(&from,"a");
        assert_eq!(copy_one(&from,&selected,&to,&p,||{std::fs::write(b.path().join("a"),b"occupied").unwrap();}),Err(Outcome::AlreadyExists.into()));
        assert_eq!(std::fs::read(b.path().join("a")).unwrap(),b"occupied");
        std::fs::remove_file(b.path().join("a")).unwrap();
        assert_eq!(copy_one(&from,&selected,&to,&p,||p.cancel.store(true,Ordering::Release)),Err(Failure::Cancelled));
        assert_eq!(std::fs::read_dir(b.path()).unwrap().count(),0);
        p.cancel.store(false,Ordering::Release);
        std::fs::create_dir(a.path().join("folder")).unwrap();
        std::fs::write(a.path().join("folder/regular"),b"data").unwrap();
        std::os::unix::fs::symlink("/etc/passwd",a.path().join("folder/link")).unwrap();
        assert!(copy_one(&from,&source(&from,"folder"),&to,&p,||{}).is_err());
        assert!(!b.path().join("folder").exists());
        assert_eq!(std::fs::read(a.path().join("a")).unwrap(),b"changed!");
    }
}
