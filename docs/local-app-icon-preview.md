# Explicit local native-app artwork preview

When `VEYRA_COLLOID_ICON_THEME` selects the private Colloid pack, the common
native application renderer uses the pack's `apps/file-manager.png`,
`apps/notes.png` and `apps/systemsettings.png` for Files, Notes and Settings.
These are published theme roles, not claims of Apple or publisher artwork;
`notes` is upstream's alias to `basket.svg` at commit
`ceac6608ecd0e40025cbc2ebbd32bf0e0f4ebc6a`. Both appearances use the same
original colors. The app's authored artwork is fitted to the same optical
scale as external Colloid applications once, without adding a second plate.
A missing or invalid theme entry falls back **independently** to that
specific app's local original, then to the existing built-in vector.
This choice applies to app artwork only, never toolbar or system symbols.

The interactive development launcher (`bash scripts/demo-nested.sh --desktop`)
reuses the previously approved local Colloid pack at
`${XDG_DATA_HOME:-$HOME/.local/share}/veyra/icon-themes/colloid-ceac6608` when
present. An explicit `VEYRA_COLLOID_ICON_THEME` value (including an empty
value to disable it) takes precedence; automated `--check` sessions do not
automatically select a local pack.

The compositor's standalone default keeps its original editable built-in icons. A user may opt in
for one launch with `VEYRA_LOCAL_APP_ICONS=/absolute/private/directory`.
This does not install a host icon theme, change Arch configuration or
package any third-party artwork. The following six fixed native filenames
are considered (base is required for light; dark is optional):
`files.png`, `notes.png`, `settings.png`,
`files-dark.png`, `notes-dark.png`, `settings-dark.png`.
A missing or invalid file independently falls back to the original
native symbol. Dark uses the original base image if an actual dark
variant is absent; no guessed recolor.

The final directory must be owned by the current uid with private mode
0700 (or more restrictive readable equivalent). Every component is opened
without symlink traversal; only regular uid-owned files not writable by
group/others qualify. Files are static 8-bit RGBA PNG, each at most
1024×1024 pixels and 8 MiB. Unknown tagged color spaces, unsupported ICC
profiles, APNG, opaque screenshots, all-transparent and malformed images
fail closed. Valid standard-sRGB or untagged ordinary PNGs are accepted.
An authentic Display-P3 source should be converted offline through its
embedded profile to tagged sRGB, preserving alpha and original source
privately; the renderer does not silently misinterpret P3 or convert twice.

Artwork is decoded once per process. The original full transparent canvas
is aspect-fit into the same V41 logical artwork frame as the built-ins.
No cropping to alpha bounds, extra synthetic shadow, color substitution
or upscaling to an invented body size. Premultiplied area-filtered mipmaps
preserve detail when shrinking and native-size renders are cached.
All six source+ mip variants are bounded to 8 MiB total, plus a 2 MiB
LRU of native-size derived rasters per process. A size-cache eviction never
evicts the underlying Files/Notes/Settings source. No per-frame file reads,
network, watcher or idle work. Restart the preview session to change files,
rather than altering a pack while the compositor and apps are running.

The same native app identity chooses the artwork for Dock, native Spotlight
results, application switcher, Settings header and its exact known-native
notification source rows. Verified notification sender/identity rules are
not replaced. External installed app artwork uses the separate
[canonical canvas pipeline](external-app-icons.md). The private path is not
forwarded to external applications. `VEYRA_APP_ICON_TRACE=1` optionally reports
loaded native app names/variant and dimensions, not filesystem paths,
contents or personal data.

This is local preview infrastructure only: actual reference PNGs and their
provenance are deliberately not part of source or distribution.
