use drm::{
    buffer::{Buffer, DrmFourcc},
    control::{
        connector, crtc, dumbbuffer::DumbBuffer, framebuffer, Device as _, Event, Mode,
        ModeTypeFlags, PageFlipFlags,
    },
    Device as _,
};
use std::{
    env, fs, io,
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd},
        unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
struct Card(fs::File);
impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl drm::Device for Card {}
impl drm::control::Device for Card {}

struct Master<'a>(&'a Card);
impl Drop for Master<'_> {
    fn drop(&mut self) {
        let _ = self.0.release_master_lock();
    }
}

fn card_name(path: &Path) -> Result<&str> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("missing card name")?;
    let digits = name.strip_prefix("card").ok_or("not a primary DRM card")?;
    if digits.is_empty()
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || (digits.len() > 1 && digits.starts_with('0'))
        || digits.parse::<u32>().is_err()
        || path.as_os_str() != Path::new("/dev/dri").join(name).as_os_str()
    {
        return Err("expected exact canonical /dev/dri/cardN".into());
    }
    Ok(name)
}

fn check_sysfs(sys: &Path, name: &str) -> Result<(u32, u32)> {
    let node = sys.join("class/drm").join(name);
    let driver = node.join("device/driver").canonicalize()?;
    let expected = sys.join("bus/platform/drivers/vkms");
    if driver != expected {
        return Err(format!("refusing non-VKMS sysfs driver: {}", driver.display()).into());
    }
    let dev = fs::read_to_string(node.join("dev"))?;
    let (major, minor) = dev
        .trim()
        .split_once(':')
        .ok_or("invalid sysfs dev number")?;
    let major = major.parse()?;
    if major != 226 {
        return Err("not a DRM device number".into());
    }
    Ok((major, minor.parse()?))
}

fn check_node(meta: &fs::Metadata, expected: (u32, u32)) -> Result<()> {
    let rdev = meta.rdev();
    if !meta.file_type().is_char_device() || (libc::major(rdev), libc::minor(rdev)) != expected {
        return Err("device node does not match VKMS sysfs major:minor".into());
    }
    Ok(())
}

fn open_vkms(path: &Path) -> Result<Card> {
    let name = card_name(path)?;
    let sys = Path::new("/sys");
    let expected = check_sysfs(sys, name)?;
    if path.canonicalize()? != path {
        return Err("refusing symlink or alias".into());
    }
    check_node(&fs::symlink_metadata(path)?, expected)?;
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)?;
    check_node(&file.metadata()?, expected)?;
    if check_sysfs(sys, name)? != expected {
        return Err("device changed while opening".into());
    }
    let card = Card(file);
    if card.get_driver()?.name() != "vkms" {
        return Err("kernel DRM driver is not VKMS".into());
    }
    Ok(card)
}

fn unused_output(card: &Card) -> Result<(connector::Handle, crtc::Handle, Mode)> {
    let resources = card.resource_handles()?;
    if !resources
        .crtcs()
        .iter()
        .map(|&c| card.get_crtc(c))
        .collect::<io::Result<Vec<_>>>()?
        .iter()
        .all(|c| c.mode().is_none() && c.framebuffer().is_none())
    {
        return Err("VKMS card already has an active CRTC; refusing".into());
    }
    for &handle in resources.connectors() {
        let conn = card.get_connector(handle, false)?;
        if conn.state() != connector::State::Connected {
            continue;
        }
        let Some(&mode) = conn
            .modes()
            .iter()
            .find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))
            .or_else(|| conn.modes().first())
        else {
            continue;
        };
        for &encoder in conn.encoders() {
            let encoder = card.get_encoder(encoder)?;
            if let Some(crtc) = resources.filter_crtcs(encoder.possible_crtcs()).first() {
                return Ok((handle, *crtc, mode));
            }
        }
    }
    Err("no connected VKMS connector with mode and compatible CRTC".into())
}

struct Frame<'a> {
    card: &'a Card,
    buffer: DumbBuffer,
    fb: Option<framebuffer::Handle>,
}
impl<'a> Frame<'a> {
    fn new(card: &'a Card, (w, h): (u32, u32), color: u32) -> Result<Self> {
        let buffer = card.create_dumb_buffer((w, h), DrmFourcc::Xrgb8888, 32)?;
        let mut owned = Self {
            card,
            buffer,
            fb: None,
        };
        let pitch = owned.buffer.pitch() as usize;
        let width_bytes = w as usize * 4;
        {
            let mut mapped = card.map_dumb_buffer(&mut owned.buffer)?;
            if pitch < width_bytes
                || pitch
                    .checked_mul(h as usize)
                    .is_none_or(|n| n > mapped.len())
            {
                return Err("invalid VKMS buffer pitch/size".into());
            }
            for y in 0..h as usize {
                for pixel in mapped[y * pitch..y * pitch + width_bytes]
                    .as_chunks_mut::<4>()
                    .0
                {
                    *pixel = color.to_le_bytes();
                }
            }
        }
        owned.fb = Some(card.add_framebuffer(&owned.buffer, 24, 32)?);
        Ok(owned)
    }
    fn handle(&self) -> framebuffer::Handle {
        self.fb.expect("registered framebuffer")
    }
}
impl Drop for Frame<'_> {
    fn drop(&mut self) {
        if let Some(fb) = self.fb {
            let _ = self.card.destroy_framebuffer(fb);
        }
        let _ = self.card.destroy_dumb_buffer(self.buffer);
    }
}

fn wait_flip(card: &Card, crtc: crtc::Handle) -> Result<u32> {
    let expires = Instant::now() + Duration::from_secs(2);
    loop {
        let remaining = expires.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("timed out waiting for VKMS page flip".into());
        }
        let mut poll = libc::pollfd {
            fd: card.as_fd().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // A single initialized pollfd is valid for the duration of this call.
        let ret = unsafe { libc::poll(&mut poll, 1, remaining.as_millis().max(1) as i32) };
        if ret < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err.into());
        }
        if poll.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return Err("VKMS event fd stopped responding".into());
        }
        if poll.revents & libc::POLLIN == 0 {
            continue;
        }
        match card.receive_events() {
            Ok(events) => {
                for event in events {
                    if let Event::PageFlip(flip) = event {
                        if flip.crtc == crtc {
                            return Ok(flip.frame);
                        }
                    }
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) => {}
            Err(err) => return Err(err.into()),
        }
    }
}

fn scanout(path: PathBuf) -> Result<()> {
    let card = open_vkms(&path)?;
    card.acquire_master_lock()?;
    let _master = Master(&card);
    let (connector, crtc, mode) = unused_output(&card)?;
    let (w, h) = mode.size();
    if !(1..=4096).contains(&w) || !(1..=4096).contains(&h) {
        return Err("unreasonable VKMS mode dimensions".into());
    }
    let a = Frame::new(&card, (u32::from(w), u32::from(h)), 0x00264ca7)?;
    let b = Frame::new(&card, (u32::from(w), u32::from(h)), 0x00bd563d)?;
    card.set_crtc(crtc, Some(a.handle()), (0, 0), &[connector], Some(mode))?;
    let outcome: Result<(u32, u32)> = (|| {
        card.page_flip(crtc, b.handle(), PageFlipFlags::EVENT, None)?;
        let one = wait_flip(&card, crtc)?;
        card.page_flip(crtc, a.handle(), PageFlipFlags::EVENT, None)?;
        let two = wait_flip(&card, crtc)?;
        let delta = two.wrapping_sub(one);
        if delta == 0 || delta >= 1 << 31 {
            return Err("page-flip sequence did not advance".into());
        }
        Ok((one, two))
    })();
    let cleanup = card.set_crtc(crtc, None, (0, 0), &[], None);
    let (one, two) = match (outcome, cleanup) {
        (Ok(frames), Ok(())) => frames,
        (Err(err), Ok(())) => return Err(err),
        (result, Err(err)) => {
            return Err(
                format!("failed to disable VKMS CRTC after test ({result:?}): {err}").into(),
            )
        }
    };
    println!("PASS virtual KMS: {path:?} {connector:?} {crtc:?} {w}x{h} flips {one} -> {two}; CRTC disabled");
    Ok(())
}

fn run() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.is_empty() || args == ["--help"] || args == ["-h"] {
        println!("Usage: veyra-vkms-scanout --vkms-only /dev/dri/cardN");
        println!("Changes only an explicitly named, idle VKMS card. Test in an isolated guest.");
        println!("No module loading, device discovery, or physical display testing.");
        return Ok(());
    }
    if args.len() != 2 || args[0] != "--vkms-only" {
        return Err("use --help; requires explicit --vkms-only and one exact card path".into());
    }
    scanout(PathBuf::from(&args[1]))
}

fn main() {
    if let Err(err) = run() {
        eprintln!("VKMS scanout smoke: {err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn accepts_only_exact_primary_card_path() {
        assert_eq!(card_name(Path::new("/dev/dri/card12")).unwrap(), "card12");
        for path in [
            "card1",
            "/dev/dri/renderD128",
            "/dev/dri/card01",
            "/dev/dri//card1",
            "/dev/dri/card1/",
            "/dev/dri/../dri/card1",
            "/tmp/card1",
            "/dev/dri/card4294967296",
        ] {
            assert!(card_name(Path::new(path)).is_err(), "accepted {path}");
        }
    }

    #[test]
    fn anchored_sysfs_accepts_vkms_and_refuses_i915_or_lookalike() {
        let p = env::temp_dir().join(format!("veyra-vkms-fixture-{}", std::process::id()));
        fs::create_dir(&p).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let p = Cleanup(p);
        let node = p.0.join("class/drm/card7");
        let vkms = p.0.join("bus/platform/drivers/vkms");
        fs::create_dir_all(node.join("device")).unwrap();
        fs::create_dir_all(&vkms).unwrap();
        fs::write(node.join("dev"), "226:7\n").unwrap();
        for target in [
            p.0.join("bus/pci/drivers/i915"),
            p.0.join("foreign/vkms"),
            vkms,
        ] {
            fs::create_dir_all(&target).unwrap();
            let driver = node.join("device/driver");
            symlink(&target, &driver).unwrap();
            let result = check_sysfs(&p.0, "card7");
            if target == p.0.join("bus/platform/drivers/vkms") {
                assert_eq!(result.unwrap(), (226, 7));
            } else {
                assert!(result.unwrap_err().to_string().contains("non-VKMS"));
            }
            fs::remove_file(&driver).unwrap();
        }
        assert!(check_node(&fs::metadata(node.join("dev")).unwrap(), (226, 7)).is_err());
    }
}
