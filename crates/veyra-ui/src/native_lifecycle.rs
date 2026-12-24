//! Private inherited control endpoint for shell-owned native applications.
//! Ordinary XDG close destroys a window. Only a separate shell command can
//! request application exit. No process signal, public socket, or app_id grant.
use std::{
    io,
    mem::{MaybeUninit, size_of},
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        unix::net::UnixDatagram,
    },
};

pub const FD_ENV: &str = "VEYRA_NATIVE_LIFECYCLE_FD";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Open,
    Quit,
    Downloads,
    Trash,
    Keyboard,
    PrepareSessionQuit(u64),
    CommitSessionQuit(u64),
    CancelSessionQuit(u64),
}
impl Command {
    pub fn send(self, socket: &UnixDatagram) -> io::Result<()> {
        let (tag, token) = match self {
            Self::Open => (b'O', None),
            Self::Quit => (b'Q', None),
            Self::Downloads => (b'D', None),
            Self::Trash => (b'T', None),
            Self::Keyboard => (b'K', None),
            Self::PrepareSessionQuit(token) => (b'P', Some(token)),
            Self::CommitSessionQuit(token) => (b'C', Some(token)),
            Self::CancelSessionQuit(token) => (b'X', Some(token)),
        };
        let mut packet = [0u8; 9];
        packet[0] = tag;
        let len = if let Some(token) = token {
            packet[1..].copy_from_slice(&token.to_le_bytes());
            9
        } else { 1 };
        send_packet(socket, &packet[..len])
    }
    fn decode(packet: &[u8]) -> Option<Self> {
        match packet {
            b"O" => Some(Self::Open),
            b"Q" => Some(Self::Quit),
            b"D" => Some(Self::Downloads),
            b"T" => Some(Self::Trash),
            b"K" => Some(Self::Keyboard),
            [tag, rest @ ..] if rest.len() == 8 => {
                let token = u64::from_le_bytes(rest.try_into().ok()?);
                match tag {
                    b'P' => Some(Self::PrepareSessionQuit(token)),
                    b'C' => Some(Self::CommitSessionQuit(token)),
                    b'X' => Some(Self::CancelSessionQuit(token)),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

fn send_packet(socket: &UnixDatagram, packet: &[u8]) -> io::Result<()> {
    if socket.send(packet)? == packet.len() {
        Ok(())
    } else {
        Err(io::Error::other("short native lifecycle packet"))
    }
}

/// Reply from the inherited native endpoint. A fresh session-quit token
/// prevents a delayed refusal from an earlier request from being reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuitAnswer { Ready, SaveFailed, Busy }
impl QuitAnswer {
    pub fn receive(socket: &UnixDatagram, token: u64) -> io::Result<Option<Self>> {
        let mut packet = [0; 10];
        for _ in 0..32 {
            match socket.recv(&mut packet) {
                Ok(9) if packet[1..9] == token.to_le_bytes() => {
                    match packet[0] {
                        b'Y' => return Ok(Some(Self::Ready)),
                        b'F' => return Ok(Some(Self::SaveFailed)),
                        b'B' => return Ok(Some(Self::Busy)),
                        _ => (),
                    }
                }
                Ok(_) => (),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                Err(err) => return Err(err),
            }
        }
        Ok(None)
    }
    fn send(self, socket: &UnixDatagram, token: u64) -> io::Result<()> {
        let mut packet = [0;9];
        packet[0] = match self { Self::Ready => b'Y', Self::SaveFailed => b'F', Self::Busy => b'B' };
        packet[1..].copy_from_slice(&token.to_le_bytes());
        send_packet(socket,&packet)
    }
}

pub struct Lifecycle {
    socket: Option<UnixDatagram>,
    closing: bool,
    closed: bool,
    prepared_session_quit: Option<u64>,
}
impl Lifecycle {
    pub fn inherited() -> io::Result<Self> {
        let socket = if let Some(value) = std::env::var_os(FD_ENV) {
            let fd = value.to_str().and_then(|v| v.parse::<RawFd>().ok())
                .filter(|&fd| fd >= 3)
                .ok_or_else(|| io::Error::other("invalid native lifecycle descriptor"))?;
            let mut kind = 0i32;
            let mut len = size_of::<i32>() as libc::socklen_t;
            let mut peer = MaybeUninit::<libc::sockaddr_storage>::zeroed();
            let mut peer_len = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
            // Validate the connected inherited UNIX datagram before taking
            // ownership; only the private socketpair created by our launcher
            // is ever passed. Make the endpoint close-on-exec immediately.
            let valid = unsafe {
                libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_TYPE,
                    (&mut kind as *mut i32).cast(), &mut len) == 0
                    && kind == libc::SOCK_DGRAM
                    && libc::getpeername(fd, peer.as_mut_ptr().cast(), &mut peer_len) == 0
                    && peer.assume_init().ss_family as i32 == libc::AF_UNIX
            };
            if !valid {
                return Err(io::Error::other("invalid native lifecycle socket"));
            }
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
                return Err(io::Error::last_os_error());
            }
            let socket = unsafe { UnixDatagram::from_raw_fd(fd) };
            socket.set_nonblocking(true)?;
            Some(socket)
        } else {
            None
        };
        Ok(Self { socket, closing: false, closed: false, prepared_session_quit: None })
    }

    pub fn fd(&self) -> RawFd {
        self.socket.as_ref().map_or(-1, AsRawFd::as_raw_fd)
    }

    pub fn request_close(&mut self) -> bool {
        if self.socket.is_none() {
            return false; // standalone client maintains its original behavior
        }
        self.closing |= !self.closed;
        true
    }

    pub fn take_close(&mut self) -> bool {
        if !std::mem::take(&mut self.closing) {
            return false;
        }
        self.closed = true;
        true
    }

    pub fn is_closed(&self) -> bool { self.closed }

    /// Mark a new, uncommitted toplevel ready for its initial configure.
    pub fn reopen(&mut self) -> bool {
        std::mem::take(&mut self.closed)
    }

    pub fn answer_session_quit(&mut self, token: u64, answer: QuitAnswer) {
        self.prepared_session_quit = None;
        if let Some(socket) = &self.socket
            && answer.send(socket, token).is_ok()
            && answer == QuitAnswer::Ready
        {
            self.prepared_session_quit = Some(token);
        }
        // Failed sends never autonomously exit; parent times out safely.
    }

    pub fn cancel_session_quit(&mut self, token: u64) {
        if self.prepared_session_quit == Some(token) {
            self.prepared_session_quit = None;
        }
    }

    pub fn commit_session_quit(&mut self, token: u64) -> bool {
        if self.prepared_session_quit == Some(token) {
            self.prepared_session_quit = None;
            true
        } else {
            false
        }
    }

    /// Drain bounded whole datagrams, with Quit taking precedence over opens.
    /// Malformed commands have no effect. Unlike an app_id this channel is
    /// a process-owned, inherited capability, never available to XDG peers.
    pub fn command(&self) -> io::Result<Option<Command>> {
        let Some(socket) = &self.socket else { return Ok(None); };
        let mut latest = None;
        let mut packet = [0u8; 10];
        for _ in 0..32 {
            match socket.recv(&mut packet) {
                Ok(n) => match Command::decode(&packet[..n]) {
                    Some(cmd @ (Command::Quit | Command::PrepareSessionQuit(_) | Command::CommitSessionQuit(_) | Command::CancelSessionQuit(_))) => return Ok(Some(cmd)),
                    Some(cmd) => latest = Some(cmd),
                    None => (),
                },
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
        Ok(latest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_quit_requires_fresh_ready_token_and_cancel_is_inert() {
        let (parent, child) = UnixDatagram::pair().unwrap();
        parent.set_nonblocking(true).unwrap();
        child.set_nonblocking(true).unwrap();
        let mut life = Lifecycle { socket: Some(child), closing: false, closed: false, prepared_session_quit: None };
        assert!(!life.commit_session_quit(7));
        Command::PrepareSessionQuit(7).send(&parent).unwrap();
        assert_eq!(life.command().unwrap(),Some(Command::PrepareSessionQuit(7)));
        life.answer_session_quit(7,QuitAnswer::Busy);
        assert_eq!(QuitAnswer::receive(&parent,7).unwrap(),Some(QuitAnswer::Busy));
        assert!(!life.commit_session_quit(7));
        life.answer_session_quit(7,QuitAnswer::Ready);
        assert_eq!(QuitAnswer::receive(&parent,7).unwrap(),Some(QuitAnswer::Ready));
        life.cancel_session_quit(7);
        assert!(!life.commit_session_quit(7));
        life.answer_session_quit(8,QuitAnswer::Ready);
        assert_eq!(QuitAnswer::receive(&parent,8).unwrap(),Some(QuitAnswer::Ready));
        assert!(!life.commit_session_quit(7));
        assert!(life.commit_session_quit(8));
        assert!(!life.commit_session_quit(8));
    }

    #[test]
    fn separate_close_open_quit_and_standalone() {
        let (parent, child) = UnixDatagram::pair().unwrap();
        child.set_nonblocking(true).unwrap();
        let mut life = Lifecycle { socket: Some(child), closing: false, closed: false, prepared_session_quit: None };
        assert!(life.request_close());
        assert!(life.take_close());
        assert!(life.is_closed());
        assert!(!life.take_close());
        parent.send(b"QQ").unwrap();
        Command::Open.send(&parent).unwrap();
        assert_eq!(life.command().unwrap(), Some(Command::Open));
        assert!(life.reopen());
        assert!(!life.reopen());
        Command::Open.send(&parent).unwrap();
        Command::Keyboard.send(&parent).unwrap();
        assert_eq!(life.command().unwrap(), Some(Command::Keyboard));
        Command::Downloads.send(&parent).unwrap();
        Command::Trash.send(&parent).unwrap();
        Command::Quit.send(&parent).unwrap();
        assert_eq!(life.command().unwrap(), Some(Command::Quit));
        let mut standalone = Lifecycle { socket: None, closing: false, closed: false, prepared_session_quit: None };
        assert!(!standalone.request_close());
        assert!(!standalone.take_close());
    }
}
