# Files — drag and drop (2026-12-24)

The new gesture is in-window and uses the existing checked Files mutation worker.
It never writes the Wayland file clipboard.

- Drag an ordinary file/folder, or an explicit group of up to 64 files and folders.
  Dragging a selected member retains the captured group. A seven-logical-pixel
  threshold separates ordinary clicks from drags. A ghost follows the pointer,
  with a count/copy badge; valid destination folders are highlighted.
- Drop on a folder in the current listing (grid/list/column/gallery), or one of
  Home / Desktop / Documents / Downloads in the sidebar. Unavailable/missing
  favorites are rejected. Folder rows of historical ancestor columns are
  navigation-only. Trash is not a drop target.
- Drop normally to move on the same filesystem; hold Alt **after** starting
  the drag to copy (the host compositor's Alt+button press is window drag).
  No cross-device move fallback, no implicit external data offers.
- Release on the highlighted target to commit. Escape, leaving the surface,
  stale listing, focus loss or ordinary non-target release cancel the gesture.
- Source raw keys, parent identities and exact file stamps are captured.
  An observed child folder must still match its original directory inode;
  sidebar shortcuts resolve only known paths within the same authorized root.
  The worker uses the existing descriptor-relative strict no-follow/no-replace
  copy/rename paths. No overwrite and no automatic deletion or rollback.
- Batch moves/copies stop at the first conflict or unconfirmed item and
  report confirmed count. A folder move uses a same-filesystem atomic
  no-replace rename, not recursive copy/delete. The whole batch is rejected
  if the destination is a selected folder or its descendant.
  Alt-copy supports either ordinary files (256 MiB total) or one directory
  using the existing journaled folder-copy transaction (256 MiB, 4096
  entries, depth 32; no symlinks or mounts). Mixed/multi-directory copies
  are refused. File drag results are independent of any copied/cut
  clipboard object.

Ancestor-column drops, drag across different Files
windows or external Wayland applications, spring-loaded folder navigation,
and cross-volume automatic copy/move remain out of scope.

QA: backend tests for partial no-overwrite, stale source, symlink-substituted
target, duplicate/multi-folder-copy rejection, folder subtree, observed destination and inode validation and Option copy to a favorite.
Authenticated private Xvfb smoke tests in light and dark themes verify
actual pointer move, Option copy, cancelled drop, group and source bytes,
clipboard preservation. See tests/finder_drop_smoke.py.
