# Control Center: Wi-Fi and Bluetooth backends

These adapters are called by the Control Center's background worker. Reading
the panel does not start or configure services. Hardware changes are made only
after a deliberate user action in a session started with live controls
enabled. A software radio change can drop an active connection; testing uses
fake commands, not live radio mutations.

- **Wi-Fi:** takes a single NetworkManager radio snapshot with
  `/usr/bin/nmcli` (running status and hardware/software radio state only).
  No profile, MAC, IP, SSID or access-point discovery is needed here. The
  separate Wi-Fi popup is still responsible for reporting link state from its
  read-only monitor. With NetworkManager stopped, hardware missing or
  hard-blocked, the control is unavailable. Changing the radio uses only
  `org.freedesktop.NetworkManager.WirelessEnabled` on the system bus, with
  service auto-start and interactive authorization disabled. No network
  selection, reconnect request, scan or global networking change is sent.
- **Bluetooth:** selects one unambiguous kernel `hciN` controller and reads only
  BlueZ `org.bluez.Adapter1.Powered` on that controller. No pairing, device
  list, discovery, rfkill override or service autostart. A missing daemon,
  inaccessible adapter or multiple adapters results in unavailable rather
  than powering an arbitrary controller. Only that same controller's
  `Powered` property may be changed after user input.

Both use fixed allowlisted executables, bounded output and deadlines, no shell,
no privileges or configuration writes by Veyra. Command failure is not success;
a normal successful transaction also must read back the requested state. The
worker refreshes the observation after failure rather than issuing retries.

Primary API references:
[NetworkManager nmcli](https://networkmanager.dev/docs/api/latest/nmcli.html),
[WirelessEnabled and WirelessHardwareEnabled](https://networkmanager.dev/docs/api/latest/gdbus-org.freedesktop.NetworkManager.html),
[BlueZ Adapter1](https://github.com/bluez/bluez/blob/master/doc/org.bluez.Adapter.rst),
and [systemd busctl](https://www.freedesktop.org/software/systemd/man/latest/busctl.html).
