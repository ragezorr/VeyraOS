# VeyraOS: extended native desktop (2026-12-25)

This is source and local-preview work, not a rebuilt ISO or physical installation.

## Implementation

- Real same-card DRM secondary scanouts have separate GBM swapchains and individual GLES scene textures. The primary shell and its Dock/Control Center materials are unchanged. Secondary scenes paint the actual wallpaper and local viewport of real Wayland window trees, popups, decorations and software cursor.
- The active head inventory drives one distinct wl_output global per head, exact selected physical mode/refresh, common scale, logical position and surface enter/leave. The default geometry places secondary heads horizontally to the right of primary. The primary shell continues to occupy only primary.
- Shared desktop geometry handles fractional pointer movement across real edges, not empty gaps. Window dragging can traverse the seam. Maximize/fullscreen chooses an output-local work area; transient dialogs and the Files progress accessory use their owner's monitor. On removal, surviving window positions are translated and windows on the removed head are relocated to a live work area; the stale output registry global is disabled immediately, then removed after a grace period to avoid a bind race.
- Native same-card hotplug uses active-seat-only udev notifications and bounded cached topology reconciliation with exclusive CRTC validation. New allocations are deferred during mode trials; removed/unavailable secondary scanouts are retired, stale flips cannot be matched to reused quarantined CRTCs. Secondary buffers are allocated before activation. Mode IDs are stable across topology updates.
- Secure frames never reuse an old independent client scene; the protected primary is mirrored to all active scanouts for lock/login/sleep. Power modal is temporarily mirrored as the primary system dialog. Desktop extended state is not falsely relabelled by temporary mirroring.
- Display Settings and bounded private protocol v5 distinguish confirmed independent outputs from mirror state. Secondary mode controls are not faked. Prior primary resolution/scale trial and 15-second rollback retained.

## Verification

- `cargo test --workspace --offline --locked`: 903 passed, 25 ignored.
- `cargo test -p veyra-compositor --features native-drm --offline --locked native_output`: 8 passed; native feature check and workspace build succeeded.
- `python -m unittest discover -s tests -p 'test_*.py'`: 41 passed.
- Existing display settings smoke: light/dark mode/refresh/scale, explicit keep/revert, light timeout rollback passed.
- Existing secure login/power/lock/logout light password smoke passed.
- Debug-only private Xvfb extended fixture (`tests/settings_extended_desktop_smoke.py`): independent real GLES targets with an actual C Wayland peer, two distinct wl_output globals and enter/leave, exact 320x200 client pixels moved from primary to secondary via genuine input; secondary maximize 800x600/restored position; simulated unplug removes global and rehomes the client, reconnect advertises a new global. Verified distinct primary/secondary pixels, not a mirrored image. Secure-path fixture verifies no client color on lock and restoration after unlock, and verifies scene orientation. This simulates connector events, not physical KMS.
- Latest actual nested preview: `veyra-extended-preview-1798210472.service`, PID 330610, active X window 0x1a00002, Settings PID 330634. Compositor executable SHA256 c4a258e1e13c29f02492238d9a5d7673105ba67c5618f480ae1f9862df71d9b4 matches running process. Actual laptop inventory is one read-only display. No native host modesetting.
- Logs/artifacts: `target/files-audit-20261225/extended-1798210323/`, `target/extended-qa-1798210404/`, `target/extended-qa-1798210428/`, `target/extended-security-qa-1798210472/`, `target/extended-security-qa-1798210507/`.

## Explicit remaining limitations

Only outputs of the selected GPU and a common scale are supported in this stage. Primary unplug stops safely; automatic primary promotion, multi-GPU, user-configurable arrangement/mirror policy, independent secondary display mode/scale controls and secondary shell chrome are future work. No physical dual-monitor or QEMU DRM acceptance was performed on this computer. The current source has not been packaged into an ISO, flashed or pushed.
