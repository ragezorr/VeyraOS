# Files / Finder: parallel development wave (2026-12-25)

The user explicitly requested splitting the remaining work across subagents.
Baseline: stage 2a, 739 Rust workspace tests passed; native DRM checked; copy
between distinct scratch filesystems verified, latest nested preview launched.
Current native media writes are constrained to explicitly writable authorized
USB scopes. Real physical disk and ISO acceptance remain deferred.

## Parallel implementation lanes
| Lane | Ownership | Deliverable and acceptance |
| --- | --- | --- |
| 2b: move and recovery | volume_transfer.rs, own new volume_move module | Durable copy/verification, exact source, reversible quarantine, no removal on ambiguity. Initially regular files; folder move only with proved crash/recovery semantics. |
| 2c: Trash | trash.rs, own nested modules | Folder trash/restore with exact provenance, bounded confirmed empty action; no unknown record removal. Per-volume backend when scope/fs guarantees are proved. |
| 3a: tabs and preferences | model.rs, own preference module | Stable per-tab navigation and history, refresh on switch, max bounded, last tab cannot close. Atomic private per-folder view prefs; no old Source reused. |
| 3b: recursive search | new recursive_search.rs | Cancellable background name/filter search, real raw paths and metadata, no link or mount-crossing escape, bounded work and partial-result notice. |
| 3c: properties and mass rename | new file_info.rs, batch_rename.rs | Exact metadata and bounded totals; rename preview and validated no-overwrite execution; report partial/conflict outcome. |
| 4a: Finder visual pass | view.rs and Files icons | Canonical view mode order, adaptive toolbar, sidebar density, special-folder glyphs, tab strip and gallery information pane; compare genuine macOS 27 references in both themes and scales. |

## Root integration / QA (ordered gates, not independent source rewrites)
1. Merge and validate model + UI contracts, keyboard and pointer paths.
2. Connect the new move backend only after safety gate: durably verified copy and
   exact source quarantine/recovery under real scratch filesystem interruption
   tests; do not enable folder Cut if unsupported. Keep copy and move outcomes
   distinct and consume clipboard only for a confirmed full move.
3. Wire confirmed Trash operations; unknown entries, outside scope, unsafe media
   and failed operations remain preserved.
4. Connect tabs, preference persistence, search and metadata; new results must
   never grant new file mutation rights. Saved preferences are private.
5. Integrate layout only after old interactions redesigned; update tests to use
   the new measured hit geometry; keep single-tab/default behavior intact where
   appropriate.
6. Run Rust workspace, native DRM compile, installer unit regression where
   relevant; run isolated authenticated client tests sequentially (parallel
   xvfb-run auto display selection previously collided). Actual nested preview
   with exact new binary verified; user receives phase-by-phase outcomes.
7. Further stages: per-volume Trash when proved, robust folder move and crash
   recovery/partial undo, path navigation/custom favorites/Recents/hidden
   items and safe symlinks, tags/saved searches, full asynchronous streaming
   directories, archive/media and permissions parity, final visual/performance
   checks. Preserve documented existing functionality.

## Boundaries
No ISO build, GitHub push/CI, USB or physical disk write, actual host power
operation, Dock/Control Center changes or full USB-to-first-boot acceptance
until user authorizes. All operations use disposable fixtures; no unreported
tests on private user data. Agents use disjoint file ownership, no reset,
checkout, whole-workspace formatting or shared artifact overwrite.

## Integration outcome (25 December)
All six implemented lanes built together. Workspace tests: **790 passed, 0 failed, 24 ignored**. Offline locked workspace build and native-DRM feature check succeeded. The six distinct native nested GUI scripts passed both light and dark using disposable fixtures:
- `files_volume_move_smoke.py`: real different scratch filesystems, regular-file moves; source policies, conflicts, bytes/mode/mtime.
- `file_trash_folder_empty_smoke.py`: directory restore, cancellation, confirmed snapshot purge; preserve unknown and new records.
- `files_tabs_live_smoke.py`: independent history, identity, selection and persisted view after restart.
- `files_recursive_search_ui_smoke.py`: nested search, stale query invalidation and exact reveal.
- `files_properties_batch_ui_smoke.py`: real metadata and preview/apply, preserve inode and payload, conflict.
- `finder_visual_parallel_smoke.py`: toolbar, folder role art, gallery and tabs; separate renderer DPR coverage.

Also reran both themes for the existing view-mode, removable-device fixture, cross-volume copy, and grouped Trash scenarios. The first old storage UI run failed at Xvfb event-loop startup before reaching the app; a fresh display :114 passed both themes. Total: 22 GUI theme scenarios passed. Physical USB/DRM output and installed boot acceptance were not attempted. No ISO build, GitHub push, or host disk operation was started.

Limits retained: regular files only for cross-volume move; Trash limited to scoped home, single folder at a time; external volume Trash not enabled; search UI has name/type/minimum size while date/max/hidden are backend-only; tab session and icon-size UI are future work. Current shortcuts: Ctrl+T, Ctrl+Tab, Ctrl+W; Ctrl+Shift+F; Ctrl+I; F2 multi-selection; Delete single selection; Ctrl+Shift+Delete in Trash with explicit confirmation; Ctrl+X/Ctrl+V or Ctrl+Shift+V for scoped transfer. Dock and Control Center were not changed in these lanes.

Fresh host preview: active compositor PID 181632, Files PID 181650; desktop 1000×670 and client 708×413 mapped. Nested XWayland preview uses isolated fixture home and storage, not physical disks.
