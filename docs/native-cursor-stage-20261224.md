# Veyra native cursor • 2026-12-24

The former native cursor used hard-edged rectangles, a crosshair for every
resize direction, and began on the top-left edge. Replaced by original
antialiased vector shapes (black fill, white outline, restrained shadow),
with a separate hotspot for the arrow, hand and centered resize/text shapes.
The visual convention is inspired by Apple's [pointer guide](https://support.apple.com/en-az/guide/mac-help/mh35695/27/mac/27)
and [default pointer colors](https://support.apple.com/en-ie/guide/mac-help/mchlp2920/27/mac/27),
not a copy of an Apple image. Shapes upload once per scale via GLES; the
native cursor is composited into the same oriented RGBA scene. Native
initial hotspot is centered; lock-screen motion also redraws the pointer,
but the initial secure black frame and sleeping display remain cursor-free.
Existing Winit nested sessions keep their host cursor theme, no host setting
or existing Dock geometry/art is changed.

Standard wp_cursor_shape_manager_v1 is available: Smithay validates focused
pointer/serial before applying client named cursors. Installer explicitly
requests Text over username, hostname, and password fields, Default
otherwise. System/resize/drag/focus/lock precedence retained. Arbitrary
client cursor surfaces and hidden requests still have the previous visible
compositor fallback (not a general bitmap cursor implementation). Hardware
DRM cursor plane and old/new pointer damage optimization are not implemented;
native currently redraws the scene on pointer motion.

Actual isolated QEMU virtio-GPU 1280x800 acceptance using the new binaries
and 1x screen: arrow, diagonal resize at installer window corner, Text
I-beam in actual Account field (Wayland request and native shape confirmed),
22 page flips, keyboard/mouse, Dock GPU glass, no raw disks/network, and
no installation. Screenshots and acceptance in
`target/cursor-20261224-acceptance-2/` including
`native-cursors-three-5x.png`: real cropped frames, enlarged nearest-neighbor
5x. Unit raster tests at 1x/2x confirm contrast, hotspot, antialiasing and
distinct resize directions; native physical hardware cursor performance
and actual 2x screen output have not yet been measured.

Live .3 CI now includes the real cursor test; the previously downloaded Live
.2 ISO has the old cursor. Both are Live development images, not final
installers. No real disk worker is enabled.
