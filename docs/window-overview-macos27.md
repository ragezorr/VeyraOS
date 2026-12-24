# Window overview and app switcher — Golden Gate reference (2026-12-22)

The immutable AstraOS V41 HTML does not specify Mission Control, App Exposé or
the app switcher. The target for these new views is the actual macOS 27
behaviour and appearance, not a new HTML concept. Do not alter V41.

## Evidence and version limits

* [Apple Mac User Guide (explicit macOS 27)](https://support.apple.com/en-ie/guide/mac-help/mh35798/27/mac/27):
  Mission Control shows visible windows in a single layer; Spaces are a
  separate strip; Control+Up Arrow enters/leaves; Control+Down Arrow shows
  windows for the current app. [Desktop & Dock settings](https://support.apple.com/en-au/guide/mac-help/mchlp1119/27/mac/27)
  describe optional per-application grouping (not mandatory grouping).
* [MacMost, Multitasking On Your Mac With App Exposé, November 24, 2026](https://macmost.com/multitasking-on-your-mac-with-app-expose.html)
  ([video](https://www.youtube.com/watch?v=sV_KTtjC1BQ)). Actual native
  recorded screen, light appearance, default Golden Gate wallpaper;
  desktop clock/date show November 3, 2026. Published after release; exact
  point build is not shown. The 2560×1440 HLS video is real captured
  footage, not a mockup. All approximate logical measurements below use
  1280×720 (inferred 2×; physical pixel resolution of the export is known,
  exact recording/display DPI is not). Capture reference source times:
  01:10 (Mission Control), 01:14 (hover), 02:02 (App Exposé), 02:06
  (hover), 04:58–04:59 (Cmd+Tab). The red keystroke callout in this
  tutorial is NOT macOS UI.
* [512 Pixels macOS 27 Golden Gate screenshot collection](https://512pixels.net/projects/aqua-screenshot-library/macos-27-golden-gate/)
  uses an Indigo MacBook Neo. [3-app switcher PNG](https://media.512pixels.net/downloads/macos-screenshots/27/27-Golden-Gate-Finder-App-Switcher.png)
  and [expanded Mission Control PNG](https://media.512pixels.net/downloads/macos-screenshots/27/27-Golden-Gate-Mission-Control.png)
  are original 2816×1762 PNGs. Their dates September 9–10 visible on
  screen predate public release on September 14; treat as late/RC
  corroboration, not proof of November point release.
* [Mac keyboard shortcuts, Apple](https://support.apple.com/en-us/102650)
  documents app switching. [27.2.1 tested December 2](https://docs.tabevery.com/guides/cmd-tab-show-all-windows-mac/)
  describes the application switcher as one icon per app (not per
  window).
* [27.2 minimized-window reports](https://discussions-apple.com/thread/256357546/)
  and [27 recent-file reports](https://discussions-apple.com/thread/256371706/)
  are user reports, not Apple design specifications: minimized preview
  strip is absent in 27. In the November App Exposé frame there is no
  minimized/recent strip. Keep minimized windows accessible through Dock
  without fabricating a strip or recents. Do not replicate reported
  phantom windows, focus glitches or missing sessions.
* No released 27.3 dark-mode capture was located for these three states
  in the targeted search. All measured geometry comes from light
  screenshots. Dark palette adaptation is an approximation, not a
  verified one-to-one match. June beta forum switcher image could not
  be fetched (403); Tahoe screenshots are not substitutes for 27.

Local temporary comparison evidence (not bundled with the source):
`/tmp/veyra-overview-mac27.uxwfph/`.
The suffix `-1x.png` is downsampled from the native capture for
same-logical-scale visual review; it is not a separately captured 1×
display screenshot. Native original frames have no suffix.

## Mission Control

Primary capture `frame-6.png`, hover `frame-10.png`; at inferred 1×:

| Feature | Measured / observed |
|---|---|
| Top strip | Full-width, 40 px high; wallpaper-derived frosted band, replaces ordinary menu bar |
| Current desktop chip | 76×24 px around (603,8); r~6; black 14 px regular title |
| Windows | One layer; actual content and titlebars, staggered non-overlapping packing, proportional size and source position, not equal-sized fabricated tiles |
| Packing | Observed 11 previews occupy x18..1262, y79..634, gaps varying ~13–36px, Dock starts near y648 |
| Wallpaper | Visible and sharp behind windows; no obvious uniform dark/blur scrim |
| Dock | Retains normal glass and live icons; visible along bottom |
| Labels | No permanent label below each window; hovered title centered over thumbnail in gray light capsule |
| Hover | Solid-looking blue outside rim ~5–6 px; outer r follows rounded corners |
| Hover title capsule | Example x552..842, y319..348 (290×29 due long title), r14–15; neutral light-gray tint, black semi-bold ~14px, ~12–14px horizontal padding |

In the hovered example a preview spans x580..814 y248..420 and the
highlight extends to x574..820 y242..426. Closely matching geometry is
more important than drawing an unrelated grid. Preview rectangle must
preserve window aspect ratio and actual surface, not substitute fake
screenshot content. Single real desktop only: don't imply support for
additional Spaces via non-working plus buttons or thumbnails. Expanded
Spaces strip measured in the 512 Pixels example ~170 px at its 1408×881
logical screen; omitted until real workspaces exist.

## App Exposé

Primary `frame-58.png`, hover `frame-62.png` (1280×720 inferred 1×).

* No regular menu bar or Spaces strip. Actual wallpaper, Dock visible.
  Only the chosen app's windows remain, with real titlebars and content.
* Three representative same-app document window rectangles
  `(28,128,397,316)`, `(441,128,397,291)`, `(862,128,381,380)`.
  Shared top y=128 in this case; variable heights and original aspect
  ratios, horizontal gaps 16/24 px. Content region remains centered
  above Dock. Other window counts may use other non-overlapping layouts.
* White centered plain text labels under each preview, nominal 13px,
  top roughly 11px after preview bottom, subtle soft dark shadow for
  contrast, no backing chip/icon. Blue outside hover border same ~5–6px
  as Mission Control. No recent/minimized strip in the video.
* In the recording Ctrl+Down enters the active app view; Tab/Shift-Tab
  can choose other apps, arrows select windows, Return activates,
  Space temporarily enlarges the preview, and Cmd+Down from Cmd+Tab
  enters app overview. Implementation scope can omit gestures/zoom or
  app cycling if explicitly documented; no fake action targets.

## App switcher

Primary `switcher-24.png` and `switcher-25.png` (7 apps, over Numbers);
second corroborating `512-Finder-App-Switcher.png` (3 apps, over Finder
and Terminal). Both show the same centered geometry.

| Feature | Inferred 1× geometry |
|---|---|
| Body | Seven apps W980×H174, three W443×H175; formula W≈134×N+42, H≈174 |
| Corner radius | ~54–57px; round rect, not rectangular sheet |
| Position | Exactly centered horizontally and vertically |
| Icons | Visible art ~104×104px; pitch 134px; first center x+88 relative to panel; centers on panel midpoint y |
| Selection | Neutral translucent gray 120×120px rounded tile, radius ~33–35; not blue; artwork keeps same scale |
| Label | Only selected app; centered below icon, nominal 14px semibold black in light, baseline ~12px before bottom |
| Material | Actual local blur through the composed framebuffer; strongly translucent neutral pale gray; very subtle white rim, no global scrim/dimming, no static wallpaper sample |

The Terminal dark window behind the 512 Pixels light panel visibly
changes the panel's brightness, and the saturated Finder folders
remain strongly colored through it. Avoid making panel opaque, applying
unrelated gray wash or darkening the whole desktop. A compact screen
may require proportionate sizing; maximum real app count and fit
bounds must not leave invisible keyboard targets.

## Motion sampling

10-fps contact sheets `mc-motion.jpg`, `expose-motion.jpg`,
`switcher-motion.jpg` from the primary footage (clip offsets nominal;
HLS stream-copy seek and edited tutorial timing mean source inexact):

* Mission Control source ≈01:06.0–01:06.4: first noticeable geometry
  change at clip t2.1, movement t2.2, near settled t2.3–2.4.
  Approximate 200–350 ms, with source windows translated and scaled
  toward final positions and top strip appearing; no window fade-on
  placeholder.
* App Exposé ≈01:58.2–01:58.5: active app windows quickly separate with
  scaling, other windows clear, topbar fades and Dock appears.
  Approximate 200–300 ms.
* Cmd+Tab ≈04:57.4–04:57.6: center panel reveals within roughly
  100–200ms; sharply rendered surrounding windows remain visible.
  Selection changes do not resize icons/whole panel.
* These are measured approximate intervals at 100ms sampling, not
  knowledge of Apple's animation curve/parameters. Implement native
  rendering without polling when static; test actual presented frames,
  pointer hit areas and stale window cleanup rather than claiming
  timing fidelity from constants alone.

## Visual acceptance

Compare native captures in both Veyra themes side by side at equivalent
logical/physical scales, using current theme/icon/text treatment rather
than recoloring entire shell. Preserve V41 for previously specified
parts (including Dock). Record exact display/renderer and distinguish
test buffers (nested Xvfb) from physical monitor. This doc specifies
reference observations only, not an assertion of completed parity.
