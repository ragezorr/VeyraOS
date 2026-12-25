# VeyraOS install.3: Live hardware feedback

The install.2 hardware report exposed two intentional limits: the Live service
had NetworkManager installed but not enabled and forced read-only system
controls, and the worker returned only a unique blank internal disk. An empty
list dropped the UI into rehearsal mode. This made real SSDs with an existing
partition table invisible.

## Network

The new Live profile starts NetworkManager, selects `network-live`, and grants
only its four required NetworkManager actions to the locked `veyra` user
inside `veyra-live.service` with `NoNewPrivileges=true`. The rule is included
only in the Live rootfs, never the host or generic installed payload. The
existing Settings Wi-Fi UI performs radio changes, scan and personal/open
network join with the existing confirmation and readback protocol. No saved
credentials are imported. A readiness marker records only authorization
and service state (no network name); failure does not block offline install.
The installed session also opts into network controls. Password-backed sessions
use the ordinary logind/NetworkManager policy; the passwordless local service
gets an equivalent rule restricted to its configured user and exact root-owned
service. Nested desktop launches on the development PC stay read-only. Physical
adapter/firmware compatibility requires real hardware QA.

## Whole-disk installation

Real Live mode presents detected drives with actual model, device name,
capacity, partition count and eligibility; paging and refresh do not select
implicitly. The rehearsal image is never presented as a real target in Live.
Select one explicitly, review its name/capacity, then check the full-erasure
confirmation and press Erase and install. This is destructive repartitioning
and formatting, not a guaranteed cryptographic/secure erase. No dual boot,
partition resizing or preservation modes. USB/removable, active mount or swap,
active stacks, read-only, unsupported geometry, missing stable identity and
ambiguous signatures are protected. The worker binds the selection to disk
insertion identity, stable ID, geometry, partition layout and disk signatures.
It revalidates before opening exclusively and directly before partitioning;
no user-provided raw paths are accepted. The root worker checks the connecting
UID and the root-owned installer executable, not arbitrary local terminal
clients. The worker verifies the payload before
writing and verifies new partition geometry before filesystem writes.

## Acceptance

Local unit tests and mocked worker requests are not physical-install proof.
The new ISO must pass the isolated UEFI boot/permission gate, a diskless boot
that refuses to continue, and a full GUI install onto explicitly selected
existing GPT image alongside another eligible GPT image with unchanged SHA.
Two subsequent boots of the installed disk are required. The old exact install.2
verification remains separate (`--legacy-install2`). No physical disk is used
in these tests. Hardware Wi-Fi association is not simulated by QEMU TCP/IP.


## Native Control Center device services (2026-12-25)

- Both real native launchers use `all-live`: audio and verified local panel
  brightness plus the detailed NetworkManager backend. Nested previews remain
  read-only by default. No host permissions or devices were changed.
- The locked Live and passwordless installed services open an actual local
  tty1 PAM/logind session using a profile that denies authentication and password
  changes. This supplies the standard `/run/user/UID` and active seat; password
  logins use the normal login session. Scoped NetworkManager rules require the
  exact locked account, active local seat0 and a real session, not blanket root.
- Native launchers start ordinary user PipeWire, WirePlumber and PulseAudio
  compatibility units; startup readback is bounded and never prevents offline
  installation merely because the audio service or physical endpoint is absent.
  Brightness retains the existing logind session/panel identity checks and 5%
  floor. No chmod of sysfs, sudo, device passthrough or dummy controls.
- Direct DRM Control Center never shows the development `Просмотр` text.
  Unsupported device setters remain disabled, with `Недоступно` on sliders;
  actual errors remain visible. Nested mode retains its explicit read-only label.
- Local workspace: 693 Rust tests passed, 22 ignored; worker 11 tests passed.
  Full ISO build/UEFI acceptance is **not yet run** by user request. The next
  new ISO workflow requires active logind session, running audio server and
  an enumerated emulated sound sink on Live and two installed boots. Real Wi-Fi
  association and physical panel brightness still require actual hardware.
