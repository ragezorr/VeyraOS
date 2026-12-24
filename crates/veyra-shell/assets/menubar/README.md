# Veyra menu-bar masters

The self-contained SVG files are editable previews and the source of truth for
geometry. Their stroke sizes, viewBoxes and named primitives are compiled into
tiny-skia paths when this crate builds. Keep named primitives on one single line
without transform attributes; path geometry uses explicit absolute M, L, C, Q,
Z tokens separated by spaces. Bake editor transforms before exporting and retain
the IDs. The compiler deliberately handles only these bundled exemplars; there
is no runtime SVG parser or web renderer.

The battery preview shows one charging example. Native rendering uses the
same paths at the actual fill level and draws the same-ink bolt with a
transparent separation when charging or when fully charged on an adapter.
The text in the popover still reports the actual charge state. Both the
battery popover and the active-network badge reuse the original named SVG
paths at their own dimensions and tint. Named `topbar-*` variants for the
charging lightning, Wi-Fi dot and Control Center toggles are original artwork
refined against reference raster silhouettes. They intentionally leave popup
and shared UI assets unchanged. The masters preview the menu-bar ink as white.
