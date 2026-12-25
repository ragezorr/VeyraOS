mod battery_chart;
mod battery_history;
mod control_client;
mod dock_view;
mod display_arrangement;
mod hardware_data;
mod keyboard_view;
mod network_data;
mod notifications;
mod radio_dialog;
mod radio_view;
mod system_data;
mod system_view;
mod view;

use battery_history::HistoryPeriod;
use control_client::{ControlClient, ControlHit, ControlState, ControlTarget, DeviceDirection};
use radio_dialog::{Dialog, Purpose};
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
    io,
    os::fd::{AsFd, AsRawFd},
    time::{Duration, Instant},
};
use system_data::{Domain, OutputData, SystemSnapshot, Worker};
use veyra_ui::network_ipc::{BluetoothAction, RadioAction, WifiAction, wipe};
use veyra_ui::system_control_ipc::Interest;
use veyra_ui::theme;
use view::{Hit, Page, Theme};
use wayland_client::{
    Connection, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
};

const BASE: (u32, u32) = (764, 590);
const PROBE_INTERVAL: Duration = Duration::from_secs(30);
const MAX_HISTORY: usize = 64;

#[derive(Clone, Copy)]
struct CapturedControl {
    hit: ControlHit,
    generation: u64,
}

struct MonitorDrag {
    id:u32, start:(f64,f64), scale:f32, topology:u64,generation:u64,
    original:veyra_ui::display_ipc::DisplayLayout,
    proposed:Option<veyra_ui::display_ipc::DisplayLayout>,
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
    theme: Theme,
    theme_error: bool,
    dock_store: Option<veyra_ui::dock_preferences::Store>,
    dock_panel: dock_view::Panel,
    input_store: Option<veyra_ui::input_sources::Store>,
    input_panel: keyboard_view::Panel,
    notifications: notifications::Panel,
    page: Page,
    history: Vec<Page>,
    history_index: usize,
    query: String,
    search_focused: bool,
    search_select_all: bool,
    sidebar_scroll: f32,
    sidebar_scroll_remainder: f32,
    content_scroll: f32,
    system: SystemSnapshot,
    control: Option<ControlClient>,
    readonly_control: ControlState,
    captured_control: Option<CapturedControl>,
    slider_focus: Option<ControlTarget>,
    keyboard_slider: Option<(ControlTarget, Keysym)>,
    captured_radio: Option<(RadioAction, u64)>,
    display_selected:Option<u32>,
    monitor_drag:Option<MonitorDrag>,
    captured_display: Option<(veyra_ui::display_ipc::DisplayRequest,u64)>,
    radio_dialog: Option<Dialog>,
    battery_period: HistoryPeriod,
    sound_direction: DeviceDirection,
    keyboard_focused: bool,
    worker: Option<Worker>,
    probe_generation: Option<u64>,
    probe_domain: Option<Domain>,
    refreshed: [bool; 6],
    next_probe: Option<Instant>,
    entered_outputs: Vec<wl_output::WlOutput>,
    layout_trace_dirty: bool,
    focus: Option<Theme>,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    fonts: view::Fonts,
    size: (u32, u32),
    scale: u32,
    configured: bool,
    maximized: bool,
    window_active: bool,
    shift: bool,
    ctrl: bool,
    alt: bool,
    logo: bool,
    dirty: bool,
    exit: bool,
    announced: bool,
    trace: bool,
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Veyra Settings: {err}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let trace = std::env::var("VEYRA_SETTINGS_TRACE").as_deref() == Ok("1");
    // Validate/secure the private inherited FD before the Wayland connection
    // or any worker owns new descriptors.
    let control = match ControlClient::inherited(trace) {
        Ok(client) => client,
        Err(_) => {
            if trace {
                println!("settings control unavailable: invalid inherited channel");
            }
            None
        }
    };
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<App>(&conn)?;
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh)?;
    let shell = XdgShell::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;
    let fonts = view::Fonts::load()?;
    let create_window = || {
        let window = shell.create_window(
            compositor.create_surface(&qh),
            WindowDecorations::RequestClient,
            &qh,
        );
        window.set_title("Veyra Settings");
        window.set_app_id("local.veyra.Settings");
        window.set_min_size(Some((380, 300)));
        window
    };
    let window = create_window();
    let lifecycle = veyra_ui::native_lifecycle::Lifecycle::inherited()?;
    let pool = SlotPool::new((BASE.0 * BASE.1 * 4) as usize, &shm)?;
    let (initial_theme, theme_error) = match theme::load() {
        Ok(choice) => (choice.unwrap_or(Theme::Auto), false),
        Err(err) => {
            eprintln!("Veyra Settings: cannot read session theme: {err}");
            (Theme::Auto, true)
        }
    };
    let (dock_store, dock_panel) = match veyra_ui::dock_preferences::Store::from_env() {
        Ok(Some(store)) => {
            let panel = match store.load() {
                Ok(prefs) => dock_view::Panel {
                    prefs,
                    available: true,
                    ..Default::default()
                },
                Err(err) => {
                    eprintln!("Veyra Settings: cannot read Dock preferences: {err}");
                    dock_view::Panel {
                        failed: true,
                        ..Default::default()
                    }
                }
            };
            (Some(store), panel)
        }
        Ok(None) => (None, dock_view::Panel::default()),
        Err(err) => {
            eprintln!("Veyra Settings: Dock preference store unavailable: {err}");
            (
                None,
                dock_view::Panel {
                    failed: true,
                    ..Default::default()
                },
            )
        }
    };
    let (input_store, input_panel) = match veyra_ui::input_sources::Store::from_env() {
        Ok(Some(store)) => {
            let panel = match store.load() {
                Ok(prefs) => {
                    let mut p = keyboard_view::Panel {
                        prefs,
                        available: true,
                        ..Default::default()
                    };
                    p.reconcile();
                    p
                }
                Err(err) => {
                    eprintln!("Veyra Settings: cannot read input sources: {err}");
                    keyboard_view::Panel {
                        failed: true,
                        ..Default::default()
                    }
                }
            };
            (Some(store), panel)
        }
        Ok(None) => (None, keyboard_view::Panel::default()),
        Err(err) => {
            eprintln!("Veyra Settings: input sources store unavailable: {err}");
            (
                None,
                keyboard_view::Panel {
                    failed: true,
                    ..Default::default()
                },
            )
        }
    };
    let page = std::env::var("VEYRA_SETTINGS_PAGE")
        .ok()
        .as_deref()
        .and_then(Page::from_name)
        .unwrap_or(Page::General);
    let worker = Worker::start(trace).ok();
    let mut notifications = match veyra_ui::notification_prefs::Session::from_env() {
        Ok(session) => notifications::Panel {
            session,
            ..Default::default()
        },
        Err(_) => notifications::Panel {
            failed: true,
            ..Default::default()
        },
    };
    if page == Page::Notifications {
        notifications.refresh();
    }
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
        theme: initial_theme,
        theme_error,
        dock_store,
        dock_panel,
        input_store,
        input_panel,
        notifications,
        page,
        history: vec![page],
        history_index: 0,
        query: String::new(),
        search_focused: false,
        search_select_all: false,
        sidebar_scroll: 0.,
        sidebar_scroll_remainder: 0.,
        content_scroll: 0.,
        system: Default::default(),
        control,
        readonly_control: ControlState::default(),
        captured_control: None,
        slider_focus: None,
        keyboard_slider: None,
        captured_radio: None,
        display_selected:None,monitor_drag:None,
        captured_display: None,
        radio_dialog: None,
        battery_period: HistoryPeriod::Day,
        sound_direction: DeviceDirection::Output,
        keyboard_focused: false,
        worker,
        probe_generation: None,
        probe_domain: None,
        refreshed: [false; 6],
        next_probe: None,
        entered_outputs: Vec::new(),
        layout_trace_dirty: true,
        focus: None,
        hover: None,
        pressed: None,
        fonts,
        size: BASE,
        scale: 1,
        configured: false,
        maximized: false,
        window_active: false,
        shift: false,
        ctrl: false,
        alt: false,
        logo: false,
        dirty: false,
        exit: false,
        announced: false,
        trace,
    };
    app.window.commit();
    app.trace_page();
    if app.notification_page() && app.trace {
        println!("notifications=overview");
    }
    app.request_probe();
    while !app.exit {
        // Receive a newly authoritative generation before consuming a click
        // that may otherwise target stale, previously painted geometry.
        app.drain_control(false);
        queue.dispatch_pending(&mut app)?;
        if app.lifecycle.take_close() {
            app.configured = false;
            app.window_active = false;
            app.maximized = false;
            app.hover = None;
            app.pressed = None;
            app.keyboard_focused = false;
            app.ctrl = false;
            app.alt = false;
            app.logo = false;
            app.shift = false;
            app.entered_outputs.clear();
            app.search_focused = false;
            app.search_select_all = false;
            app.next_probe = None;
            app.cancel_control_capture("close-window");
            if let Some(worker) = &app.worker {
                worker.cancel_pending();
            }
            app.sync_control_interest();
            app.window = create_window();
            app.configured = false;
            app.dirty = false;
            eprintln!("native lifecycle window closed app=settings");
        }
        if let Some(command) = app.lifecycle.command()? {
            use veyra_ui::native_lifecycle::Command;
            match command {
                Command::Quit => app.exit = true,
                Command::PrepareSessionQuit(token) => app
                    .lifecycle
                    .answer_session_quit(token, veyra_ui::native_lifecycle::QuitAnswer::Ready),
                Command::CommitSessionQuit(token) => {
                    if app.lifecycle.commit_session_quit(token) {
                        app.exit = true;
                    }
                }
                Command::CancelSessionQuit(token) => app.lifecycle.cancel_session_quit(token),
                Command::Keyboard => {
                    let reopened = app.lifecycle.reopen();
                    app.open_page(Page::Keyboard);
                    app.reload_inputs();
                    if reopened {
                        app.window.commit();
                        app.request_probe();
                        eprintln!("native lifecycle window reopened app=settings");
                    }
                    if app.trace {
                        println!("settings deep-link page=keyboard");
                    }
                }
                Command::Open => {
                    if app.lifecycle.reopen() {
                        app.window.commit();
                        app.request_probe();
                        eprintln!("native lifecycle window reopened app=settings");
                    }
                }
                _ => (),
            }
        }
        app.drain_worker();
        app.drain_control(true);
        app.tick_probe();
        if app.configured && app.dirty && !app.exit {
            app.draw()?;
        }
        if app.exit {
            break;
        }
        // An eventfd result or the next bounded active-page refresh can wake
        // the UI independently of Wayland events. No periodic idle polling.
        let mut wants_write = false;
        if let Err(err) = queue.flush() {
            if matches!(&err,wayland_client::backend::WaylandError::Io(e) if e.kind()==io::ErrorKind::WouldBlock)
            {
                wants_write = true;
            } else {
                return Err(err.into());
            }
        }
        let Some(read_guard) = queue.prepare_read() else {
            continue;
        };
        let mut fds = [
            libc::pollfd {
                fd: conn.as_fd().as_raw_fd(),
                events: libc::POLLIN | if wants_write { libc::POLLOUT } else { 0 },
                revents: 0,
            },
            libc::pollfd {
                fd: app.worker.as_ref().map_or(-1, Worker::fd),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: app.control.as_ref().map_or(-1, ControlClient::fd),
                events: app.control.as_ref().map_or(0, ControlClient::events),
                revents: 0,
            },
            libc::pollfd {
                fd: app.lifecycle.fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let timeout = app.poll_timeout();
        // SAFETY: initialized pollfds, timeout is bounded or -1.
        let polled = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
        if polled < 0 {
            drop(read_guard);
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            } else {
                return Err(err.into());
            }
        }
        if fds[0].revents & (libc::POLLIN | libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            if let Err(err) = read_guard.read() {
                if !matches!(&err,wayland_client::backend::WaylandError::Io(e) if e.kind()==io::ErrorKind::WouldBlock)
                {
                    return Err(err.into());
                }
            }
        } else {
            drop(read_guard);
        }
        if fds[2].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            app.control_transport_failed();
        }
    }
    app.sync_control_interest();
    Ok(())
}

impl App {
    fn close_window(&mut self) {
        if !self.lifecycle.request_close() {
            self.exit = true;
        }
    }

    fn notification_page(&self) -> bool {
        self.page == Page::Notifications
    }
    fn layout(&self) -> view::Layout {
        view::Layout::new(self.size.0, self.size.1)
    }
    fn scene(&self) -> view::Scene<'_> {
        let mut dock = self.dock_panel;
        // A dragged slider previews locally, then persists exactly once on release.
        if let Some(Hit::Dock(action)) = self
            .pressed
            .filter(|hit| matches!(hit, Hit::Dock(action) if action.field.range().is_some()))
        {
            dock.prefs = action.apply(dock.prefs);
        }
        view::Scene {
            display_selected:self.display_selected,display_preview:self.monitor_drag.as_ref().and_then(|d|d.proposed),
            dock,
            keyboard: self.input_panel.clone(),
            page: self.page,
            query: &self.query,
            search_focused: self.search_focused,
            can_back: self.history_index > 0,
            can_forward: self.history_index + 1 < self.history.len(),
            sidebar_scroll: self.sidebar_scroll,
            content_scroll: self.content_scroll,
            system: &self.system,
            control: self.control_state(),
            sound_direction: self.sound_direction,
            slider_focus: self.slider_focus,
            radio_dialog: self.radio_dialog.as_ref().map(|dialog| &dialog.view),
            battery_period: self.battery_period,
            panel: self.notification_page().then_some(&self.notifications),
            theme: self.theme,
            focus: self.focus,
            hover: self.hover,
            theme_error: self.theme_error,
            window_active: self.window_active,
            maximized: self.maximized,
        }
    }
    fn trace_page(&self) {
        if self.trace {
            println!(
                "settings page={} back={} forward={}",
                self.page.name(),
                self.history_index,
                self.history.len().saturating_sub(self.history_index + 1)
            );
        }
    }
    fn trace_layout(&self) {
        if !self.trace {
            return;
        }
        let layout = self.layout();
        let bounds = |r: veyra_ui::Box2| {
            format!(
                "{},{} {}x{}",
                r.x.round() as i32,
                r.y.round() as i32,
                r.w.round() as i32,
                r.h.round() as i32
            )
        };
        for (page, r) in layout.page_bounds(&self.query, self.sidebar_scroll) {
            println!("settings row page={} rect={}", page.name(), bounds(r));
        }
        for (hit, r) in layout.control_bounds(&self.scene()) {
            match hit {
                Hit::Control(action) => {
                    if let ControlHit::Device(direction, key) = action {
                        if let Some(index) = self
                            .control_state()
                            .endpoint(direction)
                            .devices
                            .iter()
                            .position(|device| device.token == key)
                        {
                            println!(
                                "settings control row kind={} index={index} rect={}",
                                action.name(),
                                bounds(r)
                            );
                        }
                    } else {
                        println!(
                            "settings control row kind={} rect={}",
                            action.name(),
                            bounds(r)
                        );
                    }
                }
                Hit::SoundDirection(direction) => println!(
                    "settings control row kind={} rect={}",
                    match direction {
                        DeviceDirection::Output => "direction-output",
                        DeviceDirection::Input => "direction-input",
                    },
                    bounds(r)
                ),
                Hit::Display(action) => {
                    let kind=match action {
                        veyra_ui::display_ipc::DisplayRequest::Apply{..}=>"display-apply",
                        veyra_ui::display_ipc::DisplayRequest::ApplyLayout{..}=>"display-layout",
                        veyra_ui::display_ipc::DisplayRequest::Keep{..}=>"display-keep",
                        veyra_ui::display_ipc::DisplayRequest::Revert{..}=>"display-revert",
                    };
                    if let veyra_ui::display_ipc::DisplayRequest::Apply{config,..}=action {
                        println!("settings display row kind={kind} mode={} scale={} rect={}",config.mode,config.scale_percent,bounds(r));
                    } else if let veyra_ui::display_ipc::DisplayRequest::ApplyLayout{layout,..}=action {
                        let placements=layout.entries().map(|p| format!("{}:{}:{}:{}:{}",p.config.output,p.config.mode,p.config.scale_percent,p.x,p.y)).collect::<Vec<_>>().join(",");
                        println!("settings display row kind={kind} primary={} extended={} placements={placements} rect={}",layout.primary,layout.extended,bounds(r));
                    } else {println!("settings display row kind={kind} rect={}",bounds(r));}
                }
                Hit::DisplayMonitor(id) => println!("settings display monitor id={id} rect={}",bounds(r)),
                Hit::DisplaySelect(id) => println!("settings display select id={id} rect={}",bounds(r)),
                Hit::Radio(action) => {
                    let index = match action {
                        RadioAction::Wifi(WifiAction::Join(key)) => self
                            .control_state()
                            .radio
                            .wifi
                            .networks
                            .as_ref()
                            .and_then(|rows| rows.iter().position(|n| n.key == key)),
                        RadioAction::Bluetooth(
                            BluetoothAction::Pair(key)
                            | BluetoothAction::Connect(key)
                            | BluetoothAction::Disconnect(key),
                        ) => self
                            .control_state()
                            .radio
                            .bluetooth
                            .devices
                            .as_ref()
                            .and_then(|rows| rows.iter().position(|d| d.key == key)),
                        _ => None,
                    };
                    if let Some(index) = index {
                        println!(
                            "settings radio row kind={} index={index} rect={}",
                            action.name(),
                            bounds(r)
                        );
                    } else {
                        println!(
                            "settings radio row kind={} rect={}",
                            action.name(),
                            bounds(r)
                        );
                    }
                }
                Hit::RadioDialogSubmit | Hit::RadioDialogCancel | Hit::RadioSecretField | Hit::RadioRemember => {
                    println!(
                        "settings radio row kind={} rect={}",
                        match hit {
                            Hit::RadioDialogSubmit => "dialog-submit",
                            Hit::RadioDialogCancel => "dialog-cancel",
                            Hit::RadioRemember => "remember-network",
                            _ => "secret-field",
                        },
                        bounds(r)
                    )
                }
                Hit::Keyboard(action) => println!(
                    "settings keyboard control action={} rect={}",
                    action.name(),
                    bounds(r)
                ),
                Hit::Dock(action) => println!(
                    "settings dock row field={} rect={}",
                    action.field.name(),
                    bounds(r)
                ),
                Hit::Page(page) => {
                    println!("settings link page={} rect={}", page.name(), bounds(r))
                }
                Hit::BatteryPeriod(period) => println!(
                    "settings battery row period={} rect={}",
                    if period == HistoryPeriod::Day {
                        "day"
                    } else {
                        "ten-days"
                    },
                    bounds(r)
                ),
                _ => {}
            }
        }
        if self.page == Page::Battery {
            let series = match self.battery_period {
                HistoryPeriod::Day => &self.system.battery_history.charge_24h,
                HistoryPeriod::TenDays => &self.system.battery_history.charge_10d,
            };
            println!(
                "settings battery history period={} start={} end={} samples={} status={:?} source={:?}",
                if self.battery_period == HistoryPeriod::Day {
                    "day"
                } else {
                    "ten-days"
                },
                series.start,
                series.end,
                series.points.len(),
                series.status,
                series.source
            );
        }
        println!("settings search rect={}", bounds(layout.search_bounds()));
        let [back, forward] = layout.history_bounds();
        println!(
            "settings history back={} forward={}",
            bounds(back),
            bounds(forward)
        );
        println!(
            "settings scroll sidebar={} content={}",
            self.sidebar_scroll.round() as i32,
            if self.notification_page() {
                self.notifications.scroll.round() as i32
            } else {
                self.content_scroll.round() as i32
            }
        );
    }
    fn open_page(&mut self, page: Page) {
        if self.page == page {
            self.clear_search();
            return;
        }
        self.history.truncate(self.history_index + 1);
        if self.history.len() >= MAX_HISTORY {
            self.history.remove(0);
        }
        self.history.push(page);
        self.history_index = self.history.len() - 1;
        self.apply_page(page);
    }
    fn history_step(&mut self, forward: bool) {
        if !forward && self.notification_page() && self.notifications.app.is_some() {
            self.notify_action(notifications::Action::Back);
            return;
        }
        let next = if forward {
            self.history_index.checked_add(1)
        } else {
            self.history_index.checked_sub(1)
        };
        if let Some(next) = next.filter(|index| *index < self.history.len()) {
            self.history_index = next;
            self.apply_page(self.history[next]);
        }
    }
    fn apply_page(&mut self, page: Page) {
        self.cancel_control_capture("page");
        self.slider_focus = None;
        self.radio_dialog = None;
        self.page = page;
        self.dock_panel.focus = None;
        self.input_panel.focus = None;
        self.input_panel.adding = false;
        self.input_panel.candidate = None;
        if page.is_keyboard() {
            self.reload_inputs();
        }
        if page == Page::Dock {
            self.reload_dock();
        }
        self.notifications.back();
        if self.notification_page() {
            self.notifications.refresh();
            if self.trace {
                println!("notifications=overview");
            }
        }
        self.query.clear();
        self.search_focused = false;
        self.search_select_all = false;
        self.content_scroll = 0.;
        self.ensure_page_visible();
        self.focus = None;
        self.pressed = None;
        self.hover = None;
        self.layout_trace_dirty = true;
        self.trace_page();
        self.request_probe();
        self.dirty = true;
    }
    fn request_probe(&mut self) {
        let domain = Domain::for_page(self.page);
        self.sync_control_interest();
        if self.broker_page() {
            // This inherited channel is the single authoritative Sound/
            // Display source, even if it subsequently disconnects.
            if let Some(worker) = &self.worker {
                worker.cancel_pending();
            }
            self.probe_domain = domain;
            self.probe_generation = None;
            self.next_probe = None;
            self.update_control_hardware();
            self.dirty = true;
            return;
        }
        if domain == self.probe_domain && self.system.loading {
            return;
        }
        self.probe_domain = domain;
        self.probe_generation = None;
        self.system.loading = false;
        self.system.refreshed = domain.is_some_and(|domain| self.refreshed[domain.index()]);
        if let Some(worker) = &mut self.worker {
            if let Some(domain) = domain {
                let generation = worker.request(domain);
                self.probe_generation = Some(generation);
                self.system.loading = true;
                if self.trace {
                    println!(
                        "settings probe request domain={} generation={generation}",
                        domain.name()
                    );
                }
            } else {
                worker.cancel_pending();
            }
        }
        self.schedule_probe();
        self.dirty = true;
    }
    fn schedule_probe(&mut self) {
        self.next_probe = (self.window_active
            && !self.broker_page()
            && self.worker.is_some()
            && self.probe_domain.is_some_and(Domain::dynamic))
        .then(|| Instant::now() + PROBE_INTERVAL);
    }
    fn tick_probe(&mut self) {
        if self
            .next_probe
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.next_probe = None;
            self.request_probe();
            if self.next_probe.is_none() {
                self.schedule_probe();
            }
        }
    }
    fn poll_timeout(&self) -> i32 {
        self.next_probe
            .into_iter()
            .chain(self.control.as_ref().and_then(ControlClient::deadline))
            .min()
            .map_or(-1, |deadline| {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    0
                } else {
                    left.as_millis().saturating_add(1).min(i32::MAX as u128) as i32
                }
            })
    }

    fn control_state(&self) -> &ControlState {
        self.control
            .as_ref()
            .map_or(&self.readonly_control, ControlClient::state)
    }

    fn broker_page(&self) -> bool {
        self.control.is_some()
            && matches!(
                self.page,
                Page::Sound | Page::Display | Page::Wifi | Page::Bluetooth
            )
    }

    fn desired_interest(&self) -> Interest {
        if self.exit || !self.configured || !self.window_active || !self.keyboard_focused {
            return Interest::None;
        }
        match self.page {
            Page::Sound => Interest::Sound,
            Page::Display => Interest::Display,
            Page::Wifi => Interest::Wifi,
            Page::Bluetooth => Interest::Bluetooth,
            _ => Interest::None,
        }
    }

    fn sync_control_interest(&mut self) {
        let wanted = self.desired_interest();
        if wanted == Interest::None {
            self.slider_focus = None;
            self.radio_dialog = None;
            self.pressed = None;
        }
        if self
            .control
            .as_mut()
            .is_some_and(|control| control.set_interest(wanted))
        {
            self.cancel_control_capture("interest");
            if self.broker_page() {
                self.update_control_hardware();
                self.layout_trace_dirty = true;
                self.dirty = true;
            }
        }
    }

    fn update_control_hardware(&mut self) {
        if let Some(control) = &self.control {
            control.write_hardware(&mut self.system.hardware);
            if self.broker_page() {
                self.system.loading = control.loading();
                self.system.refreshed = control.has_snapshot();
            }
        }
    }

    fn control_transport_failed(&mut self) {
        if self
            .control
            .as_mut()
            .is_some_and(ControlClient::transport_failed)
        {
            self.cancel_control_capture("transport");
            self.radio_dialog = None;
            self.update_control_hardware();
            if self.broker_page() {
                self.layout_trace_dirty = true;
                self.dirty = true;
            }
        }
    }

    fn drain_control(&mut self, after_input: bool) {
        let Some(control) = self.control.as_mut() else {
            return;
        };
        let before = (
            control.state().connected,
            control.state().busy,
            control.state().failed,
            control.loading(),
            control.has_snapshot(),
        );
        let prior_trial=control.state().display.trial.as_ref().map(|t|t.token);
        let received = control.drain();
        control.flush();
        let expired = control.tick(Instant::now());
        let pumped = after_input && control.pump_slider(Instant::now());
        let after = (
            control.state().connected,
            control.state().busy,
            control.state().failed,
            control.loading(),
            control.has_snapshot(),
        );
        if received || expired || pumped || before != after {
            // New authoritative samples invalidate one-shot press tokens,
            // NOT the matching live slider lease or its latest proposal.
            if self
                .captured_control
                .is_some_and(|capture| match capture.hit {
                    ControlHit::Slider(target, _) => !control.slider_tracking(target),
                    _ => received || expired,
                })
            {
                self.captured_control = None;
            }
            if self
                .keyboard_slider
                .is_some_and(|(target, _)| !control.slider_tracking(target))
            {
                self.keyboard_slider = None;
            }
            if received || expired {
                self.captured_radio = None;
                self.captured_display = None;
                if self.monitor_drag.as_ref().is_some_and(|d|control.state().display.trial.is_some()
                    || control.state().display.catalog.as_ref().is_none_or(|c|!c.writable||c.topology!=d.topology||c.layout.is_none_or(|l|!display_arrangement::same_layout(l,d.original)))) {
                    self.monitor_drag=None;
                }
                self.pressed = None;
            }
            let new_trial=control.state().display.trial.as_ref().map(|t|t.token);
            if self.page == Page::Display && new_trial.is_some() && prior_trial != new_trial {
                self.content_scroll=0.;
            }
            self.sync_radio_dialog();
            self.update_control_hardware();
            if self.broker_page() {
                self.clamp_scroll();
                self.hover = None;
                self.layout_trace_dirty = true;
                self.dirty = true;
            }
        }
    }

    fn refresh_current(&mut self) {
        if self.page.is_keyboard() {
            self.reload_inputs();
            return;
        }
        if self.page == Page::Dock {
            self.reload_dock();
            return;
        }
        if self.broker_page() {
            self.cancel_control_capture("refresh");
            self.sync_control_interest();
            if self.control.as_mut().is_some_and(ControlClient::refresh) {
                self.update_control_hardware();
                self.layout_trace_dirty = true;
                self.dirty = true;
            }
        } else {
            self.request_probe();
        }
    }

    fn cancel_control_capture(&mut self, reason: &'static str) {
        let had = self.captured_control.take().is_some()
            | self.captured_radio.take().is_some()
            | self.captured_display.take().is_some()
            | self.monitor_drag.take().is_some()
            | self.keyboard_slider.take().is_some();
        let drag = self
            .control
            .as_mut()
            .is_some_and(|control| control.cancel_slider(reason));
        if had || drag {
            self.layout_trace_dirty = true;
            self.dirty = true;
        }
    }
    // Leaving the surface or clicking another spot *after release* does not
    // revoke an already-authorized final level. Focus/page/resize still do.
    fn cancel_active_pointer(&mut self, reason: &'static str) {
        if self.captured_control.is_some()
            || self.captured_radio.is_some()
            || self.captured_display.is_some()
            || self.monitor_drag.is_some()
            || self.keyboard_slider.is_some()
        {
            self.cancel_control_capture(reason);
        }
    }

    fn sync_radio_dialog(&mut self) {
        let Some(control) = self.control.as_ref() else {
            self.radio_dialog = None;
            return;
        };
        if self.desired_interest() == Interest::None {
            self.radio_dialog = None;
            return;
        }
        if let Some((prompt, generation)) = control.pairing_prompt() {
            if self.radio_dialog.as_ref().is_some_and(|d| {
                d.purpose == Purpose::Pair(prompt.token) && d.generation == generation
            }) {
                return;
            }
            self.radio_dialog = Dialog::prompt(prompt, generation, &control.state().radio);
            if self.trace && self.radio_dialog.is_some() {
                println!("settings radio dialog type=pair generation={generation}");
            }
        } else if self.radio_dialog.as_ref().is_some_and(|d| {
            matches!(d.purpose, Purpose::Pair(_))
                || control.ready_generation() != Some(d.generation)
        }) {
            self.radio_dialog = None;
        }
    }
    fn select_monitor(&mut self,id:u32) {
        self.display_selected=Some(id);
        self.dirty=true;self.layout_trace_dirty=true;
    }
    fn begin_monitor(&mut self,id:u32,point:(f64,f64)) {
        self.cancel_control_capture("monitor-select");
        self.select_monitor(id);
        let Some(control)=self.control.as_ref() else{return;};
        let Some(c)=control.state().display.catalog.as_ref().filter(|c|c.writable) else{return;};
        let Some(l)=c.layout.filter(|l|l.extended) else{return;};
        let Some(generation)=control.ready_generation() else{return;};
        let (scale,_)=display_arrangement::diagram(c,l,self.layout().content_width());
        if scale>0. {
            self.monitor_drag=Some(MonitorDrag{id,start:point,scale,topology:c.topology,generation,original:l,proposed:None});
        }
    }
    fn drag_monitor(&mut self,point:(f64,f64)) {
        let Some(d)=self.monitor_drag.as_mut() else{return;};
        let Some(c)=self.control.as_ref().and_then(|ctrl|ctrl.state().display.catalog.as_ref()) else{return;};
        if c.topology!=d.topology || c.layout.is_none_or(|l|!display_arrangement::same_layout(l,d.original)) {self.monitor_drag=None;return;}
        let dx=point.0-d.start.0;let dy=point.1-d.start.1;
        if dx.abs()+dy.abs()<4. {d.proposed=None;}
        else if let Some(p)=display_arrangement::placements(d.original).find(|p|p.config.output==d.id) {
            let x=p.x+(dx/f64::from(d.scale)).round().clamp(-32768.,32768.) as i32;
            let y=p.y+(dy/f64::from(d.scale)).round().clamp(-32768.,32768.) as i32;
            d.proposed=display_arrangement::snap(c,d.original,d.id,x,y).filter(|l|*l!=d.original);
        }
        self.dirty=true;self.layout_trace_dirty=true;
    }
    fn finish_monitor(&mut self,point:(f64,f64))->bool {
        if self.monitor_drag.is_none(){return false;}
        self.drag_monitor(point);
        if let Some(d)=self.monitor_drag.take(){
            if let Some(layout)=d.proposed {
                let request=veyra_ui::display_ipc::DisplayRequest::ApplyLayout{topology:d.topology,layout};
                if let Some(control)=self.control.as_mut(){
                    if let Some(generation)=control.display_ready_generation(request){
                        // Identical catalog may be periodically re-published.
                        // Recheck the actually presented generation and full baseline.
                        if generation>=d.generation {control.commit_display(request,generation);}
                    }
                }
            }
        }
        self.dirty=true;self.layout_trace_dirty=true;true
    }
    fn begin_display(&mut self,action: veyra_ui::display_ipc::DisplayRequest) {
        self.cancel_control_capture("interaction-changed");
        if self.radio_dialog.is_some() || self.desired_interest()!=Interest::Display {return;}
        if let Some(control)=self.control.as_ref()
            && let Some(generation)=control.display_ready_generation(action) {
            self.captured_display=Some((action,generation));
        }
    }
    fn release_display(&mut self,hit:Option<Hit>)->bool {
        let Some((action,generation))=self.captured_display.take() else{return false;};
        if hit != Some(Hit::Display(action)) || self.desired_interest()!=Interest::Display {return true;}
        if self.control.as_mut().is_some_and(|c|c.commit_display(action,generation)) {
            self.layout_trace_dirty=true;
            self.dirty=true;
        }
        true
    }
    fn begin_radio(&mut self, action: RadioAction) {
        self.cancel_control_capture("interaction-changed");
        if self.radio_dialog.is_some() || self.desired_interest() == Interest::None {
            return;
        }
        if let Some(control) = self.control.as_ref()
            && control.state().can_radio(action)
            && let Some(generation) = control.ready_generation()
        {
            self.captured_radio = Some((action, generation));
        }
    }
    fn release_radio(&mut self, hit: Option<Hit>) -> bool {
        let Some((action, generation)) = self.captured_radio.take() else {
            return false;
        };
        if hit != Some(Hit::Radio(action)) || self.desired_interest() == Interest::None {
            return true;
        }
        let Some(control) = self.control.as_mut() else {
            return true;
        };
        if control.ready_generation() != Some(generation) || !control.state().can_radio(action) {
            return true;
        }
        if let Some(dialog) = Dialog::action(action, generation, &control.state().radio) {
            if self.trace {
                println!(
                    "settings radio dialog type={} generation={generation}",
                    action.name()
                );
            }
            self.radio_dialog = Some(dialog);
        } else {
            // A missing required dialog is not authority to bypass it.
            let needs_dialog = action.requires_confirmation(&control.state().radio)
                || action.requires_secret(&control.state().radio);
            if !needs_dialog {
                control.commit_radio(action, false, None, generation);
            }
        }
        self.layout_trace_dirty = true;
        self.dirty = true;
        true
    }
    fn complete_dialog(&mut self, accepted: bool) {
        if accepted
            && !self
                .radio_dialog
                .as_ref()
                .is_some_and(|d| d.view.can_submit)
        {
            return;
        }
        let Some(mut dialog) = self.radio_dialog.take() else {
            return;
        };
        if self.desired_interest() != Interest::None {
            if let Some(control) = self.control.as_mut() {
                match dialog.purpose {
                    Purpose::Action(action) if accepted => {
                        let action=dialog.submission_action(action);
                        let secret = dialog.take_secret();
                        control.commit_radio(action, true, secret, dialog.generation);
                    }
                    Purpose::Pair(_) => {
                        if let Some(response) = dialog.response(accepted) {
                            control.reply_pair(response, dialog.generation);
                        }
                    }
                    _ => {}
                }
            }
        }
        self.pressed = None;
        self.hover = None;
        self.layout_trace_dirty = true;
        self.dirty = true;
    }
    fn dialog_key(&mut self, mut event: KeyEvent) {
        // Consume all keyboard dispatch here, including shortcuts. No
        // plaintext from the secret field can reach search or trace.
        match event.keysym {
            Keysym::Escape => self.complete_dialog(false),
            Keysym::Return | Keysym::KP_Enter => self.complete_dialog(true),
            Keysym::Tab|Keysym::ISO_Left_Tab if self.radio_dialog.as_ref().is_some_and(|d|d.view.remember.is_some())=>{
                if let Some(d)=self.radio_dialog.as_mut(){d.remember_focus(!d.view.remember_focused);}
            }
            Keysym::space if self.radio_dialog.as_ref().is_some_and(|d|d.view.remember_focused)=>{
                if let Some(d)=self.radio_dialog.as_mut(){d.toggle_remember();}
            }
            Keysym::BackSpace => {
                if let Some(dialog) = self.radio_dialog.as_mut() {
                    dialog.backspace();
                }
            }
            Keysym::Delete => {
                if let Some(dialog) = self.radio_dialog.as_mut() {
                    dialog.clear();
                }
            }
            Keysym::a | Keysym::A if self.ctrl => {
                if let Some(dialog) = self.radio_dialog.as_mut() {
                    dialog.clear();
                }
            }
            _ => {
                if !self.ctrl
                    && !self.alt
                    && !self.logo
                    && let Some(text) = event.utf8.as_deref()
                    && let Some(dialog) = self.radio_dialog.as_mut()
                {
                    dialog.input(text);
                }
            }
        }
        if let Some(text) = &mut event.utf8 {
            // SAFETY: owned UTF-8 string; zero bytes remain valid UTF-8.
            wipe(unsafe { text.as_mut_vec() });
        }
        self.layout_trace_dirty = true;
        self.dirty = true;
    }

    fn begin_control(&mut self, hit: ControlHit) {
        self.cancel_active_pointer("new-gesture");
        if self.desired_interest() == Interest::None {
            return;
        }
        let Some(control) = self.control.as_mut() else {
            return;
        };
        let Some(generation) = control.ready_generation() else {
            return;
        };
        if let ControlHit::Slider(target, value) = hit {
            if !control.begin_slider(target, value, generation) {
                self.dirty = true;
                return;
            }
            self.slider_focus = Some(target);
        } else {
            self.slider_focus = None;
        }
        self.captured_control = Some(CapturedControl { hit, generation });
        self.layout_trace_dirty = true;
        self.dirty = true;
    }

    fn update_control_drag(&mut self, point: (f64, f64)) {
        let Some(CapturedControl {
            hit: ControlHit::Slider(target, _),
            ..
        }) = self.captured_control
        else {
            return;
        };
        if !self
            .control
            .as_ref()
            .is_some_and(|control| control.slider_tracking(target))
        {
            self.cancel_control_capture("lease-revoked");
            return;
        }
        let Some(value) = self.layout().control_value(&self.scene(), target, point) else {
            self.cancel_control_capture("cross-row");
            return;
        };
        if self
            .control
            .as_mut()
            .is_some_and(|control| control.update_slider(target, value))
        {
            self.dirty = true;
        }
    }

    fn release_control(&mut self, point: (f64, f64), hit: Option<Hit>) -> bool {
        let Some(capture) = self.captured_control.take() else {
            return false;
        };
        let actual = match capture.hit {
            ControlHit::Slider(target, _) => self
                .layout()
                .control_value(&self.scene(), target, point)
                .map(|value| ControlHit::Slider(target, value)),
            _ => (hit == Some(Hit::Control(capture.hit))).then_some(capture.hit),
        };
        let allowed = self.desired_interest() != Interest::None;
        if let Some(control) = self.control.as_mut() {
            match actual {
                Some(ControlHit::Slider(target, value)) if allowed => {
                    if !control.end_slider(target, value) {
                        control.cancel_slider("invalid-release");
                    }
                }
                Some(actual) if allowed => {
                    control.commit(actual, capture.generation);
                }
                _ => {
                    control.cancel_slider("invalid-release");
                }
            }
        }
        self.layout_trace_dirty = true;
        self.update_control_hardware();
        self.dirty = true;
        true
    }

    /// Explicit pointer/Tab focus only. V41 native HTML range uses step=1;
    /// real macOS focused-slider exact increments are not evidenced.
    fn slider_key(&mut self, symbol: Keysym) -> bool {
        if !matches!(self.page, Page::Sound | Page::Display)
            || self.desired_interest() == Interest::None
        {
            return false;
        }
        if symbol == Keysym::Escape
            && (self.keyboard_slider.is_some()
                || self
                    .captured_control
                    .is_some_and(|c| matches!(c.hit, ControlHit::Slider(..))))
        {
            self.cancel_control_capture("escape");
            return true;
        }
        if self.ctrl || self.alt || self.logo {
            return false;
        }
        if matches!(symbol, Keysym::Tab | Keysym::ISO_Left_Tab) {
            self.cancel_active_pointer("keyboard-focus");
            let visible = self
                .layout()
                .control_bounds(&self.scene())
                .into_iter()
                .find_map(|(hit, _)| {
                    if let Hit::Control(ControlHit::Slider(target, _)) = hit {
                        Some(target)
                    } else {
                        None
                    }
                });
            self.slider_focus = if self.slider_focus == visible {
                None
            } else {
                visible
            };
            return true;
        }
        if !matches!(
            symbol,
            Keysym::Left
                | Keysym::Right
                | Keysym::Down
                | Keysym::Up
                | Keysym::Home
                | Keysym::End
                | Keysym::Page_Up
                | Keysym::Page_Down
        ) {
            return false;
        }
        let Some(target) = self.slider_focus else {
            return false;
        };
        if self.captured_control.is_some() {
            return true;
        }
        let Some(control) = self.control.as_mut() else {
            return true;
        };
        let Some(value) = control.slider_value(target) else {
            return true;
        };
        let value = match symbol {
            Keysym::Left | Keysym::Down => value.saturating_sub(1),
            Keysym::Right | Keysym::Up => value.saturating_add(1),
            Keysym::Home => 0,
            Keysym::End => 100,
            Keysym::Page_Up => value.saturating_add(10),
            Keysym::Page_Down => value.saturating_sub(10),
            _ => value,
        }
        .min(100);
        if self
            .keyboard_slider
            .is_some_and(|(known, _)| known == target)
            && control.slider_tracking(target)
        {
            control.update_slider(target, value);
            self.keyboard_slider = Some((target, symbol));
        } else if let Some(generation) = control.ready_generation()
            && control.begin_slider(target, value, generation)
        {
            self.keyboard_slider = Some((target, symbol));
        }
        self.layout_trace_dirty = true;
        self.dirty = true;
        true
    }
    fn slider_key_release(&mut self, symbol: Keysym) {
        let Some((target, key)) = self.keyboard_slider else {
            return;
        };
        if symbol != key {
            return;
        }
        self.keyboard_slider = None;
        if let Some(control) = self.control.as_mut() {
            if let Some(value) = control.slider_value(target) {
                control.end_slider(target, value);
            }
        }
        self.layout_trace_dirty = true;
        self.dirty = true;
    }

    fn drain_worker(&mut self) {
        let Some(result) = self.worker.as_ref().and_then(Worker::take_result) else {
            return;
        };
        let applied = self.probe_generation == Some(result.generation)
            && self.probe_domain == Some(result.domain);
        if self.trace {
            println!(
                "settings probe complete domain={} generation={} applied={applied}",
                result.domain.name(),
                result.generation
            );
        }
        if applied {
            self.refreshed[result.domain.index()] = true;
            result.apply(&mut self.system);
            self.probe_generation = None;
            self.system.loading = false;
            self.system.refreshed = true;
            self.clamp_scroll();
            self.pressed = None;
            self.hover = None;
            self.layout_trace_dirty = true;
            self.dirty = true;
        }
    }
    fn clear_search(&mut self) {
        self.cancel_control_capture("search");
        self.slider_focus = None;
        let changed = !self.query.is_empty() || self.search_focused || self.search_select_all;
        self.query.clear();
        self.search_focused = false;
        self.search_select_all = false;
        if changed {
            self.ensure_page_visible();
            self.hover = None;
            self.pressed = None;
            self.layout_trace_dirty = true;
            self.trace_search();
            self.dirty = true;
        }
    }
    fn focus_search(&mut self) {
        self.cancel_control_capture("search-focus");
        self.slider_focus = None;
        self.search_focused = true;
        self.search_select_all = false;
        self.focus = None;
        self.dirty = true;
    }
    fn trace_search(&self) {
        if self.trace {
            println!(
                "settings search results={}",
                Page::ALL
                    .iter()
                    .filter(|page| page.matches(&self.query))
                    .count()
            );
        }
    }
    fn search_key(&mut self, event: &KeyEvent) {
        match event.keysym {
            Keysym::Escape => {
                self.clear_search();
                return;
            }
            Keysym::Return | Keysym::KP_Enter => {
                let mut matches = Page::ALL
                    .iter()
                    .copied()
                    .filter(|page| page.matches(&self.query));
                if let Some(first) = matches.next()
                    && matches.next().is_none()
                {
                    self.open_page(first);
                }
                return;
            }
            Keysym::a | Keysym::A if self.ctrl => {
                self.search_select_all = true;
                return;
            }
            Keysym::BackSpace | Keysym::Delete => {
                if self.search_select_all || event.keysym == Keysym::Delete {
                    self.query.clear();
                } else {
                    self.query.pop();
                }
                self.search_select_all = false;
            }
            _ => {
                if self.ctrl || self.alt || self.logo {
                    return;
                }
                let Some(text) = event.utf8.as_deref() else {
                    return;
                };
                if self.search_select_all {
                    self.query.clear();
                    self.search_select_all = false;
                }
                let remaining = 80usize.saturating_sub(self.query.chars().count());
                self.query.extend(text.chars().filter(|ch|!ch.is_control() && !matches!(ch,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')).take(remaining));
            }
        }
        self.sidebar_scroll = 0.;
        self.sidebar_scroll_remainder = 0.;
        self.hover = None;
        self.pressed = None;
        self.trace_search();
        self.layout_trace_dirty = true;
        self.dirty = true;
    }
    fn ensure_page_visible(&mut self) {
        self.sidebar_scroll =
            self.layout()
                .reveal_page_scroll(&self.query, self.page, self.sidebar_scroll);
        self.sidebar_scroll_remainder = 0.;
    }
    fn clamp_scroll(&mut self) {
        let layout = self.layout();
        self.sidebar_scroll = layout.clamp_sidebar_scroll(&self.query, self.sidebar_scroll);
        self.sidebar_scroll_remainder = 0.;
        if self.notification_page() {
            self.notifications
                .scroll(0., layout.notification_scroll_height());
        } else {
            let max = layout.content_scroll_limit(&self.scene());
            self.content_scroll = self.content_scroll.clamp(0., max);
        }
    }
    fn scroll(&mut self, amount: f32, sidebar: bool) {
        if self.radio_dialog.is_some() {
            return;
        }
        self.cancel_control_capture("scroll");
        self.slider_focus = None;
        let layout = self.layout();
        if sidebar {
            if !amount.is_finite() {
                return;
            }
            if let Some(step) = layout.compact_sidebar_step() {
                // Wheel ticks and touchpad deltas both accumulate into an
                // exact row advance rather than leaving clipped row labels.
                if self.sidebar_scroll_remainder.signum() != amount.signum() {
                    self.sidebar_scroll_remainder = 0.;
                }
                self.sidebar_scroll_remainder += amount;
                let advance = (self.sidebar_scroll_remainder / step).trunc() * step;
                self.sidebar_scroll_remainder -= advance;
                self.sidebar_scroll =
                    layout.clamp_sidebar_scroll(&self.query, self.sidebar_scroll + advance);
                let limit = layout.sidebar_scroll_limit(&self.query);
                if (self.sidebar_scroll <= 0. && self.sidebar_scroll_remainder < 0.)
                    || (self.sidebar_scroll >= limit && self.sidebar_scroll_remainder > 0.)
                {
                    self.sidebar_scroll_remainder = 0.;
                }
            } else {
                self.sidebar_scroll =
                    layout.clamp_sidebar_scroll(&self.query, self.sidebar_scroll + amount);
            }
        } else if self.notification_page() {
            self.notifications
                .scroll(amount, layout.notification_scroll_height());
        } else {
            let max = layout.content_scroll_limit(&self.scene());
            self.content_scroll = (self.content_scroll + amount).clamp(0., max);
        }
        self.pressed = None;
        self.hover = None;
        self.layout_trace_dirty = true;
        self.dirty = true;
    }
    fn refresh_output(&mut self) {
        let chosen = self.entered_outputs.first().cloned().or_else(|| {
            let mut outputs = self.outputs.outputs();
            let one = outputs.next()?;
            outputs.next().is_none().then_some(one)
        });
        let positive_pair = |(w, h): (i32, i32)| (w > 0 && h > 0).then_some((w as u32, h as u32));
        let value = chosen
            .and_then(|output| self.outputs.info(&output))
            .map(|info| {
                let mode = info.modes.iter().find(|mode| mode.current);
                let pixel_size = mode.and_then(|mode| positive_pair(mode.dimensions));
                let scale = u32::try_from(info.scale_factor)
                    .ok()
                    .filter(|scale| *scale > 0);
                let reported = info.logical_size.and_then(positive_pair);
                let derived = if reported.is_none() {
                    pixel_size.zip(scale).and_then(|((w, h), scale)| {
                        (w % scale == 0 && h % scale == 0).then_some((w / scale, h / scale))
                    })
                } else {
                    None
                };
                OutputData {
                    logical_size: reported.or(derived),
                    pixel_size,
                    scale,
                    refresh_millihz: mode
                        .and_then(|mode| u32::try_from(mode.refresh_rate).ok())
                        .filter(|rate| *rate > 0),
                    logical_derived: derived.is_some(),
                }
            })
            .unwrap_or_default();
        if value != self.system.output {
            self.system.output = value;
            if self.page == Page::Display {
                self.cancel_control_capture("interaction-changed");
                self.dirty = true;
                self.layout_trace_dirty = true;
            }
        }
    }
    fn notify_action(&mut self, action: notifications::Action) {
        let before = self.notifications.app.is_some();
        if let Some((action, value)) = self.notifications.activate(action) {
            if self.trace {
                println!("notification-policy={action}:{}", u8::from(value));
            }
        }
        let after = self.notifications.app.is_some();
        if self.trace && before != after {
            println!("notifications={}", if after { "app" } else { "overview" });
        }
        self.hover = None;
        self.dirty = true;
    }
    fn trace_input_preferences(&self) {
        if self.trace {
            println!(
                "settings input sources={} show-indicator={} alt-shift={}",
                self.input_panel
                    .prefs
                    .sources
                    .iter()
                    .map(|s| s.id())
                    .collect::<Vec<_>>()
                    .join(","),
                u8::from(self.input_panel.prefs.show_indicator),
                u8::from(self.input_panel.prefs.alt_shift)
            );
        }
    }
    fn reload_inputs(&mut self) {
        if let Some(store) = &self.input_store {
            match store.load() {
                Ok(prefs) => {
                    self.input_panel.prefs = prefs;
                    self.input_panel.available = true;
                    self.input_panel.failed = false;
                    self.input_panel.reconcile();
                    self.trace_input_preferences();
                }
                Err(err) => {
                    eprintln!("Veyra Settings: cannot reload input sources: {err}");
                    self.input_panel.available = false;
                    self.input_panel.failed = true;
                }
            }
        }
        self.layout_trace_dirty = true;
        self.dirty = true;
    }
    fn keyboard_action(&mut self, action: keyboard_view::Action) {
        use keyboard_view::Action;
        if !self.input_panel.available {
            return;
        }
        if action == Action::Edit {
            self.open_page(Page::InputSources);
            return;
        }
        // The action names a source identity, not a transient row index.
        // Re-read the latest complete saved list before every mutation.
        if action.mutation() {
            let Some(store) = &self.input_store else {
                return;
            };
            let result = store.load().and_then(|mut prefs| {
                if action.apply(&mut prefs) {
                    store.save(&prefs)?;
                }
                Ok(prefs)
            });
            match result {
                Ok(prefs) => {
                    self.input_panel.prefs = prefs;
                    self.input_panel.failed = false;
                    if let Action::Add(source) = action {
                        self.input_panel.selected = Some(source);
                        self.input_panel.adding = false;
                        self.input_panel.candidate = None;
                    }
                    self.input_panel.reconcile();
                    self.trace_input_preferences();
                }
                Err(err) => {
                    eprintln!("Veyra Settings: cannot save input sources: {err}");
                    self.input_panel.failed = true;
                }
            }
            self.input_panel.focus = Some(action);
        } else {
            self.input_panel.local(action);
        }
        self.input_panel.reconcile();
        let controls = self.layout().keyboard_actions(&self.scene());
        if self
            .input_panel
            .focus
            .is_none_or(|a| !controls.contains(&a))
        {
            self.input_panel.focus = self
                .input_panel
                .selected
                .map(Action::Select)
                .filter(|a| controls.contains(a))
                .or_else(|| controls.first().copied());
        }
        self.clamp_scroll();
        if let Some(a) = self.input_panel.focus {
            let scroll =
                self.layout()
                    .reveal_keyboard_action(&self.scene(), a, self.content_scroll);
            self.content_scroll = scroll;
            self.clamp_scroll();
        }
        self.hover = None;
        self.layout_trace_dirty = true;
        self.dirty = true;
    }
    fn input_key(&mut self, keysym: Keysym) -> bool {
        if !self.page.is_keyboard() {
            return false;
        }
        use keyboard_view::Action;
        if keysym == Keysym::Escape {
            if self.input_panel.adding {
                self.keyboard_action(Action::CancelAdd);
                return true;
            }
            if self.page == Page::InputSources && self.history_index == 0 {
                self.open_page(Page::Keyboard);
                return true;
            }
            return false;
        }
        let actions = self.layout().keyboard_actions(&self.scene());
        if actions.is_empty() {
            return false;
        }
        match keysym {
            Keysym::Tab | Keysym::ISO_Left_Tab | Keysym::Up | Keysym::Down => {
                let back = self.shift || matches!(keysym, Keysym::ISO_Left_Tab | Keysym::Up);
                let current = self
                    .input_panel
                    .focus
                    .and_then(|a| actions.iter().position(|v| *v == a));
                let next = if let Some(index) = current {
                    (index as i32 + if back { -1 } else { 1 }).rem_euclid(actions.len() as i32)
                        as usize
                } else if back {
                    actions.len() - 1
                } else {
                    0
                };
                let action = actions[next];
                self.input_panel.focus = Some(action);
                let scroll = self.layout().reveal_keyboard_action(
                    &self.scene(),
                    action,
                    self.content_scroll,
                );
                self.content_scroll = scroll;
                self.clamp_scroll();
                self.layout_trace_dirty = true;
                self.dirty = true;
            }
            Keysym::Return | Keysym::KP_Enter | Keysym::space => {
                if let Some(a) = self.input_panel.focus.filter(|a| actions.contains(a)) {
                    self.keyboard_action(a);
                }
            }
            _ => return false,
        }
        true
    }
    fn reload_dock(&mut self) {
        if let Some(store) = &self.dock_store {
            match store.load() {
                Ok(prefs) => {
                    self.dock_panel.prefs = prefs;
                    self.dock_panel.available = true;
                    self.dock_panel.failed = false;
                }
                Err(err) => {
                    eprintln!("Veyra Settings: cannot reload Dock preferences: {err}");
                    self.dock_panel.available = false;
                    self.dock_panel.failed = true;
                }
            }
        }
        self.layout_trace_dirty = true;
        self.dirty = true;
    }
    fn dock_action(&mut self, action: dock_view::Action) {
        if !self.dock_panel.available {
            return;
        }
        let Some(store) = &self.dock_store else {
            return;
        };
        // Merge only the selected field into the latest complete preference set.
        let result = store.load().and_then(|current| {
            let next = action.apply(current);
            if next != current {
                store.save(next)?;
            }
            Ok(next)
        });
        match result {
            Ok(next) => {
                self.dock_panel.prefs = next;
                self.dock_panel.failed = false;
                if self.trace {
                    println!(
                        "settings dock preference {}={}",
                        action.field.name(),
                        action.value
                    );
                }
            }
            Err(err) => {
                eprintln!("Veyra Settings: cannot save Dock preference: {err}");
                self.dock_panel.failed = true;
            }
        }
        self.dock_panel.focus = Some(action.field);
        self.layout_trace_dirty = true;
        self.dirty = true;
    }
    fn dock_key(&mut self, keysym: Keysym) -> bool {
        if self.page != Page::Dock || !self.dock_panel.available {
            return false;
        }
        use dock_view::Field;
        match keysym {
            Keysym::Tab | Keysym::ISO_Left_Tab | Keysym::Up | Keysym::Down => {
                let backwards = self.shift || matches!(keysym, Keysym::ISO_Left_Tab | Keysym::Up);
                let field = match self.dock_panel.focus {
                    None => {
                        if backwards {
                            Field::Minimize
                        } else {
                            Field::Size
                        }
                    }
                    Some(f) => {
                        let index = Field::ALL.iter().position(|v| *v == f).unwrap() as i32;
                        Field::ALL[(index + if backwards { -1 } else { 1 })
                            .rem_euclid(Field::ALL.len() as i32)
                            as usize]
                    }
                };
                self.dock_panel.focus = Some(field);
                self.content_scroll = self.layout().reveal_dock_field(field, self.content_scroll);
                self.clamp_scroll();
                self.layout_trace_dirty = true;
                self.dirty = true;
            }
            Keysym::Left | Keysym::Right => {
                if let Some(f) = self.dock_panel.focus.filter(|f| f.range().is_some()) {
                    self.dock_action(f.action(
                        self.dock_panel.prefs,
                        if keysym == Keysym::Left { -5 } else { 5 },
                    ));
                }
            }
            Keysym::space | Keysym::Return | Keysym::KP_Enter => {
                if let Some(f) = self.dock_panel.focus.filter(|f| f.range().is_none()) {
                    self.dock_action(f.action(self.dock_panel.prefs, 0));
                }
            }
            _ => return false,
        }
        true
    }
    fn select(&mut self, theme: Theme) {
        if let Err(err) = theme::store(theme) {
            eprintln!("Veyra Settings: cannot save session theme: {err}");
            self.theme_error = true;
            self.dirty = true;
            return;
        }
        self.theme_error = false;
        self.theme = theme;
        self.dirty = true;
        if self.trace {
            println!("theme={}", theme.name());
        }
    }
    fn draw(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let (w, h) = self.size;
        let scale = self.scale;
        let (pw, ph) = (w * scale, h * scale);
        let layout = view::Layout::new(w, h);
        let image = view::render(&layout, scale, &self.fonts, self.scene())
            .ok_or("could not allocate render image")?;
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
        if let Some(control) = &mut self.control {
            control.mark_presented();
        }
        self.dirty = false;
        if self.layout_trace_dirty {
            self.trace_layout();
            self.layout_trace_dirty = false;
        }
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
            self.cancel_control_capture("scale");
            self.slider_focus = None;
            self.pressed = None;
            self.scale = factor.clamp(1, 3) as u32;
            self.refresh_output();
            self.dirty = true;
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
        surface: &wl_surface::WlSurface,
        output: &wl_output::WlOutput,
    ) {
        if surface == self.window.wl_surface() && !self.entered_outputs.contains(output) {
            self.entered_outputs.push(output.clone());
            self.refresh_output();
        }
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        output: &wl_output::WlOutput,
    ) {
        if surface == self.window.wl_surface() {
            self.entered_outputs.retain(|known| known != output);
            self.refresh_output();
        }
    }
}
impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        self.refresh_output();
    }
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        self.refresh_output();
    }
    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        self.entered_outputs.retain(|known| known != &output);
        self.refresh_output();
    }
}
impl WindowHandler for App {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, window: &Window) {
        if window.wl_surface() != self.window.wl_surface() {
            return;
        }
        self.cancel_control_capture("close");
        self.close_window();
        self.sync_control_interest();
    }
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        window: &Window,
        config: WindowConfigure,
        _: u32,
    ) {
        if self.lifecycle.is_closed() || window.wl_surface() != self.window.wl_surface() {
            return;
        }
        let new_size = (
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
        if new_size != self.size
            || self.maximized != config.is_maximized()
            || self.window_active != config.is_activated()
        {
            self.cancel_control_capture("configure");
            self.slider_focus = None;
        }
        self.size = new_size;
        self.pressed = None;
        self.hover = None;
        self.clamp_scroll();
        if self.query.is_empty() {
            self.ensure_page_visible();
        }
        self.layout_trace_dirty = true;
        self.maximized = config.is_maximized();
        let was_active = self.window_active;
        self.window_active = config.is_activated();
        if was_active != self.window_active {
            self.schedule_probe();
        }
        self.configured = true;
        self.sync_control_interest();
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
            self.keyboard_focused = false;
            self.cancel_control_capture("interaction-changed");
            self.sync_control_interest();
            if let Some(k) = self.keyboard.take() {
                if wayland_client::Proxy::version(&k) >= 3 {
                    k.release();
                }
            }
        }
        if cap == Capability::Pointer && self.pointer_seat.as_ref() == Some(&seat) {
            self.cancel_control_capture("interaction-changed");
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
        if self.window.wl_surface() != surface {
            return;
        }
        self.keyboard_focused = true;
        self.sync_control_interest();
        if self.notification_page() {
            self.notifications.refresh();
            self.clamp_scroll();
            self.pressed = None;
            self.dirty = true;
        }
    }
    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        if self.window.wl_surface() != surface {
            return;
        }
        self.keyboard_focused = false;
        self.cancel_control_capture("focus-loss");
        self.slider_focus = None;
        self.sync_control_interest();
        self.focus = None;
        self.shift = false;
        self.ctrl = false;
        self.alt = false;
        self.logo = false;
        self.search_focused = false;
        self.search_select_all = false;
        self.pressed = None;
        self.dirty = true;
    }
    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        // Escape during a display trial is always a safe rollback request,
        // not navigation or closing the window. If the generation changed,
        // the compositor's autonomous timeout still restores the mode.
        if self.page == Page::Display && event.keysym == Keysym::Escape
            && let Some(token)=self.control_state().display.trial.as_ref().map(|t|t.token) {
            let request=veyra_ui::display_ipc::DisplayRequest::Revert{token};
            self.cancel_control_capture("display-escape");
            if let Some(control)=self.control.as_mut()
                && let Some(generation)=control.display_ready_generation(request)
                && control.commit_display(request,generation) {
                self.layout_trace_dirty=true;
                self.dirty=true;
            }
            return;
        }
        if self.radio_dialog.is_some() {
            self.dialog_key(event);
            return;
        }
        if self.ctrl && matches!(event.keysym, Keysym::f | Keysym::F) {
            self.focus_search();
            return;
        }
        if self.alt && matches!(event.keysym, Keysym::Left | Keysym::Right) {
            self.history_step(event.keysym == Keysym::Right);
            return;
        }
        if self.search_focused {
            self.search_key(&event);
            return;
        }
        if event.keysym == Keysym::Escape && !self.query.is_empty() {
            self.clear_search();
            return;
        }
        if event.keysym == Keysym::F5 {
            self.refresh_current();
            return;
        }
        if self.input_key(event.keysym)
            || self.dock_key(event.keysym)
            || self.slider_key(event.keysym)
        {
            return;
        }
        // Notification details own these actions; appearance keys cannot
        // accidentally change theme while another Settings category is active.
        if self.notification_page() {
            match event.keysym {
                Keysym::Escape if self.notifications.menu.is_some() => {
                    self.notify_action(notifications::Action::CancelMenu)
                }
                Keysym::Escape if self.notifications.app.is_some() => {
                    self.notify_action(notifications::Action::Back)
                }
                Keysym::Escape if self.history_index > 0 => self.history_step(false),
                Keysym::Escape => self.open_page(Page::Appearance),
                Keysym::Down => self.scroll(32., false),
                Keysym::Up => self.scroll(-32., false),
                _ => (),
            }
            return;
        }
        if self.page != Page::Appearance {
            match event.keysym {
                Keysym::Escape if self.history_index > 0 => self.history_step(false),
                Keysym::Escape => self.exit = true,
                Keysym::Down => self.scroll(32., false),
                Keysym::Up => self.scroll(-32., false),
                _ => (),
            }
            return;
        }
        match event.keysym {
            Keysym::Escape => self.exit = true,
            Keysym::_1 | Keysym::KP_1 => self.select(Theme::Light),
            Keysym::_2 | Keysym::KP_2 => self.select(Theme::Dark),
            Keysym::_3 | Keysym::KP_3 => self.select(Theme::Auto),
            Keysym::Tab
            | Keysym::ISO_Left_Tab
            | Keysym::Left
            | Keysym::Right
            | Keysym::Up
            | Keysym::Down => {
                let delta = if self.shift
                    || matches!(
                        event.keysym,
                        Keysym::ISO_Left_Tab | Keysym::Left | Keysym::Up
                    ) {
                    -1
                } else {
                    1
                };
                self.focus = Some(self.focus.map_or(self.theme, |f| f.step(delta)));
                self.dirty = true;
            }
            Keysym::Return | Keysym::KP_Enter | Keysym::space => {
                if let Some(focus) = self.focus {
                    self.select(focus);
                }
            }
            _ => (),
        }
    }
    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        if self.radio_dialog.is_none() {
            self.slider_key_release(event.keysym);
        }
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
        self.shift = modifiers.shift;
        self.ctrl = modifiers.ctrl;
        self.alt = modifiers.alt;
        self.logo = modifiers.logo;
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
            if &event.surface != self.window.wl_surface() {
                continue;
            }
            let hit = self.layout().hit_with_scene(event.position, &self.scene());
            match event.kind {
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                    self.update_control_drag(event.position);
                    self.drag_monitor(event.position);
                    if let (Some(Hit::Dock(old)), Some(Hit::Dock(new))) = (self.pressed, hit) {
                        if old.field == new.field && old.field.range().is_some() && old != new {
                            self.pressed = hit;
                            self.dirty = true;
                        }
                    }
                    self.set_hover(hit);
                }
                PointerEventKind::Leave { .. } => {
                    self.cancel_active_pointer("pointer-leave");
                    self.pressed = None;
                    self.set_hover(None)
                }
                PointerEventKind::Press {
                    button: 0x110,
                    serial,
                    ..
                } => {
                    self.cancel_active_pointer("new-pointer-press");
                    self.slider_focus = None;
                    self.focus = None;
                    if hit != Some(Hit::Search) && self.search_focused {
                        self.search_focused = false;
                        self.search_select_all = false;
                        self.dirty = true;
                    }
                    if let Some(Hit::Control(action)) = hit {
                        self.pressed = None;
                        self.begin_control(action);
                    } else if let Some(Hit::DisplayMonitor(id))=hit {
                        self.pressed=None;self.begin_monitor(id,event.position);
                    } else if let Some(Hit::Display(action))=hit {
                        self.pressed=None;
                        self.begin_display(action);
                    } else if let Some(Hit::Radio(action)) = hit {
                        self.pressed = None;
                        self.begin_radio(action);
                    } else {
                        self.pressed = hit;
                        if matches!(hit, Some(Hit::Dock(_))) {
                            self.dirty = true;
                        }
                        if hit == Some(Hit::Drag) {
                            if let Some(seat) = &self.pointer_seat {
                                self.window.move_(seat, serial);
                            }
                        }
                    }
                }
                PointerEventKind::Press { .. } => {
                    self.cancel_active_pointer("other-pointer-button");
                    self.pressed = None;
                }
                PointerEventKind::Release { button: 0x110, .. } => {
                    if self.finish_monitor(event.position) || self.release_display(hit) || self.release_radio(hit) || self.release_control(event.position, hit) {
                        self.pressed = None;
                        continue;
                    }
                    let pressed = self.pressed.take();
                    if pressed != hit
                        && !matches!((pressed, hit), (Some(Hit::Dock(a)), Some(Hit::Dock(b))) if a.field == b.field && a.field.range().is_some())
                    {
                        if matches!(pressed, Some(Hit::Dock(_))) {
                            self.dirty = true;
                        }
                        continue;
                    }
                    match hit {
                        Some(Hit::DisplaySelect(id)) => self.select_monitor(id),
                        Some(Hit::Card(t)) => self.select(t),
                        Some(Hit::Page(page)) => self.open_page(page),
                        Some(Hit::Search) => self.focus_search(),
                        Some(Hit::Back) => self.history_step(false),
                        Some(Hit::Forward) => self.history_step(true),
                        Some(Hit::RadioDialogSubmit) => self.complete_dialog(true),
                        Some(Hit::RadioDialogCancel) => self.complete_dialog(false),
                        Some(Hit::RadioSecretField) => {
                            if let Some(d)=self.radio_dialog.as_mut(){d.remember_focus(false);}
                            self.dirty=true;
                        }
                        Some(Hit::RadioRemember) => {
                            if let Some(d)=self.radio_dialog.as_mut(){d.remember_focus(true);d.toggle_remember();}
                            self.dirty=true;
                        }
                        Some(Hit::BatteryPeriod(period)) => {
                            self.battery_period = period;
                            self.clamp_scroll();
                            self.layout_trace_dirty = true;
                            self.dirty = true;
                        }
                        Some(Hit::Notify(action)) => self.notify_action(action),
                        Some(Hit::Dock(action)) => self.dock_action(action),
                        Some(Hit::Keyboard(action)) => self.keyboard_action(action),
                        Some(Hit::SoundDirection(direction)) => {
                            self.cancel_control_capture("sound-direction");
                            self.slider_focus = None;
                            self.sound_direction = direction;
                            self.content_scroll = 0.;
                            self.hover = None;
                            self.layout_trace_dirty = true;
                            self.dirty = true;
                        }
                        Some(Hit::Close) => {
                            self.close_window();
                            self.sync_control_interest();
                        }
                        Some(Hit::Minimize) => {
                            self.keyboard_focused = false;
                            self.sync_control_interest();
                            self.window.set_minimized();
                        }
                        Some(Hit::Maximize) if self.maximized => self.window.unset_maximized(),
                        Some(Hit::Maximize) => self.window.set_maximized(),
                        _ => {}
                    }
                }
                PointerEventKind::Axis { vertical, .. } => {
                    let amount = if vertical.absolute != 0. {
                        vertical.absolute
                    } else {
                        f64::from(vertical.discrete) * 30.
                    };
                    self.scroll(
                        amount as f32,
                        self.layout().is_sidebar_point(event.position),
                    );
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
