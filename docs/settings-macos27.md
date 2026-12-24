# Settings visual reference — V41 and macOS 27 Golden Gate

Reference audit, 2026-12-22. The approved HTML is the acceptance target for the existing Settings chrome, categories and controls. Apple screens are **supplementary** evidence for hardware/system data and new pages absent from V41; they do not silently replace the approved design. No system settings were changed, no user data read for the research, no Apple assets imported into runtime.

## Reproducible local benchmark

Immutable file: `design/reference/AstraOS_Desktop_Concept_v41.html`; SHA-256 `ed8efee0ffcf77a5606081e6cba37f6fc293312f50d58e106d8264c9915eae01`. Rendered an unchanged temporary byte-for-byte copy using local Chromium CDP, fresh disposable browser profiles, CSS/device scale 1, explicit theme selection, `window.astraSettings.open(page)`, focus cleared before screenshot. No edits to the approved HTML.

Capture directory `/tmp/veyra-settings-v41.HQhKws/` (temporary local evidence, not runtime assets):

- `desktop-{light,dark}-{wifi,bluetooth,general,appearance,display,sound}.png`: 12 screenshots, exact window crop **764×590 physical pixels**, viewport 1000×740; window origin (118,75).
- `compact-{light,dark}-{wifi,bluetooth,general,appearance,display,sound}.png`: 12 screenshots, crop **374×576**, viewport 390×670, origin (8,47).
- `*-full.png`: additional uncropped screenshots for Wi-Fi, General, Appearance.
- `metrics.json`: DOM rectangles, text, colors, background, typography, radii and borders per selector and capture. Coordinates below are window-local logical px. `capture.py` reproduces the run.
- These captures are from the actual rendered HTML, not reconstructions or enlarged images. Font family is system-ui, -apple-system, Segoe UI, sans-serif; Linux Chromium resolves that differently than native Inter or macOS SF Pro. Preserve the user's last accepted type rather than replacing it again.

V41 has **six** Settings pages, not full macOS System Settings: Wi-Fi, Bluetooth, General, Appearance, Display, Sound. It has no Battery/Energy or Notifications Settings page. The data are intentionally demonstrations; Linux runtime must not display V41 sample network names, hardware, battery history, Apple Account, fake scanners or pretend it has changed the real host.

### Shared 764×590 V41 chrome

| Component | Rect (x,y,w,h) / specification |
| --- | --- |
| Window | 0,0,764,590; 14 radius; 1px edge |
| Sidebar | 1,1,240.02,588; width clamp(175,31.5%,262) |
| Traffic lights / top tools | 1,1,239.02,53; reference historical lamps d12 / pitch19; later native d14 / pitch23 specifically accepted, do not revert |
| Search | 12,54,217.02,28; rounded pill; placeholder 13px |
| Profile | 5,92,231.02,43; icon31; name12.5px/665, sub10.5px |
| Nav | x9,w223.02,h28; rows y139,168,204,233,269,298; r6 selection; icons at x15, 19×19, r5, 7px icon/text gap |
| Main | 241.02,1,521.98,588 |
| Header | 241.02,1,521.98,53 |
| Back/forward | 254.02,14,56,29; paired buttons within one capsule |
| Title | x318.02,y20.09,h16.8, 14px/670 |
| Body | 241.02,54,521.98,535; inner x256.02, y66, w491.98 (12 top,15 side) |
| Common row | 39px baseline (height increases when secondary text wraps); 7×10 padding; glyph+title and value/control aligned right |
| Common group | r9, 1px border, gap10 |
| Secondary note | x258.02,w487.98, 11.5px, line height16.09 |

Theme tokens measured from CSS/DOM (not estimates sampled from compressed images):

| Token | Light | Dark |
| --- | --- | --- |
| Window/main | #fafafa | #1d1d21 |
| Window edge | white 57% | white 17% |
| Sidebar gradient | #efeff0→#eeeeef 177deg | #28292d→#26272a→#242529 177deg |
| Header gradient | #fdfdfd→#fafafa | #292a2e→#222326 |
| Text | #24252a | #f1f1f4 |
| Header text | #1d2026 | #f0f0f2 |
| Secondary | #646672 | #b7b8c0 |
| Selection | #0866cb / #fff | #44464d / #fbfbfd |
| Group | #fff; rgba(41,46,64,.094) 1px | #2c2d31; white .09 1px |
| History capsule | white .82→#f7f7f9 .61; rgba(47,48,57,.082) | white .14→.075; white .098 |
| Wi-Fi icon | blue gradient #6eaeff→#2f77dd | same |
| Toggle | 44×20, blue #3279eb when on, 26×16 thumb | same geometry |
| Selected nav type | 13/620 | 13/620 |

### Page details

All groups at x256.02,w491.98 unless noted. Data-dependent heights may grow for genuine text; baseline screenshots have these rectangles:

- Wi-Fi: group y66,h50.11, label + helper; glyph and switch (x693,y81.05,44,20); section label y126.11,h17.16; network list group y143.27,h80 with two 39px rows. Note y233.27. Real known/connected state and unavailable state should replace source fixture; do not fabricate scan results.
- Bluetooth: group y66,h50.11; switch same rect; devices group y126.11,h41; note y177.11. Show controller and paired device availability truthfully; do not initiate discovery by merely opening.
- General: hero (x256.02,y66,w491.98,h139.11), icon42, title17; first group y205.11,h74 (two 36px rows); section label follows; second group y310.63,h116 (three 38px navigation rows); note y436.63. Replace AstraOS/V41 demo version with Veyra and actual platform data, not Apple model names.
- Appearance: one group y66,h97.17; three preview cards 82×54, x468/560/652,y78, gap10; note y173.17,h32.19. Preserve Light/Dark/Auto approved visual.
- Display/Sound: one group y66,h41; input x470,y78.5,w226,h16; note y117. Range demos represent wallpaper/demo sound only in V41; if bound to real devices, label the exact capability and don't claim host effect for session preview controls.

Compact V41: window 374×576. Sidebar becomes top 372×93 at (1,1), profile hidden, search (75,5,291,29); nav 3 columns × 2 rows, y38 and y64, each ~118.67×24, font11, icons16×16/r4. Main (1,94,372,481), header height37, back capsule (10,98,56,28), title (74,104.5) 12.5px. Body groups x9,y138,w356; Appearance preview wraps to separate line, group h118.67, first tile x57,y173.5; helper text can wrap. Capture each native logical size rather than scale the desktop capture.

## Genuine Golden Gate evidence

Source provenance matters: 27.2 released screenshots from October, not 26 Tahoe or summer beta. The archive below is real hardware but September 9–10 RC/near-release, so not proof of final 27.2 styling; use it as secondary evidence. No OS simulator replica was used.

| Page / source | Version & theme | Local capture / actual status |
| --- | --- | --- |
| [MacBook Neo feature comparison, How To Simply](https://howtosimply.com/guides/what-the-macbook-neo-cant-do/) | MacBook Neo, 27.2 (26B123) October 27 2026, dark | `battery27_2-dark.webp`, `network27_2-dark.webp`, `display27_2-dark.webp`, `about27_2-dark.webp`; full desktop 2816×1762 sources except About crop 1100×824 |
| [Sound and Bluetooth, How To Simply](https://howtosimply.com/guides/no-sound-on-your-mac-7-fixes-to-try/) | MacBook Neo, 27.0.1, October 2026, dark | `sound27_0_1.webp`, `bluetooth27_0_1.webp`; 2816×1762, both inspected |
| [Battery settings, Wada Digital Lab](https://en.wadadigitallab.com/blog/macbook-battery-nagamochi) | MacBook Air (M2), 27.2, Oct 31, light | `battery27_2-wada-popup.png` (1000×340, **cropped source; exact scale unverified**). Only the Oct31 low-power dropdown screenshot is relevant; other article screenshots are Tahoe despite 27 verification of order |
| [Post-update About, Wada Digital Lab](https://en.wadadigitallab.com/blog/macos-27-update-houhou) | 27.0.1, Oct 13, MacBook Air M4 | `about27_0_1-wada.png` 992×1180, source crop / scale unverified |
| [Aqua screenshot library Golden Gate](https://512pixels.net/projects/aqua-screenshot-library/macos-27-golden-gate/) | Real MacBook Neo, 9–10 Sept 2026 capture, light, RC/pre-public-release caveat | `512rc-{battery,wi-fi,bluetooth,general,appearance,display,sound,notifications,network}.png` 1704×1604 source per page; `*-logical.png` downsampled to 852×802 for same logical comparison |
| [Current Energy settings on MacBook Pro, Napless](https://napless.io/guides/mac-sleep-settings/) | 27.2.1 26B131, Nov25, author tested M4 Max, light & dark listed source | Article text verified; direct screenshots inaccessible on this environment (DNS), not claimed visually inspected |

For full Retina 2816×1762 frames, `*-logical.png` is Lanczos 2:1 downsample to 1408×881 (not native Veyra render). Logos, blurred identity fields, colored editorial highlight contours, watermarks and author's lime accent are not interface geometry. Original images remain unchanged. Actual golden gate dark screens show some wallpaper-influenced tint in the chrome/body. V41 existing pages use a fixed opaque palette; don't change that into a different reference without user approval.

### Battery/Energy: new Veyra page, not in V41

Official [macOS 27 Battery guide](https://support.apple.com/en-euro/guide/mac-help/mchlfc3b7879/27/mac/27), [energy saver](https://support.apple.com/en-gb/guide/mac-help/mh35848/27/mac/27), [Power Modes](https://support.apple.com/en-us/101613): available settings depend on hardware and support. Do not copy Apple-only options into Veyra with no backend.

Verified released 27.2 dark (logical frame, approximate pixel measurement):
- whole window x419,y35,w742,h771; rail x420..652 (232); back capsule x660,y44,w73,h37; title x745,y50; status icon/text immediately below at x745,y65.
- content x672..1140,w468. First Low Power Mode card y99..137 (~38px); Battery Health + Charging card y147..225 (~39px rows); history card y236..664; small Options and help at x1024,y683.
- Battery icon green round-square around 20px, white battery. Author's selected background lime is personal accent, not standard theme.
- Light RC frame window x56,y38,w740,h690, rail232. Body x308,y102,w468 first power row h37; second group y149..226; charts y237..649; footer y669. 27.2 released light crop independently confirms title/charging subtitle and grouped pale rows, with dropdown showing blue-selected checked option. Full-window light reference is RC; no claim of exact released light full geometry.
- Apple sources/captures show either Low Power Mode (hardware-dependent options) or Energy Mode with two source choices on capable MacBook Pro. Current charge/alerts in title; native history charts only when real sample history exists. Don't invent charge history, usage graph, battery health or current mode. Reuse V41 group material, typography, selection, controls and 764×590 window. System energy data is actual and read-only until backend actions, privilege and capability are intentionally implemented. For hosts without battery, show an honest not-present state, not a fictional %.

### Other actual macOS pages: evidence and deliberate differences

- 27.2 dark Network: first Wi-Fi row with 26px icon and small connected dot/status under title; Firewall separate row; no fictitious Ethernet devices. Actual Apple menus are much broader than V41.
- 27.0.1 dark Bluetooth: upper switch card with heading and descriptive text; My Devices section (actual empty state), Nearby Devices separately, not one mock data list. Real macOS can discover there; Veyra should not do that without a tested backend and authorization.
- 27.2 dark Displays: built-in display illustration, visual scaling presets, brightness slider, auto brightness, color profile, TV connection choice. Mac hardware-specific; V41 only has wallpaper brightness. Do not present these unsupported options as working Linux controls.
- 27.0.1 dark Sound: separate Sound Effects group, Output/Input segment, real audio device list, output volume/mute and balance. V41 has only one volume slider. Match the approved chrome/material; expand only real audio capabilities.
- 512Pixels light General and About: separate category list and detailed machine information, rather than V41's small hero and quick links. Maintain V41 hierarchy for existing General; add verified Veyra version/architecture/platform info.
- 512Pixels light Notifications: actual RC page for global policies and app list. V41 has no corresponding Settings page. If added, match shared V41 chrome and show only implemented Veyra notification policy/settings; not Apple's full feature set. No released dark full Notifications Settings screenshot was verified.
- Apple's newer 27.2 Appearance Liquid Glass continuous slider is documented in [this actual 27.2 supplemental guide](https://howtosimply.com/guides/how-to-increase-contrast-and-reduce-transparency-on-a-mac/), but V41 Appearance remains the approved light/dark/auto benchmark. No invented slider in existing Appearance.

## Acceptance caveats

These measurements are reference inputs, not implementation tests. Compare Veyra native crops with both exact V41 themes at 1× and true 2× buffer rendering, with same logical size, path and state. Additional rows for real Linux data and Battery or Notifications settings are clearly Veyra extensions; exact macOS 27 entirety or exact Apple SF Pro/font rendering is not asserted. The dark Battery evidence is current released 27.2, light partial is released 27.2, full light is RC; a current full 27.2.1 both-theme screenshot remained inaccessible. No physical monitor or macOS machine was controlled by this audit.
