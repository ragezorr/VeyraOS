# Files Column and Gallery modes

Existing Grid/List geometry remains unchanged at the default and compact
window widths; the file operations remain unchanged.
At widths of 900 logical pixels and above, the mode capsule exposes all four
buttons directly, without shrinking Search or changing other controls. Finder-style
alternative modes are also available through the existing More menu
(or right-click either mode button in compact windows) and Ctrl/Super+3/4.
Grid and List remain Ctrl/Super+1/2.

- Columns: the current directory is the active column. A plain folder click
  advances; Ctrl/Shift selection stays in the active directory. Left returns
  to the parent and selects the departed folder; Right enters a selected
  directory. Wider windows display two previous columns; medium windows show
  one; very compact windows retain the active listing only. The earlier
  columns are bounded cached listings of paths already visited, read-only and
  never file-operation targets. Clicking them opens the directory through
  the existing path checks. Only active directory rows carry normal file
  operation targets. The preview pane shows metadata and bounded thumbnails
  when enough room exists.
- Gallery: the current directory appears in a horizontal strip of selectable
  items, with the selected thumbnail (real images/PDF/video frame when
  decoded) or file artwork centered above it. Left/Right navigation reveals
  the selection. Grid/List selection is retained when switching. Wheel
  scrolling moves the strip horizontally. Preview bytes are read through
  the existing worker, size cap and fingerprint checks, not through an
  unbounded independent decoder or filesystem scan. Unsupported types
  retain a truthful file-type icon. Thumbnails are bounded, not a full
  resolution editing surface.
- The active mode is not persisted on disk. Multiple prior columns show
  only the slice centered around the previously traversed path, rather than
  separate independently scrolling columns. No external site, decoder
  installation or host settings changes are required.
