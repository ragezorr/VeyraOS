//! Minimal worker-owned sd-bus transport for typed local networking calls.
//! No subprocess, shell, environment-selected bus, service auto-start,
//! privilege prompt or logging of D-Bus payloads. Every outgoing call and
//! its reply are marked sensitive; libsystemd wipes message bodies on drop.
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    io,
    ptr::{self, NonNull},
    sync::atomic::{Ordering, compiler_fence},
    time::Duration,
};

const SYSTEM_BUS: &str = "unix:path=/run/dbus/system_bus_socket";
const DBUS: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
const CALL_LIMIT: Duration = Duration::from_secs(1);

#[link(name = "systemd")]
unsafe extern "C" {
    fn sd_bus_new(ret: *mut *mut c_void) -> c_int;
    fn sd_bus_set_address(bus: *mut c_void, address: *const c_char) -> c_int;
    fn sd_bus_set_bus_client(bus: *mut c_void, client: c_int) -> c_int;
    fn sd_bus_set_allow_interactive_authorization(bus: *mut c_void, enabled: c_int) -> c_int;
    fn sd_bus_set_exit_on_disconnect(bus: *mut c_void, enabled: c_int) -> c_int;
    fn sd_bus_set_method_call_timeout(bus: *mut c_void, timeout_usec: u64) -> c_int;
    fn sd_bus_start(bus: *mut c_void) -> c_int;
    #[cfg(test)]
    fn sd_bus_set_fd(bus: *mut c_void, input_fd: c_int, output_fd: c_int) -> c_int;
    #[cfg(test)]
    fn sd_bus_message_seal(message: *mut c_void, cookie: u64, timeout_usec: u64) -> c_int;
    #[cfg(test)]
    fn sd_bus_message_rewind(message: *mut c_void, complete: c_int) -> c_int;
    fn sd_bus_close_unref(bus: *mut c_void) -> *mut c_void;
    fn sd_bus_message_new_method_call(
        bus: *mut c_void,
        ret: *mut *mut c_void,
        destination: *const c_char,
        path: *const c_char,
        interface: *const c_char,
        member: *const c_char,
    ) -> c_int;
    fn sd_bus_message_unref(message: *mut c_void) -> *mut c_void;
    fn sd_bus_message_set_auto_start(message: *mut c_void, enabled: c_int) -> c_int;
    fn sd_bus_message_set_allow_interactive_authorization(
        message: *mut c_void,
        enabled: c_int,
    ) -> c_int;
    fn sd_bus_message_sensitive(message: *mut c_void) -> c_int;
    fn sd_bus_call(
        bus: *mut c_void,
        message: *mut c_void,
        timeout_usec: u64,
        error: *mut c_void,
        reply: *mut *mut c_void,
    ) -> c_int;
    fn sd_bus_message_append_basic(
        message: *mut c_void,
        kind: c_char,
        data: *const c_void,
    ) -> c_int;
    fn sd_bus_message_append_array(
        message: *mut c_void,
        kind: c_char,
        data: *const c_void,
        size: usize,
    ) -> c_int;
    fn sd_bus_message_open_container(
        message: *mut c_void,
        kind: c_char,
        signature: *const c_char,
    ) -> c_int;
    fn sd_bus_message_close_container(message: *mut c_void) -> c_int;
    fn sd_bus_message_enter_container(
        message: *mut c_void,
        kind: c_char,
        signature: *const c_char,
    ) -> c_int;
    fn sd_bus_message_exit_container(message: *mut c_void) -> c_int;
    fn sd_bus_message_read_basic(message: *mut c_void, kind: c_char, ret: *mut c_void) -> c_int;
    fn sd_bus_message_read_array(
        message: *mut c_void,
        kind: c_char,
        ret: *mut *const c_void,
        size: *mut usize,
    ) -> c_int;
    fn sd_bus_message_skip(message: *mut c_void, signature: *const c_char) -> c_int;
    fn sd_bus_message_at_end(message: *mut c_void, complete: c_int) -> c_int;
}

fn checked(code: c_int) -> io::Result<c_int> {
    if code < 0 {
        Err(io::Error::from_raw_os_error(-code))
    } else {
        Ok(code)
    }
}
fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid network service message",
    )
}
fn cstring(value: &str) -> io::Result<CString> {
    CString::new(value).map_err(|_| invalid())
}
fn present(code: c_int) -> io::Result<()> {
    if checked(code)? > 0 {
        Ok(())
    } else {
        Err(invalid())
    }
}

/// One bus handle belongs to its creating worker thread. Its address is fixed
/// to the real system Unix socket, independent of shell/env overrides.
pub(crate) struct Bus(NonNull<c_void>);

impl Bus {
    /// Test transport is an isolated local socketpair with no running
    /// service. It permits native message serialization without ever
    /// addressing or mutating the real system bus.
    #[cfg(test)]
    pub fn isolated() -> io::Result<(Self, std::os::unix::net::UnixStream)> {
        use std::os::fd::{AsRawFd, IntoRawFd};
        let (socket, peer) = std::os::unix::net::UnixStream::pair()?;
        let mut raw = ptr::null_mut();
        checked(unsafe { sd_bus_new(&mut raw) })?;
        let bus = Self(NonNull::new(raw).ok_or_else(invalid)?);
        let fd = socket.as_raw_fd();
        checked(unsafe { sd_bus_set_fd(bus.raw(), fd, fd) })?;
        // The bus now owns the descriptor, including if start fails.
        let _ = socket.into_raw_fd();
        checked(unsafe { sd_bus_start(bus.raw()) })?;
        Ok((bus, peer))
    }
    pub fn open() -> io::Result<Self> {
        let mut raw = ptr::null_mut();
        // SAFETY: libsystemd owns the allocation and writes one pointer.
        checked(unsafe { sd_bus_new(&mut raw) })?;
        let bus = Self(NonNull::new(raw).ok_or_else(invalid)?);
        let address = cstring(SYSTEM_BUS)?;
        // SAFETY: valid bus handle, fixed null-terminated address; each API
        // configures this private connection before sd_bus_start.
        unsafe {
            checked(sd_bus_set_address(bus.raw(), address.as_ptr()))?;
            checked(sd_bus_set_bus_client(bus.raw(), 1))?;
            checked(sd_bus_set_allow_interactive_authorization(bus.raw(), 0))?;
            checked(sd_bus_set_exit_on_disconnect(bus.raw(), 0))?;
            checked(sd_bus_set_method_call_timeout(
                bus.raw(),
                CALL_LIMIT.as_micros() as u64,
            ))?;
            checked(sd_bus_start(bus.raw()))?;
        }
        Ok(bus)
    }

    pub fn raw(&self) -> *mut c_void {
        self.0.as_ptr()
    }

    /// Query the actual daemon's GUID, not an assumed environment value.
    pub fn id(&self) -> io::Result<String> {
        let mut reply = self.call(DBUS, DBUS_PATH, DBUS, "GetId", CALL_LIMIT, |_| Ok(()))?;
        let value = reply.read_str(32)?;
        if value.len() != 32 || !value.bytes().all(|b| b.is_ascii_hexdigit()) || !reply.end()? {
            return Err(invalid());
        }
        Ok(value)
    }

    /// Use the unique connection name, not a service alias that could
    /// point at a newly activated/restarted daemon between verification
    /// and a mutation.
    pub fn owner(&self, service: &str) -> io::Result<Option<String>> {
        let mut present = self.call(DBUS, DBUS_PATH, DBUS, "NameHasOwner", CALL_LIMIT, |m| {
            m.append_str(service)
        })?;
        let exists = present.read_bool()?;
        if !present.end()? {
            return Err(invalid());
        }
        if !exists {
            return Ok(None);
        }
        let mut reply = self.call(DBUS, DBUS_PATH, DBUS, "GetNameOwner", CALL_LIMIT, |m| {
            m.append_str(service)
        })?;
        let owner = reply.read_str(64)?;
        if owner.len() < 2
            || !owner.starts_with(':')
            || !owner[1..]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            || !reply.end()?
        {
            return Err(invalid());
        }
        Ok(Some(owner))
    }

    pub fn new_call(
        &self,
        destination: &str,
        path: &str,
        interface: &str,
        member: &str,
    ) -> io::Result<Message> {
        let (destination, path, interface, member) = (
            cstring(destination)?,
            cstring(path)?,
            cstring(interface)?,
            cstring(member)?,
        );
        let mut raw = ptr::null_mut();
        // SAFETY: valid connection and C strings copied by sd-bus.
        checked(unsafe {
            sd_bus_message_new_method_call(
                self.raw(),
                &mut raw,
                destination.as_ptr(),
                path.as_ptr(),
                interface.as_ptr(),
                member.as_ptr(),
            )
        })?;
        let message = unsafe { Message::from_owned(raw)? };
        // SAFETY: private message, explicitly disable both automatic service
        // activation and interactive authorization; mark secret-bearing data
        // before any body bytes can be appended.
        unsafe {
            checked(sd_bus_message_set_auto_start(message.raw(), 0))?;
            checked(sd_bus_message_set_allow_interactive_authorization(
                message.raw(),
                0,
            ))?;
        }
        message.sensitive()?;
        Ok(message)
    }

    pub fn call_message(&self, message: &Message, timeout: Duration) -> io::Result<Message> {
        self.call_with_ceiling(message, timeout, CALL_LIMIT)
    }

    // Only storage's explicitly initiated background request needs a longer
    // deadline. The existing networking and power callers keep their old cap.
    #[allow(dead_code)]
    pub fn call_storage_message(&self, message: &Message) -> io::Result<Message> {
        self.call_with_ceiling(message, Duration::from_secs(30), Duration::from_secs(30))
    }

    fn call_with_ceiling(&self, message: &Message, timeout: Duration, ceiling: Duration) -> io::Result<Message> {
        let bound = timeout.min(ceiling);
        if bound.is_zero() {
            return Err(io::Error::from(io::ErrorKind::TimedOut));
        }
        let mut reply = ptr::null_mut();
        // SAFETY: valid bus/message; NULL error suppresses potentially
        // sensitive D-Bus error detail. Timeout is explicit and finite.
        let code = unsafe {
            sd_bus_call(
                self.raw(),
                message.raw(),
                bound.as_micros().max(1) as u64,
                ptr::null_mut(),
                &mut reply,
            )
        };
        if let Err(error) = checked(code) {
            if !reply.is_null() {
                // SAFETY: reply, if set by sd-bus on an error, owns one ref.
                unsafe {
                    sd_bus_message_unref(reply);
                }
            }
            return Err(error);
        }
        let result = unsafe { Message::from_owned(reply)? };
        result.sensitive()?;
        Ok(result)
    }

    pub fn call(
        &self,
        destination: &str,
        path: &str,
        interface: &str,
        member: &str,
        timeout: Duration,
        build: impl FnOnce(&mut Message) -> io::Result<()>,
    ) -> io::Result<Message> {
        let mut message = self.new_call(destination, path, interface, member)?;
        build(&mut message)?;
        self.call_message(&message, timeout)
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        // SAFETY: consume the unique owned reference; don't flush and block.
        unsafe {
            sd_bus_close_unref(self.raw());
        }
    }
}

/// Owned sd-bus message reference. Strings/arrays returned by C are copied
/// while the message remains alive, within caller-specified limits.
pub(crate) struct Message(NonNull<c_void>);

impl Message {
    #[cfg(test)]
    pub fn seal_for_test(&mut self) -> io::Result<()> {
        checked(unsafe { sd_bus_message_seal(self.raw(), 1, 1000000) })?;
        checked(unsafe { sd_bus_message_rewind(self.raw(), 1) })?;
        Ok(())
    }
    /// SAFETY: caller must transfer exactly one valid sd-bus message ref.
    pub unsafe fn from_owned(raw: *mut c_void) -> io::Result<Self> {
        Ok(Self(NonNull::new(raw).ok_or_else(invalid)?))
    }
    pub fn raw(&self) -> *mut c_void {
        self.0.as_ptr()
    }

    pub fn sensitive(&self) -> io::Result<()> {
        // SAFETY: live message; libsystemd wipes body and reply when freed.
        checked(unsafe { sd_bus_message_sensitive(self.raw()) })?;
        Ok(())
    }

    fn append_cstr(&mut self, kind: u8, value: &CStr) -> io::Result<()> {
        // SAFETY: live null-terminated string and message; copied by sd-bus.
        checked(unsafe {
            sd_bus_message_append_basic(self.raw(), kind as c_char, value.as_ptr().cast())
        })?;
        Ok(())
    }
    pub fn append_str(&mut self, value: &str) -> io::Result<()> {
        self.append_cstr(b's', &cstring(value)?)
    }
    pub fn append_path(&mut self, value: &str) -> io::Result<()> {
        self.append_cstr(b'o', &cstring(value)?)
    }
    /// The caller owns a wiped Secret; this stack-only bridge is cleared
    /// even on an append failure. No String/CString copy of the credential.
    pub fn append_secret(&mut self, value: &[u8]) -> io::Result<()> {
        if value.is_empty()
            || value.len() > 128
            || value.contains(&0)
            || std::str::from_utf8(value).is_err()
        {
            return Err(invalid());
        }
        self.sensitive()?;
        let mut scratch = [0u8; 129];
        scratch[..value.len()].copy_from_slice(value);
        let result = CStr::from_bytes_with_nul(&scratch[..value.len() + 1])
            .map_err(|_| invalid())
            .and_then(|s| self.append_cstr(b's', s));
        for byte in &mut scratch {
            // SAFETY: owned stack byte; volatile stores prevent dead-store elimination.
            unsafe {
                ptr::write_volatile(byte, 0);
            }
        }
        compiler_fence(Ordering::SeqCst);
        result
    }
    fn append_num<T>(&mut self, kind: u8, value: T) -> io::Result<()> {
        // SAFETY: private callers supply the corresponding D-Bus basic C
        // representation; sd-bus copies it before returning.
        checked(unsafe {
            sd_bus_message_append_basic(self.raw(), kind as c_char, (&value as *const T).cast())
        })?;
        Ok(())
    }
    pub fn append_bool(&mut self, value: bool) -> io::Result<()> {
        self.append_num(b'b', c_int::from(value))
    }
    pub fn append_u32(&mut self, value: u32) -> io::Result<()> {
        self.append_num(b'u', value)
    }
    #[cfg(test)]
    #[allow(dead_code)]
    pub fn append_u64(&mut self, value: u64) -> io::Result<()> {
        self.append_num(b't', value)
    }
    pub fn append_bytes(&mut self, value: &[u8]) -> io::Result<()> {
        // SAFETY: data lives through the copy; array of bytes is trivial type.
        checked(unsafe {
            sd_bus_message_append_array(
                self.raw(),
                b'y' as c_char,
                value.as_ptr().cast(),
                value.len(),
            )
        })?;
        Ok(())
    }
    pub fn open(&mut self, kind: u8, signature: &str) -> io::Result<()> {
        let sig = cstring(signature)?;
        // SAFETY: valid typed container signature; parser rejects invalid combinations.
        checked(unsafe {
            sd_bus_message_open_container(self.raw(), kind as c_char, sig.as_ptr())
        })?;
        Ok(())
    }
    pub fn close(&mut self) -> io::Result<()> {
        checked(unsafe { sd_bus_message_close_container(self.raw()) })?;
        Ok(())
    }
    pub fn enter(&mut self, kind: u8, signature: &str) -> io::Result<bool> {
        let sig = cstring(signature)?;
        Ok(checked(unsafe {
            sd_bus_message_enter_container(self.raw(), kind as c_char, sig.as_ptr())
        })? > 0)
    }
    pub fn exit(&mut self) -> io::Result<()> {
        checked(unsafe { sd_bus_message_exit_container(self.raw()) })?;
        Ok(())
    }
    fn read_string(&mut self, kind: u8, limit: usize) -> io::Result<String> {
        let mut raw: *const c_char = ptr::null();
        // SAFETY: string read returns a borrowed C string owned by message.
        present(unsafe {
            sd_bus_message_read_basic(
                self.raw(),
                kind as c_char,
                (&mut raw as *mut *const c_char).cast(),
            )
        })?;
        if raw.is_null() {
            return Err(invalid());
        }
        let value = unsafe { CStr::from_ptr(raw) }
            .to_str()
            .map_err(|_| invalid())?;
        if value.len() > limit {
            return Err(invalid());
        }
        Ok(value.to_owned())
    }
    pub fn read_str(&mut self, limit: usize) -> io::Result<String> {
        self.read_string(b's', limit)
    }
    pub fn read_path(&mut self, limit: usize) -> io::Result<String> {
        self.read_string(b'o', limit)
    }
    fn read_num<T: Default>(&mut self, kind: u8) -> io::Result<T> {
        let mut value = T::default();
        // SAFETY: private callers use exact type for corresponding D-Bus code.
        present(unsafe {
            sd_bus_message_read_basic(self.raw(), kind as c_char, (&mut value as *mut T).cast())
        })?;
        Ok(value)
    }
    pub fn read_bool(&mut self) -> io::Result<bool> {
        match self.read_num::<c_int>(b'b')? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(invalid()),
        }
    }
    pub fn read_u32(&mut self) -> io::Result<u32> {
        self.read_num(b'u')
    }
    #[allow(dead_code)]
    pub fn read_u64(&mut self) -> io::Result<u64> {
        self.read_num(b't')
    }
    pub fn read_i32(&mut self) -> io::Result<i32> {
        self.read_num(b'i')
    }
    pub fn read_i64(&mut self) -> io::Result<i64> {
        self.read_num(b'x')
    }
    pub fn read_byte(&mut self) -> io::Result<u8> {
        self.read_num(b'y')
    }
    pub fn read_bytes(&mut self, limit: usize) -> io::Result<Vec<u8>> {
        let mut raw: *const c_void = ptr::null();
        let mut len = 0usize;
        // SAFETY: sd-bus owns returned bytes until message is freed.
        present(unsafe {
            sd_bus_message_read_array(self.raw(), b'y' as c_char, &mut raw, &mut len)
        })?;
        if len > limit {
            return Err(invalid());
        }
        if len == 0 {
            return Ok(Vec::new());
        }
        if raw.is_null() {
            return Err(invalid());
        }
        Ok(unsafe { std::slice::from_raw_parts(raw.cast::<u8>(), len) }.to_vec())
    }
    pub fn skip(&mut self, signature: &str) -> io::Result<()> {
        let signature = cstring(signature)?;
        present(unsafe { sd_bus_message_skip(self.raw(), signature.as_ptr()) })
    }
    pub fn end(&mut self) -> io::Result<bool> {
        Ok(checked(unsafe { sd_bus_message_at_end(self.raw(), 0) })? > 0)
    }
}
impl Drop for Message {
    fn drop(&mut self) {
        // SAFETY: exactly one transferred reference, released once; all
        // sensitive data overwritten by libsystemd.
        unsafe {
            sd_bus_message_unref(self.raw());
        }
    }
}
