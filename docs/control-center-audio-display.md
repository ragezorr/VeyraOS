# Control Center: audio output and panel brightness

The Rust device adapters use existing local system services. Opening Control
Center only reads current values. Host writes must be explicitly enabled for
the compositor; even in that mode, only a confirmed slider action requests
a write. Development/test fixtures never call a live setter.

- **Audio** uses WirePlumber's fixed `/usr/bin/wpctl` and the current default
  audio sink, not a driver or saved profile. Its percentage is limited to
  0–100%, and setting volume does not silently change mute. A missing default
  sink or unavailable audio server yields an unavailable reading.
  See [wpctl](https://pipewire.pages.freedesktop.org/wireplumber/man/wpctl.html).
- **Display** reads only kernel-backed panel entries under
  `/sys/class/backlight`, prefers raw over platform over firmware, and
  declines two equally ranked candidates. It shows the actual level when
  the driver exposes one. The setter is an unprivileged `SetBrightness`
  call on the current user's active logind session; it enforces a minimum
  of at least 5% of the driver range to avoid blacking out the display.
  The adapter waits briefly for the same device to confirm the raw setting;
  the refreshed slider still shows the actual hardware level.
  No external-monitor DDC or keyboard-backlight control is implied.
  See [systemd-logind](https://www.freedesktop.org/software/systemd/man/latest/org.freedesktop.login1.html).
- The runner uses fixed command paths, a clean locale/environment, a bound
  on output and execution time, and no shell, sudo, or authorization prompt.
  A missing service, rejected command, or unavailable/ambiguous target is
  handled without attempting a privileged fallback.

Tests exercise the parser, clamping, verification of a temporary backlight
directory, fake service request arguments, and child-process timeout/caps.
The development host was checked read-only: WirePlumber returned a value,
the Intel panel exposed a measured value, and the active logind session
advertised the appropriate method. No real volume or brightness was set.
