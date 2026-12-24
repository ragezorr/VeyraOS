# Spotlight: scope and file results

Spotlight reads directory entries and metadata on its background worker. It
matches **names**, not contents, with case-insensitive Cyrillic-aware matching
(ё/е), exact and prefix matches before token matches, and stable tie-breaking.
Up to six entries are returned from a bounded breadth-first scan: at most
8,192 observed entries, 512 queued directories, eight levels of descendant
directories, and a 180 ms cooperative time budget. This is an initial local
search, not a persistent full-disk index. Newly edited queries can cancel
older walks.

Set `VEYRA_FILES_START_DIR` to the intended working folder for the session,
or set `VEYRA_SPOTLIGHT_ROOT` explicitly to use a different scope. Without
either setting, only the application catalog is searched. An invalid scope
never falls back to the home directory. The scope must be an absolute,
non-symlink directory on one of the supported local Linux filesystems (ext,
Btrfs, XFS, tmpfs, OverlayFS, F2FS). Root, kernel pseudo-directories, hidden
entries inside the scope, links, mount crossings, executable-mode files,
recognized launcher extensions and special nodes are not searched. Linux
`openat2` and its no-cross-mount constraint are required, with no weaker
fallback. Results retain exact raw names but display a sanitized relative
breadcrumb. No index or search data is written to disk.

Only a deliberate activation opens a file or folder. The same GIO opening
policy as Files checks regular-file executable headers/MIME and requires a
configured default handler. Spotlight additionally pins and revalidates the
scope and exact entry metadata before requesting the handler. Folders use
the configured default handler for `inode/directory`, not an implicit
change to a window's Files browsing root. The caller supplies the nested
Wayland socket, removes the outer X11/session bus routes, and never invokes
a shell. Applications requiring XWayland, the existing desktop bus, or
their own session-specific integration may not work in the nested demo.
This is not a sandbox for external handlers, and once GIO receives the
real pathname it cannot guarantee against subsequent replacement by
another process.

The automated search and path-opening checks use disposable fixtures; they
do not index personal paths or launch installed applications.
