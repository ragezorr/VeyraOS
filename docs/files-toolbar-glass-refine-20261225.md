# Finder toolbar: second Golden Gate pass, 25 December 2026

Reference: [macOS 27 Golden Gate Finder frames](https://512pixels.net/projects/aqua-screenshot-library/macos-27-golden-gate/) and [Apple Finder sort/arrange](https://support.apple.com/en-ke/guide/mac-help/mchlp1745/mac). Original Veyra design; no claim of 1:1 Apple implementation. Golden Gate reference light screenshot is measured; dark is a restrained theme adaptation, not a pixel-perfect dark reference match.

## Optics and layout

Measured unobstructed nav capsule profile in same-scale 1× captures. Example upper interior luma reference 249, prior 254, new 249; near lower inside edge reference 252, prior 247, new 250. Lower outer line reference 250, prior 240, new 244. Reduced heavy bevel/metallic sheen, retained real inward backdrop refraction, quantized antialiasing, feathered shadows and dark-theme contrast.
- 19px normalized glyph viewports, consistently scaled vector outlines for all four view types and search; thin dividers between unselected view segments.
- Actual Sort action in separate capsule (name, modified, kind, size; active key and direction, click/keyboard; existing persisted Browser sort).
- Actual Tag action alongside Preview and More (existing exact-identity selection editor; right-click colors still available). Unsupported Apple group/share services are not represented as working actions.
- Sort/More menus now use same Files context-menu regional blur with separate cache, translucent coat and soft shadow. Overflow actions remain reachable in smaller windows, including 230px height.
- No new ISO, Dock, Control Center, system credentials, or physical storage changes.

## Verification

858 Rust tests passed, 25 ignored, zero failures; workspace build, native DRM compile and git diff --check passed. Native toolbar light/dark with sort by pointer/keyboard, real tag assignment/removal, compact/expanded search, scroll glass and cache/sticky header, wide window, unchanged fixture; Files Dock launcher/action smoke, view modes and visual fixture light/dark. All seven graphical scenarios passed. Local screenshot/log set: target/files-audit-20261225/toolbar-refine-1798206532/native-final and sibling *-final.log files.

Fresh running test window compositor PID 274219, Files PID 274240, startup mapped 708×413; active XWayland window verified. Files checksum 33f39bd316d1869ecfb5ef86d4686b1e839083ef1af37facfc25ce885deddf9a matched target build.
