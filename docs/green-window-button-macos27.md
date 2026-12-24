# Green-button arrangement popover

The active, shell-launched Files, Notes, or Settings window can show the
arrangement popover by hovering its real green control (450 ms dwell).
A click on the green button remains the existing Fill/restore toggle.
The popover anchors to the shared window-light geometry, and flips above the
button if a low window leaves insufficient room below. The connector is
traversable with the pointer; leaving it and the pane for 120 ms dismisses
the popover. Escape and outside presses dismiss without forwarding a stray
click. A cell activates only if pressed and released on the same enabled
cell, and the same owned window is still active. Minimizing or losing
activation removes the popover.

The top row places the active app in the left/right half; the second row
fills the available workspace or restores its last floating placement.
Actions use real XDG configure/ack state, not a painted preview. The
compositor refuses a half that cannot fit the client's minimum size; the
cell is dimmed. Restore appears only when it can actually restore. Fill
respects the established Top Bar and 6 px Dock separation.

[Apple's macOS 27 tiling guide][apple] confirms the hover structure.
[Wada Digital Lab's firsthand 27.2.1 light screenshot][light] provides
the 27 px nib inset, 20 px body offset below the green center, 13 px
radius, 24×19 px vector layout icons, 59 px centers, and selected blue
cell. [HowToSimply's release-era dark screenshot][dark] confirms darker
translucent card, matching icon family and separators. Its yellow border
is publisher annotation, not copied; its image does not embed the build
number. The Veyra pane is a 144×155 px supported subset of the reference
(about 261 px wide in the light shot), with no quarters, multi-window
layouts or fullscreen submenu. Restore is a Veyra-specific second-row
action. Measurements are logical-pixel readings of screenshots, not
design specifications. The 450/120 ms timing values are Veyra choices,
not measured Apple timing.

The skia coat overlays the shared bounded GPU backdrop blur for the
rounded body (the small nib uses the coat only). In light appearance the
separable backdrop filter softens detail behind the labels; regular
headings preserve premultiplied edge alpha. A single narrow rim and one
outward-fading shadow replace the previous bright double contour. The
dark appearance retains its original material and type. An opaque material is
used if the GPU pass is unavailable. This is not an exact Apple material
or a pixel-identical macOS copy. The approved V41 HTML does not contain
this popover and stays unchanged.

[apple]: https://support.apple.com/guide/mac-help/tile-app-windows-mchlef287e5d/27/mac/27
[light]: https://en.wadadigitallab.com/blog/mac-gamen-bunkatsu
[dark]: https://howtosimply.com/guides/coming-from-windows-10-habits-and-the-mac-way/

Test from a private X11 display, both themes and real actions:

```sh
xvfb-run -a -s '-screen 0 1000x670x24 -nolisten tcp' env VEYRA_TEST_XVFB=1 \
  python3 -B tests/arrange_popup_smoke.py
```
