# Finder sidebar interaction parity

The behavior follows the macOS 27 Finder sidebar and appearance references:
[Customize sidebar](https://support.apple.com/en-qa/guide/mac-help/mchl83c9e8b8/mac),
[Show scroll bars](https://support.apple.com/en-ie/guide/mac-help/mchlp1225/27/mac/27),
and the Home Folder reference already saved as a development screenshot in
`target/files-audit-20261225/references/Home-Folder.png`.
macOS permits persistent scroll bars as a user preference; this implementation
uses the automatic-overlay mode rather than a permanently visible track.

- The thin overlay thumb is visible while scrolling, holds for 700 ms,
  then performs a 250 ms smoothstep opacity fade. Wakeups occur only during
  the fade at a 16 ms cadence, with no idle timeout. The thumb is a visual
  indicator, not a desktop-wide preference.
- Three native-style sections only: Favorites, Locations, Tags. Built-in
  shortcuts, custom pinned folders and saved smart searches share Favorites,
  with no artificial separate headings or permanent manager rows. Managers
  stay reachable by keyboard/context menus. Heading chevrons appear on hover
  or when collapsed. Collapsed rows cannot be hit and remaining sections reflow.
- Wheel/trackpad displacement scrolls the geometry continuously, cropping
  partial rows at the true 53 logical pixel titlebar and the bottom inset.
  Painting and hit-testing use the same clipped viewport; nothing scrolls on
  top of the fixed window controls. The clipped rail is seeded with its actual
  opaque background before native glyph rendering, preserving antialiasing.
- Existing pinned folder insertion gaps and drag/reorder are preserved when
  Favorites is expanded; collapsed or outside-viewport targets reject
  drops. A click on a tag or smart collection highlights that actual virtual
  sidebar item, not a fake Home selection. The main pane retains the real
  current collection title and appropriate empty/loading state.

## Verification

Four focused Rust tests pass, including exact clipped-vs-direct opaque raster
equivalence in light/dark at 1×/2×, visible partial row hit geometry, collapsed
group reflow and one hide timer (no idle timeout).

`tests/files_sidebar_parity_smoke.py` passed on private Xvfb :136 and :137,
both themes, including actual wheel input, painted scrollbar appearing and
disappearing while the row offset remains unchanged, titlebar clipping,
collapse/expand, and unchanged fixture files. Light/dark screenshots
`target/files-audit-20261225/sidebar-parity-1798203907/{light,dark}/`
were visually inspected for proper glyph antialiasing. No physical storage,
real user files, installed-system settings or ISO operations were used.

Previous eight-pin drag/drop regression also passed both themes (real insertion,
reordering, duplicate move, cancel, drag-scroll, actual restart, unchanged payload):
\`target/files-audit-20261225/sidebar-drag-regression-1798203966/\`.

## Follow-up: native Favorites structure and actual fade
User noted separate Pinned and Smart Folders headers are not native Finder. Apple's sidebar guide places user-added aliases in Favorites; saved Smart Folder searches can optionally be added to the sidebar. No separate default headings are required:
- https://support.apple.com/en-qa/guide/mac-help/mchl83c9e8b8/mac
- https://support.apple.com/en-lamr/guide/mac-help/mchlp2804/mac

Custom folder aliases and saved searches were moved into the single Favorites section; removed persistent management rows and extra headings. Existing managers remain accessible through Ctrl+Shift+B / Ctrl+Shift+S and their context/search actions. Locations and Tags follow Favorites. Collapsing Favorites hides built-ins, pins and saved search aliases; drag insertion gap exists even with zero pins.

Scrollbar: 700 ms hold after last wheel event, then 250 ms smoothstep opacity falloff, 16 ms tick only during fade, zero at endpoint. Real rounded alpha blend over the clipped rail; no idle timer. A new scroll interrupts fade and restores opacity. Workspace 851 tests passed, 25 ignored, no failures; native DRM check passed. Actual light/dark fade regression tested intermediate pixel/alpha steps, fully hidden endpoint and idle quiescence. Separate actual favorites regression passed both themes.

## Native structure refinement

All six targeted sidebar/merged-Favorites tests passed, including opaque-vs-clipped
glyph pixels, an actual intermediate-opacity scrollbar pixel, three-section
heading layout, saved-search positioning and zero-pin insertion gap. The real
native smoke passed both themes: scrollbar fade pixels, multiple alpha trace
steps, then no idle fade events, unchanged file fixture, and heading collapse.
Screenshots: `target/files-audit-20261225/sidebar-native-merged-1798204418/{light,dark}/`.
The eight-pin native drag regression passed both themes with the revised
Favorites geometry, including insertion when zero custom pins exist and
wheel during a held drag. `target/files-audit-20261225/sidebar-native-favorites-1798204455/{light,dark}/drag`.
