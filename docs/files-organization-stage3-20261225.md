# Finder third parallel package — December 25

Five independently implemented and integrated lanes:
- Tags: real seven-color collections in independently scrollable sidebar, bounded worker, partial state in contextual palette for multi-selection, apply-all/remove-all transaction with exact-source verification.
- Favorites: observed folder drag pin at insertion gap, reorder without moving payload, same-record no duplicate, persistent order, scroll while dragging; stale list/record detected.
- Smart folders: named saved advanced search queries, open from sidebar or manager and run fresh, edit/delete metadata only, exact observed scoped root.
- Open With: real trusted installed binary + matching MIME registry candidates, one-time launch or Veyra-private default per detected MIME, exact observed file/identity before launch, no host MIME settings edits.
- Conflicts: cross-filesystem worker pauses on exact conflicting item, explicit Stop/Skip/Keep Both, reserved suffix and no-replace verification, durable alternate destination journal for folder and regular-file moves.

Native packaging source additions: lightweight GTK editor, image/PDF/archive viewers and mpv, with exact package names and dependency checks. No package install or ISO build, no GitHub push. Physical USB, fresh installed boot and playback/visual availability of native payload packages remain to be verified later. All tests use isolated disposable files and private UI sessions. Dock and Control Center unchanged.

Scope limits: home-root tag/smart collections are bounded and show partial status; tag identities do not automatically migrate across inode-changing transfers; favorite pin maximum eight; chooser lists only actually registered supported applications with fixed trusted launch commands. Conflict choices never overwrite existing data. Keep Both keeps source/destination exact and may fail closed on metadata or unsupported mounts.

## Final acceptance
**842 Rust tests passed, 0 failed, 25 ignored**; workspace build and native DRM check passed. Source build scripts syntax-check passed. 28 actual GUI theme scenarios passed across five lanes and previous Finder regressions (tags 2, favorite drag 6, smart folders 4, Open With 4, transfer conflicts 6, context/Trash/tabs 6). Actual installed Kate/KWrite nested Wayland surfaces and private default reopen after restart were verified. Lightweight native package source manifest was checked, not booted.

Fresh preview: compositor PID 228054, Files PID 228074, desktop 1000×670, mapped Files 708×413. X11 active window verified PID and binary SHA-256 matches final executable. Uses isolated home and fake scratch volumes; no host file modifications.
