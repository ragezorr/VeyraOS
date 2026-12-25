# Verified folders and bounded Empty Trash

The Home Trash backend preserves exact Unix name bytes and the original absolute
path. File records retain their old V1 metadata; newly admitted ordinary folders
use the V2 Veyra record. Same-mount rename transfers the entire verified folder
without copying or replacing entries. Its initial preflight refuses symlinks,
hardlinks, special files, untrusted ownership/mode, mount crossings and live
`.veyra-*` service journals. A snapshot of all nested raw names and identities
invalidates stale restore/empty selections. The operation never overwrites an
existing restore destination. Directory snapshots retain aggregate size and
digest rather than all node names.

Empty applies only to a concrete, previously displayed, explicitly confirmed
list of verified private entries. It checks every confirmed record before any
deletion, checks identity again for each removal, and traverses a bounded pinned
postorder ledger without following links. Only direct unlink-at operations
are used; an unexpected nonempty directory fails atomically at its removal.
Unknown/foreign/new entries are left untouched. On partial deletion the
remaining folder remains under the same Trash identity with its original
metadata. The caller sees requested count, completed count and first failure;
a fresh listing allows safe recovery of what remains. Cross-window operations
coordinate by a nonblocking flock on the private store. Limits are 4,096
confirmed records, 16,384 tree nodes per folder, 65,536 folder nodes per pass,
48 nested levels and 8 MiB raw path ledger per tree.

These checks are conservative. Linux does not offer an atomic "unlink this exact
inode by fd" operation, so a hostile same-UID concurrent process can still race
the final name/identity check against unlinkat. We do not claim resistance to
such an adversary. Crash-boundary tests exercise actual SIGKILL with disposable
fixtures; this is not a guarantee about sudden storage power loss or forensic
erasure. A permanent deletion is never reversible merely because a partial
folder remains restorable.

## Scope for future per-volume Trash

Home Trash alone is supported. A detached/replaced removable disk must not be
treated as the original volume, and a different mount must not silently fall
back to copy-and-delete. A future backend needs separate mount identity,
volume-root scope with descriptor-based validation, verified freedesktop
`.Trash/$uid` (sticky and appropriate ownership) or private `.Trash-$uid`
selection, and a volume-relative original path. It must refuse unsupported
identity/ownership semantics, including uncertain FAT-like media, and test
mount relocation, unmount/remount, replug with another device, cross-mount
subtree links, and untrusted records before real-volume integration. No volume
Trash writes are implemented by this change.

## Local verification

`cargo test -p veyra-files file_operations::trash::tests --offline --locked -- --test-threads=4`

18 tests passed: folder raw name/inode/bytes, stale nested selections, conflict
refusal, unsafe descendants and journals, confirmed-only empty, stale full
preflight, replacement refusal, partial restore, concurrent lock refusal,
and crash boundaries in addition to the prior regular-file regressions.

Native fixture acceptance also passed in both light and dark themes using the
existing private QA Xvfb tools and `tests/file_trash_folder_empty_smoke.py`.
The test uses an isolated HOME/XDG: a keyboard Delete of a folder retains raw
nested bytes/inode; context Restore returns the same source directory; Escape
cancels the Empty dialog without changes; an explicit button purges only the
confirmed verified folder, preserving foreign records and an unknown payload
inserted after the confirmation opened. The test does not access the real Trash.

Current UI entry points: unmodified Delete on one selected home file/folder,
and Ctrl+Shift+Delete in Trash opens irreversible-action confirmation. Enter
chooses Cancel, not Delete. The existing context Restore action is retained.
