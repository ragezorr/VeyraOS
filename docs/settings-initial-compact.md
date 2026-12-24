# Settings: compact first open (native Wayland)

Reference: Stephen Hackett's actual [macOS 27 Golden Gate System Settings
captures](https://512pixels.net/projects/aqua-screenshot-library/macos-27-golden-gate/#system-settings)
(also existing project artifact `target/input-sources-20261223/reference/Settings-Keyboard.png`):
the normal reference keeps a readable icon/name sidebar, active selection,
separate scrolling pane and heading. Its captured Settings window is about
740×690 logical points with a ~232pt sidebar. A 500×500 Veyra logical desktop
cannot fit that window (or our prior 764×590 default). Compact Veyra therefore
preserves readable controls by switching navigation into a short, independently
scrollable top grid; this is an adaptation, not a claimed screenshot match to
an unverified 500px macOS window.

- Trusted shell-owned Settings is configured to fit the measured workspace
  **before the first buffer maps** when the normal 764×590 cannot fit within the
  physical logical output screen, with origin clamped to the topbar/Dock work
  rectangle. It remains an ordinary resizable window, not a forced maximized
  or fullscreen state. Normal outputs retain 764×590 and previous cascade
  wherever it fits; only an off-screen initial placement is nudged.
- The compact two-row category viewport has 26pt row pitch. Wheel/trackpad
  deltas accumulate to whole rows; hit bounds and rendering share the exact
  snapped scroll. Programmatic navigation/search/history reveals the full
  selected category row, never partial-label clipping. A passive two-pixel
  vertical scrollbar cue indicates further categories. At 470–519 logical px
  title and icon optical sizes increase to 12/18pt.
- Body content remains separately scrollable; existing control geometry and
  keyboard navigation are not changed by this patch.
- Restore of saved window placement, regular resize/maximize, and normal
  764×590 Settings geometry still use existing compositor policies. Only
  verified native Settings first-map configures are adjusted; no external
  toplevel creates a special native role by claiming an app ID.

Acceptance: `tests/settings_first_open_compact_smoke.py` (actual Dock launch
in private Xvfb, check compositor configure, mapped logical dimensions, real
Wayland SHM buffer dimensions and scale, selected category, search/selection
and independent sidebar/content scroll). Unit coverage tests compact/normal
placement and whole-row reveal across 380/480/500 widths.
