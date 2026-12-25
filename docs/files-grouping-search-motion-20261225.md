# Finder: native grouping and animated search (25 December 2026)

Reference: [Apple macOS 27 Finder sort and arrange](https://support.apple.com/en-ke/guide/mac-help/mchlp1745/mac), [Golden Gate screenshots](https://512pixels.net/projects/aqua-screenshot-library/macos-27-golden-gate/). No unsupported Apple-only services or toolbar customization.

## Grouping
- Separate Group and Sort sections in the toolbar menu; actual grouping by name, kind, modification date and byte size, or None. Observed metadata is bucketed once on listing/sort/group changes; stable intra-section sort, local calendar dates, explicit unknown buckets. A header has no file identity or mutation authority.
- Real section headings and shared paint/hit geometry for Grid, List, Column and Gallery. Gallery horizontal headings follow the filmstrip, Column headings apply to the active column; ancestor navigation remains operational. Filtered views derive ranges from cached grouped entries. Per-folder private preferences round-trip with the old preference format; tabs and virtual collections retain location-specific state. No real file moves or changes.
- Group glyph aligns with the toolbar style.

## Animated search
- 180ms smoothstep on a 16ms bounded tick with interruption/reversal from the last rendered position, no wake at rest. Search and neighbor buttons share input and paint positions, compact-width overflow retains actions. Ctrl+F, query typing while moving, Escape/repeated Escape, and the existing reduced-motion override are supported. At narrow fixed-width endpoints and reduced-motion mode no extra frames are scheduled.
- Actual 9 intermediate steps plus endpoint in both themes at normal width; 708 and 1000 logical widths; reduced motion snaps to endpoints. No idle motion trace.

## Acceptance
- 869 Rust tests passed, 25 ignored, zero failures; offline workspace build, native DRM compile, git diff --check passed.
- Native Xvfb: grouped search + exact original image Quick Look in both themes (Grid/List, no file modifications); grouped Column and Gallery with real headers, actual image preview, horizontal scroll and persisted per-folder grouping after restart in light/dark.
- Native animation both themes and reduced-motion scene; native toolbar actions, views, tabs, and Files/Dock launch smoke passed, including earlier tag behavior. No ISO, GitHub push, Dock, Control Center, actual filesystem mutation, or toolbar customization.
- Evidence: target/files-audit-20261225/group-search-1798207265/combined-final/ and regression logs; target/files-audit-20261225/search-motion-1798207326/native/; target/files-audit-20261225/grouped-modes-1798207532/.
- Fresh active preview mapped at 708×413 (user subsequently maximized it); compositor PID 282820, Files PID 282842, current binary SHA-256 fbba9ad716f025af010744c86dc73d1c844d2edd3b53e079371cddbc744e9ccf matched process. User interaction in the live preview also generated real search motion frames through the settled endpoint.
