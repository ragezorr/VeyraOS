//! Real partition/filesystem rehearsal. All writes stay in a newly created
//! private temporary directory. There is deliberately no live-disk executor.
use crate::{Choices, Partition, Plan};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Preflight,
    Partition,
    Filesystems,
    Fixture,
    Copy,
    Configure,
    Verify,
}
impl Phase {
    pub const LIVE:[Self;6]=[Self::Preflight,Self::Partition,Self::Filesystems,Self::Copy,Self::Configure,Self::Verify];
    pub const ALL: [Self; 4] = [
        Self::Partition,
        Self::Filesystems,
        Self::Fixture,
        Self::Verify,
    ];
}
#[derive(Debug)]
pub struct Receipt {
    pub gpt: bool,
    pub efi: bool,
    pub ext4: bool,
    pub fixture: bool,
    pub logical_bytes: u64,
    pub allocated_bytes: u64,
}

fn file_new(dir: &Path, name: &str, bytes: u64) -> io::Result<(PathBuf, File)> {
    let path = dir.join(name);
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    f.set_len(bytes)?;
    Ok((path, f))
}
fn command(dir: &Path, name: &str, args: &[&str], input: Option<&[u8]>) -> io::Result<String> {
    // Fixed executables, fixed arguments from typed choices, never a shell.
    let mut c = Command::new(Path::new("/usr/bin").join(name));
    c.args(args)
        .current_dir(dir)
        .env_clear()
        .env("PATH", "/usr/bin")
        .env("LANG", "C")
        .env("HOME", dir)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn()?;
    if let Some(data) = input {
        if let Err(e) = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("no stdin"))?
            .write_all(data)
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        return Err(io::Error::other(format!(
            "{name} failed: {}",
            msg.chars().take(360).collect::<String>()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}
fn verify_file(p: &Path, f: &File) -> io::Result<()> {
    let a = f.metadata()?;
    let b = fs::symlink_metadata(p)?;
    if !a.is_file() || !b.is_file() || a.dev() != b.dev() || a.ino() != b.ino() || a.nlink() != 1 {
        return Err(io::Error::other("private image identity changed"));
    }
    Ok(())
}
fn copy_sparse(input: &File, out: &File, p: Partition, limit: u64) -> io::Result<()> {
    let len = input.metadata()?.len();
    if len != p.bytes() || p.offset().checked_add(len).is_none_or(|end| end > limit) {
        return Err(io::Error::other("partition extent mismatch"));
    }
    let mut src = input.try_clone()?;
    let mut dst = out.try_clone()?;
    let mut pos = 0u64;
    while pos < len {
        // SAFETY: fd is an owned regular file in the private rehearsal.
        let data = unsafe { libc::lseek(src.as_raw_fd(), pos as i64, libc::SEEK_DATA) };
        if data < 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() == Some(libc::ENXIO) {
                break;
            }
            return Err(e);
        }
        let hole = unsafe { libc::lseek(src.as_raw_fd(), data, libc::SEEK_HOLE) };
        if hole < 0 {
            return Err(io::Error::last_os_error());
        }
        let data = data as u64;
        let hole = (hole as u64).min(len);
        if data >= hole || hole > len {
            return Err(io::Error::other("invalid sparse extent"));
        }
        src.seek(SeekFrom::Start(data))?;
        dst.seek(SeekFrom::Start(p.offset() + data))?;
        let n = io::copy(&mut (&mut src).take(hole - data), &mut dst)?;
        if n != hole - data {
            return Err(io::Error::other("short partition copy"));
        }
        // Immediately compare every allocated source extent with the resulting
        // disk bytes, including the filesystem metadata and fixture data.
        let mut left = vec![0u8; 64 * 1024];
        let mut right = vec![0u8; 64 * 1024];
        let mut at = data;
        while at < hole {
            let n = (hole - at).min(left.len() as u64) as usize;
            src.read_exact_at(&mut left[..n], at)?;
            dst.read_exact_at(&mut right[..n], p.offset() + at)?;
            if left[..n] != right[..n] {
                return Err(io::Error::other("partition copy readback mismatch"));
            }
            at += n as u64;
        }
        pos = hole;
    }
    out.sync_data()
}
fn path_str(p: &Path) -> io::Result<&str> {
    p.to_str()
        .ok_or_else(|| io::Error::other("non UTF-8 temporary path"))
}
fn fs_type(dir: &Path, disk: &str, p: Partition) -> io::Result<String> {
    command(
        dir,
        "blkid",
        &[
            "-p",
            "-O",
            &p.offset().to_string(),
            "-S",
            &p.bytes().to_string(),
            "-s",
            "TYPE",
            "-o",
            "value",
            disk,
        ],
        None,
    )
    .map(|v| v.trim().into())
}
fn verify_table(dir: &Path, path: &str, p: &Plan) -> io::Result<()> {
    command(dir, "sfdisk", &["--verify", path], None)?;
    let dump = command(dir, "sfdisk", &["--dump", path], None)?;
    let rows: Vec<_> = dump
        .lines()
        .filter(|l| l.contains("start="))
        .map(|l| l.chars().filter(|c| !c.is_whitespace()).collect::<String>())
        .collect();
    if !dump.lines().any(|l| l.trim() == "label: gpt")
        || rows.len() != 2
        || !rows[0].contains(&format!(
            "start={},size={},type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B",
            p.esp.start, p.esp.sectors
        ))
        || !rows[1].contains(&format!(
            "start={},size={},type=0FC63DAF-8483-4772-8E79-3D69D8477DE4",
            p.root.start, p.root.sectors
        ))
    {
        return Err(io::Error::other("independent GPT readback mismatch"));
    }
    Ok(())
}

/// Rehearse actual GPT and FAT32/ext4 writes; the only target is a new file
/// owned by the process. The temporary disk is removed on normal return/error.
/// No system is installed: only a labelled nonbootable fixture is copied.
pub fn rehearse(c: &Choices, mut progress: impl FnMut(Phase)) -> io::Result<Receipt> {
    let p = Plan::from_choices(c).map_err(io::Error::other)?;
    let temp = tempfile::Builder::new()
        .prefix("veyra-installer-image-")
        .tempdir()?;
    let dir = temp.path();
    let (disk, disk_fd) = file_new(dir, "disk.img", p.bytes)?;
    let ds = path_str(&disk)?;
    progress(Phase::Partition);
    verify_file(&disk, &disk_fd)?;
    command(
        dir,
        "sfdisk",
        &[
            "--no-reread",
            "--no-tell-kernel",
            "--wipe",
            "never",
            "--wipe-partitions",
            "never",
            ds,
        ],
        Some(p.gpt_script().as_bytes()),
    )?;
    verify_file(&disk, &disk_fd)?;
    verify_table(dir, ds, &p)?;
    progress(Phase::Filesystems);
    let (esp, esp_fd) = file_new(dir, "efi.part", p.esp.bytes())?;
    let (root, root_fd) = file_new(dir, "root.part", p.root.bytes())?;
    let es = path_str(&esp)?;
    let rs = path_str(&root)?;
    command(
        dir,
        "mkfs.fat",
        &["--invariant", "-F", "32", "-n", "VEYRA-EFI", es],
        None,
    )?;
    // A small inode table/journal is deliberate for this disposable rehearsal.
    // A shipping OS uses the normal Arch filesystem defaults and real payload.
    let fixture = dir.join("fixture");
    fs::create_dir_all(fixture.join("etc"))?;
    let manifest = format!(
        "VEYRA_INSTALLER_REHEARSAL\nNOT_BOOTABLE=1\nlocale={}\nkeyboard={}\nkeyboards={}\nzone={}\nusername={}\nhostname={}\npassword_requested={}\n",
        p.locale,
        p.keyboard,
        p.keyboards,
        p.zone,
        p.username,
        p.hostname,
        u8::from(p.password_requested)
    );
    fs::write(fixture.join("etc/veyra-install-fixture"), &manifest)?;
    command(
        dir,
        "mke2fs",
        &[
            "-q",
            "-F",
            "-t",
            "ext4",
            "-L",
            "VEYRA-ROOT",
            "-i",
            "1048576",
            "-J",
            "size=32",
            "-d",
            path_str(&fixture)?,
            rs,
        ],
        None,
    )?;
    verify_file(&esp, &esp_fd)?;
    verify_file(&root, &root_fd)?;
    let got = command(
        dir,
        "debugfs",
        &["-R", "cat /etc/veyra-install-fixture", rs],
        None,
    )?;
    if got != manifest {
        return Err(io::Error::other("fixture content mismatch"));
    }
    progress(Phase::Fixture);
    verify_file(&disk, &disk_fd)?;
    copy_sparse(&esp_fd, &disk_fd, p.esp, p.bytes)?;
    copy_sparse(&root_fd, &disk_fd, p.root, p.bytes)?;
    progress(Phase::Verify);
    verify_table(dir, ds, &p)?;
    let efi = fs_type(dir, ds, p.esp)? == "vfat";
    let ext4 = fs_type(dir, ds, p.root)? == "ext4";
    if !efi || !ext4 {
        return Err(io::Error::other("partition filesystem readback mismatch"));
    }
    // Record actual allocated blocks; the disk remains sparse.
    if disk_fd.metadata()?.len() != p.bytes {
        return Err(io::Error::other("final image size changed"));
    }
    let allocated = disk_fd.metadata()?.blocks() * 512;
    Ok(Receipt {
        gpt: true,
        efi,
        ext4,
        fixture: true,
        logical_bytes: p.bytes,
        allocated_bytes: allocated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sparse_copy_refuses_extent_mismatch() {
        let t = tempfile::tempdir().unwrap();
        let (_, a) = file_new(t.path(), "a", 512).unwrap();
        let (_, b) = file_new(t.path(), "b", 2048).unwrap();
        assert!(
            copy_sparse(
                &a,
                &b,
                Partition {
                    start: 1,
                    sectors: 2
                },
                2048
            )
            .is_err()
        );
        assert!(
            copy_sparse(
                &a,
                &b,
                Partition {
                    start: 4,
                    sectors: 1
                },
                2048
            )
            .is_err()
        );
    }
}
