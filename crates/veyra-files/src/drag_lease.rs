//! Authenticated session-only DnD snapshot. No path/URI from an unauthenticated
//! offer becomes a file operation. Reopening/identity checks stay in workers.
use super::*;
use sha2::{Digest, Sha256};
use std::os::unix::ffi::OsStringExt;

pub(crate) const LEASE_MIME: &str = "application/vnd.veyra.files-lease-v1";
const VERSION: &[u8; 4] = b"VFD1";
const CAP: usize = 32 * 1024;
const AGE_MS: u64 = 60_000;

#[derive(Debug)]
pub(crate) struct Lease {
    pub nonce: [u8; 16],
    pub from: Directory,
    pub sources: Vec<Source>,
    pub copy: bool,
}

fn monotonic_ms() -> Option<u64> {
    let mut t = std::mem::MaybeUninit::<libc::timespec>::uninit();
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, t.as_mut_ptr()) } != 0 {
        return None;
    }
    let t = unsafe { t.assume_init() };
    u64::try_from(t.tv_sec)
        .ok()?
        .checked_mul(1000)?
        .checked_add(u64::try_from(t.tv_nsec).ok()? / 1_000_000)
}

fn random_nonce() -> Option<[u8; 16]> {
    let mut result = [0u8; 16];
    let mut pos = 0;
    while pos < result.len() {
        let n =
            unsafe { libc::getrandom(result[pos..].as_mut_ptr().cast(), result.len() - pos, 0) };
        if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        if n <= 0 {
            return None;
        }
        pos += n as usize;
    }
    Some(result)
}

// RFC2104 HMAC-SHA256: domain-specific fixed per-session 32-byte key.
fn mac(key: &[u8; 32], bytes: &[u8]) -> [u8; 32] {
    let mut inner = [0x36u8; 64];
    let mut outer = [0x5cu8; 64];
    for i in 0..32 {
        inner[i] ^= key[i];
        outer[i] ^= key[i];
    }
    let inside = Sha256::new()
        .chain_update(inner)
        .chain_update(bytes)
        .finalize();
    Sha256::new()
        .chain_update(outer)
        .chain_update(inside)
        .finalize()
        .into()
}
fn identical(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |v, (a, b)| v | (a ^ b)) == 0
}

fn put_name(buf: &mut Vec<u8>, name: &OsStr) -> Option<()> {
    let bytes = name.as_bytes();
    buf.extend_from_slice(&u16::try_from(bytes.len()).ok()?.to_le_bytes());
    buf.extend_from_slice(bytes);
    Some(())
}
fn put_id(buf: &mut Vec<u8>, id: Identity) {
    buf.extend_from_slice(&id.dev.to_le_bytes());
    buf.extend_from_slice(&id.ino.to_le_bytes());
}

pub(crate) fn seal_drag(
    from: &Directory,
    sources: &[Source],
    copy: bool,
    key: &[u8; 32],
) -> Option<Vec<u8>> {
    if !(1..=MAX_COPY_FILES).contains(&sources.len()) || from.parts.len() > 24 {
        return None;
    }
    validate_path(&from.root, &from.parts).ok()?;
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(4096);
    out.extend_from_slice(VERSION);
    out.extend_from_slice(&random_nonce()?);
    out.extend_from_slice(&monotonic_ms()?.to_le_bytes());
    out.push(u8::from(copy));
    put_name(&mut out, from.root.as_os_str())?;
    out.push(from.parts.len() as u8);
    for part in &from.parts {
        put_name(&mut out, part)?;
    }
    put_id(&mut out, from.identity);
    out.push(sources.len() as u8);
    for s in sources {
        if s.parent != from.identity || !s.can_drag() || !seen.insert(s.key()) {
            return None;
        }
        component(s.key()).ok()?;
        put_name(&mut out, s.key())?;
        let f = s.stamp;
        put_id(&mut out, f.identity);
        for value in [f.mode_type, f.mode] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&f.len.to_le_bytes());
        for value in [f.mtime, f.mtime_ns, f.ctime, f.ctime_ns] {
            out.extend_from_slice(&value.to_le_bytes());
        }
    }
    if out.len() + 32 > CAP {
        return None;
    }
    let tag = mac(key, &out);
    out.extend_from_slice(&tag);
    Some(out)
}
struct Parse<'a>(&'a [u8]);
impl Parse<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let a = self.0.get(..N)?.try_into().ok()?;
        self.0 = &self.0[N..];
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take::<1>()?[0])
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take()?))
    }
    fn i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.take()?))
    }
    fn id(&mut self) -> Option<Identity> {
        Some(Identity {
            dev: self.u64()?,
            ino: self.u64()?,
        })
    }
    fn name(&mut self, cap: usize) -> Option<OsString> {
        let n = u16::from_le_bytes(self.take()?) as usize;
        if n > cap {
            return None;
        }
        let bytes = self.0.get(..n)?.to_vec();
        self.0 = &self.0[n..];
        Some(OsString::from_vec(bytes))
    }
}

pub(crate) fn open_drag(bytes: &[u8], key: &[u8; 32]) -> Option<Lease> {
    if bytes.len() < 32 || bytes.len() > CAP {
        return None;
    }
    let (body, tag) = bytes.split_at(bytes.len() - 32);
    if !identical(tag, &mac(key, body)) {
        return None;
    }
    let mut p = Parse(body);
    if p.take::<4>()? != *VERSION {
        return None;
    }
    let nonce = p.take::<16>()?;
    let issued = p.u64()?;
    if monotonic_ms()?.checked_sub(issued)? > AGE_MS {
        return None;
    }
    let copy = match p.u8()? {
        0 => false,
        1 => true,
        _ => return None,
    };
    let root = PathBuf::from(p.name(4096)?);
    let count = p.u8()?;
    if count > 24 {
        return None;
    }
    let parts = (0..count)
        .map(|_| p.name(255))
        .collect::<Option<Vec<_>>>()?;
    validate_path(&root, &parts).ok()?;
    let identity = p.id()?;
    let from = Directory {
        root,
        parts,
        identity,
    };
    let count = p.u8()? as usize;
    if !(1..=MAX_COPY_FILES).contains(&count) {
        return None;
    }
    let mut sources = Vec::with_capacity(count);
    let mut seen = HashSet::new();
    for _ in 0..count {
        let name = p.name(255)?;
        component(&name).ok()?;
        if !seen.insert(name.clone()) {
            return None;
        }
        let stamp = FileStamp {
            identity: p.id()?,
            mode_type: p.u32()?,
            mode: p.u32()?,
            len: p.u64()?,
            mtime: p.i64()?,
            mtime_ns: p.i64()?,
            ctime: p.i64()?,
            ctime_ns: p.i64()?,
        };
        let source = Source {
            parent: identity,
            name,
            stamp,
        };
        if !source.can_drag() {
            return None;
        }
        sources.push(source);
    }
    if !p.0.is_empty() {
        return None;
    }
    Some(Lease {
        nonce,
        from,
        sources,
        copy,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn authentic_snapshot_rejects_tampered_bytes_and_wrong_key() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap();
        fs::create_dir(root.join("parent")).unwrap();
        let name = OsString::from_vec(b"raw \xff.txt".to_vec());
        fs::write(root.join("parent").join(&name), b"test").unwrap();
        let from = Directory::inspect(root.clone(), vec!["parent".into()]).unwrap();
        let source = Source::in_directory(
            &from,
            name.clone(),
            &fs::metadata(root.join("parent").join(&name)).unwrap(),
        )
        .unwrap();
        let key = [7; 32];
        let mut packet = seal_drag(&from, &[source.clone()], false, &key).unwrap();
        let lease = open_drag(&packet, &key).unwrap();
        assert_eq!(lease.from, from);
        assert_eq!(lease.sources, [source]);
        assert!(!lease.copy);
        assert!(open_drag(&packet, &[8; 32]).is_none());
        assert!(open_drag(&packet[..packet.len() - 1], &key).is_none());
        packet[10] ^= 1;
        assert!(open_drag(&packet, &key).is_none());
    }
}
