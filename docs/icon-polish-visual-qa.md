# Icon polish visual evidence (topbar, Settings, Control Center)

Offline comparison companion: `tests/icon_polish_compare.py`. It takes
only existing native PNGs, not a live display/host app and does not
build or alter product code.

Once root has completed candidate capture, run:

```sh
cd <project>
python3 -B tests/icon_polish_compare.py --root target/icon-polish-20261223
```

The optional `--only topbar|settings|control|dock` runs one part.
The three generated boards are `topbar-before-after.png`,
`settings-icons-before-after.png` and
`control-center-icons-before-after.png`. The Dock exclusion witness is
`dock-pixel-comparison.json`.

* Topbar: original actual Golden Gate 2× reference crops saved during
  the read-only [status glyph audit](../target/icon-audit-20261223/topbar-audit.md)
  (actual 512 Pixels [Apple Menu screenshot](https://media.512pixels.net/downloads/macos-screenshots/27/27-Golden-Gate-About-This-Mac-Menu.png)).
  Native before/after 2× crops align each measured input icon anchor, and
  all display at common nearest-neighbor native-pixel zoom 4×. Additional
  actual native 1× strips are enlarged 2× and labeled. This is glyph
  inspection, not a claim of native 8× rendering or pixel identity with
  Apple.
* Settings: actual Apple category tiles from the prior
  [Settings icon audit](../target/icon-audit-20261223/settings-audit.md)
  using 512 Pixels Golden Gate reference pages. Before/after actual
  native Veyra screenshot crops use sidebar trace geometry and same
  logical scale. The optional dark1/dark2 candidate screenshots are
  included only when available; dark2 crop must be an actual 1528×1180
  native buffer. The category named Desktop & Dock is not the Dock itself.
  Different row selection/backgrounds in the reference aren't claims
  of icon difference. No Apple imagery copied into product artwork.
* Control Center: actual MacMost Golden Gate video frame (7 October
  2026, 1:06), captured in earlier read-only audit, and exactly matched
  private Veyra synthetic fixture captures at both real 1×/2×. Different
  Mac reference scene/background/color/state means silhouette comparison,
  not a claim that material/brightness or functionality is identical.
* Dock: strict native RGB comparison of entire bottom 65 logical pixels
  at 1× and 2×, from the same settled topbar-anchor fixture (not the
  different Settings/CC scenes). Records actual crop dimensions, pixel
  count, changed count, maximum and mean delta, changed bounding box.
  Even all-zero difference only warrants a statement about those equal
  tested settled frames, not all Dock states; source/artifact hash
  invariance and interaction regression remain separate evidence.
  If profile or pixel extents differ, the script rejects the match or
  reports differences rather than fabricating an equality claim.

The script is offline; no Cargo/build invocation, input injection,
network lookup or capture of the real desktop.

## Integrated acceptance 2026-12-23

- User authorized visual corrections to topbar, Settings, and Control Center, expressly excluding the actual Dock/app icons. The Settings category Desktop & Dock received the correct category symbol; actual Dock untouched. No fabricated AirPlay/route selection action. Original authored paths only.
- Final symmetric Nearby arc and shape corrections compiled; 636 workspace tests passed, 22 ignored, serial offline. `target/icon-polish-20261223/unit-final.log` / `build-final.log`. The actual five status menus passed opening/painting/closing in light 1× and compact dark 2×. Native Dock Preferences (private fixture) passed both themes, existing 5 settings persisted after restart. Actual dark Settings buffer 1528×1180 at 2× passed; current private CC preview rendered each scale/theme. Three comparison boards generated and visually inspected. No claim of Apple pixel identity, just targeted refinements.
- Dock exclusion: 22 previous source/asset SHA256 and 566 Colloid pack SHA256 all match. Exact RGB bottom strip comparison `dock-pixel-comparison.json`: light 65,000 pixels 0 changed, dark2 130,000 0 changed, total 195,000 equal. This is equality of the matched idle frames, not every possible Dock state. No actual Dock changes made.
- Latest actual nested launch candidate f8b3427614f9106e4e5cdd46cb7bc010223f5a938db8518cac41c11c29470fd2, settings e02950db9f43ca6ad59af1682b1c4e6dbb93a451e428d308c858f707063f85af, PID1574518 launcher1574512. Four native Colloid icons, US/RU/UA, audio-live, 1000×670 frame and GPU Dock glass verified. No host reboot and no user app opened/closed. Only old reproducible incremental caches removed (~0.5GB).
