# Session parity — 25 Dec 2026, local QA only

No ISO build, repository push, physical shutdown/reboot, disk write or USB acceptance was performed.

## Changes

- Greeter, passwordless compositor login, and lock screen share the exact `veyra-shell::secure_power_menu` rendering, hit geometry, and pure selection/confirmation transition. Row selection cannot invoke an action; a separate confirmation is required and defaults to Cancel. Mouse release and keyboard press/release must match. Escape, focus loss and a changed menu disarm pending input. Passwordless preview keyboard activation now requires explicit focus, matching compositor. Host preview actions are local demonstrations.
- On pre-login, all available actions may be chosen; after locking a running desktop only sleep is allowed. Restart/shutdown require unlocking and taking the desktop's existing two-phase save/quit path. A denied pre-login native action restores Login and an error, never the desktop. Sleep from Login returns to Login, from desktop/lock returns to Locked, with first wake key consumed. Native availability requires immutable installed policy, local active session, unique login1 owner and affirmative noninteractive Can response; dispatch independently rechecks. No authorization override.
- Secure renderer tracks menu, help, notice and auth state independently, never reads client textures. New nested `--desktop --login-screen` only opens the preview login, not native authority. Existing native greetd/PAM and passwordless systemd service/return path retained.
- QA clicked exact longest contiguous marker in the test client rather than a bounding box of matching wallpaper pixels. This resolved a false test failure reproduced in existing legacy desktop test. No product input/focus workaround was used.

## Results

- 719 Rust tests passed (22 ignored); 29 Python protocol/installer/boot tests passed. Workspace build successful and `cargo check -p veyra-compositor --features native-drm --offline` passed. `git diff --check` clean.
- Isolated authenticated Xvfb, separate HOME/XDG profile, no host session/system D-Bus: passwordless dark and password-protected light both passed `tests/session_secure_power_live_smoke.py`. Cancel, menu confirmation, disabled actions while locked, sleep/wake origin, real guest input isolation, logout and reentry verified.
- Existing `session_auth_live_smoke.py` dark password case passed wrong password, increasing backoff, invalidated auth after loss of focus, correct password, sleep/wake, lock input isolation, logout/re-auth; no plaintext fixture in logs or peer.
- Existing `session_power_live_smoke.py --case all` light passed real guest lock/opaque client repaint isolation, logout, shutdown of nested process, actual local launcher restarting into a new nested PID, persisted test Notes, and refusal with a foreign client. Dark `--case save-failed` passed refusal, retention of both running clients/unsaved text, and recovery after correcting the synthetic save error.
- Xvfb and NumPy QA packages were extracted locally from Arch packages after checking signatures against the installed official Arch keyring; no host package installation.
- Current interactive preview: systemd user unit `veyra-session-parity-1798192127.service`, PID 109998, login opacity endpoint 255 verified; isolated demo profile with host controls readonly. Old standalone demo stopped only after new preview was verified. Actual OS PAM authentication, login1 actions and systemd relaunch on real hardware still need native runtime acceptance once an ISO is authorized. No multi-account support is implied.
