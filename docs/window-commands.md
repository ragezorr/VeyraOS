# Window menu and titlebar gestures

The existing Top Bar «Окно» entries retain V41's dimensions, labels and order.
«Свернуть» minimizes the active native application to its live Dock thumbnail.
«Развернуть / восстановить» fills the work area or restores the saved normal
bounds. From a tiled arrangement it fills first. The conditional Files copy
progress row still goes through its original generation-scoped IPC.

The menu captures a mapped, visible, shell-owned main window on press and
checks again on release. Both edges belong to the shell: releasing on a
different row or dismissing over a real client control does not activate it.
Without an authenticated focus target, the two rows are visually muted and
inert. The action does not target a copy-progress accessory.

Double-clicking the titlebar fill/restores the same window. The compositor
recognizes two validated native `xdg_toplevel.move` grabs; native clients only
request move from their drag region. It measures the gesture in compositor
coordinates so moving the window itself cannot disguise a drag as a click.
The two taps must stay within four logical pixels and 380 ms, on one window,
with no intervening button press. Controls, wallpaper, ordinary editor input,
and third-party CSD are not reinterpreted as titlebar clicks.

```sh
xvfb-run -a -s '-screen 0 1000x670x24 -nolisten tcp' env VEYRA_TEST_XVFB=1 python3 -B tests/window_commands_smoke.py
```
