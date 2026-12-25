# Files: independent tabs and folder view preferences

Scope: model and isolated tests, no host/ISO/system mutations.

## Tab model

- Eight tabs maximum; monotonic u64 identifiers never reused. Always at least
  one active tab. Browser methods: active_tab_id, tabs, can_add_tab, add_tab,
  switch_tab, close_tab. tabs() yields ordered {id, title, active} values.
- New tab duplicates the currently observed location with new Back/Forward
  stack, then activates it. Closing an inactive tab leaves the active listing
  alone. Closing active chooses right neighbor, or left when last. Invalid ID
  and switching active ID are no-ops.
- Every tab owns its own bounded 64-location navigation history/cursor.
  Inactive tabs retain location metadata, not file listings or valid operation
  directories. Activate by refreshing the exact previously observed scope;
  an unplugged/replaced volume is unavailable rather than rebound by label.
  Trash and Computer stay logical contexts. Ancestor-row caches are discarded
  on tab switch rather than parking potentially obsolete rows.
- save_tab_ui(scroll, selected_raw_names) before switching; after the UI
  cancels old interactions, calls nav() and resets old selection, obtain
  restored_tab_ui() returning scroll and current raw selection IDs. Selection
  retains no live target from old tab: exact freshly observed Directory +
  Source comparison is required; max 64 captured IDs. New/replaced files and
  lost/rebound mounts are not selected. Virtual/trash selection is cleared
  conservatively; trash list is asynchronous. Clamp scroll in current Layout.
- Parent app owns the modality and worker boundaries. Block switch/close
  while mutation/copy/drag is unresolved; invalidate old transient previews,
  folder recovery, menus and watch generation via normal navigation hook.
  Storage search can obtain exact observed mount via current_volume() and
  listing directory via watch_dir(); go(parts) remains in that mount
  snapshot. Tabs are not restored across process restarts in this version.

## Folder view preferences

- FolderView { style: ViewStyle, icon_size: u16 }, default Grid / 64px.
  saved_folder_view() distinguishes explicit preference from default;
  folder_view() supplies default. set_folder_style(style) and
  set_folder_icon_size(size) update memory even if saving fails, return
  io::Result<()> for persistence; icon size clamped 32–128. Existing
  toggle_sort() persists folder sort, including direction.
- Home preferences are keyed by canonical browsing root + raw components
  (non-UTF-8, whitespace safe), not display text or row index. Computer and
  Trash have distinct durable keys. Volume preferences stay session-only,
  scoped to the exact previously observed mount incarnation (new/reconnected
  mount cannot inherit a stale preference by path or label). Preferences
  never authorize I/O.
- Under private $XDG_CONFIG_HOME/veyra-files/views.v1, or
  $HOME/.config/veyra-files/views.v1 when XDG path is absent. Absolute path,
  component-by-component O_NOFOLLOW, owning uid checks; private 0700 app
  folder and 0600 regular single-link data/lock files. Bounded format (96
  records on disk; raw-byte hex keys; 1 MiB maximum). An atomic sibling
  O_EXCL temp file, file sync, renameat and parent sync publish updates.
  Nonblocking lock and read/modify/write merge protect unrelated folder prefs
  across Files windows. Invalid/untrusted stores are refused; memory remains
  functional. No per-frame config reads and no host settings changes.
- UI should read saved style on navigation/activation, persist only explicit
  user mode changes, and choose appropriate display size (model does not alter
  geometry). Icon-size UI control is separate. The source also now reports
  verified folders in Trash using the agent's TrashEntry::is_folder() and
  known trash folder byte count.

## QA contract

Model tests cover independent navigation histories, stable tab IDs and bounds,
neighbor close, preserving only unchanged selected raw IDs, disappearing/replaced
volume, Trash scope, per-directory and root-separated preferences (including
non-UTF-8 raw names), private mode, concurrent merge, and symlink refusal.
Run cargo test -p veyra-files --offline --locked model:: -- --nocapture
after shared integration compiles. No physical disks or host files used.
