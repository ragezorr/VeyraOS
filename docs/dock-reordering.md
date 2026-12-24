# Dock drag and pin ordering

Behavior based on [Apple — Use the Dock on Mac](https://support.apple.com/en-vn/guide/mac-help/mh35859/mac): moving an item alters its position; a deliberate drag well above the Dock offers removal of the alias, not removal of files or termination; a running unpinned app remains available, and can be pinned again with Options.

Veyra currently maintains separate ordered native and registered external app groups;
Files remains the first and nonremovable slot. External apps still have a bounded
capacity. Dragging a running recent item onto a pinned peer requests pinning,
with external entries revalidated against the application catalogue before persistence.
A click, Escape, a near miss outside the Dock, a stale registry/layout, or an incompatible
drop target cannot mutate the persisted order. Removal requires an upward 96 logical
pixel margin from the resting tray and displays a drag-only “Удалить” hint. An unpinned
running process is not terminated, and an unpinned stopped app can be re-pinned in Spotlight.
The system-item shelf and minimized-window thumbnails are not reorder targets.

Existing external-only config remains version 1. A deliberate native edit upgrades
to bounded version 2 with a required first Files ID; subsequent IDs express the
explicit native pin set and order, and preserve external pin IDs. Both formats
use the existing owner-only, no-follow, asynchronous atomic persistence worker.
There is no polling or animation caused by a settled drag hint.

Known visual limitation: the existing insertion-marker approach previews the
destination; the actual reorder animates once the drop commits. Cross-group
arbitrary native/external interleaving is not implemented.
