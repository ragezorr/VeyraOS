//! Files-side half of the compositor's inherited, private menu datagram pair.
//! An action is accepted once against the exact most recent published UI state.
use std::{
    ffi::OsString,
    io,
    mem::{MaybeUninit, size_of},
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        unix::net::UnixDatagram,
    },
};
use veyra_ui::files_menu_ipc::{Action, Availability, FD_ENV, Request};

#[derive(Eq, PartialEq)]
pub struct Context {
    pub directory_epoch: u64,
    pub selection_key: Option<OsString>,
    pub query: Option<String>,
    pub mode_list: bool,
    pub blockers: u8,
    pub create: bool,
    pub rename: bool,
    // Stable identity for the one resumable operation, not its byte counter.
    pub progress_batch: Option<u64>,
}

pub struct Channel {
    socket: UnixDatagram,
    context: Option<Context>,
    generation: u64,
    sent: bool,
}

impl Channel {
    pub fn inherited() -> io::Result<Option<Self>> {
        let Some(value) = std::env::var_os(FD_ENV) else {
            return Ok(None);
        };
        let bad = || io::Error::other("invalid inherited Files menu socket");
        let fd = value
            .to_str()
            .and_then(|value| value.parse::<RawFd>().ok())
            .filter(|fd| *fd >= 3)
            .ok_or_else(bad)?;
        let mut socket_type = 0i32;
        let mut len = size_of::<i32>() as libc::socklen_t;
        let mut peer = MaybeUninit::<libc::sockaddr_storage>::zeroed();
        let mut peer_len = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
        // SAFETY: all output storage is valid for the supplied lengths and no
        // ownership is assumed until the socket is verified.
        let ok = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_TYPE,
                (&mut socket_type as *mut i32).cast(),
                &mut len,
            ) == 0
                && socket_type == libc::SOCK_DGRAM
                && libc::getpeername(fd, peer.as_mut_ptr().cast(), &mut peer_len) == 0
                && peer.assume_init().ss_family as i32 == libc::AF_UNIX
        };
        if !ok {
            return Err(bad());
        }
        // SAFETY: this validated descriptor was inherited as the uniquely
        // owned client endpoint; set close-on-exec before any worker starts.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the launcher's inherited client socket is transferred here.
        let socket = unsafe { UnixDatagram::from_raw_fd(fd) };
        socket.set_nonblocking(true)?;
        Ok(Some(Self::new(socket)))
    }

    fn new(socket: UnixDatagram) -> Self {
        Self {
            socket,
            context: None,
            generation: 0,
            sent: false,
        }
    }

    pub fn fd(&self) -> RawFd {
        self.socket.as_raw_fd()
    }

    pub fn events(&self) -> i16 {
        libc::POLLIN | if self.sent { 0 } else { libc::POLLOUT }
    }

    fn advance(&mut self) -> io::Result<()> {
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| io::Error::other("Files menu generation exhausted"))?;
        self.sent = false;
        Ok(())
    }

    pub fn publish(&mut self, state: Context) -> io::Result<()> {
        if self.context.as_ref() != Some(&state) {
            self.advance()?;
            self.context = Some(state);
        }
        self.flush()
    }

    pub fn flush(&mut self) -> io::Result<()> {
        if !self.sent {
            let context = self.context.as_ref().expect("current menu context");
            let bytes = Availability {
                generation: self.generation,
                create: context.create,
                rename: context.rename,
                show_copy_progress: context.progress_batch.is_some(),
            }
            .encode();
            match self.socket.send(&bytes) {
                Ok(n) if n == bytes.len() => self.sent = true,
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                Err(err) => return Err(err),
                Ok(_) => return Err(io::Error::other("short Files menu datagram")),
            }
        }
        Ok(())
    }

    pub fn receive(&mut self) -> io::Result<Option<Action>> {
        // A one-byte-larger buffer distinguishes a correctly-sized message
        // from a valid-looking prefix of a truncated datagram.
        let mut bytes = [0u8; 13];
        for _ in 0..32 {
            let n = match self.socket.recv(&mut bytes) {
                Ok(n) => n,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            };
            let Some(req) = Request::decode(&bytes[..n]) else {
                continue;
            };
            if !self.sent || req.generation != self.generation {
                continue;
            }
            let Some(ctx) = self.context.as_ref() else {
                continue;
            };
            let allowed = match req.action {
                Action::NewFolder => ctx.create,
                Action::Rename => ctx.rename,
                Action::ShowCopyProgress => ctx.progress_batch.is_some(),
            };
            // Advance even for a command from the current generation that is
            // already locally blocked. No current message is replayable.
            self.advance()?;
            return Ok(allowed.then_some(req.action));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn state(key: Option<&str>) -> Context {
        Context {
            directory_epoch: 1,
            selection_key: key.map(OsString::from),
            query: None,
            mode_list: false,
            blockers: 0,
            create: true,
            rename: key.is_some(),
            progress_batch: None,
        }
    }
    fn available(peer: &UnixDatagram) -> Availability {
        let mut b = [0; 13];
        let len = peer.recv(&mut b).unwrap();
        Availability::decode(&b[..len]).unwrap()
    }
    #[test]
    fn rejects_stale_target_and_duplicate_generation() {
        let (client, peer) = UnixDatagram::pair().unwrap();
        client.set_nonblocking(true).unwrap();
        let mut channel = Channel::new(client);
        channel.publish(state(Some("first.txt"))).unwrap();
        let first = available(&peer);
        channel.publish(state(Some("other.txt"))).unwrap();
        let current = available(&peer);
        assert!(first.rename && current.rename && current.generation > first.generation);
        let request = |g| {
            Request {
                generation: g,
                action: Action::Rename,
            }
            .encode()
        };
        peer.send(&request(first.generation)).unwrap();
        peer.send(&request(current.generation)).unwrap();
        assert_eq!(channel.receive().unwrap(), Some(Action::Rename));
        peer.send(&request(current.generation)).unwrap();
        assert_eq!(channel.receive().unwrap(), None);
        channel.publish(state(Some("other.txt"))).unwrap();
        assert!(available(&peer).generation > current.generation);
    }
    #[test]
    fn copy_progress_is_scoped_to_the_current_hidden_batch() {
        let (client, peer) = UnixDatagram::pair().unwrap();
        client.set_nonblocking(true).unwrap();
        let mut channel = Channel::new(client);
        let mut first = state(None);
        first.progress_batch = Some(21);
        channel.publish(first).unwrap();
        let stale = available(&peer);
        let mut second = state(None);
        second.progress_batch = Some(31);
        channel.publish(second).unwrap();
        let current = available(&peer);
        assert!(stale.show_copy_progress && current.show_copy_progress);
        assert!(current.generation > stale.generation);
        let request = |generation| {
            Request {
                generation,
                action: Action::ShowCopyProgress,
            }
            .encode()
        };
        peer.send(&request(stale.generation)).unwrap();
        peer.send(&request(current.generation)).unwrap();
        assert_eq!(channel.receive().unwrap(), Some(Action::ShowCopyProgress));
        peer.send(&request(current.generation)).unwrap();
        assert_eq!(channel.receive().unwrap(), None);
        channel.publish(state(None)).unwrap();
        assert!(!available(&peer).show_copy_progress);
    }

    #[test]
    fn ignores_oversized_and_consumes_disabled_request_once() {
        let (client, peer) = UnixDatagram::pair().unwrap();
        client.set_nonblocking(true).unwrap();
        let mut channel = Channel::new(client);
        channel.publish(state(None)).unwrap();
        let current = available(&peer);
        let denied = Request {
            generation: current.generation,
            action: Action::Rename,
        }
        .encode();
        let mut malformed = denied.to_vec();
        malformed.push(0);
        peer.send(&malformed).unwrap();
        assert_eq!(channel.receive().unwrap(), None);
        assert_eq!(channel.generation, current.generation);
        peer.send(&denied).unwrap();
        assert_eq!(channel.receive().unwrap(), None);
        channel.publish(state(None)).unwrap();
        assert!(available(&peer).generation > current.generation);
    }
}
