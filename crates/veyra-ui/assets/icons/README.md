# Shared Veyra icons

Original monochrome SVG masters for the native Settings / shell interface.
The artwork is editable SVG, not extracted macOS/SF Symbols files. The
existing, user-approved Veyra Wi-Fi and Search masters were copied unchanged
from the shell's menubar assets. The dynamic topbar battery and its charging
cutout remain the accepted original shell implementation.

Optical guidance follows released macOS 27.2–27.3 screenshots, including
Settings Displays and Control Center. This is original recreation of familiar
symbols, not a claim of pixel-identical Apple system glyphs. Shapes use
consistent rounded weights and deliberate negative space for small 13–20
logical-pixel sizes. The neutral 24×24 grid (Wi-Fi 18×14, Search 14×14, neutral
battery 24×14) is fitted to each component's measured optical bounds. Dark and
light ink colors/opacity are supplied by the caller, not encoded in bitmaps.

## Runtime

`veyra_ui::draw_icon(&mut pixmap, Icon::Wifi, logical_rect, [r,g,b,a], scale)`
preserves source aspect. Use `Painter::icon` when drawing an app window.
`draw_icon_stretched` is for an **existing measured non-uniform** glyph
geometry, such as the 14×10.7 logical Wi-Fi popup badge; prefer aspect-fit for
new uses. The old topbar renderer remains separate to avoid regressing its
approved geometry.

The asset set is compiled into the Rust binary via `include_str!`. A one-time
immutable cache parses this small trusted subset into native Tiny-Skia paths;
no SVG engine, filesystem read, font symbol fallback, or bitmap scaling occurs
per frame. The subset is SVG `path` with explicit absolute M/L/Q/C/Z commands,
`circle`, and `rect` with `rx`, plus fill, stroke-width, evenodd fill-rule, and
opacity. New asset changes must pass parser and raster tests. Do not add
external resources or arbitrary SVG markup/dependencies.

Wi-Fi low/medium use the same accepted master geometry with dim inactive
bands. Use those only with actual reported signal information. The neutral
battery/speaker symbols do not infer hardware state.

## Checks

- `cargo test -p veyra-ui --locked --offline icons::tests`
- Every master parses once and caches its native geometry; actual 1× and 2×
  raster samples at 13, 20, and 24 logical units verify antialiasing, tint,
  non-empty coverage, maximum opacity, and bounded output.
- Explicit native sheets: set `VEYRA_ICON_SHEET_DIR` to an existing temporary
  output directory and run
  `cargo test -p veyra-ui --locked --offline icons::tests::render_native_glyph_sheets -- --ignored --nocapture`.
  Sheets render directly at buffer resolution in both themes, never upscale
  1× source images.
