# Files: native inter-window drag and drop

Ctrl+N / Super+N on a compositor-owned native Files window opens another
window in the same root. Up to four extra Files processes are tracked and
reaped by the nested compositor; their surfaces remain the same native app
identity, not new Dock apps. The primary global File-menu IPC remains routed
only to its actual focused primary PID. Secondary views have local context
menus and keyboard operations, but no separate global File-menu/lifecycle
endpoint yet. Close secondary windows before app Quit or session end; a
pending mutation refuses secondary Close/Escape. Safe session end refuses
rather than forcibly terminating any open secondary Files process.

Same-window DnD retains its original direct gestures. Crossing the source
surface starts a genuine wl_data_device drag. Release over an exposed second
Files window's current directory, folder, or valid Favorite. A copy modifier
(Alt/Option) held after starting the gesture and before crossing the source
boundary fixes the real protocol action to Copy; without it the action is
Move. Source selected raw identities are captured at initial press. The
receiver's actual current observed directory / child / Favorite is captured
when hovering, and confirmed again after receiving the drop. Target changes,
unknown names, no-replace collision or external mutation are handled by the
same existing worker and partial-result reporting as local DnD. Folder moves
use same-mount no-replace rename; unsupported mixed-folder copies refuse.
After the target worker confirms its result, the source window refreshes
the exact current directory; the source never independently deletes files on
a Wayland Move acknowledgement. Clipboard state is not used.

## Trust boundary and lifetime

The compositor gives only its own native Files processes a per-session
random 32-byte secret via a private inherited stream fd, never argv/MIME/
environment value. Files consumes it only from the compositor's actual
Wayland peer PID matching its parent. The compositor independently allows
native private-MIME DnD only between tracked Files surfaces using Wayland
peer credentials, rejects other targets, and excludes external sources from
native Files drop targets. Incoming generic URI/file/text or forged private
MIME is not trusted: the receiver accepts only the internal HMAC-SHA256
packet after actual drop, including an expiring nonce and observed directory
and source dev/inode/stamps, raw bounded names, action and root. Source
publishes this packet once and only after dnd_drop_performed; the receiver
revalidates via existing secure worker, never overwrites, and never falls
back to external URI deletion/copy. Reads/writes use bounded 2-second pipes.
Esc, invalid or disappearing target, offer leave, source loss and lock
invalidate the negotiated target before releasing Smithay's grab, preventing
a cancelled drop from becoming a mutation. Already submitted explicit
operations run to their verified worker result; no forced rollback or retry.
No host Wayland bridge, no filesystem/credential change outside user root.
Same Linux UID processes with direct access to process memory/files naturally
are outside this nested compositor trust boundary.

## QA

- Native Xvfb cross-window smoke in both themes: Ctrl/Super+N, blank/current
  directory move, Alt child copy, Escape cancellation, no-replace collision,
  directory inode preserved, source refresh, secondary close/reap.
- Authenticated lease test: raw names and stamps preserved; tampering,
  truncation, wrong session key refused.
