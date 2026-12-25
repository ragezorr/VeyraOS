//! Publish the actual native Wayland socket to the account's D-Bus/systemd
//! activation environment, only after the dedicated local desktop is open.
//! Nested previews never modify the host's session environment.
use crate::{audio_brightness, native_session::Policy, network_bus::Bus};
use std::{
    fs,
    io,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const HELPER:&str="/usr/bin/dbus-update-activation-environment";
const VARIABLES:[&str;4]=["WAYLAND_DISPLAY","XDG_CURRENT_DESKTOP","XDG_SESSION_DESKTOP","XDG_SESSION_TYPE"];

fn invalid()->io::Error{io::Error::other("native graphical activation path unavailable")}

fn validate_paths(runtime:&Path,wayland:&Path,uid:u32)->io::Result<()> {
    let meta=fs::symlink_metadata(runtime)?;
    if !meta.is_dir() || meta.uid()!=uid || meta.mode()&0o7777!=0o700 {return Err(invalid());}
    let mut parts=wayland.strip_prefix(runtime).map_err(|_|invalid())?.components();
    let parent=match parts.next(){Some(Component::Normal(name)) if name.to_string_lossy().starts_with("veyra-")=>runtime.join(name),_=>return Err(invalid())};
    if parts.next()!=Some(Component::Normal(std::ffi::OsStr::new("wayland")))||parts.next().is_some(){return Err(invalid());}
    let m=fs::symlink_metadata(&parent)?;
    if !m.is_dir()||m.uid()!=uid||m.mode()&0o7777!=0o700{return Err(invalid());}
    for socket in [wayland.to_path_buf(),runtime.join("bus")] {
        let sm=fs::symlink_metadata(socket)?;
        if !sm.file_type().is_socket()||sm.uid()!=uid{return Err(invalid());}
    }
    Ok(())
}

fn command(runtime:&Path,wayland:&Path)->io::Result<Command>{
    let addr=format!("unix:path={}",runtime.join("bus").to_str().ok_or_else(invalid)?);
    let mut cmd=Command::new(HELPER);
    cmd.args(["--systemd"]).args(VARIABLES)
        .env_clear().current_dir("/")
        .env("LC_ALL","C")
        .env("DBUS_SESSION_BUS_ADDRESS",addr)
        .env("XDG_RUNTIME_DIR",runtime)
        .env("WAYLAND_DISPLAY",wayland)
        .env("XDG_CURRENT_DESKTOP","Veyra")
        .env("XDG_SESSION_DESKTOP","Veyra")
        .env("XDG_SESSION_TYPE","wayland")
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    Ok(cmd)
}

fn bounded_status(mut cmd:Command)->io::Result<()> {
    let mut child=cmd.spawn()?;
    let deadline=Instant::now()+Duration::from_secs(2);
    loop {
        match child.try_wait(){
            Ok(Some(status))=>return if status.success(){Ok(())}else{Err(invalid())},
            Ok(None) if Instant::now()<deadline=>thread::sleep(Duration::from_millis(20)),
            Ok(None)=>{let _=child.kill();let _=child.wait();return Err(io::ErrorKind::TimedOut.into());}
            Err(e)=>{let _=child.kill();let _=child.wait();return Err(e);}
        }
    }
}

fn publish(policy:&Policy,wayland:&Path)->io::Result<()> {
    // Recheck immutable root-owned Veyra policy and actual local logind
    // session on the worker before issuing a same-user environment update.
    if Policy::load()?.as_ref()!=Some(policy){return Err(invalid());}
    let uid=unsafe{libc::geteuid()};
    let runtime=PathBuf::from(format!("/run/user/{uid}"));
    if std::env::var_os("XDG_RUNTIME_DIR").as_deref()!=Some(runtime.as_os_str()){return Err(invalid());}
    validate_paths(&runtime,wayland,uid)?;
    let bus=Bus::open()?;
    if !audio_brightness::active_local_session(&bus){return Err(invalid());}
    // The socket is part of this compositor's unique TempDir, which stays
    // owned until this bounded worker is joined on session exit.
    validate_paths(&runtime,wayland,uid)?;
    bounded_status(command(&runtime,wayland)?)
}

#[derive(Default)]
pub(crate) struct Activation {
    attempted:bool,
    worker:Option<JoinHandle<()>>,
}
impl Activation {
    pub(crate) fn ensure(&mut self,policy:Option<&Policy>,desktop:bool,wayland:&Path){
        if self.attempted||!desktop{return;}
        let Some(policy)=policy.cloned() else{return;};
        self.attempted=true;
        let wayland=wayland.to_path_buf();
        self.worker=thread::Builder::new().name("veyra-activation".into()).spawn(move||{
            if publish(&policy,&wayland).is_ok(){eprintln!("VEYRA_NATIVE_ACTIVATION=ready");}
            else{eprintln!("VEYRA_NATIVE_ACTIVATION=unavailable");}
        }).ok();
        if self.worker.is_none(){eprintln!("VEYRA_NATIVE_ACTIVATION=unavailable");}
    }
}
impl Drop for Activation {
    fn drop(&mut self){if let Some(worker)=self.worker.take(){let _=worker.join();}}
}

#[cfg(test)]
mod tests{
    use super::*;
    use std::{os::unix::{fs::{PermissionsExt,symlink},net::UnixListener},ffi::OsStr};
    #[test]
    fn checks_exact_private_sockets_not_symlinks_or_outside(){
        let t=tempfile::tempdir().unwrap();
        fs::set_permissions(t.path(),fs::Permissions::from_mode(0o700)).unwrap();
        let dir=t.path().join("veyra-fixture");fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir,fs::Permissions::from_mode(0o700)).unwrap();
        let socket=dir.join("wayland");let listener=UnixListener::bind(&socket).unwrap();
        let user_bus=t.path().join("bus");let _bus=UnixListener::bind(&user_bus).unwrap();
        let uid=unsafe{libc::geteuid()};
        assert!(validate_paths(t.path(),&socket,uid).is_ok());
        assert!(validate_paths(t.path(),&socket,uid.saturating_add(1)).is_err());
        fs::set_permissions(&dir,fs::Permissions::from_mode(0o755)).unwrap();
        assert!(validate_paths(t.path(),&socket,uid).is_err());
        fs::set_permissions(&dir,fs::Permissions::from_mode(0o700)).unwrap();
        drop(listener);fs::remove_file(&socket).unwrap();symlink(&user_bus,&socket).unwrap();
        assert!(validate_paths(t.path(),&socket,uid).is_err());
        assert!(validate_paths(t.path(),Path::new("/tmp/wayland"),uid).is_err());
    }
    #[test]
    fn only_four_public_session_variables_and_fixed_bus_are_exported(){
        let runtime=Path::new("/run/user/1000");
        let wayland=runtime.join("veyra-fixture/wayland");let cmd=command(runtime,&wayland).unwrap();
        assert_eq!(cmd.get_program(),OsStr::new(HELPER));
        let args:Vec<_>=cmd.get_args().collect();
        assert_eq!(args,["--systemd","WAYLAND_DISPLAY","XDG_CURRENT_DESKTOP","XDG_SESSION_DESKTOP","XDG_SESSION_TYPE"].map(OsStr::new));
        let env:std::collections::HashMap<_,_>=cmd.get_envs().collect();
        assert_eq!(env.len(),7);
        assert_eq!(env.get(OsStr::new("DBUS_SESSION_BUS_ADDRESS")),Some(&Some(OsStr::new("unix:path=/run/user/1000/bus"))));
        assert_eq!(env.get(OsStr::new("WAYLAND_DISPLAY")),Some(&Some(wayland.as_os_str())));
        assert!(!env.contains_key(OsStr::new("DISPLAY")));
        assert!(!env.contains_key(OsStr::new("GREETD_SOCK")));
    }
    #[test]
    fn nested_or_prelogin_does_not_even_attempt_publication(){
        let mut a=Activation::default();
        a.ensure(None,true,Path::new("/tmp/wayland"));
        assert!(!a.attempted && a.worker.is_none());
        let policy=Policy{user:"alice".into(),password:false,live:false};
        a.ensure(Some(&policy),false,Path::new("/tmp/wayland"));
        assert!(!a.attempted && a.worker.is_none());
    }
}
