//! Bounded inspection and removal of directory payloads in Veyra's private
//! Trash. A listing contains a compact snapshot of every visited node; an
//! explicit Empty request must match it before any unlink. No traversal
//! follows a symlink, mount crossing, special file or unowned directory.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;

pub(super) const MAX_NODES: usize = 16_384;
pub(super) const LIST_TREE_BUDGET: usize = 65_536;
const MAX_DEPTH: usize = 48;
const MAX_PATH_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Summary {
    pub bytes: u64,
    pub count: usize,
    digest: [u8; 32],
}

#[derive(Clone, Debug)]
struct Node {
    parts: Vec<OsString>,
    birth: Birth,
    stamp: FileStamp,
}
impl Node {
    fn folder(&self) -> bool {
        self.stamp.mode_type == libc::S_IFDIR
    }
}

pub(super) struct Capture {
    nodes: Vec<Node>,
    bytes: u64,
    path_bytes: usize,
}

fn owned(fd: &File) -> Result<(Birth, FileStamp), Outcome> {
    let meta = file_meta(fd)?;
    if meta.is_dir() {
        trusted_dir(fd, false)?;
    } else if !owned_regular(&meta) {
        return Err(Outcome::Refused);
    }
    Ok((Birth::read(fd)?, FileStamp::regular_or_folder(&meta)?))
}

fn names(fd: &File, remaining: usize) -> Result<Vec<OsString>, Outcome> {
    let mut result = Vec::new();
    for item in fs::read_dir(format!("/proc/self/fd/{}", fd.as_raw_fd())).map_err(os)? {
        // Test the budget before collecting more names, not after allocation.
        if result.len() >= remaining {
            return Err(Outcome::Refused);
        }
        let name = item.map_err(os)?.file_name();
        component(&name)?;
        // A parent directory with a Veyra operation in flight (or its
        // interrupted staging data) is not a safe Trash target.
        if name.as_bytes().starts_with(b".veyra-") {
            return Err(Outcome::Refused);
        }
        result.push(name);
    }
    result.sort_unstable();
    Ok(result)
}

impl Capture {
    pub fn collect(fd: &File, mount_id: u64, budget: &mut usize) -> Result<Self, Outcome> {
        let mut tree = Self {
            nodes: Vec::new(),
            bytes: 0,
            path_bytes: 0,
        };
        tree.walk(fd, mount_id, &mut Vec::new(), budget)?;
        Ok(tree)
    }

    fn walk(
        &mut self,
        fd: &File,
        mount_id: u64,
        path: &mut Vec<OsString>,
        budget: &mut usize,
    ) -> Result<(), Outcome> {
        if self.nodes.len() >= MAX_NODES || path.len() > MAX_DEPTH || *budget == 0 {
            return Err(Outcome::Refused);
        }
        let path_bytes: usize = path.iter().map(|name| name.as_bytes().len() + 1).sum();
        self.path_bytes = self
            .path_bytes
            .checked_add(path_bytes)
            .filter(|n| *n <= MAX_PATH_BYTES)
            .ok_or(Outcome::Refused)?;
        *budget -= 1;

        same_mount(fd, mount_id)?;
        let (birth, before) = owned(fd)?;
        self.nodes.push(Node {
            parts: path.clone(),
            birth,
            stamp: before,
        });
        if before.mode_type == libc::S_IFDIR {
            let remaining = (MAX_NODES - self.nodes.len()).min(*budget);
            for name in names(fd, remaining)? {
                let pin = open_child(fd, &component(&name)?, libc::O_PATH).map_err(os)?;
                path.push(name);
                self.walk(&pin, mount_id, path, budget)?;
                path.pop();
            }
        } else {
            self.bytes = self.bytes.checked_add(before.len).ok_or(Outcome::Refused)?;
        }
        // A concurrently edited directory/file must not become a stable
        // snapshot. ctime also catches same-size changes with restored mtime.
        if owned(fd)? != (birth, before) {
            return Err(Outcome::SourceChanged);
        }
        Ok(())
    }

    pub fn summary(&self) -> Summary {
        let mut hash = Sha256::new();
        hash.update(b"VEYRA-TRASH-TREE-V1\0");
        for node in &self.nodes {
            hash.update((node.parts.len() as u64).to_le_bytes());
            for name in &node.parts {
                hash.update((name.as_bytes().len() as u64).to_le_bytes());
                hash.update(name.as_bytes());
            }
            for number in [node.birth.0.dev, node.birth.0.ino] {
                hash.update(number.to_le_bytes());
            }
            hash.update(node.birth.1.to_le_bytes());
            hash.update(node.birth.2.to_le_bytes());
            let stamp = node.stamp;
            hash.update(stamp.mode_type.to_le_bytes());
            hash.update(stamp.mode.to_le_bytes());
            hash.update(stamp.len.to_le_bytes());
            for number in [stamp.mtime, stamp.mtime_ns, stamp.ctime, stamp.ctime_ns] {
                hash.update(number.to_le_bytes());
            }
        }
        Summary {
            bytes: self.bytes,
            count: self.nodes.len(),
            digest: hash.finalize().into(),
        }
    }

    /// Permanently remove precisely the captured tree in postorder. This
    /// runs only for the confirmed snapshot, inside the locked private Trash
    /// store. A partially removed folder remains at its trash ID, with its
    /// provenance intact, and can be listed/restored after an interruption.
    pub fn purge(
        &self,
        parent: &File,
        id: &CString,
        mount_id: u64,
        mut verify_store: impl FnMut() -> Result<(), Outcome>,
    ) -> Result<(), Outcome> {
        let root = self.nodes.first().ok_or(Outcome::Refused)?;
        let ledger: HashMap<&[OsString], &Node> =
            self.nodes.iter().map(|n| (n.parts.as_slice(), n)).collect();
        if ledger.len() != self.nodes.len() || !root.parts.is_empty() {
            return Err(Outcome::Refused);
        }
        for node in self.nodes.iter().rev() {
            verify_store()?;
            // Re-open the exact top-level Trash pathname for every item,
            // not a historical handle to a folder that may now be restored.
            let mut current = open_child(parent, id, libc::O_PATH).map_err(os)?;
            same_mount(&current, mount_id)?;
            if owned(&current)?.0 != root.birth {
                return Err(Outcome::SourceChanged);
            }
            let (delete_parent, name, pin) =
                if let Some((leaf, ancestors)) = node.parts.split_last() {
                    for (i, name) in ancestors.iter().enumerate() {
                        let expected = ledger
                            .get(&ancestors[..=i])
                            .filter(|n| n.folder())
                            .ok_or(Outcome::Refused)?;
                        let next = open_child(
                            &current,
                            &component(name)?,
                            libc::O_PATH | libc::O_DIRECTORY,
                        )
                        .map_err(os)?;
                        same_mount(&next, mount_id)?;
                        if owned(&next)?.0 != expected.birth {
                            return Err(Outcome::SourceChanged);
                        }
                        current = next;
                    }
                    let name = component(leaf)?;
                    let pin = open_child(&current, &name, libc::O_PATH).map_err(os)?;
                    (current, name, pin)
                } else {
                    (parent.try_clone().map_err(os)?, id.clone(), current)
                };

            same_mount(&pin, mount_id)?;
            let (birth, stamp) = owned(&pin)?;
            if birth != node.birth || stamp.mode_type != node.stamp.mode_type {
                return Err(Outcome::SourceChanged);
            }
            if node.folder() {
                // Its children have been removed by this very transaction,
                // so directory mtime/ctime must not match the old snapshot.
                // Check birth, directory mode, emptiness atomically via
                // AT_REMOVEDIR; do not traversally delete an unexpected child.
                if stamp.mode != node.stamp.mode {
                    return Err(Outcome::SourceChanged);
                }
                let readable = File::open(format!("/proc/self/fd/{}", pin.as_raw_fd()))
                    .map_err(os)?;
                readable.sync_all().map_err(os)?;
            } else if stamp != node.stamp {
                return Err(Outcome::SourceChanged);
            }
            // Linux has no unlink-by-fd. Use only this raw single name under
            // a verified pinned parent. No recursion into unobserved paths.
            if unsafe {
                libc::unlinkat(
                    delete_parent.as_raw_fd(),
                    name.as_ptr(),
                    if node.folder() { libc::AT_REMOVEDIR } else { 0 },
                )
            } != 0
            {
                return Err(last());
            }
        }
        parent.sync_all().map_err(|_| Outcome::NeedsVerification)?;
        Ok(())
    }
}
