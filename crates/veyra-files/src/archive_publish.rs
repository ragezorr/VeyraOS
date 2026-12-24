//! Publish already bounded/validated bytes. Reuse the private folder-copy journal,
//! exact-inode cleanup, mount confinement and non-replacing atomic publication.
use super::*;

pub(super) fn extract(
    from: &Directory,
    source: &Source,
) -> Result<(Outcome, ChangedEntry), Outcome> {
    extract_with_sync(from, source, |target| {
        File::open(proc_path(target))?.sync_all()
    })
}

fn extract_with_sync(
    from: &Directory,
    source: &Source,
    sync_parent: impl FnOnce(&File) -> io::Result<()>,
) -> Result<(Outcome, ChangedEntry), Outcome> {
    let path = Path::new(source.key());
    if !path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("zip"))
    {
        return Err(Outcome::Refused);
    }
    let stem = path
        .file_stem()
        .and_then(OsStr::to_str)
        .ok_or(Outcome::Refused)?;
    let out_name = entered_name(stem)?;
    if stem.starts_with(".veyra-") {
        return Err(Outcome::Refused);
    }
    let parent = checked_directory(from, None)?;
    match open_child(&parent, &out_name, libc::O_PATH) {
        Ok(_) => return Err(Outcome::AlreadyExists),
        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => {}
        Err(e) => return Err(status(&e)),
    }
    // Nothing has been created when malformed content, a CRC or a cap fails.
    let bytes = read_thumbnail_bytes(from, source, crate::zip_archive::INPUT_CAP)?;
    let entries = crate::zip_archive::Archive::parse(bytes)
        .and_then(|a| a.unpack())
        .map_err(|_| Outcome::Refused)?;
    let mut stage = Stage::new(&parent)?;
    let mut dirs = BTreeMap::new();
    dirs.insert(
        Vec::<OsString>::new(),
        stage.folder.try_clone().map_err(|e| status(&e))?,
    );
    let mut sealed = Sealed::new();
    for (path, content) in entries {
        let path: Vec<OsString> = path.into_iter().map(OsString::from).collect();
        let (leaf, prefix) = path.split_last().ok_or(Outcome::Refused)?;
        let key = component(leaf)?;
        let dir = dirs.get(prefix).ok_or(Outcome::Refused)?;
        let node = if let Some(contents) = content {
            let mut obj = confined(
                dir,
                &key,
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
                0o600,
            )?;
            stage.created.insert(path.clone(), provenance(&obj)?);
            obj.write_all(&contents).map_err(|e| status(&e))?;
            sync(&obj)?;
            obj
        } else {
            mkdir_private(dir, &key)?;
            let obj = confined(dir, &key, libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
            stage.created.insert(path.clone(), provenance(&obj)?);
            dirs.insert(path.clone(), obj.try_clone().map_err(|e| status(&e))?);
            obj
        };
        let mut mark = Vec::new();
        put_sealed_stamp(&mut mark, &node)?;
        sealed.insert(path.clone(), mark);
        record(&mut stage.journal, &path, &node)?;
    }
    for dir in dirs.values() {
        sync(dir)?
    }
    stage
        .journal
        .write_all(b"VEYRA-SEAL-V1")
        .map_err(|e| status(&e))?;
    sync(&stage.journal)?;
    let target = checked_directory(from, None)?;
    stage.verify(&target)?;
    let mut remaining = MAX_ITEMS + 1;
    cleanup_created(
        &stage.folder,
        &stage.created,
        &mut Vec::new(),
        &mut remaining,
        false,
        Some(&sealed),
    )?;
    if MAX_ITEMS + 1 - remaining != stage.created.len() {
        return Err(Outcome::Refused);
    }
    verify_thumbnail_source(from, source)?;
    rename_no_replace_between(&stage.tx, &c"tree".to_owned(), &target, &out_name)?;
    stage.active = false;
    // rename succeeded. Fsync failure must never trigger retry/rollback or hide the folder.
    let outcome = if sync_parent(&target).is_ok() {
        Outcome::Created
    } else {
        Outcome::NeedsVerification
    };
    Ok((
        outcome,
        ChangedEntry {
            name: stem.to_owned(),
            source: stage
                .folder
                .metadata()
                .ok()
                .and_then(|m| Source::in_directory(from, stem.into(), &m).ok()),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zip_archive::tests::sample;
    use std::os::unix::fs::symlink;

    #[test]
    fn zip_rechecks_source_and_never_follows_a_destination_link() {
        let temp = tempfile::tempdir().unwrap();
        let root = Directory::inspect(temp.path().to_owned(), Vec::new()).unwrap();
        let path = temp.path().join("Example.zip");
        let (z, _) = sample(0);
        fs::write(&path, &z).unwrap();
        let observed = Source::in_directory(
            &root,
            "Example.zip".into(),
            &fs::symlink_metadata(&path).unwrap(),
        )
        .unwrap();
        fs::rename(&path, temp.path().join("previous")).unwrap();
        fs::write(&path, &z).unwrap();
        assert!(matches!(
            extract(&root, &observed),
            Err(Outcome::SourceChanged)
        ));
        assert!(!temp.path().join("Example").exists());
        let fresh = Source::in_directory(
            &root,
            "Example.zip".into(),
            &fs::symlink_metadata(&path).unwrap(),
        )
        .unwrap();
        let other = tempfile::tempdir().unwrap();
        fs::write(other.path().join("marker"), b"keep").unwrap();
        symlink(other.path(), temp.path().join("Example")).unwrap();
        assert!(matches!(
            extract(&root, &fresh),
            Err(Outcome::AlreadyExists)
        ));
        assert_eq!(fs::read(other.path().join("marker")).unwrap(), b"keep");
        assert_eq!(fs::read_dir(other.path()).unwrap().count(), 1);
    }

    #[test]
    fn zip_reports_failed_parent_sync_after_publication_without_removing_folder() {
        let temp = tempfile::tempdir().unwrap();
        let root = Directory::inspect(temp.path().to_owned(), Vec::new()).unwrap();
        let path = temp.path().join("Example.zip");
        let (bytes, expected) = sample(8);
        fs::write(&path, bytes).unwrap();
        let snapshot = Source::in_directory(
            &root,
            "Example.zip".into(),
            &fs::symlink_metadata(path).unwrap(),
        )
        .unwrap();
        let (status, entry) = extract_with_sync(&root, &snapshot, |_| {
            Err(io::Error::other("synthetic parent sync failure"))
        })
        .unwrap();
        assert_eq!(status, Outcome::NeedsVerification);
        assert_eq!(entry.name, "Example");
        assert!(entry.source.unwrap().can_copy_folder());
        assert_eq!(
            fs::read(temp.path().join("Example/Пример/readme.txt")).unwrap(),
            expected
        );
        assert!(matches!(
            extract(&root, &snapshot),
            Err(Outcome::AlreadyExists)
        ));
    }

    #[test]
    fn zip_invalid_content_creates_neither_destination_nor_staging_area() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("Example.zip");
        let root = Directory::inspect(temp.path().to_owned(), Vec::new()).unwrap();
        let (mut bytes, _) = sample(0);
        let start = 30 + "Пример/readme.txt".len();
        bytes[start] ^= 1;
        fs::write(&path, &bytes).unwrap();
        let observed = Source::in_directory(
            &root,
            "Example.zip".into(),
            &fs::symlink_metadata(&path).unwrap(),
        )
        .unwrap();
        assert!(matches!(extract(&root, &observed), Err(Outcome::Refused)));
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
}
