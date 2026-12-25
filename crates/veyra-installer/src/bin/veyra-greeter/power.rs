//! Dedicated pre-login power control. No host operations in preview, no
//! privilege escalation, no implicit default confirmation, no inhibitor bypass.
use std::{fs, os::unix::fs::MetadataExt, process::{Command, Stdio}};
use veyra_shell::SessionAction;

const LOGIN:&str="org.freedesktop.login1";
const MANAGER:&str="org.freedesktop.login1.Manager";
const PATH:&str="/org/freedesktop/login1";
const EXE:&str="/opt/veyra/bin/veyra-greeter";
pub const ACTIONS:[SessionAction;3]=[SessionAction::Sleep,SessionAction::Restart,SessionAction::Shutdown];

pub use veyra_shell::secure_power_menu::{Menu,Hit,hit,paint};
#[cfg(test)]use veyra_shell::{Layout,Rect,secure_power_menu::bounds};
fn methods(index:usize)->Option<(&'static str,&'static str)>{
    Some(match ACTIONS.get(index)?{
        SessionAction::Sleep=>("CanSuspend","Suspend"),
        SessionAction::Restart=>("CanReboot","Reboot"),
        SessionAction::Shutdown=>("CanPowerOff","PowerOff"),
        _=>return None,
    })
}
fn output(program:&str,args:&[&str])->Option<String>{
    let out=Command::new("/usr/bin/timeout").args(["6",program]).args(args).env("LC_ALL","C")
        .stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    if !out.status.success()||out.stdout.len()>4096{return None}
    String::from_utf8(out.stdout).ok()
}
fn bus(args:&[&str])->Option<String>{
    let mut full=vec!["--system","--timeout=3s","--allow-interactive-authorization=no"];
    full.extend_from_slice(args);output("/usr/bin/busctl",&full)
}
fn owner()->Option<String>{
    let s=bus(&["call","org.freedesktop.DBus","/org/freedesktop/DBus","org.freedesktop.DBus","GetNameOwner","s",LOGIN])?;
    let s=s.trim().strip_prefix("s \"")?.strip_suffix('"')?;
    if !s.starts_with(':')||s.len()>64||!s[1..].bytes().all(|b|b.is_ascii_digit()||b==b'.'){return None}
    Some(s.into())
}
fn valid_session(text:&str,uid:u32)->bool{
    let get=|key:&str|text.lines().find_map(|line|line.strip_prefix(key).and_then(|s|s.strip_prefix('=')));
    get("Active")==Some("yes")&&get("Remote")==Some("no")&&get("Seat")==Some("seat0")&&
        get("User").and_then(|s|s.parse::<u32>().ok())==Some(uid)&&matches!(get("Class"),Some("greeter"|"user"))
}
fn guard()->bool{
    let uid=unsafe{libc::geteuid()};
    if uid==0||uid>=1000||fs::read_link("/proc/self/exe").ok().as_deref()!=Some(std::path::Path::new(EXE)){return false}
    if !fs::symlink_metadata(EXE).is_ok_and(|m|m.is_file()&&m.uid()==0&&m.mode()&0o022==0){return false}
    let Some(name)=output("/usr/bin/id",&["-un"]) else{return false};
    if name.trim()!="veyra-greeter"{return false}
    output("/usr/bin/loginctl",&["show-session","self","-p","Active","-p","Remote","-p","Seat","-p","User","-p","Class"]).is_some_and(|s|valid_session(&s,uid))
}
fn can(owner:&str,index:usize)->bool{
    methods(index).is_some_and(|(can,_)|bus(&["call",owner,PATH,MANAGER,can]).is_some_and(|s|s.trim()=="s \"yes\""))
}
pub fn availability(preview:bool)->[bool;3]{
    if preview{return [true;3]}
    if !guard(){return [false;3]}
    let Some(o)=owner() else{return [false;3]};
    std::array::from_fn(|i|can(&o,i))
}
pub fn execute(preview:bool,index:usize)->bool{
    let Some((_,method))=methods(index) else{return false};
    if preview{return true}
    if !guard(){return false}
    let Some(o)=owner() else{return false};
    if !can(&o,index)||!guard()||owner().as_deref()!=Some(o.as_str()){return false}
    // 'false' disallows interactive authorization. Never request forced
    // reboot, ignore inhibitors, sudo, shell commands, or polkit overrides.
    bus(&["call",&o,PATH,MANAGER,method,"b","false"]).is_some()
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn guard_and_fixed_methods(){
        assert!(valid_session("Active=yes\nRemote=no\nSeat=seat0\nUser=998\nClass=greeter\n",998));
        assert!(!valid_session("Active=yes\nRemote=yes\nSeat=seat0\nUser=998\nClass=greeter\n",998));
        assert!(!valid_session("Active=no\nRemote=no\nSeat=seat0\nUser=998\nClass=greeter\n",998));
        assert!(!valid_session("Active=yes\nRemote=no\nSeat=seat1\nUser=998\nClass=greeter\n",998));
        assert_eq!(methods(2),Some(("CanPowerOff","PowerOff")));assert_eq!(methods(3),None);
        assert!(!guard());assert_eq!(availability(true),[true;3]);assert!(execute(true,2));assert!(!execute(false,2));
    }
    #[test]fn confirmation_is_distinct_hit(){
        let l=Layout::new(1280,800);let at=|r:Rect|(r.x as f64+2.,r.y as f64+2.);
        for i in 0..3{assert_eq!(hit(&l,Menu::List,at(bounds(&l,Menu::List,Hit::Row(i)).unwrap())),Some(Hit::Row(i)));}
        assert_eq!(hit(&l,Menu::Confirm(2),at(bounds(&l,Menu::Confirm(2),Hit::Confirm).unwrap())),Some(Hit::Confirm));
        assert_eq!(hit(&l,Menu::Confirm(2),(200.,200.)),Some(Hit::Dismiss));
    }
}
