# Native System Settings controls — final Golden Gate pass (2026-12-24)

## Actual references and measured geometry

Reopened [512 Pixels macOS 27 Golden Gate screenshot library](https://512pixels.net/projects/aqua-screenshot-library/macos-27-golden-gate/).
Exact public original PNGs downloaded unchanged to
`target/settings-controls-final-20261224/reference` for measurement (not copied
into the app). These are genuine macOS drawings rather than regenerated
mockups. The isolated Settings images are 1704×1604 physical pixels and the
dark Appearance theme window screenshot 2816×1762, both captured at 2×.

| Control | Reference original, core measurements | Implemented native geometry |
|---|---|---|
| Wi-Fi / Bluetooth primary switch | [Wi-Fi](https://media.512pixels.net/downloads/macos-screenshots/27/27-Golden-Gate-Settings-Wi-Fi.png), [Bluetooth](https://media.512pixels.net/downloads/macos-screenshots/27/27-Golden-Gate-Settings-Bluetooth.png): blue core bbox x1444–1531, y222–261 (88×40 physical), white core 50×32 physical. Modal blue RGB 0,118,247. | 44×20 logical track, 26×16 nominal white pill; 44×28 hit rectangle within row. |
| Ordinary grouped switch | [Sound](https://media.512pixels.net/downloads/macos-screenshots/27/27-Golden-Gate-Settings-Sound.png): on blue x1460–1531,y515–546, off gray x1460–1531,y665–696 (72×32 physical); white core 42×26, on modal RGB 0,118,247, off 221,221,221. | 36×16 track, nominal21×14 pill, exact sampled light switch core #0076f7, distinct from slider. Existing ordinary Settings click rows retained. |
| Settings slider | Sound rail blue x1072–1441, y446–457 visible under max knob; 12px physical height =6 logical, white knob core 38×32. [Desktop & Dock](https://media.512pixels.net/downloads/macos-screenshots/27/27-Golden-Gate-Settings-Desktop-Dock.png) Size rail x636–1035 (~200pt), magnification x1092–1531 (~220pt), 6pt rail, white20×16 pill. Slider core #0077f9 and modal inactive #dfdfdf. Endpoint tick centers at x656/1016 and x1112/1512 (10pt inset). | 6pt rail, 20×16 nominal thumb, inset10pt center endpoints; 24pt pointer target (within hardware row). Existing seven audio marks retained; no brightness marks. |
| Switch/slider material | Desktop & Dock ordinary off lower edge y694 RGB206, outside y696 RGB234 vs surrounding ~244; visible soft lower shadow decays within a few points. On switch under-knob blue is slightly darker too. Slider knob y344 RGB226, y346 231, y348 236 vs surrounding ~247. | Soft short on/off shadow with no heavy border or attempted source-pixel copy; retain established slider shadow and enabled/disabled state. |

Light switch and slider use separate sampled core blue values (they are not
identical in the actual frames). The dark-blue [Appearance screenshot](https://media.512pixels.net/downloads/macos-screenshots/27/27-Golden-Gate-Apperance-Dark-Blue.png)
shows an *inactive* Settings window, 12px physical gray rail, white/gray
40×32 physical thumb; left gray core RGB96,95,95, right RGB69,68,68, thumb
224,224,224. It is not evidence of active dark switch/slider accent.
Existing released active dark Sound/Display captures with the author's lime
accent corroborate thumb/rail sizes; retain Veyra's default dark blue instead
of copying a private accent. Light RGB estimates are exact modal decoded
pixels, not Apple private color tokens. Do not claim pixel-perfect active
dark reference parity based on an inactive screenshot.

## Changes

- All native Settings ordinary switches and primary radios share the genuine
  measured two sizes with soft under-knob shadows in both states. Disabled
  radio shadow/alpha uses actual Settings row material, never a falsely
  enabled state. No Control Center, Dock shell, icon or device backend
  changes.
- Hardware slider hit area grows vertically from 16 to 24 points, preserving
  exact x travel, existing coalescing/readback, brightness floor, and per-row
  capture/cancel semantics. Primary radio hit target is 28pt high; its
  artwork remains 44×20. A visible focus ring is local to the explicitly
  focused control (Veyra accessibility affordance, not a claim of measured
  Apple keyboard focus artwork).
- Desktop & Dock **Settings pane only**: responsive side-by-side Size and
  Magnification in the genuine wide card, stacked on narrow content; accurate
  inset endpoints and compact 38pt switch rows. Same preference ranges
  70–130% Size and 0–150% Magnification, 5% pointer steps, same existing
  atomic persistence and preview-on-drag contract. No new Dock actions or
  shell settings added. Reuse native Settings card palette instead of
  separate white card. Removed broad colored hover/focus strip in favor of
  control-local focus ring.
- Existing Settings navigation/other compact geometry is handled by the
  separate adaptive-window pass; this page's scroll extent now follows
  actual stacked/two-column height.

## Verified native QA (private fixture, no host setters)

Both 1× themes passed existing `settings_controls_live_smoke.py --part
roundtrip`: actual drag with continuous/coalesced confirmed readback,
volume max, brightness floor, independent mute and selected devices,
read-only radio safety, resize/close invalidation and zero idle writes.
The fixtures exercise both Settings and unchanged CC as a cross-check;
they never request a host hardware modification.

Both 1× themes passed `dock_preferences_native_smoke.py`: all five actual
controls, keyboard toggle, edge reveal in the disposable nested Dock,
private atomic preference persistence and restart. No user's real
Dock preferences are changed.

True 2× native compact-fit tests are in
`tests/settings_controls_final_hidpi.py`. The private Xvfb synthetic pointer
clamps coordinates to ~1279×1023 even on a larger screen, so the actual
outer compositor is resized to 1240×1000 before authorized Dock launch.
The adaptive Settings window is 620×420 logical, 1240×840 actual
`wl_shm.create_buffer` with `set_buffer_scale(2)`; no screenshot upscaling.
The test exercises actual expanded-hit volume and brightness controls and
private Dock Settings switch persistence, not a debug capture-only broker.

Captured evidence under `target/settings-controls-final-20261224`, including
wide native Settings Dock default/edited, actual Sound volume gesture and
Display brightness output. All captures use disposable fixture names and
settings. Real user Wi-Fi/Bluetooth writes were not attempted (fixture
exposes read-only radios and verifies no unintended hardware intent).
