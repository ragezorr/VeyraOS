//! Developer checkout only: optional exact Arch artifacts, not a helper search.
//! Bytes accepted at a fixed path next to Cargo profile dirs are copied and
//! hashed once into sealed memfds. Neither mutable files nor a directory of
//! executable code are ever passed to the renderer. Production uses /usr/bin.
use sha2::{Digest, Sha256};
use std::{
    ffi::CStr,
    fs::{File, OpenOptions, Permissions},
    io::{Read, Seek, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            fs::{OpenOptionsExt, PermissionsExt},
            process::CommandExt,
        },
    },
    process::Command,
    sync::OnceLock,
};

struct Part {
    name: &'static CStr,
    size: u64,
    digest: &'static str,
}
const PARTS: [Part; 3] = [
    Part {
        name: c"pdftoppm",
        size: 39_376,
        digest: "916a3d18d9ae41398c471e8752653decbccfb513618d8b7c8fabce74d3bb0fd8",
    },
    Part {
        name: c"libpoppler.so.167",
        size: 4_288_832,
        digest: "5e51915d1acb34f214316038684fff4ea188f1b81eebab07b6ad67bfc7dc4e6f",
    },
    Part {
        name: c"libgpgmepp.so.7",
        size: 432_176,
        digest: "60c766c49e56887ed91c3c7bdd03ad8230cce40dc27465e14184873f167ae17f",
    },
];

fn at(dir: &File, name: &CStr, flags: i32) -> Option<File> {
    // SAFETY: fd is owned, names are single fixed C strings, no create mode.
    let raw = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        return None;
    }
    // SAFETY: ownership transferred exactly once from successful openat.
    Some(unsafe { File::from_raw_fd(raw) })
}

fn verified(dir: &File, part: &Part) -> Option<File> {
    let pin = at(dir, part.name, libc::O_PATH)?;
    let m = pin.metadata().ok()?;
    if !m.is_file() || m.len() != part.size {
        return None;
    }
    // The regular inode stays pinned even if an intermediate filename changes.
    let input = File::open(format!("/proc/self/fd/{}", pin.as_raw_fd())).ok()?;
    // SAFETY: documented Linux flags, constant NUL-terminated label.
    let raw = unsafe {
        libc::memfd_create(
            c"veyra-checked-pdf".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING | libc::MFD_EXEC,
        )
    };
    if raw < 0 {
        return None;
    }
    // SAFETY: unique owned descriptor, checked above.
    let mut sealed = unsafe { File::from_raw_fd(raw) };
    let mut hash = Sha256::new();
    let mut count = 0u64;
    let mut reader = input.take(part.size + 1);
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = reader.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        count += n as u64;
        if count > part.size {
            return None;
        }
        hash.update(&buf[..n]);
        sealed.write_all(&buf[..n]).ok()?;
    }
    if count != part.size || format!("{:x}", hash.finalize()) != part.digest {
        return None;
    }
    sealed.set_permissions(Permissions::from_mode(0o500)).ok()?;
    let seals = libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL;
    // SAFETY: owned sealable, private anonymous file with no writable mapping.
    if unsafe { libc::fcntl(sealed.as_raw_fd(), libc::F_ADD_SEALS, seals) } < 0 {
        return None;
    }
    sealed.rewind().ok()?;
    // Pin originals well above the three reserved child-only targets. This
    // avoids fd aliasing in dup2 even if Files already has many open windows.
    // SAFETY: POSIX fcntl dup returning a new numbered, CLOEXEC descriptor.
    let d = unsafe { libc::fcntl(sealed.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 64) };
    if d < 0 {
        return None;
    }
    // SAFETY: unique newly duplicated descriptor.
    Some(unsafe { File::from_raw_fd(d) })
}
fn pack() -> Option<&'static [File; 3]> {
    static CACHE: OnceLock<Option<[File; 3]>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
                return None;
            }
            let path = std::env::current_exe().ok()?;
            let profile = path.parent()?;
            if !matches!(profile.file_name()?.to_str()?, "debug" | "release") {
                return None;
            }
            let target = profile.parent()?;
            if target.file_name()?.to_str()? != "target" {
                return None;
            }
            let root = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_PATH)
                .open(target)
                .ok()?;
            let tools = at(&root, c"veyra-tools", libc::O_DIRECTORY | libc::O_PATH)?;
            let dir = at(
                &tools,
                c"arch-poppler-26.12.0-1-x86_64",
                libc::O_DIRECTORY | libc::O_PATH,
            )?;
            Some([
                verified(&dir, &PARTS[0])?,
                verified(&dir, &PARTS[1])?,
                verified(&dir, &PARTS[2])?,
            ])
        })
        .as_ref()
}

pub(super) fn mount(cmd: &mut Command) -> Option<[File; 3]> {
    let handles = pack()?;
    // ro-bind-data reads sequentially. Reopen each immutable inode, rather
    // than sharing a seek cursor between jobs or simultaneous workers.
    let fresh = |f: &File| -> Option<File> {
        let opened = File::open(format!("/proc/self/fd/{}", f.as_raw_fd())).ok()?;
        // SAFETY: duplicate live descriptor to a disjoint CLOEXEC range.
        let raw = unsafe { libc::fcntl(opened.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 64) };
        if raw < 0 {
            return None;
        }
        // SAFETY: fcntl returned a new, uniquely owned descriptor.
        Some(unsafe { File::from_raw_fd(raw) })
    };
    let guard = [
        fresh(&handles[0])?,
        fresh(&handles[1])?,
        fresh(&handles[2])?,
    ];
    let fds = guard.each_ref().map(|f| f.as_raw_fd());
    cmd.args([
        "--dir",
        "/pdf-libs",
        "--setenv",
        "LD_LIBRARY_PATH",
        "/pdf-libs",
        "--perms",
        "0500",
        "--ro-bind-data",
        "50",
        "/renderer",
        "--perms",
        "0500",
        "--ro-bind-data",
        "51",
        "/pdf-libs/libpoppler.so.167",
        "--perms",
        "0500",
        "--ro-bind-data",
        "52",
        "/pdf-libs/libgpgmepp.so.7",
    ]);
    // SAFETY: dup2 is async-signal-safe. Originals are retained for the
    // process lifetime, >=64 and CLOEXEC; only the bwrap child receives the
    // 3 lower descriptor numbers. Bubblewrap consumes them for ro mounts.
    unsafe {
        cmd.pre_exec(move || {
            for (i, fd) in fds.iter().enumerate() {
                if libc::dup2(*fd, 50 + i as i32) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    Some(guard)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn digest_mismatch_and_links_refused_approved_copy_survives_mutation_sealed() {
        let temp = tempfile::tempdir().unwrap();
        let d = File::open(temp.path()).unwrap();
        let path = temp.path().join("part");
        let part = Part {
            name: c"part",
            size: 3,
            digest: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        };
        std::fs::write(&path, b"bad").unwrap();
        assert!(verified(&d, &part).is_none());
        std::fs::write(&path, b"abc").unwrap();
        let mut sealed = verified(&d, &part).unwrap();
        std::fs::write(&path, b"bad").unwrap();
        assert!(sealed.write_all(b"x").is_err());
        let mut buf = Vec::new();
        sealed.read_to_end(&mut buf).unwrap();
        assert_eq!(buf, b"abc");
        std::fs::rename(&path, temp.path().join("other")).unwrap();
        std::os::unix::fs::symlink("other", path).unwrap();
        assert!(verified(&d, &part).is_none());
    }
}
