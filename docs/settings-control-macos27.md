# Settings controls — approved V41 pixel audit and macOS 27 evidence

2026-12-22; follow-up to [Settings reference audit](settings-macos27.md). **The approved V41 appearance is authoritative for existing controls.** A real Golden Gate screenshot is supplemental evidence where V41 does not contain a control (for example, actual audio device selection). V41 and real macOS sliders are not visually identical; do not silently switch one into the other.

## Reproducible captures

Temporary evidence directory: `/tmp/veyra-settings-controls.LMfvDS/`. Unchanged source `design/reference/AstraOS_Desktop_Concept_v41.html`, copied byte-for-byte, SHA-256 `ed8efee0ffcf77a5606081e6cba37f6fc293312f50d58e106d8264c9915eae01` checked for both reference and copy after capturing.

Local Chromium headless/CDP, disposable browser profile, real deviceScaleFactor={1,2}, logical viewport 1000×740 or 390×670. Both Light/Dark selected via the actual HTML settings button. Switched Wi-Fi/Bluetooth through their original click handlers; sliders at 0,25,50,75,100 using original range input events; waited until the reference animation settled. These actions affect only the simulated HTML fixture, not the user's devices or system. No CSS overrides, no upscaled completed images.

- `desktop-{1x,2x}-{light,dark}-{wifi,bluetooth}-{on,off}.png`: full desktop settings window, 764×590 logical; 764×590 or 1528×1180 physical.
- `desktop-{1x,2x}-{light,dark}-{display,sound}-{0,50,100}.png`: full window, exact same sizes.
- `compact-{1x,2x}-...`: 374×576 logical window crop; 374×576 or 748×1152 physical.
- Append `-control.png` to each filename stem for exact control crop with 5px surrounding margin. Slider control crops also available for 25/75. Desktop slider crop 236×26 at 1×; 472×52 at 2×. Switch crop 54×30 /108×60. These are direct CDP screenshots.
- `*-hover.png` and `*-hover-control.png`: actual pointer moved over Wi-Fi on/off or Sound50 using CDP Input; both themes, both scales. All 12 pairs of corresponding control crops had **0 changed RGB pixels**. No invented hover tint, rim, thumb growth, or highlight.
- `metrics.json` and `hover-metrics.json`: exact logical bounding rect, theme, state, response computed style and pseudo-element style. `capture.py` and `hover.py` reproduce captures. 112 regular control crops + 12 hover control crops, 92 corresponding full-window crops.
- Pixel samples read the captured PNG RGB values using ffmpeg and NumPy. Screenshots include normal Chromium antialiasing; measurements below distinguish nominal CSS geometry from sampled edge pixels.

## Wi-Fi / Bluetooth toggle — exact V41 geometry

Same in the two pages and both themes. The input is a custom styled HTML button with a pseudo-element, not an OS/browser-native checkbox:

| Part | Exact CSS / actual state |
| --- | --- |
| Track | 44×20 logical, radius 10 (999px CSS), solid 1px edge |
| Thumb | 26×16 logical horizontal pill (radius 8), no white round dot |
| Off position | relative (2,2), after 1px border and 1px inset |
| On position | relative (16,2), translates exactly 14 logical px |
| Thumb color | #f3f7ff in BOTH themes and both states |
| Thumb shadow | 0 1px 2px RGBA(25,29,41,.23), no extra rim/gloss |
| Animation | 145ms cubic-bezier(.2,.75,.25,1) transform; reduced motion disables |
| Light OFF | rgba(114,123,137,.34) track; rgba(21,26,38,.094) border |
| Dark OFF | rgba(144,151,168,.32) track; rgba(221,225,237,.09) border |
| Both ON | #3279eb track; rgba(19,72,165,.22) border |

Pixel corroboration: unshadowed ON fill #3279eb and solid thumb #f3f7ff. OFF light composite on white group near tail #cfd2d7; OFF dark composite on #2c2d31 group near right side #4b4f57. Pixel values near shadow/edges vary by coordinates. No white lighting or shadow on track itself. Dark OFF specificity correctly supersedes generic light OFF background in computed styles.

Window-local desktop track x693,y81.046875,w44,h20 (both Wi-Fi and Bluetooth), compact x313,y153.046875 same 44×20. At 2× maintain 88×40 track, 52×32 thumb. Positioning changes only the row geometry, not the control scale.

V41 contains neither a disabled toggle nor unknown device state visual contract. A known read-only state can remain legible; unknown/unavailable is not “OFF” and must be labeled honestly. Don't claim pressing the switch will change a device until the action is implemented and permitted. The V41 standalone topbar Wi-Fi popup has the same pill shape but separate theme colors/edge/shadows, and Control Center has separate custom rails. Avoid accidentally restyling unrelated UI in the native implementation.

## Sound / Display range — exact rendered V41 browser visual

V41 `input[type=range]` uses Chromium's native range rendering, explicit light/dark color scheme. The more-specific `--as-accent` CSS wins over the lower-specificity #2879ed declaration. Computed `accentColor` and actual pixel samples agree.

| Part | Light | Dark |
| --- | --- | --- |
| Input geometry | 226×16 at (470,78.5) in desktop window | same |
| Rail geometry | x+1; width w−2; y+4; height8; radius4 | same |
| Rail interior | six logical px high; edge1 | same |
| Filled rail | #0875e5 | #6ab2ff |
| Inactive rail | #efefef | #3b3b3b |
| Filled border sampled | #3f75ad | #858585 |
| Inactive border sampled | #b2b2b2 | #858585 |
| Thumb | circle d16, #0875e5 | circle d16, #6ab2ff |
| Position | x+8 +(w−16)·value/100, y+8 | same |
| Other | no shadow, no white pill, no ticks, no extra outside highlight | same |

Actual middle horizontal/vertical runs sampled at both DPR values confirm the rail's 8 logical px including 1px border top/bottom, d16 knob, and both colors. At 2×, width 448 physical, height16, 2px edge, diameter32 thumb. At zero, keep colored knob at x+8; at max keep it at right−8. Filled left region reaches behind knob (no notch or gap). The reference's 1× clipping at a half-CSS-pixel y coordinate can round y by ±0.5 relative to exact intended geometry; 2× resolves this.

Compact 374×576 window: Display input x138,y150.5,w178,h16; Sound x117.75,y150.5,w198.25,h16. Keep left glyph and value output; w depends on label width. Value output 11px, reserved min width 33; left glyph 15×15, gap8. Original fixed V41 brightness controls the wallpaper and Sound controls a demo source; true Veyra audio/device brightness values are deliberate backend integration, not visual license to invent different controls.

## Real released macOS evidence: separate control hierarchy

The actual released screens were inspected; source files kept locally. We do not use online UI replicas.

- [MacBook Neo Bluetooth / Sound, How To Simply](https://howtosimply.com/guides/no-sound-on-your-mac-7-fixes-to-try/), October 2026, **27.0.1 dark**. Original WebP 2816×1762 and logical 1408×881 copies in `/tmp/veyra-settings-v41.HQhKws/{bluetooth,sound}27_0_1-logical.png`. Author lime accent and yellow editorial highlights are not the default system appearance. Bluetooth large top toggle around 44×20 (pill thumb26×16); Sound Effects ordinary switches around36×16 (thumb20×14). Sound Output & Input separately grouped, selection table, output level and mute, balance.
- [MacBook Neo 27.2 Displays](https://howtosimply.com/guides/what-the-macbook-neo-cant-do/), October 27, MacBook Neo 27.2 26B123 dark, `display27_2-dark-logical.png`: actual brightness rail with white oblong knob, no V41 blue circle. Brightness and automatic brightness are distinct capabilities.
- [MacBook Air Bluetooth and Mouse, Wada Digital Lab](https://en.wadadigitallab.com/blog/mac-mouse-settei), actual physical MacBook Air M2, released **27.3**. `27_3-light-bluetooth.webp` / PNG 1000×1108, source image resize ratio inferred ~1.35 from 742px window, not declared. Measured blue track x902..959,y96..122 (58×27 source pixels), consistent with ~44×20 logical and 26×16 white oblong thumb. Not a round toggle.
- [MacBook Air AirDrop & Continuity, Wada Digital Lab](https://en.wadadigitallab.com/blog/mac-iphone-universal-clipboard), actual MacBook Air M2 27.3 Dec21, `27_3-light-handoff.png` (1000×878 source crop). Ordinary smaller toggle on/off, approximate36×16 at logical scale inferred by card width; not a reason to shrink Wi-Fi/Bluetooth. Do not reproduce the pointer in the screenshot.
- [MacBook Air 27.3 Sound, Wada Digital Lab](https://en.wadadigitallab.com/blog/mac-oto-denai), actual MacBook Air M2 on December 16, 2026. `27_3-light-out-{mute-off,mute-on,volume-0}.webp` and losslessly decoded PNG (1012×605 source crop; exact DPR not declared, inferred around 2× by 936px-wide card vs measured 468 logical 27.0.1). `27_3-light-control-center.png` is actual Control Center, not the Settings pane.

### Device selection excerpt: 27.3 light, newly introduced functionality only

Actual Output & Input section crop shows a distinct segmented header, not a menu/dropdown or separate arbitrary custom panel:

- Source group (x38..974, y61..351) w936 physical, approx468 logical. Rounded top and bottom, pale group no heavy outline. Segment (x58,y81,w896,h48) = approximate448×24 logical; two equal halves; selected blue, unselected gray.
- Header columns Name and Type, source x54 and x650,y171; header row y149..206. Three rows y206..255,255..303,303..351, approx24 logical each. The selected row spans card width blue with white labels, not an outlined card with a checkmark. Gray redaction blocks are editorial, not interface. Use actual device labels/type only when known.
- Separate volume/balance group (source y372..595). Output volume caption left. Slider source x494..904,y402..414 ≈205×6 logical; a white horizontal pill source x682..722,y392..424 ≈20×16 logical with soft shadow; speaker glyphs at each rail end, discrete tick dots underneath. Mute is a small checkbox on its own right-aligned line (source ~32 px at y441, ≈16 logical). Divider y493. Balance below with Left/Right captions.
- Mute-on and 0 endpoint sources show muted state. Author verified MacBook Air built-in speakers automatically mute at 0 and unmute when moved upward, while pressing mute with volume nonzero retains the volume. That's behavior on their test hardware, not automatically a Linux requirement.
- [Apple official 27 Sound settings](https://support.apple.com/en-euro/guide/mac-help/mchl9777ee30/27/mac/27) provides separate output/input device and volume controls. If Veyra gains native output selection, use only backend-provided sinks/sources and selected state. No fake MacBook speakers, fake mic level, unsupported Balance control, or Apple-only preferences. Real device choice not present in V41, so borrowed table hierarchy is supplemental; preserve existing V41 colors/window size/range control while integrating data.

## Important difference, not a regression in the reference

The real macOS 27.3 slider uses a **white oblong thumb plus 6px rail and marks**, while the approved V41 Settings slider uses **accent-colored round 16px thumb with 8px outlined rail and no marks**. Wi-Fi/Bluetooth 44×20 oblong switch is visually consistent with actual large Apple toggles, but exact colors differ. Preserve the user's approved V41 interface as it exists. If asked to revise the HTML later to genuine AppKit styling, that's a distinct design update and new approval; don't silently reinterpret the existing benchmark. Native 1×/2× screenshot comparison is necessary before claiming implementation parity. This document is reference evidence, not a claim that Veyra's runtime tests have passed.
