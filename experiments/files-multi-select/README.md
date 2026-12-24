# Files: isolated multi-selection model

This experiment is an independent Cargo workspace with no dependencies and is
not linked to Veyra. From here: `cargo test --offline --locked`.

## Contract and prospective integration

- Model one directory at a time, using `Entry.key` (raw `OsString`) rather than
  the lossy display name or a filtered index. Clear on every directory-context
  change (including history/sidebar navigation). Within one directory, reconcile
  after refresh/filter/sort. Dropped hidden items do not revive on clearing a filter;
  key matching is not inode or replacement detection. Clear on directory/source
  invalidation, use existing verified operation handles rather than key-based I/O.
- In Files, map the pointer hit through `visible()` into a raw key at dispatch
  time, then give the model that same full logical visual order. A scrolled-out
  row is still in the order; a filtered-out entry is not. Grid range uses
  row-major order (not a rectangle) even on resize. List range uses row order.
  Both endpoints are included. Sorting preserves membership by key while changing
  the order used by the next Shift action.
- Plain click selects only its target, Ctrl or Super flips membership, Shift
  replaces with the anchor range, Ctrl/Super+Shift adds the full range. The last
  unshifted click establishes the anchor even if it removes that item's
  membership. When the anchor disappears, Shift starts at the clicked item.
  Lead is the most recent valid click, independent of selection membership.
- In the renderer, derive per-item selection from membership and use the existing
  focused/unfocused selection appearance in both themes. Do not change toolbar,
  focus traversal, Tab routing, or shortcuts. Plain arrows may resolve from the
  visible lead and collapse to a single item, preserving existing grid/list
  offsets; no new Shift-arrow or Select All bindings in the first integration.
  Do not treat modifier-click as a double click or auto-open/rename.
- For context menus prefer preserving a group when right-clicking a member;
  right-clicking an outside entry may select it alone. Invalidate menu snapshots
  whenever membership or view context changes. At rendering and dispatch,
  disable any selection-based command unless exactly one current verified target
  exists: preview, open, double-click activation for groups, rename, copy,
  cut/move, trash, delete, and any later batch operations. Never silently run a
  group action on its lead. Independent navigation remains available; paste must
  still use its existing verified clipboard/directory scope, never the group.
- Before integration is accepted, verify with scratch fixtures and an isolated
  window: pointer modifier delivery, focused/inactive highlights in Grid and List
  side-by-side with V41 in both themes, filter/sort/resize, context-menu
  suppression, and command guards even when invoked by shortcuts or a stale
  menu. Unit tests here do not exercise the compositor or renderer and establish
  no visual equivalence. Modifier semantics are a design proposal until
  verified against the approved interaction reference.
