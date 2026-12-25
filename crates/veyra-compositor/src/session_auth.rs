//! Opt-in credential of the nested Veyra session, not an OS login. The
//! same Linux UID/host can still terminate Veyra or replace private config.
//! OpenSSL supplies scrypt, CSPRNG, secure cleanse and constant-time compare.
use crate::dock_persistence::{absolute_path, check_dir_ancestor, ensure_directory, isolated_fixture, open_ancestors};
use std::{
    ffi::CString,
    fs::{File, OpenOptions, Permissions},
    io::{self, Read, Write},
    os::{fd::{AsRawFd, FromRawFd},unix::{ffi::OsStrExt,fs::{MetadataExt,PermissionsExt}}},
    path::PathBuf,
    sync::mpsc::{self,Receiver,TryRecvError},
    time::{Duration,Instant},
};
use veyra_shell::{SessionAuthFeedback, SessionAuthMode, SessionAuthView};

const MAGIC:&[u8]=b"VEYRA-SCRYPT-v1\n";
const SALT_LEN:usize=16;
const KEY_LEN:usize=32;
const MAX_BYTES:usize=256;
const MAX_CHARS:usize=64;
const MIN_CHARS:usize=12;
const N:u64=1<<17;
const R:u64=8;
const P:u64=1;
const MAX_MEMORY:u64=192*1024*1024;
const FILE_NAME:&str="password.v1";

#[link(name="crypto")]
unsafe extern "C" {
    fn EVP_PBE_scrypt(
        pass:*const libc::c_char, passlen:usize, salt:*const u8, saltlen:usize,
        n:u64,r:u64,p:u64,maxmem:u64,key:*mut u8,keylen:usize,
    )->libc::c_int;
    fn RAND_bytes(buf:*mut u8,num:libc::c_int)->libc::c_int;
    fn CRYPTO_memcmp(a:*const libc::c_void,b:*const libc::c_void,n:usize)->libc::c_int;
    fn OPENSSL_cleanse(ptr:*mut libc::c_void,len:usize);
}
fn cleanse(bytes:&mut [u8]) {
    // SAFETY: bytes are writable and live for this call.
    unsafe { OPENSSL_cleanse(bytes.as_mut_ptr().cast(),bytes.len()); }
}

struct Secret { bytes:Box<[u8;MAX_BYTES]>, len:usize }
impl Default for Secret {
    fn default()->Self { Self { bytes:Box::new([0;MAX_BYTES]),len:0 } }
}
impl Drop for Secret { fn drop(&mut self) { self.clear(); } }
impl Secret {
    fn as_bytes(&self)->&[u8] { &self.bytes[..self.len] }
    fn chars(&self)->Option<usize> { std::str::from_utf8(self.as_bytes()).ok().map(|s|s.chars().count()) }
    fn push_byte(&mut self,b:u8)->bool {
        if self.len==MAX_BYTES {return false;}
        self.bytes[self.len]=b;
        self.len+=1;
        true
    }
    fn push(&mut self,ch:char)->bool {
        if ch.is_control() || self.chars().is_none_or(|n|n>=MAX_CHARS) {return false;}
        let mut buf=[0;4];
        let encoded=ch.encode_utf8(&mut buf).len();
        let ok=self.len+encoded<=MAX_BYTES;
        if ok {
            self.bytes[self.len..self.len+encoded].copy_from_slice(&buf[..encoded]);
            self.len+=encoded;
        }
        cleanse(&mut buf);
        ok
    }
    fn backspace(&mut self)->bool {
        if self.len==0 {return false;}
        let mut i=self.len-1;
        while i>0 && self.bytes[i]&0xc0==0x80 { i-=1; }
        cleanse(&mut self.bytes[i..self.len]);
        self.len=i;
        true
    }
    fn clear(&mut self) { cleanse(self.bytes.as_mut()); self.len=0; }
}

#[derive(Clone)]
struct Verifier { salt:[u8;SALT_LEN], key:[u8;KEY_LEN] }
impl Verifier {
    fn derive(secret:&Secret,salt:&[u8;SALT_LEN])->io::Result<[u8;KEY_LEN]> {
        let mut key=[0;KEY_LEN];
        // SAFETY: fixed input/output slices and checked lengths. scrypt's
        // CPU/memory cost is fixed by the version, never file-controlled.
        let good=unsafe { EVP_PBE_scrypt(secret.as_bytes().as_ptr().cast(),secret.len,
            salt.as_ptr(),salt.len(),N,R,P,MAX_MEMORY,key.as_mut_ptr(),key.len()) };
        if good!=1 {
            cleanse(&mut key);
            Err(io::Error::other("Veyra password KDF unavailable"))
        } else { Ok(key) }
    }
    fn create(secret:&Secret)->io::Result<Self> {
        let mut salt=[0;SALT_LEN];
        if unsafe { RAND_bytes(salt.as_mut_ptr(),salt.len() as libc::c_int) }!=1 {
            return Err(io::Error::other("Veyra password randomness unavailable"));
        }
        let key=Self::derive(secret,&salt)?;
        Ok(Self { salt,key })
    }
    fn check(&self,secret:&Secret)->io::Result<bool> {
        let mut key=Self::derive(secret,&self.salt)?;
        let matches=unsafe { CRYPTO_memcmp(key.as_ptr().cast(),self.key.as_ptr().cast(),key.len()) }==0;
        cleanse(&mut key);
        Ok(matches)
    }
    fn encode(&self)->Vec<u8> {
        let mut bytes=Vec::with_capacity(MAGIC.len()+SALT_LEN+KEY_LEN);
        bytes.extend(MAGIC);
        bytes.extend(self.salt);
        bytes.extend(self.key);
        bytes
    }
    fn decode(bytes:&[u8])->io::Result<Self> {
        if bytes.len()!=MAGIC.len()+SALT_LEN+KEY_LEN || !bytes.starts_with(MAGIC) {
            return Err(invalid());
        }
        let salt=bytes[MAGIC.len()..MAGIC.len()+SALT_LEN].try_into().map_err(|_|invalid())?;
        let key=bytes[MAGIC.len()+SALT_LEN..].try_into().map_err(|_|invalid())?;
        Ok(Self {salt,key})
    }
}
fn invalid()->io::Error { io::Error::other("invalid or inaccessible Veyra credential configuration") }
fn uid()->u32 { unsafe { libc::geteuid() } }

struct Store { base:PathBuf }
impl Store {
    fn from_env()->io::Result<Option<Self>> {
        let fixture=std::env::var("VEYRA_TEST_XVFB").as_deref()==Ok("1");
        let base=if let Some(path)=std::env::var_os("XDG_CONFIG_HOME").filter(|p|!p.is_empty()) {
            PathBuf::from(path)
        } else if fixture {
            // An explicitly isolated test config is required. Never fall
            // back to either the actual account or a permissive demo when
            // somebody merely sets a fixture flag.
            return Err(invalid());
        } else {
            let home=std::env::var_os("HOME").filter(|p|!p.is_empty()).map(PathBuf::from).ok_or_else(invalid)?;
            if !absolute_path(&home) {return Err(invalid());}
            home.join(".config")
        };
        if !absolute_path(&base) {return Err(invalid());}
        if fixture && !isolated_fixture(&base) {return Err(invalid());}
        Ok(Some(Self {base}))
    }
    fn dir(&self,create:bool)->io::Result<Option<File>> {
        let parent=match open_ancestors(self.base.parent().ok_or_else(invalid)?) {
            Ok(dir)=>dir,
            Err(e) if !create && e.kind()==io::ErrorKind::NotFound=>return Ok(None),
            Err(e)=>return Err(e),
        };
        let name=CString::new(self.base.file_name().ok_or_else(invalid)?.as_bytes()).map_err(|_|invalid())?;
        let Some(base)=ensure_directory(&parent,&name,create)? else {return Ok(None);};
        check_dir_ancestor(&base,&self.base)?;
        if base.metadata()?.uid()!=uid() {return Err(invalid());}
        let Some(veyra)=ensure_directory(&base,c"veyra",create)? else {return Ok(None);};
        check_dir_ancestor(&veyra,&self.base.join("veyra"))?;
        if veyra.metadata()?.uid()!=uid() {return Err(invalid());}
        let Some(auth)=ensure_directory(&veyra,c"auth",create)? else {return Ok(None);};
        let meta=auth.metadata()?;
        if !meta.is_dir() || meta.uid()!=uid() || meta.mode()&0o7777!=0o700 {return Err(invalid());}
        Ok(Some(auth))
    }
    fn load(&self)->io::Result<Option<Verifier>> {
        let Some(dir)=self.dir(false)? else {return Ok(None);};
        // If the auth directory exists, an absent or invalid verifier is
        // a broken configuration rather than a silent transition to demo.
        let fd=unsafe { libc::openat(dir.as_raw_fd(),c"password.v1".as_ptr(),
            libc::O_RDONLY|libc::O_NOFOLLOW|libc::O_NONBLOCK|libc::O_CLOEXEC) };
        if fd<0 {return Err(invalid());}
        let file=unsafe { File::from_raw_fd(fd) };
        let meta=file.metadata()?;
        let len=MAGIC.len()+SALT_LEN+KEY_LEN;
        if !meta.is_file() || meta.uid()!=uid() || meta.nlink()!=1
            || meta.mode()&0o7777!=0o600 || meta.len()!=len as u64 {return Err(invalid());}
        let mut bytes=Vec::with_capacity(len+1);
        (&file).take((len+1) as u64).read_to_end(&mut bytes)?;
        let after=file.metadata()?;
        if meta.ino()!=after.ino() || meta.dev()!=after.dev() || meta.ctime()!=after.ctime()
            || meta.ctime_nsec()!=after.ctime_nsec() || meta.len()!=after.len() {
            return Err(invalid());
        }
        Verifier::decode(&bytes).map(Some)
    }
    fn create(&self,verifier:&Verifier)->io::Result<()> {
        let dir=self.dir(true)?.ok_or_else(invalid)?;
        // Use the pinned directory, no pathname re-traversal; never overwrite
        // an existing verifier, symlink, or interrupted setup artifact.
        let pinned=PathBuf::from(format!("/proc/self/fd/{}",dir.as_raw_fd()));
        let target=pinned.join(FILE_NAME);
        let mut staged=tempfile::Builder::new().prefix(".auth-").tempfile_in(&pinned)?;
        staged.as_file().set_permissions(Permissions::from_mode(0o600))?;
        staged.write_all(&verifier.encode())?;
        staged.as_file().sync_all()?;
        staged.persist_noclobber(target).map_err(|e|e.error)?;
        dir.sync_all()?;
        Ok(())
    }
}

#[derive(Clone)]
enum Credential { Demo, Password(Verifier), NativePassword(String), Unavailable }
enum Verification { Valid, Invalid, Unavailable }
pub(super) struct Auth {
    credential:Credential,
    native:bool,
    secret:Secret,
    pub(super) field_focused:bool,
    pending:Option<Receiver<Verification>>,
    feedback:SessionAuthFeedback,
    retry_until:Option<Instant>,
    failures:u8,
}
impl Default for Auth {
    fn default()->Self {
        Self { credential:Credential::Demo,native:false,secret:Secret::default(),field_focused:false,
            pending:None,feedback:SessionAuthFeedback::Ready,retry_until:None,failures:0 }
    }
}
impl Auth {
    pub(super) fn load()->Self {
        let mut auth=Self::default();
        auth.credential=match Store::from_env().and_then(|store|store.map_or(Ok(None),|s|s.load())) {
            Ok(None)=>Credential::Demo,
            Ok(Some(verifier))=>Credential::Password(verifier),
            Err(_)=>Credential::Unavailable,
        };
        if matches!(auth.credential,Credential::Unavailable) {
            auth.feedback=SessionAuthFeedback::ConfigurationError;
        }
        auth
    }
    pub(super) fn load_native(policy:&crate::native_session::Policy)->Self {
        Self { native:true, credential:if policy.password {Credential::NativePassword(policy.user.clone())} else {Credential::Demo}, ..Default::default() }
    }
    pub(super) fn mode(&self)->SessionAuthMode {
        match self.credential { Credential::Demo=>SessionAuthMode::Demo,
            Credential::Password(_)|Credential::NativePassword(_)=>SessionAuthMode::Password,
            Credential::Unavailable=>SessionAuthMode::Unavailable }
    }
    pub(super) fn view(&self)->SessionAuthView {
        let retry_seconds=self.retry_until.map_or(0,|t| {
            let left=t.saturating_duration_since(Instant::now());
            left.as_secs().saturating_add(u64::from(left.subsec_nanos()!=0)).min(u16::MAX as u64) as u16
        });
        SessionAuthView { mode:self.mode(),native:self.native,masked_len:self.secret.chars().unwrap_or(0).min(MAX_CHARS) as u8,
            field_focused:self.field_focused,feedback:self.feedback,retry_seconds }
    }
    pub(super) fn reset_input(&mut self) {
        self.secret.clear();
        self.field_focused=self.mode()==SessionAuthMode::Password;
        if self.pending.is_none() && self.retry_until.is_none() && self.mode()==SessionAuthMode::Password {
            self.feedback=SessionAuthFeedback::Ready;
        }
    }
    pub(super) fn can_edit(&self)->bool {
        self.mode()==SessionAuthMode::Password && self.pending.is_none() && self.retry_until.is_none()
    }
    pub(super) fn can_submit(&self)->bool { self.can_edit() && self.secret.len>0 }
    pub(super) fn char(&mut self,ch:char)->bool {
        if !self.can_edit() || !self.field_focused {return false;}
        let changed=if self.native {
            if ch.is_control() {false} else {
                let mut bytes=[0u8;4];let len=ch.encode_utf8(&mut bytes).len();
                let ok=self.secret.len+len<=MAX_BYTES;
                if ok {for byte in &bytes[..len] {self.secret.push_byte(*byte);}}
                cleanse(&mut bytes);ok
            }
        } else {self.secret.push(ch)};
        if changed {self.feedback=SessionAuthFeedback::Ready;}
        changed
    }
    pub(super) fn backspace(&mut self)->bool {
        self.can_edit() && self.field_focused && self.secret.backspace()
    }
    pub(super) fn clear_input(&mut self) { self.secret.clear(); }
    pub(super) fn submit(&mut self)->bool {
        if !self.can_submit() {return false;}
        let verifier=self.credential.clone();
        let secret=std::mem::take(&mut self.secret);
        let (tx,rx)=mpsc::sync_channel(1);
        match std::thread::Builder::new().name("veyra-session-auth".into()).spawn(move || {
            let result=match match verifier {Credential::Password(v)=>v.check(&secret),Credential::NativePassword(user)=>crate::native_pam::verify(&user,secret.as_bytes()),_=>Err(invalid())} {
                Ok(true)=>Verification::Valid,Ok(false)=>Verification::Invalid,Err(_)=>Verification::Unavailable,
            };
            drop(secret); // cleanse before signalling result
            let _=tx.send(result);
        }) {
            Ok(_)=>{self.pending=Some(rx);self.feedback=SessionAuthFeedback::Verifying;true},
            Err(_)=>{self.credential=Credential::Unavailable;self.feedback=SessionAuthFeedback::ConfigurationError;false},
        }
    }
    pub(super) fn tick(&mut self)->Option<bool> {
        if self.retry_until.is_some_and(|t|Instant::now()>=t) {
            self.retry_until=None;
            if self.feedback==SessionAuthFeedback::RateLimited { self.feedback=SessionAuthFeedback::Ready; }
        }
        let result=match self.pending.as_ref()?.try_recv() {
            Ok(value)=>value,Err(TryRecvError::Empty)=>return None,
            Err(TryRecvError::Disconnected)=>Verification::Unavailable,
        };
        self.pending=None;
        match result {
            Verification::Valid=>{
                self.failures=0;self.retry_until=None;self.feedback=SessionAuthFeedback::Ready;Some(true)
            }
            Verification::Invalid=>{
                self.failures=self.failures.saturating_add(1);
                let delay=1u64<<self.failures.saturating_sub(1).min(5);
                self.retry_until=Some(Instant::now()+Duration::from_secs(delay));
                self.feedback=SessionAuthFeedback::RateLimited;Some(false)
            }
            Verification::Unavailable=>{
                self.credential=Credential::Unavailable;
                self.feedback=SessionAuthFeedback::ConfigurationError;
                Some(false)
            }
        }
    }
    pub(super) fn timeout(&self)->Option<Duration> {
        if self.pending.is_some() {Some(Duration::from_millis(35))}
        else {self.retry_until.map(|t|t.saturating_duration_since(Instant::now()).min(Duration::from_secs(1)))}
    }
}

/// Explicit, local terminal setup. Password bytes are never argv, environment,
/// stdin pipes, logs, or stdout. No host credential is requested or changed.
pub(crate) fn setup()->io::Result<()> {
    let store=Store::from_env()?.ok_or_else(invalid)?;
    if store.dir(false)?.is_some() {
        return Err(io::Error::other("Veyra credential directory already exists; no overwrite"));
    }
    let mut tty=OpenOptions::new().read(true).write(true).open("/dev/tty")?;
    tty.write_all(b"Create a separate Veyra-only passphrase (12-64 printable characters). Do not reuse an OS password. Use characters directly typeable with your XKB layout.\n")?;
    let first=prompt(&mut tty,b"Veyra password: ")?;
    let second=prompt(&mut tty,b"Repeat Veyra password: ")?;
    if first.chars().is_none_or(|n|n<MIN_CHARS || n>MAX_CHARS)
        || first.len!=second.len
        || unsafe { CRYPTO_memcmp(first.as_bytes().as_ptr().cast(),second.as_bytes().as_ptr().cast(),first.len) }!=0
    {
        return Err(io::Error::other("Veyra passwords must match and contain 12–64 characters"));
    }
    let verifier=Verifier::create(&first)?;
    drop(first);drop(second);
    store.create(&verifier)?;
    tty.write_all(b"Veyra credential configured. Restart nested Veyra to activate.\n")?;
    Ok(())
}

fn prompt(tty:&mut File,label:&[u8])->io::Result<Secret> {
    let fd=tty.as_raw_fd();
    let mut original=std::mem::MaybeUninit::<libc::termios>::uninit();
    if unsafe { libc::tcgetattr(fd,original.as_mut_ptr()) }<0 {
        return Err(io::Error::last_os_error());
    }
    let original=unsafe { original.assume_init() };
    let mut settings=original;
    // Disable signals from terminal bytes while echo is off, so Ctrl+C is
    // treated as a rejected control byte instead of abandoning terminal mode.
    settings.c_lflag&=!(libc::ECHO|libc::ECHONL|libc::ISIG);
    struct Restore {fd:libc::c_int,old:libc::termios}
    impl Drop for Restore {fn drop(&mut self){unsafe{libc::tcsetattr(self.fd,libc::TCSAFLUSH,&self.old);}}}
    if unsafe {libc::tcsetattr(fd,libc::TCSAFLUSH,&settings)}<0 {
        return Err(io::Error::last_os_error());
    }
    let restore=Restore{fd,old:original};
    tty.write_all(label)?;
    let mut secret=Secret::default();
    let mut invalid_entry=false;
    loop {
        let mut byte=[0u8;1];
        let n=tty.read(&mut byte)?;
        let done=n==0 || byte[0]==b'\n' || byte[0]==b'\r';
        if !done && (byte[0]<32 || byte[0]==127 || !secret.push_byte(byte[0])) {
            invalid_entry=true;
        }
        cleanse(&mut byte);
        if done {if n==0 {invalid_entry=true;} break;}
    }
    drop(restore);
    tty.write_all(b"\n")?;
    if invalid_entry || std::str::from_utf8(secret.as_bytes()).ok()
        .is_none_or(|text| text.chars().any(char::is_control))
        || secret.chars().is_none_or(|n|n>MAX_CHARS)
    {return Err(io::Error::other("invalid Veyra password input"));}
    Ok(secret)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn synthetic(text:&str)->Secret {
        let mut secret=Secret::default();
        for c in text.chars(){assert!(secret.push(c));}
        secret
    }
    #[test]
    fn verifier_fixed_version_and_constant_compare() -> io::Result<()> {
        let good=synthetic("syntheticfixtureonly");
        let bad=synthetic("incorrectfixtureonly");
        let one=Verifier::create(&good)?;
        let two=Verifier::create(&good)?;
        assert_ne!(one.salt,two.salt);
        assert!(Verifier::decode(&one.encode())?.check(&good)?);
        assert!(!one.check(&bad)?);
        assert!(Verifier::decode(b"garbage").is_err());
        Ok(())
    }
    #[test]
    fn bounded_unicode_secret_erasure() {
        let mut s=Secret::default();
        for _ in 0..MAX_CHARS {assert!(s.push('я'));}
        assert!(!s.push('x'));
        assert_eq!(s.chars(),Some(MAX_CHARS));
        assert!(s.backspace());
        assert_eq!(s.chars(),Some(MAX_CHARS-1));
        assert!(s.bytes[s.len..].iter().all(|&b|b==0));
        s.clear();
        assert!(s.bytes.iter().all(|&b|b==0));
    }
    #[test]
    fn invalid_or_symlink_config_not_demo() -> io::Result<()> {
        let temp=tempfile::tempdir()?;
        let store=Store{base:temp.path().join("config")};
        assert!(store.load()?.is_none());
        let dir=store.dir(true)?.unwrap();
        assert!(store.load().is_err());
        let path=PathBuf::from(format!("/proc/self/fd/{}/{}",dir.as_raw_fd(),FILE_NAME));
        std::os::unix::fs::symlink("/dev/null",&path)?;
        assert!(store.load().is_err());
        Ok(())
    }
}
