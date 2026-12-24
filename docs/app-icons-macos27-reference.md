# Application icon visual evidence: macOS 27 Golden Gate

This audit compares rendered Finder, Notes and System Settings app artwork.
It does not alter the immutable V41 HTML or declare Apple software/artwork
freely redistributable. The app-icon style is distinct from system appearance.

## Sources and provenance

* [MacMost, Multitasking On Your Mac With App Exposé, 24 November 2026](https://macmost.com/multitasking-on-your-mac-with-app-expose.html)
  ([video](https://www.youtube.com/watch?v=sV_KTtjC1BQ), ~04:58–04:59).
  Actual released-generation macOS 27 screen, light appearance, default
  colorful app artwork. Desktop clock shows November 3; point build is not
  visible. Original video export 2560×1440, logical 1280×720 inferred from UI
  geometry; compressed HLS, not original framebuffer or source icons.
  `/tmp/veyra-overview-mac27.uxwfph/switcher-24.png` gives Finder and Notes
  body approximately 208×208 physical pixels, cropped to 220×220 including
  the narrow edge.
* [512 Pixels Golden Gate screenshot collection](https://512pixels.net/projects/aqua-screenshot-library/macos-27-golden-gate/)
  ([original Finder/App Switcher PNG](https://media.512pixels.net/downloads/macos-screenshots/27/27-Golden-Gate-Finder-App-Switcher.png)):
  original 2816×1762 MacBook Neo screenshot, date visible September 9,
  before September 14 release. RC/late beta evidence only. System Settings
  app icon has approximately 208×208 physical-pixel body; its gear is a
  3-spoke silver ring with many rounded teeth around a dark recessed gear.
  `/tmp/veyra-overview-mac27.uxwfph/512-Finder-App-Switcher.png`.
* [How To Simply MacBook Neo feature comparison](https://howtosimply.com/guides/what-the-macbook-neo-cant-do/):
  actual MacBook Neo dark appearance, macOS 27.2 (26B123), October 27 2026,
  original 2816×1762 WebP `/tmp/veyra-settings-v41.HQhKws/display27_2-dark.webp`.
  Dock Finder, Notes and System Settings retain colorful default appearance,
  visible body about 76×76 physical pixels (38 logical).
  Screenshot WebP has no embedded ICC metadata, so treat as ordinary sRGB
  with compression/chroma resampling uncertainty.
* [Apple MacBook Pro User Guide, appearance and icons](https://support.apple.com/en-eg/guide/macbook-pro/apda66a73c14/2026/mac/27):
  UI Light/Dark/Auto and icon/widget style are separate settings. Do not
  recolor app artwork when window appearance changes. Apple's separate
  Dark/Clear/Tinted icon styles are not implied by dark OS appearance.
* Reference raster: [zagnut531/macOS-27-Icons, pinned commit f5d2e911, Beta 5](https://github.com/zagnut531/macOS-27-Icons/tree/f5d2e9117058e370ca99ed7d9ca4a59769e0a3c7/Beta%205).
  Three reported MacBook Air exports, 1024×1024 straight RGBA, all with
  embedded `kCGColorSpaceDisplayP3` ICC and cICP (12,13,0,1). Their last
  listed folder is Beta 5; later listed revisions updating other apps
  do not independently prove that these three files are identical to 27.3
  exports. SHA-256 of downloaded reference files:
  - Finder.png: `34565c3ac64f6c70a24eb7e03d34a6b41c46753e6f582dbcb1c8b8a373864e5a`
  - Notes.png: `90a01735f5ae908017f58343de92ec401b44a8206c8810739ac537d8144116c3`
  - System Settings.png: `e112e099cb146f76cfada05c8107160225e8e7ba064f29f8175980d99b1e33eb`

## Color-managed same-scale comparison

Do not compare raw Display P3 byte values to sRGB screen recordings.
In the unconverted Finder export, blue surfaces look noticeably muted
relative to the actual recorded Finder. That is principally a color-space
issue, not evidence for painting the artwork a different color.

Used LittleCMS 2 to convert the source's embedded Apple RGB profile to
sRGB, relative colorimetric intent, copy alpha flag. The 1024×1024 alpha
plane was verified unchanged byte-for-byte. No guessed color correction,
new authored shape, tint, shadow, thresholding or crop applied to art.
Opaque body bounds `[100,924)` in both axes; nonzero-alpha shadow bounds
`x=[67,957), y=[75,965)`. Retain full artwork canvas including transparent
padding/shadow unless measuring the actual visual body specifically.
The app-switcher 208px body corresponds to ≈258px full icon canvas.

Comparison: Lanczos resize converted full canvas to 258px; align to
220px reference crop. Exclude alpha<240 and erode opaque mask by 2px in
all four axes. RGB MAE is mean absolute channel difference in 8-bit levels;
median residual is reference minus converted asset. Do not treat compressed
video as exact colorimetric truth or use this as identity proof.

| Actual rendered reference | Raw P3 RGB MAE (diagnostic) | Managed sRGB RGB MAE | Median residual RGB |
|---|---:|---:|---|
| Finder, Nov24 released (video) | 18.08 | 4.39 | 0, −1, −1 |
| Notes, Nov24 released (video) | 4.90 | 1.53 | 0, 0, 0 |
| System Settings, Sept9 RC PNG | 2.74 | 2.74 | 0, 0, 0 |
| Finder, 27.2 dark Dock WebP | 17.89 | 6.27 | −1, 0, −1 |
| Notes, 27.2 dark Dock WebP | 5.75 | 2.89 | 0, 0, 0 |
| System Settings, 27.2 dark Dock WebP | 6.58 | 6.58 | 0, −1, 0 |

Dark Dock comparisons fit 94px full icon width and ±few-pixel alignment,
giving ~76px opaque body. The different backdrop in comparison boards is
composited gray only for visual contrast; it is not a measurement of Apple
icon shadow. Minor anti-aliasing, compression and profile/scale differences
remain; native 1×/2× image fidelity must still be checked in Veyra.
Late Beta 5 candidates have highly consistent visible shape and color
with real later recordings, but source file identity on 27.3 is not verified.

## Local temporary review artifacts

These are reference analysis artifacts only, not bundled runtime artwork:
`/tmp/veyra-app-icons-ref/`

- `finder-release-nov24-2x.png`: actual native 220×220 crop (1707,610).
- `notes-release-nov24-2x.png`: actual native 220×220 crop (1974,610).
- `settings-rc-sep9-2x.png`: actual native 220×220 crop (1566,772).
- Corresponding `-1x.png` logical 110×110 downsampled crops.
- `{finder,notes,settings}-27_2-dark-dock-2x.png`: actual 88×88 crops
  from the 2816×1762 WebP at (96,1641), (1315,1641), (1828,1641).
- `release-vs-beta5-colormanaged-detail-2x.png`: left real release Finder
  and Notes / RC Settings (native 208px body), right profile-corrected
  Beta 5 exports at matching size; no upscaling of actual capture.
- `dark27_2-vs-beta5-colormanaged-native-2x.png`: top actual released
  dark Dock, bottom matched converted Beta 5.
- `release-vs-beta5-detail-2x.png`: *diagnostic only*, wrong raw
  color-space interpretation. NOT the appearance target.
- `{Finder,Notes,System Settings}-beta5-displayp3-to-srgb.png`: temporary
  profile-managed analysis outputs, not production assets or evidence
  of permission to redistribute.

No genuine optional Dark-icon-style exports or matching 27.3 original
system app icon files were located in this independent audit.
