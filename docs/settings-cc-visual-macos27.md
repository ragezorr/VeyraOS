# Settings and Control Center visual audit: macOS 27

22 December 2026. Follow-up to [sliders-macos27.md](sliders-macos27.md), [settings-control-macos27.md](settings-control-macos27.md), [network-power-macos27.md](network-power-macos27.md). User requested removal of percentage/debug text from ordinary Control Center sliders and refinement of Settings/Control Center and their SVG icons against the original macOS 27. The approved V41 HTML remains immutable; accepted common window chrome, typography, unrelated windows/panels and the chosen dark material are not superseded without direct evidence. This document records the **pre-change native capture audit**, not a claim that newly edited code has passed a visual comparison.

## Sources and limits

| Source | Capture / provenance |
| --- | --- |
| [MacMost, How To Tame Liquid Glass On Your Mac In macOS Golden Gate](https://macmost.com/how-to-tame-liquid-glass-on-your-mac-in-macos-golden-gate.html) | 7 Oct 2026, user-linked video; actual released Golden Gate, minor version not stated. At 1:06 default translucent Control Center, at 2:31–2:34 hover; original 2560×1440/30fps. Logical screenshot `/tmp/veyra-sliders-macos27.2c3VmP/macmost-cc-01m06-logical.png`; crops same folder `cc27-main-{idle,hover}-logical.png`. Do not use the reduced-transparency experiment at 6:18 as baseline or the changed glass slider setting as default materials. |
| [Mac Field Guide 27.2](https://macfieldguide.com/releases/macos-27-2/) | actual released 27.2 on 9 Dec, theme unspecified, `/tmp/veyra-sliders-macos27.2c3VmP/macfieldguide-27_2-cc.png` (630×1010, inferred Retina 2×). Excellent vector shape detail; do not copy blue keyboard-focus outline or disabled Display state regardless of real capabilities. |
| [Wada Digital Lab Sound output](https://en.wadadigitallab.com/blog/mac-oto-denai), [Sound input](https://en.wadadigitallab.com/blog/mac-onsei-nyuryoku-dekinai), [Displays](https://en.wadadigitallab.com/blog/mac-gaibu-display-utsuranai) | released physical 27.3 / 27.2.1, Dec16 / Dec11, real light appearance. Files and exact slider crops listed in sliders-macos27.md. |
| [How To Simply Sound](https://howtosimply.com/guides/no-sound-on-your-mac-7-fixes-to-try/), [Display](https://howtosimply.com/guides/what-the-macbook-neo-cant-do/) | actual dark 27.0.1 / 27.2 on MacBook Neo, Retina sources; lime accent, wallpaper tint and yellow annotation are author's settings/editorial mark, not default system colors. Logical 1408×881 `/tmp/veyra-settings-v41.HQhKws/{sound27_0_1,display27_2-dark}-logical.png`. |
| V41 approved Settings renders | `/tmp/veyra-settings-v41.HQhKws/desktop-{light,dark}-{wifi,bluetooth,general,appearance,display,sound}.png`; 764×590 true logical browser captures. DPR2 control captures in `/tmp/veyra-settings-controls.LMfvDS/`; hash of immutable HTML `ed8efee0ffcf77a5606081e6cba37f6fc293312f50d58e106d8264c9915eae01`. |
| Veyra latest baseline native 1× | `/tmp/veyra-live-sliders-final.p1XPft/{light,dark}/focused/{cc-display-50,display-50,wifi-readonly,bluetooth-readonly}.png`; `light/full/sound-live-settled.png`; comparison boards at root of same directory. Synthetic safe hardware fixture, not actual Mac values and not screenshots of private real user data. |
| [MacMost 11 New Features](https://macmost.com/11-new-features-in-macos-golden-gate-that-are-not-ai.html) | **8 Sep 2026, before public release 14 Sep**, actual pre-public Golden Gate recording, exact build unstated. 6:18–6:22 toggles Appearance in main CC over identical full-screen Freeform canvas. Logical `/tmp/veyra-settings-cc-visual/macmost-{light,dark}-cc-candidate-1x.png` (selected actual frames of segments 94/95). Useful paired diagnostic, not direct evidence of final dark release. |

Targeted searches for genuine current released dark main CC found old Tahoe illustrations reused in updated accessibility articles, pre-release/beta tutorials and wording-only articles. These are not substituted for a current dark visual. No independently verified released dark screen with the same glass opacity/backdrop as the accepted Veyra theme was obtained. **Keep accepted dark CC optics**. All sampled colors below reflect compressed captures and wallpaper/tint choices, not exact AppKit/SwiftUI source parameters.

## Control Center — measured released target

MacMost 1:06 logical coordinates: control content x973..1266 (293px width), 140/141px columns, 13px intercolumn and interrow gaps; network y70,146,222; row of utilities y298; Display y374, Sound y450. Network capsule height63 with ~31.5 radius, badge diameter36, title/subtitle compact and legible. Media tile x1126, width140, height140, rounded corners ~30; utility circles D64. Veyra baseline has content x687..989 (302px), y33/102/171/240; network h60, media 145×129; full-width sliders h64; gaps9–10. Different total height is not caused by logical screen ratio alone. Native grid should be brought toward repeated measured 63px row/13px gap/293px total wherever it fits, respecting compact viewport and actual available controls. Relative geometry matters, not absolute screen coordinates. Apple privacy/header/footer and account controls are not fabricated merely to fill vacant spaces.

* Apple Wi-Fi shows connection name or short state; Bluetooth short On/Off; Focus single title. No ordinary numerical percent on Display/Sound, pending internal backend words or persistent read-only debug qualifiers. Keep actual disabled/error information where it matters; do not hide genuine failure. No unsupported action merely to look complete. Settings, read-only or unavailable state remains truthfully indicated, and persistent diagnostic descriptions should not replace normal compact status.
* Actual main Display rail 217.5×4, Sound 180×4 due separate output-device button D26; no ticks or blue fill. Idle has no knob; hover anywhere on the tile reveals 18×14 white pill and a right-facing chevron on title line. Fade ~0.3s up/down (verified in prior report). Sound output-device circle is a real separate route selector; if no working route selector, omit it and use available width rather than invent an AirPlay function. Do not confuse main tile with expanded Sound popover or keyboard HUD. No percentage at idle or ordinary pointer drag in the verified captured visual; per-frame actual Apple drag video remains unavailable.
* All material is on individual glass controls with clear gaps, not opaque whole-panel backing (except explicit reduced-transparency mode). Native tiles over white windows are much darker than the original, reflecting additional dark coat. Correct light material only in this scope, not accepted Dock, Notification Center or dark theme.

### Material measurements (native logical pixels)

Median RGB sampled from 1× frames with flat regions away labels, icons and borders. Different windows/backdrops; compare relative attenuation, not pixel equality across different wallpapers.

| MacMost October 7 release, actual white Notes content | RGB |
| --- | --- |
| Clear gap (1043,440,30×5) | 223,223,223 |
| Wi-Fi interior (1047,116,27×7) | 172,172,172 |
| Display interior (1045,395,24×10) | 176,176,176 |
| Sound interior (1045,477,24×8) | 176,176,176 |
| AirDrop interior (1081,256,12×12) | 176,176,176 |

| Native Veyra light baseline `light/full/cc-display-50.png` | RGB |
| --- | --- |
| Window blank (630,515,30×12) | 250,250,250 |
| Clear gap (739,375,30×6) | 246,245,246 |
| Display interior (753,330,18×10) | 109,111,115 |
| Sound interior (751,402,14×10) | 107,109,114 |
| Wi-Fi interior (736,77,28×8) | 110,112,116 |

The measured interior/gap grayscale ratio is ~0.79 for original and ~0.45 for baseline. Target a narrow **lighter optical material** in CC light; do not add a fixed white rim or globally alter accepted surfaces. Original Display edge x1050..1059 on white content: top y374=246, y375=200, 376=188, 377=185, 378=182, 379=181, 380=180, 381=178, 382=176 (settled interior). Bottom symmetric bright peak y437=247, y436=199, y435=187, y434=183, y433=181, y429=177. Roughly one bright logical pixel with inward 8px soft rolloff. Colored wallpaper edge at x1196 y374 RGB209,141,84, interior ~116,58,12; genuine color-following refraction, not chalk outline. Veyra upper x748..757/y309 RGB157,158,160; y310 127,129,132; interior ~111,113,117, no comparable luminous peak. Real white-to-wallpaper transition inside original Display tile spreads x1110..1132 (~22 logical pixels), rather than a hard white edge or banded sampling. Preserve smooth GPU shader sampling, no blur staircase.

Supplemental **pre-release-only** paired Freeform diagnostic: light canvas RGB237, tile interior175–176, clear gap224. Dark canvas24, tile41–42, gap24. Source was verified to be pre-public release by actual page date. Shape and optical behavior are useful corroboration, but this is expressly not reason to retune the accepted dark CC or claim final dark matches.

## Settings grouping and category icons

Actual released 27.2.1 Displays logical content (source 1478×1480 about2×): window width739, sidebar232, body groups x251.5 w468, row around38px, R12–14, 10px inner horizontal inset. Sidebar icons 20×20 colored rounded squares R5, categories 32px cadence and ~13px section gaps, selection x9.5,w212,h32 R9. **V41 approved rail240 and 28px row cadence/common chrome stay established**; improvements target icon shape, muted colors, card rhythm and separators without indiscriminately replacing accepted geometry. Actual native baseline radio cards have obvious outer outline and colder gray than original, inner rules run to boundaries. Original grouped surfaces are borderless subtle solids, rules are inset and low contrast.

Released light screenshot samples: main #fcfcfc, rail #e9eaed, card #f5f5f5, inset separator #e7e7e7, active nav #2b6ceb. Released Sound27.3 card #f5f5f5, table heading #ededed, rule #e2e2e2, selection #2762d9, unselected segment #e2e2e2 and selected #3175ef. Dark 27.2 Display screenshot (wallpaper tinted): body #222023, card #29272a, rail #272528, sep #2c2a2d, button #333134, sidebar divider #343235. Lime selection is personalized and not Veyra default. Keep grouping subtle; do not extrapolate color to all native surfaces.

Radio master switch in actual Wi-Fi source 27.2.1 x862..950 y146..186 (inferred2× →44×20; pill26×16), and actual dark BT27.0.1 x1086..1130 y109..129 (1×). The approved V41 master size is already correct. Secondary switches in actual Displays (auto-brightness/True Tone, not implemented in Veyra) are 36×16 with ~21×12 pill; do not substitute smaller size into Wi-Fi/BT. Main radio header icon26×26 (sidebar20), title + secondary description/status, inset divider for connection info. Actual lists group devices with inset separators and device icon/state, not separate outlined cards. Render truthful Linux state/capabilities; no fictitious hardware, Apple ID, unsupported AirDrop/True Tone, devices, balance, resolutions, peripheral battery percentages or audio activity meter. Native sliders' measured 20×16 pill and 6px rail now substantially align with real source; keep accepted interaction logic. Output mute is not an Input mute checkbox parity claim.

### Original SVG category icon guidance

Samples from actual light 27.2.1 screen (approx top/bottom fill; antialias/compression/tint applies); optical foreground mostly13–15px in 20px colored tile, clean white paths. These are original vector recreations, not Apple asset extraction.

| Category | Color top→bottom | Foreground anatomy |
| --- | --- | --- |
| Wi-Fi | #3e8af4 → #3883ec | 14×10 three curved filled bands/dot, no thin outlined router |
| Bluetooth | #3e8af4 → #3884ee | 10×14 rune, thin clear central branch |
| General | #9a9b9e → #8b8a8d | 15×15 toothed gear/ring |
| Appearance | #080808 → #020200 | 13×13 white split circle, distinct from gear/sun |
| Displays | #3e8af4 → #3983eb | 15×15 sun disk with rays, not monitor outline |
| Sound | #ea465d → #e54355 | ~15×12 filled speaker cone, two/three arcs |
| Battery | #6cca6d → #60c063 | 15×8 solid horizontal rounded battery body and tiny cap, no lightning category glyph |
| Notifications | #ea4d47 → #e14942 | ~13×15 bell silhouette and small notification dot |

Control Center badge: D36, on white solid badge with blue colored connectivity glyph, off muted translucent badge with slashed glyph rather than simply reducing opacity. Wi-Fi foreground20×15, Bluetooth14×18, AirDrop20×20 broken concentric rings. Utility glyphs: Appearance half-filled outlined circle D22; Stage Manager left stack of three small dots plus outlined rounded window; mirroring overlapping two rounded rects (~28×21); Focus solid crescent ~19×19 inside badge; rectangular window glyph with horizontal bar, semantics must reflect actual Veyra capability. Media previous/next use paired triangles, play filled triangle, mute speaker silhouette/no arcs, max speaker with clear arcs. Use shared original native SVG masters and raster at proper 1×/2×; avoid text symbols, hand-painted pixelated glyphs, copying Apple proprietary symbol fonts paths, changing accepted topbar glyphs or misleading disconnected functions.

## Acceptance

Compare actual native 1× and genuine DPR2 at equal logical scale, both themes and enabled/disabled/unavailable states; compare existing pages to immutable V41 where approved and new material geometry to source clearly labeled. Retain current dark CC when direct released evidence is missing, and show this caveat rather than claim exact one-to-one original. Measure only matching flat regions where backgrounds differ. Normal slider labels should contain neither percentage nor pending diagnostics; network state, muted state, disabled reason and genuine failure must remain truthful and accessible. No real host hardware/network changes or unsupported simulated Apple functionality made by this audit.
