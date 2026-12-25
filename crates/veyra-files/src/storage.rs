//! Read-only discovery and navigation of Linux storage. No mounting,
//! unmounting, device reads, privileges, or shell commands.
use std::{
    ffi::{CString, OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::{fd::{AsRawFd, FromRawFd}, unix::{ffi::{OsStrExt, OsStringExt}, fs::{MetadataExt, OpenOptionsExt}}},
    path::{Component, Path, PathBuf},
};

const MAX_MOUNTINFO: u64 = 2 * 1024 * 1024;
const MAX_VOLUMES: usize = 128;
const MAX_DEVICES: usize = 512;

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub(super) struct Identity {
    mount: u64,
    unique_mount: u64,
    device: u64,
    inode: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub(super) struct Volume {
    pub key: OsString,
    pub label: String,
    pub filesystem: String,
    pub size: Option<u64>,
    pub root: Option<PathBuf>,
    identity: Option<Identity>,
    pub control: Option<Control>,
    pub writable: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Action { Mount, MountWritable, Unmount, Eject }
impl Action {
    pub fn label(self) -> &'static str {
        match self { Self::Mount => "Подключить", Self::MountWritable => "Для записи", Self::Unmount => "Отключить", Self::Eject => "Извлечь" }
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub(super) enum Control {
    Native(super::storage_device::Device),
    Fixture { path: PathBuf, id: Identity },
}
impl Volume {
    pub fn actions(&self) -> Vec<Action> {
        if self.control.is_none() { return Vec::new(); }
        if self.browsable() { vec![Action::Unmount] } else { vec![Action::MountWritable, Action::Mount, Action::Eject] }
    }
    pub fn browsable(&self) -> bool { self.root.is_some() && self.identity.is_some() }
    pub fn pin(&self, parts: &[OsString]) -> io::Result<File> {
        let root = self.root.as_ref().ok_or_else(bad)?;
        let expected = self.identity.as_ref().ok_or_else(bad)?;
        let mut fd = absolute_pin(root)?;
        if identity(&fd)? != *expected { return Err(bad()); }
        for (index, part) in parts.iter().enumerate() {
            if root == Path::new("/") && index == 0 && forbidden_system_child(part) {
                return Err(bad());
            }
            fd = child(&fd, part, true)?;
            let info = identity(&fd)?;
            if info.unique_mount != expected.unique_mount || info.device != expected.device {
                return Err(bad());
            }
        }
        // The visible mount point must still identify the same incarnation.
        if identity(&absolute_pin(root)?)? != *expected { return Err(bad()); }
        Ok(fd)
    }
    pub fn pin_regular_file(&self, parts: &[OsString], name: &OsStr) -> io::Result<File> {
        let parent = self.pin(parts)?;
        let fd = child_type(&parent, name, true, false)?;
        let expected = self.identity.as_ref().ok_or_else(bad)?;
        let actual = identity(&fd)?;
        if !fd.metadata()?.is_file() || actual.unique_mount != expected.unique_mount
            || actual.device != expected.device {
            return Err(bad());
        }
        Ok(fd)
    }
    pub fn transfer_allowed(&self, writing: bool) -> bool {
        let Some(root) = self.root.as_ref() else { return false };
        if !self.alive() || (writing && !self.writable) { return false; }
        match &self.control {
            Some(Control::Native(device)) => {
                let Some(user) = native_user() else { return false };
                let Ok(members) = device.members() else { return false };
                let Ok(mounts) = super::storage_device::drive_mounts(device, &members, &user) else { return false };
                let matching: Vec<_> = mounts.iter().filter(|m| super::storage_device::mounted_number(m) == Some(device.number)).collect();
                matching.len() == 1 && &matching[0].target == root
                    && self.identity.as_ref().is_some_and(|id| matching[0].id == id.mount)
                    && (!writing || matching[0].write_safe)
            }
            Some(Control::Fixture {path, id}) => {
                let Catalog::Fixture(fixture) = Catalog::current() else { return false };
                if root != path || path.parent() != Some(fixture.as_path()) { return false; }
                let Ok(fd) = absolute_pin(path) else { return false };
                if identity(&fd).ok().as_ref() != Some(id) { return false; }
                let marker = |name| fs::symlink_metadata(format!("/proc/self/fd/{}/{}", fd.as_raw_fd(), name))
                    .is_ok_and(|m| m.is_file());
                !marker(".unmounted") && !marker(".ejected") && (!writing || marker(".writable"))
            }
            None => false,
        }
    }
    pub fn alive(&self) -> bool { self.pin(&[]).is_ok() }
}

#[derive(Clone, Debug)]
pub(super) enum Catalog {
    Disabled,
    Native,
    Fixture(PathBuf),
}
impl Catalog {
    pub fn current() -> Self {
        if native_session() && std::env::var_os("VEYRA_FILES_START_DIR").is_none() {
            return Self::Native;
        }
        // Developer-only fixture. Never interpret an environment-supplied
        // arbitrary host path as a real disk or allow it outside private HOME.
        if cfg!(debug_assertions) {
            if let (Some(path), Some(home)) = (std::env::var_os("VEYRA_FILES_STORAGE_FIXTURE"), std::env::var_os("HOME")) {
                let (path, home) = (PathBuf::from(path), PathBuf::from(home));
                if let (Ok(p), Ok(h)) = (path.canonicalize(), home.canonicalize()) {
                    if p == path && p != h && p.starts_with(&h)
                        && fs::metadata(&p).is_ok_and(|m| m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o077 == 0) {
                        return Self::Fixture(p);
                    }
                }
            }
        }
        Self::Disabled
    }
    pub fn enabled(&self) -> bool { !matches!(self, Self::Disabled) }
    pub fn list(&self) -> io::Result<Vec<Volume>> {
        match self {
            Self::Disabled => Ok(Vec::new()),
            Self::Native => native_volumes(),
            Self::Fixture(root) => fixture_volumes(root),
        }
    }
}

fn bad() -> io::Error { io::Error::other("storage location changed or is unavailable") }

fn root_regular(meta: &fs::Metadata) -> bool {
    meta.is_file() && meta.uid() == 0 && meta.mode() & 0o022 == 0
}
fn native_session() -> bool { native_user().is_some() }

pub(super) fn native_user() -> Option<String> {
    const EXE: &str = "/opt/veyra/bin/veyra-files";
    if unsafe { libc::geteuid() } != 1000
        || fs::read_link("/proc/self/exe").ok().as_deref() != Some(Path::new(EXE))
        || !fs::symlink_metadata(EXE).is_ok_and(|m| root_regular(&m))
        || std::env::var_os("VEYRA_FILES_START_DIR").is_some() {
        return None;
    }
    let file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open("/etc/veyra/native-session").ok()?;
    if !file.metadata().is_ok_and(|m| root_regular(&m)) { return None; }
    let mut text = String::new();
    file.take(128).read_to_string(&mut text).ok()?;
    let (kind, user) = text.strip_suffix('\n')?.split_once(':')?;
    if !matches!(kind, "live" | "password" | "passwordless")
        || (kind == "live" && user != "veyra")
        || user.is_empty() || user.len() > 32 || !user.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_') {
        return None;
    }
    let name = CString::new(user).ok()?;
    let mut record = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut result = std::ptr::null_mut();
    let mut buf = [0u8; 4096];
    let matches = unsafe { libc::getpwnam_r(name.as_ptr(), record.as_mut_ptr(), buf.as_mut_ptr().cast(), buf.len(), &mut result) == 0
        && !result.is_null() && record.assume_init().pw_uid == 1000 };
    matches.then(|| user.to_owned())
}

fn child(parent: &File, name: &OsStr, same_mount: bool) -> io::Result<File> {
    child_type(parent, name, same_mount, true)
}
fn child_type(parent: &File, name: &OsStr, same_mount: bool, directory: bool) -> io::Result<File> {
    let mut components = Path::new(name).components();
    if !matches!(components.next(), Some(Component::Normal(n)) if n == name) || components.next().is_some() {
        return Err(bad());
    }
    let name = CString::new(name.as_bytes())?;
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC
        | if directory { libc::O_DIRECTORY } else { 0 }) as u64;
    how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_MAGICLINKS;
    if same_mount { how.resolve |= libc::RESOLVE_NO_XDEV; }
    let fd = unsafe { libc::syscall(libc::SYS_openat2, parent.as_raw_fd(), name.as_ptr(), &how, std::mem::size_of::<libc::open_how>()) };
    if fd < 0 { Err(io::Error::last_os_error()) } else { Ok(unsafe { File::from_raw_fd(fd as i32) }) }
}
fn absolute_pin(path: &Path) -> io::Result<File> {
    if !path.is_absolute() { return Err(bad()); }
    let mut fd = File::open("/")?;
    for part in path.components().skip(1) {
        let Component::Normal(name) = part else { return Err(bad()); };
        fd = child(&fd, name, false)?;
    }
    Ok(fd)
}
pub(super) fn mount_id(file: &File, mask: u32) -> io::Result<u64> {
    let mut value: libc::statx = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statx(file.as_raw_fd(), c"".as_ptr(),
        libc::AT_EMPTY_PATH | libc::AT_NO_AUTOMOUNT, mask, &mut value) };
    if rc != 0 { return Err(io::Error::last_os_error()); }
    if value.stx_mask & mask == 0 { return Err(bad()); }
    Ok(value.stx_mnt_id)
}
fn identity(file: &File) -> io::Result<Identity> {
    let meta = file.metadata()?;
    Ok(Identity {
        mount: mount_id(file, libc::STATX_MNT_ID)?,
        // Unlike the legacy mount id, this value cannot be reused during
        // the kernel lifetime. Fail closed if unsupported.
        unique_mount: mount_id(file, libc::STATX_MNT_ID_UNIQUE)?,
        device: meta.dev(), inode: meta.ino(),
    })
}

pub(super) fn forbidden_system_child(name: &OsStr) -> bool {
    matches!(name.as_bytes(), b"proc" | b"sys" | b"dev" | b"run" | b"boot" | b"efi")
}
fn clean_label(text: &OsStr) -> String {
    text.to_string_lossy().chars().filter(|c| !c.is_control()
        && !matches!(*c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).take(100).collect()
}
pub(super) fn unescape(input: &[u8]) -> Option<OsString> {
    let mut result = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'\\' {
            let seq = input.get(i + 1..i + 4)?;
            let value = match seq { b"040" => b' ', b"011" => b'\t', b"012" => b'\n', b"134" => b'\\', _ => return None };
            result.push(value);
            i += 4;
        } else {
            result.push(input[i]);
            i += 1;
        }
    }
    Some(OsString::from_vec(result))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Mount {
    pub id: u64,
    pub device: String,
    pub target: PathBuf,
    pub source: OsString,
    pub filesystem: String,
    pub read_only: bool,
    pub safe_flags: bool,
    pub write_safe: bool,
}
fn parse_mountinfo(bytes: &[u8]) -> Vec<Mount> {
    let mut result = Vec::new();
    for line in bytes.split(|b| *b == b'\n') {
        let cols: Vec<&[u8]> = line.split(|b| *b == b' ').collect();
        let Some(separator) = cols.iter().position(|c| *c == b"-") else { continue };
        if separator < 6 || cols.len() < separator + 4 { continue; }
        let Some(id) = std::str::from_utf8(cols[0]).ok().and_then(|s| s.parse().ok()) else { continue };
        let Some(target) = unescape(cols[4]).map(PathBuf::from) else { continue };
        let Some(source) = unescape(cols[separator+2]) else { continue };
        let Ok(fs) = std::str::from_utf8(cols[separator+1]) else { continue };
        let Ok(device) = std::str::from_utf8(cols[2]) else { continue };
        if target.is_absolute() && !target.components().any(|p| matches!(p, Component::ParentDir | Component::CurDir)) {
            result.push(Mount { id, device: device.into(), target, source, filesystem: fs.into(),
                read_only: cols[5].split(|b| *b == b',').any(|tag| tag == b"ro"),
                safe_flags: [b"ro".as_slice(), b"nosuid", b"nodev", b"noexec"].iter()
                    .all(|option| cols[5].split(|b| *b == b',').any(|tag| tag == *option)),
                write_safe: [b"rw".as_slice(), b"nosuid", b"nodev", b"noexec"].iter()
                    .all(|option| cols[5].split(|b| *b == b',').any(|tag| tag == *option)) });
        }
    }
    result
}
pub(super) fn local_filesystem(fs: &str) -> bool {
    matches!(fs, "ext2" | "ext3" | "ext4" | "btrfs" | "xfs" | "f2fs" |
        "vfat" | "exfat" | "ntfs" | "ntfs3" | "fuseblk" | "iso9660" | "udf" | "hfsplus")
}
fn exposed_mount(m: &Mount) -> bool {
    if m.target == Path::new("/") {
        return local_filesystem(&m.filesystem) || matches!(m.filesystem.as_str(), "overlay" | "tmpfs");
    }
    if ["/proc", "/sys", "/dev", "/boot", "/efi"].iter().any(|p| m.target.starts_with(p))
        || (m.target.starts_with("/run") && !m.target.starts_with("/run/media")) {
        return false;
    }
    local_filesystem(&m.filesystem) && (Path::new(&m.source).starts_with("/dev")
        || m.target.starts_with("/media") || m.target.starts_with("/mnt") || m.target.starts_with("/run/media"))
}
fn total_size(file: &File) -> Option<u64> {
    let mut value: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatvfs(file.as_raw_fd(), &mut value) } == 0 {
        (value.f_blocks as u64).checked_mul(value.f_frsize as u64)
    } else { None }
}
fn eligible_control(number: u64, user: &str) -> Option<Control> {
    use super::storage_device::{Device, drive_mounts};
    let device = Device::capture(number)?;
    let members = device.members().ok()?;
    drive_mounts(&device, &members, user).ok()?;
    Some(Control::Native(device))
}
fn mounted_volume(m: &Mount, user: Option<&str>) -> Option<Volume> {
    let fd = absolute_pin(&m.target).ok()?;
    let id = identity(&fd).ok()?;
    if id.mount != m.id { return None; }
    let mut name = if m.target == Path::new("/") { "Системный диск".into() }
        else if m.target == Path::new("/home") { "Домашний том".into() }
        else { clean_label(m.target.as_os_str()) };
    if m.read_only { name.push_str(" (RO)"); }
    Some(Volume {
        key: format!("mount:{}:{}", id.unique_mount, id.inode).into(),
        label: name, filesystem: m.filesystem.clone(), size: total_size(&fd),
        root: Some(m.target.clone()), identity: Some(id), writable: m.write_safe,
        control: user.and_then(|u| {
            if !super::storage_device::private_mount(&m.target, u) { return None; }
            eligible_control(super::storage_device::mounted_number(m)?, u)
        }),
    })
}
pub(super) fn read_mounts() -> io::Result<Vec<Mount>> {
    let mut bytes = Vec::new();
    File::open("/proc/self/mountinfo")?.take(MAX_MOUNTINFO + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_MOUNTINFO { return Err(bad()); }
    Ok(parse_mountinfo(&bytes))
}
fn native_volumes() -> io::Result<Vec<Volume>> {
    let mounts = read_mounts()?;
    let user = native_user();
    let mut volumes: Vec<_> = mounts.iter().filter(|m| exposed_mount(m))
        .filter_map(|m| mounted_volume(m, user.as_deref())).take(MAX_VOLUMES).collect();
    // sysfs/udev metadata only: no probing block device bytes. A device that
    // is already mounted anywhere is not presented as unmounted.
    let mut mounted = std::collections::HashSet::new();
    for m in &mounts {
        mounted.insert(m.device.clone());
        if Path::new(&m.source).starts_with("/dev") {
            if let Ok(meta) = fs::metadata(Path::new(&m.source)) {
                let d = meta.rdev();
                mounted.insert(format!("{}:{}", libc::major(d), libc::minor(d)));
            }
        }
    }
    if let Ok(devices) = fs::read_dir("/sys/class/block") {
        for item in devices.take(MAX_DEVICES).filter_map(Result::ok) {
            if volumes.len() >= MAX_VOLUMES { break; }
            let node = item.path();
            let Ok(dev) = fs::read_to_string(node.join("dev")) else { continue };
            let dev = dev.trim();
            if !dev.split_once(':').is_some_and(|(a,b)| !a.is_empty() && !b.is_empty()
                && a.bytes().all(|c| c.is_ascii_digit()) && b.bytes().all(|c| c.is_ascii_digit())) || mounted.contains(dev) { continue; }
            let Ok(file) = File::open(format!("/run/udev/data/b{dev}")) else { continue };
            let mut props = String::new();
            if file.take(65536).read_to_string(&mut props).is_err() { continue; }
            let prop = |key: &str| props.lines().find_map(|line| line.strip_prefix(key));
            let Some(fs) = prop("E:ID_FS_TYPE=").filter(|f| local_filesystem(f)) else { continue };
            let name = prop("E:ID_FS_LABEL=").filter(|s| !s.is_empty()).map(OsStr::new)
                .map(clean_label).unwrap_or_else(|| clean_label(&item.file_name()));
            let size = fs::read_to_string(node.join("size")).ok().and_then(|s| s.trim().parse::<u64>().ok()).and_then(|n| n.checked_mul(512));
            volumes.push(Volume {
                key: format!("device:{dev}").into(), label: format!("{name} (не смонтирован)"),
                filesystem: fs.into(), size, root: None, identity: None, writable: false,
                control: user.as_deref().and_then(|u| eligible_control(super::storage_device::dev_number(dev)?, u)),
            });
        }
    }
    volumes.sort_by(|a,b| a.root.is_none().cmp(&b.root.is_none()).then_with(|| a.label.cmp(&b.label)).then_with(|| a.key.cmp(&b.key)));
    volumes.dedup_by(|a,b| a.key == b.key);
    Ok(volumes)
}
fn fixture_volumes(root: &Path) -> io::Result<Vec<Volume>> {
    let root_fd = absolute_pin(root)?;
    let mut volumes = Vec::new();
    for item in fs::read_dir(format!("/proc/self/fd/{}", root_fd.as_raw_fd()))?.take(MAX_VOLUMES).filter_map(Result::ok) {
        if !item.file_type().is_ok_and(|t| t.is_dir()) { continue; }
        let name = item.file_name();
        if name.as_bytes().starts_with(b".") { continue; }
        let target = root.join(&name);
        let Ok(fd) = child(&root_fd, &name, true) else { continue; };
        let id = identity(&fd)?;
        let usb = name.as_bytes().starts_with(b"USB");
        let marker = |name: &str| fs::symlink_metadata(format!("/proc/self/fd/{}/{}", fd.as_raw_fd(), name)).is_ok_and(|m| m.is_file());
        if usb && marker(".ejected") { continue; }
        let mounted = !usb || !marker(".unmounted");
        volumes.push(Volume {
            key: format!("fixture:{}:{}", id.unique_mount, id.inode).into(),
            label: format!("Тест: {}{}", clean_label(&name), if mounted { "" } else { " (не смонтирован)" }),
            filesystem: "fixture".into(), size: None,
            root: mounted.then(|| target.clone()), identity: mounted.then(|| id.clone()),
            writable: usb && mounted && marker(".writable"),
            control: usb.then(|| Control::Fixture {path: target, id}),
        });
    }
    volumes.sort_by(|a,b| a.label.cmp(&b.label));
    Ok(volumes)
}

// The debug UI can exercise the same state machine without any system bus or
// physical device. Only private, explicitly configured fixture markers change.
pub(super) fn fixture_action(volume: &Volume, action: Action) -> io::Result<()> {
    let Control::Fixture { path, id } = volume.control.as_ref().ok_or_else(bad)? else { return Err(bad()) };
    let Catalog::Fixture(root) = Catalog::current() else { return Err(bad()) };
    if path.parent() != Some(root.as_path()) || !path.file_name().is_some_and(|n| n.as_bytes().starts_with(b"USB")) {
        return Err(bad());
    }
    let fd = absolute_pin(path)?;
    if identity(&fd)? != *id { return Err(bad()); }
    let marker = |name: &str| fs::symlink_metadata(format!("/proc/self/fd/{}/{}", fd.as_raw_fd(), name)).is_ok_and(|m| m.is_file());
    let mounted = !marker(".unmounted");
    if marker(".ejected") || mounted != volume.browsable() { return Err(bad()); }
    if matches!(action, Action::Mount | Action::MountWritable) && !mounted {
        if marker(".writable") && unsafe { libc::unlinkat(fd.as_raw_fd(), c".writable".as_ptr(), 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if action == Action::MountWritable {
            let new = unsafe { libc::openat(fd.as_raw_fd(), c".writable".as_ptr(),
                libc::O_WRONLY|libc::O_CREAT|libc::O_EXCL|libc::O_NOFOLLOW|libc::O_CLOEXEC,0o600) };
            if new < 0 { return Err(io::Error::last_os_error()); }
            drop(unsafe { File::from_raw_fd(new) });
        }
        if unsafe { libc::unlinkat(fd.as_raw_fd(), c".unmounted".as_ptr(), 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
    } else if (action == Action::Unmount && mounted) || (action == Action::Eject && !mounted) {
        let name = if action == Action::Unmount { c".unmounted" } else { c".ejected" };
        let new = unsafe { libc::openat(fd.as_raw_fd(), name.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o600) };
        if new < 0 { return Err(io::Error::last_os_error()); }
        drop(unsafe { File::from_raw_fd(new) });
    } else { return Err(bad()); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mountinfo_preserves_raw_paths_and_filters_kernel_mounts() {
        let rows = parse_mountinfo(b"25 1 8:2 / / rw - ext4 /dev/sda2 rw\n30 25 8:3 / /run/media/anc/My\\040USB rw - exfat /dev/sdb1 rw\n31 25 0:1 / /proc rw - proc proc rw\n32 25 8:1 / /boot/efi rw - vfat /dev/sda1 rw\n33 25 8:4 / /mnt/back\\134up rw - ntfs3 /dev/sdc1 rw\n");
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[1].target, Path::new("/run/media/anc/My USB"));
        assert_eq!(rows[4].target, Path::new("/mnt/back\\up"));
        assert_eq!(rows.iter().map(exposed_mount).collect::<Vec<_>>(), [true,true,false,false,true]);
        assert!(unescape(b"/bad\\777").is_none());
    }
    #[test]
    fn fixture_identity_refuses_path_replacement_and_links() -> io::Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().join("disk");
        fs::create_dir(&root)?;
        fs::create_dir(root.join("inside"))?;
        fs::write(root.join("inside/file.txt"), b"fixture")?;
        std::os::unix::fs::symlink("/tmp", root.join("link"))?;
        std::os::unix::fs::symlink(root.join("inside/file.txt"), root.join("file-link"))?;
        let v = fixture_volumes(t.path())?.remove(0);
        assert!(v.pin(&["inside".into()]).is_ok());
        assert!(v.pin(&["link".into()]).is_err());
        assert!(v.pin(&["..".into()]).is_err());
        assert!(v.pin_regular_file(&["inside".into()], OsStr::new("file.txt")).is_ok());
        assert!(v.pin_regular_file(&[], OsStr::new("file-link")).is_err());
        assert!(v.pin_regular_file(&[], OsStr::new("inside")).is_err());
        fs::rename(&root, t.path().join("removed"))?;
        fs::create_dir(&root)?;
        assert!(!v.alive());
        Ok(())
    }
    #[test]
    fn native_root_is_readable_and_mount_boundary_refused() {
        let list = native_volumes().unwrap();
        let root = list.iter().find(|v| v.root.as_deref() == Some(Path::new("/"))).unwrap();
        assert!(root.alive());
        assert!(root.pin(&["proc".into()]).is_err());
        assert!(root.pin(&["sys".into()]).is_err());
        assert!(root.pin(&["dev".into()]).is_err());
    }
}
