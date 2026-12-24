# Window Scale: V41 and native output

## Which transition is being matched?

The immutable source is `design/reference/AstraOS_Desktop_Concept_v41.html`,
SHA-256 `ed8efee0ffcf77a5606081e6cba37f6fc293312f50d58e106d8264c9915eae01`.
In its actual browser timeline, fresh open and ordinary close of Files and Notes
switch the node's visibility without a transform/fade sequence. A process may
still need startup time before its first Wayland buffer. That is not an animation.

| Operation | Duration specified by V41 | Shape and opacity |
|---|---:|---|
| Fresh reveal / close | 0 ms | No added transition |
| Minimize | 236 ms | Window rectangle → Dock thumbnail, alpha 1 → 0.42 |
| Restore | 211 ms | Thumbnail → original rectangle, alpha 0.42 → 1 |
| Reduced motion | 0 ms | Apply requested window state without intermediate poses |

The two animated operations use a fixed top-left transform origin, independent
horizontal/vertical scale, and CSS cubic-bezier(0.26,0.76,0.24,1).
Chromium measurements at 12.5%, 25%, 50%, 75% of minimize: alpha 0.780547,
0.600477, 0.461460, 0.426810. Restore at 50%: 0.958540. These are measured
**V41** values, not estimates of Apple's WindowServer. The [macOS 27 Desktop
& Dock guide](https://support.apple.com/en-ie/guide/mac-help/mchlp1119/27/mac/27)
documents a selectable minimize visual; [Apple's configuration
schema](https://github.com/apple/device-management/blob/release/mdm/profiles/com.apple.dock.yaml)
distinguishes `genie` and `scale`. No exact release-build frame timings for
either effect were established here. Veyra deliberately uses the approved Scale
and does not simulate Genie, change the Dock setting, or add a launch bounce.

## Native correction

Window motion formerly rounded each interpolated **logical** size/location to
integers. At 2× this restricted a body to even physical coordinates/sizes.
Maintain the floating-point rectangle and last presented pose through reversal,
then convert to an integer quad **on the target output**. Input blocking and
backdrop coverage use an outward logical bounding box; endpoints, window chrome,
focus policy, scene scheduling, and the maximized Dock gap do not change. No
new client snapshots, GPU copies, captures or clocks are introduced at runtime;
optional traces/captures belong to QA only.

This path applies to Veyra's client-decorated windows. Server-decorated external
clients with a separate compositor-owned header intentionally continue their
atomic show/hide behavior. Animating only an external window's body would leave
its titlebar behind and is not described as parity.

## Verification

In a private Xvfb, real Files launched through the Dock. Desktop content, home,
preferences, private sockets, and test files were disposable. Baseline images
were captured at 1000×500 and 2000×1000; the final light/dark × 1×/2× runs
captured both directions, the return to the initial bounds, and disappearance
on close without extra motion frames. The 2× client selected an actual
1416×826 buffer for its 708×413 window. Across the two 2× normal-motion runs,
18 of 25 rendered poses had an odd physical coordinate or extent (formerly
impossible). Run lengths depend on compositor load and are not an FPS benchmark.
At a logical time of 59 ms on the published V41 motion, for instance, the
independently measured alpha is 0.600477. The native regression checks it to
within 0.00015. Reduced motion was also tested on the actual 2× client.

Run from the project root, with rebuilt debug binaries, using distinct output
directories. Examples:

```sh
cargo test --locked --offline -p veyra-compositor window_motion
python3 tests/v41_window_motion_reference.py --scale 2 --theme dark --out /tmp/v41-motion-2-dark
VEYRA_TEST_XVFB=1 xvfb-run -a -s '-screen 0 2000x1000x24 -nolisten tcp' \
  python3 tests/window_scale_motion_capture.py --scale 2 --theme dark --expect-subpixel --protocol --out /tmp/veyra-motion-2-dark
VEYRA_TEST_XVFB=1 xvfb-run -a -s '-screen 0 1000x500x24 -nolisten tcp' \
  python3 tests/window_scale_motion_capture.py --scale 1 --interrupt --out /tmp/veyra-motion-reversal
```

The two test programs save source PNGs plus JSON metrics. V41 frames sample
the real browser animation at exact timeline fractions; native frames are
read back from an unscaled X11 framebuffer during a live run and are **not**
promised to correspond to the very same timestamp. The live desktop deliberately
has fewer apps and a different initial window position than the populated HTML
lab; identical Dock coordinates or identical whole-screen pixels are not claimed.
Physical-monitor smoothness, external titlebar transitions and Apple-release
millisecond/pixel matching are not certified by this test.
