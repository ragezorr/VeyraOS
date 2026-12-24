//! Experimental single-output bare-metal driver, built only with native-drm.
//! It must never take over the currently running desktop. No automatic VT
//! switching, root execution or direct privileged device open is performed.
use crate::{
    display_backend::{AgeSource, DamageEpoch, DisplayBackend},
    state::State,
};
use ::winit::window::CursorIcon;
use smithay::{
    backend::{
        allocator::{
            Fourcc,
            dmabuf::Dmabuf,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        },
        drm::{DrmDevice, DrmDeviceFd, GbmBufferedSurface},
        egl::{EGLContext, EGLDisplay},
        input::InputEvent,
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{
            Bind, Frame, Offscreen, Renderer,
            gles::{GlesRenderer, GlesTarget, GlesTexture},
        },
        session::{Event as SessionEvent, Session, libseat::LibSeatSession},
    },
    reexports::{
        calloop::LoopHandle,
        drm::control::{Device as ControlDevice, Event, Mode, ModeTypeFlags, connector, crtc},
        input::Libinput,
        rustix::fs::OFlags,
    },
    utils::{DeviceFd, Physical, Rectangle, Size, Transform},
};
use std::{
    cell::RefCell,
    error::Error,
    fs,
    io::{self, IsTerminal},
    os::{
        fd::{AsFd, AsRawFd},
        unix::fs::{FileTypeExt, MetadataExt},
    },
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

type Surface = GbmBufferedSurface<GbmAllocator<DrmDeviceFd>, ()>;

pub(crate) struct NativeOutput {
    surface: Option<Surface>,
    buffer: Option<Dmabuf>,
    renderer: GlesRenderer,
    // The shared glass materials require the original bottom-left scene
    // orientation. A separate scanout pass converts that scene into KMS
    // orientation without modifying any Dock geometry or optical parameters.
    scene: GlesTexture,
    device: Rc<RefCell<DrmDevice>>,
    session: LibSeatSession,
    size: Size<i32, Physical>,
    refresh_mhz: i32,
}

fn is_tty_name(name: &str) -> bool {
    name.strip_prefix("tty").is_some_and(|n| {
        !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit())
            && n.parse::<u32>().is_ok_and(|v| (1..=63).contains(&v))
    })
}

pub(crate) fn check_session() -> Result<(), Box<dyn Error>> {
    if std::env::var_os("VEYRA_EXPERIMENTAL_DRM").as_deref() != Some(std::ffi::OsStr::new("1")) {
        return Err("Native DRM is experimental; requires explicit VEYRA_EXPERIMENTAL_DRM=1 in a separate test TTY".into());
    }
    // Never acquire DRM from a desktop-launched terminal, SSH, root or
    // an inactive VT. Check before libseat or any primary device is opened.
    if unsafe { libc::geteuid() } == 0
        || !io::stdin().is_terminal()
        || [
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "WAYLAND_SOCKET",
            "SSH_CONNECTION",
            "SSH_TTY",
        ]
        .iter()
        .any(|k| std::env::var_os(k).is_some())
    {
        return Err("Native DRM requires a local unprivileged text console, without another graphical session".into());
    }
    let tty = fs::read_link("/proc/self/fd/0")?;
    let name = tty
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Missing TTY name")?;
    let active = fs::read_to_string("/sys/class/tty/tty0/active")?;
    if !is_tty_name(name) || tty != Path::new("/dev").join(name) || active.trim() != name {
        return Err("Native DRM refuses an inactive or non-kernel TTY".into());
    }
    Ok(())
}

fn is_card_name(name: &str) -> bool {
    name.strip_prefix("card")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

// Read sysfs only; an ambiguous card or multiple attached displays is a
// deliberate stop for this first single-output driver.
fn discover_card(sysfs: &Path, dev: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let mut candidates = Vec::new();
    for entry in fs::read_dir(sysfs)? {
        let entry = entry?;
        let file = entry.file_name();
        let Some(name) = file.to_str() else { continue };
        let Some((card, _)) = name.split_once('-') else {
            continue;
        };
        if !is_card_name(card) {
            continue;
        }
        let status = fs::read_to_string(entry.path().join("status"))?;
        if status.trim() == "connected" {
            let modes = fs::read_to_string(entry.path().join("modes"))?;
            if modes.trim().is_empty() {
                return Err("Connected output has no modes".into());
            }
            candidates.push(dev.join(card));
        }
    }
    if candidates.len() != 1 {
        return Err(format!(
            "First native driver requires one connected output, found {}",
            candidates.len()
        )
        .into());
    }
    Ok(candidates.remove(0))
}

fn select_output(
    device: &DrmDevice,
) -> Result<(connector::Handle, crtc::Handle, Mode), Box<dyn Error>> {
    let resources = device.resource_handles()?;
    let connected = resources
        .connectors()
        .iter()
        .map(|c| device.get_connector(*c, true))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|c| c.state() == connector::State::Connected)
        .collect::<Vec<_>>();
    if connected.len() != 1 {
        return Err("DRM topology changed or multiple outputs connected; refusing modeset".into());
    }
    let conn = &connected[0];
    let mode = conn
        .modes()
        .iter()
        .find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))
        .or_else(|| conn.modes().first())
        .copied()
        .ok_or("No output mode")?;
    let (w, h) = mode.size();
    if w < 640 || h < 480 || w > 4096 || h > 2160 || !(24..=240).contains(&mode.vrefresh()) {
        return Err("Output mode outside first native driver bounds".into());
    }
    let current = match conn.current_encoder() {
        Some(e) => device.get_encoder(e)?.crtc(),
        None => None,
    };
    let mut possible = Vec::new();
    for encoder in conn.encoders() {
        let e = device.get_encoder(*encoder)?;
        for c in resources.filter_crtcs(e.possible_crtcs()) {
            if !possible.contains(&c) {
                possible.push(c);
            }
        }
    }
    let selected = current
        .filter(|c| possible.contains(c))
        .or_else(|| possible.first().copied())
        .ok_or("No compatible CRTC")?;
    for c in resources.crtcs() {
        if *c != selected && device.get_crtc(*c)?.mode().is_some() {
            return Err("Another CRTC is active; refusing to disturb another output".into());
        }
    }
    Ok((conn.handle(), selected, mode))
}

impl DisplayBackend for NativeOutput {
    fn open(
        _logical_size: (u32, u32),
        handle: &LoopHandle<'_, State>,
        damage_epoch: DamageEpoch,
    ) -> Result<Self, Box<dyn Error>> {
        check_session()?;
        let card = discover_card(Path::new("/sys/class/drm"), Path::new("/dev/dri"))?;
        let meta = fs::symlink_metadata(&card)?;
        if !meta.file_type().is_char_device() {
            return Err("DRM card is not a primary character device".into());
        }
        let (mut session, notifier) = LibSeatSession::new()?;
        if !session.is_active() || session.seat() != "seat0" {
            return Err("libseat did not grant an active seat0; no device opened".into());
        }
        let fd = session.open(&card, OFlags::RDWR | OFlags::CLOEXEC | OFlags::NONBLOCK)?;
        // Ensure libseat returned the same kernel device we selected.
        let stat = smithay::reexports::rustix::fs::fstat(&fd)?;
        if stat.st_rdev != meta.rdev() {
            return Err("DRM card identity changed".into());
        }
        let fd = DrmDeviceFd::new(DeviceFd::from(fd));
        let (mut drm, _notifier) = DrmDevice::new(fd.clone(), false)?;
        let (connector, crtc, mode) = select_output(&drm)?;
        let size = (i32::from(mode.size().0), i32::from(mode.size().1)).into();
        let gbm = GbmDevice::new(fd)?;
        // GBM and its owned device descriptor remain alive inside the display
        // and allocator. No host EGL window or X11 connection is created.
        let display = unsafe { EGLDisplay::new(gbm.clone())? };
        let context = EGLContext::new(&display)?;
        let mut renderer = unsafe { GlesRenderer::new(context)? };
        let scene: GlesTexture = renderer.create_buffer(
            Fourcc::Abgr8888,
            (i32::from(mode.size().0), i32::from(mode.size().1)).into(),
        )?;
        let formats = <GlesRenderer as Bind<Dmabuf>>::supported_formats(&renderer)
            .ok_or("No EGL dmabuf rendering formats")?;
        let allocator = GbmAllocator::new(gbm, GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT);
        let surface = Surface::new(
            drm.create_surface(crtc, mode, &[connector])?,
            allocator,
            &[Fourcc::Argb8888, Fourcc::Xrgb8888],
            formats.iter().copied(),
        )?;
        let device = Rc::new(RefCell::new(drm));
        let mut input = Libinput::new_with_udev(LibinputSessionInterface::from(session.clone()));
        input
            .udev_assign_seat(&session.seat())
            .map_err(|_| "Cannot attach libinput to active seat")?;
        let pause_input = input.clone();
        let pause_device = device.clone();
        handle.insert_source(notifier, move |event, _, state| {
            if matches!(event, SessionEvent::PauseSession) {
                // First version terminates cleanly on seat loss instead of
                // trying to restore or switching another VT automatically.
                pause_input.suspend();
                pause_device.borrow_mut().pause();
                damage_epoch.set(damage_epoch.get().wrapping_add(1));
                state.running = false;
            }
        })?;
        let active = session.clone();
        handle.insert_source(LibinputInputBackend::new(input), move |event, _, state| {
            if !active.is_active() || !state.running {
                return;
            }
            let motion = matches!(
                &event,
                InputEvent::PointerMotion { .. } | InputEvent::PointerMotionAbsolute { .. }
            );
            state.input(event);
            if motion {
                // The software cursor is a full-screen redraw in v1.
                state.dirty = true;
            }
        })?;
        eprintln!(
            "native DRM selected {:?} connector={connector:?} crtc={crtc:?} {}x{} {}Hz",
            card,
            mode.size().0,
            mode.size().1,
            mode.vrefresh()
        );
        Ok(Self {
            surface: Some(surface),
            buffer: None,
            renderer,
            scene,
            device,
            session,
            size,
            refresh_mhz: mode.vrefresh() as i32 * 1000,
        })
    }
    fn size(&self) -> Size<i32, Physical> {
        self.size
    }
    fn scale(&self) -> f64 {
        1.
    }
    fn refresh_mhz(&self) -> i32 {
        self.refresh_mhz
    }
    fn software_cursor(&self) -> bool {
        true
    }
    fn transform(&self) -> Transform {
        Transform::Flipped180
    }
    fn bind(&mut self) -> Result<(&mut GlesRenderer, GlesTarget<'_>), Box<dyn Error>> {
        if !self.session.is_active() {
            return Err("Native seat inactive".into());
        }
        let (buffer, _age) = self
            .surface
            .as_mut()
            .ok_or("Missing DRM surface")?
            .next_buffer()?;
        self.buffer = Some(buffer);
        let target = self.renderer.bind(&mut self.scene)?;
        Ok((&mut self.renderer, target))
    }
    fn age_source(&self) -> AgeSource {
        AgeSource::Unknown
    }
    fn submit(
        &mut self,
        _damage: Option<&[Rectangle<i32, Physical>]>,
    ) -> Result<(), Box<dyn Error>> {
        if !self.session.is_active() {
            return Err("Native seat inactive".into());
        }
        let surface = self.surface.as_mut().ok_or("Missing DRM surface")?;
        // The same oriented RGBA scene as Winit supports the existing live
        // optical sampling. Draw the complete vertically flipped scene into
        // the GBM scanout target using the GPU, never mapping host pixels.
        {
            let buffer = self.buffer.as_mut().ok_or("Missing scanout buffer")?;
            let mut target = self.renderer.bind(buffer)?;
            let mut frame = self
                .renderer
                .render(&mut target, self.size, Transform::Normal)?;
            let dst = Rectangle::from_size(self.size);
            let src = Rectangle::from_size((f64::from(self.size.w), f64::from(self.size.h)).into());
            Frame::render_texture_from_to(
                &mut frame,
                &self.scene,
                src,
                dst,
                &[dst],
                &[],
                Transform::Flipped180,
                1.0,
            )?;
            frame.finish()?.wait()?;
        }
        // Only one frame in flight. Retire it exclusively on the matching CRTC page flip.
        surface.queue_buffer(None, None, ())?;
        let crtc = surface.crtc();
        let deadline = Instant::now() + Duration::from_millis(250);
        let drm = self.device.borrow();
        let mut poll = libc::pollfd {
            fd: drm.as_fd().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("Native page flip timed out".into());
            }
            poll.revents = 0;
            let ms = remaining.as_millis().max(1).min(250) as i32;
            // SAFETY: valid single pollfd and finite timeout; no fd ownership transfer.
            let result = unsafe { libc::poll(&mut poll, 1, ms) };
            if result < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err.into());
            }
            if poll.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                return Err("DRM session lost during presentation".into());
            }
            if poll.revents & libc::POLLIN == 0 {
                continue;
            }
            for event in drm.receive_events()? {
                if let Event::PageFlip(flip) = event
                    && flip.crtc == crtc
                {
                    if surface.frame_submitted()?.is_none() {
                        return Err("Unexpected DRM flip".into());
                    }
                    self.buffer = None;
                    if std::env::var_os("VEYRA_NATIVE_TRACE").is_some() {
                        eprintln!(
                            "native DRM frame presented crtc={crtc:?} sequence={}",
                            flip.frame
                        );
                    }
                    return Ok(());
                }
            }
        }
    }
    fn set_cursor(&self, _icon: CursorIcon) { /* shared software cursor */
    }
    fn hide_on_secure_failure(&mut self) {
        // Drop only the owned CRTC surface; Smithay retires/clears it.
        // This is a development session, not yet a host login/security boundary.
        self.buffer.take();
        self.surface.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tty_and_card_names_are_strict() {
        for s in ["tty1", "tty63"] {
            assert!(is_tty_name(s));
        }
        for s in ["tty0", "tty64", "tty", "ttyS0", "pts/1", "tty-1"] {
            assert!(!is_tty_name(s));
        }
        assert!(is_card_name("card19"));
        for s in ["renderD128", "card", "card0-eDP-1", "card-1"] {
            assert!(!is_card_name(s));
        }
    }
    #[test]
    fn discovery_refuses_ambiguity_and_empty_modes() -> Result<(), Box<dyn Error>> {
        let d = tempfile::tempdir()?;
        let sys = d.path().join("sys");
        fs::create_dir(&sys)?;
        let dev = d.path().join("dev");
        let add = |name: &str, status: &str, modes: &str| -> io::Result<()> {
            let p = sys.join(name);
            fs::create_dir(&p)?;
            fs::write(p.join("status"), status)?;
            fs::write(p.join("modes"), modes)
        };
        add("card1-DP-1", "connected", "1920x1080\n")?;
        add("card2-HDMI-A-1", "disconnected", "")?;
        assert_eq!(discover_card(&sys, &dev)?, dev.join("card1"));
        add("card1-DP-2", "connected", "1920x1080\n")?;
        assert!(discover_card(&sys, &dev).is_err());
        fs::write(sys.join("card1-DP-2/status"), "disconnected")?;
        fs::write(sys.join("card1-DP-1/modes"), "")?;
        assert!(discover_card(&sys, &dev).is_err());
        Ok(())
    }
}
