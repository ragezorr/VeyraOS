# Window launch and Dock feedback: evidence boundaries

This supersedes **fresh normal-window launch** in `window-scale-v41.md`. The V41
HTML had no reveal or launch bounce. The approved minimize/restore curve,
ordinary close, and atomic minimize/restore of SSD external windows remain
unchanged. The Files-specific reveal was subsequently extended to every
ordinary, visible protocol-mapped root toplevel, including native applications
and external Wayland clients. No focus or Dock restore triggers this effect.
Parented dialogs, popup/accessory windows, non-normal/fullscreen/maximized
windows, and unsettled placement are not animated; no late reveal is added
after a window has already become visible in a pending placement.

SSD windows use a common affine on the complete union of client and server
header. The cached header texture and client buffers are transformed together
without creating a new raster or taking a screenshot for each frame. The
compositor blocks interaction with the moving and final bounds; SSD chrome
also refuses hit-testing inside those bounds. A destroyed or unmapped window,
changed geometry or newly created popup terminates the motion immediately.
The trace is now labelled `first-map` for all applications.


`window_motion.rs` already held five widths attributed to a December 16
1280×720, 30 fps Finder recording, at 46.733–46.867s: 931, 943, 947, 949, 951.
The likely original is Gary Rosenzweig's own [December 16, 2026 Finder
recording](https://macmost.com/how-to-work-with-two-finder-windows-side-by-side.html),
whose 00:36 chapter demonstrates opening a second Finder window. The author
confirms using the latest macOS in the comments, though exact build is unstated.
The public page was accessible, but its video iframe returned 403 and local DNS
could not resolve the host. The cached `finder-45s.ts` found in a prior audit is
instead a different November 18 Finder views tutorial (2560×1440, 30 fps,
video PTS 45.466667–49.466667), not the same recording. The five exact frames
and build identity therefore cannot be reverified here. Keep these previously recorded samples without reverse-
engineering an unseen beginning, inferring a fade, or claiming exact macOS
27 parity. The implementation scales both dimensions around the final center
at full alpha, interpolating the five observed-tail ratios over 133.333 ms.
A cold launch can queue its transition before the compositor presents any
frame; the short optical clock starts only after the first submitted pose.
This is a native scheduling correction, not a newly measured Apple duration.

Apple’s [macOS Desktop & Dock settings guide](https://support.apple.com/en-ie/guide/mac-help/mchlp1119/27/mac/27)
confirms that opening an app can bounce its Dock icon; it does not publish
an animation duration, amplitude, or Finder window trajectory. Veyra's
single 410 ms lift arc (`dock_launch.rs`) is separate product tuning, not
measured macOS timing. It affects artwork rather than the window pose,
layout, or hit target and is triggered by new app launches rather than
focus or restore. Preserve `VEYRA_REDUCE_MOTION=1` for both effects.

Do not interpret any Veyra framebuffer screenshot as a macOS screenshot.
Pixel comparison against the actual Finder video still requires the original
file (including earlier frames and the recording's version provenance).

## Live acceptance

`tests/window_fresh_map_live_smoke.py` launches real Files and Notes in a
private 1000×670 Xvfb, checks both cold reveal trajectories and subsequent
warm focus without replay, negotiates actual external SSD, validates its
combined height and settled titlebar controls, then closes the external window
and checks for remaining client pixels. Run with `--reduced` to assert that
real maps produce no reveal frames. Example:

```sh
VEYRA_TEST_XVFB=1 xvfb-run -a -s '-screen 0 1000x670x24 -nolisten tcp' \
  python3 tests/window_fresh_map_live_smoke.py --theme light --out /tmp/fresh-map-light
```

These are test instructions, not a report of passing live acceptance.
