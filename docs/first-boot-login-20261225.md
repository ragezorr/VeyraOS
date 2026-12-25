# First Boot & Login — 2026-12-25

## Implemented in local source
- Password-protected installed accounts use greetd with a dedicated locked system greeter account and Cage. The standalone Rust Wayland greeter reuses the Veyra Login/Lock screen renderer (wallpaper, current date/time, avatar, masked password). It does not run the user's compositor, launch desktop apps, access their home or directly authenticate. The installed user's home is mode 0700.
- The helper uses the documented greetd IPC over a root-owned peer socket, exactly one secret PAM prompt, bounded messages, cancellation on rejection, and a fixed /opt/veyra/bin/veyra-session command. No plaintext secret passed as arguments, environment, or log. The Rust storage is cleared after use. The Python helper is a short-lived process; its internal immutable temporary allocations are not claimed to be securely erased.
- A wrong password never schedules a desktop session; retries are limited. The preview exclusively accepts the synthetic value "veyra" and never contacts system login. Passwordless preview is also isolated.
- Explicitly passwordless installed accounts keep the already implemented local systemd PAM session, locked Linux password, no wheel/sudo and no remote login. The first boot now presents the login button before the desktop is shown; logout returns to a new local PAM session and that screen. This is not a password-protected security boundary.
- Selected locale, timezone and XKB preferences persist via locale.conf, localtime, vconsole and existing input-source configuration. The graphical password login starts with the exact selected password layout; Alt+Shift switches other configured layouts. Login and lock screen labels/date support Russian, Ukrainian and English. This does not imply every desktop application is fully translated.
- Native user session keeps existing logind, NetworkManager, PipeWire/WirePlumber and terminal integration. The passworded desktop returns to the greetd screen when the compositor exits on logout. The passwordless root-owned service remains distinct.
- Future CI has two paths: actual USB install of a passwordless account and explicit first-login/reboot; separate real USB install with a synthetic password, rejected wrong password, accepted PAM login, two boots and logout/relogin. These require the next authorized ISO and are not reported as passed.

## Local verification
- Workspace Rust tests: 707 passed, 22 ignored. Python: 29 passed (8 greetd protocol, 17 installer worker, 4 boot config). Fake greetd sockets exercise accepted secret, wrong password, unexpected passwordless success, visible or repeated secret prompts, informational messages and failed session launch. Shell syntax and git diff check passed.
- The current executable was built and launched on the laptop in preview mode. A new Wayland window submitted its first frame (VEYRA_GREETER=preview-frame). Exact renderer output captured at 1280x800: password and passwordless (both explicitly labeled demo).
- The host's real password, login configuration, network and power were not changed. Actual greetd/Cage/PAM boot and native disk acceptance are not verified until the next ISO. No ISO, CI, commits or GitHub push initiated.

## Primary protocol references
- https://man.archlinux.org/man/greetd.5.en
- https://man.archlinux.org/man/greetd-ipc.7.en
- https://archlinux.org/packages/extra/x86_64/cage/
