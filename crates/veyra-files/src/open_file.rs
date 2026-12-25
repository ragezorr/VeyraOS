//! Open an ordinary local file using the desktop's configured GIO default.
//! This is not an arbitrary executable launcher or a sandbox for the external application.
#[path = "open_with.rs"]
mod open_with;
pub use open_with::{AppId, Choices};
use std::{
    ffi::{CString, OsStr, OsString},
    fs::{self, File, Metadata},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{FileTypeExt, MetadataExt},
            net::UnixStream,
        },
    },
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenStatus {
    Opened,
    OpenedPreferenceFailed,
    NoHandler,
    Refused,
    Failed,
    Busy,
}

const GIO: &str = "/usr/bin/gio";
const DEADLINE: Duration = Duration::from_secs(3);
const OUTPUT_LIMIT: usize = 16 * 1024;
const HEADER_LIMIT: usize = 4096;
enum Job {
    Open(u64,PathBuf,Vec<OsString>,Option<ScopedIdentity>),
    Choices(u64,PathBuf,Vec<OsString>,ScopedIdentity),
    Choice(u64,Choices,AppId,bool),
}
#[derive(Clone)]
pub enum Reply {
    Opened(u64,OpenStatus),
    Choices(u64,Result<Choices,OpenStatus>),
}
type ResultMessage = Reply;

pub struct Worker {
    jobs: SyncSender<Job>,
    results: Receiver<ResultMessage>,
    door: UnixStream,
    busy: bool,
}

impl Worker {
    pub fn start() -> io::Result<Self> {
        let (door, mut bell) = UnixStream::pair()?;
        door.set_nonblocking(true)?;
        bell.set_nonblocking(true)?;
        let (jobs, incoming) = mpsc::sync_channel::<Job>(1);
        let (outgoing, results) = mpsc::sync_channel::<ResultMessage>(1);
        thread::Builder::new()
            .name("veyra-files-open".into())
            .spawn(move || {
                for job in incoming {
                    let reply=match job {
                        Job::Open(token,root,parts,observed)=>Reply::Opened(token,open_regular(&root,&parts,observed)),
                        Job::Choices(token,root,parts,observed)=>Reply::Choices(token,open_with::choices(root,parts,observed)),
                        Job::Choice(token,choices,app,save)=>Reply::Opened(token,open_with::choose(choices,app,save)),
                    };
                    if outgoing.send(reply).is_err() {
                        break;
                    }
                    if bell.write_all(&[1]).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            jobs,
            results,
            door,
            busy: false,
        })
    }

    pub fn request(
        &mut self,
        token: u64,
        root: PathBuf,
        parts: Vec<OsString>,
    ) -> Result<(), OpenStatus> {
        self.submit(Job::Open(token,root,parts,None))
    }

    pub fn request_observed(&mut self,token:u64,root:PathBuf,parts:Vec<OsString>,observed:ScopedIdentity)->Result<(),OpenStatus>{
        self.submit(Job::Open(token,root,parts,Some(observed)))
    }
    pub fn request_choices(&mut self,token:u64,root:PathBuf,parts:Vec<OsString>,observed:ScopedIdentity)->Result<(),OpenStatus>{
        self.submit(Job::Choices(token,root,parts,observed))
    }
    pub fn request_choice(&mut self,token:u64,choices:Choices,app:AppId,make_default:bool)->Result<(),OpenStatus>{
        self.submit(Job::Choice(token,choices,app,make_default))
    }
    fn submit(&mut self,job:Job)->Result<(),OpenStatus>{
        if self.busy {return Err(OpenStatus::Busy);}
        self.jobs
            .try_send(job)
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => OpenStatus::Busy,
                mpsc::TrySendError::Disconnected(_) => OpenStatus::Failed,
            })?;
        self.busy = true;
        Ok(())
    }

    pub fn fd(&self) -> i32 {
        self.door.as_raw_fd()
    }

    pub fn take_reply(&mut self) -> Option<Reply> {
        let mut b = [0; 4];
        while self.door.read(&mut b).is_ok_and(|n| n != 0) {}
        let result = self.results.try_recv().ok()?;
        self.busy = false;
        Some(result)
    }
    // Compatibility for callers using only the original Open request.
    pub fn take(&mut self)->Option<(u64,OpenStatus)>{
        match self.take_reply()?{Reply::Opened(token,status)=>Some((token,status)),Reply::Choices(..)=>None}
    }
}

fn child(parent: &File, name: &OsStr, flags: i32) -> io::Result<File> {
    let name = CString::new(name.as_bytes())?;
    // SAFETY: valid parent fd and nul-terminated name, no mode argument needed.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: sole owner of the fresh descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn single_component(s: &OsStr) -> bool {
    let mut components = Path::new(s).components();
    matches!(components.next(), Some(Component::Normal(name)) if name == s)
        && components.next().is_none()
}

fn prohibited_name(name: &OsStr) -> bool {
    let name = name.as_bytes().to_ascii_lowercase();
    [
        b".desktop".as_slice(),
        b".appimage",
        b".exe",
        b".com",
        b".msi",
        b".run",
        b".bat",
        b".cmd",
    ]
    .iter()
    .any(|ext| name.ends_with(ext))
}

fn pin_regular(root: &Path, parts: &[OsString]) -> Result<(File, PathBuf), OpenStatus> {
    let (leaf, parents) = parts.split_last().ok_or(OpenStatus::Refused)?;
    if !root.is_absolute()
        || !parts.iter().all(|name| single_component(name))
        || prohibited_name(leaf)
    {
        return Err(OpenStatus::Refused);
    }
    let mut dir = File::open("/").map_err(|_| OpenStatus::Failed)?;
    let mut path = PathBuf::from("/");
    let dir_flags = libc::O_PATH | libc::O_DIRECTORY;
    for part in root.components().skip(1) {
        let Component::Normal(name) = part else {
            return Err(OpenStatus::Refused);
        };
        dir = child(&dir, name, dir_flags).map_err(|_| OpenStatus::Refused)?;
        path.push(name);
    }
    for name in parents {
        dir = child(&dir, name, dir_flags).map_err(|_| OpenStatus::Refused)?;
        path.push(name);
    }
    let file = child(&dir, leaf, libc::O_PATH).map_err(|_| OpenStatus::Refused)?;
    let meta = file.metadata().map_err(|_| OpenStatus::Failed)?;
    // O_PATH has no open-time I/O side effects on FIFOs, devices, or sockets.
    if !meta.is_file() || meta.mode() & 0o111 != 0 {
        return Err(OpenStatus::Refused);
    }
    path.push(leaf);
    Ok((file, path))
}

fn executable_header(bytes: &[u8]) -> bool {
    const MAGIC: &[&[u8]] = &[
        b"#!",
        b"\x7fELF",
        b"\0asm",
        b"\xca\xfe\xba\xbe", // Java class and fat Mach-O.
        b"\xbe\xba\xfe\xca",
        b"\xca\xfe\xba\xbf",
        b"\xbf\xba\xfe\xca",
        b"\xfe\xed\xfa\xce",
        b"\xce\xfa\xed\xfe",
        b"\xfe\xed\xfa\xcf",
        b"\xcf\xfa\xed\xfe",
    ];
    let trimmed_bom = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    if MAGIC.iter().any(|magic| trimmed_bom.starts_with(magic)) {
        return true;
    }
    // PE's DOS stub; require header fields rather than rejecting normal text
    // whose first two characters happen to be MZ.
    if bytes.starts_with(b"MZ")
        && bytes.get(2..4).is_some_and(|x| x[1] < 2)
        && bytes.get(4..6).is_some_and(|x| x[1] < 32)
        && bytes.get(8..10).is_some_and(|x| x[0] >= 2 && x[1] == 0)
    {
        return true;
    }
    // KDE variants and GIO recognize these launchers; check group markers even
    // with a misleading extension or leading comments/whitespace.
    trimmed_bom.split(|&b| b == b'\n').any(|line| {
        matches!(
            line.trim_ascii(),
            b"[Desktop Entry]" | b"[KDE Desktop Entry]"
        )
    })
}

fn safe_header(pin: &File) -> Result<(), OpenStatus> {
    let f =
        File::open(format!("/proc/self/fd/{}", pin.as_raw_fd())).map_err(|_| OpenStatus::Failed)?;
    let mut bytes = Vec::with_capacity(HEADER_LIMIT);
    f.take(HEADER_LIMIT as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| OpenStatus::Failed)?;
    if executable_header(&bytes) {
        Err(OpenStatus::Refused)
    } else {
        Ok(())
    }
}

fn content_type(output: &[u8]) -> Option<&str> {
    let raw = output.rsplit(|&b| b == b'\n').find_map(|line| {
        line.trim_ascii_start()
            .strip_prefix(b"standard::content-type: ")
    })?;
    let raw = std::str::from_utf8(raw).ok()?;
    let (kind, subtype) = raw.split_once('/')?;
    let valid = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-' | b'_' | b'!'))
    };
    (valid(kind) && valid(subtype)).then_some(raw)
}

fn prohibited_type(mime: &str) -> bool {
    matches!(
        mime,
        "application/x-desktop"
            | "application/x-executable"
            | "application/x-pie-executable"
            | "application/x-sharedlib"
            | "application/x-msdownload"
            | "application/x-ms-dos-executable"
            | "application/x-msi"
            | "application/x-shellscript"
            | "text/x-shellscript"
            | "application/x-iso9660-appimage"
            | "application/x-appimage"
            | "application/x-mach-binary"
            | "application/vnd.microsoft.portable-executable"
    )
}

fn check_default(output: &[u8]) -> Result<(), OpenStatus> {
    let first = output.split(|&b| b == b'\n').next().unwrap_or_default();
    if first.starts_with(b"Default application for ")
        && first.trim_ascii_end().ends_with(b".desktop")
    {
        Ok(())
    } else if first.starts_with(b"No default applications") {
        Err(OpenStatus::NoHandler)
    } else {
        Err(OpenStatus::Failed)
    }
}

fn run_command(command: &mut Command, deadline: Instant) -> Result<Vec<u8>, OpenStatus> {
    if Instant::now() >= deadline {
        return Err(OpenStatus::Failed);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| OpenStatus::Failed)?;
    let result = (|| {
        let mut stdout = child.stdout.take().ok_or(OpenStatus::Failed)?;
        let fd = stdout.as_raw_fd();
        // SAFETY: fcntl operates on the valid private stdout pipe descriptor.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(OpenStatus::Failed);
        }
        let mut out = Vec::new();
        let mut buf = [0; 4096];
        loop {
            match stdout.read(&mut buf) {
                Ok(n) if n > 0 => {
                    if out.len() + n > OUTPUT_LIMIT {
                        return Err(OpenStatus::Failed);
                    }
                    out.extend_from_slice(&buf[..n]);
                    continue;
                }
                Ok(_) => {}
                Err(e)
                    if e.kind() == io::ErrorKind::WouldBlock
                        || e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return Err(OpenStatus::Failed),
            }
            if let Some(status) = child.try_wait().map_err(|_| OpenStatus::Failed)? {
                // Drain any last bytes after exit, without waiting for a
                // foreground application that inherited a copy of the pipe.
                loop {
                    match stdout.read(&mut buf) {
                        Ok(n) if n > 0 && out.len() + n <= OUTPUT_LIMIT => {
                            out.extend_from_slice(&buf[..n])
                        }
                        Ok(0) => break,
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                        _ => return Err(OpenStatus::Failed),
                    }
                }
                return if status.success() {
                    Ok(out)
                } else {
                    Err(OpenStatus::Failed)
                };
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(OpenStatus::Failed);
            }
            thread::sleep(remaining.min(Duration::from_millis(10)));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn gio_query() -> Command {
    let mut c = Command::new(GIO);
    c.env("LC_ALL", "C");
    c
}

fn launch(root: &Path, parts: &[OsString], observed:Option<ScopedIdentity>) -> Result<(), OpenStatus> {
    let deadline = Instant::now() + DEADLINE;
    let (pin, path) = pin_regular(root, parts)?;
    let identity=ScopedIdentity::observed(&pin.metadata().map_err(|_|OpenStatus::Failed)?);
    if observed.is_some_and(|v|v!=identity){return Err(OpenStatus::Refused);}
    safe_header(&pin)?;
    let info = run_command(
        gio_query()
            .args(["info", "--attributes=standard::content-type", "--"])
            .arg(&path),
        deadline,
    )?;
    let mime = content_type(&info).ok_or(OpenStatus::Failed)?;
    if prohibited_type(mime) {
        return Err(OpenStatus::Refused);
    }
    if let Some(app)=open_with::preferred(mime)?{
        return open_with::launch_preferred(root,parts,identity,mime,app);
    }
    let associations = run_command(gio_query().args(["mime", mime]), deadline)?;
    check_default(&associations)?;
    // Revalidate immediately before invoking GIO, which must ultimately
    // pass a real pathname (and normal read/write semantics) to the handler.
    // Neither this check nor the worker is a sandbox: after dispatch, a
    // simultaneous path replacement or edit is outside Veyra's guarantees.
    let (current, absolute) = pin_regular(root, parts)?;
    let first = pin.metadata().map_err(|_| OpenStatus::Failed)?;
    let last = current.metadata().map_err(|_| OpenStatus::Failed)?;
    if ScopedIdentity::observed(&first) != ScopedIdentity::observed(&last)
        || absolute != path
        || path.canonicalize().map_err(|_| OpenStatus::Refused)? != path
    {
        return Err(OpenStatus::Refused);
    }
    safe_header(&current)?;
    run_command(Command::new(GIO).args(["open", "--"]).arg(&path), deadline)?;
    Ok(())
}

fn open_regular(root: &Path, parts: &[OsString], observed:Option<ScopedIdentity>) -> OpenStatus {
    launch(root, parts, observed).map_or_else(|status| status, |()| OpenStatus::Opened)
}

/// A user-selected local working directory. A retained directory descriptor
/// prevents replacement of the original root inode while results are live.
#[derive(Clone)]
pub struct ScopedRoot {
    path: PathBuf,
    anchor: Arc<File>,
    identity: (u64, u64),
    mount: u64,
}

impl ScopedRoot {
    pub fn new(path: PathBuf) -> Result<Self, OpenStatus> {
        let (anchor, path) = open_workspace_root(&path)?;
        let meta = anchor.metadata().map_err(|_| OpenStatus::Failed)?;
        let mount = meta.dev();
        Ok(Self {
            path,
            anchor: Arc::new(anchor),
            identity: (mount, meta.ino()),
            mount,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Get an independent descriptor and prove the visible path still points
    /// to the authorized directory, not a replacement at the same pathname.
    pub fn current(&self) -> Result<File, OpenStatus> {
        let (current, path) = open_workspace_root(&self.path)?;
        let stat = current.metadata().map_err(|_| OpenStatus::Failed)?;
        if path != self.path || (stat.dev(), stat.ino()) != self.identity {
            return Err(OpenStatus::Refused);
        }
        self.anchor.try_clone().map_err(|_| OpenStatus::Failed)
    }

    /// Used for bounded filename enumeration. The caller starts at current()
    /// and passes only directories it pinned using this same method.
    pub fn child(&self, parent: &File, name: &OsStr) -> Result<File, OpenStatus> {
        if !visible_component(name) {
            return Err(OpenStatus::Refused);
        }
        let name = CString::new(name.as_bytes()).map_err(|_| OpenStatus::Refused)?;
        // SAFETY: Linux open_how consists of three u64 fields; zero is
        // the required initialization for unspecified options and mode.
        let mut how: libc::open_how = unsafe { std::mem::zeroed() };
        how.flags = (libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC) as u64;
        how.resolve = libc::RESOLVE_BENEATH
            | libc::RESOLVE_NO_SYMLINKS
            | libc::RESOLVE_NO_MAGICLINKS
            | libc::RESOLVE_NO_XDEV;
        // SAFETY: parent is an owned, pinned directory descriptor; name is
        // a single C-string component and open_how remains initialized.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                parent.as_raw_fd(),
                name.as_ptr(),
                &how,
                std::mem::size_of::<libc::open_how>(),
            )
        };
        // No weaker fallback across mount points or on an unsupported kernel.
        if fd < 0 {
            return Err(OpenStatus::Refused);
        }
        // SAFETY: fd is a fresh descriptor uniquely owned by this File.
        let pin = unsafe { File::from_raw_fd(fd as i32) };
        let meta = pin.metadata().map_err(|_| OpenStatus::Failed)?;
        if meta.dev() != self.mount
            || !(meta.is_dir()
                || meta.is_file()
                    && meta.mode() & 0o111 == 0
                    && !prohibited_name(OsStr::from_bytes(name.as_bytes())))
        {
            return Err(OpenStatus::Refused);
        }
        Ok(pin)
    }

    pub fn descend(&self, mut dir: File, parts: &[OsString]) -> Result<File, OpenStatus> {
        for part in parts {
            dir = self.child(&dir, part)?;
        }
        Ok(dir)
    }
}

fn visible_component(name: &OsStr) -> bool {
    single_component(name) && !name.as_bytes().starts_with(b".")
}

fn open_workspace_root(path: &Path) -> Result<(File, PathBuf), OpenStatus> {
    let mut parts = path.components();
    if parts.next() != Some(Component::RootDir) {
        return Err(OpenStatus::Refused);
    }
    let mut current = File::open("/").map_err(|_| OpenStatus::Failed)?;
    let mut normalized = PathBuf::from("/");
    for (index, component) in parts.enumerate() {
        let Component::Normal(name) = component else {
            return Err(OpenStatus::Refused);
        };
        if index >= 32 || index == 0 && matches!(name.as_bytes(), b"proc" | b"dev" | b"sys") {
            return Err(OpenStatus::Refused);
        }
        current = child(&current, name, libc::O_PATH | libc::O_DIRECTORY)
            .map_err(|_| OpenStatus::Refused)?;
        normalized.push(name);
    }
    if normalized == Path::new("/") || !local_workspace_fs(&current) {
        return Err(OpenStatus::Refused);
    }
    Ok((current, normalized))
}

fn local_workspace_fs(file: &File) -> bool {
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: valid live descriptor and room for one statfs structure.
    if unsafe { libc::fstatfs(file.as_raw_fd(), info.as_mut_ptr()) } != 0 {
        return false;
    }
    // SAFETY: fstatfs succeeded and initialized the structure.
    let filesystem = unsafe { info.assume_init() }.f_type as u32;
    matches!(
        filesystem,
        0xEF53        // ext2/3/4
        | 0x9123_683E  // Btrfs
        | 0x5846_5342  // XFS
        | 0x0102_1994  // tmpfs / disposable runtime
        | 0x794C_7630  // OverlayFS / disposable workspaces
        | 0xF2F5_2010 // F2FS
    )
}

/// Exact metadata from the search match, including versions so a rewritten
/// file is not acted on as if it were still the chosen result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScopedIdentity {
    device: u64,
    inode: u64,
    mode: u32,
    size: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}

impl ScopedIdentity {
    pub const fn from_snapshot(device:u64,inode:u64,mode:u32,size:u64,mtime:(i64,i64),ctime:(i64,i64))->Self{
        Self{device,inode,mode,size,mtime,ctime}
    }
    pub fn observed(meta: &Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            mode: meta.mode(),
            size: meta.size(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
            ctime: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

fn pin_scoped(
    scope: &ScopedRoot,
    parts: &[OsString],
    observed: ScopedIdentity,
) -> Result<File, OpenStatus> {
    if parts.is_empty() || parts.len() > 12 {
        return Err(OpenStatus::Refused);
    }
    let pin = scope.descend(scope.current()?, parts)?;
    let meta = pin.metadata().map_err(|_| OpenStatus::Failed)?;
    if ScopedIdentity::observed(&meta) != observed {
        return Err(OpenStatus::Refused);
    }
    Ok(pin)
}

fn nested_gio(socket: &Path) -> Command {
    let mut command = gio_query();
    command
        .env("WAYLAND_DISPLAY", socket)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("DBUS_STARTER_ADDRESS")
        .env_remove("DBUS_STARTER_BUS_TYPE")
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/dev/null")
        .env("GIO_USE_VFS", "local");
    command
}

/// Open a match only after an explicit Spotlight action. Uses the configured
/// GIO file/folder handler, not a shell, and supplies the nested Wayland socket.
/// A default handler can be absent or incompatible with the nested session.
pub fn open_scoped(
    scope: &ScopedRoot,
    parts: &[OsString],
    observed: ScopedIdentity,
    socket: &Path,
) -> OpenStatus {
    let run = || {
        let deadline = Instant::now() + DEADLINE;
        let pin = pin_scoped(scope, parts, observed)?;
        // SAFETY: geteuid has no pointer arguments.
        let uid = unsafe { libc::geteuid() };
        if !socket.is_absolute()
            || !fs::symlink_metadata(socket)
                .is_ok_and(|meta| meta.file_type().is_socket() && meta.uid() == uid)
        {
            return Err(OpenStatus::Refused);
        }
        let mut path = scope.path().to_owned();
        path.extend(parts);
        let folder = pin.metadata().map_err(|_| OpenStatus::Failed)?.is_dir();
        let info = if folder {
            None
        } else {
            safe_header(&pin)?;
            Some(run_command(
                nested_gio(socket)
                    .args(["info", "--attributes=standard::content-type", "--"])
                    .arg(&path),
                deadline,
            )?)
        };
        let mime = match &info {
            None => "inode/directory",
            Some(info) => content_type(info).ok_or(OpenStatus::Failed)?,
        };
        if prohibited_type(mime) {
            return Err(OpenStatus::Refused);
        }
        let associations = run_command(nested_gio(socket).args(["mime", mime]), deadline)?;
        check_default(&associations)?;

        let final_pin = pin_scoped(scope, parts, observed)?;
        if !folder {
            safe_header(&final_pin)?;
        }
        // GIO must pass a real pathname to the external application.
        // Revalidation is not a guarantee against replacement after dispatch.
        run_command(nested_gio(socket).args(["open", "--"]).arg(path), deadline)?;
        Ok(())
    };
    run().map_or_else(|status| status, |()| OpenStatus::Opened)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };
    use tempfile::tempdir;

    #[test]
    fn scoped_open_revalidates_exact_version_and_kind_without_dispatching() {
        let sandbox = tempdir().unwrap();
        let workspace = sandbox.path().join("scope");
        fs::create_dir_all(workspace.join("folder")).unwrap();
        let path = workspace.join("folder/file.txt");
        fs::write(&path, b"first").unwrap();
        let scope = ScopedRoot::new(workspace.clone()).unwrap();
        let file = ScopedIdentity::observed(&path.metadata().unwrap());
        let folder = ScopedIdentity::observed(&workspace.join("folder").metadata().unwrap());
        assert!(
            pin_scoped(&scope, &["folder".into()], folder)
                .unwrap()
                .metadata()
                .unwrap()
                .is_dir()
        );
        let selected = ["folder".into(), "file.txt".into()];
        assert!(pin_scoped(&scope, &selected, file).is_ok());
        fs::write(&path, b"changed bytes").unwrap();
        assert_eq!(
            pin_scoped(&scope, &selected, file).unwrap_err(),
            OpenStatus::Refused
        );
        let current = ScopedIdentity::observed(&path.metadata().unwrap());
        fs::remove_file(&path).unwrap();
        symlink("/etc/hosts", &path).unwrap();
        assert_eq!(
            pin_scoped(&scope, &selected, current).unwrap_err(),
            OpenStatus::Refused
        );
        let fifo = CString::new(workspace.join("fifo").as_os_str().as_bytes()).unwrap();
        // SAFETY: fixture-local filename inside a disposable work directory.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert_eq!(
            scope
                .child(&scope.current().unwrap(), OsStr::new("fifo"))
                .unwrap_err(),
            OpenStatus::Refused
        );
    }

    #[test]
    fn rooted_selection_refuses_traversal_symlink_and_special_file() {
        let d = tempdir().unwrap();
        let root = d.path();
        fs::write(root.join("Обычный ; - \"файл\".txt"), "MZ is just text").unwrap();
        let normal = OsString::from("Обычный ; - \"файл\".txt");
        let (pin, p) = pin_regular(root, std::slice::from_ref(&normal)).unwrap();
        assert_eq!(p, root.join(normal));
        assert_eq!(safe_header(&pin), Ok(()));
        symlink("/etc/hosts", root.join("linked.txt")).unwrap();
        for part in [
            "../hosts",
            "/",
            "nested/file",
            "linked.txt",
            ".",
            "hey.desktop",
            "evil.DESKTOP",
        ] {
            assert_eq!(
                pin_regular(root, &[part.into()]).unwrap_err(),
                OpenStatus::Refused
            );
        }
        fs::create_dir(root.join("sub")).unwrap();
        assert_eq!(
            pin_regular(root, &["sub".into()]).unwrap_err(),
            OpenStatus::Refused
        );
        let fifo = root.join("fifo");
        let c = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: valid path to a disposable nonexisting entry.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        assert_eq!(
            pin_regular(root, &["fifo".into()]).unwrap_err(),
            OpenStatus::Refused
        );
    }

    #[test]
    fn blocks_executable_mode_and_disguised_headers_without_rejecting_ordinary_text() {
        let d = tempdir().unwrap();
        let file = d.path().join("report.txt");
        fs::write(&file, "regular data").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            pin_regular(d.path(), &["report.txt".into()]).unwrap_err(),
            OpenStatus::Refused
        );
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        for bytes in [
            b"#! /bin/sh\n".as_slice(),
            b"\x7fELF",
            b"\xef\xbb\xbf# heading\n[Desktop Entry]\n",
            b"\0asm",
        ] {
            fs::write(&file, bytes).unwrap();
            let (pin, _) = pin_regular(d.path(), &["report.txt".into()]).unwrap();
            assert_eq!(safe_header(&pin), Err(OpenStatus::Refused));
        }
        assert!(!executable_header("MZ about café\n[Mock Entry]".as_bytes()));
    }

    #[test]
    fn parses_gio_default_and_content_type_without_other_association_fallback() {
        assert_eq!(
            content_type(b"attributes:\n  standard::content-type: text/plain\n"),
            Some("text/plain")
        );
        assert_eq!(
            content_type(b"attributes:\n  standard::content-type: --help\n"),
            None
        );
        assert_eq!(
            content_type(
                b"local path: /example\xff\nattributes:\n  standard::content-type: text/plain\n"
            ),
            Some("text/plain")
        );
        assert_eq!(
            check_default(
                b"No default applications for x\nRegistered applications:\n viewer.desktop"
            ),
            Err(OpenStatus::NoHandler)
        );
        assert_eq!(
            check_default(b"Default application for x: viewer.desktop\n"),
            Ok(())
        );
        assert_eq!(
            check_default(b"arbitrary diagnostic\n"),
            Err(OpenStatus::Failed)
        );
    }

    #[test]
    fn child_time_and_output_are_bounded() {
        let start = Instant::now();
        assert_eq!(
            run_command(
                Command::new("/usr/bin/sleep").arg("30"),
                start + Duration::from_millis(70)
            ),
            Err(OpenStatus::Failed)
        );
        assert!(start.elapsed() < Duration::from_secs(2));
        assert_eq!(
            run_command(&mut Command::new("/usr/bin/yes"), Instant::now() + DEADLINE),
            Err(OpenStatus::Failed)
        );
    }

    #[test]
    fn worker_busy_and_token_flow_are_bounded() {
        let d = tempdir().unwrap();
        let mut worker = Worker::start().unwrap();
        let root = d.path().to_owned();
        assert_eq!(
            worker.request(1, root.clone(), vec!["deny.desktop".into()]),
            Ok(())
        );
        assert_eq!(
            worker.request(2, root, vec!["never.desktop".into()]),
            Err(OpenStatus::Busy)
        );
        let mut pfd = libc::pollfd {
            fd: worker.fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one initialized fd slot is passed for at most a second.
        assert_eq!(unsafe { libc::poll(&mut pfd, 1, 1000) }, 1);
        assert_eq!(worker.take(), Some((1, OpenStatus::Refused)));
        assert_eq!(worker.take(), None);
    }
}
