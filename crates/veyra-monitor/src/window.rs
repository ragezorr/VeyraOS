//! A native shm client; sampling work never blocks the Wayland thread.
use crate::{
    history::History,
    metrics::{Collector, Snapshot, Sort},
    view,
};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_compositor, delegate_output, delegate_pointer, delegate_registry, delegate_seat,
    delegate_shm, delegate_xdg_shell, delegate_xdg_window,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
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
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    sync::mpsc,
    time::{Duration, Instant},
};
use veyra_ui::{ChromeHit, Fonts, WindowLightState, chrome_hit, theme};
use wayland_client::{
    Connection, QueueHandle,
    backend::WaylandError,
    globals::registry_queue_init,
    protocol::{wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
};
const BASE: (u32, u32) = (700, 448);
const INTERVAL: Duration = Duration::from_secs(2);
struct App {
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    shm: Shm,
    pool: SlotPool,
    window: Window,
    lifecycle: veyra_ui::native_lifecycle::Lifecycle,
    pointer: Option<wl_pointer::WlPointer>,
    pointer_seat: Option<wl_seat::WlSeat>,
    fonts: Fonts,
    dark: bool,
    hover: Option<ChromeHit>,
    pressed: Option<ChromeHit>,
    press_sort: Option<Sort>,
    size: (u32, u32),
    scale: u32,
    maximized: bool,
    window_active: bool,
    configured: bool,
    dirty: bool,
    exit: bool,
    await_frame: bool,
    snap: Option<Snapshot>,
    history: History,
    sort: Sort,
    offset: usize,
}
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<App>(&conn)?;
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh)?;
    let shell = XdgShell::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;
    let create_window = || {
        let window = shell.create_window(
            compositor.create_surface(&qh),
            WindowDecorations::RequestClient,
            &qh,
        );
        window.set_app_id("local.veyra.Monitor");
        window.set_title("Монитор системы");
        window.set_min_size(Some((430, 300)));
        window
    };
    let window = create_window();
    let lifecycle = veyra_ui::native_lifecycle::Lifecycle::inherited()?;
    let pool = SlotPool::new((BASE.0 * BASE.1 * 4) as usize, &shm)?;
    let mut app = App {
        registry: RegistryState::new(&globals),
        seats: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        shm,
        pool,
        window,
        lifecycle,
        pointer: None,
        pointer_seat: None,
        fonts: Fonts::load()?,
        dark: false,
        hover: None,
        pressed: None,
        press_sort: None,
        size: BASE,
        scale: 1,
        maximized: false,
        window_active: false,
        configured: false,
        dirty: true,
        exit: false,
        await_frame: false,
        snap: None,
        history: History::default(),
        sort: Sort::Cpu,
        offset: 0,
    };
    let (mut wake, mut signal) = UnixStream::pair()?;
    wake.set_nonblocking(true)?;
    let (tx, req) = mpsc::sync_channel::<()>(1);
    let (out, rx) = mpsc::sync_channel::<Snapshot>(1);
    let sampler = std::thread::Builder::new()
        .name("veyra-metrics".into())
        .spawn(move || {
            let mut collector = Collector::default();
            while req.recv().is_ok() {
                if out.send(collector.sample()).is_err() || signal.write_all(&[1]).is_err() {
                    break;
                }
            }
        })?;
    let mut next = Instant::now();
    let mut pending = false;
    let trace = std::env::var("VEYRA_MONITOR_QA_TRACE").as_deref() == Ok("1");
    app.window.commit();
    while !app.exit {
        queue.dispatch_pending(&mut app)?;
        if app.lifecycle.take_close() {
            app.configured = false;
            app.window_active = false;
            app.maximized = false;
            app.hover = None;
            app.pressed = None;
            app.await_frame = false;
            app.press_sort = None;
            app.window = create_window();
            app.configured = false;
            app.dirty = false;
            eprintln!("native lifecycle window closed app=monitor");
        }
        if let Some(command) = app.lifecycle.command()? {
            use veyra_ui::native_lifecycle::Command;
            match command {
                Command::Quit => app.exit = true,
                Command::PrepareSessionQuit(token) => app.lifecycle.answer_session_quit(token, veyra_ui::native_lifecycle::QuitAnswer::Ready),
                Command::CommitSessionQuit(token) => {
                    if app.lifecycle.commit_session_quit(token) { app.exit = true; }
                }
                Command::CancelSessionQuit(token) => app.lifecycle.cancel_session_quit(token),
                Command::Open => {
                    if app.lifecycle.reopen() {
                        app.window.commit();
                        next = Instant::now();
                        eprintln!("native lifecycle window reopened app=monitor");
                    }
                }
                _ => (),
            }
        }
        if app.exit {
            break;
        }
        if let Ok(mut s) = rx.try_recv() {
            pending = false;
            app.history.record(&s);
            s.order(app.sort);
            app.snap = Some(s);
            app.dirty = true;
            if trace {
                let s = app.snap.as_ref().unwrap();
                eprintln!(
                    "monitor sample: cpu={} ram={} gpu={} processes={} history={}",
                    s.cpu.is_some(),
                    s.ram_used.is_some(),
                    s.gpu.is_some(),
                    s.rows.len(),
                    app.history.len()
                );
            }
        }
        let now = Instant::now();
        if app.configured && !app.await_frame && !pending && now >= next {
            tx.send(())?;
            pending = true;
            next = now + INTERVAL;
            app.dark = theme::is_dark(
                theme::load()
                    .ok()
                    .flatten()
                    .unwrap_or(theme::ThemeChoice::Auto),
            );
        }
        if app.configured && !app.await_frame && app.dirty && app.snap.is_some() {
            app.draw(&qh)?;
        }
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let want_out = match queue.flush() {
            Ok(()) => 0,
            Err(WaylandError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => libc::POLLOUT,
            Err(e) => return Err(e.into()),
        };
        let mut fds = [
            libc::pollfd {
                fd: guard.connection_fd().as_raw_fd(),
                events: libc::POLLIN | want_out,
                revents: 0,
            },
            libc::pollfd {
                fd: wake.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: app.lifecycle.fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // No polling timer while hidden: a presenting compositor must complete our
        // previous frame before accepting another sampling request.
        let timeout = if app.configured && !app.await_frame && !pending {
            next.saturating_duration_since(Instant::now())
                .as_millis()
                .saturating_add(1)
                .min(i32::MAX as u128) as i32
        } else {
            -1
        };
        // The two owned descriptors remain alive for this blocking poll.
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
        if rc < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e.into());
        }
        let broken = libc::POLLERR | libc::POLLHUP | libc::POLLNVAL;
        if fds[0].revents & (libc::POLLIN | broken) != 0 {
            match guard.read() {
                Ok(_) => (),
                Err(WaylandError::Io(e))
                    if e.kind() == io::ErrorKind::WouldBlock && fds[0].revents & broken == 0 => {}
                Err(e) => return Err(e.into()),
            }
        } else {
            drop(guard);
        }
        if fds[1].revents & libc::POLLIN != 0 {
            let mut b = [0u8; 1];
            wake.read_exact(&mut b)?;
        }
        if fds[1].revents & broken != 0 {
            return Err("collector disconnected".into());
        }
    }
    drop(tx);
    drop(rx);
    drop(wake);
    let _ = sampler.join();
    Ok(())
}
// Preserve the logical size of very large windows without allocating an
// unbounded HiDPI surface; use the highest whole scale the raster budget allows.
fn buffer_scale((w, h): (u32, u32), desired: u32) -> u32 {
    (1..=desired.clamp(1, 3))
        .rev()
        .find(|s| u64::from(w) * u64::from(h) * u64::from(*s).pow(2) <= 16_777_216)
        .unwrap_or(1)
}
impl App {
    fn close_window(&mut self) {
        if !self.lifecycle.request_close() {
            self.exit = true;
        }
    }

    fn draw(&mut self, qh: &QueueHandle<Self>) -> Result<(), Box<dyn std::error::Error>> {
        let snap = self.snap.as_ref().unwrap();
        let (w, h) = self.size;
        let scale = buffer_scale(self.size, self.scale);
        self.offset = self
            .offset
            .min(snap.rows.len().saturating_sub(view::rows_visible(h)));
        let lights = WindowLightState {
            dark: self.dark,
            active: self.window_active,
            hover: self.hover,
            maximized: self.maximized,
        };
        let image = view::render(
            self.size,
            scale,
            &self.fonts,
            lights,
            snap,
            self.history.view(crate::history::now()),
            (self.offset, self.sort),
        )
        .ok_or("window allocation failed")?;
        let (pw, ph) = (w * scale, h * scale);
        let (b, buf) = self.pool.create_buffer(
            pw as i32,
            ph as i32,
            pw as i32 * 4,
            wl_shm::Format::Argb8888,
        )?;
        veyra_ui::copy_argb8888(buf, image.data());
        let s = self.window.wl_surface();
        s.set_buffer_scale(scale as i32);
        s.damage_buffer(0, 0, pw as i32, ph as i32);
        b.attach_to(s)?;
        s.frame(qh, s.clone());
        self.await_frame = true;
        self.window.commit();
        self.dirty = false;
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
    fn frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        if self.window.wl_surface() == surface {
            self.await_frame = false;
        }
    }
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
                .map(|v| v.get().clamp(320, 2400))
                .unwrap_or(self.size.0),
            config
                .new_size
                .1
                .map(|v| v.get().clamp(180, 1600))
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
                    self.press_sort = view::sort_hit(event.position, self.size);
                    self.pressed = hit;
                    if hit == Some(ChromeHit::Drag) {
                        if let Some(seat) = &self.pointer_seat {
                            self.window.move_(seat, serial);
                        }
                    }
                }
                PointerEventKind::Release { button: 0x110, .. } if self.pressed.take() == hit => {
                    if let Some(which) = self.press_sort.take().filter(|_| hit.is_none())
                        && view::sort_hit(event.position, self.size) == Some(which)
                    {
                        self.sort = which;
                        self.offset = 0;
                        if let Some(data) = &mut self.snap {
                            data.order(which);
                        }
                        self.dirty = true;
                    }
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
                PointerEventKind::Axis { vertical, .. } if !vertical.is_none() => {
                    let n = if vertical.discrete != 0 {
                        vertical.discrete.saturating_mul(3)
                    } else if vertical.absolute.abs() > 0.01 {
                        vertical.absolute.signum() as i32
                    } else {
                        0
                    };
                    self.offset = self.offset.saturating_add_signed(n as isize);
                    self.dirty = true;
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

delegate_pointer!(App);
delegate_xdg_shell!(App);
delegate_xdg_window!(App);
delegate_registry!(App);

#[cfg(test)]
mod tests {
    use super::buffer_scale;

    #[test]
    fn largest_affordable_surface_keeps_logical_size() {
        assert_eq!(buffer_scale((700, 448), 2), 2);
        assert_eq!(buffer_scale((700, 448), 3), 3);
        assert_eq!(buffer_scale((2400, 1600), 3), 2);
        assert_eq!(buffer_scale((2400, 1600), 1), 1);
    }
}
