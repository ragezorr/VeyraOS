# macOS 27 Golden Gate sliders — actual released reference

2026-12-22. This is the user's explicitly requested revision to the Settings Sound/Display slider appearance, **superseding the older V41 browser-native range control for these two settings**. V41 remains immutable and remains the acceptance target for unrelated chrome and controls. The difference is important: V41 has a blue round 16px thumb and an outlined 8px rail; actual Golden Gate Settings has a white horizontal pill and thin, unoutlined rail. Main Control Center is a third, different context, not the macOS keyboard HUD.

## Sources and reproducible captures

All screenshots were inspected, not reconstructed. Original WebP/PNG and video segments are unchanged. Pixel values below are estimates from actual compressed screen captures; a WebP/color-management pipeline is not an Apple source-color specification. Video/Retina scale is labeled. Temporary evidence directory `/tmp/veyra-sliders-macos27.2c3VmP/`.

| Reference | Provenance | Local file |
| --- | --- | --- |
| [Wada Digital Lab, Sound output/mute](https://en.wadadigitallab.com/blog/mac-oto-denai) | Physical MacBook Air M2, **released 27.3**, checked December 16, 2026. Light; source author redacted other device names. | `/tmp/veyra-settings-controls.LMfvDS/27_3-light-out-{mute-off,mute-on,volume-0}.png`, 1012×605 source crops; scale about 2× inferred from 936px card / known 468px logical, not declared |
| [Wada Digital Lab, Sound input](https://en.wadadigitallab.com/blog/mac-onsei-nyuryoku-dekinai) | Physical M2 Air **released 27.2.1**, English screens captured Dec11, light | `input27_2_1-light.png` 1000×490; inferred 2× crop |
| [Wada Digital Lab, Displays](https://en.wadadigitallab.com/blog/mac-gaibu-display-utsuranai) | Actual **27.2.1**, checked Dec11, English light | `display27_2_1-light.png` 1478×1480 native window source (logical ~739×740 at 2×, corroborated by 232px sidebar/468px group) |
| [How To Simply, Sound](https://howtosimply.com/guides/no-sound-on-your-mac-7-fixes-to-try/) | Physical MacBook Neo, **released 27.0.1**, Oct dark | `/tmp/veyra-settings-v41.HQhKws/sound27_0_1-logical.png` from original 2816×1762 Retina WebP →1408×881 logical; author's lime accent/wallpaper tint and yellow editorial outline are not system defaults |
| [How To Simply, Displays](https://howtosimply.com/guides/what-the-macbook-neo-cant-do/) | Physical MacBook Neo, **released 27.2 26B123**, Oct27 dark | `/tmp/veyra-settings-v41.HQhKws/display27_2-dark-logical.png` original Retina 2816×1762 →1408×881 |
| [MacMost, How To Tame Liquid Glass On Your Mac](https://macmost.com/how-to-tame-liquid-glass-on-your-mac-in-macos-golden-gate.html), [original user-linked video](https://www.youtube.com/watch?v=qRZpdZSdygI&t=31s) | Oct7, 2026, post-public-release Golden Gate, before 27.2 public; exact minor version undisclosed. Real light appearance recording. | Public embedded original source downloaded selected 4s HLS segments (`video15–18.ts, video36–41.ts, video94–96.ts`); decoded 2560×1440 at 30fps; `macmost-cc-01m06-2x-crop.png`, `cc-hover-152-0.25.png`, `macmost-cc-01m06-logical.png` |
| [Mac Field Guide 27.2](https://macfieldguide.com/releases/macos-27-2/) | Tested on **released 27.2**, reviewed Dec9. Theme not declared. | `macfieldguide-27_2-cc.png` original screenshot 630×1010 source, ~2× inferred; actual main Control Center settled, Sound max, Display unavailable |
| Wada 27.3 expanded Sound Control Center (same output article) | Physical 27.3 light Dec16 | `/tmp/veyra-settings-controls.LMfvDS/27_3-light-control-center.png` 652×490 source crop; scale inferred by 616px panel width →308 logical |

No old Tahoe image or simulator is substituted for a released Golden Gate capture. Exact current 27.3 full dark Settings and main dark Control Center are not available in the inspected sources. The released dark 27.0.1/27.2 images and current light 27.2.1/27.3 establish consistent control geometry; dark colors remain screenshot-derived approximations, not a claim of build-perfect current pixels.

QA 1× crops, all cropped directly or downsampled only from indicated Retina originals (no upscaled native Veyra render):

- `sound-output27_3-light-slider-logical.png` and `sound-output27_3-light-zero-logical.png` 251×28; source crop (452,384,502,56) at inferred2×.
- `sound-input27_2_1-light-slider-logical.png` 250×28; source (444,326,500,56) at inferred2×.
- `sound-output27_0_1-dark-slider-logical.png` 251×24; logical crop (879,528,251,24).
- `display27_2_1-light-slider-logical.png` 250×26; source (922,826,500,52) at2×.
- `display27_2-dark-slider-logical.png` 252×28; logical crop (881,389,252,28).
- `cc27-main-idle-logical.png`, `cc27-main-hover-logical.png` 295×141; native frame 2× crop →1×.

## Settings: measured slider geometry/materials

Common nominal shape is a 6px-high unoutlined rail, rounded ends r3; the thumb is a horizontal **20×16 logical** pill, radius8, off-white. Thumb center travels from x+10 to right−10. Filled rail ends under the pill; at zero there is no active rail, at full the blue fill meets the end under the pill. No chromatic/blue thumb or dark border. Native dimensions confirmed via light output (40×32 source), light input (40×32), Display (40×32), dark output (~20×16 incl antialias), dark Display (~20×16). Light rail inactive center #dedede (input #dfdfdf), active roughly #3175ef/#3273f0/#2f73ed from source. Light knob center #fdfdfd Sound, #fcfcfc Display, #fff Input. Small soft shadow: output lower edge #e0e0e0, ~2px below #ededed, ~5.5px below #f0f0f0, surrounding group #f5f5f5 (compressed source). Dark source knob center Sound #e2e1e0, Display #fffbff; inactive rail #464741 on tinted Sound and #3e3c3f on Display. Dark screenshot filled rail lime (#b4d360/#b8d55f) is the capture author's personalized accent, so Veyra keeps its accepted standard blue rather than copying the lime preference.

### Output volume

27.3 light source measurements, pixels before dividing by inferred 2×:

- Output & Input section title top. Card x38..974 (936 physical / ~468 logical), y61..351. Segmented control x58,y81,w896,h48 →448×24 logical. Equal Output/Input segments, blue selected. Header Name/Type row y149..206 and device rows y206..255, y255..303, y303..351 (~24 logical row). Selection spans whole list row; no random chevron/card selection. Show real device names, connection/default state or type only if backend exposes them.
- Separate volume/mute/balance card x38..974,y372..595. Output label left, min/max speaker glyphs outside. Rail x494..904,y402..414, approximately205×6 logical. Thumb x682..722,y392..424 at roughly50%. Mute checkbox source x850,y441,32×32 →16×16 logical, r4, on its own right-aligned line; label to right. At nonzero manual mute the entire rail/knob retains same pixels/blue fill; checkbox determines silence. At zero the thumb moves to left, track gray, Mute checked. Actual macOS has Balance row with Left/Right endpoints, but do not invent unsupported balance control.
- **Exactly seven tick positions**, inclusive endpoints: source x513.5,575.5,636.5,698.5,760.5,821.5,883.5 at y421.5. Each visible dot 4×4 physical / ~2×2 logical, with ±1 compressed edge pixel; colored ~#b4b4b4–#bababa core. Tick centers 6.75 logical px below rail center, span evenly between knob-center endpoints (not rail outer ends). At 0 the first is obscured by thumb/shadow, remaining six visible; at 50 middle is obscured. Dark dots gray relative to tinted group (~#575950), not accent. These dots are visual markers, **not six/seven allowed discrete volume levels**.

### Input volume

27.2.1 light source card x25..961,w936 (~468 logical); segmented Input selected x493..941,y72..120. Table header y140 and 2 rows through y294; inactive selection gray when table not focused. Input volume group rail x489..900,y344..356 (205.5×6 logical), thumb x675..715,y334..366 (20×16). Microphone glyphs at both rail ends; seven ticks x508.5,570.5,632.5,694.5,755.5,817.5,879.5, y363.5. Actual page below has Input level row with 15 small segments; do not show artificial audio activity, device name, or mute checkbox when corresponding capability doesn't exist. There is no Input Mute checkbox in this measured Apple page. Any Linux input mute added is a clearly Veyra-specific capability, not a transferred Apple control. No fake live level meter.

### Display brightness

27.2.1 light 2× source: group x503..1439,y815..1099; first Brightness row title x523,y840; rail x973..1369,y844..856 (198×6 logical); thumb x1127..1167,y834..866; min/max sun glyphs x928–962 and 1380–1416 (~17/18 logical), **no tick marks under the brightness rail**. Dark 27.2 similarly rail ~198×6 (x907..1105 y399..405), pill20×16. No text percentage shown next to slider in actual Mac display or sound pages. Real brightness row shared under display selection/layout, but Veyra only presents actual Linux panel/output capabilities. Do not add True Tone, auto-brightness, HDR, Apple display models, screen resolution presets or Night Shift buttons without a working equivalent. Preserve safe hardware brightness floor; actual max/min device constraints are real, not overridden in order to mimic a picture.

## Actual interaction evidence (not assumed)

Official [Sound output, version27](https://support.apple.com/en-ie/guide/mac-help/mchlp2256/27/mac/27), [volume menu](https://support.apple.com/en-euro/guide/mac-help/mchl1f98810b/27/mac/27), [Display brightness](https://support.apple.com/en-euro/guide/mac-help/mchlp2704/27/mac/27), and [brightness/volume controls](https://support.apple.com/guide/mac-help/adjust-brightness-and-volume-mchlgtd_bright01/27/mac/27) establish the drag UI. Wada's Dec16 real MacBook Air M2 **27.3** experiment establishes these action outcomes (source text paraphrased):

| User action | Actual result on tested built-in audio |
| --- | --- |
| Drag output slider to zero | Mute checked automatically |
| Drag right from the zero endpoint | Mute unchecked, volume moves to dragged target |
| Keyboard volume minus until zero | Mute checked |
| Mute at nonzero via mute key | Mute checked, existing volume retained; knob/rail unchanged |
| Volume plus/minus key while muted | Mute unchecked, volume changes one system step |
| Mute key again | Mute toggles off |

The source did not explicitly test manual mute at a positive value followed by a pointer move to another positive value. It is not evidence of that exact gesture. It also does not measure how quickly the audio hardware or display responds per drag frame. No exact Apple focused-slider keyboard increment or hardware latency was verified. V41 input default step is 1; a native Veyra 1% arrow step after explicit focus is a reasonable design choice, not a claim Apple uses 1%. Avoid feedback loops, sticky mute, accidental changes on mere hover, or committing an obsolete value after drag ends. Live preview should follow pointer during active drag and real backend requests should be coalesced, verified, and authoritative; this is the native integration target, **not measured Apple request timing**.

## Control Center: distinct main panel and expanded popover

Actual MacMost recording at 1:06 shows idle main CC. At 2:31–2:34 the author moves cursor into and then out of the Display tile; the white pill appears on the **entire tile hover**, including pointer over title, not only over track. Frames inspected from 30fps 2560×1440 source; extract `macmost-cc-01m06-2x-crop.png` and `cc-hover-152-0.25.png` (at 2:32.25, actual cursor near title).

- Main tile width ~293 logical, height63. Display tile x77..663,y669..795 in 690×1240 crop; rail x151..586,y748..756 (217.5×4 logical), min/max suns. Sound tile x77..663,y821..947; rail x146..506,y900..908 (180×4 logical), speaker ends, separate output-device circle. Background rail low-opacity white over material, filled white, **idle no knob, no ticks**. 27.2 current MacFieldGuide source corroborates no knob even max, with Sound rail length360×8 source (~180×4 logical). Its Display rail unavailable and glyphs appropriately muted. Do not copy visible focus outline.
- On hover main CC only: Display shows white pill ≈36×28 source (18×14 logical), centered over unchanged fill endpoint, and chevron on title row. Sound remains without knob when pointer is not in Sound tile. No ticks, no colored pill. Avoid making the thumb appear permanently at idle or on unrelated tiles.
- **Motion sampled from actual 30fps recording**: from idle luminance about114 (top/bottom of knob location outside rail), onset around151.00–151.03s, values146 at151.067,184 at151.133,208 at151.20,238 by151.333. Exit begins153.733, values207 at153.767,168 at153.833,142 at153.9,119 at154.0 and idle≈116. Shape/location retained; clean opacity fade ~0.30–0.33s in, ~0.27–0.30s out (video-frame uncertainty ±33ms). No proof of shape scaling or bounce. Frame 2:33.75 has partially transparent pill. This is actual hover timing, not an audio/brightness value drag or a hardware-response measurement.
- Expanded 27.3 Sound panel Wada source is separate: wide continuous thin rail x88..548,y101..113 in 652×490 source crop (≈230×6 logical); white filled portion and visible white pill source ≈40×32 (~20×16), no ticks. Left/right speaker glyphs and output-device list below, selected icon circle, Settings link footer. It is not the main CC tile and not Settings blue slider.
- 27.2 redesign reported for key-driven HUD is not the Settings or main CC design; [release coverage](https://www.macrumors.com/2026/10/26/apple-releases-macos-golden-gate-27-2/) and [beta coverage explicitly distinguishing the UI](https://www.macrumors.com/2026/09/21/macos-27-2-slider-design/) show why the HUD must not be used as a visual substitute. Do not add segmented keyboard HUD markers to mouse sliders.

The actual CC video demonstrates hover transitions and settled appearance. No current released native Sound/Display pointer-drag video with a verifiable per-frame control/hardware response was obtained. No pre-release footage used to assert released behavior. This report establishes the exact observed visual anatomy and tested mute outcomes; it does not itself certify Veyra implementation parity. Compare Veyra native both themes at 1×/2× with indicated sources, keep source-scale caveats and deliberately unsupported Apple options explicit.
