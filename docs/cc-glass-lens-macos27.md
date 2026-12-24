# Control Center glass: paired reference optical study

2026-12-22. User rejected the previous visual result. This study supersedes the **single-gray-value material interpretation** in settings-cc-visual-macos27.md; not a certification of any revised renderer. The correct target is the appearance of the original material over **the same real backdrop**, including deformation, shared diffusion, saturation, directional edge and shadows. The approved V41 file and unrelated effects remain untouched.

## Actual paired reference

Source: the user's [MacMost October 7, 2026 video](https://www.youtube.com/watch?v=qRZpdZSdygI), [source article and public embedded video](https://macmost.com/how-to-tame-liquid-glass-on-your-mac-in-macos-golden-gate.html). Post-public release Golden Gate (minor build not stated). Native 2560×1440 at 30fps, inferred logical 1280×720, original HLS four-second segments. No AI reconstruction or imitation used as original.

| File under /tmp/veyra-cc-lens-study | Actual source |
| --- | --- |
| closed-frame-110-2x.png | segment13 frame110, ~55.667s, no CC or Notification Center |
| open-66_00-2x.png | segment16 frame60, ~66.000s, CC settled |
| closed-frame-110-1x.png and open-66_00-1x.png | Downsampled once to true logical 1280×720, not enlarged 1× |
| pair-1x.png and pair-true-2x.png | same-region original closed/open (logical x950 y70 w320 h560), 1× and actual source 2× |
| initial-appearance-96_27-2x.png, initial-appearance-96_27-1x.png, initial-glass-slider-2x.png | initial Appearance slider before first change, segment24 frame8 around 1:36.27. Center notch, 50% across allowed thumb-center travel. |

The original scene has aligned Notes/Finder windows, wallpaper and text layout (the clock reads 12:13 in both), but the cursor moves from body text to menu bar and a temporary scrollbar disappears. The background behind CC is itself intentionally altered over a broad area, so do not incorrectly register the two images by aligning already-blurred text. Compare the exact common coordinates. The author does NOT change material until ~1:44 in the video: the original 66s sample is **actual mid-tint**, not maximum-clear/tinted. [9to5Mac release comparison Sept22](https://9to5mac.com/2026/09/22/macos-27-gives-you-more-control-over-liquid-glass/) separately confirms mid is Golden Gate's default. Later 2:28, 2:40, and 6:18 samples in the video use altered material settings and cannot all be treated as identical default reference.

These are private visual QA fixtures of public recordings, not Veyra wallpaper assets or production dependencies. Do not incorporate the author's Notes, imagery or frame into distribution. Latest rejected native result: `/tmp/veyra-visual-polish-final.mrdS1U/Veyra_CC_glass_refinement_1x.png` and `{light,dark}/normal/cc-{backdrop-before,over-window}.png`. Repeated tint/white rim tweaks did not reproduce the depth: the first halo variant has bright white glow regardless of underlying color, and final variant stays too matte with nearly linear backdrop passage through tiles.

## Shared background diffusion (not a visible rectangular panel)

Actual Notes window edge at x1117.5 shows how glass and broad background interact. Measured blue-channel transition 90%→10% normalized to local plateaus (approx due wallpaper texture, text, HLS). Closed 0.9–1.3px in many sampled rows, open gap width 7–8px (y362–370, 439–448, 518–524), tile Display core 10–18px (y390–407, 425–433) with center still close x1118. The white-to-orange color transition spans a visually broader ~20px including lower-opacity tails. Thus a separate low-radius broad diffusion is already present in the CC gaps; additional true per-tile refraction operates on top. A blur pass clipped independently to each tile only is incomplete. The original does **not** show a hard-edged rectangular uniform backing at ordinary material settings.

At y440 outside tile gaps, original white content is RGB255 with CC closed. Open:
- x875→248, x900→245, x925→237, x940→236, x950→234, x960→234, x970→229, x1000→225, x1060→223, x1090→223.
- Main tile left x973. White dimming/softening has extended ~100px left with gradual falloff, not a sharp shadow or full-screen wash.
- At y650 below controls/footer, x1110 remains ~234 (raw255), diffused background gradually returns.
- Near y440 or y518 text strokes in gaps visibly softened compared to closed; this is not tile interior opacity or a dark border.

Implementation inference: a bounded feathered background field covering this floating cluster plus margin, mixed according to distance/shape, then individual rounded lens controls. Approximate 10–90 width7–8px corresponds Gaussian sigma~3px in logical coordinates; an interior transition 10–18px means ~4–7px effective, not exact Apple kernels. Artifacts at 2× should use physical sampling and preserve smooth logical radius. Apply effects only in CC and only while it is open, avoid adjacent controls sampling each other's composited content. Do not globally change Dock/popups/window shadows or render full-screen blur every idle frame.

## Nonlinear color adaptation, not uniform coating

Exact matched median RGB samples of raw closed and opened 1× scenes, patches avoid foreground labels/icons:

| Patch (x,y,w,h) | Clean | Glass |
| --- | --- | --- |
| Display white (1045,395,24,10) | 255,255,255 | 176,176,176 |
| Display warm (1158,391,22,11) | 133,75,19 | 129,67,6 |
| Media sky (1181,110,35,19) | 71,98,136 | 61,89,129 |
| Media red/orange (1209,160,34,11) | 112,38,7 | 121,43,12 |
| Sound rocks (1167,470,26,12) | 50,52,48 | 62,62,64 |
| Focus warm (1231,314,14,8) | 199,132,55 | 170,102,18 |
| White gap (1043,440,30,5) | 255,255,255 | 223,223,223 |

These are *not* shader coefficients: underlying blur and refraction change the local sample. They demonstrate that the material's high white value is substantially attenuated, dark muted rocks can lift, and color contrast of sky/bridge remains clearly visible. A simple multiplier or a gray overlay fitted to the white patch will incorrectly reduce the warm/blue chroma and dark detail. Avoid near-white fog over colorful backdrop and near-black coating over flat dark areas. Relative saturation (channel max−min) in these examples: Display warm raw114→123, Media sky65→68, Media warm105→109, Focus warm144→152. Mild/conditional chroma preservation/enhancement can be tested against same-scene samples, not assumed in every pixel.

## Real directional lens and rim

Source true 2× board makes the optical distinction clear: Wi-Fi tile upper rim contains a refracted bright strip from the white Notes window, lifted into an area where the actual clean underlying background is blue sky; subsequent dark blue strip/softened boundary is distinct, then white interior. This creates depth even over an otherwise flat background.

At x1055 logical, actual Wi-Fi tile upper edge y70. Clean sky around y70–84 approximately RGB78,107,147, white window starts at y86. Opened vertical samples:

| y | Opened RGB |
| --- | --- |
| 68 | 67,95,132 |
| 70 | 231,234,236 |
| 72 | 177,176,176 |
| 74 | 177,179,180 |
| 76 | 159,164,175 |
| 78 | 110,126,148 |
| 80 | 88,108,135 |
| 82 | 83,104,136 |
| 84 | 97,117,142 |
| 86 | 126,139,152 |
| 88 | 149,150,159 |
| 96 | 247,248,251 (foreground title; exclude from material metrics) |
| 98–102 | about 172–173 gray subject to foreground/AA |

This shows strong near-edge inward sample redirection/fold (plausible order **12–16 logical pixels** near critical upper rim) and return toward ordinary sample in core, not a claim that Apple's private displacement shader is known. Bright rim combines specular/material response and refracted content. For colorful sides specifically, original Display top x1196 y374 [209,141,84], interiors [116,58,12]; a colored edge, not constant white outline. White side x1050..1059 y374 peak246 then 200,188,185,182,181,180,178,176 over next ~8px. Bottom has similar one-pixel peak247 and inward rolloff. The detailed *two-layer* effect (lens displacement, soft edge highlight/rolloff) is more important than matching one peak value. Rim color and intensity must follow actual sampled backdrop, body lighting and normal direction, preserve readable glyphs.

Another feature correspondence: Media tile background bridge roof diagonal measured as red-minus-blue hue crossing over same scene, x1185–1235 moves up roughly 2–4px (at x1185 raw162.4→158.5, x1220 raw142→139.5), x1260 near right edge raw122.6→127.5 (opposite sign, ~5px). At x1265 crossing shifted much farther but rim/AA and chroma make the exact result unreliable. This supports gentle center deformation and increased nonlinear edge warp, not a simple uniform translated Gaussian blur. Do not overmagnify tile centers or produce a new staircase; test warped high-detail background and white-window boundary from actual reference before declaring done.

## Dark evidence and primary source context

Apple's [Golden Gate official feature page](https://www.apple.com/os/macos/) confirms revised refraction and contrast and customizable glass intensity. [WWDC26 platform talk](https://developer.apple.com/videos/play/wwdc2026/102/) confirms stronger diffusion of complex content in the new release. [WWDC25 Meet Liquid Glass](https://developer.apple.com/videos/play/wwdc2025/219/) explains separate depth, shadow, highlights, refraction and adaptation principles, not exact Golden Gate coefficients. [HIG Materials](https://developer.apple.com/design/human-interface-guidelines/materials) provides design distinctions; not a replacement for actual released pixels. [Accessibility Display settings 27](https://support.apple.com/en-euro/guide/mac-help/unac089/27/mac/27) explicitly distinguishes reduced transparency.

Verified dark Settings screenshots remain useful separately, but no true **matched dark released main CC** with known midpoint material was obtained after targeted searches in English/Japanese/German and public review/tutorial checks. MacMost paired Freeform light/dark Toggle (Sep8, before Sep14 public release) has actual pre-public footage over the same canvas, saved in `/tmp/veyra-settings-cc-visual/macmost-{light,dark}-cc-candidate-1x.png`; its dark near-flat canvas24 becomes tile41–42 while gaps remain24. Treat as corroborative diagnostic only: pre-release and cannot set final dark parameters. Current release article about reduced transparency (gallery-ryna Sep26) explicitly has accessibility override, not usable as normal material; old Tahoe screenshots reused by AbilityNet likewise unsuitable. Release27.2 MacFieldGuide sample has rich color and exact geometry but theme and opaque setting unknown, no closed paired scene. Do not assert dark pixel equivalence or recolor accepted dark based on light values alone.

## Acceptance

Check actual native renderer with matching clean underlay at equal 1× and true2×, not only on normal Veyra abstract wallpaper. Confirm body color/texture, foreground legibility, cross-gap field, local directional rim and measured distorted feature correspondence; compare complete images visually. Then verify arbitrary real native windows/wallpaper and dark/compact modes, no unintended other UI changes, no halos/staircase and no frame-time regression. Report remaining differences and unknown dark fidelity instead of claiming exact Apple shader parity. The paired reference does not prescribe one specific shader algorithm or private system implementation.

## Supplement: actual opening/closing motion

Original 30fps contact sheets (each cell native logical crop, chronological left to right) `/tmp/veyra-cc-lens-study/open-motion-frames31-46-1x.jpg` and `close-motion-frames97-108-1x.jpg`. Time uncertainty one video frame (~33ms). Opening captured from **Notification Center**, not a standalone initial CC open: at 65.033s NC begins horizontal dismissal, by 65.167 broad underlay blur appears, CC enters around 65.233 at near-final positions. Flat Display white sample changes 232→207→191→186→181→178→176 by 65.433, ~200ms CC phase, ~400ms total NC→CC transition. No evidence for a giant whole-panel slide.

Independent close: last settled frame97/87.233s; frame98/87.267s background gaps become sharp while local tile lenses briefly remain. Tile white sample 175→182 (87.300)→211→232→244→249→252→253 by 87.533s. Most fade occurs in ~200ms, entire visual transition ≤267ms in this recording; broad diffusion and tile translucency have separate timelines. Exact clean post-close `closed-post-87_667-{1x,2x}.png` (clock advanced to 12:14; same window layout and wallpaper) is an alternate holdout fixture. Outside-left x0..829,y30..689 mean RGB absolute error vs open is 0.80 for post-close instead of 1.55 for pre-open, due video compression/cursor and tiny dynamic scene differences. Main paired measurements above use the original named pre-open frame to remain reproducible. Do not extrapolate exact isolated-open timing from NC transition or introduce motion changes into unrelated surfaces.
