//! Verified folder moves. Source trees are quarantined atomically before
//! any source unlink. Once cleanup begins, a partially removed original is
//! never automatically restored over an original pathname; the durable
//! full destination and visible recovery journal are retained.
use super::*;

#[derive(Clone)]
struct Node {
    stamp: FileStamp,
    metadata: OrdinaryMetadata,
    digest: Option<[u8;32]>,
}
type Tree = BTreeMap<Vec<OsString>, Node>;

fn folder(stamp: FileStamp) -> bool {stamp.mode_type==libc::S_IFDIR}
fn scan_tree(pin:&File, path:&mut Vec<OsString>, tree:&mut Tree, p:&Progress, source:bool)->Result<(),Failure> {
    p.check()?;
    if tree.len()>=MAX_NODES || path.len()>MAX_DEPTH {return Err(Outcome::Refused.into());}
    let before=stamp(pin)?;
    let is_dir=folder(before);
    let fd=read_pin(pin)?;
    let metadata=OrdinaryMetadata::inspect_kind(&fd,is_dir)?;
    // Directory removal requires an owner-readable, searchable, writable
    // tree. Refuse shared writable source nodes and privilege bits.
    if source && (metadata.mode&0o022!=0 || if is_dir {metadata.mode&0o700!=0o700} else {metadata.mode&0o400==0}) {
        return Err(Outcome::Unsupported.into());
    }
    let _lock=lock_file(&fd)?;
    let digest=if is_dir {None} else {Some(digest_exact(pin,before,p)?)};
    tree.insert(path.clone(),Node{stamp:before,metadata,digest});
    if is_dir {
        for key in names(pin)? {
            if key.as_bytes().starts_with(b"Veyra Move Recovery-") {return Err(Outcome::Refused.into());}
            let child=confined(pin,&key,libc::O_PATH,0)?;
            path.push(key);
            scan_tree(&child,path,tree,p,source)?;
            path.pop();
        }
    }
    if stamp(pin)?!=before {return Err(Outcome::SourceChanged.into());}
    Ok(())
}
fn tree(pin:&File,p:&Progress,source:bool)->Result<Tree,Failure>{
    let mut result=Tree::new();scan_tree(pin,&mut vec![],&mut result,p,source)?;Ok(result)
}
fn same_meta(a:&OrdinaryMetadata,b:&OrdinaryMetadata)->bool{
    a.uid==b.uid && a.gid==b.gid && a.mode==b.mode && a.mtime==b.mtime && a.mtime_ns==b.mtime_ns
}
fn same_source(expected:&Tree,current:&Tree,renamed:bool)->bool{
    expected.len()==current.len() && expected.iter().all(|(path,e)|current.get(path).is_some_and(|n|
        (if renamed && path.is_empty(){same_after_rename(e.stamp,n.stamp)}else{e.stamp==n.stamp})
        && same_meta(&e.metadata,&n.metadata) && e.digest==n.digest))
}
fn same_content(expected:&Tree,current:&Tree,meta:bool)->bool{
    expected.len()==current.len() && expected.iter().all(|(path,e)|current.get(path).is_some_and(|n|
        e.stamp.mode_type==n.stamp.mode_type && (!meta || same_meta(&e.metadata,&n.metadata))
        && e.digest==n.digest && (folder(e.stamp)||e.stamp.len==n.stamp.len)))
}
fn tree_digest(tree:&Tree)->[u8;32] {
    let mut hash=Sha256::new();
    for (path,node) in tree {
        hash.update((path.len() as u64).to_le_bytes());
        for part in path {hash.update((part.as_bytes().len() as u64).to_le_bytes());hash.update(part.as_bytes());}
        hash.update(node.stamp.mode_type.to_le_bytes());
        hash.update(node.metadata.mode.to_le_bytes());
        hash.update(node.metadata.uid.to_le_bytes());hash.update(node.metadata.gid.to_le_bytes());
        hash.update(node.metadata.mtime.to_le_bytes());hash.update(node.metadata.mtime_ns.to_le_bytes());
        if let Some(digest)=node.digest{hash.update(node.stamp.len.to_le_bytes());hash.update(digest);}
    }
    hash.finalize().into()
}
pub(super) fn preflight(from:&Endpoint,to:&Endpoint,pin:&File,p:&Progress)->Result<(),Failure>{
    // Bind aliases and same-device moves need a different atomic path. Never
    // allow a cross-transfer folder destination anywhere on the source fs.
    if from.mount==to.mount || from.directory.identity.dev==to.directory.identity.dev {
        return Err(Outcome::Refused.into());
    }
    tree(pin,p,true)?;
    Ok(())
}
fn node_at(root:&File,path:&[OsString],manifest:&Tree,strict:bool)->Result<File,Outcome>{
    let mut fd=root.try_clone().map_err(|e|status(&e))?;
    for i in 0..=path.len(){
        let expected=manifest.get(&path[..i]).ok_or(Outcome::NeedsVerification)?.stamp;
        if i>0{fd=confined(&fd,&path[i-1],libc::O_PATH,0)?;}
        let actual=stamp(&fd)?;
        if actual.identity!=expected.identity || actual.mode_type!=expected.mode_type || actual.mode!=expected.mode
            || (strict && actual!=expected) {
            return Err(Outcome::SourceChanged);
        }
    }
    Ok(fd)
}
fn preserve_tree(root:&File,src:&Tree,dest:&Tree,p:&Progress)->Result<(),Failure>{
    // Postorder keeps directory mtime stable once descendants are complete.
    for (path,node) in src.iter().rev(){
        p.check()?;
        let fd=node_at(root,path,dest,false)?;
        let fd=read_pin(&fd)?;
        node.metadata.preserve_kind(&fd,folder(node.stamp))?;
        if !folder(node.stamp) && digest_exact(&fd,stamp(&fd)?,p)?!=node.digest.ok_or(Outcome::NeedsVerification)? {
            return Err(Outcome::NeedsVerification.into());
        }
    }
    Ok(())
}
pub(super) fn move_folder(from:&Endpoint,source:&Source,to:&Endpoint,p:&Progress,
    after_copy:impl FnOnce(),after_quarantine:impl FnOnce(),after_first_remove:impl FnOnce())->MoveItem {
    move_folder_named(from,source,to,source.key(),p,after_copy,after_quarantine,after_first_remove)
}
pub(super) fn move_folder_named(from:&Endpoint,source:&Source,to:&Endpoint,destination:&OsStr,p:&Progress,
    after_copy:impl FnOnce(),after_quarantine:impl FnOnce(),after_first_remove:impl FnOnce())->MoveItem {
    let mut item=MoveItem::new();
    if let Err(e)=inner(from,source,to,destination,p,&mut item,after_copy,after_quarantine,after_first_remove){item.failure=Some(e);}
    item
}
fn inner(from:&Endpoint,source:&Source,to:&Endpoint,destination:&OsStr,p:&Progress,item:&mut MoveItem,
    after_copy:impl FnOnce(),after_quarantine:impl FnOnce(),after_first_remove:impl FnOnce())->Result<(),Failure>{
    p.check()?;
    if !source.can_copy_folder() || !source.can_drag() || source.parent!=from.directory.identity
        || source.key().as_bytes().starts_with(b"Veyra Move Recovery-"){
        return Err(Outcome::Refused.into());
    }
    let parent=from.pin(true)?;
    check_directory_access(&parent)?;
    check_directory_access(&to.pin(true)?)?;
    let src=expected_at(&parent,source.key(),source.stamp)?;
    if from.mount==to.mount || parent.metadata().map_err(|e|status(&e))?.dev()==to.pin(true)?.metadata().map_err(|e|status(&e))?.dev(){
        return Err(Outcome::Refused.into());
    }
    let expected=tree(&src,p,true)?;
    let receipt=copy_one_receipt(from,source,to,destination,p,||{})?;
    item.copied=true;
    after_copy();
    let dest=expected_at(&to.pin(true)?,destination,receipt.published)?;
    let staged=tree(&dest,p,false)?;
    if !same_content(&expected,&staged,false) || !same_source(&expected,&tree(&expected_at(&from.pin(true)?,source.key(),source.stamp)?,p,true)?,false){
        return Err(Outcome::SourceChanged.into());
    }
    preserve_tree(&dest,&expected,&staged,p)?;
    sync_dir(&to.pin(true)?)?;
    let published=tree(&dest,p,false)?;
    if !same_content(&expected,&published,true) {return Err(Outcome::NeedsVerification.into());}
    let published_stamp=published.get(&vec![]).ok_or(Outcome::NeedsVerification)?.stamp;
    let recovery=match Recovery::create(from,to,source,destination,tree_digest(&expected)){
        Ok(r)=>r,Err((e,path))=>{item.recovery=path;return Err(e);}
    };
    let isolate=(||->Result<(),Failure>{
        p.check()?;
        recovery.verified()?;
        let original=from.pin(true)?;
        if !same_source(&expected,&tree(&expected_at(&original,source.key(),source.stamp)?,p,true)?,false)
            || !same_source(&published,&tree(&expected_at(&to.pin(true)?,destination,published_stamp)?,p,false)?,false) {
            return Err(Outcome::SourceChanged.into());
        }
        let key=component(source.key())?;
        p.check()?;
        rename_no_replace_between(&original,&key,recovery.original()?,&key)?;
        Ok(())
    })();
    if let Err(e)=isolate{
        if !recovery.cleanup_empty(){item.recovery=Some(recovery.visible_path());}
        return Err(e);
    }
    item.recovery=Some(recovery.visible_path());
    let ready=(||->Result<Tree,Failure>{
        let saved=identity_at(recovery.original()?,source.key(),source.stamp.identity,true)?;
        sync_dir(recovery.original()?)?;
        sync_dir(&from.pin(true)?)?;
        after_quarantine();
        let saved_tree=tree(&saved,p,true)?;
        if !same_source(&expected,&saved_tree,true) ||
            !same_source(&published,&tree(&expected_at(&to.pin(true)?,destination,published_stamp)?,p,false)?,false){
            return Err(Outcome::SourceChanged.into());
        }
        recovery.verified()?;
        p.check()?;
        Ok(saved_tree)
    })();
    let saved_tree=match ready{
        Ok(t)=>t,
        Err(e)=>{
            if recovery.restore_expected(from,source).is_ok(){
                if recovery.cleanup_empty(){item.recovery=None;}
                return Err(e);
            }
            return Err(Failure::RecoveryRequired);
        }
    };
    let mut removed=0usize;
    let mut hook=Some(after_first_remove);
    let cleanup=(||->Result<(),Failure>{
        let saved_stamp=saved_tree.get(&vec![]).ok_or(Outcome::NeedsVerification)?.stamp;
        let saved=expected_at(recovery.original()?,source.key(),saved_stamp)?;
        // Reverse lexical ordering guarantees all children precede parent.
        for (path,node) in saved_tree.iter().rev(){
            p.check()?;
            recovery.verified()?;
            let _=from.pin(true)?;
            let quarantine=identity_at(recovery.original()?,source.key(),saved_stamp.identity,true)?;
            if stamp(&quarantine)?.mode!=saved_stamp.mode {return Err(Outcome::SourceChanged.into());}
            let dest=expected_at(&to.pin(true)?,destination,published_stamp)?;
            let dst=node_at(&dest,path,&published,true)?;
            let src=node_at(&saved,path,&saved_tree,false)?;
            let is_dir=folder(node.stamp);
            let sfd=read_pin(&src)?;
            let dfd=read_pin(&dst)?;
            let _source_guard=lock_file(&sfd)?;
            let _dest_guard=lock_file(&dfd)?;
            if !same_meta(&node.metadata,&OrdinaryMetadata::inspect_kind(&dfd,is_dir)?){
                return Err(Outcome::NeedsVerification.into());
            }
            if is_dir {
                // Own child unlinks update directory ctime/mtime. No unknown
                // entry is ever recursively purged. rmdir only empty dirs.
                let m=OrdinaryMetadata::inspect_kind(&sfd,true)?;
                if m.uid!=node.metadata.uid || m.gid!=node.metadata.gid || m.mode!=node.metadata.mode || !names(&src)?.is_empty(){
                    return Err(Outcome::SourceChanged.into());
                }
            } else {
                if stamp(&src)?!=node.stamp || !node.metadata.matches(&sfd)?
                    || digest_exact(&src,node.stamp,p)?!=node.digest.ok_or(Outcome::NeedsVerification)?
                    || digest_exact(&dst,stamp(&dst)?,p)?!=node.digest.ok_or(Outcome::NeedsVerification)? {
                    return Err(Outcome::SourceChanged.into());
                }
            }
            let (parent,key)=if let Some((key,parents))=path.split_last(){
                (node_at(&saved,parents,&saved_tree,false)?,key.as_os_str())
            } else {(recovery.original()?.try_clone().map_err(|e|status(&e))?,source.key())};
            p.check()?;
            // Re-open exact names and stamps at destructive boundary.
            let now=confined(&parent,key,libc::O_PATH,0)?;
            if stamp(&now)?!=stamp(&src)? || stamp(&dst)?!=published.get(path).ok_or(Outcome::NeedsVerification)?.stamp {return Err(Outcome::SourceChanged.into());}
            unlink_exact(&parent,key,node.stamp.identity,is_dir)?;
            removed+=1;
            sync_dir(&parent)?;
            if let Some(f)=hook.take(){f();}
        }
        sync_dir(&from.pin(true)?)?;
        // Retain the recovery record if any destination node changed while
        // source cleanup ran. A completed move is only reported if the full
        // published manifest can still be observed at the end.
        if !same_source(&published,&tree(&expected_at(&to.pin(true)?,destination,published_stamp)?,p,false)?,false) {
            return Err(Outcome::NeedsVerification.into());
        }
        Ok(())
    })();
    if let Err(e)=cleanup{
        if removed==0 && recovery.restore_expected(from,source).is_ok(){
            if recovery.cleanup_empty(){item.recovery=None;}
            return Err(e);
        }
        // A partial quarantine is not a whole original; do not restore it
        // under the original name. Journal and full destination survive.
        return Err(Failure::RecoveryRequired);
    }
    item.moved=true;
    if recovery.cleanup_empty(){item.recovery=None;}
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{ffi::OsStringExt,fs::PermissionsExt};
    fn endpoint(path:&Path)->Endpoint{
        Endpoint::observe(Directory::inspect(path.to_owned(),vec![]).unwrap(),None).unwrap()
    }
    fn selected(ep:&Endpoint)->Source{
        Source::in_directory(ep.directory(),"Folder".into(),&std::fs::symlink_metadata(ep.path().join("Folder")).unwrap()).unwrap()
    }
    fn data(path:&Path){
        std::fs::create_dir_all(path.join("Folder/sub/empty")).unwrap();
        std::fs::write(path.join("Folder/a"),b"folder test exact bytes").unwrap();
        std::fs::write(path.join("Folder/sub").join(OsString::from_vec(b"raw-\xff".to_vec())),b"raw fixture").unwrap();
        for (rel,mode) in [("Folder",0o750),("Folder/sub",0o700),("Folder/sub/empty",0o711),("Folder/a",0o640)]{
            // Empty dir must be searchable, readable and writable to move.
            std::fs::set_permissions(path.join(rel),std::fs::Permissions::from_mode(mode)).unwrap();
        }
    }
    fn setup()->(tempfile::TempDir,tempfile::TempDir,Endpoint,Endpoint){
        let a=tempfile::tempdir_in("/tmp").unwrap();let b=tempfile::tempdir_in("/dev/shm").unwrap();
        data(a.path());let from=endpoint(a.path());let to=endpoint(b.path());assert_ne!(from.mount,to.mount);
        (a,b,from,to)
    }
    fn assert_full(root:&Path){
        assert_eq!(std::fs::read(root.join("Folder/a")).unwrap(),b"folder test exact bytes");
        assert_eq!(std::fs::read(root.join("Folder/sub").join(OsString::from_vec(b"raw-\xff".to_vec()))).unwrap(),b"raw fixture");
        assert!(root.join("Folder/sub/empty").is_dir());
    }
    #[test]
    fn full_nested_tree_move_on_distinct_mounts_keeps_data_and_mode_mtime(){
        let (a,b,from,to)=setup();
        let original=tree(&expected_at(&from.pin(true).unwrap(),OsStr::new("Folder"),selected(&from).stamp).unwrap(),&Progress::default(),true).unwrap();
        let report=copy_batch(&Clipboard{endpoint:from.clone(),sources:vec![selected(&from)],cut:true},&to,&Progress::default());
        assert!(report.failure.is_none(),"{report:?}");
        assert_eq!((report.copied,report.moved),(1,1));assert!(report.recovery.is_none());
        assert!(!a.path().join("Folder").exists());assert_eq!(std::fs::read_dir(a.path()).unwrap().count(),0);
        assert_full(b.path());
        let dst=confined(&to.pin(true).unwrap(),OsStr::new("Folder"),libc::O_PATH,0).unwrap();
        let result=tree(&dst,&Progress::default(),false).unwrap();assert!(same_content(&original,&result,true));
    }
    #[test]
    fn collide_no_overwrite_or_source_deletion(){
        let (a,b,from,to)=setup();
        std::fs::create_dir(b.path().join("Folder")).unwrap();
        std::fs::write(b.path().join("Folder/occupant"),b"keep target").unwrap();
        let report=copy_batch(&Clipboard{endpoint:from.clone(),sources:vec![selected(&from)],cut:true},&to,&Progress::default());
        assert_eq!(report.failure,Some(Outcome::AlreadyExists.into()));assert_eq!((report.copied,report.moved),(0,0));
        assert_full(a.path());assert_eq!(std::fs::read(b.path().join("Folder/occupant")).unwrap(),b"keep target");
    }
    #[test]
    fn reject_link_special_xattr_and_locked_nodes_before_copy(){
        let (a,b,from,to)=setup();
        let check=||{
            let report=copy_batch(&Clipboard{endpoint:from.clone(),sources:vec![selected(&from)],cut:true},&to,&Progress::default());
            assert!(report.failure.is_some(),"{report:?}");assert_eq!((report.copied,report.moved),(0,0));
            assert_full(a.path());assert_eq!(std::fs::read_dir(b.path()).unwrap().count(),0);
        };
        std::os::unix::fs::symlink("a",a.path().join("Folder/link")).unwrap();check();std::fs::remove_file(a.path().join("Folder/link")).unwrap();
        std::fs::hard_link(a.path().join("Folder/a"),a.path().join("Folder/alias")).unwrap();check();std::fs::remove_file(a.path().join("Folder/alias")).unwrap();
        let path=std::ffi::CString::new(a.path().join("Folder/fifo").as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe{libc::mkfifo(path.as_ptr(),0o600)},0);check();std::fs::remove_file(a.path().join("Folder/fifo")).unwrap();
        let fd=File::open(a.path().join("Folder/a")).unwrap();let held=lock_file(&fd).unwrap();check();drop(held);drop(fd);
        let fd=File::open(a.path().join("Folder/sub")).unwrap();
        let v=b"metadata";
        if unsafe{libc::fsetxattr(fd.as_raw_fd(),c"user.veyra_test".as_ptr(),v.as_ptr().cast(),v.len(),0)}==0 {
            check();
            assert_eq!(unsafe{libc::fremovexattr(fd.as_raw_fd(),c"user.veyra_test".as_ptr())},0);
        }
    }
    #[test]
    fn changed_published_child_before_quarantine_keeps_complete_source(){
        let (a,b,from,to)=setup();
        let report=move_folder(&from,&selected(&from),&to,&Progress::default(),||{
            std::fs::write(b.path().join("Folder/a"),b"modified").unwrap();
        },||{},||{});
        assert!(report.copied && !report.moved && report.failure.is_some());
        assert_full(a.path());assert!(report.recovery.is_none());
    }
    #[test]
    fn cancel_after_quarantine_restores_whole_original(){
        let (a,b,from,to)=setup();let p=Progress::default();
        let report=move_folder(&from,&selected(&from),&to,&p,||{},||{
            assert!(!a.path().join("Folder").exists());p.cancel.store(true,Ordering::Release);
        },||{});
        assert!(report.copied && !report.moved);
        assert_eq!(report.failure,Some(Failure::Cancelled));assert!(report.recovery.is_none());
        assert_full(a.path());assert_full(b.path());
    }
    #[test]
    fn cancelled_cleanup_preserves_partial_quarantine_and_full_destination(){
        let (a,b,from,to)=setup();let p=Progress::default();
        let report=move_folder(&from,&selected(&from),&to,&p,||{},||{},||{
            p.cancel.store(true,Ordering::Release);
        });
        assert!(report.copied && !report.moved);
        assert_eq!(report.failure,Some(Failure::RecoveryRequired));
        let recovery=report.recovery.expect("visible recovery");
        assert!(!a.path().join("Folder").exists());assert_full(b.path());
        assert!(recovery.join("original/Folder/a").is_file());
        assert!(std::fs::read_to_string(recovery.join("RECOVERY.txt")).unwrap().contains("quarantined tree may be partial"));
    }
    #[test]
    fn original_replaced_before_rollback_never_overwrites(){
        let (a,b,from,to)=setup();let p=Progress::default();
        let report=move_folder(&from,&selected(&from),&to,&p,||{},||{
            std::fs::write(a.path().join("Folder"),b"replacement").unwrap();p.cancel.store(true,Ordering::Release);
        },||{});
        assert_eq!(report.failure,Some(Failure::RecoveryRequired));
        assert_eq!(std::fs::read(a.path().join("Folder")).unwrap(),b"replacement");
        assert_full(&report.recovery.unwrap().join("original"));assert_full(b.path());
    }
    #[test]
    fn process_death_mid_cleanup_leaves_full_destination_and_journal(){
        let (a,b,_,_)=setup();
        let status=std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact","file_operations::volume_transfer::volume_move::folder_move::tests::folder_crash_child","--ignored"])
            .env("VEYRA_TEST_FOLDER_FROM",a.path()).env("VEYRA_TEST_FOLDER_TO",b.path()).status().unwrap();
        assert_eq!(status.code(),Some(78));
        assert_full(b.path());assert!(!a.path().join("Folder").exists());
        let rec=std::fs::read_dir(a.path()).unwrap().next().unwrap().unwrap().path();
        assert!(rec.join("original/Folder/a").is_file());assert!(rec.join("RECOVERY.txt").is_file());
    }
    #[test]
    #[ignore="only launched by isolated folder crash recovery test"]
    fn folder_crash_child(){
        let Some(a)=std::env::var_os("VEYRA_TEST_FOLDER_FROM").map(PathBuf::from) else{return;};
        let Some(b)=std::env::var_os("VEYRA_TEST_FOLDER_TO").map(PathBuf::from) else{return;};
        if a.parent()!=Some(Path::new("/tmp")) || b.parent()!=Some(Path::new("/dev/shm"))
            || !a.file_name().is_some_and(|s|s.as_bytes().starts_with(b".tmp"))
            || !b.file_name().is_some_and(|s|s.as_bytes().starts_with(b".tmp"))
            || std::fs::read(a.join("Folder/a")).ok().as_deref()!=Some(b"folder test exact bytes") {return;}
        let from=endpoint(&a);let to=endpoint(&b);
        let r=move_folder(&from,&selected(&from),&to,&Progress::default(),||{},||{},||std::process::exit(78));
        panic!("crash hook not reached: {:?}",r.failure);
    }
}
