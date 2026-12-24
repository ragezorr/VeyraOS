mod store;
mod theme_watch;
mod view;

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
};
use veyra_ui::{
    ChromeHit, Fonts, WindowLightState, chrome_hit,
    theme::{self, ThemeChoice},
};
use wayland_client::backend::WaylandError;
use wayland_client::{
    Connection, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
};

const BASE: (u32, u32) = (475, 340);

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
    select_all: bool,
    hover: Option<ChromeHit>,
    pressed: Option<ChromeHit>,
    text: String,
    unsaved: bool,
    save_failed: bool,
    fonts: Fonts,
    size: (u32, u32),
    scale: u32,
    configured: bool,
    maximized: bool,
    window_active: bool,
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
            eprintln!("Veyra Notes: {err}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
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
        window.set_title("Veyra Notes");
        window.set_app_id("local.veyra.Notes");
        window.set_min_size(Some((280, 180)));
        window
    };
    let window = create_window();
    let lifecycle = veyra_ui::native_lifecycle::Lifecycle::inherited()?;
    let pool = SlotPool::new((BASE.0 * BASE.1 * 4) as usize, &shm)?;
    // Register the watch before reading to avoid a lost atomic replacement.
    let mut watch = theme_watch::ThemeWatch::start().unwrap_or_else(|err| {
        eprintln!("Veyra Notes: theme watch unavailable: {err}");
        None
    });
    let selected = load_theme(ThemeChoice::Auto);
    let dark = theme::is_dark(selected);
    let loaded = store::load()?;
    let trace = std::env::var("VEYRA_NOTES_TRACE").as_deref() == Ok("1");
    if trace {
        println!(
            "loaded={}",
            loaded
                .as_ref()
                .map_or("no".to_owned(), |x| x.len().to_string())
        );
    }
    let text = loaded.unwrap_or_else(|| view::DEFAULT_NOTE.to_owned());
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
        select_all: false,
        text,
        unsaved: false,
        save_failed: false,
        hover: None,
        pressed: None,
        fonts,
        size: BASE,
        scale: 1,
        configured: false,
        maximized: false,
        window_active: false,
        ctrl: false,
        alt: false,
        logo: false,
        dirty: false,
        exit: false,
        announced: false,
        trace,
    };
    if trace {
        println!("theme={}", selected.name());
    }
    app.window.commit();
    while !app.exit {
        queue.dispatch_pending(&mut app)?;
        if app.lifecycle.take_close() {
            app.configured = false;
            app.window_active = false;
            app.maximized = false;
            app.hover = None;
            app.pressed = None;
            app.focused = false;
            app.select_all = false;
            app.ctrl = false;
            app.alt = false;
            app.logo = false;
            // Keep the unsaved edit in memory across window close; manual
            // Save remains explicit. On actual Quit, preserve it on disk.
            app.window = create_window();
            app.configured = false;
            app.dirty = false;
            eprintln!("native lifecycle window closed app=notes");
        }
        if let Some(command) = app.lifecycle.command()? {
            use veyra_ui::native_lifecycle::Command;
            match command {
                Command::Quit => {
                    if app.unsaved {
                        app.save();
                    }
                    if !app.unsaved {
                        app.exit = true;
                    } else if app.lifecycle.reopen() {
                        app.window.commit();
                    }
                }
                Command::PrepareSessionQuit(token) => {
                    if app.unsaved { app.save(); }
                    use veyra_ui::native_lifecycle::QuitAnswer;
                    let answer = if app.unsaved { QuitAnswer::SaveFailed } else { QuitAnswer::Ready };
                    app.lifecycle.answer_session_quit(token, answer);
                    if app.unsaved && app.lifecycle.reopen() { app.window.commit(); }
                }
                Command::CommitSessionQuit(token) => {
                    if app.lifecycle.commit_session_quit(token) {
                        // Recheck in case a previously queued keyboard event
                        // arrived between prepare and commit.
                        if app.unsaved { app.save(); }
                        if app.unsaved {
                            app.lifecycle.answer_session_quit(token, veyra_ui::native_lifecycle::QuitAnswer::SaveFailed);
                            if app.lifecycle.reopen() { app.window.commit(); }
                        } else { app.exit = true; }
                    }
                }
                Command::CancelSessionQuit(token) => app.lifecycle.cancel_session_quit(token),
                Command::Open => {
                    if app.lifecycle.reopen() {
                        app.window.commit();
                        eprintln!("native lifecycle window reopened app=notes");
                    }
                }
                _ => (),
            }
        }
        if app.configured && app.dirty && !app.exit {
            app.draw()?;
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
                fd: app.lifecycle.fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // Both live, owned file descriptors remain valid during poll.
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err.into());
        }
        let broken = libc::POLLERR | libc::POLLHUP | libc::POLLNVAL;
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
        if fds[1].revents != 0 && let Some(current_watch) = watch.as_mut() {
            let result = if fds[1].revents & broken != 0 {
                Err(io::Error::other("session theme watch interrupted"))
            } else {
                current_watch.changed()
            };
            match result {
                Ok(true) => app.apply_theme(load_theme(app.theme)),
                Ok(false) => (),
                Err(err) => {
                    eprintln!("Veyra Notes: theme watch stopped: {err}");
                    watch = None;
                }
            }
        }
    }
    Ok(())
}

fn load_theme(fallback: ThemeChoice) -> ThemeChoice {
    match theme::load() {
        Ok(choice) => choice.unwrap_or(fallback),
        Err(err) => {
            eprintln!("Veyra Notes: could not read session theme: {err}");
            fallback
        }
    }
}

impl App {
    fn close_window(&mut self) {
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
        }
        if self.trace {
            println!("theme={}", selected.name());
        }
    }
    fn edit(&mut self, input: &str) {
        let retained = if self.select_all { 0 } else { self.text.len() };
        if input.is_empty() || retained + input.len() > store::LIMIT {
            return;
        }
        if self.select_all {
            self.text.clear();
            self.select_all = false;
        }
        self.text.push_str(input);
        self.unsaved = true;
        self.save_failed = false;
        self.dirty = true;
    }
    fn save(&mut self) {
        match store::save(&self.text) {
            Ok(()) => {
                self.unsaved = false;
                self.save_failed = false;
                if self.trace {
                    println!("saved={}", self.text.len());
                }
            }
            Err(err) => {
                self.save_failed = true;
                eprintln!("Veyra Notes: save failed: {err}");
            }
        }
        self.dirty = true;
    }
    fn draw(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let (w, h) = self.size;
        let scale = self.scale;
        let (pw, ph) = (w * scale, h * scale);
        let image = view::render(view::Scene {
            size: self.size,
            scale,
            fonts: &self.fonts,
            text: &self.text,
            dark: self.dark,
            focused: self.focused,
            select_all: self.select_all,
            lights: WindowLightState {
                dark: self.dark,
                active: self.window_active,
                hover: self.hover,
                maximized: self.maximized,
            },
            unsaved: self.unsaved,
            save_failed: self.save_failed,
        })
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
        self.dirty = false;
        if self.trace && !self.announced {
            self.announced = true;
            println!("ready={w}x{h}");
        }
        Ok(())
    }
    fn set_hover(&mut self, hit: Option<ChromeHit>) {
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
        if self.lifecycle.is_closed() || window.wl_surface() != self.window.wl_surface() {
            return;
        }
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
            if let Some(k) = self.keyboard.take() {
                if wayland_client::Proxy::version(&k) >= 3 {
                    k.release();
                }
            }
        }
        if cap == Capability::Pointer && self.pointer_seat.as_ref() == Some(&seat) {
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
        self.focused = false;
        self.select_all = false;
        self.ctrl = false;
        self.alt = false;
        self.logo = false;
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
        if !self.focused {
            return;
        }
        if self.ctrl
            && !self.alt
            && !self.logo
            && matches!(
                event.keysym,
                Keysym::s | Keysym::S | Keysym::Cyrillic_yeru | Keysym::Cyrillic_YERU
            )
        {
            self.save();
            return;
        }
        if self.ctrl
            && !self.alt
            && !self.logo
            && matches!(
                event.keysym,
                Keysym::a | Keysym::A | Keysym::Cyrillic_ef | Keysym::Cyrillic_EF
            )
        {
            self.select_all = !self.text.is_empty();
            self.dirty = true;
            return;
        }
        if self.ctrl || self.alt || self.logo {
            return;
        }
        match event.keysym {
            Keysym::Escape => self.exit = true,
            Keysym::Return | Keysym::KP_Enter => self.edit("\n"),
            Keysym::BackSpace => {
                let changed = if self.select_all {
                    self.select_all = false;
                    self.text.clear();
                    true
                } else {
                    self.text.pop().is_some()
                };
                if changed {
                    self.unsaved = true;
                    self.save_failed = false;
                    self.dirty = true;
                }
            }
            _ => {
                if let Some(input) = event.utf8 {
                    if !input.chars().any(char::is_control) {
                        self.edit(&input);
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
            let hit = chrome_hit(event.position);
            match event.kind {
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                    self.set_hover(hit)
                }
                PointerEventKind::Leave { .. } => {
                    self.pressed = None;
                    self.set_hover(None)
                }
                PointerEventKind::Press {
                    button: 0x110,
                    serial,
                    ..
                } => {
                    if hit.is_none() && self.select_all {
                        self.select_all = false;
                        self.dirty = true;
                    }
                    self.pressed = hit;
                    if hit == Some(ChromeHit::Drag) {
                        if let Some(seat) = &self.pointer_seat {
                            self.window.move_(seat, serial);
                        }
                    }
                }
                PointerEventKind::Release { button: 0x110, .. } if self.pressed.take() == hit => {
                    match hit {
                        Some(ChromeHit::Close) => self.close_window(),
                        Some(ChromeHit::Minimize) => self.window.set_minimized(),
                        Some(ChromeHit::Maximize) if self.maximized => {
                            self.window.unset_maximized()
                        }
                        Some(ChromeHit::Maximize) => self.window.set_maximized(),
                        _ => {}
                    }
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
