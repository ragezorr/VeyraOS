# Settings-only icon correction after actual Golden Gate audit

The user's approval explicitly excludes Dock artwork. This pass changes only Settings category tiles and adds distinct category glyphs. Existing shared SVG masters and actual Dock/app artwork are unchanged, including Wi-Fi, Bluetooth, window/media, Control Center and status symbols. Sliders, switches, settings behavior, and row hit geometry remain unchanged.

Evidence: target/icon-audit-20261223/settings-audit.md, settings.png (actual sidebar crops) and settings-page-glyphs.png. Compared actual latest native Settings 1×/2× with real [512 Pixels macOS 27 Golden Gate](https://512pixels.net/projects/aqua-screenshot-library/macos-27-golden-gate/) Settings Appearance, Keyboard, Sound, Displays and Wi-Fi. The reference demonstrates a distinct black Desktop & Dock tile, outlined/inset battery, saturated category palette, and approximately 20×20 logical category artwork. Sources and exact capture paths in audit. New original SVG geometry is Veyra-authored; no Apple pixels/source assets copied.

Changes:
- SettingsDesktopDock: unique black tile with rounded desktop/window outline and lower Dock shelf; no longer reuses Appearance.
- SettingsBattery: green tile outlined battery plus independent inset white fill/terminal. This is static category identity, not an actual charge assertion.
- SettingsGear: original finely spaced tooth ring, subdued hub and three spokes with more visible negative space.
- SettingsKeyboard: original white keyboard silhouette with explicitly cut-out row/spacebar apertures, clearer small-scale shape.
- SettingsSun: separated shorter rays around filled sun, category-only (brightness slider glyphs untouched).
- SettingsBell: smaller separate badge and quieter bell proportions.
- Saturated blue/green/red/pink and neutral gray gradients based on sampled actual reference; Wi-Fi/Bluetooth/Sound and Appearance preserve their already close shared motifs. 20pt desktop artwork is centered in the old 19pt layout reservation, retaining row/title hit geometry; compact stays16pt.

All six variants are appended to the immutable shared enum (53 total); their masters are distinct small SVG files and can only affect Settings where page_icon_art selects them. Tests: cargo test -p veyra-ui --locked --offline icons::tests (asset parser/raster/coverage), cargo test -p veyra-settings --locked --offline view::tests::settings_category_motifs_are_not_aliased_to_system_status_art, view::tests::all_svg_category_tiles_are_distinct_and_native_hidpi (both physical scales). Run native Settings 1×/2× capture after build to compare actual updated motifs, palette and sidebar; no heavy build run by visual agent. Source backup in /tmp/veyra-settings-icon-audit-before/.
