# Files colored tags — 2026-12-25

## Behavior
- Seven original Finder-style color labels; multiple colors can be assigned
  to the same ordinary file or folder.
- Actual UI: select one object, Ctrl+Shift+G or its Files context-menu Tags
  entry, choose color, click Assign or Remove. Tag dots are rendered from
  the per-listing cache, never inferred from name or file extension.
- Rename, in-scope movement on the same mounted filesystem, content edits,
  and restarting Files retain the labels of the underlying object.
  Replacing that path with another inode never transfers the former label.
- Global tag collection/sidebar filtering, multi-selection editing, tag names,
  and tags on external or unsupported volumes remain separate work.

## Authority and persistence
- Data in `$XDG_CONFIG_HOME/veyra-files/tags.v1` (or
  `$HOME/.config/veyra-files/tags.v1`). Private directory 0700; owned regular
  single-link files 0600; refuse symlink/unsafe permissions. Bounded 8192
  records, 4 MiB, 16384 listed identities, 64 backend batch identities.
  No silent eviction and no automatic overwrite of malformed stores.
- Keys use Linux filesystem export handles (including generation), filesystem
  identifier, statx birth time/type, and a scoped root handle. They contain no
  filename and are not resolved into filesystem paths. A cheap inode index
  prefilters visible entries before descriptor verification.
- Explicit mutation reopens the exact observed Directory and Source, verifies
  original full file stamp, ownership, same unique mount and device,
  no symlink following, no linked regular file or special file. It rechecks
  all selected identities before publishing. Filesystems without stable
  export handles/birth times or mount IDs fail closed.
- The private store is merged under a nonblocking inter-window flock (with
  explicit RAII unlock), written to a unique private temp, file synced,
  atomically renamed and directory synced. Replaced metadata root is refused
  before writing to the old descriptor; a post-publication race is reported
  as requiring verification. Source bytes, permissions, and timestamps
  are never modified; no user xattrs are written.
- Reload clears stale cache on malformed store or replaced config path.

## Verification
Production crate command:
`cargo test -p veyra-files --locked --offline file_operations::tags::tests -- --nocapture`.
**8 passed / 0 failed.** Covers restart, raw bytes, multiple colors,
same identity through rename/move/edit, folder, stale batch/no partial change,
replacement, hardlinks, symlink/foreign scope, concurrent-window merge and lock,
corrupt/unsafe store, config directory replacement.

Native nested GUI: `tests/files_tags_ui_smoke.py`, both light and dark
on isolated display :121. **2 passed / 0 failed.** Actual color pixels,
private store, unchanged source byte/inode/mode/time, restart after rename
and replacement, no-op removal from substitute, actual removal from original.
Evidence: `target/files-audit-20261225/tags-ui-1798199546/{light,dark}`.
The final added config replacement/lock hardening has production crate test
coverage; the GUI test was run immediately before that hardening.
The machine's actual btrfs and scratch tmpfs both returned unprivileged Linux
export handles in read-only probing; installed-system filesystem testing,
physical USB and ISO were not attempted.
