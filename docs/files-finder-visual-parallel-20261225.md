# Files visual refinement, lane 4a — 2026-12-25

Code ownership: Files `view.rs`, `icons.rs`, new opt-in exact role lookup
`veyra_ui::file_art::native_known_folder_role` (approved narrowly scoped API),
and dedicated test. The existing shared `known_folder_role` / Colloid gate
and art pack behavior were not changed. No Dock, Control Center, global
menus, session code, ISO, USB/media write, push or host display launch.

## Changes

- Icon/List/Column/Gallery controls now have canonical left-to-right order.
  Four directly accessible at pane width ≥500 logical pixels; narrow
  windows retain Grid/List plus More (Column/Gallery/Preview); search
  narrows instead of covering navigation. Storage controls remain intact.
- Locations and Trash grouped immediately beneath Favorites; neutral icons.
- Larger icon grid on comfortable widths, with 5 columns in the 708-pixel
  default and 6 columns at the 1000-pixel maximized width. No changed
  cell geometry at the 708-pixel default. Folder glyphs are original Veyra
  drawing paths, not copied Apple art. Only actual verified XDG roles get
  the special overlay (no filename heuristic). Generic icons unchanged.
- Gallery has a responsive metadata side panel with actual selected name,
  kind, size and modification date; bounded selected preview and scrolling
  thumbnail strip. No fabricated dimensions/creation date/permissions/tags.
- Tab strip appears only with ≥2 real model tabs; shared paint/hit geometry,
  active/hover/close state and plus. Narrow visible slice always includes
  active tab; keyboard navigation reaches offscreen tabs. Single tab keeps
  old layout. All four modes respect the new 28-unit strip.

## Reference measurements and remaining deltas

Measured desktop folder raster bounding box at 1× via FFmpeg raw RGB:
blue condition B−R>50, G−R>20, B>130 within the Desktop folder image.
Fixture contents differ (baseline seven ordinary directories, new
fixture eight exact standard XDG roles plus PNG/text). No claim of
pixel-identical match.

| Metric | Prior Veyra default | New Veyra default | Genuine reference |
| --- | --- | --- | --- |
| Window width | 708 | 708 | 897 |
| Sidebar width / share | 148 / 20.9% | 148 / 20.9% | 152 / 16.9% |
| Direct mode controls | 2, List/Grid | 4, Grid/List/Column/Gallery | 4 |
| Desktop icon raster bbox | 60×42 | 69×50 (+15% width, +19% height) | 114×91 |
| Locations heading center Y (screen) | ~278 | ~218 (60 px closer) | different sidebar content |
| Trash center Y (no storage, screen) | ~301 | ~241 (60 px closer) | different sidebar content |
| Gallery side metadata | absent | 148 wide at 708 (26.4% content); 195 at 1000 (23.5%) | ~150, 24% content |
| Tab strip | absent | 28 px, multiple tabs only | ~27 px |

Wide Veyra 1000×578: rail 170 (17%), Desktop blue raster 76×55 px;
still smaller/denser than macOS 897-wide home folder reference (4 columns,
pitch ≈176). Unlike reference, no fake AirDrop/iCloud/Tags, color-label
metadata, or sharing information. Gallery includes actual modification
date and file size, but not richer reference metadata or fake Quick
Actions. Native sidebar architecture and custom icon silhouette differ.
These are incremental improvements, not 1:1 parity.

## Test and visual evidence

- Initial Files full crate snapshot: 188 passed, 3 ignored. With concurrent
  work there was a later unrelated folder-preferences lock failure
  (EWOULDBLOCK); root/nav lane notified. The final narrow visual tests
  were 25 passed plus new explicit DPR test, all zero failures.
- Shared UI 72 passed / 5 ignored, original gated APIs preserved.
- Render checks: 1× and 2×, dark/light, native role artwork distinct,
  alpha silhouette unchanged, tab and gallery panel sampled expected
  palette pixels; shared hit geometry and scroll, 10 toolbar widths,
  all four modes, active tab visible.
- Isolated actual nested Wayland clients using Xvfb :96 (1000×670 1×)
  passed both themes, preserved the explicit fixture content, 4 direct
  controls, selected real 160×84 PNG (size 278 B), metadata, plus and
  Ctrl+T/Ctrl+W. No real user filesystem included.
  See `tests/finder_visual_parallel_smoke.py`.
- Local evidence: `target/finder-visual-20261225/native-role/{light,dark}/`
  (home, home-wide, list, gallery, tabs, tabs-three PNG plus logs),
  `before-after-light.png`, `before-after-dark.png`, `view-role.log`,
  `ui-role.log`, `dpr.log`, `native-role.log`.
  Baselines: `target/files-audit-20261225/{light,dark}-home.png`.
  Genuine references: `target/files-audit-20261225/references/`
  Home-Folder and Gallery PNGs.
- Actual native 2× screenshot not performed in this lane; 2× verified
  through production renderer tests, not hand-made mockups.

The default 708×413 logical client, old origin (30,34):
Grid/List/Column/Gallery toolbar centers x=328/356/384/412, global
358/386/414/442; Preview 452, More 489, Search 560 (global 482/519/590).
All toolbar input y=27/global61. Non-storage Trash center y207/global241;
with storage Computer y207/global241 and Trash y232/global266. Favorites
unchanged. Tab content starts +28 when visible.
