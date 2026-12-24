# Dock automatic hiding

Apple's [Desktop & Dock guide for macOS 27](https://support.apple.com/en-ie/guide/mac-help/mchlp1119/27/mac/27)
describes a Dock that hides until the pointer approaches the screen edge. The
Veyra setting defaults to off and applies live from the separate, persisted
Dock preferences store. The native Dock is bottom-only; side placement is
not added by this change.

The bottom three logical pixels trigger the hidden Dock. Once requested,
the pointer can travel upward through the normal icon band without the tray
retreating under it. An open Dock context menu, held Dock button, or active
Dock drag keeps the Dock open. Leaving the band reverses the slide. An
invisible or not-yet-settled Dock cannot activate an icon or open a menu at
a stale anchor. During travel, any actually drawn icon can still occlude
underlying clicks, and pointer focus is reconciled as visible coverage
changes. Magnification and delayed tooltips resume after the reveal settles.
The entire Dock layout, retained thumbnails, tray, artwork and hit geometry
share the same offset, applied after roster interpolation.

The 190 ms smoothstep is Veyra tuning, not an Apple-measured duration.
`VEYRA_REDUCE_MOTION=1` skips the slide. Both terminal states stop the
animation clock; the hidden endpoint has a tiny transparent offscreen layer
and no leaked bounce, badge or tooltip. There is no polling solely to
maintain visibility. Existing window positions are not forcibly changed
when the setting changes; a newly requested maximize uses the available
bottom edge when automatic hiding is enabled.

The GPU glass now remains active during the partially offscreen slide. The
actual screen copy and renderer destination are clipped to the framebuffer;
the shader retains the full moving tray geometry and negative texture-local
bottom origin, so its rounded edge, rim and refraction do not turn into a
false cropped silhouette. Blur taps are clamped to the copied field (including
at the physical screen edge). Existing bounded reusable storage remains in
place; a fully out-of-screen tray prepares no copy or draw. Damage includes
both the clipped overlay and the entire padded backdrop sample before reading.
The usual full renderer is retained for unsupported GPU paths, the first or
last frame without a certified optical history, and genuinely oversized trays.
The effect is Veyra material, not an exact macOS material transition.

## Verification recipe

```sh
VEYRA_TEST_XVFB=1 xvfb-run -a -s '-screen 0 1000x670x24 -nolisten tcp' \
  python3 tests/dock_autohide_live_smoke.py --theme light --out /tmp/dock-autohide-light
```

Run also in dark appearance and `--reduced`. This private fixture changes
only temporary preferences and checks actual bottom framebuffer pixels,
visible trajectory traces, old invisible hit targets, bottom-edge reveal,
context-menu visibility hold and disabling the preference. The unit test
in `dock_visibility.rs` checks exact endpoints, reversal continuity, no
terminal activity and reduced motion. These are test recipes, not claims of
passing a native session or exact Apple pixel equivalence.

## Clipped GPU glass acceptance

`tests/dock_glass_clip_live_smoke.py` captures the actual bottom framebuffer
and logs only successful clipped GLES shader draws, including physical
read/draw bounds and theme. Run each appearance and DPR in its own private
authenticated Xvfb. Example 1×:

```sh
VEYRA_TEST_XVFB=1 xvfb-run -a -s '-screen 0 1000x670x24 -nolisten tcp' \
  python3 tests/dock_glass_clip_live_smoke.py --scale 1 --theme light --partial on --out /tmp/glass-clip-light-1x
```

For 2×, run a private `1000x1000x24` screen with `--scale 2`; the test sets
a 500×500 logical viewport. Repeat in dark mode and `--reduced`. The reduced
case is expected to have no clipped draw because it skips intermediate poses.
`--partial off` can be used to contrast the full renderer; neither option
changes the shader. Unit tests cover mathematical pixel registration at
1×/1.25×/2×/3×, allocation reuse and offscreen-only overlap. The live recipe
is not a claim of passed GPU acceptance until its artifact is generated.
