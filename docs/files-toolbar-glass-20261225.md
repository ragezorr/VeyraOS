# Files — Golden Gate toolbar optical pass (2026-12-25)

Reference: [Golden Gate Finder screenshots](https://512pixels.net/projects/aqua-screenshot-library/macos-27-golden-gate/), [Apple materials HIG](https://developer.apple.com/design/human-interface-guidelines/materials). The result is original Veyra raster optics, not a port of the Apple material or a claim of exact physical parity.

- The capsule renders a bounded snapshot of the already blurred pane. Analytic rounded shoulders bend the sample inward (up to ~4.9 logical px), with bilinear sampling, direction-dependent highlight/shade, theme-specific tint, and preserved focus rim. No external wallpaper sampling.
- Existing cached separable blur remains; transition from the quiet material to the actual scrolling content is continuous across the first 28 logical px of scroll, reversible, deterministic, without an extra animation timer.
- 70×35 navigation group, 140×35 mode group at 708 logical width / 152×35 at ≥890; compact standalone 35px search button at ≥708, expanding into the actual search input when activated. Existing preview/more functions retained. Ordinary title is text-only as in the reference, colored tag identity retained. Unsupported Apple-only actions not mocked.

## Verification
- Full workspace Rust tests: 855 passed, 25 ignored, 0 failed; offline workspace build and native DRM check passed; git diff --check clean.
- Optics unit tests at 1× and 2× in both themes: actual displaced colored stripe, stable repeated rendering, exact halfway pixel interpolation, unchanged cache and sticky header.
- Native test window: toolbar smoke light/dark, modal/search and file navigation smoke, view modes light/dark, visual fixture light/dark. Actual pointer input, screenshot comparison, settled raster, expanded/closed search and more, wide layout, no writes to fixture contents.
- Logs/screens: target/files-audit-20261225/toolbar-1798206107/ (native-final, view-modes, visual; test-final.log, files-smoke-final.log).
- New preview mapped at 708×413; active compositor PID 261428, Files PID 261476. Running Files SHA-256 185725bf6800ee0fabdd2d892bd651396d84730b18d114df50e5c2e12defe37d matched the build. No new ISO, no physical installation, no changes to Dock or Control Center.
