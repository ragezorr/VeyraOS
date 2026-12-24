# Third-party application icon normalization: reference evidence

This is an independent visual/reference audit, not Apple's private
normalization algorithm and not a license for copying proprietary assets.

## What Apple actually describes

[Apple WWDC25 session 220, Say hello to the new look of app icons](https://developer.apple.com/videos/play/wwdc2025/220/)
explains the macOS 26-era design transition. At 03:46–03:57 Apple
describes recognizing suitable rounded rectangle artwork and adapting it
to the new template, rather than wrapping it inside a second tile. At
04:00–04:13, Apple illustrates a Photo Booth icon with a protruding lens:
the original exterior shadow is removed, then artwork is fitted inside
a neutral rounded rectangle. At 04:15–04:24, the manually redesigned
art fills the template instead. Apple does not disclose all shape
classification thresholds, shadow extraction details or per-icon
positioning algorithms.

[Current Apple app icon guidelines](https://developer.apple.com/design/human-interface-guidelines/app-icons/)
retain a 1024-square input, system-provided continuous rounded shape,
and appearance variants. Separate app-icon appearance modes are not the
same as light/dark application windows. Preserve publisher branding and
the original artwork; do not automatically recolor it on a theme change.

Official 4K HLS source frames captured directly into
`/tmp/veyra-legacy-icon-ref/`:
- `apple220-contact.png`: contact sheet of ten demonstration frames.
- `apple220-182s-4k.png`, `188s`: design grid examples.
- `apple220-228s-4k.png`: compatible Box rounded-square art.
- `apple220-242s-4k.png`, `248s`: original Photo Booth art.
- `apple220-252s-4k.png`: auto-adjusted Photo Booth art on its plate.
- `apple220-257s-4k.png`: side-by-side auto-adjusted vs authored.

The Photo Booth demonstration at 04:12 uses a 940×940px visible plate
(x=1450..2389, y=606..1545 in 3840×2160 export). Main red square is
740×741px (~78.7% of plate width). Combined art including the
protruding dark lens is ~784×784px (~83.4%). The protrusion makes
artwork margins asymmetric (approximately left 99/right 57px and
top 102/bottom 54px); no inference that every app gets the same
center correction. Background #d5d7d8, plate top near RGB (253,254,254),
sides/interior about (246,247,247), lower (238–242). The material is
soft neutral white frosting with a brighter narrow rim and a subtle
exterior shadow. This is Apple's explanatory 26-era slide, **not released
macOS 27 evidence of exact plate color or shape-classification thresholds**.

## macOS 27 geometry corroboration

The three 1024px macOS 27 Beta 5 exports previously audited in
`docs/app-icons-macos27-reference.md` have opaque body size 824×824,
100px margins. Finder alpha at threshold≥128 yields continuous
outer shape contour (relative pixel positions in 824px body):

| y from top | x inset from left |
|---:|---:|
|0|250|
|1|223|
|2|208|
|5|181|
|10|155|
|15|137|
|20|124|
|30|104|
|40|88|
|50|75|
|60|65|
|70|55|
|80|47|
|90|39|
|100|33|
|120|22|
|140|14|
|160|9|
|180|6|
|200|3|
|220|2|
|240|1|
|260|0|

This is not a conventional circle-arc corner of radius185. Shape appears
symmetrical and continuous, with a near-straight top beginning about 30%
inset and vertical side reached about 32% down. The specific device
render/alpha threshold and Beta5 source provenance limit assertions
about pixel-identical 27.3 shape. Scale to logical icon body, preserving
transparent margins and any intentional publisher artwork.

A [November 23 developer work report](https://stratara.ai/agent-notes/macos-26-27-app-icon-on-a-grey-rounded-plate-legacy-icns-drawn-on-apples-grid-stayed-off-it/)
documents grey plate on an actual macOS 27 Finder app with old square
art and reports 27.2.1 legacy compatible .icns examples without a plate.
Its paired tested before/after Finder screenshots were macOS 26.6.2;
they are not publicly attached. It could not isolate mask, edge opacity
and shadow effects. [Firsthand November 27 Golden Gate user report](https://www.reddit.com/r/MacOS/comments/1y76nls/is_there_a_way_for_apps_to_look_fuller_get_rid_of/)
also describes grey backgrounds after upgrading (Spotify/YouTube);
screenshot was unavailable to this audit. Therefore they corroborate
generic behavior on actual 27, not exact native contrast values.

## Actual released-generation mixed app Dock

[Andrew Tsai's Tips, install Blender 5.3.0 on Apple Silicon,
November 25 2026](https://www.youtube.com/watch?v=XIBGhuQQMmI&t=50s)
shows Golden Gate wallpaper and 27-era Finder layout; exact macOS point
release not stated/displayed. It is a public recording after release,
1440p60 stream selected, rendered by disposable browser in 1620×911
CSS viewport (x143,y56 in 1920×1080 screenshot). Crops therefore preserve
actual captured browser pixels but are not original macOS physical
framebuffer or proof of Retina scale.

- `/tmp/veyra-legacy-icon-ref/blender53-dmg-50_279-browser-scale.png`:
  settled Finder DMG, dark rounded Blender tile ≈88px body.
- `blender53-dock-contact.png`: actual launched Blender visible in
  Dock 01:00–01:11; rows after first are free of YouTube overlays.
- `blender-27release-dock-browser-scale.png`: 64×56 crop at
  browser screenshot (1326,905), source 01:05.874. Icon body ≈44px,
  same optical body size as native Finder/Settings.
- `battlenet-27release-dock-browser-scale.png`: same screenshot at
  (840,905), 64×56. Blue circular Battle.net art visible on neutral
  gray plate about 43×44px, colored art 33×32px, ~75–77% width/height.
  Plate top around (217,219,223), near side midpoint (198,201,200),
  bottom around (180,182,184); narrow subtly brighter rim. Compression
  and display resampling make values approximate. This is a useful
  actual 27-era third-party plate visual distinct from Apple's whiter
  26-era demonstration. [Historical Blizzard user report](https://us.forums.blizzard.com/en/wow/t/the-new-battlenet-icon/961784)
  documents the earlier flat round desktop icon (2021), but current
  raw Battle.net .icns and its precise native version not verified.
  Therefore automatic addition of this modern gray plate is plausible,
  **not proven** by the single screenshot.

## Blender is not a generic logo wrapping example

[Official Blender merged PR 154970](https://projects.blender.org/blender/blender/pulls/154970),
commit f1331c606b dated March 6 2026, added a layered developer-provided
Liquid Glass app icon. [Blender 5.2 LTS release](https://www.blender.org/download/releases/5-2/)
(July 14, 2026) lists it as supported on macOS 26+; it is not Apple
inventing the Blender-specific dark tile from the Linux logo.
Old commit dbe890dd3e is from September 2023, pre-Liquid Glass.

[Release source directory](https://github.com/blender/blender/tree/blender-v5.2-release/release/darwin/blender_liquid_glass.icon)
contains the editable actual logo SVG and Icon Composer JSON. Fill
is the dark warm RGB #18120c, automatic gradient y0→.7; layer-color
shadow opacity .8; translucency disabled. The publisher intentionally
uses a dark subtly orange/brown background for default and dark icon
appearances, preserves the logo and visually centers it.
[Bundle Info.plist](https://github.com/blender/blender/blob/main/release/darwin/Blender.app/Contents/Info.plist)
separates legacy pre-26 `CFBundleIconFile=blender_icon_legacy.icns`
from modern `CFBundleIconName=blender_liquid_glass` compiled asset.

- [Official 5.2 default preview](https://developer.blender.org/docs/release_notes/5.2/images/macos_icon_default.png)
  and [dark preview](https://developer.blender.org/docs/release_notes/5.2/images/macos_icon_dark.png);
  local `blender-official-default.png`, `blender-official-dark.png`.
  Preview at 1360×1360 RGB with icon body 1024px and background already
  composited, **not transparent drop-in raster**, not 27.3 capture.
- Editable official layers in temporary `blender-icon.json` and
  `blender-layer-Blender Logo.svg`.
- Actual November 5.3 DMG/Dock displays dark chocolate tile and flatter
  orange/blue logo, consistent with 27's reduced material depth.
  This is not the generic plate style.

## Implementation evidence boundaries

A suitable existing branded rounded body should not receive an
additional gray background or second inset. Arbitrary nonconforming
art should retain recognizable original colors/proportions and fit
within a single neutral continuous-corner plate, rather than stretching,
cutting meaningful elements, or recoloring the logo. The material
should have mild vertical tone change, narrow rim, and subtle shadow.
Use the same canonical artwork in every app presentation and cache
only style/size variants actually required. Avoid per-frame decoding,
invented adaptive hue, or reapplying masks to already normalized art.

Native current 27.3 classification and plate renderer are proprietary
and not measured exactly here. A generic Veyra fallback is a documented
approximation informed by official guidance and real 27-era visuals,
not full algorithm identity. App-specific official artwork, when
authorized and compatible with its redistribution terms, is a distinct
path from general normalization. No host app settings were altered.
