# Input sources: Veyra menu bar and popup

## References

- [512 Pixels, macOS 27 Golden Gate](https://512pixels.net/projects/aqua-screenshot-library/macos-27-golden-gate/): archived real `Settings-Keyboard.png` in `target/input-sources-20261223/reference/` and `Login-Window.png` in `target/session-power-20261223/reference/`. Viewed actual captures. Settings shows Input Sources under Text Input with current U.S. source and Edit command. Login shows a small monochrome current language at the upper right, immediately left of system status glyphs. No Apple image assets copied into Veyra.
- [Apple, Change Input Sources settings, macOS 27](https://support.apple.com/en-hk/guide/mac-help/mchl84525d76/27/mac/27): the right-side menu lists enabled keyboard input sources, and the menu is enabled automatically after adding more than one source.
- [Apple, Write in another language](https://support.apple.com/en-gb/guide/mac-help/-mchlp1406/mac): menu is a real source switch; Control-Space selects previous source, Control-Option-Space selects next.

The archived visual reference depicts Settings and Login, not the exact expanded multiple-source menu; pixel-perfect menu claims would be inaccurate. Veyra uses the existing approved rounded status glass surface and its adaptive text ink, current two-character monochrome label (US/RU/UA etc.), checked active row, one actual Settings command, and no fake Keyboard Viewer, emoji command, country flags or unavailable entries.

## Geometry/painting contract

The current code uses the same measured status layout as the bar and all popup hits. It reserves a small fixed-width cell sized from the maximum allowed code label, only when a real Source is supplied, and snaps its adjacent status edges to integer pixels. The cell is left of status glyphs; an absent indicator preserves the previous layout. Compact widths reserve the indicator before optional icons while menu labels still fit; extreme degenerate outputs may omit the input cell or popup rather than paint clipped targets. Popup row bounds exclude the material shadow and preserve the actual source order. Invalid/stale source snapshots yield no menu. Highlighted row, active checkmark, label and Settings command are backed by the same typed input actions, not separate coordinate tables.

On the locked/login scene only the real current configured source code is rendered, read-only, when the compositor supports actual keyboard switching. No language popup or host password is involved.

Unit tests check hidden/visible geometry, non-overlap with battery, clock and menu labels, common 1×/2× anchor and row hit positions, monochrome premultiplied ink, pixel changes on source/highlight, stale/duplicate rejection, and confined lock-screen status pixel updates. Live runtime/keyboard and GPU popup measurements are separate acceptance work.
