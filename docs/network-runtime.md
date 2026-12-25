# Veyra network controls and pairing

The native Settings pages consume the same compositor-owned control worker
as Control Center. Default launch is read-only. Opt-ins are explicit session
environment settings, not persistent host settings:

- `VEYRA_SYSTEM_CONTROLS=audio-live` retains sound/mic/device/brightness writes;
  radio controls remain read-only.
- `VEYRA_SYSTEM_CONTROLS=network-live` enables supported native Wi-Fi and
  Bluetooth operations through Settings only; audio/brightness remain read-only.
- `VEYRA_SYSTEM_CONTROLS=all-live` opts into both sets of supported operations.
- Historical `live` retains the old approved Control Center radio toggles and
  audio controls; it does not opt into the new discovery/join/pair interface.

The new network mode never executes a destructive radio toggle directly from
Control Center; those indicators show the authoritative readback while actual
operations use the staged Settings UI. Turning off or disconnecting Wi-Fi,
joining a different network while a link may exist, turning off Bluetooth,
disconnecting a device and initiating pairing require an additional explicit
confirmation. No discovery or pairing starts simply from displaying a page.
The user can cancel a pending pairing/discovery by leaving Settings or losing
the active owner/focus; the backend releases its discovery session. A method
already accepted by the OS cannot always be canceled/rolled back; Veyra
rereads actual state and does not retry it automatically.

Native NetworkManager/system-D-Bus queries verify service owner, bus identity,
managed device and AP/catalog identity, and known permissions; no auto-start
or interactive authorization. Supported personal WPA/SAE and open networks,
and verified eligible saved profiles, are selectable. Enterprise, unsupported
security, hidden/ambiguous profiles, unknown data, or ambiguous adapters are
not guessed. New profiles default to volatile; the installed-native, explicitly authorized
remembered-profile exception is described below.
NetworkManager owns the actual connection. The worker confirms a fresh scan
or selected active AP; we never publish a proposed connected state.

Native BlueZ reads exact controller/device ownership. Discovery starts only
by user action, uses the single operation's D-Bus connection and stops on
completion/cancel. Pairing registers an agent for the exact device and
presents actual requested PIN/passkey/comparison/authorization to the user.
Only matching prompt tokens and explicit replies from the same Settings PID
and current presented generation are accepted. No automatic trust, code
acceptance, or arbitrary profile/service authorization. Unsupported or
failed challenge paths report actual failure. Connect/disconnect preserve
other device states and use exact current catalog identity.

## IPC and data boundaries

The sole client channel is an inherited unnamed connected Unix datagram
socket available only to the compositor's verified owned Settings process.
The client verifies its parent credentials and binary; the server verifies
focus/visibility, subscribed page, current presented generation and request
sequence, and rejects stale/replayed/malformed/oversize packets. A separate
bounded prompt-reply queue services the already-pending pair transaction;
all other operations remain blocked while it is active. The backend revalidates
private service/catalog authority immediately before mutation.

Network and device labels are bounded for presentation, represented by opaque
catalog keys, and redacted from traces. A password/PIN buffer is bounded,
non-cloneable, masked in UI and explicitly wiped on drop; request buffers are
wiped on both sides. Credentials are sent as typed D-Bus message contents,
not process args, environment or temporary plaintext files. Linux kernel,
D-Bus and service memory copies/crash dumps are outside Veyra's erasure
guarantee. No secret is persisted by Veyra.

The worker updates actual state only after getters/readback, once the
underlying service action has finished or failed. There is one bounded
operation at a time. Subscriptions only exist while the corresponding Settings
page or Control Center is visible; background idle probes stop when neither
is open. Read-only failure/unavailable/unknown status stays explicit.

## Acceptance

Network mutations are verified only with the isolated synthetic service
(`VEYRA_TEST_XVFB=1`, `VEYRA_SYSTEM_CONTROLS=fixture`,
`VEYRA_SYSTEM_CONTROLS_FIXTURE_NETWORK=1`) in a private nested display.
It models success, wrong credentials, unsupported security, replaced
catalog tokens, interrupted discovery and explicit pairing challenges.
The existing audio/legacy radio fixtures retain their previous semantics.
Real native read-only getters may be verified with redacted output.
No real Wi-Fi disconnect/connect/scan, Bluetooth discovery/pairing, device
trust, or host power state was changed during implementation and QA.

## Installed-session “Запомнить сеть”
In trusted installed-native Settings only (the root-owned compositor and policy,
verified active local console, exact current user, and NetworkManager
`settings.modify.own=yes`), a new join offers an unchecked “Запомнить сеть”
choice. When selected, the explicit confirmation asks NetworkManager to create
a disk profile scoped to that user's `connection.permissions` entry; PSK is
daemon-owned (secret flags 0) and autoconnect is true. Initial activation still
uses and rechecks the exact selected AP and fresh catalog identity. The saved
profile is not BSSID-pinned, permitting normal SSID/security-compatible
reconnection while that user is logged in. No Veyra plaintext settings or
credential history is created; the NetworkManager keyfile is its own standard
root-only credential storage, not an encrypted Veyra wallet. If the checkbox is
off, the new profile is volatile (no autoconnect, NOT_SAVED flag). Installed
ordinary joins can also use the narrowly scoped own-profile permission;
existing eligible saved profiles are activated without creating or rewriting
them. Live/developer/nested sessions cannot request persistence. Failed or
uncertain activation is not reported as confirmed or retried automatically;
NetworkManager may retain an explicitly requested persistent profile after
activation failure. The worker confirms actual connection, exact AP,
`Unsaved=false`, user permission and autoconnect without retrieving secrets.
See official NetworkManager [AddAndActivateConnection2](https://networkmanager.pages.freedesktop.org/NetworkManager/NetworkManager/gdbus-org.freedesktop.NetworkManager.html)
and [connection settings](https://networkmanager.pages.freedesktop.org/NetworkManager/NetworkManager/settings-connection.html).
