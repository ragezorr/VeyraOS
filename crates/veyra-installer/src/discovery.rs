//! Conservative, read-only candidate inventory for the next installer stage.
//! Discovery is not authorization to erase anything. No block device is opened,
//! no hardware identity is printed, no mount or partition command is run.
//! The later privileged worker must revalidate this snapshot using its own
//! verified device descriptor, all relevant mount namespaces and live-media graph.
use std::{
    collections::HashSet,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

type DevId = (u32, u32);
const MIN_BYTES: u64 = 16 * 1024 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq)]
pub struct Fingerprint {
    device: DevId,
    canonical_sysfs: PathBuf,
    bytes: u64,
    logical: u32,
    physical: u32,
    // Never expose in UI/logs; WWID preferred over serial.
    identity: String,
}
impl std::fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fingerprint")
            .field("device", &self.device)
            .field("bytes", &self.bytes)
            .field("logical", &self.logical)
            .field("physical", &self.physical)
            .field("identity", &"<redacted>")
            .finish_non_exhaustive()
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Protection {
    Unsupported,
    MountedOrSwap,
    ActiveStack,
    ReadOnly,
    Removable,
    SmallDisk,
    UnknownGeometry,
    MissingIdentity,
    Unreadable,
}
#[derive(Debug, Clone)]
pub struct DiskCandidate {
    pub name: String,
    pub bytes: u64,
    pub protection: Option<Protection>,
    pub fingerprint: Option<Fingerprint>,
}
impl DiskCandidate {
    pub fn eligible_for_review(&self) -> bool {
        self.protection.is_none() && self.fingerprint.is_some()
    }
}

fn dev_id(s: &str) -> Option<DevId> {
    let (a, b) = s.trim().split_once(':')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}
fn read(path: &Path, field: &str) -> io::Result<String> {
    fs::read_to_string(path.join(field)).map(|s| s.trim().to_owned())
}
fn number<T: std::str::FromStr>(path: &Path, field: &str) -> io::Result<T> {
    read(path, field)?
        .parse()
        .map_err(|_| io::Error::other("invalid sysfs numeric field"))
}
fn valid_disk_name(s: &str) -> bool {
    let digits = |v: &str| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit());
    let letters = |v: &str| !v.is_empty() && v.bytes().all(|b| b.is_ascii_lowercase());
    if let Some(n) = s.strip_prefix("nvme") {
        return n
            .split_once('n')
            .is_some_and(|(a, b)| digits(a) && digits(b));
    }
    s.strip_prefix("sd").is_some_and(letters) || s.strip_prefix("vd").is_some_and(letters)
}
fn mount_ids(text: &str) -> io::Result<HashSet<DevId>> {
    text.lines()
        .map(|l| {
            l.split_whitespace()
                .nth(2)
                .and_then(dev_id)
                .ok_or_else(|| io::Error::other("malformed mountinfo device id"))
        })
        .collect()
}
fn metadata_id(meta: &fs::Metadata, block: bool) -> DevId {
    let raw = if block { meta.rdev() } else { meta.dev() };
    (libc::major(raw), libc::minor(raw))
}
fn swap_ids(text: &str) -> io::Result<HashSet<DevId>> {
    use std::os::unix::fs::FileTypeExt;
    let mut ids = HashSet::new();
    for l in text.lines().skip(1) {
        let source = l
            .split_whitespace()
            .next()
            .ok_or_else(|| io::Error::other("malformed swaps entry"))?;
        // Linux escape sequences or an unreadable active swap can't be
        // safely attributed by this limited inventory; stop, do not guess.
        if source.contains('\\') || !source.starts_with('/') {
            return Err(io::Error::other("ambiguous swap source"));
        }
        let meta = fs::metadata(source)?;
        ids.insert(metadata_id(&meta, meta.file_type().is_block_device()));
    }
    Ok(ids)
}

fn nonempty(path: &Path) -> io::Result<bool> {
    Ok(fs::read_dir(path)?.next().transpose()?.is_some())
}
fn stable_identity(path: &Path) -> Option<String> {
    for field in ["wwid", "device/wwid", "device/serial", "serial"] {
        if let Ok(value) = read(path, field) {
            if !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control) {
                return Some(format!("{field}:{value}"));
            }
        }
    }
    None
}

fn inspect(sysfs: &Path, active: &HashSet<DevId>) -> io::Result<Vec<DiskCandidate>> {
    let mut nodes = Vec::new();
    for e in fs::read_dir(sysfs)? {
        let e = e?;
        let name = e
            .file_name()
            .into_string()
            .map_err(|_| io::Error::other("invalid block name"))?;
        let path = fs::canonicalize(e.path())?;
        let device = dev_id(&read(&path, "dev")?)
            .ok_or_else(|| io::Error::other("invalid device identity"))?;
        let partition = path.join("partition").exists();
        nodes.push((name, path, device, partition));
    }
    nodes.sort_by(|a, b| a.0.cmp(&b.0));
    let mut result = Vec::new();
    for (name, path, device, partition) in &nodes {
        if *partition {
            continue;
        }
        let bytes = number::<u64>(path, "size")
            .ok()
            .and_then(|n| n.checked_mul(512))
            .unwrap_or(0);
        let mut candidate = DiskCandidate {
            name: name.clone(),
            bytes,
            protection: None,
            fingerprint: None,
        };
        let check = || -> Result<Fingerprint, Protection> {
            if !valid_disk_name(name) || path.components().any(|x| x.as_os_str() == "virtual") {
                return Err(Protection::Unsupported);
            }
            let descendants = nodes
                .iter()
                .filter(|(_, p, _, _)| p == path || p.starts_with(path));
            if descendants.clone().any(|(_, _, id, _)| active.contains(id)) {
                return Err(Protection::MountedOrSwap);
            }
            for (_, p, _, is_partition) in descendants {
                // Linux partitions have holders but no slaves directory.
                if nonempty(&p.join("holders")).map_err(|_| Protection::Unreadable)?
                    || (!*is_partition
                        && nonempty(&p.join("slaves")).map_err(|_| Protection::Unreadable)?)
                {
                    return Err(Protection::ActiveStack);
                }
            }
            if number::<u32>(path, "ro").map_err(|_| Protection::Unreadable)? != 0 {
                return Err(Protection::ReadOnly);
            }
            if number::<u32>(path, "removable").map_err(|_| Protection::Unreadable)? != 0 {
                return Err(Protection::Removable);
            }
            if bytes < MIN_BYTES {
                return Err(Protection::SmallDisk);
            }
            let logical = number::<u32>(path, "queue/logical_block_size")
                .map_err(|_| Protection::UnknownGeometry)?;
            let physical = number::<u32>(path, "queue/physical_block_size")
                .map_err(|_| Protection::UnknownGeometry)?;
            if ![512, 4096].contains(&logical)
                || physical < logical
                || physical > 65536
                || !physical.is_power_of_two()
                || bytes % u64::from(logical) != 0
            {
                return Err(Protection::UnknownGeometry);
            }
            let identity = stable_identity(path).ok_or(Protection::MissingIdentity)?;
            Ok(Fingerprint {
                device: *device,
                canonical_sysfs: path.clone(),
                bytes,
                logical,
                physical,
                identity,
            })
        };
        match check() {
            Ok(f) => candidate.fingerprint = Some(f),
            Err(reason) => candidate.protection = Some(reason),
        }
        result.push(candidate);
    }
    // Ambiguous hardware serial/WWID cannot authorize either device.
    let mut seen = HashSet::new();
    let duplicates: HashSet<_> = nodes
        .iter()
        .filter(|(name, _, _, partition)| !partition && valid_disk_name(name))
        .filter_map(|(_, path, _, _)| stable_identity(path))
        .filter_map(|identity| (!seen.insert(identity.clone())).then_some(identity))
        .collect();
    for d in &mut result {
        if d.fingerprint
            .as_ref()
            .is_some_and(|f| duplicates.contains(&f.identity))
        {
            d.fingerprint = None;
            d.protection = Some(Protection::MissingIdentity);
        }
    }
    Ok(result)
}

/// Snapshot of the current namespace only. A review candidate is not safe to
/// format unless live media identity and all destructive-worker gates pass.
pub fn inventory() -> io::Result<Vec<DiskCandidate>> {
    let mut active = mount_ids(&fs::read_to_string("/proc/self/mountinfo")?)?;
    active.extend(swap_ids(&fs::read_to_string("/proc/swaps")?)?);
    inspect(Path::new("/sys/class/block"), &active)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    fn node(base: &Path, name: &str, id: &str, partition: bool) -> PathBuf {
        let path = base.join(name);
        fs::create_dir_all(path.join("holders")).unwrap();
        fs::create_dir_all(path.join("slaves")).unwrap();
        fs::write(path.join("dev"), id).unwrap();
        if partition {
            fs::write(path.join("partition"), "1").unwrap();
        } else {
            fs::create_dir(path.join("queue")).unwrap();
            for (k, v) in [
                ("size", "50331648"),
                ("ro", "0"),
                ("removable", "0"),
                ("wwid", name),
                ("queue/logical_block_size", "512"),
                ("queue/physical_block_size", "4096"),
            ] {
                fs::write(path.join(k), v).unwrap();
            }
        }
        path
    }
    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let class = t.path().join("class");
        let devices = t.path().join("devices");
        fs::create_dir_all(&class).unwrap();
        let a = node(&devices, "sda", "8:0", false);
        let b = node(&devices, "sdb", "8:16", false);
        let part = node(&a, "sda1", "8:1", true);
        for p in [&a, &b, &part] {
            symlink(p, class.join(p.file_name().unwrap())).unwrap();
        }
        (t, class, a, b)
    }
    #[test]
    fn separate_disk_only_is_candidate_when_current_root_partition_mounted() {
        let (_t, class, _a, _b) = fixture();
        let active = mount_ids("36 25 8:1 / / rw - ext4 /dev/sda1 rw\n").unwrap();
        let rows = inspect(&class, &active).unwrap();
        assert_eq!(rows[0].protection, Some(Protection::MountedOrSwap));
        assert!(rows[1].eligible_for_review());
        assert!(!format!("{:?}", rows[1].fingerprint).contains("wwid:"));
    }
    #[test]
    fn active_stack_and_identity_change_are_rejected() {
        let (_t, class, a, b) = fixture();
        fs::create_dir(a.join("sda1/holders/dm-0")).unwrap();
        let rows = inspect(&class, &HashSet::new()).unwrap();
        assert_eq!(rows[0].protection, Some(Protection::ActiveStack));
        let prior = rows[1].fingerprint.clone().unwrap();
        fs::write(b.join("wwid"), "different").unwrap();
        let changed = inspect(&class, &HashSet::new()).unwrap()[1]
            .fingerprint
            .clone()
            .unwrap();
        assert_ne!(prior, changed);
        fs::write(b.join("ro"), "1").unwrap();
        assert_eq!(
            inspect(&class, &HashSet::new()).unwrap()[1].protection,
            Some(Protection::ReadOnly)
        );
    }
    #[test]
    fn duplicate_identity_and_unreadable_mountinfo_fail_closed() {
        let (_t, class, _a, b) = fixture();
        fs::write(b.join("wwid"), "sda").unwrap();
        // Even a protected, mounted disk's identity must invalidate a duplicate.
        assert!(
            inspect(&class, &HashSet::from([(8, 1)]))
                .unwrap()
                .iter()
                .all(|d| !d.eligible_for_review())
        );
        assert!(mount_ids("not a valid mount record").is_err());
        assert!(!valid_disk_name("sda1"));
    }
}
