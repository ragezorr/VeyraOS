# Files recursive search — backend contract

## Scope and behavior

- Capture the **currently displayed** `Directory` plus its optional authorized
  `Volume` with `SearchScope::observe(dir, volume)`. Home and eligible
  user-data USB/fixture volume directories are permitted. System root and
  protected system directories are excluded; do not silently broaden scope
  beyond the directory chosen by the user.
- `Query::named(text)` makes a case-insensitive filename-substring search.
  `Query` also supports `Kind` (Any, File, Folder, Image, Document, Audio,
  Video, Archive, Code, Executable), inclusive byte bounds, inclusive Unix
  seconds (UTC) modification bounds, and include_hidden. Empty/unbounded
  and inconsistent queries are refused. Kind categories based on filename
  extension/mode are **metadata hints**, not MIME/content sniffing. Size filters
  apply only to ordinary files. No content or search indexes are read.
- Hidden entries are excluded by default; Files' own transaction areas,
  .Trash* and test fixture service areas remain excluded even when hidden
  items are requested. Symlinks and special nodes are always excluded.
- Traversal uses pinned directory FDs and openat2 with BENEATH,
  NO_SYMLINKS, NO_MAGICLINKS, NO_XDEV (including bind mounts). Unique mount
  identity and the observed directory are rechecked before/after search.
  Replaced subtrees are omitted. Each hit contains the actual raw Source and
  Directory snapshots, not a lossy display name.
- Search bounds: 50,000 encountered entries, 2,048 results, 32 levels below
  start, cooperative 4-second deadline. No more than 32 active directory
  iterators. Kernel I/O on a failing device may block a background thread
  until Linux returns; it does not block the Files event loop. Report
  partial reasons (entry/result/depth/time limit, inaccessible, changed);
  never treat partial output as exhaustive. Skipped links, hidden objects,
  and crossing mounts are intentionally outside the default search policy.
  A result is a snapshot, not continuous monitoring.

## Worker integration

- Instantiate one `recursive_search::Worker` for a Files window. Its
  `fd()` is a nonblocking notification FD. A valid
  `request(scope,query) -> Result<u64,Outcome>` replaces queued work and
  returns an increasing generation. Worker only publishes its newest
  generation.
- On FD readiness, `take() -> Option<Reply>`; check its generation and
  the Files tab/scope currently displayed before accepting. When search is
  cleared, tab/path changes, or content is closed, `cancel()` removes the
  pending request/results; stale wakeups are harmless. Invalid query may
  follow an existing request, so cancel explicitly when clearing invalid text.
- Reply has generation, scope, query, hits, status, stats. Render
  `SearchStatus::Partial` and distinguish failures and empty matches.
  Use `Hit::relative_path()` / `raw_path()` only for display (escaped)
  and location information. Preserve `Hit` identity with each selectable
  row, not a row of plain strings. Duplicate basenames are independent hits.
- Before activation, call `hit.revalidate(&reply.scope)` to verify the
  original scope + exact parent and source metadata. Navigate to its verified
  parent parts using the active Home/Volume scope, then ensure the refreshed
  listing still has that exact raw Source. Ordinary file open/preview or
  file mutation must use the existing authorization and worker checks.
  No direct opening by a display string, no broadening of root.
- Results can be displayed read-only first. UI integration of tabs, search
  filters, and result list is owned by root, separately from this backend.

## Saved search and tags design

Saved searches should store a generated stable ID, a user-entered display
label, a versioned Query (all fields above), and a **scope preference**, not
a serialized SearchScope or Directory authority. Start with "current folder"
or "Home"; if optionally storing a fixed folder, encode a bounded sequence of
raw Home-relative path components losslessly (hex), open component by component,
re-observe current directory and require current user action. Mounted devices
must be freshly selected; never restore an old mount identity from storage.
Use a private, atomically updated XDG_CONFIG_HOME record separate from
per-directory view preferences; cap entries and bytes. Reject malformed
records and leave the previous file intact on failure. No automatic scanning
on application launch or notification.

Tags should be a separate explicit mutating feature, not fabricated from
filenames. A private catalog can associate a tag with live file identity
and validated location; do not reuse tags for an unrelated inode after
replacement or remount. File-associated xattrs should be introduced only
where supported and only after explicit user action and safe revalidation.
A tag filter must use actual validated tag data; do not present tags as
functional until indexing and rename/copy/move/trash semantics are implemented.
No saved-search persistence or tag mutation is implemented in this backend.
