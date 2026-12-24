//! Native bounded folder-copy transaction behind the usual Files worker.
//! Linux 5.6+ openat2 is required to reject even same-device bind mounts.
//! No in-place replacement or copy+rename fallback. A crash can leave a
//! private hidden stage. Recovery requires a verified namespace and journal.

#[path = "archive_publish.rs"]
mod archive_publish;
pub(super) fn extract_archive(
    from: &Directory,
    source: &Source,
) -> Result<(Outcome, ChangedEntry), Outcome> {
    archive_publish::extract(from, source)
}

use super::*;
use std::{collections::BTreeMap, fs};

const MAX_ITEMS: usize = 4096;
const MAX_DEPTH: usize = 32;
const MAX_BYTES: u64 = 256 * 1024 * 1024;
const STAGE_PREFIX: &str = ".veyra-folder-copy-";
const NAMESPACE: &std::ffi::CStr = c".veyra-folder-recovery-native-v1";
const MAX_SCAN: usize = 16;
const MAX_JOURNAL: usize = MAX_ITEMS * (64 + MAX_DEPTH * 258);
const RESOLVE: u64 = 0x01 | 0x04 | 0x08; // NO_XDEV | NO_SYMLINKS | BENEATH

#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}

fn confined(d: &File, n: &CString, flags: i32, mode: u32) -> Result<File, Outcome> {
    let how = OpenHow {
        flags: (flags | libc::O_CLOEXEC | libc::O_NOFOLLOW) as u64,
        mode: u64::from(mode),
        resolve: RESOLVE,
    };
    // SAFETY: directory and name stay alive; layout is Linux open_how ABI.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            d.as_raw_fd(),
            n.as_ptr(),
            &how,
            std::mem::size_of::<OpenHow>(),
        )
    };
    if fd < 0 {
        let e = io::Error::last_os_error();
        return Err(match e.raw_os_error() {
            Some(libc::EXDEV) => Outcome::CrossDevice,
            Some(libc::ENOENT | libc::EAGAIN) => Outcome::SourceChanged,
            Some(libc::EINVAL) => Outcome::Unsupported,
            _ => status(&e),
        });
    }
    // SAFETY: syscall returned a new descriptor.
    Ok(unsafe { File::from_raw_fd(fd as i32) })
}

fn checked_directory(d: &Directory, not_descendant_of: Option<Identity>) -> Result<File, Outcome> {
    let mut pin = open_directory(&d.root, &[])?;
    for part in &d.parts {
        if not_descendant_of == Some(Identity::of(&meta(&pin)?)) {
            return Err(Outcome::Refused);
        }
        pin = confined(&pin, &component(part)?, libc::O_PATH | libc::O_DIRECTORY, 0)?;
    }
    let id = Identity::of(&meta(&pin)?);
    if not_descendant_of == Some(id) {
        return Err(Outcome::Refused);
    }
    if d.identity != id {
        return Err(Outcome::DirectoryChanged);
    }
    Ok(pin)
}

fn proc_path(f: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", f.as_raw_fd()))
}

fn meta(f: &File) -> Result<Metadata, Outcome> {
    f.metadata().map_err(|e| status(&e))
}

fn stamp(f: &File) -> Result<FileStamp, Outcome> {
    FileStamp::regular_or_folder(&meta(f)?)
}

fn sync(f: &File) -> Result<(), Outcome> {
    f.sync_all().map_err(|e| status(&e))
}

fn mkdir_private(d: &File, n: &CString) -> Result<(), Outcome> {
    // SAFETY: d and n are pinned and n is one validated component.
    if unsafe { libc::mkdirat(d.as_raw_fd(), n.as_ptr(), 0o700) } == 0 {
        Ok(())
    } else {
        Err(status(&io::Error::last_os_error()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Provenance {
    id: Identity,
    dir: bool,
    // A crash can allow inode reuse, so use a creation timestamp as well.
    birth: Option<(i64, u32)>,
}

fn provenance(f: &File) -> Result<Provenance, Outcome> {
    let m = meta(f)?;
    if !(m.is_dir() || m.is_file()) {
        return Err(Outcome::Refused);
    }
    // SAFETY: pinned fd, empty path for AT_EMPTY_PATH, writable statx buffer.
    let mut stat = std::mem::MaybeUninit::<libc::statx>::zeroed();
    let rc = unsafe {
        libc::statx(
            f.as_raw_fd(),
            c"".as_ptr(),
            libc::AT_EMPTY_PATH | libc::AT_SYMLINK_NOFOLLOW,
            libc::STATX_BTIME,
            stat.as_mut_ptr(),
        )
    };
    let birth = if rc == 0 {
        // SAFETY: successful statx initialized the structure.
        let st = unsafe { stat.assume_init() };
        (st.stx_mask & libc::STATX_BTIME != 0)
            .then_some((st.stx_btime.tv_sec, st.stx_btime.tv_nsec))
    } else {
        None
    };
    Ok(Provenance {
        id: Identity::of(&m),
        dir: m.is_dir(),
        birth,
    })
}

fn uid() -> u32 {
    // SAFETY: scalar libc query with no arguments.
    unsafe { libc::geteuid() }
}

fn owned(m: &Metadata, dir: bool) -> bool {
    m.uid() == uid()
        && m.is_dir() == dir
        && (dir || m.is_file() && m.nlink() == 1)
        && m.mode() & 0o7777 == if dir { 0o700 } else { 0o600 }
}

fn marker(f: &File, n: &std::ffi::CStr) -> Result<File, Outcome> {
    let pin = confined(f, &n.to_owned(), libc::O_PATH, 0)?;
    if !owned(&meta(&pin)?, false) {
        return Err(Outcome::Refused);
    }
    Ok(pin)
}

fn read_marker(f: &File, limit: usize) -> Result<Vec<u8>, Outcome> {
    let mut bytes = Vec::new();
    File::open(proc_path(f))
        .map_err(|e| status(&e))?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| status(&e))?;
    if bytes.len() > limit {
        return Err(Outcome::Refused);
    }
    Ok(bytes)
}

fn put_provenance(buf: &mut Vec<u8>, p: Provenance) {
    buf.extend(p.id.dev.to_le_bytes());
    buf.extend(p.id.ino.to_le_bytes());
    buf.push(u8::from(p.dir));
    buf.push(u8::from(p.birth.is_some()));
    let (sec, nsec) = p.birth.unwrap_or_default();
    buf.extend(sec.to_le_bytes());
    buf.extend(nsec.to_le_bytes());
}

fn header(tag: &[u8], fds: &[&File]) -> Result<Vec<u8>, Outcome> {
    let mut buf = tag.to_vec();
    buf.extend(uid().to_le_bytes());
    for f in fds {
        put_provenance(&mut buf, provenance(f)?);
    }
    Ok(buf)
}

fn random_name(prefix: &str) -> Result<CString, Outcome> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| status(&e))?;
    let mut n = prefix.to_owned();
    for byte in bytes {
        use std::fmt::Write as _;
        write!(n, "{byte:02x}").map_err(|_| Outcome::Failed)?;
    }
    CString::new(n).map_err(|_| Outcome::Failed)
}

fn initialize_namespace(parent: &File, final_name: &CString) -> Result<(), Outcome> {
    let n = random_name(".veyra-folder-copy-bootstrap-")?;
    mkdir_private(parent, &n)?;
    let pin = confined(parent, &n, libc::O_PATH | libc::O_DIRECTORY, 0)?;
    if !owned(&meta(&pin)?, true) {
        let _ = unlink_verified(parent, &n, &pin, true);
        return Err(Outcome::Refused);
    }
    let ns = File::open(proc_path(&pin)).map_err(|e| status(&e))?;
    let mut mark = confined(
        &ns,
        &c"owner".to_owned(),
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        0o600,
    )?;
    let initialize = (|| {
        let expected = header(b"VEYRA_NATIVE_FOLDER_NAMESPACE_V1", &[parent, &ns])?;
        mark.write_all(&expected).map_err(|e| status(&e))?;
        sync(&mark)?;
        sync(&ns)?;
        rename_no_replace_between(parent, &n, parent, final_name)
    })();
    if initialize.is_err() {
        let _ = unlink_verified(&ns, &c"owner".to_owned(), &mark, false);
        let _ = unlink_verified(parent, &n, &ns, true);
    }
    match initialize {
        Ok(()) => sync(&File::open(proc_path(parent)).map_err(|e| status(&e))?),
        Err(Outcome::AlreadyExists) => Ok(()),
        Err(e) => Err(e),
    }
}

fn namespace(parent: &File, create: bool) -> Result<Option<File>, Outcome> {
    let m = meta(parent)?;
    if m.uid() != uid() || m.mode() & 0o022 != 0 {
        return Err(Outcome::PermissionDenied);
    }
    let n = NAMESPACE.to_owned();
    let pin = match confined(parent, &n, libc::O_PATH | libc::O_DIRECTORY, 0) {
        Err(Outcome::SourceChanged) if create => {
            initialize_namespace(parent, &n)?;
            confined(parent, &n, libc::O_PATH | libc::O_DIRECTORY, 0)?
        }
        Err(Outcome::SourceChanged) => return Ok(None),
        result => result?,
    };
    if !owned(&meta(&pin)?, true) {
        return Err(Outcome::Refused);
    }
    let ns = File::open(proc_path(&pin)).map_err(|e| status(&e))?;
    // SAFETY: lock applies to this verified open namespace directory file.
    if unsafe { libc::flock(ns.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let e = io::Error::last_os_error();
        return Err(if e.kind() == io::ErrorKind::WouldBlock {
            Outcome::Busy
        } else {
            status(&e)
        });
    }
    if Identity::of(&meta(&confined(parent, &n, libc::O_PATH, 0)?)?) != Identity::of(&meta(&ns)?) {
        return Err(Outcome::DirectoryChanged);
    }
    let expected = header(b"VEYRA_NATIVE_FOLDER_NAMESPACE_V1", &[parent, &ns])?;
    if read_marker(&marker(&ns, c"owner")?, expected.len())? != expected {
        return Err(Outcome::Refused);
    }
    Ok(Some(ns))
}

fn empty_namespace(parent: &File) -> Result<(), Outcome> {
    let ns = namespace(parent, false)?.ok_or(Outcome::SourceChanged)?;
    for e in fs::read_dir(proc_path(&ns))
        .map_err(|e| status(&e))?
        .take(2)
    {
        if e.map_err(|e| status(&e))?.file_name() != "owner" {
            return Err(Outcome::Refused);
        }
    }
    Ok(())
}

type Ledger = BTreeMap<Vec<OsString>, Provenance>;

fn put_sealed_stamp(buf: &mut Vec<u8>, f: &File) -> Result<(), Outcome> {
    let m = meta(f)?;
    for field in [
        u64::from(m.mode()),
        m.nlink(),
        m.len(),
        m.mtime() as u64,
        m.mtime_nsec() as u64,
        m.ctime() as u64,
        m.ctime_nsec() as u64,
    ] {
        buf.extend(field.to_le_bytes());
    }
    Ok(())
}

type Sealed = BTreeMap<Vec<OsString>, Vec<u8>>;
const SEALED_BYTES: usize = 7 * 8;

struct Stage {
    namespace: File,
    tx: File,
    journal: File,
    folder: File,
    name: CString,
    active: bool,
    created: Ledger,
}

impl Stage {
    fn new(parent: &File) -> Result<Self, Outcome> {
        let namespace = namespace(parent, true)?.ok_or(Outcome::Failed)?;
        let name = loop {
            let n = random_name("tx-")?;
            match mkdir_private(&namespace, &n) {
                Ok(()) => break n,
                Err(Outcome::AlreadyExists) => continue,
                Err(e) => return Err(e),
            }
        };
        let tx = confined(&namespace, &name, libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
        let tree = c"tree".to_owned();
        mkdir_private(&tx, &tree)?;
        let folder = confined(&tx, &tree, libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
        let journal = confined(
            &tx,
            &c"journal".to_owned(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
            0o600,
        )?;
        let mut stage = Self {
            namespace,
            tx,
            folder,
            journal,
            name,
            active: true,
            created: Ledger::new(),
        };
        if !owned(&meta(&stage.tx)?, true)
            || !owned(&meta(&stage.folder)?, true)
            || !owned(&meta(&stage.journal)?, false)
        {
            return Err(Outcome::Refused);
        }
        let value = journal_header(
            &stage.namespace,
            &stage.name,
            &stage.tx,
            &stage.folder,
            &stage.journal,
        )?;
        stage.journal.write_all(&value).map_err(|e| status(&e))?;
        sync(&stage.journal)?;
        sync(&stage.tx)?;
        sync(&stage.namespace)?;
        Ok(stage)
    }

    fn verify(&self, d: &File) -> Result<(), Outcome> {
        for (parent, name, expected) in [
            (d, NAMESPACE, &self.namespace),
            (&self.namespace, self.name.as_c_str(), &self.tx),
            (&self.tx, c"tree", &self.folder),
        ] {
            if Identity::of(&meta(&confined(
                parent,
                &name.to_owned(),
                libc::O_PATH | libc::O_DIRECTORY,
                0,
            )?)?)
                != Identity::of(&meta(expected)?)
            {
                return Err(Outcome::DirectoryChanged);
            }
        }
        Ok(())
    }
}

fn journal_header(
    ns: &File,
    name: &CString,
    tx: &File,
    folder: &File,
    journal: &File,
) -> Result<Vec<u8>, Outcome> {
    let mut value = header(
        b"VEYRA_NATIVE_FOLDER_JOURNAL_V1:STAGING:",
        &[ns, tx, journal, folder],
    )?;
    value.extend(name.as_bytes());
    Ok(value)
}

fn record(journal: &mut File, raw: &[OsString], f: &File) -> Result<(), Outcome> {
    let p = provenance(f)?;
    if raw.len() > MAX_DEPTH {
        return Err(Outcome::Refused);
    }
    let mut bytes = vec![raw.len() as u8];
    for component in raw {
        let bytes_part = component.as_bytes();
        if bytes_part.len() > 255 {
            return Err(Outcome::Refused);
        }
        bytes.push(bytes_part.len() as u8);
        bytes.extend(bytes_part);
    }
    put_provenance(&mut bytes, p);
    put_sealed_stamp(&mut bytes, f)?;
    journal.write_all(&bytes).map_err(|e| status(&e))
}

fn read_ledger(mut bytes: &[u8]) -> Option<(Ledger, Sealed)> {
    fn take<'a>(b: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
        let (head, tail) = b.split_at_checked(n)?;
        *b = tail;
        Some(head)
    }
    let mut out = Ledger::new();
    let mut sealed = Sealed::new();
    while !bytes.is_empty() {
        if out.len() >= MAX_ITEMS {
            return None;
        }
        let depth = take(&mut bytes, 1)?[0] as usize;
        if depth > MAX_DEPTH {
            return None;
        }
        let mut raw = Vec::with_capacity(depth);
        for _ in 0..depth {
            let len = take(&mut bytes, 1)?[0] as usize;
            let piece = OsStr::from_bytes(take(&mut bytes, len)?);
            component(piece).ok()?;
            raw.push(piece.to_os_string());
        }
        let dev = u64::from_le_bytes(take(&mut bytes, 8)?.try_into().ok()?);
        let ino = u64::from_le_bytes(take(&mut bytes, 8)?.try_into().ok()?);
        let dir = match take(&mut bytes, 1)?[0] {
            0 => false,
            1 => true,
            _ => return None,
        };
        if take(&mut bytes, 1)?[0] != 1 {
            return None;
        }
        let sec = i64::from_le_bytes(take(&mut bytes, 8)?.try_into().ok()?);
        let nsec = u32::from_le_bytes(take(&mut bytes, 4)?.try_into().ok()?);
        if nsec >= 1_000_000_000
            || out
                .insert(
                    raw.clone(),
                    Provenance {
                        id: Identity { dev, ino },
                        dir,
                        birth: Some((sec, nsec)),
                    },
                )
                .is_some()
        {
            return None;
        }
        sealed.insert(raw, take(&mut bytes, SEALED_BYTES)?.to_vec());
    }
    Some((out, sealed))
}

fn unlink_verified(parent: &File, name: &CString, pin: &File, dir: bool) -> Result<(), Outcome> {
    let now = confined(parent, name, libc::O_PATH, 0)?;
    if Identity::of(&meta(&now)?) != Identity::of(&meta(pin)?) {
        return Err(Outcome::DirectoryChanged);
    }
    // SAFETY: pinned directory and single component. No symlink traversal.
    if unsafe {
        libc::unlinkat(
            parent.as_raw_fd(),
            name.as_ptr(),
            if dir { libc::AT_REMOVEDIR } else { 0 },
        )
    } == 0
    {
        Ok(())
    } else {
        Err(status(&io::Error::last_os_error()))
    }
}

fn cleanup_created(
    d: &File,
    created: &Ledger,
    path: &mut Vec<OsString>,
    remaining: &mut usize,
    remove: bool,
    sealed: Option<&Sealed>,
) -> Result<(), Outcome> {
    if path.len() > MAX_DEPTH + 1 {
        return Err(Outcome::Refused);
    }
    // collect only known names one by one, never follow or remove a foreign entry.
    for e in fs::read_dir(proc_path(d)).map_err(|e| status(&e))? {
        *remaining = remaining.checked_sub(1).ok_or(Outcome::Refused)?;
        let name = e.map_err(|e| status(&e))?.file_name();
        let n = component(&name)?;
        path.push(name);
        let expected = created.get(path).ok_or(Outcome::Refused)?;
        let pin = confined(d, &n, libc::O_PATH, 0)?;
        let m = meta(&pin)?;
        if &provenance(&pin)? != expected || sealed.is_some() && !owned(&m, m.is_dir()) {
            return Err(Outcome::Refused);
        }
        if let Some(sealed) = sealed {
            let expected_stamp = sealed.get(path).ok_or(Outcome::Refused)?;
            let mut current = Vec::new();
            put_sealed_stamp(&mut current, &pin)?;
            // Directory size/timestamps legitimately change during staging or
            // unlinking descendants; compare owner/mode and exact path set.
            if !m.is_dir() && &current != expected_stamp {
                return Err(Outcome::Refused);
            }
        }
        if m.is_dir() {
            cleanup_created(&pin, created, path, remaining, remove, sealed)?;
        }
        if remove {
            unlink_verified(d, &n, &pin, m.is_dir())?;
        }
        path.pop();
    }
    Ok(())
}

fn verified_tx(
    ns: &File,
    name: &CString,
    tx: &File,
    tree: Option<&File>,
    journal: &File,
) -> Result<(), Outcome> {
    if provenance(&confined(ns, name, libc::O_PATH | libc::O_DIRECTORY, 0)?)? != provenance(tx)? {
        return Err(Outcome::Refused);
    }
    let mut has_tree = false;
    let mut has_journal = false;
    for entry in fs::read_dir(proc_path(tx)).map_err(|e| status(&e))?.take(3) {
        match entry.map_err(|e| status(&e))?.file_name().as_bytes() {
            b"journal" => has_journal = true,
            b"tree" => has_tree = true,
            _ => return Err(Outcome::Refused),
        }
    }
    if !has_journal
        || has_tree != tree.is_some()
        || provenance(&marker(tx, c"journal")?)? != provenance(journal)?
    {
        return Err(Outcome::Refused);
    }
    if let Some(tree) = tree {
        if provenance(&confined(
            tx,
            &c"tree".to_owned(),
            libc::O_PATH | libc::O_DIRECTORY,
            0,
        )?)? != provenance(tree)?
        {
            return Err(Outcome::Refused);
        }
    }
    Ok(())
}

fn remove_transaction(
    ns: &File,
    name: &CString,
    tx: &File,
    tree: Option<&File>,
    journal: &File,
    ledger: &Ledger,
    sealed: Option<&Sealed>,
) -> Result<(), Outcome> {
    verified_tx(ns, name, tx, tree, journal)?;
    if let Some(tree) = tree {
        // Validate the entire candidate before unlinking anything; recheck
        // each object against the same ledger during the unlink pass.
        let mut remaining = MAX_ITEMS + 1;
        cleanup_created(tree, ledger, &mut Vec::new(), &mut remaining, false, sealed)?;
        if sealed.is_some() && MAX_ITEMS + 1 - remaining != ledger.len() {
            return Err(Outcome::Refused);
        }
        cleanup_created(
            tree,
            ledger,
            &mut Vec::new(),
            &mut (MAX_ITEMS + 1),
            true,
            sealed,
        )?;
        unlink_verified(tx, &c"tree".to_owned(), tree, true)?;
    }
    unlink_verified(tx, &c"journal".to_owned(), journal, false)?;
    unlink_verified(ns, name, tx, true)
}

impl Drop for Stage {
    fn drop(&mut self) {
        let tree = self.active.then_some(&self.folder);
        let _ = remove_transaction(
            &self.namespace,
            &self.name,
            &self.tx,
            tree,
            &self.journal,
            &self.created,
            None,
        );
    }
}

fn recover_one(ns: &File, name: &CString) -> Result<(), Outcome> {
    let hex = name
        .as_bytes()
        .strip_prefix(b"tx-")
        .ok_or(Outcome::Refused)?;
    if hex.len() != 32
        || !hex
            .iter()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
    {
        return Err(Outcome::Refused);
    }
    let tx = confined(ns, name, libc::O_PATH | libc::O_DIRECTORY, 0)?;
    let journal = marker(&tx, c"journal")?;
    for d in [ns, &tx] {
        if !owned(&meta(d)?, true) || provenance(d)?.birth.is_none() {
            return Err(Outcome::Refused);
        }
    }
    if provenance(&journal)?.birth.is_none() {
        return Err(Outcome::Refused);
    }
    let bytes = read_marker(&journal, MAX_JOURNAL)?;
    let tree = match confined(
        &tx,
        &c"tree".to_owned(),
        libc::O_PATH | libc::O_DIRECTORY,
        0,
    ) {
        Ok(tree) => tree,
        Err(Outcome::SourceChanged) => {
            // A committed (or externally removed) tree may be absent. A
            // sealed header identifies only our metadata, never a final path.
            let prefix = header(
                b"VEYRA_NATIVE_FOLDER_JOURNAL_V1:STAGING:",
                &[ns, &tx, &journal],
            )?;
            let tail = bytes
                .strip_prefix(prefix.as_slice())
                .ok_or(Outcome::Refused)?;
            let stored_tree_len = 30;
            let stored_tree = tail.get(..stored_tree_len).ok_or(Outcome::Refused)?;
            if stored_tree[16..18] != [1, 1] {
                return Err(Outcome::Refused);
            }
            let records = tail
                .get(stored_tree_len..)
                .ok_or(Outcome::Refused)?
                .strip_prefix(name.as_bytes())
                .ok_or(Outcome::Refused)?
                .strip_suffix(b"VEYRA-SEAL-V1")
                .ok_or(Outcome::Refused)?;
            read_ledger(records).ok_or(Outcome::Refused)?;
            return remove_transaction(ns, name, &tx, None, &journal, &Ledger::new(), None);
        }
        Err(e) => return Err(e),
    };
    if !owned(&meta(&tree)?, true) || provenance(&tree)?.birth.is_none() {
        return Err(Outcome::Refused);
    }
    let expected = journal_header(ns, name, &tx, &tree, &journal)?;
    let records = bytes
        .strip_prefix(expected.as_slice())
        .ok_or(Outcome::Refused)?;
    let records = records.strip_suffix(b"VEYRA-SEAL-V1").unwrap_or(records);
    let (ledger, sealed) = read_ledger(records).ok_or(Outcome::Refused)?;
    remove_transaction(ns, name, &tx, Some(&tree), &journal, &ledger, Some(&sealed))
}

pub(super) fn recover(directory: &Directory) -> Result<FolderCopyRecovery, Outcome> {
    let parent = checked_directory(directory, None)?;
    let ns = match namespace(&parent, false) {
        Err(Outcome::Busy) => {
            return Ok(FolderCopyRecovery {
                removed: 0,
                busy: true,
            });
        }
        Ok(None) => return Ok(FolderCopyRecovery::default()),
        other => other?.ok_or(Outcome::Failed)?,
    };
    let mut result = FolderCopyRecovery::default();
    for e in fs::read_dir(proc_path(&ns))
        .map_err(|e| status(&e))?
        .take(MAX_SCAN + 1)
    {
        let e = e.map_err(|e| status(&e))?;
        let n = component(&e.file_name())?;
        if recover_one(&ns, &n).is_ok() {
            result.removed += 1;
        }
    }
    if result.removed > 0 {
        let _ = sync(&ns);
    }
    Ok(result)
}

type Snapshot = BTreeMap<Vec<OsString>, FileStamp>;

#[derive(Clone, Copy)]
struct StageOutput<'a> {
    fd: &'a File,
    link: Option<(&'a File, &'a CString)>,
}

struct Walk {
    stamps: Snapshot,
    bytes: u64,
}

impl Walk {
    fn new() -> Self {
        Self {
            stamps: Snapshot::new(),
            bytes: 0,
        }
    }

    fn traverse(
        &mut self,
        source: &File,
        stage: Option<StageOutput<'_>>,
        raw: &mut Vec<OsString>,
        created: &mut Ledger,
        mut journal: Option<&mut File>,
        progress: &mut dyn FnMut(&[OsString]),
    ) -> Result<(), Outcome> {
        if raw.len() > MAX_DEPTH || self.stamps.len() >= MAX_ITEMS {
            return Err(Outcome::Refused);
        }
        let here = stamp(source)?;
        self.stamps.insert(raw.clone(), here);
        if here.mode_type == libc::S_IFDIR {
            for item in fs::read_dir(proc_path(source)).map_err(|e| status(&e))? {
                let name = item.map_err(|e| status(&e))?.file_name();
                if name.as_bytes() == NAMESPACE.to_bytes() {
                    empty_namespace(source)?;
                    continue;
                }
                if name.as_bytes().starts_with(STAGE_PREFIX.as_bytes()) {
                    return Err(Outcome::Refused);
                }
                let n = component(&name)?;
                let input = confined(source, &n, libc::O_PATH, 0)?;
                let child = stamp(&input)?;
                raw.push(name);
                let mut pending = None;
                let output = if let Some(parent) = stage {
                    let parent = parent.fd;
                    if child.mode_type == libc::S_IFDIR {
                        mkdir_private(parent, &n)?;
                        let pin = confined(parent, &n, libc::O_PATH | libc::O_DIRECTORY, 0)?;
                        created.insert(raw.clone(), provenance(&pin)?);
                        record(journal.as_deref_mut().ok_or(Outcome::Failed)?, raw, &pin)?;
                        Some(File::open(proc_path(&pin)).map_err(|e| status(&e))?)
                    } else {
                        match unnamed_copy_stage(parent) {
                            Ok(out) => {
                                pending = Some((parent, &n));
                                Some(out)
                            }
                            Err(Outcome::Unsupported) => {
                                let out = confined(
                                    parent,
                                    &n,
                                    libc::O_WRONLY | libc::O_EXCL | libc::O_CREAT,
                                    0o600,
                                )?;
                                created.insert(raw.clone(), provenance(&out)?);
                                Some(out)
                            }
                            Err(e) => return Err(e),
                        }
                    }
                } else {
                    None
                };
                self.traverse(
                    &input,
                    output.as_ref().map(|fd| StageOutput { fd, link: pending }),
                    raw,
                    created,
                    journal.as_deref_mut(),
                    progress,
                )?;
                raw.pop();
            }
        } else {
            self.bytes = self.bytes.checked_add(here.len).ok_or(Outcome::Refused)?;
            if self.bytes > MAX_BYTES {
                return Err(Outcome::Refused);
            }
            if let Some(output) = stage {
                let mut output = output.fd;
                let path = proc_path(source);
                let mut input = match OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOATIME)
                    .open(&path)
                {
                    Ok(file) => file,
                    Err(e)
                        if matches!(
                            e.raw_os_error(),
                            Some(libc::EPERM | libc::EINVAL | libc::EOPNOTSUPP)
                        ) =>
                    {
                        File::open(&path).map_err(|e| status(&e))?
                    }
                    Err(e) => return Err(status(&e)),
                };
                let copied = io::copy(&mut Read::by_ref(&mut input).take(here.len), &mut output)
                    .map_err(|e| status(&e))?;
                if copied != here.len {
                    return Err(Outcome::SourceChanged);
                }
            }
        }
        if let Some(out) = stage {
            sync(out.fd)?;
            if let Some((d, n)) = out.link {
                publish_copy(out.fd, d, n)?;
                created.insert(raw.clone(), provenance(out.fd)?);
            }
            if here.mode_type != libc::S_IFDIR {
                record(journal.ok_or(Outcome::Failed)?, raw, out.fd)?;
                progress(raw);
            }
        }
        if stamp(source)? != here {
            return Err(Outcome::SourceChanged);
        }
        Ok(())
    }
}

/// Preflight the entire drag batch so a selected folder cannot also be the
/// destination or one of its ancestors (even after earlier items publish).
pub(super) fn check_folder_destination(source: &Source, to: &Directory) -> Result<(), Outcome> {
    checked_directory(to, Some(source.stamp.identity)).map(|_| ())
}

/// Atomic same-filesystem directory move. No recursive copy, unlink, or
/// rollback: the source inode and its subtree remain intact. A strict path
/// walk also refuses bind mounts and a destination inside the source.
pub(super) fn move_folder(
    from: &Directory,
    source: &Source,
    to: &Directory,
) -> Result<ChangedEntry, Outcome> {
    if from.root != to.root
        || source.parent != from.identity
        || !source.can_copy_folder()
        || !source.can_drag()
    {
        return Err(Outcome::Refused);
    }
    if from.identity == to.identity {
        return Err(Outcome::Unchanged);
    }
    if from.identity.dev != to.identity.dev || source.stamp.identity.dev != to.identity.dev {
        return Err(Outcome::CrossDevice);
    }
    let name = component(source.key())?;
    let src = confined(
        &checked_directory(from, None)?,
        &name,
        libc::O_PATH | libc::O_DIRECTORY,
        0,
    )?;
    if stamp(&src)? != source.stamp {
        return Err(Outcome::SourceChanged);
    }
    let destination = checked_directory(to, Some(source.stamp.identity))?;
    let parent = checked_directory(from, None)?;
    let fresh = confined(&parent, &name, libc::O_PATH | libc::O_DIRECTORY, 0)?;
    if stamp(&fresh)? != source.stamp {
        return Err(Outcome::SourceChanged);
    }
    // Linux has no rename-by-source-fd; recheck immediately before the
    // syscall, then confirm the original pinned inode at the new name.
    rename_no_replace_between(&parent, &name, &destination, &name)?;
    let observed = (|| {
        let target = confined(&destination, &name, libc::O_PATH | libc::O_DIRECTORY, 0).ok()?;
        let metadata = target.metadata().ok()?;
        if Identity::of(&metadata) != source.stamp.identity
            || Identity::of(&src.metadata().ok()?) != source.stamp.identity
        {
            return None;
        }
        Source::in_directory(to, source.name.clone(), &metadata).ok()
    })();
    Ok(ChangedEntry {
        name: source.key().to_string_lossy().into_owned(),
        source: observed,
    })
}

pub(super) fn copy_folder(
    from: &Directory,
    source: &Source,
    to: &Directory,
) -> Result<ChangedEntry, Outcome> {
    copy_folder_inner(from, source, to, || Ok(()))
}

pub(super) fn copy_folder_inner(
    from: &Directory,
    source: &Source,
    to: &Directory,
    checkpoint: impl FnOnce() -> Result<(), Outcome>,
) -> Result<ChangedEntry, Outcome> {
    copy_folder_with_progress(from, source, to, &mut |_| {}, checkpoint)
}

pub(super) fn copy_folder_with_progress(
    from: &Directory,
    source: &Source,
    to: &Directory,
    progress: &mut dyn FnMut(&[OsString]),
    checkpoint: impl FnOnce() -> Result<(), Outcome>,
) -> Result<ChangedEntry, Outcome> {
    if from.root != to.root
        || from.identity != source.parent
        || !source.can_copy_folder()
        || source.name.as_bytes().starts_with(b".")
    {
        return Err(Outcome::Refused);
    }
    let n = component(source.key())?;
    let src = confined(
        &checked_directory(from, None)?,
        &n,
        libc::O_PATH | libc::O_DIRECTORY,
        0,
    )?;
    if stamp(&src)? != source.stamp {
        return Err(Outcome::SourceChanged);
    }
    let parent = checked_directory(to, Some(source.stamp.identity))?;
    match open_child(&parent, &n, libc::O_PATH) {
        Ok(_) => return Err(Outcome::AlreadyExists),
        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => {}
        Err(e) => return Err(status(&e)),
    }
    let mut stage = Stage::new(&parent)?;
    let mut snapshot = Walk::new();
    snapshot.traverse(
        &src,
        Some(StageOutput {
            fd: &stage.folder,
            link: None,
        }),
        &mut Vec::new(),
        &mut stage.created,
        Some(&mut stage.journal),
        progress,
    )?;
    stage
        .journal
        .write_all(b"VEYRA-SEAL-V1")
        .map_err(|e| status(&e))?;
    sync(&stage.journal)?;
    checkpoint()?;
    let fresh = confined(
        &checked_directory(from, None)?,
        &n,
        libc::O_PATH | libc::O_DIRECTORY,
        0,
    )?;
    if stamp(&fresh)? != source.stamp {
        return Err(Outcome::SourceChanged);
    }
    let mut observed = Walk::new();
    observed.traverse(
        &fresh,
        None,
        &mut Vec::new(),
        &mut Ledger::new(),
        None,
        &mut |_| {},
    )?;
    if observed.stamps != snapshot.stamps {
        return Err(Outcome::SourceChanged);
    }
    let twice = confined(
        &checked_directory(from, None)?,
        &n,
        libc::O_PATH | libc::O_DIRECTORY,
        0,
    )?;
    if stamp(&twice)? != source.stamp {
        return Err(Outcome::SourceChanged);
    }
    let dest_now = checked_directory(to, Some(source.stamp.identity))?;
    stage.verify(&dest_now)?;
    // Reject staging entries introduced or replaced outside this transaction.
    let mut remaining = MAX_ITEMS + 1;
    cleanup_created(
        &stage.folder,
        &stage.created,
        &mut Vec::new(),
        &mut remaining,
        false,
        None,
    )?;
    if MAX_ITEMS + 1 - remaining != stage.created.len() {
        return Err(Outcome::Refused);
    }
    rename_no_replace_between(&stage.tx, &c"tree".to_owned(), &dest_now, &n)?;
    stage.active = false;
    // Best-effort durability on the exact published parent. Publication
    // has already happened; an fsync failure cannot safely imply failure.
    // The API does not promise persistence across power loss.
    if let Ok(parent_for_sync) = File::open(proc_path(&dest_now)) {
        let _ = parent_for_sync.sync_all();
    }
    Ok(ChangedEntry {
        name: source.key().to_string_lossy().into_owned(),
        source: stage
            .folder
            .metadata()
            .ok()
            .and_then(|m| Source::in_directory(to, source.name.clone(), &m).ok()),
    })
}
