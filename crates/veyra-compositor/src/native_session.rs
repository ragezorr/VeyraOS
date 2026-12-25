//! Only the root-installed native binary on a dedicated Veyra console may
//! request real power operations. Nested and developer builds never enter it.
use crate::{audio_brightness, network_bus::Bus};
use std::{fs::{self, OpenOptions}, io::{self, Read, Write}, os::unix::fs::{MetadataExt, OpenOptionsExt}, path::Path, time::Duration};
use veyra_shell::SessionAction;

const EXE: &str = "/opt/veyra/bin/veyra-compositor";
const MARKER: &str = "/etc/veyra/native-session";
const LOGIN: &str = "org.freedesktop.login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const PATH: &str = "/org/freedesktop/login1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Policy { pub user: String, pub password: bool, pub live: bool }
fn root_regular(meta: &fs::Metadata) -> bool { meta.is_file() && meta.uid() == 0 && meta.mode() & 0o022 == 0 }
fn invalid() -> io::Error { io::Error::other("invalid native Veyra account policy") }
fn parse(text: &str) -> Option<Policy> {
    let (kind, user) = text.strip_suffix('\n')?.split_once(':')?;
    if !user.as_bytes().first().is_some_and(u8::is_ascii_lowercase) || user.len()>32 || !user.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_') { return None; }
    let (password, live) = match kind { "password" => (true,false), "passwordless" => (false,false), "live" if user=="veyra" => (false,true), _=>return None };
    Some(Policy {user:user.into(),password,live})
}
impl Policy {
    pub(crate) fn load() -> io::Result<Option<Self>> {
        let exe = fs::read_link("/proc/self/exe")?;
        if exe != Path::new(EXE) { return Ok(None); }
        if !root_regular(&fs::symlink_metadata(EXE)?) || unsafe {libc::geteuid()}!=1000 {return Err(invalid());}
        let file=OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK).open(MARKER)?;
        if !root_regular(&file.metadata()?) {return Err(invalid());}
        let mut text=String::new();file.take(128).read_to_string(&mut text)?;
        let policy=parse(&text).ok_or_else(invalid)?;
        let user=std::ffi::CString::new(policy.user.as_str()).map_err(|_|invalid())?;
        let mut record=std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut result=std::ptr::null_mut();let mut buf=[0u8;4096];
        // SAFETY: fixed NUL-terminated login and caller-owned space for passwd fields.
        if unsafe{libc::getpwnam_r(user.as_ptr(),record.as_mut_ptr(),buf.as_mut_ptr().cast(),buf.len(),&mut result)}!=0 || result.is_null() || unsafe{record.assume_init().pw_uid}!=1000 {return Err(invalid());}
        Ok(Some(policy))
    }
}

/// BOOTTIME includes suspend; MONOTONIC does not. Detect a completed sleep
/// before forwarding any input or rendering the resumed desktop.
pub(crate) fn suspend_offset_ms()->Option<i64>{
    fn clock(id:libc::clockid_t)->Option<i64>{let mut value=std::mem::MaybeUninit::<libc::timespec>::uninit();if unsafe{libc::clock_gettime(id,value.as_mut_ptr())}!=0{return None;}let value=unsafe{value.assume_init()};Some(value.tv_sec.saturating_mul(1000).saturating_add(value.tv_nsec/1_000_000))}
    Some(clock(libc::CLOCK_BOOTTIME)?.saturating_sub(clock(libc::CLOCK_MONOTONIC)?))
}
pub(crate) fn resumed(previous:&mut Option<i64>, now:Option<i64>)->bool{
    let Some(now)=now else{return false;};let old=previous.replace(now);old.is_some_and(|old|now.saturating_sub(old)>200)
}
/// The locked local account cannot authenticate at getty. On explicit
/// logout end its real PAM session, then have systemd restart the local
/// console service with a one-shot login screen (never an auto-unlock).
pub(crate) fn request_return_login(policy:&Policy)->io::Result<()> {
    if policy.password || Policy::load()?.as_ref()!=Some(policy){return Err(invalid());}
    let dir=Path::new("/run/veyra-native-return");
    let meta=fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.uid()!=1000 || meta.mode()&0o7777!=0o700 {return Err(invalid());}
    let mut file=OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(dir.join("login"))?;
    file.write_all(b"login\n")?;file.sync_all()?;
    Ok(())
}
fn methods(action:SessionAction)->Option<(&'static str,&'static str)> {Some(match action {
    SessionAction::Sleep=>("CanSuspend","Suspend"),
    SessionAction::Restart=>("CanReboot","Reboot"),
    SessionAction::Shutdown=>("CanPowerOff","PowerOff"),
    _=>return None,
})}
pub(crate) fn power_availability(policy:&Policy)->[bool;3] {
    let allowed=||->io::Result<[bool;3]>{
        if Policy::load()?.as_ref()!=Some(policy){return Err(invalid());}
        let bus=Bus::open()?;let owner=bus.owner(LOGIN)?.ok_or_else(invalid)?;
        if !audio_brightness::active_local_session(&bus){return Err(invalid());}
        let mut result=[false;3];
        for (i,action) in veyra_shell::secure_power_menu::ACTIONS.into_iter().enumerate(){
            let (can,_)=methods(action).ok_or_else(invalid)?;
            if let Ok(mut reply)=bus.call(&owner,PATH,MANAGER,can,Duration::from_secs(2),|_|Ok(())){
                result[i]=reply.read_str(16).is_ok_and(|s|s=="yes")&&reply.end().unwrap_or(false);
            }
        }
        if bus.owner(LOGIN)?.as_deref()!=Some(owner.as_str())||!audio_brightness::active_local_session(&bus){return Err(invalid());}
        Ok(result)
    };
    allowed().unwrap_or([false;3])
}
pub(crate) fn power(policy:&Policy, action:SessionAction)->io::Result<()> {
    if Policy::load()?.as_ref()!=Some(policy) {return Err(invalid());}
    let (can,method)=methods(action).ok_or_else(invalid)?;
    let bus=Bus::open()?;
    let owner=bus.owner(LOGIN)?.ok_or_else(invalid)?;
    if !audio_brightness::active_local_session(&bus) {return Err(invalid());}
    let mut reply=bus.call(&owner,PATH,MANAGER,can,Duration::from_secs(2),|_|Ok(()))?;
    if reply.read_str(16)?!="yes" || !reply.end()? {return Err(io::Error::other("power action is unavailable or requires authorization"));}
    // Do not bypass inhibitors, request a privilege dialog, or dispatch to a
    // replacement service. Recheck active ownership immediately before use.
    if bus.owner(LOGIN)?.as_deref()!=Some(owner.as_str()) || !audio_brightness::active_local_session(&bus) {return Err(invalid());}
    eprintln!("native power dispatch action={action:?}");
    let mut reply=bus.call(&owner,PATH,MANAGER,method,Duration::from_secs(5),|m|m.append_bool(false))?;
    if !reply.end()? {return Err(invalid());}
    Ok(())
}
#[cfg(test)]
mod tests {
 use super::*;
 #[test] fn suspend_delta_requires_positive_large_jump(){let mut old=None;assert!(!resumed(&mut old,Some(20)));assert!(!resumed(&mut old,Some(21)));assert!(resumed(&mut old,Some(900)));assert!(!resumed(&mut old,Some(901)));assert!(!resumed(&mut old,None));}
 #[test] fn strict_policy_and_fixed_power_methods() {
   assert_eq!(parse("live:veyra\n").unwrap().live,true);
   assert!(parse("password:alice\n").unwrap().password);
   assert!(!parse("passwordless:alice\n").unwrap().password);
   for bad in ["live:root\n","password:x;whoami\n","password:\n","password:alice\nextra","demo:alice\n"] {assert!(parse(bad).is_none());}
   assert_eq!(methods(SessionAction::Sleep),Some(("CanSuspend","Suspend")));
   assert_eq!(methods(SessionAction::Restart),Some(("CanReboot","Reboot")));
   assert_eq!(methods(SessionAction::Shutdown),Some(("CanPowerOff","PowerOff")));
   assert!(methods(SessionAction::Lock).is_none());assert!(methods(SessionAction::Logout).is_none());
   // The test executable is never the immutable installed binary.
   assert!(Policy::load().unwrap().is_none());
   assert_eq!(power_availability(&parse("passwordless:alice\n").unwrap()),[false;3]);
 }
}
