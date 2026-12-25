# VeyraOS monitor configuration — 2026-12-25

## Scope and implemented work

- Settings includes a proportional display arrangement diagram. Selection and dragging prepare a legal snapped layout; negative origins and vertical/horizontal arrangements are supported. Mode + exact refresh, scale, primary selection, extended and duplicate commands act on the authenticated catalogue, never invented hardware choices.
- Private IPC v6 carries a bounded complete DisplayLayout of up to eight heads (individual exact advertised mode, scale and logical x/y, primary ID and extend/mirror). Strict validation rejects duplicate or inactive IDs, missing heads, disconnected layouts, overlapping extended rectangles, invalid scales, overflow and malformed messages. Legacy primary-only fixtures remain supported without exposing unsupported operations.
- Native DRM provisions each selected owned scanout independently, preallocates textures, stages exact modes through TEST_ONLY, reorders the existing owned primary without rerouting CRTC, and confirms the complete layout only after the required actual page flips. Partial failure initiates compensating rollback; uncertain buffers or failed compensation stop safely. Mirroring is an explicit policy, distinct from temporary protected-frame mirroring.
- State advertises independent Wayland globals for extended outputs, with per-monitor scale and exact physical timing; selecting another primary preserves surviving output identities. Desktop geometry and pointer movement follow negative/vertical layouts; moving and fullscreen/maximize remain output-local. Prior normal/fullscreen-return positions translate with surviving screens. Mirrored displays expose one logical workspace to clients while individual scanout modes remain separate.
- The complete configuration is a transaction: a 15-second countdown begins only after confirmed presented readback. Timeout, explicit Revert, owner/focus loss or topology change revert the whole prior layout, or restore compatible surviving settings and report failure if exact rollback is impossible. A pending trial is never saved. Keep persists only the verified readback; save errors fail and revert rather than silently claim durability.
- Installed, non-Live native desktop reads its private user file once after a confirmed inventory is available, atomically writes `display-layout` with mode 0600 only after Keep, and matches exact connector labels and physical mode timings after restart. Corrupt, missing, ambiguous, or changed inventory falls back to current safe defaults. Persistence is tested using an explicitly guarded, private Xvfb fixture and does not touch the host's configuration.

## Verified

- Full Rust workspace: 921 passed, 25 ignored.
- Native DRM test subset: 10 passed; native feature compile check and local workspace build succeeded.
- Python discovery: 41 passed.
- Graphical full-settings fixture in light and dark themes: independently rendered secondary scene, separate scale, actual secondary framebuffer mode resize, Keep/Revert, mirror vs independent, vertical arrangement from genuine mouse drag, primary reassignment and exact timeout rollback. Synthetic fixture has a fixed actual outer X11 framebuffer, and only offers a primary reassignment at a matching physical size. Physical refresh/modesetting is covered by native code and targeted tests, not simulated hardware proof.
- Real private storage + restart fixture: confirmed new mode saved, rejected/unconfirmed trial did not modify file bytes, fresh compositor restored exact saved layout and independent framebuffer dimensions. No physical reboot.
- Legacy settings display UI regression light and dark passed (mode/refresh/scale, keep/revert, light timeout rollback). Latest full dark GUI, plus latest light actual Wayland globals, seam drag, maximize, lock/unlock and simulated disconnect/reconnect, passed.
- Current read-only host preview launched as `veyra-display-config-preview-1798211284.service`, compositor PID 344869, Settings PID 344892, active X window 0x1a00002. Compiled and running compositor SHA256: 8aeea84dd84509a86b62ecad571d536cf4b97e1caac15c0ebd37178fee17aa4c. Host has one physical display; two-monitor GUI tests run on isolated Xvfb.

Artifacts: `target/files-audit-20261225/display-config-1798211039/`, `target/full-layout-qa-1798211120/light`, `target/full-layout-qa-1798211181/dark`, `target/layout-persistence-qa-1798211242/`, `target/final-layout-qa-1798211304/dark`, `target/final-extended-qa-1798211291/light`.

## Limits and handoff

Native same-GPU only. Explicit primary selection is implemented; sudden disconnection of primary still stops safely rather than auto-promoting another connector. Real second-monitor DRM configuration, refresh and physical unplug/reboot have not been exercised on hardware. No ISO generation, USB write, host modesetting or GitHub push.
