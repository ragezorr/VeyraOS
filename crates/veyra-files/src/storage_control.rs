//! User-initiated removable-media actions. A single asynchronous worker owns
//! the system bus. The desktop never invokes sudo, shell, force, or format.
use super::{
    storage::{self, Action, Control, Volume},
    storage_device::{self, Device},
    storage_bus::{Bus, Message},
};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString, io::{self, Read, Write},
    os::{fd::AsRawFd, unix::{ffi::OsStringExt, net::UnixStream}},
    path::{Path, PathBuf},
    sync::mpsc, thread, time::Duration,
};
const UDISKS: &str = "org.freedesktop.UDisks2";
const MANAGER: &str = "/org/freedesktop/UDisks2";
const BLOCK: &str = "org.freedesktop.UDisks2.Block";
const DRIVE: &str = "org.freedesktop.UDisks2.Drive";
const FILESYSTEM: &str = "org.freedesktop.UDisks2.Filesystem";
const LOGIN: &str = "org.freedesktop.login1";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const SHORT: Duration = Duration::from_secs(1);
fn bad() -> io::Error { io::Error::other("storage request refused") }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Outcome { Mounted, MountedWritable, Unmounted, Ejected, Refused, Unavailable, Verify }
impl Outcome {
    pub fn status(self) -> (&'static str, &'static str, bool) {
        match self {
            Self::Mounted => ("mounted", "Том подключён только для чтения", false),
            Self::MountedWritable => ("mounted-writable", "Том подключён для записи", false),
            Self::Unmounted => ("unmounted", "Том отключён. Извлеките накопитель через кнопку", false),
            Self::Ejected => ("ejected", "Накопитель безопасно извлечён", false),
            Self::Refused => ("refused", "Накопитель занят, защищён или изменился", true),
            Self::Unavailable => ("unavailable", "Служба накопителей недоступна", true),
            Self::Verify => ("verify", "Действие не подтверждено. Проверьте список томов", true),
        }
    }
}

pub(super) struct Worker {
    door: UnixStream,
    requests: mpsc::SyncSender<(Action, Volume)>,
    results: mpsc::Receiver<Outcome>,
}
impl Worker {
    pub fn start() -> io::Result<Self> {
        let (door, mut bell) = UnixStream::pair()?;
        door.set_nonblocking(true)?;
        bell.set_nonblocking(true)?;
        let (send, receive) = mpsc::sync_channel::<(Action, Volume)>(1);
        let (reply, results) = mpsc::sync_channel(1);
        thread::Builder::new().name("veyra-storage-control".into()).spawn(move || {
            while let Ok((action, volume)) = receive.recv() {
                let outcome = execute(&volume, action);
                if reply.send(outcome).is_err() { break; }
                let _ = bell.write(&[1]);
            }
        })?;
        Ok(Self { door, requests: send, results })
    }
    pub fn fd(&self) -> i32 { self.door.as_raw_fd() }
    pub fn request(&self, action: Action, volume: Volume) -> bool { self.requests.try_send((action, volume)).is_ok() }
    pub fn take(&mut self) -> Option<Outcome> {
        let mut bytes = [0; 16];
        while self.door.read(&mut bytes).is_ok_and(|n| n > 0) {}
        self.results.try_recv().ok()
    }
}

fn execute(volume: &Volume, action: Action) -> Outcome {
    if !volume.actions().contains(&action) { return Outcome::Refused; }
    match &volume.control {
        Some(Control::Fixture { .. }) => match storage::fixture_action(volume, action) {
            Ok(()) => success(action),
            Err(_) => Outcome::Refused,
        },
        Some(Control::Native(device)) => native_execute(volume, action, device),
        None => Outcome::Refused,
    }
}
fn success(action: Action) -> Outcome {
    match action { Action::Mount => Outcome::Mounted, Action::MountWritable => Outcome::MountedWritable, Action::Unmount => Outcome::Unmounted, Action::Eject => Outcome::Ejected }
}

fn root_owner(bus: &Bus, name: &str) -> io::Result<String> {
    let owner = bus.owner(name)?.ok_or_else(bad)?;
    let mut user = bus.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
        "GetConnectionUnixUser", SHORT, |m| m.append_str(&owner))?;
    if user.read_u32()? != 0 || !user.end()? { return Err(bad()); }
    Ok(owner)
}
fn bool_property(bus: &Bus, owner: &str, path: &str, iface: &str, key: &str) -> io::Result<bool> {
    let mut r = bus.call(owner,path,PROPERTIES,"Get",SHORT,|m| {m.append_str(iface)?;m.append_str(key)})?;
    if !r.enter(b'v',"b")? { return Err(bad()); }
    let result = r.read_bool()?;
    if !r.end()? { return Err(bad()); }
    r.exit()?;
    if !r.end()? { return Err(bad()); }
    Ok(result)
}
fn active_local(bus: &Bus) -> io::Result<()> {
    let owner = root_owner(bus, LOGIN)?;
    let mut r = bus.call(&owner,"/org/freedesktop/login1","org.freedesktop.login1.Manager","GetSession",SHORT,|m| m.append_str("auto"))?;
    let path = r.read_path(128)?;
    if !r.end()? || !path.starts_with("/org/freedesktop/login1/session/") { return Err(bad()); }
    let iface = "org.freedesktop.login1.Session";
    if !bool_property(bus,&owner,&path,iface,"Active")? || bool_property(bus,&owner,&path,iface,"Remote")? {
        return Err(bad());
    }
    let mut user = bus.call(&owner,&path,PROPERTIES,"Get",SHORT,|m| {m.append_str(iface)?;m.append_str("User")})?;
    if !user.enter(b'v',"(uo)")? || !user.enter(b'r',"uo")? || user.read_u32()? != 1000 {
        return Err(bad());
    }
    let _ = user.read_path(128)?;
    if !user.end()? { return Err(bad()); } user.exit()?;
    if !user.end()? { return Err(bad()); } user.exit()?;
    if !user.end()? || root_owner(bus,LOGIN)? != owner { return Err(bad()); }
    Ok(())
}

#[derive(Default, Clone, Debug, Eq, PartialEq)]
struct Block {
    number: Option<u64>,
    device: Option<Vec<u8>>,
    drive: Option<String>,
    system: Option<bool>,
    ignored: Option<bool>,
    usage: Option<String>,
    fs_type: Option<String>,
    uuid: Option<String>,
    crypto: Option<String>,
    mounted: Option<Vec<PathBuf>>,
}
#[derive(Default, Clone, Debug, Eq, PartialEq)]
struct Drive {
    bus: Option<String>,
    removable: Option<bool>,
    power_off: Option<bool>,
    sibling: Option<String>,
}
#[derive(Default)]
struct Objects { blocks: HashMap<String,Block>, drives: HashMap<String,Drive> }

fn variant<T>(m: &mut Message, sig: &str, read: impl FnOnce(&mut Message)->io::Result<T>) -> io::Result<T> {
    if !m.enter(b'v',sig)? { return Err(bad()); }
    let value = read(m)?;
    if !m.end()? { return Err(bad()); }
    m.exit()?;
    Ok(value)
}
fn bytes_path(bytes: Vec<u8>) -> io::Result<PathBuf> {
    let raw = bytes.strip_suffix(&[0]).ok_or_else(bad)?;
    if raw.contains(&0) { return Err(bad()); }
    let p = PathBuf::from(OsString::from_vec(raw.to_vec()));
    if !p.is_absolute() { return Err(bad()); }
    Ok(p)
}
fn mount_points(m: &mut Message) -> io::Result<Vec<PathBuf>> {
    if !m.enter(b'a',"ay")? { return Err(bad()); }
    let mut paths = Vec::new();
    while !m.end()? {
        if paths.len() >= 64 { return Err(bad()); }
        paths.push(bytes_path(m.read_bytes(4096)?)?);
    }
    m.exit()?;
    Ok(paths)
}
fn parse_objects(m: &mut Message) -> io::Result<Objects> {
    let mut objects = Objects::default();
    if !m.enter(b'a',"{oa{sa{sv}}}")? { return Err(bad()); }
    let mut count = 0;
    while m.enter(b'e',"oa{sa{sv}}")? {
        count += 1;
        if count > 512 { return Err(bad()); }
        let path = m.read_path(256)?;
        let mut block = Block::default();
        let mut drive = Drive::default();
        let (mut has_block,mut has_drive) = (false,false);
        if !m.enter(b'a',"{sa{sv}}")? { return Err(bad()); }
        let mut interfaces = 0;
        while m.enter(b'e',"sa{sv}")? {
            interfaces += 1;
            if interfaces > 64 { return Err(bad()); }
            let iface = m.read_str(160)?;
            has_block |= iface == BLOCK;
            has_drive |= iface == DRIVE;
            if !m.enter(b'a',"{sv}")? { return Err(bad()); }
            let mut props = 0;
            while m.enter(b'e',"sv")? {
                props += 1;
                if props > 128 { return Err(bad()); }
                let key = m.read_str(100)?;
                match (iface.as_str(),key.as_str()) {
                    (BLOCK,"DeviceNumber") => block.number=Some(variant(m,"t",Message::read_u64)?),
                    (BLOCK,"Device") => block.device=Some(variant(m,"ay",|m|m.read_bytes(256))?),
                    (BLOCK,"Drive") => block.drive=Some(variant(m,"o",|m|m.read_path(256))?),
                    (BLOCK,"HintSystem") => block.system=Some(variant(m,"b",Message::read_bool)?),
                    (BLOCK,"HintIgnore") => block.ignored=Some(variant(m,"b",Message::read_bool)?),
                    (BLOCK,"IdUsage") => block.usage=Some(variant(m,"s",|m|m.read_str(64))?),
                    (BLOCK,"IdType") => block.fs_type=Some(variant(m,"s",|m|m.read_str(64))?),
                    (BLOCK,"IdUUID") => block.uuid=Some(variant(m,"s",|m|m.read_str(256))?),
                    (BLOCK,"CryptoBackingDevice") => block.crypto=Some(variant(m,"o",|m|m.read_path(256))?),
                    (FILESYSTEM,"MountPoints") => block.mounted=Some(variant(m,"aay",mount_points)?),
                    (DRIVE,"ConnectionBus") => drive.bus=Some(variant(m,"s",|m|m.read_str(64))?),
                    (DRIVE,"Removable") => drive.removable=Some(variant(m,"b",Message::read_bool)?),
                    (DRIVE,"CanPowerOff") => drive.power_off=Some(variant(m,"b",Message::read_bool)?),
                    (DRIVE,"SiblingId") => drive.sibling=Some(variant(m,"s",|m|m.read_str(256))?),
                    _ => m.skip("v")?,
                }
                if !m.end()? { return Err(bad()); } m.exit()?;
            }
            m.exit()?;
            if !m.end()? { return Err(bad()); } m.exit()?;
        }
        m.exit()?;
        if !m.end()? { return Err(bad()); } m.exit()?;
        if has_block && objects.blocks.insert(path.clone(),block).is_some() { return Err(bad()); }
        if has_drive && objects.drives.insert(path,drive).is_some() { return Err(bad()); }
    }
    m.exit()?;
    if !m.end()? { return Err(bad()); }
    Ok(objects)
}
fn objects(bus: &Bus, owner: &str) -> io::Result<Objects> {
    let mut m=bus.call(owner,MANAGER,"org.freedesktop.DBus.ObjectManager","GetManagedObjects",SHORT,|_|Ok(()))?;
    parse_objects(&mut m)
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Plan { block_path: String, drive_path: String, block: Block, drive: Drive }
fn plan(o: &Objects, volume: &Volume, action: Action, device: &Device, members: &HashSet<u64>,
        mounts: &[storage::Mount]) -> io::Result<Plan> {
    let mut matching=o.blocks.iter().filter(|(_, b)| b.number==Some(device.number));
    let (block_path,block)=matching.next().ok_or_else(bad)?;
    if matching.next().is_some() || !block_path.starts_with("/org/freedesktop/UDisks2/block_devices/")
        || block.system != Some(false) || block.ignored != Some(false)
        || block.usage.as_deref()!=Some("filesystem")
        || block.fs_type.as_deref().is_none_or(|fs| !storage::local_filesystem(fs))
        || block.crypto.as_deref()!=Some("/") || block.uuid.as_ref().is_none_or(String::is_empty) {
        return Err(bad());
    }
    if bytes_path(block.device.clone().ok_or_else(bad)?)? != Path::new("/dev").join(&device.name) { return Err(bad()); }
    let drive_path=block.drive.as_ref().filter(|p| p.starts_with("/org/freedesktop/UDisks2/drives/")).ok_or_else(bad)?;
    let drive=o.drives.get(drive_path).ok_or_else(bad)?;
    if drive.bus.as_deref()!=Some("usb") || drive.removable!=Some(true) { return Err(bad()); }
    let mut observed=HashSet::new();
    for b in o.blocks.values().filter(|b| b.drive.as_ref()==Some(drive_path)) {
        let num=b.number.ok_or_else(bad)?;
        if !members.contains(&num) || b.system!=Some(false) || b.ignored!=Some(false) || b.crypto.as_deref()!=Some("/") {
            return Err(bad());
        }
        observed.insert(num);
        // Service mount table must agree with our kernel observation.
        if let Some(paths)=&b.mounted {
            let kernel:HashSet<_>=mounts.iter().filter(|m|storage_device::mounted_number(m)==Some(num)).map(|m|m.target.clone()).collect();
            if kernel != paths.iter().cloned().collect() { return Err(bad()); }
        }
    }
    if !members.is_subset(&observed) { return Err(bad()); }
    let paths=block.mounted.as_ref().ok_or_else(bad)?;
    match action {
        Action::Mount | Action::MountWritable if paths.is_empty() && !volume.browsable() => {},
        Action::Unmount if paths.len()==1 && volume.root.as_ref()==paths.first() && volume.alive() => {},
        Action::Eject if paths.is_empty() && mounts.is_empty() && !volume.browsable() && drive.power_off==Some(true) => {
            let sibling=drive.sibling.as_ref().ok_or_else(bad)?;
            if !sibling.is_empty() && o.drives.iter().any(|(p,d)| p!=drive_path && d.sibling.as_ref()==Some(sibling)) { return Err(bad()); }
            if o.blocks.values().any(|b| b.drive.as_ref()==Some(drive_path) && b.mounted.as_ref().is_some_and(|m|!m.is_empty())) { return Err(bad()); }
        },
        _ => return Err(bad()),
    }
    Ok(Plan {block_path:block_path.clone(),drive_path:drive_path.clone(),block:block.clone(),drive:drive.clone()})
}
fn mount_options(fs: &str) -> &'static str {
    // Avoid journal replay for these filesystems where a read-only mount
    // alone is insufficient. If a driver rejects the request, fail closed
    // instead of silently retrying with weaker options.
    match fs {
        "ext3" | "ext4" => "ro,nosuid,nodev,noexec,noload",
        "xfs" => "ro,nosuid,nodev,noexec,norecovery",
        "btrfs" => "ro,nosuid,nodev,noexec,rescue=nologreplay",
        "f2fs" => "ro,nosuid,nodev,noexec,disable_roll_forward",
        _ => "ro,nosuid,nodev,noexec",
    }
}
fn options(m: &mut Message, action: Action, fs: &str) -> io::Result<()> {
    m.open(b'a',"{sv}")?;
    m.open(b'e',"sv")?; m.append_str("auth.no_user_interaction")?;
    m.open(b'v',"b")?; m.append_bool(true)?; m.close()?; m.close()?;
    if matches!(action, Action::Mount | Action::MountWritable) {
        m.open(b'e',"sv")?; m.append_str("options")?;
        m.open(b'v',"s")?; m.append_str(if action == Action::MountWritable { "rw,nosuid,nodev,noexec" } else { mount_options(fs) })?; m.close()?; m.close()?;
    }
    m.close()
}
fn native_execute(volume: &Volume, action: Action, device: &Device) -> Outcome {
    let Some(user)=storage::native_user() else { return Outcome::Refused };
    let Ok(bus)=Bus::open() else { return Outcome::Unavailable };
    let Ok(owner)=root_owner(&bus,UDISKS) else { return Outcome::Unavailable };
    if active_local(&bus).is_err() { return Outcome::Refused; }
    let authorize=|| -> io::Result<Plan> {
        let members=device.members()?;
        let mounts=storage_device::drive_mounts(device,&members,&user)?;
        if action==Action::Eject && !device.single_usb_disk()? { return Err(bad()); }
        let snapshot=objects(&bus,&owner)?;
        plan(&snapshot,volume,action,device,&members,&mounts)
    };
    let Ok(first)=authorize() else { return Outcome::Refused };
    // Re-observe the exact kernel incarnation, service owner, policy and
    // object properties immediately before the one explicit request.
    if active_local(&bus).is_err() || root_owner(&bus,UDISKS).ok().as_ref()!=Some(&owner)
        || authorize().ok().as_ref()!=Some(&first) || !device.alive()
        || storage::native_user().as_ref()!=Some(&user) {
        return Outcome::Refused;
    }
    let (path,iface,method)=match action {
        Action::Mount | Action::MountWritable => (&first.block_path,FILESYSTEM,"Mount"),
        Action::Unmount => (&first.block_path,FILESYSTEM,"Unmount"),
        Action::Eject => (&first.drive_path,DRIVE,"PowerOff"),
    };
    let Ok(mut message)=bus.new_call(&owner,path,iface,method) else { return Outcome::Unavailable };
    if options(&mut message,action,first.block.fs_type.as_deref().unwrap_or("")).is_err() { return Outcome::Refused; }
    let Ok(mut reply)=bus.call_storage_message(&message) else { return Outcome::Verify };
    let returned_path=if matches!(action, Action::Mount | Action::MountWritable) {
        let Ok(p)=reply.read_str(4096) else { return Outcome::Verify };
        Some(PathBuf::from(p))
    } else { None };
    if !reply.end().unwrap_or(false) || root_owner(&bus,UDISKS).ok().as_ref()!=Some(&owner) { return Outcome::Verify; }
    // Success is reported only after the expected independently observed
    // state, not a method return or optimistic UI change.
    for _ in 0..20 {
        if action==Action::Eject {
            if !device.alive() { return Outcome::Ejected; }
        } else if device.alive() {
            if let Ok(mounts)=storage::read_mounts() {
                let found:Vec<_>=mounts.iter().filter(|m|storage_device::mounted_number(m)==Some(device.number)).collect();
                match action {
                    Action::Mount if found.len()==1 && found[0].safe_flags && returned_path.as_ref()==Some(&found[0].target)
                        && storage_device::private_mount(&found[0].target,&user) => return Outcome::Mounted,
                    Action::MountWritable if found.len()==1 && found[0].write_safe && returned_path.as_ref()==Some(&found[0].target)
                        && storage_device::private_mount(&found[0].target,&user) => return Outcome::MountedWritable,
                    Action::Unmount if found.is_empty() => return Outcome::Unmounted,
                    _=>{},
                }
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
    Outcome::Verify
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_target_never_dispatches_and_success_only_for_observed_result() {
        assert_eq!(Outcome::Verify.status().2,true);
        assert_eq!(success(Action::Eject),Outcome::Ejected);
        assert!(bytes_path(b"/dev/sda1\0".to_vec()).is_ok());
        assert!(bytes_path(b"/dev/sda1".to_vec()).is_err());
        assert!(bytes_path(b"/dev/a\0b\0".to_vec()).is_err());
        assert!(mount_options("ext4").ends_with(",noload"));
        assert!(mount_options("btrfs").ends_with(",rescue=nologreplay"));
    }
    #[test]
    fn policy_mount_and_eject_reject_system_sibling_swap_state_and_changed_target() -> io::Result<()> {
        let tmp=tempfile::tempdir()?;
        std::fs::create_dir(tmp.path().join("USB-test"))?;
        let mut volume=storage::Catalog::Fixture(tmp.path().to_path_buf()).list()?.remove(0);
        let device=Device { number:libc::makedev(8,17), name:"sdb1".into(),
            sys:"/sys/fake/sdb1".into(), disk:"/sys/fake/sdb".into(), diskseq:42 };
        let parent_num=libc::makedev(8,16);
        let members=HashSet::from([device.number,parent_num]);
        let dp="/org/freedesktop/UDisks2/drives/test_drive".to_owned();
        let bp="/org/freedesktop/UDisks2/block_devices/sdb1".to_owned();
        let pp="/org/freedesktop/UDisks2/block_devices/sdb".to_owned();
        let mut o=Objects::default();
        o.drives.insert(dp.clone(),Drive {bus:Some("usb".into()),removable:Some(true),power_off:Some(true),sibling:Some("group".into())});
        let block=Block {number:Some(device.number),device:Some(b"/dev/sdb1\0".to_vec()),drive:Some(dp.clone()),
            system:Some(false),ignored:Some(false),usage:Some("filesystem".into()),fs_type:Some("exfat".into()),
            uuid:Some("UUID-fixture".into()),crypto:Some("/".into()),mounted:Some(Vec::new())};
        o.blocks.insert(bp.clone(),block.clone());
        o.blocks.insert(pp.clone(),Block {number:Some(parent_num),drive:Some(dp.clone()),system:Some(false),
            ignored:Some(false),crypto:Some("/".into()),..Default::default()});
        // Separate real fixture directory is present, but logically unmounted.
        let mounted=volume.clone();
        volume.root=None;
        assert!(plan(&o,&volume,Action::Mount,&device,&members,&[]).is_ok());
        assert!(plan(&o,&volume,Action::Eject,&device,&members,&[]).is_ok());
        o.blocks.get_mut(&pp).unwrap().system=Some(true);
        assert!(plan(&o,&volume,Action::Mount,&device,&members,&[]).is_err());
        o.blocks.get_mut(&pp).unwrap().system=Some(false);
        o.blocks.get_mut(&bp).unwrap().ignored=Some(true);
        assert!(plan(&o,&volume,Action::Mount,&device,&members,&[]).is_err());
        o.blocks.insert(bp.clone(),block.clone());
        o.drives.get_mut(&dp).unwrap().bus=Some("sata".into());
        assert!(plan(&o,&volume,Action::Mount,&device,&members,&[]).is_err());
        o.drives.get_mut(&dp).unwrap().bus=Some("usb".into());
        o.drives.insert("/org/freedesktop/UDisks2/drives/other".into(),o.drives[&dp].clone());
        assert!(plan(&o,&volume,Action::Eject,&device,&members,&[]).is_err());
        o.drives.remove("/org/freedesktop/UDisks2/drives/other");
        o.blocks.get_mut(&bp).unwrap().device=Some(b"/dev/sdc1\0".to_vec());
        assert!(plan(&o,&volume,Action::Mount,&device,&members,&[]).is_err());
        o.blocks.insert(bp.clone(),block);
        let target=mounted.root.clone().unwrap();
        o.blocks.get_mut(&bp).unwrap().mounted=Some(vec![target.clone()]);
        let k=storage::Mount {id:14,device:"8:17".into(),target:target.clone(),source:"/nonexistent".into(),
            filesystem:"exfat".into(),read_only:true,safe_flags:true,write_safe:false};
        assert!(plan(&o,&mounted,Action::Unmount,&device,&members,&[k.clone()]).is_ok());
        assert!(plan(&o,&volume,Action::Eject,&device,&members,&[k.clone()]).is_err());
        assert!(plan(&o,&volume,Action::Mount,&device,&members,&[k]).is_err());
        std::fs::rename(&target,tmp.path().join("removed"))?;
        std::fs::create_dir(&target)?;
        assert!(plan(&o,&mounted,Action::Unmount,&device,&members,&[]).is_err());
        Ok(())
    }

    #[test]
    fn typed_object_manager_snapshot_parses_device_number_and_mount_points() -> io::Result<()> {
        let (bus,_peer)=Bus::isolated()?;
        let mut m=bus.new_call(":1.1","/test","org.freedesktop.DBus.ObjectManager","GetManagedObjects")?;
        fn prop(m:&mut Message,key:&str,sig:&str,build:impl FnOnce(&mut Message)->io::Result<()>) -> io::Result<()> {
            m.open(b'e',"sv")?; m.append_str(key)?; m.open(b'v',sig)?;
            build(m)?; m.close()?; m.close()
        }
        m.open(b'a',"{oa{sa{sv}}}")?;
        m.open(b'e',"oa{sa{sv}}")?; m.append_path("/org/freedesktop/UDisks2/block_devices/sdb1")?;
        m.open(b'a',"{sa{sv}}")?;
        m.open(b'e',"sa{sv}")?; m.append_str(BLOCK)?; m.open(b'a',"{sv}")?;
        prop(&mut m,"DeviceNumber","t",|m| m.append_u64(libc::makedev(8,17)))?;
        prop(&mut m,"Device","ay",|m| m.append_bytes(b"/dev/sdb1\0"))?;
        prop(&mut m,"HintSystem","b",|m|m.append_bool(false))?;
        prop(&mut m,"Unrelated","s",|m|m.append_str("skip this"))?;
        m.close()?;m.close()?;
        m.open(b'e',"sa{sv}")?;m.append_str(FILESYSTEM)?;m.open(b'a',"{sv}")?;
        prop(&mut m,"MountPoints","aay",|m| {
            m.open(b'a',"ay")?;m.append_bytes(b"/run/media/veyra/USB\0")?;m.close()
        })?;
        m.close()?;m.close()?;
        m.close()?;m.close()?;
        m.open(b'e',"oa{sa{sv}}")?;m.append_path("/org/freedesktop/UDisks2/drives/example")?;
        m.open(b'a',"{sa{sv}}")?;
        m.open(b'e',"sa{sv}")?;m.append_str(DRIVE)?;m.open(b'a',"{sv}")?;
        prop(&mut m,"ConnectionBus","s",|m|m.append_str("usb"))?;
        prop(&mut m,"CanPowerOff","b",|m|m.append_bool(true))?;
        m.close()?;m.close()?;m.close()?;m.close()?;m.close()?;
        m.seal_for_test()?;
        let parsed=parse_objects(&mut m)?;
        let b=&parsed.blocks["/org/freedesktop/UDisks2/block_devices/sdb1"];
        assert_eq!(b.number,Some(libc::makedev(8,17)));
        assert_eq!(b.mounted,Some(vec![PathBuf::from("/run/media/veyra/USB")]));
        assert_eq!(parsed.drives["/org/freedesktop/UDisks2/drives/example"].bus.as_deref(),Some("usb"));
        Ok(())
    }

    #[test]
    fn options_are_serialized_in_isolated_bus() {
        let (bus,_peer)=Bus::isolated().unwrap();
        for action in [Action::MountWritable,Action::Mount,Action::Unmount,Action::Eject] {
            let mut message=bus.new_call(":1.1","/test",FILESYSTEM,"Mount").unwrap();
            options(&mut message,action,"exfat").unwrap();
            message.seal_for_test().unwrap();
            assert!(message.enter(b'a',"{sv}").unwrap());
            assert!(message.enter(b'e',"sv").unwrap());
            assert_eq!(message.read_str(80).unwrap(),"auth.no_user_interaction");
            assert!(variant(&mut message,"b",Message::read_bool).unwrap());
            message.exit().unwrap();
            if matches!(action,Action::Mount|Action::MountWritable) {
                assert!(message.enter(b'e',"sv").unwrap());
                assert_eq!(message.read_str(80).unwrap(),"options");
                assert_eq!(variant(&mut message,"s",|m|m.read_str(80)).unwrap(),
                    if action==Action::MountWritable {"rw,nosuid,nodev,noexec"} else {"ro,nosuid,nodev,noexec"});
                message.exit().unwrap();
            }
            assert!(message.end().unwrap());
            message.exit().unwrap();
            assert!(message.end().unwrap());
        }
    }
}
