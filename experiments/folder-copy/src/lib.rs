#![cfg(target_os = "linux")]

use std::{
    collections::HashSet,
    ffi::{CStr, CString, OsStr},
    fs::{self, File, Metadata},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Path, PathBuf},
};

const NAMESPACE: &CStr = c".veyra-folder-recovery-v1";
const TX_PREFIX: &str = "tx-";
const DIR: i32 = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW;

fn invalid(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, s)
}
fn name(n: &OsStr) -> io::Result<CString> {
    let b = n.as_bytes();
    if b.is_empty() || b == b"." || b == b".." || b.contains(&b'/') {
        return Err(invalid("expected one path component"));
    }
    CString::new(b).map_err(|_| invalid("NUL in name"))
}
fn rc(code: i32) -> io::Result<()> {
    if code < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
fn open(d: &File, n: &CStr, flags: i32, mode: libc::mode_t) -> io::Result<File> {
    let fd = unsafe { libc::openat(d.as_raw_fd(), n.as_ptr(), flags, mode) };
    rc(fd)?;
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn mkdir(d: &File, n: &CStr) -> io::Result<()> {
    rc(unsafe { libc::mkdirat(d.as_raw_fd(), n.as_ptr(), 0o700) })
}
fn cwd_fd(p: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(p)
}
fn fd_path(f: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", f.as_raw_fd()))
}
fn key(m: &Metadata) -> (u64, u64) {
    (m.dev(), m.ino())
}

fn uid() -> u32 {
    unsafe { libc::geteuid() }
}

fn exact_mode(m: &Metadata, mode: u32) -> bool {
    m.uid() == uid() && m.mode() & 0o7777 == mode
}

fn namespace(parent: &File, create: bool) -> io::Result<File> {
    let pm = parent.metadata()?;
    if pm.uid() != uid() || pm.mode() & 0o022 != 0 {
        return Err(invalid(
            "destination parent must be owned and not writable by others",
        ));
    }
    if create {
        match mkdir(parent, NAMESPACE) {
            Ok(()) => parent.sync_all()?,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    let ns = open(parent, NAMESPACE, DIR, 0)?;
    let nm = ns.metadata()?;
    if !exact_mode(&nm, 0o700) || pm.dev() != nm.dev() {
        return Err(invalid("invalid recovery namespace"));
    }
    Ok(ns)
}

fn lock(ns: &File, nonblock: bool) -> io::Result<()> {
    rc(unsafe {
        libc::flock(
            ns.as_raw_fd(),
            libc::LOCK_EX | if nonblock { libc::LOCK_NB } else { 0 },
        )
    })
}

fn random_transaction() -> io::Result<CString> {
    // Use the Linux random device; never fall back to a predictable name.
    let mut bytes = [0u8; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let hex = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    Ok(CString::new(format!("{TX_PREFIX}{hex}")).unwrap())
}

fn transaction_path(ns: &File, n: &CStr) -> PathBuf {
    fd_path(ns).join(OsStr::from_bytes(n.to_bytes()))
}

fn marker_value(n: &CStr, ns: &Metadata, tx: &Metadata, tree: &Metadata) -> String {
    format!(
        "VEYRA_FOLDER_COPY 1\nstate=staging\nuid={}\nname={}\nnamespace={}:{}\ntransaction={}:{}\ntree={}:{}\n",
        uid(),
        n.to_str().unwrap(),
        ns.dev(),
        ns.ino(),
        tx.dev(),
        tx.ino(),
        tree.dev(),
        tree.ino()
    )
}

struct Stage<'a> {
    ns: &'a File,
    name: CString,
    tx: File,
    tree: File,
    active: bool,
}

impl Stage<'_> {
    fn cleanup(&mut self) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }
        let path = transaction_path(self.ns, &self.name);
        if key(&fs::symlink_metadata(&path)?) != key(&self.tx.metadata()?) {
            return Err(invalid(
                "staging transaction was replaced; refusing cleanup",
            ));
        }
        fs::remove_dir_all(path)?;
        self.active = false;
        // Sync the removal; failure cannot make us retry deleting a name.
        self.ns.sync_all()
    }
}

impl Drop for Stage<'_> {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}

fn validate_owned_tree(
    dir: &File,
    dev: u64,
    seen: &mut HashSet<(u64, u64)>,
    depth: usize,
) -> io::Result<()> {
    let dm = dir.metadata()?;
    if !exact_mode(&dm, 0o700) || dm.dev() != dev || depth >= 128 || !seen.insert(key(&dm)) {
        return Err(invalid("invalid staged tree"));
    }
    for item in fs::read_dir(fd_path(dir))? {
        let n = name(&item?.file_name())?;
        let pin = open(
            dir,
            &n,
            libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0,
        )?;
        let m = pin.metadata()?;
        if m.dev() != dev {
            return Err(invalid("cross-device staged entry"));
        }
        if m.is_dir() {
            validate_owned_tree(&open(&pin, c".", DIR, 0)?, dev, seen, depth + 1)?;
        } else if !(m.is_file() && exact_mode(&m, 0o600) && m.nlink() == 1) {
            return Err(invalid("unexpected staged entry"));
        }
    }
    Ok(())
}

fn validate_recovery(ns: &File, n: &CStr) -> io::Result<File> {
    let b = n.to_bytes();
    let hex = b
        .strip_prefix(TX_PREFIX.as_bytes())
        .ok_or_else(|| invalid("unknown entry"))?;
    if hex.len() != 32
        || !hex
            .iter()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
    {
        return Err(invalid("unknown entry"));
    }
    let tx = open(ns, n, DIR, 0)?;
    let nm = ns.metadata()?;
    let tm = tx.metadata()?;
    if !exact_mode(&tm, 0o700) || tm.dev() != nm.dev() {
        return Err(invalid("invalid transaction container"));
    }
    for item in fs::read_dir(fd_path(&tx))? {
        let n = item?.file_name();
        if n != "tree" && n != "marker" {
            return Err(invalid("unrecognized transaction content"));
        }
    }
    let tree = open(&tx, c"tree", DIR, 0)?;
    let pin = open(
        &tx,
        c"marker",
        libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        0,
    )?;
    let mm = pin.metadata()?;
    if !mm.is_file() || !exact_mode(&mm, 0o600) || mm.nlink() != 1 || mm.dev() != nm.dev() {
        return Err(invalid("invalid marker file"));
    }
    let expected = marker_value(n, &nm, &tm, &tree.metadata()?);
    let mut buf = Vec::new();
    File::open(fd_path(&pin))?
        .take(expected.len() as u64 + 1)
        .read_to_end(&mut buf)?;
    if buf != expected.as_bytes() {
        return Err(invalid("marker mismatch"));
    }
    validate_owned_tree(&tree, nm.dev(), &mut HashSet::new(), 0)?;
    Ok(tx)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Recovery {
    pub removed: usize,
    pub ignored: usize,
    pub busy: bool,
}

/// Recover only verified unpublished stages. Busy means no scan was performed.
pub fn recover(dst_parent: &Path) -> io::Result<Recovery> {
    let parent = cwd_fd(dst_parent)?;
    let ns = match namespace(&parent, false) {
        Ok(ns) => ns,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Recovery::default()),
        Err(e) => return Err(e),
    };
    if let Err(e) = lock(&ns, true) {
        if e.kind() == io::ErrorKind::WouldBlock {
            return Ok(Recovery {
                busy: true,
                ..Recovery::default()
            });
        }
        return Err(e);
    }
    let mut r = Recovery::default();
    for entry in fs::read_dir(fd_path(&ns))? {
        let n = name(&entry?.file_name())?;
        if let Ok(tx) = validate_recovery(&ns, &n) {
            let path = transaction_path(&ns, &n);
            if key(&fs::symlink_metadata(&path)?) != key(&tx.metadata()?) {
                r.ignored += 1;
                continue;
            }
            fs::remove_dir_all(path)?;
            r.removed += 1;
        } else {
            r.ignored += 1;
        }
    }
    if r.removed > 0 {
        ns.sync_all()?;
    }
    Ok(r)
}

/// Copy a trusted, quiescent local source into an absent destination name.
/// The parent directories are caller-selected; ancestors of the supplied paths
/// are resolved normally. No symlink within the tree is followed or copied.
pub fn copy_folder(src: &Path, dst_parent: &Path, dst_name: &OsStr) -> io::Result<()> {
    let src = cwd_fd(src)?;
    let parent = cwd_fd(dst_parent)?;
    copy_impl(&src, &parent, dst_name, &mut || Ok(()))
}

fn copy_impl(
    src: &File,
    parent: &File,
    final_name: &OsStr,
    checkpoint: &mut dyn FnMut() -> io::Result<()>,
) -> io::Result<()> {
    let final_name = name(final_name)?;
    if final_name.as_c_str() == NAMESPACE
        || final_name.to_bytes().starts_with(b".veyra-folder-stage-")
    {
        return Err(invalid("reserved name"));
    }
    let source = key(&src.metadata()?);
    let mut walk = parent.try_clone()?;
    let mut ancestors = HashSet::new();
    loop {
        let k = key(&walk.metadata()?);
        if k == source || !ancestors.insert(k) {
            return Err(invalid("cannot copy a directory into itself"));
        }
        let next = open(&walk, c"..", DIR, 0)?;
        if key(&next.metadata()?) == k {
            break;
        }
        walk = next;
    }
    let ns = namespace(parent, true)?;
    lock(&ns, false)?;
    let n = loop {
        let n = random_transaction()?;
        match mkdir(&ns, &n) {
            Ok(()) => break n,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let tx = open(&ns, &n, DIR, 0)?;
    mkdir(&tx, c"tree")?;
    let tree = open(&tx, c"tree", DIR, 0)?;
    let mut stage = Stage {
        ns: &ns,
        name: n,
        tx,
        tree,
        active: true,
    };
    let result = (|| {
        let value = marker_value(
            &stage.name,
            &ns.metadata()?,
            &stage.tx.metadata()?,
            &stage.tree.metadata()?,
        );
        let mut marker = open(
            &stage.tx,
            c"marker",
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )?;
        marker.write_all(value.as_bytes())?;
        marker.sync_all()?;
        stage.tx.sync_all()?;
        ns.sync_all()?;
        parent.sync_all()?;
        let mut seen = HashSet::new();
        read_tree(src, &stage.tree, source.0, &mut seen, checkpoint, 0)?;
        stage.tree.sync_all()?;
        if key(&open(&stage.tx, c"tree", DIR, 0)?.metadata()?) != key(&stage.tree.metadata()?) {
            return Err(invalid("staging tree was replaced before publication"));
        }
        rc(unsafe {
            libc::renameat2(
                stage.tx.as_raw_fd(),
                c"tree".as_ptr(),
                parent.as_raw_fd(),
                final_name.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        })
    })();
    match result {
        Ok(()) => {
            // The final tree is already published; don't emit a failure which
            // callers might interpret as permission to undo or retry publication.
            let _ = stage.cleanup();
            Ok(())
        }
        Err(e) => match stage.cleanup() {
            Ok(()) => Err(e),
            Err(cleanup) => Err(io::Error::other(format!("{e}; stage cleanup: {cleanup}"))),
        },
    }
}

fn read_tree(
    src: &File,
    dst: &File,
    source_dev: u64,
    seen: &mut HashSet<(u64, u64)>,
    checkpoint: &mut dyn FnMut() -> io::Result<()>,
    depth: usize,
) -> io::Result<()> {
    if depth >= 128 || !seen.insert(key(&src.metadata()?)) {
        return Err(invalid("directory cycle or depth limit"));
    }
    for entry in fs::read_dir(fd_path(src))? {
        let n = name(&entry?.file_name())?;
        let candidate = open(
            src,
            &n,
            libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0,
        )?;
        let m = candidate.metadata()?;
        if m.dev() != source_dev {
            return Err(invalid("cross-filesystem source"));
        }
        if m.is_dir() {
            let dir = open(&candidate, c".", DIR, 0)?;
            mkdir(dst, &n)?;
            let out = open(dst, &n, DIR, 0)?;
            read_tree(&dir, &out, source_dev, seen, checkpoint, depth + 1)?;
            out.sync_all()?;
        } else if m.is_file() {
            let mut input = File::open(fd_path(&candidate))?;
            let mut output = open(
                dst,
                &n,
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )?;
            io::copy(&mut input, &mut output)?;
            output.sync_all()?;
        } else {
            return Err(invalid("symlink or special file in source"));
        }
        checkpoint()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::symlink,
        sync::atomic::{AtomicU64, Ordering},
    };
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            use std::os::unix::fs::DirBuilderExt;
            loop {
                let id = SEQUENCE.fetch_add(1, Ordering::Relaxed);
                let p = std::env::temp_dir()
                    .join(format!("veyra-folder-test-{}-{id}", std::process::id()));
                match fs::DirBuilder::new().mode(0o700).create(&p) {
                    Ok(()) => return Self(p),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("{e}"),
                }
            }
        }
        fn tree(&self) -> PathBuf {
            let s = self.0.join("source");
            fs::create_dir_all(s.join("nested/empty")).unwrap();
            fs::write(s.join("nested/file"), b"payload").unwrap();
            s
        }
        fn no_stages(&self) {
            let p = self.0.join(OsStr::from_bytes(NAMESPACE.to_bytes()));
            if p.exists() {
                assert_eq!(fs::read_dir(p).unwrap().count(), 0);
            }
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn publishes_complete_tree_and_preserves_source() {
        let f = Fixture::new();
        let s = f.tree();
        let dest = f.0.join("copy");
        let mut checks = 0;
        copy_impl(
            &cwd_fd(&s).unwrap(),
            &cwd_fd(&f.0).unwrap(),
            OsStr::new("copy"),
            &mut || {
                checks += 1;
                assert!(!dest.exists());
                Ok(())
            },
        )
        .unwrap();
        assert!(checks >= 3);
        assert_eq!(fs::read(dest.join("nested/file")).unwrap(), b"payload");
        assert_eq!(fs::read(s.join("nested/file")).unwrap(), b"payload");
        assert!(dest.join("nested/empty").is_dir());
        f.no_stages();
    }

    #[test]
    fn occupied_destination_is_never_replaced() {
        let f = Fixture::new();
        let s = f.tree();
        let d = f.0.join("copy");
        fs::create_dir(&d).unwrap();
        assert_eq!(
            copy_folder(&s, &f.0, OsStr::new("copy"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_dir(&d).unwrap().count(), 0);
        f.no_stages();
    }

    #[test]
    fn injected_failure_removes_stage() {
        let f = Fixture::new();
        let s = f.tree();
        let mut checks = 0;
        let err = copy_impl(
            &cwd_fd(&s).unwrap(),
            &cwd_fd(&f.0).unwrap(),
            OsStr::new("copy"),
            &mut || {
                checks += 1;
                if checks >= 2 {
                    Err(io::Error::other("forced stage failure"))
                } else {
                    Ok(())
                }
            },
        )
        .unwrap_err();
        assert_eq!(err.to_string(), "forced stage failure");
        assert!(!f.0.join("copy").exists());
        f.no_stages();
    }

    #[test]
    fn rejects_symlinks_and_special_files_without_following_them() {
        let f = Fixture::new();
        let s = f.tree();
        let link = s.join("nested/link");
        symlink(&s, &link).unwrap();
        assert!(copy_folder(&s, &f.0, OsStr::new("copy")).is_err());
        f.no_stages();
        fs::remove_file(link).unwrap();
        let fifo = name(OsStr::new("pipe")).unwrap();
        let d = cwd_fd(&s).unwrap();
        rc(unsafe { libc::mkfifoat(d.as_raw_fd(), fifo.as_ptr(), 0o600) }).unwrap();
        assert!(copy_folder(&s, &f.0, OsStr::new("copy")).is_err());
        assert!(!f.0.join("copy").exists());
        f.no_stages();
    }

    #[test]
    fn rejects_descendant_and_non_component_names() {
        let f = Fixture::new();
        let s = f.tree();
        assert!(copy_folder(&s, &s.join("nested"), OsStr::new("copy")).is_err());
        assert!(copy_folder(&s, &f.0, OsStr::new("outside/copy")).is_err());
        assert!(!s.join("nested/copy").exists());
        f.no_stages();
    }

    #[test]
    #[ignore = "only invoked in its own subprocess by recovery_after_sigkill"]
    fn crash_worker() {
        let Ok(path) = std::env::var("VEYRA_TEST_CRASH_FOLDER_ROOT") else {
            return;
        };
        let root = PathBuf::from(path);
        let src = cwd_fd(&root.join("source")).unwrap();
        let dst = cwd_fd(&root).unwrap();
        let mut passes = 0;
        let _ = copy_impl(&src, &dst, OsStr::new("final"), &mut || {
            // The third checkpoint is after both items in nested/ and the
            // enclosing directory. A payload really exists, but rename did not run.
            passes += 1;
            if passes < 3 {
                return Ok(());
            }
            // Staging and its marker are already durable here; publication did not run.
            fs::write(root.join("worker-ready"), std::process::id().to_string()).unwrap();
            loop {
                std::thread::park();
            }
        });
        panic!("crash worker unexpectedly continued");
    }

    #[test]
    fn recovery_after_sigkill() {
        use std::{
            os::unix::process::ExitStatusExt,
            process::{Child, Command, Stdio},
            time::{Duration, Instant},
        };
        struct ChildGuard(Child);
        impl Drop for ChildGuard {
            fn drop(&mut self) {
                // Only this dedicated Child handle, never a PID from a file.
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let f = Fixture::new();
        f.tree();
        fs::write(f.0.join("unrelated"), b"preserve").unwrap();
        let mut child = ChildGuard(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "tests::crash_worker", "--ignored"])
                .env("VEYRA_TEST_CRASH_FOLDER_ROOT", &f.0)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        let pid = child.0.id().to_string();
        while fs::read_to_string(f.0.join("worker-ready")).as_deref().ok() != Some(pid.as_str()) {
            assert!(child.0.try_wait().unwrap().is_none());
            assert!(Instant::now() < deadline, "dedicated worker timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
        let ns_path = f.0.join(OsStr::from_bytes(NAMESPACE.to_bytes()));
        let stage = fs::read_dir(&ns_path)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert!(stage.join("marker").is_file());
        assert_eq!(
            fs::read(stage.join("tree/nested/file")).unwrap(),
            b"payload"
        );
        assert!(!f.0.join("final").exists());
        assert!(recover(&f.0).unwrap().busy);
        assert!(stage.exists(), "live transaction must never be reclaimed");
        child.0.kill().unwrap();
        assert_eq!(child.0.wait().unwrap().signal(), Some(libc::SIGKILL));
        assert!(!f.0.join("final").exists());

        let ns = cwd_fd(&ns_path).unwrap();
        let malformed = random_transaction().unwrap();
        mkdir(&ns, &malformed).unwrap();
        let m = open(&ns, &malformed, DIR, 0).unwrap();
        mkdir(&m, c"tree").unwrap();
        let mut forged = open(
            &m,
            c"marker",
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
            0o600,
        )
        .unwrap();
        forged
            .write_all(b"VEYRA_FOLDER_COPY 1\nstate=other\n")
            .unwrap();
        let no_marker = random_transaction().unwrap();
        mkdir(&ns, &no_marker).unwrap();
        let link = transaction_path(&ns, &random_transaction().unwrap());
        symlink(stage.parent().unwrap(), &link).unwrap();
        let file = ns_path.join("unrelated");
        fs::write(&file, b"keep").unwrap();

        assert_eq!(
            recover(&f.0).unwrap(),
            Recovery {
                removed: 1,
                ignored: 4,
                busy: false
            }
        );
        assert!(!stage.exists());
        assert!(!f.0.join("final").exists());
        assert!(transaction_path(&ns, &malformed).exists());
        assert!(transaction_path(&ns, &no_marker).exists());
        assert!(fs::symlink_metadata(link).unwrap().is_symlink());
        assert_eq!(fs::read(file).unwrap(), b"keep");
        assert_eq!(fs::read(f.0.join("unrelated")).unwrap(), b"preserve");
    }
}
