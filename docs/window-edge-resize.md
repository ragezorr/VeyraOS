# Native window resizing and placement

Drag a normal window at an edge or corner with the primary button. The
cursor changes for horizontal, vertical and diagonal resize. A five
logical-pixel inner band selects the edge; a near-corner hit uses both
axes without turning the surrounding titlebar into a resize handle.

The compositor owns the pointer gesture until release: content, Dock and
menu actions cannot receive its button edges. Clients get real XDG
configure events with the Resizing flag while dragging and a final
configure without it. Client-advertised minimum and maximum sizes, and
the workspace's finite buffer limits, bound the requested size. Upon a
client commit the opposite edge stays fixed, including if a client uses a
different normal size from the suggestion. Live resizing does not use
the animated Fill transition. A child copy progress window is fixed-size.

The green menu can place a window in the left or right half of the
available workspace, Fill it, or restore its prior floating size and
position. The halves share the available width, retain the clear gap
above the settled Dock, and are unavailable when they violate client
limits. Switch between these arranged states without replacing the saved
floating rectangle; restore it before free resizing again. Minimizing
and restoring from the Dock retains the current placement and app data.

Exercise the real edges and corners of all three bundled apps in both
themes (separate Xvfb and synthetic application data):

```sh
xvfb-run -a -s '-screen 0 1000x670x24 -nolisten tcp' env VEYRA_TEST_XVFB=1 python3 -B tests/window_edge_resize_smoke.py
```
