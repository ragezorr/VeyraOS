#!/usr/bin/env bash
# Archiso UEFI x86_64 live development profile, based on official releng.
iso_name="veyraos-live"
iso_label="VEYRA_LIVE"
iso_publisher="VeyraOS"
iso_application="VeyraOS Arch Linux Live development preview"
iso_version="0.1.0-install.1"
install_dir="veyra"
bootmodes=('uefi.systemd-boot')
pacman_conf="pacman.conf"
airootfs_image_type="squashfs"
airootfs_image_tool_options=('-comp' 'zstd' '-Xcompression-level' '12' '-b' '1M' '-processors' '2')
bootstrap_tarball_compression=('zstd' '-c' '-T2')
file_permissions=(
  ["/etc/shadow"]="0:0:400"
  ["/usr/local/bin/veyra-live-session"]="0:0:755"
  ["/opt/veyra/bin/veyra-compositor"]="0:0:755"
  ["/opt/veyra/bin/veyra-installer"]="0:0:755"
  ["/opt/veyra/bin/veyra-files"]="0:0:755"
  ["/opt/veyra/bin/veyra-settings"]="0:0:755"
  ["/opt/veyra/bin/veyra-monitor"]="0:0:755"
  ["/opt/veyra/bin/veyra-notes"]="0:0:755"
)
