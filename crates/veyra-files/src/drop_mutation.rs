//! Explicit checked drop transactions. Destination and source are resolved
//! from the observed directory and raw keys, never from display labels.
//! Each file is published without replacement; partial results are surfaced.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropFavorite {
    Home,
    Desktop,
    Documents,
    Downloads,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropDestination {
    Child(Source),
    Favorite(DropFavorite),
    /// A pinned directory observed by a receiving Files window.
    Observed(Directory),
    ObservedChild {
        parent: Directory,
        child: Source,
    },
    ObservedFavorite {
        parent: Directory,
        favorite: DropFavorite,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DropRequest {
    pub from: Directory,
    pub sources: Vec<Source>,
    pub destination: DropDestination,
    pub copy: bool,
}

impl DropDestination {
    fn resolve(&self, from: &Directory) -> Result<Directory, Outcome> {
        self.resolve_inner(from, false)
    }

    fn resolve_inner(&self, from: &Directory, allow_same: bool) -> Result<Directory, Outcome> {
        let observed = match self {
            Self::Observed(directory) => Some(directory.clone()),
            Self::ObservedChild { parent, child } => {
                if parent.root != from.root {
                    return Err(Outcome::Refused);
                }
                Some(Self::Child(child.clone()).resolve_inner(parent, true)?)
            }
            Self::ObservedFavorite { parent, favorite } => {
                if parent.root != from.root {
                    return Err(Outcome::Refused);
                }
                Some(Self::Favorite(*favorite).resolve_inner(parent, true)?)
            }
            _ => None,
        };
        if let Some(directory) = observed {
            if directory.root != from.root {
                return Err(Outcome::Refused);
            }
            from.verified_fd()?;
            directory.verified_fd()?;
            return if !allow_same && directory.identity == from.identity {
                Err(Outcome::Unchanged)
            } else {
                Ok(directory)
            };
        }
        let parent = from.verified_fd()?;
        let (parts, target) = match self {
            Self::Child(source) => {
                if source.parent != from.identity || !source.can_copy_folder() {
                    return Err(Outcome::Refused);
                }
                if from.parts.len() >= 24 {
                    return Err(Outcome::Refused);
                }
                let target = open_child(
                    &parent,
                    &component(source.key())?,
                    libc::O_PATH | libc::O_DIRECTORY,
                )
                .map_err(|err| {
                    if matches!(
                        err.raw_os_error(),
                        Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP)
                    ) {
                        Outcome::DirectoryChanged
                    } else {
                        status(&err)
                    }
                })?;
                let meta = target.metadata().map_err(|err| status(&err))?;
                // Folder contents may have changed since the listing, but the
                // directory inode selected as the destination must still match.
                if !meta.is_dir() || Identity::of(&meta) != source.stamp.identity {
                    return Err(Outcome::DirectoryChanged);
                }
                let mut parts = from.parts.clone();
                parts.push(source.key().to_os_string());
                (parts, target)
            }
            Self::Favorite(side) => {
                let parts: Vec<OsString> = match side {
                    DropFavorite::Home => vec![],
                    DropFavorite::Desktop => vec!["Desktop".into()],
                    DropFavorite::Documents => vec!["Documents".into()],
                    DropFavorite::Downloads => vec!["Downloads".into()],
                };
                let target = open_directory(&from.root, &parts)?;
                (parts, target)
            }
            Self::Observed(_) | Self::ObservedChild { .. } | Self::ObservedFavorite { .. } => {
                unreachable!("handled above")
            }
        };
        let metadata = target.metadata().map_err(|err| status(&err))?;
        let directory = Directory::observed(from.root.clone(), parts, &metadata)?;
        directory.verified_fd()?;
        if !allow_same && directory.identity == from.identity {
            return Err(Outcome::Unchanged);
        }
        Ok(directory)
    }
}

impl DropRequest {
    fn validate(&self) -> Result<(), Outcome> {
        if !(1..=MAX_COPY_FILES).contains(&self.sources.len()) {
            return Err(Outcome::Refused);
        }
        let mut seen = HashSet::new();
        let mut bytes = 0u64;
        for source in &self.sources {
            if !source.can_drag()
                || source.parent != self.from.identity
                || !seen.insert(source.key())
            {
                return Err(Outcome::Refused);
            }
            component(source.key())?;
            if self.copy && source.can_copy_folder() {
                // Existing folder-copy transaction has its own total byte,
                // item and depth limits. Do not aggregate multiple trees.
                if self.sources.len() != 1 {
                    return Err(Outcome::Refused);
                }
            } else if self.copy {
                bytes = bytes.checked_add(source.size()).ok_or(Outcome::Refused)?;
                if bytes > MAX_COPY_FILES_BYTES {
                    return Err(Outcome::Refused);
                }
            }
        }
        Ok(())
    }

    pub(super) fn execute(self) -> Reply {
        if let Err(outcome) = self.validate() {
            return Reply::plain(outcome);
        }
        let to = match self.destination.resolve(&self.from) {
            Ok(to) => to,
            Err(outcome) => return Reply::plain(outcome),
        };
        // Copy can cross mounts within the authorized root; a move never
        // falls back to copy+unlink across devices.
        if !self.copy && self.from.identity.dev != to.identity.dev {
            return Reply::plain(Outcome::CrossDevice);
        }
        for source in self
            .sources
            .iter()
            .filter(|source| source.can_copy_folder())
        {
            if let Err(outcome) = folder_copy::check_folder_destination(source, &to) {
                return Reply::plain(outcome);
            }
        }
        let mut reply = Reply::plain(if self.copy {
            Outcome::Copied
        } else {
            Outcome::Moved
        });
        for source in &self.sources {
            let item = if source.can_copy_folder() {
                if self.copy {
                    folder_copy::copy_folder(&self.from, source, &to)
                } else {
                    folder_copy::move_folder(&self.from, source, &to)
                }
            } else if self.copy {
                copy_file(&self.from, source, &to)
            } else {
                match move_file(&self.from, source, &to) {
                    Ok((Outcome::Moved, Some(entry))) => Ok(entry),
                    Ok(_) => Err(Outcome::NeedsVerification),
                    Err(error) => Err(error),
                }
            };
            match item {
                Ok(entry) if entry.source.is_some() => {
                    reply.batch_published.push(Published {
                        destination: to.clone(),
                        entry,
                    });
                    reply.batch_done += 1;
                }
                Ok(_) => {
                    reply.outcome = Outcome::NeedsVerification;
                    break;
                }
                Err(outcome) => {
                    reply.outcome = outcome;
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
        _temp: tempfile::TempDir,
        root: PathBuf,
        from: Directory,
    }
    impl Tree {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            for folder in ["source", "source/target", "Documents"] {
                fs::create_dir(root.join(folder)).unwrap();
            }
            for name in ["first", "second"] {
                fs::write(root.join("source").join(name), name).unwrap();
            }
            let from = Directory::inspect(root.clone(), vec!["source".into()]).unwrap();
            Self {
                _temp: temp,
                root,
                from,
            }
        }
        fn source(&self, name: &str) -> Source {
            Source::in_directory(
                &self.from,
                name.into(),
                &fs::symlink_metadata(self.root.join("source").join(name)).unwrap(),
            )
            .unwrap()
        }
        fn request(&self, names: &[&str], target: DropDestination, copy: bool) -> DropRequest {
            DropRequest {
                from: self.from.clone(),
                sources: names.iter().map(|name| self.source(name)).collect(),
                destination: target,
                copy,
            }
        }
    }

    #[test]
    fn drop_moves_multiple_without_changing_clipboard_or_overwriting() {
        let t = Tree::new();
        let target = DropDestination::Child(t.source("target"));
        fs::write(t.root.join("source/target/second"), b"existing").unwrap();
        let reply = t.request(&["first", "second"], target, false).execute();
        assert_eq!(reply.batch_done, 1);
        assert_eq!(reply.outcome, Outcome::AlreadyExists);
        assert_eq!(
            fs::read(t.root.join("source/target/first")).unwrap(),
            b"first"
        );
        assert!(!t.root.join("source/first").exists());
        assert_eq!(fs::read(t.root.join("source/second")).unwrap(), b"second");
        assert_eq!(
            fs::read(t.root.join("source/target/second")).unwrap(),
            b"existing"
        );
    }

    #[test]
    fn option_drop_copies_to_favorite_and_retains_source() {
        let t = Tree::new();
        let reply = t
            .request(
                &["first"],
                DropDestination::Favorite(DropFavorite::Documents),
                true,
            )
            .execute();
        assert_eq!(reply.outcome, Outcome::Copied);
        assert_eq!(reply.batch_done, 1);
        assert_eq!(fs::read(t.root.join("Documents/first")).unwrap(), b"first");
        assert_eq!(fs::read(t.root.join("source/first")).unwrap(), b"first");
    }

    #[test]
    fn substituted_target_is_rejected_even_if_a_symlink_points_inside_root() {
        let t = Tree::new();
        let target = DropDestination::Child(t.source("target"));
        let request = t.request(&["first"], target, false);
        fs::rename(t.root.join("source/target"), t.root.join("source/old")).unwrap();
        symlink(t.root.join("Documents"), t.root.join("source/target")).unwrap();
        let reply = request.execute();
        assert_eq!(reply.outcome, Outcome::DirectoryChanged);
        assert_eq!(reply.batch_done, 0);
        assert!(t.root.join("source/first").exists());
        assert!(!t.root.join("Documents/first").exists());
    }

    #[test]
    fn stale_source_and_foreign_directory_do_not_publish() {
        let t = Tree::new();
        let request = t.request(
            &["first"],
            DropDestination::Child(t.source("target")),
            false,
        );
        fs::write(t.root.join("source/first"), b"changed source contents").unwrap();
        let reply = request.execute();
        assert_eq!(reply.batch_done, 0);
        assert_eq!(reply.outcome, Outcome::SourceChanged);
        assert_eq!(
            fs::read(t.root.join("source/first")).unwrap(),
            b"changed source contents"
        );
        assert!(!t.root.join("source/target/first").exists());
    }

    #[test]
    fn duplicate_and_multi_folder_copy_are_refused() {
        let t = Tree::new();
        fs::create_dir(t.root.join("source/another")).unwrap();
        for request in [
            t.request(
                &["target", "another"],
                DropDestination::Favorite(DropFavorite::Home),
                true,
            ),
            t.request(
                &["first", "first"],
                DropDestination::Favorite(DropFavorite::Home),
                false,
            ),
        ] {
            let reply = request.execute();
            assert_eq!(reply.outcome, Outcome::Refused);
            assert_eq!(reply.batch_done, 0);
        }
    }

    #[test]
    fn mixed_folder_move_preserves_tree_inode_and_raw_name() {
        let t = Tree::new();
        let raw = OsString::from_vec(b"folder-\xff".to_vec());
        let path = t.root.join("source").join(&raw);
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("nested")).unwrap();
        fs::write(path.join("nested/data"), b"unchanged").unwrap();
        symlink("nested/data", path.join("relative-link")).unwrap();
        let original = fs::metadata(&path).unwrap();
        let folder = Source::in_directory(&t.from, raw.clone(), &original).unwrap();
        let reply = DropRequest {
            from: t.from.clone(),
            sources: vec![t.source("first"), folder],
            destination: DropDestination::Favorite(DropFavorite::Documents),
            copy: false,
        }
        .execute();
        assert_eq!(reply.outcome, Outcome::Moved);
        assert_eq!(reply.batch_done, 2);
        let moved = t.root.join("Documents").join(&raw);
        assert!(!path.exists());
        assert_eq!(
            Identity::of(&fs::metadata(&moved).unwrap()),
            Identity::of(&original)
        );
        assert_eq!(fs::read(moved.join("nested/data")).unwrap(), b"unchanged");
        assert_eq!(
            fs::read_link(moved.join("relative-link")).unwrap(),
            Path::new("nested/data")
        );
        assert_eq!(fs::read(t.root.join("Documents/first")).unwrap(), b"first");
    }

    #[test]
    fn copy_one_folder_is_bounded_and_has_no_replace() {
        let t = Tree::new();
        fs::write(t.root.join("source/target/payload"), b"content").unwrap();
        let request = t.request(
            &["target"],
            DropDestination::Favorite(DropFavorite::Documents),
            true,
        );
        assert_eq!(request.clone().execute().outcome, Outcome::Copied);
        assert_eq!(
            fs::read(t.root.join("Documents/target/payload")).unwrap(),
            b"content"
        );
        assert_eq!(
            fs::read(t.root.join("source/target/payload")).unwrap(),
            b"content"
        );
        assert_eq!(request.execute().outcome, Outcome::AlreadyExists);
    }

    #[test]
    fn folder_move_refuses_own_tree_before_any_item_in_batch() {
        let t = Tree::new();
        fs::create_dir(t.root.join("source/target/nested")).unwrap();
        let descendant = Directory::inspect(
            t.root.clone(),
            vec!["source".into(), "target".into(), "nested".into()],
        )
        .unwrap();
        for destination in [
            DropDestination::Child(t.source("target")),
            DropDestination::Observed(descendant),
        ] {
            let reply = t
                .request(&["first", "target"], destination, false)
                .execute();
            assert_eq!(reply.outcome, Outcome::Refused);
            assert_eq!(reply.batch_done, 0);
            assert!(t.root.join("source/first").exists());
        }
    }

    #[test]
    fn folder_move_stale_stamp_and_collision_preserve_trees() {
        let t = Tree::new();
        let request = t.request(
            &["target"],
            DropDestination::Favorite(DropFavorite::Documents),
            false,
        );
        fs::write(t.root.join("source/target/changed"), b"new").unwrap();
        assert_eq!(request.execute().outcome, Outcome::SourceChanged);
        fs::create_dir(t.root.join("Documents/target")).unwrap();
        fs::write(t.root.join("Documents/target/existing"), b"keep").unwrap();
        let reply = t
            .request(
                &["target"],
                DropDestination::Favorite(DropFavorite::Documents),
                false,
            )
            .execute();
        assert_eq!(reply.outcome, Outcome::AlreadyExists);
        assert_eq!(
            fs::read(t.root.join("Documents/target/existing")).unwrap(),
            b"keep"
        );
        assert_eq!(
            fs::read(t.root.join("source/target/changed")).unwrap(),
            b"new"
        );
    }

    #[test]
    fn observed_destination_checks_root_and_inode() {
        let t = Tree::new();
        let observed = Directory::inspect(t.root.clone(), vec!["Documents".into()]).unwrap();
        let outsider = Tree::new();
        let reply = t
            .request(&["first"], DropDestination::Observed(outsider.from), false)
            .execute();
        assert_eq!(reply.outcome, Outcome::Refused);
        fs::rename(t.root.join("Documents"), t.root.join("OldDocuments")).unwrap();
        fs::create_dir(t.root.join("Documents")).unwrap();
        let reply = t
            .request(&["first"], DropDestination::Observed(observed), false)
            .execute();
        assert_eq!(reply.outcome, Outcome::DirectoryChanged);
        assert!(t.root.join("source/first").exists());
    }

    #[test]
    fn observed_favorite_may_be_receiving_window_current_folder() {
        let t = Tree::new();
        let parent = Directory::inspect(t.root.clone(), vec!["Documents".into()]).unwrap();
        let request = t.request(
            &["first"],
            DropDestination::ObservedFavorite {
                parent,
                favorite: DropFavorite::Documents,
            },
            false,
        );
        assert_eq!(request.execute().outcome, Outcome::Moved);
        assert!(t.root.join("Documents/first").is_file());
    }

    #[test]
    fn observed_child_resolves_relative_to_receiving_window() {
        let t = Tree::new();
        let parent = Directory::inspect(t.root.clone(), vec!["Documents".into()]).unwrap();
        fs::create_dir(t.root.join("Documents/child")).unwrap();
        let child = Source::in_directory(
            &parent,
            "child".into(),
            &fs::metadata(t.root.join("Documents/child")).unwrap(),
        )
        .unwrap();
        let request = t.request(
            &["target"],
            DropDestination::ObservedChild { parent, child },
            false,
        );
        assert_eq!(request.execute().outcome, Outcome::Moved);
        assert!(t.root.join("Documents/child/target").is_dir());
        assert!(!t.root.join("source/target").exists());
    }
}
