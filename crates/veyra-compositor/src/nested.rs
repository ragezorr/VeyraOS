use crate::{
    app_switcher::SwitcherRender,
    clock_status::Clock,
    desktop_render::{DesktopRender, PopupData},
    display_backend::{DisplayBackend, WindowOutput},
    dock_damage::{
        ElementStamp, Journal as DockDamageJournal, Plan as DamagePlan, Windows as DamageWindows,
    },
    dock_motion::{DockMotion, DockRosterMotion, Presentation, growth_all},
    notification_service,
    overview_render::OverviewRender,
    power_status::{ChargeState, Monitor},
    redraw_policy::{Mode as RedrawMode, Probe as CoarseProbe, Selection},
    spotlight_search,
    state::{State, WindowTransitionKind, peer},
    system_controls, wifi_status, window_motion as windows,
};
use smithay::{
    backend::{
        renderer::{
            Color32F, Frame, Renderer,
            element::{AsRenderElements, Element, surface::WaylandSurfaceRenderElement},
            gles::{GlesError, GlesFrame, GlesRenderer},
            utils::draw_render_elements,
        },
    },
    reexports::{
        calloop::{EventLoop, Interest, Mode, PostAction, generic::Generic},
        wayland_server::{Display, ListeningSocket},
    },
    utils::Rectangle,
    wayland::compositor::{SurfaceAttributes, TraversalAction, with_surface_tree_downward},
};
use std::{
    borrow::Cow,
    error::Error,
    ffi::CString,
    io::{self, Read},
    os::{
        fd::{AsFd, FromRawFd, OwnedFd},
        unix::{ffi::OsStrExt, fs::PermissionsExt},
    },
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

const MIN_FRAME_INTERVAL: Duration = Duration::from_nanos(16_666_667);

// Keep the 60 Hz deadline phase across small scheduler overshoots. Anchoring
// every deadline at the late frame start adds poll/timer rounding to *every*
// interval. Long stalls and first frames after idle reset the phase; never
// replay missed frames or issue a catch-up burst.
fn next_desktop_frame(deadline: Instant, started: Instant) -> Instant {
    const MAX_CORRECTION: Duration = Duration::from_millis(2);
    if started >= deadline && started.duration_since(deadline) <= MAX_CORRECTION {
        deadline + MIN_FRAME_INTERVAL
    } else {
        started + MIN_FRAME_INTERVAL
    }
}

#[cfg(test)]
mod frame_pacing_tests {
    use super::*;

    #[test]
    fn small_timer_overshoot_does_not_accumulate() {
        let first = Instant::now();
        let mut deadline = first;
        for n in 1..=600 {
            let start = deadline + Duration::from_micros(850);
            let next = next_desktop_frame(deadline, start);
            assert_eq!(next, first + MIN_FRAME_INTERVAL * n);
            assert!(next.duration_since(start) >= Duration::from_millis(14));
            deadline = next;
        }
    }

    #[test]
    fn idle_and_missed_deadline_reset_without_burst() {
        let deadline = Instant::now();
        for delay in [Duration::from_millis(3), Duration::from_millis(33), Duration::from_secs(2)] {
            let started = deadline + delay;
            assert_eq!(next_desktop_frame(deadline, started), started + MIN_FRAME_INTERVAL);
        }
    }
}


// Called only after a successful submit, using the same presentation timestamp
// for the toplevel, its mapped popups and their subsurfaces. Draining Wayland's
// one-shot callbacks doesn't create another frame or arm a timer.
fn send_presented_tree_callbacks(
    surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    ts: u32,
) {
    with_surface_tree_downward(
        surface,
        (),
        |_, _, _| TraversalAction::DoChildren(()),
        |_, data, _| {
            for cb in data
                .cached_state
                .get::<SurfaceAttributes>()
                .current()
                .frame_callbacks
                .drain(..)
            {
                cb.done(ts);
            }
        },
        |_, _, _| true,
    );
}

// Debug-only visual fixture; steady text and no host power/network reads.
fn visual_capture_size() -> Result<Option<(u32, u32)>, Box<dyn Error>> {
    if !cfg!(debug_assertions) || std::env::var("VEYRA_TEST_XVFB").as_deref() != Ok("1") {
        return Ok(None);
    }
    let Ok(size) = std::env::var("VEYRA_CAPTURE_SIZE") else {
        return Ok(None);
    };
    if std::env::var_os("DISPLAY").is_none()
        || std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var_os("WAYLAND_SOCKET").is_some()
    {
        return Err(
            "visual fixture requires an isolated X11 display and no Wayland connection".into(),
        );
    }
    let (w, h) = size
        .split_once('x')
        .ok_or("expected visual fixture size WxH")?;
    let (w, h): (u32, u32) = (w.parse()?, h.parse()?);
    if !(320..=2048).contains(&w) || !(320..=2048).contains(&h) {
        return Err("visual fixture size out of range".into());
    }
    Ok(Some((w, h)))
}

fn notification_prefs_watch(dir: &Path) -> io::Result<std::fs::File> {
    let path = CString::new(dir.as_os_str().as_bytes())?;
    // SAFETY: returned new fd is checked, then transferred exactly once.
    let raw_fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
    if raw_fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
    // Watch the session's private directory, since Settings atomically
    // replaces the preferences file. Sources updates are harmless no-ops.
    if unsafe {
        libc::inotify_add_watch(
            raw_fd,
            path.as_ptr(),
            libc::IN_MOVED_TO | libc::IN_DELETE | libc::IN_ONLYDIR,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(std::fs::File::from(fd))
}

pub fn run(desktop_enabled: bool, open_files: bool, open_settings: bool, open_installer:bool,login_screen:bool) -> Result<Option<crate::session_end::Action>, Box<dyn Error>> {
    run_with_output::<WindowOutput>(desktop_enabled, open_files, open_settings, open_installer, None, login_screen)
}

pub(crate) fn run_with_output<B: DisplayBackend>(desktop_enabled: bool, open_files: bool, open_settings: bool, open_installer:bool, native_policy:Option<crate::native_session::Policy>,native_login_screen:bool) -> Result<Option<crate::session_end::Action>, Box<dyn Error>> {
    let capture = visual_capture_size()?;
    // Debug visual fixture only: a wide Xvfb screen can clamp pointer travel.
    let fixture_open = if capture.is_some() {
        std::env::var("VEYRA_CAPTURE_OPEN").unwrap_or_default()
    } else {
        String::new()
    };
    let capture_app_menu = fixture_open.strip_prefix("app-menu-").and_then(|name| {
        use veyra_shell::AppMenuKind::*;
        match name.strip_suffix("-hover").unwrap_or(name) {
            "system" => Some(System),
            "app" => Some(App),
            "file" => Some(File),
            "view" => Some(View),
            "go" => Some(Go),
            "window" => Some(Window),
            "help" => Some(Help),
            _ => None,
        }
    });
    let capture_open = match fixture_open.as_str() {
        "1" => Some(veyra_shell::StatusPopup::Control),
        "battery" | "battery-charging" => Some(veyra_shell::StatusPopup::Battery),
        "wifi" => Some(veyra_shell::StatusPopup::Wifi),
        "spotlight-empty" | "spotlight-filled" => Some(veyra_shell::StatusPopup::Spotlight),
        "file-menu" | "file-menu-hover" => Some(veyra_shell::StatusPopup::AppMenu(
            veyra_shell::AppMenuKind::File,
        )),
        "notification-banner" => Some(veyra_shell::StatusPopup::NotificationBanner),
        "notifications-default" | "notifications-expanded" | "notifications-cleared" => {
            Some(veyra_shell::StatusPopup::Notifications)
        }
        _ => capture_app_menu.map(veyra_shell::StatusPopup::AppMenu),
    };
    if capture.is_some() && (!desktop_enabled || open_files || open_settings) {
        return Err("visual fixture requires --desktop without host applications".into());
    }
    let (width, height) = capture.unwrap_or((1000, 670));
    let stop = calloop::signals::Signals::new(&[
        calloop::signals::Signal::SIGINT,
        calloop::signals::Signal::SIGTERM,
    ])?;
    let runtime =
        PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is not set")?);
    let private = tempfile::Builder::new()
        .prefix("veyra-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(runtime)?;
    let path = private.path().join("wayland");
    let listener = ListeningSocket::bind_absolute(path.clone())?;
    let mut display: Display<State> = Display::new()?;
    let mut state = State::new(&display.handle())?;
    state.native_policy=native_policy;
    state.native_login_screen=native_login_screen;
    state.observe_native_resume();
    let legacy_two = !open_files && !open_settings && !open_installer && std::env::var("VEYRA_DOCK_LEGACY_TWO").as_deref() == Ok("1");
    let mut desktop = desktop_enabled.then(DesktopRender::new);
    if desktop_enabled {
        state.enable_desktop(path.clone(), legacy_two);
        if cfg!(debug_assertions)
            && std::env::var("VEYRA_NOTIFICATION_DEMO").as_deref() == Ok("1")
            && std::env::var("VEYRA_TEST_XVFB").as_deref() == Ok("1")
            && std::env::var_os("DISPLAY").is_some()
            && std::env::var_os("WAYLAND_DISPLAY").is_none()
            && std::env::var_os("WAYLAND_SOCKET").is_none()
        {
            state.enable_notification_demo();
        }
    }
    let mut ev = EventLoop::<State>::try_new()?;
    let handle = ev.handle();
    handle.insert_source(stop, |_, _, state| state.running = false)?;
    handle.insert_source(
        Generic::new(
            listener.as_fd().try_clone_to_owned()?,
            Interest::READ,
            Mode::Level,
        ),
        |_, _, _| Ok(PostAction::Continue),
    )?;
    handle.insert_source(
        Generic::new(
            display.as_fd().try_clone_to_owned()?,
            Interest::READ,
            Mode::Level,
        ),
        |_, _, _| Ok(PostAction::Continue),
    )?;
    // An external request to repair the host target is not a change to
    // client geometry. Even a coincident drag cannot promote it to partial.
    let host_damage_epoch = Rc::new(std::cell::Cell::new(0u64));
    let mut backend = B::open((width, height), &handle, host_damage_epoch.clone())?;
    state.resize_with_refresh(backend.size(), backend.scale(), backend.refresh_mhz());
    state.reconcile_output_layout(&backend.desktop_placements())?;
    let mut secondary_render=crate::secondary_render::SecondaryRender::default();
    let transform = backend.transform();
    let software_cursor = backend.software_cursor();
    let native_session = backend.is_native_session();
    // Native-only delay inhibitor: its worker performs no power operation.
    // The wake descriptor is event-driven and absent in windowed previews.
    let native_sleep_guard=if native_session {
        state.native_policy.clone().and_then(|policy|{
            match crate::native_sleep::Guard::start(policy){
                Ok(guard)=>{
                    let registration=guard.watch().map_err(Box::<dyn Error>::from)
                        .and_then(|fd|handle.insert_source(Generic::new(fd,Interest::READ,Mode::Level),
                            |_,source,state|{
                                crate::native_sleep::drain(source);
                                state.observe_native_resume();
                                Ok(PostAction::Continue)
                            }).map_err(Box::<dyn Error>::from));
                    match registration{
                        Ok(_)=>{state.install_native_sleep(guard.shared());Some(guard)}
                        Err(e)=>{eprintln!("native sleep wake unavailable: {e}");None}
                    }
                }
                Err(e)=>{eprintln!("native sleep delay start unavailable: {e}");None}
            }
        })
    }else{None};
    if software_cursor { state.initialize_native_pointer(); }
    let trace_desktop =
        desktop_enabled && std::env::var("VEYRA_DESKTOP_TRACE").as_deref() == Ok("1");
    let monitor = if desktop_enabled && capture.is_none() {
        match Monitor::start() {
            Ok(monitor) => {
                let monitor = Rc::new(monitor);
                let source = monitor.clone();
                let registration = monitor
                    .fd()
                    .try_clone_to_owned()
                    .map_err(Into::into)
                    .and_then(|fd| {
                        handle
                            .insert_source(
                                Generic::new(fd, Interest::READ, Mode::Level),
                                move |_, _, state| {
                                    if !source.drain() {
                                        state.dirty = true;
                                        return Ok(PostAction::Remove);
                                    }
                                    if trace_desktop {
                                        eprintln!("desktop battery={:?}", source.snapshot());
                                    }
                                    state.dirty = true;
                                    Ok(PostAction::Continue)
                                },
                            )
                            .map_err(Box::<dyn Error>::from)
                    });
                if let Err(err) = registration {
                    eprintln!("Desktop battery wake unavailable: {err}");
                }
                Some(monitor)
            }
            Err(err) => {
                eprintln!("Desktop battery unavailable: {err}");
                None
            }
        }
    } else {
        None
    };
    let wifi = if desktop_enabled && capture.is_none() {
        match wifi_status::Monitor::start() {
            Ok(wifi) => {
                let wifi = Rc::new(wifi);
                let source = wifi.clone();
                let registration =
                    wifi.fd()
                        .try_clone_to_owned()
                        .map_err(Into::into)
                        .and_then(|fd| {
                            handle
                                .insert_source(
                                    Generic::new(fd, Interest::READ, Mode::Level),
                                    move |_, _, state| {
                                        let alive = source.drain();
                                        if trace_desktop {
                                            let data = source.snapshot();
                                            eprintln!(
                                                "desktop wifi status={:?} network-present={}",
                                                data.status,
                                                data.network.is_some()
                                            );
                                        }
                                        state.dirty |= state.status_open()
                                            == Some(veyra_shell::StatusPopup::Wifi);
                                        Ok(if alive {
                                            PostAction::Continue
                                        } else {
                                            PostAction::Remove
                                        })
                                    },
                                )
                                .map_err(Box::<dyn Error>::from)
                        });
                if let Err(err) = registration {
                    eprintln!("Desktop Wi-Fi wake unavailable: {err}");
                }
                Some(wifi)
            }
            Err(err) => {
                eprintln!("Desktop Wi-Fi unavailable: {err}");
                None
            }
        }
    } else {
        None
    };
    if desktop_enabled && capture.is_none() {
        match system_controls::Monitor::start(state.native_policy.clone()) {
            Ok(Some(controls)) => {
                let watch = controls
                    .fd()
                    .try_clone_to_owned()
                    .map_err(Into::into)
                    .and_then(|fd| {
                        handle
                            .insert_source(
                                Generic::new(fd, Interest::READ, Mode::Level),
                                |_, _, state| {
                                    Ok(if state.refresh_system_controls() {
                                        PostAction::Continue
                                    } else {
                                        PostAction::Remove
                                    })
                                },
                            )
                            .map_err(Box::<dyn Error>::from)
                    });
                if let Err(err) = watch {
                    eprintln!("Control Center wake unavailable: {err}");
                } else {
                    state.install_system_controls(controls);
                }
            }
            Ok(None) => {}
            Err(err) => eprintln!("Control Center unavailable: {err}"),
        }
    }
    if desktop_enabled && (capture.is_none()||open_installer) {
        match spotlight_search::Monitor::start(path.clone(),open_installer) {
            Ok(spotlight) => {
                let watch = spotlight
                    .fd()
                    .try_clone_to_owned()
                    .map_err(Into::into)
                    .and_then(|fd| {
                        handle
                            .insert_source(
                                Generic::new(fd, Interest::READ, Mode::Level),
                                |_, _, state| {
                                    Ok(if state.refresh_spotlight() {
                                        PostAction::Continue
                                    } else {
                                        PostAction::Remove
                                    })
                                },
                            )
                            .map_err(Box::<dyn Error>::from)
                    });
                if let Err(error) = watch {
                    eprintln!("Spotlight wake unavailable: {error}");
                } else {
                    state.install_spotlight(spotlight);
                }
            }
            Err(error) => eprintln!("Spotlight unavailable: {error}"),
        }
    }
    if desktop_enabled && capture.is_none() && !state.notification_demo() {
        match crate::dock_persistence::Store::from_env() {
            Ok(Some(store)) => match crate::dock_persistence::Monitor::start(store) {
                Ok(monitor) => {
                    let watch = monitor
                        .fd()
                        .try_clone_to_owned()
                        .map_err(Into::into)
                        .and_then(|fd| {
                            handle
                                .insert_source(
                                    Generic::new(fd, Interest::READ, Mode::Level),
                                    |_, _, state| {
                                        Ok(if state.refresh_dock_persistence() {
                                            PostAction::Continue
                                        } else {
                                            PostAction::Remove
                                        })
                                    },
                                )
                                .map_err(Box::<dyn Error>::from)
                        });
                    if watch.is_ok() {
                        state.install_dock_persistence(monitor);
                    } else {
                        eprintln!("Dock pins wake unavailable");
                    }
                }
                Err(_) => eprintln!("Dock pins worker unavailable"),
            },
            Ok(None) => (),
            Err(_) => eprintln!("Dock pin preferences unavailable"),
        }
        // Occupancy of home Trash is event-driven, read-only, and independent
        // of the Files lifetime. No watcher in legacy Dock fixtures.
        if state.dock_layout().system_items() {
            match crate::dock_trash::Monitor::from_env() {
                Ok(mut monitor) => {
                    state.set_dock_trash(monitor.state());
                    let watch = monitor.fd().try_clone_to_owned().and_then(|fd| {
                        handle.insert_source(
                            Generic::new(fd, Interest::READ, Mode::Level),
                            move |_, _, state| match monitor.drain() {
                                Ok(status) => {
                                    if let Some(status) = status { state.set_dock_trash(status); }
                                    Ok(PostAction::Continue)
                                }
                                Err(_) => {
                                    state.set_dock_trash(veyra_shell::TrashAvailability::Unknown);
                                    Ok(PostAction::Remove)
                                }
                            },
                        ).map(|_| ()).map_err(io::Error::other)
                    });
                    if watch.is_err() {
                        state.set_dock_trash(veyra_shell::TrashAvailability::Unknown);
                    }
                }
                Err(_) => eprintln!("Dock Trash watch unavailable"),
            }
        }

        // Persistent Dock preferences live outside the private session so a
        // successful Settings edit survives relaunch. Watch atomic renames,
        // not a polling timer; unrelated pin-list updates are harmless.
        match veyra_ui::dock_preferences::Store::from_env() {
            Ok(Some(store)) => {
                let watch = notification_prefs_watch(store.watch_dir());
                if let Ok(prefs) = store.load() { state.set_dock_preferences(prefs); }
                match watch.and_then(|watch| {
                    handle.insert_source(
                        Generic::new(watch, Interest::READ, Mode::Level),
                        move |_, watch, state| {
                            let mut buffer = [0u8; 4096];
                            let mut file = watch.as_ref();
                            match file.read(&mut buffer) {
                                Ok(0) => Ok(PostAction::Remove),
                                Ok(_) => {
                                    // A malformed replacement cannot override the last
                                    // confirmed settings or stop the event loop.
                                    if let Ok(prefs) = store.load() { state.set_dock_preferences(prefs); }
                                    Ok(PostAction::Continue)
                                }
                                Err(err) if matches!(err.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => Ok(PostAction::Continue),
                                Err(_) => Ok(PostAction::Remove),
                            }
                        },
                    ).map(|_| ()).map_err(io::Error::other)
                }) {
                    Ok(()) => (),
                    Err(_) => eprintln!("Dock preferences wake unavailable"),
                }
            }
            Ok(None) => (),
            Err(_) => eprintln!("Dock preferences unavailable"),
        }
        // Input source settings are persistent Veyra-local state. Watch
        // the descriptor-validated parent for the atomic replacement events.
        match veyra_ui::input_sources::Store::from_env() {
            Ok(Some(store)) => {
                let explicit=store.watch_dir().join(veyra_ui::input_sources::CONFIG_FILE).symlink_metadata().is_ok();
                if let Ok(prefs)=store.load() {state.initialize_input_sources_from_store(prefs,explicit);}
                match notification_prefs_watch(store.watch_dir()).and_then(|watch| {
                    handle.insert_source(
                        Generic::new(watch,Interest::READ,Mode::Level),
                        move |_,watch,state| {
                            let mut buffer=[0u8;4096];
                            let mut file=watch.as_ref();
                            match file.read(&mut buffer) {
                                Ok(0)=>Ok(PostAction::Remove),
                                Ok(_)=>{
                                    let explicit=store.watch_dir().join(veyra_ui::input_sources::CONFIG_FILE).symlink_metadata().is_ok();
                                    if let Ok(prefs)=store.load() {state.input_sources_from_store(prefs,explicit);}
                                    Ok(PostAction::Continue)
                                }
                                Err(err) if matches!(err.kind(),io::ErrorKind::WouldBlock|io::ErrorKind::Interrupted)=>Ok(PostAction::Continue),
                                Err(_)=>Ok(PostAction::Remove),
                            }
                        },
                    ).map(|_|()).map_err(io::Error::other)
                }) {
                    Ok(())=>(),
                    Err(_)=>eprintln!("input source preferences watch unavailable"),
                }
            }
            Ok(None)=>(),
            Err(_)=>eprintln!("input source preferences unavailable"),
        }
        let prefs = veyra_ui::notification_prefs::Session::new(private.path());
        if let Ok(session) = prefs {
            match notification_prefs_watch(private.path()).and_then(|watch| {
                handle
                    .insert_source(
                        Generic::new(watch, Interest::READ, Mode::Level),
                        |_, watch, state| {
                            let mut buffer = [0u8; 4_096];
                            let mut file = watch.as_ref();
                            match file.read(&mut buffer) {
                                Ok(0) => Ok(PostAction::Remove),
                                Ok(_) => {
                                    state.refresh_notification_prefs();
                                    Ok(PostAction::Continue)
                                }
                                Err(err)
                                    if matches!(
                                        err.kind(),
                                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                                    ) =>
                                {
                                    Ok(PostAction::Continue)
                                }
                                Err(_) => Ok(PostAction::Remove),
                            }
                        },
                    )
                    .map(|_| ())
                    .map_err(io::Error::other)
            }) {
                Ok(()) => state.install_notification_prefs(session),
                Err(_) => eprintln!("Notifications preferences wake unavailable"),
            }
        }
        match notification_service::Monitor::start() {
            Ok(Some(service)) => {
                let watch = service
                    .fd()
                    .try_clone_to_owned()
                    .map_err(Into::into)
                    .and_then(|fd| {
                        handle
                            .insert_source(
                                Generic::new(fd, Interest::READ, Mode::Level),
                                |_, _, state| {
                                    Ok(if state.refresh_notifications() {
                                        PostAction::Continue
                                    } else {
                                        PostAction::Remove
                                    })
                                },
                            )
                            .map_err(Box::<dyn Error>::from)
                    });
                if watch.is_ok() {
                    state.install_notification_service(service);
                } else {
                    eprintln!("Notifications worker wake unavailable");
                }
            }
            Ok(None) => (),
            Err(_) => eprintln!("Isolated notifications service unavailable"),
        }
    }
    // Session metadata has exactly two I/O points: before announcing the
    // desktop and after a clean exit. No disk work in the drawing/input path.
    let session_store = if desktop_enabled && capture.is_none() && !state.notification_demo() {
        match crate::session_layout::Store::load() {
            Ok(Some((store, layout))) => state.install_session(layout, open_files).then_some(store),
            Err(_) => {
                eprintln!("Session layout unavailable; existing file left untouched");
                None
            }
            _ => None,
        }
    } else {
        None
    };
    println!("VEYRA_WAYLAND_DISPLAY={}", path.display());
    if open_files {
        state.open_files()?;
    }
    if open_settings {
        state.open_settings()?;
    }
    if open_installer{state.open_installer()?;}
    let epoch = Instant::now();
    let mut next_frame = epoch;
    let mut clock = (desktop_enabled && capture.is_none()).then(|| Clock::new(epoch));
    let trace_perf = std::env::var("VEYRA_PERF_TRACE").as_deref() == Ok("1");
    // Off until the measured full/partial parity & performance gate is accepted.
    let redraw_mode = if desktop_enabled && !software_cursor {
        RedrawMode::parse(std::env::var("VEYRA_PARTIAL_REDRAW").ok().as_deref())
    } else {
        RedrawMode::Off
    };
    let partial_redraw = redraw_mode != RedrawMode::Off;
    let adaptive = redraw_mode == RedrawMode::Auto;
    let mut previous_probe = CoarseProbe::default();
    let mut scratch_probe = CoarseProbe::default();
    // One-way diagnostic switch: can disallow retention, never fake an age.
    let force_unknown_age =
        capture.is_some() && std::env::var("VEYRA_TEST_NO_BUFFER_AGE").as_deref() == Ok("1");
    let mut journal = DockDamageJournal::default();
    let mut last_scene = None;
    let mut last_bounds: Option<crate::dock_damage::Region> = None;
    let mut last_windows: Option<DamageWindows> = None;
    let mut last_dock_revision = None;
    let mut last_window_eligible = false;
    let mut last_dock_eligible = false;
    let mut report_renderer = trace_perf;
    let mut last_frame_start = None;
    let dock_reduced = std::env::var("VEYRA_REDUCE_MOTION").as_deref() == Ok("1");
    let mut motion = DockMotion::with_reduced_labels(dock_reduced);
    let mut cursor = ::winit::window::CursorIcon::Default;
    let mut cursor_atlas = crate::native_cursor::CursorAtlas::default();
    let mut window_motions = windows::Motions::new();
    // Pose formatting is solely a pixel-QA aid; disable separately in
    // benchmarks so trace formatting does not differ from the baseline.
    let trace_window_pose = trace_perf
        && window_motions.trace()
        && std::env::var("VEYRA_WINDOW_POSE_TRACE").as_deref() != Ok("0");
    let mut last_space = state.current_space();
    let mut external_headers = windows::ExternalHeaders::new();
    let mut overview_render = OverviewRender::new();
    let mut switcher_render = SwitcherRender::new();
    let mut last_thumbnails = [None; veyra_shell::App::COUNT];
    let mut last_presentation = Presentation::default();
    let mut last_launch = veyra_shell::DockLaunchPose::default();
    let mut dock_motion_revision = state.dock_revision();
    let mut motion_roster = state.dock_slot_ids();
    let mut motion_native = state.dock_layout().dock_apps();
    let mut last_layout = state.dock_layout();
    let mut roster_motion = DockRosterMotion::new(last_layout, &motion_roster);
    let mut dock_visibility = crate::dock_visibility::DockVisibility::new(!state.dock_preferences().auto_hide);
    let trace_notification_motion =
        std::env::var("VEYRA_NOTIFICATION_MOTION_TRACE").as_deref() == Ok("1");
    let mut last_notification_motion = None;
    let mut trace_first_desktop_frame = trace_desktop;
    let mut session_render = crate::session_render::SessionRender::default();
    let mut last_session_screen = veyra_shell::SessionScreen::Desktop;
    let mut last_power_modal = false;
    let mut last_secure_host_epoch = None;
    let mut last_secure_size = None;
    let mut last_secure_scale = None;
    let mut last_secure_feedback = None;
    let mut last_secure_auth = None;
    let mut last_secure_menu=None;
    let mut last_secure_help=None;
    let mut last_secure_notice=None;
    let mut last_secure_input_source = None;
    let mut last_secure_pointer = None;
    // Independent finite render entrances. Auth/hover changes only invalidate
    // the current layer; they never restart its entrance clock.
    let mut secure_entrance = crate::session_render::Entrance::new(140, Duration::from_millis(180), true);
    let mut power_entrance = crate::session_render::Entrance::new(184, Duration::from_millis(140), true);
    // The first secure swap and the optional lock UI must be distinct host
    // presents, not two EGL swaps back-to-back in one calloop dispatch.
    let mut secure_black_pending = false;
    let mut secure_ui_pending = false;
    let trace_session = std::env::var("VEYRA_SESSION_RENDER_TRACE").as_deref() == Ok("1");
    // X11 may map the new window after the first swap. Present a bounded
    // few frames before taking an isolated visual fixture screenshot.
    let mut fixture_frames = if capture.is_some() { 4_u8 } else { 0 };
    let mut files_menu_source: Option<(u32, smithay::reexports::calloop::RegistrationToken)> = None;
    let mut settings_control_source: Option<(u32, smithay::reexports::calloop::RegistrationToken)> =
        None;
    let mut native_activation=crate::native_activation::Activation::default();
    let mut display_runtime=crate::display_runtime::Runtime::new(backend.is_native_session());
    while state.running {
        let now = Instant::now();
        native_activation.ensure(state.native_policy.as_ref(),
            state.session_screen()==veyra_shell::SessionScreen::Desktop,&path);
        let render_timeout = state
            .dirty
            .then(|| next_frame.saturating_duration_since(now));
        let secure_at_wake = state.session_screen() != veyra_shell::SessionScreen::Desktop;
        let modal_at_wake = secure_at_wake || state.power_dialog_view().is_some();
        let animation_timeout = if desktop_enabled && !modal_at_wake {
            if motion
                .presentation(now)
                .visible_with_menu(state.dock_context_view().is_some())
                != last_presentation
                || dock_visibility.layout(
                    roster_motion.layout(now).with_right_steps(motion.presentation(now).right_steps), now
                ) != last_layout
            {
                Some(next_frame.saturating_duration_since(now))
            } else {
                // A quantized roster can keep animating while its visible
                // geometry matches the last frame. Never spin at an overdue
                // next_frame in that interval; recheck on a bounded deadline.
                [
                    motion.next_deadline(now, next_frame),
                    roster_motion
                        .active(now)
                        .then(|| next_frame.max(now + Duration::from_millis(4))),
                    dock_visibility.active(now)
                        .then(|| next_frame.max(now + Duration::from_millis(4))),
                ]
                .into_iter()
                .flatten()
                .min()
                .map(|deadline| deadline.saturating_duration_since(now))
            }
        } else {
            None
        };
        let (launch_at_wake, bouncing) = state.launch_feedback(now);
        let launch_timeout = if modal_at_wake {
            None
        } else if launch_at_wake != last_launch {
            Some(next_frame.saturating_duration_since(now))
        } else if bouncing {
            Some(MIN_FRAME_INTERVAL)
        } else {
            None
        };
        let timeout = if secure_at_wake {
            // Client commits still dispatch, but desktop animation/notification
            // timers do not wake the renderer under an opaque secure screen.
            let drawable = backend.size();
            let secure_pending_timeout = (drawable.w > 0 && drawable.h > 0 &&
                (secure_black_pending || secure_ui_pending || secure_entrance.pending()))
                .then(|| next_frame.saturating_duration_since(now));
            [render_timeout, secure_pending_timeout, state.session_end_timeout(), state.session_auth_timeout(), (state.session_screen() == veyra_shell::SessionScreen::Locked)
                .then(|| clock.as_ref().map(|c| c.timeout(now))).flatten()]
                .into_iter().flatten().min()
        } else { [
            launch_timeout,
            render_timeout,
            (modal_at_wake && power_entrance.pending() && {
                let drawable=backend.size(); drawable.w>0 && drawable.h>0
            }).then(|| next_frame.saturating_duration_since(now)),
            (state.overview_frame_due() || state.space_slide_due())
                .then(|| next_frame.saturating_duration_since(now)),
            state.desktop_wait_timeout(),
            state.session_end_timeout(),
            state.control_delivery_timeout(now),
            state
                .control_hover_running()
                .then(|| next_frame.saturating_duration_since(now)),
            state.notification_banner_timeout(now),
            state.notification_history_timeout(now),
            state.arrange_popup_timeout(now),
            state.notification_motion_frame(now).map(|frame| {
                if Some(frame) != last_notification_motion {
                    next_frame.saturating_duration_since(now)
                } else {
                    MIN_FRAME_INTERVAL
                }
            }),
            animation_timeout,
            window_motions
                .running()
                .then(|| next_frame.saturating_duration_since(now)),
            clock.as_ref().map(|clock| clock.timeout(now)),
        ]
        .into_iter()
        .flatten()
        .min() };
        // A bounded wake allows native output topology reconciliation even
        // when the secure or desktop scene has no pending drawing.
        let timeout=[timeout,display_runtime.timeout(now),(backend.is_native_session()||state.output_layout().is_some()).then_some(Duration::from_secs(1))].into_iter().flatten().min();
        ev.dispatch(if backend.active(){timeout}else{Some(Duration::from_millis(200))}, &mut state)?;
        if !state.running {
            break;
        }
        while let Some(stream) = listener.accept()? {
            let client = display.handle().insert_client(stream, peer())?;
            state.record_session_peer(client);
        }
        display.dispatch_clients(&mut state)?;
        state.observe_native_resume();
        state.housekeep();
        if !state.running {break;}
        // Do not bind/submit a paused DRM device or spin on a dirty frame.
        if !backend.active(){continue;}
        match backend.poll_output_topology(!display_runtime.trial_active()){
            Ok(true)=>{state.dirty=true;host_damage_epoch.set(host_damage_epoch.get().wrapping_add(1));}
            Ok(false)=>{}
            Err(error)=>{backend.hide_on_secure_failure();return Err(error);}
        }
        display_runtime.tick(&mut backend,&mut state,Instant::now());
        if let Err(error)=state.reconcile_output_layout(&backend.desktop_placements()){
            backend.hide_on_secure_failure();return Err(error);
        }
        if state.session_screen()!=veyra_shell::SessionScreen::Desktop||state.workspace_modal()||state.power_dialog_view().is_some(){
            state.clamp_modal_pointer_to_primary();
        }
        if state.dirty {state.sync_output_membership();}

        let next_cursor = if state.session_screen() != veyra_shell::SessionScreen::Desktop || state.power_dialog_view().is_some() {
            state.session_cursor()
        } else { state.edge_resize_cursor() };
        if next_cursor != cursor {
            backend.set_cursor(next_cursor);
            cursor = next_cursor;
            if software_cursor {
                state.dirty = true;
                if trace_desktop { eprintln!("native cursor shape={cursor:?}"); }
            }
        }
        let watched_pid = files_menu_source.as_ref().map(|(pid, _)| *pid);
        if state.files_menu_pid() != watched_pid {
            if let Some((_, token)) = files_menu_source.take() {
                handle.remove(token);
            }
            if let (Some(pid), Ok(Some(fd))) = (state.files_menu_pid(), state.files_menu_watch()) {
                match handle.insert_source(
                    Generic::new(fd, Interest::READ, Mode::Level),
                    |_, _, state| {
                        state.drain_files_menu();
                        Ok(PostAction::Continue)
                    },
                ) {
                    Ok(token) => files_menu_source = Some((pid, token)),
                    Err(err) => eprintln!("Desktop Files menu wake unavailable: {err}"),
                }
            }
        }
        let watched_settings = settings_control_source.as_ref().map(|(pid, _)| *pid);
        if state.settings_control_pid() != watched_settings {
            if let Some((_, token)) = settings_control_source.take() {
                handle.remove(token);
            }
            if let (Some(pid), Ok(Some(fd))) =
                (state.settings_control_pid(), state.settings_control_watch())
            {
                match handle.insert_source(
                    Generic::new(fd, Interest::READ, Mode::Level),
                    |_, _, state| {
                        state.drain_settings_controls();
                        Ok(PostAction::Continue)
                    },
                ) {
                    Ok(token) => settings_control_source = Some((pid, token)),
                    Err(err) => eprintln!("Settings control wake unavailable: {err}"),
                }
            }
        }
        if let Some(wifi) = &wifi {
            wifi.set_active(state.status_open() == Some(veyra_shell::StatusPopup::Wifi));
        }
        let now = Instant::now();
        use veyra_shell::SessionScreen;
        let session_screen = state.session_screen();
        let secure = session_screen != SessionScreen::Desktop;
        let power_view = state.power_dialog_view().cloned();
        let power_modal = power_view.is_some();
        let session_changed = session_screen != last_session_screen;
        let modal_changed = session_changed || power_modal != last_power_modal;
        let clock_changed = (!secure || session_screen == SessionScreen::Locked || session_changed)
            && clock.as_mut().is_some_and(|clock| clock.refresh(now));
        if state.native_sleep_black_pending() {secure_black_pending=true;secure_ui_pending=false;}
        if session_changed {
            secure_black_pending = secure;
            secure_ui_pending = false;
            secure_entrance = crate::session_render::Entrance::new(
                140, Duration::from_millis(180), dock_reduced || !matches!(session_screen, SessionScreen::Locked|SessionScreen::Login));
        }
        if power_modal != last_power_modal {
            power_entrance = crate::session_render::Entrance::new(
                184, Duration::from_millis(140), dock_reduced || !power_modal);
        }
        if modal_changed {
            // No history containing client pixels may certify partial reuse on
            // either side of a session/modal transition.
            journal = DockDamageJournal::default();
            last_scene = None;
            last_bounds = None;
            last_windows = None;
            last_dock_revision = None;
            last_dock_eligible = false;
            last_window_eligible = false;
            previous_probe.reset();
            scratch_probe.reset();
            window_motions.clear();
            state.set_window_animation_input_block(Vec::new());
            motion = DockMotion::with_reduced_labels(dock_reduced);
            roster_motion = DockRosterMotion::new(state.dock_layout(), &state.dock_slot_ids());
            dock_visibility = crate::dock_visibility::DockVisibility::new(!state.dock_preferences().auto_hide);
            last_notification_motion = None;
            last_frame_start = None;
            state.dirty = true;
            if !secure { session_render.clear_secure(); }
            if !power_modal { session_render.clear_dialog(); }
        }
        if secure {
            // This is an independent render path: no client element collection,
            // callbacks, thumbnail, wallpaper from DesktopRender, Dock or popup.
            let _ = state.take_window_transitions();
            let size = backend.size();
            let host_epoch = host_damage_epoch.get();
            let feedback = state.session_primary_feedback();
            let auth = state.session_auth_view();
            let power=state.secure_menu_view();
            let help=state.session_password_help_open();
            let notice=state.native_power_notice();
            let input_source = state.secure_input_source_indicator();
            let secure_pointer = (software_cursor && session_screen != SessionScreen::Sleeping).then(|| state.pointer_screen_position());
            let ui_due = secure_ui_pending && now >= next_frame;
            let entrance_due = secure_entrance.pending() && now >= next_frame;
            let must_paint = secure_black_pending || ui_due || entrance_due || last_secure_size != Some(size)
                || last_secure_scale != Some(state.scale.to_bits())
                || last_secure_host_epoch != Some(host_epoch) || clock_changed
                || last_secure_feedback != Some(feedback) || last_secure_auth != Some(auth)
                || last_secure_menu!=power || last_secure_help!=Some(help) || last_secure_notice!=Some(notice)
                || last_secure_input_source != Some(input_source) || last_secure_pointer != secure_pointer;
            // Respect the finite one-frame barrier even if a host redraw or
            // unrelated client's commit wakes the event loop early.
            if must_paint && (secure_black_pending || !secure_ui_pending || ui_due)
                && size.w > 0 && size.h > 0 {
                backend.set_extended(false);
                let paint_result = (|| -> Result<(), Box<dyn Error>> {
                    let damage = Rectangle::from_size(size);
                    // Present black immediately on entering a secure state,
                    // before font loading or allocating the optional lock UI.
                    if secure_black_pending {
                        {
                            let (renderer, mut framebuffer) = backend.bind()?;
                            let mut frame = renderer.render(&mut framebuffer, size, transform)?;
                            frame.clear(Color32F::new(0.,0.,0.,1.), &[damage])?;
                            // Security transition: do not discard Smithay's
                            // completion fence before submitting the black buffer.
                            frame.finish()?.wait()?;
                        }
                        // Full non-damage swap. A client-derived retained
                        // backing buffer must never be used for this scene.
                        backend.submit(None)?;
                        state.native_secure_presented();
                        // NativeOutput::submit returns only after the matching
                        // CRTC page flip; close the delay only for this exact
                        // prepare generation, never a prior secure frame.
                        if let Some(token)=state.take_native_sleep_black(){
                            if let Some(guard)=native_sleep_guard.as_ref(){guard.acknowledge(token);}
                        }
                        secure_black_pending = false;
                        secure_ui_pending = matches!(session_screen, SessionScreen::Locked | SessionScreen::Login);
                        if trace_session {
                            eprintln!("session secure black submitted screen={session_screen:?}");
                            if !secure_ui_pending {
                                eprintln!("session secure frame screen={session_screen:?} size={}x{} ui=0 clients=0 opacity=0",size.w,size.h);
                            }
                        }
                    } else {
                        let logical_w=(f64::from(size.w)/state.scale).round().max(1.) as u32;
                        let logical_h=(f64::from(size.h)/state.scale).round().max(1.) as u32;
                        let layout=veyra_shell::Layout::new(logical_w,logical_h);
                        let (date,time)=clock.as_ref().map_or(("",""), |c|(c.lock_date.as_str(),c.time.as_str()));
                        let dark=veyra_ui::theme::is_dark(veyra_ui::theme::load().ok().flatten().unwrap_or(veyra_ui::theme::ThemeChoice::Auto));
                        let view=veyra_shell::LockScreenView {
                            screen:session_screen,
                            language:if state.native_policy.is_some(){veyra_shell::LoginLanguage::from_locale(&std::env::var("LANG").unwrap_or_default())}else{Default::default()},
                            date:if state.native_policy.is_some(){crate::clock_status::localized_lock_date(veyra_shell::LoginLanguage::from_locale(&std::env::var("LANG").unwrap_or_default())).unwrap_or_else(||date.to_owned())}else{date.to_owned()}, time:time.to_owned(),
                            primary_hovered:feedback.0, primary_pressed:feedback.1, primary_focused:feedback.2,
                            auth,
                            power_notice:notice,
                            login_power:power.is_some(),
                            preview_notice:None,
                            account_name:state.native_policy.as_ref().map(|p|p.user.clone()),
                            input_source,
                            caps_lock:state.session_caps_lock(),
                            password_help_open:help,
                            battery_percent:monitor.as_ref().and_then(|m|m.snapshot()).map(|b|b.percent),
                            battery_charging:monitor.as_ref().and_then(|m|m.snapshot()).is_some_and(|b|b.state==crate::power_status::ChargeState::Charging),
                            network_connected:wifi.as_ref().and_then(|m|match m.snapshot().status {
                                wifi_status::Status::Connected=>Some(true),
                                wifi_status::Status::Disconnected|wifi_status::Status::Disabled=>Some(false),
                                _=>None,
                            }),
                        };
                        let opacity = secure_entrance.opacity(now);
                        let ui = {
                            let (renderer,mut framebuffer)=backend.bind()?;
                            session_render.prepare_secure(renderer,layout,size,state.scale,dark,view,power);
                            if secure_pointer.is_some() { cursor_atlas.prepare(renderer,state.scale,cursor)?; }
                            let mut frame=renderer.render(&mut framebuffer,size,transform)?;
                            let ui=session_render.draw_secure(&mut frame,size,state.scale,opacity)?;
                            if software_cursor && session_screen != veyra_shell::SessionScreen::Sleeping {
                                cursor_atlas.draw(&mut frame, state.pointer_screen_position(), state.scale, size, cursor)?;
                            }
                            frame.finish()?.wait()?;
                            ui
                        };
                        backend.submit(None)?;
                        secure_ui_pending = false;
                        if ui {
                            secure_entrance.presented(opacity, Instant::now());
                        } else {
                            // The black fallback needs no animation retry.
                            secure_entrance.cancel();
                        }
                        if trace_session { eprintln!("session secure frame screen={session_screen:?} size={}x{} ui={} clients=0 opacity={}",size.w,size.h,u8::from(ui),if ui {opacity} else {0}); }
                        if trace_session&&ui&&last_secure_menu!=power{
                            if let Some(p)=power{eprintln!("secure power view {:?} available={:?} screen={session_screen:?}",p.menu,p.available);}
                        }
                    }
                    Ok(())
                })();
                if let Err(error) = paint_result {
                    // If even a black clear/submit fails, hiding the enclosing
                    // nested window is safer than exposing its last client frame.
                    backend.hide_on_secure_failure();
                    return Err(error);
                }
                last_secure_size=Some(size);
                last_secure_scale=Some(state.scale.to_bits());
                last_secure_host_epoch=Some(host_epoch);
                last_secure_feedback=Some(feedback);
                last_secure_auth=Some(auth);last_secure_menu=power;last_secure_help=Some(help);last_secure_notice=Some(notice);
                last_secure_input_source=Some(input_source);
                last_secure_pointer=secure_pointer;
                // Measure the secure barrier after the actual submit, not
                // before font upload or GPU work. The optional entrance is
                // finite; sleeping stays event-driven and black.
                next_frame=Instant::now()+MIN_FRAME_INTERVAL;
            }
            last_session_screen=session_screen;
            last_power_modal=power_modal;
            state.dirty=false;
            display.flush_clients()?;
            continue;
        }
        last_session_screen=session_screen;
        last_power_modal=power_modal;
        state.tick_notifications(now, epoch.elapsed().as_millis() as u32);
        state.tick_arrange_popup(now);
        state.tick_control_hover(now);
        state.dirty |= clock_changed;
        let base_layout = state.dock_layout();
        if desktop_enabled {
            if dock_motion_revision != state.dock_revision() {
                let roster = state.dock_slot_ids();
                motion.remap_external(&motion_roster, &roster);
                motion_roster = roster;
                dock_motion_revision = state.dock_revision();
            }
            if motion_native != base_layout.dock_apps() {
                motion_native = base_layout.dock_apps();
                motion.retain_native(motion_native);
            }
            dock_visibility.set_visible(
                state.dock_visibility_target(dock_visibility.visible()), now, dock_reduced,
            );
            let (x, target) = if dock_visibility.visible() && !power_modal {
                state.dock_motion_input()
            } else {
                (None, None)
            };
            if state.dock_context_view().is_some() || !dock_visibility.visible() {
                motion.dismiss_label();
            }
            motion.set_paused(state.dock_pressed(), now);
            roster_motion.set_paused(state.dock_pressed(), now);
            motion.set_target_all(
                target,
                growth_all(&base_layout, x.filter(|_| !dock_reduced)),
                x.is_some() && !dock_reduced,
                now,
            );
            roster_motion.update_presented(
                base_layout,
                &motion_roster,
                now,
                dock_reduced,
                last_layout.with_dock_y_offset(0),
                last_presentation,
                motion.presentation(now),
            );
        }
        let layout = if desktop_enabled {
            dock_visibility.layout(
                roster_motion.layout(now).with_right_steps(motion.presentation(now).right_steps), now
            )
        } else {
            base_layout
        };
        let layout_changed = layout != last_layout;
        let (launch, _) = state.launch_feedback(now);
        let launch_changed = launch != last_launch;
        let presentation = motion
            .presentation(now)
            .visible_with_menu(state.dock_context_view().is_some());
        if state.current_space() != last_space {
            last_space = state.current_space();
            window_motions.clear();
            state.set_window_animation_input_block(Vec::new());
        }
        for transition in state.take_window_transitions() {
            if power_modal { continue; }
            if !state
                .tiles
                .iter()
                .any(|tile| tile.window == transition.window && state.tile_on_current_space(tile))
            {
                continue;
            }
            if transition.kind != WindowTransitionKind::FirstMap && state
                .tiles
                .iter()
                .any(|tile| tile.window == transition.window && tile.ssd_negotiated())
            {
                // Only the fresh-map transform composites the server header and body.
                // Other SSD transitions remain immediate.
                continue;
            }
            let app = state.window_transition_app(&transition.window);
            window_motions.start(
                transition,
                app,
                now,
                layout,
                (
                    last_presentation.factors(),
                    last_presentation.external_factors(),
                ),
            );
        }
        let window_motion_running = window_motions.running();
        let overview_motion_running = state.overview_frame_due() || state.space_slide_due();
        let notification_motion = state.notification_motion_frame(now);
        let motion_changed =
            notification_motion.is_some() && notification_motion != last_notification_motion;
        if (state.dirty
            || launch_changed
            || presentation != last_presentation
            || layout_changed
            || motion_changed
            || window_motion_running
            || overview_motion_running
            || (power_modal && power_entrance.pending()))
            && now >= next_frame
        {
            let control_hover_pose = state.control_data().slider_hover;
            let factors = presentation.factors();
            let external = presentation.external_factors();
            let pose = (factors, external);
            window_motions.settle(&state.tiles, now);
            let size = backend.size();
            if size.w == 0 || size.h == 0 {
                state.dirty = false;
                last_presentation = presentation;
                last_layout = layout;
                last_launch = launch;
                next_frame = now + MIN_FRAME_INTERVAL;
                continue;
            }
            let damage = Rectangle::from_size(size);
            let frame_start = Instant::now();
            let mut age = None;
            let mut pose_tag = String::new();
            let mut selection = Selection::new(redraw_mode);
            let mut plan_us = 0;
            // Age is tied to the selected output target and this present only.
            let age_source = backend.age_source();
            let mut plan = DamagePlan::full(damage, if partial_redraw { "scene" } else { "off" });
            let mut updates_us = 0;
            let mut repaint_with_fallback = false;
            let mut power_glass_drawn = false;
            let power_opacity = power_entrance.opacity(now);
            let overview_active = state.overview_frame(now).is_some();
            let slide_active = state.space_slide_due();
            let fullscreen_owner = state
                .fullscreen_owner_on_output((0,0).into())
                .filter(|_| !overview_active && !slide_active)
                .cloned();
            let immersive = fullscreen_owner.is_some() && !state.workspace_modal();
            // Only ordinary desktop frames have independent secondary
            // scenes. Protected/power modal frames mirror the safe primary
            // scene, never a stale independent client texture.
            let extended=backend.desktop_extended()&&state.output_layout().is_some_and(|l|l.outputs().len()>1)&&!power_modal;
            backend.set_extended(extended);
            let secondary_heads=if extended{state.output_layout().unwrap().outputs().iter().skip(1).copied().collect::<Vec<_>>()}else{Vec::new()};
            let draw_result=(|| -> Result<(),Box<dyn Error>> {
                let (renderer, mut framebuffer) = backend.bind()?;
                if let Some(view) = power_view.clone() {
                    let dialog_dark = veyra_ui::theme::is_dark(veyra_ui::theme::load().ok().flatten().unwrap_or(veyra_ui::theme::ThemeChoice::Auto));
                    session_render.prepare_dialog(renderer,base_layout,size,state.scale,dialog_dark,view);
                }
                // Compile the overview's small shape/clip shaders ahead of
                // its first input-driven frame, rather than stalling the
                // first window transition. The renderer guards warm-up once.
                if desktop.is_some() {
                    overview_render.warm(renderer);
                }
                let dark = state.workspace_modal()
                    && veyra_ui::theme::is_dark(
                        veyra_ui::theme::load()
                            .ok()
                            .flatten()
                            .unwrap_or(veyra_ui::theme::ThemeChoice::Auto),
                    );
                let mut overview_prepared = if let Some((_, hovered, progress)) =
                    state.overview_frame(now)
                    && let Some(layout) = state.overview_display_layout(now)
                {
                    Some(overview_render.prepare(
                        renderer,
                        &layout,
                        &state,
                        hovered,
                        state.scale,
                        dark,
                        progress,
                    )?)
                } else {
                    if !slide_active {
                        overview_render.clear();
                    }
                    None
                };
                let spaces_prepared =
                    if let Some((space_layout, view)) = state.spaces_render_view(now) {
                        let dragged = view.drag.as_ref().map(|(window, _)| window.clone());
                        if let (Some(prepared), Some(window)) =
                            (&mut overview_prepared, dragged.as_ref())
                        {
                            prepared.hide_dragged(window);
                        }
                        let progress = state.overview_frame(now).map_or(1., |(_, _, p)| p);
                        Some(overview_render.prepare_spaces(
                            renderer,
                            &state,
                            &space_layout,
                            view,
                            state.scale,
                            dark,
                            progress,
                        )?)
                    } else {
                        None
                    };
                let slide_prepared = if let Some((from, to, reverse, progress, origin)) =
                    state.space_slide_frame(now)
                {
                    let logical = (
                        (f64::from(size.w) / state.scale).round() as i32,
                        (f64::from(size.h) / state.scale).round() as i32,
                    )
                        .into();
                    Some(overview_render.prepare_slide(
                        renderer,
                        &state,
                        from,
                        to,
                        reverse,
                        progress,
                        logical,
                        state.scale,
                        dark,
                        origin,
                    )?)
                } else {
                    None
                };
                let raster_scale = if size.w <= 2048 && size.h <= 2048 {
                    (state.scale.ceil() as u32).clamp(1, 2)
                } else {
                    1
                };
                switcher_render.prepare(
                    renderer,
                    state.switcher_view(),
                    size,
                    state.scale,
                    raster_scale,
                    dark,
                )?;
                if desktop.is_some() {
                    switcher_render.warm(renderer, size);
                }
                let mut elements = Vec::new();
                let mut minimized_overlay = Vec::new();
                let mut transitioning = Vec::new();
                let mut external_backdrops = Vec::new();
                let mut ssd_elements = Vec::new();
                let mut chrome_dark = None;
                external_headers.prune(&state.tiles);
                for tile in state.tiles.iter().rev().filter(|tile| {
                    !overview_active
                        && !slide_active
                        && state.tile_on_current_space(tile)
                        && (!immersive
                            || fullscreen_owner
                                .as_ref()
                                .is_none_or(|w| state.fullscreen_member(&tile.window, w)))
                }) {
                    if let Some(decoration) = state.external_decoration(tile) {
                        let dark = *chrome_dark.get_or_insert_with(|| {
                            let theme = veyra_ui::theme::load()
                                .ok()
                                .flatten()
                                .unwrap_or(veyra_ui::theme::ThemeChoice::Auto);
                            veyra_ui::theme::is_dark(theme)
                        });
                        if let Some(header) = external_headers.element(
                            renderer,
                            &tile.window,
                            &decoration,
                            state.scale,
                            dark,
                        ) {
                            let start = elements.len();
                            if let Some((WindowTransitionKind::FirstMap, visual)) =
                                window_motions.frame(&tile.window, now, layout, pose)
                            {
                                if windows::transformed_external_tile(
                                    renderer, tile, state.scale, header, visual, &mut elements,
                                ) {
                                    transitioning.push(visual.logical_cover());
                                    if adaptive {
                                        selection.observe_motion(false);
                                    }
                                    window_motions.report(WindowTransitionKind::FirstMap, visual, state.scale);
                                } else {
                                    external_backdrops.push(decoration.bounds);
                                }
                            } else {
                                windows::external_tile(
                                    renderer, tile, state.scale, header, &mut elements,
                                );
                                external_backdrops.push(decoration.bounds);
                            }
                            if partial_redraw {
                                ssd_elements.extend(elements[start..].iter().map(|e| e.id().clone()));
                            }
                            continue;
                        }
                    } else if let Some((kind, visual)) =
                        window_motions.frame(&tile.window, now, layout, pose)
                    {
                        transitioning.push(visual.logical_cover());
                        let target = if kind == WindowTransitionKind::Minimize {
                            &mut minimized_overlay
                        } else {
                            &mut elements
                        };
                        let start = target.len();
                        target.extend(
                            windows::transformed(
                                renderer,
                                &tile.window,
                                tile.pos,
                                state.scale,
                                visual,
                            )
                            .into_iter()
                            .map(windows::SceneElement::from),
                        );
                        if adaptive {
                            // An empty surface tree or a second transition
                            // cannot qualify for the single-restore cost vote.
                            selection.observe_motion(
                                kind == WindowTransitionKind::Restore && target.len() > start,
                            );
                        }
                        window_motions.report(kind, visual, state.scale);
                        continue;
                    }
                    if state.tile_visible(tile) {
                        let normal: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                            tile.window.render_elements(
                                renderer,
                                tile.pos.to_physical_precise_round(state.scale),
                                state.scale.into(),
                                1.,
                            );
                        elements.extend(
                            normal
                                .into_iter()
                                .map(windows::ordinary)
                                .map(windows::SceneElement::from),
                        );
                    }
                }
                minimized_overlay.append(&mut elements);
                let elements = minimized_overlay;
                let mut thumbs = Vec::new();
                if !immersive && desktop.is_some() {
                    let retained = windows::retained_thumbnails(&state, layout, pose);
                    let rects = retained
                        .each_ref()
                        .map(|entry| entry.as_ref().map(|(_, r)| *r));
                    for (idx, entry) in retained.into_iter().enumerate() {
                        if let Some((window, rect)) = entry {
                            thumbs.extend(windows::transformed(
                                renderer,
                                &window,
                                (0, 0).into(),
                                state.scale,
                                windows::Visual::normal(windows::shell_rect(rect)),
                            ));
                            if window_motions.trace() && last_thumbnails[idx] != Some(rect) {
                                eprintln!(
                                    "window dock thumbnail app={} at={},{} size={}x{}",
                                    veyra_shell::App::ALL[idx].app_id(),
                                    rect.x,
                                    rect.y,
                                    rect.width,
                                    rect.height
                                );
                            }
                        }
                    }
                    last_thumbnails = rects;
                }
                let prepare_start = Instant::now();
                if let (Some(shell), Some(status)) = (&mut desktop, state.desktop_status()) {
                    shell.update(
                        renderer,
                        size,
                        state.scale,
                        status,
                        layout,
                        presentation,
                        launch,
                        state.external_dock_items(),
                        // Match the actual window stack, sampled before shell overlays.
                        // Give new visible chrome first claim on the shader's small region budget.
                        external_backdrops
                            .into_iter()
                            .chain(
                                state
                                    .dock_windows()
                                    .filter(|_| !overview_active && !slide_active),
                            )
                            .chain(transitioning)
                            .chain(state.overview_frame(now).into_iter().flat_map(
                                |(layout, _, p)| {
                                    layout.entries.iter().map(move |entry| entry.rect_at(p))
                                },
                            )),
                    )?;
                    let active_app = if fixture_open.starts_with("file-menu")
                        || fixture_open.starts_with("app-menu-")
                    {
                        Some(veyra_shell::App::Files)
                    } else if slide_active {
                        state.slide_active_app()
                    } else {
                        state.desktop_active_app()
                    };
                    let power = if capture.is_some() {
                        let charging = fixture_open == "battery-charging";
                        Some(crate::power_status::BatteryStatus {
                            percent: 74,
                            state: if charging {
                                ChargeState::Charging
                            } else {
                                ChargeState::Discharging
                            },
                            plugged: Some(charging),
                        })
                    } else {
                        monitor.as_ref().and_then(|m| m.snapshot())
                    };
                    let battery = power.map(bar_battery);
                    let (clock_date, clock_time) =
                        clock.as_ref().map_or(("пн, 21 дек.", "12:34"), |clock| {
                            (clock.date.as_str(), clock.time.as_str())
                        });
                    let wifi_data = if state.status_open() == Some(veyra_shell::StatusPopup::Wifi) {
                        wifi.as_ref().map(|m| m.snapshot())
                    } else {
                        None
                    };
                    // Historical static V41 fixtures have no input menu; live
                    // sessions use only the compositor's verified XKB source.
                    let input_source = capture.is_none().then(|| state.input_source_indicator()).flatten();
                    let input_menu = capture.is_none().then(|| state.input_menu_view()).flatten();
                    let popup_kind = capture_open
                        .or_else(|| state.render_status_open(now))
                        .or_else(|| {
                            state
                                .notification_banner_hovered()
                                .map(|_| veyra_shell::StatusPopup::NotificationBanner)
                        });
                    let popup = match popup_kind {
                        Some(veyra_shell::StatusPopup::InputSource) => input_menu.as_ref().map(PopupData::InputSource),
                        Some(veyra_shell::StatusPopup::Battery) => {
                            power.map(popup_data).map(PopupData::Battery)
                        }
                        Some(veyra_shell::StatusPopup::Wifi) => {
                            // The existing visual_capture_size gate is debug
                            // and private Xvfb only; capture disables the real
                            // network monitor. No synthetic label in production.
                            let data = if capture.is_some() && fixture_open == "wifi" {
                                veyra_shell::WifiPopupData {
                                    status: veyra_shell::WifiStatus::Connected,
                                    network: Some("QA Network"),
                                }
                            } else {
                                wifi_popup_data(wifi_data.as_ref())
                            };
                            Some(PopupData::Wifi(data))
                        }
                        Some(veyra_shell::StatusPopup::Control) => Some(PopupData::Control(
                            if capture.is_some() {
                                veyra_shell::ControlPopupData {
                                    preview: true,
                                    ..Default::default()
                                }
                            } else {
                                let mut data = state.control_data();
                                data.slider_hover = control_hover_pose;
                                data.native_session = native_session;
                                data
                            },
                            if capture.is_some() {
                                None
                            } else {
                                state.connected_wifi_label()
                            },
                        )),
                        Some(veyra_shell::StatusPopup::Spotlight) => {
                            let view = match fixture_open.as_str() {
                                "spotlight-empty" => {
                                    Cow::Owned(veyra_shell::SpotlightView::default())
                                }
                                "spotlight-filled" => {
                                    Cow::Owned(veyra_shell::SpotlightView::preview("фай"))
                                }
                                _ => Cow::Borrowed(state.spotlight_view()),
                            };
                            Some(PopupData::Spotlight(view))
                        }
                        Some(veyra_shell::StatusPopup::AppMenu(kind)) => {
                            let hover = if fixture_open == "file-menu-hover" {
                                Some(1)
                            } else if capture_app_menu.is_some() && fixture_open.ends_with("-hover")
                            {
                                Some(usize::from(kind == veyra_shell::AppMenuKind::View))
                            } else {
                                state.app_menu_hover()
                            };
                            Some(PopupData::AppMenu(
                                kind,
                                hover,
                                matches!(
                                    kind,
                                    veyra_shell::AppMenuKind::File
                                        | veyra_shell::AppMenuKind::Window
                                )
                                .then(|| state.file_menu_availability())
                                .flatten(),
                                capture_app_menu.is_none()
                                    && kind == veyra_shell::AppMenuKind::Window
                                    && !state.window_commands_available(),
                            ))
                        }
                        Some(veyra_shell::StatusPopup::NotificationBanner) => {
                            let hovered = state.notification_banner_hovered().unwrap_or(false);
                            if capture.is_some() || state.notification_demo() {
                                Some(PopupData::NotificationBanner(hovered))
                            } else {
                                state
                                    .live_notification_banner()
                                    .map(|item| PopupData::LiveNotificationBanner(hovered, item))
                            }
                        }
                        Some(veyra_shell::StatusPopup::Notifications) => {
                            use veyra_shell::{NotificationClock, NotificationView};
                            let view = match fixture_open.as_str() {
                                "notifications-default" => NotificationView::Default,
                                "notifications-expanded" => NotificationView::Expanded,
                                "notifications-cleared" => NotificationView::Cleared,
                                _ => state.notification_view(),
                            };
                            let widgets = clock.as_ref().and_then(|c| c.notifications).unwrap_or(
                                NotificationClock {
                                    year: 2026,
                                    month: 12,
                                    day: 21,
                                    hour: 12,
                                    minute: 34,
                                },
                            );
                            if capture.is_some() || state.notification_demo() {
                                Some(PopupData::Notifications(view, widgets))
                            } else {
                                Some(PopupData::LiveNotifications(
                                    state.live_notifications(),
                                    widgets,
                                ))
                            }
                        }
                        None => None,
                    };
                    shell.capture_slide_bar(slide_active);
                    let regions = shell.update_bar(
                        renderer,
                        veyra_shell::BarState {
                            active_app,
                            battery,
                            clock_date,
                            clock_time,
                            input_source,
                        },
                        popup,
                        state.file_menu_availability(),
                        input_menu.as_ref(),
                    )?;
                    state.set_status_regions(regions);
                    shell.update_arrange_layer(renderer, state.arrange_menu());
                    if let Some(downloads) = state.downloads_view() {
                        shell.update_downloads_stack(renderer, &downloads, state.scale);
                    } else {
                        shell.update_dock_context(renderer, state.dock_context_view());
                    }
                    shell.update_dock_remove_hint(renderer, state.dock_remove_hint());
                    shell.prepare_popup_glass(
                        renderer,
                        size,
                        state.scale,
                        notification_motion.map(|(_, f)| f),
                    );
                }
                if let Some(shell) = &desktop {
                    overview_render.prepare_strip_cache(
                        renderer,
                        shell.overview_wallpaper(),
                        size,
                        state.scale,
                        shell.overview_wallpaper_dark(),
                    );
                }
                if trace_perf {
                    updates_us = prepare_start.elapsed().as_micros();
                }
                if software_cursor { cursor_atlas.prepare(renderer,state.scale,cursor)?; }
                let mut frame = renderer.render(&mut framebuffer, size, transform)?;
                if report_renderer {
                    // Query once on the actual draw context, before the first
                    // presented frame; no sampling/GL state changes in motion.
                    let name = frame.with_context(|gl| unsafe {
                        // GL_RENDERER is a borrowed NUL-terminated static GL string
                        // while the context is current; own it before returning.
                        let p = gl.GetString(smithay::backend::renderer::gles::ffi::RENDERER);
                        if p.is_null() {
                            None
                        } else {
                            Some(
                                std::ffi::CStr::from_ptr(p.cast())
                                    .to_string_lossy()
                                    .into_owned(),
                            )
                        }
                    })?;
                    eprintln!(
                        "desktop perf gl_renderer={}",
                        name.as_deref().unwrap_or("unknown")
                    );
                    report_renderer = false;
                }

                if trace_window_pose {
                    pose_tag.push_str(" window_pose=");
                    for e in &elements {
                        ElementStamp::write_pose(e, state.scale, &mut pose_tag);
                    }
                    pose_tag.push('/');
                    for e in &thumbs {
                        ElementStamp::write_pose(e, state.scale, &mut pose_tag);
                    }
                }
                if partial_redraw {
                    let planning_start = trace_perf.then(Instant::now);
                    let eligible = !immersive
                        && !power_modal
                        && !state.workspace_modal()
                        && !overview_motion_running
                        && !overview_active
                        && !slide_active
                        && notification_motion.is_none()
                        && !state.control_hover_running()
                        && state.dock_drop_marker().is_none()
                        && state.dock_remove_hint().is_none()
                        && !state.dock_pressed()
                        && fixture_frames == 0
                        && elements.len() + thumbs.len() <= 128;
                    let scene = desktop.as_ref().filter(|_| eligible).and_then(|shell| {
                        Some((
                            size,
                            state.scale.to_bits(),
                            state.current_space(),
                            host_damage_epoch.get(),
                            state.popup_scene_revision,
                            shell.non_dock_signature()?,
                        ))
                    });
                    let bounds = scene
                        .as_ref()
                        .and_then(|_| desktop.as_ref()?.dock_damage_bounds(size, state.scale));
                    let dock_revision = desktop
                        .as_ref()
                        .and_then(|shell| shell.dock_scene_revision());
                    // Cheap, negative-only preflight. A width/height guess may
                    // veto an unprofitable frame, but can NEVER authorize a
                    // reuse; acceptance still requires the full stamp/journal.
                    let dock_eligible = thumbs.is_empty() && !window_motion_running;
                    // Stable Dock sweeps: compare the real element fields in
                    // place. No per-frame clone of IDs/opaque lists and no
                    // extra coarse geometry snapshot. A non-match still
                    // requires a complete capture/certification or full paint.
                    let reuse_underlay = adaptive
                        && elements.len() <= crate::redraw_policy::MAX_ELEMENTS
                        && !state.dirty
                        && (presentation != last_presentation || layout_changed || launch_changed)
                        && dock_eligible
                        && last_dock_eligible
                        && scene.is_some()
                        && last_scene == scene
                        && last_windows.as_ref().is_some_and(|w| {
                            w.matches_dock_underlay(&elements, state.scale, &ssd_elements)
                        });
                    let mut veto = false;
                    if adaptive {
                        if elements.len() + thumbs.len() > crate::redraw_policy::MAX_ELEMENTS {
                            selection.why = "complex";
                            plan = DamagePlan::full(damage, "auto-complex");
                            veto = true;
                            previous_probe.reset();
                            scratch_probe.reset();
                        } else if scene.is_none() {
                            veto = true;
                            previous_probe.reset();
                            scratch_probe.reset();
                        } else if !reuse_underlay {
                            scratch_probe.collect(&elements, &thumbs, state.scale);
                            if last_scene == scene
                                && let Some((kind, mut lower)) = previous_probe.lower(
                                    &scratch_probe,
                                    damage,
                                    window_motion_running,
                                )
                            {
                                if let (Some(before), Some(after)) = (last_bounds, bounds) {
                                    let optical = before.merge(after);
                                    if lower.overlaps(optical)
                                        || before != after
                                        || dock_revision.is_none()
                                        || dock_revision != last_dock_revision
                                    {
                                        lower = lower.merge(optical);
                                    }
                                }
                                let kind = selection.cost_kind(kind);
                                selection.candidate(kind, lower, "lower");
                                if !crate::redraw_policy::area_useful(damage, lower, kind) {
                                    veto = true;
                                    selection.why = "area";
                                    plan = DamagePlan::full(damage, "auto-area");
                                }
                            }
                            std::mem::swap(&mut previous_probe, &mut scratch_probe);
                        }
                    }
                    if !veto && !force_unknown_age {
                        age = age_source.bound_age(&frame);
                    }
                    if adaptive && !veto && !matches!(age, Some(1..=3)) {
                        veto = true;
                        selection.why = "age";
                        plan = DamagePlan::full(damage, "auto-age");
                    }
                    let windows = scene
                        .as_ref()
                        .filter(|_| !veto && !reuse_underlay)
                        .and_then(|_| {
                            Some(DamageWindows {
                                surfaces: elements
                                    .iter()
                                    .map(|e| {
                                        ElementStamp::capture(
                                            e,
                                            state.scale,
                                            ssd_elements.contains(e.id()),
                                        )
                                    })
                                    .collect::<Option<Vec<_>>>()?,
                                thumbs: thumbs
                                    .iter()
                                    .map(|e| ElementStamp::capture(e, state.scale, false))
                                    .collect::<Option<Vec<_>>>()?,
                            })
                        });
                    // xdg-popup trees are legal backdrop surfaces but transitions
                    // involving a popup are not included in the moving-window gate.
                    let window_eligible = !veto
                        && scene.is_some()
                        && (thumbs.is_empty() || window_motion_running)
                        && !state
                            .tiles
                            .iter()
                            .filter(|t| state.tile_on_current_space(t))
                            .any(|t| {
                                t.window.toplevel().is_some_and(|top| {
                                    smithay::desktop::PopupManager::popups_for_surface(
                                        top.wl_surface(),
                                    )
                                    .next()
                                    .is_some()
                                })
                            });
                    if !veto
                        && scene.is_some()
                        && scene == last_scene
                        && let (Some(before), Some(after)) = (last_bounds, bounds)
                    {
                        if !state.dirty
                            && (presentation != last_presentation || layout_changed || launch_changed)
                            && dock_eligible
                            && last_dock_eligible
                            && (reuse_underlay
                                || last_windows
                                    .as_ref()
                                    .zip(windows.as_ref())
                                    .is_some_and(|(a, b)| a == b))
                        {
                            plan = journal.dock(damage, before, after, age);
                        } else if window_eligible
                            && last_window_eligible
                            && let Some((region, reason)) = last_windows
                                .as_ref()
                                .zip(windows.as_ref())
                                .and_then(|(a, b)| a.change(b, damage, window_motion_running))
                        {
                            plan = journal.window(
                                damage,
                                region,
                                (before, after),
                                before != after
                                    || dock_revision.is_none()
                                    || dock_revision != last_dock_revision,
                                age,
                                reason,
                            );
                        }
                    }
                    if adaptive {
                        plan = selection.final_plan(damage, plan);
                    } else if plan.is_partial() {
                        selection.candidate(plan.reason, plan.paint, "certified");
                    }
                    if let Some(t0) = planning_start {
                        plan_us = t0.elapsed().as_micros();
                    }
                    last_scene = scene;
                    if !reuse_underlay || veto {
                        last_windows = windows;
                    }
                    last_bounds = bounds;
                    last_dock_revision = dock_revision;
                    last_window_eligible = window_eligible;
                    last_dock_eligible = dock_eligible;
                }
                // Keep all original full-quad texture coordinates; a *physical*
                // GL scissor clips fragment writes, not the texture interpolation.
                // In particular: reconstruct wallpaper + windows BEFORE the
                // unchanged live glass reads its complete padded source.
                let mut paint = |frame: &mut GlesFrame<'_, '_>| -> Result<(), GlesError> {
                    let background = if immersive {
                        Color32F::new(0., 0., 0., 1.)
                    } else {
                        Color32F::new(0.065, 0.081, 0.12, 1.0)
                    };
                    frame.clear(background, &[damage])?;
                    // Exercise both compositor shader pipelines on this target
                    // once. Evaluate both warm-ups, then erase their tiny patches
                    // before the wallpaper and any swap.
                    if desktop.is_some() {
                        let warmed = overview_render.warm_frame(frame, size)
                            | switcher_render.warm_frame(frame);
                        if warmed {
                            frame.clear(background, &[damage])?;
                        }
                    }
                    if !immersive
                        && !slide_active
                        && let Some(shell) = &desktop
                    {
                        shell.background(frame, state.scale, size)?;
                    }
                    if let Some(prepared) = &slide_prepared {
                        overview_render.draw_slide(
                            frame,
                            prepared,
                            state.scale,
                            damage,
                            desktop
                                .as_ref()
                                .and_then(|shell| shell.overview_wallpaper()),
                        )?;
                        if let Some(shell) = &mut desktop {
                            repaint_with_fallback = shell.workspace_slide_foreground(
                                frame,
                                state.scale,
                                prepared.offsets(),
                                prepared.zooming(),
                            )?;
                            if !thumbs.is_empty() {
                                draw_render_elements(frame, state.scale, &thumbs, &[damage])?;
                            }
                        }
                    } else if let Some(prepared) = &overview_prepared {
                        overview_render.draw(
                            frame,
                            prepared,
                            state.scale,
                            damage,
                            desktop
                                .as_ref()
                                .and_then(|shell| shell.overview_wallpaper()),
                        )?;
                        if let Some(prepared) = &spaces_prepared {
                            overview_render.draw_spaces_view(
                                frame,
                                prepared,
                                state.scale,
                                damage,
                                desktop
                                    .as_ref()
                                    .and_then(|shell| shell.overview_wallpaper()),
                            )?;
                        }
                        if let Some(shell) = &mut desktop {
                            repaint_with_fallback =
                                shell.overview_dock_foreground(frame, state.scale)?;
                            if !thumbs.is_empty() {
                                draw_render_elements(frame, state.scale, &thumbs, &[damage])?;
                            }
                        }
                    } else {
                        draw_render_elements(frame, state.scale, &elements, &[damage])?;
                        if !immersive && let Some(shell) = &mut desktop {
                            repaint_with_fallback = shell.foreground(frame, state.scale)?;
                            if !thumbs.is_empty() {
                                draw_render_elements(frame, state.scale, &thumbs, &[damage])?;
                            }
                            shell.arrangement_foreground(frame, state.scale)?;
                            if let Some(marker) = state.dock_drop_marker() {
                                let dest = Rectangle::<i32, smithay::utils::Logical>::new(
                                    (marker.x, marker.y).into(),
                                    (marker.width as i32, marker.height as i32).into(),
                                )
                                .to_physical_precise_round(state.scale);
                                frame.draw_solid(
                                    dest,
                                    &[Rectangle::from_size(dest.size)],
                                    Color32F::new(0.28, 0.64, 1., 1.),
                                )?;
                            }
                            shell.dock_remove_hint_foreground(frame, state.scale)?;
                            shell.dock_context_foreground(frame, state.scale)?;
                        }
                    }
                    switcher_render.draw(frame, state.scale)?;
                    if power_modal { power_glass_drawn = session_render.draw_dialog(frame,size,state.scale,power_opacity)?; }
                    Ok(())
                };
                if !plan.is_partial() {
                    paint(&mut frame)?;
                } else if crate::desktop_render::with_damage_scissor(
                    &mut frame, size, plan.paint, &mut paint,
                )?
                .is_none()
                {
                    plan = DamagePlan::full(damage, "scissor");
                    paint(&mut frame)?;
                }
                if software_cursor && state.pointer_on_primary(){
                    cursor_atlas.draw(&mut frame, state.pointer_screen_position(), state.scale, size, cursor)?;
                }
                let sync = frame.finish()?;
                if software_cursor { sync.wait()?; }
                Ok(())
            })();
            if let Err(error)=draw_result {
                if display_runtime.failed_submit(&mut backend,&mut state,Instant::now()){
                    state.dirty=true;continue;
                }
                return Err(error);
            }
            // Each renderer target is distinct; there is no canvas stretching
            // or duplicate primary framebuffer in an extended desktop frame.
            for head in &secondary_heads{
                let result=(||->Result<(),Box<dyn Error>>{
                    let (renderer,mut target)=backend.bind_secondary(head.spec.id)?;
                    secondary_render.draw(renderer,&mut target,&state,head.logical.loc,head.spec.physical,
                        f64::from(head.spec.scale_percent)/100.,transform,cursor)
                })();
                if let Err(error)=result{
                    backend.hide_on_secure_failure();return Err(error);
                }
            }
            let submit_start = Instant::now();
            if let Err(error)=backend.submit(Some(&[plan.paint])){
                if display_runtime.failed_submit(&mut backend,&mut state,Instant::now()){
                    state.dirty=true;
                    continue;
                }
                return Err(error);
            }
            if partial_redraw {
                // A failed optical pipeline can change the next material; the
                // matte fallback must not inherit our certified history.
                if repaint_with_fallback {
                    last_bounds = None;
                    last_scene = None;
                    journal.presented(DamagePlan::full(damage, "material"));
                } else {
                    journal.presented(plan);
                }
            }
            if trace_perf {
                let tray = layout.visual_tray_precise_with_external(factors, external);
                eprintln!("dock tray presented width16={} x16={}",
                    (tray.width * 16.).round() as i32, (tray.x * 16.).round() as i32);
                let area =
                    |r: crate::dock_damage::Region| i64::from(r.size.w) * i64::from(r.size.h);
                eprintln!(
                    "desktop damage path={} fallback={} age={} draw_px={} submit_px={} output_px={} pose={:?}/{:?} label={:?} mode={} policy={} candidate_kind={} candidate_px={} candidate_scope={} plan_us={plan_us}{pose_tag} right_pose={:?}",
                    if plan.is_partial() { "partial" } else { "full" },
                    plan.reason,
                    age.map_or_else(|| "none".to_owned(), |n| n.to_string()),
                    area(plan.paint),
                    area(plan.paint),
                    area(damage),
                    presentation.steps,
                    presentation.external_steps,
                    presentation.target_label(),
                    redraw_mode.name(),
                    selection.why,
                    selection.kind,
                    selection.pixels,
                    selection.scope,
                    presentation.right_steps
                );
            }
            state.set_dock_factors(factors, external);
            state.dock_presented(layout);
            state.control_hover_presented(control_hover_pose);
            state.dock_context_presented();
            state.spotlight_presented();
            window_motions.presented(now, layout, pose);
            if trace_perf {
                let interval = last_frame_start.replace(frame_start).map_or(0, |previous| {
                    frame_start.saturating_duration_since(previous).as_micros()
                });
                eprintln!(
                    "dock perf interval_us={interval} update_us={updates_us} draw_us={} submit_us={} animated={}",
                    submit_start
                        .saturating_duration_since(frame_start)
                        .as_micros()
                        - updates_us,
                    submit_start.elapsed().as_micros(),
                    usize::from(
                        presentation != last_presentation
                            || layout_changed
                            || overview_motion_running
                            || state.control_hover_running()
                    )
                );
            }
            if trace_first_desktop_frame {
                eprintln!("desktop frame ready {}x{}", size.w, size.h);
                if capture.is_some() {
                    let logical_w = (f64::from(size.w) / state.scale).round() as u32;
                    let logical_h = (f64::from(size.h) / state.scale).round() as u32;
                    let choice = veyra_ui::theme::load()
                        .ok()
                        .flatten()
                        .unwrap_or(veyra_ui::theme::ThemeChoice::Auto);
                    let theme = if veyra_ui::theme::is_dark(choice) {
                        "dark"
                    } else {
                        "light"
                    };
                    eprintln!(
                        "visual capture logical={logical_w}x{logical_h} physical={}x{} scale={} theme={theme}",
                        size.w, size.h, state.scale
                    );
                    if let Some(kind) = capture_open {
                        eprintln!(
                            "visual fixture {} forced open",
                            crate::state::status_popup_name(kind)
                        );
                    }
                }
                trace_first_desktop_frame = false;
            }
            let ts = epoch.elapsed().as_millis() as u32;
            for tile in &state.tiles {
                if let Some(top) = tile.window.toplevel().filter(|_| {
                    if extended{
                        state.tile_present_on_any_output(tile)
                    }else{
                        state.tile_frame_visible(tile)
                            && (!immersive
                                || fullscreen_owner.as_ref().is_none_or(|w|state.fullscreen_member(&tile.window,w)))
                    }
                }) {
                    send_presented_tree_callbacks(top.wl_surface(), ts);
                    // xdg_popup is an independent surface tree, not a wl_subsurface
                    // of its parent. Chromium paints menu contents in the frame
                    // following its first (transparent) mapped popup buffer.
                    for (popup, _) in
                        smithay::desktop::PopupManager::popups_for_surface(top.wl_surface())
                    {
                        if state.xdg_popup_mapped(popup.wl_surface()) {
                            send_presented_tree_callbacks(popup.wl_surface(), ts);
                        }
                    }
                }
            }
            if fixture_frames > 0 {
                fixture_frames -= 1;
                if fixture_frames == 0 {
                    eprintln!("visual fixture stable");
                }
            }
            if power_modal {
                power_entrance.presented(power_opacity, Instant::now());
            }
            if trace_session && power_modal {
                if let Some(panel) = session_render.dialog_physical_bounds(state.scale) {
                    eprintln!("session power modal frame size={}x{} full={} glass={} panel={},{},{}x{} opacity={}",size.w,size.h,
                        u8::from(!plan.is_partial()),u8::from(power_glass_drawn),panel.loc.x,panel.loc.y,panel.size.w,panel.size.h,power_opacity);
                } else {
                    eprintln!("session power modal frame size={}x{} full={} glass=0 panel=none opacity={}",size.w,size.h,u8::from(!plan.is_partial()),power_opacity);
                }
            }
            state.dirty = repaint_with_fallback || fixture_frames > 0;
            // Publish clickable input rows only after their actual frame has
            // been submitted. Recompute hover if geometry changed, not while
            // an unrelated animation is drawing the same menu.
            state.set_input_menu_presented(if !immersive && !overview_active && !slide_active && !power_modal {
                desktop.as_ref().and_then(|shell|shell.presented_input_menu())
            } else { None });
            state.workspace_presented(now);
            state.space_slide_presented(now);
            if !overview_active && !slide_active {
                state.notification_presented(
                    notification_motion.map_or(0, |(_, frame)| frame.offset_x),
                    now,
                    ts,
                );
            }
            state.set_window_animation_input_block(window_motions.input_blocks(now, layout, pose));
            last_presentation = presentation;
            last_layout = layout;
            last_launch = launch;
            if let Some((kind, frame)) = notification_motion {
                if trace_notification_motion && motion_changed {
                    use crate::notification_motion::MotionKind;
                    let label = match kind {
                        MotionKind::Center => "center",
                        MotionKind::CenterExit => "center-exit",
                        MotionKind::Banner => "banner",
                    };
                    eprintln!(
                        "notification motion frame kind={label} x={} blur={}",
                        frame.offset_x, frame.backdrop_alpha
                    );
                }
                state.notification_motion_presented(frame, now, ts);
            }
            last_notification_motion = notification_motion;
            // Preserve the cadence across small event-loop overshoots; still
            // schedule from frame starts, not completion plus another wait.
            next_frame = next_desktop_frame(next_frame, frame_start);
        }
        if !motion_changed
            && let Some((_, frame)) = notification_motion
            && state.notification_motion_finished(now)
        {
            state.notification_motion_presented(frame, now, epoch.elapsed().as_millis() as u32);
        }
        display.flush_clients()?;
    }
    if let Some(store) = session_store
        && let Some(layout) = state.session_snapshot()
        && store.save(&layout).is_err()
    {
        eprintln!("Session layout not saved; existing file left untouched");
    }
    Ok(state.session_end_outcome())
}

fn bar_battery(power: crate::power_status::BatteryStatus) -> veyra_shell::BarBattery {
    // Golden Gate shows the bolt at 100% on external power as well as during
    // charging; the popup still reports the specific actual charge state.
    veyra_shell::BarBattery {
        percent: power.percent,
        charging: power.state == ChargeState::Charging
            || (power.state == ChargeState::Full && power.plugged == Some(true)),
    }
}

fn popup_data(power: crate::power_status::BatteryStatus) -> veyra_shell::BatteryPopupData {
    use veyra_shell::{BatteryPopupData, BatteryPowerSource as Source, BatteryStatus as Status};
    let source = match power.plugged {
        Some(true) => Source::Adapter,
        Some(false) => Source::Battery,
        None if power.state == ChargeState::Discharging => Source::Battery,
        None => Source::Unknown,
    };
    let status = match power.state {
        ChargeState::Charging => Status::Charging,
        ChargeState::Discharging => Status::Discharging,
        ChargeState::Full => Status::Full,
        ChargeState::NotCharging => Status::NotCharging,
        ChargeState::Unknown => Status::Unknown,
    };
    BatteryPopupData { source, status }
}

fn wifi_popup_data(data: Option<&wifi_status::Snapshot>) -> veyra_shell::WifiPopupData<'_> {
    use veyra_shell::WifiStatus;
    use wifi_status::Status;
    let status = match data.map(|snapshot| snapshot.status) {
        Some(Status::Connected) => WifiStatus::Connected,
        Some(Status::Disconnected) => WifiStatus::Disconnected,
        Some(Status::Disabled) => WifiStatus::Disabled,
        Some(Status::Unavailable) => WifiStatus::Unavailable,
        _ => WifiStatus::Unknown,
    };
    veyra_shell::WifiPopupData {
        status,
        network: data.and_then(|snapshot| snapshot.network.as_deref()),
    }
}

#[cfg(test)]
mod battery_icon_tests {
    use super::*;
    use crate::power_status::BatteryStatus;

    #[test]
    fn full_and_plugged_shows_bolt_without_claiming_it_is_charging() {
        let full = BatteryStatus {
            percent: 100,
            state: ChargeState::Full,
            plugged: Some(true),
        };
        assert!(bar_battery(full).charging);
        assert_eq!(popup_data(full).status, veyra_shell::BatteryStatus::Full);
        assert!(
            !bar_battery(BatteryStatus {
                plugged: Some(false),
                ..full
            })
            .charging
        );
        let charging = BatteryStatus {
            percent: 47,
            state: ChargeState::Charging,
            plugged: Some(true),
        };
        assert!(bar_battery(charging).charging);
        assert_eq!(
            popup_data(charging).status,
            veyra_shell::BatteryStatus::Charging
        );
    }
}
