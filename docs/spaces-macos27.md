# Spaces (virtual desktops) — macOS 27 reference and native Veyra

Research date: 2026-12-22. This is a companion to
`window-overview-macos27.md`. No Spaces interface exists in the approved
HTML V41; new UI follows measured Golden Gate release footage instead.
Do not change V41.

## Behaviour — primary Apple macOS 27 guide

[Apple, Work in multiple spaces on Mac (explicit macOS 27)](https://support.apple.com/en-ie/guide/mac-help/mh14112/27/mac/27)
specifies the following:

* Only windows belonging to the current desktop are visible in ordinary
  desktop operation. Mission Control previews desktops in its Spaces bar.
* Enter Mission Control; Add creates a space (Apple supports up to 16).
  Click a particular miniature to switch to that desktop.
* Ctrl+Left/Right navigates to adjacent desktops. Apple also documents
  horizontal gestures. Ctrl+Up activates Mission Control; in it, moving
  the pointer to the top edge reveals the previews.
* Move a real window to a different desktop by dragging its preview into
  the target thumbnail. Dragging onto a full-screen app belongs to Split
  View and is outside ordinary-desktop scope.
* Hover a desktop miniature and click the revealed Delete button.
  If it contains windows, those windows must move to an existing desktop.
  Closing a desktop MUST NOT close its apps/windows or discard contents;
  Apple does not specify the exact recipient desktop in the guide.
* When switching to an app, default macOS policy jumps to a desktop
  already containing that app's windows. Apple's optional app assignment
  settings, per-space wallpaper, full-screen/Split View spaces, automatic
  reordering, and multi-display workspaces are separate features.
  Do not imply unsupported functionality through decorative controls.

Apple's source assets for the two controls:
[Add](https://ipcdn-web.apple.com/assets/v2/web/0851001a-1fe3-4251-ad8e-83a322380ade)
and
[Delete](https://ipcdn-web.apple.com/assets/v2/web/b360bef1-7e0d-4ccd-8fac-3f538dd0aeb2).
Both are 60×60 transparent PNGs. Add is a thin gray plus with round ends.
Delete is a neutral gray circular outline with an X, all rounded ends,
not a filled red macOS window traffic light. These guide glyphs do not
reveal actual hover button placement or point size.

## Measured real video — November 24, 2026

[MacMost, Multitasking On Your Mac With App Exposé](https://macmost.com/multitasking-on-your-mac-with-app-expose.html)
([YouTube](https://www.youtube.com/watch?v=sV_KTtjC1BQ)).
Actual released-era Golden Gate UI, light appearance, default wallpaper.
The title/date and desktop November 3 timestamps support the release era,
but the exact point build is not shown. Native exported frame 2560×1440;
inferred 2× logical size 1280×720. All measured positions below are from
the downsampled 1280×720 frames, not Apple's internal constants. Red
keyboard labels and white click rings in the tutorial are NOT native UI.

Evidence in temporary local folder `/tmp/veyra-overview-mac27.uxwfph/`.
Use native originals (`.png` without `-1x`) at 2× and the `-1x.png`
comparison images for corresponding logical-size boards.

| Capture | Nominal source position | Observed state |
| --- | --- | --- |
| frame-6-1x.png | 01:10 | Collapsed strip with one Desktop |
| frame-34-1x.png | 01:38 | Expanded single Desktop, plus hover wallpaper reveal |
| spaces-35.2-1x.png | 01:39.2 | Adding third desktop, entering miniature slides in from right |
| spaces-36.5-1x.png | 01:40.5 | Expanded three spaces, Finder preview hovered |
| spaces-37.6-1x.png | 01:41.6 | Drag in flight: Finder window over Desktop 2 |
| frame-38-1x.png | 01:42 | Same dragged-window preview over target |

### Collapsed bar

* Whole screen width; height 40 logical px; ordinary menu bar hidden.
* Single active desktop small tinted chip x603..679, y8..32
  (76×24, radius ~6), text ~14 px regular dark in light theme. Text
  “Desktop” for one desktop; multiple desktops numbered.
* Plus at x1254,y20 (~26px from right edge), drawn as naked thin dark
  20×20 glyph on wallpaper-derived frosted material, not opaque capsule.
* Normal Dock stays visible. Actual windows remain non-overlapping in
  Mission Control. No fullscreen dimmer; wallpaper underneath remains
  visible and sharp.
* Multiple collapsed-label geometry verified separately in the Oct27
  recording below: active chip for “Desktop 1” W86×H24; the two label
  centers differ by 88px, with ≈2px gap between equal padded cells.
  Inactive text has no background. For larger counts, maintain
  text-derived widths and centered group, shrink/scroll at narrow
  bounds without inaccessible controls.

### Expanded bar

* Strip y0..146 at 1280×720; no separate menu bar. Background is
  strongly spatially smoothed wallpaper tint with visible warm/cool
  gradients across the width, not a generic gray fill. A fine edge and
  faint shadow at the bottom. Underlying wallpaper remains sharp.
* Three desktop thumbnails exact visible rectangles:
  (368,28,160,90), (560,28,160,90), (752,28,160,90). Group center x640,
  pitch192, gap32. Width proportional to desktop screenshot aspect
  ratio; heights are equal. Each thumbnail shows the actual desktop
  wallpaper and normal unscaled-window arrangement, not its Mission
  Control preview packing. The empty desktops show only wallpaper.
* Active thumbnail outside blue outline ~3px, outer x365..531,
  y25..121, round corners ~3–4px. Inactive thumbnails do not have a
  card-like frame or white background. Labels “Desktop 1”, etc. are
  horizontally centered below corresponding thumbnail, nominal 13px
  dark regular, around y125..136. No large pill behind each expanded
  title.
* Plus center x1254, y78; same narrow 20px glyph. When cursor nears
  this region, a wallpaper-only miniature partly slides from the right,
  x1200..1280, y32..122; the plus is drawn over it. This plus-preview
  also appeared during active window drag elsewhere over the strip.
* Creating a desktop actually inserts a new mini from the right,
  slides it toward group, and re-centers previously present thumbnails.
  Active desktop remains current. Its title goes from unnumbered to
  numbered as others are created.
* Main window previews reflow below strip (in this example their nearest
  top reached y185, ~39px below strip). Dock begins y648, windows end
  near y634 giving ~14px bottom gap.
* Deletion hover: the November 19 video below verifies the ordinary
  desktop close button (not the differently styled full-screen exit).
  A 22px solid white circular disk is centered at the top-left corner
  of the preview and sits in front of both the blue selection rim and
  the thumbnail, with a soft shadow and a tiny rounded gray X.

### Drag state

The Finder source preview at y185, approximately 224×106, disappears
from the main preview set during the drag. It follows the pointer and
shrinks to approx 137×65 as it moves over the target mini (Desktop 2).
It retains the real Finder content, aspect ratio and front-most z
placement; the pointer is within it and target wallpaper visibly
darkens relative to the identical empty Desktop 3. At this point the
ghost overlaps and extends beyond the target thumbnail and its title,
rather than looking like a fake window painted into the thumbnail.
Source/main layout remains where it was while dragging. On a committed
drop transfer the real window, refresh source/target membership,
preserve existing windows, and keep the current workspace unless the
user explicitly switches. Cancel or release outside a valid target
restores the original placement; no accidental application activation or
click-through.

### Animation (sampled at 10 fps)

`spaces-strip-motion.jpg` is a contact sheet of the top 160 logical
pixels; `spaces-action-sheet.jpg` shows full screenshots. Both from
the actual November 24 clip at clip-relative t30..43 (source nominal
64s+). Frame timing is approximate because of stream-copy seek and
100ms/frame sample; not a reverse-engineered Apple easing curve.

* Strip expands 40→146 with thumbnail emergence and real-window reflow
  in roughly 250–350 ms, rather than a hard cut. Expanded strip remains
  open even after pointer leaves into the overview body (Nov24
  `spaces-36.5-1x.png`, pointer over Finder at y240; also Nov19),
  so it is sticky for that invocation rather than hover-only.
* Plus-hover preview slides into view in roughly 200–300 ms.
* Click Add: new mini enters from the right edge and center group
  adjusts in roughly 300–400 ms; overview and Dock stay.
* Window drag position follows pointer continuously, scales down as
  pointer reaches target. Use actual presentation geometry for hits;
  a stale thumbnail must not move a different window.

## Second measured real recording — November 19, 2026

[MacMost, Should You Use Split View Or Window Tiling?](https://macmost.com/should-you-use-split-view-or-window-tiling.html).
Chapter “Mission Control And Spaces” starts 00:34 and explicitly
demonstrates adding an ordinary second desktop, dragging real windows
between two desktops, moving with Ctrl+Arrow, and selecting thumbnails.
October 31, 2026 timestamps are visible on screen; publish date
November 19. Actual Golden Gate release-era Mac, exact point build
not shown. Light appearance only.

Evidence under `/tmp/veyra-spaces-mac27.35obTd/`:

* `split-spaces.mp4`: native screen footage, 1280×720 HLS encoding,
  nominal source clip start 00:32; `split-spaces-contact.jpg` samples
  one frame per second.
* `split-spaces-1440.mp4`: 2560×1440 original-quality HLS video,
  nominal source clip start 00:48; frames `split-native-17.png`,
  `split-native-19.png`, `split-native-20.png`, `split-native-21.png`,
  and `split-native-22.png` with `-1x.png` counterparts.
* `split-native-22.png` (source ≈01:10) captures a close-button hover
  without the red keyboard tutorial overlay. The presenter picture is
  at bottom-right and does not affect the top strip. Direct comparison
  `close-strip-1x.png` is a native-derived clean crop, 1280×146;
  `close-detail-2x.png` is an exact original physical-resolution crop.
* The two thumbnails are x464..624 and x656..816, y28..118;
  expanded bar H146 and pitch192 match the November 24 footage.
  Active Desktop 2 hover disk center x656,y28, bounding box
  x645..667,y17..39 (D22 logical), solid white fill and soft shadow.
  X glyph is small (~8×8 logical) and gray. The selected thumbnail's
  blue outline still visible; active desktops may be deleted when at
  least one other desktop remains. This measured actual native state
  takes precedence over schematic Apple help-glyph form.
* `split-33-1x.png` (source ≈01:05) shows ordinary desktop switch in
  progress. Two full desktop planes translate horizontally in opposite
  direction to requested navigation; wallpaper and menu bar translate
  with them. A dark gap around 64 logical pixels separates them at the
  sampled midpoint. Both sides remain meaningful desktop content.
* `keyboard-slide-motion.jpg`, 10fps: approximate Ctrl+Arrow
  transition duration ~300–400ms in each direction, clip-relative
  t31.5–31.9 and 32.8–33.2 (source start ≈32s). First row near
  t29.6–29.9 separately shows clicking another desktop miniature in
  Mission Control: target miniature/plane grows from the top thumbnail
  to the full regular desktop over ~250–350ms. Do not claim exact
  easing from this edited footage. In this recording the normal Dock
  is auto-hidden, while visible in Mission Control; this is a setting,
  not a reason to override Veyra's existing Dock visibility.
* `overview-click-switch-motion.jpg`, 10fps, shows target miniature
  updates after a committed drag of Notes to Desktop2, then original
  overview window packing reflows to show remaining real windows.
  Another click enters the chosen desktop. No fabricated previews.

## Third release-era recording — October 27, 2026

[MacMost, How To Combine Apps In Stage Manager And Other Advanced Techniques](https://macmost.com/how-to-combine-apps-in-stage-manager-and-other-advanced-techniques.html),
chapter “You Can Use Mission Control With Stage Manager” at 10:24.
This demonstration is published October 27 and displays an October 5,
2026 desktop date. Stage Manager is active outside Mission Control;
the native Mission Control itself shows the ordinary windows. Exact
point build is not displayed. Light appearance.

* `/tmp/veyra-spaces-mac27.35obTd/stage-spaces.mp4` is 1280×720
  footage from nominal source 10:23. `stage-10-1x.png` at ≈10:33
  cleanly shows two collapsed ordinary desktops in Mission Control
  (the presenter overlay is bottom-right, not part of UI).
  Native 2560×1440 source frame `stage-native-2.png`; native-derived
  comparison `stage-native-2-1x.png`, clean 1280×40 strip crop
  `collapsed-two-strip-1x.png`.
* Full bar H40 px. Active “Desktop 1” chip rectangle x553..639,
  y8..32, W86×H24, radius ~6; text x564..628.
  “Desktop 2” is plain dark regular text, x650..718.
  Label centers x596 and x684, pitch88. This implies a padded
  cell width around text+20px and ~2px gap, centered group of ~174px.
  Plus remains naked at x1254,y20.
* `stage-36-1x.png` independently shows the same collapsed state before
  expanding to drag Mail. Horizontal desktop transitions in that
  video also show entire desktop planes slide with a black gap,
  corroborating the November 19 observation. The October expanded
  state in `stage-native-3-1x.png` shows H170 with miniatures y52,
  consistent with earlier Sept screenshot; both November 19/24
  examples agree H146 and y28. Use the later geometry; do not assert
  the cause of that earlier/source-dependent difference.

## Corroboration, gaps and excluded sources

[512 Pixels release-era screenshot collection](https://512pixels.net/projects/aqua-screenshot-library/macos-27-golden-gate/)
includes [Mission Control PNG](https://media.512pixels.net/downloads/macos-screenshots/27/27-Golden-Gate-Mission-Control.png);
native 2816×1762 showing four mixed Spaces. Screenshot date September
10 predates public release, likely RC. At inferred 1408×881 its
expanded strip is ~170 px, desktop mini ~145×90 (different aspect
ratio), labels below, blue border and naked right-edge plus.
Use only as corroboration, not as definitive current release sizing.

Public October 26 [27.2 QuickTime screen recording](https://www.reddit.com/r/MacOS/comments/1xgbdfq/macos_272_mission_control_terror_is_over/)
and September 27.0 [recording](https://www.reddit.com/r/MacOS/comments/1whesx6/mission_control_in_27_golden_gate_is_a_mess/)
were located but Reddit media CDN returned 403, so video frames were
not verified. October 14 [27.2 Developer Beta 4 slowed animation](https://www.reddit.com/r/MacOSBeta/comments/1x5l0nb/mission_control_space_switching_frame_by_frame/)
has same media limitation and is explicitly beta/slow-motion, not a
valid absolute release timing source. Do not replicate reported bugs,
ghost thumbnails, bad focus changes or FPS-dependent timings.

No verified current dark release capture was found by targeted search.
Dark treatment uses the same measured geometry and adaptive theme
colors; exact dark parity and true physical-monitor timing remain
unverified. Do not present older Tahoe examples as current 27.
