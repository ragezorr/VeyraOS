# Files: Finder interaction pass (2026-12-24)

Reference behavior: Apple's macOS 27 [Quick Look](https://support.apple.com/en-gb/guide/mac-help/mh14119/27/mac/27),
[sorting](https://support.apple.com/en-mz/guide/mac-help/-mchlp1745/mac), and
[view options](https://support.apple.com/en-euro/guide/mac-help/mchldaafb302/mac).

- List column headers sort by name, modification time, kind or size; repeated
  clicks reverse direction. Active direction is drawn in the same layout
  rectangles used for hit testing. Compact layouts retain their existing
  visible columns. Sort preferences are directory-local during the current
  Files process, not stored on disk yet. Folder-first name order is retained.
- Real date labels use the observed file metadata, local calendar date
  (DD.MM.YYYY); the comparator uses seconds/nanoseconds. Byte sizes are
  ordered by raw bytes, not displayed strings. Unavailable metadata sorts last.
- Grid and list continue to share the selected raw entry IDs, including
  after sorting. Ctrl/Super+A selects visible entries; Shift+arrows extend the
  selection in visual order. Arrow navigation reveals offscreen rows.
- Quick Look supports selected groups; the last selected member is shown first,
  with left/right arrows and clickable header navigation. Space/Escape dismiss
  the preview without changing selection. Group preview is read-only; the
  single-file-only archive extraction guard remains, and the extraction
  button is hidden for a group. Async preview generations still reject
  stale results; list mutation closes stale indexed panels.
- No compositor or Dock code changed. No new decoder or network access.
  Existing Quick Look format coverage remains PNG/JPEG, supported text,
  safe ZIP listing and metadata fallback for other types. Full PDF/video
  Quick Look, column/gallery views, drag-and-drop and durable folder view
  preferences remain future work.

QA: workspace tests (638 passed, 22 skipped/ignored by existing configuration);
isolated Xvfb Finder-focused tests on temporary files, both themes.
