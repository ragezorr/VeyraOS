//! Latest-only Spotlight jobs. Neither catalog scans nor external file/app
//! launches run on the compositor's event loop.
use crate::{
    notification_icons::Resolver,
    spotlight_apps::{self, AppEntry, Catalog, LaunchRecord},
    spotlight_files,
};
use std::{
    io::{self, Read, Write},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::net::UnixStream,
    },
    path::PathBuf,
    process::Child,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread::{self, Thread},
    time::{Duration, Instant},
};
use veyra_shell::{App, NotificationIcon, SpotlightArt, SpotlightRow};

const MAX_ROWS: usize = 6;
const MAX_CHILDREN: usize = 8;
const MAX_LOOKUP: usize = 24;
const CATALOG_TTL: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub(crate) enum Target {
    Native(App),
    Application(spotlight_apps::AppEntry),
    File(spotlight_files::Hit),
}

impl Target {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Native(App::Monitor) => "monitor",
            Self::Native(_) => "native",
            Self::Application(_) => "application",
            Self::File(hit) if hit.is_dir => "folder",
            Self::File(_) => "file",
        }
    }
}

pub(crate) struct Match {
    pub row: SpotlightRow,
    pub target: Target,
}

pub(crate) struct Batch {
    pub revision: u64,
    pub matches: Vec<Match>,
    pub has_root: bool,
}

pub(crate) struct Opened {
    pub revision: u64,
    pub success: bool,
    pub notice: &'static str,
    pub launched: Option<LaunchRecord>,
}

pub(crate) struct ResolvedApp {
    pub entry: AppEntry,
    pub icon: Option<NotificationIcon>,
}

pub(crate) struct ResolvedApps {
    pub revision: u64,
    pub entries: Vec<ResolvedApp>,
}

type Exits = Vec<(u32, u64)>;

#[derive(Default)]
struct Mail {
    query: Option<(u64, String)>,
    launch: Option<(u64, Target)>,
    results: Option<Batch>,
    opened: Option<Opened>,
    dock_lookup: Option<(u64, Vec<String>)>,
    dock_results: Option<ResolvedApps>,
    dock_restore: Option<(u64, Vec<String>)>,
    dock_restored: Option<ResolvedApps>,
    dock_launch: Option<(u64, AppEntry)>,
    dock_launching: bool,
    dock_opened: Option<Opened>,
    exits: Exits,
    downloads_scan: Option<u64>,
    downloads_ready: Option<(u64, crate::downloads_stack::Snapshot)>,
    downloads_open: Option<(u64, veyra_files::open_file::ScopedRoot, crate::downloads_stack::Entry)>,
    downloads_opening: bool,
    downloads_opened: Option<(u64, veyra_files::open_file::OpenStatus)>,
}

pub(crate) struct Monitor {
    mail: Arc<Mutex<Mail>>,
    revision: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    worker: Thread,
    reader: UnixStream,
}

fn normalize(s: &str) -> String {
    s.trim().to_lowercase().replace('ё', "е")
}

fn matches(s: &str, query: &str) -> bool {
    let s = normalize(s);
    query.split_whitespace().all(|term| s.contains(term))
}

fn native_rows(query: &str) -> Vec<Match> {
    [
        (
            App::Files,
            "Файлы",
            "files finder file manager",
            SpotlightArt::Files,
        ),
        (
            App::Settings,
            "Настройки",
            "settings preferences конфигурация",
            SpotlightArt::Settings,
        ),
        (App::Notes, "Заметки", "notes notebook", SpotlightArt::Notes),
        (App::Monitor, "Монитор системы", "мониторинг activity monitor system cpu gpu ram процессы память", SpotlightArt::Monitor),
    ]
    .into_iter()
    .filter(|item| matches(&format!("{} {}", item.1, item.2), query))
    .filter(|item| {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join(item.0.binary())))
            .is_some_and(|path| path.is_file())
    })
    .map(|(app, name, _, art)| Match {
        row: SpotlightRow {
            name: name.into(),
            subtitle: "Приложение".into(),
            art,
            icon: None,
            pin: None,
        },
        target: Target::Native(app),
    })
    .collect()
}

fn file_art(hit: &spotlight_files::Hit, root: &spotlight_files::Root) -> SpotlightArt {
    let fallback = if hit.is_dir {
        SpotlightArt::Folder
    } else {
        match hit
            .name
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "png" | "jpeg" | "jpg" | "webp" | "gif" | "bmp" | "avif" => SpotlightArt::Image,
            "zip" | "tar" | "gz" | "xz" | "7z" | "zst" => SpotlightArt::Archive,
            _ => SpotlightArt::Text,
        }
    };
    if veyra_ui::colloid_icons::enabled() {
        fallback.with_file_art(hit.themed_art(root))
    } else {
        fallback
    }
}

fn search(
    query: &str,
    root: Option<&spotlight_files::Root>,
    catalog: &Catalog,
    icons: &mut Resolver,
    cancelled: impl Fn() -> bool,
) -> Vec<Match> {
    let q = normalize(query);
    if q.is_empty() || cancelled() {
        return Vec::new();
    }
    let mut rows = native_rows(&q);
    rows.extend(
        catalog
            .search(query, &cancelled)
            .into_iter()
            .map(|app| Match {
                row: SpotlightRow {
                    name: app.name,
                    subtitle: app.subtitle,
                    art: SpotlightArt::App,
                    icon: None,
                    pin: None,
                },
                target: Target::Application(app.entry),
            }),
    );
    if !cancelled()
        && let Some(root) = root
    {
        rows.extend(
            spotlight_files::search(root, query, &cancelled)
                .into_iter()
                .map(|hit| Match {
                    row: SpotlightRow {
                        name: hit.name.clone(),
                        subtitle: hit.detail.clone(),
                        art: file_art(&hit, root),
                        icon: None,
                        pin: None,
                    },
                    target: Target::File(hit),
                }),
        );
    }
    // Prefer the full name, then prefix. Keep provider ranking for ties.
    rows.sort_by_cached_key(|row| {
        let name = normalize(&row.row.name);
        if name == q {
            0
        } else if name.starts_with(&q) {
            1
        } else {
            2
        }
    });
    rows.truncate(MAX_ROWS);
    for row in &mut rows {
        if cancelled() {
            return Vec::new();
        }
        if let Target::Application(entry) = &row.target {
            row.row.icon = icons.catalog_icon(entry);
        }
    }
    rows
}

struct WorkerProcesses {
    children: Arc<AtomicUsize>,
    mail: Arc<Mutex<Mail>>,
    bell: Arc<UnixStream>,
}

fn wake(mut bell: &UnixStream) {
    // A full nonblocking pipe is already readable; retry only interruptions.
    while let Err(error) = bell.write(&[1]) {
        if error.kind() != io::ErrorKind::Interrupted {
            break;
        }
    }
}

impl WorkerProcesses {
    fn launch(
        &self,
        entry: &AppEntry,
        socket: &std::path::Path,
        revision: u64,
        cancelled: impl Fn() -> bool,
    ) -> Opened {
        let opened = |success, notice, launched| Opened {
            revision,
            success,
            notice,
            launched,
        };
        if self.children.load(Ordering::Acquire) >= MAX_CHILDREN {
            return opened(false, "Слишком много запущенных приложений.", None);
        }
        let (mut child, record) = match entry.open_recorded(socket, cancelled) {
            Ok(verified) => verified,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {
                return opened(false, "Открытие отменено.", None);
            }
            Err(_) => return opened(false, "Не удалось запустить приложение.", None),
        };
        // A command that immediately fails is not a live Dock source. A
        // successful short command is still a success, without mapped-window identity.
        thread::sleep(Duration::from_millis(100));
        match child.try_wait() {
            Ok(Some(status)) => {
                return opened(status.success(), "Не удалось запустить приложение.", None);
            }
            Ok(None) => {}
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return opened(false, "Не удалось отследить приложение.", None);
            }
        }
        if self.reap(child, &record) {
            opened(true, "", Some(record))
        } else {
            opened(false, "Не удалось отследить приложение.", None)
        }
    }

    fn reap(&self, child: Child, record: &LaunchRecord) -> bool {
        let holder = Arc::new(Mutex::new(Some(child)));
        let process = holder.clone();
        let count = self.children.clone();
        let mail = self.mail.clone();
        let bell = self.bell.clone();
        let exited = (record.pid, record.start_time);
        self.children.fetch_add(1, Ordering::AcqRel);
        if thread::Builder::new()
            .name("veyra-app-reap".into())
            .spawn(move || {
                if let Ok(mut slot) = process.lock()
                    && let Some(mut child) = slot.take()
                {
                    let _ = child.wait();
                }
                // The compositor can drop later window events if this generation
                // already exited. This mailbox is bounded by accepted outstanding launches.
                if let Ok(mut state) = mail.lock() {
                    if state.exits.len() >= MAX_CHILDREN * 4 {
                        state.exits.remove(0);
                    }
                    state.exits.push(exited);
                    wake(&bell);
                }
                count.fetch_sub(1, Ordering::AcqRel);
            })
            .is_err()
        {
            if let Ok(mut slot) = holder.lock()
                && let Some(mut child) = slot.take()
            {
                let _ = child.kill();
                let _ = child.wait();
            }
            self.children.fetch_sub(1, Ordering::AcqRel);
            return false;
        }
        true
    }
}

enum Job {
    Search(u64, String),
    Open(u64, Target),
    Lookup(u64, Vec<String>),
    Restore(u64, Vec<String>),
    DockOpen(u64, AppEntry),
    DownloadsScan(u64),
    DownloadsOpen(u64, veyra_files::open_file::ScopedRoot, crate::downloads_stack::Entry),
}

impl Mail {
    fn next(&mut self) -> Option<Job> {
        if let Some((revision, target)) = self.launch.take() {
            Some(Job::Open(revision, target))
        } else if let Some((revision, entry)) = self.dock_launch.take() {
            Some(Job::DockOpen(revision, entry))
        } else if let Some((revision, root, entry)) = self.downloads_open.take() {
            Some(Job::DownloadsOpen(revision, root, entry))
        } else if let Some(revision) = self.downloads_scan.take() {
            Some(Job::DownloadsScan(revision))
        } else if let Some((revision, ids)) = self.dock_lookup.take() {
            Some(Job::Lookup(revision, ids))
        } else if let Some((revision, ids)) = self.dock_restore.take() {
            Some(Job::Restore(revision, ids))
        } else {
            self.query
                .take()
                .map(|(revision, query)| Job::Search(revision, query))
        }
    }
}

fn catalog<'a>(
    cache: &'a mut Option<(Instant, Catalog)>,
    fixture: Option<&std::path::Path>,
    stop: &AtomicBool,
    installer_session: bool,
) -> &'a Catalog {
    if cache
        .as_ref()
        .is_none_or(|(time, _)| time.elapsed() >= CATALOG_TTL)
    {
        let mut snapshot = Catalog::discover(fixture, || stop.load(Ordering::Acquire));
        if installer_session{snapshot.add_installer();}
        *cache = Some((Instant::now(), snapshot));
    }
    &cache.as_ref().expect("catalog snapshot installed").1
}

impl Monitor {
    pub fn start(socket: PathBuf, installer_session:bool) -> io::Result<Self> {
        let (reader, bell) = UnixStream::pair()?;
        reader.set_nonblocking(true)?;
        bell.set_nonblocking(true)?;
        let mail = Arc::new(Mutex::new(Mail::default()));
        let revision = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (orders, current, quit) = (mail.clone(), revision.clone(), stop.clone());
        let test = std::env::var("VEYRA_TEST_XVFB").as_deref() == Ok("1");
        let apps_fixture = (cfg!(debug_assertions)
            && test
            && std::env::var_os("DISPLAY").is_some()
            && std::env::var_os("WAYLAND_DISPLAY").is_none()
            && std::env::var_os("WAYLAND_SOCKET").is_none())
        .then(|| std::env::var_os("VEYRA_SPOTLIGHT_TEST_APPS").map(PathBuf::from))
        .flatten();
        let worker = thread::Builder::new()
            .name("veyra-spotlight".into())
            .spawn(move || {
                let processes = WorkerProcesses {
                    children: Arc::new(AtomicUsize::new(0)),
                    mail: orders.clone(),
                    bell: Arc::new(bell),
                };
                let mut scope = None;
                let mut scope_loaded = false;
                let mut cache = None;
                #[cfg(debug_assertions)]
                let mut icons = apps_fixture
                    .as_deref()
                    .and_then(Resolver::dock_catalog_fixture)
                    .unwrap_or_else(Resolver::new);
                #[cfg(not(debug_assertions))]
                let mut icons = Resolver::new();
                while !quit.load(Ordering::Acquire) {
                    let job = {
                        let Ok(mut mail) = orders.lock() else { break };
                        mail.next()
                    };
                    match job {
                        Some(Job::Open(revision, target)) => {
                            let opened = |success, notice| Opened {
                                revision,
                                success,
                                notice,
                                launched: None,
                            };
                            let result = if current.load(Ordering::Acquire) != revision
                                || quit.load(Ordering::Acquire)
                            {
                                opened(false, "Открытие отменено.")
                            } else {
                                match target {
                                    Target::Application(entry) => {
                                        processes.launch(&entry, &socket, revision, || {
                                            current.load(Ordering::Acquire) != revision
                                                || quit.load(Ordering::Acquire)
                                        })
                                    }
                                    Target::File(hit) => {
                                        use spotlight_files::OpenStatus;
                                        match scope
                                            .as_ref()
                                            .map(|root| spotlight_files::open(root, &hit, &socket))
                                        {
                                            Some(OpenStatus::Opened) => opened(true, ""),
                                            Some(OpenStatus::NoHandler) => opened(
                                                false,
                                                "Не назначено приложение для открытия.",
                                            ),
                                            Some(OpenStatus::Refused) => {
                                                opened(false, "Объект изменился или недоступен.")
                                            }
                                            _ => opened(false, "Не удалось открыть объект."),
                                        }
                                    }
                                    Target::Native(_) => {
                                        opened(false, "Не удалось запустить приложение.")
                                    }
                                }
                            };
                            if let Ok(mut mail) = orders.lock() {
                                mail.opened = Some(result);
                                wake(&processes.bell);
                            }
                        }
                        Some(Job::DownloadsScan(revision)) => {
                            let result = crate::downloads_stack::scan();
                            if let Ok(mut mail) = orders.lock() {
                                mail.downloads_ready = Some((revision, result));
                                wake(&processes.bell);
                            }
                        }
                        Some(Job::DownloadsOpen(revision, root, entry)) => {
                            let status = if quit.load(Ordering::Acquire) { veyra_files::open_file::OpenStatus::Refused } else { crate::downloads_stack::open(&root, &entry, &socket) };
                            if let Ok(mut mail) = orders.lock() {
                                mail.downloads_opened = Some((revision, status));
                                wake(&processes.bell);
                            }
                        }
                        Some(Job::DockOpen(revision, entry)) => {
                            let result = if entry.trackable() && !quit.load(Ordering::Acquire) {
                                processes.launch(&entry, &socket, revision, || {
                                    quit.load(Ordering::Acquire)
                                })
                            } else {
                                Opened {
                                    revision,
                                    success: false,
                                    notice: "Приложение недоступно.",
                                    launched: None,
                                }
                            };
                            if let Ok(mut mail) = orders.lock() {
                                mail.dock_opened = Some(result);
                                wake(&processes.bell);
                            }
                        }
                        Some(job @ (Job::Lookup(..) | Job::Restore(..))) => {
                            let restore = matches!(&job, Job::Restore(..));
                            let (revision, ids) = match job {
                                Job::Lookup(revision, ids) | Job::Restore(revision, ids) => {
                                    (revision, ids)
                                }
                                _ => unreachable!(),
                            };
                            let catalog = catalog(&mut cache, apps_fixture.as_deref(), &quit,installer_session);
                            let entries = ids
                                .into_iter()
                                .filter_map(|id| catalog.pinned(&id))
                                // Pin records are only identities, never launch grants.
                                // Recheck cached candidates against trusted desktop metadata.
                                .filter(|entry| entry.revalidate().is_ok())
                                .map(|entry| {
                                    let icon = icons.catalog_icon(&entry);
                                    ResolvedApp { entry, icon }
                                })
                                .collect();
                            if let Ok(mut mail) = orders.lock() {
                                let result = Some(ResolvedApps { revision, entries });
                                if restore {
                                    mail.dock_restored = result;
                                } else {
                                    mail.dock_results = result;
                                }
                                wake(&processes.bell);
                            }
                        }
                        Some(Job::Search(revision, query)) => {
                            let cancelled = || {
                                current.load(Ordering::Acquire) != revision
                                    || quit.load(Ordering::Acquire)
                            };
                            // Coalesce typing. The catalog scan is separately bounded and
                            // retained even if this exact query is obsolete by completion.
                            thread::park_timeout(Duration::from_millis(36));
                            if cancelled() {
                                continue;
                            }
                            if !scope_loaded {
                                scope = spotlight_files::configured_root();
                                scope_loaded = true;
                            }
                            let catalog = catalog(&mut cache, apps_fixture.as_deref(), &quit,installer_session);
                            let matches =
                                search(&query, scope.as_ref(), catalog, &mut icons, cancelled);
                            if let Ok(mut mail) = orders.lock()
                                && !cancelled()
                            {
                                mail.results = Some(Batch {
                                    revision,
                                    matches,
                                    has_root: scope.is_some(),
                                });
                                wake(&processes.bell);
                            }
                        }
                        None => thread::park(),
                    }
                }
            })?;
        Ok(Self {
            mail,
            revision,
            stop,
            worker: worker.thread().clone(),
            reader,
        })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.reader.as_fd()
    }

    pub fn request(&self, revision: u64, query: Option<String>) {
        self.revision.store(revision, Ordering::Release);
        if let Ok(mut state) = self.mail.lock() {
            state.query = query.map(|query| (revision, query));
            state.results = None;
        }
        self.worker.unpark();
    }

    pub fn launch(&self, revision: u64, target: Target) -> bool {
        if let Ok(mut state) = self.mail.lock()
            && self.revision.load(Ordering::Acquire) == revision
            && state.launch.is_none()
            && state.opened.is_none()
        {
            state.launch = Some((revision, target));
            self.worker.unpark();
            true
        } else {
            false
        }
    }

    pub fn scan_downloads(&self, revision: u64) -> bool {
        if let Ok(mut state) = self.mail.lock() {
            state.downloads_scan = Some(revision);
            state.downloads_ready = None;
            self.worker.unpark();
            true
        } else { false }
    }
    pub fn open_download(&self, revision: u64, root: veyra_files::open_file::ScopedRoot, entry: crate::downloads_stack::Entry) -> bool {
        if let Ok(mut state) = self.mail.lock() && !state.downloads_opening {
            state.downloads_open = Some((revision, root, entry));
            state.downloads_opening = true;
            self.worker.unpark();
            true
        } else { false }
    }
    pub fn drain_downloads(&self) -> (Option<(u64, crate::downloads_stack::Snapshot)>, Option<(u64, veyra_files::open_file::OpenStatus)>) {
        if let Ok(mut state) = self.mail.lock() {
            let opened = state.downloads_opened.take();
            if opened.is_some() { state.downloads_opening = false; }
            (state.downloads_ready.take(), opened)
        } else { (None, None) }
    }
    pub fn lookup_apps(&self, revision: u64, mut ids: Vec<String>) -> bool {
        ids.truncate(MAX_LOOKUP);
        if let Ok(mut state) = self.mail.lock() {
            state.dock_lookup = Some((revision, ids));
            state.dock_results = None;
            self.worker.unpark();
            true
        } else {
            false
        }
    }

    /// Startup restoration cannot displace an explicit pin request (or its result).
    /// Resolution is metadata-only and retains the saved canonical-ID order.
    pub fn lookup_restore(&self, revision: u64, mut ids: Vec<String>) -> bool {
        ids.truncate(veyra_shell::MAX_EXTERNAL_DOCK_SLOTS);
        if let Ok(mut state) = self.mail.lock() {
            state.dock_restore = Some((revision, ids));
            state.dock_restored = None;
            self.worker.unpark();
            true
        } else {
            false
        }
    }

    pub fn drain_restore(&self) -> Option<ResolvedApps> {
        self.mail.lock().ok()?.dock_restored.take()
    }

    pub fn launch_pinned(&self, revision: u64, entry: AppEntry) -> bool {
        if !entry.trackable() {
            return false;
        }
        if let Ok(mut state) = self.mail.lock()
            && !state.dock_launching
        {
            state.dock_launching = true;
            state.dock_launch = Some((revision, entry));
            self.worker.unpark();
            true
        } else {
            false
        }
    }

    /// Call after drain() consumes the shared wake signal. No idle polling.
    pub fn drain_dock(&self) -> (Option<ResolvedApps>, Option<Opened>, Exits) {
        if let Ok(mut state) = self.mail.lock() {
            let opened = state.dock_opened.take();
            if opened.is_some() {
                state.dock_launching = false;
            }
            (
                state.dock_results.take(),
                opened,
                std::mem::take(&mut state.exits),
            )
        } else {
            (None, None, Vec::new())
        }
    }

    pub fn drain(&self) -> (bool, Option<Batch>, Option<Opened>) {
        let mut reader = &self.reader;
        let mut buffer = [0; 64];
        let alive = loop {
            match reader.read(&mut buffer) {
                Ok(0) => break false,
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break true,
                Err(_) => break false,
            }
        };
        if let Ok(mut state) = self.mail.lock() {
            (alive, state.results.take(), state.opened.take())
        } else {
            (false, None, None)
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.worker.unpark();
    }
}

#[cfg(test)]
mod dock_restore_tests {
    use super::*;

    #[test]
    fn restore_and_explicit_pin_lookups_have_separate_mailboxes() {
        let mut mail = Mail {
            dock_lookup: Some((2, vec!["explicit".into()])),
            dock_restore: Some((1, vec!["first".into(), "second".into()])),
            dock_results: Some(ResolvedApps {
                revision: 2,
                entries: Vec::new(),
            }),
            dock_restored: Some(ResolvedApps {
                revision: 1,
                entries: Vec::new(),
            }),
            ..Mail::default()
        };
        assert!(matches!(mail.next(), Some(Job::Lookup(2, ids)) if ids == ["explicit"]));
        assert!(matches!(mail.next(), Some(Job::Restore(1, ids)) if ids == ["first", "second"]));
        assert!(matches!(mail.dock_results.take(), Some(result) if result.revision == 2));
        assert!(matches!(mail.dock_restored.take(), Some(result) if result.revision == 1));
    }
}
