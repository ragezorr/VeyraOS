# Veyra power-confirmation material

The visual reference is the genuine [Finder Empty Trash capture in the macOS 27
Aqua Screenshot Library](https://media.512pixels.net/downloads/macos-screenshots/27/27-Golden-Gate-Finder-Empty-Trash.png),
whose local original was inspected during QA. Its warm panel gradient, thin
rim and softly visible backdrop guide the Veyra alert style. It is a **Finder
alert**, not a verified screenshot of Apple's power confirmation. We have no
matching unmodalized frame of that exact backdrop; neither the 26% desktop
scrim nor the Gaussian sigma below is an inferred Apple renderer constant.

Unlike the previous opaque panel, Veyra applies a 26% black scrim after the
ordinary desktop has been fully drawn. The independent popup-glass instance
copies only the actual dialog rectangle plus a 28-logical-point sampling
halo, clipped to the output. A continuous separable Gaussian with 8.5 logical
point sigma diffuses the scrubbed scene; its vertical pass uses the exact
rounded shell panel geometry. The shell's translucent warm/dark coat, thin
rim, icon, text, buttons and shadow then draw at native raster scale. The
foreground is not part of the blur source, so glyphs remain crisp. The modal
continues to use the full repaint policy and all existing focus restrictions.

A 344×226 panel would copy at most 400×282 pixels at 1× or 800×564 pixels at
2×, below the existing popup texture caps. The two reusable region textures
are released on dialog close. A failed shader, region allocation or paint
uses the original opaque panel in the same frame, with no endlessly retried
animation. `VEYRA_POWER_DIALOG_GLASS=off` is a diagnostic explicit opaque
fallback for A/B testing.

The session lock/login/sleep renderer remains entirely separate: it neither
samples a desktop nor calls the modal backdrop path. Button hover/pressed/
keyboard focus changes only invalidate the lock UI's own opaque image.

## Verification

The unit test `modal_blur_is_bounded_and_uses_exact_rounded_panel_at_native_scale`
checks pixel bounds and mask radius at 1× and 2×. The existing isolated Xvfb
session test can enable `VEYRA_SESSION_RENDER_TRACE=1`; the compositor prints
`session power modal frame size=<W>x<H> full=1 glass=1 panel=x,y,widthxheight`
only after a frame submit whose copying, two GPU diffusion passes, and live
coat draw succeeded. `glass=0` indicates the fallback, not a claimed material
success. Hardware and software-renderer measurements/pixel comparisons should
be taken in the private fixture on dissimilar bright/dark backdrops, not from
an invented macOS reference frame.
