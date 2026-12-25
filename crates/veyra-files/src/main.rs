mod batch_ui;
mod context_menu;
mod directory_watch;
mod drag_drop;
mod wayland_drag;
mod file_operations;
mod folder_recovery_worker;
mod menu_channel;
mod model;
mod zip_archive;
use veyra_files::open_file;
mod preview;
mod progress_window;
mod selection;
mod storage;
mod storage_device;
mod storage_control;
#[path = "../../veyra-compositor/src/network_bus.rs"]
#[allow(dead_code)]
mod storage_bus;
mod theme_watch;
mod thumbnails;
mod video_preview;
mod video_audio;
mod view;
mod wayland_clipboard;
mod workflow_panel;
mod workflows;
mod organizer;
mod tag_collections_ui;
mod collection_actions;
mod sidebar_state;
mod search_motion;
mod open_with_ui;
mod cross_conflict_panel;

use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_compositor, delegate_keyboard, delegate_output, delegate_pointer, delegate_registry,
    delegate_seat, delegate_shm, delegate_xdg_shell, delegate_xdg_window,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers},
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
    },
    shell::{
        WaylandSurface,
        xdg::{
            XdgShell,
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use std::{
    ffi::{OsStr, OsString},
    io,
    os::fd::{AsFd, AsRawFd},
    path::{Path, PathBuf},
};
use veyra_ui::{
    ChromeHit, Fonts,
    files_menu_ipc::Action as FilesMenuAction,
    theme::{self, ThemeChoice},
};
use wayland_client::backend::WaylandError;
use wayland_client::{
    Connection, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
};

// V41 normal-size Files window at the preview desktop size (1000×670).
const BASE: (u32, u32) = (708, 413);

use context_menu::{ContextBackdrop, FileContext};
use file_operations::{
    CopyByteProgress, CopyGroup, CopyGroupChoice, Operation, Outcome, TrashEntry,
};
use selection::{ItemId, Selection};
use file_operations::volume_transfer as cross_copy;
use view::{Hit, Sidebar, ViewStyle};

#[derive(Clone, Copy)]
enum FileOpenFeedback {
    Opening,
    Done(open_file::OpenStatus),
}
impl FileOpenFeedback {
    fn status(self) -> (&'static str, &'static str, bool) {
        use open_file::OpenStatus as St;
        match self {
            Self::Opening => ("opening", "Открытие файла…", false),
            Self::Done(St::Opened) => ("opened", "Файл передан приложению", false),
            Self::Done(St::OpenedPreferenceFailed)=>("opened-preference-failed","Файл открыт, но выбор приложения не сохранён",true),
            Self::Done(St::NoHandler) => (
                "no-handler",
                "Нет приложения по умолчанию для этого файла",
                true,
            ),
            Self::Done(St::Refused) => ("refused", "Этот файл нельзя безопасно открыть", true),
            Self::Done(St::Failed) => ("failed", "Не удалось открыть файл", true),
            Self::Done(St::Busy) => ("busy", "Открытие файла уже выполняется", false),
        }
    }
}

#[derive(Clone)]
struct NameEdit {
    key: OsString,
    text: String,
    source: file_operations::Source,
    safe_extension: Option<String>,
    folder: bool,
    anchor: usize,
    cursor: usize,
    dragging: bool,
}
impl NameEdit {
    fn selection(&self) -> (usize, usize) {
        (self.anchor.min(self.cursor), self.anchor.max(self.cursor))
    }
    fn previous(&self) -> usize {
        self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(index, _)| index)
    }
    fn next(&self) -> usize {
        self.text[self.cursor..]
            .chars()
            .next()
            .map_or(self.cursor, |c| self.cursor + c.len_utf8())
    }
    fn move_cursor(&mut self, position: usize, extend: bool) {
        self.cursor = position;
        if !extend {
            self.anchor = position;
        }
    }
    fn replace(&mut self, with: &str) -> bool {
        let (start, end) = self.selection();
        if self.text.len() - (end - start) + with.len() > 255 {
            return false;
        }
        self.text.replace_range(start..end, with);
        self.move_cursor(start + with.len(), false);
        true
    }
}

fn batch_reason(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::AlreadyExists => "Файл с таким именем уже есть",
        Outcome::NameExhausted => "Не удалось подобрать свободное имя",
        Outcome::SourceChanged => "Исходный файл изменился или исчез",
        Outcome::DirectoryChanged => "Папка изменилась",
        Outcome::PermissionDenied => "Нет доступа",
        Outcome::Unsupported => "Файловая система не поддерживает копирование",
        Outcome::CrossDevice => "Недоступно между этими файловыми системами",
        Outcome::Refused => "Файл или папка не подходят для копирования",
        Outcome::Busy => "Операция занята",
        _ => "Не удалось скопировать",
    }
}

fn name_extension(name: &str) -> Option<&str> {
    Path::new(name).extension().and_then(OsStr::to_str)
}

enum MutationIntent {
    ExtractZip(Box<file_operations::Directory>),
    FileBatch {
        batch: Box<file_operations::FileBatch>,
        generation: u64,
    },
    Create {
        edit_after: bool,
    },
    Rename {
        previous: OsString,
    },
    Transfer(Box<TransferIntent>),
    Drop(Box<file_operations::DropRequest>),
    TrashFile(Box<TrashIntent>),
    TrashList(u64),
    Restore(Box<TrashEntry>),
    EmptyTrash,
    GroupStep,
}

struct ActiveCopyGroup {
    id: u64,
    destination: file_operations::Directory,
    destination_label: String,
    committed_bytes: u64,
    total_bytes: u64,
    byte_progress: Option<CopyByteProgress>,
    progress_hidden: bool,
    total: usize,
    completed: usize,
    copied: usize,
    failed: usize,
    skipped: usize,
    first_error: Option<(&'static str, String)>,
    added: Vec<file_operations::ChangedEntry>,
    next: Option<CopyGroup>,
    conflict: Option<(u64, String, view::EntryArtwork)>,
    choice: Option<CopyGroupChoice>,
    stop: bool,
    resolving: bool,
}

#[derive(Clone)]
struct BatchClipboard {
    directory: file_operations::Directory,
    sources: Vec<file_operations::Source>,
}

enum FilesClipboard {
    Single(ClipboardEntry),
    Batch(BatchClipboard),
}

struct TrashIntent {
    directory: file_operations::Directory,
    source: file_operations::Source,
}

struct TransferIntent {
    destination: file_operations::Directory,
    move_from: Option<ClipboardEntry>,
    folder: bool,
    folder_selection_epoch: Option<u64>,
}

#[derive(Clone)]
struct ClipboardEntry {
    directory: file_operations::Directory,
    source: file_operations::Source,
    generation: u64,
}

#[derive(Clone, Copy)]
struct MutationNotice {
    text: &'static str,
    warn: bool,
}

struct App {
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    shm: Shm,
    pool: SlotPool,
    window: Window,
    lifecycle: veyra_ui::native_lifecycle::Lifecycle,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    pointer_seat: Option<wl_seat::WlSeat>,
    dark: bool,
    theme: ThemeChoice,
    focused: bool,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    pressed_entry: Option<ItemId>,
    browser: model::Browser,
    refresh_requested: bool,
    storage_worker: Option<storage_control::Worker>,
    storage_pending: bool,
    cross_worker: Option<cross_copy::Worker>,
    cross_pending: bool,
    cross_conflict:Option<cross_conflict_panel::Panel>,
    cross_move_generation: Option<u64>,
    cross_clipboard: Option<cross_copy::Clipboard>,
    cross_status: Option<(String, bool)>,
    cross_progress: (u64, usize),
    workflows: workflows::Workflows,
    organizer: organizer::Organizer,
    tag_collections:tag_collections_ui::TagCollectionsUi,
    style: ViewStyle,
    scroll: f32,
    sidebar_scroll:f32,
    sidebar_state:sidebar_state::State,
    selection: Selection,
    last_click: Option<(ItemId, u32)>,
    blank_pressed: bool,
    drag_drop: drag_drop::DragDrop,
    wayland_drag: wayland_drag::Session,
    search: Option<String>,
    search_motion: search_motion::SearchMotion,
    toolbar_pointer: Option<(f64,f64)>,
    more_open: bool,
    toolbar_sort_open: bool,
    context: Option<FileContext>,
    context_target: Option<ItemId>,
    context_tags:Option<(file_operations::Directory,Vec<file_operations::Source>)>,
    context_batch: Option<file_operations::FileBatch>,
    context_backdrop: ContextBackdrop,
    preview: Option<usize>,
    quicklook: Option<preview::PreviewContent>,
    video_playback: video_preview::Playback,
    preview_generation: u64,
    preview_worker: Option<preview::Worker>,
    thumbnail_worker: Option<thumbnails::Worker>,
    details: bool,
    open_worker: Option<open_file::Worker>,
    open_with:open_with_ui::OpenWithUi,
    open_sequence: u64,
    open_pending: Option<u64>,
    open_feedback: Option<FileOpenFeedback>,
    inline_name: Option<NameEdit>,
    mutation_worker: Option<file_operations::Worker>,
    folder_recovery: Option<folder_recovery_worker::RecoveryWorker>,
    mutation_sequence: u64,
    mutation_pending: Option<(u64, MutationIntent)>,
    mutation_notice: Option<MutationNotice>,
    clipboard: Option<FilesClipboard>,
    system_clip: wayland_clipboard::Session,
    local_cut: bool,
    copy_group: Option<ActiveCopyGroup>,
    copy_summary: Option<(String, bool)>,
    copy_pressed: Option<(u64, view::CopyControl)>,
    progress_window: Option<progress_window::Surface>,
    clipboard_generation: u64,
    menu_context_epoch: u64,
    trash_epoch: u64,
    trash_list_requested: bool,
    trash_list_warning: bool,
    glass: view::GlassCache,
    fonts: Fonts,
    size: (u32, u32),
    scale: u32,
    configured: bool,
    maximized: bool,
    window_active: bool,
    ctrl: bool,
    alt: bool,
    logo: bool,
    shift: bool,
    dirty: bool,
    exit: bool,
    announced: bool,
    trace: bool,
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Veyra Files: {err}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn observed_entry_artwork(browser: &model::Browser, entry: &model::Entry) -> view::EntryArtwork {
    if browser.in_locations() { return view::EntryArtwork::volume(entry.folder); }
    // Trash's key names its private entry; its actual original filename
    // is retained by the verified trash record. Never classify escaped UI text.
    let name=entry.actual_name();
    let executable=entry.display_source().is_some_and(file_operations::Source::has_executable_mode);
    let absolute = if entry.folder
        && entry
            .source
            .as_ref()
            .is_some_and(file_operations::Source::can_copy_folder)
        && browser.operation_dir.is_some()
        && !browser.in_trash()
    {
        browser.root_path().map(|root| {
            let mut path = root.to_owned();
            path.extend(browser.path());
            path.push(&entry.key);
            path
        })
    } else {
        None
    };
    view::EntryArtwork::observed(
        &entry.name,
        name,
        entry.folder,
        executable,
        absolute.as_deref(),
    )
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut menu_channel = menu_channel::Channel::inherited().unwrap_or_else(|_| {
        eprintln!("Veyra Files: invalid Files menu channel");
        None
    });
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<App>(&conn)?;
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh)?;
    let shell = XdgShell::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;
    let fonts = Fonts::load()?;
    let create_window = || {
        let window = shell.create_window(
            compositor.create_surface(&qh),
            WindowDecorations::RequestClient,
            &qh,
        );
        window.set_title("Veyra Files");
        window.set_app_id("local.veyra.Files");
        window.set_min_size(Some((380, 230)));
        window
    };
    let window = create_window();
    let lifecycle = veyra_ui::native_lifecycle::Lifecycle::inherited()?;
    let pool = SlotPool::new((BASE.0 * BASE.1 * 4) as usize, &shm)?;
    // Register the watch before reading to avoid a lost atomic replacement.
    let mut watch = theme_watch::ThemeWatch::start().unwrap_or_else(|err| {
        eprintln!("Veyra Files: theme watch unavailable: {err}");
        None
    });
    let selected = load_theme(ThemeChoice::Auto);
    let dark = theme::is_dark(selected);
    let trace = std::env::var("VEYRA_FILES_TRACE").as_deref() == Ok("1");
    // The pack preloads bounded native artwork and the exact XDG role
    // cache once. No per-frame opens, remote requests or SVG evaluation.
    veyra_ui::colloid_icons::preload_file_art();
    let pack_active = veyra_ui::colloid_icons::enabled();
    if trace {
        println!("files colloid enabled={pack_active}");
    }
    let drag_key=wayland_drag::inherited_key(&conn);
    let nested_clipboard = wayland_clipboard::nested_parent(&conn, menu_channel.is_some()||drag_key.is_some());
    let browser = model::Browser::new();
    let initial_style = browser.folder_view().style;
    let mut organizer = organizer::Organizer::new(browser.root_path());
    let workflows=workflows::Workflows::new(browser.root_path());
    organizer.refresh_tags(&browser);
    let storage_worker = if browser.storage_enabled() { storage_control::Worker::start().ok() } else { None };
    let cross_worker = if browser.storage_enabled() { cross_copy::Worker::start().ok() } else { None };
    let mut app = App {
        registry: RegistryState::new(&globals),
        seats: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        shm,
        pool,
        window,
        lifecycle,
        keyboard: None,
        pointer: None,
        pointer_seat: None,
        dark,
        theme: selected,
        focused: false,
        hover: None,
        pressed: None,
        pressed_entry: None,
        browser,
        refresh_requested: false,
        storage_worker,
        storage_pending: false,
        cross_worker, cross_pending: false, cross_conflict:None, cross_move_generation: None, cross_clipboard: None,
        cross_status: None, cross_progress: (0,0),
        workflows,
        organizer,
        tag_collections:tag_collections_ui::TagCollectionsUi::new(),
        style: initial_style,
        scroll: 0.,
        sidebar_scroll:0.,
        sidebar_state:sidebar_state::State::default(),
        selection: Selection::default(),
        last_click: None,
        blank_pressed: false,
        drag_drop: drag_drop::DragDrop::default(),
        wayland_drag: wayland_drag::Session::new(drag_key,qh.clone()),
        search: None,
        search_motion: search_motion::SearchMotion::new(std::env::var("VEYRA_REDUCE_MOTION").as_deref() == Ok("1")),
        toolbar_pointer:None,
        more_open: false,
        toolbar_sort_open: false,
        context: None,
        context_target: None,
        context_tags:None,
        context_batch: None,
        context_backdrop: ContextBackdrop::default(),
        preview: None,
        quicklook: None,
        video_playback: video_preview::Playback::default(),
        preview_generation: 0,
        preview_worker: preview::Worker::start()
            .map_err(|err| eprintln!("Veyra Files: Quick Look worker unavailable: {err}"))
            .ok(),
        thumbnail_worker: thumbnails::Worker::start()
            .map_err(|_| eprintln!("Veyra Files: thumbnail worker unavailable"))
            .ok(),
        details: false,
        open_worker: open_file::Worker::start()
            .map_err(|err| eprintln!("Veyra Files: file opener unavailable: {err}"))
            .ok(),
        open_with:open_with_ui::OpenWithUi::new(),
        open_sequence: 0,
        open_pending: None,
        open_feedback: None,
        inline_name: None,
        mutation_worker: file_operations::Worker::start()
            .map_err(|err| eprintln!("Veyra Files: rename worker unavailable: {err}"))
            .ok(),
        folder_recovery: folder_recovery_worker::RecoveryWorker::start(trace)
            .map_err(|err| eprintln!("Veyra Files: folder recovery worker unavailable: {err}"))
            .ok(),
        mutation_sequence: 0,
        mutation_pending: None,
        mutation_notice: None,
        clipboard: None,
        local_cut: false,
        system_clip: wayland_clipboard::Session::new(
            nested_clipboard,
            if nested_clipboard {
                smithay_client_toolkit::data_device_manager::DataDeviceManagerState::bind(
                    &globals, &qh,
                )
                .ok()
            } else {
                None
            },
            qh.clone(),
        ),
        copy_group: None,
        copy_summary: None,
        copy_pressed: None,
        progress_window: None,
        clipboard_generation: 0,
        menu_context_epoch: 1,
        trash_epoch: 1,
        trash_list_requested: false,
        trash_list_warning: false,
        glass: view::GlassCache::default(),
        fonts,
        size: BASE,
        scale: 1,
        configured: false,
        maximized: false,
        window_active: false,
        ctrl: false,
        alt: false,
        logo: false,
        shift: false,
        dirty: false,
        exit: false,
        announced: false,
        trace,
    };
    if trace {
        println!("theme={}", selected.name());
        println!(
            "files system-clipboard scoped={}",
            app.system_clip.manager.is_some()
        );
    }
    app.window.commit();
    app.request_folder_recovery();
    let mut directory_watch = directory_watch::DirectoryWatch::default();
    let mut next_storage_check = std::time::Instant::now();
    while !app.exit {
        queue.dispatch_pending(&mut app)?;
        if app.lifecycle.take_close() {
            app.configured = false;
            app.window_active = false;
            app.maximized = false;
            app.hover = None;
            app.pressed = None;
            app.focused = false;
            app.ctrl = false;
            app.alt = false;
            app.logo = false;
            app.shift = false;
            app.close_panel();
            app.close_workflow();
            app.close_organizer();
            app.close_tag_collection();
            app.close_open_with();
            app.inline_name = None;
            app.pressed_entry = None;
            app.blank_pressed = false;
            app.hide_progress_window();
            if let Some(worker) = &mut app.thumbnail_worker {
                worker.set_visible(Vec::new());
            }
            app.window = create_window();
            app.configured = false;
            app.dirty = false;
            eprintln!("native lifecycle window closed app=files");
        }
        if let Some(command) = app.lifecycle.command()? {
            use veyra_ui::native_lifecycle::Command;
            match command {
                Command::Quit => {
                    if !app.session_quit_busy() {
                        app.exit = true;
                    } else {
                        eprintln!("native lifecycle quit refused app=files reason=busy");
                        if app.lifecycle.reopen() {
                            app.window.commit();
                        }
                    }
                }
                Command::PrepareSessionQuit(token) => {
                    use veyra_ui::native_lifecycle::QuitAnswer;
                    let answer = if app.session_quit_busy() {
                        QuitAnswer::Busy
                    } else {
                        QuitAnswer::Ready
                    };
                    app.lifecycle.answer_session_quit(token, answer);
                    if answer == QuitAnswer::Busy && app.lifecycle.reopen() {
                        app.window.commit();
                    }
                }
                Command::CommitSessionQuit(token) => {
                    if app.lifecycle.commit_session_quit(token) {
                        if app.session_quit_busy() {
                            app.lifecycle.answer_session_quit(
                                token,
                                veyra_ui::native_lifecycle::QuitAnswer::Busy,
                            );
                            if app.lifecycle.reopen() {
                                app.window.commit();
                            }
                        } else {
                            app.exit = true;
                        }
                    }
                }
                Command::CancelSessionQuit(token) => app.lifecycle.cancel_session_quit(token),
                // The typed Keyboard destination belongs only to Settings.
                Command::Keyboard => (),
                Command::Open | Command::Downloads | Command::Trash => {
                    if command == Command::Downloads {
                        app.action(Hit::Sidebar(Sidebar::Downloads), 0);
                    } else if command == Command::Trash {
                        app.action(Hit::Sidebar(Sidebar::Trash), 0);
                    }
                    if app.lifecycle.reopen() {
                        if command==Command::Open&&app.browser.in_collection(){app.browser.refresh();app.nav();}
                        app.window.commit();
                        eprintln!("native lifecycle window reopened app=files");
                    }
                }
            }
        }
        if !app.exit {
            app.drive_video_preview();
            app.finish_clipboard_read();
            app.drive_copy_group();
            app.flush_trash_listing();
            app.tag_collection_tick();app.smart_collection_tick();
            if app.sidebar_state.tick(std::time::Instant::now()){app.dirty=true;if app.trace{if app.sidebar_state.indicator_visible(){println!("files sidebar indicator alpha={}",app.sidebar_state.indicator_alpha());}else{println!("files sidebar indicator hidden");}}}
            if app.cross_pending {
                if let Some(progress) = app.cross_worker.as_ref().map(cross_copy::Worker::progress) {
                    if progress != app.cross_progress {
                        app.cross_progress = progress;
                        let label = if app.cross_move_generation.is_some() {"Перенос"} else {"Копирование"};
                        app.cross_status = Some((format!("{}: {} МиБ · {} готово · Esc отменяет", label, progress.0/1048576, progress.1), false));
                        app.dirty = true;
                    }
                }
            }
        }
        if !app.exit {
            directory_watch.sync(app.browser.watch_dir());
            if app.refresh_requested {
                app.refresh_requested = false;
                directory_watch.request(true);
            }
            if app.browser.in_storage() && app.directory_refresh_allowed()
                && std::time::Instant::now() >= next_storage_check {
                next_storage_check = std::time::Instant::now() + std::time::Duration::from_secs(2);
                if app.browser.storage_changed() { directory_watch.request(true); }
            }
            if directory_watch.take_due(app.directory_refresh_allowed()) {
                app.refresh_directory();
                directory_watch.rearm_after_refresh(app.browser.watch_dir());
            }
        }
        // Always dispatch Wayland focus/navigation before considering an IPC
        // click that arrived in the same poll cycle.
        if let Some(channel) = &mut menu_channel {
            let exchange = (|| -> io::Result<()> {
                channel.publish(app.files_menu_context())?;
                let action = channel.receive()?;
                if let Some(action) = action {
                    app.activate_files_menu_action(action);
                    channel.publish(app.files_menu_context())
                } else {
                    channel.flush()
                }
            })();
            if exchange.is_err() {
                menu_channel = None;
            }
        }
        if !app.exit && !app.lifecycle.is_closed() {
            app.sync_progress_window(&compositor, &shell, &qh);
        }
        if !app.exit {
            let now=std::time::Instant::now();
            // Keep one authoritative, frozen pose for both painting and hit
            // testing. Only configured, visible wide layouts need frames.
            if app.search_motion.update(now,app.search.is_some(),app.configured && !app.lifecycle.is_closed() && app.size.0>=708) {
                if let Some(pos)=app.toolbar_pointer
                    && app.context.is_none() && !app.more_open && app.preview.is_none()
                    && !app.mutation_blocks_input()
                {
                    app.set_hover(app.layout().hit(pos));
                }
                app.dirty=true;
                if app.trace {println!("files toolbar search motion progress={} width={}",app.search_motion.progress(),app.size.0);}
            }
        }
        if app.configured && app.dirty && !app.exit {
            app.draw()?;
        }
        if !app.exit
            && let Err(err) = app.draw_progress_window()
        {
            eprintln!("Veyra Files: copy progress window unavailable: {err}");
            app.hide_progress_window();
        }
        if app.exit {
            break;
        }
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let want_out = match queue.flush() {
            Ok(()) => 0,
            Err(WaylandError::Io(err)) if err.kind() == io::ErrorKind::WouldBlock => libc::POLLOUT,
            Err(err) => return Err(err.into()),
        };
        let workflow_fds = app.workflows.fds();
        let mut fds = [
            libc::pollfd {
                fd: guard.connection_fd().as_raw_fd(),
                events: libc::POLLIN | want_out,
                revents: 0,
            },
            libc::pollfd {
                fd: watch.as_ref().map_or(-1, |w| w.fd().as_fd().as_raw_fd()),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: app.preview_worker.as_ref().map_or(-1, preview::Worker::fd),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: app.open_worker.as_ref().map_or(-1, open_file::Worker::fd),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: app
                    .mutation_worker
                    .as_ref()
                    .map_or(-1, file_operations::Worker::fd),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: menu_channel.as_ref().map_or(-1, menu_channel::Channel::fd),
                events: menu_channel
                    .as_ref()
                    .map_or(libc::POLLIN, menu_channel::Channel::events),
                revents: 0,
            },
            libc::pollfd {
                fd: app
                    .thumbnail_worker
                    .as_ref()
                    .map_or(-1, thumbnails::Worker::fd),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: app.system_clip.fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: app.lifecycle.fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {fd:app.wayland_drag.fd(),events:libc::POLLIN,revents:0},
            libc::pollfd {fd:directory_watch.fd(),events:libc::POLLIN,revents:0},
            libc::pollfd {fd:app.storage_worker.as_ref().map_or(-1, storage_control::Worker::fd),events:libc::POLLIN,revents:0},
            libc::pollfd {fd:app.cross_worker.as_ref().map_or(-1, cross_copy::Worker::fd),events:libc::POLLIN,revents:0},
            libc::pollfd {fd:workflow_fds[0],events:libc::POLLIN,revents:0},
            libc::pollfd {fd:workflow_fds[1],events:libc::POLLIN,revents:0},
            libc::pollfd {fd:workflow_fds[2],events:libc::POLLIN,revents:0},
            libc::pollfd {fd:app.tag_collections.fd(),events:libc::POLLIN,revents:0},
            libc::pollfd {fd:app.workflows.smart_fd(),events:libc::POLLIN,revents:0},
        ];
        // The owned file descriptors remain valid during poll.
        let video_timeout = app.video_preview_timeout();
        let refresh_timeout = directory_watch.timeout(app.directory_refresh_allowed());
        // Cheap storage inventory check only while the location is visible.
        // No timer on the ordinary home/Trash view and no repaint if unchanged.
        let storage_timeout = if app.browser.in_storage() && app.directory_refresh_allowed() {
            next_storage_check.saturating_duration_since(std::time::Instant::now())
                .as_millis().max(1).min(2000) as i32
        } else { -1 };
        let timeout = [video_timeout, refresh_timeout, storage_timeout, app.tag_collection_timeout(), app.smart_collection_timeout(), app.sidebar_state.timeout(std::time::Instant::now()), app.search_motion.timeout(std::time::Instant::now()), if app.cross_pending {100} else {-1}].into_iter()
            .filter(|t| *t >= 0).min().unwrap_or(-1);
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err.into());
        }
        let broken = libc::POLLERR | libc::POLLHUP | libc::POLLNVAL;
        if fds[9].revents & (libc::POLLIN|broken) !=0 {app.consume_wayland_drag();}
        if fds[10].revents != 0 {
            directory_watch.ready(fds[10].revents & broken != 0);
        }
        if fds[11].revents & libc::POLLIN != 0 {
            if let Some(outcome) = app.storage_worker.as_mut().and_then(storage_control::Worker::take) {
                app.storage_pending = false;
                app.refresh_requested = true;
                let (status, text, warn) = outcome.status();
                app.set_mutation_notice(status, text, warn);
                if app.trace { println!("files storage result={status}"); }
            }
        }
        if fds[11].revents & broken != 0 {
            app.storage_worker = None;
            if app.storage_pending {
                app.storage_pending = false;
                app.refresh_requested = true;
                app.set_mutation_notice("storage-verify", "Действие не подтверждено. Обновите список", true);
            }
        }
        // The conflict and final-result channels share the wake fd. Also drain
        // on the existing bounded cross-progress timeout, covering a wake
        // published between draining the conflict queue and the result pipe.
        if app.cross_pending || fds[12].revents & libc::POLLIN != 0 {
            if let Some(c)=app.cross_worker.as_ref().and_then(cross_copy::Worker::take_conflict){app.present_cross_conflict(c);}
            if let Some(report) = app.cross_worker.as_mut().and_then(cross_copy::Worker::take) {
                app.finish_cross_copy(report);
            }
        }
        if fds[12].revents & broken != 0 {
            app.clear_cross_conflict();
            app.cross_worker = None;
            if app.cross_pending {
                app.cross_pending = false;
                app.refresh_requested = true;
                let label = if app.cross_move_generation.take().is_some() {
                    "Перенос требует проверки: проверьте обе папки и Veyra Move Recovery"
                } else {"Результат требует проверки; оригиналы не удалены"};
                app.cross_status = Some((label.into(), true));
                app.dirty = true;
            }
        }
        if fds[16].revents & libc::POLLIN!=0{app.tag_collection_ready();}
        if fds[16].revents & broken!=0{app.tag_collection_failed();}
        if fds[17].revents!=0{app.smart_collection_ready(fds[17].revents&broken!=0);}
        for index in 0..3 {
            let events = fds[13+index].revents;
            if events != 0 { app.workflow_ready(index, events & broken != 0); }
        }
        if fds[0].revents & (libc::POLLIN | broken) != 0 {
            match guard.read() {
                Ok(_) => (),
                Err(WaylandError::Io(err))
                    if err.kind() == io::ErrorKind::WouldBlock && fds[0].revents & broken == 0 => {}
                Err(err) => return Err(err.into()),
            }
        } else {
            drop(guard);
        }
        if fds[1].revents != 0 {
            let result = if fds[1].revents & broken != 0 {
                Err(io::Error::other("session theme watch interrupted"))
            } else {
                watch.as_mut().expect("active watch fd").changed()
            };
            match result {
                Ok(true) => app.apply_theme(load_theme(app.theme)),
                Ok(false) => (),
                Err(err) => {
                    eprintln!("Veyra Files: theme watch stopped: {err}");
                    watch = None;
                }
            }
        }
        if fds[2].revents & libc::POLLIN != 0 {
            if let Some((token, content)) =
                app.preview_worker.as_mut().and_then(preview::Worker::take)
            {
                if app.preview.is_some() && !app.details && token == app.preview_generation {
                    app.receive_preview_content(content);
                }
            }
        }
        if fds[2].revents & broken != 0 {
            app.preview_worker = None;
            app.stop_video_preview();
            if matches!(app.quicklook, Some(preview::PreviewContent::Loading)) {
                app.set_preview_content(preview::PreviewContent::Unavailable);
            }
        }
        if fds[3].revents & libc::POLLIN != 0 {
            while let Some(reply)=app.open_worker.as_mut().and_then(open_file::Worker::take_reply){
                match reply {
                    open_file::Reply::Opened(sequence,status)=>if app.open_pending==Some(sequence){app.open_pending=None;app.set_open_feedback(FileOpenFeedback::Done(status));},
                    open_file::Reply::Choices(sequence,result)=>app.open_with_reply(sequence,result),
                }
            }
        }
        if fds[3].revents & broken != 0 {
            app.open_worker = None;
            if app.open_pending.take().is_some() {
                app.set_open_feedback(FileOpenFeedback::Done(open_file::OpenStatus::Failed));
            }
        }
        if fds[4].revents & libc::POLLIN != 0 {
            while let Some((token, reply)) = app
                .mutation_worker
                .as_mut()
                .and_then(file_operations::Worker::take_reply)
            {
                if app
                    .mutation_pending
                    .as_ref()
                    .is_some_and(|(pending, _)| *pending == token)
                {
                    if let Some((_, intent)) = app.mutation_pending.take() {
                        app.finish_mutation(token, intent, reply);
                    }
                }
            }
            if let Some(progress) = app
                .mutation_worker
                .as_ref()
                .and_then(file_operations::Worker::copy_progress)
            {
                app.update_copy_bytes(progress);
            }
        }
        if fds[4].revents & broken != 0 {
            app.mutation_worker = None;
            app.finish_cross_mutation();
            if app.copy_group.is_some() {
                app.finish_copy_group(false, Some(Outcome::Failed));
            } else if app.mutation_pending.is_some() {
                app.mutation_error(Outcome::Failed);
            }
            app.mutation_pending = None;
            app.trash_list_requested = false;
        }
        if fds[5].revents & broken != 0 {
            menu_channel = None;
        }
        if fds[6].revents & libc::POLLIN != 0
            && let Some(worker) = app.thumbnail_worker.as_mut()
            && worker.take()
        {
            if app.trace {
                println!(
                    "files thumbnails requested={} ready={}",
                    worker.requested_count(),
                    worker.ready_count()
                );
            }
            app.dirty = true;
        }
        if fds[6].revents & broken != 0 {
            app.thumbnail_worker = None;
            app.dirty = true;
        }
    }
    Ok(())
}

fn load_theme(fallback: ThemeChoice) -> ThemeChoice {
    match theme::load() {
        Ok(choice) => choice.unwrap_or(fallback),
        Err(err) => {
            eprintln!("Veyra Files: could not read session theme: {err}");
            fallback
        }
    }
}

impl App {
    fn directory_refresh_allowed(&self) -> bool {
        self.configured && !self.lifecycle.is_closed()
            && !self.browser.in_trash() && !self.storage_pending && !self.cross_pending && !self.workflows.executing
            // Recovery only touches private hidden journal entries and has no
            // completion fd. Do not make directory refresh wait on it.
            && self.mutation_pending.is_none()
            && self.copy_group.is_none()
            && self.open_pending.is_none()
            && !self.system_clip.pending_read()
            && !self.wayland_drag.busy()
            && !self.drag_armed()
            && self.inline_name.is_none()
            && self.context.is_none()
            && self.pressed.is_none()
            && self.pressed_entry.is_none()
            && !self.blank_pressed
    }

    fn refresh_directory(&mut self) {
        if self.browser.in_trash()||self.browser.in_collection() { return; }
        let previous = std::mem::take(&mut self.browser.entries);
        let previous_dir = self.browser.watch_dir().cloned();
        let previous_error = self.browser.error.clone();
        let previous_incomplete = self.browser.listing_incomplete;
        self.browser.refresh();
        self.organizer.refresh();
        self.organizer.refresh_tags(&self.browser);
        let directory_changed = previous_dir.as_ref() != self.browser.watch_dir();
        if !directory_changed && previous == self.browser.entries
            && previous_error == self.browser.error
            && previous_incomplete == self.browser.listing_incomplete {
            return;
        }
        // A replacement at an identical filename is not the selected object.
        // Preserve selection and the current preview only for exact observed
        // snapshots; never implicitly retarget a pending operation.
        let stable: std::collections::HashMap<_, _> = previous.iter()
            .filter(|entry| entry.source.is_some())
            .map(|entry| (entry.key.as_os_str(), entry)).collect();
        let unchanged = |entry: &model::Entry| {
            !directory_changed && stable.get(entry.key.as_os_str())
                .is_some_and(|old| **old == *entry)
        };
        let visible = self.visible().into_iter()
            .map(|i| &self.browser.entries[i])
            .filter(|entry| unchanged(entry))
            .map(|entry| ItemId(entry.key.clone())).collect::<Vec<_>>();
        let preview = self.preview.and_then(|i| previous.get(i)).and_then(|old| {
            self.browser.entries.iter().position(|entry| entry.key == old.key && unchanged(entry))
        });
        if self.preview.is_some() && preview.is_none() {
            self.close_panel();
        } else {
            self.preview = preview;
        }
        self.selection.reconcile(&visible);
        self.last_click = None;
        self.hover = None;
        self.selection_changed();
        self.set_scroll(self.scroll);
        if self.trace {
            println!("files refresh entries={} incomplete={} unavailable={} selection={}",
                self.browser.entries.len(), self.browser.listing_incomplete,
                self.browser.error.is_some(), self.selection.len());
        }
    }

    fn session_quit_busy(&self) -> bool {
        self.storage_pending || self.cross_pending || self.workflows.executing || self.mutation_pending.is_some()
            || self.copy_group.is_some()
            || self.open_pending.is_some()
            || self.system_clip.pending_read()
            || self.wayland_drag.busy()
            || self
                .folder_recovery
                .as_ref()
                .is_some_and(folder_recovery_worker::RecoveryWorker::busy)
    }

    fn close_window(&mut self) {
        if self.workflows.executing || self.cross_pending || self.wayland_drag.busy() || (self.lifecycle.fd()<0 && self.session_quit_busy()){
            self.set_mutation_notice("busy","Дождитесь завершения операции",true);return;
        }
        if !self.lifecycle.request_close() {
            self.exit = true;
        }
    }

    fn apply_theme(&mut self, selected: ThemeChoice) {
        if selected == self.theme {
            return;
        }
        self.theme = selected;
        let dark = theme::is_dark(selected);
        if dark != self.dark {
            self.dark = dark;
            self.dirty = true;
            if let Some(progress) = &mut self.progress_window {
                progress.dirty = true;
            }
        }
        if self.trace {
            println!("theme={}", selected.name());
        }
    }
    fn query_term(&self) -> String {
        self.search.as_deref().unwrap_or("").trim().to_lowercase()
    }

    fn visible_entry(&self, entry: &model::Entry, term: &str) -> bool {
        term.is_empty()
            || entry.name.to_lowercase().contains(term)
            || self
                .inline_name
                .as_ref()
                .is_some_and(|edit| edit.key == entry.key)
    }

    fn visible(&self) -> Vec<usize> {
        let term = self.query_term();
        self.browser
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| self.visible_entry(e, &term).then_some(i))
            .collect()
    }
    fn storage_actions(&self) -> Vec<storage::Action> {
        if self.storage_worker.is_none() { return Vec::new(); }
        self.selected_model().and_then(|i| self.browser.storage_volume(i))
            .map_or_else(Vec::new, |v| v.actions())
    }
    fn begin_storage_action(&mut self, action: storage::Action) {
        if !self.focused || !self.configured || self.session_quit_busy()
            || self.preview.is_some() || self.inline_name.is_some() || self.context.is_some() {
            return;
        }
        let Some(volume) = self.selected_model().and_then(|i| self.browser.storage_volume(i)).cloned() else { return };
        if !volume.actions().contains(&action) { return; }
        if self.storage_worker.as_ref().is_some_and(|w| w.request(action, volume)) {
            self.storage_pending = true;
            self.set_mutation_notice("storage-pending", "Операция с накопителем…", false);
            if self.trace { println!("files storage action={action:?}"); }
        }
    }

    fn layout(&self) -> view::Layout {
        let visible=self.visible();
        view::Layout::new(
            self.size.0,
            self.size.1,
            self.style,
            visible.len(),
            self.scroll,
        )
        .with_search_motion(self.search_motion.fraction())
        .with_toolbar_features(self.more_open && self.toolbar_sort_open,self.tag_selection().is_some())
        .with_tabs(self.browser.tabs().into_iter().map(|tab| (tab.id,tab.title,tab.active)).collect())
        .with_organizer(self.organizer.favorites_enabled(),
            self.organizer.sidebar(if self.browser.in_storage()||self.browser.in_trash(){&[]}else{self.browser.path()}),
            self.visible().into_iter().enumerate().filter_map(|(visible,i)|{
                let mut colors=self.organizer.dots(&self.browser.entries[i].key);
                if let Some(model::CollectionLocation{id:model::CollectionId::Tag(color),..})=self.browser.collection(){
                    if let Some(c)=file_operations::tags::TagColor::ALL.get(*color as usize){
                        let [r,g,b]=c.rgb();colors.push((u32::from(r)<<16)|(u32::from(g)<<8)|u32::from(b));
                    }
                }
                (!colors.is_empty()).then_some((visible,colors))
            }).collect())

        .with_storage(self.browser.storage_enabled(), self.browser.in_storage() && self.browser.error.is_some())
        .with_sidebar_sections(self.organizer.tags.enabled()&&self.tag_collections.available(),self.browser.root_path().is_some(),self.smart_names(),self.sidebar_scroll)
        .with_sidebar_state(self.sidebar_state.collapsed_mask(),self.sidebar_state.indicator_alpha())
        .with_virtual_sidebar_selection(self.browser.collection().and_then(|l|match l.id{
            model::CollectionId::Tag(i)=>Some(Hit::TagCollection(i)),
            model::CollectionId::Smart(_)=>self.smart_collection_sidebar_index().map(Hit::SmartFolder)
        }))
        .with_collection_status(self.browser.in_collection().then(||if let Some(error)=&self.browser.error{error.clone()}else if self.browser.collection_loading(){"Поиск объектов…".into()}else if self.browser.listing_incomplete{"Нет найденных объектов · результаты неполные".into()}else{"Нет объектов в коллекции".into()}))
        .with_storage_actions(self.storage_actions(), self.storage_pending || self.cross_pending)
        .with_cross_controls(
            self.browser.storage_transfer_hint() && self.cross_worker.is_some() && (1..=64).contains(&self.selection.len()),
            self.browser.storage_transfer_hint() && self.browser.storage_writable()
                && self.cross_clipboard.is_some() && self.system_clip.local_permitted(),
        )
        .with_sort(self.browser.sort_spec())
        .with_preview_position(self.quick_look_position())
        .with_video_playing(self.video_playback.playing)
        .with_video_audio(self.video_playback.muted, self.video_playback.audio_failed, self.video_playback.scrub.map(|(fraction,_)|fraction))
        .with_ancestors(if self.style == ViewStyle::Column {
            self.browser
                .ancestor_columns(2, ((self.size.1.saturating_sub(121)) / 25).max(1) as usize)
        } else {
            Vec::new()
        })
        .with_current(
            if matches!(self.style, ViewStyle::Column | ViewStyle::Gallery) {
                self.selection
                    .lead()
                    .and_then(|lead| {
                        self.visible().iter().position(|&i| {
                            self.browser.entries[i].key == lead.0
                                && self.selection.contains(&lead.0)
                        })
                    })
                    .or_else(|| {
                        self.visible()
                            .iter()
                            .position(|&i| self.selection.contains(&self.browser.entries[i].key))
                    })
            } else {
                None
            },
        )
        .with_groups(self.browser.group_key(),self.browser.group_sections(&visible))
    }
    fn visible_ids(&self) -> Vec<ItemId> {
        self.visible()
            .into_iter()
            .map(|model| ItemId(self.browser.entries[model].key.clone()))
            .collect()
    }

    fn selected_model(&self) -> Option<usize> {
        let item = self.selection.single_target()?;
        let term = self.query_term();
        self.browser
            .entries
            .iter()
            .position(|entry| entry.key == item.0 && self.visible_entry(entry, &term))
    }

    fn selected_visible(&self) -> Option<usize> {
        let model = self.selected_model()?;
        self.visible().iter().position(|&index| index == model)
    }

    fn selection_is_multiple(&self) -> bool {
        self.selection.len() > 1
    }

    fn clear_selection(&mut self) {
        self.selection.clear();
        self.selection_changed();
    }

    fn reconcile_selection(&mut self) {
        if self.preview.is_some() {
            self.close_panel();
        }
        self.selection.reconcile(&self.visible_ids());
        self.selection_changed();
    }

    fn selection_changed(&mut self) {
        self.invalidate_menu_context();
        self.dirty = true;
        if self.trace {
            println!("files selection count={}", self.selection.len());
        }
    }

    fn invalidate_menu_context(&mut self) {
        self.menu_context_epoch = self.menu_context_epoch.saturating_add(1);
    }
    fn reset(&mut self) {
        self.cancel_drop();
        self.cancel_protocol_drag();
        self.invalidate_menu_context();
        self.close_panel();
        self.open_pending = None;
        self.open_feedback = None;
        self.inline_name = None;
        self.mutation_notice = None;
        self.scroll = 0.;
        self.last_click = None;
        self.pressed = None;
        self.pressed_entry = None;
        self.blank_pressed = false;
        self.reconcile_selection();
    }
    fn request_folder_recovery(&self) {
        let Some((worker, directory)) = self
            .folder_recovery
            .as_ref()
            .zip(self.browser.operation_dir.as_ref())
        else {
            return;
        };
        worker.request(directory);
    }

    fn save_active_tab_ui(&mut self) {
        let selected: Vec<_> = self.visible_ids().into_iter()
            .filter(|id| self.selection.contains(&id.0)).map(|id|id.0).collect();
        self.browser.save_tab_ui(self.scroll, &selected);
    }
    fn tab_available(&self) -> bool {
        self.focused && self.configured && !self.session_quit_busy()
            && self.inline_name.is_none() && self.context.is_none() && self.workflows.active.is_none() && self.organizer.active.is_none()&&self.open_with.active.is_none()
            && !self.drag_armed() && !self.wayland_drag.busy()
    }
    fn restore_active_tab_ui(&mut self) {
        self.nav();
        self.style = self.browser.folder_view().style;
        let (scroll, selected) = self.browser.restored_tab_ui();
        let visible = self.visible_ids();
        let selected: Vec<_> = selected.into_iter().map(ItemId)
            .filter(|id| visible.contains(id)).collect();
        self.selection.select_all(&selected);
        self.selection_changed();
        self.set_scroll(scroll);
        self.dirty = true;
        if self.trace {
            println!("files tab active={} total={}", self.browser.active_tab_id(), self.browser.tabs().len());
        }
    }
    fn new_tab(&mut self) {
        if !self.tab_available() { return; }
        self.save_active_tab_ui();
        if self.browser.add_tab().is_some() { self.restore_active_tab_ui(); }
        else { self.set_mutation_notice("tab-limit", "Открыто максимальное число вкладок", false); }
    }
    fn switch_tab(&mut self, id: u64) {
        if !self.tab_available() || id == self.browser.active_tab_id() { return; }
        self.save_active_tab_ui();
        if self.browser.switch_tab(id) { self.restore_active_tab_ui(); }
    }
    fn close_tab(&mut self, id: u64) {
        if !self.tab_available() { return; }
        let active = self.browser.active_tab_id();
        self.save_active_tab_ui();
        if self.browser.close_tab(id) {
            if self.browser.active_tab_id() != active { self.restore_active_tab_ui(); }
            else {
                self.dirty = true;
                if self.trace { println!("files tab active={} total={}", active,self.browser.tabs().len()); }
            }
        }
    }
    fn cycle_tab(&mut self, backward: bool) {
        let tabs=self.browser.tabs();
        let Some(i)=tabs.iter().position(|t|t.active) else{return;};
        if tabs.len()>1 {
            let next=if backward {(i+tabs.len()-1)%tabs.len()}else{(i+1)%tabs.len()};
            self.switch_tab(tabs[next].id);
        }
    }

    fn nav(&mut self) {
        self.close_workflow();
        self.close_organizer();
        self.close_tag_collection();
        self.close_open_with();
        self.organizer.refresh();
        self.organizer.refresh_tags(&self.browser);
        if !self.cross_pending { self.cross_status = None; }
        self.search = None;
        if let Some(saved) = self.browser.saved_folder_view() { self.style = saved.style; }
        self.selection.clear();
        self.reset();
        self.trash_epoch = self.trash_epoch.wrapping_add(1);
        self.trash_list_requested = self.browser.in_trash();
        self.trash_list_warning = false;
        self.request_folder_recovery();
        self.resume_tag_collection();
        self.sync_smart_collection();
        if self.trace {
            if self.browser.in_trash() {
                println!("files trash open=true");
            }
            if self.browser.in_storage() {
                println!("files storage view={} readonly={} entries={}",
                    if self.browser.in_locations() { "locations" } else { "volume" },
                    !self.browser.storage_writable(), self.browser.entries.len());
            }
            println!(
                "nav depth={} entries={} unavailable={}",
                self.browser.path().len(),
                self.browser.entries.len(),
                self.browser.error.is_some()
            );
        }
    }
    fn flush_trash_listing(&mut self) {
        if !self.trash_list_requested
            || self.mutation_pending.is_some()
            || self.copy_group.is_some()
            || !self.browser.in_trash()
        {
            return;
        }
        self.trash_list_requested = false;
        if self.mutation_worker.is_none() {
            self.set_mutation_notice("trash-unavailable", "Корзина недоступна", true);
            return;
        }
        let Some(root) = self.browser.root_path().map(Path::to_path_buf) else {
            self.set_mutation_notice("trash-unavailable", "Корзина недоступна", true);
            return;
        };
        self.queue_mutation(
            Operation::ListTrash { root },
            MutationIntent::TrashList(self.trash_epoch),
        );
    }

    fn trash_candidate(&self, model: usize) -> Option<TrashIntent> {
        if self.browser.in_trash() {
            return None;
        }
        let directory = self.browser.operation_dir.clone()?;
        let source = self.browser.entries.get(model)?.source.clone()?;
        (source.can_copy_file() || source.can_copy_folder())
            .then_some(TrashIntent { directory, source })
    }

    fn trash_file(&mut self, model: usize) {
        if self.selected_model() != Some(model) || self.mutation_pending.is_some() {
            return;
        }
        let Some(intent) = self.trash_candidate(model) else {
            return;
        };
        self.queue_mutation(
            Operation::TrashFile {
                from: intent.directory.clone(),
                source: intent.source.clone(),
            },
            MutationIntent::TrashFile(Box::new(intent)),
        );
    }

    /// Invoke only from the explicit confirmation button with the original
    /// snapshot captured before showing the confirmation.
    fn submit_empty_trash(&mut self, root: PathBuf, confirmed: Vec<TrashEntry>) {
        if confirmed.is_empty() || !self.browser.in_trash()
            || self.browser.root_path() != Some(root.as_path())
            || self.mutation_pending.is_some() || self.copy_group.is_some()
        {
            return;
        }
        self.queue_mutation(
            Operation::EmptyTrash { root, confirmed },
            MutationIntent::EmptyTrash,
        );
    }

    fn restore_trash(&mut self, model: usize) {
        if !self.browser.in_trash()
            || self.selected_model() != Some(model)
            || self.mutation_pending.is_some()
        {
            return;
        }
        let Some(root) = self.browser.root_path().map(Path::to_path_buf) else {
            return;
        };
        let Some(entry) = self
            .browser
            .entries
            .get(model)
            .and_then(|entry| entry.trash.clone())
        else {
            return;
        };
        self.queue_mutation(
            Operation::RestoreTrash {
                root,
                entry: entry.clone(),
            },
            MutationIntent::Restore(Box::new(entry)),
        );
    }

    fn open_folder(&mut self, index: usize) {
        if self.browser.in_collection(){self.open_collection_entry(index,false);return;}
        if self
            .browser
            .entries
            .get(index)
            .is_some_and(|entry| entry.folder)
        {
            self.browser.open(index);
            self.nav();
        }
    }
    fn set_open_feedback(&mut self, feedback: FileOpenFeedback) {
        self.open_feedback = Some(feedback);
        self.dirty = true;
        if self.trace {
            println!("files open status={}", feedback.status().0);
        }
    }
    fn open_regular_file(&mut self, index: usize) {
        if self.browser.in_storage() {
            // Browsing external storage is read-only at this stage; do not
            // launch an editor that could write through a different policy.
            self.open_entry_panel(index, self.browser.in_locations());
            return;
        }
        use open_file::OpenStatus as St;
        let Some((root, parts)) = self.browser.regular_file_target(index) else {
            self.set_open_feedback(FileOpenFeedback::Done(St::Refused));
            return;
        };
        if self.open_pending.is_some() {
            self.set_open_feedback(FileOpenFeedback::Done(St::Busy));
            return;
        }
        self.open_sequence = self.open_sequence.wrapping_add(1);
        let token = self.open_sequence;
        let Some(source)=self.browser.entries.get(index).and_then(|e|e.source.as_ref())else{self.set_open_feedback(FileOpenFeedback::Done(St::Refused));return;};
        let result = self
            .open_worker
            .as_mut()
            .ok_or(St::Failed)
            .and_then(|worker| worker.request_observed(token, root, parts,source.open_identity()));
        match result {
            Ok(()) => {
                self.open_pending = Some(token);
                self.set_open_feedback(FileOpenFeedback::Opening);
            }
            Err(status) => self.set_open_feedback(FileOpenFeedback::Done(status)),
        }
    }
    fn open_double_clicked_entry(&mut self, visible_index: usize) {
        if self.browser.in_trash() {
            return;
        }
        let Some(index) = self.visible().get(visible_index).copied() else {
            return;
        };
        if self.selected_model() != Some(index) {
            return;
        }
        if self.browser.in_collection(){self.open_collection_entry(index,false);return;}
        if self
            .browser
            .entries
            .get(index)
            .is_some_and(|entry| entry.folder)
        {
            self.open_folder(index);
        } else {
            self.open_regular_file(index);
            if self.trace {
                println!("files double-click action=file-open");
            }
        }
    }

    fn set_mutation_notice(&mut self, status: &str, text: &'static str, warn: bool) {
        if !self.cross_pending { self.cross_status = None; }
        self.mutation_notice = Some(MutationNotice { text, warn });
        self.open_feedback = None;
        self.dirty = true;
        if self.trace {
            println!("files mutation status={status}");
        }
    }

    fn mutation_error(&mut self, outcome: Outcome) {
        let (status, text) = match outcome {
            Outcome::InvalidName => ("invalid-name", "Недопустимое имя"),
            Outcome::AlreadyExists => ("already-exists", "Объект с таким именем уже есть"),
            Outcome::SourceChanged | Outcome::DirectoryChanged => (
                "changed",
                "Объект или папка изменились; откройте папку заново",
            ),
            Outcome::PermissionDenied => ("permission-denied", "Нет прав для изменения"),
            Outcome::Unsupported => (
                "unsupported",
                "Операция не поддерживается файловой системой",
            ),
            Outcome::Refused => ("refused", "Этот объект нельзя безопасно изменить"),
            Outcome::Busy => ("busy", "Изменение уже выполняется"),
            _ => ("failed", "Не удалось изменить имя или создать папку"),
        };
        self.set_mutation_notice(status, text, true);
    }

    fn queue_mutation(&mut self, operation: Operation, intent: MutationIntent) {
        if self.mutation_pending.is_some() || self.copy_group.is_some() {
            return;
        }
        if let Err(error) = self.request_mutation_step(operation, intent) {
            self.mutation_error(error);
        } else {
            self.set_mutation_notice("pending", "Выполняется…", false);
        }
    }

    fn request_mutation_step(
        &mut self,
        operation: Operation,
        intent: MutationIntent,
    ) -> Result<(), Outcome> {
        self.mutation_sequence = self.mutation_sequence.wrapping_add(1);
        let token = self.mutation_sequence;
        self.mutation_worker
            .as_mut()
            .ok_or(Outcome::Failed)?
            .request(token, operation)?;
        self.mutation_pending = Some((token, intent));
        Ok(())
    }

    fn files_menu_context(&self) -> menu_channel::Context {
        // Build availability from the currently visible selected identity, not
        // a menu row number or a filename supplied across the IPC boundary.
        let selected = self
            .selected_model()
            .and_then(|i| self.browser.entries.get(i));
        let view_blocked = self.context.is_some() || self.more_open || self.preview.is_some() || self.workflows.active.is_some() || self.organizer.active.is_some() ||self.open_with.active.is_some();
        let usable_directory = self.browser.error.is_none() && self.browser.operation_dir.is_some();
        let active_surface = self.focused && self.configured && !self.exit;
        let blockers = u8::from(!active_surface)
            | (u8::from(view_blocked) << 1)
            | (u8::from(self.inline_name.is_some()) << 2)
            | (u8::from(
                self.mutation_pending.is_some()
                    || self.open_pending.is_some()
                    || self.copy_group.is_some()
                    || self.wayland_drag.busy(),
            ) << 3)
            | (u8::from(!usable_directory || self.mutation_worker.is_none()) << 4);
        menu_channel::Context {
            directory_epoch: self.menu_context_epoch,
            selection_key: selected.map(|e| e.key.clone()),
            query: self.search.clone(),
            mode_list: self.style == ViewStyle::List,
            blockers,
            create: blockers == 0,
            progress_batch: self
                .copy_group
                .as_ref()
                .filter(|group| {
                    active_surface
                        && !view_blocked
                        && self.inline_name.is_none()
                        && group.progress_hidden
                        && group.conflict.is_none()
                        && !group.stop
                })
                .map(|group| group.id),
            rename: blockers == 0
                && selected.is_some_and(|e| {
                    e.source.is_some() && e.key.to_str().is_some_and(|n| n.len() <= 255)
                }),
        }
    }

    fn activate_files_menu_action(&mut self, action: FilesMenuAction) {
        // Defense in depth: IPC generation is not an authorization by itself.
        // The active surface, directory and real model selection must still agree.
        let context = self.files_menu_context();
        let label = match action {
            FilesMenuAction::NewFolder if context.create => {
                self.create_default_folder();
                "new-folder"
            }
            FilesMenuAction::Rename if context.rename => {
                self.begin_selected_rename();
                "rename"
            }
            FilesMenuAction::ShowCopyProgress if context.progress_batch.is_some() => {
                if let Some(group) = self.copy_group.as_mut() {
                    group.progress_hidden = false;
                    if self.trace {
                        let bytes = group
                            .byte_progress
                            .as_ref()
                            .map_or(group.committed_bytes, |sample| sample.group_bytes);
                        println!(
                            "files copy progress restored group={} bytes={bytes}",
                            group.id
                        );
                    }
                }
                "show-copy-progress"
            }
            _ => return,
        };
        if self.trace {
            println!("files topbar action={label}");
        }
    }

    fn copy_candidate(&self, index: usize) -> Option<ClipboardEntry> {
        let source = self.browser.entries.get(index)?.source.as_ref()?;
        (source.can_copy_file() || source.can_copy_folder()).then_some(())?;
        Some(ClipboardEntry {
            directory: self.browser.operation_dir.clone()?,
            source: source.clone(),
            generation: self.clipboard_generation,
        })
    }

    fn batch_copy_candidate(&self) -> Option<BatchClipboard> {
        if self.browser.in_trash() || !(2..=64).contains(&self.selection.len()) {
            return None;
        }
        let directory = self.browser.operation_dir.clone()?;
        let mut sources = Vec::with_capacity(self.selection.len());
        let mut bytes = 0_u64;
        for index in self.visible() {
            let entry = &self.browser.entries[index];
            if !self.selection.contains(&entry.key) {
                continue;
            }
            let source = entry.source.as_ref()?.clone();
            if entry.folder || !source.can_copy_file() {
                return None;
            }
            bytes = bytes.checked_add(source.size())?;
            if bytes > 256 * 1024 * 1024 {
                return None;
            }
            sources.push(source);
        }
        (sources.len() == self.selection.len()).then_some(BatchClipboard { directory, sources })
    }

    fn remember_cross_clipboard(&mut self, clip: &FilesClipboard, cut: bool) {
        self.cross_clipboard = None;
        if self.cross_worker.is_none() { return; }
        let Some(endpoint) = self.browser.transfer_endpoint() else {return;};
        let (dir,sources) = match clip {
            FilesClipboard::Single(entry) => (&entry.directory,vec![entry.source.clone()]),
            FilesClipboard::Batch(batch) => (&batch.directory,batch.sources.clone()),
        };
        if endpoint.directory() == dir {
            self.cross_clipboard = Some(cross_copy::Clipboard {endpoint,sources,cut});
        }
    }

    fn capture_storage_clipboard(&mut self, cut: bool) {
        let Some(endpoint) = self.browser.transfer_endpoint() else {
            self.set_mutation_notice("volume-copy-refused", "Этот том не поддерживает копирование", true);
            return;
        };
        let mut sources = Vec::new();
        for index in self.visible() {
            let entry = &self.browser.entries[index];
            if self.selection.contains(&entry.key) {
                let Some(source) = entry.source.as_ref().filter(|s|s.can_drag()) else {return;};
                sources.push(source.clone());
            }
        }
        if sources.is_empty() || sources.len()>64 || sources.len()!=self.selection.len() {
            self.set_mutation_notice("volume-copy-refused","Выберите до 64 файлов или папок",true);
            return;
        }
        if cut && !sources.iter().all(|source|source.can_drag()) {
            self.set_mutation_notice("volume-move-refused","Объекты не поддерживают безопасный перенос",true);
            return;
        }
        if cut && !endpoint.writable_hint() {
            self.set_mutation_notice("volume-move-readonly","Для переноса подключите исходный USB для записи",true);
            return;
        }
        let internal_sources=sources.clone();
        let clip = if sources.len()==1 {
            FilesClipboard::Single(ClipboardEntry {directory:endpoint.directory().clone(),source:sources[0].clone(),
                generation:self.clipboard_generation.wrapping_add(1)})
        } else {FilesClipboard::Batch(BatchClipboard {directory:endpoint.directory().clone(),sources})};
        // Never advertise external-volume Cut to foreign applications. They
        // only receive a normal copy offer; the move intent exists solely in
        // the local, exact Files snapshot.
        if self.publish_files(clip,false) {
            self.clipboard_generation=self.clipboard_generation.wrapping_add(1);
            self.cross_clipboard=Some(cross_copy::Clipboard {endpoint,sources:internal_sources,cut});
            self.local_cut=cut;
            self.set_mutation_notice(if cut {"volume-cut-ready"} else {"volume-copy-ready"},
                if cut {"Файлы готовы к явному переносу на другой том"} else {"Готово к вставке на другой том или домой"},false);
            if self.trace {
                println!("files volume clipboard ready");
                if cut {println!("files volume clipboard cut ready");}
            }
        }
    }

    fn try_cross_copy(&mut self, moving: bool) -> bool {
        let cross_route = self.browser.in_storage()
            || self.cross_clipboard.as_ref().is_some_and(|c|c.endpoint.is_volume());
        if !cross_route { return false; }
        if !self.focused || !self.system_clip.local_permitted() || self.session_quit_busy()
            || self.selection_is_multiple() || self.browser.in_trash() {
            return true;
        }
        let Some(mut clip) = self.cross_clipboard.clone() else {
            self.set_mutation_notice("volume-copy-refused","Сначала скопируйте файлы в Files",true);
            return true;
        };
        let explicit_move=moving || self.local_cut || clip.cut;
        if explicit_move && !clip.sources.iter().all(|source|source.can_drag()) {
            self.set_mutation_notice("volume-move-refused","Невозможно безопасно перенести выбранные объекты; оригиналы сохранены",true);
            return true;
        }
        if explicit_move && !clip.endpoint.writable_hint() {
            self.set_mutation_notice("volume-move-readonly","Для переноса подключите исходный USB для записи",true);
            return true;
        }
        clip.cut=explicit_move;
        let Some(target) = self.browser.transfer_endpoint() else {
            self.set_mutation_notice("volume-copy-refused","Откройте папку назначения",true);
            return true;
        };
        if !target.writable_hint() {
            self.set_mutation_notice("volume-readonly","Подключите USB для записи",true);
            return true;
        }
        if self.cross_worker.as_ref().is_some_and(|worker|worker.request_interactive(clip,target)) {
            self.cross_pending=true;
            self.cross_move_generation=explicit_move.then_some(self.clipboard_generation);
            self.cross_progress=(0,0);
            self.cross_status=Some(((if explicit_move {"Проверенный перенос… Esc отменяет"} else {"Проверенное копирование… Esc отменяет"}).into(),false));
            self.mutation_notice=None;
            self.dirty=true;
            if self.trace {
                if explicit_move {println!("files volume move started");}
                else {println!("files volume copy started");}
            }
        } else {
            self.set_mutation_notice("volume-copy-unavailable","Копирование недоступно",true);
        }
        true
    }

    fn finish_cross_copy(&mut self, report: cross_copy::ResultSummary) {
        self.clear_cross_conflict();
        self.cross_pending=false;
        self.refresh_requested=true;
        let move_generation=self.cross_move_generation.take();
        if report.moving {
            // Clear only the exact still-owned clipboard that initiated a
            // fully confirmed move; leave replacements and all partial
            // transfers untouched.
            let full=report.moved==report.total && report.copied==report.total
                && report.failure.is_none() && report.recovery.is_none();
            if full && move_generation==Some(self.clipboard_generation)
                && self.cross_clipboard.is_some() && self.system_clip.local_permitted() {
                self.clipboard=None;
                self.clear_owned_file_offer();
            }
            let reason=match report.failure {
                None if full=>"Перенос подтверждён",
                None if report.failure.is_none()&&report.recovery.is_none()&&report.moved+report.skipped==report.total&&report.copied==report.moved=>"Перенос завершён с пропусками",
                None=>"Проверьте оставшийся результат",
                Some(cross_copy::Failure::Cancelled)=>"Перенос отменён",
                Some(cross_copy::Failure::NoSpace)=>"Недостаточно места",
                Some(cross_copy::Failure::RecoveryRequired)=>"Требуется восстановление источника",
                Some(cross_copy::Failure::File(error))=>match error {
                    Outcome::AlreadyExists=>"Имя уже занято",
                    Outcome::NeedsVerification=>"Проверьте обе папки",
                    Outcome::SourceChanged|Outcome::DirectoryChanged=>"Файл или том изменился",
                    Outcome::PermissionDenied=>"Нет доступа",
                    Outcome::Unsupported=>"Файловая система или метаданные не поддерживаются",
                    Outcome::Busy=>"Файл занят",
                    _=>"Перенос остановлен",
                },
            };
            let mut status=format!("Перенесено {}/{} · Пропущено {} · Сохранено с новым именем {} · {}",report.moved,report.total,report.skipped,report.kept_both,reason);
            if let Some(path)=report.recovery.as_ref() {
                // Preserve full escaped path in status for a future modal,
                // plus local trace only. Never claim this is disposable.
                status.push_str(&format!(" · Восстановление: {:?}",path));
                if self.trace {println!("files volume move recovery={:?}",path);}
            }
            let expected=report.failure.is_none()&&report.recovery.is_none()&&report.moved+report.skipped==report.total&&report.copied==report.moved;
            self.cross_status=Some((status,!expected));
            if self.trace {println!("files volume move complete={}/{} copied={} failure={:?} skipped={} kept={}",report.moved,report.total,report.copied,report.failure,report.skipped,report.kept_both);}
        } else {
            let reason=match report.failure {
                None=>"Оригиналы сохранены",
                Some(cross_copy::Failure::Cancelled)=>"Отменено; оригиналы сохранены",
                Some(cross_copy::Failure::NoSpace)=>"Недостаточно места; оригиналы сохранены",
                Some(cross_copy::Failure::RecoveryRequired)=>"Требуется проверка",
                Some(cross_copy::Failure::File(error))=>match error {
                    Outcome::AlreadyExists=>"Имя уже занято; оригиналы сохранены",
                    Outcome::NeedsVerification=>"Проверьте результат; оригиналы сохранены",
                    Outcome::SourceChanged|Outcome::DirectoryChanged=>"Файл или том изменился; оригиналы сохранены",
                    Outcome::PermissionDenied=>"Нет доступа; оригиналы сохранены",
                    _=>"Копирование остановлено; оригиналы сохранены",
                },
            };
            self.cross_status=Some((format!("Скопировано {}/{} · Пропущено {} · Сохранено с новым именем {} · {}",report.copied,report.total,report.skipped,report.kept_both,reason),report.failure.is_some()));
            if self.trace {println!("files volume copy complete={}/{} failure={:?} skipped={} kept={}",report.copied,report.total,report.failure,report.skipped,report.kept_both);}
        }
        self.dirty=true;
    }

    fn copy_selected_entry(&mut self, cut: bool) {
        if self.browser.in_storage() { self.capture_storage_clipboard(cut); return; }
        if self.selection_is_multiple() && self.cross_worker.is_some() && !cut && self.batch_copy_candidate().is_none() {
            self.capture_storage_clipboard(false);
            return;
        }
        if self.selection_is_multiple() {
            let Some(batch) = self.batch_copy_candidate() else {
                self.set_mutation_notice(
                    "batch-copy-refused",
                    "Выберите до 64 обычных файлов общим объёмом до 256 МиБ",
                    true,
                );
                return;
            };
            let count = batch.sources.len();
            if !self.publish_files(FilesClipboard::Batch(batch), cut) {
                return;
            }
            self.clipboard_generation = self.clipboard_generation.wrapping_add(1);
            self.set_mutation_notice(
                "batch-ready",
                "Файлы готовы к вставке в другую папку",
                false,
            );
            if self.trace {
                println!("files clipboard status=batch-copied count={count}");
            }
            return;
        }
        if let Some(index) = self.selected_model() {
            self.copy_entry(index, cut);
        }
    }

    fn copy_entry(&mut self, index: usize, cut: bool) {
        if self.browser.in_trash() || self.selection_is_multiple() {
            return;
        }
        if let Some(mut entry) = self.copy_candidate(index) {
            let folder = entry.source.can_copy_folder();
            if cut && folder {
                // Only the verified cross-volume worker handles folder
                // Cut. Ordinary same-volume paste remains separately gated.
                self.capture_storage_clipboard(true);
                return;
            }
            let next = self.clipboard_generation.wrapping_add(1);
            entry.generation = next;
            if !self.publish_files(FilesClipboard::Single(entry), cut) {
                return;
            }
            self.clipboard_generation = next;
            self.open_feedback = None;
            self.mutation_notice = Some(MutationNotice {
                text: if cut {
                    "Файл готов к перемещению"
                } else if folder {
                    "Папка готова к вставке"
                } else {
                    "Файл готов к вставке"
                },
                warn: false,
            });
            self.dirty = true;
            if self.trace {
                println!("files clipboard status=copied");
                if folder {
                    println!("files clipboard kind=folder");
                }
            }
        } else {
            self.open_feedback = None;
            self.mutation_notice = Some(MutationNotice {
                text: "Этот объект нельзя скопировать",
                warn: true,
            });
            self.dirty = true;
            if self.trace {
                println!("files clipboard status=refused");
            }
        }
    }

    fn can_paste_entry(&self) -> bool {
        let Some(destination) = self.browser.operation_dir.as_ref() else {
            return false;
        };
        !self.selection_is_multiple()
            && self.mutation_worker.is_some()
            && self.mutation_pending.is_none()
            && self.copy_group.is_none()
            && match self.clipboard.as_ref() {
                Some(FilesClipboard::Single(_)) if self.system_clip.local_permitted() => true,
                Some(FilesClipboard::Batch(batch)) if self.system_clip.local_permitted() => {
                    batch.directory != *destination
                }
                _ => self.system_clip.has_offer(),
            }
    }

    fn batch_paste(&mut self, batch: BatchClipboard, destination: file_operations::Directory) {
        if batch.directory == destination {
            self.set_mutation_notice(
                "batch-same-directory",
                "Откройте другую папку для вставки",
                true,
            );
            return;
        }
        if self.copy_group.is_some() || self.mutation_pending.is_some() {
            return;
        }
        self.close_panel();
        self.last_click = None;
        self.pressed = None;
        self.open_feedback = None;
        self.copy_summary = None;
        self.copy_group = Some(ActiveCopyGroup {
            // The token allocated for StartCopyGroup is stable across all steps.
            id: self.mutation_sequence.wrapping_add(1),
            destination: destination.clone(),
            destination_label: self
                .browser
                .path()
                .last()
                .map_or_else(|| "Домой".to_owned(), |name| view::escaped_copy_name(name)),
            committed_bytes: 0,
            total_bytes: batch
                .sources
                .iter()
                .map(file_operations::Source::size)
                .sum(),
            byte_progress: None,
            progress_hidden: false,
            total: batch.sources.len(),
            completed: 0,
            copied: 0,
            failed: 0,
            skipped: 0,
            first_error: None,
            added: Vec::new(),
            next: None,
            conflict: None,
            choice: None,
            stop: false,
            resolving: false,
        });
        let operation = Operation::StartCopyGroup {
            from: batch.directory,
            sources: batch.sources,
            to: destination,
        };
        if let Err(error) = self.request_mutation_step(operation, MutationIntent::GroupStep) {
            self.finish_copy_group(false, Some(error));
        } else {
            self.set_mutation_notice("pending", "Копирование…", false);
        }
    }

    fn drive_copy_group(&mut self) {
        if self.exit || self.mutation_pending.is_some() {
            return;
        }
        let Some(batch) = self.copy_group.as_mut() else {
            return;
        };
        let choice = if batch.stop {
            CopyGroupChoice::Stop
        } else if let Some(choice) = batch.choice.take() {
            choice
        } else if batch.conflict.is_some() {
            return;
        } else {
            CopyGroupChoice::Next
        };
        let Some(group) = batch.next.take() else {
            return;
        };
        batch.byte_progress = None;
        if let Err(error) = self.request_mutation_step(
            Operation::ContinueCopyGroup { group, choice },
            MutationIntent::GroupStep,
        ) {
            self.finish_copy_group(false, Some(error));
        }
    }

    fn copy_conflict(&self) -> Option<(u64, bool)> {
        let group = self.copy_group.as_ref()?;
        Some((group.conflict.as_ref()?.0, group.resolving || group.stop))
    }

    fn choose_copy_conflict(&mut self, token: u64, action: view::CopyControl) {
        let Some(group) = self.copy_group.as_mut() else {
            return;
        };
        if group.resolving
            || group.stop
            || group
                .conflict
                .as_ref()
                .is_none_or(|(step, _, _)| *step != token)
        {
            return;
        }
        let (choice, label) = match action {
            view::CopyControl::Skip => (CopyGroupChoice::Skip, "skip"),
            view::CopyControl::KeepBoth => (CopyGroupChoice::KeepBoth, "keep-both"),
            view::CopyControl::Stop => (CopyGroupChoice::Stop, "stop"),
        };
        if self.trace {
            println!("files batch conflict choice={label} step={token}");
        }
        group.choice = Some(choice);
        group.resolving = true;
        group.stop = action == view::CopyControl::Stop;
        self.copy_pressed = None;
        self.dirty = true;
    }

    fn stop_running_copy(&mut self) {
        if let Some(group) = self.copy_group.as_mut()
            && group.conflict.is_none()
            && !group.stop
        {
            group.stop = true;
            if let Some(window) = self.progress_window.as_mut() {
                window.dirty = true;
            }
            if self.trace {
                println!("files copy progress stop=true");
            }
        }
    }

    fn hide_progress_window(&mut self) {
        if let Some(group) = self.copy_group.as_mut() {
            group.progress_hidden = true;
        }
        if self.progress_window.take().is_some() && self.trace {
            println!("files copy progress window open=false reason=hidden");
        }
    }

    fn sync_progress_window(
        &mut self,
        compositor: &CompositorState,
        shell: &XdgShell,
        qh: &QueueHandle<Self>,
    ) {
        let visible = self
            .copy_group
            .as_ref()
            .is_some_and(|group| !group.progress_hidden && group.conflict.is_none());
        if !visible {
            if self.progress_window.take().is_some() && self.trace {
                let reason = if self.copy_group.is_some() {
                    "conflict"
                } else {
                    "finished"
                };
                println!("files copy progress window open=false reason={reason}");
            }
            return;
        }
        if self.progress_window.is_some() {
            return;
        }
        let window = shell.create_window(
            compositor.create_surface(qh),
            WindowDecorations::RequestClient,
            qh,
        );
        let (w, h) = progress_window::SIZE;
        window.set_title("Копирование");
        window.set_app_id(progress_window::APP_ID);
        window.set_parent(Some(&self.window));
        window.set_min_size(Some((w, h)));
        window.set_max_size(Some((w, h)));
        window.commit();
        self.progress_window = Some(progress_window::Surface::new(window, self.scale));
        if self.trace {
            println!("files copy progress window open=true");
        }
    }

    fn update_copy_bytes(&mut self, sample: CopyByteProgress) {
        if !self
            .mutation_pending
            .as_ref()
            .is_some_and(|(token, intent)| {
                *token == sample.token && matches!(intent, MutationIntent::GroupStep)
            })
        {
            return;
        }
        let Some(group) = self.copy_group.as_mut() else {
            return;
        };
        if group.byte_progress.as_ref() == Some(&sample) {
            return;
        }
        if self.trace {
            println!(
                "files copy progress bytes={} total={} file_bytes={} file_total={}",
                sample.group_bytes, sample.group_total, sample.file_bytes, sample.file_total
            );
        }
        group.byte_progress = Some(sample);
        if let Some(window) = self.progress_window.as_mut() {
            window.dirty = true;
        }
    }

    fn draw_progress_window(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let (Some(window), Some(group)) = (&mut self.progress_window, &self.copy_group) else {
            return Ok(());
        };
        if !window.configured || !window.dirty {
            return Ok(());
        }
        let file = group
            .byte_progress
            .as_ref()
            .map(|sample| view::escaped_copy_name(&sample.file_name))
            .unwrap_or_default();
        let bytes = group
            .byte_progress
            .as_ref()
            .map_or(group.committed_bytes, |p| p.group_bytes);
        let raw_name = group
            .byte_progress
            .as_ref()
            .map_or(OsStr::new(""), |sample| sample.file_name.as_os_str());
        let artwork = view::EntryArtwork::observed(&file, raw_name, group.total > 1, false, None);
        let snapshot = progress_window::Snapshot {
            destination: &group.destination_label,
            current_file: &file,
            artwork,
            completed: group.completed,
            total: group.total,
            total_bytes: group.total_bytes,
            bytes,
            stopping: group.stop,
        };
        let image = progress_window::render(window, snapshot, self.dark, &self.fonts)
            .ok_or("could not allocate progress window image")?;
        let scale = window.scale;
        let (pw, ph) = (window.size.0 * scale, window.size.1 * scale);
        let (buffer, canvas) = self.pool.create_buffer(
            pw as i32,
            ph as i32,
            pw as i32 * 4,
            wl_shm::Format::Argb8888,
        )?;
        veyra_ui::copy_argb8888(canvas, image.data());
        let surface = window.window.wl_surface();
        surface.set_buffer_scale(scale as i32);
        surface.damage_buffer(0, 0, pw as i32, ph as i32);
        buffer.attach_to(surface)?;
        window.window.commit();
        window.dirty = false;
        if self.trace && !window.announced {
            window.announced = true;
            println!(
                "files copy progress window mapped {}x{}",
                window.size.0, window.size.1
            );
        }
        Ok(())
    }

    fn progress_pointer(&mut self, event: &PointerEvent) {
        use progress_window::Hit;
        if self.copy_conflict().is_some() {
            return;
        }
        let Some(window) = self.progress_window.as_mut() else {
            return;
        };
        let hit = progress_window::hit(window.size, event.position);
        let action = match event.kind {
            PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                if window.hover != hit {
                    window.hover = hit;
                    window.dirty = true;
                }
                None
            }
            PointerEventKind::Press {
                button: 0x110,
                serial,
                ..
            } => {
                window.pressed = hit;
                if hit == Some(Hit::Drag)
                    && let Some(seat) = &self.pointer_seat
                {
                    window.window.move_(seat, serial);
                }
                None
            }
            PointerEventKind::Release { button: 0x110, .. } => {
                window.pressed.take().filter(|armed| hit == Some(*armed))
            }
            PointerEventKind::Leave { .. } => {
                window.hover = None;
                window.pressed = None;
                window.dirty = true;
                None
            }
            _ => None,
        };
        match action {
            Some(Hit::Close) => self.hide_progress_window(),
            Some(Hit::Stop) => self.stop_running_copy(),
            _ => {}
        }
    }

    fn transfer_entry(&mut self, moving: bool) {
        if self.browser.in_trash() || self.selection_is_multiple() {
            return;
        }
        if self.mutation_pending.is_some() || self.copy_group.is_some() {
            self.mutation_error(Outcome::Busy);
            return;
        }
        let Some(directory) = self.browser.operation_dir.clone() else {
            self.mutation_error(Outcome::Refused);
            return;
        };
        let entry = match self.clipboard.as_ref() {
            Some(FilesClipboard::Batch(batch)) if moving => {
                if batch.directory == directory {
                    self.set_mutation_notice("unchanged", "Файлы уже в этой папке", false);
                    return;
                }
                self.submit_file_batch(file_operations::FileBatch::Move {
                    from: batch.directory.clone(),
                    sources: batch.sources.clone(),
                    to: directory,
                });
                return;
            }
            Some(FilesClipboard::Batch(batch)) => {
                self.batch_paste(batch.clone(), directory);
                return;
            }
            Some(FilesClipboard::Single(entry)) => entry.clone(),
            None => return,
        };
        let folder = entry.source.can_copy_folder();
        if moving && folder {
            self.set_mutation_notice("refused", "Перемещение папок пока недоступно", true);
            return;
        }
        self.close_panel();
        self.last_click = None;
        self.pressed = None;
        self.open_feedback = None;
        let operation = if moving {
            Operation::MoveFile {
                from: entry.directory.clone(),
                source: entry.source.clone(),
                to: directory.clone(),
            }
        } else if folder {
            Operation::CopyFolder {
                from: entry.directory.clone(),
                source: entry.source.clone(),
                to: directory.clone(),
            }
        } else {
            Operation::CopyFile {
                from: entry.directory.clone(),
                source: entry.source.clone(),
                to: directory.clone(),
            }
        };
        self.queue_mutation(
            operation,
            MutationIntent::Transfer(Box::new(TransferIntent {
                destination: directory,
                move_from: moving.then_some(entry),
                folder,
                folder_selection_epoch: folder.then_some(self.menu_context_epoch),
            })),
        );
    }

    fn mutation_blocks_input(&self) -> bool {
        self.mutation_pending.as_ref().is_some_and(|(_, intent)| {
            matches!(
                intent,
                MutationIntent::Create { .. } | MutationIntent::Rename { .. }
            )
        })
    }

    fn create_default_folder(&mut self) {
        if self.browser.in_trash() {
            return;
        }
        let Some(directory) = self.browser.operation_dir.clone() else {
            self.mutation_error(Outcome::Refused);
            return;
        };
        self.close_panel();
        self.last_click = None;
        self.pressed = None;
        self.queue_mutation(
            Operation::NewDefaultFolder { directory },
            MutationIntent::Create { edit_after: true },
        );
    }

    fn select_and_reveal_key(&mut self, key: &OsStr) {
        let visible = self
            .visible()
            .iter()
            .position(|&model| self.browser.entries[model].key == key);
        if let Some(index) = visible {
            self.selection.replace(ItemId(key.to_os_string()));
            self.scroll = self.layout().reveal_entry_scroll(index);
            if self.trace {
                println!("files inline selected={index}");
            }
        } else {
            self.selection.clear();
        }
        self.selection_changed();
    }

    fn begin_inline_edit(&mut self, model: usize, created: bool) {
        if self.browser.in_trash() {
            return;
        }
        if !created && self.selection_is_multiple() {
            return;
        }
        if self.mutation_pending.is_some() || self.copy_group.is_some() {
            self.mutation_error(Outcome::Busy);
            return;
        }
        let Some(item) = self.browser.entries.get(model) else {
            return;
        };
        let Some(source) = item.source.clone() else {
            self.mutation_error(Outcome::Refused);
            return;
        };
        // Names with invalid UTF-8 remain visible but are not changed using
        // a lossy display label from this UTF-8 editor.
        let Some(text) = item
            .key
            .to_str()
            .filter(|name| name.len() <= 255)
            .map(str::to_owned)
        else {
            self.mutation_error(Outcome::Refused);
            return;
        };
        let extension = (!item.folder)
            .then(|| name_extension(&text))
            .flatten()
            .map(str::to_owned);
        let selection_end = extension
            .as_ref()
            .map_or(text.len(), |ext| text.len() - ext.len() - 1);
        let key = item.key.clone();
        let folder = item.folder;
        self.close_panel();
        self.last_click = None;
        self.pressed = None;
        self.mutation_notice = None;
        self.open_feedback = None;
        self.inline_name = Some(NameEdit {
            key: key.clone(),
            text,
            source,
            safe_extension: extension,
            folder,
            anchor: 0,
            cursor: selection_end,
            dragging: false,
        });
        self.select_and_reveal_key(&key);
        if self.trace {
            println!(
                "files inline edit={}",
                if created { "created" } else { "rename" }
            );
            println!("files inline selection=0,{selection_end}");
        }
    }

    fn begin_selected_rename(&mut self) {
        if self.selection_is_multiple() && !self.browser.in_storage() {
            self.open_batch_rename();
            return;
        }
        if self.browser.in_storage() {
            self.set_mutation_notice("storage-readonly", "Изменения томов пока недоступны", true);
            return;
        }
        if let Some(index) = self.selected_model() {
            self.begin_inline_edit(index, false);
        }
    }

    fn cancel_inline_edit(&mut self) {
        if let Some(edit) = self.inline_name.take() {
            self.pressed = None;
            self.last_click = None;
            self.mutation_notice = None;
            self.select_and_reveal_key(&edit.key);
            if self.trace {
                println!("files inline edit=canceled");
            }
        }
    }

    fn commit_inline_edit(&mut self) {
        let Some(edit) = self.inline_name.as_ref() else {
            return;
        };
        if !edit.folder && name_extension(&edit.text) != edit.safe_extension.as_deref() {
            self.set_mutation_notice(
                "extension-blocked",
                "Изменение расширения пока недоступно",
                true,
            );
            return;
        }
        let Some(directory) = self.browser.operation_dir.clone() else {
            self.mutation_error(Outcome::Refused);
            return;
        };
        let intent = MutationIntent::Rename {
            previous: edit.key.clone(),
        };
        self.queue_mutation(
            Operation::Rename {
                directory,
                source: edit.source.clone(),
                name: edit.text.clone(),
            },
            intent,
        );
    }

    fn finish_mutation(
        &mut self,
        token: u64,
        intent: MutationIntent,
        reply: file_operations::Reply,
    ) {
        match (intent, reply.outcome) {
            (MutationIntent::ExtractZip(dir), Outcome::Created | Outcome::NeedsVerification) => {
                if self.browser.operation_dir.as_ref() == Some(&*dir)
                    && let Some(entry) = reply.changed
                {
                    self.browser.record_copied(entry);
                    self.reconcile_selection();
                }
                if reply.outcome == Outcome::NeedsVerification {
                    self.set_mutation_notice(
                        "archive-unconfirmed",
                        "Папка создана; сохранение на диск не подтверждено",
                        true,
                    );
                } else {
                    self.set_mutation_notice("extracted", "Архив распакован в новую папку", false);
                }
            }
            (MutationIntent::ExtractZip(_), error) => {
                let (status, message) = match error {
                    Outcome::AlreadyExists => {
                        ("archive-exists", "Имя папки уже занято; ничего не заменено")
                    }
                    Outcome::SourceChanged | Outcome::DirectoryChanged => {
                        ("archive-changed", "Архив или папка изменились")
                    }
                    _ => ("archive-refused", "Не удалось безопасно распаковать архив"),
                };
                self.set_mutation_notice(status, message, true);
            }
            (MutationIntent::Create { edit_after }, Outcome::Created) => {
                let key = reply
                    .changed
                    .and_then(|entry| self.browser.record_created(entry));
                self.set_mutation_notice("created", "Папка создана", false);
                if let Some(key) = key {
                    if edit_after {
                        if let Some(index) =
                            self.browser.entries.iter().position(|item| item.key == key)
                        {
                            self.begin_inline_edit(index, true);
                        }
                    } else {
                        self.select_and_reveal_key(&key);
                    }
                } else {
                    self.mutation_error(Outcome::SourceChanged);
                }
            }
            (MutationIntent::Rename { previous }, Outcome::Renamed | Outcome::Unchanged) => {
                self.inline_name = None;
                let renamed = reply.outcome == Outcome::Renamed;
                let key = if renamed {
                    reply
                        .changed
                        .and_then(|change| self.browser.record_renamed(&previous, change))
                } else {
                    Some(previous)
                };
                if let Some(key) = key {
                    self.select_and_reveal_key(&key);
                    self.set_mutation_notice(
                        if renamed { "renamed" } else { "unchanged" },
                        if renamed {
                            "Имя изменено"
                        } else {
                            "Имя не изменилось"
                        },
                        false,
                    );
                    if self.trace {
                        println!("files inline edit=committed");
                    }
                } else {
                    self.clear_selection();
                    self.mutation_error(Outcome::SourceChanged);
                }
            }
            (MutationIntent::FileBatch { batch, generation }, _) => {
                self.finish_file_batch(*batch, generation, reply)
            }
            (MutationIntent::Transfer(transfer), _) => self.finish_transfer(*transfer, reply),
            (MutationIntent::Drop(request), _) => self.finish_drop(*request, reply),
            (MutationIntent::GroupStep, _) => self.finish_copy_step(token, reply),
            (MutationIntent::TrashList(epoch), _) => self.finish_trash_listing(epoch, reply),
            (MutationIntent::TrashFile(intent), Outcome::Trashed) => {
                if self.browser.operation_dir.as_ref() == Some(&intent.directory)
                    && self.browser.record_departed(&intent.source)
                {
                    self.reset_transfer_view();
                    self.reconcile_selection();
                    self.set_scroll(self.scroll);
                }
                if self.browser.in_trash() {
                    self.trash_list_requested = true;
                }
                self.set_mutation_notice("trashed", "Файл перемещён в корзину", false);
            }
            (MutationIntent::Restore(record), Outcome::Restored) => {
                if self.browser.in_trash() && self.browser.record_restored(&record) {
                    self.reset_transfer_view();
                    self.reconcile_selection();
                    self.set_scroll(self.scroll);
                } else if reply
                    .restored_to
                    .as_ref()
                    .is_some_and(|target| self.browser.operation_dir.as_ref() == Some(target))
                {
                    self.reset_transfer_view();
                    if let Some(change) = reply.changed {
                        self.browser.record_copied(change);
                    }
                    self.reconcile_selection();
                    self.set_scroll(self.scroll);
                }
                self.set_mutation_notice("restored", "Файл возвращён", false);
            }
            (MutationIntent::TrashFile(intent), error) => {
                if error == Outcome::NeedsVerification
                    && self.browser.operation_dir.as_ref() == Some(&intent.directory)
                {
                    self.reset_transfer_view();
                    self.browser.invalidate_source(&intent.source);
                }
                self.trash_error(error, false);
            }
            (MutationIntent::Restore(_), error) => self.trash_error(error, true),
            (MutationIntent::EmptyTrash, error) => {
                if let Some(report) = reply.trash_empty {
                    let failed = report.failure.is_some() || report.removed != report.requested;
                    if self.trace {
                        println!("files trash empty removed={} requested={} outcome={:?}", report.removed, report.requested, error);
                    }
                    self.set_mutation_notice(
                        if failed { "empty-incomplete" } else { "empty-done" },
                        if failed { "Корзина очищена не полностью. Проверьте оставшиеся записи" }
                        else { "Подтверждённые записи удалены" },
                        failed,
                    );
                    if self.browser.in_trash() {
                        self.trash_list_requested = true;
                        self.trash_list_warning = failed;
                    }
                } else {
                    self.trash_error(error, false);
                }
            },
            (_, error) => self.mutation_error(error),
        }
    }

    fn finish_copy_step(&mut self, token: u64, reply: file_operations::Reply) {
        let Some(batch) = self.copy_group.as_mut() else {
            return;
        };
        let old_conflict = batch.resolving;
        batch.resolving = false;
        batch.next = reply.copy_group;
        if reply.copy_total != 0 {
            batch.total = reply.copy_total;
        }
        batch.completed = reply.copy_completed;
        batch.byte_progress = None;
        if reply.copy_group_total_bytes != 0 {
            batch.total_bytes = reply.copy_group_total_bytes;
        }
        batch.committed_bytes = reply.copy_group_bytes;
        if let Some(window) = self.progress_window.as_mut() {
            window.dirty = true;
        }
        for row in reply.copy_results {
            match row.outcome {
                Outcome::Copied => {
                    batch.copied += 1;
                    if let Some(change) = row.changed {
                        batch.added.push(change);
                    }
                }
                Outcome::AlreadyExists if old_conflict => batch.skipped += 1,
                error => {
                    batch.failed += 1;
                    if batch.first_error.is_none() {
                        batch.first_error =
                            Some((batch_reason(error), view::escaped_copy_name(&row.name)));
                    }
                }
            }
        }
        let mut new_conflict = false;
        if batch.stop {
            // Stop requested during an in-flight syscall: this reply may
            // contain one final published file, but never queue another copy.
        } else if let Some(name) = reply.copy_conflict {
            let display = view::escaped_copy_name(&name);
            let artwork = view::EntryArtwork::observed(&display, &name, false, false, None);
            batch.conflict = Some((token, display, artwork));
            new_conflict = true;
            if self.trace {
                println!(
                    "files batch conflict open=true step={token} completed={} total={}",
                    batch.completed, batch.total
                );
            }
        } else {
            batch.conflict = None;
        }
        if self.trace {
            println!(
                "files batch progress completed={} total={}",
                batch.completed, batch.total
            );
        }
        let done = batch.next.is_none();
        self.copy_pressed = None;
        self.dirty = true;
        if new_conflict {
            self.reset_transfer_view();
        }
        if done {
            self.finish_copy_group(
                reply.copy_stopped,
                (reply.outcome != Outcome::Copied).then_some(reply.outcome),
            );
        }
    }

    fn finish_copy_group(&mut self, stopped: bool, error: Option<Outcome>) {
        let Some(batch) = self.copy_group.take() else {
            return;
        };
        self.copy_pressed = None;
        if self.browser.operation_dir.as_ref() == Some(&batch.destination)
            && self.browser.record_copied_batch(batch.added)
        {
            self.reset_transfer_view();
            self.reconcile_selection();
            self.set_scroll(self.scroll);
        }
        if self
            .mutation_notice
            .is_some_and(|notice| notice.text == "Копирование…")
        {
            self.mutation_notice = None;
        }
        if self.trace {
            println!(
                "files batch copy total={} copied={} failed={}",
                batch.total, batch.copied, batch.failed
            );
            println!(
                "files batch skipped={} completed={} total={}",
                batch.skipped, batch.completed, batch.total
            );
            if stopped {
                println!(
                    "files batch stopped=true completed={} total={}",
                    batch.completed, batch.total
                );
            }
        }
        let mut text = if stopped {
            format!(
                "Остановлено. Скопировано: {} из {}",
                batch.copied, batch.total
            )
        } else {
            format!("Скопировано: {} из {}", batch.copied, batch.total)
        };
        if batch.skipped != 0 {
            text.push_str(&format!("; пропущено: {}", batch.skipped));
        }
        if let Some((reason, name)) = batch.first_error {
            text.push_str(&format!("; ошибок: {} · {reason}: {name}", batch.failed));
        } else if let Some(outcome) = error {
            text.push_str(&format!("; {}", batch_reason(outcome)));
        }
        self.copy_summary = Some((text, batch.failed != 0 || error.is_some()));
        self.dirty = true;
    }

    fn finish_trash_listing(&mut self, epoch: u64, reply: file_operations::Reply) {
        if self.trash_epoch != epoch || !self.browser.in_trash() {
            return;
        }
        let warning = std::mem::take(&mut self.trash_list_warning);
        if let (Outcome::TrashListed, Some(listing)) = (reply.outcome, reply.trash) {
            if self.trace {
                println!(
                    "files trash listed={} unavailable={}",
                    listing.entries.len(),
                    listing.unavailable
                );
            }
            self.mutation_notice = None;
            if warning {
                self.set_mutation_notice(
                    "needs-verification",
                    "Результат предыдущей операции требует проверки",
                    true,
                );
            } else if listing.unavailable > 0 {
                self.set_mutation_notice(
                    "trash-unavailable-records",
                    "Некоторые записи корзины недоступны",
                    true,
                );
            }
            self.browser.record_trash_listing(listing);
            self.reset_transfer_view();
            self.reconcile_selection();
            self.set_scroll(self.scroll);
        } else if warning {
            self.set_mutation_notice(
                "needs-verification",
                "Результат операции требует проверки. Корзина недоступна",
                true,
            );
        } else {
            self.set_mutation_notice("trash-unavailable", "Корзина недоступна", true);
        }
    }

    fn trash_error(&mut self, error: Outcome, restoring: bool) {
        if error == Outcome::NeedsVerification && self.browser.in_trash() {
            self.dismiss_context();
            self.trash_list_requested = true;
            self.trash_list_warning = true;
        }
        let (status, text) = match error {
            Outcome::NeedsVerification => (
                "needs-verification",
                "Не удалось проверить результат. Проверьте корзину",
            ),
            Outcome::AlreadyExists => ("already-exists", "Файл с таким именем уже существует"),
            Outcome::CrossDevice => ("cross-device", "Перемещение через границу диска недоступно"),
            Outcome::DirectoryChanged | Outcome::SourceChanged => {
                ("changed", "Файл или исходная папка изменились")
            }
            Outcome::PermissionDenied => (
                "permission-denied",
                "Нет доступа к исходной папке или корзине",
            ),
            Outcome::Busy => ("busy", "Корзина занята. Повторите попытку"),
            Outcome::Refused | Outcome::Unsupported => {
                ("refused", "Для этого файла или места операция недоступна")
            }
            _ if restoring => ("failed", "Не удалось возвратить файл из корзины"),
            _ => ("failed", "Не удалось переместить файл в корзину"),
        };
        self.set_mutation_notice(status, text, true);
    }

    fn finish_transfer(&mut self, transfer: TransferIntent, reply: file_operations::Reply) {
        let TransferIntent {
            destination,
            move_from,
            folder,
            folder_selection_epoch,
        } = transfer;
        let moving = move_from.is_some();
        match reply.outcome {
            Outcome::Copied | Outcome::Moved => {
                if let Some(file) = move_from
                    && reply.outcome == Outcome::Moved
                {
                    // Consume the snapshot that initiated this move, not an
                    // unrelated file copied while the worker was still active.
                    if matches!(&self.clipboard, Some(FilesClipboard::Single(current)) if current.generation == file.generation)
                    {
                        self.clipboard = None;
                        self.clear_owned_file_offer();
                        if self.trace {
                            println!("files clipboard status=cleared");
                        }
                    }
                    if self.browser.operation_dir.as_ref() == Some(&file.directory)
                        && self.browser.record_departed(&file.source)
                    {
                        self.reset_transfer_view();
                        self.reconcile_selection();
                        self.set_scroll(self.scroll);
                    }
                }
                if self.browser.operation_dir.as_ref() == Some(&destination) {
                    let take_selection =
                        folder_selection_epoch.is_none_or(|epoch| self.menu_context_epoch == epoch);
                    self.reset_transfer_view();
                    if let Some(key) = reply
                        .changed
                        .and_then(|entry| self.browser.record_copied(entry))
                    {
                        if take_selection {
                            self.select_and_reveal_key(&key);
                            if self.trace && self.selected_visible().is_some() {
                                println!("files clipboard status=selected");
                            }
                        } else {
                            // The more recent group/single selection remains
                            // authoritative even if insertion sorted its rows.
                            self.reconcile_selection();
                            self.set_scroll(self.scroll);
                        }
                    }
                }
                self.open_feedback = None;
                if reply.outcome == Outcome::Moved {
                    self.set_mutation_notice("moved", "Файл перемещён", false);
                } else {
                    self.set_mutation_notice(
                        "copied",
                        if folder {
                            "Копия папки создана"
                        } else {
                            "Копия файла создана"
                        },
                        false,
                    );
                }
            }
            Outcome::Unchanged if moving => {
                self.open_feedback = None;
                self.set_mutation_notice("unchanged", "Файл уже находится в этой папке", false);
            }
            error => {
                self.open_feedback = None;
                match error {
                    Outcome::SourceChanged => self.set_mutation_notice(
                        "changed",
                        if folder {
                            "Исходная папка изменилась; скопируйте её снова"
                        } else {
                            "Исходный файл изменился; скопируйте его снова"
                        },
                        true,
                    ),
                    Outcome::DirectoryChanged => self.set_mutation_notice(
                        "changed",
                        "Исходная папка или папка назначения изменилась",
                        true,
                    ),
                    Outcome::CrossDevice => self.set_mutation_notice(
                        "cross-device",
                        if folder {
                            "Копирование папки через границу диска недоступно"
                        } else {
                            "Перемещение на другой диск пока недоступно"
                        },
                        true,
                    ),
                    Outcome::Refused => self.set_mutation_notice(
                        "refused",
                        if moving {
                            "Этот файл нельзя безопасно переместить"
                        } else if folder {
                            "Папку нельзя скопировать сюда или её содержимое не поддерживается"
                        } else {
                            "Этот файл нельзя безопасно скопировать"
                        },
                        true,
                    ),
                    Outcome::Failed => self.set_mutation_notice(
                        "failed",
                        if moving {
                            "Не удалось переместить файл"
                        } else if folder {
                            "Не удалось скопировать папку"
                        } else {
                            "Не удалось скопировать файл"
                        },
                        true,
                    ),
                    other => self.mutation_error(other),
                }
            }
        }
    }

    fn reset_transfer_view(&mut self) {
        self.cancel_drop();
        // Sorting changes visible index meanings; do not let a pending
        // interaction dispatch against a differently positioned file.
        self.close_panel();
        self.last_click = None;
        self.pressed = None;
        self.pressed_entry = None;
        self.blank_pressed = false;
        self.invalidate_menu_context();
    }

    fn inline_caret_at(&self, point: (f64, f64)) -> Option<usize> {
        let editor = self.inline_name.as_ref()?;
        self.layout().inline_editor_caret(
            view::InlineEditView {
                visible_index: self.selected_visible()?,
                text: &editor.text,
                selection: (editor.anchor, editor.cursor),
            },
            point,
            &self.fonts,
            self.scale,
        )
    }

    fn edit_name_key(&mut self, event: KeyEvent) {
        let key = event.keysym;
        match key {
            Keysym::Escape => {
                self.cancel_inline_edit();
                return;
            }
            Keysym::Return | Keysym::KP_Enter if !(self.ctrl || self.alt || self.logo) => {
                self.commit_inline_edit();
                return;
            }
            _ => {}
        }
        let Some(edit) = self.inline_name.as_mut() else {
            return;
        };
        let mut accepted = true;
        if self.ctrl || self.logo {
            if matches!(key, Keysym::a | Keysym::A) {
                edit.anchor = 0;
                edit.cursor = edit.text.len();
            }
        } else if !self.alt {
            let (start, end) = edit.selection();
            match key {
                Keysym::Left => edit.move_cursor(
                    if !self.shift && start < end {
                        start
                    } else {
                        edit.previous()
                    },
                    self.shift,
                ),
                Keysym::Right => edit.move_cursor(
                    if !self.shift && start < end {
                        end
                    } else {
                        edit.next()
                    },
                    self.shift,
                ),
                Keysym::Home => edit.move_cursor(0, self.shift),
                Keysym::End => edit.move_cursor(edit.text.len(), self.shift),
                Keysym::BackSpace | Keysym::Delete => {
                    if start == end {
                        edit.anchor = if key == Keysym::BackSpace {
                            edit.previous()
                        } else {
                            edit.next()
                        };
                    }
                    accepted = edit.replace("");
                }
                _ => {
                    if let Some(text) = event
                        .utf8
                        .filter(|text| !text.chars().any(char::is_control))
                    {
                        accepted = edit.replace(&text);
                    }
                }
            }
        }
        if !accepted {
            self.mutation_error(Outcome::InvalidName);
        } else {
            self.mutation_notice = None;
            self.dirty = true;
        }
    }

    fn set_scroll(&mut self, y: f32) {
        let next = y.clamp(0., self.layout().max_scroll());
        if next != self.scroll {
            self.scroll = next;
            self.dirty = true;
            if self.trace {
                println!("scroll={next:.0}");
            }
        }
    }
    fn set_preview_content(&mut self, content: preview::PreviewContent) {
        if self.trace {
            println!("quicklook={}", content.name());
            match &content {
                preview::PreviewContent::Pdf { page, has_next, .. } => {
                    println!("files quicklook pdf page={page} next={has_next}")
                }
                preview::PreviewContent::Video {
                    second, position_ms, info, has_next, ..
                } => {
                    println!("files quicklook video second={second} next={has_next}");
                    println!("files video info ms={position_ms} duration_ms={:?} fps={} audio={}",info.duration_ms,info.fps,info.audio);
                },
                _ => {}
            }
        }
        self.quicklook = Some(content);
        self.dirty = true;
    }
    fn dismiss_context(&mut self) {
        self.context_target = None;
        self.context_tags = None;
        self.context_batch = None;
        if self.context.take().is_some() {
            self.pressed = None;
            self.pressed_entry = None;
            self.blank_pressed = false;
            self.dirty = true;
            if self.trace {
                println!("files context menu open=false");
            }
        }
    }

    fn open_context(&mut self, hit: Option<Hit>, point: (f64, f64)) {
        if self.storage_pending { return; }
        use veyra_shell::FileContextMenuKind as Kind;
        if self.browser.in_storage() {
            if let Some(Hit::Entry(visible)) = hit {
                if let Some(index) = self.visible().get(visible).copied() {
                    self.selection.replace(ItemId(self.browser.entries[index].key.clone()));
                    self.selection_changed();
                    self.open_entry_panel(index, true);
                }
            }
            return;
        }
        if matches!(hit, Some(Hit::Grid | Hit::List)) && !self.browser.in_trash() {
            self.action(Hit::More, 0);
            return;
        }
        let (kind, selected, target) = match hit {
            Some(Hit::Entry(index)) => {
                let Some(model_index) = self.visible().get(index).copied() else {
                    self.dismiss_context();
                    return;
                };
                let kind = if self.browser.in_collection(){Kind::Collection}
                else if self.browser.in_trash() {
                    Kind::Trash
                } else if self.browser.entries[model_index].folder {
                    Kind::Folder
                } else {
                    Kind::File
                };
                (kind, Some(index), Some(model_index))
            }
            None if self.browser.in_collection()=>{self.dismiss_context();return;}
            None if self.layout().contains_contents(point) => {
                let kind = match (self.browser.in_trash(), self.style) {
                    (false, ViewStyle::Grid) => Kind::BlankGrid,
                    (false, ViewStyle::List | ViewStyle::Column) => Kind::BlankList,
                    (false, ViewStyle::Gallery) => Kind::BlankGrid,
                    (true, ViewStyle::Grid | ViewStyle::Gallery) => Kind::TrashBlankGrid,
                    (true, ViewStyle::List | ViewStyle::Column) => Kind::TrashBlankList,
                };
                (kind, None, None)
            }
            _ => {
                self.dismiss_context();
                return;
            }
        };
        if let Some(index) = target {
            let key = &self.browser.entries[index].key;
            if !self.selection.contains(key) {
                self.selection.replace(ItemId(key.clone()));
                self.selection_changed();
            }
        }
        let multi_selection = self.selection_is_multiple();
        let batch_copy =
            kind == Kind::File && multi_selection && self.batch_copy_candidate().is_some();
        let clipboard_enabled = match kind {
            Kind::File | Kind::Folder => {
                if multi_selection {
                    batch_copy
                } else {
                    target.is_some_and(|index| self.copy_candidate(index).is_some())
                }
            }
            Kind::BlankGrid | Kind::BlankList => self.can_paste_entry(),
            Kind::Collection | Kind::Trash | Kind::TrashBlankGrid | Kind::TrashBlankList => false,
        };
        let cross_route = self.browser.in_storage() || self.cross_clipboard.as_ref().is_some_and(|c|c.endpoint.is_volume());
        let move_enabled = clipboard_enabled
            && self.cross_clipboard.as_ref().is_none_or(|c|
                c.sources.iter().all(|source| if cross_route {source.can_drag()} else {source.can_copy_file()})
                    && (!c.endpoint.is_volume() || c.endpoint.writable_hint()))
            && self.system_clip.local_permitted()
            && matches!(kind, Kind::BlankGrid | Kind::BlankList)
            && (matches!(&self.clipboard, Some(FilesClipboard::Single(entry)) if entry.source.can_copy_file() || (cross_route && entry.source.can_copy_folder()))
                || matches!(&self.clipboard, Some(FilesClipboard::Batch(_))));
        let selected_batch = if multi_selection && matches!(kind, Kind::File | Kind::Trash) {
            self.selected_file_batch()
        } else {
            None
        };
        let trash_enabled = self.mutation_worker.is_some()
            && self.mutation_pending.is_none()
            && self.copy_group.is_none()
            && (!multi_selection || selected_batch.is_some())
            && target.is_some_and(|index| match kind {
                Kind::File | Kind::Folder => self.trash_candidate(index).is_some(),
                Kind::Trash => self.browser.entries[index].trash.is_some(),
                _ => false,
            });
        let tag_selection=target.and_then(|_|self.tag_selection());
        let tag_masks=tag_selection.as_ref().and_then(|(d,ss)|{
            self.organizer.tags.reload().ok()?;
            self.organizer.tags.selection_masks(d,ss).ok()
        });
        let context = FileContext {
            kind,
            clipboard_enabled,
            trash_enabled,
            move_enabled,
            multi_selection,
            batch_copy,
            batch_rename_enabled: !self.session_quit_busy() && self.browser.operation_dir.is_some()
                && self.workflows.rename_worker.is_some() && (2..=64).contains(&self.selection.len())
                && self.visible().into_iter().filter(|i|self.selection.contains(&self.browser.entries[*i].key)
                    && self.browser.entries[*i].source.is_some()).count()==self.selection.len(),
            recursive_search_enabled: !self.session_quit_busy() && self.browser.watch_dir().is_some() && self.workflows.search_worker.is_some(),
            empty_trash_enabled: !self.session_quit_busy() && self.browser.in_trash() && !self.trash_list_warning && !self.trash_list_requested && !self.browser.entries.is_empty(),
            tags_enabled:tag_masks.is_some(),
            open_with_enabled:target.is_some_and(|index|self.open_with_candidate(index).is_some()),
            tag_mask:tag_masks.map_or(0,|m|m.0),
            tag_mixed_mask:tag_masks.map_or(0,|m|m.1&!m.0),
            favorite_enabled: target.is_some_and(|index|self.favorite_candidate(index).is_some()),
            anchor: point,
            hovered: None,
            pressed: None,
        };
        let Some(bounds) = context.bounds(self.size) else {
            self.dismiss_context();
            return;
        };
        self.close_panel();
        self.pressed = None;
        self.pressed_entry = None;
        self.blank_pressed = false;
        self.last_click = None;
        self.context_batch = selected_batch;
        self.context_target = target.map(|index| ItemId(self.browser.entries[index].key.clone()));
        self.context_tags=tag_selection.filter(|_|tag_masks.is_some());
        self.context = Some(context);
        self.dirty = true;
        if self.trace {
            if let Some(index) = selected.filter(|_| !multi_selection) {
                println!("selected={index}");
            }
            let kind = match kind {
                Kind::File => "file",
                Kind::Folder => "folder",
                Kind::Trash => "trash",
                Kind::Collection=>"collection",
                Kind::TrashBlankGrid => "trash-blank-grid",
                Kind::TrashBlankList => "trash-blank-list",
                Kind::BlankGrid => "blank-grid",
                Kind::BlankList => "blank-list",
            };
            println!("files context menu kind={kind}");
            println!(
                "files context menu bounds {},{} {}x{}",
                bounds.x, bounds.y, bounds.width, bounds.height
            );
            println!("files context menu open=true");
        }
    }

    fn update_context_hover(&mut self, point: (f64, f64)) {
        if let Some(ctx) = &mut self.context {
            let hover = ctx.hit(self.size, point);
            if std::mem::replace(&mut ctx.hovered, hover) != hover {
                self.dirty = true;
                if self.trace {
                    if let Some(index) = hover.and_then(|item| ctx.kind.item_index(item)) {
                        println!("files context menu hover={index}");
                    } else {
                        println!("files context menu hover=none");
                    }
                }
            }
        }
    }

    fn activate_context(&mut self, ctx: FileContext, item: veyra_shell::FileContextMenuItem) {
        use veyra_shell::{FileContextMenuItem as Item, FileContextMenuKind as Kind};
        // Clear the modal press before dispatch so no underlying control
        // can inherit the activation.
        let captured = self.context_target.take();
        let captured_batch = self.context_batch.take();
        let captured_tags=self.context_tags.take();
        self.dismiss_context();
        if matches!(item,Item::Tags|Item::TagColor(0..=6)) {
            if ctx.tags_enabled && let Some(snapshot)=captured_tags{
                if item==Item::Tags {self.open_tags_snapshot(snapshot);if self.trace{println!("files context menu action=tags");}}
                else if let Item::TagColor(color)=item {self.apply_tag_snapshot(snapshot,color,ctx.tag_mask&(1<<color)==0);if self.trace{println!("files context menu action=tag-color");}}
            }
            return;
        }
        if ctx.multi_selection
            && ctx.trash_enabled
            && matches!(
                (ctx.kind, item),
                (Kind::File, Item::Trash) | (Kind::Trash, Item::Restore)
            )
        {
            if let Some(batch) = captured_batch
                && self.selected_file_batch().as_ref() == Some(&batch)
                && captured
                    .as_ref()
                    .is_some_and(|id| self.selection.contains(&id.0))
            {
                self.submit_file_batch(batch);
            }
            return;
        }
        if item == Item::Copy && (ctx.multi_selection || self.selection_is_multiple()) {
            if ctx.batch_copy && self.batch_copy_candidate().is_some() {
                self.copy_selected_entry(false);
                if self.trace {
                    println!("files context menu action=copy");
                }
            }
            return;
        }
        if item==Item::Rename && ctx.multi_selection {
            if ctx.batch_rename_enabled && self.selection_is_multiple() && captured.as_ref().is_some_and(|id|self.selection.contains(&id.0)){
                self.open_batch_rename();if self.trace{println!("files context menu action=batch-rename");}
            }
            return;
        }
        if (ctx.multi_selection || self.selection_is_multiple())
            && (matches!(ctx.kind, Kind::File | Kind::Folder | Kind::Trash)
                || matches!(item, Item::Paste | Item::Move))
        {
            return;
        }
        let target = captured.and_then(|key| {
            self.selected_model()
                .filter(|&index| self.browser.entries[index].key == key.0)
        });
        let label = match (ctx.kind, item, target) {
            (Kind::File | Kind::Folder, Item::Trash, Some(index)) => {
                self.trash_file(index);
                "trash"
            }
            (Kind::Trash, Item::Restore, Some(index)) => {
                self.restore_trash(index);
                "restore"
            }
            (Kind::Folder, Item::Open, Some(index)) => {
                self.open_folder(index);
                "folder-open"
            }
            (Kind::BlankGrid | Kind::BlankList, Item::NewFolder, None) => {
                self.create_default_folder();
                "new-folder"
            }
            (Kind::File | Kind::Folder, Item::Rename, Some(index)) => {
                self.begin_inline_edit(index, false);
                "rename"
            }
            (Kind::File | Kind::Folder, Item::Copy, Some(index)) => {
                self.copy_entry(index, false);
                "copy"
            }
            (Kind::BlankGrid | Kind::BlankList, Item::Paste, None) => {
                self.paste_intent(false);
                "paste"
            }
            (Kind::BlankGrid | Kind::BlankList, Item::Move, None) => {
                self.paste_intent(true);
                "move"
            }
            (Kind::Collection,Item::Open,Some(index))=>{self.open_collection_entry(index,false);"collection-open"}
            (Kind::Collection,Item::RevealInFolder,Some(index))=>{self.open_collection_entry(index,true);"collection-reveal"}
            (Kind::Collection,Item::Preview,Some(index))=>{self.collection_preview(index);"collection-preview"}
            (Kind::File, Item::OpenWith, Some(index)) if ctx.open_with_enabled=>{self.open_with_menu(index);"open-with"}
            (Kind::File, Item::Open, Some(index)) => {
                self.open_regular_file(index);
                "file-open"
            }
            (Kind::File, Item::Preview, Some(index))
                if self
                    .browser
                    .entries
                    .get(index)
                    .is_some_and(|entry| !entry.folder) =>
            {
                // Reuse the bounded background decoder with the captured model
                // row. The normal preview generation gate rejects stale results.
                self.open_entry_panel(index, false);
                "file-quicklook"
            }
            (Kind::File | Kind::Folder, Item::Properties, Some(index)) => {
                // The normal details panel uses the captured model item, never
                // invokes Quick Look or re-resolves a filtered visible index.
                self.open_entry_panel(index, true);
                if ctx.kind == Kind::Folder {
                    "folder-properties"
                } else {
                    "file-properties"
                }
            }
            (
                Kind::BlankGrid | Kind::BlankList | Kind::TrashBlankGrid | Kind::TrashBlankList,
                Item::IconView,
                None,
            ) => {
                self.action(Hit::Grid, 0);
                "view-grid"
            }
            (
                Kind::BlankGrid | Kind::BlankList | Kind::TrashBlankGrid | Kind::TrashBlankList,
                Item::ListView,
                None,
            ) => {
                self.action(Hit::List, 0);
                "view-list"
            }
            (
                Kind::BlankGrid | Kind::BlankList | Kind::TrashBlankGrid | Kind::TrashBlankList,
                Item::FolderSearch,
                None,
            ) => {
                self.focus_folder_search();
                "folder-search"
            }
            (Kind::TrashBlankGrid | Kind::TrashBlankList, Item::EmptyTrash, None) if ctx.empty_trash_enabled => {self.open_empty_trash();"empty-trash"}
            (Kind::BlankGrid | Kind::BlankList, Item::RecursiveSearch, None) if ctx.recursive_search_enabled => {self.open_recursive_search();"recursive-search"}
            (Kind::Folder, Item::Favorite, Some(index)) if ctx.favorite_enabled => {self.open_favorites(Some(index));"favorite"}
            _ => return,
        };
        if self.trace {
            println!("files context menu action={label}");
        }
    }

    fn quick_look_indices(&self) -> Vec<usize> {
        self.visible()
            .into_iter()
            .filter(|&i| self.selection.contains(&self.browser.entries[i].key))
            .collect()
    }

    fn quick_look_position(&self) -> Option<(usize, usize)> {
        if self.details || self.preview.is_none() {
            return None;
        }
        let items = self.quick_look_indices();
        let pos = items.iter().position(|&i| Some(i) == self.preview)?;
        (items.len() > 1).then_some((pos, items.len()))
    }

    fn start_quick_look(&mut self) {
        let items = self.quick_look_indices();
        let index = self
            .selection
            .lead()
            .and_then(|id| {
                items
                    .iter()
                    .copied()
                    .find(|&i| self.browser.entries[i].key == id.0)
            })
            .or_else(|| items.first().copied());
        if let Some(i) = index {
            self.open_entry_panel(i, false);
        }
    }

    fn step_quick_look(&mut self, offset: isize) {
        let Some((position, count)) = self.quick_look_position() else {
            return;
        };
        let next = position.saturating_add_signed(offset).min(count - 1);
        if next != position {
            if let Some(index) = self.quick_look_indices().get(next).copied() {
                self.open_entry_panel(index, false);
            }
        }
    }

    fn open_entry_panel(&mut self, index: usize, details: bool) {
        if self.browser.in_collection(){
            if details {
                if self.resolve_collection_row(index).is_ok(){self.stop_video_preview();self.more_open=false;self.preview=Some(index);self.details=true;self.quicklook=None;self.dirty=true;}
                else{self.set_mutation_notice("collection-refused","Объект изменился или недоступен",true);}
            }else{self.collection_preview(index);}
            return;
        }
        if self.browser.in_trash()
            || (if details {
                self.selected_model() != Some(index)
            } else {
                !self.quick_look_indices().contains(&index)
            })
        {
            return;
        }
        if details && self.browser.entries.get(index).is_some_and(|e|e.source.is_some()) {
            if !self.open_workflow_info(index) {self.set_mutation_notice("info-unavailable","Сведения недоступны",true);}
            return;
        }
        self.stop_video_preview();
        self.more_open = false;
        self.preview = Some(index);
        self.details = details;
        self.preview_generation = self.preview_generation.wrapping_add(1);
        self.quicklook = None;
        if let Some(worker) = self.preview_worker.as_ref() {
            worker.cancel_pending();
        }
        if !details {
            if let (Some((volume, parts, directory, source)), Some(worker)) = (
                self.browser.storage_preview_target(index), self.preview_worker.as_ref(),
            ) {
                worker.request_storage(self.preview_generation, volume, parts, directory, source);
                self.set_preview_content(preview::PreviewContent::Loading);
            } else if let (Some((root, parts)), Some(worker)) = (
                self.browser.regular_file_target(index),
                self.preview_worker.as_ref(),
            ) {
                let observed = self
                    .browser
                    .operation_dir
                    .clone()
                    .zip(self.browser.entries[index].source.clone());
                worker.request(self.preview_generation, root, parts, observed);
                self.set_preview_content(preview::PreviewContent::Loading);
            } else {
                self.set_preview_content(preview::PreviewContent::Metadata);
            }
        }
        self.last_click = None;
        self.dirty = true;
        if self.trace {
            if let Some((pos, total)) = self.quick_look_position() {
                println!("files quicklook position={}/{}", pos + 1, total);
            }
            println!(
                "{}",
                if details {
                    "details=metadata"
                } else {
                    "preview=metadata"
                }
            );
        }
    }

    fn step_media_preview(&mut self, next: bool) {
        if matches!(self.quicklook, Some(preview::PreviewContent::Video { .. })) {
            self.step_video_seek(next); return;
        }
        self.stop_video_preview();
        use preview::PreviewContent::Pdf;
        let target = match self.quicklook.as_ref() {
            Some(Pdf { page, has_next, .. }) => {
                if next && *has_next && *page < preview::PDF_MAX_PAGE {
                    Some(page + 1)
                } else if !next && *page > 1 {
                    Some(page - 1)
                } else {
                    None
                }
            }
            _ => None,
        };
        let Some(position) = target else { return };
        let Some(index) = self.preview else { return };
        if self.details || !self.quick_look_indices().contains(&index) {
            return;
        }
        if let Some((worker, (directory, source))) = self.preview_worker.as_ref().zip(
            self.browser.operation_dir.clone().zip(
                self.browser
                    .entries
                    .get(index)
                    .and_then(|e| e.source.clone()),
            ),
        ) {
            self.preview_generation = self.preview_generation.wrapping_add(1);
            worker.request_media(self.preview_generation, directory, source, position);
            self.set_preview_content(preview::PreviewContent::Loading);
            if self.trace {
                println!("files quicklook media seek={position}");
            }
        }
    }

    fn close_panel(&mut self) {
        self.stop_video_preview();
        self.cancel_drop();
        self.dismiss_context();
        if let Some(worker) = self.preview_worker.as_ref() {
            worker.cancel_pending();
        }
        self.preview_generation = self.preview_generation.wrapping_add(1);
        self.quicklook = None;
        self.more_open = false;
        self.toolbar_sort_open = false;
        self.preview = None;
        self.hover = None;
        self.dirty = true;
    }
    fn action(&mut self, hit: Hit, time: u32) {
        if self.storage_pending || self.cross_pending || self.workflows.executing { return; }
        match hit {
            Hit::Storage(action) => self.begin_storage_action(action),
            Hit::CrossCopy => self.copy_selected_entry(false),
            Hit::CrossPaste => self.paste_intent(false),
            Hit::Tab(id) => self.switch_tab(id),
            Hit::CloseTab(id) => self.close_tab(id),
            Hit::NewTab => self.new_tab(),
            Hit::ManageFavorites => self.open_favorites(None),
            Hit::Favorite(index) => self.open_favorite_index(index),
            Hit::TagCollection(color)=>self.open_tag_collection(color),
            Hit::SmartFolder(index)=>self.open_smart_index(index),
            Hit::ManageSmartFolders=>self.open_smart_manager(),
            Hit::SidebarSection(section)=>{self.sidebar_state.toggle(section);let collapsed=self.sidebar_state.collapsed_mask()&section.bit()!=0;self.sidebar_scroll=self.layout().sidebar_scroll();self.dirty=true;if self.trace{println!("files sidebar section={section:?} collapsed={collapsed}");}}
            Hit::More => {
                if self.browser.in_trash() {
                    return;
                }
                self.preview = None;
                self.more_open = !self.more_open;
                self.toolbar_sort_open = false;
                self.last_click = None;
                self.dirty = true;
                if self.trace {
                    println!("more={}", self.more_open);
                }
            }
            Hit::ToolbarSort => {
                if self.browser.in_trash() {return;}
                self.close_panel();
                self.more_open=true;
                self.toolbar_sort_open=true;
                self.last_click=None;
                if self.trace {println!("files toolbar sort open");}
            }
            Hit::ToolbarTags => {
                if let Some(snapshot)=self.tag_selection(){self.open_tags_snapshot(snapshot);}
            }
            Hit::Preview => self.start_quick_look(),
            Hit::PreviewPrevious => self.step_quick_look(-1),
            Hit::PreviewNext => self.step_quick_look(1),
            Hit::MediaPlay => self.toggle_video_preview(),
            Hit::MediaMute => self.toggle_video_mute(),
            Hit::MediaSeek(value) => self.seek_video_fraction(value),
            Hit::MediaPrevious => self.step_media_preview(false),
            Hit::MediaNext => self.step_media_preview(true),
            Hit::Details => {
                if let Some(index) = self.selected_model() {
                    self.open_entry_panel(index, true);
                }
            }
            Hit::ArchiveExtract => {
                if !matches!(self.quicklook, Some(preview::PreviewContent::Archive(_)))
                    || self.preview != self.selected_model()
                    || self.browser.in_trash()
                    || self.mutation_pending.is_some()
                    || self.copy_group.is_some()
                {
                    return;
                }
                let Some((directory, source)) = self.browser.operation_dir.clone().zip(
                    self.preview
                        .and_then(|i| self.browser.entries.get(i))
                        .and_then(|e| e.source.clone()),
                ) else {
                    return;
                };
                self.close_panel();
                self.queue_mutation(
                    Operation::ExtractZip {
                        directory: directory.clone(),
                        source,
                    },
                    MutationIntent::ExtractZip(Box::new(directory)),
                );
            }
            Hit::ClosePanel => self.close_panel(),
            Hit::Chrome(ChromeHit::Close) => self.close_window(),
            Hit::Chrome(ChromeHit::Minimize) => self.window.set_minimized(),
            Hit::Chrome(ChromeHit::Maximize) if self.maximized => self.window.unset_maximized(),
            Hit::Chrome(ChromeHit::Maximize) => self.window.set_maximized(),
            Hit::Chrome(ChromeHit::Drag) => (),
            Hit::Grid | Hit::List | Hit::Column | Hit::Gallery => {
                let (style, label) = match hit {
                    Hit::Grid => (ViewStyle::Grid, "grid"),
                    Hit::List => (ViewStyle::List, "list"),
                    Hit::Column => (ViewStyle::Column, "column"),
                    _ => (ViewStyle::Gallery, "gallery"),
                };
                self.style = style;
                let preference_saved = self.browser.set_folder_style(style).is_ok();
                self.reset();
                if !preference_saved {
                    self.set_mutation_notice("view-preference", "Режим применён, настройки не сохранены", true);
                }
                if matches!(style, ViewStyle::Gallery) && self.selection.len() == 0 {
                    if let Some(first) = self.visible_ids().first() {
                        self.selection.replace(first.clone());
                        self.selection_changed();
                    }
                }
                if let Some(i) = self
                    .selection
                    .lead()
                    .and_then(|lead| self.visible_ids().iter().position(|key| key == lead))
                {
                    if matches!(style, ViewStyle::Column | ViewStyle::Gallery) {
                        self.set_scroll(self.layout().reveal_entry_scroll(i));
                    }
                }
                if self.trace {
                    println!("view={label}");
                }
            }
            Hit::Ancestor(depth, row) => {
                if self.style != ViewStyle::Column || self.browser.in_trash() {
                    return;
                }
                if let Some((mut path, key, folder)) = self.browser.ancestor_choice(depth, row) {
                    if folder {
                        path.push(key.clone());
                    }
                    self.browser.go(path);
                    self.nav();
                    if !folder {
                        self.select_and_reveal_key(&key);
                    }
                }
            }
            Hit::Back | Hit::Forward => {
                let d = if hit == Hit::Back { -1 } else { 1 };
                if (d < 0 && self.browser.back()) || (d > 0 && self.browser.forward()) {
                    self.browser.step(d);
                    self.nav();
                }
            }
            Hit::Sidebar(side) => {
                let part = match side {
                    Sidebar::Home => None,
                    Sidebar::Desktop => Some("Desktop"),
                    Sidebar::Documents => Some("Documents"),
                    Sidebar::Downloads => Some("Downloads"),
                    Sidebar::Locations => {
                        self.browser.go_locations();
                        self.nav();
                        return;
                    }
                    Sidebar::Trash => {
                        self.browser.go_trash();
                        self.nav();
                        return;
                    }
                };
                self.browser.go_home(part.into_iter().map(Into::into).collect());
                self.nav();
            }
            Hit::Group(group) => {
                let persisted=self.browser.set_group(group).is_ok();
                self.reset();
                if let Some(lead)=self.selection.lead().and_then(|lead|self.visible_ids().iter().position(|item|item==lead)) {
                    self.set_scroll(self.layout().reveal_entry_scroll(lead));
                }
                if !persisted {self.set_mutation_notice("view-preference","Группировка применена, настройки не сохранены",true);}
                if self.trace{println!("files group={group:?} sections={}",self.browser.group_sections(&self.visible()).len());}
            }
            Hit::Sort(key) => {
                self.browser.toggle_sort(key);
                self.reset();
                let order = self.browser.sort_spec();
                if self.trace {
                    println!("files sort={:?} descending={}", order.key, order.descending);
                }
            }
            Hit::Entry(i) => self.entry_click(i, time),
            Hit::Search => self.focus_folder_search(),
        }
    }
    fn entry_click(&mut self, index: usize, time: u32) {
        let visible = self.visible_ids();
        let Some(target) = visible.get(index) else {
            return;
        };
        let was_multiple = self.selection_is_multiple();
        let modifiers = selection::Modifiers {
            ctrl: self.ctrl,
            super_key: self.logo,
            shift: self.shift,
        };
        let modified = modifiers.ctrl || modifiers.super_key || modifiers.shift;
        self.mutation_notice = None;
        self.selection.click(target, modifiers, &visible);
        self.selection_changed();
        if self.trace && self.selection.single_target() == Some(target) {
            println!("selected={index}");
        }
        if modified || was_multiple || self.selection.single_target() != Some(target) {
            self.last_click = None;
            return;
        }
        if self.style == ViewStyle::Column && !self.browser.in_trash() {
            if let Some(model_index) = self.selected_model() {
                if self.browser.entries[model_index].folder {
                    self.last_click = None;
                    self.open_folder(model_index);
                    return;
                }
            }
        }
        if self
            .last_click
            .as_ref()
            .is_some_and(|(prev, start)| prev == target && time.wrapping_sub(*start) < 400)
        {
            self.last_click = None;
            self.open_double_clicked_entry(index);
        } else {
            self.last_click = Some((target.clone(), time));
        }
    }

    fn focus_folder_search(&mut self) {
        // As in the V41 search action, focusing the entry again must not
        // clear the query already filtering this directory.
        self.search.get_or_insert_with(String::new);
        self.close_panel();
        if self.trace {
            println!("search=active");
        }
    }

    fn draw(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let (w, h) = self.size;
        let scale = self.scale;
        let (pw, ph) = (w * scale, h * scale);
        let indices = self.visible();
        let layout = self.layout();
        // Native visible grid requests only; list, Trash, offscreen rows
        // and entries without an observed ordinary-file source never
        // schedule a decode. Exact raw key + directory/file stamps survive
        // sorting, scroll, query, rename and replacement.
        let requests: Vec<_> = if self.thumbnail_worker.is_some()
            && !self.browser.in_trash()
            && (matches!(self.style, ViewStyle::Column | ViewStyle::Gallery)
                || veyra_ui::colloid_icons::enabled())
        {
            indices
                .iter()
                .enumerate()
                .filter_map(|(visible, &i)| {
                    let box2 = layout.visible_thumbnail_box(visible)?;
                    let entry = &self.browser.entries[i];
                    // Only read-only thumbnail worker; proof parent and source
                    // are exact observed metadata and are revalidated by decode.
                    let (directory,source)=self.browser.operation_dir.as_ref().zip(entry.source.as_ref())
                        .or_else(||entry.collection.as_ref().map(|p|(p.parent(),p.source())))?;
                            let mut width = (box2.w * scale as f32).round() as u32;
                            let mut height = (box2.h * scale as f32).round() as u32;
                            if matches!(self.style, ViewStyle::Column | ViewStyle::Gallery) {
                                let ratio = (256.0 / (width.max(height).max(1) as f32)).min(1.);
                                width = ((width as f32 * ratio).round() as u32).max(1);
                                height = ((height as f32 * ratio).round() as u32).max(1);
                            }
                            thumbnails::Request::new(directory, source, width, height)
                                .map(|request| (visible, request))
                        })
                        .take(32)
                        .collect()
        } else {
            Vec::new()
        };
        if let Some(worker) = self.thumbnail_worker.as_mut() {
            let changed = worker.set_visible(
                requests
                    .iter()
                    .map(|(_, request)| request.clone())
                    .collect(),
            );
            if changed && self.trace {
                println!(
                    "files thumbnails requested={} ready={}",
                    worker.requested_count(),
                    worker.ready_count()
                );
            }
        }
        let entries: Vec<_> = indices
            .iter()
            .enumerate()
            .map(|(visible, &i)| {
                let e = &self.browser.entries[i];
                let thumbnail = requests
                    .binary_search_by_key(&visible, |(v, _)| *v)
                    .ok()
                    .and_then(|at| self.thumbnail_worker.as_ref()?.image(&requests[at].1));
                view::EntryView {
                    name: &e.name,
                    modified: &e.modified,
                    size: &e.size,
                    artwork: observed_entry_artwork(&self.browser, e),
                    thumbnail,
                }
            })
            .collect();
        let title = if self.browser.in_storage()||self.browser.in_collection() { self.browser.title() } else {
            self.browser.error.clone().unwrap_or_else(|| self.browser.title())
        };
        let location = if self.browser.in_trash() {
            Sidebar::Trash
        } else if self.browser.in_storage() {
            Sidebar::Locations
        } else {
            match self.browser.path().first().and_then(|p| p.to_str()) {
                Some("Desktop") => Sidebar::Desktop,
                Some("Downloads") => Sidebar::Downloads,
                Some("Documents") => Sidebar::Documents,
                _ => Sidebar::Home,
            }
        };
        let selected = self.selection.single_target().and_then(|item| {
            indices
                .iter()
                .position(|&index| self.browser.entries[index].key == item.0)
        });
        let multi_selection: Vec<_> = if self.selection_is_multiple() {
            indices
                .iter()
                .enumerate()
                .filter_map(|(visible, &index)| {
                    self.selection
                        .contains(&self.browser.entries[index].key)
                        .then_some(visible)
                })
                .collect()
        } else {
            Vec::new()
        };
        let collection_note=self.collection_note();
        let state = view::ViewState {
            dark: self.dark,
            focused: self.focused,
            window_active: self.window_active,
            maximized: self.maximized,
            hover: self.hover,
            location,
            title: &title,
            entries: &entries,
            selected,
            multi_selection: &multi_selection,
            back: self.browser.back(),
            forward: self.browser.forward(),
            search: self.search.as_deref(),
            inline_edit: self.inline_name.as_ref().and_then(|edit| {
                selected.map(|visible_index| view::InlineEditView {
                    visible_index,
                    text: &edit.text,
                    selection: (edit.anchor, edit.cursor),
                })
            }),
            preview_content: self.quicklook.as_ref(),
            group_copy: self.copy_group.as_ref().and_then(|group| {
                let (_, name, artwork) = group.conflict.as_ref()?;
                Some(view::GroupCopyView {
                    conflict: Some(name),
                    conflict_artwork: Some(*artwork),
                    waiting: group.resolving || group.stop,
                    stopping: group.stop,
                })
            }),
            open_status: self.cross_status.as_ref().map(|(text,warn)|view::FooterStatus {text,warn:*warn})
                .or_else(||self.drag_footer())
                .or_else(||self.browser.in_collection().then_some(()).and_then(|_|{
                    let selected=self.selected_model().is_some();
                    if selected&&self.mutation_notice.is_none_or(|n|!n.warn)&&self.open_feedback.is_none(){
                        collection_note.as_deref().map(|text|view::FooterStatus{text,warn:self.browser.listing_incomplete})
                    }else{None}
                }))
                .or_else(|| {
                    self.mutation_notice.map(|notice| view::FooterStatus {
                        text: notice.text,
                        warn: notice.warn,
                    })
                })
                .or_else(|| {
                    self.open_feedback.map(|feedback| {
                        let (_, text, warn) = feedback.status();
                        view::FooterStatus { text, warn }
                    })
                })
                .or_else(|| {
                    self.copy_summary
                        .as_ref()
                        .map(|(text, warn)| view::FooterStatus { text, warn: *warn })
                })
                .or_else(|| collection_note.as_deref().map(|text|view::FooterStatus{text,warn:self.browser.error.is_some()||self.browser.listing_incomplete}))
                .or_else(|| self.browser.listing_incomplete.then_some(view::FooterStatus {
                    text: "Список неполный: предел или ошибка чтения",
                    warn: true,
                }))
                .or_else(|| (self.browser.in_storage() && self.browser.error.is_some()).then_some(view::FooterStatus {
                    text: "Накопитель или папка недоступны", warn: true,
                }))
                .or_else(|| self.browser.in_storage().then_some(view::FooterStatus {
                    text: if self.browser.in_locations() {
                        match self.selected_model().and_then(|i| self.browser.storage_volume(i)) {
                            Some(volume) if !volume.browsable() => "Том не смонтирован",
                            Some(_) => "Подключённый том",
                            None => "Накопители · двойной щелчок для просмотра",
                        }
                    } else if self.browser.storage_writable() { "Подключён для записи · Ctrl+C / Ctrl+V" }
                    else { "Только чтение · Ctrl+C для копирования" },
                    warn: false,
                })),
            panel: if self.more_open {
                Some(if self.toolbar_sort_open {view::Panel::Sort} else {view::Panel::More})
            } else {
                self.preview
                    .and_then(|i| self.browser.entries.get(i))
                    .map(|e| {
                        let entry = view::EntryView {
                            name: &e.name,
                            modified: &e.modified,
                            size: &e.size,
                            artwork: observed_entry_artwork(&self.browser, e),
                            thumbnail: None,
                        };
                        if self.details {
                            view::Panel::Details(entry)
                        } else {
                            view::Panel::Preview(entry)
                        }
                    })
            },
        };
        let mut image = view::render(&layout, scale, &self.fonts, &state, &mut self.glass)
            .ok_or("could not allocate render image")?;
        if let Some(hit) = self.drag_target_hit() {
            layout.paint_drop_indicator(&mut image, hit, scale, self.dark, self.alt);
        }
        if let Some(gap)=self.favorite_drop_gap(){layout.paint_favorite_drop(&mut image,gap,scale);}
        if let Some((point, art, count)) = self.drag_ghost() {
            layout.paint_drag_ghost(
                &mut image,
                &self.fonts,
                point,
                art,
                count,
                scale,
                self.dark,
                self.alt,
            );
        }
        if let Some(menu) = self.context {
            context_menu::render(
                &mut image,
                self.size,
                scale,
                self.dark,
                &self.fonts,
                menu,
                &mut self.context_backdrop,
            );
        }
        if let Some(p)=&self.cross_conflict{workflow_panel::paint(&mut image,self.size,scale,self.dark,&self.fonts,&p.card);}
        if let Some(a)=&self.open_with.active{workflow_panel::paint(&mut image,self.size,scale,self.dark,&self.fonts,&a.card);}
        if let Some(active) = &self.organizer.active {
            workflow_panel::paint(&mut image, self.size, scale, self.dark, &self.fonts, &active.card);
        }
        if let Some(active) = &self.workflows.active {
            workflow_panel::paint(&mut image, self.size, scale, self.dark, &self.fonts, &active.card);
        }
        let (buffer, canvas) = self.pool.create_buffer(
            pw as i32,
            ph as i32,
            pw as i32 * 4,
            wl_shm::Format::Argb8888,
        )?;
        veyra_ui::copy_argb8888(canvas, image.data());
        let s = self.window.wl_surface();
        s.set_buffer_scale(scale as i32);
        s.damage_buffer(0, 0, pw as i32, ph as i32);
        buffer.attach_to(s)?;
        self.window.commit();
        self.dirty = false;
        if self.trace && !self.announced {
            self.announced = true;
            println!("ready={w}x{h}");
        }
        Ok(())
    }
    fn set_hover(&mut self, hit: Option<Hit>) {
        if self.hover != hit {
            self.hover = hit;
            self.dirty = true;
        }
    }
}
impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        factor: i32,
    ) {
        if self.window.wl_surface() == surface {
            self.scale = factor.clamp(1, 3) as u32;
            self.dirty = true;
        } else if let Some(window) = self.progress_window.as_mut()
            && window.window.wl_surface() == surface
        {
            window.scale = factor.clamp(1, 3) as u32;
            window.dirty = true;
        }
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}
impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}
impl WindowHandler for App {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, window: &Window) {
        if window.wl_surface() == self.window.wl_surface() {
            self.close_window();
        } else if self
            .progress_window
            .as_ref()
            .is_some_and(|progress| window.wl_surface() == progress.window.wl_surface())
        {
            self.hide_progress_window();
        }
    }
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        window: &Window,
        config: WindowConfigure,
        _: u32,
    ) {
        if window.wl_surface() != self.window.wl_surface() {
            if let Some(progress) = &mut self.progress_window
                && window.wl_surface() == progress.window.wl_surface()
            {
                progress.size = (
                    config
                        .new_size
                        .0
                        .map_or(progress_window::SIZE.0, |w| w.get().clamp(300, 800)),
                    config
                        .new_size
                        .1
                        .map_or(progress_window::SIZE.1, |h| h.get().clamp(64, 180)),
                );
                progress.configured = true;
                progress.dirty = true;
            }
            return;
        }
        let old_size = self.size;
        self.size = (
            config
                .new_size
                .0
                .map(|v| v.get().min(4000))
                .unwrap_or(self.size.0),
            config
                .new_size
                .1
                .map(|v| v.get().min(3000))
                .unwrap_or(self.size.1),
        );
        if self.size != old_size {
            self.dismiss_context();
        }
        self.maximized = config.is_maximized();
        self.window_active = config.is_activated();
        self.configured = true;
        self.dirty = true;
    }
}
impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        cap: Capability,
    ) {
        if cap == Capability::Keyboard && self.keyboard.is_none() {
            self.keyboard = self.seats.get_keyboard(qh, &seat, None).ok();
            if self.keyboard.is_some() {
                self.system_clip.device = self
                    .system_clip
                    .manager
                    .as_ref()
                    .map(|m| m.get_data_device(qh, &seat));
            }
        }
        if cap == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seats.get_pointer(qh, &seat).ok();
            if self.pointer.is_some() {
                self.pointer_seat = Some(seat);
            }
        }
    }
    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        cap: Capability,
    ) {
        if cap == Capability::Keyboard {
            if self.system_clip.device.is_some() {
                self.clipboard = None;
                self.local_cut = false;
            }
            self.system_clip.lose_seat();
            if let Some(k) = self.keyboard.take() {
                if wayland_client::Proxy::version(&k) >= 3 {
                    k.release();
                }
            }
        }
        if cap == Capability::Pointer && self.pointer_seat.as_ref() == Some(&seat) {
            self.cancel_drop();
            if let Some(p) = self.pointer.take() {
                if wayland_client::Proxy::version(&p) >= 3 {
                    p.release();
                }
            }
            self.pointer_seat = None;
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}
impl KeyboardHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        surface: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
        if surface != self.window.wl_surface() {
            return;
        }
        if !self.focused {
            self.invalidate_menu_context();
        }
        self.focused = true;
        self.dirty = true;
    }
    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        if surface != self.window.wl_surface() {
            return;
        }
        if self.focused {
            self.invalidate_menu_context();
        }
        self.cancel_drop();
        self.cancel_protocol_drag();
        self.stop_video_preview();
        self.close_workflow();
        self.close_organizer();
        self.close_open_with();
        self.focused = false;
        self.system_clip.serial = None;
        self.copy_pressed = None;
        self.dismiss_context();
        self.ctrl = false;
        self.alt = false;
        self.logo = false;
        self.shift = false;
        self.dirty = true;
    }
    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        serial: u32,
        event: KeyEvent,
    ) {
        if !self.focused {
            return;
        }
        self.system_clip.serial = Some(serial);
        if self.cross_conflict_key(&event){return;}
        if self.open_with_key(&event)||self.organizer_key(&event) || self.workflow_key(&event) { return; }
        let key = event.keysym;
        if self.ctrl && self.shift && matches!(key,Keysym::o|Keysym::O){if let Some(i)=self.selected_model(){self.open_with_menu(i);}return;}
        if self.ctrl && self.shift && matches!(key,Keysym::s|Keysym::S){self.open_smart_manager();return;}
        if self.ctrl && self.shift && matches!(key,Keysym::g|Keysym::G){if let Some(snapshot)=self.tag_selection(){self.open_tags_snapshot(snapshot);}return;}
        if self.ctrl && self.shift && matches!(key,Keysym::b|Keysym::B){self.open_favorites(self.selected_model());return;}
        if key==Keysym::Delete && self.ctrl && self.shift && self.browser.in_trash() {self.open_empty_trash();return;}
        if self.storage_pending { return; }
        if self.cross_pending {
            if key==Keysym::Escape {
                if let Some(worker)=&self.cross_worker {worker.cancel();}
                self.cross_status=Some(((if self.cross_move_generation.is_some() {"Остановка переноса…"} else {"Остановка копирования…"}).into(),false));
                self.dirty=true;
            }
            return;
        }
        if self.wayland_drag.busy(){
            if key==Keysym::Escape {self.cancel_protocol_drag();}
            return;
        }
        if self.drag_active() || (self.drag_armed() && key == Keysym::Escape) {
            if key == Keysym::Escape {
                self.cancel_drop();
            }
            return;
        }
        if let Some((token, waiting)) = self.copy_conflict() {
            if key == Keysym::Escape && !waiting {
                self.choose_copy_conflict(token, view::CopyControl::Stop);
            }
            return;
        }
        if self.mutation_blocks_input() {
            // Creating has already been submitted. Esc can decline its
            // subsequent editor, but never removes the resulting folder.
            if key == Keysym::Escape
                && let Some((_, MutationIntent::Create { edit_after })) = &mut self.mutation_pending
            {
                *edit_after = false;
            }
            return;
        }
        if self.inline_name.is_some() {
            self.edit_name_key(event);
            return;
        }
        if self.context.is_some() {
            if key == Keysym::Escape {
                self.dismiss_context();
            }
            return;
        }
        if self.more_open || self.preview.is_some() {
            if self.more_open && self.toolbar_sort_open && !(self.ctrl||self.alt||self.logo) {
                let keys=[Hit::Sort(model::SortKey::Name),Hit::Sort(model::SortKey::Modified),
                    Hit::Sort(model::SortKey::Kind),Hit::Sort(model::SortKey::Size),
                    Hit::Group(model::GroupKey::None),Hit::Group(model::GroupKey::Name),
                    Hit::Group(model::GroupKey::Kind),Hit::Group(model::GroupKey::Modified),Hit::Group(model::GroupKey::Size)];
                let selected=match self.hover {Some(hit @ (Hit::Sort(_)|Hit::Group(_)))=>hit,
                    _=>Hit::Sort(self.browser.sort_spec().key)};
                let i=keys.iter().position(|hit|*hit==selected).unwrap_or(0);
                match key {
                    Keysym::Up=>{self.set_hover(Some(keys[(i+keys.len()-1)%keys.len()]));return;}
                    Keysym::Down=>{self.set_hover(Some(keys[(i+1)%keys.len()]));return;}
                    Keysym::Return|Keysym::KP_Enter=>{self.action(selected,0);return;}
                    _=>{}
                }
            }
            if self.quick_look_position().is_some() && !(self.ctrl || self.alt || self.logo) {
                match key {
                    Keysym::Left => {
                        self.step_quick_look(-1);
                        return;
                    }
                    Keysym::Right => {
                        self.step_quick_look(1);
                        return;
                    }
                    _ => {}
                }
            }
            if matches!(self.quicklook, Some(preview::PreviewContent::Video { .. }))
                && !(self.ctrl || self.alt || self.logo) {
                match key {
                    Keysym::k | Keysym::K => { self.toggle_video_preview(); return; }
                    Keysym::m | Keysym::M => { self.toggle_video_mute(); return; }
                    Keysym::Home => { self.seek_video_fraction(0); return; }
                    Keysym::End => { self.seek_video_fraction(1000); return; }
                    Keysym::Left => { self.step_video_seek(false); return; }
                    Keysym::Right => { self.step_video_seek(true); return; }
                    _ => {}
                }
            }
            if matches!(
                self.quicklook,
                Some(preview::PreviewContent::Pdf { .. } | preview::PreviewContent::Video { .. })
            ) {
                match key {
                    Keysym::Page_Up => {
                        self.step_media_preview(false);
                        return;
                    }
                    Keysym::Page_Down => {
                        self.step_media_preview(true);
                        return;
                    }
                    _ => {}
                }
            }
            if let Some(preview::PreviewContent::Archive(list)) = &mut self.quicklook {
                let next = match key {
                    Keysym::Up => list.offset.saturating_sub(1),
                    Keysym::Down => list.offset.saturating_add(1),
                    Keysym::Page_Up => list.offset.saturating_sub(5),
                    Keysym::Page_Down => list.offset.saturating_add(5),
                    Keysym::Home => 0,
                    Keysym::End => list.lines.len().saturating_sub(1),
                    _ => list.offset,
                };
                list.offset = next.min(list.lines.len().saturating_sub(1));
                self.dirty = true;
            }
            if key == Keysym::Escape
                || (key == Keysym::space
                    && self.preview.is_some()
                    && !self.details
                    && !(self.ctrl || self.alt || self.logo))
            {
                self.close_panel();
                if self.trace {
                    println!("files preview closed");
                }
            }
            return;
        }
        if (self.ctrl || self.logo) && !self.alt {
            if self.shift && matches!(key, Keysym::f | Keysym::F) {
                self.open_recursive_search();
                return;
            }
            if !self.shift && matches!(key, Keysym::i | Keysym::I) {
                if let Some(index) = self.selected_model() { self.open_entry_panel(index, true); }
                return;
            }
            if !self.shift && matches!(key, Keysym::t | Keysym::T) {
                self.new_tab();
                return;
            }
            if !self.shift && matches!(key, Keysym::w | Keysym::W) && self.browser.tabs().len() > 1 {
                self.close_tab(self.browser.active_tab_id());
                return;
            }
            if matches!(key, Keysym::Tab | Keysym::ISO_Left_Tab) {
                self.cycle_tab(self.shift || key == Keysym::ISO_Left_Tab);
                return;
            }
        }
        if key == Keysym::F5 && !(self.ctrl || self.alt || self.logo || self.shift) {
            if self.refresh_tag_collection(){return;}
            if self.browser.collection().is_some_and(|l|matches!(l.id,model::CollectionId::Smart(_))){self.refresh_smart_collection();return;}
            if self.browser.in_trash() {
                self.trash_list_requested = true;
            } else {
                self.refresh_requested = true;
            }
            return;
        }
        if key == Keysym::space && self.search.is_none() && !(self.ctrl || self.alt || self.logo) {
            self.action(Hit::Preview, 0);
            return;
        }
        if self.logo
            && self.shift
            && !self.ctrl
            && !self.alt
            && matches!(key, Keysym::n | Keysym::N)
        {
            self.create_default_folder();
            return;
        }
        if self.alt && key == Keysym::Left {
            self.action(Hit::Back, 0);
            return;
        }
        if self.alt && key == Keysym::Right {
            self.action(Hit::Forward, 0);
            return;
        }
        if (self.ctrl || self.logo)
            && !self.alt
            && !self.shift
            && self.search.is_none()
            && matches!(key, Keysym::a | Keysym::A)
        {
            self.selection.select_all(&self.visible_ids());
            self.last_click = None;
            self.selection_changed();
            return;
        }
        if (self.ctrl || self.logo) && !self.shift && !self.alt {
            let mode = match key {
                Keysym::_1 => Some(Hit::Grid),
                Keysym::_2 => Some(Hit::List),
                Keysym::_3 => Some(Hit::Column),
                Keysym::_4 => Some(Hit::Gallery),
                _ => None,
            };
            if let Some(mode) = mode {
                self.action(mode, 0);
                return;
            }
        }
        if self.ctrl {
            match key {
                Keysym::f | Keysym::F => self.action(Hit::Search, 0),
                Keysym::c | Keysym::C | Keysym::x | Keysym::X
                    if self.search.is_none() && !self.alt && !self.logo && !self.shift =>
                {
                    self.copy_selected_entry(matches!(key, Keysym::x | Keysym::X))
                }
                Keysym::v | Keysym::V if self.search.is_none() && !self.alt && !self.logo => {
                    self.paste_intent(self.shift)
                }
                _ => {}
            }
            return;
        }
        if self.alt || self.logo {
            return;
        }
        match key {
            Keysym::Escape => {
                if self.search.take().is_some() {
                    self.reset();
                } else if self.search_motion.active() || self.search_motion.fraction()>0. {
                    // A second Esc during the dismissal is not an app-close.
                    // Closing behavior returns when the capsule is at rest.
                } else if self.browser.in_collection(){
                    self.clear_selection();
                } else if self.lifecycle.fd()<0 && self.wayland_drag.enabled() && self.session_quit_busy() {
                    self.set_mutation_notice("busy","Дождитесь завершения операции",true);
                } else {
                    self.exit = true;
                }
            }
            Keysym::Delete if !self.shift && self.search.is_none() && !self.browser.in_trash()
                && !self.selection_is_multiple() =>
            {
                if let Some(index) = self.selected_model() {
                    self.trash_file(index);
                }
            }
            Keysym::F2 => self.begin_selected_rename(),
            Keysym::Return | Keysym::KP_Enter if self.search.is_none() => {
                if self.browser.in_collection(){if let Some(index)=self.selected_model(){self.open_collection_entry(index,false);}return;}
                self.begin_selected_rename();
            }
            Keysym::Page_Down => self.set_scroll(self.scroll + 160.),
            Keysym::Page_Up => self.set_scroll(self.scroll - 160.),
            Keysym::Up | Keysym::Down | Keysym::Left | Keysym::Right => {
                if self.style == ViewStyle::Column
                    && !self.shift
                    && self.search.is_none()
                    && !self.browser.in_trash()
                {
                    if key == Keysym::Left && self.browser.in_storage()
                        && !self.browser.in_locations() && self.browser.path().is_empty() {
                        self.browser.go_locations();
                        self.nav();
                        return;
                    }
                    if key == Keysym::Left && !self.browser.path().is_empty() {
                        let mut path = self.browser.path().to_vec();
                        if let Some(child) = path.pop() {
                            self.browser.go(path);
                            self.nav();
                            self.select_and_reveal_key(&child);
                        }
                        return;
                    }
                    if key == Keysym::Right {
                        if let Some(index) = self.selected_model() {
                            if self.browser.entries[index].folder {
                                self.open_folder(index);
                                return;
                            }
                        }
                    }
                }
                let n = self.visible().len();
                if n != 0 {
                    let cols = if self.style == ViewStyle::Grid {
                        self.layout().columns()
                    } else {
                        1
                    } as isize;
                    let d = match key {
                        Keysym::Up => -cols,
                        Keysym::Down => cols,
                        Keysym::Left => -1,
                        _ => 1,
                    };
                    let visible = self.visible_ids();
                    let current = self
                        .selection
                        .lead()
                        .and_then(|lead| visible.iter().position(|item| item == lead));
                    let next=current.map_or(0,|i|{
                        if self.style==ViewStyle::Grid&&matches!(key,Keysym::Up|Keysym::Down){
                            self.layout().vertical_neighbor(i,key==Keysym::Down)
                        }else{(i as isize+d).clamp(0,n as isize-1) as usize}
                    });
                    if let Some(target) = visible.get(next) {
                        self.last_click = None;
                        if self.shift {
                            self.selection.click(
                                target,
                                selection::Modifiers {
                                    shift: true,
                                    ..Default::default()
                                },
                                &visible,
                            );
                        } else {
                            self.selection.replace(target.clone());
                        }
                        self.selection_changed();
                        self.set_scroll(self.layout().reveal_entry_scroll(next));
                    }
                }
            }
            _ => {
                if let Some(search) = &mut self.search {
                    if key == Keysym::BackSpace {
                        search.pop();
                        self.reset();
                    } else if let Some(text) =
                        event.utf8.filter(|s| !s.chars().any(char::is_control))
                    {
                        if search.len() + text.len() <= 120 {
                            search.push_str(&text);
                            self.reset();
                        }
                    }
                }
            }
        }
    }
    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }
    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: u32,
    ) {
        if (!self.ctrl && modifiers.ctrl)
            || (!self.shift && modifiers.shift)
            || (!self.logo && modifiers.logo)
        {
            self.last_click = None;
        }
        if self.drag_active() && self.alt != modifiers.alt {
            self.dirty = true;
        }
        self.ctrl = modifiers.ctrl;
        self.alt = modifiers.alt;
        self.logo = modifiers.logo;
        self.shift = modifiers.shift;
    }
}
impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            if event.surface == *self.window.wl_surface()
                && let PointerEventKind::Press { serial, .. }
                | PointerEventKind::Release { serial, .. } = event.kind
            {
                self.system_clip.serial = Some(serial);
            }
            if self
                .progress_window
                .as_ref()
                .is_some_and(|progress| &event.surface == progress.window.wl_surface())
            {
                self.progress_pointer(event);
                continue;
            }
            if &event.surface != self.window.wl_surface() {
                continue;
            }
            self.toolbar_pointer=if matches!(event.kind,PointerEventKind::Leave{..}) || event.position.1>=veyra_ui::HEADER_HEIGHT as f64 {None}else{Some(event.position)};
            if self.cross_conflict_pointer(event){continue;}
            if self.open_with_pointer(event)||self.organizer_pointer(event) || self.workflow_pointer(event) { continue; }
            if let Some((token, waiting)) = self.copy_conflict() {
                let hit = self.layout().hit_copy_conflict(event.position);
                match event.kind {
                    PointerEventKind::Press { button: 0x110, .. } if !waiting => {
                        self.copy_pressed = hit.map(|choice| (token, choice));
                    }
                    PointerEventKind::Release { button: 0x110, .. } => {
                        if let Some((step, choice)) = self.copy_pressed.take()
                            && !waiting
                            && step == token
                            && hit == Some(choice)
                        {
                            self.choose_copy_conflict(step, choice);
                        }
                    }
                    PointerEventKind::Leave { .. } => self.copy_pressed = None,
                    _ => {}
                }
                continue;
            }
            if self.mutation_blocks_input() {
                continue;
            }
            if self.inline_name.is_some() {
                match event.kind {
                    PointerEventKind::Press { button: 0x110, .. } => {
                        if let Some(caret) = self.inline_caret_at(event.position) {
                            if let Some(edit) = &mut self.inline_name {
                                edit.move_cursor(caret, self.shift);
                                edit.dragging = true;
                                self.dirty = true;
                            }
                        } else {
                            // Outside press is consumed; cancel rather than
                            // committing a filesystem change without Enter.
                            self.cancel_inline_edit();
                        }
                    }
                    PointerEventKind::Motion { .. }
                        if self.inline_name.as_ref().is_some_and(|edit| edit.dragging) =>
                    {
                        if let Some(caret) = self.inline_caret_at(event.position)
                            && let Some(edit) = &mut self.inline_name
                        {
                            edit.move_cursor(caret, true);
                            self.dirty = true;
                        }
                    }
                    PointerEventKind::Release { button: 0x110, .. }
                    | PointerEventKind::Leave { .. } => {
                        if let Some(edit) = &mut self.inline_name {
                            edit.dragging = false;
                        }
                    }
                    _ => {}
                }
                continue;
            }
            // This in-window visual menu is modal while open: it never
            // forwards a click to the file, toolbar or traffic-light below.
            if let Some(ctx) = self.context {
                match event.kind {
                    PointerEventKind::Motion { .. } => self.update_context_hover(event.position),
                    PointerEventKind::Leave { .. } => {
                        self.dismiss_context();
                        self.set_hover(None);
                    }
                    PointerEventKind::Press { button: 0x110, .. } => {
                        let inside = ctx
                            .bounds(self.size)
                            .is_some_and(|b| b.contains(event.position.0, event.position.1));
                        // Separator/padding remains inert and keeps the menu.
                        // Outside presses dismiss without reaching the app below.
                        if !inside {
                            self.dismiss_context();
                        } else if let Some(menu) = &mut self.context {
                            menu.pressed = ctx.hit(self.size, event.position);
                        }
                    }
                    PointerEventKind::Release { button: 0x110, .. } => {
                        let armed = self.context.as_mut().and_then(|menu| menu.pressed.take());
                        if let Some(item) =
                            armed.filter(|item| ctx.hit(self.size, event.position) == Some(*item))
                        {
                            self.activate_context(ctx, item);
                        }
                    }
                    PointerEventKind::Press { button: 0x111, .. }
                        if !ctx
                            .bounds(self.size)
                            .is_some_and(|b| b.contains(event.position.0, event.position.1)) =>
                    {
                        self.open_context(self.layout().hit(event.position), event.position);
                    }
                    _ => {}
                }
                continue;
            }
            if self.wayland_drag.busy() {
                if matches!(event.kind,PointerEventKind::Leave{..}) {self.set_hover(None);}
                continue;
            }
            let layout = self.layout();
            let hit = if self.preview.is_some() && !self.details {
                layout.hit_quick_look(event.position, self.quicklook.as_ref())
            } else if self.more_open || self.preview.is_some() {
                layout.hit_overlay(event.position, self.more_open, self.preview.is_some())
            } else {
                layout.hit(event.position)
            };
            if self.video_playback.scrub.is_some() {
                match event.kind {
                    PointerEventKind::Motion { .. } | PointerEventKind::Enter { .. } => {
                        if let Some(value)=layout.video_seek_at(event.position,self.quicklook.as_ref(),true) {
                            self.update_video_scrub(value);
                        }
                    }
                    PointerEventKind::Release { button:0x110,.. } => {
                        if let Some(value)=layout.video_seek_at(event.position,self.quicklook.as_ref(),true) {
                            self.update_video_scrub(value);
                        }
                        self.finish_video_scrub();
                    }
                    PointerEventKind::Leave { .. } => self.cancel_video_scrub(),
                    _ => {}
                }
                continue;
            }
            if let (PointerEventKind::Press {button:0x110,..},Some(Hit::MediaSeek(value)))=(&event.kind,hit) {
                self.begin_video_scrub(value);
                continue;
            }
            match event.kind {
                PointerEventKind::Motion { .. } if self.drag_motion(hit, event.position) => {}
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                    self.set_hover(hit)
                }
                PointerEventKind::Leave { .. } => {
                    self.cancel_drop();
                    self.pressed = None;
                    self.pressed_entry = None;
                    self.blank_pressed = false;
                    self.set_hover(None)
                }
                PointerEventKind::Press { button: 0x111, .. }
                    if self.preview.is_none() && !self.more_open =>
                {
                    if self.drag_armed() {
                        self.cancel_drop();
                        continue;
                    }
                    self.open_context(hit, event.position);
                }
                PointerEventKind::Press {
                    button: 0x110,
                    serial,
                    ..
                } => {
                    self.arm_drop(hit, event.position, serial);
                    self.pressed = hit;
                    self.pressed_entry = if let Some(Hit::Entry(index)) = hit {
                        self.visible()
                            .get(index)
                            .map(|&model| ItemId(self.browser.entries[model].key.clone()))
                    } else {
                        None
                    };
                    self.blank_pressed = hit.is_none()
                        && self.preview.is_none()
                        && !self.more_open
                        && layout.contains_contents(event.position);
                    if hit == Some(Hit::Chrome(ChromeHit::Drag)) {
                        if let Some(seat) = &self.pointer_seat {
                            self.window.move_(seat, serial);
                        }
                    }
                }
                PointerEventKind::Release {
                    button: 0x110,
                    time,
                    ..
                } => {
                    if self.release_drop(hit,event.position) {
                        continue;
                    }
                    let blank = std::mem::take(&mut self.blank_pressed);
                    let pressed_entry = self.pressed_entry.take();
                    if self.pressed.take() == hit {
                        if let Some(hit) = hit {
                            if let Hit::Entry(index) = hit
                                && !pressed_entry.is_some_and(|key| {
                                    self.visible().get(index).is_some_and(|&model| {
                                        self.browser.entries[model].key == key.0
                                    })
                                })
                            {
                                continue;
                            }
                            self.action(hit, time);
                        } else if blank && layout.contains_contents(event.position) {
                            self.last_click = None;
                            self.clear_selection();
                        }
                    }
                }
                PointerEventKind::Axis { vertical,.. } if self.drag_armed() => { self.scroll_favorite_drag(event.position, if vertical.absolute!=0. {vertical.absolute}else{f64::from(vertical.discrete)*30.}); if layout.sidebar_contains(event.position)&&layout.sidebar_max_scroll()>0.{self.sidebar_state.show(std::time::Instant::now());self.dirty=true;} }
                PointerEventKind::Axis { vertical, .. }
                    if matches!(self.quicklook, Some(preview::PreviewContent::Archive(_))) =>
                {
                    if let Some(preview::PreviewContent::Archive(list)) = &mut self.quicklook {
                        let amount = if vertical.absolute != 0. {
                            vertical.absolute
                        } else {
                            f64::from(vertical.discrete)
                        };
                        if amount != 0. {
                            list.offset = list
                                .offset
                                .saturating_add_signed(if amount > 0. { 1 } else { -1 })
                                .min(list.lines.len().saturating_sub(1));
                            self.dirty = true;
                        }
                    }
                }
                PointerEventKind::Axis { vertical, .. }
                    if !self.more_open && self.preview.is_none() =>
                {
                    let amount = if vertical.absolute != 0. {
                        vertical.absolute
                    } else {
                        f64::from(vertical.discrete) * 30.
                    };
                    if layout.sidebar_contains(event.position)&&layout.sidebar_max_scroll()>0.{
                        self.sidebar_scroll=(layout.sidebar_scroll()+amount as f32).clamp(0.,layout.sidebar_max_scroll());
                        if amount!=0.{self.sidebar_state.show(std::time::Instant::now());}
                        self.dirty=true;
                    }else{self.set_scroll(self.scroll + amount as f32);}
                }
                _ => {}
            }
        }
    }
}
impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}
impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}
delegate_compositor!(App);
delegate_output!(App);
delegate_shm!(App);
delegate_seat!(App);
delegate_keyboard!(App);
delegate_pointer!(App);
delegate_xdg_shell!(App);
delegate_xdg_window!(App);
delegate_registry!(App);
