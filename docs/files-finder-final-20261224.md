# Files / Finder — final interaction stage (2026-12-24)

Behavior reference: Apple [drag and drop](https://support.apple.com/guide/mac-help/drag-and-drop-items-mh35852/mac) and [macOS 27 Quick Look](https://support.apple.com/en-gb/guide/mac-help/mh14119/27/mac/27). This is a native bounded Veyra implementation, not a claim of total macOS feature parity.

- Folder/file move: same-mount no-replace rename; preserved inode and subtree. Alt-copy one folder uses existing bounded journaled folder-copy transaction; mixed file/folder moves supported, multi-folder/mixed copies refused. Destination inside selected folder rejected before any batch mutation. After confirmed drops, refresh listing to avoid stale folder metadata.
- Inter-window DnD: Ctrl/Super+N; true wl_data_device; scoped expiring authenticated source snapshots, verified target identity, no externally supplied path trust. Up to four secondary windows; Alt held before crossing source bounds fixes copy. Source refresh after target's confirmed worker outcome; Escape, lock, foreign target and invalid offer refuse/cancel. Global File menu primary-only, safe session ending requires secondary windows closed.
- Quick Look video: actual duration, scrub/click timeline, Home/End, +/-5 s, K play/pause, M mute; source-rate capped at 24 FPS. Raw checked PCM from the exact selected local file through local-only audio service; physical speaker output and exact hardware A/V sync unverified. PDF pages and navigation retained.
- Accurate extension/metadata type labels and type sorting, independent of optional icon theme; no file content sniffing or new icon art.

## Acceptance

Final offline workspace: 658 passed, 0 failed, 22 ignored (existing config). No compiler warnings.
Native private Xvfb: folder move/copy inode, light/dark; real cross-window move/copy/collision/folder/lock/escape/source refresh/primary-close survivor/secondary reap, light/dark; fake MIME and URI from GTK and native-to-foreign refused without transfer; Quick Look timeline/PDF/seek/motion (6 runs); list/column/gallery/selection/archive (8 runs), primary Files lifecycle (same PID on reopen, clean quit), nested session input/logout/shutdown/restart (light 1x).
Local PulseAudio-on-PipeWire socket and fixed helper available; audio tests intentionally silent and isolated, no speaker audition.
Dock source/asset checksum audit: 21 prior Dock source/asset entries and all 566 approved pack files unchanged. The historical trash.rs checksum predates the earlier Files changes; its hash before and after this stage is 74bb86a81db6832b113a8503b98f36d368c5e88525c2a27bac9a76669d035a4f. No Dock artwork altered; additional windows share the native Files identity.

Actual host launch confirmed: compositor e9dba326a8a0a1ae68e0d23e09806b492262e7c0084b5df999a71d2a7c76ea48, Files 29615d0c1238cf5b1edb9f40b41688c0bfb361b0a6b3dc34d7f40c85d8e2eb3f; nested host Wayland, desktop frame ready 1000x670 and Files mapped 708x413. No host OS power or configuration change.

Detailed guides: files-drag-drop.md, files-cross-window-dnd.md, files-quicklook-media.md. Real fixture captures: target/finder-stage3-delivery/.
