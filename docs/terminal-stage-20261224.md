# Terminal in VeyraOS Install 0.1.0-install.2

The native Linux command shell is Bash, inside the official Arch MIT-licensed
foot Wayland terminal (not a simulated console). The image package manifest
includes foot, foot-terminfo and DejaVu Sans Mono; pacstrap selects their
signed dependencies offline during CI. The exact configuration is checked by
foot --check-config and ldd in the installed root before packaging.

A root-owned /usr/local/share/applications/foot.desktop overrides the upstream
desktop entry; Spotlight indexes Russian, Ukrainian and English names /
aliases and launches the trusted native ELF with app ID foot. Veyra's existing
PID-bound external application registry manages the running Dock item with
the already-approved terminal.png artwork; no unrelated Dock assets change.
The two upstream server/client launchers are hidden to avoid duplicate search
results. Server decorations use Veyra chrome. Dark and light colors are
provided (Ctrl+Shift+T toggles); Bash runs under the ordinary session account.

No package is installed on the host development PC. Local testing uses
official signed packages extracted under target/terminal-20261224 and an
owned diskless QEMU guest. CI additionally starts the terminal through
Spotlight after the actual USB installation and second boot with ISO removed,
enters id, captures the actual window and verifies exit unmaps it.
No password/sudo or physical-hardware acceptance is implied by this test.

Local acceptance: signed Arch packages, foot 1.29.0, config and ldd passed;
diskless QEMU guest with correct C.UTF-8 locale verified Spotlight result,
actual window 744x452, SSD title bar, terminal Dock slot, uid=1000 from id,
and shell exit unmapping. Initial minimal RAM fixture lacked locale; full
installed payload generates en_US/ru_RU/uk_UA locale before installation.
The active install.2 CI (51604608170) still must verify the terminal after
actual USB installation. All host packages and physical disks remain untouched.
