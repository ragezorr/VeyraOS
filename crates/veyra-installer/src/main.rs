mod offline;
mod motion;
mod secret;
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
        pointer::{PointerEvent, PointerEventKind, PointerHandler, cursor_shape::CursorShapeManager},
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
    os::fd::AsRawFd,
    sync::mpsc,
    time::{Duration, Instant},
};
use veyra_installer::{
    Choices, Disk, Step,
    image::{self, Phase, Receipt},
};
use veyra_ui::{
    ChromeHit, Fonts, chrome_hit,
    theme::{self, ThemeChoice},
};
use view::{Action, Scene};
use smithay_client_toolkit::reexports::protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{Shape as CursorShape, WpCursorShapeDeviceV1};
use wayland_client::{
    Connection, Proxy, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
};

enum Event {
    Phase(Phase),
    Result(Result<Receipt, String>),
}
struct App {
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    shm: Shm,
    pool: SlotPool,
    window: Window,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    pointer_seat: Option<wl_seat::WlSeat>,
    cursor_manager: Option<CursorShapeManager>,
    cursor_device: Option<WpCursorShapeDeviceV1>,
    cursor_serial: Option<u32>,
    last_cursor_shape: Option<CursorShape>,
    choices: Choices,
    physical: Option<offline::Candidate>,
    password: secret::Secret,
    pending_keyboard: Option<veyra_installer::Keyboard>,
    intro: Option<(Instant, u32)>,
    intro_pending: bool,
    account_confirmed: bool,
    motion: Option<motion::Motion>,
    last_frame: Option<veyra_ui::Pixmap>,
    target_frame: Option<veyra_ui::Pixmap>,
    next_frame: Instant,
    reduce_motion: bool,
    pending_result: Option<Result<Receipt, String>>,
    step: Step,
    phase: Option<Phase>,
    error: Option<String>,
    worker: Option<mpsc::Receiver<Event>>,
    fonts: Fonts,
    size: (u32, u32),
    scale: u32,
    dark: bool,
    active: bool,
    maximized: bool,
    configured: bool,
    dirty: bool,
    exit: bool,
    focused: bool,
    hover: Option<Action>,
    focus: Option<Action>,
    pressed: Option<Action>,
    chrome: Option<ChromeHit>,
    pressed_chrome: Option<ChromeHit>,
    ctrl: bool,
    shift: bool,
    alt: bool,
    select_all: bool,
    trace: bool,
    last_trace: Option<Step>,
}
fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = if args == ["--self-test"] {
        let c = Choices {
            disk: Some(Disk::Test),
            confirmed: true,
            ..Default::default()
        };
        image::rehearse(&c, |p| println!("installer phase={p:?}"))
            .map(|r| println!("REHEARSAL PASS {r:?}"))
            .map_err(|e| Box::new(e) as Box<dyn std::error::Error>)
    } else if args == ["--inspect-disks"] {
        veyra_installer::discovery::inventory().map(|disks| {
            println!("Read-only inventory; no device is authorized for installation");
            for disk in disks {
                println!("{} {} bytes: {}", disk.name,disk.bytes,
                    if disk.eligible_for_review() { "candidate for review only".to_owned() }
                    else {format!("protected ({:?})",disk.protection)});
            }
        }).map_err(|err|Box::new(err) as Box<dyn std::error::Error>)
    } else if args.is_empty() {
        run()
    } else {
        Err("Usage: veyra-installer [--self-test | --inspect-disks] (no real disk operations available)".into())
    };
    match r {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Veyra Installer: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut q) = registry_queue_init::<App>(&conn)?;
    let qh = q.handle();
    let comp = CompositorState::bind(&globals, &qh)?;
    let shell = XdgShell::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;
    let window = shell.create_window(
        comp.create_surface(&qh),
        WindowDecorations::RequestClient,
        &qh,
    );
    window.set_title("Veyra Installer");
    window.set_app_id("local.veyra.Installer");
    window.set_min_size(Some((660, 520)));
    window.set_max_size(Some((1200, 900)));
    let pool = SlotPool::new((view::BASE.0 * view::BASE.1 * 4) as usize, &shm)?;
    let dark = theme::is_dark(theme::load()?.unwrap_or(ThemeChoice::Auto));
    let trace = std::env::var("VEYRA_INSTALLER_TRACE").as_deref() == Ok("1");
    let mut a = App {
        registry: RegistryState::new(&globals),
        seats: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        shm,
        pool,
        window,
        keyboard: None,
        pointer: None,
        pointer_seat: None,
        cursor_manager: CursorShapeManager::bind(&globals, &qh).ok(),
        cursor_device: None,
        cursor_serial: None,
        last_cursor_shape: None,
        choices: Choices::default(),
        physical: offline::Candidate::discover(),
        password: secret::Secret::default(),
        pending_keyboard: None,
        intro: None,
        intro_pending: true,
        account_confirmed: false,
        motion: None,
        last_frame: None,
        target_frame: None,
        next_frame: Instant::now(),
        reduce_motion: std::env::var("VEYRA_REDUCE_MOTION").as_deref() == Ok("1"),
        pending_result: None,
        step: Step::Splash,
        phase: None,
        error: None,
        worker: None,
        fonts: Fonts::load()?,
        size: view::BASE,
        scale: 1,
        dark,
        active: false,
        maximized: false,
        configured: false,
        dirty: false,
        exit: false,
        focused: false,
        hover: None,
        focus: None,
        pressed: None,
        chrome: None,
        pressed_chrome: None,
        ctrl: false,
        shift: false,
        alt: false,
        select_all: false,
        trace,
        last_trace: None,
    };
    a.window.commit();
    while !a.exit {
        q.dispatch_pending(&mut a)?;
        a.drain();
        if a.configured
            && !a.exit
            && (((a.motion.is_some() || a.intro.is_some()) && Instant::now() >= a.next_frame)
                || (a.motion.is_none() && a.intro.is_none() && a.dirty))
        {
            a.draw()?;
        }
        if a.exit {
            break;
        }
        let Some(guard) = q.prepare_read() else {
            continue;
        };
        let write = match q.flush() {
            Ok(()) => 0,
            Err(wayland_client::backend::WaylandError::Io(e))
                if e.kind() == io::ErrorKind::WouldBlock =>
            {
                libc::POLLOUT
            }
            Err(e) => return Err(e.into()),
        };
        let mut fd = libc::pollfd {
            fd: guard.connection_fd().as_raw_fd(),
            events: libc::POLLIN | write,
            revents: 0,
        };
        // Only poll periodically while our private worker is active. Idle blocks.
        let timeout = if a.motion.is_some() || a.intro.is_some() {
            (a.next_frame
                .saturating_duration_since(Instant::now())
                .as_millis() as i32)
                .clamp(1, 16)
        } else if a.pending_result.is_some() {
            1
        } else if a.worker.is_some() {
            50
        } else {
            -1
        };
        let rc = unsafe { libc::poll(&mut fd, 1, timeout) };
        if rc < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(io::Error::last_os_error().into());
        }
        if fd.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
            match guard.read() {
                Ok(_) => (),
                Err(wayland_client::backend::WaylandError::Io(e))
                    if e.kind() == io::ErrorKind::WouldBlock
                        && fd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) == 0 =>
                {
                    ()
                }
                Err(e) => return Err(e.into()),
            }
        } else {
            drop(guard);
        }
    }
    Ok(())
}
impl App {
    fn scene(&self) -> Scene<'_> {
        Scene {
            choices: &self.choices,
            physical: self.physical.as_ref(),
            step: self.step,
            phase: self.phase,
            error: self.error.as_deref(),
            dark: self.dark,
            size: self.size,
            scale: self.scale,
            active: self.active,
            maximized: self.maximized,
            select_all: self.select_all,
            password_len: self.password.count(),
            password_strength: self.password.strength(),
            pending_keyboard: self.pending_keyboard,
            account_confirmed: self.account_confirmed,
            hover: self.hover,
            focus: self.focus,
            chrome: self.chrome,
        }
    }
    fn draw(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let frame_started = Instant::now();
        if self.dirty || self.target_frame.is_none() {
            self.target_frame =
                Some(view::render(&self.scene(), &self.fonts).ok_or("render image failed")?);
        }
        let target = self.target_frame.as_ref().unwrap();
        if self.intro_pending && self.step == Step::Splash {
            self.intro_pending = false;
            if !self.reduce_motion {
                self.intro = Some((Instant::now(), 0));
                if self.trace {
                    eprintln!("installer intro start");
                }
            }
        }
        let mut finished_motion = false;
        let image = if let Some(m) = self.motion.as_mut() {
            let elapsed = m.start.elapsed();
            if elapsed >= motion::DURATION
                || m.from.width() != target.width()
                || m.from.height() != target.height()
            {
                finished_motion = true;
                target.clone()
            } else {
                m.frames += 1;
                motion::compose(
                    &m.from,
                    target,
                    self.scale,
                    motion::progress(elapsed),
                    m.forward,
                )
            }
        } else if let Some((start, frames)) = self.intro.as_mut() {
            if start.elapsed() >= motion::INTRO_DURATION {
                if self.trace {
                    eprintln!(
                        "installer intro end frames={} elapsed_ms={}",
                        frames,
                        start.elapsed().as_millis()
                    );
                }
                self.intro = None;
                target.clone()
            } else {
                *frames += 1;
                motion::intro(target, self.scale, start.elapsed())
            }
        } else {
            target.clone()
        };
        if finished_motion {
            if let Some(m) = self.motion.take() {
                if self.trace {
                    eprintln!(
                        "installer transition end {:?} frames={} elapsed_ms={}",
                        self.step,
                        m.frames,
                        m.start.elapsed().as_millis()
                    );
                }
            }
        }
        let (pw, ph) = (image.width(), image.height());
        let (buffer, canvas) = self.pool.create_buffer(
            pw as i32,
            ph as i32,
            (pw * 4) as i32,
            wl_shm::Format::Argb8888,
        )?;
        veyra_ui::copy_argb8888(canvas, image.data());
        let s = self.window.wl_surface();
        s.set_buffer_scale(self.scale as i32);
        s.damage_buffer(0, 0, pw as i32, ph as i32);
        buffer.attach_to(s)?;
        self.window.commit();
        self.dirty = false;
        self.last_frame = Some(image);
        self.next_frame = frame_started + Duration::from_millis(16);
        if self.trace
            && self.motion.is_none()
            && self.intro.is_none()
            && self.last_trace != Some(self.step)
        {
            self.last_trace = Some(self.step);
            eprintln!(
                "installer step={:?} logical={}x{} scale={}",
                self.step, self.size.0, self.size.1, self.scale
            );
        }
        Ok(())
    }
    fn transition(&mut self, step: Step) {
        if self.step != step {
            let before = self.step;
            self.intro = None;
            if before == Step::Account && (step != Step::Review || self.choices.disk != Some(Disk::Physical)) {
                self.password.clear();
            }
            if step == Step::Account {
                self.account_confirmed = false;
                self.choices.password_requested = false;
                self.password.clear();
            }
            if step == Step::Disk {
                self.physical = offline::Candidate::discover();
                self.choices.disk = None;
            }
            if step == Step::KeyboardExtra {
                self.pending_keyboard = None;
            }
            if before == Step::KeyboardExtra && step != Step::KeyboardOffer {
                self.pending_keyboard = None;
            }
            // Compact return card leaves actual nested desktop available.
            if before == Step::Live || step == Step::Live {
                self.size = if step == Step::Live {
                    view::LIVE_SIZE
                } else {
                    view::BASE
                };
                self.window.set_min_size(Some(if step == Step::Live {
                    view::LIVE_SIZE
                } else {
                    (660, 520)
                }));
                self.window.set_max_size(Some(if step == Step::Live {
                    view::LIVE_SIZE
                } else {
                    (1200, 900)
                }));
                self.window.set_title(if step == Step::Live {
                    "Veyra Live"
                } else {
                    "Veyra Installer"
                });
                self.maximized = false;
                self.target_frame = None;
                self.last_frame = None;
                if step == Step::Splash {
                    self.intro_pending = true;
                }
            }
            let forward = before.back() != Some(step);
            self.motion = if self.reduce_motion {
                None
            } else {
                self.last_frame.take().map(|from| motion::Motion {
                    from,
                    start: Instant::now(),
                    forward,
                    frames: 0,
                })
            };
            self.next_frame = Instant::now();
            if self.motion.is_some() && self.trace {
                eprintln!("installer transition start {before:?}->{step:?}");
            }
            self.step = step;
            self.focus = None;
            self.hover = None;
            self.pressed = None;
            self.select_all = false;
            self.dirty = true;
        }
    }
    fn close(&mut self) {
        if self.step != Step::Installing {
            self.password.clear();
            self.exit = true;
        }
    }
    fn activate(&mut self, action: Action) {
        if self.motion.is_some() {
            return;
        }
        if !view::targets(&self.scene())
            .iter()
            .any(|t| t.action == action && t.enabled)
        {
            return;
        }
        match action {
            Action::Back => {
                if let Some(s) = self.step.back() {
                    self.choices.confirmed = false;
                    self.transition(s);
                }
            }
            Action::Next => {
                if let Some(s) = self.step.next(&self.choices) {
                    if self.step == Step::Account {
                        self.choices.password_requested = self.password.count() > 0;
                        self.account_confirmed = true;
                    }
                    if self.step == Step::KeyboardExtra {
                        let Some(k) = self.pending_keyboard.take() else {
                            return;
                        };
                        if !self.choices.add_secondary(k) {
                            return;
                        }
                    }
                    if s == Step::Installing {
                        self.start();
                    } else {
                        self.choices.confirmed = false;
                        self.transition(s);
                    }
                }
            }
            Action::Language(l) => self.choices.language = l,
            Action::Keyboard(k) => {
                if self.step == Step::Keyboard {
                    self.choices.select_primary(k);
                } else if self.step == Step::KeyboardExtra && !self.choices.keyboards.contains(&k) {
                    self.pending_keyboard = Some(k);
                }
            }
            Action::AddKeyboard => self.transition(Step::KeyboardExtra),
            Action::RemoveKeyboard(k) => {
                self.choices.remove_secondary(k);
            }
            Action::TryLive => self.transition(Step::Live),
            Action::Zone(z) => self.choices.zone = z,
            Action::Disk(d) => {
                if d.enabled() && (d != Disk::Physical || self.physical.is_some()) {
                    self.choices.disk = Some(d);
                    self.choices.confirmed = false;
                }
            }
            Action::Username | Action::Hostname | Action::Password => {
                self.focus = Some(action);
                self.select_all = false;
            }
            Action::Confirm => self.choices.confirmed = !self.choices.confirmed,
            Action::Finish => self.close(),
        }
        self.dirty = true;
    }
    fn start(&mut self) {
        if self.worker.is_some()
            || !self.account_confirmed
            || self.step.next(&self.choices) != Some(Step::Installing)
        {
            return;
        }
        let c = self.choices.clone();
        let physical = if c.disk == Some(Disk::Physical) {
            let Some(disk) = self.physical.clone() else { return; };
            Some(disk)
        } else { None };
        let password = std::mem::take(&mut self.password);
        if self.trace {
            eprintln!(
                "installer validated keyboards={} password_requested={}",
                c.keyboard_list(),
                c.password_requested
            );
        }
        let (tx, rx) = mpsc::channel();
        match std::thread::Builder::new()
            .name("veyra-rehearsal".into())
            .spawn(move || {
                let result = if let Some(disk) = physical {
                    disk.install(&c,password.bytes(),|p|{let _=tx.send(Event::Phase(p));})
                } else {
                    image::rehearse(&c, |p| {let _=tx.send(Event::Phase(p));})
                }.map_err(|e|e.to_string());
                drop(password);
                let _ = tx.send(Event::Result(result));
            }) {
            Ok(_) => {
                self.worker = Some(rx);
                self.transition(Step::Installing);
            }
            Err(e) => {
                self.error = Some(e.to_string());
                self.transition(Step::Failed);
            }
        }
    }
    fn drain(&mut self) {
        let mut finished = None;
        if let Some(rx) = self.worker.as_ref() {
            loop {
                match rx.try_recv() {
                    Ok(Event::Phase(p)) => {
                        self.phase = Some(p);
                        self.dirty = true;
                        if self.trace {
                            eprintln!("installer phase={p:?}");
                        }
                    }
                    Ok(Event::Result(r)) => {
                        finished = Some(r);
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        finished = Some(Err("Rehearsal worker stopped".into()));
                        break;
                    }
                }
            }
        }
        if let Some(r) = finished {
            self.worker = None;
            self.pending_result = Some(r);
        }
        if self.motion.is_none() {
            if let Some(r) = self.pending_result.take() {
                match r {
                    Ok(r) => {
                        eprintln!("installer verified: {r:?}");
                        self.transition(Step::Done)
                    }
                    Err(e) => {
                        eprintln!("installer error: {e}");
                        self.error = Some(e);
                        self.transition(Step::Failed)
                    }
                }
            }
        }
    }
    fn tab(&mut self) {
        let actions: Vec<_> = view::targets(&self.scene())
            .into_iter()
            .filter(|t| t.enabled)
            .map(|t| t.action)
            .collect();
        if actions.is_empty() {
            return;
        }
        let current = self
            .focus
            .and_then(|f| actions.iter().position(|a| *a == f));
        let index = match current {
            Some(i) if self.shift => (i + actions.len() - 1) % actions.len(),
            Some(i) => (i + 1) % actions.len(),
            None if self.shift => actions.len() - 1,
            None => 0,
        };
        self.focus = Some(actions[index]);
        self.select_all = false;
        self.dirty = true;
    }
    fn input(&mut self, mut e: KeyEvent) {
        if self.motion.is_some() {
            if let Some(value) = e.utf8.as_mut() {
                unsafe {
                    secret::wipe(value.as_bytes_mut());
                }
            }
            return;
        }
        if e.keysym == Keysym::Tab {
            self.tab();
            return;
        }
        if e.keysym == Keysym::Escape {
            if self.step.back().is_some() {
                self.activate(Action::Back)
            } else {
                self.close()
            }
            return;
        }
        if matches!(e.keysym, Keysym::Return | Keysym::KP_Enter) {
            let f = self.focus.filter(|a| !a.is_field());
            self.activate(
                f.unwrap_or(if matches!(self.step, Step::Done | Step::Failed) {
                    Action::Finish
                } else {
                    Action::Next
                }),
            );
            return;
        }
        if e.keysym == Keysym::space && self.focus.is_some_and(|a| !a.is_field()) {
            self.activate(self.focus.unwrap());
            return;
        }
        if self.step != Step::Account || self.alt {
            return;
        }
        if self.focus == Some(Action::Password) {
            let field = &mut self.password;
            if self.ctrl {
                if matches!(e.keysym, Keysym::a | Keysym::A) {
                    self.select_all = true;
                }
            } else if e.keysym == Keysym::BackSpace {
                if self.select_all {
                    field.clear();
                    self.select_all = false;
                } else {
                    field.pop();
                }
            } else if let Some(value) = e.utf8.as_ref() {
                if self.select_all {
                    field.clear();
                    self.select_all = false;
                }
                field.push(value);
            }
            if let Some(value) = e.utf8.as_mut() {
                unsafe {
                    secret::wipe(value.as_bytes_mut());
                }
            }
            self.account_confirmed = false;
            self.choices.confirmed = false;
            self.dirty = true;
            return;
        }
        let field = match self.focus {
            Some(Action::Username) => &mut self.choices.username,
            Some(Action::Hostname) => &mut self.choices.hostname,
            _ => return,
        };
        if self.ctrl {
            if matches!(e.keysym, Keysym::a | Keysym::A) {
                self.select_all = true;
                self.dirty = true;
            }
            return;
        }
        if e.keysym == Keysym::BackSpace {
            if self.select_all {
                field.clear();
                self.select_all = false;
            } else {
                field.pop();
            }
        } else if let Some(value) = e.utf8 {
            if !value.is_empty()
                && value.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_')
                })
            {
                if self.select_all {
                    field.clear();
                    self.select_all = false;
                }
                if field.len() + value.len() <= 32 {
                    field.push_str(&value);
                }
            }
        }
        self.choices.confirmed = false;
        self.dirty = true;
    }
}
impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        s: &wl_surface::WlSurface,
        factor: i32,
    ) {
        if s == self.window.wl_surface() {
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
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, w: &Window) {
        if w.wl_surface() == self.window.wl_surface() {
            self.close();
        }
    }
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        w: &Window,
        c: WindowConfigure,
        _: u32,
    ) {
        if w.wl_surface() != self.window.wl_surface() {
            return;
        }
        self.size = if self.step == Step::Live {
            view::LIVE_SIZE
        } else {
            (
                c.new_size
                    .0
                    .map(|v| v.get().clamp(660, 1200))
                    .unwrap_or(self.size.0.max(660)),
                c.new_size
                    .1
                    .map(|v| v.get().clamp(520, 900))
                    .unwrap_or(self.size.1.max(520)),
            )
        };
        self.active = c.is_activated();
        self.maximized = c.is_maximized();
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
            if let Some(pointer) = &self.pointer {
                self.pointer_seat = Some(seat);
                self.cursor_device=self.cursor_manager.as_ref().map(|m|m.get_shape_device(pointer,qh));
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
                if k.version() >= 3 {
                    k.release()
                }
            }
        }
        if cap == Capability::Pointer && self.pointer_seat.as_ref() == Some(&seat) {
            if let Some(device)=self.cursor_device.take() { device.destroy(); }
            self.cursor_serial=None;
            self.last_cursor_shape=None;
            if let Some(p) = self.pointer.take() {
                if p.version() >= 3 {
                    p.release()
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
        s: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
        if s == self.window.wl_surface() {
            self.focused = true;
            self.dirty = true;
        }
    }
    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        s: &wl_surface::WlSurface,
        _: u32,
    ) {
        if s == self.window.wl_surface() {
            self.focused = false;
            if self.step == Step::Account {
                self.password.clear();
                self.account_confirmed = false;
            }
            self.ctrl = false;
            self.alt = false;
            self.shift = false;
            self.select_all = false;
            self.dirty = true;
        }
    }
    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        e: KeyEvent,
    ) {
        if self.focused {
            self.input(e);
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
        m: Modifiers,
        _: u32,
    ) {
        self.ctrl = m.ctrl;
        self.alt = m.alt || m.logo;
        self.shift = m.shift;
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
        for e in events {
            if &e.surface != self.window.wl_surface() {
                continue;
            }
            let chrome = chrome_hit(e.position);
            let hit = if self.motion.is_some() {
                None
            } else {
                view::hit(&self.scene(), e.position)
            };
            if let PointerEventKind::Enter {serial}=e.kind {
                self.cursor_serial=Some(serial);
                self.last_cursor_shape=None;
            }
            match e.kind {
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                    let shape=if hit.is_some_and(Action::is_field) { CursorShape::Text } else { CursorShape::Default };
                    if self.last_cursor_shape!=Some(shape)
                        && let (Some(device),Some(serial))=(&self.cursor_device,self.cursor_serial) {
                        device.set_shape(serial,shape);
                        self.last_cursor_shape=Some(shape);
                        if self.trace {eprintln!("installer named cursor={shape:?}");}
                    }
                    if self.hover != hit || self.chrome != chrome {
                        self.hover = hit;
                        self.chrome = chrome;
                        self.dirty = true;
                    }
                }
                PointerEventKind::Leave { .. } => {
                    self.cursor_serial=None;
                    self.last_cursor_shape=None;
                    self.hover = None;
                    self.chrome = None;
                    self.pressed = None;
                    self.pressed_chrome = None;
                    self.dirty = true;
                }
                PointerEventKind::Press {
                    button: 0x110,
                    serial,
                    ..
                } => {
                    self.pressed = hit;
                    self.pressed_chrome = chrome;
                    if chrome == Some(ChromeHit::Drag) {
                        if let Some(seat) = &self.pointer_seat {
                            self.window.move_(seat, serial);
                        }
                    }
                }
                PointerEventKind::Release { button: 0x110, .. } => {
                    if self.pressed.take() == hit {
                        if let Some(action) = hit {
                            if !action.is_field() {
                                self.focus = None;
                            }
                            self.activate(action);
                        }
                    }
                    if self.pressed_chrome.take() == chrome {
                        match chrome {
                            Some(ChromeHit::Close) => self.close(),
                            Some(ChromeHit::Maximize) if self.step == Step::Live => {}
                            Some(ChromeHit::Maximize) if self.maximized => {
                                self.window.unset_maximized()
                            }
                            Some(ChromeHit::Maximize) => self.window.set_maximized(),
                            Some(ChromeHit::Minimize)
                                if self.step != Step::Installing && self.step != Step::Live =>
                            {
                                self.window.set_minimized()
                            }
                            _ => {}
                        }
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
