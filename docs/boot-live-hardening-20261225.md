# Boot & Live hardening — 2026-12-25

## Implemented locally
- Generate four UEFI entries from the Archiso template: standard Live (default), media verification then Live, isolated text diagnostics, and optional branded Plymouth preview.
- Pin `copytoram=n` to keep the installation source mounted even on high-memory machines; require read-only boot media, volatile COW, and non-diagnostic boot for the privileged installation worker. Media verification uses the actual Archiso checksum; the build must contain it.
- Run the worker as a notifying service; readiness requires both a validated payload manifest and its listening socket. Full payload verification remains part of preflight. Installer checks readiness asynchronously, blocks installation if unavailable, and still permits trying the system. Network and audio status are optional, not installation requirements.
- Diagnostic mode bypasses the graphical session and privileged installation worker; it displays read-only hardware and service diagnostics. Ordinary Live startup/recovery also remains available.
- Prepare branded native PNG art and the Plymouth theme for isolated image creation; normal boot remains without Plymouth until visual/boot acceptance. Installed boot entries also preserve a plain default.
- Extend the VM smoke harness and future CI with high-memory USB checksum and diagnostic-mode tests.

## Local validation
- Workspace: 703 Rust tests passed (22 ignored); 21 Python tests passed.
- Shell syntax checks, boot PNG dimensions/signatures, installer file-backed GPT/EFI/ext4 rehearsal, and `git diff --check` passed.
- The final getty/Plymouth ordering change is included in the subsequent Python checks.

## Pending acceptance (not executed)
No new ISO was built, no GitHub push/CI was started, no physical disks or host power settings changed. Actual UEFI boot menu, checksum path, high-memory USB boot, diagnostic isolation, theme rendering, native media/Wi-Fi/audio and installation-to-reboot must still be verified with the next authorized ISO. Physical flash readback must match the image before installation.
