# Files: Get Info and batch rename backend (2026-12-25)

Two scoped backends. No sudo, native mount, physical-disk operation, ISO build
or host preview. file_operations.rs registers both modules. Native UI integration
is handled separately by the parent task.

## Get Info

Module: file_operations::file_info. For the exact selected listing's Directory
and Source, call:

- Worker::start() -> io::Result<Worker>; register its fd() -> i32 in the event
  loop and call take() -> Option<Reply> when readable.
- request(token: u64, directory: Directory, source: Source, total: bool) -> bool.
  A request is accepted iff idle; pending() reflects outstanding work until the
  reply is read. Keep a monotonically increasing UI token and discard responses
  belonging to a closed panel, changed tab or stale selection.
- cancel() interrupts optional directory traversal at its next budget check.
  A stale response still needs draining; discard it before issuing a new
  request. Metadata-only inspection is also exposed as
  inspect(&Directory, &Source) -> Result<FileInfo, Outcome>, but keep filesystem
  operations off drawing path.
- Reply { token, info: Result<FileInfo, Outcome>, directory_total:
  Option<Result<DirectoryTotal, Outcome>> }. Tree total is present only for
  a directory with successful metadata and an explicit request.

FileInfo contains raw name and path, regular file/directory type, raw byte_size,
allocated_bytes: Option<u64> (512-byte st_blocks), owner UID, GID, mode (including
special bits), device, inode, hard-link count, actual access/modification/change
timestamps and optional birth time. Times are Timestamp { seconds: i64, nanos:
u32 } with no fabricated creation time. permission_string() formats observed
numeric permission bits. Access read/write/execute is measured via effective
credential kernel access checks on the pinned descriptor, returning
Allowed/Denied/Unknown rather than guessing from mode bits.
filesystem_read_only is measured via fstatvfs; Unknown stays unknown. Kernel
access is NOT authorization to mutate a protected/read-only Files location.

The displayed parent path is freshly revalidated, selected inode and version
must match the original listing, and openat2 blocks links, special nodes and
mount traversal. No external file content is opened for metadata.
Directory byte_size is explicitly the inode's own st_size, not tree size.
A complete DirectoryTotal sums logical regular-file lengths (hard-link names
counted separately) with number of ordinary entries and dirs; it is an
observation, not an atomic filesystem snapshot. Walk is capped at 8,192 nodes,
depth 24 and 250ms (checked between syscalls) with cancellation. It never
follows links, crosses child mounts or traverses internal .veyra- recovery
artifacts. Any omitted/changed/unreadable entry, overflow, budget expiry or
cancellation sets an explicit incomplete: Option<Incomplete>; display as
partial/incomplete, never an exact total. Zero bytes is not proof of empty folder
if incomplete. complete() is convenience for incomplete.is_none().

## Batch rename

Module: file_operations::batch_rename. Call only with current Browser::operation_dir
(not read-only storage directories). Select exact Source values in the user's
visible selection order; backend numbering uses that order, not locale sorting.

- Pattern::Replace { find, replacement }: literal case-sensitive replace of
  all instances; find must be nonempty.
- Pattern::Add {text, placement: Placement::Before | After}.
- Pattern::Number {prefix, start: u64, width: u8}: prefix plus decimal sequence
  padded to min width 0..20; include a delimiter in prefix yourself.
- File transforms preserve existing final extension. Folders transform full
  name. Hidden/invalid names and non-UTF8 input are refused for pattern
  transforms (raw metadata still works). No lossy rename.
- preview(&Directory, &[Source], &Pattern) -> Result<Plan, Outcome>: one to
  64 items from one observed parent; returns immutable plan.
  plan.rows() -> &[PreviewRow]; row access via old_name(), new_name:
  Option<String>, state: RowState::{Ready, Unchanged, Blocked(Outcome)}.
  plan.can_execute() requires every row valid and at least one changed.
  Exact duplicate proposed names, occupied destinations (including another
  selected source), stale identities, and alias/hardlink selections refused.
  No dependency-chain/cycle shuffle, case-only aliases on case-insensitive
  filesystems, temporary rename or overwrite fallback. Filesystem-specific
  equivalence or concurrent newly occupied names finally protected by atomic
  RENAME_NOREPLACE.
- Preview is read-only. Confirm displayed plan before execution.
  execute(&Plan) -> Report. Full preflight again before first syscall;
  immediately before each step re-pin parent, unique mount and exact raw
  source inode/version. Atomic RENAME_NOREPLACE only. Verify newly named
  inode, sync parent and revalidate result. Source-name race cannot be made
  atomic with inode identity using Linux rename API; if post-rename check
  uncertain, stop and return NeedsVerification, no attempted rollback.
  No data deletion.
- Report { outcome: Outcome, renamed: Vec<Renamed>, unchanged: usize,
  total: usize, stopped_at: Option<usize> }. Renamed has old_name, new_name
  and verified new Source. Outcome::Renamed means all processed changed
  rows verified and no later errors; on error only prior verified rows
  appear, unchanged counts processed no-ops. A failed/uncertain row and
  later rows are not reported as completed. NeedsVerification means current
  rename may have occurred, not safe to retry automatically. Always refresh
  directory from disk after completion/uncertainty.
- Worker::request(Request::Preview {token, directory, sources, pattern})
  -> Reply::Preview {token, result}; display rows before confirmation.
  Then Request::Execute {token, plan} -> Reply::Executed {token, report}.
  fd()/take()/pending() support existing polling. Do not start execution on
  merely editing the preview. Once execute submitted, change focus must
  not retarget or rerun; session quit should wait until worker completion
  just like other mutations. Sequential, not all-or-nothing batch transaction;
  source deletion is never used.

## Verified targeted tests

Commands: cargo test -p veyra-files --locked --offline file_operations::file_info
and cargo test -p veyra-files --locked --offline file_operations::batch_rename.

4 Get Info + 7 rename tests passed, zero failures. Test data entirely in
temporary disposable directories. Verified raw non-UTF8 path and actual metadata,
permission/access and st_blocks; symlink substitution refused; exact and partial
folder size including cancellation; background token/busy protocol; numbered
file/folder output with extension and nested content intact; invalid names and
unchanged preview, occupied and duplicate targets, dynamic collision after one
verified commit, stale later source before first mutation, shared inode alias and
replaced parent; explicit worker preview/execute sequence. No UI integration
claimed in this backend stage; no actual external USB or installed session tested.
