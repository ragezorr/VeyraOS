# Veyra input sources (nested compositor)

Changing input source settings changes the **actual Wayland seat XKB
keymap and effective group** in Veyra. It does not run setxkbmap, change the
Linux desktop, or write the host's keyboard settings.

- Default ordered sources: US English, Russian, Ukrainian.
- Settings permits up to four distinct supported keyboard layouts.
- Click an input source indicator and choose a source. The label follows the
  verified active group, not a selected menu row or an uncommitted setting.
- Ctrl+Space switches to the previously used input source, falling back to
  the next source when no previous source has been used.
- Ctrl+Alt+Space cycles forward through the configured list.
- Optional Alt+Shift switches forward on release of the modifier pair. A
  third key cancels this gesture and preserves ordinary modifier shortcuts
  including reverse application switching.
- Source selection and keymap replacement are deferred until **all physical
  keys are released**. The triggering Space key pair is intercepted. The
  simple Alt+Shift gesture does not forward its second modifier to the guest.
  Host focus loss clears held/modifier state and suppresses late releases.
- Lock and Login allow the same switching shortcuts, but no guest keyboard
  input or password text is delivered to clients. A language switch is not
  an unlock action. The secure screen reports the actual layout separately.

Preferences are persisted locally in
`$XDG_CONFIG_HOME/veyra/input-sources` (usual fallback under HOME), using a
fixed allowlist of XKB layout IDs. The list, indicator visibility and
Alt+Shift option persist; the active and previous source are runtime only.
Startup selects the first source. Malformed replacements retain the last
valid configuration. An explicitly configured private Xvfb legacy fixture
can specify canonical XKB_DEFAULT_LAYOUT to preserve older regressions.

## Acceptance with an actual Wayland client

Run against a **private authenticated Xvfb test display**, never the host
session, from the project directory. See the isolated QA script
`tests/input_sources_live_smoke.py --help` for the current invocation.
The actual client must consume the compositor's wl_keyboard keymap and
modifiers events, not simulate translations based on the bar label.

For the physical S key with the default three sources, the real client
should receive:

| Actual XKB group | Keysym/text |
| --- | --- |
| US (0) | `s` |
| RU (1) | `ы` |
| UA (2) | `і` |

Verify that Ctrl+Alt+Space produces group transitions 0→1→2→0; a following
Ctrl+Space returns to the last used group. Verify no Space key event is
delivered as part of the source-switch chord. Press and hold the switch
modifier, check that the current group does not change prematurely, then
release it and check the reported group. With optional Alt+Shift enabled,
perform the modifier pair and confirm group switch after both releases;
Alt+Shift+Tab must retain reverse-switch semantics instead.

Use the native Settings input-source editor to add, remove or reorder a
source; verify a new genuine keymap, real typing and persistence on nested
restart. On an opt-in Veyra Login/Lock screen, use only synthetic disposable
password fixtures if applicable; verify a switch chord cannot unlock or
leak a guest key, and mixed-layout typing is authenticated only by the
actual key-derived characters. The underlying host remains untouched.
