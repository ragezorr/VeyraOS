//! Fixed, installed document handlers for Files. Registry records are capability
//! evidence only; their Exec strings, user desktop files and host associations
//! are never interpreted by this chooser.
use super::{OpenStatus, child, prohibited_type, single_component, content_type, gio_query,
    run_command, safe_header, pin_scoped, ScopedRoot, ScopedIdentity, DEADLINE};
use std::{collections::BTreeMap, ffi::{CStr,CString,OsString}, fs::{self,File,Metadata}, io::{self,Read,Write},
    os::{fd::{AsRawFd,FromRawFd},unix::{ffi::OsStrExt,fs::MetadataExt}},
    path::{Component,Path,PathBuf}, process::{Command,Stdio}, thread, time::{Duration,Instant}};
const MAX_DESKTOP:u64=96*1024;
const MAX_STORE:u64=16*1024;
const MAX_PREFS:usize=128;
const HEADER:&str="VEYRA-FILES-HANDLERS-1";
const DATA:&CStr=c"open-with.v1";
const LOCK:&CStr=c"open-with.lock";

#[derive(Debug,Clone,Copy,PartialEq,Eq,PartialOrd,Ord)]
pub enum AppId { Kate,KWrite,Gwenview,Okular,Ark,Mpv,Mousepad,Ristretto,Zathura,FileRoller }
impl AppId {
    const ALL:[Self;10]=[Self::Kate,Self::KWrite,Self::Gwenview,Self::Okular,Self::Ark,Self::Mpv,Self::Mousepad,Self::Ristretto,Self::Zathura,Self::FileRoller];
    pub const fn label(self)->&'static str {match self {Self::Kate=>"Kate",Self::KWrite=>"KWrite",Self::Gwenview=>"Gwenview",Self::Okular=>"Okular",Self::Ark=>"Ark",Self::Mpv=>"mpv",Self::Mousepad=>"Mousepad",Self::Ristretto=>"Ristretto",Self::Zathura=>"Zathura",Self::FileRoller=>"File Roller"}}
    fn parse(s:&str)->Option<Self>{Self::ALL.into_iter().find(|a|a.label()==s)}
    fn executable(self)->&'static str{match self{
        Self::Kate=>"/usr/bin/kate",Self::KWrite=>"/usr/bin/kwrite",Self::Gwenview=>"/usr/bin/gwenview",
        Self::Okular=>"/usr/bin/okular",Self::Ark=>"/usr/bin/ark",Self::Mpv=>"/usr/bin/mpv",
        Self::Mousepad=>"/usr/bin/mousepad",Self::Ristretto=>"/usr/bin/ristretto",
        Self::Zathura=>"/usr/bin/zathura",Self::FileRoller=>"/usr/bin/file-roller",
    }}
    fn records(self)->&'static [&'static str]{match self{
        Self::Kate=>&["org.kde.kate.desktop"],Self::KWrite=>&["org.kde.kwrite.desktop"],
        Self::Gwenview=>&["org.kde.gwenview.desktop"],
        Self::Okular=>&["org.kde.okular.desktop","okularApplication_pdf.desktop","okularApplication_txt.desktop",
            "okularApplication_tiff.desktop","okularApplication_kimgio.desktop","okularApplication_djvu.desktop",
            "okularApplication_epub.desktop","okularApplication_md.desktop","okularApplication_mobi.desktop",
            "okularApplication_comicbook.desktop","okularApplication_fb.desktop","okularApplication_xps.desktop"],
        Self::Ark=>&["org.kde.ark.desktop"],Self::Mpv=>&["mpv.desktop"],
        Self::Mousepad=>&["org.xfce.mousepad.desktop"],Self::Ristretto=>&["org.xfce.ristretto.desktop"],
        Self::Zathura=>&["org.pwmt.zathura-pdf-poppler.desktop"],
        Self::FileRoller=>&["org.gnome.FileRoller.desktop"],
    }}
    // This fixed policy is narrower than advertised desktop capabilities:
    // no executable launchers, active playlists, disk images or URLs.
    fn permitted(self,mime:&str)->bool{
        if prohibited_type(mime){return false;}
        match self{
            Self::Kate|Self::KWrite|Self::Mousepad=>mime=="text/plain",
            Self::Gwenview|Self::Ristretto=>matches!(mime,"image/png"|"image/jpeg"|"image/gif"|"image/webp"|"image/x-webp"|"image/bmp"|"image/tiff"|"image/avif"|"image/heif"),
            Self::Okular=>matches!(mime,"application/pdf"|"application/epub+zip"|"image/vnd.djvu"|"image/tiff"|"text/plain"|"text/markdown"|"application/x-mobipocket-ebook"|"application/x-cbr"|"application/x-cbz"),
            Self::Ark|Self::FileRoller=>matches!(mime,"application/zip"|"application/x-tar"|"application/gzip"|"application/x-gzip"|"application/x-compressed-tar"|"application/x-bzip2"|"application/x-bzip-compressed-tar"|"application/x-xz"|"application/x-xz-compressed-tar"|"application/x-7z-compressed"|"application/vnd.rar"|"application/x-rar"),
            Self::Zathura=>mime=="application/pdf",
            Self::Mpv=>matches!(mime,"audio/mpeg"|"audio/flac"|"audio/ogg"|"audio/wav"|"audio/x-wav"|"audio/mp4"|"audio/aac"|"audio/x-aac"|"audio/webm"|"video/mp4"|"video/webm"|"video/x-matroska"|"video/quicktime"|"video/ogg"|"video/mpeg"|"video/x-msvideo"),
        }
    }
    fn installed(self,mime:&str)->bool{
        self.permitted(mime)&&trusted_open(Path::new(self.executable()),true).is_some()&&
        (self!=Self::Zathura || trusted_open(Path::new("/usr/lib/zathura/libpdf-poppler.so"),false).is_some())&&
        self.records().iter().any(|record|{
            let path=Path::new("/usr/share/applications").join(record);
            let Some(file)=trusted_open(&path,false)else{return false;};
            let mut bytes=Vec::new();
            file.take(MAX_DESKTOP+1).read_to_end(&mut bytes).is_ok()&&bytes.len() as u64<=MAX_DESKTOP&&record_supports(&bytes,mime)
        })
    }
}
fn trusted(meta:&Metadata,execute:bool)->bool{
    meta.uid()==0 && meta.mode()&0o022==0 && meta.mode()&0o6000==0 &&
    (!execute || meta.is_file() && meta.mode()&0o111!=0)
}
fn trusted_open(path:&Path,execute:bool)->Option<File>{
    let canonical=path.canonicalize().ok()?;
    if !(canonical.starts_with("/usr/bin")||canonical.starts_with("/usr/lib")||canonical.starts_with("/usr/share/applications")){return None;}
    let mut directory=File::open("/").ok()?;
    let mut parts=canonical.components().skip(1).peekable();
    while let Some(Component::Normal(name))=parts.next(){
        if parts.peek().is_none(){
            let file=child(&directory,name,libc::O_RDONLY|libc::O_NONBLOCK).ok()?;
            let meta=file.metadata().ok()?;
            return (meta.is_file()&&trusted(&meta,execute)).then_some(file);
        }
        directory=child(&directory,name,libc::O_PATH|libc::O_DIRECTORY).ok()?;
        if !trusted(&directory.metadata().ok()?,false){return None;}
    }
    None
}
fn record_supports(bytes:&[u8],mime:&str)->bool{
    let Ok(text)=std::str::from_utf8(bytes)else{return false;};
    let mut main=false;
    let mut entered=false;
    let (mut application,mut supported,mut hidden)=(false,false,false);
    let (mut seen_type,mut seen_mime,mut seen_hidden)=(false,false,false);
    for line in text.lines(){
        let line=line.trim();
        if line.starts_with('[') {
            if main{break;}
            if line=="[Desktop Entry]"&&!entered{main=true;entered=true;}
            continue;
        }
        if !main{continue;}
        if let Some(v)=line.strip_prefix("Type="){if seen_type{return false;}seen_type=true;application=v=="Application";}
        if let Some(v)=line.strip_prefix("MimeType="){if seen_mime{return false;}seen_mime=true;supported=v.split(';').any(|m|m==mime);}
        if let Some(v)=line.strip_prefix("Hidden="){if seen_hidden{return false;}seen_hidden=true;hidden=v!="false";}
    }
    application&&supported&&!hidden
}

type Preferences=BTreeMap<String,AppId>;
fn error()->io::Error{io::Error::new(io::ErrorKind::InvalidData,"unsafe handler preference store")}
fn config_path()->Option<PathBuf>{
    std::env::var_os("XDG_CONFIG_HOME").filter(|v|!v.is_empty()).map(PathBuf::from)
        .or_else(||std::env::var_os("HOME").map(|v|PathBuf::from(v).join(".config")))
        .filter(|v|v.is_absolute())
}
fn owner(meta:&Metadata)->bool{meta.uid()==unsafe{libc::geteuid()}}
fn open_at(dir:&File,name:&CStr,flags:i32,mode:u32)->io::Result<File>{
    let fd=unsafe{libc::openat(dir.as_raw_fd(),name.as_ptr(),flags|libc::O_CLOEXEC|libc::O_NOFOLLOW,mode)};
    if fd<0{Err(io::Error::last_os_error())}else{Ok(unsafe{File::from_raw_fd(fd)})}
}
fn open_dir(dir:&File,name:&CStr,create:bool)->io::Result<File>{
    let flags=libc::O_RDONLY|libc::O_DIRECTORY|libc::O_NONBLOCK;
    match open_at(dir,name,flags,0){
        Ok(file)=>Ok(file),
        Err(e) if create&&e.kind()==io::ErrorKind::NotFound=>{
            let meta=dir.metadata()?;
            if !owner(&meta)||meta.mode()&0o022!=0{return Err(error());}
            if unsafe{libc::mkdirat(dir.as_raw_fd(),name.as_ptr(),0o700)}!=0&&io::Error::last_os_error().kind()!=io::ErrorKind::AlreadyExists{return Err(io::Error::last_os_error());}
            open_at(dir,name,flags,0)
        }
        Err(e)=>Err(e)
    }
}
fn preference_dir(path:&Path,create:bool)->io::Result<File>{
    if !path.is_absolute(){return Err(error());}
    let mut dir=File::open("/")?;
    for part in path.components().skip(1){
        let Component::Normal(part)=part else{return Err(error());};
        let name=CString::new(part.as_bytes()).map_err(|_|error())?;
        dir=open_dir(&dir,&name,create)?;
    }
    let meta=dir.metadata()?;
    if !meta.is_dir()||!owner(&meta)||meta.mode()&0o022!=0{return Err(error());}
    let dir=open_dir(&dir,c"veyra-files",create)?;
    let meta=dir.metadata()?;
    if !owner(&meta)||!meta.is_dir()||meta.mode()&0o7777!=0o700{return Err(error());}
    Ok(dir)
}
fn own_file(file:&File)->io::Result<()>{
    let meta=file.metadata()?;
    if meta.is_file()&&owner(&meta)&&meta.mode()&0o7777==0o600&&meta.nlink()==1{Ok(())}else{Err(error())}
}
fn read_dir(dir:&File)->io::Result<Preferences>{
    let file=match open_at(dir,DATA,libc::O_RDONLY|libc::O_NONBLOCK,0){
        Ok(v)=>v,Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(Preferences::new()),Err(e)=>return Err(e),
    };
    own_file(&file)?;
    let mut bytes=Vec::new();
    file.take(MAX_STORE+1).read_to_end(&mut bytes)?;
    if bytes.len() as u64>MAX_STORE{return Err(error());}
    let text=std::str::from_utf8(&bytes).map_err(|_|error())?;
    let mut lines=text.lines();
    if lines.next()!=Some(HEADER){return Err(error());}
    let mut result=Preferences::new();
    for line in lines{
        let (mime,app)=line.split_once(' ').ok_or_else(error)?;
        let app=AppId::parse(app).filter(|id|id.permitted(mime)).ok_or_else(error)?;
        if result.len()>=MAX_PREFS || result.insert(mime.into(),app).is_some(){return Err(error());}
    }
    Ok(result)
}
fn read_at(path:&Path)->io::Result<Preferences>{
    match preference_dir(path,false){Ok(dir)=>read_dir(&dir),Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(Preferences::new()),Err(e)=>Err(e)}
}
struct Lock(File);
impl Drop for Lock{fn drop(&mut self){unsafe{libc::flock(self.0.as_raw_fd(),libc::LOCK_UN);}}}
fn save_at(path:&Path,mime:&str,app:AppId)->io::Result<()>{
    if !app.permitted(mime){return Err(error());}
    let dir=preference_dir(path,true)?;
    let lock=open_at(&dir,LOCK,libc::O_RDWR|libc::O_CREAT|libc::O_NONBLOCK,0o600)?;
    own_file(&lock)?;
    if unsafe{libc::flock(lock.as_raw_fd(),libc::LOCK_EX|libc::LOCK_NB)}!=0{return Err(io::Error::last_os_error());}
    let _lock=Lock(lock);
    let mut map=read_dir(&dir)?;
    map.insert(mime.into(),app);
    if map.len()>MAX_PREFS{return Err(error());}
    let mut nonce=[0;16];
    if unsafe{libc::getrandom(nonce.as_mut_ptr().cast(),nonce.len(),0)}!=nonce.len() as isize{return Err(error());}
    let name=CString::new(format!(".open-with-{:032x}.tmp",u128::from_ne_bytes(nonce))).unwrap();
    let mut file=open_at(&dir,&name,libc::O_WRONLY|libc::O_CREAT|libc::O_EXCL,0o600)?;
    let result=(||{
        own_file(&file)?;
        let mut text=format!("{HEADER}\n");
        use std::fmt::Write as _;
        for (mime,app) in map{let _=writeln!(text,"{mime} {}",app.label());}
        if text.len() as u64>MAX_STORE{return Err(error());}
        file.write_all(text.as_bytes())?;file.sync_all()?;
        read_dir(&dir)?;
        // Revalidate that the private config directory remains our visible path.
        let before=dir.metadata()?;let now=preference_dir(path,false)?.metadata()?;
        if (before.dev(),before.ino())!=(now.dev(),now.ino()){return Err(error());}
        if unsafe{libc::renameat(dir.as_raw_fd(),name.as_ptr(),dir.as_raw_fd(),DATA.as_ptr())}!=0{return Err(io::Error::last_os_error());}
        dir.sync_all()
    })();
    if result.is_err(){unsafe{libc::unlinkat(dir.as_raw_fd(),name.as_ptr(),0);}}
    result
}
pub(super) fn preferred(mime:&str)->Result<Option<AppId>,OpenStatus>{
    let Some(path)=config_path()else{return Ok(None);};
    read_at(&path).map(|map|map.get(mime).copied()).map_err(|_|OpenStatus::Failed)
}

#[derive(Clone)]
pub struct Choices {
    pub mime:String,
    pub apps:Vec<AppId>,
    pub preferred:Option<AppId>,
    scope:ScopedRoot,
    parts:Vec<OsString>,
    observed:ScopedIdentity,
}
fn inspect(scope:&ScopedRoot,parts:&[OsString],observed:ScopedIdentity,deadline:Instant)->Result<(File,PathBuf,String),OpenStatus>{
    if parts.is_empty()||!parts.iter().all(|p|single_component(p)){return Err(OpenStatus::Refused);}
    let pin=pin_scoped(scope,parts,observed)?;
    if !pin.metadata().map_err(|_|OpenStatus::Failed)?.is_file(){return Err(OpenStatus::Refused);}
    safe_header(&pin)?;
    let path=scope.path().join(parts.iter().collect::<PathBuf>());
    let info=run_command(gio_query().args(["info","--attributes=standard::content-type","--"]).arg(&path),deadline)?;
    let mime=content_type(&info).filter(|m|!prohibited_type(m)).ok_or(OpenStatus::Refused)?.to_owned();
    // A GIO content-type query takes a pathname, not an open fd: ensure it
    // still identifies the exact authorized file after probing.
    let current=pin_scoped(scope,parts,observed)?;
    safe_header(&current)?;
    Ok((current,path,mime))
}
pub(super) fn choices(root:PathBuf,parts:Vec<OsString>,observed:ScopedIdentity)->Result<Choices,OpenStatus>{
    let scope=ScopedRoot::new(root)?;
    let (_,_,mime)=inspect(&scope,&parts,observed,Instant::now()+DEADLINE)?;
    let apps=AppId::ALL.into_iter().filter(|id|id.installed(&mime)).collect::<Vec<_>>();
    let preferred=preferred(&mime)?.filter(|id|apps.contains(id));
    Ok(Choices{mime,apps,preferred,scope,parts,observed})
}
fn spawn_installed(app:AppId,path:&Path)->Result<(),OpenStatus>{
    let mut command=Command::new(app.executable());
    match app{
        AppId::Kate=>{command.arg("--new");}
        AppId::Mpv=>{command.args(["--no-config","--no-ytdl","--load-scripts=no","--load-unsafe-playlists=no","--force-window=yes","--demuxer-lavf-o=protocol_whitelist=file"]);}
        _=>{}
    }
    // Absolute verified path cannot act as an option; "--" is supported by
    // the fixed command line parsers. No desktop Exec, terminal or shell.
    command.arg("--").arg(path)
        .env("PATH","/usr/bin").env("QT_QPA_PLATFORM","wayland").env("GDK_BACKEND","wayland")
        .env("SDL_VIDEODRIVER","wayland").env("DBUS_SESSION_BUS_ADDRESS","unix:path=/dev/null")
        .env("XDG_CURRENT_DESKTOP","Veyra").env("XDG_SESSION_TYPE","wayland")
        .env_remove("DISPLAY").env_remove("WAYLAND_SOCKET").env_remove("DBUS_STARTER_ADDRESS")
        .env_remove("DBUS_STARTER_BUS_TYPE").env_remove("LD_PRELOAD").env_remove("LD_LIBRARY_PATH")
        .env_remove("QT_PLUGIN_PATH").env_remove("QT_QPA_PLATFORM_PLUGIN_PATH").env_remove("QT_QPA_PLATFORMTHEME")
        .env_remove("SESSION_MANAGER").env_remove("XAUTHORITY").env_remove("DESKTOP_STARTUP_ID")
        .env_remove("XDG_ACTIVATION_TOKEN").env_remove("VEYRA_FILES_MENU_FD").env_remove("WAYLAND_DEBUG")
        .env_remove("VEYRA_NOTIFICATION_DIR").env_remove("VEYRA_NOTIFICATION_BUS_DIR").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let mut process=command.spawn().map_err(|_|OpenStatus::Failed)?;
    // Detect immediate launch errors, not fictitious proof of successful rendering.
    thread::sleep(Duration::from_millis(70));
    match process.try_wait().map_err(|_|OpenStatus::Failed)?{
        Some(status)=>if status.success(){Ok(())}else{Err(OpenStatus::Failed)},
        None=>{thread::spawn(move||{let _=process.wait();});Ok(())}
    }
}
pub(super) fn launch_preferred(root:&Path,parts:&[OsString],observed:ScopedIdentity,mime:&str,app:AppId)->Result<(),OpenStatus>{
    let scope=ScopedRoot::new(root.to_owned())?;
    let (_,path,current_mime)=inspect(&scope,parts,observed,Instant::now()+DEADLINE)?;
    if current_mime!=mime||!app.installed(mime){return Err(OpenStatus::NoHandler);}
    // Last exact identity assertion, immediately before passing real path.
    safe_header(&pin_scoped(&scope,parts,observed)?)?;
    spawn_installed(app,&path)
}
pub(super) fn choose(selection:Choices,app:AppId,make_default:bool)->OpenStatus{
    let result=(||{
        if !selection.apps.contains(&app){return Err(OpenStatus::Refused);}
        let (_,path,mime)=inspect(&selection.scope,&selection.parts,selection.observed,Instant::now()+DEADLINE)?;
        if mime!=selection.mime || !app.installed(&mime){return Err(OpenStatus::Refused);}
        safe_header(&pin_scoped(&selection.scope,&selection.parts,selection.observed)?)?;
        spawn_installed(app,&path)?;
        if make_default&&config_path().is_none_or(|p|save_at(&p,&mime,app).is_err()){return Err(OpenStatus::OpenedPreferenceFailed);}
        Ok(())
    })();
    result.map_or_else(|s|s,|()|OpenStatus::Opened)
}

#[cfg(test)]
mod tests{
    use super::*;
    use std::os::unix::fs::{symlink,PermissionsExt};
    #[test]
    fn capability_policy_is_exact_and_ignores_desktop_exec(){
        let deceptive=b"[Desktop Entry]\nType=Application\nMimeType=text/plain;image/png;\nExec=malicious-shell\n";
        assert!(record_supports(deceptive,"text/plain"));
        assert!(!record_supports(deceptive,"text/plainx"));
        assert!(!record_supports(b"[Desktop Entry]\nType=Application\nMimeType=text/plain;\nHidden=true","text/plain"));
        assert!(!record_supports(b"[Desktop Entry]\nType=Application\nMimeType=video/mp4;\n[Desktop Action Fake]\nMimeType=text/plain;","text/plain"));
        assert!(AppId::Kate.permitted("text/plain"));
        assert!(!AppId::Kate.permitted("application/x-shellscript"));
        assert!(!AppId::Mpv.permitted("audio/x-mpegurl"));
        assert!(!AppId::Ark.permitted("application/x-iso9660-appimage"));
        assert!(!AppId::Kate.permitted("text/plain;anything"));
        assert_eq!(AppId::Kate.executable(),"/usr/bin/kate");
    }
    #[test]
    fn preferences_are_private_atomic_bounded_and_per_mime(){
        let temp=tempfile::tempdir().unwrap();
        let conf=temp.path().join("config");
        fs::create_dir(&conf).unwrap();fs::set_permissions(&conf,fs::Permissions::from_mode(0o700)).unwrap();
        let native=conf.join("mimeapps.list");fs::write(&native,b"do not mutate").unwrap();
        assert!(read_at(&conf).unwrap().is_empty());
        save_at(&conf,"text/plain",AppId::Kate).unwrap();
        save_at(&conf,"image/png",AppId::Gwenview).unwrap();
        let map=read_at(&conf).unwrap();assert_eq!(map.len(),2);assert_eq!(map.get("text/plain"),Some(&AppId::Kate));
        save_at(&conf,"text/plain",AppId::KWrite).unwrap();assert_eq!(read_at(&conf).unwrap().get("text/plain"),Some(&AppId::KWrite));
        assert_eq!(fs::read(&native).unwrap(),b"do not mutate");
        let store=conf.join("veyra-files/open-with.v1");assert_eq!(store.metadata().unwrap().mode()&0o7777,0o600);
        assert_eq!(store.parent().unwrap().metadata().unwrap().mode()&0o7777,0o700);
        assert!(save_at(&conf,"text/plain",AppId::Mpv).is_err());
        let dir=preference_dir(&conf,false).unwrap();
        let lock=open_at(&dir,LOCK,libc::O_RDWR,0).unwrap();
        assert_eq!(unsafe{libc::flock(lock.as_raw_fd(),libc::LOCK_EX|libc::LOCK_NB)},0);
        assert!(save_at(&conf,"text/plain",AppId::Kate).is_err());
        unsafe{libc::flock(lock.as_raw_fd(),libc::LOCK_UN);}
        fs::remove_file(&store).unwrap();symlink(&native,&store).unwrap();
        assert!(read_at(&conf).is_err());assert!(save_at(&conf,"text/plain",AppId::Kate).is_err());
        assert_eq!(fs::read(&native).unwrap(),b"do not mutate");
    }
    #[test]
    fn choices_refuse_replacement_before_dispatch(){
        let t=tempfile::tempdir().unwrap();let f=t.path().join("plain.txt");
        fs::write(&f,b"ordinary text").unwrap();
        let observed=ScopedIdentity::observed(&f.metadata().unwrap());
        let scope=ScopedRoot::new(t.path().to_owned()).unwrap();
        let selection=Choices{mime:"text/plain".into(),apps:vec![AppId::Kate],preferred:None,scope,parts:vec!["plain.txt".into()],observed};
        fs::write(&f,b"new content").unwrap();
        assert_eq!(choose(selection.clone(),AppId::Kate,true),OpenStatus::Refused);
        assert_eq!(choose(selection,AppId::Mpv,false),OpenStatus::Refused);
    }
}
