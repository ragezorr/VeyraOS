# Veyra session button geometry and local password QA

## Reference and prior actual baseline

The saved actual macOS 27 Golden Gate Finder Empty Trash illustration
(`target/session-power-20261223/reference/Finder-Empty-Trash-crop.png`,
from [512 Pixels Aqua Screenshot Library](https://media.512pixels.net/downloads/macos-screenshots/27/27-Golden-Gate-Finder-Empty-Trash.png))
is an unrelated native confirmation alert but a valid current platform
style reference. The equal pill fills measure approximately 220×56 physical
pixels at nominal 2×, equivalently 110×28 logical. Both start around y379
and end at y435; the captured state has no protruding focus ring. The prior
Veyra alert had equal authored fills of 116×28 logical; the additional width
accommodates localized action labels.

Actual previous Veyra compositor 057e032bba6819a9e79d8b68f11d21d108e653d9b838c2be4609008bddde63f8
captures `target/session-visual-20261223/gpu-final-{light1,dark2}/capture/modal-bright-weston.png`
expose the issue. Light 1× Cancel fill covers rows −14 through +13 at a
representative vertical profile relative to its center (28 logical), same
as Confirm, but Cancel's outer focus stroke covers −16 through +15:
32-pixel total visible span. Dark 2× anti-aliasing gives up to approximately
34 logical pixels compared with the 28-pixel blue fill. Therefore the
apparent extra thickness comes from the external focus ring, not unequal
pill geometry. Neutral fill also has much lower contrast against its
surrounding coating than solid primary blue. Geometry change should
preserve readable distinct fills while avoiding expansion from focus.

## Isolated live QA

`tests/session_dialog_button_smoke.py` records the actual Xvfb framebuffer
with focused Cancel, focused Confirm and disabled Confirm after a real,
safe unsupervised scoped Restart refusal. The test measures fill height
(relative half-contrast against interpolated surrounding coating) and
focus-only RGB changes outside the shared bounds; acceptance requires
each focus ring to stay within its fill rect except at most one logical
pixel of edge tolerance. A disabled Confirm must not change state when
clicked and Tab must not select it. No real power commands are issued.
`--baseline` allows measurement of the previous protruding focus ring.

`tests/session_auth_live_smoke.py` uses a freshly generated random ASCII
fixture credential, salt, and scrypt verifier in the private XDG config.
Only a disposable, authenticated Xvfb session can receive XTest keyboard
or pointer input. It does not access, configure or test any host password,
keyring, PAM mechanism, host lock or host power action. No fixture
password is stored in artifacts. Test profile and its verifier are
removed after each case. The normal case checks initial login, wrong
credential rejection, retry delay, successful entry/backspace, true
Wayland client isolation while locked, successful pointer submission,
focus restoration and renewed login after logout. Separate malformed
config mode verifies fail-closed behavior. This is Veyra's own nested
credential boundary only; it is not a claim that the host account is
protected or existing Wayland data-offer FDs can be revoked.

Example commands after integrated build (use a new output directory per run):

```sh
cd <project>
env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET VEYRA_TEST_XVFB=1 \
  timeout 120s xvfb-run -a -s '-screen 0 1000x670x24 -nolisten tcp' \
  python3 -B tests/session_dialog_button_smoke.py --theme light --scale 1 \
  --binary target/debug/veyra-compositor --out target/session-auth-button-20261223/buttons-light1
env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET VEYRA_TEST_XVFB=1 \
  timeout 180s xvfb-run -a -s '-screen 0 1000x670x24 -nolisten tcp' \
  python3 -B tests/session_auth_live_smoke.py --theme light --scale 1 \
  --binary target/debug/veyra-compositor --out target/session-auth-button-20261223/auth-light1
```

For dark 2× use a 1000×1000 physical private screen, `--theme dark --scale 2`.
For the malformed-auth case add `--malformed` and a fresh output directory.
Live measurements against the next integrated binary are pending; baseline
measurement above is from saved actual prior hardware witness, not a new
product run.

### Reproduced previous baseline

Private Xvfb tests against the frozen prior binary independently passed both
`target/session-final-20261223/buttons-baseline-light1` and
`buttons-baseline-dark2`. Cancel/Confirm relative half-contrast fill height
was exactly 28.0 logical pixels in both themes/scales. Focus-only changed
outside rows: 2.0 (both buttons at 1×) and 4.0 logical (both at 2×).
Maximum outside RGB deltas were 112 / 117.5 (Cancel/Confirm, light) and
148 / 152 (dark). Disabled Confirm also measured 28.0 logical in saved
actual screenshots, with lower contrast (9.05 and 15.69 RGB levels).
The old ring's overall apparent span was ~32–34 logical pixels because
the changed rows straddled the unmodified pill and gap.

The auth test additionally compares masked same-length distinct input
pixels, measures two increasing cooldowns, invalidates a correct pending
verification by moving input focus to the root of **only the private Xvfb**
display, and verifies sleep/wake consumes Enter before authentication.

For the private hardware witness, the existing headless GPU wrapper
validates its own Weston/Xwayland PIDs and generated temporary cookie
before input injection. The visual session test duplicates only that
ephemeral test cookie to a private owner-only `xvfb-run.*` temporary
directory, for compatibility with the product's existing fixture gate.
The outer witness uses its original test credential; alias exists only
for the compositor child and is cleaned after its exit. No real host
Xauthority, host Wayland display, session bus or user's credentials are
used. Baseline and candidate both run through the same wrapper.

## Integrated candidate: actual acceptance

Candidate SHA-256:
`2f795cdd6943acad194c8593ad9ca910b3b68be0e5e732902d9cad79e3b92d1a`.

- `buttons-final-light1` and `buttons-final-dark2`: **PASS**. Cancel and
  Confirm fill heights both 28.0 logical; disabled Confirm 28.0 logical.
  Focus-only changed rows outside exact control rectangle are **zero**
  for both buttons at both DPRs (previously 2.0 at 1× and 4.0 at 2×).
  Maximum outside RGB change is also zero; inside focus remains clearly
  distinct (maximum measured contrast 101/162.5 light, 121/162.5 dark,
  Cancel/Confirm respectively). Actual click on disabled Confirm and Tab
  do not redispatch a restart. Escape still cancels the refusal.
- `auth-final-light1-retry`: **PASS** all 13 checks. Startup starts
  password Login; same-length distinct typed credentials produce the same
  field pixels; incorrect verification rejected twice; immediate correct
  credential during cooldown does not dispatch; second cooldown grows;
  actual root-focus loss during a verified credential causes
  `session auth result=discarded` without entering Desktop. A corrected
  typo via Backspace works after focus returns. Real Wayland guest held
  key/release, typing, click, clipboard shortcuts, and switcher blocked on
  Lock, no synthetic secret in peer log or compositor trace. Explicit
  pointer submit succeeds with correct Veyra credential and restores prior
  guest keyboard focus. Sleep consumes wake Return, requires auth. Logout
  goes to Login in same nested compositor and requires authentication again.
  First test run stopped at an obsolete expected focus-loss trace; actual
  new candidate had correctly discarded success. The updated fixture
  rerun independently passed on same binary.
- `auth-malformed-light1`: **PASS** malformed private verifier starts
  `Unavailable`, cannot enter desktop or revert to Demo. Profile and
  random verifier removed after run.
- Terminal enrollment independently tested by backend agent using local
  controlling PTY and disposable account directory, no host credentials.
- Root's legacy demo regression is independently exercised; no password
  is required for an unconfigured demo. This remains an opt-in private
  Veyra credential, not Linux/PAM or actual OS account protection.

Actual independent private Intel Mesa Weston framebuffer, both themes:
`gpu-light1` and `gpu-dark2` **PASS** final binary. Marker raw amplitude
207, edge rise 0.8 and 1.101 logical pixels; through dialog live glass
amplitude 35.859 and 35.583, edge rise 20.115 and 21.206 logical. Central
Confirm sample changed **zero pixels** during the actual peer bright→dark
repaint; white/blue contrast 141.49 and 145.49. This is a measured control
patch, not an assertion about every interface glyph. Output witnesses
confirmed clean lock UI after fully settled opacity 255; both actual
Weston and XGetImage agreed in these runs, unlike earlier stale XGetImage
diagnostics. Initial secure black submit and subsequent UI frames
are independently recorded; settled witness is **not a screenshot of
the literal first fade frame** or physical monitor scanout.

Per each of two actual modal entrances per run, 8 distinct opacity
values before 255 were logged on both themes (first visible trace 184,
range to 252–253). Per each of two actual lock entrances, 9 distinct
intermediate UI opacities (first observed 140, up to 249) then 255.
No fade relapse: later interaction/material redraws inherit 255, not
another opacity sequence. These are trace counts, not timing claims for
physical display or proof of authored 140/180 ms duration at scanout.
The regression has separate idle checks, not an idle CPU benchmark of
the headless visual fixture.

Visual board:
`target/session-final-20261223/Veyra-final-session-comparison.png`
combines actual macOS 27 alert reference, old/new Veyra at common
1.25× logical scale, focused controls in both states, prior/current
settled lock captures and a masked synthetic Login. No host credentials.

- `auth-final-dark2`: **PASS** all same 13 checks with actual
  1000×1000 physical, 500×500 logical dark 2× output. Candidate hash
  matches light run. No cleartext fixture in output/logs, temporary
  synthetic credential removed after the test.
