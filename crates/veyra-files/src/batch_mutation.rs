//! A sequence of explicit regular-file renames, not an all-or-nothing transaction.
//! Stop at the first conflict/error. No rollback, fallback copy/unlink, or overwrite.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileBatch {
    Move {
        from: Directory,
        sources: Vec<Source>,
        to: Directory,
    },
    Trash {
        from: Directory,
        sources: Vec<Source>,
    },
    Restore {
        root: PathBuf,
        entries: Vec<TrashEntry>,
    },
}

#[derive(Debug)]
pub struct Published {
    pub destination: Directory,
    pub entry: ChangedEntry,
}

impl FileBatch {
    pub fn count(&self) -> usize {
        match self {
            Self::Move { sources, .. } | Self::Trash { sources, .. } => sources.len(),
            Self::Restore { entries, .. } => entries.len(),
        }
    }

    fn validate(&self) -> Result<(), Outcome> {
        if !(2..=MAX_COPY_FILES).contains(&self.count()) {
            return Err(Outcome::Refused);
        }
        let mut seen = HashSet::with_capacity(self.count());
        match self {
            Self::Move { from, to, .. } if from.root != to.root || from.identity == to.identity => {
                Err(Outcome::Refused)
            }
            Self::Move { from, to, .. } if from.identity.dev != to.identity.dev => {
                Err(Outcome::CrossDevice)
            }
            Self::Move { from, sources, .. } | Self::Trash { from, sources } => {
                for source in sources {
                    if source.parent != from.identity
                        || !source.can_copy_file()
                        || !seen.insert(source.key())
                    {
                        return Err(Outcome::Refused);
                    }
                    component(source.key())?;
                }
                Ok(())
            }
            Self::Restore { root, entries } => {
                validate_path(root, &[])?;
                for entry in entries {
                    component(entry.key())?;
                    if !seen.insert(entry.key()) {
                        return Err(Outcome::Refused);
                    }
                }
                Ok(())
            }
        }
    }

    pub(super) fn execute(self) -> Reply {
        if let Err(error) = self.validate() {
            return Reply::plain(error);
        }
        let success = match &self {
            Self::Move { .. } => Outcome::Moved,
            Self::Trash { .. } => Outcome::Trashed,
            Self::Restore { .. } => Outcome::Restored,
        };
        let mut reply = Reply::plain(success);
        for index in 0..self.count() {
            let item = match &self {
                Self::Move { from, sources, to } => match move_file(from, &sources[index], to) {
                    Ok((Outcome::Moved, Some(entry))) if entry.source.is_some() => {
                        Ok(Some(Published {
                            destination: to.clone(),
                            entry,
                        }))
                    }
                    Ok(_) => Err(Outcome::NeedsVerification),
                    Err(error) => Err(error),
                },
                Self::Trash { from, sources } => {
                    trash::move_to_trash(from, &sources[index]).map(|()| None)
                }
                Self::Restore { root, entries } => trash::restore(root, &entries[index])
                    .map(|(destination, entry)| Some(Published { destination, entry })),
            };
            match item {
                Ok(value) => {
                    if let Some(value) = value {
                        reply.batch_published.push(value);
                    }
                    reply.batch_done += 1;
                }
                Err(error) => {
                    reply.outcome = error;
                    break;
                }
            }
        }
        reply
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::{ffi::OsStringExt, fs::symlink},
    };

    struct Tree {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        from: Directory,
        to: Directory,
    }
    impl Tree {
        fn new() -> Self {
            let tmp = tempfile::Builder::new()
                .prefix("veyra-batch-")
                .tempdir()
                .unwrap();
            let root = tmp.path().to_owned();
            fs::create_dir(root.join("from")).unwrap();
            fs::create_dir(root.join("to")).unwrap();
            let dir = |s: &str| Directory::inspect(root.clone(), vec![s.into()]).unwrap();
            Self {
                from: dir("from"),
                to: dir("to"),
                _tmp: tmp,
                root,
            }
        }
        fn file(&self, name: OsString, bytes: &[u8]) -> Source {
            let path = self.root.join("from").join(&name);
            fs::write(&path, bytes).unwrap();
            Source::in_directory(
                &self.from,
                name,
                fs::symlink_metadata(path).as_ref().unwrap(),
            )
            .unwrap()
        }
        fn run(&self, sources: Vec<Source>) -> Reply {
            run_operation(Operation::FileBatch(Box::new(FileBatch::Move {
                from: self.from.clone(),
                to: self.to.clone(),
                sources,
            })))
        }
    }

    #[test]
    fn batch_move_stops_on_collision_preserving_raw_name_inode_and_suffix() {
        let t = Tree::new();
        let raw = OsString::from_vec(vec![b'a', 0xff]);
        let first = t.file(raw.clone(), b"first");
        let id = first.stamp.identity;
        let second = t.file("b".into(), b"second");
        let third = t.file("c".into(), b"third");
        fs::write(t.root.join("to/b"), b"occupied").unwrap();
        let r = t.run(vec![first, second, third]);
        assert_eq!(r.outcome, Outcome::AlreadyExists);
        assert_eq!(r.batch_done, 1);
        assert_eq!(r.batch_published.len(), 1);
        let moved = r.batch_published[0].entry.source.as_ref().unwrap();
        assert_eq!(moved.stamp.identity, id);
        assert_eq!(moved.key(), raw);
        assert_eq!(fs::read(t.root.join("to/b")).unwrap(), b"occupied");
        assert_eq!(fs::read(t.root.join("from/b")).unwrap(), b"second");
        assert_eq!(fs::read(t.root.join("from/c")).unwrap(), b"third");
        assert!(!t.root.join("to/c").exists());
    }
    #[test]
    fn batch_structural_validation_before_first_move_and_stale_file_stops_untouched() {
        let t = Tree::new();
        let a = t.file("a".into(), b"original");
        let b = t.file("b".into(), b"later");
        for invalid in [
            vec![a.clone(), a.clone()],
            vec![a.clone(); 65],
            vec![a.clone()],
        ] {
            assert_eq!(t.run(invalid).outcome, Outcome::Refused);
            assert_eq!(fs::read(t.root.join("from/a")).unwrap(), b"original");
        }
        fs::rename(t.root.join("from/a"), t.root.join("from/saved")).unwrap();
        symlink(t.root.join("from/b"), t.root.join("from/a")).unwrap();
        let r = t.run(vec![a, b]);
        assert_eq!(r.batch_done, 0);
        assert!(r.batch_published.is_empty());
        assert!(!t.root.join("to/a").exists());
        assert!(!t.root.join("to/b").exists());
        assert_eq!(fs::read(t.root.join("from/b")).unwrap(), b"later");
    }
}
