# Finder context discoverability (25 December)

Scope: Files/Finder context menu only. No system topbar, Dock, Control Center, ISO or host-disk changes.

## Real actions and geometry
All old rows retain their tested offsets and semantics. UI uses same locally filtered glass background, adaptive rim/shadow, 184 logical pixels width, 22px row pills, 7px viewport clamp. New menu dimensions fit the actual application minimum 380×230, including all appended rows (max height 191). No offscreen truncation at supported sizes.

| Kind | Rows appended | Total height |
|---|---|---|
| File | Tags (center 166) | 182 |
| Folder | Move to Trash (113), Tags (144), Favorites (166) | 182 |
| Blank grid/list | Advanced recursive search (175) | 191 |
| Trash blank grid/list | Clear Trash with confirmation (100) | 116 |
| Trash entry | unchanged Restore | 32 |

Batch Rename uses the existing Rename row; its multi-selection title becomes “Переименовать…”. The row is enabled only if the app verifies a valid 2–64-entry selection and worker/scope availability. No direct deletion from the menu; Empty Trash opens its independent explicit snapshot-confirmation workflow. The existing quick folder filter remains distinct from Advanced Search.

## App contract
`FileContext`, `FileContextMenuRights`, `FileContextMenuPaint` have five independent fields (all are observed capability flags, not mere presentation):
- `batch_rename_enabled`: multi Rename
- `recursive_search_enabled`: current scoped recursive search
- `empty_trash_enabled`: nonempty validated Trash snapshot, idle mutation state
- `tags_enabled`: single observed file/folder and a safe tag operation
- `favorite_enabled`: single observed folder and safe favorites operation

`trash_enabled` already gates single-folder Trash. Multi-folder Trash remains disabled. The renderer and hit-test use the same predicate, including forced hover on disabled rows. App dispatch must revalidate current selection/scope and open the existing worker-backed workflows; rendering identifiers alone cannot mutate files.

## Verification
- `cargo test -p veyra-shell --offline --locked file_menu::`: 18 passed, 0 failed.
- New isolated renderer test validates all added rows and actual label width, denied hits and forced-hover equality, enabled hover pixel changes, minimum client clamp, light/dark at 1×/2×, and rejects multi-folder Trash, Tags and Favorites.
- Updated legacy context, Trash and batch-copy smoke dimensions without moving existing row offsets or weakening mutation/clipboard checks. Existing folder guard now verifies the supported row hover and unchanged fixture.
- `file_trash_folder_empty_smoke.py --context` and `files_context_discoverability_smoke.py` are native GUI entrypoint tests with only disposable HOME/XDG fixtures; execute after integrated binary is built.

### Native test result
After integrated workspace build, dedicated Xvfb :118/:119 passed both themes:
- Click actual folder and file Tags rows and folder Favorites row; modal opens; Escape changes no file.
- Click Advanced Search in blank area, query "needle", one nested match shown; actual trace verifies scope.
- Select two regular files, click Rename from the file context, real modal opens; Escape preserves content, inode and permissions.
- Click folder Trash, restore via context, then re-trash via context; Empty Trash context opens the explicit confirmation, cancellation preserves the original folder and record, confirmation removes only the validated snapshot. Foreign and post-confirmation unknown payloads and symlink remain untouched.

Evidence: `target/files-audit-20261225/context-actions-retry-1798199580/{light,dark}` (12 screenshots + four result logs). First input attempt used a generic key helper unable to type a literal hyphen; it was corrected to the precise single match query "needle". No application correction was needed.

Legacy native regressions on final expanded menu geometry: file_context_smoke.py and file_trash_smoke.py both PASS light and dark (4 scenarios), logs target/files-audit-20261225/context-old-regression-1798199622/.
