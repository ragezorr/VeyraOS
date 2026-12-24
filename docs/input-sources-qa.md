# Native keyboard input sources — actual nested acceptance

## Reference and frozen before

The captured current macOS 27 Golden Gate Keyboard Settings image is in
`target/input-sources-20261223/reference/Settings-Keyboard.png` (512 Pixels
Aqua Screenshot Library). Its Text Input section has Input Sources and
an Edit button; Keyboard is a native sidebar entry. Veyra reproduces
this navigation and native settings style but deliberately does not
display unimplemented key-repeat, dictation, or text-replacement controls.

Frozen preceding native compositor and companion settings client
under `target/input-sources-20261223/` independently launched in a private
Xvfb. Actual baseline screen
`baseline-light1-capture/before-settings.png` has a General sidebar and
no Keyboard page or input source indicator. `before-topbar.png` shows
the old desktop before Settings opens. The baseline run passed.
This is an actual screenshot, not a post-edit approximation.

## QA harness

`tests/input_sources_live_smoke.py --case core|settings|auth|baseline`
works only on authenticated isolated Xvfb, no inherited Wayland socket,
private HOME/XDG config/data/cache/runtime and no real session/system
bus. The keyboard client is derived from the disposable opaque Wayland
fixture only in a test-generated directory. It actually parses the
received wl_keyboard keymap using libxkbcommon, applies the actual
modifiers/group events and computes Unicode for each key event
(evdev code plus eight). Physical key S (evdev 31) should be
Latin `s` U+0073, Russian `ы` U+044B, and Ukrainian `і` U+0456.
No host keyboard settings, existing password or user data are read or
modified.

- Core: actual keymaps and typed Unicode; Ctrl+Space previous, Ctrl+Alt+Space
  next, no Space key leak; topbar glyph pixels and selected menu checkmark
  patch actually change; mouse selection/keyboard selection/Escape; no
  keymap switch while another physical key remains held; physical Super+L
  in Cyrillic, blocked secure guest input and retained active group;
  private malformed preference replacement retained and valid subsequent
  file changes generate new actual guest keymaps.
- Settings: actual native page deep-linked from status menu, visual
  source editor, add/remove/reorder, maximum four and minimum one
  constraints, persisted show-indicator and optional Alt+Shift,
  independent automatic hide for one source; source order preserved
  through nested restart and actual guest gets the first source;
  optional Alt+Shift cycles. Screenshots include native Settings,
  selector, reordered list, hidden and single-source states. Compact
  controls use current visible geometry and real scrolling, not stale
  hit locations. Configuration is only disposable owner-private file.
- Auth: a random synthetic mixed-script Unicode Veyra credential is
  generated in process memory. Correct verification requires real
  Latin/Russian/Ukrainian input while changing the active source in
  secure Login and Lock. The real Wayland guest receives none of those
  credential keys; layout remains UA after successful unlock. This is
  scoped Veyra authentication, not host PAM/OS login.

Example isolated command after final build:

```sh
cd <project>
env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET VEYRA_TEST_XVFB=1 \
  timeout 180s xvfb-run -a -s '-screen 0 1000x670x24 -nolisten tcp' \
  python3 -B tests/input_sources_live_smoke.py --theme light --scale 1 \
  --case core --binary target/debug/veyra-compositor \
  --out target/input-sources-20261223/core-light1
```

Use distinct output paths; repeat with `--case settings` and
`--case auth`. For compact dark 2× run on a 1000×1000 physical private
display with `--theme dark --scale 2`. Optional `--pack` points at
the preinstalled icon pack for native chrome QA. The candidate tests
are pending until the integrated build is complete.

## Integrated candidate acceptance

Compositor SHA-256:
`5536132347e8e6630bd60f06e869e092dda525fd8b9d9553c72aa64b03c71be2`.
Native Settings SHA:
`640981c7105623cca6994433a9801abd030fbedf107da03cdd2fccd28b13307e`.

- `core-light1-keymap/result.json` and `core-dark2/result.json`:
  **PASS** with the same physical evdev31 key decoding as U+0073
  group0, U+044B group1, U+0456 group2 in an actual Wayland guest.
  Both keyboard shortcuts, Space/Escape/menu-navigation interception,
  keyboard and pointer menu selection, actual glyph/checkmark patch
  differences, deferred group switch while a nonmodifier key is held,
  physical UA Super+L, blocked locked input, retained UA after unlock,
  malformed preference file retained byte-for-byte, then actual
  two-group and three-group keymap rebuilds observed by client.
  The initial instrumented peer rejected a keymap supplied without a
  trailing NUL in the announced length; fixture now uses a bounded
  explicitly NUL-terminated copy before parsing with libxkbcommon.
  Actual keymap is 41016 bytes, parse and group checks pass. This is a
  transport-length handling adjustment to the QA peer, not a simulated key
  result or a product change.
- `core-dark2` additionally proves a shipped native Settings-era
  SCTK client (Notes) received real switched layouts: exact synthetic
  `sыі` was typed and saved by native Notes to private note file,
  screenshot `native-notes-mixed.png`.
- `settings-light1/result.json`: **PASS** native deep-link to Keyboard,
  real Edit, add/remove/reorder, capacity four and minimum one no-op
  without file rewrite, show preference toggle plus automatic hide for
  one source even when show is true. User-selected RU-first order and
  optional Alt+Shift persisted to mode600 file, retained through fresh
  nested compositor restart. Actual fresh guest decoded RU in group0,
  Ctrl+Alt+Space US, optional Alt+Shift UA. No actual host preference.
- `auth-light1/result.json`: **PASS** random mixed-script Veyra
  fixture login and subsequent lock authorization while switching actual
  US/RU/UA layouts; correct verification, no credential key delivery to
  actual Wayland peer, UA restored after unlock. Both masked screenshots
  are synthetic credentials only.
- `settings-dark2` initial normal window was 764×590 logical on
  500×500 logical output; screenshot genuinely clips right/bottom.
  Test refused to guess offscreen hit point. This is the generic native
  window placement/initial sizing limitation, not proof that the
  editor's responsive content layout failed. A real green-window
  compact maximize case is investigated independently; do not claim
  normal initial compact fit passed.

Actual comparison board
`target/input-sources-20261223/Veyra-input-sources-comparison.png`
includes the actual reference, before/after native Settings, editor
and actual US/UA selected marks. Original 512 Pixels reference:
[Settings Keyboard](https://media.512pixels.net/downloads/macos-screenshots/27/27-Golden-Gate-Settings-Keyboard.png).

- `settings-dark2-maximized/result.json`: **PASS** all same native
  editor/persistence checks at actual 2× physical 1000×1000. Real green
  window control produced `window state maximized app=local.veyra.Settings
  at=0,25 size=500x420` logical (Dock reserved area below). Editor uses
  compact responsive header and actual scroll-aware controls. Screenshot
  `settings-input-sources.png` shows actual dark compact page, two
  native source/detail panels and readable controls. Fresh restart
  retained selected ordering and actual guest decoded group0 RU;
  optional Alt+Shift passed. Initial normal window overflowing a 500×500
  output remains a separately recorded general placement limitation.
- Board with source URL is approximately 320 KiB; actual candidate
  captures and old reference only, no product screenshots altered.
- No GPU-specific throughput claim in this input acceptance; exact
  software GL nested framebuffer at 1×/2× and real client protocol
  evidence. No desktop host configuration or user data modified.
