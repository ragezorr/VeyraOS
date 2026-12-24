# Veyra Live ISO • UEFI and visual parity

## Native display correction

The first direct-render VM contained no opted-in Colloid pack. The present
core pack contains 34 exact approved raster exports, with matching original SVG
and alias source, hashes, attribution and GPL-3.0 license, excluding external
branded app icons and local user settings. Both VM and Archiso configure this
pack in a private session-owned directory; no change to the existing user's
icon files, Dock geometry, glyphs or default optical parameters.

The previous direct scanout render was `Transform::Normal`, while the same
verified Dock/popup materials require `Transform::Flipped180`. Native now
renders the shared scene into an oriented RGBA GLES texture and submits the
vertically converted scene to the GBM scanout buffer. No host pixel access.
Both software and hardware GLES use the same material instead of bypassing it.
The extra full-frame GPU pass has not been benchmarked on physical Intel.

## Local acceptance

- First-generation RAM fixture was rebuilt including the approved core artwork.
- QEMU virtio-vga, 1280×800, software Mesa; screenshot from the real VM
  framebuffer shows correct File Manager, Notes, Settings, Downloads, Trash
  and Installer slot. Journal confirms `dock glass gpu active`, no matte
  fallback; keyboard and mouse tests passed.
- Constructed a UEFI bootable 256 MiB proof image with systemd-boot, appended
  FAT32 ESP and El Torito/GPT; actual OVMF UEFI boot from DVD-ROM (not -kernel).
  Six page flips, keyboard welcome, relative mouse, active Dock glass:
  `target/iso-build-20261224/uefi-proof-acceptance/acceptance.json`.
  The VM contained **no hard disk or network**. It did not use host EFI/NVRAM.
- The proof is RAM-only and **not an installable OS**, intentionally retains
  rehearsal-only installer. Full Archiso workflow is a separate artifact.
- Hash/provenance audit and private runtime decoding test cover native
  application, places and MIME icons. The public pack has no user data,
  proprietary reference screenshots or external brand assets.

## Full Live Archiso build

`.github/workflows/live-iso.yml` on the isolated `iso-preview` branch builds
from the pinned Rust lockfile with `native-drm`, installs official Arch
packages using required signatures, creates a UEFI systemd-boot profile and
produces a checksummed ISO artifact. No host root build; the script refuses
execution outside the isolated build container. The live session is a
non-root local user with locked password and no sudo/SSH/root autologin.
Only the owned active tty1 and seat0 can be used. The live theme is verified
against bundled checksums before starting Veyra. `systemd-gpt-auto-generator`
is disabled in the live root to avoid automatic writes to another disk.

The Live build contains the real native desktop, not an installed system
payload. The actual privileged worker, offline installed rootfs, target disk
identity checks, independent EFI partition and boot/reboot on two disk
images are separate gates. Do not use either preview to erase/install on a
physical disk. Secure Boot and physical hardware acceptance remain open.

See [native-session gate](native-session-stage-20261224.md) and
[installer architecture](installer-archiso.md).

## Separate disk preparation

`veyra-installer --inspect-disks` now reads only sysfs, mountinfo and swap
metadata, with no block-device data opens. It refuses mounted/swap ancestors,
active holders/slaves, ambiguous stable identities, unsupported or read-only
devices, small or unknown geometry. Current host inspection reported only
its mounted system disk as protected. No candidate is permission to write;
the final live worker must additionally verify the boot medium, other mount
namespaces, a pinned device descriptor and the confirmed fingerprint before
each destructive stage.

The `install-preview` CI workflow builds a distinct Arch installed rootfs
without live autologin, root password or QA account. It attests its archive
and manifest. A separate disposable clone adds a synthetic locked QA account
and constructs a sparse GPT regular-file disk with a 1 GiB independent FAT32
ESP, ext4 root and actual UUID fstab, UEFI systemd-boot and generic initramfs.
The image-building script proves partition copies and filesystem readback and
never accepts real block devices. Production user creation, dedicated disk
writer and integration with the wizard remain disabled until VM acceptance.

## Verified full Archiso .2 and installed QA disk

CI revision `5526a867aaeb97f2d0cda172fdeb8fd083f8d8a6` masks
`systemd-firstboot.service` in both roots, supplies UTC as a non-interactive
default, and runs the UEFI smoke automatically. The earlier .1 ISO did
load Arch but stopped at the console timezone prompt; it is superseded.

- [Live ISO .2 and boot](https://github.com/ragezorr/VeyraOS/actions/runs/51594999937):
  successful full ISO boot via OVMF, 1280×800, eight page flips, actual
  keyboard and mouse response, verified Colloid core, active Dock glass,
  no data disk or network attached. Actual screenshot and acceptance in
  `target/iso-build-20261224/archiso-live2-proof/`.
- [Independent installed payload and QA disk](https://github.com/ragezorr/VeyraOS/actions/runs/51594999615):
  payload/manifest attestation succeeded; the QCOW2 checksum and image
  check passed in CI. Two actual UEFI boots from the QA disk (no ISO)
  reached the independent Veyra desktop at 1280×800, native artwork and
  active glass. Original image unchanged; writable witness before and
  after SHA256 `9011a54d4d7f30245565a2acf4925653f7a6ebad52092913165e72fcf8ca26a3`.
  Proofs in `target/iso-build-20261224/installed-live2-proof/`.

The above establishes an actual bootable live system and an independently
bootable installed filesystem, **not** the actual disk-writing installer.
The installer remains a test-image wizard. The privileged worker, verified
target selection, user setup and offline install from ISO into a second
virtual disk with a protected witness are required before installing on a
physical separate drive. No physical block devices, firmware or host
account/network configuration were changed.
