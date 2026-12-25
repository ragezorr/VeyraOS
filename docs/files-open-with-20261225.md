# Files — Open With / default application

## Supported behavior

The context menu's "Открыть с помощью…" asks a bounded worker to detect the MIME of the exact ordinary file, then lists compatible installed applications. "Открыть" is a one-time launch; "Всегда открывать" saves a Veyra-only preference for that exact MIME type and launches now. Subsequent ordinary Files opening uses the registered Veyra preference first. With no preference the historical configured GIO system-default behavior remains unchanged. An absent or removed selected application is not silently substituted by an arbitrary binary. There is no modification to the Linux session's `mimeapps.list` or system MIME database.

The chooser recognizes system-packaged Kate, KWrite, Gwenview, Okular, Ark, mpv, Mousepad, Ristretto, Zathura (PDF Poppler plug-in), and File Roller if the fixed executable and corresponding package-owned MIME entry exist and advertise the safely supported exact type. No unsupported item or placeholder is shown as compatible. Desktop Exec lines are never parsed or run by the explicit chooser. Explicit launch uses fixed argv and the real validated absolute local pathname; no shell, URL expansion, terminal launchers or arbitrary executable arguments. mpv has disabled scripts, user config, ytdl, unsafe playlists, file-only FFmpeg protocol and forced window for audio playback.

## Local-only and identity policy

Directory and file pinning uses the same scoped identity and mount rules as Spotlight. The displayed Source carries exact inode, device, mode, length, modification and change stamps. Discovery and launch reject replaced files, symlinks, executable files, scripts/launchers, special files and unsupported storage scopes. MIME is queried with a bounded GIO call and exact identity is revalidated after probing and immediately before launch. A third-party viewer still receives a real path; once dispatched that external app is responsible for future access, edits, document parsing and any concurrent pathname change. This is not a document sandbox. Current explicit chooser is for single ordinary files in the home scope; storage preview restrictions stay intact.

Preferences live in a user-owned mode 0700 XDG directory `veyra-files` as mode 0600 `open-with.v1`, under a nonblocking cooperative lock; bounded typed records, private temporary file, atomic rename and fsync. A launch that succeeds but a preference save fails has distinct user feedback. No host preference file is written.

## Native image source integration

The existing common `iso/live/packages.x86_64` manifest is used by both live build and installed payload (the latter excludes only archiso/install scripts). Future builds include lightweight native applications Mousepad, Ristretto, Zathura + PDF Poppler, File Roller, mpv, GIO/shared-mime-info and archive utilities zip/unzip/7zip. All package names and dependency closure were checked offline in the laptop's existing official Arch core/extra sync DB. Approximate closure versus the baseline (packages before optional archive utilities): 120 MiB extra compressed downloads, 562 MiB installed, 150 extra dependencies; actual future ISO compression/size differs. KDE alternative package closure would be about 325 MiB downloads and 1.26 GiB installed. No new ISO, package installation or physical device operation was performed.

Authoritative registry filenames:
- https://archlinux.org/packages/extra/x86_64/mousepad/files/
- https://archlinux.org/packages/extra/x86_64/ristretto/files/
- https://archlinux.org/packages/extra/x86_64/zathura-pdf-poppler/files/
- https://archlinux.org/packages/extra/x86_64/file-roller/files/

Installed payload source now verifies the expected binaries, desktop registrations, PDF plug-in and MIME cache and checks document application shared libraries. The live build verifies the package inventory if exposed by archiso. Both source scripts passed shell syntax validation. These native-package checks run in a future isolated image build; actual installed-machine execution remains unverified.

## Verification

- 9/9 targeted library tests passed, covering executable/header refusal, exact version/pin, bounded GIO, asynchronous worker, installed capability parsing, private atomic per-MIME preference, foreign/symlink/corrupt record refusal and stale-choice rejection.
- `tests/files_open_with_ui_smoke.py` passed on dedicated isolated Xvfb display :129 in light and dark themes. Real installed Kate and KWrite Wayland surfaces mapped (640×480), exact fixture pathname observed in their child argv, one-time choice left preference absent, explicit default saved only Veyra private file, restart and double-click selected another matching file with actual KWrite, original fixture tree and separate Linux MIME file unchanged.
- Evidence (local target): `target/files-audit-20261225/open-with-native-1798201015/{light,dark}/`, with chooser/context and actual app snapshots and trace logs.
- No physical disk, real user document, host package or host MIME association was modified.
- Legacy `tests/file_open_smoke.py` also passed both themes on dedicated :130 after making its startup wait match the actual mapped/settled Files window, including actual isolated GIO handler, exact filenames with spaces/non-ASCII/leading dash, existing default path, no-handler and executable refusals, unchanged MIME file and fixture.
