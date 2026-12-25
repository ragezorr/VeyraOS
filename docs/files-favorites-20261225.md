# Finder Favorites

The Favorites store contains exact observed home-folder bookmarks with a random persistent record generation. It is
not a filesystem permission grant. The private per-user configuration stores
the raw relative path and Linux device, inode and birth timestamp for both
the scope root and bookmarked folder. Birth timestamp support is mandatory;
an inode number alone can be recycled. Names are hex-encoded raw bytes, not
round-tripped through display text. Directory content changes do not
invalidate a bookmark; missing, renamed or replaced target/scope paths
fail closed. A bookmark does not follow symbolic links, bind mounts or
different volumes. A maximum of eight records and 24 components per path
are accepted, with bounded private configuration size.

Pin requires the exact observed Directory/Source pair and verifies the
current source stamp before persisting. Unpin removes only that exact
bookmark, never the folder or its contents; stale bookmarks can be removed.
The store uses a private mode-0700 configuration directory and mode-0600
regular non-linked file, nonblocking inter-window advisory lock, re-read
and merge, fsync of temporary file, atomic rename and directory fsync.
A malformed, linked, broad-permission or wrong-scope store is not overwritten.

UI integration: context menu on a scoped home folder, Favorites management
dialog with Pin/Open/Remove, sidebar shortcuts. On open, compare actual
Browser watch directory to the backend's resolve_observed result after
navigation. For a modal, capture the entire Favorite record and pass it to
unpin_observed/resolve_favorite_observed, not a mutable list index. Stale
records must display unavailable rather than navigate to newly created
folders. Native UI smoke uses disposable home/config and separate Xvfb
display. No USB mounting, ISO builds or user file operations are involved.

Backend: 8/8 unit tests passed; actual native light and dark Xvfb :117 UI tests passed (pin by context, sidebar open, restart persistence, stale path refusal and explicit unpin), retaining original directory inode/bytes. See tests/files_favorites_ui_smoke.py and local screenshot/log output under target/files-audit-20261225/favorites-ui-1798199551.
