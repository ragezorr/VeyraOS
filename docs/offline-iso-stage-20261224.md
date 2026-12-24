# VeyraOS offline installer development (install.1)

Target: x86-64 UEFI, hybrid USB ISO, an independent blank internal disk
(>=16 GiB, 512/4096 logical sectors). Existing partitions/signatures,
mounted devices, swap, USB/removable media, active device mappings, missing
stable IDs, and ambiguous multiple blank targets are refused. No BIOS/CSM,
Secure Boot, automatic dual boot, existing partition erasure, disk encryption,
or claim of universal GPU support. Do not use on real data until the CI
installation and independent reboot checks have passed and hardware is reviewed.

The official Arch packages are downloaded and signature-checked by pacstrap
during the isolated image build, not at installation time. Full commonly used
firmware, kernel/initramfs, Intel and AMD microcode, SOF and Marvell, Mesa and
Intel/AMD/Nouveau Vulkan, libinput/XKB, NetworkManager/Wi-Fi, PipeWire,
Bluetooth, filesystems, bootloader dependencies, sudo and pacman keyring are
included. Build checks are pacman -Dk, -Qk, explicit package queries and ldd
on all Veyra binaries. The exact installed package-version list is shipped
with the ISO. Unsupported/proprietary drivers and actual hardware require testing.

Live includes an independent rootfs archive and exact manifest/hash. No live
account, synthetic QA user or shared pacman keyring is copied. The wizard
only exposes a real target when the Live worker reports a unique candidate.
Review explicitly confirms partitioning that device. The service verifies
the archive before writing, rechecks target identity, creates independent GPT,
1 GiB FAT32 ESP and ext4 root, verifies resulting filesystems, creates the
selected account/locale/timezone/layouts and uses UEFI fallback without NVRAM.
Root is locked. Password-backed accounts get password-authenticated sudo
and local tty1 login; no-password accounts use locked local-only auto-session
without wheel/sudo or SSH. Graphical password login is not yet implemented.

Actual CI acceptance must cover: boot hybrid ISO as USB storage using OVMF,
real wizard confirmation/installation, no network, a separate writable
pre-partitioned witness image byte-identical before/after, two boots from
the installed disk without ISO, and actual native graphics. Regular files
only on the host. No physical disk tested. The password path needs its own
acceptance before advertising it as verified. This is a development artifact,
not a physical-install release until those tests are reviewed.

## 14:46 UTC diagnostic of install.1

Run 51602332135 actually reached a non-fixture receipt with GPT, EFI
and ext4 true, 24 GiB and GUI Done at guest 313.5 s. The test had
incorrectly waited for the worker's print on serial while the worker
service logs to journald. Corrected the test to require the authentic
GUI worker receipt (fixture=false), all phases, and a displayed Done
frame, then verify an unchanged witness and make two independent boots.
No weakening of disk safety. To avoid downloading/rebuilding gigabytes
unnecessarily, the iso-verify workflow tests the exact already-created
install.2 artifact (run 51604608170, source c3f1283, locked artifact
digest), not install.1. It verifies ISO/package SHA and runs the
terminal QA on the installed disk. Hardware remains untested.
