# Finder: conflicts between volumes (2026-12-25)

The existing same-volume transfer and grouped copy conflict flow remains separate.
A real destination collision in a cross-volume copy or explicit move can now
pause the worker for **Stop / Skip / Keep Both**. No Replace operation exists.

## Worker contract

- `Worker::request_interactive(clip,target)` starts one operation; concurrent
  requests are rejected rather than resetting progress or cancellation.
- `take_conflict()` and `take()` share the same poll fd. Consume both on every
  notification. A conflict supplies opaque monotonic `id`, raw `name`,
  one-based `position`, `total`, and `moving`.
- `resolve(id, ConflictChoice::{KeepBoth, Skip, Stop})` only accepts the current
  conflict, once. Stale choices and duplicate clicks are rejected. Cancel
  interrupts the waiting worker; closing the owner cancels it as well.
- The legacy `request` caller still fails closed on the first collision.
- Reports contain counters for confirmed publications, confirmed source
  removals, explicitly skipped items and completed Keep Both items. A stopped
  operation reports `Cancelled`; prior confirmed publications remain intact.
  Skip leaves that particular original and destination untouched and continues.

## Integrity

Before any staged copy, detect an occupied destination under its exact pinned
parent. Keep Both uses the existing bounded filename policy (32 attempts,
`name copy.ext`, `name copy 2.ext`, etc.), preserves raw filename bytes, and
reserves original names of all selected entries. Every commit still uses
`RENAME_NOREPLACE`; late conflicts never replace a winner. An exhausted suffix
range stops safely. A destination folder replacement between menu and choice
fails closed. No destination overwrite, no unsafe fallback and no file
assembly from unchecked path strings.

For a regular-file or folder move, the selected alternate destination name is
carried through every identity check, digest/full-tree verification, metadata
preservation, sync and quarantine step. The human-readable recovery journal
contains both original and destination raw filename hex plus the escaped
published destination name. Existing protections against unsupported metadata,
links, inaccessible mounts, concurrent mutation and partial cleanup remain.
Physical media and filesystem compatibility outside tested scratch mounts
remain unverified; unsupported metadata/mount conditions fail closed.
Veyra tags remain bound to exact identity rather than blindly following
inode-changing cross-volume moves.

## Tests

`cargo test -p veyra-files --offline --locked volume_transfer -- --nocapture`: 29
active tests passed, 3 ignored helpers/manual large test. New checks cover
reserved suffixes, Skip/Stop, renamed file/tree metadata, 32-name exhaustion,
source and destination replacement after choice, raw invalid UTF-8 names,
occupied symlinks, stale/duplicate worker decisions, cancel while waiting, and
true isolated process exit after a renamed destination is published and the
original quarantined. The crash test verifies both filenames in the durable
journal and manually restores the original without overwriting.

`tests/files_volume_conflict_smoke.py` exercises actual nested GUI using two
disposable filesystems; older volume move/copy smoke tests now explicitly stop
at their collision scenario. No physical disks or host files were modified.

### Integrated graphical result

Both native nested light/dark conflict tests passed, including actual pointer
Keep Both/Skip, safe Enter Stop, Escape, file and folder move across /tmp and
/dev/shm, exact bytes/mtime/permissions, occupied suffix preserved. Screenshots
and logs: `target/files-audit-20261225/volume-conflicts-ui-1798200964/{light,dark}`.
Both older copy and move scripts passed light/dark with explicit Stop on the
existing collision and unchanged writable/read-only and integrity behavior:
`target/files-audit-20261225/volume-conflicts-regression-1798201004/`.

The separate conflict card also passed the minimum-size and standard-size
three-button hit-geometry regression in the full workspace test. Six actual
GUI theme cases in this lane passed. The isolated displays were cleaned up.
