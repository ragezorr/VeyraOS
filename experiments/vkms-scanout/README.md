# Veyra VKMS scanout smoke

An opt-in, standalone Rust experiment for a **dedicated Linux guest or test machine with an idle VKMS card**. It does not load drivers, install packages, select a card automatically, touch input, or run as part of the Veyra compositor. Do not use it on the active physical desktop.

Safe checks without opening any DRM device:

```sh
cargo test --locked --offline
cargo run --locked --offline -- --help
```

In an isolated guest where VKMS is already configured and accessible, supply its exact canonical primary node explicitly:

```sh
./target/debug/veyra-vkms-scanout --vkms-only /dev/dri/cardN
```

Substitute the VKMS card number for `N`. The program verifies the exact platform driver and DRM device number before opening; it then rechecks the descriptor and the kernel's DRM driver identity before requesting master. It refuses non-VKMS, aliases, render nodes, and any active CRTC. It uses an XRGB8888 dumb-buffer pair, switches each color once, requires two page-flip events for the selected CRTC with advancing sequences, then disables its initially idle CRTC. This checks virtual KMS modesetting and event delivery, not pixel capture, physical output, or Veyra's Smithay renderer. Actual VKMS execution was not performed during development on the active Arch desktop.
