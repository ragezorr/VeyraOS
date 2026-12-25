//! Kernel identities for removable USB devices. Metadata only; never open a
//! raw block device. The actual privileged operation is delegated to UDisks.
use std::{
    fs, io,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    collections::HashSet,
};
use super::storage::{self, Mount};

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub(super) struct Device {
    pub number: u64,
    pub name: String,
    pub sys: PathBuf,
    pub disk: PathBuf,
    pub diskseq: u64,
}
fn bad() -> io::Error { io::Error::other("device identity or scope changed") }
pub(super) fn dev_number(text: &str) -> Option<u64> {
    let (major, minor) = text.trim().split_once(':')?;
    Some(libc::makedev(major.parse().ok()?, minor.parse().ok()?))
}
pub(super) fn block_number(path: &Path) -> Option<u64> {
    let meta = fs::metadata(path).ok()?;
    meta.file_type().is_block_device().then_some(meta.rdev())
}
fn node_number(node: &Path) -> Option<u64> {
    dev_number(&fs::read_to_string(node.join("dev")).ok()?)
}
impl Device {
    pub fn capture(number: u64) -> Option<Self> {
        let sys = fs::canonicalize(format!("/sys/dev/block/{}:{}", libc::major(number), libc::minor(number))).ok()?;
        if !sys.starts_with("/sys/devices") || node_number(&sys)? != number { return None; }
        let name = sys.file_name()?.to_str()?.to_owned();
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') { return None; }
        if block_number(&Path::new("/dev").join(&name))? != number { return None; }
        let disk = if sys.join("partition").is_file() { sys.parent()?.to_path_buf() } else { sys.clone() };
        // Require a physical USB ancestor, not merely a user-supplied
        // udev label or a removable-looking name.
        if !disk.ancestors().take(20).any(|p| fs::read_link(p.join("subsystem"))
            .ok().is_some_and(|s| s.file_name().is_some_and(|n| n == "usb"))) {
            return None;
        }
        let diskseq = fs::read_to_string(disk.join("diskseq")).ok()?.trim().parse::<u64>().ok()?;
        if diskseq == 0 { return None; }
        Some(Self { number, name, sys, disk, diskseq })
    }
    pub fn alive(&self) -> bool { Self::capture(self.number).as_ref() == Some(self) }
    pub fn single_usb_disk(&self) -> io::Result<bool> {
        let usb_root = |node: &Path| node.ancestors().take(20)
            .find(|p| p.join("idVendor").is_file() && p.join("idProduct").is_file()).map(Path::to_path_buf);
        let root = usb_root(&self.disk).ok_or_else(bad)?;
        let mut count = 0;
        for (i, entry) in fs::read_dir("/sys/class/block")?.enumerate() {
            if i >= 512 { return Err(bad()); }
            let node = fs::canonicalize(entry?.path())?;
            if node.join("partition").is_file() { continue; }
            if usb_root(&node).as_ref() == Some(&root) { count += 1; }
        }
        Ok(count == 1)
    }
    pub fn members(&self) -> io::Result<HashSet<u64>> {
        if !self.alive() { return Err(bad()); }
        let mut nodes = vec![self.disk.clone()];
        for result in fs::read_dir(&self.disk)?.take(513) {
            let entry = result?;
            let node = entry.path();
            if node.join("partition").is_file() { nodes.push(node); }
            if nodes.len() > 512 { return Err(bad()); }
        }
        let mut set = HashSet::new();
        for node in &nodes {
            let number = node_number(node).ok_or_else(bad)?;
            set.insert(number);
            // A crypt/LVM/RAID/swap-bearing dependency is never detached.
            if fs::read_dir(node.join("holders"))?.next().is_some() { return Err(bad()); }
            let props = fs::read_to_string(format!("/run/udev/data/b{}:{}", libc::major(number), libc::minor(number))).unwrap_or_default();
            if props.lines().any(|line| line == "E:ID_FS_LABEL=VEYRA_LIVE") { return Err(bad()); }
        }
        if !set.contains(&self.number) { return Err(bad()); }
        Ok(set)
    }
}
pub(super) fn mounted_number(m: &Mount) -> Option<u64> {
    if Path::new(&m.source).starts_with("/dev") {
        if let Some(dev) = block_number(Path::new(&m.source)) { return Some(dev); }
    }
    dev_number(&m.device)
}
pub(super) fn private_mount(path: &Path, user: &str) -> bool {
    if user.is_empty() || !user.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-') { return false; }
    let parent = Path::new("/run/media").join(user);
    path.starts_with(&parent) && path != parent && path.components().count() == parent.components().count() + 1
}
pub(super) fn drive_mounts(device: &Device, members: &HashSet<u64>, user: &str) -> io::Result<Vec<Mount>> {
    let mounts = storage::read_mounts()?;
    let related: Vec<_> = mounts.iter().filter(|m| mounted_number(m).is_some_and(|n| members.contains(&n))).cloned().collect();
    if related.iter().any(|m| !private_mount(&m.target, user)) { return Err(bad()); }
    // Nested mounts under a selected USB volume are not silently unmounted.
    if related.iter().any(|m| mounts.iter().any(|n| n.target != m.target && n.target.starts_with(&m.target))) {
        return Err(bad());
    }
    let swaps = fs::read_to_string("/proc/swaps")?;
    for line in swaps.lines().skip(1) {
        let Some(raw) = line.split_whitespace().next() else { continue };
        let path = storage::unescape(raw.as_bytes()).map(PathBuf::from).ok_or_else(bad)?;
        if block_number(&path).is_some_and(|n| members.contains(&n))
            || related.iter().any(|m| path.starts_with(&m.target)) {
            return Err(bad());
        }
    }
    // A boot/system/admin fstab entry may override mount options. Refuse
    // all USB partitions registered in fstab, including UUID/LABEL aliases.
    let fstab = fs::read_to_string("/etc/fstab")?;
    for line in fstab.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') { continue; }
        let Some(raw) = line.split_whitespace().next() else { continue };
        let source = storage::unescape(raw.as_bytes()).ok_or_else(bad)?;
        let text = source.to_string_lossy();
        let path = if text.starts_with("/dev/") { PathBuf::from(&source) }
            else if let Some((kind, value)) = text.split_once('=') {
                let group = match kind { "UUID" => "by-uuid", "LABEL" => "by-label",
                    "PARTUUID" => "by-partuuid", "PARTLABEL" => "by-partlabel", _ => continue };
                if value.is_empty() || value.contains('/') || value == "." || value == ".." { return Err(bad()); }
                Path::new("/dev/disk").join(group).join(value.trim_matches('"'))
            } else { continue };
        if block_number(&path).is_some_and(|n| members.contains(&n)) { return Err(bad()); }
    }
    if !device.alive() { return Err(bad()); }
    Ok(related)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scope_is_exact_per_user_private_mount() {
        assert!(private_mount(Path::new("/run/media/veyra/USB"), "veyra"));
        for name in ["/", "/home", "/boot", "/mnt/USB", "/run/archiso/bootmnt",
            "/run/media/other/USB", "/run/media/veyra", "/run/media/veyra/USB/nested"] {
            assert!(!private_mount(Path::new(name), "veyra"));
        }
        assert!(!private_mount(Path::new("/run/media/veyra/USB"), "../veyra"));
    }
    #[test]
    fn non_usb_and_non_device_refused() {
        assert!(Device::capture(libc::makedev(0,0)).is_none());
        assert!(block_number(Path::new("/")).is_none());
        assert_eq!(dev_number("8:1"), Some(libc::makedev(8,1)));
        assert!(dev_number("8:bad").is_none());
    }
}
