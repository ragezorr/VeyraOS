# Verified installed application artwork

Veyra resolves installed application artwork only from its existing trusted
system XDG desktop catalogue or an independently verified notification sender.
The accepted desktop ID, direct executable and sender generation still decide
which app the window/notification belongs to; a logo never grants identity,
launch permission, a pin or a badge. Arbitrary app-provided names, paths, inline
raster hints and unverified clients do not enter the normalization pipeline.

The existing background resolver now passes original decoded static PNG or
bounded safe SVG art through the generic canonical canvas function. Compatible
art stays a single body; legacy irregular art is aspect-fitted into the neutral
template. Brand colors, original sources and full authored margins are retained
where possible; neither Linux theme icons nor installed files are modified.
The same authored source and canonical body apply to installed Spotlight rows,
verified external Dock entries, the app switcher and independently verified
app-notification icons. The catalogue worker now keeps a verified 320×320
canonical canvas, enough for the actual 104px body in the 2× switcher. The
separate notification-history worker uses the same source at 128×128, since
its painted notification icon is only 28 logical pixels. Raw/ordinary
notification artwork still has its original strict 128-pixel bound. It is appearance-neutral, not a fabricated
dark variant. Native and untyped/raw notification art retains its prior path.
A tagged canonical canvas uses the same approximately 80.5% optical body
as the built-in app canvas at the Dock, preserving badge anchoring, launch
identity, magnification, indicators and hit targets.

The resolver cache holds at most 48 entries and 4 MiB of normalized rasters
per worker; installed-file keys include safe asset path, file device/inode,
size, owner/mode, change/modify timestamps, and canonical/raw style. The
resolution tier is fixed per worker. Real 1×/2× shell drawing reuses the
decoded canvas at native dimensions. The existing 30-second TTL applies
to mutable system assets, not immutable explicitly prepared theme sources.
Exact aliases of the same immutable Colloid raster share its cache key. Each worker lookup rechecks source availability and metadata
before accepting a cache hit, with bounds on SVG expansion and PNG sizes.
Missing or replaced art cannot reuse stale cache entries. Existing live
Dock entries own the last resolved immutable icon until the catalogue is
refreshed or the session restarts; there is no filesystem watcher, per-frame
I/O, or additional idle timer.

## Optional private local Blender preview

Use the same explicit private preview directory as native icon artwork:
`VEYRA_LOCAL_APP_ICONS=/absolute/private/directory`.

The resolver recognizes the additional fixed filename `blender.png` **only**
for the verified installed Arch entry `/usr/share/applications/blender.desktop`
with exact ID `blender`, Icon=blender, and root-owned non-writable direct native
ELF `/usr/bin/blender`. The catalogue entry is revalidated; independent
notification verification also requires the actual matching executable.
Debug fixture entries, unrelated programs, spoofed labels/titles and arbitrary
icon paths cannot select this override.

The private source uses the same bounded static sRGB RGBA PNG validation
as the native local artwork pack. The complete original transparent canvas
is area-prefiltered and fitted without adding a plate, shadow or recolor.
The single explicit source is cached by opened-file metadata and revalidated
on resolver lookups; invalid/absent/replaced files fall back to independently
resolved installed artwork. No invented dark variant. Optional trace reports
only the fixed app ID and canvas dimensions, never the private path or pixels.
The preview directory is not inherited by external applications. No Blender
source images, Apple images, executable downloads or host theme installation
are part of this Rust implementation or distribution.

## Optional Colloid artwork layer

An explicit private directory selected at launch with
`VEYRA_COLLOID_ICON_THEME=/absolute/private/prepared-pack` adds approved
artwork only. With Colloid selected, external applications first resolve the exact
trusted **desktop Icon= token** from that pack. Its authored silhouette,
colors and shadow are fitted to the common canvas without a new plate.
If unavailable, verified Blender falls back to its own private original;
other applications use their installed artwork. The installed metadata/actual
sender and executable checks are unchanged. A lookalike display name,
window title, unknown alias, unsupported source or missing asset has no
power to select art. The previous trusted XDG source and generic fallback
remain available. No change to application execution or host theme.

For selected file search results, the shared typed file-art classifier
uses the raw scoped filename, actual directory/executable metadata and
canonical known-folder role. It does not read file contents to create a
fake thumbnail. The shared private artwork is preloaded before first frame;
if the requested role is unavailable, Spotlight retains its original
visual fallback. No change to search ranking, scope, opening commands,
toolbar, Control Center, topbar, or window chrome. Prepared external
Colloid artwork remains a separately licensed asset pack; the private
directory is not inherited by external programs.
