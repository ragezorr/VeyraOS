# Dock contextual menu — Golden Gate reference

The user explicitly approved moving the Dock context menu from the static V41
HTML benchmark to the original macOS 27 Golden Gate. The immutable V41 is
retained; only the native Dock-context implementation is in scope.

## Captured evidence

- Apple support, published 2026-09-14: [background-running app](https://support.apple.com/en-ph/125671),
  [1020×560 source PNG](https://cdsassets.apple.com/live/7WUAS350/images/macos/golden-gate/macos-27-golden-gate-dock-app-stop-running-in-background.png). Actual light, special background-app state. Approximate inferred 2× coordinates: body 236×118 logical, 14 radius, 24 row pitch, 16 text inset without a check column, joined curved 10 px tip. Shadow surrounds the continuous shape. It does not prove the normal menu or dark theme.
- [MacMost, Mac Basics: The Dock](https://macmost.com/mac-basics-the-dock.html),
  [October 2026 recording](https://www.youtube.com/watch?v=OK26qsVxt9Q&t=470s).
  Actual 2560×1440 captured frames at about 4:37 (Journal / Options submenu),
  8:09 (Pages main menu), and 8:33 (selected title row). Content-dependent body width,
  24 logical rows, 11 separator band, 5 body pad; ordinary anchor near left
  edge (roughly 27 logical from tip to panel left, clamped near viewport);
  submenu is a separate rounded rectangle, overlapping the parent edge by about 6 logical px, no tip; first row aligns with the selected parent row. Parent stays blue while hovered, then neutral gray when the child is selected.
  Ordinary stopped app Options / separator / Open. Active apps list
  actual document/window titles, app-specific commands if available,
  Options / separator / Show All Windows / Hide / Quit. The closed Journal
  submenu showed Remove from Dock, Open at Login, Show in Finder.
  No custom fake app-specific commands are permitted; title list uses actual
  Wayland toplevels.
- [Early macOS 27 developer beta, 2026-06-09](https://osxinfo.net/konu/macos-27-golden-gate-sadece-silicon-islemciler-icin.33416/),
  [actual 662×584 dark image](https://osxinfo.net/eklentiler/screenshot-2026-06-09-at-21-43-33-png.62002/).
  Confirms dark parent and child silhouette, lighter frosted gray, shadow,
  edge and checked rows in that early beta only. Does not demonstrate exact
  released dark 27.3 appearance. No controlled identical-wallpaper 27.3
  screenshot or original SF Pro font is available; opacity/shader constants
  are estimates, not measured Apple internals.
- Apple's [Dock guide for macOS 27](https://support.apple.com/en-mt/guide/mac-help/mh35859/27/mac/27)
  and [Exposé explanation](https://support.apple.com/en-ae/guide/mac-help/cpmh0038/27/mac/27)
  clarify behavior. A true window overview is not interchangeable with
  simply raising an app. No forced process termination, login configuration,
  or app bundle navigation is implied by the visual port.

## Acceptance

Measure native same-scale menu and submenu in both themes and 390 compact,
normal/stopped and running application, row hover, actual checked title,
and safe hover/keyboard/pointer submenu actions. Preserve verified window
ownership and exact close snapshot, persisted pin order, no host config changes.
Document unsupported actions and source uncertainty instead of claiming exact
macOS 27 dark/material/typographic parity.

## Native optical fit

Eight actual before/open light recording frames measured an approximate Gaussian
physical sigma 22–24 px at inferred 2× (logical sigma 11.5). Dark provisional
sigma 13, saturation and coat adjusted using the June beta screenshot; neither
are Apple-renderer constants. Both menus capture a common pre-menu frame, using
one bounded blur, separate final masks, continuous shadow and no persistent
menu textures when closed. Inter remains the approved native typography; label
widths differ between English reference and Russian runtime. The visual port
implements a live Options submenu and true Hide/Show, preserving minimized
state; Show All Windows, login, and Finder navigation are explicitly disabled
until corresponding functions exist. Graceful close uses Wayland close, not
process kill. No macOS app-specific recents or document commands are fabricated.
