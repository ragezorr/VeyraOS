# Window controls: macOS 27 visual revision

Files, Settings and Notes share one native painter. The existing separate
copy-progress surface shares only its functioning red close control. No
HTML, system icon fonts or screenshot images are used at runtime.

- Round 14×14 logical-pixel controls on 23 px centers. The group's first
  center stays at local (19, 26), unlike the 26 px Finder inset: this avoids
  moving Veyra's established title and toolbar layouts.
- Shaded interior, thin directional rim and brighter top/bottom highlights.
  Each theme has its own colored and neutral samples. True XDG activation
  controls the neutral state independently of keyboard focus.
- Hovering the group (including its gaps) shows all three paths: round-capped
  X and dash, and opposing filled corners. A maximized configure selects
  inward corners. Hit regions remain discrete, aligned with visible centers.
- Red closes the current window. Yellow hides the window without
  unmapping or restarting its client. Its live surface becomes a separate
  Dock thumbnail. Click the thumbnail or the app icon to restore focus and
  placement. Hidden surfaces (including the verified Files copy progress
  child) cannot receive pointer or keyboard input; active I/O continues.
- Green fills the workspace edge to edge, starting immediately below the
  top bar and ending 6 logical pixels above the settled Dock. Window corners
  stay rounded. This does not create a fullscreen Space. The compositor
  applies the position only after the matching XDG configure is acknowledged
  and committed, restores the saved normal rectangle, and updates a
  maximized window when the outer display resizes. An app outside the
  authenticated Dock cannot be minimized without a restoration affordance.
- The native Scale-style transition follows V41's 236 ms minimize, 211 ms
  restore and cubic easing. A resize uses the same 211 ms easing. The Dock
  thumbnail and motion render the retained client surface, not a separately
  captured desktop. Reduced motion (`VEYRA_REDUCE_MOTION=1`) suppresses
  animations. Apple's [Dock settings](https://support.apple.com/en-au/guide/mac-help/mchlp1119/27/mac/27)
  expose both Scale and Genie; Veyra does not implement Genie warping.

The immutable V41 remains the HTML benchmark. This is a deliberate departure
from V41's 12 px gradients and font characters, requested for the revised
macOS appearance. The [Golden Gate release review](https://sixcolors.com/post/2026/09/macos-27-golden-gate-review-bridging-the-tahoe-gap/)
and [release-era dark captures](https://www.macstories.net/stories/macos-27-the-macstories-review/3/)
show the new glass lens. The detailed [first-hand Beta 6 closeups](https://512pixels.net/2026/08/golden-gate-beta-6-stoplights-liquid-glass/)
supply the hover paths and measurements. Native Veyra uses a small rasterized
optical approximation composited on its own app chrome, not Apple's actual
material or optional hover animation. Exact pixel parity is not asserted.

```sh
xvfb-run -a -s '-screen 0 1000x670x24 -nolisten tcp' env VEYRA_TEST_XVFB=1 python3 -B tests/window_lights_smoke.py
xvfb-run -a -s '-screen 0 1000x670x24 -nolisten tcp' env VEYRA_TEST_XVFB=1 python3 -B tests/window_state_smoke.py
xvfb-run -a -s '-screen 0 1000x670x24 -nolisten tcp' env VEYRA_TEST_XVFB=1 python3 -B tests/window_state_smoke.py --progress-child
xvfb-run -a -s '-screen 0 1000x670x24 -nolisten tcp' env VEYRA_TEST_XVFB=1 python3 -B tests/window_resize_smoke.py
```

The test exercises all three real windows in both themes without reading
personal files. Two-scale renderer tests check glyphs and the restored icon.
