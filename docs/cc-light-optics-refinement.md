# Control Center: light desktop glass refinement

Reference: the supplied MacMost macOS 27 video frame at 1:06 (1280×720,
released October 2026 recording). The reference has a narrow, backdrop-colored
rim, rather than a white stroke surrounding every tile. The measured white-app
interior is about 172–176, compared with adjacent white-app background 223
(interior/background ≈0.77–0.79). Reflected color remains visible at a colored
wallpaper edge. Dark and compact CC materials are intentionally not revised in
this pass.

## Veyra controlled comparison

Native nested 1000×740, light theme. The same Settings window is present in the
before/after captures; panel left x693, Display tile y337..400. Coordinates below
are 1× physical/logical pixels, zero-based, measured from
`cc-backdrop-before.png` and `cc-over-window.png` in the frozen visual QA
capture (initial revised CC, before this refinement).

- x722..733, y393..397: before Y=250, after mean Y=207.04 (ratio ≈0.828).
  This zone is **3–7 px from the lower edge**, not the center.
- x700..709, y355..383: the flat white-app sample stays around RGB-mean
  195.17, before 250 (ratio ≈0.781). The core tint was already close to the
  released reference's relative brightness.
- Independent QA centered Sound zones x765..788, y433..440 or y440..447:
  before 250, after 194.79. Adjacent gap x765..788, y404..408 after
  242.83; interior/gap ≈0.802 corroborates the true core measurement.
- x722..733, y404..408: gap sample before 250, after ~242.83; this is within
  the old shadow's reach, so use the unobstructed before capture as the ratio
  denominator.
- Along the white-underlying tile bottom (x722..733): y389≈195.67,
  y393≈200.67, y395≈205.67, y397≈216.33, y399≈250, y401≈214,
  y403≈229.33, y405≈246. The broad luminous inner band and dark outside band
  are distinct from the preserved core. The sparse wide blur also caused
  repeated small fragments of the Settings Refresh text under Display.

## Scoped adjustment

Only the native desktop light CC pass (tag 16, measured 293×63 slider plates)
is affected:

- Keep core sample luminance multiplier 0.82 and neutral shell coat 0.06.
  Use the actual rounded SDF antialias mask without the rectangular SVG
  crop-alpha falloff that leaked the unfiltered background inside the rim.
- Thin adaptive sampled-color catch-light: amplitude 0.16, center 0.45 CSS px,
  width 0.38 CSS px; feather amplitude 0.035, decay 1.4 CSS px. The shell
  coat reaches full strength after 1.2 px instead of 3 px. The outer
  shadow has amplitude 0.08, a soft 4 px bound, and residual static edge
  strengths 0.020 / 0.012 / 0.018 (top/side/bottom).
- Replace the old sparse wide 5×5 sample arrangement with the same number of
  bilinear reads, pairing adjacent logical texels of a truncated Gaussian
  (effective 9×9 logical kernel and σ≈2.23). This reduces the ghost-glyph
  texture while retaining the existing lens map and sampled-color rim.
  No additional framebuffer pass, no increase in texture read count.

Dark, compact, Battery/Wi-Fi, menus, notifications, Dock and other glass
continue through their prior paths. The QA rerun must compare the same backdrop,
separate core from rim samples, and verify that the exterior halo is reduced.
Exact pixel identity to the Apple image is not claimed across different
wallpapers.
