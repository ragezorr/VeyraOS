# Files: native desktop roadmap (2026-12-25)

Source of truth: current Finder-inspired app, actual macOS 27 screenshots
(https://512pixels.net/projects/aqua-screenshot-library/macos-27-golden-gate/)
and Apple Finder user guide. Preserve all tested file safety guarantees.
Do not build or publish an ISO, write any USB, change host OS services,
Dock or Control Center on these stages.

## 1. Reliable directory browsing
- 1a: event-driven updates of the actual displayed directory, safe manual
  refresh, selection/preview safety after external replacement, larger
  bounded directory listings with an explicit overflow notice.
- 1b: model logical home vs filesystem vs mounted volumes independently;
  explicit navigation to each authorized location, no implicit root escalation.
  In nested demo continue confining the fixture. Real Linux session should
  enumerate mounted volumes with identity, expose filesystem navigation
  and actual permissions. Use a system service only for user-authorized
  mount/eject; never silently mount, format or unmount. Reject special
  kernel paths and stale volume identities. Hidden files and links require
  clear semantics, never expose private transaction files as user targets.
- 1c: large directory asynchronous/indexed enumeration and display,
  bounded work per frame, cancellable generation-based navigation; no
  silently missing entries. Read-only system/volume browsing and unmounted
  device display before enabling writes across devices.

Acceptance: directories with >2048 entries, external creation/delete/rename/
metadata changes, selection/preview identity, navigation with pending
updates, replaced directory, both themes; physical device mount/eject
only with later explicit safe fixture or hardware approval.

## 2. Complete file operations
- Same-filesystem no-replace rename, keep existing worker stamps and journal.
- Cross-device copy then verify/publish then delete exact source only after
  confirmed copy; interruption, full disk, unplug, collisions and cancel
  must not destroy data. Streaming progress for large/mixed folder groups.
- Reversible folder trash, per-volume freedesktop Trash, restore/empty
  confirmations, undo log (no accidental overwrite or permanent deletion).
- Safe symlink object operations (not recursive following), hardlink
  semantics, permissions and archive handling. Tests use only fixtures.

## 3. Navigation and organization
- Real tabs with independent navigation/selection/sort, configurable
  favorites, Recents and full-path/breadcrumb navigation.
- Cancellable scoped recursive search, filters, tags and saved searches.
- Real Get Info, batch rename preview/collisions, default app selection.
- Persist per-folder view/sort/size and keyboard support, no mutations from
  merely viewing an item.

## 4. Finder visual parity
- Compact adaptive toolbar, Mac order of four view modes, sidebar groups,
  distinct special-folder symbols, resizable icon grid/spacing.
- Gallery metadata panel, independently scrollable columns, separate Quick Look.
- Both themes, 1x/2x screenshots, measured geometry (not assumed screenshot DPR),
  smooth resizing/scroll with multiple windows and realistic directories.
- Preserve existing visual Dock icons/cloud and Control Center. No fake
  entries for macOS-exclusive services.

Each phase has source review, Rust tests, isolated real Wayland client smoke
tests and documented limits; no physical installation acceptance yet.

## Stage 1a delivered, 2026-12-25
- Inotify uses a verified directory descriptor; changes coalesced at 120 ms,
  no periodic idle timer. Navigation discards old watch events, an initial
  rescan closes the registration gap. Mutations, press/drag, clipboard read,
  inline editor and context menu defer refresh. F5 manually retries unavailable
  directories. No system service or elevated file manager.
- Exact unchanged source stamps preserve selection and remap Quick Look;
  replacement, deletion or changed source closes stale selection/preview.
  Existing transactional operations and hidden journals are untouched.
- Display up to 16,384 entries and scan up to 65,536 raw names with an explicit
  incomplete-list warning, rather than silently truncating at 2,048. A
  3,100-file fixture and synthetic small-limit overflow checks passed.
  Enumeration is still synchronous and bounded; incremental large-directory
  support, hidden entries/links and volumes are the next stage. System scope
  has not been expanded yet.
- 725 workspace Rust tests passed, 22 existing ignored, native DRM compile
  passed. Fresh real client smoke in light/dark confirmed external create,
  rename, delete, replacement, preview identity, scope switch, current-folder
  disappearance and F5 recovery. Both themes also passed inline mutation,
  copy/paste, trash/restore, cross-window drag, list and column/gallery smoke.
  Two older smoke tests initially clicked before first-map reveal completed;
  their harness now waits for the actual animation settlement. No production
  hit-testing change was made to make a test pass.
- New nested desktop and Files window mapped using current binaries, private
  temporary profile and synthetic 3,100-file test directory. No native ISO
  or physical drive operations were performed.

## Stage 1b delivered, 2026-12-25
- Files > Компьютер: independent volume locations with their own history and
  safe return to Home. On the immutable root-installed native executable,
  with a verified local account marker, enumerate actual /proc/self/mountinfo
  system/data volume records, supported local filesystem types and sizes.
  Unmounted filesystem-bearing block devices are listed when metadata is
  present in sysfs and the udev database. No raw device data is read. No
  mount/lazy-unmount/format, authentication or privilege elevation is invoked.
- Explicit release-stage limit: all non-home locations are read-only. Existing
  home mutations/Trash are still scoped to home. System paths /dev, /proc,
  /sys, /run, /boot and /efi are not traversed from the system root; mounted
  data volumes are separate locations. No cross-mount or symlink descent,
  and no replacement-at-same-path retargeting.
- Pinned absolute paths, openat2 component resolution and STATX_MNT_ID_UNIQUE
  plus device/inode checks before/after listing and read-only Quick Look.
  Hidden files, links, special nodes are excluded, and only bounded text
  and PNG/JPEG previews are enabled outside home (larger files and other
  formats fall back to metadata/unavailable). Other apps are deliberately
  not launched for read-only volumes yet. The normal document opening and
  media behavior in home are unchanged.
- A lightweight inventory check every two seconds occurs only while a
  storage view is visible/interactive. Inotify continues watching the
  exact displayed directory. Lost/replaced mount is displayed as unavailable,
  not empty, and must be selected afresh after reconnect.
- Developer preview enables **explicitly labeled test volumes** only within
  a private HOME fixture. Native mode remains off in normal windowed demos.
  Actual kernel mountinfo/root identity and pseudo-path refusal tested on
  the development Linux environment. Real client tests both themes:
  fixture directory browsing, bounded Quick Look, refused rename, Home/back,
  external updates, removal/replacement and new volume appearance.
  Prior directory refresh regression both themes passed too. 729 Rust tests
  (22 pre-existing ignored); native DRM compile passed. Actual new nested
  compositor and running Files binary hash verified. Physical USB hardware,
  native root-installed session, mount/eject and cross-device writes still
  need their next stages; no ISO/USB or current host data touched.

## Stage 1c: removable USB control, 2026-12-25
- Files > Компьютер: selected removable USB has Отключить when mounted;
  when unmounted, Подключить and Извлечь. The system volume has no controls.
  The UI waits for the separate worker, blocks duplicate requests and the
  graceful session-quit protocol during the request. Mount/eject affects a
  real device only in an immutable native Veyra session with the verified
  local account, active non-remote logind session and root-owned UDisks2
  connection. The developer preview uses private, marked fixture volumes
  only; marker changes never delete their fixture files.
- Native control revalidates USB kernel ancestry, physical device number,
  disk sequence, sysfs path, all partition members, holders, swaps, fstab
  references and mount paths. System/boot/live media, non-USB, ignored,
  crypt-backed, system-classified, other-user mounts, nested mounts and
  changed/replaced objects are refused. PowerOff requires all partitions
  unmounted, a single physical USB disk, no sibling drive with same group,
  and UDisks CanPowerOff. No force, format, sudo or policy bypass.
- Typed local D-Bus ObjectManager snapshot and a fresh policy/identity check
  precede exactly one UDisks2 Filesystem.Mount/Unmount or Drive.PowerOff.
  Noninteractive authorization and existing upstream polkit rules. Mount
  requests ro,nosuid,nodev,noexec and filesystem-specific no-replay options
  for ext3/4, XFS, Btrfs and F2FS. If refused, no weaker automatic retry.
  Physical filesystem-driver behavior and package allowlist still require
  native testing; read-only is a requested and independently checked mount
  state, not a claim of forensic write-blocking on all media. No force or
  target substitution. Results verify kernel mount records or device loss,
  unresolved results say verification required.
- Add Arch udisks2 to the future Live and installed payload package lists and
  start the daemon in both installed login paths. No ISO built or host
  packages/services changed.
- 735 Rust workspace tests passed (22 existing ignored), 17 installer worker
  Python tests passed, native DRM compile and build-script syntax passed.
  Real UI fixture cycle in both themes: system controls absent, mount,
  unmount, explicit eject, all source fixture bytes preserved. Storage-view
  regression in both themes. Typed D-Bus options and snapshot serialization
  tested on an isolated socket, with synthetic protected/sibling-device
  policy cases. Physical USB service execution is deliberately unverified
  until a native VM/physical target is authorized.
- Actual new nested preview launched with unmounted test USB and protected
  test system disk, exact Files binary verified.
- References: https://storaged.org/doc/udisks2-api/latest/gdbus-org.freedesktop.UDisks2.Drive.html
  https://storaged.org/doc/udisks2-api/latest/udisks-polkit-actions.html
  https://storaged.org/doc/udisks2-api/latest/mount_options.html
  https://archlinux.org/packages/extra/x86_64/udisks2/
- Next: transactional cross-filesystem copy/verification and move/delete
  only after confirmed publish, interruption/collision handling, per-volume
  trash. Native file writes stay disabled until that stage.

## Stage 2a: transactional cross-volume copying (2026-12-25)
- Separate explicit USB control "Для записи" requests rw,nosuid,nodev,noexec,
  validates actual mount flags, same native removable-device protections.
  "Подключить" remains the safe RO default. Only eligible user-private USB
  mounts are external transfer destinations; system/other mounted volumes
  remain protected. Debug preview operates only on labeled private fixtures.
- Files Ctrl+C / Ctrl+V and storage copy/paste buttons transfer selected
  ordinary files or entire folder trees between home and authorized USB
  locations (one Files window). A staged copy uses bounded memory and raw
  filename components under pinned directory FDs. No symlink/special-node
  following, cross-mount descendant walking or copying transaction artifacts.
  Up to 64 selected top-level items; per tree 65,536 nodes and depth 48.
  No former 256 MiB aggregate byte cap on this transfer engine. Ordinary home
  behavior remains unchanged.
- Source/destination directory and unique mount incarnation rechecked before
  publication. Every staged file is streamed, flushed and reread for SHA-256;
  source and staging tree versions/membership verified. Atomic
  RENAME_NOREPLACE publishes each complete top-level object. Existing names
  never overwritten. If filesystem does not support required primitive,
  fail closed. Destination parent is synchronized; uncertain durability says
  verification required. Source always preserved, including cancellation,
  replacement, write refusal, collision, unplug/errors. Group may stop after
  a committed subset; counts are displayed. Esc cancels before publication.
- Normal failure removes only our still-matching private stage entries; unknown
  or crash-interrupted hidden stages are not automatically deleted. Recovery
  of those stages and preserving filesystem-specific ownership/timestamps
  deserve a separate follow-up. New files use private mode where supported.
  This is verified filesystem readback, not a physical USB power-loss guarantee.
- Cross-volume Cut/Move remains blocked deliberately until a separate
  copy-then-verified-source-removal transaction and recovery procedure are
  implemented. No source deletion is attempted by the copy engine.
- 739 Rust workspace tests passed (22 historical ignored plus 1 explicit large
  manual test). Separate 269,484,049-byte file copy/hash-readback passed in
  4.13 seconds on disposable local scratch, not a physical USB benchmark.
  Distinct tmpfs mounts exercised with real different device IDs and actual
  GUI keyboard/buttons in both themes: writable selection, mixed file/folder
  copy, identical SHA-256, existing-name refusal, USB->home, refusal to move,
  refusal on read-only target. Unit checks confirmed stale destination,
  source modification, cancellation, symlink refusal and real permissions
  refusal; error mapping handles ENOSPC/EDQUOT without filling host disk.
  Native DRM check passed. Updated actual Files binary mapped with a private
  working-home fixture and separate tmpfs USB fixture (distinct device IDs).
  Physical USB/exFAT/NTFS and native installed runtime remain unverified;
  no new ISO, no physical drive writes.
- Next stage: safe move only after durable verified destination, with exact
  source identity, interruption recovery and no accidental removal; then
  per-volume Trash and space-aware conflict handling.
